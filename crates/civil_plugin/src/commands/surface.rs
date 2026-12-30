//! Surface commands: create, rebuild, style, labels, edits list and boundaries.

use super::*;
use civil_engine::surface::BoundaryKind;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// What drawing surface `s` adds, and the output lines that go with it
/// (watershed summary, label warnings), without touching a drawing: the
/// command draws it through the host, the history watcher through its
/// request sender.
pub(crate) fn surface_drawing(p: &Project, s: &civil_engine::surface::SurfaceData) -> (Vec<EntityType>, Vec<String>) {
    let h = p.label_set().text_height;
    let mut lines = Vec::new();
    let mut entities = draw::surface_entities(s, h);
    if s.style.watersheds {
        // Computed only when on: divides, outlets, and the count by kind.
        let w = s.tin.watersheds();
        lines.push(format!("  {}: watersheds: {}", s.name, draw::watershed_summary(&w)));
        entities.extend(draw::watershed_entities(&s.tin, &w));
    }
    let (labels, warnings) = draw::surface_label_entities(&s.tin, &p.surface_labels(&s.name), h);
    entities.extend(labels);
    lines.extend(warnings.into_iter().map(|w| format!("  {}: {w}", s.name)));
    (entities, lines)
}

/// Draw one surface, replacing what was drawn for it before.
pub(super) fn draw_surface(host: &mut dyn HostApi, p: &Project, s: &civil_engine::surface::SurfaceData) {
    draw::ensure_layers(host);
    let tag = Tag::surface(&s.name);
    let erased = draw::erase_tagged(host, &draw::SURFACE_LAYERS, &tag);
    let (entities, lines) = surface_drawing(p, s);
    for line in lines {
        host.push_output(&line);
    }
    let n = draw::add_tagged(host, entities, &tag);
    host.push_output(&format!("  {}: {n_entities}{}", s.name, if erased > 0 { " (redrawn)" } else { "" }, n_entities = plural(n, "entity")));
}

pub(super) fn build_report(host: &mut dyn HostApi, rep: &civil_engine::surface::BuildReport, no_z: usize) {
    if no_z > 0 {
        host.push_output(&format!("  {no_z_point} without elevation left out.", no_z_point = plural(no_z, "point")));
    }
    if rep.duplicates > 0 {
        host.push_output(&format!("  {} at the same place as another left out.", plural(rep.duplicates, "point")));
    }
    if rep.filtered > 0 {
        host.push_output(&format!("  {} removed by the length and angle limits.", plural(rep.filtered, "triangle")));
    }
    if rep.flat_swapped > 0 || rep.flat > 0 {
        host.push_output(&format!("  Flat triangles on contours: {} removed by swapping edges, {} left.", rep.flat_swapped, rep.flat));
    }
}

/// `RD_SURFCREATE <name> [GROUP=<g>[,<g>…]] [MAXLEN=<m>] [MAXANGLE=<deg>]`:
/// a TIN surface from the project's points (all of them, or point groups),
/// like Civil 3D's Create Surface + add point groups. Triangles with an edge
/// longer than MAXLEN (Road's default 500 m) or an angle over MAXANGLE
/// (180°, no limit) are dropped. Saved to `surface/<name>.json` and drawn.
pub fn surf_create(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            // Bare: the dialog (no project: today's error).
            let p = project::current(host)?;
            let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
            // Without the built-in All Points group (hunt 4): no group
            // ticked is all points already, as the list's title says.
            let groups = super::group_pick::names_in(&p);
            host.start_interactive(crate::commands::polished(Box::new(SurfCreateDialog::new(surfaces, groups))));
            return Ok(());
        }
        let (mut name, mut groups, mut max_length, mut max_angle) =
            (Vec::new(), vec!["*".to_string()], civil_engine::surface::DEFAULT_MAX_LENGTH, civil_engine::surface::DEFAULT_MAX_ANGLE);
        for tok in args.split_whitespace() {
            let num = |v: &str| v.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("{tok}: needs a positive number"));
            match tok.split_once('=') {
                Some((k, v)) if k.eq_ignore_ascii_case("GROUP") => groups = v.split(',').map(str::to_owned).collect(),
                Some((k, v)) if k.eq_ignore_ascii_case("MAXLEN") => max_length = num(v)?,
                Some((k, v)) if k.eq_ignore_ascii_case("MAXANGLE") => max_angle = num(v)?,
                _ => name.push(tok),
            }
        }
        let name = if name.is_empty() { "EG".to_string() } else { name.join(" ") };
        let name = surface_name(name)?;
        let p = project::current(host)?;
        let store = p.points()?;
        // GROUP= is typed: a name means an existing group as find_named
        // reads it, and the definition keeps the stored spelling.
        let groups: Vec<String> = groups
            .into_iter()
            .map(|g| match g.as_str() {
                "*" => Ok(g),
                _ => store.group(&g).map(|pg| pg.name.clone()).ok_or_else(|| format!("No point group named '{g}'")),
            })
            .collect::<Result<_, _>>()?;
        create_surface(host, &p, &name, groups, max_length, max_angle, Some("RD_SURFCREATE"))
    });
}

/// RD_SURFCREATE's name as typed. A `=` would read back as an option and a
/// leading `#` as a pick, so both are refused, as the dialog's name is.
fn surface_name(name: String) -> Result<String, String> {
    if name.contains('=') || name.starts_with('#') {
        return Err(format!("'{name}': a surface name can't hold = or start with #"));
    }
    Ok(name)
}

/// Build (or rebuild) surface `name` from the stored point `groups` (`"*"`
/// is all points) and draw it. An existing surface keeps its style,
/// boundaries and edits. Shared with `RD_POINTIMPORT`, which makes a
/// surface from the points it just imported. `undo` is the label of the one
/// undo step the drawing goes in; pass `None` when the caller already opened
/// one (the import's), so the surface and the rest are a single step.
pub(super) fn create_surface(host: &mut dyn HostApi, p: &Project, name: &str, groups: Vec<String>, max_length: f64, max_angle: f64, undo: Option<&str>) -> Result<(), String> {
    let store = p.points()?;
    let groups: Vec<String> = groups
        .into_iter()
        .map(|g| match g.as_str() {
            "*" => Ok(g),
            _ => store.stored_group(&g).map(|pg| pg.name.clone()).ok_or_else(|| format!("No point group named '{g}'")),
        })
        .collect::<Result<_, _>>()?;
    let def = civil_engine::surface::Definition::Points { groups, breaklines: Vec::new(), contours: Vec::new(), objects: vec![], max_length, max_angle };
    let (mut s, rep, no_z) = civil_engine::surface::SurfaceData::build(name, def, &store).map_err(|e| e.to_string())?;
    if let Ok(old) = p.surface_stored(name) {
        s.style = old.style; // keep how it was drawn, its boundaries and edits
        for w in s.finish_with(old.boundaries, old.edits, &|n| p.surface_tin(n)).map_err(|e| e.to_string())? {
            host.push_output(&format!("  {w}"));
        }
    }
    build_report(host, &rep, no_z);
    let replaced = p.save_surface(&s)?;
    if let Some(label) = undo {
        host.push_undo(&undo_cmd(label));
    }
    draw_surface(host, p, &s);
    refresh_surface_profiles(host, p, &s);
    host.bump_geometry();
    host.set_dirty();
    let (lo, hi) = s.tin.z_range();
    host.push_info(&format!(
        "Civil-OCS: {} surface '{name}': {} points, {} triangles, elevation {lo:.3} to {hi:.3}.",
        if replaced { "rebuilt" } else { "created" },
        s.tin.vertices.len(),
        s.tin.triangles.len()
    ));
    if !replaced {
        next_in_job(host, "RD_SURFCREATE");
    }
    Ok(())
}

/// `old`'s definition with point `group` added to its groups, and whether
/// it was new. Everything else is kept: the other groups, breaklines,
/// contours, objects and build limits. A surface not built from point
/// groups is refused, as rebuilding it as one would lose what makes it.
fn with_point_group(old: &civil_engine::surface::Definition, group: &str) -> Result<(civil_engine::surface::Definition, bool), String> {
    use civil_engine::surface::Definition;
    let mut out = old.clone();
    let Definition::Points { groups, .. } = &mut out else {
        let kind = match old {
            Definition::Tin => "an imported TIN",
            Definition::Corridor { .. } => "a corridor surface",
            Definition::Grading { .. } => "a grading surface",
            Definition::Grid { .. } => "a DEM grid surface",
            Definition::GridVolume { .. } => "a grid volume surface",
            Definition::TinVolume { .. } => "a TIN volume surface",
            Definition::Points { .. } => unreachable!(),
        };
        return Err(format!("it is {kind}, not built from point groups; only a points surface takes imported points"));
    };
    if groups.iter().any(|g| g.eq_ignore_ascii_case(group)) {
        return Ok((out, false));
    }
    groups.push(group.to_owned());
    Ok((out, true))
}

/// Make a surface from an import's point `group`, or add that group to the
/// existing surface `name` and rebuild it. An existing points surface keeps
/// its other groups, breaklines, contours, objects, style, boundaries and
/// edits; a surface of any other kind is refused. A name no surface has is
/// built from the group alone. Draws inside the caller's undo step
/// (`RD_POINTIMPORT` opens it before the points), so the points and the
/// surface are one step.
pub(super) fn surface_from_import(host: &mut dyn HostApi, p: &Project, name: &str, group: &str) -> Result<(), String> {
    let old = match p.surface_stored(name) {
        Ok(s) => s,
        Err(_) => {
            return create_surface(host, p, name, vec![group.to_owned()], civil_engine::surface::DEFAULT_MAX_LENGTH, civil_engine::surface::DEFAULT_MAX_ANGLE, None);
        }
    };
    let (definition, added) = with_point_group(&old.definition, group).map_err(|e| format!("Surface '{name}': {e}"))?;
    let with = civil_engine::surface::SurfaceData { definition, ..old.clone() };
    let s = rebuild_surface(host, p, &with, old.boundaries.clone(), old.edits.clone())?;
    p.save_surface(&s)?;
    draw_surface(host, p, &s);
    refresh_surface_profiles(host, p, &s);
    host.bump_geometry();
    host.set_dirty();
    let (lo, hi) = s.tin.z_range();
    host.push_info(&format!(
        "Civil-OCS: surface '{name}': {} group '{group}'; {} points, {} triangles, elevation {lo:.3} to {hi:.3}.",
        if added { "added" } else { "already had" },
        s.tin.vertices.len(),
        s.tin.triangles.len()
    ));
    Ok(())
}

/// The bare `RD_SURFCREATE` dialog: point groups (ticks), name, then the
/// two triangle limits under Options (AGREED section 7). OK checks them as
/// the command would and dispatches the typed form, defaults left out; a
/// refusal reopens it with the error and the values as given.
struct SurfCreateDialog {
    /// The project's point groups.
    groups: Vec<String>,
    name: String,
    /// One tick per point group; none ticked is all points.
    ticked: Vec<bool>,
    max_len: f64,
    max_angle: f64,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
}

impl SurfCreateDialog {
    fn new(surfaces: Vec<String>, groups: Vec<String>) -> Self {
        // EG, the existing ground, first; then Surface 1, 2, … as
        // RD_ALIGN names alignments.
        let taken = |n: &str| surfaces.iter().any(|e| e.eq_ignore_ascii_case(n));
        let name = std::iter::once("EG".to_string()).chain((1..).map(|i| format!("Surface {i}"))).find(|n| !taken(n)).unwrap();
        Self {
            ticked: vec![false; groups.len()],
            groups,
            name,
            max_len: civil_engine::surface::DEFAULT_MAX_LENGTH,
            max_angle: civil_engine::surface::DEFAULT_MAX_ANGLE,
            error: None,
            closed: false,
        }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Create Surface").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not created: {e}"), align_h: None });
        }
        d = d.with_control(DialogControl::InfoText {
            text: "An existing name is rebuilt, keeping its style, boundaries and edits.".into(),
            align_h: None,
        });
        // What it is built from, then its name, then the limits most runs
        // leave alone.
        d = if self.groups.is_empty() {
            d.with_control(DialogControl::InfoText { text: "Built from all points (the project has no point groups).".into(), align_h: None })
        } else {
            let ticks = self.groups.iter().zip(&self.ticked).enumerate().map(|(i, (g, on))| (format!("group{i}"), g.clone(), *on)).collect();
            let mut controls = super::ticklist::head("", &self.ticked);
            controls.extend(super::profile::tick_rows(ticks));
            d.with_control(DialogControl::Fields { id: "groups".into(), title: Some("Point groups (none ticked: all points)".into()), controls, collapsed: false })
        };
        let changed = self.max_len != civil_engine::surface::DEFAULT_MAX_LENGTH || self.max_angle != civil_engine::surface::DEFAULT_MAX_ANGLE;
        d.with_control(DialogControl::Text { id: "name".into(), label: "Name".into(), default: self.name.clone() })
            .with_control(super::dialog_rules::options_group_shown(
                vec![
                    DialogControl::Number { id: "maxlen".into(), label: "Longest edge (m)".into(), default: self.max_len, min: Some(0.001), max: None, step: Some(1.0) },
                    DialogControl::Number { id: "maxangle".into(), label: "Largest angle (°)".into(), default: self.max_angle, min: Some(1.0), max: Some(180.0), step: Some(1.0) },
                ],
                self.error.is_some() || changed,
            ))
            .submit_label("Create")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("GROUP", "Point group"), ("MAXLEN", "Longest edge"), ("MAXANGLE", "Largest angle")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Text(t)) = values.get("name") {
            self.name = t.trim().to_owned();
        }
        for (i, on) in self.ticked.iter_mut().enumerate() {
            if let Some(DialogValue::Bool(b)) = values.get(&format!("group{i}")) {
                *on = *b;
            }
        }
        for (id, field) in [("maxlen", &mut self.max_len), ("maxangle", &mut self.max_angle)] {
            match values.get(id) {
                Some(DialogValue::Number(x)) => *field = *x,
                Some(DialogValue::Text(t)) => *field = t.trim().parse().unwrap_or(f64::NAN),
                _ => {}
            }
        }
        let name = self.name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() {
            return Err("the surface needs a name".into());
        }
        if name.contains('=') || name.starts_with('#') {
            return Err(format!("'{name}': a surface name can't hold = or start with #"));
        }
        let mut line = format!("RD_SURFCREATE {name}");
        let groups: Vec<&String> = self.groups.iter().zip(&self.ticked).filter(|(_, on)| **on).map(|(g, _)| g).collect();
        if !groups.is_empty() {
            // GROUP= carries `_` for a space; a real `_` beside the spaced
            // spelling would read another point group.
            for (c, g) in self.groups.iter().enumerate().filter(|(i, _)| self.ticked[*i]) {
                let token = g.replace(' ', "_");
                match find_named(&self.groups, &token) {
                    Some(i) if i == c => {}
                    Some(i) => return Err(format!("'{g}': the typed line would read another point group ('{}'); choose another", self.groups[i])),
                    None => return Err(format!("'{g}': the typed line can't carry this point group's name")),
                }
            }
            line += &format!(" GROUP={}", groups.iter().map(|g| g.replace(' ', "_")).collect::<Vec<_>>().join(","));
        }
        for (key, x, default) in [("MAXLEN", self.max_len, civil_engine::surface::DEFAULT_MAX_LENGTH), ("MAXANGLE", self.max_angle, civil_engine::surface::DEFAULT_MAX_ANGLE)] {
            if !(x.is_finite() && x > 0.0) {
                return Err(format!("{key}={x}: needs a positive number"));
            }
            if x != default {
                line += &format!(" {key}={x}");
            }
        }
        Ok(line)
    }
}

impl InteractiveCommand for SurfCreateDialog {
    /// Tick All, Untick All and the filter of the point group list.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let rows: Vec<(String, String)> = self.groups.iter().enumerate().map(|(i, g)| (format!("group{i}"), g.clone())).collect();
        super::ticklist::answer(&event, &rows, &mut self.ticked)
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SURFCREATE  {e}. Fix the values:"),
            None => "RD_SURFCREATE  Create surface:".into(),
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

/// `RD_SURFREBUILD <name | *>`: rebuild surfaces made from points (after
/// importing or changing points) and redraw them.
pub fn surf_rebuild(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let list = super::surface_dem::rebuild_order(if args.is_empty() || args == "*" { p.surfaces() } else { vec![p.surface(args)?] });
        if list.is_empty() {
            return Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name));
        }
        let one = !(args.is_empty() || args == "*");
        let store = p.points()?;
        host.push_undo(&undo_cmd("RD_SURFREBUILD"));
        let mut done = 0;
        let mut sum = civil_engine::update::Summary::default();
        for old in &list {
            // The shared rebuild step: the surface, then everything under it.
            if super::rebuild::rebuild_surface_into(host, &p, &store, old, &mut sum) {
                done += 1;
            }
        }
        host.bump_geometry();
        host.set_dirty();
        super::rebuild::push_summary(host, &sum);
        // One named surface that did not build is the command's error, as
        // it always was; with `*` the rest go on and the line says so.
        if one {
            if let Some(f) = sum.failed.iter().find(|f| f.kind == civil_engine::update::Kind::Surface && f.name.eq_ignore_ascii_case(&list[0].name)) {
                return Err(format!("{}: {}", f.name, f.why));
            }
        }
        host.push_info(&format!("Civil-OCS: rebuilt {done_surface}.", done_surface = plural(done, "surface")));
        Ok(())
    });
}

/// `RD_SURFLABEL <surface> SPOT|SLOPE|SLOPE2 [AT=x,y;…]`, `… LIST`,
/// `… DEL=<n>|*`: surface labels (Civil 3D's Add Surface Labels): spot
/// elevations, one-point slope arrows (downhill), and two-point slopes (the
/// average grade between two points, picked in pairs). Pick the points,
/// Enter to finish, or give them with AT (pairs for SLOPE2). They are saved
/// with the project (`surface/labels/<surface>.json`) by plan position and
/// redrawn with the surface, with values from the surface as it is then.
/// Bare, with surfaces, [`SurfLabelDialog`] picks the surface, the action
/// and the label number; with none it says so.
pub fn surf_label(host: &mut dyn HostApi, args: &str) {
    use civil_engine::surface::SurfaceLabel;
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match SurfLabelDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
            };
        }
        let LabelArgs { name, kind, at, del } = LabelArgs::parse(args)?;
        let p = project::current(host)?;
        let s = p.surface(&name)?;
        let mut labels = p.surface_labels(&s.name);
        let describe = |l: &SurfaceLabel| {
            let xy = |p: &[f64; 2]| format!("({:.3}, {:.3})", p[1], p[0]);
            let v = draw::surface_label_value(&s.tin, l).unwrap_or_else(|| "? (off the surface)".into());
            match l {
                SurfaceLabel::Spot { at } => format!("spot at {} : {v}", xy(at)),
                SurfaceLabel::Slope { at } => format!("slope at {} : {v}", xy(at)),
                SurfaceLabel::Slope2 { from, to } => format!("two-point slope {} → {} : {v}", xy(from), xy(to)),
            }
        };
        let what = match (kind.as_deref(), del) {
            (Some("LIST"), None) => {
                if labels.is_empty() {
                    host.push_info(&format!("Civil-OCS: surface '{}' has no labels.", s.name));
                }
                for (k, l) in labels.iter().enumerate() {
                    host.push_output(&format!("  {}: {}", k + 1, describe(l)));
                }
                return Ok(());
            }
            (None, Some(d)) => {
                if d == "*" {
                    let n = labels.len();
                    labels.clear();
                    format!("removed {n_label}", n_label = plural(n, "label"))
                } else {
                    let k: usize = d.parse().ok().filter(|k| (1..=labels.len()).contains(k)).ok_or_else(|| format!("DEL={d}: use 1 to {} or *", labels.len()))?;
                    labels.remove(k - 1);
                    format!("removed label {k}")
                }
            }
            (Some(kind), None) if kind != "LIST" => {
                let Some(at) = at else {
                    host.start_interactive(crate::commands::polished(Box::new(PickLabelPoints { surface: s.name.replace(' ', "_"), kind: kind.to_owned(), picks: Vec::new() })));
                    return Ok(());
                };
                let pts: Vec<Point> = point_picks(&at)?.into_iter().map(|(p, _)| p).collect();
                if pts.is_empty() {
                    return Err("AT= needs one or more points".into());
                }
                // Off the surface: refused, nothing added.
                let off = |p: &Point| s.tin.elevation_at(*p).is_none();
                if let Some(q) = pts.iter().find(|q| off(q)) {
                    return Err(format!("({:.3}, {:.3}) is off surface '{}'. Nothing added.", q.e, q.n, s.name));
                }
                let xy = |p: &Point| [p.n, p.e];
                let new: Vec<SurfaceLabel> = match kind {
                    "SPOT" => pts.iter().map(|p| SurfaceLabel::Spot { at: xy(p) }).collect(),
                    "SLOPE" => pts.iter().map(|p| SurfaceLabel::Slope { at: xy(p) }).collect(),
                    _ => {
                        if !pts.len().is_multiple_of(2) {
                            return Err("SLOPE2 takes points in pairs (from;to;from;to…)".into());
                        }
                        let pairs: Vec<SurfaceLabel> = pts.chunks(2).map(|c| SurfaceLabel::Slope2 { from: xy(&c[0]), to: xy(&c[1]) }).collect();
                        if let Some(k) = pts.chunks(2).position(|c| c[0].distance(c[1]) < 1e-9) {
                            return Err(format!("SLOPE2 pair {} has both points at the same place", k + 1));
                        }
                        pairs
                    }
                };
                for l in &new {
                    host.push_output(&format!("  {}", describe(l)));
                }
                let n = new.len();
                labels.extend(new);
                format!("added {n_label}", n_label = plural(n, "label"))
            }
            _ => return Err(LABEL_USAGE.into()),
        };
        p.save_surface_labels(&s.name, &labels)?;
        host.push_undo(&undo_cmd("RD_SURFLABEL"));
        draw_surface(host, &p, &s);
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!("Civil-OCS: '{}': {what} ({} in all).", s.name, labels.len()));
        Ok(())
    });
}

const LABEL_USAGE: &str = "Usage: RD_SURFLABEL <surface> SPOT|SLOPE|SLOPE2 [AT=x,y;…], or <surface> LIST, or <surface> DEL=<n>|*";

/// One `RD_SURFLABEL` line, read by both the typed form and the dialog.
struct LabelArgs {
    /// The surface, as the typed line carries it (words joined by one space).
    name: String,
    /// SPOT, SLOPE, SLOPE2 or LIST; `None` when the line deletes.
    kind: Option<String>,
    at: Option<String>,
    del: Option<String>,
}

impl LabelArgs {
    fn parse(args: &str) -> Result<Self, String> {
        let (opts, _, rest) = split_args(args);
        let mut words: Vec<&str> = rest.split_whitespace().collect();
        let kind = words.last().map(|w| w.to_ascii_uppercase()).filter(|w| ["SPOT", "SLOPE", "SLOPE2", "LIST"].contains(&w.as_str()));
        if kind.is_some() {
            words.pop();
        }
        if words.is_empty() {
            return Err(LABEL_USAGE.into());
        }
        let name = words.join(" ");
        let (mut at, mut del) = (None, None);
        for (k, v) in &opts {
            match k.as_str() {
                "AT" => at = Some(v.clone()),
                "DEL" => del = Some(v.clone()),
                _ => return Err(format!("Unknown option '{k}' (AT, DEL). {LABEL_USAGE}")),
            }
        }
        Ok(Self { name, kind, at, del })
    }
}

/// `RD_SURFLABEL`'s actions in dialog order: the word (or `DEL=`) the typed
/// line carries, and the label the dialog shows.
const LABEL_ACTIONS: [(&str, &str); 6] = [
    ("SPOT", "Add spot elevation"),
    ("SLOPE", "Add slope arrow"),
    ("SLOPE2", "Add two-point slope"),
    ("LIST", "List labels"),
    ("DEL", "Delete a label"),
    ("DEL*", "Delete all labels"),
];

/// Where [`SurfLabelDialog`] is: showing the dialog, picking label points
/// after an OK that adds, or dispatched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LabelStage {
    Form,
    Pick,
    Done,
}

/// The bare `RD_SURFLABEL` dialog: the surface (with its label count), the
/// action, and the label number for a delete. OK reads its line back through
/// the typed parser; adding then picks the label points itself and dispatches
/// once at the end (a Dispatch may not lead into `start_interactive`, or the
/// host's Enter cancels the pick). Listing and deleting dispatch at OK.
struct SurfLabelDialog {
    surfaces: Vec<String>,
    /// Each surface's label count when the dialog opened.
    counts: Vec<usize>,
    /// The project, to check the delete against its labels as they are now.
    project: Option<Project>,
    surface: usize,
    /// Indexes [`LABEL_ACTIONS`].
    action: usize,
    number: String,
    error: Option<String>,
    /// Where the dialog is: form, pick after an OK that adds, or dispatched.
    stage: LabelStage,
    /// The typed line's arguments after OK, for the pick's dispatch.
    rest: String,
    /// The points picked after OK.
    picks: Vec<[f64; 3]>,
}

impl SurfLabelDialog {
    fn new(surfaces: Vec<String>, counts: Vec<usize>) -> Self {
        Self {
            surfaces,
            counts,
            project: None,
            surface: 0,
            action: 0,
            number: String::new(),
            error: None,
            stage: LabelStage::Form,
            rest: String::new(),
            picks: Vec::new(),
        }
    }

    /// `None` without a surface.
    fn from_project(p: &Project) -> Option<Self> {
        let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        if surfaces.is_empty() {
            return None;
        }
        let counts = surfaces.iter().map(|n| p.surface_labels(n).len()).collect();
        let mut d = Self::new(surfaces, counts);
        d.project = Some(Project { name: p.name.clone(), dir: p.dir.clone() });
        Some(d)
    }

    /// Each surface with its label count, as the choice shows them.
    fn surface_choices(&self) -> Vec<String> {
        self.surfaces
            .iter()
            .zip(&self.counts)
            .map(|(n, c)| if *c == 1 { format!("{n} (1 label)") } else { format!("{n} ({c} labels)") })
            .collect()
    }

    /// The labels the chosen surface has right now (the shown count when
    /// there is no project, as in the tests).
    fn label_count(&self) -> usize {
        match &self.project {
            Some(p) => p.surface_labels(&self.surfaces[self.surface]).len(),
            None => self.counts[self.surface],
        }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Spot / Slope Labels").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Spot elevations, one-point slope arrows and two-point slopes are saved with the project and redrawn with the surface. \
                   Adding asks for the pick points next; deleting takes a label by its number."
                .into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface:".into(), options: self.surface_choices(), default_index: self.surface })
        .with_control(DialogControl::Choice {
            id: "action".into(),
            label: "Action:".into(),
            options: LABEL_ACTIONS.iter().map(|(_, label)| label.to_string()).collect(),
            default_index: self.action,
        })
        .with_control(DialogControl::Text { id: "number".into(), label: "Label number (delete):".into(), default: self.number.clone() })
        .submit_label("Apply")
    }

