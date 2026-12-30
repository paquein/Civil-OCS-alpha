//! Pad grading commands.

use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// Grade a stored grading to its ground surface as it is now.
pub(super) fn grade_of(p: &Project, g: &project::GradingData) -> Result<(civil_engine::grading::Grading, civil_engine::surface::SurfaceData), String> {
    let ground = p.surface_stored(&g.surface).map_err(|e| format!("grading '{}': {e}", g.name))?;
    let gr = civil_engine::grading::build(&g.points(), &g.criteria(), &ground.tin).map_err(|e| format!("grading '{}': {e}", g.name))?;
    Ok((gr, ground))
}

/// Grade `g`, save and draw its surface (keeping that surface's style,
/// boundaries and edits) and its lines. Returns (cut, fill, area) against
/// the ground.
pub(super) fn draw_grading(host: &mut dyn HostApi, p: &Project, g: &project::GradingData) -> Result<(f64, f64, f64), String> {
    use civil_engine::surface::{Definition, SurfaceData};
    let (gr, ground) = grade_of(p, g)?;
    let old = p.surface_stored(&g.name).ok().filter(|s| matches!(&s.definition, Definition::Grading { grading } if grading.eq_ignore_ascii_case(&g.name)));
    let mut sd = SurfaceData {
        name: g.name.clone(),
        desc: old.as_ref().and_then(|o| o.desc.clone()).or_else(|| Some(format!("Grading to {}", g.surface))),
        definition: Definition::Grading { grading: g.name.clone() },
        style: old.as_ref().map(|o| o.style.clone()).unwrap_or_default(),
        edits: Vec::new(),
        boundaries: Vec::new(),
        base: None,
        tin: gr.tin.clone(),
    };
    if let Some(o) = old {
        for w in sd.finish_with(o.boundaries, o.edits, &|n| p.surface_tin(n)).map_err(|e| format!("surface '{}': {e}", g.name))? {
            host.push_output(&format!("  {}: {w}", g.name));
        }
    }
    p.save_surface(&sd)?;
    draw::ensure_layers(host);
    let tag = Tag::grading(&g.name);
    draw::erase_tagged(host, &draw::GRADING_LAYERS, &tag);
    draw::add_tagged(host, draw::grading_entities(&g.points(), &gr, p.label_set().text_height), &tag);
    draw_surface(host, p, &sd);
    for w in gr.warnings.iter().take(10) {
        host.push_output(&format!("  {}: a projection {}", g.name, w.text));
    }
    if gr.warnings.len() > 10 {
        host.push_output(&format!("  {}: … {} didn't reach the ground (circles on C-GRAD-WARN).", g.name, plural(gr.warnings.len() - 10, "more projection")));
    }
    refresh_surface_profiles(host, p, &sd);
    Ok(civil_engine::grading::volumes(&gr, &ground.tin))
}

/// A pad footprint from a closed polyline: [n, e, z] with the first point
/// not repeated. Lightweight and heavy 2D polylines are at their elevation
/// (arcs as chords within 5 cm); 3D polylines keep each vertex's z.
pub(super) fn footprint_of(e: &EntityType) -> Result<Vec<[f64; 3]>, String> {
    let mut v = match e {
        EntityType::Polyline3D(_) | EntityType::Polyline(_) => breakline_vertices(e).ok_or("an empty polyline")?,
        EntityType::LwPolyline(_) | EntityType::Polyline2D(_) => contour_vertices(e, 0.05)?,
        _ => return Err("not a polyline; pick a closed polyline".into()),
    };
    let (a, b) = (v[0], v[v.len() - 1]);
    if (a[0] - b[0]).hypot(a[1] - b[1]) > 0.001 {
        return Err("the polyline is not closed (its ends are more than 1 mm apart)".into());
    }
    v.pop();
    if v.len() < 3 {
        return Err("the footprint needs at least three vertices".into());
    }
    Ok(v)
}

pub(super) fn print_volumes(host: &mut dyn HostApi, g: &project::GradingData, (cut, fill, area): (f64, f64, f64)) {
    let raised = if g.raise != 0.0 { format!(", raised {:+.3} m", g.raise) } else { String::new() };
    host.push_info(&format!(
        "Civil-OCS: grading '{}' to '{}' ({}:1 cut, {}:1 fill{raised}): cut {cut:.3} m³, fill {fill:.3} m³, net {:+.3} m³ (fill positive), over {area:.3} m².",
        g.name,
        g.surface,
        g.cut,
        g.fill,
        fill - cut
    ));
}

/// The ground of a grading must be a ground surface, not a grading's (or its own).
pub(super) fn check_pad_ground(p: &Project, g: &project::GradingData) -> Result<(), String> {
    let s = p.surface_stored(&g.surface)?;
    if matches!(s.definition, civil_engine::surface::Definition::Grading { .. }) {
        return Err(format!("'{}' is a grading's surface; grade to a ground surface", s.name));
    }
    if s.name.eq_ignore_ascii_case(&g.name) {
        return Err("a grading can't be graded to its own surface".into());
    }
    Ok(())
}

/// Balance `g` if asked (cut = fill × factor, by moving it up or down),
/// check it grades, then save, regrade, draw and print it, in one undo step.
pub(super) fn pad_update(host: &mut dyn HostApi, p: &Project, mut g: project::GradingData, balance: Option<f64>) -> Result<(), String> {
    check_pad_ground(p, &g)?;
    if let Some(factor) = balance {
        let ground = p.surface_stored(&g.surface)?;
        let b = civil_engine::grading::balance(&g.points(), &g.criteria(), &ground.tin, factor, g.max_dist / 2.0).map_err(|e| format!("grading '{}': {e}", g.name))?;
        g.raise += b.dz;
        host.push_output(&format!(
            "  {}: balanced (cut = fill × {factor}) by moving it {:+.3} m; offset now {:+.3} m.",
            g.name, b.dz, g.raise
        ));
    }
    grade_of(p, &g)?;
    p.save_grading(&g)?;
    host.push_undo(&undo_cmd("RD_PAD"));
    let v = draw_grading(host, p, &g)?;
    host.bump_geometry();
    host.set_dirty();
    print_volumes(host, &g, v);
    Ok(())
}

/// The description of the finished ground `RD_PAD … PASTE=` makes of `g`.
/// It also marks that surface as this pad's own, which its next `PASTE=`
/// may replace.
fn finished_desc(g: &project::GradingData) -> String {
    format!("Finished ground: '{}' with grading '{}' pasted (RD_PAD … PASTE=)", g.surface, g.name)
}

/// Check `RD_PAD … PASTE=<name>` before anything changes: the finished
/// ground's name must be free, or be this pad's earlier finished ground
/// (untouched since: no boundaries, no edits), which is returned to be
/// replaced. The ground, the pad's own surface and every other surface
/// are refused: a paste never changes them.
fn check_finished(p: &Project, g: &project::GradingData, name: &str) -> Result<Option<civil_engine::surface::SurfaceData>, String> {
    use civil_engine::surface::Definition;
    let same = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
    if name.trim().is_empty() {
        return Err("PASTE=: give the finished ground surface a name (PASTE=<new surface>).".into());
    }
    pad_line_name(name).map_err(|_| format!("PASTE={name}: a surface name the typed line can carry (spaces between words, no = or #)"))?;
    if same(name, &g.surface) {
        return Err(format!("PASTE={name}: that is the ground itself. A pad is never pasted into its ground; name a new surface (the ground with the pad pasted in)."));
    }
    if same(name, &g.name) {
        return Err(format!("PASTE={name}: that is the pad's own surface; name a new surface (the ground with the pad pasted in)."));
    }
    let Some(old) = p.surfaces().into_iter().find(|s| same(&s.name, name)) else { return Ok(None) };
    let ours = old.definition == Definition::Tin && old.desc.as_deref() == Some(finished_desc(g).as_str()) && old.edits.is_empty() && old.boundaries.is_empty();
    if !ours {
        return Err(format!(
            "PASTE={name}: surface '{}' exists and is not the finished ground this pad made (or it has been changed since). Nothing changed: give another name, or delete it first with RD_SURFDELETE.",
            old.name
        ));
    }
    Ok(Some(old))
}

/// `RD_PAD … PASTE=<name>`: save and draw surface `name`, a copy of the
/// pad's ground with the pad's surface pasted in (`Tin::paste`, as
/// `RD_SURFPASTE` does). The ground is not changed. `old` is the same
/// pad's earlier finished ground ([`check_finished`]): its style stays.
/// The caller holds the undo group.
fn paste_finished(host: &mut dyn HostApi, p: &Project, pad: &str, name: &str, old: Option<civil_engine::surface::SurfaceData>) -> Result<(), String> {
    use civil_engine::surface::{Definition, SurfaceData};
    let g = p.grading_stored(pad)?;
    let ground = p.surface_stored(&g.surface)?;
    let top = p.surface_stored(&g.name)?;
    let mut tin = ground.tin.clone();
    tin.paste(&top.tin).map_err(|e| format!("PASTE={name}: cannot paste '{}' into a copy of '{}': {e}. The pad is made; no finished ground was.", g.name, g.surface))?;
    let replaced = old.is_some();
    let sd = SurfaceData {
        name: old.as_ref().map_or_else(|| name.trim().to_owned(), |o| o.name.clone()),
        desc: Some(finished_desc(&g)),
        definition: Definition::Tin,
        style: old.map(|o| o.style).unwrap_or_else(|| ground.style.clone()),
        edits: Vec::new(),
        boundaries: Vec::new(),
        base: None,
        tin,
    };
    p.save_surface(&sd)?;
    draw_surface(host, p, &sd);
    refresh_surface_profiles(host, p, &sd);
    host.bump_geometry();
    host.set_dirty();
    host.push_info(&say_the_buttons(&format!(
        "Civil-OCS: finished ground '{}' {}: '{}' with pad '{}' pasted in; {} points and {} triangles. '{}' itself is unchanged. It is a copy as of now: after the pad or the ground changes, RD_PAD {} PASTE={} makes it again.",
        sd.name,
        if replaced { "made again" } else { "made" },
        g.surface,
        g.name,
        sd.tin.vertices.len(),
        sd.tin.triangles.len(),
        g.surface,
        g.name.replace(' ', "_"),
        sd.name.replace(' ', "_"),
    )));
    Ok(())
}

/// [`pad_update`], then the finished ground when `PASTE=` names one
/// (checked first, so a refused name changes nothing).
fn pad_run(host: &mut dyn HostApi, p: &Project, g: project::GradingData, balance: Option<f64>, paste: Option<&str>) -> Result<(), String> {
    let old = paste.map(|n| check_finished(p, &g, n)).transpose()?;
    let pad = g.name.clone();
    pad_update(host, p, g, balance)?;
    match (paste, old) {
        (Some(n), Some(old)) => paste_finished(host, p, &pad, n, old),
        _ => Ok(()),
    }
}

