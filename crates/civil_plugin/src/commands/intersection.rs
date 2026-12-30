// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_INTERSECTION` and `RD_CULDESAC` (Civil 3D's Create Intersection and
//! its cul-de-sac). The design and the project records are the engine's
//! (`civil_engine::intersection`); here the typed forms, the dialogs and
//! the drawing.

use super::*;
use civil_engine::intersection::{Built, CulDeSacRequest, IntersectionRequest};
use civil_engine::update::Summary;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

const INTERSECTION_USAGE: &str =
    "RD_INTERSECTION PRIMARY=<alignment> SECONDARY=<alignment> R=<m> [PPROFILE=] [SPROFILE=] [OFFSET=<m>] [ASSEMBLY=] [AT=<primary station>] [NAME=] | REBUILD [name] | DELETE <name> | LIST";
const CULDESAC_USAGE: &str =
    "RD_CULDESAC ALIGN=<alignment> R=<m> [RR=<m>] [PROFILE=] [OFFSET=<m>] [XFALL=<%>] [ASSEMBLY=] [NAME=] | REBUILD [name] | DELETE <name> | LIST";

/// The first word of the rest, upper-cased, and what follows it.
fn verb(rest: &str) -> (String, String) {
    let mut it = rest.splitn(2, char::is_whitespace);
    let v = it.next().unwrap_or_default().to_ascii_uppercase();
    (v, it.next().unwrap_or_default().trim().to_owned())
}

fn get(opts: &[(String, String)], k: &str) -> Option<String> {
    opts.iter().find(|(o, _)| o == k).map(|(_, v)| v.clone())
}

fn check_opts(opts: &[(String, String)], allowed: &[&str]) -> Result<(), String> {
    for (k, _) in opts {
        if !allowed.contains(&k.as_str()) {
            return Err(format!("Unknown option '{k}' ({})", allowed.join(", ")));
        }
    }
    Ok(())
}

fn number(opts: &[(String, String)], k: &str, positive: bool) -> Result<Option<f64>, String> {
    let Some(v) = get(opts, k) else { return Ok(None) };
    let x = v.parse::<f64>().ok().filter(|x| x.is_finite() && (!positive || *x > 0.0));
    x.map(Some).ok_or_else(|| format!("{k}={v}: needs a number{}", if positive { " above 0" } else { "" }))
}

/// An alignment named by an option (`_` for spaces), as stored.
fn alignment_opt(p: &Project, opts: &[(String, String)], k: &str, usage: &str) -> Result<String, String> {
    let v = get(opts, k).ok_or_else(|| format!("Give {k}=: {usage}"))?;
    Ok(p.alignment(&v)?.name.unwrap_or(v))
}

/// A project assembly copy named by `ASSEMBLY=` (`_` for spaces).
fn assembly_opt(p: &Project, opts: &[(String, String)]) -> Result<Option<String>, String> {
    let Some(v) = get(opts, "ASSEMBLY") else { return Ok(None) };
    let copies = p.core().assembly_copies();
    let i = find_named(&copies, &v).ok_or_else(|| format!("The project has no assembly '{}' ({})", v.replace('_', " "), copies.join(", ")))?;
    Ok(Some(copies[i].clone()))
}

/// Redraw what a build wrote, erase what a delete removed, and rebuild the
/// corridors it touched, in one undo group.
fn apply_built(host: &mut dyn HostApi, p: &Project, label: &str, built: &Built, deleted: bool) {
    host.push_undo(&undo_cmd(label));
    for n in &built.alignments {
        // A delete's pieces are gone; a secondary it took a T's extension
        // off is still there, and redrawn.
        if deleted && p.alignment_stored(n).is_err() {
            super::alignment_edit::erase_alignment(host, n);
            continue;
        }
        match p.alignment_stored(n) {
            Ok(d) => {
                if let Err(e) = draw_alignment(host, &d) {
                    host.push_output(&format!("  {n}: {e}"));
                }
            }
            Err(e) => host.push_output(&format!("  {n}: {e}")),
        }
    }
    let all = p.corridors();
    let mut list = Vec::new();
    for n in &built.corridors {
        match all.iter().find(|c| c.name.eq_ignore_ascii_case(n)) {
            Some(c) => list.push(c.clone()),
            None => {
                let layers = crate::corrstyle::project_layers(p);
                let layers: Vec<&str> = layers.iter().map(String::as_str).collect();
                draw::erase_tagged(host, &layers, &Tag::corridor(n));
            }
        }
    }
    let mut sum = Summary::default();
    super::rebuild::rebuild_corridors_into(host, p, &list, &mut sum);
    for n in &built.notes {
        host.push_output(&format!("  {n}"));
    }
    super::rebuild::push_summary(host, &sum);
    host.bump_geometry();
    host.set_dirty();
}