    /// Keep the submitted values, then the line to dispatch for them, or why
    /// the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("DEL", "Label number")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let choice = |id: &str, n: usize, was: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => *index,
            _ => was,
        };
        self.surface = choice("surface", self.surfaces.len(), self.surface);
        self.action = choice("action", LABEL_ACTIONS.len(), self.action);
        if let Some(DialogValue::Text(t)) = values.get("number") {
            self.number = t.trim().to_owned();
        }
        let name = &self.surfaces[self.surface];
        // The typed line carries the name as words: what it can't carry is
        // refused here, before dispatch.
        let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if words != *name || name.contains(['=', '#']) {
            return Err(format!("'{name}': the typed line can't carry this surface's name (spaces between words, no = or #)"));
        }
        // The command must still find the surface the dialog showed.
        if let Some(p) = &self.project {
            p.surface(name)?;
        }
        let count = self.label_count();
        let action = LABEL_ACTIONS[self.action].0;
        if matches!(action, "DEL" | "DEL*") && count == 0 {
            return Err(format!("'{name}' has no labels to delete"));
        }
        // What the line says the surface does, as the parser must read it.
        let (kind, del) = match action {
            "DEL" => {
                let n: usize = self.number.parse().ok().filter(|k| (1..=count).contains(k)).ok_or_else(|| {
                    if self.number.is_empty() {
                        format!("give the label number to delete (1 to {count})")
                    } else {
                        format!("'{}': give a label number from 1 to {count}", self.number)
                    }
                })?;
                (None, Some(n.to_string()))
            }
            "DEL*" => (None, Some("*".to_owned())),
            kind => (Some(kind.to_owned()), None),
        };
        let line = match &del {
            Some(d) => format!("RD_SURFLABEL {name} DEL={d}"),
            None => format!("RD_SURFLABEL {name} {}", kind.as_deref().unwrap()),
        };
        // The typed parser must read back the same surface and action the
        // dialog showed, not just any line. A surface whose name ends in an
        // action word, or is one, would otherwise parse as another surface
        // and action, and the command would only print usage.
        let carried = LabelArgs::parse(line.strip_prefix("RD_SURFLABEL ").unwrap())
            .map(|a| a.name == *name && a.kind == kind && a.del == del && a.at.is_none());
        if !matches!(carried, Ok(true)) {
            return Err(format!("'{name}': the typed line can't carry this name with the chosen action (it reads back as another surface or action)"));
        }
        Ok(line)
    }
}

impl InteractiveCommand for SurfLabelDialog {
    fn prompt(&self) -> String {
        match self.stage {
            LabelStage::Form => match &self.error {
                Some(e) => format!("RD_SURFLABEL  {e}. Fix the values:"),
                None => "RD_SURFLABEL  Surface labels:".into(),
            },
            LabelStage::Pick => label_pick_prompt(&self.surfaces[self.surface], LABEL_ACTIONS[self.action].0, self.picks.len()),
            LabelStage::Done => String::new(),
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        if self.stage == LabelStage::Pick {
            label_click(LABEL_ACTIONS[self.action].0, &mut self.picks, pt);
        }
        CommandStep::NeedPoint
    }
    /// From the button the picks are marked as from the typed form.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        match self.stage {
            LabelStage::Pick => label_pick_wires(LABEL_ACTIONS[self.action].0, &self.picks, pt),
            _ => Vec::new(),
        }
    }
    /// Enter keeps the dialog while it is open. After an add's OK it adds the
    /// picked points (a two-point slope missing its end drops it; none:
    /// cancels), and it just ends after the dispatch.
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            LabelStage::Form => CommandStep::NeedPoint,
            LabelStage::Done => CommandStep::Done,
            LabelStage::Pick => {
                // A two-point slope missing its end is dropped, as the typed
                // form's PickLabelPoints does.
                if LABEL_ACTIONS[self.action].0 == "SLOPE2" && !self.picks.len().is_multiple_of(2) {
                    self.picks.pop();
                }
                if self.picks.is_empty() {
                    return CommandStep::Cancel;
                }
                self.stage = LabelStage::Done;
                let at: Vec<String> = self.picks.iter().map(|p| format!("{},{}", p[0], p[1])).collect();
                CommandStep::Dispatch(format!("RD_SURFLABEL {} AT={}", self.rest, at.join(";")))
            }
        }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == LabelStage::Form).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = LabelStage::Done;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) if matches!(LABEL_ACTIONS[self.action].0, "SPOT" | "SLOPE" | "SLOPE2") => {
                // Keep the line and pick the points here: a Dispatch may not
                // lead into start_interactive, or the host's Enter cancels
                // the pick.
                self.rest = line.strip_prefix("RD_SURFLABEL ").unwrap().to_owned();
                self.error = None;
                self.stage = LabelStage::Pick;
                CommandStep::NeedPoint
            }
            Ok(line) => {
                self.stage = LabelStage::Done;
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

/// Pick label points; Enter adds them (`RD_SURFLABEL <surface> <kind> AT=…`).
pub(super) struct PickLabelPoints {
    surface: String,
    kind: String,
    picks: Vec<[f64; 3]>,
}

/// Is the last two-point slope finished (both ends picked)? Then a click
/// on its end mark starts the next slope there, a run of slopes along a
/// path, and takes nothing back (user-choices B2).
fn chains(kind: &str, picked: usize) -> bool {
    kind == "SLOPE2" && picked > 0 && picked.is_multiple_of(2)
}

/// What a finished two-point slope says in place of the take-back hint.
const CHAIN_HINT: &str = " (click the last mark to go on from it)";

/// A click in a label pick. On the last mark it takes that pick back,
/// except after a finished two-point slope: there it starts the next
/// slope exactly where the last one ended, and a second click on it takes
/// that start back.
fn label_click(kind: &str, picks: &mut Vec<[f64; 3]>, pt: [f64; 3]) {
    match picks.last().copied() {
        Some(last) if chains(kind, picks.len()) && crate::station_pick::on_last_mark(Some(last), pt) => picks.push(last),
        _ => super::points::pick_or_take_back(picks, pt),
    }
}

/// The prompt of a label pick on `surface` with `picked` clicks so far.
fn label_pick_prompt(surface: &str, kind: &str, picked: usize) -> String {
    let hint = if chains(kind, picked) { CHAIN_HINT } else { crate::station_pick::take_back_hint(picked) };
    if kind == "SLOPE2" {
        let end = if picked.is_multiple_of(2) { "start" } else { "end" };
        format!("RD_SURFLABEL  {surface}: pick the {end} of two-point slope {}{hint}, Enter to finish:", picked / 2 + 1)
    } else {
        format!("RD_SURFLABEL  {surface}: pick {} label {} location{hint}, Enter to finish:", kind.to_lowercase(), picked + 1)
    }
}

/// The label points clicked so far (the labels are drawn at Enter), the
/// last one red under the cursor (a click there takes it back); a
/// two-point slope shows each pair's line, and the one being drawn follows
/// the cursor.
fn label_pick_wires(kind: &str, picks: &[[f64; 3]], pt: [f64; 3]) -> Vec<PreviewWire> {
    // After a finished two-point slope the last mark is not red: a click
    // there goes on from it.
    let mut out = if chains(kind, picks.len()) {
        crate::station_pick::picked_marks(picks, crate::station_pick::mark_size())
    } else {
        crate::station_pick::marks_with_take_back(picks, pt)
    };
    if kind == "SLOPE2" {
        for pair in picks.chunks(2) {
            out.extend(crate::station_pick::picked_chain(&pair[..1], *pair.get(1).unwrap_or(&pt)));
        }
    }
    out
}

impl InteractiveCommand for PickLabelPoints {
    fn prompt(&self) -> String {
        label_pick_prompt(&self.surface, &self.kind, self.picks.len())
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        label_click(&self.kind, &mut self.picks, pt);
        CommandStep::NeedPoint
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        label_pick_wires(&self.kind, &self.picks, pt)
    }
    fn on_enter(&mut self) -> CommandStep {
        // A two-point slope missing its end is dropped.
        if self.kind == "SLOPE2" && !self.picks.len().is_multiple_of(2) {
            self.picks.pop();
        }
        if self.picks.is_empty() {
            return CommandStep::Cancel;
        }
        let at: Vec<String> = self.picks.iter().map(|p| format!("{},{}", p[0], p[1])).collect();
        CommandStep::Dispatch(format!("RD_SURFLABEL {} {} AT={}", self.surface, self.kind, at.join(";")))
    }
}

/// `RD_SURFEXTRACT <surface> CONTOURS|TRIANGLES|POINTS|BORDER [LAYER=]`:
/// copy a surface's contours, triangles, vertices or border out as plain
/// entities (Civil 3D's Extract Objects; Road's Extract Points, Triangles
/// and Boundary) on `C-TOPO-EXTR` or LAYER. They carry no Civil-OCS tag,
/// so surface redraws leave them alone and they don't follow the surface.
/// Bare, with surfaces, [`SurfExtractDialog`] picks them; with none it says so.
pub fn surf_extract(host: &mut dyn HostApi, args: &str) {
    use draw::Extract;
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match SurfExtractDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
            };
        }
        let (what, name, layer) = extract_args(args)?;
        let p = project::current(host)?;
        let s = p.surface(&name)?;
        let ents = extract_checked(&s, what, &layer)?;
        host.push_undo(&undo_cmd("RD_SURFEXTRACT"));
        draw::ensure_layer(host, &layer, 7);
        let n = draw::add_finite(host, ents, &format!("extract from surface '{}'", s.name));
        host.bump_geometry();
        host.set_dirty();
        let kind = match what {
            Extract::Contours => "contour polylines (at their elevations)",
            Extract::Triangles => "3D faces",
            Extract::Points => "points",
            Extract::Border => "border 3D polylines",
        };
        host.push_info(&format!("Civil-OCS: extracted {n} {kind} from '{}' to layer {layer}.", s.name));
        Ok(())
    });
}

/// `RD_SURFEXTRACT`'s typed arguments: what to take, the surface's name and
/// the layer, or a message. Shared with the dialog so its line reads as the
/// typed form does.
fn extract_args(args: &str) -> Result<(draw::Extract, String, String), String> {
    use draw::Extract;
    let usage = "Usage: RD_SURFEXTRACT <surface> CONTOURS|TRIANGLES|POINTS|BORDER [LAYER=<layer>]";
    let (opts, _, rest) = split_args(args);
    let mut layer = draw::LAYER_TOPO_EXTR.to_owned();
    for (k, v) in &opts {
        match k.as_str() {
            "LAYER" if !v.is_empty() => layer = v.clone(),
            _ => return Err(format!("Unknown option '{k}'. {usage}")),
        }
    }
    let mut words: Vec<&str> = rest.split_whitespace().collect();
    let what = match words.pop().map(|w| w.to_ascii_uppercase()).as_deref() {
        Some("CONTOURS") => Extract::Contours,
        Some("TRIANGLES") => Extract::Triangles,
        Some("POINTS") => Extract::Points,
        Some("BORDER") => Extract::Border,
        _ => return Err(usage.into()),
    };
    if words.is_empty() {
        return Err(usage.into());
    }
    Ok((what, words.join(" "), layer))
}

/// The entities `RD_SURFEXTRACT` makes from a surface, or why it makes
/// none: contours need a `MINOR=` interval, and a kind with nothing there
/// is refused. Shared with the dialog, so its refusals are the command's own.
fn extract_checked(s: &civil_engine::surface::SurfaceData, what: draw::Extract, layer: &str) -> Result<Vec<EntityType>, String> {
    if what == draw::Extract::Contours && s.style.minor_interval <= 0.0 {
        return Err(format!("Surface '{}' has no contour interval; set one with RD_SURFSTYLE.", s.name));
    }
    let ents = draw::extract_entities(&s.tin, &s.style, what, layer);
    if ents.is_empty() {
        return Err(format!("Surface '{}' has nothing to extract there.", s.name));
    }
    Ok(ents)
}

/// What the bare `RD_SURFEXTRACT` dialog offers, in the typed form's words.
const EXTRACT_KINDS: [&str; 4] = ["CONTOURS", "TRIANGLES", "POINTS", "BORDER"];

/// The bare `RD_SURFEXTRACT` dialog: the surface, what to take (contours by
/// default) and the layer, filled with `C-TOPO-EXTR`. OK checks the values
/// as the typed form would and dispatches it; a refusal reopens the dialog
/// with the message and the values as given. Cancel changes nothing.
struct SurfExtractDialog {
    surfaces: Vec<String>,
    /// The project, to read the surface the typed form would take.
    project: Option<Project>,
    surface: usize,
    /// Indexes [`EXTRACT_KINDS`].
    kind: usize,
    layer: String,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
}

impl SurfExtractDialog {
    fn new(surfaces: Vec<String>) -> Self {
        Self { surfaces, project: None, surface: 0, kind: 0, layer: draw::LAYER_TOPO_EXTR.to_owned(), error: None, closed: false }
    }

    /// `None` without a surface.
    fn from_project(p: &Project) -> Option<Self> {
        let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        if surfaces.is_empty() {
            return None;
        }
        let mut d = Self::new(surfaces);
        d.project = Some(Project { name: p.name.clone(), dir: p.dir.clone() });
        Some(d)
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Extract Objects").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not extracted: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Copies part of a surface out as plain entities, not linked to it; later redraws leave them alone.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface:".into(), options: self.surfaces.clone(), default_index: self.surface })
        .with_control(DialogControl::Choice {
            id: "kind".into(),
            label: "Extract:".into(),
            options: EXTRACT_KINDS.iter().map(|s| s.to_string()).collect(),
            default_index: self.kind,
        })
        .with_control(DialogControl::Text { id: "layer".into(), label: "Layer:".into(), default: self.layer.clone() })
        .submit_label("Extract")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("LAYER", "Layer")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let choice = |id: &str, n: usize, was: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => *index,
            _ => was,
        };
        self.surface = choice("surface", self.surfaces.len(), self.surface);
        self.kind = choice("kind", EXTRACT_KINDS.len(), self.kind);
        if let Some(DialogValue::Text(t)) = values.get("layer") {
            self.layer = t.trim().to_owned();
        }
        let name = &self.surfaces[self.surface];
        // The typed line carries the name as words and the layer as one
        // word: what it can't carry is refused here, before dispatch.
        let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if words != *name || name.contains(['=', '#']) {
            return Err(format!("'{name}': the typed line can't carry this surface's name (spaces between words, no = or #)"));
        }
        if self.layer.is_empty() {
            return Err("the layer needs a name".into());
        }
        if self.layer.contains(char::is_whitespace) {
            return Err(format!("layer '{}': a layer with a space can't go on the typed line; use one without spaces", self.layer));
        }
        let what = match self.kind {
            1 => draw::Extract::Triangles,
            2 => draw::Extract::Points,
            3 => draw::Extract::Border,
            _ => draw::Extract::Contours,
        };
        if let Some(p) = &self.project {
            let s = p.surface(name)?;
            extract_checked(&s, what, &self.layer)?;
        }
        Ok(format!("RD_SURFEXTRACT {name} {} LAYER={}", EXTRACT_KINDS[self.kind], self.layer))
    }
}

impl InteractiveCommand for SurfExtractDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SURFEXTRACT  {e}. Fix the values:"),
            None => "RD_SURFEXTRACT  Extract objects:".into(),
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

/// A surface as one line for the bare `RD_SURFDRAW` dialog: kind, points,
/// triangles, 2D area and elevation range.
fn surface_summary(s: &civil_engine::surface::SurfaceData) -> String {
    let (lo, hi) = s.tin.z_range();
    let kind = match s.definition {
        civil_engine::surface::Definition::Tin => "TIN",
        civil_engine::surface::Definition::Grid { .. } => "DEM grid",
        civil_engine::surface::Definition::GridVolume { .. } => "grid volume",
        civil_engine::surface::Definition::TinVolume { .. } => "TIN volume",
        _ => "from points",
    };
    let area = s.tin.statistics().map_or(0.0, |st| st.area_2d);
    format!(
        "{}: {kind}, {} points, {} triangles, 2D area {area:.3} m², elevation {lo:.3} to {hi:.3}",
        s.name,
        s.tin.vertices.len(),
        s.tin.triangles.len()
    )
}

/// The bare `RD_SURFDRAW` dialog: all surfaces (`*`) or one, from a
/// dropdown. OK dispatches the typed form; Cancel changes nothing.
struct SurfDrawDialog {
    /// The project's surfaces, as (name, the line [`surface_summary`] gives).
    surfaces: Vec<(String, String)>,
    /// 0 is all surfaces (`*`), then `surfaces[choice - 1]`.
    choice: usize,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl SurfDrawDialog {
    fn new(surfaces: Vec<(String, String)>) -> Self {
        Self { surfaces, choice: 0, error: None, closed: false }
    }

    /// `None` when the project has no surfaces.
    fn from_project(p: &Project) -> Option<Self> {
        let surfaces: Vec<(String, String)> = p.surfaces().iter().map(|s| (s.name.clone(), surface_summary(s))).collect();
        (!surfaces.is_empty()).then(|| Self::new(surfaces))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Draw Surfaces").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not drawn: {e}"), align_h: None });
        }
        let options = std::iter::once("All surfaces (*)".to_owned()).chain(self.surfaces.iter().map(|(n, _)| n.clone())).collect();
        d.with_control(DialogControl::InfoText {
            text: "Draws from the project, replacing what was drawn for each one: its triangles or contours, labels and legend.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface:".into(), options, default_index: self.choice })
        .submit_label("Draw")
    }

    /// Keep the submitted values, then the line to dispatch for them; a
    /// name the typed line would read as another surface is refused.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("surface") {
            if *index <= self.surfaces.len() {
                self.choice = *index;
            }
        }
        if self.choice == 0 {
            return Ok("RD_SURFDRAW *".into());
        }
        let name = &self.surfaces[self.choice - 1].0;
        let token = carried_token(name).ok_or_else(|| format!("'{name}': the typed line can't carry this surface's name (single spaces between words; no = or #)"))?;
        if token == "*" {
            return Err("'*': the typed line reads this surface's name as all surfaces".into());
        }
        // The typed line must read back as the chosen surface: a name with
        // a real `_` can read as another surface's spaced name.
        match find_named(&self.surfaces.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), &token) {
            Some(i) if i == self.choice - 1 => Ok(format!("RD_SURFDRAW {token}")),
            Some(i) => Err(format!("'{name}': the typed line would read another surface ('{}'); choose another", self.surfaces[i].0)),
            None => Err(format!("'{name}': the typed line can't name this surface")),
        }
    }
}

impl InteractiveCommand for SurfDrawDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SURFDRAW  {e}. Fix the values:"),
            None => "RD_SURFDRAW  Draw surfaces:".into(),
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

/// `RD_SURFDRAW [name | *]`: draw surfaces from the project. Bare, with
/// surfaces, [`SurfDrawDialog`] asks for one or all; with none it says so.
pub fn surf_draw(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            return match SurfDrawDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
            };
        }
        let list = if args == "*" { p.surfaces() } else { vec![p.surface(args)?] };
        host.push_undo(&undo_cmd("RD_SURFDRAW"));
        for s in &list {
            draw_surface(host, &p, s);
        }
        // F2.3: a surface drawn while out of date shows its cue at once.
        crate::stale_cue::sync(host, &p);
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!("Civil-OCS: drew {}.", plural(list.len(), "surface")));
        Ok(())
    });
}

/// What `RD_SURFSTYLE` checks a style against: the surface's lowest and
/// highest elevation (the contour-level cap), whether it is a volume
/// surface (the cut/fill analysis and depth labels), and its plan extent
/// (the depth label cap; `None` with no vertices).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct StyleLimits {
    pub z_range: (f64, f64),
    pub volume: bool,
    pub extent: Option<(Point, Point)>,
    /// How many points POINTS=on would draw (the points cap).
    pub points: usize,
}

impl StyleLimits {
    pub(super) fn of(s: &civil_engine::surface::SurfaceData) -> Self {
        Self { z_range: s.tin.z_range(), volume: s.definition.is_volume(), extent: s.tin.plan_extent(), points: draw::surface_points(&s.tin).len() }
    }
}

/// Apply `RD_SURFSTYLE`'s `KEY=value` words to a style, in order, then the
/// checks across keys (BANDS and CONTOURCOLOR=range need an elevation or
/// cut/fill analysis; ANALYSIS=cutfill and DEPTHLABELS=on need a volume
/// surface; at most 2000 contour levels over the surface's elevations and
/// at most 2000 depth labels over its extent). Shared by the typed form
/// and its dialog.
fn apply_style(st: &mut civil_engine::surface::SurfaceStyle, opts: &[&str], limits: &StyleLimits) -> Result<(), String> {
    let (z_range, volume) = (limits.z_range, limits.volume);
    for &tok in opts {
        let (k, v) = tok.split_once('=').unwrap_or_default();
        let num = || v.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0).ok_or_else(|| format!("{tok}: needs a number"));
        let flag = || match v.to_ascii_lowercase().as_str() {
            "on" | "yes" | "1" | "true" => Ok(true),
            "off" | "no" | "0" | "false" => Ok(false),
            _ => Err(format!("{tok}: use on or off")),
        };
        match k.to_ascii_uppercase().as_str() {
            "MINOR" => st.minor_interval = num()?,
            "MAJOR" => st.major_interval = num()?,
            "CONTOURS" => st.contours = flag()?,
            "TRIANGLES" | "TRI" => st.triangles = flag()?,
            "POINTS" => st.points = flag()?,
            "BOUNDARY" => st.boundary = flag()?,
            "LABELS" => st.labels = flag()?,
            "ANALYSIS" => {
                use civil_engine::surface::{Analysis, AnalysisKind};
                let kind = match v.to_ascii_lowercase().as_str() {
                    "off" | "none" => None,
                    "elevation" | "elev" => Some(AnalysisKind::Elevation),
                    "slope" => Some(AnalysisKind::Slope),
                    "direction" | "dir" => Some(AnalysisKind::Direction),
                    "cutfill" | "cut/fill" | "cut-fill" | "depth" => Some(AnalysisKind::CutFill),
                    _ => return Err(format!("{tok}: use elevation, slope, direction, cutfill or off")),
                };
                if kind == Some(AnalysisKind::CutFill) && !volume {
                    return Err("ANALYSIS=cutfill needs a volume surface (RD_SURFVOLTIN or RD_SURFVOLGRID): its elevations are the cut and fill depths.".into());
                }
                st.analysis = kind.map(|kind| match st.analysis.take() {
                    // Same kind: keep its breaks; another kind's breaks are in other units.
                    Some(a) if a.kind == kind => a,
                    old => Analysis::equal(kind, old.map_or(5, |a| a.ranges)),
                });
            }
            "RANGES" => {
                let n: usize = v.parse().ok().filter(|n| (1..=64).contains(n)).ok_or_else(|| format!("{tok}: use 1 to 64"))?;
                match &mut st.analysis {
                    Some(a) => a.ranges = n,
                    None => return Err("RANGES needs an analysis: add ANALYSIS=elevation, slope, direction or cutfill.".into()),
                }
            }
            "BANDS" => st.bands = flag()?,
            "CONTOURCOLOR" => {
                use civil_engine::surface::ContourColor;
                st.contour_color = match v.to_ascii_lowercase().as_str() {
                    "layer" => ContourColor::Layer,
                    "range" => ContourColor::Range,
                    _ => return Err(format!("{tok}: use layer or range")),
                };
            }
            "USERCONTOURS" | "USER" => st.user_contours = user_contours(v).map_err(|e| format!("{tok}: {e}"))?,
            "SLOPEARROWS" | "ARROWS" => st.slope_arrows = flag()?,
            "ARROWLEN" => st.arrow_length = arrow_length(v).map_err(|e| format!("{tok}: {e}"))?,
            "WATERSHEDS" | "WATERSHED" => st.watersheds = flag()?,
            "CUTFILLCOLOR" | "CUTFILLCOLORS" => {
                use civil_engine::surface::{AnalysisKind, CutFillColors};
                let colors = match v.to_ascii_lowercase().as_str() {
                    "ranges" | "range" | "shaded" => CutFillColors::Ranges,
                    "two" | "2" | "plain" => CutFillColors::Two,
                    _ => return Err(format!("{tok}: use ranges or two")),
                };
                match &mut st.analysis {
                    Some(a) if a.kind == AnalysisKind::CutFill => a.cut_fill_colors = colors,
                    _ => return Err("CUTFILLCOLOR needs the cut/fill analysis: add ANALYSIS=cutfill first.".into()),
                }
            }
            "DEPTHLABELS" | "DEPTHLABEL" => {
                let on = flag()?;
                if on && !volume {
                    return Err("DEPTHLABELS=on needs a volume surface (RD_SURFVOLTIN or RD_SURFVOLGRID): its elevations are the cut and fill depths.".into());
                }
                st.depth_labels = on;
            }
            "DEPTHGRID" => {
                st.depth_grid = if v.eq_ignore_ascii_case("auto") || v.is_empty() {
                    None
                } else {
                    Some(v.trim().parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("{tok}: needs a step above 0 m, or auto"))?)
                };
            }
            "BREAKS" => {
                let breaks = if v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("none") {
                    None
                } else {
                    let b = v
                        .split(',')
                        .map(|t| t.trim().parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{tok}: '{}' is not a number", t.trim())))
                        .collect::<Result<Vec<_>, _>>()?;
                    civil_engine::surface::check_breaks(&b).map_err(|e| format!("{tok}: {e}"))?;
                    if b.len() > 63 {
                        return Err(format!("{tok}: at most 63 values (64 ranges)"));
                    }
                    Some(b)
                };
                match &mut st.analysis {
                    // A direction is an azimuth: a break off the circle
                    // would only make an empty range.
                    Some(a) if a.kind == civil_engine::surface::AnalysisKind::Direction && breaks.as_ref().is_some_and(|b| b.iter().any(|x| !(0.0..=360.0).contains(x))) => {
                        return Err(format!("{tok}: direction breaks are azimuths in degrees, from 0 to 360"));
                    }
                    Some(a) => a.breaks = breaks,
                    None => return Err("BREAKS needs an analysis: add ANALYSIS=elevation, slope, direction or cutfill first.".into()),
                }
            }
            _ => return Err(format!("Unknown option '{k}' (MINOR, MAJOR, CONTOURS, TRIANGLES, POINTS, BOUNDARY, LABELS, ANALYSIS, RANGES, BREAKS, BANDS, CONTOURCOLOR, CUTFILLCOLOR, USERCONTOURS, SLOPEARROWS, ARROWLEN, WATERSHEDS, DEPTHLABELS, DEPTHGRID)")),
        }
    }
    if st.depth_labels {
        if let Some(extent) = limits.extent {
            use civil_engine::surface::{depth_label_auto_step, depth_label_count, DEPTH_LABEL_CAP};
            let step = st.depth_grid.unwrap_or_else(|| depth_label_auto_step(extent));
            let count = depth_label_count(extent, step);
            if count > DEPTH_LABEL_CAP {
                return Err(format!("DEPTHGRID={step} gives a grid of {count} points on this surface, over the {DEPTH_LABEL_CAP} allowed; use DEPTHGRID={} or more (DEPTHGRID=auto picks it).", depth_label_auto_step(extent)));
            }
        }
    }
    if st.points && limits.points > draw::SURFACE_POINTS_CAP {
        return Err(format!("POINTS=on: this surface has {} points, over the {} that can be drawn; use a smaller surface (fewer points, or a boundary round the part you need).", limits.points, draw::SURFACE_POINTS_CAP));
    }
    if st.bands && !matches!(&st.analysis, Some(a) if a.kind.by_elevation()) {
        return Err("BANDS=on needs an elevation analysis (or ANALYSIS=cutfill on a volume surface): add ANALYSIS=elevation first (BANDS=off to turn banding off).".into());
    }
    if st.contour_color == civil_engine::surface::ContourColor::Range && !matches!(&st.analysis, Some(a) if a.kind.by_elevation()) {
        return Err("CONTOURCOLOR=range needs an elevation analysis (or ANALYSIS=cutfill on a volume surface): add ANALYSIS=elevation first (CONTOURCOLOR=layer to turn range colours off).".into());
    }
    if st.contours && st.minor_interval > 0.0 {
        let (lo, hi) = z_range;
        if (hi - lo) / st.minor_interval > 2000.0 {
            return Err(format!("A {} m contour interval gives over 2000 levels on this surface.", st.minor_interval));
        }
    }
    Ok(())
}