/// The grading a command works on: a picked grading line or surface
/// (`#handle`), a name, the project's only grading, or `None` after starting
/// a pick that re-runs `command` with `args`.
pub(super) fn pad_target(host: &mut dyn HostApi, p: &Project, command: &'static str, args: &str, hex: Option<String>, name: &str) -> Result<Option<project::GradingData>, String> {
    if let Some(h) = hex {
        let h = u64::from_str_radix(&h, 16).map_err(|_| format!("bad handle '{h}'"))?;
        return match Tag::picked(host, Handle::from(h)) {
            Some(t) if t.kind == "GRAD" || t.kind == "SURF" => p.grading_stored(&t.name).map(Some).map_err(|_| format!("'{}' is not a grading.", t.name)),
            _ => Err("That is not a grading drawn by Civil-OCS (pick its footprint, daylight line or surface).".into()),
        };
    }
    if !name.is_empty() {
        return p.grading(name).map(Some);
    }
    let mut all = p.gradings();
    match all.len() {
        0 => Err(format!("Project '{}' has no gradings. Make one with RD_PAD.", p.name)),
        1 => Ok(Some(all.remove(0))),
        _ => {
            host.start_interactive(crate::commands::polished(Box::new(PickObject { command, args: args.to_owned(), prompt: "Select a grading (its footprint, daylight line or surface):" })));
            Ok(None)
        }
    }
}

/// The typed `RD_PADRAISE` arguments, or a message. Shared with
/// [`PadRaiseDialog`], so its line reads as the typed form does.
#[derive(Debug)]
struct PadRaiseArgs {
    opts: Vec<(String, String)>,
    hex: Option<String>,
    name: String,
    dz: f64,
}

/// `args` as `RD_PADRAISE` reads them.
fn pad_raise_args(args: &str) -> Result<PadRaiseArgs, String> {
    let (opts, hex, name) = split_args(args);
    let mut dz = None;
    for (k, v) in &opts {
        match k.as_str() {
            "DZ" => {
                let x = v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("DZ={v}: needs a number of metres (negative lowers)"))?;
                // The dialog refuses zero; the typed line would be a no-op.
                if x == 0.0 {
                    return Err(format!("DZ={v}: a number other than 0 (negative lowers)"));
                }
                dz = Some(x);
            }
            _ => return Err(format!("Unknown option '{k}' (DZ)")),
        }
    }
    let dz = dz.ok_or("Give the change in elevation: RD_PADRAISE [pad] DZ=<m> (negative lowers).")?;
    Ok(PadRaiseArgs { opts, hex, name, dz })
}

/// `RD_PADRAISE [pad] DZ=<m>`: move a pad up (or down, negative) by DZ,
/// keeping its shape (Civil 3D's Raise/Lower grading group); regrade.
/// Bare, with a project open, [`PadRaiseDialog`] asks for the pad and DZ;
/// with no gradings it says so.
pub fn pad_raise(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match PadRaiseDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no gradings. Make one with RD_PAD.", p.name)),
            };
        }
        let a = pad_raise_args(args)?;
        let p = project::current(host)?;
        let Some(mut g) = pad_target(host, &p, "RD_PADRAISE", &opts_text(&a.opts), a.hex, &a.name)? else { return Ok(()) };
        g.raise += a.dz;
        host.push_output(&format!("  {}: moved {:+.3} m; offset now {:+.3} m.", g.name, a.dz, g.raise));
        pad_update(host, &p, g, None)
    });
}

/// The bare `RD_PADRAISE` dialog: the pad and the change in elevation.
/// OK checks the values as the typed form would and dispatches it; a
/// refusal reopens the dialog with the message and the values as given.
/// Cancel changes nothing.
struct PadRaiseDialog {
    /// Each pad's name and its current offset.
    pads: Vec<(String, f64)>,
    pad: usize,
    dz: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl PadRaiseDialog {
    fn new(pads: Vec<(String, f64)>) -> Self {
        Self { pads, pad: 0, dz: String::new(), error: None, closed: false }
    }

    /// `None` when the project has no gradings.
    fn from_project(p: &Project) -> Option<Self> {
        let pads: Vec<(String, f64)> = p.gradings().into_iter().map(|g| (g.name, g.raise)).collect();
        (!pads.is_empty()).then(|| Self::new(pads))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Raise / Lower Pad").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let options = self.pads.iter().map(|(n, r)| if *r == 0.0 { n.clone() } else { format!("{n} (offset {r:+.3} m)") }).collect();
        d.with_control(DialogControl::InfoText {
            text: "Moves the whole pad up, or down with a negative value, keeping its shape, then regrades it to its ground.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "pad".into(), label: "Pad:".into(), options, default_index: self.pad })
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
        if let Some(DialogValue::Choice { index, .. }) = values.get("pad") {
            if *index < self.pads.len() {
                self.pad = *index;
            }
        }
        if let Some(DialogValue::Text(t)) = values.get("dz") {
            self.dz = t.trim().to_owned();
        }
        // One number, so the typed line's DZ= token is all of it.
        if self.dz.split_whitespace().count() > 1 {
            return Err(format!("DZ='{}': one number in metres (negative lowers)", self.dz));
        }
        let name = pad_line_name(&self.pads[self.pad].0)?;
        let line = format!("RD_PADRAISE {name} DZ={}", self.dz);
        // The typed form's own checks, on the line OK would dispatch.
        let a = pad_raise_args(line.strip_prefix("RD_PADRAISE ").unwrap())?;
        if a.hex.is_some() || a.name != name {
            return Err(format!("the typed line would read the pad as '{}'", a.name));
        }
        Ok(line)
    }
}

impl InteractiveCommand for PadRaiseDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_PADRAISE  {e}. Fix the values:"),
            None => "RD_PADRAISE  Raise / lower pad:".into(),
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

/// The typed `RD_PADBALANCE` arguments, or a message. Shared with
/// [`PadBalanceDialog`], so its line reads as the typed form does.
#[derive(Debug)]
struct PadBalanceArgs {
    opts: Vec<(String, String)>,
    hex: Option<String>,
    name: String,
    factor: f64,
}

/// `args` as `RD_PADBALANCE` reads them.
fn pad_balance_args(args: &str) -> Result<PadBalanceArgs, String> {
    let (opts, hex, name) = split_args(args);
    let mut factor = 1.0;
    for (k, v) in &opts {
        match k.as_str() {
            "FACTOR" => factor = v.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("FACTOR={v}: needs a factor above 0"))?,
            _ => return Err(format!("Unknown option '{k}' (FACTOR)")),
        }
    }
    Ok(PadBalanceArgs { opts, hex, name, factor })
}

/// `RD_PADBALANCE [pad] [FACTOR=1]`: move a pad up or down until its cut
/// equals its fill × FACTOR (fill shrink or swell), then regrade.
/// Bare, with a project open, [`PadBalanceDialog`] asks for the pad and
/// FACTOR; with no gradings it says so.
pub fn pad_balance(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match PadBalanceDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no gradings. Make one with RD_PAD.", p.name)),
            };
        }
        let a = pad_balance_args(args)?;
        let p = project::current(host)?;
        let Some(g) = pad_target(host, &p, "RD_PADBALANCE", &opts_text(&a.opts), a.hex, &a.name)? else { return Ok(()) };
        pad_update(host, &p, g, Some(a.factor))
    });
}

/// `name` as the typed line carries it, or why it can't: the line reads
/// the name as words, so doubled or outer spaces, tabs, `=` and `#` are
/// refused before dispatch.
fn pad_line_name(name: &str) -> Result<&str, String> {
    let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if words != name || name.contains(['=', '#']) {
        return Err(format!("'{name}': the typed line can't carry this pad's name (spaces between words, no = or #)"));
    }
    Ok(name)
}