/// `RD_REBUILD`'s first step: rebuild every out-of-date intersection and
/// cul-de-sac (an assembly change, a changed corridor assembly), so the
/// corridor rebuild that follows builds on what they wrote. Their pieces
/// redraw where they are drawn, in the caller's undo step; the corridors
/// they touched are left marked out of date for the caller to rebuild.
pub(super) fn rebuild_stale_into(host: &mut dyn HostApi, p: &Project, sum: &mut Summary) {
    report_stale(host, p, p.core().rebuild_stale_intersections(&|_| true), sum);
}

/// `RD_DATAREF SYNC`'s first step: the out-of-date intersections and
/// cul-de-sacs on alignment `on` takes (the synced references') rebuild
/// when one of their corridors rebuilds after a save; the others wait and
/// are listed as needing a rebuild. Pieces redraw as in
/// [`rebuild_stale_into`]. Returns the corridors the rebuilt ones wrote
/// (marked out of date), for the caller's corridor rebuild.
pub(super) fn rebuild_stale_on_into(host: &mut dyn HostApi, p: &Project, on: &dyn Fn(&str) -> bool, sum: &mut Summary) -> Vec<String> {
    use civil_engine::update::Kind;
    let run = p.core().rebuild_stale_on(&|c| civil_engine::update::corridor_rebuilds(&p.dir, c), on);
    let corridors: Vec<String> = run.rebuilt.iter().chain(&run.culdesacs_rebuilt).flat_map(|b| b.corridors.clone()).collect();
    for (kind, list, cmd) in [(Kind::Intersection, &run.waiting, "RD_INTERSECTION"), (Kind::CulDeSac, &run.culdesacs_waiting, "RD_CULDESAC")] {
        for (n, why) in list {
            // The ribbon rebuilds intersections; a cul-de-sac's rebuild is typed.
            let how = match kind {
                Kind::Intersection => format!("{cmd} REBUILD rebuilds it"),
                _ => format!("to rebuild it, type {cmd} REBUILD {}", n.replace(' ', "_")),
            };
            sum.out_of_date(kind, n.clone(), format!("{why}; none of its corridors rebuilds after a save: {how}"));
        }
    }
    report_stale(host, p, run, sum);
    corridors
}

/// Redraw what a stale run rebuilt (where drawn), print its notes and add
/// it to `sum`, with its failures.
fn report_stale(host: &mut dyn HostApi, p: &Project, run: civil_engine::intersection::StaleRun, sum: &mut Summary) {
    use civil_engine::update::Kind;
    let drawn = draw::drawn_alignments(host);
    for (kind, list) in [(Kind::Intersection, &run.rebuilt), (Kind::CulDeSac, &run.culdesacs_rebuilt)] {
        for b in list {
            for n in &b.alignments {
                let drawn = drawn.iter().any(|d| d.eq_ignore_ascii_case(n));
                if let (true, Ok(d)) = (drawn, p.alignment_stored(n)) {
                    if let Err(e) = draw_alignment(host, &d) {
                        host.push_output(&format!("  {n}: {e}"));
                    }
                }
            }
            for note in &b.notes {
                host.push_output(&format!("  {note}"));
            }
            sum.updated(kind, b.name.clone());
        }
    }
    for (kind, list) in [(Kind::Intersection, &run.failed), (Kind::CulDeSac, &run.culdesacs_failed)] {
        for (n, why) in list {
            sum.failed(kind, n.clone(), why.clone());
        }
    }
}

fn drawn_alignment(host: &dyn HostApi, name: &str) -> bool {
    draw::drawn_alignments(host).iter().any(|d| d.eq_ignore_ascii_case(name))
}