/// `RD_SURFSTYLE <name> [MINOR=<m>] [MAJOR=<m>] [CONTOURS=on|off]
/// [TRIANGLES=on|off] [POINTS=on|off] [BOUNDARY=on|off] [LABELS=on|off]
/// [ANALYSIS=elevation|slope|direction|off] [RANGES=<n>]
/// [BREAKS=<v1>,<v2>,…|off] [BANDS=on|off] [CONTOURCOLOR=layer|range]
/// [USERCONTOURS=<z1>,<z2>,…|off] [SLOPEARROWS=on|off] [ARROWLEN=<m>]
/// [WATERSHEDS=on|off] [CUTFILLCOLOR=ranges|two] [DEPTHLABELS=on|off]
/// [DEPTHGRID=<m>|auto]`:
/// how a surface is drawn (a Civil 3D surface style); redraws it.
/// CUTFILLCOLOR=two colours a cut/fill analysis in plain red (all cut)
/// and green (all fill), split at zero; DEPTHLABELS draws `C0.35` /
/// `F0.20` depth labels on a DEPTHGRID grid over a volume surface on
/// `C-TOPO-DPTH` (at most 2000; `auto` aims at about 300). BREAKS
/// gives user-defined ranges for the current analysis (n values, n + 1
/// ranges), overriding RANGES; changing the analysis kind drops them.
/// BANDS fills each range's clipped pieces with solid hatches on
/// `C-TOPO-BAND` instead of colouring whole triangles, and needs an
/// elevation analysis. CONTOURCOLOR=range colours each contour by the
/// range holding its elevation (the upper range on a bound), still on
/// `C-TOPO-MAJR`/`C-TOPO-MINR`, and needs an elevation analysis too.
/// USERCONTOURS draws contours at the given elevations on `C-TOPO-USER`
/// (whatever CONTOURS says), replacing a regular one at the same z.
/// SLOPEARROWS draws a downhill arrow ARROWLEN long (5 m) at each sloped
/// triangle's centroid on `C-TOPO-ARRW`. WATERSHEDS draws the divides
/// between drainage basins on `C-TOPO-WSHD` and where each basin drains on
/// `C-TOPO-WOUT`, and lists the basins by kind. POINTS draws a point
/// entity at each TIN vertex on `C-TOPO-PNTS` (at most 250 000). No
/// options shows it, with the analysis legend.
pub fn surf_style(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let (mut name, mut opts) = (Vec::new(), Vec::new());
        for tok in args.split_whitespace() {
            if tok.contains('=') { opts.push(tok) } else { name.push(tok) }
        }
        let p = project::current(host)?;
        if args.trim().is_empty() {
            // Bare, with surfaces: the dialog. With none, p.surface says so.
            let all: Vec<SurfStyleChoice> = p.surfaces().into_iter().map(|s| (s.name.clone(), s.style.clone(), StyleLimits::of(&s))).collect();
            if !all.is_empty() {
                host.start_interactive(crate::commands::polished(Box::new(SurfStyleDialog::new(all))));
                return Ok(());
            }
        }
        let mut s = p.surface(&name.join(" "))?;
        let before = s.style.clone();
        let limits = StyleLimits::of(&s);
        apply_style(&mut s.style, &opts, &limits)?;
        let st = &s.style;
        let onoff = |b: bool| if b { "on" } else { "off" };
        let contour_color = match st.contour_color {
            civil_engine::surface::ContourColor::Layer => "layer",
            civil_engine::surface::ContourColor::Range => "range",
        };
        let user = if st.user_contours.is_empty() { "off".to_string() } else { st.user_contours.iter().map(|z| z.to_string()).collect::<Vec<_>>().join(",") };
        host.push_output(&format!(
            "  {}: MINOR={} MAJOR={} CONTOURS={} TRIANGLES={} POINTS={} BOUNDARY={} LABELS={} BANDS={} CONTOURCOLOR={} USERCONTOURS={} SLOPEARROWS={} ARROWLEN={} WATERSHEDS={} DEPTHLABELS={} DEPTHGRID={}",
            s.name,
            st.minor_interval,
            st.major_interval,
            onoff(st.contours),
            onoff(st.triangles),
            onoff(st.points),
            onoff(st.boundary),
            onoff(st.labels),
            onoff(st.bands),
            contour_color,
            user,
            onoff(st.slope_arrows),
            st.arrow_length,
            onoff(st.watersheds),
            onoff(st.depth_labels),
            st.depth_grid.map_or("auto".to_string(), |g| g.to_string()),
        ));
        if st.depth_labels {
            // What the grid gives: the step used and how many labels.
            let step = draw::depth_grid_step(&s.tin, st);
            let labels = s.tin.depth_labels(step);
            let (cut, fill) = labels.iter().fold((0, 0), |(c, f), l| if l.is_cut() { (c + 1, f) } else { (c, f + 1) });
            host.push_output(&format!("  Depth labels every {step} m{}: {cut} cut (C, red), {fill} fill (F, green); depths under 0.005 m skipped.", if st.depth_grid.is_none() { " (auto)" } else { "" }));
        }
        if let Some(a) = &st.analysis {
            // The legend (Civil 3D's analysis table), on the command line.
            let (idx, bounds) = s.tin.analysis(a);
            let unit = match a.kind {
                civil_engine::surface::AnalysisKind::Elevation => "",
                civil_engine::surface::AnalysisKind::Slope => " %",
                civil_engine::surface::AnalysisKind::Direction => "°",
                civil_engine::surface::AnalysisKind::CutFill => " m",
            };
            let colors = if a.two_tone() { " CUTFILLCOLOR=two" } else { "" };
            match &a.breaks {
                Some(b) => host.push_output(&format!("  ANALYSIS={:?} BREAKS={}{colors}", a.kind, b.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(","))),
                None => host.push_output(&format!("  ANALYSIS={:?} RANGES={}{colors}", a.kind, a.ranges)),
            }
            for (k, &(lo, hi)) in bounds.iter().enumerate() {
                let (r, g, b) = draw::range_color(a, &bounds, k);
                let count = idx.iter().filter(|&&i| i == Some(k)).count();
                // A cut/fill range reads as a depth ("Cut 0.50–1.00 m"; two
                // colours: "Cut (to 1.00 m)").
                let span = match a.kind {
                    civil_engine::surface::AnalysisKind::CutFill if a.two_tone() => civil_engine::surface::two_tone_label(lo, hi),
                    civil_engine::surface::AnalysisKind::CutFill => civil_engine::surface::cut_fill_label(lo, hi),
                    _ => format!("{lo:.2} to {hi:.2}{unit}"),
                };
                host.push_output(&format!("    {}: {span}  colour #{r:02X}{g:02X}{b:02X}  {count} triangles", k + 1));
            }
            let flat = idx.iter().filter(|i| i.is_none()).count();
            if flat > 0 {
                // Flat triangles have no direction; a slope is missing only
                // on a vertical triangle (no plan area).
                let what = match a.kind {
                    civil_engine::surface::AnalysisKind::Direction => "flat (no direction)",
                    civil_engine::surface::AnalysisKind::Slope => "no slope (a vertical triangle)",
                    civil_engine::surface::AnalysisKind::Elevation | civil_engine::surface::AnalysisKind::CutFill => "no value",
                };
                host.push_output(&format!("    {what}: {flat} triangles, grey"));
            }
        }
        if let Some([n, e]) = st.legend {
            host.push_output(&name_the_buttons(&format!("  Legend table at N {n:.3} E {e:.3}{} (RD_SURFLEGEND)", if st.analysis.is_none() { ", hidden: no analysis" } else { "" })));
        }
        if s.style == before {
            return Ok(());
        }
        p.save_surface(&s)?;
        host.push_undo(&undo_cmd("RD_SURFSTYLE"));
        draw_surface(host, &p, &s);
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!("Civil-OCS: restyled surface '{}'.", s.name));
        Ok(())
    });
}

/// A surface the `RD_SURFSTYLE` dialog can choose: its name, stored style
/// and what the style is checked against ([`StyleLimits`]).
type SurfStyleChoice = (String, civil_engine::surface::SurfaceStyle, StyleLimits);

const SURF_ANALYSIS: [&str; 5] = ["off", "elevation", "slope", "direction", "cutfill"];
const CONTOUR_COLOR: [&str; 2] = ["layer", "range"];
const CUT_FILL_COLOR: [&str; 2] = ["ranges", "two"];

/// The values the `RD_SURFSTYLE` dialog shows, as typed.
#[derive(Debug, Clone, PartialEq)]
struct SurfStyleForm {
    minor: String,
    major: String,
    contours: bool,
    triangles: bool,
    points: bool,
    boundary: bool,
    labels: bool,
    /// Index into [`SURF_ANALYSIS`].
    analysis: usize,
    ranges: String,
    /// Blank: no breaks (equal ranges).
    breaks: String,
    bands: bool,
    /// Index into [`CONTOUR_COLOR`].
    contour_color: usize,
    /// Blank: no user contours.
    user: String,
    arrows: bool,
    arrow_len: String,
    watersheds: bool,
    /// Index into [`CUT_FILL_COLOR`]; shown for every surface, sent only
    /// with the cut/fill analysis.
    cut_fill_color: usize,
    depth_labels: bool,
    /// Blank: the automatic step.
    depth_grid: String,
}

impl SurfStyleForm {
    fn of(st: &civil_engine::surface::SurfaceStyle) -> Self {
        use civil_engine::surface::{AnalysisKind, ContourColor};
        let list = |v: &[f64]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(",");
        let a = st.analysis.as_ref();
        Self {
            minor: st.minor_interval.to_string(),
            major: st.major_interval.to_string(),
            contours: st.contours,
            triangles: st.triangles,
            points: st.points,
            boundary: st.boundary,
            labels: st.labels,
            analysis: match a.map(|a| a.kind) {
                None => 0,
                Some(AnalysisKind::Elevation) => 1,
                Some(AnalysisKind::Slope) => 2,
                Some(AnalysisKind::Direction) => 3,
                Some(AnalysisKind::CutFill) => 4,
            },
            ranges: a.map_or(5, |a| a.ranges).to_string(),
            breaks: a.and_then(|a| a.breaks.as_deref()).map_or(String::new(), list),
            bands: st.bands,
            contour_color: usize::from(st.contour_color == ContourColor::Range),
            user: list(&st.user_contours),
            arrows: st.slope_arrows,
            arrow_len: st.arrow_length.to_string(),
            watersheds: st.watersheds,
            cut_fill_color: usize::from(a.is_some_and(|a| a.two_tone())),
            depth_labels: st.depth_labels,
            depth_grid: st.depth_grid.map_or(String::new(), |g| g.to_string()),
        }
    }

    /// The `KEY=value` words for these values. Spaces are dropped (a list
    /// typed as "100, 105" is one word). With the analysis off, RANGES is
    /// left out and BREAKS only when given (so the command refuses it).
    fn opts(&self) -> Vec<String> {
        let w = |t: &str| t.split_whitespace().collect::<String>();
        let on = |b: bool| if b { "on" } else { "off" };
        let blank_off = |t: &str| if w(t).is_empty() { "off".to_string() } else { w(t) };
        let mut o = vec![
            format!("MINOR={}", w(&self.minor)),
            format!("MAJOR={}", w(&self.major)),
            format!("CONTOURS={}", on(self.contours)),
            format!("TRIANGLES={}", on(self.triangles)),
            format!("POINTS={}", on(self.points)),
            format!("BOUNDARY={}", on(self.boundary)),
            format!("LABELS={}", on(self.labels)),
            format!("ANALYSIS={}", SURF_ANALYSIS[self.analysis]),
        ];
        if self.analysis > 0 {
            o.push(format!("RANGES={}", w(&self.ranges)));
            o.push(format!("BREAKS={}", blank_off(&self.breaks)));
        } else if !w(&self.breaks).is_empty() {
            o.push(format!("BREAKS={}", w(&self.breaks)));
        }
        if SURF_ANALYSIS[self.analysis] == "cutfill" {
            o.push(format!("CUTFILLCOLOR={}", CUT_FILL_COLOR[self.cut_fill_color]));
        }
        o.extend([
            format!("BANDS={}", on(self.bands)),
            format!("CONTOURCOLOR={}", CONTOUR_COLOR[self.contour_color]),
            format!("USERCONTOURS={}", blank_off(&self.user)),
            format!("SLOPEARROWS={}", on(self.arrows)),
            format!("ARROWLEN={}", w(&self.arrow_len)),
            format!("WATERSHEDS={}", on(self.watersheds)),
            format!("DEPTHLABELS={}", on(self.depth_labels)),
            format!("DEPTHGRID={}", if w(&self.depth_grid).is_empty() { "auto".to_string() } else { w(&self.depth_grid) }),
        ]);
        o
    }
}

/// The bare `RD_SURFSTYLE` dialog, in two steps like `RD_POINTSTYLE`'s (a
/// dialog can't refill itself when a choice changes): the surface (skipped
/// with only one), then its style, filled from what is stored. OK checks the
/// values on a copy of the stored style, as the command would, and
/// dispatches the full typed form; a refusal reopens the style step with
/// the error and the values as given. Cancel at either step changes nothing.
struct SurfStyleDialog {
    surfaces: Vec<SurfStyleChoice>,
    /// The surface picked; `None` while the surface step shows.
    surface: Option<usize>,
    form: SurfStyleForm,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
}

impl SurfStyleDialog {
    fn new(surfaces: Vec<SurfStyleChoice>) -> Self {
        let form = SurfStyleForm::of(&Default::default());
        let mut d = Self { surfaces, surface: None, form, error: None, closed: false };
        if d.surfaces.len() == 1 {
            d.pick(0);
        }
        d
    }

    fn pick(&mut self, i: usize) {
        self.surface = Some(i);
        self.form = SurfStyleForm::of(&self.surfaces[i].1);
    }

    fn dialog(&self) -> DialogDef {
        let choice = |id: &str, label: &str, options: &[&str], i: usize| DialogControl::Choice { id: id.into(), label: label.into(), options: options.iter().map(|s| s.to_string()).collect(), default_index: i };
        let Some(i) = self.surface else {
            let names: Vec<&str> = self.surfaces.iter().map(|s| s.0.as_str()).collect();
            return DialogDef::new("Surface Style")
                .width(400.0)
                .with_control(DialogControl::InfoText { text: "Pick the surface whose style to set.".into(), align_h: None })
                .with_control(choice("surface", "Surface:", &names, 0))
                .submit_label("Next");
        };
        let f = &self.form;
        let text = |id: &str, label: &str, v: &str| DialogControl::Text { id: id.into(), label: label.into(), default: v.into() };
        let check = |id: &str, label: &str, on: bool| DialogControl::Checkbox { id: id.into(), label: label.into(), default: on };
        let mut d = DialogDef::new("Surface Style").width(460.0);
        if let Some(e) = &self.error {
            // In the dialog's words (hunt 4: `ANALYSIS=cutfill needs a
            // volume surface (RD_SURFVOLTIN or RD_SURFVOLGRID)` named the
            // typed keys, and kept the commands as brackets after a key).
            let e = super::common::plain_refusal(
                e,
                &[
                    ("ANALYSIS=cutfill", "The cutfill analysis"),
                    ("ANALYSIS=elevation", "the elevation analysis"),
                    ("CONTOURCOLOR=range", "Contour colour 'range'"),
                    ("CONTOURCOLOR=layer", "contour colour 'layer'"),
                    ("CUTFILLCOLOR=two", "Cut/fill colours 'two'"),
                    ("BANDS=on", "Bands"),
                    ("DEPTHLABELS=on", "Depth labels"),
                    ("ANALYSIS", "Analysis"),
                    ("CONTOURCOLOR", "Contour colour"),
                    ("CUTFILLCOLOR", "Cut/fill colours"),
                    ("MINOR", "Minor interval"),
                    ("MAJOR", "Major interval"),
                    ("RANGES", "Ranges"),
                    ("BREAKS", "Breaks"),
                ],
            );
            d = d.with_control(DialogControl::InfoText { text: format!("Not set: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: format!(
                "Surface '{}'. Lists are comma separated; blank breaks: equal ranges; blank user contours: none. Bands and range-coloured contours need an elevation (or cut/fill) analysis; cut/fill and depth labels are for volume surfaces{}.",
                self.surfaces[i].0,
                if self.surfaces[i].2.volume {
                    " (this is one: ranges shade cut in reds and fill in blues, zero always a break; two colours is plain red cut, green fill; depth labels are C/F numbers on a grid, blank step: automatic)"
                } else {
                    " only"
                }
            ),
            align_h: None,
        })
        .with_control(text("minor", "Minor interval (m):", &f.minor))
        .with_control(text("major", "Major interval (m):", &f.major))
        .with_control(check("contours", "Draw contours", f.contours))
        .with_control(check("triangles", "Draw triangles", f.triangles))
        .with_control(check("points", "Draw points (TIN vertices)", f.points))
        .with_control(check("boundary", "Draw the boundary", f.boundary))
        .with_control(check("labels", "Label major contours", f.labels))
        .with_control(choice("analysis", "Analysis:", &SURF_ANALYSIS, f.analysis))
        .with_control(text("ranges", "Ranges (1 to 64):", &f.ranges))
        .with_control(text("breaks", "Breaks (v1,v2,…):", &f.breaks))
        .with_control(check("bands", "Elevation bands (hatches)", f.bands))
        .with_control(choice("contourcolor", "Contour colour:", &CONTOUR_COLOR, f.contour_color))
        .with_control(text("usercontours", "User contours (z1,z2,…):", &f.user))
        .with_control(check("slopearrows", "Slope arrows", f.arrows))
        .with_control(text("arrowlen", "Arrow length (m):", &f.arrow_len))
        .with_control(check("watersheds", "Watersheds", f.watersheds))
        .with_control(choice("cutfillcolor", "Cut/fill colours:", &CUT_FILL_COLOR, f.cut_fill_color))
        .with_control(check("depthlabels", "Depth labels (C/F numbers on a grid)", f.depth_labels))
        .with_control(text("depthgrid", "Depth label grid (m, blank: auto):", &f.depth_grid))
        .submit_label("Apply")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, i: usize, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let f = &mut self.form;
        let text = |id: &str, was: &str| match values.get(id) {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            Some(DialogValue::Number(v)) => v.to_string(),
            _ => was.to_owned(),
        };
        let check = |id: &str, was: bool| match values.get(id) {
            Some(DialogValue::Bool(b)) => *b,
            _ => was,
        };
        let choice = |id: &str, n: usize, was: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => *index,
            _ => was,
        };
        *f = SurfStyleForm {
            minor: text("minor", &f.minor),
            major: text("major", &f.major),
            contours: check("contours", f.contours),
            triangles: check("triangles", f.triangles),
            points: check("points", f.points),
            boundary: check("boundary", f.boundary),
            labels: check("labels", f.labels),
            analysis: choice("analysis", SURF_ANALYSIS.len(), f.analysis),
            ranges: text("ranges", &f.ranges),
            breaks: text("breaks", &f.breaks),
            bands: check("bands", f.bands),
            contour_color: choice("contourcolor", CONTOUR_COLOR.len(), f.contour_color),
            user: text("usercontours", &f.user),
            arrows: check("slopearrows", f.arrows),
            arrow_len: text("arrowlen", &f.arrow_len),
            watersheds: check("watersheds", f.watersheds),
            cut_fill_color: choice("cutfillcolor", CUT_FILL_COLOR.len(), f.cut_fill_color),
            depth_labels: check("depthlabels", f.depth_labels),
            depth_grid: text("depthgrid", &f.depth_grid),
        };
        let (name, stored, limits) = &self.surfaces[i];
        // RD_SURFSTYLE reads every token holding = as an option, so a
        // surface name with one can't ride the line.
        if let Some(e) = rest_name_refusal("surface", name) {
            return Err(e);
        }
        // As the typed form: another analysis kind drops the stored breaks
        // (they are in other units), unless they were edited here.
        let was = SurfStyleForm::of(stored);
        if f.analysis != was.analysis && f.breaks == was.breaks {
            f.breaks.clear();
        }
        let opts = f.opts();
        let mut st = stored.clone();
        apply_style(&mut st, &opts.iter().map(String::as_str).collect::<Vec<_>>(), limits)?;
        Ok(format!("RD_SURFSTYLE {name} {}", opts.join(" ")))
    }
}

impl InteractiveCommand for SurfStyleDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SURFSTYLE  {e}. Fix the values:"),
            None => "RD_SURFSTYLE  Surface style:".into(),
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
        let Some(i) = self.surface else {
            let i = match values.get("surface") {
                Some(DialogValue::Choice { index, .. }) if *index < self.surfaces.len() => *index,
                _ => 0,
            };
            self.pick(i);
            return CommandStep::NeedPoint;
        };
        match self.take(i, &values) {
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

/// The length of `ARROWLEN=<m>`: a finite number above zero.
fn arrow_length(v: &str) -> Result<f64, String> {
    v.trim().parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| "needs a length above 0 m".to_string())
}

/// The elevations of `USERCONTOURS=<z1>,<z2>,…|off`: finite numbers,
/// sorted, duplicates dropped; `off` (or `none`) clears them.
fn user_contours(v: &str) -> Result<Vec<f64>, String> {
    if v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("none") {
        return Ok(Vec::new());
    }
    let mut z = v
        .split(',')
        .map(|t| t.trim().parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("'{}' is not a number", t.trim())))
        .collect::<Result<Vec<_>, _>>()?;
    z.sort_by(f64::total_cmp);
    z.dedup();
    Ok(z)
}

/// `args` as `RD_SURFLEGEND` reads them: the surface (its name, or
/// `#<handle>` for a picked one), and AT: absent to pick the corner,
/// `Some(None)` for `off`, `Some(Some([n, e]))` to place it. Shared with
/// [`SurfLegendDialog`], so its line reads back as the typed form does.
#[derive(Debug, PartialEq)]
struct SurfLegendArgs {
    /// The words naming the surface (empty when none was given).
    name: String,
    hex: Option<String>,
    at: Option<Option<[f64; 2]>>,
}

fn surf_legend_args(args: &str) -> Result<SurfLegendArgs, String> {
    let usage = "RD_SURFLEGEND [surface] [AT=<x>,<y>|off]";
    let (opts, hex, name) = split_args(args);
    // None: pick it; Some(None): remove the legend.
    let mut at: Option<Option<[f64; 2]>> = None;
    for (k, v) in &opts {
        match k.as_str() {
            "AT" if v.eq_ignore_ascii_case("off") => at = Some(None),
            // Typed x,y (easting first, as every typed AT=); a picked point
            // comes back as AT=<x>:<y>. Kept as (northing, easting).
            "AT" => at = Some(Some(at_ne(v)?)),
            _ => return Err(format!("Unknown option '{k}'. {usage}")),
        }
    }
    Ok(SurfLegendArgs { name, hex, at })
}

/// `RD_SURFLEGEND [surface] [AT=<x>,<y>|off]`: draw the surface's analysis
/// legend table (Civil 3D's Add Legend Table) with its upper-left corner at
/// AT, on `C-SURF-LEGD`: per range a colour swatch, minimum, maximum, plan
/// area and % of the surface. Kept in the surface style and redrawn with the
/// surface, values updated; `AT=off` removes it. With no AT, pick the corner.
/// Bare, with a project open, [`SurfLegendDialog`] asks for the surface, the
/// action and the corner; with no surfaces it says so.
pub fn surf_legend(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match SurfLegendDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
            };
        }
        let a = surf_legend_args(args)?;
        let p = project::current(host)?;
        let Some(at) = a.at else {
            // Pick the corner (and the surface first when it isn't clear which).
            if a.hex.is_none() && a.name.is_empty() && p.surfaces().len() > 1 {
                let mut pick = PickAlignmentThenPoint::new("RD_SURFLEGEND", String::new(), "Pick the upper-left corner of the legend:", false);
                pick.object = "a surface (a contour or its boundary)";
                host.start_interactive(crate::commands::polished(Box::new(pick)));
            } else {
                let target = match &a.hex {
                    Some(h) => format!("#{h}"),
                    None => a.name.clone(),
                };
                host.start_interactive(crate::commands::polished(Box::new(PickLegendCorner { target })));
            }
            return Ok(());
        };
        let mut s = match &a.hex {
            Some(h) => p.surface_stored(&picked_surface(host, h)?)?,
            None => p.surface(&a.name)?,
        };
        if at.is_some() && s.style.analysis.is_none() {
            return Err(format!("Surface '{}' has no analysis; set one first with RD_SURFSTYLE {} ANALYSIS=elevation|slope|direction.", s.name, s.name));
        }
        if at.is_none() && s.style.legend.is_none() {
            return Err(format!("Surface '{}' has no legend.", s.name));
        }
        s.style.legend = at;
        p.save_surface(&s)?;
        host.push_undo(&undo_cmd("RD_SURFLEGEND"));
        draw_surface(host, &p, &s);
        host.bump_geometry();
        host.set_dirty();
        match at {
            Some([n, e]) => host.push_info(&format!("Civil-OCS: drew the legend of '{}' at N {n:.3} E {e:.3}.", s.name)),
            None => host.push_info(&format!("Civil-OCS: removed the legend of '{}'.", s.name)),
        }
        Ok(())
    });
}

/// RD_SURFLEGEND's corner pick, for a surface already known.
struct PickLegendCorner {
    /// The surface: its name, `#<handle>`, or empty for the only one.
    target: String,
}

impl InteractiveCommand for PickLegendCorner {
    fn prompt(&self) -> String {
        "RD_SURFLEGEND  Pick the upper-left corner of the legend:".into()
    }
    /// The corner mark follows the cursor: where the click will put it.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::frame(pt, None, None, true)
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        CommandStep::Dispatch(format!("RD_SURFLEGEND {} {}", at_token(pt), self.target).trim_end().to_owned())
    }
}

/// The three actions [`SurfLegendDialog`] offers.
const LEGEND_ACTIONS: [&str; 3] = ["Place by click", "Place at a location", "Remove"];