/// The bare `RD_PADBALANCE` dialog: the pad and the fill factor. OK checks
/// the values as the typed form would and dispatches it; a refusal reopens
/// the dialog with the message and the values as given. Cancel changes
/// nothing.
struct PadBalanceDialog {
    /// Each pad's name and its current offset.
    pads: Vec<(String, f64)>,
    pad: usize,
    factor: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl PadBalanceDialog {
    fn new(pads: Vec<(String, f64)>) -> Self {
        Self { pads, pad: 0, factor: "1".into(), error: None, closed: false }
    }

    /// `None` when the project has no gradings.
    fn from_project(p: &Project) -> Option<Self> {
        let pads: Vec<(String, f64)> = p.gradings().into_iter().map(|g| (g.name, g.raise)).collect();
        (!pads.is_empty()).then(|| Self::new(pads))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Balance Cut & Fill").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let options = self.pads.iter().map(|(n, r)| if *r == 0.0 { n.clone() } else { format!("{n} (offset {r:+.3} m)") }).collect();
        d.with_control(DialogControl::InfoText {
            text: "Moves the whole pad up or down, keeping its shape, until its cut equals its fill times the shrink or swell factor, then regrades it to its ground. Above 1 allows for fill that shrinks, below 1 for fill that swells.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "pad".into(), label: "Pad:".into(), options, default_index: self.pad })
        .with_control(DialogControl::Text { id: "factor".into(), label: "Shrink or swell factor (1: cut equals fill):".into(), default: self.factor.clone() })
        .submit_label("Apply")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("FACTOR", "Shrink or swell factor")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("pad") {
            if *index < self.pads.len() {
                self.pad = *index;
            }
        }
        if let Some(DialogValue::Text(t)) = values.get("factor") {
            self.factor = t.trim().to_owned();
        }
        // One number, so the typed line's FACTOR= token is all of it.
        if self.factor.split_whitespace().count() > 1 {
            return Err(format!("FACTOR='{}': one factor above 0", self.factor));
        }
        let name = pad_line_name(&self.pads[self.pad].0)?;
        let line = format!("RD_PADBALANCE {name} FACTOR={}", self.factor);
        // The typed form's own checks, on the line OK would dispatch.
        let a = pad_balance_args(line.strip_prefix("RD_PADBALANCE ").unwrap())?;
        if a.hex.is_some() || a.name != name {
            return Err(format!("the typed line would read the pad as '{}'", a.name));
        }
        Ok(line)
    }
}

impl InteractiveCommand for PadBalanceDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_PADBALANCE  {e}. Fix the values:"),
            None => "RD_PADBALANCE  Balance pad:".into(),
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

/// The typed `RD_PADVOLUME` arguments, or a message. Shared with
/// [`PadVolumeDialog`], so its line reads as the typed form does.
#[derive(Debug)]
struct PadVolumeArgs {
    opts: Vec<(String, String)>,
    hex: Option<String>,
    /// The pad's name, `*` for all, or empty (pick or the only pad).
    name: String,
    cut: f64,
    fill: f64,
}

/// `args` as `RD_PADVOLUME` reads them.
fn pad_volume_args(args: &str) -> Result<PadVolumeArgs, String> {
    let (opts, hex, name) = split_args(args);
    let (mut cut, mut fill) = (1.0, 1.0);
    let factor = |k: &str, v: &str| v.parse::<f64>().ok().filter(|f| f.is_finite() && *f >= 0.0).ok_or_else(|| format!("{k}={v}: needs a factor of 0 or more"));
    for (k, v) in &opts {
        match k.as_str() {
            "CUT" => cut = factor(k, v)?,
            "FILL" => fill = factor(k, v)?,
            _ => return Err(format!("Unknown option '{k}' (CUT, FILL)")),
        }
    }
    Ok(PadVolumeArgs { opts, hex, name, cut, fill })
}

/// `RD_PADVOLUME [pad|*] [CUT=<factor>] [FILL=<factor>]`: cut, fill, net and
/// area of gradings against their ground, with RD_SURFVOLUME's factors;
/// written to `reports/<pad>_Volume.csv` (`reports/Gradings_Volume.csv`
/// for `*`, with a total). Bare, with a project open, [`PadVolumeDialog`]
/// asks for the pad (or all) and the factors; with no gradings it says so.
pub fn pad_volume(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match PadVolumeDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no gradings. Make one with RD_PAD.", p.name)),
            };
        }
        let PadVolumeArgs { opts, hex, name: rest, cut: cut_f, fill: fill_f } = pad_volume_args(args)?;
        let p = project::current(host)?;
        let all = rest == "*";
        let list = if all {
            p.gradings()
        } else {
            match pad_target(host, &p, "RD_PADVOLUME", &opts_text(&opts), hex, &rest)? {
                Some(g) => vec![g],
                None => return Ok(()),
            }
        };
        if list.is_empty() {
            return Err(format!("Project '{}' has no gradings. Make one with RD_PAD.", p.name));
        }
        let mut csv = String::from("Grading,Surface,CutSlope,FillSlope,Offset,Area,Cut,Fill,CutFactor,FillFactor,AdjustedCut,AdjustedFill,Net (fill positive)\n");
        let mut total = (0.0, 0.0, 0.0, 0.0, 0.0);
        let mut written = 0usize;
        for g in &list {
            let (gr, ground) = match grade_of(&p, g) {
                Ok(x) => x,
                Err(e) if all => {
                    host.push_output(&format!("  {}: {e}", g.name));
                    continue;
                }
                Err(e) => return Err(e),
            };
            let (cut, fill, area) = civil_engine::grading::volumes(&gr, &ground.tin);
            let (ac, af) = (cut * cut_f, fill * fill_f);
            host.push_output(&format!(
                "  {}: to '{}', over {area:.3} m²: cut {cut:.3} m³, fill {fill:.3} m³{}, net {:+.3} m³ (fill positive){}",
                g.name,
                g.surface,
                if cut_f != 1.0 || fill_f != 1.0 { format!(" (adjusted: cut {ac:.3} m³, fill {af:.3} m³)") } else { String::new() },
                af - ac,
                if gr.warnings.is_empty() { String::new() } else { format!("; {} {} reach the ground, so this is short", plural(gr.warnings.len(), "slope"), one_or(gr.warnings.len(), "doesn't", "don't")) }
            ));
            csv.push_str(&format!(
                "{},{},{},{},{:.3},{area:.3},{cut:.3},{fill:.3},{cut_f},{fill_f},{ac:.3},{af:.3},{:.3}\n",
                crate::sview::csv_field(&g.name),
                crate::sview::csv_field(&g.surface),
                g.cut,
                g.fill,
                g.raise,
                af - ac
            ));
            total = (total.0 + area, total.1 + cut, total.2 + fill, total.3 + ac, total.4 + af);
            written += 1;
        }
        // Nothing could be graded (their ground surfaces are gone): a report
        // with a zero total would read as measured zeros.
        if written == 0 {
            return Err(format!("None of the project's {} could be graded; nothing was written.", plural(list.len(), "grading")));
        }
        if all {
            let (area, cut, fill, ac, af) = total;
            csv.push_str(&format!("Total,,,,,{area:.3},{cut:.3},{fill:.3},{cut_f},{fill_f},{ac:.3},{af:.3},{:.3}\n", af - ac));
        }
        let dir = p.dir.join("reports");
        std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        let path = dir.join(if all { "Gradings_Volume.csv".to_owned() } else { format!("{}_Volume.csv", project::file_stem(&list[0].name)) });
        civil_engine::history::write(&path, &csv).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
        let html = crate::rptout::html_beside(&path, &csv, "Grading Volumes", &p.name)?;
        host.push_output(&format!("  HTML: {}", html.display()));
        host.push_info(&format!("Civil-OCS: volumes of {} written to {}.", plural(written, "grading"), path.display()));
        Ok(())
    });
}

/// The bare `RD_PADVOLUME` dialog: the pad, or all pads, and the cut and
/// fill factors. OK checks the values as the typed form would and
/// dispatches it; a refusal reopens the dialog with the message and the
/// values as given. Cancel changes nothing.
struct PadVolumeDialog {
    /// Each pad's name and its current offset.
    pads: Vec<(String, f64)>,
    /// 0 is all pads (`*`), then `pads[choice - 1]`.
    choice: usize,
    cut: String,
    fill: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl PadVolumeDialog {
    fn new(pads: Vec<(String, f64)>) -> Self {
        Self { pads, choice: 0, cut: "1".into(), fill: "1".into(), error: None, closed: false }
    }

    /// `None` when the project has no gradings.
    fn from_project(p: &Project) -> Option<Self> {
        let pads: Vec<(String, f64)> = p.gradings().into_iter().map(|g| (g.name, g.raise)).collect();
        (!pads.is_empty()).then(|| Self::new(pads))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Pad Volumes").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let options = std::iter::once("All pads (*)".to_owned())
            .chain(self.pads.iter().map(|(n, r)| if *r == 0.0 { n.clone() } else { format!("{n} (offset {r:+.3} m)") }))
            .collect();
        d.with_control(DialogControl::InfoText {
            text: "Cut, fill, net and area of the pad against its ground, written to reports/ in the project. The factors multiply the cut and the fill (shrink or swell).".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "pad".into(), label: "Pad:".into(), options, default_index: self.choice })
        .with_control(DialogControl::Text { id: "cut".into(), label: "Cut factor (1: as measured):".into(), default: self.cut.clone() })
        .with_control(DialogControl::Text { id: "fill".into(), label: "Fill factor (1: as measured):".into(), default: self.fill.clone() })
        .submit_label("Report")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("CUT", "Cut factor"), ("FILL", "Fill factor")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("pad") {
            if *index <= self.pads.len() {
                self.choice = *index;
            }
        }
        if let Some(DialogValue::Text(t)) = values.get("cut") {
            self.cut = t.trim().to_owned();
        }
        if let Some(DialogValue::Text(t)) = values.get("fill") {
            self.fill = t.trim().to_owned();
        }
        // One number each, so the typed line's CUT= and FILL= tokens are all of it.
        for (k, v) in [("CUT", &self.cut), ("FILL", &self.fill)] {
            if v.split_whitespace().count() > 1 {
                return Err(format!("{k}='{v}': one factor of 0 or more"));
            }
        }
        let name = match self.choice {
            0 => "*",
            i => {
                let n = pad_line_name(&self.pads[i - 1].0)?;
                if n == "*" {
                    return Err("'*': the typed line reads this pad's name as all pads".into());
                }
                n
            }
        };
        let line = format!("RD_PADVOLUME {name} CUT={} FILL={}", self.cut, self.fill);
        // The typed form's own checks, on the line OK would dispatch.
        let a = pad_volume_args(line.strip_prefix("RD_PADVOLUME ").unwrap())?;
        if a.hex.is_some() || a.name != name {
            return Err(format!("the typed line would read the pad as '{}'", a.name));
        }
        Ok(line)
    }
}

impl InteractiveCommand for PadVolumeDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_PADVOLUME  {e}. Fix the values:"),
            None => "RD_PADVOLUME  Pad volumes:".into(),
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

/// The typed `RD_PAD` arguments, or a message. Shared with [`PadDialog`],
/// so its line reads as the typed form does. Option values are checked by
/// [`pad_apply`], as the command applies them.
#[derive(Debug)]
struct PadArgs {
    opts: Vec<(String, String)>,
    hex: Option<String>,
    /// The words of the line (a grading's name, `LIST`), `BALANCE` taken off.
    rest: String,
    /// `BALANCE` alone (factor 1) or `BALANCE=<factor>`.
    balance: Option<f64>,
}

/// `args` as `RD_PAD` reads them.
fn pad_args(args: &str) -> Result<PadArgs, String> {
    let (opts, hex, rest) = split_args(args);
    for (k, _) in &opts {
        if !["NAME", "SURF", "ELEV", "CUT", "FILL", "STEP", "MAXDIST", "DEL", "RAISE", "BALANCE", "PASTE"].contains(&k.as_str()) {
            return Err(format!("Unknown option '{k}' (NAME, SURF, ELEV, CUT, FILL, STEP, MAXDIST, RAISE, BALANCE, PASTE, DEL)"));
        }
    }
    let mut words: Vec<&str> = rest.split_whitespace().collect();
    let mut balance = opts
        .iter()
        .find(|(k, _)| k == "BALANCE")
        .map(|(_, v)| v.parse::<f64>().ok().filter(|f| f.is_finite() && *f > 0.0).ok_or_else(|| format!("BALANCE={v}: needs a factor above 0")))
        .transpose()?;
    if words.last().is_some_and(|w| w.eq_ignore_ascii_case("BALANCE")) {
        words.pop();
        balance = Some(1.0);
    }
    Ok(PadArgs { rest: words.join(" "), opts, hex, balance })
}

/// Apply `RD_PAD`'s grading options to `g`, or say which value is bad.
/// `surfaces` are the project's surface names: a typed `SURF=` is kept
/// under the stored spelling the grading's stored reference will find.
fn pad_apply(g: &mut project::GradingData, opts: &[(String, String)], surfaces: &[String]) -> Result<(), String> {
    let num = |k: &str, v: &str| v.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("{k}={v}: needs a number above 0"));
    for (k, v) in opts {
        match k.as_str() {
            "CUT" => g.cut = num(k, v)?,
            "FILL" => g.fill = num(k, v)?,
            "STEP" => g.step = num(k, v)?,
            "MAXDIST" => g.max_dist = num(k, v)?,
            "RAISE" => g.raise += v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("RAISE={v}: needs a number of metres (negative lowers)"))?,
            "ELEV" if v == "-" => g.elev = None,
            "ELEV" => g.elev = Some(v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("ELEV={v}: needs an elevation, or - for the footprint's own"))?),
            "SURF" => {
                g.surface = match find_named(surfaces, v) {
                    Some(i) => surfaces[i].clone(),
                    None => return Err(format!("No surface named '{v}'")),
                };
            }
            _ => {}
        }
    }
    Ok(())
}