/// After alignment `name` was saved (and the engine rebuilt what follows
/// it): redraw the curb returns and bulbs of the intersections and
/// cul-de-sacs on it. Their corridors are left out of date.
pub(super) fn redraw_following(host: &mut dyn HostApi, p: &Project, name: &str) {
    let core = p.core();
    let is = |n: &str| n.eq_ignore_ascii_case(name);
    let mut names: Vec<(String, String)> = Vec::new();
    for x in core.intersections().into_iter().filter(|x| is(&x.primary) || is(&x.secondary)) {
        // A T's extension of the secondary follows a moved primary.
        if x.extension.is_some() && is(&x.primary) && drawn_alignment(host, &x.secondary) {
            names.push((x.name.clone(), x.secondary.clone()));
        }
        names.extend(x.returns.into_iter().map(|r| (x.name.clone(), r.alignment)));
    }
    for x in core.culdesacs().into_iter().filter(|x| is(&x.alignment)) {
        names.push((x.name.clone(), x.loop_alignment));
    }
    for (owner, n) in names {
        if let Ok(d) = p.alignment_stored(&n) {
            if draw_alignment(host, &d).is_ok() {
                host.push_output(&format!("  {n}: follows '{name}' ({owner}), rebuilt; its corridor is out of date."));
            }
        }
    }
}

/// `RD_INTERSECTION`: see `docs/HELP.md`.
pub fn intersection(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            let names: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
            if names.len() < 2 {
                return Err(format!("An intersection needs two alignments; the project has fewer. Make them first ({}).", ribbon_path("RD_ALIGNLAYOUT")));
            }
            // The dialog opens with the name the command would give (user, 2026-11-25).
            let taken: Vec<String> = p.core().intersections().into_iter().map(|x| x.name).collect();
            let mut d = IntersectionDialog::new(names, p.core().assembly_copies());
            d.name = numbered_name("Intersection", &taken);
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let (opts, _, rest) = split_args(args);
        let core = p.core();
        let (v, name) = verb(&rest);
        match v.as_str() {
            "LIST" => {
                let all = core.intersections();
                if all.is_empty() {
                    host.push_info("Civil-OCS: no intersections in the project.");
                }
                for x in all {
                    let stale = core.intersection_out_of_date(&x).map_or_else(String::new, |w| format!("; OUT OF DATE ({w})"));
                    host.push_output(&format!(
                        "  {}: {} (primary, {}) × {} ({}{}){}, R {}, {} curb returns{stale}",
                        x.name,
                        x.primary,
                        x.primary_profile,
                        x.secondary,
                        x.secondary_profile,
                        x.tie_profile.as_ref().map_or_else(String::new, |t| format!(", tied: {t}")),
                        if x.tee.is_some() { ", a T" } else { "" },
                        x.radius,
                        x.returns.len()
                    ));
                }
                return Ok(());
            }
            "REBUILD" => {
                let all = core.intersections();
                let pick: Vec<String> = if name.is_empty() || name == "*" {
                    all.iter().map(|x| x.name.clone()).collect()
                } else {
                    vec![name.replace('_', " ")]
                };
                if pick.is_empty() {
                    return Err("No intersections to rebuild.".into());
                }
                for n in pick {
                    let b = core.rebuild_intersection(&n).map_err(|e| format!("{n}: {e}. Its pieces keep their old shape."))?;
                    apply_built(host, &p, "RD_INTERSECTION", &b, false);
                    host.push_info(&format!("Civil-OCS: intersection '{}' rebuilt.", b.name));
                }
                return Ok(());
            }
            "DELETE" => {
                if name.is_empty() {
                    return Err(format!("Give the intersection's name: {INTERSECTION_USAGE}"));
                }
                let b = core.delete_intersection(&name.replace('_', " ")).map_err(|e| e.to_string())?;
                apply_built(host, &p, "RD_INTERSECTION", &b, true);
                host.push_info(&format!("Civil-OCS: intersection '{}' deleted; its curb returns went with it, the secondary corridor has its regions back.", b.name));
                return Ok(());
            }
            "" => {}
            _ => return Err(format!("'{rest}': {INTERSECTION_USAGE}")),
        }
        check_opts(&opts, &["PRIMARY", "SECONDARY", "R", "PPROFILE", "SPROFILE", "OFFSET", "ASSEMBLY", "AT", "NAME"])?;
        let primary = alignment_opt(&p, &opts, "PRIMARY", INTERSECTION_USAGE)?;
        let secondary = alignment_opt(&p, &opts, "SECONDARY", INTERSECTION_USAGE)?;
        let radius = number(&opts, "R", true)?.ok_or_else(|| format!("Give R=: {INTERSECTION_USAGE}"))?;
        let offset = number(&opts, "OFFSET", false)?;
        if offset.is_some_and(|o| o < 0.0) {
            return Err("OFFSET= must be 0 or more (it is each side's edge of travelled way).".into());
        }
        let req = IntersectionRequest {
            name: get(&opts, "NAME").map(|n| spaced_name(&n)).transpose()?,
            primary,
            secondary,
            primary_profile: get(&opts, "PPROFILE").map(|n| n.replace('_', " ")),
            secondary_profile: get(&opts, "SPROFILE").map(|n| n.replace('_', " ")),
            radius,
            offset,
            assembly: assembly_opt(&p, &opts)?,
            near: get(&opts, "AT").map(|s| parse_station(&s)).transpose()?,
        };
        let b = core.create_intersection(&req).map_err(|e| format!("{e}. Nothing saved."))?;
        apply_built(host, &p, "RD_INTERSECTION", &b, false);
        let x = core.intersections().into_iter().find(|x| x.name == b.name);
        let returns = x.as_ref().map_or(0, |x| x.returns.len());
        host.push_info(&format!(
            "Civil-OCS: intersection '{}': {} × {}{}, {returns} curb returns of R {radius}{}.",
            b.name,
            req.primary,
            req.secondary,
            if x.as_ref().is_some_and(|x| x.tee.is_some()) { format!(" (a T: '{}' ends on '{}')", req.secondary, req.primary) } else { String::new() },
            x.and_then(|x| x.return_assembly).map_or_else(|| " (no corridors: no curb-return assembly)".to_owned(), |a| format!(", corridors with '{a}'"))
        ));
        Ok(())
    });
}