/// A surface as [`SurfLegendDialog`] lists it: its analysis kind, if any,
/// and whether a legend corner is stored.
#[derive(Debug, Clone, PartialEq)]
struct LegendSurface {
    name: String,
    analysis: Option<civil_engine::surface::AnalysisKind>,
    legend: bool,
}

impl LegendSurface {
    fn label(&self) -> String {
        let kind = |k: civil_engine::surface::AnalysisKind| match k {
            civil_engine::surface::AnalysisKind::Elevation => "elevation",
            civil_engine::surface::AnalysisKind::Slope => "slope",
            civil_engine::surface::AnalysisKind::Direction => "direction",
            civil_engine::surface::AnalysisKind::CutFill => "cut/fill",
        };
        format!(
            "{} (analysis: {}; legend: {})",
            self.name,
            self.analysis.map_or("none", kind),
            if self.legend { "yes" } else { "no" }
        )
    }
}

/// Where [`SurfLegendDialog`] is: showing the dialog, picking the corner
/// after an OK that asked for one, or dispatched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LegendStage {
    Form,
    Pick,
    Done,
}

/// What OK does with the values: dispatch the typed line now, or keep it
/// (without AT) for the dispatch after the corner is picked.
enum LegendOk {
    Dispatch(String),
    Pick(String),
}

/// The bare `RD_SURFLEGEND` dialog: the surface (its analysis and legend
/// shown), the action (place by click, place at AT, off) and AT. OK checks
/// the values as the typed form would. Place by click takes the corner here,
/// not by a Dispatch into `start_interactive` (whose Enter the host would
/// cancel), then dispatches once with `AT=`; Enter at the corner cancels, as
/// at any point prompt. A refusal reopens the dialog with the message and
/// the values as given. Cancel changes nothing.
struct SurfLegendDialog {
    surfaces: Vec<LegendSurface>,
    /// For the full check on OK (`None` in tests: the listed statuses).
    project: Option<Project>,
    /// `surfaces[surface]`.
    surface: usize,
    /// `LEGEND_ACTIONS[action]`.
    action: usize,
    /// The AT field's text (used by "Place at AT").
    at: String,
    error: Option<String>,
    stage: LegendStage,
    /// The typed line after OK, for the pick's dispatch.
    rest: String,
}

impl SurfLegendDialog {
    fn new(surfaces: Vec<LegendSurface>) -> Self {
        Self { surfaces, project: None, surface: 0, action: 0, at: String::new(), error: None, stage: LegendStage::Form, rest: String::new() }
    }

    /// `None` when the project has no surfaces.
    fn from_project(p: &Project) -> Option<Self> {
        let surfaces: Vec<LegendSurface> = p
            .surfaces()
            .into_iter()
            .map(|s| LegendSurface { name: s.name, analysis: s.style.analysis.as_ref().map(|a| a.kind), legend: s.style.legend.is_some() })
            .collect();
        if surfaces.is_empty() {
            return None;
        }
        let mut d = Self::new(surfaces);
        d.project = Some(Project { name: p.name.clone(), dir: p.dir.clone() });
        Some(d)
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Analysis Legend").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Draws the surface's analysis legend table, or removes it. The table is redrawn with the surface; it needs an analysis in the surface's style.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice {
            id: "surface".into(),
            label: "Surface:".into(),
            options: self.surfaces.iter().map(LegendSurface::label).collect(),
            default_index: self.surface,
        })
        .with_control(DialogControl::Choice {
            id: "action".into(),
            label: "Action:".into(),
            options: LEGEND_ACTIONS.iter().map(|s| s.to_string()).collect(),
            default_index: self.action,
        })
        .with_control(DialogControl::Text { id: "at".into(), label: "Location (x,y: easting,northing):".into(), default: self.at.clone() })
        .submit_label("Apply")
    }

    /// Keep the submitted values, then what OK does with them, or why the
    /// typed form would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<LegendOk, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("AT", "Location")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<LegendOk, String> {
        let choice = |id: &str, n: usize, was: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => *index,
            _ => was,
        };
        self.surface = choice("surface", self.surfaces.len(), self.surface);
        self.action = choice("action", LEGEND_ACTIONS.len(), self.action);
        if let Some(DialogValue::Text(t)) = values.get("at") {
            self.at = t.trim().to_owned();
        }
        let s = self.surfaces[self.surface].clone();
        // The typed line carries the surface as words.
        let words = s.name.split_whitespace().collect::<Vec<_>>().join(" ");
        if s.name.is_empty() || words != s.name || s.name.contains(['=', '#']) {
            return Err(format!("'{}': the typed line can't carry this surface's name (single spaces, no = or #)", s.name));
        }
        // The statuses shown, or the stored surface when there is a project
        // (as if its analysis or legend changed while the dialog was open).
        let (has_analysis, has_legend) = match &self.project {
            Some(p) => {
                let stored = p.surface_stored(&s.name)?;
                (stored.style.analysis.is_some(), stored.style.legend.is_some())
            }
            None => (s.analysis.is_some(), s.legend),
        };
        let line = match self.action {
            1 => format!("RD_SURFLEGEND AT={} {}", self.at, s.name),
            2 => format!("RD_SURFLEGEND AT=off {}", s.name),
            _ => format!("RD_SURFLEGEND {}", s.name),
        };
        // The typed parser's own reading of the line, which is what dispatch
        // will run: the same surface, and the action given.
        let read = surf_legend_args(line.strip_prefix("RD_SURFLEGEND ").unwrap())?;
        if read.hex.is_some() || read.name != s.name {
            return Err(format!("'{}': the typed line would read the surface differently", s.name));
        }
        match self.action {
            1 => {
                if !matches!(read.at, Some(Some(_))) {
                    return Err(format!("AT='{}': give x,y (to remove the legend, choose Remove)", self.at));
                }
                if !has_analysis {
                    return Err(format!(
                        "Surface '{}' has no analysis; set one first with RD_SURFSTYLE {} ANALYSIS=elevation|slope|direction.",
                        s.name, s.name
                    ));
                }
                Ok(LegendOk::Dispatch(line))
            }
            2 => {
                if !has_legend {
                    return Err(format!("Surface '{}' has no legend.", s.name));
                }
                Ok(LegendOk::Dispatch(line))
            }
            _ => {
                if !has_analysis {
                    return Err(format!(
                        "Surface '{}' has no analysis; set one first with RD_SURFSTYLE {} ANALYSIS=elevation|slope|direction.",
                        s.name, s.name
                    ));
                }
                Ok(LegendOk::Pick(line))
            }
        }
    }
}

impl InteractiveCommand for SurfLegendDialog {
    fn prompt(&self) -> String {
        match self.stage {
            LegendStage::Form => match &self.error {
                Some(e) => format!("RD_SURFLEGEND  {e}. Fix the values:"),
                None => "RD_SURFLEGEND  Analysis legend:".into(),
            },
            LegendStage::Pick => "RD_SURFLEGEND  Pick the upper-left corner of the legend:".into(),
            LegendStage::Done => String::new(),
        }
    }
    /// After an OK that asks for the corner, the next click dispatches the
    /// typed line once with `AT=`; otherwise clicks do nothing.
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.stage {
            LegendStage::Pick => {
                self.stage = LegendStage::Done;
                CommandStep::Dispatch(format!("{} {}", self.rest, at_token(pt)))
            }
            _ => CommandStep::NeedPoint,
        }
    }
    /// At the corner pick the legend's corner mark follows the cursor.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        if self.stage != LegendStage::Pick {
            return Vec::new();
        }
        crate::station_pick::frame(pt, None, None, true)
    }
    /// Enter keeps the dialog while it is open; after an OK that asks for the
    /// corner it cancels the pick, as at any point prompt; it just ends after
    /// a dispatch.
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            LegendStage::Form => CommandStep::NeedPoint,
            LegendStage::Pick => CommandStep::Cancel,
            LegendStage::Done => CommandStep::Done,
        }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == LegendStage::Form).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = LegendStage::Done;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(LegendOk::Pick(rest)) => {
                // Keep the line and take the corner here: a Dispatch may not
                // lead into start_interactive, or the host's Enter cancels it.
                self.rest = rest;
                self.error = None;
                self.stage = LegendStage::Pick;
                CommandStep::NeedPoint
            }
            Ok(LegendOk::Dispatch(line)) => {
                self.stage = LegendStage::Done;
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

/// `RD_SURFELEV [name]`: pick points and read the surface elevation there
/// (Civil 3D's surface spot elevation, reported on the command line). With
/// no name, the project's only surface, or pick one in the drawing.
pub fn surf_elev(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let (opts, hex, rest) = split_args(args);
        if let Some((k, _)) = opts.iter().find(|(k, _)| k != "AT") {
            return Err(format!("Unknown option '{k}' (AT)"));
        }
        let s = if let Some(hex) = hex {
            p.surface_stored(&picked_surface(host, &hex)?)?
        } else if !rest.is_empty() {
            p.surface(&rest)?
        } else {
            let mut list = p.surfaces();
            match list.len() {
                0 => return Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
                1 => list.remove(0),
                _ => {
                    pick_first(host, "RD_SURFELEV", "a surface (a contour or its boundary)", PickSurfacePoints::new(String::new()));
                    return Ok(());
                }
            }
        };
        // Each click of the loop below comes back as one `AT=` line.
        if let Some((_, at)) = opts.iter().find(|(k, _)| k == "AT") {
            let pt = xy_point("AT", at)?;
            match s.tin.elevation_at(pt) {
                Some(z) => host.push_output(&format!("{}: elevation {z:.3} at N {:.3} E {:.3}", s.name, pt.n, pt.e)),
                None => {
                    // `AT=` is x,y here (what a click sends back), where
                    // the edit commands beside it take n,e. Hunt 3: the
                    // northing typed first read `point is outside the
                    // surface` and no more; it says where it looked, and
                    // that the other order is on the surface when it is.
                    let other = Point::new(pt.e, pt.n);
                    let swapped = if s.tin.elevation_at(other).is_some() { format!(" AT= takes x,y (easting first): AT={},{} is on it.", number_text(other.e), number_text(other.n)) } else { String::new() };
                    host.push_output(&format!("{}: N {:.3} E {:.3} is outside the surface.{swapped}", s.name, pt.n, pt.e));
                }
            }
            return Ok(());
        }
        host.start_interactive(crate::commands::polished(Box::new(PickSurfacePoints::new(s.name))));
        Ok(())
    });
}

/// A coordinate as it is typed back: no trailing zeros.
fn number_text(v: f64) -> String {
    let t = format!("{v:.3}");
    t.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Name of the surface a picked entity (hex handle) was drawn from.
pub(super) fn picked_surface(host: &dyn HostApi, hex: &str) -> Result<String, String> {
    let h = u64::from_str_radix(hex, 16).map_err(|_| format!("bad handle '{hex}'"))?;
    match Tag::picked(host, Handle::from(h)) {
        Some(t) if t.kind == "SURF" => Ok(t.name),
        _ => Err("That is not a surface drawn by Civil-OCS.".into()),
    }
}

/// Pick a drawn surface, then re-dispatch `<command> #<handle>`.
pub(super) struct PickSurface {
    pub(super) command: &'static str,
    /// Options to send back with the pick (e.g. `Z=12.5`).
    pub(super) args: String,
}

impl InteractiveCommand for PickSurface {
    fn prompt(&self) -> String {
        format!("{}  Select a surface (a contour or its boundary):", self.command)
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

/// RD_SURFELEV's clicks: one `AT=` line each, run at Enter.
pub(super) struct PickSurfacePoints {
    /// The surface on the lines: its name, or `#<handle>`.
    target: String,
    label: String,
    lines: Vec<String>,
    /// Where the clicks were, for their marks.
    marks: Vec<[f64; 3]>,
}

impl PickSurfacePoints {
    pub(super) fn new(name: String) -> Self {
        Self { label: name.clone(), target: name, lines: Vec::new(), marks: Vec::new() }
    }
}

impl PickTarget for PickSurfacePoints {
    fn set_target(&mut self, target: String) {
        self.target = target;
        self.label = "the selected surface".into();
    }
}

impl InteractiveCommand for PickSurfacePoints {
    fn prompt(&self) -> String {
        format!("RD_SURFELEV  {}: pick point {}{}, Enter to list them:", self.label, self.lines.len() + 1, crate::station_pick::take_back_hint(self.marks.len()))
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        // A click on the last mark takes that point back.
        if !crate::station_pick::took_back(&mut self.marks, &mut self.lines, pt) {
            self.lines.push(line(&["RD_SURFELEV", &at_token(pt), &self.target]));
            self.marks.push(pt);
        }
        CommandStep::NeedPoint
    }
    /// The points clicked so far (they are listed at Enter); the last one
    /// is red under the cursor: a click there takes it back.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::marks_with_take_back(&self.marks, pt)
    }
    fn on_enter(&mut self) -> CommandStep {
        dispatch_lines(&self.lines)
    }
}

/// The typed surface-edit arguments (`RD_SURFADDPT Z=<elev>`,
/// `RD_SURFDELPT`, `RD_SURFSWAP`, `RD_SURFDELLINE`), or a message. Shared
/// with [`SurfAddPtDialog`], so its line reads as the typed form does.
pub(crate) struct SurfEditArgs {
    pub(crate) z: Option<f64>,
    pub(crate) at: Option<Point>,
    pub(crate) handle: Option<u64>,
    pub(crate) name: String,
    /// The `Z=` option to carry through the picks.
    pub(crate) opts: String,
}

/// `args` as the surface edit commands read them.
pub(crate) fn surf_edit_args(cmd: &str, args: &str) -> Result<SurfEditArgs, String> {
    let (mut z, mut at, mut handle, mut name) = (None, None, None, Vec::new());
    for tok in args.split_whitespace() {
        if let Some(v) = tok.strip_prefix("Z=").or_else(|| tok.strip_prefix("z=")) {
            z = Some(v.parse::<f64>().ok().filter(|z| z.is_finite()).ok_or_else(|| format!("{tok}: needs a number"))?);
        } else if tok.starts_with("AT=") {
            at = parse_at(&format!("{tok} x"))?.map(|(p, _)| p);
        } else if let Some(h) = tok.strip_prefix('#') {
            handle = Some(u64::from_str_radix(h, 16).map_err(|_| format!("bad handle '{h}'"))?);
        } else {
            name.push(tok);
        }
    }
    if cmd == "RD_SURFADDPT" && z.is_none() {
        return Err("Give the new points' elevation: RD_SURFADDPT Z=<elevation> [surface]".into());
    }
    Ok(SurfEditArgs { opts: z.map(|z| format!("Z={z}")).unwrap_or_default(), z, at, handle, name: name.join(" ") })
}

/// The surface edit commands (Civil 3D's surface Edits):
/// `RD_SURFADDPT Z=<elev> [name]`, `RD_SURFDELPT [name]`,
/// `RD_SURFSWAP [name]`, `RD_SURFDELLINE [name]`. Each picks points in a
/// loop; every pick edits the surface, saves it (the edit is kept in its
/// definition and replayed on rebuild) and redraws it.
pub fn surf_edit(host: &mut dyn HostApi, cmd: &'static str, args: &str) {
    use civil_engine::surface::SurfaceEdit;
    report(host, |host| {
        let a = surf_edit_args(cmd, args)?;
        let p = project::current(host)?;
        let name = if let Some(h) = a.handle {
            p.surface_stored(&picked_surface(host, &format!("{h:X}"))?)?.name
        } else if !a.name.is_empty() {
            a.name.clone()
        } else {
            let list = p.surfaces();
            match list.len() {
                0 => return Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
                1 => list[0].name.clone(),
                _ => {
                    pick_first(host, cmd, "a surface (a contour or its boundary)", PickSurfaceEdit::new(cmd, a.opts, String::new()));
                    return Ok(());
                }
            }
        };
        let mut s = p.surface(&name)?;
        // Each click of the loop below comes back as one `AT=` line.
        if let Some(pt) = a.at {
            let edit = match cmd {
                "RD_SURFADDPT" => SurfaceEdit::AddPoint { n: pt.n, e: pt.e, z: a.z.unwrap_or_default() },
                "RD_SURFDELPT" => SurfaceEdit::DeletePoint { n: pt.n, e: pt.e },
                "RD_SURFSWAP" => SurfaceEdit::SwapEdge { n: pt.n, e: pt.e },
                _ => SurfaceEdit::DeleteLine { n: pt.n, e: pt.e },
            };
            match s.edit(edit.clone()) {
                Ok(()) => {
                    p.save_surface(&s)?;
                    host.push_undo(&undo_cmd(cmd));
                    draw_surface(host, &p, &s);
                    refresh_surface_profiles(host, &p, &s);
                    host.bump_geometry();
                    host.set_dirty();
                    host.push_output(&format!("  {}: {edit}.", s.name));
                }
                Err(e) => host.push_output(&format!("  {}: cannot {edit}: {e}", s.name)),
            }
            return Ok(());
        }
        host.start_interactive(crate::commands::polished(Box::new(PickSurfaceEdit::new(cmd, a.opts, s.name))));
        Ok(())
    });
}

// ── Gradings (RD_PAD) ────────────────────────────────────────────────────

/// `RD_SURFEDITS <name> [DEL=<n>|*]`: list a surface's edits, or delete
/// one (or all) and rebuild without it. Only surfaces made from points can
/// drop edits; an imported TIN keeps no copy of itself before the edits.
/// Bare, with surfaces, [`SurfEditsDialog`] picks the surface, the action
/// and the edit number; with none it says so.
pub fn surf_edits(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match SurfEditsDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
            };
        }
        let SurfEditsArgs { name, del } = SurfEditsArgs::parse(args);
        let p = project::current(host)?;
        let s = p.surface(&name)?;
        let Some(del) = del else {
            if s.edits.is_empty() {
                host.push_info(&format!("Civil-OCS: surface '{}' has no edits.", s.name));
            }
            for (k, e) in s.edits.iter().enumerate() {
                host.push_output(&format!("  {}: {e}", k + 1));
            }
            return Ok(());
        };
        if s.definition == civil_engine::surface::Definition::Tin && s.base.is_none() {
            return Err(format!("Surface '{}' was imported as a TIN; its edits cannot be taken back.", s.name));
        }
        let mut edits = s.edits.clone();
        if del == "*" {
            edits.clear();
        } else {
            let k: usize = del.parse().ok().filter(|k| (1..=edits.len()).contains(k)).ok_or_else(|| format!("DEL={del}: use 1 to {} or *", edits.len()))?;
            edits.remove(k - 1);
        }
        let n = rebuild_surface(host, &p, &s, s.boundaries.clone(), edits)?;
        p.save_surface(&n)?;
        host.push_undo(&undo_cmd("RD_SURFEDITS"));
        draw_surface(host, &p, &n);
        refresh_surface_profiles(host, &p, &n);
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!("Civil-OCS: surface '{}' rebuilt with {}.", n.name, plural(n.edits.len(), "edit")));
        Ok(())
    });
}

/// One `RD_SURFEDITS` line, read by both the typed form and the dialog.
struct SurfEditsArgs {
    /// The surface, as the typed line carries it (words joined by one space).
    name: String,
    /// The edit to delete, or `*`; `None` lists them.
    del: Option<String>,
}

impl SurfEditsArgs {
    fn parse(args: &str) -> Self {
        let (mut del, mut name) = (None, Vec::new());
        for tok in args.split_whitespace() {
            match tok.split_once('=') {
                Some((k, v)) if k.eq_ignore_ascii_case("DEL") => del = Some(v.to_owned()),
                _ => name.push(tok),
            }
        }
        Self { name: name.join(" "), del }
    }
}

/// `RD_SURFEDITS`'s actions in dialog order: the typed line's DEL (empty for
/// a list) and the label the dialog shows.
const EDIT_ACTIONS: [(&str, &str); 3] = [
    ("", "List edits"),
    ("DEL", "Delete an edit"),
    ("DEL*", "Delete all edits"),
];

/// The bare `RD_SURFEDITS` dialog: each surface with its edit count and its
/// edits listed, the action, and the edit number for a delete. OK dispatches
/// the typed form.
struct SurfEditsDialog {
    surfaces: Vec<String>,
    /// Each surface's edits as the typed command lists them when the dialog
    /// opened; with a project, the dialog reads them live instead.
    edits: Vec<Vec<String>>,
    /// The project, to check the delete against its edits as they are now.
    project: Option<Project>,
    surface: usize,
    /// Indexes [`EDIT_ACTIONS`].
    action: usize,
    number: String,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
}

impl SurfEditsDialog {
    fn new(surfaces: Vec<String>, edits: Vec<Vec<String>>) -> Self {
        Self { surfaces, edits, project: None, surface: 0, action: 0, number: String::new(), error: None, closed: false }
    }

    /// `None` without a surface.
    fn from_project(p: &Project) -> Option<Self> {
        let all = p.surfaces();
        if all.is_empty() {
            return None;
        }
        let surfaces = all.iter().map(|s| s.name.clone()).collect();
        let edits = all.iter().map(|s| s.edits.iter().map(|e| e.to_string()).collect()).collect();
        let mut d = Self::new(surfaces, edits);
        d.project = Some(Project { name: p.name.clone(), dir: p.dir.clone() });
        Some(d)
    }

    /// Every surface's edits as the typed list describes them now (the ones
    /// the dialog opened with when there is no project, as in the tests).
    fn all_edits(&self) -> Vec<(String, Vec<String>)> {
        self.surfaces
            .iter()
            .enumerate()
            .map(|(k, n)| {
                let descs = match &self.project {
                    Some(p) => p.surface_stored(n).map(|s| s.edits.iter().map(|e| e.to_string()).collect()).unwrap_or_else(|_| self.edits[k].clone()),
                    None => self.edits[k].clone(),
                };
                (n.clone(), descs)
            })
            .collect()
    }

    /// Each surface with its edit count, as the choice shows them; the
    /// counts are read live from the project, not fixed when it opened.
    fn surface_choices(&self) -> Vec<String> {
        self.all_edits()
            .iter()
            .map(|(n, e)| if e.len() == 1 { format!("{n} (1 edit)") } else { format!("{n} ({} edits)", e.len()) })
            .collect()
    }

    /// Every surface's edits, numbered as the typed list numbers them, each
    /// under its name. The host has no on-change hook, so this can't follow
    /// the chosen surface; listing them all keeps the numbers honest.
    fn edits_text(&self) -> String {
        let mut parts = Vec::new();
        for (name, descs) in self.all_edits() {
            if descs.is_empty() {
                parts.push(format!("'{name}': no edits."));
                continue;
            }
            let mut t = format!("'{name}' edits ({}):", descs.len());
            for (k, e) in descs.iter().enumerate() {
                t.push_str(&format!("\n  {}: {e}", k + 1));
            }
            parts.push(t);
        }
        parts.join("\n")
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("List / Undo Edits").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Edits are saved with the project and replayed whenever the surface is rebuilt. Deleting one rebuilds the surface without it. \
                   An imported TIN keeps no copy of itself before its edits, so it cannot take them back."
                .into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface:".into(), options: self.surface_choices(), default_index: self.surface })
        .with_control(DialogControl::InfoText { text: self.edits_text(), align_h: None })
        .with_control(DialogControl::Choice {
            id: "action".into(),
            label: "Action:".into(),
            options: EDIT_ACTIONS.iter().map(|(_, label)| label.to_string()).collect(),
            default_index: self.action,
        })
        .with_control(DialogControl::Text { id: "number".into(), label: "Edit number (delete):".into(), default: self.number.clone() })
        .submit_label("Apply")
    }

    /// Keep the submitted values, then the line to dispatch for them, or why
    /// the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("DEL", "Edit number")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let choice = |id: &str, n: usize, was: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => *index,
            _ => was,
        };
        self.surface = choice("surface", self.surfaces.len(), self.surface);
        self.action = choice("action", EDIT_ACTIONS.len(), self.action);
        if let Some(DialogValue::Text(t)) = values.get("number") {
            self.number = t.trim().to_owned();
        }
        let name = &self.surfaces[self.surface];
        // The command must still find the surface the dialog showed.
        let data = match &self.project {
            Some(p) => Some(p.surface(name)?),
            None => None,
        };
        let count = match &data {
            Some(s) => s.edits.len(),
            None => self.edits[self.surface].len(),
        };
        let action = EDIT_ACTIONS[self.action].0;
        if !action.is_empty() {
            if let Some(s) = &data {
                if s.definition == civil_engine::surface::Definition::Tin && s.base.is_none() {
                    return Err(format!("Surface '{}' was imported as a TIN; its edits cannot be taken back.", s.name));
                }
            }
            if count == 0 {
                return Err(format!("'{name}' has no edits to delete"));
            }
        }
        let del = match action {
            "" => None,
            "DEL" => {
                let k: usize = self.number.parse().ok().filter(|k| (1..=count).contains(k)).ok_or_else(|| {
                    if self.number.is_empty() {
                        format!("give the edit number to delete (1 to {count})")
                    } else {
                        format!("'{}': give an edit number from 1 to {count}", self.number)
                    }
                })?;
                Some(k.to_string())
            }
            _ => Some("*".to_owned()),
        };
        let line = match &del {
            Some(d) => format!("RD_SURFEDITS {name} DEL={d}"),
            None => format!("RD_SURFEDITS {name}"),
        };
        // The typed parser must read back the same surface and delete the
        // dialog showed, not just any line: a word the parser takes for
        // DEL=, or whitespace it collapses, can't be carried.
        let carried = SurfEditsArgs::parse(line.strip_prefix("RD_SURFEDITS ").unwrap());
        if carried.name != *name || carried.del != del {
            return Err(format!("'{name}': the typed line can't carry this surface's name with the chosen action (it reads back as another surface or action)"));
        }
        Ok(line)
    }
}

impl InteractiveCommand for SurfEditsDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SURFEDITS  {e}. Fix the values:"),
            None => "RD_SURFEDITS  Surface edits:".into(),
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