/// A new grading with the default slopes, step and reach.
fn new_grading(name: String, footprint: Vec<[f64; 3]>, surface: String) -> project::GradingData {
    project::GradingData {
        name,
        footprint,
        surface,
        cut: civil_engine::grading::DEFAULT_SLOPE,
        fill: civil_engine::grading::DEFAULT_SLOPE,
        step: civil_engine::grading::DEFAULT_STEP,
        max_dist: civil_engine::grading::DEFAULT_MAX_DIST,
        elev: None,
        raise: 0.0,
    }
}

/// The project's surfaces a pad can grade to: those that aren't a grading's.
fn ground_surfaces(p: &Project) -> Vec<String> {
    p.surfaces().into_iter().filter(|s| !matches!(s.definition, civil_engine::surface::Definition::Grading { .. })).map(|s| s.name).collect()
}

/// The bare `RD_PAD` dialog: the new grading's name, its ground surface,
/// elevation, slopes, step and reach. OK checks the values as the typed
/// form would, keeps the line and takes the footprint pick itself, as the
/// typed form does ([`PickObject`]), dispatching once with the picked
/// `#<handle>`: a dispatched line ends with an Enter that would cancel a
/// pick it started. A refusal reopens the dialog with the message and the
/// values as given. Cancel changes nothing.
struct PadDialog {
    /// Surfaces that aren't a grading's.
    grounds: Vec<String>,
    /// Names of gradings and surfaces, which a new grading can't take.
    taken: Vec<String>,
    name: String,
    /// Index into `grounds`.
    choice: usize,
    /// Blank: the footprint's own elevations.
    elev: String,
    cut: String,
    fill: String,
    step: String,
    max_dist: String,
    /// Blank: no finished ground surface.
    paste: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
    /// After OK: the footprint pick.
    then: Option<PickObject>,
}

impl PadDialog {
    fn new(grounds: Vec<String>, taken: Vec<String>) -> Self {
        // As the command names one: the first `Pad <k>` not taken.
        let name = (1..).map(|k| format!("Pad {k}")).find(|n| !taken.iter().any(|t| t.trim().eq_ignore_ascii_case(n))).unwrap();
        Self {
            grounds,
            taken,
            name,
            choice: 0,
            elev: String::new(),
            cut: civil_engine::grading::DEFAULT_SLOPE.to_string(),
            fill: civil_engine::grading::DEFAULT_SLOPE.to_string(),
            step: civil_engine::grading::DEFAULT_STEP.to_string(),
            max_dist: civil_engine::grading::DEFAULT_MAX_DIST.to_string(),
            paste: String::new(),
            error: None,
            closed: false,
            then: None,
        }
    }

    /// `None` when the project has no surface to grade to.
    fn from_project(p: &Project) -> Option<Self> {
        let grounds = ground_surfaces(p);
        let taken = p.gradings().into_iter().map(|g| g.name).chain(p.surfaces().into_iter().map(|s| s.name)).collect();
        (!grounds.is_empty()).then(|| Self::new(grounds, taken))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Create Pad").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let text = |id: &str, label: &str, default: &str| DialogControl::Text { id: id.into(), label: label.into(), default: default.into() };
        d.with_control(DialogControl::InfoText {
            text: "After OK, pick a closed polyline: the pad's footprint. Slopes go out from it until they meet the ground, which is never changed.".into(),
            align_h: None,
        })
        .with_control(text("name", "Name (blank: next Pad <n>):", &self.name))
        .with_control(DialogControl::Choice { id: "surf".into(), label: "Ground surface:".into(), options: self.grounds.clone(), default_index: self.choice })
        .with_control(text("elev", "Pad elevation (m; blank: the footprint's own):", &self.elev))
        .with_control(text("cut", "Cut slope (H per 1 V):", &self.cut))
        .with_control(text("fill", "Fill slope (H per 1 V):", &self.fill))
        .with_control(text("step", "Slope lines every (m):", &self.step))
        .with_control(text("maxdist", "Look for ground within (m):", &self.max_dist))
        .with_control(text("paste", "Also make a finished ground surface named (blank: none):", &self.paste))
        .submit_label("Pick Footprint")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("ELEV", "Pad elevation"), ("CUT", "Cut slope"), ("FILL", "Fill slope"), ("STEP", "Slope lines every"), ("MAXDIST", "Look for ground within"), ("PASTE", "Finished ground surface"), ("SURF", "Ground surface"), ("NAME", "Name")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("surf") {
            if *index < self.grounds.len() {
                self.choice = *index;
            }
        }
        for (id, field) in [("name", &mut self.name), ("elev", &mut self.elev), ("cut", &mut self.cut), ("fill", &mut self.fill), ("step", &mut self.step), ("maxdist", &mut self.max_dist), ("paste", &mut self.paste)] {
            if let Some(DialogValue::Text(t)) = values.get(id) {
                *field = t.trim().to_owned();
            }
        }
        // One value each, so the typed line's tokens are all of it.
        for (k, v) in [("ELEV", &self.elev), ("CUT", &self.cut), ("FILL", &self.fill), ("STEP", &self.step), ("MAXDIST", &self.max_dist)] {
            if v.split_whitespace().count() > 1 {
                return Err(format!("{k}='{v}': one number"));
            }
        }
        let name = &self.name;
        if !name.is_empty() {
            // Later typed lines (RD_PAD <name>, RD_PADRAISE …) carry it as words.
            pad_line_name(name)?;
            if self.taken.iter().any(|t| t.trim().eq_ignore_ascii_case(name)) {
                return Err(format!("'{name}' is taken by a grading or surface; give the pad another name"));
            }
        }
        let ground = &self.grounds[self.choice];
        let paste = &self.paste;
        if !paste.is_empty() {
            // A new pad has no finished ground yet: the name must be free.
            if pad_line_name(paste).is_err() || paste.contains('_') {
                return Err(format!("PASTE='{paste}': a surface name takes one space between words, and no =, # or _"));
            }
            if paste.eq_ignore_ascii_case(name) || self.taken.iter().any(|t| t.trim().eq_ignore_ascii_case(paste)) {
                return Err(format!("PASTE='{paste}': that name is taken by a pad or a surface (the pad's own name included); the finished ground is a new surface"));
            }
        }
        let mut line = String::from("RD_PAD");
        if !name.is_empty() {
            line.push_str(&format!(" NAME={}", name.replace(' ', "_")));
        }
        line.push_str(&format!(" SURF={}", ground.replace(' ', "_")));
        if !self.elev.is_empty() {
            line.push_str(&format!(" ELEV={}", self.elev));
        }
        line.push_str(&format!(" CUT={} FILL={} STEP={} MAXDIST={}", self.cut, self.fill, self.step, self.max_dist));
        if !paste.is_empty() {
            line.push_str(&format!(" PASTE={}", paste.replace(' ', "_")));
        }
        // The typed form's own checks, on the line OK would dispatch.
        let a = pad_args(line.strip_prefix("RD_PAD ").unwrap())?;
        let mut g = new_grading(String::new(), Vec::new(), String::new());
        pad_apply(&mut g, &a.opts, &self.grounds)?;
        let carried = a.opts.iter().find(|(k, _)| k == "NAME").map(|(_, v)| v.replace('_', " ")).unwrap_or_default();
        if carried != *name {
            return Err(format!("'{name}': the typed line can't carry this name (one space between words, no _)"));
        }
        if g.surface != *ground {
            return Err(format!("'{ground}': the typed line would read another surface (a _ token can mean another spelling); rename it first"));
        }
        let carried = a.opts.iter().find(|(k, _)| k == "PASTE").map(|(_, v)| v.replace('_', " ")).unwrap_or_default();
        if a.hex.is_some() || !a.rest.is_empty() || a.balance.is_some() || carried != *paste {
            return Err("the typed line would read these values differently".into());
        }
        Ok(line)
    }
}