/// `RD_CULDESAC`: see `docs/HELP.md`.
pub fn culdesac(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            let names: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
            if names.is_empty() {
                return Err("A cul-de-sac goes at the end of an alignment; the project has none.".into());
            }
            // The dialog opens with the name the command would give (user, 2026-11-25).
            let taken: Vec<String> = p.core().culdesacs().into_iter().map(|x| x.name).collect();
            let mut d = CulDeSacDialog::new(names, p.core().assembly_copies());
            d.name = numbered_name("Cul-de-sac", &taken);
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let (opts, _, rest) = split_args(args);
        let core = p.core();
        let (v, name) = verb(&rest);
        match v.as_str() {
            "LIST" => {
                let all = core.culdesacs();
                if all.is_empty() {
                    host.push_info("Civil-OCS: no cul-de-sacs in the project.");
                }
                for x in all {
                    let stale = core.culdesac_out_of_date(&x).map_or_else(String::new, |w| format!("; OUT OF DATE ({w})"));
                    host.push_output(&format!("  {}: end of {} ({}), R {}, returns R {}, bulb '{}'{stale}", x.name, x.alignment, x.profile, x.radius, x.return_radius, x.loop_alignment));
                }
                return Ok(());
            }
            "REBUILD" => {
                let all = core.culdesacs();
                let pick: Vec<String> = if name.is_empty() || name == "*" { all.iter().map(|x| x.name.clone()).collect() } else { vec![name.replace('_', " ")] };
                if pick.is_empty() {
                    return Err("No cul-de-sacs to rebuild.".into());
                }
                for n in pick {
                    let b = core.rebuild_culdesac(&n).map_err(|e| format!("{n}: {e}. Its pieces keep their old shape."))?;
                    apply_built(host, &p, "RD_CULDESAC", &b, false);
                    host.push_info(&format!("Civil-OCS: cul-de-sac '{}' rebuilt.", b.name));
                }
                return Ok(());
            }
            "DELETE" => {
                if name.is_empty() {
                    return Err(format!("Give the cul-de-sac's name: {CULDESAC_USAGE}"));
                }
                let b = core.delete_culdesac(&name.replace('_', " ")).map_err(|e| e.to_string())?;
                apply_built(host, &p, "RD_CULDESAC", &b, true);
                host.push_info(&format!("Civil-OCS: cul-de-sac '{}' deleted; the road's corridor has its regions back.", b.name));
                return Ok(());
            }
            "" => {}
            _ => return Err(format!("'{rest}': {CULDESAC_USAGE}")),
        }
        check_opts(&opts, &["ALIGN", "R", "RR", "PROFILE", "OFFSET", "XFALL", "ASSEMBLY", "NAME"])?;
        let alignment = alignment_opt(&p, &opts, "ALIGN", CULDESAC_USAGE)?;
        let radius = number(&opts, "R", true)?.ok_or_else(|| format!("Give R=: {CULDESAC_USAGE}"))?;
        let offset = number(&opts, "OFFSET", false)?;
        if offset.is_some_and(|o| o < 0.0) {
            return Err("OFFSET= must be 0 or more.".into());
        }
        let req = CulDeSacRequest {
            name: get(&opts, "NAME").map(|n| spaced_name(&n)).transpose()?,
            alignment,
            profile: get(&opts, "PROFILE").map(|n| n.replace('_', " ")),
            radius,
            return_radius: number(&opts, "RR", true)?.unwrap_or(8.0),
            offset,
            xfall: number(&opts, "XFALL", false)?,
            assembly: assembly_opt(&p, &opts)?,
        };
        let b = core.create_culdesac(&req).map_err(|e| format!("{e}. Nothing saved."))?;
        apply_built(host, &p, "RD_CULDESAC", &b, false);
        host.push_info(&format!("Civil-OCS: cul-de-sac '{}' at the end of '{}': bulb R {radius}, returns R {}.", b.name, req.alignment, req.return_radius));
        Ok(())
    });
}