/// `s` rebuilt from its data (points, its DEM grid, its volume grid's two
/// surfaces sampled again, the imported TIN it keeps, or its corridor), then `boundaries` and `edits` applied in that order (Civil
/// 3D's build order). Keeps its description and style; warnings go to the
/// command line.
pub(super) fn rebuild_surface(
    host: &mut dyn HostApi,
    p: &Project,
    s: &civil_engine::surface::SurfaceData,
    boundaries: Vec<civil_engine::surface::Boundary>,
    edits: Vec<civil_engine::surface::SurfaceEdit>,
) -> Result<civil_engine::surface::SurfaceData, String> {
    use civil_engine::surface::{Definition, SurfaceData};
    let mut n = match &s.definition {
        Definition::Points { .. } | Definition::Grid { .. } => {
            let (n, rep, no_z) = SurfaceData::build(&s.name, s.definition.clone(), &p.points()?).map_err(|e| e.to_string())?;
            build_report(host, &rep, no_z);
            n
        }
        Definition::GridVolume { .. } => SurfaceData::build(&s.name, super::surface_dem::resampled(s, &p.surfaces())?, &Default::default()).map_err(|e| e.to_string())?.0,
        Definition::TinVolume { .. } => super::surface_voltin::overlaid(s, &p.surfaces())?,
        Definition::Tin => {
            let tin = s.base_tin().ok_or_else(|| format!("Surface '{}' was imported as a TIN and edited; it keeps no copy of itself to rebuild from.", s.name))?;
            SurfaceData { tin, ..s.clone() }
        }
        Definition::Grading { grading } => {
            let g = p.grading_stored(grading).map_err(|e| format!("Surface '{}': {e}", s.name))?;
            SurfaceData { tin: grade_of(p, &g)?.0.tin, ..s.clone() }
        }
        Definition::Corridor { corridor, code, boundary, overhang } => {
            let c = p.corridors().into_iter().find(|c| c.name.eq_ignore_ascii_case(corridor)).ok_or_else(|| format!("Corridor '{corridor}' of surface '{}' is gone.", s.name))?;
            let surfaces = p.surfaces();
            let a = load(host, &c.alignment)?;
            let inp = corridor_inputs(p, &c, &surfaces)?;
            let secs = inp.build(&a, &c)?;
            let opts = civil_engine::corridor::CorridorSurfaceOptions { boundary: boundary.clone(), overhang: *overhang };
            let tin = civil_engine::corridor::code_surface_with(&secs, code.as_deref().unwrap_or(civil_engine::corridor::TOP_CODE), &opts)
                .map_err(|e| match code {
                    Some(code) => format!("Link code '{code}' of corridor '{corridor}': {e}"),
                    None => e.to_string(),
                })?;
            SurfaceData { tin, ..s.clone() }
        }
    };
    n.desc = s.desc.clone();
    n.style = s.style.clone();
    for w in n.finish_with(boundaries, edits, &|n| p.surface_tin(n)).map_err(|e| format!("Surface '{}': {e}", s.name))? {
        host.push_output(&format!("  {}: {w}", s.name));
    }
    Ok(n)
}

/// `RD_SURFBOUNDARY [surface] [TYPE=OUTER|HIDE|SHOW] [NONDESTRUCTIVE=YES|NO]
/// [NAME=<name>]`: pick closed polylines (lightweight, heavy 2D, or 3D
/// flattened; closed, or ending where they start) and add them to a
/// surface as boundaries (Civil 3D's Add Boundaries). Polyline arcs become
/// chords at most 0.1 m off the arc. TYPE defaults to OUTER and
/// NONDESTRUCTIVE to NO, as in Civil 3D. The surface is rebuilt
/// (data, then boundaries, then edits) and redrawn.
/// `RD_SURFBOUNDARY <surface> LIST` lists them; `DEL=<n>|*` removes them.
/// After the picks it re-dispatches as `RD_SURFBOUNDARY #<h>[,<h>…] …`.
/// Bare, with surfaces, [`SurfBoundaryDialog`] picks the surface, the action
/// and the options; with none it says so.
pub fn surf_boundary(host: &mut dyn HostApi, args: &str) {
    use civil_engine::surface::Boundary;
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match SurfBoundaryDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(Need::Surface.line()),
            };
        }
        let a = SurfBoundaryArgs::parse(args)?;
        let p = project::current(host)?;
        let name = if !a.name.is_empty() {
            a.name.clone()
        } else {
            let all = p.surfaces();
            match all.len() {
                0 => return Err(Need::Surface.line()),
                1 => all[0].name.clone(),
                _ => return Err("Name the surface (RD_SURFDRAW lists them).".into()),
            }
        };
        let s = p.surface(&name)?;
        if a.list {
            if s.boundaries.is_empty() {
                host.push_info(&format!("Civil-OCS: surface '{}' has no boundaries.", s.name));
            }
            for (k, b) in s.boundaries.iter().enumerate() {
                host.push_output(&format!("  {}", boundary_line(k + 1, b)));
            }
            return Ok(());
        }
        let mut s = s;
        let mut boundaries = s.boundaries.clone();
        let what = if let Some(del) = a.del {
            if del == "*" {
                boundaries.clear();
                "removed all boundaries".to_string()
            } else {
                let k: usize = del.parse().ok().filter(|k| (1..=boundaries.len()).contains(k)).ok_or_else(|| format!("DEL={del}: use 1 to {} or *", boundaries.len()))?;
                let b = boundaries.remove(k - 1);
                format!("removed {} boundary '{}'", b.kind, b.name)
            }
        } else {
            let Some(hex) = a.hex.clone() else {
                host.start_interactive(crate::commands::polished(Box::new(PickBoundaries { name: s.name.clone(), opts: a.opts, picked: Vec::new() })));
                return Ok(());
            };
            let mut handles: Vec<Handle> = Vec::new();
            for h in hex.split(',') {
                let h = Handle::from(u64::from_str_radix(h.trim().trim_start_matches('#'), 16).map_err(|_| format!("bad handle '{h}'"))?);
                if !handles.contains(&h) {
                    handles.push(h);
                }
            }
            let entities = host.entities_batch(&handles)?;
            let named = a.bname.is_some();
            let base = a.bname.unwrap_or_else(|| format!("{}{}", a.kind.to_string()[..1].to_uppercase(), &a.kind.to_string()[1..]));
            let mut added = Vec::new();
            for (i, (h, e)) in handles.iter().zip(entities).enumerate() {
                let segs = match e.as_ref() {
                    Some(e @ (EntityType::LwPolyline(_) | EntityType::Polyline2D(_) | EntityType::Polyline(_) | EntityType::Polyline3D(_))) => draw::entity_segments(e).unwrap_or_default(),
                    _ => return Err(format!("Object {:X} is not a polyline. Pick closed polylines.", u64::from(*h))),
                };
                let pts = draw::closed_outline(&segs, 0.1).ok_or_else(|| format!("Polyline {:X} is not closed (its ends are more than 1 mm apart).", u64::from(*h)))?;
                // Names: NAME= as given (numbered when several), else "<Type> N", the next free.
                let bn = if handles.len() == 1 && named {
                    base.clone()
                } else {
                    let taken = |n: &str| boundaries.iter().chain(&added).any(|b: &Boundary| b.name.eq_ignore_ascii_case(n));
                    (if named { i + 1 } else { 1 }..).map(|k| format!("{base} {k}")).find(|n| !taken(n)).unwrap()
                };
                added.push(Boundary::new(&bn, a.kind, a.nd, &pts).map_err(|e| format!("Polyline {:X}: {e}", u64::from(*h)))?);
            }
            // An imported TIN edited before it had boundaries has no copy of
            // itself without the edits: they become part of what the boundaries clip.
            if s.definition == civil_engine::surface::Definition::Tin && s.base.is_none() && !s.edits.is_empty() {
                host.push_output(&format!(
                    "  '{}' was imported as a TIN and edited before it had boundaries: its {} {} part of the surface the boundaries apply to.",
                    s.name,
                    plural(s.edits.len(), "edit"),
                    one_or(s.edits.len(), "stays", "stay")
                ));
                s.edits.clear();
                s.boundaries.clear();
            }
            let what = format!("added {}", added.iter().map(|b| format!("{} boundary '{}'", b.kind, b.name)).collect::<Vec<_>>().join(", "));
            boundaries.extend(added);
            what
        };
        let n = rebuild_surface(host, &p, &s, boundaries, s.edits.clone())?;
        p.save_surface(&n)?;
        host.push_undo(&undo_cmd("RD_SURFBOUNDARY"));
        draw_surface(host, &p, &n);
        refresh_surface_profiles(host, &p, &n);
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!(
            "Civil-OCS: surface '{}': {what}; {}, {}, {:.3} m².",
            n.name,
            plural(n.boundaries.len(), "boundary"),
            plural(n.tin.triangles.len(), "triangle"),
            n.tin.area()
        ));
        Ok(())
    });
}

/// A boundary as `RD_SURFBOUNDARY <surface> LIST` numbers and describes it.
fn boundary_line(k: usize, b: &civil_engine::surface::Boundary) -> String {
    format!(
        "{k}: {} '{}', {}, {}, {:.3} m²",
        b.kind,
        b.name,
        if b.non_destructive { "non-destructive" } else { "destructive" },
        plural(b.points.len(), "vertex"),
        b.area()
    )
}

/// One `RD_SURFBOUNDARY` line, read by both the typed form and the dialog.
struct SurfBoundaryArgs {
    /// The surface, as the typed line carries it (words joined by one space).
    name: String,
    /// The picked polylines, still as hex, when the line carries them.
    hex: Option<String>,
    kind: BoundaryKind,
    nd: bool,
    /// The name to give the boundaries, decoded (`_` to a space); `None` for
    /// the type's default.
    bname: Option<String>,
    /// The boundary to delete, or `*`; `None` adds boundaries or lists them.
    del: Option<String>,
    list: bool,
    /// The options as typed, for the pick flow's re-dispatch.
    opts: String,
}

impl SurfBoundaryArgs {
    fn parse(args: &str) -> Result<Self, String> {
        let (opts, hex, rest) = split_args(args);
        let (mut kind, mut nd, mut bname, mut del) = (BoundaryKind::Outer, false, None, None);
        for (k, v) in &opts {
            match k.as_str() {
                "TYPE" => {
                    kind = match v.to_ascii_uppercase().as_str() {
                        "OUTER" => BoundaryKind::Outer,
                        "HIDE" => BoundaryKind::Hide,
                        "SHOW" => BoundaryKind::Show,
                        _ => return Err(format!("TYPE={v}: use OUTER, HIDE or SHOW")),
                    }
                }
                "NONDESTRUCTIVE" | "ND" => {
                    nd = match v.to_ascii_uppercase().as_str() {
                        "YES" | "ON" | "Y" => true,
                        "NO" | "OFF" | "N" => false,
                        _ => return Err(format!("{k}={v}: use YES or NO")),
                    }
                }
                "NAME" => bname = Some(v.replace('_', " ")),
                "DEL" => del = Some(v.clone()),
                _ => return Err(format!("Unknown option '{k}' (TYPE, NONDESTRUCTIVE, NAME, DEL; or LIST)")),
            }
        }
        let mut words: Vec<&str> = rest.split_whitespace().collect();
        let list = words.last().is_some_and(|w| w.eq_ignore_ascii_case("LIST"));
        if list {
            words.pop();
        }
        Ok(Self { name: words.join(" "), hex, kind, nd, bname, del, list, opts: opts_text(&opts) })
    }
}

/// `RD_SURFBOUNDARY`'s actions in dialog order: the typed line's LIST or DEL
/// (ADD for neither) and the label the dialog shows.
const BOUNDARY_ACTIONS: [(&str, &str); 4] = [
    ("ADD", "Add boundaries"),
    ("LIST", "List boundaries"),
    ("DEL", "Delete a boundary"),
    ("DEL*", "Delete all boundaries"),
];

/// The boundary types in dialog order: the typed line's TYPE and the label.
const BOUNDARY_TYPES: [(&str, &str, BoundaryKind); 3] = [("OUTER", "Outer", BoundaryKind::Outer), ("HIDE", "Hide", BoundaryKind::Hide), ("SHOW", "Show", BoundaryKind::Show)];

/// Where [`SurfBoundaryDialog`] is: showing the dialog, picking closed
/// polylines after an OK that adds, or dispatched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoundaryStage {
    Form,
    Pick,
    Done,
}

/// The bare `RD_SURFBOUNDARY` dialog: each surface with its boundaries
/// numbered under its name, the action, the boundary type and options, and
/// the boundary number for a delete. OK reads its line back through the typed
/// parser; adding then picks the closed polylines itself and dispatches once
/// at the end (a Dispatch may not lead into `start_interactive`, or the
/// host's Enter cancels the pick). Listing and deleting dispatch at OK.
struct SurfBoundaryDialog {
    surfaces: Vec<String>,
    /// Each surface's boundaries as the typed command lists them when the
    /// dialog opened; with a project, the dialog reads them live instead.
    boundaries: Vec<Vec<String>>,
    /// The project, to check the delete against its boundaries as they are now.
    project: Option<Project>,
    surface: usize,
    /// Indexes [`BOUNDARY_ACTIONS`].
    action: usize,
    /// Indexes [`BOUNDARY_TYPES`].
    kind: usize,
    nondestructive: bool,
    name: String,
    /// The name last suggested (`<Type> <n>`): left as it is, the
    /// boundaries are named by the command, as with a blank name.
    suggested: String,
    number: String,
    error: Option<String>,
    /// Where the dialog is: form, pick after an OK that adds, or dispatched.
    stage: BoundaryStage,
    /// The typed line's arguments after OK, for the pick's dispatch.
    rest: String,
    /// The polylines picked after OK.
    picked: Vec<Handle>,
}

impl SurfBoundaryDialog {
    /// The name the command gives a boundary added with none: `<Type>
    /// <n>`, the first the surface does not have.
    fn suggestion(&self) -> String {
        let taken: Vec<String> = self.project.as_ref().and_then(|p| p.surface_stored(self.surfaces.get(self.surface)?).ok()).map(|s| s.boundaries.iter().map(|b| b.name.clone()).collect()).unwrap_or_default();
        let base = BOUNDARY_TYPES[self.kind.min(BOUNDARY_TYPES.len() - 1)].1;
        (1..).map(|k| format!("{base} {k}")).find(|n| !taken.iter().any(|t| t.eq_ignore_ascii_case(n))).expect("a free name")
    }

    fn new(surfaces: Vec<String>, boundaries: Vec<Vec<String>>) -> Self {
        Self {
            surfaces,
            boundaries,
            project: None,
            surface: 0,
            action: 0,
            kind: 0,
            nondestructive: false,
            name: "Outer 1".into(),
            suggested: "Outer 1".into(),
            number: String::new(),
            error: None,
            stage: BoundaryStage::Form,
            rest: String::new(),
            picked: Vec::new(),
        }
    }

    /// `None` without a surface.
    fn from_project(p: &Project) -> Option<Self> {
        let all = p.surfaces();
        if all.is_empty() {
            return None;
        }
        let surfaces = all.iter().map(|s| s.name.clone()).collect();
        let boundaries = all.iter().map(|s| s.boundaries.iter().enumerate().map(|(k, b)| boundary_line(k + 1, b)).collect()).collect();
        let mut d = Self::new(surfaces, boundaries);
        d.project = Some(Project { name: p.name.clone(), dir: p.dir.clone() });
        d.name = d.suggestion();
        d.suggested = d.name.clone();
        Some(d)
    }

    /// Every surface's boundaries as the typed list describes them now (the
    /// ones the dialog opened with when there is no project, as in the tests).
    fn all_boundaries(&self) -> Vec<(String, Vec<String>)> {
        self.surfaces
            .iter()
            .enumerate()
            .map(|(k, n)| {
                let descs = match &self.project {
                    Some(p) => p.surface_stored(n).map(|s| s.boundaries.iter().enumerate().map(|(i, b)| boundary_line(i + 1, b)).collect()).unwrap_or_else(|_| self.boundaries[k].clone()),
                    None => self.boundaries[k].clone(),
                };
                (n.clone(), descs)
            })
            .collect()
    }

    /// Every surface's boundaries, numbered as the typed list numbers them,
    /// each under its name. The host has no on-change hook, so this can't
    /// follow the chosen surface; listing them all keeps the numbers honest.
    fn boundaries_text(&self) -> String {
        let mut parts = Vec::new();
        for (name, descs) in self.all_boundaries() {
            if descs.is_empty() {
                parts.push(format!("'{name}': no boundaries."));
                continue;
            }
            let mut t = format!("'{name}' boundaries ({}):", descs.len());
            for d in &descs {
                t.push_str(&format!("\n  {d}"));
            }
            parts.push(t);
        }
        parts.join("\n")
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Add Data: Boundaries").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Boundaries are saved with the project and rebuilt whenever the surface is. Adding picks closed polylines; deleting one rebuilds the surface without it.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface:".into(), options: self.surfaces.clone(), default_index: self.surface })
        .with_control(DialogControl::InfoText { text: self.boundaries_text(), align_h: None })
        .with_control(DialogControl::Choice {
            id: "action".into(),
            label: "Action:".into(),
            options: BOUNDARY_ACTIONS.iter().map(|(_, label)| label.to_string()).collect(),
            default_index: self.action,
        })
        .with_control(DialogControl::Choice {
            id: "type".into(),
            label: "Boundary type:".into(),
            options: BOUNDARY_TYPES.iter().map(|(_, label, _)| label.to_string()).collect(),
            default_index: self.kind,
        })
        .with_control(DialogControl::Checkbox { id: "nondestructive".into(), label: "Non-destructive (cut triangles along the boundary)".into(), default: self.nondestructive })
        .with_control(DialogControl::Text { id: "name".into(), label: "Boundary name (add):".into(), default: self.name.clone() })
        .with_control(DialogControl::Text { id: "number".into(), label: "Boundary number (delete):".into(), default: self.number.clone() })
        .submit_label("Apply")
    }

    /// Keep the submitted values, then the line to dispatch for them, or why
    /// the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("DEL", "Boundary number"), ("NAME", "Boundary name")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let choice = |id: &str, n: usize, was: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => *index,
            _ => was,
        };
        self.surface = choice("surface", self.surfaces.len(), self.surface);
        self.action = choice("action", BOUNDARY_ACTIONS.len(), self.action);
        self.kind = choice("type", BOUNDARY_TYPES.len(), self.kind);
        if let Some(DialogValue::Bool(b)) = values.get("nondestructive") {
            self.nondestructive = *b;
        }
        if let Some(DialogValue::Text(t)) = values.get("name") {
            self.name = t.trim().to_owned();
        }
        // The suggestion left as it was follows the surface and the type.
        let fresh = self.suggestion();
        if self.name == self.suggested {
            self.name = fresh.clone();
        }
        self.suggested = fresh;
        // Left as suggested, the command names the boundaries itself (each
        // of several picked gets its own number).
        let typed_name = if self.name == self.suggested { String::new() } else { self.name.clone() };
        if let Some(DialogValue::Text(t)) = values.get("number") {
            self.number = t.trim().to_owned();
        }
        let name = &self.surfaces[self.surface];
        // The command must still find the surface the dialog showed.
        let data = match &self.project {
            Some(p) => Some(p.surface(name)?),
            None => None,
        };
        let count = match &data {
            Some(s) => s.boundaries.len(),
            None => self.boundaries[self.surface].len(),
        };
        let action = BOUNDARY_ACTIONS[self.action].0;
        let del = match action {
            "DEL" | "DEL*" if count == 0 => return Err(format!("'{name}' has no boundaries to delete")),
            "DEL" => {
                let k: usize = self.number.parse().ok().filter(|k| (1..=count).contains(k)).ok_or_else(|| {
                    if self.number.is_empty() {
                        format!("give the boundary number to delete (1 to {count})")
                    } else {
                        format!("'{}': give a boundary number from 1 to {count}", self.number)
                    }
                })?;
                Some(k.to_string())
            }
            "DEL*" => Some("*".to_owned()),
            _ => None,
        };
        let line = match action {
            "ADD" => {
                let mut line = format!("RD_SURFBOUNDARY {name} TYPE={} NONDESTRUCTIVE={}", BOUNDARY_TYPES[self.kind].0, if self.nondestructive { "YES" } else { "NO" });
                // Names with spaces ride as underscores, as the typed form reads them.
                if !typed_name.is_empty() {
                    line.push_str(&format!(" NAME={}", typed_name.replace(' ', "_")));
                }
                line
            }
            "LIST" => format!("RD_SURFBOUNDARY {name} LIST"),
            _ => format!("RD_SURFBOUNDARY {name} DEL={}", del.as_deref().unwrap_or("")),
        };
        // The typed parser must read back the surface, action and values the
        // dialog showed, not just any line: a word it takes for an option, or
        // whitespace it collapses, can't be carried.
        let carried = SurfBoundaryArgs::parse(line.strip_prefix("RD_SURFBOUNDARY ").unwrap());
        let ok = match &carried {
            Ok(a) => {
                a.name == *name
                    && match action {
                        "ADD" => {
                            a.hex.is_none()
                                && !a.list
                                && a.del.is_none()
                                && a.kind == BOUNDARY_TYPES[self.kind].2
                                && a.nd == self.nondestructive
                                && a.bname.as_deref() == (!typed_name.is_empty()).then_some(typed_name.as_str())
                        }
                        "LIST" => a.list && a.del.is_none(),
                        _ => !a.list && a.del == del,
                    }
            }
            Err(_) => false,
        };
        if !ok {
            return Err(format!("'{name}': the typed line can't carry this name with the chosen action (it reads back as another surface, action or name)"));
        }
        Ok(line)
    }
}