impl InteractiveCommand for PadDialog {
    fn prompt(&self) -> String {
        if let Some(t) = &self.then {
            return t.prompt();
        }
        match &self.error {
            Some(e) => format!("RD_PAD  {e}. Fix the values:"),
            None => "RD_PAD  Create pad:".into(),
        }
    }
    fn needs_object_pick(&self) -> bool {
        self.then.as_ref().is_some_and(|t| t.needs_object_pick())
    }
    /// After OK, the click is the typed footprint [`PickObject`]'s.
    fn on_object_pick(&mut self, handle: Handle, pt: [f64; 3]) -> CommandStep {
        match self.then.take() {
            Some(mut t) => t.on_object_pick(handle, pt),
            None => CommandStep::NeedPoint,
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        self.then.as_mut().map(|t| t.on_point(pt)).unwrap_or(CommandStep::NeedPoint)
    }
    /// An Enter while the dialog is open keeps it; at the footprint it
    /// cancels, as the typed pick does; once answered it just ends.
    fn on_enter(&mut self) -> CommandStep {
        match self.then.take() {
            Some(mut t) => t.on_enter(),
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
                // Keep the line and pick the footprint here: a Dispatch may
                // not lead into start_interactive, or the host's Enter
                // cancels the pick.
                self.closed = true;
                self.error = None;
                self.then = Some(PickObject {
                    command: "RD_PAD",
                    args: line.strip_prefix("RD_PAD ").unwrap_or_default().to_owned(),
                    prompt: "Select a closed polyline (the pad's footprint):",
                });
                CommandStep::NeedPoint
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// `RD_PAD [name] [NAME=] [SURF=] [ELEV=<z>|-] [CUT=2] [FILL=2] [STEP=5] [MAXDIST=100] [PASTE=<new surface>]`:
/// grade a closed polyline (the pad's footprint) to a surface (Road's
/// Create Pad; Civil 3D's feature-line grading to a surface): slopes at
/// CUT or FILL (H:V) out to the daylight line, a surface named after the
/// grading, its lines on C-GRAD-*, and the cut and fill against the
/// ground. With the name of an existing grading, re-run it with the
/// options given. `RD_PAD LIST` lists them; `RD_PAD DEL=<name>` deletes
/// one (files kept in `grading/deleted/`). The grading follows its ground
/// surface when that is rebuilt or edited. `PASTE=<name>` also makes a
/// finished ground: a new surface, the ground with the pad pasted in
/// ([`paste_finished`]); the ground itself is never changed. Bare, with a project open,
/// [`PadDialog`] asks for the values, then the footprint pick; with no
/// ground surface it says so.
pub fn pad(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            return match PadDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no surface to grade to. Make one with RD_SURFCREATE.", p.name)),
            };
        }
        let PadArgs { opts, hex, rest, balance } = pad_args(args)?;
        let get = |k: &str| opts.iter().find(|(o, _)| o == k).map(|(_, v)| v.clone());
        // The finished ground to make (a typed _ is a space, as in NAME=).
        let paste = get("PASTE").map(|n| n.replace('_', " "));
        if paste.is_some() && (rest.eq_ignore_ascii_case("LIST") || get("DEL").is_some()) {
            return Err("PASTE= goes with making or changing a pad, not with LIST or DEL=.".into());
        }
        if rest.eq_ignore_ascii_case("LIST") {
            let list = p.gradings();
            if list.is_empty() {
                host.push_info(&say_the_buttons(&format!("Civil-OCS: project '{}' has no gradings. Make one with RD_PAD.", p.name)));
            }
            for g in &list {
                let mut elev = g.elev.map(|z| format!(", flat at {z:.3}")).unwrap_or_default();
                if g.raise != 0.0 {
                    elev.push_str(&format!(", raised {:+.3} m", g.raise));
                }
                host.push_output(&format!("  {}: to '{}', {}:1 cut, {}:1 fill, {} footprint points{elev}, step {} m, max {} m", g.name, g.surface, g.cut, g.fill, g.footprint.len(), g.step, g.max_dist));
            }
            return Ok(());
        }
        if let Some(name) = get("DEL") {
            let g = p.grading(&name)?;
            // The grading's surface is deleted with it, so what blocks a plain
            // `RD_SURFDELETE` blocks this too (corridors that target it or
            // name it in a slot, gradings graded to it, volume surfaces and
            // surface profiles built from it) -- less the grading itself,
            // whose own surface this delete takes.
            let own = format!("grading '{}' (its own surface", g.name);
            let users: Vec<String> = p.core().surface_dependents(&g.name).blockers().into_iter().filter(|u| !u.starts_with(&own)).collect();
            if !users.is_empty() {
                return Err(format!(
                    "Surface '{}' is used by {}; change those first.{}",
                    g.name,
                    users.join(", "),
                    polyline_section_remove_hint(&users)
                ));
            }
            host.push_undo(&undo_cmd("RD_PAD"));
            draw::erase_tagged(host, &draw::GRADING_LAYERS, &Tag::grading(&g.name));
            draw::erase_tagged(host, &draw::SURFACE_LAYERS, &Tag::surface(&g.name));
            p.delete_grading(&g.name)?;
            host.bump_geometry();
            host.set_dirty();
            host.push_info(&format!("Civil-OCS: deleted grading '{}' and its surface (kept in grading/deleted/).", g.name));
            return Ok(());
        }
        let grounds: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        let apply = |g: &mut project::GradingData| pad_apply(g, &opts, &grounds);
        // Re-run an existing grading with new options.
        if hex.is_none() && !rest.is_empty() {
            if let Ok(mut g) = p.grading(&rest) {
                if get("NAME").is_some() {
                    return Err("To rename a grading, delete it (DEL=) and make it again.".into());
                }
                apply(&mut g)?;
                if let Some(s) = get("SURF") {
                    g.surface = p.surface(&s)?.name;
                }
                return pad_run(host, &p, g, balance, paste.as_deref());
            }
        }
        let Some(hex) = hex else {
            let args = [opts_text(&opts), if rest.is_empty() { String::new() } else { format!("NAME={}", rest.replace(' ', "_")) }, if balance.is_some() && get("BALANCE").is_none() { "BALANCE".into() } else { String::new() }].join(" ");
            host.start_interactive(crate::commands::polished(Box::new(PickObject { command: "RD_PAD", args: args.trim().to_owned(), prompt: "Select a closed polyline (the pad's footprint):" })));
            return Ok(());
        };
        let h = Handle::from(u64::from_str_radix(&hex, 16).map_err(|_| format!("bad handle '{hex}'"))?);
        let e = host.entities_batch(&[h])?.into_iter().next().flatten().ok_or_else(|| format!("Object {hex} is not in the drawing."))?;
        let footprint = footprint_of(&e).map_err(|e| format!("Object {hex}: {e}"))?;
        let name = match get("NAME").map(|n| n.replace('_', " ")).or_else(|| (!rest.is_empty()).then(|| rest.clone())) {
            Some(n) => n,
            None => (1..).map(|k| format!("Pad {k}")).find(|n| p.grading(n).is_err() && p.surface(n).is_err()).unwrap(),
        };
        if p.grading_stored(&name).is_ok() {
            return Err(format!("Grading '{name}' exists: RD_PAD {name} CUT=… changes it, RD_PAD DEL={} deletes it.", name.replace(' ', "_")));
        }
        if p.surface_stored(&name).is_ok() {
            return Err(format!("There is already a surface named '{name}'; give the grading another NAME=."));
        }
        // Ground: SURF=, else the project's only surface that isn't a grading's.
        let surface = match get("SURF") {
            Some(s) => p.surface(&s)?.name,
            None => {
                let grounds = ground_surfaces(&p);
                match grounds.as_slice() {
                    [one] => one.clone(),
                    [] => return Err(format!("Project '{}' has no surface to grade to. Make one with RD_SURFCREATE.", p.name)),
                    _ => return Err(format!("Name the ground surface: SURF=<name> ({}).", grounds.join(", "))),
                }
            }
        };
        let mut g = new_grading(name, footprint, surface);
        apply(&mut g)?;
        if g.elev.is_none() && g.raise == 0.0 && g.footprint.iter().all(|q| q[2] == 0.0) {
            return Err("The footprint is at elevation 0. Give ELEV=<pad elevation> (ELEV=0 if it really is at 0), or pick a 3D polyline drawn at its elevations.".into());
        }
        pad_run(host, &p, g, balance, paste.as_deref())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pad_footprints() {
        use ocs_plugin_api::host::codec::entities::{LwPolyline, LwVertex, Polyline3D};
        use ocs_plugin_api::host::codec::types::{Vector2, Vector3};
        // A closed lightweight square at elevation 105: its four corners, not repeated.
        let mut lw = LwPolyline::new();
        for (x, y) in [(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)] {
            lw.add_vertex(LwVertex::with_bulge(Vector2::new(x, y), 0.0));
        }
        lw.elevation = 105.0;
        lw.is_closed = true;
        let f = footprint_of(&EntityType::LwPolyline(lw.clone())).unwrap();
        assert_eq!(f, [[0.0, 0.0, 105.0], [0.0, 20.0, 105.0], [20.0, 20.0, 105.0], [20.0, 0.0, 105.0]]);
        lw.is_closed = false;
        assert!(footprint_of(&EntityType::LwPolyline(lw)).unwrap_err().contains("not closed"));
        // A 3D polyline keeps each vertex's elevation; ending on its start counts as closed.
        let mut p3 = Polyline3D::new();
        for (x, y, z) in [(0.0, 0.0, 101.0), (30.0, 0.0, 102.0), (30.0, 10.0, 103.0), (0.0, 0.0005, 101.0)] {
            p3.add_vertex(Vector3::new(x, y, z));
        }
        let f = footprint_of(&EntityType::Polyline3D(p3)).unwrap();
        assert_eq!(f, [[0.0, 0.0, 101.0], [0.0, 30.0, 102.0], [10.0, 30.0, 103.0]]);
        let line = EntityType::Line(ocs_plugin_api::host::codec::entities::Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(1.0, 0.0, 0.0)));
        assert!(footprint_of(&line).is_err());
    }

    #[test]
    fn grading_record_and_entities() {
        let g = crate::project::GradingData {
            name: "Pad 1".into(),
            footprint: vec![[0.0, 0.0, 104.0], [0.0, 20.0, 104.0], [20.0, 20.0, 106.0], [20.0, 0.0, 104.0]],
            surface: "EG".into(),
            cut: 2.0,
            fill: 3.0,
            step: 5.0,
            max_dist: 100.0,
            elev: None,
            raise: 0.0,
        };
        let json = serde_json::to_string(&g).unwrap();
        assert!(json.contains("\"maxDist\":100.0") && !json.contains("elev") && !json.contains("raise"));
        let up = crate::project::GradingData { raise: 1.5, ..g.clone() };
        assert_eq!(up.points()[2][2], 107.5);
        assert!(serde_json::to_string(&up).unwrap().contains("\"raise\":1.5"));
        assert_eq!(serde_json::from_str::<crate::project::GradingData>(&json).unwrap(), g);
        assert_eq!(g.points()[2][2], 106.0);
        let flat = crate::project::GradingData { elev: Some(105.0), ..g.clone() };
        assert!(flat.points().iter().all(|p| p[2] == 105.0));
        let c = g.criteria();
        assert_eq!((c.cut, c.fill, c.step, c.max_dist), (2.0, 3.0, 5.0, 100.0));
        // Entities: footprint and daylight polylines, one line per projection, and a
        // circle and note per warning (ground ending at e 25).
        let ground = |p: civil_engine::Point| (p.e <= 25.0).then_some(100.0);
        let gr = civil_engine::grading::build_with(&flat.points(), &c, &ground).unwrap();
        let ents = draw::grading_entities(&flat.points(), &gr, 2.0);
        let on = |l: &str| ents.iter().filter(|e| e.common().layer == l).count();
        assert_eq!((on(draw::LAYER_GRAD_FEAT), on(draw::LAYER_GRAD_DAYL)), (1, 1));
        assert_eq!(on(draw::LAYER_GRAD_PROJ), gr.projections.iter().filter(|p| p.length > 0.0).count());
        assert!(!gr.warnings.is_empty());
        assert_eq!(on(draw::LAYER_GRAD_WARN), 2 * gr.warnings.len());
    }

    /// A grading's ground is a stored reference: with 'Old Ground' gone, a
    /// later 'Old_Ground' is not silently used instead.
    #[test]
    fn grading_ground_is_a_stored_reference() {
        use civil_engine::surface::{Definition, SurfaceData};
        let p = crate::project::tests::temp_project("padground");
        let surf = |name: &str| SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin: Default::default() };
        p.save_surface(&surf("Old Ground")).unwrap();
        p.save_surface(&surf("Old_Ground")).unwrap();
        let mut g = grading("Pad 1", 0.0);
        g.surface = "Old Ground".into();
        assert!(check_pad_ground(&p, &g).is_ok());
        std::fs::remove_file(p.dir.join("surface").join("Old Ground.json")).unwrap();
        let e = check_pad_ground(&p, &g).unwrap_err();
        assert!(e.contains("Old Ground"), "{e}");
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    fn grading(name: &str, raise: f64) -> crate::project::GradingData {
        crate::project::GradingData {
            name: name.into(),
            footprint: vec![[0.0, 0.0, 104.0], [0.0, 20.0, 104.0], [20.0, 20.0, 106.0], [20.0, 0.0, 104.0]],
            surface: "EG".into(),
            cut: 2.0,
            fill: 2.0,
            step: 5.0,
            max_dist: 100.0,
            elev: None,
            raise,
        }
    }

    fn raise_dialog() -> PadRaiseDialog {
        PadRaiseDialog::new(vec![("Pad 1".into(), 0.0), ("Lot_2".into(), 1.25)])
    }

    fn raise_submit(d: &mut PadRaiseDialog, pad: usize, dz: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("pad".to_string(), DialogValue::Choice { index: pad, text: d.pads[pad].0.clone() }),
            ("dz".to_string(), DialogValue::Text(dz.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn raise_line(d: &mut PadRaiseDialog, pad: usize, dz: &str) -> String {
        match raise_submit(d, pad, dz) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The dialog lists every grading (with its offset when it has one),
    /// opens on the first and a blank DZ, and only with a grading.
    #[test]
    fn pad_raise_dialog_fill() {
        let d = raise_dialog();
        assert_eq!((d.pad, d.dz.as_str()), (0, ""));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Raise / Lower Pad", "Apply"));
        let (options, default) = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .find_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } if id == "pad" => Some((options.clone(), *default_index)),
                _ => None,
            })
            .unwrap();
        assert_eq!((options, default), (vec!["Pad 1".to_string(), "Lot_2 (offset +1.250 m)".to_string()], 0));
        // No gradings: no dialog (the command says so).
        let p = crate::project::tests::temp_project("padraisefill");
        assert!(PadRaiseDialog::from_project(&p).is_none());
        p.save_grading(&grading("Pad 1", 0.0)).unwrap();
        p.save_grading(&grading("Lot_2", -0.5)).unwrap();
        let d = PadRaiseDialog::from_project(&p).unwrap();
        let mut names: Vec<_> = d.pads.clone();
        names.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(names, [("Lot_2".to_string(), -0.5), ("Pad 1".to_string(), 0.0)]);
    }

    /// OK dispatches the typed form for the values shown; the typed parser
    /// reads it back exactly, and its name finds the pad picked.
    #[test]
    fn pad_raise_dialog_line() {
        let p = crate::project::tests::temp_project("padraiseline");
        for g in [grading("Pad 1", 0.0), grading("Pad_1", 0.0), grading("Lot_2", 1.25)] {
            p.save_grading(&g).unwrap();
        }
        let mut d = raise_dialog();
        let l = raise_line(&mut d, 0, "2.5");
        assert_eq!(l, "RD_PADRAISE Pad 1 DZ=2.5");
        let a = pad_raise_args(l.strip_prefix("RD_PADRAISE ").unwrap()).unwrap();
        assert_eq!((a.name.as_str(), a.dz, a.hex.as_deref()), ("Pad 1", 2.5, None));
        assert_eq!(p.grading(&a.name).unwrap().name, "Pad 1");
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // A negative DZ lowers; spaces around it are dropped; a literal _
        // rides the line as itself and is found exactly.
        let mut d = raise_dialog();
        let l = raise_line(&mut d, 1, " -1.5 ");
        assert_eq!(l, "RD_PADRAISE Lot_2 DZ=-1.5");
        let a = pad_raise_args(l.strip_prefix("RD_PADRAISE ").unwrap()).unwrap();
        assert_eq!((a.name.as_str(), a.dz), ("Lot_2", -1.5));
        assert_eq!(p.grading(&a.name).unwrap().name, "Lot_2");
        let mut d = PadRaiseDialog::new(vec![("Pad 1".into(), 0.0), ("Pad_1".into(), 0.0)]);
        let l = raise_line(&mut d, 1, "1");
        let a = pad_raise_args(l.strip_prefix("RD_PADRAISE ").unwrap()).unwrap();
        assert_eq!(p.grading(&a.name).unwrap().name, "Pad_1");
        // The typed form is unchanged: a missing DZ, an unknown option.
        assert!(pad_raise_args("Pad 1").unwrap_err().contains("Give the change in elevation"));
        assert!(pad_raise_args("Pad 1 DZ=1 X=2").unwrap_err().contains("Unknown option 'X'"));
        // A zero change is refused typed too, as the dialog refuses it.
        assert!(pad_raise_args("Pad 1 DZ=0").unwrap_err().contains("a number other than 0"));
        assert!(pad_raise_args("Pad 1 DZ=-0.0").unwrap_err().contains("a number other than 0"));
        assert_eq!(pad_raise_args("Pad 1 DZ=-0.5").unwrap().dz, -0.5);
        assert_eq!(pad_raise_args("#1F DZ=-2").unwrap().hex.as_deref(), Some("1F"));
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn pad_raise_dialog_refusals_and_cancel() {
        for (dz, want) in [
            ("", "Raise by: needs a number"),
            ("abc", "Raise by 'abc': needs a number"),
            ("inf", "Raise by 'inf': needs a number"),
            ("0", "Raise by '0': a number other than 0"),
            ("-0.0", "Raise by '-0.0': a number other than 0"),
            ("1 2", "one number"),
        ] {
            let mut d = raise_dialog();
            assert!(matches!(raise_submit(&mut d, 1, dz), CommandStep::NeedPoint), "{dz:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{dz:?}: {:?}", d.error);
            assert_eq!((d.pad, d.dz.as_str()), (1, dz.trim()), "kept");
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
            assert!(d.prompt().contains("Fix the values"));
        }
        // Pad names the typed line can't carry.
        for name in ["A=B", "#A", "Pad #1", "A  B", "A\tB", " A"] {
            let mut d = PadRaiseDialog::new(vec![(name.into(), 0.0)]);
            assert!(matches!(raise_submit(&mut d, 0, "1"), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
        }
        // Cancel: nothing dispatched, and Enter just ends.
        let mut d = raise_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn balance_submit(d: &mut PadBalanceDialog, pad: usize, factor: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("pad".to_string(), DialogValue::Choice { index: pad, text: d.pads[pad].0.clone() }),
            ("factor".to_string(), DialogValue::Text(factor.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn balance_line(d: &mut PadBalanceDialog, pad: usize, factor: &str) -> String {
        match balance_submit(d, pad, factor) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    fn balance_dialog() -> PadBalanceDialog {
        PadBalanceDialog::new(vec![("Pad 1".into(), 0.0), ("Lot_2".into(), 1.25)])
    }

    /// The dialog lists every grading (with its offset when it has one),
    /// opens on the first with FACTOR 1, and only with a grading.
    #[test]
    fn pad_balance_dialog_fill() {
        let d = balance_dialog();
        assert_eq!((d.pad, d.factor.as_str()), (0, "1"));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Balance Cut & Fill", "Apply"));
        let ctrls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let (options, default) = ctrls
            .iter()
            .find_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } if id == "pad" => Some((options.clone(), *default_index)),
                _ => None,
            })
            .unwrap();
        assert_eq!((options, default), (vec!["Pad 1".to_string(), "Lot_2 (offset +1.250 m)".to_string()], 0));
        let factor = ctrls.iter().find_map(|c| match c {
            DialogControl::Text { id, default, .. } if id == "factor" => Some(default.clone()),
            _ => None,
        });
        assert_eq!(factor.as_deref(), Some("1"));
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.contains("shrink or swell"))));
        // No gradings: no dialog (the command says so).
        let p = crate::project::tests::temp_project("padbalancefill");
        assert!(PadBalanceDialog::from_project(&p).is_none());
        p.save_grading(&grading("Pad 1", 0.0)).unwrap();
        p.save_grading(&grading("Lot_2", -0.5)).unwrap();
        let d = PadBalanceDialog::from_project(&p).unwrap();
        let mut names: Vec<_> = d.pads.clone();
        names.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(names, [("Lot_2".to_string(), -0.5), ("Pad 1".to_string(), 0.0)]);
    }

    /// OK dispatches the typed form for the values shown; the typed parser
    /// reads it back exactly, and its name finds the pad picked.
    #[test]
    fn pad_balance_dialog_line() {
        let p = crate::project::tests::temp_project("padbalanceline");
        for g in [grading("Pad 1", 0.0), grading("Pad_1", 0.0), grading("Lot_2", 1.25)] {
            p.save_grading(&g).unwrap();
        }
        let mut d = balance_dialog();
        let l = balance_line(&mut d, 0, "1");
        assert_eq!(l, "RD_PADBALANCE Pad 1 FACTOR=1");
        let a = pad_balance_args(l.strip_prefix("RD_PADBALANCE ").unwrap()).unwrap();
        assert_eq!((a.name.as_str(), a.factor, a.hex.as_deref()), ("Pad 1", 1.0, None));
        assert_eq!(p.grading(&a.name).unwrap().name, "Pad 1");
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let mut d = balance_dialog();
        let l = balance_line(&mut d, 1, " 1.25 ");
        assert_eq!(l, "RD_PADBALANCE Lot_2 FACTOR=1.25");
        let a = pad_balance_args(l.strip_prefix("RD_PADBALANCE ").unwrap()).unwrap();
        assert_eq!((a.name.as_str(), a.factor), ("Lot_2", 1.25));
        assert_eq!(p.grading(&a.name).unwrap().name, "Lot_2");
        let mut d = PadBalanceDialog::new(vec![("Pad 1".into(), 0.0), ("Pad_1".into(), 0.0)]);
        let l = balance_line(&mut d, 1, "0.9");
        let a = pad_balance_args(l.strip_prefix("RD_PADBALANCE ").unwrap()).unwrap();
        assert_eq!(p.grading(&a.name).unwrap().name, "Pad_1");
        // The typed form is unchanged: FACTOR alone (no name), the default
        // factor, an unknown option, a picked handle.
        let a = pad_balance_args("FACTOR=1.1").unwrap();
        assert_eq!((a.name.as_str(), a.factor, a.hex.is_none()), ("", 1.1, true));
        assert_eq!(pad_balance_args("Pad 1").unwrap().factor, 1.0);
        assert!(pad_balance_args("Pad 1 X=2").unwrap_err().contains("Unknown option 'X'"));
        assert!(pad_balance_args("FACTOR=0").unwrap_err().contains("above 0"));
        assert_eq!(pad_balance_args("#1F FACTOR=2").unwrap().hex.as_deref(), Some("1F"));
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn pad_balance_dialog_refusals_and_cancel() {
        for (f, want) in [
            ("", "Shrink or swell factor: needs a factor above 0"),
            ("abc", "Shrink or swell factor 'abc': needs a factor above 0"),
            ("inf", "Shrink or swell factor 'inf': needs a factor above 0"),
            ("NaN", "Shrink or swell factor 'NaN': needs a factor above 0"),
            ("0", "Shrink or swell factor '0': needs a factor above 0"),
            ("-1.2", "Shrink or swell factor '-1.2': needs a factor above 0"),
            ("1 2", "one factor"),
        ] {
            let mut d = balance_dialog();
            assert!(matches!(balance_submit(&mut d, 1, f), CommandStep::NeedPoint), "{f:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{f:?}: {:?}", d.error);
            assert_eq!((d.pad, d.factor.as_str()), (1, f.trim()), "kept");
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
            assert!(d.prompt().contains("Fix the values"));
        }
        for name in ["A=B", "#A", "Pad #1", "A  B", "A\tB", " A"] {
            let mut d = PadBalanceDialog::new(vec![(name.into(), 0.0)]);
            assert!(matches!(balance_submit(&mut d, 0, "1"), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
        }
        let mut d = balance_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn volume_submit(d: &mut PadVolumeDialog, pad: usize, cut: &str, fill: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("pad".to_string(), DialogValue::Choice { index: pad, text: String::new() }),
            ("cut".to_string(), DialogValue::Text(cut.into())),
            ("fill".to_string(), DialogValue::Text(fill.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn volume_line(d: &mut PadVolumeDialog, pad: usize, cut: &str, fill: &str) -> String {
        match volume_submit(d, pad, cut, fill) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    fn volume_dialog() -> PadVolumeDialog {
        PadVolumeDialog::new(vec![("Pad 1".into(), 0.0), ("Lot_2".into(), 1.25)])
    }

    /// The dialog offers all pads first, then every grading (with its
    /// offset when it has one), CUT and FILL at 1, and only with a grading.
    #[test]
    fn pad_volume_dialog_fill() {
        let d = volume_dialog();
        assert_eq!((d.choice, d.cut.as_str(), d.fill.as_str()), (0, "1", "1"));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Pad Volumes", "Report"));
        let ctrls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let (options, default) = ctrls
            .iter()
            .find_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } if id == "pad" => Some((options.clone(), *default_index)),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            (options, default),
            (vec!["All pads (*)".to_string(), "Pad 1".to_string(), "Lot_2 (offset +1.250 m)".to_string()], 0)
        );
        for want in ["cut", "fill"] {
            let v = ctrls.iter().find_map(|c| match c {
                DialogControl::Text { id, default, .. } if id == want => Some(default.clone()),
                _ => None,
            });
            assert_eq!(v.as_deref(), Some("1"), "{want}");
        }
        let p = crate::project::tests::temp_project("padvolumefill");
        assert!(PadVolumeDialog::from_project(&p).is_none());
        p.save_grading(&grading("Pad 1", 0.0)).unwrap();
        p.save_grading(&grading("Lot_2", -0.5)).unwrap();
        let d = PadVolumeDialog::from_project(&p).unwrap();
        let mut names: Vec<_> = d.pads.clone();
        names.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(names, [("Lot_2".to_string(), -0.5), ("Pad 1".to_string(), 0.0)]);
    }

    /// OK dispatches the typed form for the values shown, for one pad or
    /// all; the typed parser reads it back exactly.
    #[test]
    fn pad_volume_dialog_line() {
        let p = crate::project::tests::temp_project("padvolumeline");
        for g in [grading("Pad 1", 0.0), grading("Pad_1", 0.0), grading("Lot_2", 1.25)] {
            p.save_grading(&g).unwrap();
        }
        let mut d = volume_dialog();
        let l = volume_line(&mut d, 0, "1", "1");
        assert_eq!(l, "RD_PADVOLUME * CUT=1 FILL=1");
        let a = pad_volume_args(l.strip_prefix("RD_PADVOLUME ").unwrap()).unwrap();
        assert_eq!((a.name.as_str(), a.cut, a.fill, a.hex.as_deref()), ("*", 1.0, 1.0, None));
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let mut d = volume_dialog();
        let l = volume_line(&mut d, 1, " 1.1 ", "0");
        assert_eq!(l, "RD_PADVOLUME Pad 1 CUT=1.1 FILL=0");
        let a = pad_volume_args(l.strip_prefix("RD_PADVOLUME ").unwrap()).unwrap();
        assert_eq!((a.name.as_str(), a.cut, a.fill), ("Pad 1", 1.1, 0.0));
        assert_eq!(p.grading(&a.name).unwrap().name, "Pad 1");
        let mut d = volume_dialog();
        let l = volume_line(&mut d, 2, "1", "0.9");
        let a = pad_volume_args(l.strip_prefix("RD_PADVOLUME ").unwrap()).unwrap();
        assert_eq!((a.name.as_str(), a.fill), ("Lot_2", 0.9));
        let mut d = PadVolumeDialog::new(vec![("Pad 1".into(), 0.0), ("Pad_1".into(), 0.0)]);
        let l = volume_line(&mut d, 2, "1", "1");
        let a = pad_volume_args(l.strip_prefix("RD_PADVOLUME ").unwrap()).unwrap();
        assert_eq!(p.grading(&a.name).unwrap().name, "Pad_1");
        // The typed form is unchanged: options alone (no name), defaults,
        // an unknown option, a picked handle.
        let a = pad_volume_args("CUT=1.2").unwrap();
        assert_eq!((a.name.as_str(), a.cut, a.fill, a.hex.is_none()), ("", 1.2, 1.0, true));
        let a = pad_volume_args("*").unwrap();
        assert_eq!((a.name.as_str(), a.cut, a.fill), ("*", 1.0, 1.0));
        assert!(pad_volume_args("Pad 1 X=2").unwrap_err().contains("Unknown option 'X'"));
        assert!(pad_volume_args("FILL=-1").unwrap_err().contains("0 or more"));
        assert_eq!(pad_volume_args("#1F CUT=2").unwrap().hex.as_deref(), Some("1F"));
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn pad_volume_dialog_refusals_and_cancel() {
        for (c, f, want) in [
            ("", "1", "Cut factor: needs a factor of 0 or more"),
            ("1", "", "Fill factor: needs a factor of 0 or more"),
            ("abc", "1", "Cut factor 'abc': needs a factor of 0 or more"),
            ("1", "inf", "Fill factor 'inf': needs a factor of 0 or more"),
            ("NaN", "1", "Cut factor 'NaN': needs a factor of 0 or more"),
            ("1", "-0.1", "Fill factor '-0.1': needs a factor of 0 or more"),
            ("1 2", "1", "Cut factor '1 2': one factor"),
            ("1", "1 2", "Fill factor '1 2': one factor"),
        ] {
            let mut d = volume_dialog();
            assert!(matches!(volume_submit(&mut d, 2, c, f), CommandStep::NeedPoint), "{c:?} {f:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{c:?} {f:?}: {:?}", d.error);
            assert_eq!((d.choice, d.cut.as_str(), d.fill.as_str()), (2, c.trim(), f.trim()), "kept");
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
            assert!(d.prompt().contains("Fix the values"));
        }
        for name in ["A=B", "#A", "Pad #1", "A  B", "A\tB", " A"] {
            let mut d = PadVolumeDialog::new(vec![(name.into(), 0.0)]);
            assert!(matches!(volume_submit(&mut d, 1, "1", "1"), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
        }
        let mut d = PadVolumeDialog::new(vec![("*".into(), 0.0)]);
        assert!(matches!(volume_submit(&mut d, 1, "1", "1"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("all pads"));
        // A bad name doesn't stop all pads.
        let mut d = PadVolumeDialog::new(vec![("A=B".into(), 0.0)]);
        assert_eq!(volume_line(&mut d, 0, "1", "1"), "RD_PADVOLUME * CUT=1 FILL=1");
        let mut d = volume_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn pad_submit(d: &mut PadDialog, f: &[(&str, &str)], surf: usize) -> CommandStep {
        let mut v: std::collections::HashMap<String, DialogValue> = [("name", d.name.clone()), ("elev", d.elev.clone()), ("cut", d.cut.clone()), ("fill", d.fill.clone()), ("step", d.step.clone()), ("maxdist", d.max_dist.clone())]
            .into_iter()
            .map(|(k, x)| (k.to_string(), DialogValue::Text(x)))
            .collect();
        for (k, x) in f {
            v.insert(k.to_string(), DialogValue::Text(x.to_string()));
        }
        v.insert("surf".into(), DialogValue::Choice { index: surf, text: String::new() });
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// OK must not dispatch: a Dispatch may not lead into the footprint
    /// pick, or the host's Enter would cancel it. It keeps the line and
    /// takes the pick itself, which dispatches once with the typed
    /// `#<handle>` form.
    fn pad_line(d: &mut PadDialog, f: &[(&str, &str)], surf: usize) -> String {
        let step = pad_submit(d, f, surf);
        assert!(matches!(step, CommandStep::NeedPoint), "OK must not dispatch before the pick: {step:?}");
        assert!(d.modal_dialog().is_none(), "the dialog closes at OK");
        assert!(d.needs_object_pick(), "the footprint pick follows OK");
        assert!(d.prompt().contains("Select a closed polyline"), "{}", d.prompt());
        match d.on_object_pick(Handle::from(0x2F), [0.0; 3]) {
            CommandStep::Dispatch(l) => {
                assert!(matches!(d.on_enter(), CommandStep::Done), "one dispatch only");
                l
            }
            other => panic!("expected a dispatch after the pick, got {other:?}: {:?}", d.error),
        }
    }

    /// PASTE rides the line only when given (a typed _ for each space);
    /// a taken name, the pad's own, or one the line can't carry reopens.
    #[test]
    fn pad_dialog_paste() {
        let mut d = pad_dialog();
        assert_eq!(d.paste, "");
        let l = pad_line(&mut d, &[("paste", "Finished Ground")], 0);
        assert_eq!(l, "RD_PAD NAME=Pad_3 SURF=EG CUT=2 FILL=2 STEP=5 MAXDIST=100 PASTE=Finished_Ground #2F");
        let a = pad_args(l.strip_prefix("RD_PAD ").unwrap()).unwrap();
        assert!(a.opts.contains(&("PASTE".to_string(), "Finished_Ground".to_string())));
        for (paste, want) in [("EG", "is taken"), ("old ground", "is taken"), ("Pad 1", "is taken"), ("Pad 3", "is taken"), ("A=B", "one space between words"), ("A  B", "one space between words"), ("A_B", "one space between words"), ("#A", "one space between words")] {
            let mut d = pad_dialog();
            assert!(matches!(pad_submit(&mut d, &[("paste", paste)], 0), CommandStep::NeedPoint), "{paste}");
            assert!(d.error.as_deref().unwrap().contains(want), "{paste}: {:?}", d.error);
            assert_eq!(d.paste, paste, "kept");
            assert!(d.modal_dialog().is_some() && !d.needs_object_pick(), "{paste}: reopened, no pick");
        }
    }

    fn pad_dialog() -> PadDialog {
        PadDialog::new(vec!["EG".into(), "Old Ground".into()], vec!["Pad 1".into(), "EG".into(), "Old Ground".into(), "pad 2".into()])
    }

    fn flat_surface(name: &str, grading: bool) -> civil_engine::surface::SurfaceData {
        use civil_engine::surface::{Definition, SurfaceData, Tin};
        let pts: Vec<_> = [(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (100.0, 100.0)].iter().map(|&(n, e)| (Point::new(n, e), 1.0)).collect();
        let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
        let definition = if grading { Definition::Grading { grading: name.into() } } else { Definition::Tin };
        SurfaceData { name: name.into(), desc: None, definition, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
    }

    /// The dialog offers the next free name, the ground surfaces (not a
    /// grading's), ELEV blank and the command's defaults; only with a ground.
    #[test]
    fn pad_dialog_fill() {
        let d = pad_dialog();
        assert_eq!(
            (d.name.as_str(), d.choice, d.elev.as_str(), d.cut.as_str(), d.fill.as_str(), d.step.as_str(), d.max_dist.as_str()),
            ("Pad 3", 0, "", "2", "2", "5", "100")
        );
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Create Pad", "Pick Footprint"));
        let ctrls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let surf = ctrls.iter().find_map(|c| match c {
            DialogControl::Choice { id, options, default_index, .. } if id == "surf" => Some((options.clone(), *default_index)),
            _ => None,
        });
        assert_eq!(surf, Some((vec!["EG".to_string(), "Old Ground".to_string()], 0)));
        for (want, val) in [("name", "Pad 3"), ("elev", ""), ("cut", "2"), ("fill", "2"), ("step", "5"), ("maxdist", "100")] {
            let v = ctrls.iter().find_map(|c| match c {
                DialogControl::Text { id, default, .. } if id == want => Some(default.clone()),
                _ => None,
            });
            assert_eq!(v.as_deref(), Some(val), "{want}");
        }
        let p = crate::project::tests::temp_project("paddialogfill");
        assert!(PadDialog::from_project(&p).is_none());
        p.save_surface(&flat_surface("Pad 1", true)).unwrap();
        assert!(PadDialog::from_project(&p).is_none(), "a grading's surface is no ground");
        p.save_surface(&flat_surface("EG", false)).unwrap();
        p.save_grading(&grading("Pad 1", 0.0)).unwrap();
        let d = PadDialog::from_project(&p).unwrap();
        assert_eq!((d.grounds.clone(), d.name.as_str()), (vec!["EG".to_string()], "Pad 2"));
    }

    /// OK keeps the typed line and goes on to the footprint pick; the pick
    /// dispatches it once with the picked `#<handle>`, which the typed
    /// parser reads back exactly.
    #[test]
    fn pad_dialog_line() {
        let mut d = pad_dialog();
        let l = pad_line(&mut d, &[], 0);
        assert_eq!(l, "RD_PAD NAME=Pad_3 SURF=EG CUT=2 FILL=2 STEP=5 MAXDIST=100 #2F");
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let mut d = pad_dialog();
        let l = pad_line(&mut d, &[("name", " Lot 7 "), ("elev", " 101.5 "), ("cut", "3"), ("fill", "1.5"), ("step", "2"), ("maxdist", "50")], 1);
        assert_eq!(l, "RD_PAD NAME=Lot_7 SURF=Old_Ground ELEV=101.5 CUT=3 FILL=1.5 STEP=2 MAXDIST=50 #2F");
        let a = pad_args(l.strip_prefix("RD_PAD ").unwrap()).unwrap();
        assert_eq!((a.rest.as_str(), a.hex.as_deref(), a.balance), ("", Some("2F"), None));
        let mut g = new_grading(String::new(), vec![], String::new());
        pad_apply(&mut g, &a.opts, &["Old Ground".to_string()]).unwrap();
        assert_eq!((g.surface.as_str(), g.elev, g.cut, g.fill, g.step, g.max_dist), ("Old Ground", Some(101.5), 3.0, 1.5, 2.0, 50.0));
        // Blank name: the command names it; ELEV=- is the footprint's own.
        let mut d = pad_dialog();
        let l = pad_line(&mut d, &[("name", ""), ("elev", "-")], 0);
        assert_eq!(l, "RD_PAD SURF=EG ELEV=- CUT=2 FILL=2 STEP=5 MAXDIST=100 #2F");
        // The typed form is unchanged.
        let a = pad_args("Pad 1 CUT=3 BALANCE").unwrap();
        assert_eq!((a.rest.as_str(), a.balance), ("Pad 1", Some(1.0)));
        assert_eq!(pad_args("Pad 1 BALANCE=1.2").unwrap().balance, Some(1.2));
        assert!(pad_args("Pad 1 BALANCE=0").unwrap_err().contains("BALANCE=0: needs a factor above 0"));
        assert_eq!(pad_args("LIST").unwrap().rest, "LIST");
        assert_eq!(pad_args("DEL=Pad_1").unwrap().opts, [("DEL".to_string(), "Pad_1".to_string())]);
        assert!(pad_args("X=1").unwrap_err().contains("Unknown option 'X'"));
        assert_eq!(pad_args("NAME=A #2F").unwrap().hex.as_deref(), Some("2F"));
        let mut g = grading("Pad 1", 0.5);
        g.elev = Some(3.0);
        pad_apply(&mut g, &opts_of("RAISE=-1 ELEV=- SURF=Old_Ground"), &["Old Ground".to_string()]).unwrap();
        assert_eq!((g.raise, g.elev, g.surface.as_str()), (-0.5, None, "Old Ground"));
    }

    fn opts_of(s: &str) -> Vec<(String, String)> {
        split_args(s).0
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn pad_dialog_refusals_and_cancel() {
        for (f, want) in [
            (("cut", ""), "Cut slope: needs a number above 0"),
            (("fill", "0"), "Fill slope '0': needs a number above 0"),
            (("step", "-1"), "Slope lines every '-1': needs a number above 0"),
            (("maxdist", "inf"), "Look for ground within 'inf': needs a number above 0"),
            (("cut", "NaN"), "Cut slope 'NaN': needs a number above 0"),
            (("cut", "abc"), "Cut slope 'abc': needs a number above 0"),
            (("elev", "x"), "Pad elevation 'x': needs an elevation"),
            (("elev", "1 2"), "Pad elevation '1 2': one number"),
            (("fill", "1 2"), "Fill slope '1 2': one number"),
            (("name", "Pad 1"), "'Pad 1' is taken"),
            (("name", "PAD 2"), "'PAD 2' is taken"),
            (("name", "old ground"), "'old ground' is taken"),
            (("name", "Lot_2"), "can't carry"),
            (("name", "A=B"), "can't carry"),
            (("name", "Pad #4"), "can't carry"),
            (("name", "A  B"), "can't carry"),
            (("name", "A\tB"), "can't carry"),
        ] {
            let mut d = pad_dialog();
            assert!(matches!(pad_submit(&mut d, &[f], 1), CommandStep::NeedPoint), "{f:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{f:?}: {:?}", d.error);
            let kept = match f.0 {
                "name" => &d.name,
                "elev" => &d.elev,
                "cut" => &d.cut,
                "fill" => &d.fill,
                "step" => &d.step,
                _ => &d.max_dist,
            };
            assert_eq!((kept.as_str(), d.choice), (f.1.trim(), 1), "kept");
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
            assert!(d.prompt().contains("Fix the values"));
        }
        // A stored name with a real `_` rides the line as itself: the
        // typed form's find_named prefers the literal name.
        let mut d = PadDialog::new(vec!["my_ground".into()], vec![]);
        let line = pad_line(&mut d, &[], 0);
        assert!(line.contains("SURF=my_ground"), "{line}");
        let a = pad_args(line.strip_prefix("RD_PAD ").unwrap()).unwrap();
        let mut g = new_grading(String::new(), Vec::new(), String::new());
        pad_apply(&mut g, &a.opts, &["my_ground".to_string()]).unwrap();
        assert_eq!(g.surface, "my_ground");
        // Enter at the footprint cancels, as the typed pick does.
        let mut d = pad_dialog();
        assert!(matches!(pad_submit(&mut d, &[], 0), CommandStep::NeedPoint));
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        let mut d = pad_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// Bad typed arguments to the grading commands: refused with a
    /// message, never a panic.
    #[test]
    fn bad_grading_arguments_are_refused() {
        for a in ["X=1", "DZ=nan", "DZ=inf", "DZ=0", "DZ="] {
            assert!(pad_raise_args(a).is_err(), "pad_raise_args({a:?})");
        }
        assert!(pad_raise_args("My Pad DZ=-2.5").is_ok());
        for a in ["X=1", "FACTOR=0", "FACTOR=-1", "FACTOR=nan", "FACTOR=inf"] {
            assert!(pad_balance_args(a).is_err(), "pad_balance_args({a:?})");
        }
        for a in ["X=1", "CUT=-1", "CUT=nan", "FILL=inf"] {
            assert!(pad_volume_args(a).is_err(), "pad_volume_args({a:?})");
        }
        for a in ["X=1", "BALANCE=0", "BALANCE=nan", "BALANCE=inf"] {
            assert!(pad_args(a).is_err(), "pad_args({a:?})");
        }
        for a in ["", " ", "=", "==", "#", "#zz", "\u{feff}", "é=1", "A=B=C", "--", "\u{0}"] {
            let _ = pad_args(a);
            let _ = pad_raise_args(a);
            let _ = pad_balance_args(a);
            let _ = pad_volume_args(a);
        }
    }
}