// ── Dialogs ─────────────────────────────────────────────────────────────

fn text_value(values: &std::collections::HashMap<String, DialogValue>, id: &str) -> String {
    match values.get(id) {
        Some(DialogValue::Text(t)) => t.trim().to_owned(),
        Some(DialogValue::Number(v)) => v.to_string(),
        _ => String::new(),
    }
}

fn choice_value(values: &std::collections::HashMap<String, DialogValue>, id: &str, n: usize) -> Option<usize> {
    match values.get(id) {
        Some(DialogValue::Choice { index, .. }) => Some(*index).filter(|i| *i < n),
        _ => None,
    }
}

/// A number field: blank is `None` when `optional`; refused otherwise.
fn field(label: &str, v: &str, optional: bool, positive: bool) -> Result<Option<String>, String> {
    if v.is_empty() {
        return if optional { Ok(None) } else { Err(format!("give the {label}")) };
    }
    let ok = v.parse::<f64>().ok().filter(|x| x.is_finite() && if positive { *x > 0.0 } else { *x >= 0.0 });
    ok.map(|_| Some(v.to_owned())).ok_or_else(|| format!("{label} '{v}' is not a number {}", if positive { "above 0" } else { "of at least 0" }))
}

/// A name the typed line carries as one `_`-for-space token, or why not.
fn token(names: &[String], i: usize, what: &str) -> Result<String, String> {
    let t = names[i].replace(' ', "_");
    match find_named(names, &t) {
        Some(j) if j == i => Ok(t),
        _ => Err(format!("'{}': the typed line can't carry this {what}'s name; rename it first", names[i])),
    }
}

const ROADSIDE: &str = "(the road's own, lanes cut off)";

/// Shared dialog plumbing: Cancel ends, an error reopens with the values,
/// an OK dispatches the typed line once.
trait TypedDialog {
    fn command(&self) -> &'static str;
    fn dialog(&self) -> DialogDef;
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String>;
}