impl InteractiveCommand for SurfBoundaryDialog {
    /// The suggested boundary name follows the surface and the type chosen
    /// in the open dialog, until it is typed over.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.stage != BoundaryStage::Form || !super::dialog_rules::is_list_change(&event, &["surface", "type"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let v = super::dialog_rules::event_values(&event);
        for (id, slot, n) in [("surface", &mut self.surface, self.surfaces.len()), ("type", &mut self.kind, BOUNDARY_TYPES.len())] {
            if let Some(DialogValue::Choice { index, .. }) = v.get(id) {
                if *index < n {
                    *slot = *index;
                }
            }
        }
        let fresh = self.suggestion();
        let old = std::mem::replace(&mut self.suggested, fresh.clone());
        super::dialog_rules::set_values(super::dialog_rules::follow_name(&event, "name", &old, fresh, &mut self.name).unwrap_or_default())
    }
    fn prompt(&self) -> String {
        match self.stage {
            BoundaryStage::Form => match &self.error {
                Some(e) => format!("RD_SURFBOUNDARY  {e}. Fix the values:"),
                None => "RD_SURFBOUNDARY  Surface boundaries:".into(),
            },
            BoundaryStage::Pick => format!(
                "RD_SURFBOUNDARY  {}: select closed polylines to add as boundaries ({} picked), Enter to add them:",
                self.surfaces[self.surface], self.picked.len()
            ),
            BoundaryStage::Done => String::new(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// Enter keeps the dialog while it is open. After an add's OK it adds the
    /// picked polylines (none: cancels), and it just ends after the dispatch.
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            BoundaryStage::Form => CommandStep::NeedPoint,
            BoundaryStage::Done => CommandStep::Done,
            BoundaryStage::Pick if self.picked.is_empty() => CommandStep::Cancel,
            BoundaryStage::Pick => {
                self.stage = BoundaryStage::Done;
                let list: Vec<String> = self.picked.iter().map(|h| format!("{:X}", u64::from(*h))).collect();
                CommandStep::Dispatch(format!("RD_SURFBOUNDARY #{} {}", list.join(","), self.rest))
            }
        }
    }
    fn is_selection_gathering(&self) -> bool {
        self.stage == BoundaryStage::Pick
    }
    fn accepts_drag_selection(&self) -> bool {
        self.stage == BoundaryStage::Pick
    }
    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        if self.stage == BoundaryStage::Pick {
            self.picked = handles;
        }
        CommandStep::NeedPoint
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == BoundaryStage::Form).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = BoundaryStage::Done;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) if BOUNDARY_ACTIONS[self.action].0 == "ADD" => {
                // Keep the line and pick the polylines here: a Dispatch may
                // not lead into start_interactive, or the host's Enter
                // cancels the pick.
                self.rest = line.strip_prefix("RD_SURFBOUNDARY ").unwrap().to_owned();
                self.error = None;
                self.stage = BoundaryStage::Pick;
                CommandStep::NeedPoint
            }
            Ok(line) => {
                self.stage = BoundaryStage::Done;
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

/// Select closed polylines (picks or a window), Enter to add them.
pub(super) struct PickBoundaries {
    name: String,
    opts: String,
    picked: Vec<Handle>,
}

impl InteractiveCommand for PickBoundaries {
    fn prompt(&self) -> String {
        format!("RD_SURFBOUNDARY  {}: select closed polylines ({} picked), Enter to add them:", self.name, self.picked.len())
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
        CommandStep::Dispatch(format!("RD_SURFBOUNDARY #{} {} {}", list.join(","), self.opts, self.name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::surface::{Analysis, AnalysisKind, ContourColor, SurfaceStyle};

    /// Importing into a points surface adds the group to its definition and
    /// keeps every other part; a surface built some other way is refused
    /// (rebuilding it from points would lose what makes it).
    #[test]
    fn import_adds_a_group_and_keeps_the_definition() {
        use civil_engine::surface::{Breakline, ContourData, Definition, DrawingObjects, GridData, ObjectKind};
        let def = |groups: Vec<String>| Definition::Points {
            groups,
            breaklines: vec![Breakline::Standard(vec![[0.0, 0.0, 1.0], [1.0, 0.0, 1.0]])],
            contours: vec![ContourData { points: vec![[0.0, 0.0, 1.0]], weed: None, supplement: None }],
            objects: vec![DrawingObjects { kind: ObjectKind::Points, points: vec![[2.0, 2.0, 3.0]], edges: vec![], source: None }],
            max_length: 250.0,
            max_angle: 150.0,
        };
        let base = def(vec!["Survey".into()]);
        let (out, added) = with_point_group(&base, "Extra").unwrap();
        assert!(added);
        assert_eq!(out, def(vec!["Survey".into(), "Extra".into()]));
        // The same group in any case is not added twice.
        let (out, added) = with_point_group(&base, "survey").unwrap();
        assert!(!added);
        assert_eq!(out, base);
        assert!(!with_point_group(&base, "SURVEY").unwrap().1);

        // Every other kind refuses, naming what it is.
        let grid = GridData { ncols: 1, nrows: 1, x0: 0.0, y0: 0.0, dx: 1.0, dy: 1.0, step: 1, z: vec![Some(0.0)] };
        let others = [
            (Definition::Tin, "imported TIN"),
            (Definition::Grid { grid: grid.clone() }, "DEM grid"),
            (Definition::Corridor { corridor: "Main".into(), code: None, boundary: None, overhang: None }, "corridor"),
            (Definition::Grading { grading: "Pad".into() }, "grading"),
            (Definition::GridVolume { base: "EG".into(), comparison: "FG".into(), grid }, "grid volume"),
        ];
        for (def, kind) in others {
            let e = with_point_group(&def, "Extra").unwrap_err();
            assert!(e.contains(kind) && e.contains("only a points surface"), "{e}");
        }
    }

    #[test]
    fn arrow_length_parse_and_refuse() {
        assert_eq!(arrow_length("5").unwrap(), 5.0);
        assert_eq!(arrow_length("2.5").unwrap(), 2.5);
        for bad in ["0", "-1", "", "abc", "inf", "NaN"] {
            assert!(arrow_length(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn user_contours_parse_sort_dedup_and_refuse() {
        assert_eq!(user_contours("103, 101.5,103,99").unwrap(), vec![99.0, 101.5, 103.0]);
        assert_eq!(user_contours("100").unwrap(), vec![100.0]);
        assert!(user_contours("off").unwrap().is_empty());
        assert!(user_contours("NONE").unwrap().is_empty());
        // Anything not a finite number refuses the whole option (the command then saves nothing).
        for bad in ["", "100,", "100,abc", "nan", "inf", "1e999", "100;101"] {
            assert!(user_contours(bad).is_err(), "{bad:?}");
        }
    }

    fn styled() -> SurfaceStyle {
        SurfaceStyle {
            minor_interval: 0.5,
            major_interval: 2.5,
            triangles: true,
            labels: false,
            analysis: Some(Analysis { kind: AnalysisKind::Elevation, ranges: 4, breaks: Some(vec![100.0, 105.0]), cut_fill_colors: Default::default() }),
            bands: true,
            contour_color: ContourColor::Range,
            user_contours: vec![101.5, 103.25],
            slope_arrows: true,
            arrow_length: 2.0,
            watersheds: true,
            legend: Some([10.0, 20.0]),
            ..Default::default()
        }
    }

    /// A plain surface's limits: elevations 95 to 110, 100 × 100 m.
    fn limits() -> StyleLimits {
        StyleLimits { z_range: (95.0, 110.0), volume: false, extent: Some((Point::new(0.0, 0.0), Point::new(100.0, 100.0))), points: 4 }
    }

    /// POINTS=on is refused over the cap, with the count, from the typed
    /// form and the dialog alike (both go through `apply_style`); at the
    /// cap it is taken, and POINTS=off always is.
    #[test]
    fn points_are_refused_over_the_cap() {
        let cap = draw::SURFACE_POINTS_CAP;
        assert_eq!(cap, 250_000);
        let big = StyleLimits { points: cap + 1, ..limits() };
        let mut st = SurfaceStyle::default();
        let e = apply_style(&mut st, &["POINTS=on"], &big).unwrap_err();
        assert!(e.contains("250001 points") && e.contains("250000") && e.contains("smaller surface"), "{e}");
        let mut st = SurfaceStyle::default();
        apply_style(&mut st, &["POINTS=off"], &big).unwrap();
        assert!(!st.points);
        apply_style(&mut st, &["POINTS=on"], &StyleLimits { points: cap, ..limits() }).unwrap();
        assert!(st.points);
        assert!(apply_style(&mut st, &["POINTS=maybe"], &limits()).is_err());

        // The dialog's tick: shown from the stored style, sent as POINTS=.
        let mut d = SurfStyleDialog::new(vec![("EG".into(), SurfaceStyle { points: true, ..Default::default() }, limits())]);
        assert!(d.form.points);
        assert!(d.form.opts().contains(&"POINTS=on".to_string()));
        d.form.points = false;
        assert!(d.form.opts().contains(&"POINTS=off".to_string()));
    }

    fn surfaces() -> Vec<SurfStyleChoice> {
        vec![("EG".into(), SurfaceStyle::default(), limits()), ("Finished Grade".into(), styled(), limits())]
    }

    /// The style step's shown values, in dialog order.
    fn shown(def: &DialogDef) -> Vec<String> {
        let ids = ["minor", "major", "contours", "triangles", "points", "boundary", "labels", "analysis", "ranges", "breaks", "bands", "contourcolor", "usercontours", "slopearrows", "arrowlen", "watersheds", "cutfillcolor", "depthlabels", "depthgrid"];
        ids.iter()
            .map(|id| {
                def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
                    DialogControl::Text { id: i, default, .. } if i == id => Some(default.clone()),
                    DialogControl::Choice { id: i, default_index, .. } if i == id => Some(default_index.to_string()),
                    DialogControl::Checkbox { id: i, default, .. } if i == id => Some(default.to_string()),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no {id}"))
            })
            .collect()
    }

    fn pick(d: &mut SurfStyleDialog, i: usize) {
        let v = std::collections::HashMap::from([("surface".to_string(), DialogValue::Choice { index: i, text: d.surfaces[i].0.clone() })]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
    }

    /// Submit the form as the dialog would send it.
    fn submit(d: &mut SurfStyleDialog, f: &SurfStyleForm) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        for (k, t) in [("minor", &f.minor), ("major", &f.major), ("ranges", &f.ranges), ("breaks", &f.breaks), ("usercontours", &f.user), ("arrowlen", &f.arrow_len), ("depthgrid", &f.depth_grid)] {
            v.insert(k.to_string(), DialogValue::Text(t.clone()));
        }
        for (k, b) in [("contours", f.contours), ("triangles", f.triangles), ("points", f.points), ("boundary", f.boundary), ("labels", f.labels), ("bands", f.bands), ("slopearrows", f.arrows), ("watersheds", f.watersheds), ("depthlabels", f.depth_labels)] {
            v.insert(k.to_string(), DialogValue::Bool(b));
        }
        v.insert("analysis".into(), DialogValue::Choice { index: f.analysis, text: SURF_ANALYSIS[f.analysis].into() });
        v.insert("contourcolor".into(), DialogValue::Choice { index: f.contour_color, text: CONTOUR_COLOR[f.contour_color].into() });
        v.insert("cutfillcolor".into(), DialogValue::Choice { index: f.cut_fill_color, text: CUT_FILL_COLOR[f.cut_fill_color].into() });
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn line_of(step: CommandStep) -> String {
        match step {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The style a dispatched line gives, run through the typed form's parser.
    fn typed(line: &str, name: &str, stored: &SurfaceStyle) -> SurfaceStyle {
        let rest = line.strip_prefix("RD_SURFSTYLE ").unwrap();
        let words: Vec<&str> = rest.split_whitespace().collect();
        let (n, o): (Vec<&str>, Vec<&str>) = words.iter().partition(|w| !w.contains('='));
        assert_eq!(n.join(" "), name);
        let mut st = stored.clone();
        apply_style(&mut st, &o, &limits()).unwrap();
        st
    }

    /// RD_SURFSTYLE's dialog: the surface step lists the surfaces; the style
    /// step shows the picked surface's stored style. One surface skips the
    /// surface step.
    #[test]
    fn surf_style_dialog_fill() {
        let mut d = SurfStyleDialog::new(surfaces());
        let def = d.modal_dialog().expect("open");
        match def.rows.iter().flat_map(|r| r.controls.iter()).find(|c| c.id() == Some("surface")) {
            Some(DialogControl::Choice { options, .. }) => assert_eq!(options, &["EG", "Finished Grade"]),
            other => panic!("expected the surface Choice, got {other:?}"),
        }
        assert!(def.rows.iter().flat_map(|r| r.controls.iter()).all(|c| c.id() != Some("minor")));
        pick(&mut d, 1);
        let want = ["0.5", "2.5", "true", "true", "false", "true", "false", "1", "4", "100,105", "true", "1", "101.5,103.25", "true", "2", "true", "0", "false", ""];
        assert_eq!(shown(&d.modal_dialog().unwrap()), want);

        let mut d = SurfStyleDialog::new(surfaces());
        pick(&mut d, 0);
        assert_eq!(shown(&d.modal_dialog().unwrap()), ["1", "5", "true", "false", "false", "true", "true", "0", "5", "", "false", "0", "", "false", "5", "false", "0", "false", ""]);

        let one = SurfStyleDialog::new(surfaces().split_off(1));
        assert_eq!(shown(&one.modal_dialog().expect("style step at once")), want);
    }

    /// RD_SURFSTYLE reads every token holding = as an option, so a surface
    /// whose name has one can't ride the line; the dialog refuses it.
    #[test]
    fn surf_style_dialog_refuses_a_name_the_line_cannot_carry() {
        let mut d = SurfStyleDialog::new(vec![("A=B".into(), SurfaceStyle::default(), limits())]);
        let f = d.form.clone();
        assert!(matches!(submit(&mut d, &f), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("can't carry this surface's name"), "{:?}", d.error);
    }

    /// OK dispatches the full typed form (name with spaces kept), which
    /// gives back exactly the values shown; unchanged values change nothing,
    /// and the dialog is gone afterwards.
    #[test]
    fn surf_style_dialog_ok() {
        let mut d = SurfStyleDialog::new(surfaces());
        pick(&mut d, 1);
        let f = d.form.clone();
        let line = line_of(submit(&mut d, &f));
        assert_eq!(
            line,
            "RD_SURFSTYLE Finished Grade MINOR=0.5 MAJOR=2.5 CONTOURS=on TRIANGLES=on POINTS=off BOUNDARY=on LABELS=off ANALYSIS=elevation RANGES=4 BREAKS=100,105 BANDS=on CONTOURCOLOR=range USERCONTOURS=101.5,103.25 SLOPEARROWS=on ARROWLEN=2 WATERSHEDS=on DEPTHLABELS=off DEPTHGRID=auto"
        );
        assert_eq!(typed(&line, "Finished Grade", &styled()), styled());
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));

        // Edited: lists typed with spaces, analysis off, blank lists are off.
        let mut d = SurfStyleDialog::new(surfaces());
        pick(&mut d, 0);
        let mut f = d.form.clone();
        (f.minor, f.analysis, f.user, f.arrows, f.arrow_len) = (" 0.25 ".into(), 2, "100, 102.5".into(), true, "3".into());
        let line = line_of(submit(&mut d, &f));
        assert!(line.contains(" ANALYSIS=slope RANGES=5 BREAKS=off ") && line.contains(" USERCONTOURS=100,102.5 "), "{line}");
        let st = typed(&line, "EG", &SurfaceStyle::default());
        assert_eq!((st.minor_interval, st.analysis.unwrap().kind, st.user_contours, st.slope_arrows, st.arrow_length), (0.25, AnalysisKind::Slope, vec![100.0, 102.5], true, 3.0));

        // Analysis off: RANGES and BREAKS left out, bands and range colours off.
        let mut d = SurfStyleDialog::new(surfaces());
        pick(&mut d, 1);
        let mut f = d.form.clone();
        (f.analysis, f.breaks, f.bands, f.contour_color, f.user) = (0, String::new(), false, 0, String::new());
        let line = line_of(submit(&mut d, &f));
        assert!(!line.contains("RANGES") && !line.contains("BREAKS") && line.contains(" USERCONTOURS=off "), "{line}");
        let st = typed(&line, "Finished Grade", &styled());
        assert!(st.analysis.is_none() && st.user_contours.is_empty() && st.legend == Some([10.0, 20.0]));

        // Another analysis kind drops the stored breaks, as typed; edited ones stay.
        let mut d = SurfStyleDialog::new(surfaces());
        pick(&mut d, 1);
        let mut f = d.form.clone();
        (f.analysis, f.bands, f.contour_color) = (2, false, 0);
        assert!(line_of(submit(&mut d, &f)).contains(" ANALYSIS=slope RANGES=4 BREAKS=off "));
        let mut d = SurfStyleDialog::new(surfaces());
        pick(&mut d, 1);
        f.breaks = "5,10".into();
        assert!(line_of(submit(&mut d, &f)).contains(" BREAKS=5,10 "));
    }

    /// Values the command would refuse reopen the style step with the error
    /// and the values as given; Cancel at either step ends with nothing.
    #[test]
    fn surf_style_dialog_bad_and_cancel() {
        type Edit = fn(&mut SurfStyleForm);
        let cases: [(Edit, &str); 8] = [
            (|f| f.minor = "abc".into(), "MINOR"),
            (|f| f.major = String::new(), "MAJOR"),
            (|f| f.ranges = "0".into(), "RANGES"),
            (|f| f.breaks = "105,100".into(), "go up"),
            (|f| f.user = "100,x".into(), "USERCONTOURS"),
            (|f| f.arrow_len = "0".into(), "ARROWLEN"),
            (|f| (f.analysis, f.breaks) = (0, "100".into()), "BREAKS needs an analysis"),
            (|f| f.analysis = 2, "BANDS=on needs an elevation analysis"),
        ];
        for (edit, want) in cases {
            let mut d = SurfStyleDialog::new(surfaces());
            pick(&mut d, 1);
            let mut f = d.form.clone();
            edit(&mut f);
            assert!(matches!(submit(&mut d, &f), CommandStep::NeedPoint), "{want}");
            let e = d.error.clone().unwrap();
            assert!(e.contains(want), "{e} / {want}");
            let def = d.modal_dialog().expect("reopened");
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not set:"))));
            let mut kept = f.clone();
            if want.contains("BANDS") {
                kept.breaks.clear(); // the kind changed with the stored breaks untouched
            }
            assert_eq!(d.form, kept, "{want}");
        }
        // Too many contour levels for the surface's height.
        let mut d = SurfStyleDialog::new(surfaces());
        pick(&mut d, 0);
        let mut f = d.form.clone();
        f.minor = "0.001".into();
        assert!(matches!(submit(&mut d, &f), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("2000"));

        for at_style in [false, true] {
            let mut d = SurfStyleDialog::new(surfaces());
            if at_style {
                pick(&mut d, 0);
            }
            assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
        }
    }

    /// A sloped 100 × 100 m surface (z = 0.1·E, so 0 to 10 m), for the
    /// extract tests.
    fn extract_surface(name: &str, style: SurfaceStyle) -> civil_engine::surface::SurfaceData {
        use civil_engine::surface::{Definition, SurfaceData, Tin};
        let vertices = [(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (100.0, 100.0)].iter().map(|&(n, e)| [n, e, 0.1 * e]).collect();
        let tin = Tin { vertices, triangles: vec![[0, 1, 2], [1, 2, 3]] };
        SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style, edits: vec![], boundaries: vec![], base: None, tin }
    }

    /// A surface with no vertices or triangles: nothing to extract.
    fn empty_surface(name: &str) -> civil_engine::surface::SurfaceData {
        use civil_engine::surface::{Definition, SurfaceData, Tin};
        SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: SurfaceStyle::default(), edits: vec![], boundaries: vec![], base: None, tin: Tin { vertices: vec![], triangles: vec![] } }
    }

    fn extract_submit(d: &mut SurfExtractDialog, surface: usize, kind: usize, layer: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("surface".to_string(), DialogValue::Choice { index: surface, text: d.surfaces[surface].clone() }),
            ("kind".to_string(), DialogValue::Choice { index: kind, text: EXTRACT_KINDS[kind].into() }),
            ("layer".to_string(), DialogValue::Text(layer.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn extract_line(d: &mut SurfExtractDialog, surface: usize, kind: usize, layer: &str) -> String {
        match extract_submit(d, surface, kind, layer) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The surfaces, kind options and layer a dialog shows, with the chosen
    /// indexes.
    fn extract_shown(d: &SurfExtractDialog) -> (Vec<String>, usize, Vec<String>, usize, String) {
        let def = d.modal_dialog().expect("open");
        let get = |id: &str| def.rows.iter().flat_map(|r| r.controls.iter()).find(|c| c.id() == Some(id)).unwrap_or_else(|| panic!("no {id}"));
        match (get("surface"), get("kind"), get("layer")) {
            (
                DialogControl::Choice { options, default_index, .. },
                DialogControl::Choice { options: kinds, default_index: kind, .. },
                DialogControl::Text { default, .. },
            ) => (options.clone(), *default_index, kinds.clone(), *kind, default.clone()),
            other => panic!("unexpected extract controls: {other:?}"),
        }
    }

    /// RD_SURFEXTRACT's dialog: the surfaces, the four kinds (contours
    /// first) and the default extraction layer.
    #[test]
    fn surf_extract_dialog_fill() {
        let d = SurfExtractDialog::new(vec!["EG".into(), "Finished Grade".into()]);
        let (names, si, kinds, ki, layer) = extract_shown(&d);
        assert_eq!((names, si), (vec!["EG".to_string(), "Finished Grade".to_string()], 0));
        assert_eq!(kinds, EXTRACT_KINDS.iter().map(|s| s.to_string()).collect::<Vec<String>>());
        assert_eq!((ki, layer.as_str()), (0, draw::LAYER_TOPO_EXTR));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Extract Objects", "Extract"));
    }

    /// OK dispatches the typed form for the surface, kind and layer shown;
    /// the typed parser reads back exactly those, and the dialog is gone
    /// afterwards.
    #[test]
    fn surf_extract_dialog_ok() {
        for (i, kw) in EXTRACT_KINDS.iter().enumerate() {
            let mut d = SurfExtractDialog::new(vec!["EG".into()]);
            let line = extract_line(&mut d, 0, i, draw::LAYER_TOPO_EXTR);
            assert_eq!(line, format!("RD_SURFEXTRACT EG {kw} LAYER=C-TOPO-EXTR"));
            let (what, name, layer) = extract_args(line.strip_prefix("RD_SURFEXTRACT ").unwrap()).unwrap();
            let want = match i {
                1 => draw::Extract::Triangles,
                2 => draw::Extract::Points,
                3 => draw::Extract::Border,
                _ => draw::Extract::Contours,
            };
            assert_eq!((what, name.as_str(), layer.as_str()), (want, "EG", draw::LAYER_TOPO_EXTR), "{kw}");
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
        }
        // Another surface (a name with spaces) and an edited, trimmed layer.
        let mut d = SurfExtractDialog::new(vec!["EG".into(), "Finished Grade".into()]);
        let line = extract_line(&mut d, 1, 2, "  C-TOPO-EXTR-OBJ ");
        assert_eq!(line, "RD_SURFEXTRACT Finished Grade POINTS LAYER=C-TOPO-EXTR-OBJ");
        let (what, name, layer) = extract_args(line.strip_prefix("RD_SURFEXTRACT ").unwrap()).unwrap();
        assert_eq!((what, name.as_str(), layer.as_str()), (draw::Extract::Points, "Finished Grade", "C-TOPO-EXTR-OBJ"));
    }

    /// The dispatched line names the surface exactly, so a name with spaces
    /// or `_` is the one the dialog showed (exact counts before the typed
    /// form's `_`-as-space fallback) and the command makes its entities.
    #[test]
    fn surf_extract_dialog_names() {
        let p = crate::project::tests::temp_project("surfextractnames");
        p.save_surface(&extract_surface("Old Ground", SurfaceStyle::default())).unwrap();
        p.save_surface(&extract_surface("old_ground", SurfaceStyle::default())).unwrap();
        let mut d = SurfExtractDialog::from_project(&p).expect("surfaces");
        assert_eq!(d.surfaces, ["Old Ground", "old_ground"]);

        // A name with spaces rides as words; --serve-era exact lookup finds it.
        let line = extract_line(&mut d, 0, 2, draw::LAYER_TOPO_EXTR);
        assert_eq!(line, "RD_SURFEXTRACT Old Ground POINTS LAYER=C-TOPO-EXTR");
        let (what, name, layer) = extract_args(line.strip_prefix("RD_SURFEXTRACT ").unwrap()).unwrap();
        let s = p.surface(&name).unwrap();
        assert_eq!(s.name, "Old Ground");
        assert_eq!(extract_checked(&s, what, &layer).unwrap().len(), 4);

        // An underscore name is itself, not the `_`-as-space fallback.
        let mut d = SurfExtractDialog::from_project(&p).unwrap();
        let line = extract_line(&mut d, 1, 0, draw::LAYER_TOPO_EXTR);
        let (what, name, layer) = extract_args(line.strip_prefix("RD_SURFEXTRACT ").unwrap()).unwrap();
        assert_eq!((what, name.as_str()), (draw::Extract::Contours, "old_ground"));
        let s = p.surface(&name).unwrap();
        assert_eq!(s.name, "old_ground");
        assert!(!extract_checked(&s, what, &layer).unwrap().is_empty());
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn surf_extract_dialog_bad_and_cancel() {
        // A layer with a space can't ride the typed line.
        let mut d = SurfExtractDialog::new(vec!["EG".into(), "Finished Grade".into()]);
        assert!(matches!(extract_submit(&mut d, 1, 2, "My Layer"), CommandStep::NeedPoint));
        let e = d.error.clone().unwrap();
        assert!(e.contains("space"), "{e}");
        assert_eq!((d.surface, d.kind, d.layer.as_str()), (1, 2, "My Layer"));
        let (names, si, _, ki, layer) = extract_shown(&d);
        assert_eq!((names.len(), si, ki, layer.as_str()), (2, 1, 2, "My Layer"));
        let def = d.modal_dialog().unwrap();
        assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not extracted:"))));
        // Nor can an empty one.
        let mut d = SurfExtractDialog::new(vec!["EG".into()]);
        assert!(matches!(extract_submit(&mut d, 0, 0, " "), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("needs a name"));

        // A surface name the typed line can't carry: =, #, or whitespace
        // the typed form would collapse.
        for name in ["A=B", "#A", "Road #1", "A  B", "A\tB"] {
            let mut d = SurfExtractDialog::new(vec![name.into()]);
            assert!(matches!(extract_submit(&mut d, 0, 0, draw::LAYER_TOPO_EXTR), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
            assert_eq!(d.surfaces[0], name);
        }

        // With the project, the typed form's checks run before dispatch: a
        // surface with nothing there, and contours without an interval.
        let p = crate::project::tests::temp_project("surfextractbad");
        p.save_surface(&empty_surface("Nothing")).unwrap();
        p.save_surface(&extract_surface("No Contours", SurfaceStyle { minor_interval: 0.0, ..Default::default() })).unwrap();
        let mut d = SurfExtractDialog::from_project(&p).unwrap();
        let i = d.surfaces.iter().position(|s| s == "Nothing").unwrap();
        assert!(matches!(extract_submit(&mut d, i, 1, draw::LAYER_TOPO_EXTR), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("nothing to extract"), "{:?}", d.error);
        assert!(d.modal_dialog().is_some());
        let mut d = SurfExtractDialog::from_project(&p).unwrap();
        let i = d.surfaces.iter().position(|s| s == "No Contours").unwrap();
        assert!(matches!(extract_submit(&mut d, i, 0, draw::LAYER_TOPO_EXTR), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("no contour interval"), "{:?}", d.error);
        // Another kind of that surface has nothing wrong with it.
        let line = extract_line(&mut d, i, 1, draw::LAYER_TOPO_EXTR);
        assert_eq!(line, "RD_SURFEXTRACT No Contours TRIANGLES LAYER=C-TOPO-EXTR");

        // Cancel: nothing dispatched.
        let mut d = SurfExtractDialog::from_project(&p).unwrap();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn label_submit(d: &mut SurfLabelDialog, surface: usize, action: usize, number: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("surface".to_string(), DialogValue::Choice { index: surface, text: d.surfaces[surface].clone() }),
            ("action".to_string(), DialogValue::Choice { index: action, text: LABEL_ACTIONS[action].1.into() }),
            ("number".to_string(), DialogValue::Text(number.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn label_line(d: &mut SurfLabelDialog, surface: usize, action: usize, number: &str) -> String {
        match label_submit(d, surface, action, number) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// OK must not dispatch an add: a Dispatch may not lead into the pick, or
    /// the host's Enter would cancel it. It opens the pick, then one dispatch.
    fn label_add(d: &mut SurfLabelDialog, surface: usize, action: usize, picks: &[[f64; 3]]) -> String {
        let step = label_submit(d, surface, action, "");
        assert!(matches!(step, CommandStep::NeedPoint), "OK must not dispatch before the pick: {step:?}");
        assert!(d.modal_dialog().is_none(), "the dialog closes at OK");
        for p in picks {
            let _ = d.on_point(*p);
        }
        match d.on_enter() {
            CommandStep::Dispatch(l) => {
                assert!(matches!(d.on_enter(), CommandStep::Done), "one dispatch only");
                l
            }
            other => panic!("expected a dispatch after the pick, got {other:?}"),
        }
    }

    /// The surfaces (with their counts), the actions and the number a label
    /// dialog shows, with the chosen indexes.
    fn label_shown(d: &SurfLabelDialog) -> (Vec<String>, usize, Vec<String>, usize, String) {
        let def = d.modal_dialog().expect("open");
        let get = |id: &str| def.rows.iter().flat_map(|r| r.controls.iter()).find(|c| c.id() == Some(id)).unwrap_or_else(|| panic!("no {id}"));
        match (get("surface"), get("action"), get("number")) {
            (
                DialogControl::Choice { options, default_index, .. },
                DialogControl::Choice { options: actions, default_index: action, .. },
                DialogControl::Text { default, .. },
            ) => (options.clone(), *default_index, actions.clone(), *action, default.clone()),
            other => panic!("unexpected label controls: {other:?}"),
        }
    }

    /// RD_SURFLABEL's dialog: the surfaces with their label counts, the six
    /// actions (adds first) and a blank number.
    #[test]
    fn surf_label_dialog_fill() {
        let d = SurfLabelDialog::new(vec!["EG".into(), "Finished Grade".into()], vec![0, 3]);
        let (names, si, actions, ai, number) = label_shown(&d);
        assert_eq!(names, ["EG (0 labels)", "Finished Grade (3 labels)"]);
        assert_eq!((si, ai, number.as_str()), (0, 0, ""));
        assert_eq!(actions, LABEL_ACTIONS.iter().map(|(_, l)| l.to_string()).collect::<Vec<String>>());
        assert_eq!(actions[0], "Add spot elevation");
        assert_eq!(actions[5], "Delete all labels");
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Spot / Slope Labels", "Apply"));
        assert!(info(&def).iter().any(|t| t.contains("redrawn with the surface")), "{:?}", info(&def));
    }

    /// User-choices B2: a click on the end of a finished two-point slope
    /// starts the next slope there (a run along a path); the same click
    /// again takes that start back; on an unfinished slope's start it is a
    /// take-back as in every pick; the other label kinds are untouched.
    #[test]
    fn a_click_on_a_finished_slopes_end_starts_the_next_slope_there() {
        let (a, b, c) = ([0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [20.0, 5.0, 0.0]);
        let near_b = [10.1, 0.1, 0.0];
        let mut d = SurfLabelDialog::new(vec!["EG".into()], vec![0]);
        let line = label_add(&mut d, 0, 2, &[a, b, near_b, c]);
        assert_eq!(line, "RD_SURFLABEL EG SLOPE2 AT=0,0;10,0;10,0;20,5", "the next slope starts exactly on the last end");

        let mut picks = vec![a, b];
        assert!(label_pick_prompt("EG", "SLOPE2", 2).contains(CHAIN_HINT));
        let red = |ws: &[PreviewWire]| ws.iter().any(|w| matches!(w, PreviewWire::Polyline { color, .. } if *color == Some(crate::station_pick::REFUSED)));
        assert!(!red(&label_pick_wires("SLOPE2", &picks, near_b)), "nothing is taken back there, so nothing is red");
        label_click("SLOPE2", &mut picks, near_b);
        assert_eq!(picks, [a, b, b]);
        assert!(label_pick_prompt("EG", "SLOPE2", 3).contains(crate::station_pick::TAKE_BACK_HINT));
        assert!(red(&label_pick_wires("SLOPE2", &picks, near_b)), "the unfinished start is taken back by a click");
        label_click("SLOPE2", &mut picks, near_b);
        assert_eq!(picks, [a, b], "the second click takes the start back, never the finished slope");

        let mut spots = vec![a, b];
        label_click("SPOT", &mut spots, near_b);
        assert_eq!(spots, [a], "a spot label still takes its last pick back");
    }

    /// OK for an add keeps the line, picks the points and dispatches the
    /// typed form once (AT=); list and delete dispatch at OK. The typed
    /// parser reads back exactly the surface, action and points shown.
    #[test]
    fn surf_label_dialog_ok() {
        let adds: [(usize, &[[f64; 3]], &str); 3] = [
            (0, &[[1.0, 2.0, 0.0], [3.0, 4.0, 0.0]], "RD_SURFLABEL EG SPOT AT=1,2;3,4"),
            (1, &[[1.0, 2.0, 0.0]], "RD_SURFLABEL EG SLOPE AT=1,2"),
            (2, &[[1.0, 2.0, 0.0], [3.0, 4.0, 0.0], [5.0, 6.0, 0.0], [7.0, 8.0, 0.0]], "RD_SURFLABEL EG SLOPE2 AT=1,2;3,4;5,6;7,8"),
        ];
        for (action, picks, want) in adds {
            let mut d = SurfLabelDialog::new(vec!["EG".into()], vec![3]);
            let line = label_add(&mut d, 0, action, picks);
            assert_eq!(line, want);
            let a = LabelArgs::parse(line.strip_prefix("RD_SURFLABEL ").unwrap()).unwrap();
            assert_eq!(a.name, "EG");
            assert_eq!(a.kind.as_deref(), Some(LABEL_ACTIONS[action].0));
            assert!(a.del.is_none() && a.at.is_some());
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
        }
        // List and delete have nothing to pick: OK dispatches them at once.
        for (action, number, want) in [(3, "", "RD_SURFLABEL EG LIST"), (4, "2", "RD_SURFLABEL EG DEL=2"), (5, "", "RD_SURFLABEL EG DEL=*")] {
            let mut d = SurfLabelDialog::new(vec!["EG".into()], vec![3]);
            let line = label_line(&mut d, 0, action, number);
            assert_eq!(line, want);
            let a = LabelArgs::parse(line.strip_prefix("RD_SURFLABEL ").unwrap()).unwrap();
            assert_eq!(a.name, "EG");
            assert_eq!(a.kind.as_deref(), if action == 3 { Some("LIST") } else { None });
            assert_eq!(a.del.as_deref(), match action { 4 => Some("2"), 5 => Some("*"), _ => None });
            assert!(a.at.is_none());
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
        }
        // A name with spaces rides as words; an underscore name is itself.
        let mut d = SurfLabelDialog::new(vec!["Main Road".into()], vec![1]);
        assert_eq!(label_add(&mut d, 0, 0, &[[1.0, 2.0, 0.0]]), "RD_SURFLABEL Main Road SPOT AT=1,2");
        let mut d = SurfLabelDialog::new(vec!["old_ground".into()], vec![1]);
        let line = label_add(&mut d, 0, 2, &[[1.0, 2.0, 0.0], [3.0, 4.0, 0.0]]);
        assert_eq!(line, "RD_SURFLABEL old_ground SLOPE2 AT=1,2;3,4");
        assert_eq!(LabelArgs::parse(line.strip_prefix("RD_SURFLABEL ").unwrap()).unwrap().name, "old_ground");
    }

    /// The dispatched line names the surface exactly, and the typed lookup
    /// finds that surface (spaces or a real `_`), not its `_`-as-space twin.
    #[test]
    fn surf_label_dialog_names() {
        use civil_engine::surface::SurfaceLabel;
        let p = crate::project::tests::temp_project("surflabelnames");
        p.save_surface(&extract_surface("Old Ground", SurfaceStyle::default())).unwrap();
        p.save_surface(&extract_surface("old_ground", SurfaceStyle::default())).unwrap();
        p.save_surface_labels("Old Ground", &[SurfaceLabel::Spot { at: [5.0, 5.0] }]).unwrap();
        let mut d = SurfLabelDialog::from_project(&p).expect("surfaces");
        assert_eq!(d.surfaces, ["Old Ground", "old_ground"]);
        assert_eq!(d.counts, [1, 0]);
        let (names, ..) = label_shown(&d);
        assert_eq!(names, ["Old Ground (1 label)", "old_ground (0 labels)"]);

        let line = label_add(&mut d, 0, 0, &[[5.0, 5.0, 0.0]]);
        assert_eq!(line, "RD_SURFLABEL Old Ground SPOT AT=5,5");
        let a = LabelArgs::parse(line.strip_prefix("RD_SURFLABEL ").unwrap()).unwrap();
        assert_eq!(p.surface(&a.name).unwrap().name, "Old Ground");

        let line = label_line(&mut d, 1, 3, "");
        assert_eq!(line, "RD_SURFLABEL old_ground LIST");
        let a = LabelArgs::parse(line.strip_prefix("RD_SURFLABEL ").unwrap()).unwrap();
        assert_eq!(p.surface(&a.name).unwrap().name, "old_ground");

        // The delete count is read from the project when OK is pressed.
        let mut d = SurfLabelDialog::from_project(&p).unwrap();
        assert_eq!(d.counts[0], 1);
        p.save_surface_labels("Old Ground", &[SurfaceLabel::Spot { at: [5.0, 5.0] }, SurfaceLabel::Spot { at: [7.0, 7.0] }]).unwrap();
        assert!(matches!(label_submit(&mut d, 0, 4, "3"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("from 1 to 2"), "{:?}", d.error);
        assert_eq!(label_line(&mut d, 0, 4, "2"), "RD_SURFLABEL Old Ground DEL=2");
    }

    /// Values the command would refuse reopen the dialog with the message and
    /// the values as given; Cancel changes nothing.
    #[test]
    fn surf_label_dialog_bad_and_cancel() {
        // A delete needs a number in range.
        let mut d = SurfLabelDialog::new(vec!["EG".into()], vec![3]);
        for (number, want) in [("", "give the label number"), ("x", "give a label number"), ("0", "from 1 to 3"), ("4", "from 1 to 3")] {
            assert!(matches!(label_submit(&mut d, 0, 4, number), CommandStep::NeedPoint), "{number:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{number:?}: {:?}", d.error);
            assert_eq!(d.number, number.trim());
            let def = d.modal_dialog().unwrap();
            assert!(info(&def).iter().any(|t| t.starts_with("Not applied:")));
            let (_, _, _, ai, shown) = label_shown(&d);
            assert_eq!((ai, shown.as_str()), (4, number.trim()));
        }
        // A surface with no labels can't delete one or all; LIST is fine.
        let mut d = SurfLabelDialog::new(vec!["Empty".into()], vec![0]);
        assert!(matches!(label_submit(&mut d, 0, 4, "1"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("no labels to delete"), "{:?}", d.error);
        assert!(matches!(label_submit(&mut d, 0, 5, ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("no labels to delete"), "{:?}", d.error);
        assert_eq!(label_line(&mut d, 0, 3, ""), "RD_SURFLABEL Empty LIST");

        // A surface name the typed line can't carry: =, #, or whitespace the
        // typed form would collapse.
        for name in ["A=B", "#A", "Road #1", "A  B", "A\tB"] {
            let mut d = SurfLabelDialog::new(vec![name.into()], vec![1]);
            assert!(matches!(label_submit(&mut d, 0, 0, ""), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
            assert_eq!(d.surfaces[0], name);
        }

        // After an add's OK, Enter with nothing picked cancels; a lone
        // two-point slope start is dropped, so it cancels too.
        let mut d = SurfLabelDialog::new(vec!["EG".into()], vec![1]);
        assert!(matches!(label_submit(&mut d, 0, 0, ""), CommandStep::NeedPoint));
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        assert!(d.modal_dialog().is_none());
        let mut d = SurfLabelDialog::new(vec!["EG".into()], vec![1]);
        assert!(matches!(label_submit(&mut d, 0, 2, ""), CommandStep::NeedPoint));
        let _ = d.on_point([1.0, 2.0, 0.0]);
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        assert!(d.picks.is_empty());
        assert!(d.modal_dialog().is_none());

        // Cancel: nothing dispatched.
        let mut d = SurfLabelDialog::new(vec!["EG".into()], vec![1]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// A surface whose name ends in an action word is carried by an add (the
    /// action word comes last), but not by a delete: the line would read as
    /// name "Main" + a SPOT/SLOPE action. OK then reopens with the message
    /// and writes nothing; a surface called SPOT can't be deleted either.
    #[test]
    fn surf_label_dialog_name_ends_in_action() {
        for (action, number) in [(4, "1"), (5, "")] {
            let mut d = SurfLabelDialog::new(vec!["Main SLOPE".into()], vec![2]);
            assert!(matches!(label_submit(&mut d, 0, action, number), CommandStep::NeedPoint), "{action}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{action}: {:?}", d.error);
            assert_eq!(d.number, number);
            let def = d.modal_dialog().unwrap();
            assert!(info(&def).iter().any(|t| t.starts_with("Not applied:")), "{action}");
            let (_, si, _, ai, shown) = label_shown(&d);
            assert_eq!((si, ai, shown.as_str()), (0, action, number));
        }
        // Adds and LIST read back as built, so they still dispatch (the adds
        // after their pick).
        for (action, picks, want) in [
            (0, &[[1.0, 2.0, 0.0]][..], "RD_SURFLABEL Main SLOPE SPOT AT=1,2"),
            (1, &[[1.0, 2.0, 0.0]][..], "RD_SURFLABEL Main SLOPE SLOPE AT=1,2"),
            (2, &[[1.0, 2.0, 0.0], [3.0, 4.0, 0.0]][..], "RD_SURFLABEL Main SLOPE SLOPE2 AT=1,2;3,4"),
        ] {
            let mut d = SurfLabelDialog::new(vec!["Main SLOPE".into()], vec![2]);
            assert_eq!(label_add(&mut d, 0, action, picks), want);
        }
        let mut d = SurfLabelDialog::new(vec!["Main SLOPE".into()], vec![2]);
        assert_eq!(label_line(&mut d, 0, 3, ""), "RD_SURFLABEL Main SLOPE LIST");
        // A surface named after an action word: its delete would read the
        // name as the action (or as no name at all).
        for (name, action) in [("SPOT", 4), ("SPOT", 5), ("Main SPOT", 4)] {
            let mut d = SurfLabelDialog::new(vec![name.into()], vec![2]);
            assert!(matches!(label_submit(&mut d, 0, action, "1"), CommandStep::NeedPoint), "{name}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name}: {:?}", d.error);
            assert_eq!(d.surfaces[0], name);
        }
    }

    /// A surface from points with the given edits, as stored.
    fn edited_surface(name: &str, edits: Vec<civil_engine::surface::SurfaceEdit>) -> civil_engine::surface::SurfaceData {
        use civil_engine::surface::{Definition, SurfaceData, Tin};
        let tin = Tin { vertices: vec![[0.0, 0.0, 100.0], [10.0, 0.0, 100.0], [0.0, 10.0, 100.0]], triangles: vec![[0, 1, 2]] };
        SurfaceData {
            name: name.into(),
            desc: None,
            definition: Definition::Points { groups: vec!["*".into()], breaklines: vec![], contours: vec![], objects: vec![], max_length: 500.0, max_angle: 180.0 },
            style: SurfaceStyle::default(),
            edits,
            boundaries: vec![],
            base: None,
            tin,
        }
    }

    fn edit_submit(d: &mut SurfEditsDialog, surface: usize, action: usize, number: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("surface".to_string(), DialogValue::Choice { index: surface, text: d.surfaces[surface].clone() }),
            ("action".to_string(), DialogValue::Choice { index: action, text: EDIT_ACTIONS[action].1.into() }),
            ("number".to_string(), DialogValue::Text(number.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn edit_line(d: &mut SurfEditsDialog, surface: usize, action: usize, number: &str) -> String {
        match edit_submit(d, surface, action, number) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// A dropdown's options and chosen index.
    fn choice_shown(def: &DialogDef, id: &str) -> (Vec<String>, usize) {
        match def.rows.iter().flat_map(|r| r.controls.iter()).find(|c| c.id() == Some(id)) {
            Some(DialogControl::Choice { options, default_index, .. }) => (options.clone(), *default_index),
            other => panic!("no choice {id}: {other:?}"),
        }
    }

    /// A text field's shown value.
    fn text_shown(def: &DialogDef, id: &str) -> String {
        match def.rows.iter().flat_map(|r| r.controls.iter()).find(|c| c.id() == Some(id)) {
            Some(DialogControl::Text { default, .. }) => default.clone(),
            other => panic!("no text {id}: {other:?}"),
        }
    }

    /// A checkbox's shown state.
    fn checkbox_shown(def: &DialogDef, id: &str) -> bool {
        match def.rows.iter().flat_map(|r| r.controls.iter()).find(|c| c.id() == Some(id)) {
            Some(DialogControl::Checkbox { default, .. }) => *default,
            other => panic!("no checkbox {id}: {other:?}"),
        }
    }

    /// Every surface (with its edit counts), the three actions, a blank
    /// number and every surface's numbered edits as listed at first open.
    #[test]
    fn surf_edits_dialog_fill() {
        let mut d = SurfEditsDialog::new(
            vec!["EG".into(), "Finished Grade".into()],
            vec![vec!["raise by +0.500".into()], vec!["smooth (2 iterations, lambda 0.5)".into(), "raise by -1.000".into()]],
        );
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("List / Undo Edits", "Apply"));
        assert_eq!(choice_shown(&def, "surface"), (vec!["EG (1 edit)".to_string(), "Finished Grade (2 edits)".to_string()], 0));
        assert_eq!(choice_shown(&def, "action"), (EDIT_ACTIONS.iter().map(|(_, l)| l.to_string()).collect(), 0));
        assert_eq!(choice_shown(&def, "action").0[0], "List edits");
        assert_eq!(choice_shown(&def, "action").0[2], "Delete all edits");
        assert_eq!(text_shown(&def, "number"), "");
        let all = info(&def).join("|");
        assert!(all.contains("'EG' edits (1):\n  1: raise by +0.500"), "{all}");
        assert!(all.contains("'Finished Grade' edits (2):\n  1: smooth (2 iterations, lambda 0.5)\n  2: raise by -1.000"), "{all}");
        assert!(all.contains("cannot take them back"), "{all}");

        // The host has no on-change hook: both lists stay at first open, and
        // the choice still reopens on the surface picked last.
        assert!(matches!(edit_submit(&mut d, 1, 1, "9"), CommandStep::NeedPoint));
        let def = d.modal_dialog().unwrap();
        let all = info(&def).join("|");
        assert!(all.contains("'EG' edits (1):\n  1: raise by +0.500"), "{all}");
        assert!(all.contains("'Finished Grade' edits (2):\n  1: smooth"), "{all}");
        assert_eq!(choice_shown(&def, "surface").1, 1);
    }

    /// OK dispatches the typed form for the surface, action and number shown;
    /// the typed parser reads back exactly those.
    #[test]
    fn surf_edits_dialog_ok() {
        let edits = vec![vec!["raise by +0.500".into(), "raise by -1.000".into()]];
        let lines = [(0, "", "RD_SURFEDITS EG"), (1, "2", "RD_SURFEDITS EG DEL=2"), (2, "", "RD_SURFEDITS EG DEL=*")];
        for (action, number, want) in lines {
            let mut d = SurfEditsDialog::new(vec!["EG".into()], edits.clone());
            assert_eq!(edit_line(&mut d, 0, action, number), want);
            let a = SurfEditsArgs::parse(want.strip_prefix("RD_SURFEDITS ").unwrap());
            assert_eq!(a.name, "EG");
            assert_eq!(a.del.as_deref(), match action { 0 => None, 1 => Some("2"), _ => Some("*") });
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
        }
        // A name with spaces rides as words; an underscore name is itself.
        let mut d = SurfEditsDialog::new(vec!["Main Road".into()], edits.clone());
        assert_eq!(edit_line(&mut d, 0, 0, ""), "RD_SURFEDITS Main Road");
        let mut d = SurfEditsDialog::new(vec!["old_ground".into()], edits.clone());
        assert_eq!(edit_line(&mut d, 0, 2, ""), "RD_SURFEDITS old_ground DEL=*");

        // The delete count is read from the project when OK is pressed.
        let p = crate::project::tests::temp_project("surfeditsnames");
        p.save_surface(&edited_surface("Old Ground", vec![civil_engine::surface::SurfaceEdit::Raise { dz: 0.5 }])).unwrap();
        let mut d = SurfEditsDialog::from_project(&p).expect("surfaces");
        assert_eq!((d.surfaces.as_slice(), d.edits[0].len()), (&["Old Ground".to_string()][..], 1));
        p.save_surface(&edited_surface("Old Ground", vec![civil_engine::surface::SurfaceEdit::Raise { dz: 0.5 }, civil_engine::surface::SurfaceEdit::Raise { dz: -1.0 }])).unwrap();
        assert!(matches!(edit_submit(&mut d, 0, 1, "3"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("from 1 to 2"), "{:?}", d.error);
        // The count in the choice is read from the project too.
        let def = d.modal_dialog().unwrap();
        assert_eq!(choice_shown(&def, "surface"), (vec!["Old Ground (2 edits)".to_string()], 0));
        assert!(info(&def).join("|").contains("'Old Ground' edits (2):"), "{:?}", info(&def));
        assert_eq!(edit_line(&mut d, 0, 1, "2"), "RD_SURFEDITS Old Ground DEL=2");
    }

    /// Values the command would refuse reopen the dialog with the message and
    /// the values as given; Cancel changes nothing.
    #[test]
    fn surf_edits_dialog_bad_and_cancel() {
        // A delete needs a number in range.
        let edits = vec![vec!["raise by +0.500".into(), "raise by -1.000".into(), "raise by +2.000".into()]];
        let mut d = SurfEditsDialog::new(vec!["EG".into()], edits);
        for (number, want) in [("", "give the edit number"), ("x", "give an edit number"), ("0", "from 1 to 3"), ("4", "from 1 to 3")] {
            assert!(matches!(edit_submit(&mut d, 0, 1, number), CommandStep::NeedPoint), "{number:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{number:?}: {:?}", d.error);
            assert_eq!(d.number, number.trim());
            let def = d.modal_dialog().unwrap();
            assert!(info(&def).iter().any(|t| t.starts_with("Not applied:")));
        }
        // A surface with no edits can't delete one or all; listing it is fine.
        let mut d = SurfEditsDialog::new(vec!["Empty".into()], vec![vec![]]);
        assert!(matches!(edit_submit(&mut d, 0, 1, "1"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("no edits to delete"), "{:?}", d.error);
        assert!(info(&d.modal_dialog().unwrap()).iter().any(|t| t.contains("'Empty': no edits.")), "{:?}", d.error);
        assert!(matches!(edit_submit(&mut d, 0, 2, ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("no edits to delete"), "{:?}", d.error);
        assert_eq!(edit_line(&mut d, 0, 0, ""), "RD_SURFEDITS Empty");

        // An imported TIN that keeps no copy of itself can't take edits back.
        let p = crate::project::tests::temp_project("surfeditsbad");
        p.save_surface(&extract_surface("Tin", SurfaceStyle::default())).unwrap();
        let mut d = SurfEditsDialog::from_project(&p).unwrap();
        for (action, number) in [(1, "1"), (2, "")] {
            assert!(matches!(edit_submit(&mut d, 0, action, number), CommandStep::NeedPoint), "{action}");
            assert!(d.error.as_deref().unwrap().contains("imported as a TIN"), "{action}: {:?}", d.error);
        }
        // Listing it is fine.
        assert_eq!(edit_line(&mut d, 0, 0, ""), "RD_SURFEDITS Tin");

        // A surface name the typed line can't carry: whitespace it collapses,
        // or a word it reads as the delete option.
        for name in ["A  B", "A\tB", "DEL=2", "A DEL=2"] {
            let mut d = SurfEditsDialog::new(vec![name.into()], vec![vec!["raise by +0.500".into()]]);
            assert!(matches!(edit_submit(&mut d, 0, 0, ""), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
            assert_eq!(d.surfaces[0], name);
        }

        // Cancel: nothing dispatched.
        let mut d = SurfEditsDialog::new(vec!["EG".into()], vec![vec!["raise by +0.500".into()]]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn boundary_surface(name: &str, boundaries: Vec<civil_engine::surface::Boundary>) -> civil_engine::surface::SurfaceData {
        let mut s = edited_surface(name, vec![]);
        s.boundaries = boundaries;
        s
    }

    fn boundary_square(name: &str, kind: BoundaryKind, nd: bool, size: f64) -> civil_engine::surface::Boundary {
        use civil_engine::Point;
        civil_engine::surface::Boundary::new(name, kind, nd, &[Point::new(0.0, 0.0), Point::new(0.0, size), Point::new(size, size), Point::new(size, 0.0)]).unwrap()
    }

    fn boundary_submit(d: &mut SurfBoundaryDialog, surface: usize, action: usize, kind: usize, nd: bool, name: &str, number: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("surface".to_string(), DialogValue::Choice { index: surface, text: d.surfaces[surface].clone() }),
            ("action".to_string(), DialogValue::Choice { index: action, text: BOUNDARY_ACTIONS[action].1.into() }),
            ("type".to_string(), DialogValue::Choice { index: kind, text: BOUNDARY_TYPES[kind].1.into() }),
            ("nondestructive".to_string(), DialogValue::Bool(nd)),
            ("name".to_string(), DialogValue::Text(name.into())),
            ("number".to_string(), DialogValue::Text(number.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn boundary_ok(d: &mut SurfBoundaryDialog, surface: usize, action: usize, kind: usize, nd: bool, name: &str, number: &str) -> String {
        match boundary_submit(d, surface, action, kind, nd, name, number) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// OK must not dispatch an add: a Dispatch may not lead into the pick, or
    /// the host's Enter would cancel it. It opens the pick, then one dispatch.
    fn boundary_add(d: &mut SurfBoundaryDialog, surface: usize, kind: usize, nd: bool, name: &str, picked: &[u64]) -> String {
        let step = boundary_submit(d, surface, 0, kind, nd, name, "");
        assert!(matches!(step, CommandStep::NeedPoint), "OK must not dispatch before the pick: {step:?}");
        assert!(d.modal_dialog().is_none(), "the dialog closes at OK");
        assert!(d.is_selection_gathering() && d.accepts_drag_selection(), "the pick follows OK");
        let handles: Vec<Handle> = picked.iter().map(|h| Handle::from(*h)).collect();
        let _ = d.on_selection_complete(handles);
        match d.on_enter() {
            CommandStep::Dispatch(l) => {
                assert!(matches!(d.on_enter(), CommandStep::Done), "one dispatch only");
                l
            }
            other => panic!("expected a dispatch after the pick, got {other:?}"),
        }
    }

    /// Every surface (its boundaries numbered under its name), the four
    /// actions, the three types, a blank name and number.
    #[test]
    fn surf_boundary_dialog_fill() {
        let mut d = SurfBoundaryDialog::new(
            vec!["EG".into(), "Finished Grade".into(), "Empty".into()],
            vec![
                vec!["1: outer 'Outer 1', destructive, 4 vertices, 8100.000 m²".into()],
                vec!["1: hide 'Hide 1', destructive, 4 vertices, 100.000 m²".into(), "2: show 'Show 1', non-destructive, 4 vertices, 25.000 m²".into()],
                vec![],
            ],
        );
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Add Data: Boundaries", "Apply"));
        assert_eq!(choice_shown(&def, "surface"), (vec!["EG".to_string(), "Finished Grade".to_string(), "Empty".to_string()], 0));
        assert_eq!(choice_shown(&def, "action"), (BOUNDARY_ACTIONS.iter().map(|(_, l)| l.to_string()).collect(), 0));
        assert_eq!(choice_shown(&def, "action").0[0], "Add boundaries");
        assert_eq!(choice_shown(&def, "action").0[3], "Delete all boundaries");
        assert_eq!(choice_shown(&def, "type"), (vec!["Outer".to_string(), "Hide".to_string(), "Show".to_string()], 0));
        assert!(!checkbox_shown(&def, "nondestructive"));
        assert_eq!(text_shown(&def, "name"), "Outer 1", "the name a boundary added with none gets");
        assert_eq!(text_shown(&def, "number"), "");
        let all = info(&def).join("|");
        assert!(all.contains("'EG' boundaries (1):\n  1: outer 'Outer 1'"), "{all}");
        assert!(all.contains("'Finished Grade' boundaries (2):\n  1: hide 'Hide 1', destructive, 4 vertices, 100.000 m²\n  2: show 'Show 1', non-destructive, 4 vertices, 25.000 m²"), "{all}");
        assert!(all.contains("'Empty': no boundaries."), "{all}");
        assert!(all.contains("saved with the project"), "{all}");

        // The host has no on-change hook: both lists stay at first open, and
        // the choice reopens on the surface picked last.
        assert!(matches!(boundary_submit(&mut d, 1, 2, 0, false, "", "9"), CommandStep::NeedPoint));
        let def = d.modal_dialog().unwrap();
        let all = info(&def).join("|");
        assert!(all.contains("'EG' boundaries (1):"), "{all}");
        assert!(all.contains("'Finished Grade' boundaries (2):"), "{all}");
        assert_eq!(choice_shown(&def, "surface").1, 1);
    }

    /// OK for an add keeps the line, picks the polylines and dispatches the
    /// typed form once; list and delete dispatch at OK. The typed parser
    /// reads back exactly the surface, action and values shown.
    #[test]
    fn surf_boundary_dialog_ok() {
        let bounds = vec![vec!["1: outer 'Outer 1', destructive, 4 vertices, 8100.000 m²".into(), "2: hide 'Hide 1', destructive, 4 vertices, 100.000 m²".into()]];
        let adds = [
            (0, false, "", "TYPE=OUTER NONDESTRUCTIVE=NO"),
            (1, true, "", "TYPE=HIDE NONDESTRUCTIVE=YES"),
            (2, false, "", "TYPE=SHOW NONDESTRUCTIVE=NO"),
            (0, false, "My Boundary", "TYPE=OUTER NONDESTRUCTIVE=NO NAME=My_Boundary"),
        ];
        for (kind, nd, name, rest) in adds {
            let mut d = SurfBoundaryDialog::new(vec!["EG".into()], bounds.clone());
            let line = boundary_add(&mut d, 0, kind, nd, name, &[0x2A, 0x2B]);
            assert_eq!(line, format!("RD_SURFBOUNDARY #2A,2B EG {rest}"));
            let a = SurfBoundaryArgs::parse(line.strip_prefix("RD_SURFBOUNDARY ").unwrap()).unwrap();
            assert_eq!(a.name, "EG");
            assert_eq!(a.kind, BOUNDARY_TYPES[kind].2, "{line}");
            assert_eq!(a.nd, nd, "{line}");
            assert_eq!(a.bname.as_deref(), if name.is_empty() { None } else { Some(name) }, "{line}");
            assert_eq!(a.hex.as_deref(), Some("2A,2B"), "{line}");
            assert!(!a.list && a.del.is_none(), "{line}");
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
        }
        // List and delete have nothing to pick: OK dispatches them at once.
        let lines = [
            (1, 0, false, "", "", "RD_SURFBOUNDARY EG LIST"),
            (2, 0, false, "", "2", "RD_SURFBOUNDARY EG DEL=2"),
            (3, 0, false, "", "", "RD_SURFBOUNDARY EG DEL=*"),
        ];
        for (action, kind, nd, name, number, want) in lines {
            let mut d = SurfBoundaryDialog::new(vec!["EG".into()], bounds.clone());
            assert_eq!(boundary_ok(&mut d, 0, action, kind, nd, name, number), want);
            let a = SurfBoundaryArgs::parse(want.strip_prefix("RD_SURFBOUNDARY ").unwrap()).unwrap();
            assert_eq!(a.name, "EG");
            let kind_of = BOUNDARY_ACTIONS[action].0;
            assert_eq!(a.list, kind_of == "LIST", "{want}");
            assert_eq!(a.del.as_deref(), match kind_of { "DEL" => Some("2"), "DEL*" => Some("*"), _ => None }, "{want}");
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
        }
        // A surface name with spaces rides as words; an underscore name is
        // itself; a boundary name with runs of spaces reads back as given.
        let mut d = SurfBoundaryDialog::new(vec!["Main Road".into()], bounds.clone());
        assert_eq!(boundary_ok(&mut d, 0, 1, 0, false, "", ""), "RD_SURFBOUNDARY Main Road LIST");
        let mut d = SurfBoundaryDialog::new(vec!["old_ground".into()], bounds.clone());
        assert_eq!(boundary_ok(&mut d, 0, 3, 0, false, "", ""), "RD_SURFBOUNDARY old_ground DEL=*");
        let mut d = SurfBoundaryDialog::new(vec!["EG".into()], bounds.clone());
        assert_eq!(boundary_add(&mut d, 0, 0, false, "My  Boundary", &[0x2A]), "RD_SURFBOUNDARY #2A EG TYPE=OUTER NONDESTRUCTIVE=NO NAME=My__Boundary");
        let mut d = SurfBoundaryDialog::new(vec!["Main Road".into()], bounds.clone());
        assert_eq!(boundary_add(&mut d, 0, 0, false, "", &[0x2A]), "RD_SURFBOUNDARY #2A Main Road TYPE=OUTER NONDESTRUCTIVE=NO");

        // The boundary count is read from the project when OK is pressed.
        let p = crate::project::tests::temp_project("surfboundarynames");
        let one = vec![boundary_square("Outer 1", BoundaryKind::Outer, false, 90.0)];
        p.save_surface(&boundary_surface("Old Ground", one)).unwrap();
        let mut d = SurfBoundaryDialog::from_project(&p).expect("surfaces");
        assert_eq!((d.surfaces.as_slice(), d.boundaries[0].len()), (&["Old Ground".to_string()][..], 1));
        let two = vec![boundary_square("Outer 1", BoundaryKind::Outer, false, 90.0), boundary_square("Hide 1", BoundaryKind::Hide, false, 10.0)];
        p.save_surface(&boundary_surface("Old Ground", two.clone())).unwrap();
        assert!(matches!(boundary_submit(&mut d, 0, 2, 0, false, "", "3"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("from 1 to 2"), "{:?}", d.error);
        // The list is read from the project too.
        let def = d.modal_dialog().unwrap();
        let all = info(&def).join("|");
        assert!(all.contains(&format!("'Old Ground' boundaries (2):\n  {}", boundary_line(1, &two[0]))), "{all}");
        assert!(all.contains(&boundary_line(2, &two[1])), "{all}");
        assert_eq!(boundary_ok(&mut d, 0, 2, 0, false, "", "2"), "RD_SURFBOUNDARY Old Ground DEL=2");
    }

    /// Values the command would refuse reopen the dialog with the message and
    /// the values as given; Cancel changes nothing.
    #[test]
    fn surf_boundary_dialog_bad_and_cancel() {
        let bounds = vec![vec!["1: outer 'Outer 1', destructive, 4 vertices, 8100.000 m²".into(), "2: hide 'Hide 1', destructive, 4 vertices, 100.000 m²".into()]];
        // A delete needs a number in range.
        let mut d = SurfBoundaryDialog::new(vec!["EG".into()], bounds.clone());
        for (number, want) in [("", "give the boundary number"), ("x", "give a boundary number"), ("0", "from 1 to 2"), ("3", "from 1 to 2")] {
            assert!(matches!(boundary_submit(&mut d, 0, 2, 0, false, "", number), CommandStep::NeedPoint), "{number:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{number:?}: {:?}", d.error);
            assert_eq!(d.number, number.trim());
            let def = d.modal_dialog().unwrap();
            assert!(info(&def).iter().any(|t| t.starts_with("Not applied:")));
        }
        // A surface with no boundaries can't delete one or all; listing it is fine.
        let mut d = SurfBoundaryDialog::new(vec!["Empty".into()], vec![vec![]]);
        assert!(matches!(boundary_submit(&mut d, 0, 2, 0, false, "", "1"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("no boundaries to delete"), "{:?}", d.error);
        assert!(info(&d.modal_dialog().unwrap()).iter().any(|t| t.contains("'Empty': no boundaries.")), "{:?}", d.error);
        assert!(matches!(boundary_submit(&mut d, 0, 3, 0, false, "", ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("no boundaries to delete"), "{:?}", d.error);
        assert_eq!(boundary_ok(&mut d, 0, 1, 0, false, "", ""), "RD_SURFBOUNDARY Empty LIST");

        // A surface name the typed line can't carry: whitespace it collapses,
        // or a word it reads as an option or a pick.
        for name in ["A  B", "A\tB", "TYPE=HIDE", "A DEL=2", "#2A"] {
            let mut d = SurfBoundaryDialog::new(vec![name.into()], bounds.clone());
            assert!(matches!(boundary_submit(&mut d, 0, 1, 0, false, "", ""), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
            assert_eq!(d.surfaces[0], name);
        }
        // A boundary name holding an underscore can't be typed back as itself.
        let mut d = SurfBoundaryDialog::new(vec!["EG".into()], bounds.clone());
        assert!(matches!(boundary_submit(&mut d, 0, 0, 0, false, "My_Boundary", ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("can't carry"), "{:?}", d.error);
        assert_eq!(d.name, "My_Boundary");

        // After an add's OK, Enter with nothing picked cancels.
        let mut d = SurfBoundaryDialog::new(vec!["EG".into()], bounds.clone());
        assert!(matches!(boundary_submit(&mut d, 0, 0, 0, false, "", ""), CommandStep::NeedPoint));
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        assert!(d.modal_dialog().is_none());

        // Cancel: nothing dispatched.
        let mut d = SurfBoundaryDialog::new(vec!["EG".into()], bounds);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn create_submit(d: &mut SurfCreateDialog, name: &str, ticks: &[usize], len: f64, angle: f64) -> CommandStep {
        let mut v = std::collections::HashMap::from([
            ("name".to_string(), DialogValue::Text(name.into())),
            ("maxlen".to_string(), DialogValue::Number(len)),
            ("maxangle".to_string(), DialogValue::Number(angle)),
        ]);
        for i in 0..d.groups.len() {
            v.insert(format!("group{i}"), DialogValue::Bool(ticks.contains(&i)));
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn info(def: &DialogDef) -> Vec<String> {
        def.rows.iter().flat_map(|r| r.controls.iter()).filter_map(|c| match c {
            DialogControl::InfoText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
    }

    fn create_dialog() -> SurfCreateDialog {
        SurfCreateDialog::new(vec!["EG".into(), "Surface 1".into()], vec!["Ground Shots".into(), "TOPO".into()])
    }

    /// The typed name is read as the dialog's is: a `=` would read back as
    /// an option and a leading `#` as a pick, so both are refused.
    #[test]
    fn surf_create_typed_name() {
        assert_eq!(surface_name("New Ground".into()).unwrap(), "New Ground");
        assert!(surface_name("bad=name".into()).unwrap_err().contains("can't hold ="));
        assert!(surface_name("#5".into()).unwrap_err().contains("start with #"));
    }

    /// RD_SURFCREATE's dialog: EG or the next free name, defaults, the
    /// surfaces listed and one tick per point group.
    #[test]
    fn surf_create_dialog_fill() {
        let d = SurfCreateDialog::new(vec![], vec![]);
        assert_eq!((d.name.as_str(), d.ticked.len(), d.max_len, d.max_angle), ("EG", 0, 500.0, 180.0));
        let all = info(&d.modal_dialog().unwrap()).join("|");
        assert!(!all.contains("Surfaces:") && all.contains("all points (the project has no point groups)"), "{all}");
        let d = create_dialog();
        assert_eq!(d.name, "Surface 2");
        let def = d.modal_dialog().unwrap();
        let all = info(&def).join("|");
        assert!(!all.contains("Surfaces:") && all.contains("rebuilt, keeping its style"), "{all}");
        let json = serde_json::to_string(&def).unwrap();
        assert!(json.contains("Ground Shots") && json.contains("none ticked: all points") && json.contains("Longest edge (m)"), "{json}");
    }

    /// GROUP= carries each group as one `_`-for-space token: choosing the
    /// spaced name when the literal `_` one exists would read the wrong
    /// group.
    #[test]
    fn surf_create_dialog_refuses_a_group_that_reads_as_another() {
        let mut d = SurfCreateDialog::new(vec![], vec!["Ground Shots".into(), "Ground_Shots".into()]);
        assert!(matches!(create_submit(&mut d, "S", &[0], 500.0, 180.0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("another point group"), "{:?}", d.error);
    }

    /// OK dispatches the typed form, defaults left out, group spaces as _,
    /// and that line reads back to the same values.
    #[test]
    fn surf_create_dialog_ok() {
        let cases: [((&str, &[usize], f64, f64), &str); 4] = [
            (("EG", &[], 500.0, 180.0), "RD_SURFCREATE EG"),
            (("  My  Ground ", &[], 500.0, 180.0), "RD_SURFCREATE My Ground"),
            (("New", &[0, 1], 250.0, 120.0), "RD_SURFCREATE New GROUP=Ground_Shots,TOPO MAXLEN=250 MAXANGLE=120"),
            (("EG", &[1], 500.0, 90.0), "RD_SURFCREATE EG GROUP=TOPO MAXANGLE=90"),
        ];
        for ((n, g, l, a), want) in cases {
            let mut d = create_dialog();
            assert_eq!(line_of(create_submit(&mut d, n, g, l, a)), want);
            assert!(d.modal_dialog().is_none(), "closed after OK");
            assert!(matches!(d.on_enter(), CommandStep::Done));
        }
        // The group with a space reaches GROUP= as the typed form reads it.
        let mut d = create_dialog();
        let line = line_of(create_submit(&mut d, "X", &[0], 500.0, 180.0));
        let g = line.split_whitespace().find_map(|w| w.strip_prefix("GROUP=")).unwrap();
        assert_eq!(g.split(',').map(|g| g.replace('_', " ")).collect::<Vec<_>>(), ["Ground Shots"]);
    }

    #[test]
    fn surf_create_dialog_bad_and_cancel() {
        let cases = [(("", 500.0, 180.0), "needs a name"), (("a=b", 500.0, 180.0), "can't hold ="), (("#5", 500.0, 180.0), "start with #"), (("EG", 500.0, 0.0), "Largest angle '0'"), (("EG", -5.0, 180.0), "Longest edge '-5'")];
        for ((n, l, a), want) in cases {
            let mut d = create_dialog();
            assert!(matches!(create_submit(&mut d, n, &[1], l, a), CommandStep::NeedPoint), "{want}");
            let e = d.error.clone().unwrap();
            assert!(e.contains(want), "{e} / {want}");
            let def = d.modal_dialog().expect("reopened");
            assert!(info(&def).iter().any(|t| t.starts_with("Not created:")));
            assert_eq!((d.name.as_str(), d.ticked.clone(), d.max_len, d.max_angle), (n.trim(), vec![false, true], l, a), "kept");
        }
        let mut d = create_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn legend_surface(name: &str, analysis: Option<AnalysisKind>, legend: bool) -> LegendSurface {
        LegendSurface { name: name.into(), analysis, legend }
    }

    /// EG (elevation analysis, legend), Finished Grade (slope, no legend),
    /// Bare (no analysis, no legend).
    fn legend_dialog() -> SurfLegendDialog {
        SurfLegendDialog::new(vec![
            legend_surface("EG", Some(AnalysisKind::Elevation), true),
            legend_surface("Finished Grade", Some(AnalysisKind::Slope), false),
            legend_surface("Bare", None, false),
        ])
    }

    fn legend_submit(d: &mut SurfLegendDialog, surface: usize, action: usize, at: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("surface".to_string(), DialogValue::Choice { index: surface, text: String::new() }),
            ("action".to_string(), DialogValue::Choice { index: action, text: String::new() }),
            ("at".to_string(), DialogValue::Text(at.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn legend_line(d: &mut SurfLegendDialog, surface: usize, action: usize, at: &str) -> String {
        match legend_submit(d, surface, action, at) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}: {:?}", d.error),
        }
    }

    /// The surfaces with their analysis and legend, the three actions, and
    /// the AT field; a project's stored statuses are listed.
    #[test]
    fn surf_legend_dialog_fill() {
        let d = legend_dialog();
        assert_eq!((d.surface, d.action, d.at.as_str()), (0, 0, ""));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Analysis Legend", "Apply"));
        assert_eq!(
            choice_shown(&def, "surface"),
            (
                vec![
                    "EG (analysis: elevation; legend: yes)".to_string(),
                    "Finished Grade (analysis: slope; legend: no)".into(),
                    "Bare (analysis: none; legend: no)".into(),
                ],
                0
            )
        );
        assert_eq!(choice_shown(&def, "action"), (LEGEND_ACTIONS.iter().map(|s| s.to_string()).collect::<Vec<_>>(), 0));
        assert_eq!(text_shown(&def, "at"), "");
        assert!(d.prompt().contains("Analysis legend"));

        // No surfaces: no dialog. The stored analysis and legend are shown.
        let p = crate::project::tests::temp_project("surflegendfill");
        assert!(SurfLegendDialog::from_project(&p).is_none());
        p.save_surface(&extract_surface("EG", SurfaceStyle::default())).unwrap();
        let d = SurfLegendDialog::from_project(&p).unwrap();
        assert_eq!(choice_shown(&d.modal_dialog().unwrap(), "surface").0, ["EG (analysis: none; legend: no)"]);
        p.save_surface(&extract_surface("Styled", styled())).unwrap();
        let d = SurfLegendDialog::from_project(&p).unwrap();
        assert_eq!(
            choice_shown(&d.modal_dialog().unwrap(), "surface").0,
            ["EG (analysis: none; legend: no)", "Styled (analysis: elevation; legend: yes)"]
        );
    }

    /// Place by click keeps the line, then the dialog's own corner pick
    /// dispatches it once with AT=; Place at and Off dispatch the typed line
    /// at once. The typed parser reads each line back.
    #[test]
    fn surf_legend_dialog_lines() {
        let mut d = legend_dialog();
        assert!(matches!(legend_submit(&mut d, 0, 0, ""), CommandStep::NeedPoint));
        assert_eq!(d.stage, LegendStage::Pick);
        assert_eq!(d.rest, "RD_SURFLEGEND EG");
        assert!(d.modal_dialog().is_none());
        assert_eq!(d.prompt(), "RD_SURFLEGEND  Pick the upper-left corner of the legend:");
        let l = match d.on_point([1.0, 2.0, 0.0]) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        };
        assert_eq!(l, "RD_SURFLEGEND EG AT=1:2");
        assert_eq!(
            surf_legend_args(l.strip_prefix("RD_SURFLEGEND ").unwrap()).unwrap(),
            SurfLegendArgs { name: "EG".into(), hex: None, at: Some(Some([2.0, 1.0])) }
        );
        assert_eq!(d.stage, LegendStage::Done);
        assert!(matches!(d.on_enter(), CommandStep::Done));

        // Place at: one typed AT= line; a spaced name stays words.
        let mut d = legend_dialog();
        assert_eq!(legend_line(&mut d, 1, 1, "100,200"), "RD_SURFLEGEND AT=100,200 Finished Grade");
        assert_eq!(
            surf_legend_args("Finished Grade AT=100,200").unwrap(),
            SurfLegendArgs { name: "Finished Grade".into(), hex: None, at: Some(Some([200.0, 100.0])) }
        );
        // Off.
        let mut d = legend_dialog();
        assert_eq!(legend_line(&mut d, 0, 2, ""), "RD_SURFLEGEND AT=off EG");
        let read = surf_legend_args("AT=off EG").unwrap();
        assert_eq!((read.at, read.name.as_str()), (Some(None), "EG"));
        // The typed form is unchanged: a handle, case, order, repeated AT,
        // and the picked point's x:y form.
        assert_eq!(surf_legend_args("#1F AT=1,2").unwrap().hex.as_deref(), Some("1F"));
        assert_eq!(surf_legend_args("EG at=OFF").unwrap().at, Some(None));
        assert_eq!(surf_legend_args("AT=1,2 AT=3,4 EG").unwrap().at, Some(Some([4.0, 3.0])), "typed x,y, kept as N/E");
        assert_eq!(surf_legend_args("EG AT=7:8").unwrap().at, Some(Some([8.0, 7.0])));
        assert_eq!(surf_legend_args("EG AT=off").unwrap().name, "EG");
        assert_eq!(surf_legend_args("EG STEP=5").unwrap_err(), "Unknown option 'STEP'. RD_SURFLEGEND [surface] [AT=<x>,<y>|off]");
        assert_eq!(surf_legend_args("EG AT=x,y").unwrap_err(), "AT=x,y: bad point (give it as x,y)");
    }

    /// Values the typed form would refuse reopen the dialog with the message
    /// and the values as given.
    #[test]
    fn surf_legend_dialog_refusals() {
        // No analysis to place with, by click or at an AT.
        for action in [0, 1] {
            let mut d = legend_dialog();
            assert!(matches!(legend_submit(&mut d, 2, action, "1,2"), CommandStep::NeedPoint), "{action}");
            assert_eq!(
                d.error.as_deref(),
                Some("Surface 'Bare' has no analysis; set one first with RD_SURFSTYLE Bare ANALYSIS=elevation|slope|direction.")
            );
            assert_eq!((d.surface, d.action, d.at.as_str()), (2, action, "1,2"), "kept");
            let def = d.modal_dialog().unwrap();
            assert!(info(&def).iter().any(|t| t.starts_with("Not applied:")));
            assert_eq!(choice_shown(&def, "surface").1, 2);
            assert_eq!(choice_shown(&def, "action").1, action);
            assert_eq!(text_shown(&def, "at"), "1,2");
            assert!(d.prompt().contains("Fix the values"));
        }
        // Off with no stored legend.
        let mut d = legend_dialog();
        assert!(matches!(legend_submit(&mut d, 1, 2, ""), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("Surface 'Finished Grade' has no legend."));
        // Bad AT: the typed form's own messages.
        for (at, want) in [("", "Location: bad point (give it as x,y)"), ("x,y", "Location 'x,y': bad point (give it as x,y)"), ("1,2,3", "Location '1,2,3': bad point (give it as x,y)")] {
            let mut d = legend_dialog();
            assert!(matches!(legend_submit(&mut d, 0, 1, at), CommandStep::NeedPoint), "{at:?}");
            assert_eq!(d.error.as_deref(), Some(want), "{at:?}");
            assert_eq!(d.at, at, "kept");
        }
        // AT=off under "Place at" would remove the legend: say so.
        let mut d = legend_dialog();
        assert!(matches!(legend_submit(&mut d, 0, 1, "off"), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("Location 'off': give x,y (to remove the legend, choose Remove)"));
        // Names the typed line can't carry.
        for name in ["A=B", "#A", "Road #1", "A  B", " A"] {
            let mut d = SurfLegendDialog::new(vec![legend_surface(name, Some(AnalysisKind::Elevation), true)]);
            assert!(matches!(legend_submit(&mut d, 0, 0, ""), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry this surface's name"), "{name:?}: {:?}", d.error);
        }
    }

    /// OK checks the stored surface again, as if its analysis or legend
    /// changed while the dialog was open.
    #[test]
    fn surf_legend_dialog_project_check() {
        use civil_engine::surface::{Analysis, SurfaceStyle};
        let p = crate::project::tests::temp_project("surflegendcheck");
        let analysis = Some(Analysis::equal(AnalysisKind::Elevation, 5));
        p.save_surface(&extract_surface("EG", SurfaceStyle { analysis, legend: Some([10.0, 20.0]), ..Default::default() })).unwrap();
        let mut d = SurfLegendDialog::from_project(&p).unwrap();
        // The analysis goes while the dialog is open.
        p.save_surface(&extract_surface("EG", SurfaceStyle { legend: Some([10.0, 20.0]), ..Default::default() })).unwrap();
        assert!(matches!(legend_submit(&mut d, 0, 0, ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("has no analysis"), "{:?}", d.error);
        // The legend goes while the dialog is open.
        let mut d = SurfLegendDialog::from_project(&p).unwrap();
        p.save_surface(&extract_surface("EG", SurfaceStyle { analysis: Some(Analysis::equal(AnalysisKind::Elevation, 5)), ..Default::default() })).unwrap();
        assert!(matches!(legend_submit(&mut d, 0, 2, ""), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("Surface 'EG' has no legend."));
    }

    /// Cancel in the form changes nothing; Enter at the corner cancels the
    /// pick; after a dispatch Enter just ends.
    #[test]
    fn surf_legend_dialog_cancel() {
        let mut d = legend_dialog();
        assert!(matches!(d.on_point([1.0, 1.0, 0.0]), CommandStep::NeedPoint));
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let mut d = legend_dialog();
        assert!(matches!(legend_submit(&mut d, 0, 0, ""), CommandStep::NeedPoint));
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        let mut d = legend_dialog();
        assert_eq!(legend_line(&mut d, 0, 1, "1,2"), "RD_SURFLEGEND AT=1,2 EG");
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn surf_draw_dialog() -> SurfDrawDialog {
        SurfDrawDialog::new(vec![("Main St".into(), "Main St: TIN, 4 points, 2 triangles".into()), ("EG".into(), "EG: TIN, 4 points, 2 triangles".into())])
    }

    fn surf_draw_submit(d: &mut SurfDrawDialog, choice: usize) -> CommandStep {
        let v = [("surface".to_string(), DialogValue::Choice { index: choice, text: String::new() })];
        d.on_dialog_response(DialogResponse::Submitted(v.into_iter().collect()))
    }

    fn surf_draw_line(d: &mut SurfDrawDialog, choice: usize) -> String {
        match surf_draw_submit(d, choice) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}: {:?}", d.error),
        }
    }

    /// The bare button: all surfaces first, then each named one, with the
    /// listing the command used to print; only with a surface.
    #[test]
    fn surf_draw_dialog_fill() {
        let p = crate::project::tests::temp_project("surfdrawfill");
        assert!(SurfDrawDialog::from_project(&p).is_none());
        p.save_surface(&extract_surface("Main St", SurfaceStyle::default())).unwrap();
        p.save_surface(&extract_surface("EG", SurfaceStyle::default())).unwrap();
        let d = SurfDrawDialog::from_project(&p).unwrap();
        assert_eq!(d.surfaces.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["EG", "Main St"]);
        assert!(d.surfaces[0].1.contains("EG: TIN") && d.surfaces[0].1.contains("4 points"), "{:?}", d.surfaces[0].1);
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Draw Surfaces", "Draw"));
        let ctrls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let choice = ctrls.iter().find_map(|c| match c {
            DialogControl::Choice { id, options, default_index, .. } if id == "surface" => Some((options.clone(), *default_index)),
            _ => None,
        });
        assert_eq!(choice, Some((vec!["All surfaces (*)".to_string(), "EG".into(), "Main St".into()], 0)));
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Draws from the project") && !text.contains("TIN"))));
        assert!(d.prompt().contains("Draw surfaces"));
    }

    /// OK dispatches the typed form: `*` for all, else the surface's name
    /// as the line carries it; the typed command reads that line back.
    #[test]
    fn surf_draw_dialog_lines() {
        let mut d = surf_draw_dialog();
        assert_eq!(surf_draw_line(&mut d, 0), "RD_SURFDRAW *");
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let mut d = surf_draw_dialog();
        assert_eq!(surf_draw_line(&mut d, 1), "RD_SURFDRAW Main_St");
        // The typed command reads `_` as a space.
        assert_eq!(find_named(&["Main St", "EG"], "Main_St"), Some(0));
        // A name with a real `_` is carried as it is (choice 0 is all).
        let mut d = SurfDrawDialog::new(vec![("Old_Ground".into(), String::new()), ("EG".into(), String::new())]);
        assert_eq!(surf_draw_line(&mut d, 1), "RD_SURFDRAW Old_Ground");
        let mut d = surf_draw_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// A name the typed line can't carry, or would read as another surface
    /// (or as all surfaces), reopens the dialog with the choice kept.
    #[test]
    fn surf_draw_dialog_refusals() {
        for name in ["*", " Main", "Main ", "A=B", "#1F", "Main  St"] {
            let mut d = SurfDrawDialog::new(vec![("EG".into(), String::new()), (name.into(), String::new())]);
            assert!(matches!(surf_draw_submit(&mut d, 2), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().is_some_and(|e| e.contains("can't carry") || e.contains("all surfaces")), "{name:?}: {:?}", d.error);
            assert_eq!(d.choice, 2, "kept");
            assert!(d.modal_dialog().unwrap().rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not drawn:"))));
            assert!(d.prompt().contains("Fix the values"));
        }
        // Both spellings stored: `_` would read the other one (choice 1 is
        // the first surface, Main St).
        let mut d = SurfDrawDialog::new(vec![("Main St".into(), String::new()), ("Main_St".into(), String::new())]);
        assert!(matches!(surf_draw_submit(&mut d, 1), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("would read another surface ('Main_St')"), "{:?}", d.error);
        assert_eq!(d.choice, 1, "kept");
        // All surfaces still works after a bad choice.
        assert_eq!(surf_draw_line(&mut d, 0), "RD_SURFDRAW *");
    }

    /// Bad typed arguments to the surface commands: refused with a message,
    /// never a panic.
    #[test]
    fn bad_surface_arguments_are_refused() {
        for a in ["EG", "EG FLAT", "EG X=1", "EG CONTOURS LAYER="] {
            assert!(extract_args(a).is_err(), "extract_args({a:?})");
        }
        assert!(extract_args("EG CONTOURS LAYER=C-X").is_ok());
        for a in ["", " ", "NaN", "inf", "-inf", "1e400", "1,,2", "a", "1,2,"] {
            assert!(user_contours(a).is_err(), "user_contours({a:?})");
        }
        assert_eq!(user_contours("3,1,2,2").unwrap(), [1.0, 2.0, 3.0]);
        assert!(user_contours("off").unwrap().is_empty());
        for a in ["", "0", "-1", "NaN", "inf", "1e400", "x"] {
            assert!(arrow_length(a).is_err(), "arrow_length({a:?})");
        }
        assert_eq!(arrow_length(" 5 ").unwrap(), 5.0);
        for a in ["AT=NaN,1", "AT=1", "AT=inf:2", "AT=1e400,2", "X=1"] {
            assert!(surf_legend_args(a).is_err(), "surf_legend_args({a:?})");
        }
        assert!(surf_legend_args("EG AT=off").is_ok());
        assert!(surf_legend_args("EG AT=10,20").is_ok());
        for a in ["Z=nan", "Z=inf", "Z=1e400", "Z=", "AT=", "AT=NaN:1", "#zz", "X=1"] {
            assert!(surf_edit_args("RD_SURFADDPT", a).is_err(), "surf_edit_args({a:?})");
        }
        assert!(surf_edit_args("RD_SURFADDPT", "Z=12.5 EG").is_ok());
        for a in ["", " ", "=", "==", "#", "#zz", "\u{feff}", "é=1", "A=B=C", "--", "\u{0}"] {
            let _ = extract_args(a);
            let _ = user_contours(a);
            let _ = arrow_length(a);
            let _ = surf_legend_args(a);
            let _ = surf_edit_args("RD_SURFADDPT", a);
        }
    }
}