macro_rules! typed_interactive {
    ($t:ty) => {
        impl InteractiveCommand for $t {
            fn prompt(&self) -> String {
                match &self.error {
                    Some(e) => format!("{}  {e}. Fix the values:", self.command()),
                    None => format!("{}:", self.command()),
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
            fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
                let DialogResponse::Submitted(values) = response else {
                    self.closed = true;
                    return CommandStep::Done;
                };
                match self.take(&values) {
                    Ok(line) => {
                        (self.error, self.closed) = (None, true);
                        CommandStep::Dispatch(line)
                    }
                    Err(e) => {
                        self.error = Some(e);
                        CommandStep::NeedPoint
                    }
                }
            }
        }
    };
}

/// The bare `RD_INTERSECTION` dialog: primary, secondary, R, the edge
/// offset (blank: from the corridors' assemblies), the curb returns'
/// assembly and the name. OK dispatches the typed form; no pick.
pub(super) struct IntersectionDialog {
    names: Vec<String>,
    assemblies: Vec<String>,
    primary: usize,
    secondary: usize,
    assembly: usize,
    r: String,
    offset: String,
    name: String,
    error: Option<String>,
    closed: bool,
}

impl IntersectionDialog {
    pub(super) fn new(names: Vec<String>, assemblies: Vec<String>) -> Self {
        let secondary = usize::from(names.len() > 1);
        Self { names, assemblies, primary: 0, secondary, assembly: 0, r: "10".into(), offset: String::new(), name: String::new(), error: None, closed: false }
    }
}

impl TypedDialog for IntersectionDialog {
    fn command(&self) -> &'static str {
        "RD_INTERSECTION"
    }
    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Create Intersection").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not created: {e}"), align_h: None });
        }
        let text = |id: &str, label: &str, v: &str| DialogControl::Text { id: id.into(), label: label.into(), default: v.into() };
        let mut asm = vec![ROADSIDE.to_owned()];
        asm.extend(self.assemblies.iter().cloned());
        d.with_control(DialogControl::InfoText {
            text: "The primary road runs through; the secondary stops at its edges. A curb return of radius R goes in each corner that fits, \
                   with a profile from the two roads' edges and a corridor. Where the secondary ends on the primary (a T), the returns go \
                   on its side only. Each road needs a design profile; blank offset takes the edges from the roads' corridors."
                .into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "primary".into(), label: "Primary road:".into(), options: self.names.clone(), default_index: self.primary })
        .with_control(DialogControl::Choice { id: "secondary".into(), label: "Secondary road:".into(), options: self.names.clone(), default_index: self.secondary })
        .with_control(text("r", "Curb return radius R (m):", &self.r))
        .with_control(text("offset", "Edge offset (m, blank = from corridors):", &self.offset))
        .with_control(DialogControl::Choice { id: "assembly".into(), label: "Curb return assembly:".into(), options: asm, default_index: self.assembly })
        .with_control(text("name", "Name (blank = Intersection N):", &self.name))
        .submit_label("Create")
    }
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let n = self.names.len();
        self.primary = choice_value(values, "primary", n).unwrap_or(self.primary);
        self.secondary = choice_value(values, "secondary", n).unwrap_or(self.secondary);
        self.assembly = choice_value(values, "assembly", self.assemblies.len() + 1).unwrap_or(self.assembly);
        (self.r, self.offset, self.name) = (text_value(values, "r"), text_value(values, "offset"), text_value(values, "name"));
        if self.primary == self.secondary {
            return Err("the primary and secondary roads must be two different alignments".into());
        }
        let mut line = vec![format!("RD_INTERSECTION PRIMARY={} SECONDARY={}", token(&self.names, self.primary, "alignment")?, token(&self.names, self.secondary, "alignment")?)];
        line.push(format!("R={}", field("radius R", &self.r, false, true)?.unwrap_or_default()));
        if let Some(o) = field("edge offset", &self.offset, true, false)? {
            line.push(format!("OFFSET={o}"));
        }
        if self.assembly > 0 {
            line.push(format!("ASSEMBLY={}", token(&self.assemblies, self.assembly - 1, "assembly")?));
        }
        let name = self.name.split_whitespace().collect::<Vec<_>>().join(" ").replace('_', " ");
        if !name.is_empty() {
            line.push(format!("NAME={}", name.replace(' ', "_")));
        }
        Ok(line.join(" "))
    }
}
typed_interactive!(IntersectionDialog);

/// The bare `RD_CULDESAC` dialog: the road, R, the returns' radius, the
/// edge offset, the bulb's cross-fall, the assembly and the name.
pub(super) struct CulDeSacDialog {
    names: Vec<String>,
    assemblies: Vec<String>,
    alignment: usize,
    assembly: usize,
    r: String,
    rr: String,
    offset: String,
    xfall: String,
    name: String,
    error: Option<String>,
    closed: bool,
}

impl CulDeSacDialog {
    pub(super) fn new(names: Vec<String>, assemblies: Vec<String>) -> Self {
        let e = String::new;
        Self { names, assemblies, alignment: 0, assembly: 0, r: "12".into(), rr: "8".into(), offset: e(), xfall: e(), name: e(), error: None, closed: false }
    }
}

impl TypedDialog for CulDeSacDialog {
    fn command(&self) -> &'static str {
        "RD_CULDESAC"
    }
    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Create Cul-de-sac").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not created: {e}"), align_h: None });
        }
        let text = |id: &str, label: &str, v: &str| DialogControl::Text { id: id.into(), label: label.into(), default: v.into() };
        let mut asm = vec![ROADSIDE.to_owned()];
        asm.extend(self.assemblies.iter().cloned());
        d.with_control(DialogControl::InfoText {
            text: "A circular bulb of radius R centred on the road's end, joined to its edges by returns. Its profile meets the road's \
                   edges and holds the bulb at the end's elevation plus the cross-fall (blank: the road's own edge fall)."
                .into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "alignment".into(), label: "Road:".into(), options: self.names.clone(), default_index: self.alignment })
        .with_control(text("r", "Bulb radius R (m):", &self.r))
        .with_control(text("rr", "Return radius (m):", &self.rr))
        .with_control(text("offset", "Edge offset (m, blank = from corridor):", &self.offset))
        .with_control(text("xfall", "Bulb cross-fall (%, blank = road's):", &self.xfall))
        .with_control(DialogControl::Choice { id: "assembly".into(), label: "Bulb assembly:".into(), options: asm, default_index: self.assembly })
        .with_control(text("name", "Name (blank = Cul-de-sac N):", &self.name))
        .submit_label("Create")
    }
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.alignment = choice_value(values, "alignment", self.names.len()).unwrap_or(self.alignment);
        self.assembly = choice_value(values, "assembly", self.assemblies.len() + 1).unwrap_or(self.assembly);
        (self.r, self.rr, self.offset, self.xfall, self.name) =
            (text_value(values, "r"), text_value(values, "rr"), text_value(values, "offset"), text_value(values, "xfall"), text_value(values, "name"));
        let mut line = vec![format!("RD_CULDESAC ALIGN={}", token(&self.names, self.alignment, "alignment")?)];
        line.push(format!("R={}", field("bulb radius R", &self.r, false, true)?.unwrap_or_default()));
        line.push(format!("RR={}", field("return radius", &self.rr, false, true)?.unwrap_or_default()));
        if let Some(o) = field("edge offset", &self.offset, true, false)? {
            line.push(format!("OFFSET={o}"));
        }
        if !self.xfall.is_empty() {
            self.xfall.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("cross-fall '{}' is not a number", self.xfall))?;
            line.push(format!("XFALL={}", self.xfall));
        }
        if self.assembly > 0 {
            line.push(format!("ASSEMBLY={}", token(&self.assemblies, self.assembly - 1, "assembly")?));
        }
        let name = self.name.split_whitespace().collect::<Vec<_>>().join(" ").replace('_', " ");
        if !name.is_empty() {
            line.push(format!("NAME={}", name.replace(' ', "_")));
        }
        Ok(line.join(" "))
    }
}
typed_interactive!(CulDeSacDialog);

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn values(pairs: &[(&str, DialogValue)]) -> HashMap<String, DialogValue> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    fn t(s: &str) -> DialogValue {
        DialogValue::Text(s.into())
    }

    #[test]
    fn intersection_dialog_dispatches_the_typed_form_and_reopens_on_errors() {
        let mut d = IntersectionDialog::new(vec!["Main Road".into(), "Side".into()], vec!["Basic Road".into()]);
        assert!(d.modal_dialog().is_some());
        // Defaults: Main × Side, R 10, edges from corridors.
        let v = values(&[("r", t("10")), ("offset", t("")), ("name", t(""))]);
        assert_eq!(d.take(&v).unwrap(), "RD_INTERSECTION PRIMARY=Main_Road SECONDARY=Side R=10");
        // The same road twice, or a bad radius: refused, values kept.
        let mut d = IntersectionDialog::new(vec!["A".into(), "B".into()], vec![]);
        let same = values(&[("secondary", DialogValue::Choice { index: 0, text: "A".into() }), ("r", t("x"))]);
        let step = d.on_dialog_response(DialogResponse::Submitted(same));
        assert!(matches!(step, CommandStep::NeedPoint) && d.error.as_deref().unwrap().contains("different"));
        assert!(d.modal_dialog().is_some(), "reopens");
        let bad = values(&[("secondary", DialogValue::Choice { index: 1, text: "B".into() }), ("r", t("-2"))]);
        d.on_dialog_response(DialogResponse::Submitted(bad));
        assert!(d.error.as_deref().unwrap().contains("above 0") && d.r == "-2");
        let ok = values(&[("r", t("9")), ("offset", t("4")), ("name", t("Main and B"))]);
        match d.on_dialog_response(DialogResponse::Submitted(ok)) {
            CommandStep::Dispatch(l) => assert_eq!(l, "RD_INTERSECTION PRIMARY=A SECONDARY=B R=9 OFFSET=4 NAME=Main_and_B"),
            _ => panic!("dispatch"),
        }
        assert!(d.modal_dialog().is_none() && matches!(d.on_enter(), CommandStep::Done));
        // Cancel ends.
        let mut d = IntersectionDialog::new(vec!["A".into(), "B".into()], vec![]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
    }

    /// Typed forms end to end on a temp project: Main Road (north, 400 m)
    /// and Cross (east across it at n = 200), design profiles on both.
    #[test]
    fn typed_intersection_and_culdesac_build_draw_and_delete() {
        use super::super::profiles_hunt::{hunt_project, save_design, with_config, TestHost};
        use civil_engine::profile::{ProfileData, Pvi};
        let p = hunt_project("intersection-typed", 400.0, false, 10.0);
        save_design(&p, "Design", vec![Pvi::new(0.0, 10.0), Pvi::new(400.0, 14.0)]);
        let pis = [Pi::new(Point::new(200.0, -100.0), None), Pi::new(Point::new(200.0, 100.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Cross".into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        p.save_profile(&ProfileData { name: "FG".into(), alignment: "Cross".into(), pvis: vec![Pvi::new(0.0, 12.0), Pvi::new(200.0, 12.0)], ..Default::default() }).unwrap();
        let run = |line: &str| {
            let mut host = TestHost::new();
            with_config(&p, || super::super::dialogs_hunt::dispatch(&mut host, line));
            host
        };
        let host = run("RD_INTERSECTION PRIMARY=Main_Road SECONDARY=Cross R=10 OFFSET=3.5");
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let x = p.core().intersections();
        assert_eq!(x.len(), 1);
        assert_eq!(x[0].returns.len(), 4);
        assert!(host.undo.iter().any(|u| u == "Create Intersection"));
        assert!(host.doc.entities().count() > 10, "the curb returns and offsets are drawn");
        assert!(host.infos.iter().any(|m| m.contains("4 curb returns")), "{:?}", host.infos);
        // Unknown option, no R, a road that is not there.
        assert!(!run("RD_INTERSECTION PRIMARY=Main_Road SECONDARY=Cross").errors.is_empty());
        assert!(!run("RD_INTERSECTION PRIMARY=Main_Road SECONDARY=Nope R=5").errors.is_empty());
        assert!(!run("RD_INTERSECTION PRIMARY=Main_Road SECONDARY=Cross R=5 FOO=1").errors.is_empty());
        let host = run("RD_INTERSECTION LIST");
        assert!(host.infos.iter().any(|m| m.contains("Intersection 1: Main Road (primary, Design) × Cross")), "{:?}", host.infos);
        // Out of date (as an assembly change makes it): RD_REBUILD LIST
        // names it and RD_REBUILD rebuilds it, in its one undo step.
        let mut x = p.core().intersections().remove(0);
        x.out_of_date = Some("Rebuild failed: test".into());
        std::fs::write(p.core().intersection_path(&x.name), serde_json::to_string(&x).unwrap()).unwrap();
        let host = run("RD_REBUILD LIST");
        assert!(host.infos.iter().any(|m| m.contains("intersection Intersection 1: OUT OF DATE (Rebuild failed: test)")), "{:?}", host.infos);
        assert!(host.infos.iter().any(|m| m.contains("1 intersection or cul-de-sac out of date")), "{:?}", host.infos);
        let host = run("RD_REBUILD");
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(host.infos.iter().any(|m| m.contains("Updated: intersection Intersection 1")), "{:?}", host.infos);
        assert_eq!(host.undo.iter().filter(|u| *u == "Rebuild Out of Date").count(), 1, "{:?}", host.undo);
        assert_eq!(p.core().intersection_out_of_date(&p.core().intersections()[0]), None);
        let host = run("RD_INTERSECTION DELETE Intersection_1");
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(p.core().intersections().is_empty());
        // A cul-de-sac at the end of Cross.
        let host = run("RD_CULDESAC ALIGN=Cross R=12 RR=8 OFFSET=3.5 XFALL=-2");
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let c = p.core().culdesacs();
        assert_eq!(c.len(), 1);
        assert!((c[0].fall + 0.24).abs() < 1e-9);
        assert!(p.alignment_stored("Cul-de-sac 1 - Bulb").is_ok());
    }

    #[test]
    fn culdesac_dialog_dispatches_the_typed_form() {
        let mut d = CulDeSacDialog::new(vec!["Main Road".into()], vec!["Basic Road - Roadside".into()]);
        let v = values(&[("r", t("12")), ("rr", t("8")), ("xfall", t("-2")), ("assembly", DialogValue::Choice { index: 1, text: "x".into() })]);
        assert_eq!(d.take(&v).unwrap(), "RD_CULDESAC ALIGN=Main_Road R=12 RR=8 XFALL=-2 ASSEMBLY=Basic_Road_-_Roadside");
        let v = values(&[("r", t("")), ("rr", t("8"))]);
        assert!(d.take(&v).unwrap_err().contains("bulb radius"));
    }
}
