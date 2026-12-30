// SPDX-License-Identifier: GPL-3.0-or-later
//! Feature lines and their gradings (Civil 3D's feature lines and grading
//! criteria): `RD_FEATLINE` (create), `RD_FEATEDIT` (Edit Elevations and
//! the geometry edits), `RD_FEATGRADE` (grading criteria), `RD_FEATVOLUME`
//! (volumes and balance), `RD_FEATDELETE` and `RD_FEATLIST`.
//!
//! The data lives in the project (`featurelines/<site>/<name>.json`,
//! `featgradings/<name>.json`, see `civil_engine::featureline` and
//! `civil_engine::featgrade`); the drawing holds a 3D polyline per feature
//! line on `C-FEAT` and each grading's fill, daylight line and projections.
//! A feature line change regrades its gradings and rebuilds the surfaces
//! that use it as a breakline (or marks them out of date when their auto
//! rebuild is off), ending with the one `Updated: …` line.

use super::*;
use civil_engine::featgrade::{self, FeatGrading, GradeSide, Target};
use civil_engine::featureline::{self as fline, FeatureLine, NodeKind};
use civil_engine::surface::{Breakline, Definition, FeatureBreakline, SurfaceData};
use civil_engine::update::{Kind, Summary};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

// ── Shared ──────────────────────────────────────────────────────────────

fn number(k: &str, v: &str) -> Result<f64, String> {
    v.trim().parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{k}={v}: needs a number"))
}

fn positive(k: &str, v: &str) -> Result<f64, String> {
    number(k, v).and_then(|x| if x > 0.0 { Ok(x) } else { Err(format!("{k}={v}: needs a number above 0")) })
}

/// A grade typed in percent (`2`, `-1.5`, `2%`): rise per metre.
fn percent(k: &str, v: &str) -> Result<f64, String> {
    number(k, v.trim().trim_end_matches('%')).map(|g| g / 100.0)
}

/// A 1-based point or vertex number.
fn index(k: &str, v: &str) -> Result<usize, String> {
    v.trim().parse::<usize>().ok().filter(|n| *n >= 1).map(|n| n - 1).ok_or_else(|| format!("{k}={v}: needs a point number from 1"))
}

fn yes_no(k: &str, v: &str) -> Result<bool, String> {
    match v.trim().to_ascii_lowercase().as_str() {
        "yes" | "on" | "1" | "true" => Ok(true),
        "no" | "off" | "0" | "false" => Ok(false),
        _ => Err(format!("{k}={v}: yes or no")),
    }
}

/// `name` as one token of a typed line (`_` for spaces), or why it can't
/// be carried.
fn carried(name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() || n.contains(['=', '#']) || n.contains("  ") || n.contains('_') {
        return Err(format!("the name '{n}' can't be typed on a command line (=, #, _ or doubled spaces)"));
    }
    Ok(n.replace(' ', "_"))
}

/// The first free `<base> <n>` among feature lines, gradings and surfaces.
fn free_name(p: &Project, base: &str) -> String {
    let lines = fline::all(&p.dir);
    let grads = featgrade::all(&p.dir);
    (1..)
        .map(|k| format!("{base} {k}"))
        .find(|n| !lines.iter().any(|f| f.name.eq_ignore_ascii_case(n)) && !grads.iter().any(|g| g.name.eq_ignore_ascii_case(n)) && p.surface_stored(n).is_err() && p.grading_stored(n).is_err())
        .expect("a free name")
}

/// Draw `fl` (replacing its old drawing).
pub(super) fn draw_feature_line(host: &mut dyn HostApi, fl: &FeatureLine) {
    draw::ensure_layers(host);
    if fl.layer_name() != draw::LAYER_FEAT {
        host.add_layer(ocs_plugin_api::host::LayerConfig { name: fl.layer_name().into(), ..Default::default() });
    }
    let tag = Tag::feature_line(&fl.name);
    draw::erase_tagged(host, &[draw::LAYER_FEAT, fl.layer_name()], &tag);
    draw::add_tagged(host, vec![draw::feature_line_entity(fl)], &tag);
}

/// Grade `g` as the project is now: the graded line and its ground.
pub(super) fn feat_grade_of(p: &Project, g: &FeatGrading) -> Result<(featgrade::Graded, Option<SurfaceData>), String> {
    let fl = fline::find(&p.dir, &g.feature_line).map_err(|e| format!("grading '{}': {e}", g.name))?;
    let ground = match &g.surface {
        Some(s) => Some(p.surface_stored(s).map_err(|e| format!("grading '{}': {e}", g.name))?),
        None => None,
    };
    let gr = featgrade::build_on(&fl.points3d(0.05), fl.closed, &g.options(), ground.as_ref().map(|s| &s.tin)).map_err(|e| format!("grading '{}': {e}", g.name))?;
    Ok((gr, ground))
}

/// Grade `g`, save and draw its surface (keeping that surface's style,
/// boundaries and edits) and its lines. Returns (cut, fill, area) against
/// its ground, when it has one.
pub(super) fn draw_feat_grading(host: &mut dyn HostApi, p: &Project, g: &FeatGrading) -> Result<Option<(f64, f64, f64)>, String> {
    let (gr, ground) = feat_grade_of(p, g)?;
    let old = p.surface_stored(&g.name).ok().filter(|s| matches!(&s.definition, Definition::Grading { grading } if grading.eq_ignore_ascii_case(&g.name)));
    let mut sd = SurfaceData {
        name: g.name.clone(),
        desc: old.as_ref().and_then(|o| o.desc.clone()).or_else(|| Some(format!("Grading of feature line '{}'", g.feature_line))),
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
    let tag = Tag::feat_grading(&g.name);
    draw::erase_tagged(host, &draw::FEAT_GRADING_LAYERS, &tag);
    draw::add_tagged(host, draw::feat_grading_entities(&gr, p.label_set().text_height), &tag);
    draw_surface(host, p, &sd);
    for w in gr.warnings.iter().take(10) {
        host.push_output(&format!("  {}: a projection {}", g.name, w.text));
    }
    if gr.warnings.len() > 10 {
        host.push_output(&format!("  {}: … {} didn't reach the ground (circles on C-GRAD-WARN).", g.name, plural(gr.warnings.len() - 10, "more projection")));
    }
    refresh_surface_profiles(host, p, &sd);
    Ok(ground.map(|gd| featgrade::volumes(&gr, &gd.tin)))
}

/// After feature line `name` changed: its gradings are graded again and the
/// surfaces that use it as a breakline follow it (rebuilt, or marked out of
/// date when their auto rebuild is off). One `Updated: …` line.
pub(super) fn after_feature_line(host: &mut dyn HostApi, p: &Project, name: &str) {
    after_feature_line_but(host, p, name, &[], Summary::default());
}

/// [`after_feature_line`] leaving out surfaces `skip` (just rebuilt) and
/// adding to `sum` (what was done before), so one `Updated: …` line covers
/// the whole edit.
fn after_feature_line_but(host: &mut dyn HostApi, p: &Project, name: &str, skip: &[String], mut sum: Summary) {
    for g in featgrade::all(&p.dir).into_iter().filter(|g| g.feature_line.eq_ignore_ascii_case(name)) {
        match draw_feat_grading(host, p, &g) {
            Ok(_) => sum.updated(Kind::Grading, &g.name),
            Err(e) => sum.failed(Kind::Grading, &g.name, e),
        }
    }
    super::rebuild::surfaces_after_feature_line(host, p, name, skip, &mut sum);
    super::rebuild::push_summary(host, &sum);
}

/// The feature line named, picked (`#hex` of its drawing), or the project's
/// only one; `None` after starting a pick that re-runs `command`.
fn line_target(host: &mut dyn HostApi, p: &Project, command: &'static str, args: &str, hex: Option<String>, name: &str) -> Result<Option<FeatureLine>, String> {
    if let Some(h) = hex {
        let h = u64::from_str_radix(&h, 16).map_err(|_| format!("bad handle '{h}'"))?;
        return match Tag::picked(host, Handle::from(h)) {
            Some(t) if t.kind == "FEAT" => fline::find(&p.dir, &t.name).map(Some),
            _ => Err("That is not a feature line drawn by Civil-OCS (pick a line on C-FEAT).".into()),
        };
    }
    if !name.trim().is_empty() {
        return fline::find(&p.dir, name).map(Some);
    }
    let mut all = fline::all(&p.dir);
    match all.len() {
        0 => Err(format!("Project '{}' has no feature lines. Make one with RD_FEATLINE.", p.name)),
        1 => Ok(Some(all.remove(0))),
        _ => {
            host.start_interactive(crate::commands::polished(Box::new(PickObject { command, args: args.to_owned(), prompt: "Select a feature line:" })));
            Ok(None)
        }
    }
}

/// `12 points, 245.300 m, z 101.200 to 104.800`.
fn summary(fl: &FeatureLine) -> String {
    let (lo, hi) = fl.z_range();
    format!("{} points ({} PIs), {:.3} m{}, z {lo:.3} to {hi:.3}", fl.nodes().len(), fl.pis.len(), fl.length(), if fl.closed { ", closed" } else { "" })
}

// ── RD_FEATLINE ─────────────────────────────────────────────────────────

/// Where a new feature line's elevations come from.
#[derive(Debug, Clone, PartialEq)]
enum ElevFrom {
    /// The polyline's own (or the profile's / corridor's).
    Keep,
    /// `off_z`: the elevation of vertices off the surface (`OFFZ=`).
    Surface { surf: String, dz: f64, off_z: Option<f64> },
    Flat(f64),
    Grade { start: f64, grade: f64 },
}

/// What a new feature line is made from.
#[derive(Debug, Clone, PartialEq)]
enum Source {
    Poly,
    Align { align: String, profile: Option<String>, step: f64 },
    Corridor { corridor: String, code: String, run: Option<usize> },
}

#[derive(Debug, Clone, PartialEq)]
struct LineArgs {
    opts: Vec<(String, String)>,
    hex: Option<String>,
    name: Option<String>,
    site: Option<String>,
    layer: Option<String>,
    source: Source,
    elev: ElevFrom,
    /// `DRAW=<name|*>`: redraw from the project.
    draw: Option<String>,
}

const LINE_KEYS: &str = "NAME, SITE, LAYER, SURF, DZ, OFFZ, ELEV, START, GRADE, ALIGN, PROFILE, STEP, CORRIDOR, CODE, RUN, DRAW";

fn line_args(args: &str) -> Result<LineArgs, String> {
    let (opts, hex, rest) = split_args(args);
    if !rest.is_empty() {
        return Err(format!("'{rest}': name the new feature line with NAME= (options: {LINE_KEYS})"));
    }
    let get = |k: &str| opts.iter().rev().find(|(o, _)| o == k).map(|(_, v)| v.clone());
    for (k, _) in &opts {
        if !LINE_KEYS.split(", ").any(|x| x == k) {
            return Err(format!("Unknown option '{k}' ({LINE_KEYS})"));
        }
    }
    let name = get("NAME").map(|n| spaced_name(&n)).transpose()?;
    let site = get("SITE").map(|n| spaced_name(&n)).transpose()?;
    let layer = get("LAYER").filter(|l| !l.trim().is_empty());
    let source = match (get("ALIGN"), get("CORRIDOR")) {
        (Some(_), Some(_)) => return Err("ALIGN= or CORRIDOR=, not both".into()),
        (Some(a), None) => Source::Align { align: a, profile: get("PROFILE"), step: get("STEP").map(|v| positive("STEP", &v)).transpose()?.unwrap_or(10.0) },
        (None, Some(c)) => Source::Corridor {
            corridor: c,
            code: get("CODE").ok_or("CORRIDOR= needs CODE=<point code> (the corridor feature line)")?,
            run: get("RUN").map(|v| v.parse::<usize>().ok().filter(|n| *n >= 1).ok_or_else(|| format!("RUN={v}: a run number from 1"))).transpose()?,
        },
        (None, None) => {
            for k in ["PROFILE", "STEP", "CODE", "RUN"] {
                if get(k).is_some() {
                    return Err(format!("{k}= goes with ALIGN= or CORRIDOR="));
                }
            }
            Source::Poly
        }
    };
    if hex.is_some() && source != Source::Poly {
        return Err("A pick makes a feature line from a polyline; ALIGN= and CORRIDOR= take no pick".into());
    }
    let elev = match (get("SURF"), get("ELEV"), get("START")) {
        (Some(s), None, None) => ElevFrom::Surface { surf: s, dz: get("DZ").map(|v| number("DZ", &v)).transpose()?.unwrap_or(0.0), off_z: get("OFFZ").map(|v| number("OFFZ", &v)).transpose()? },
        (None, Some(z), None) => ElevFrom::Flat(number("ELEV", &z)?),
        (None, None, Some(z)) => ElevFrom::Grade { start: number("START", &z)?, grade: get("GRADE").map(|v| percent("GRADE", &v)).transpose()?.unwrap_or(0.0) },
        (None, None, None) => {
            if get("DZ").is_some() || get("GRADE").is_some() {
                return Err("DZ= goes with SURF=, GRADE= with START=".into());
            }
            ElevFrom::Keep
        }
        _ => return Err("Elevations from one of SURF=, ELEV= or START=".into()),
    };
    if get("OFFZ").is_some() && !matches!(elev, ElevFrom::Surface { .. }) {
        return Err("OFFZ= (the elevation of vertices off the surface) goes with SURF=".into());
    }
    let draw = get("DRAW");
    Ok(LineArgs { opts, hex, name, site, layer, source, elev, draw })
}

/// Vertices, bulges and closed flag of a drawn polyline, 3D polyline or
/// line (`[n, e, z]`, a closed one not repeating its first).
fn polyline_of(e: &EntityType) -> Result<(Vec<[f64; 3]>, Vec<f64>, bool), String> {
    if let EntityType::LwPolyline(l) = e {
        let mut pts: Vec<[f64; 3]> = Vec::new();
        let mut bulges = Vec::new();
        for v in &l.vertices {
            if pts.last().is_some_and(|q| (q[0] - v.location.y).hypot(q[1] - v.location.x) < 1e-9) {
                continue;
            }
            pts.push([v.location.y, v.location.x, l.elevation]);
            bulges.push(v.bulge);
        }
        let closed = l.is_closed && pts.len() > 2;
        if closed {
            let (a, b) = (pts[0], pts[pts.len() - 1]);
            if (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-9 {
                pts.pop();
                bulges.pop();
            }
        } else {
            bulges.pop();
        }
        return Ok((pts, if bulges.iter().all(|b| *b == 0.0) { Vec::new() } else { bulges }, closed));
    }
    let mut v = super::surface_edit::breakline_vertices(e).ok_or("not a polyline, 3D polyline or line")?;
    let closed = v.len() > 3 && {
        let (a, b) = (v[0], v[v.len() - 1]);
        (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-9
    };
    if closed {
        v.pop();
    }
    Ok((v, Vec::new(), closed))
}

fn apply_elev(p: &Project, fl: &mut FeatureLine, elev: &ElevFrom) -> Result<Option<String>, String> {
    Ok(match elev {
        ElevFrom::Keep => None,
        ElevFrom::Flat(z) => {
            fl.set_all(*z).map_err(|e| e.to_string())?;
            Some(format!("flat at {z:.3}"))
        }
        ElevFrom::Grade { start, grade } => {
            fl.grade_from_start(*start, *grade).map_err(|e| e.to_string())?;
            Some(format!("from {start:.3} at {:.2}%", grade * 100.0))
        }
        ElevFrom::Surface { surf, dz, off_z } => {
            let s = p.surface(surf)?;
            let idx = civil_engine::surface::TinIndex::new(&s.tin);
            let nodes = fl.nodes();
            let off_nodes: Vec<(usize, &civil_engine::featureline::Node)> = nodes.iter().enumerate().filter(|(_, n)| idx.elevation_at(n.plan()).is_none()).collect();
            if off_nodes.len() == nodes.len() {
                return Err(format!("The feature line is not on surface '{}' anywhere.", s.name));
            }
            // A 2D polyline (one elevation throughout) has no elevation of
            // its own to keep: its vertices off the surface would stay at
            // that z (0 for most). Refused unless OFFZ= says what they take.
            let flat = nodes.windows(2).all(|w| w[0].z == w[1].z);
            if !off_nodes.is_empty() && flat && off_z.is_none() {
                let list: Vec<String> = off_nodes.iter().map(|(k, n)| format!("{} ({:.3}, {:.3})", k + 1, n.e, n.n)).collect();
                return Err(format!(
                    "{} of the 2D polyline {} off surface '{}' and would stay at z {:.3}: {}. Extend the surface, give OFFZ=<elevation> for them, or use ELEV= or START= instead of SURF=.",
                    plural(off_nodes.len(), "vertex"),
                    one_or(off_nodes.len(), "lies", "lie"),
                    s.name,
                    nodes[0].z,
                    list.join(", ")
                ));
            }
            // Off the surface: OFFZ= when given (the ground read as
            // OFFZ - DZ so the node lands at OFFZ), else kept.
            let (_, off) = fl.from_surface(&|q| idx.elevation_at(q).or(off_z.map(|z| z - *dz)), *dz, None);
            let dz_txt = if *dz != 0.0 { format!(" {dz:+.3} m") } else { String::new() };
            let tail = match (off_nodes.len(), off_z) {
                (0, _) => String::new(),
                (k, Some(z)) => format!(" ({} off it at OFFZ {z:.3})", plural(k, "point")),
                _ => format!(" ({} off it kept their elevation)", plural(off, "point")),
            };
            Some(format!("from surface '{}'{dz_txt}{tail}", s.name))
        }
    })
}

/// `RD_FEATLINE [#<handle>] [NAME=] [SITE=] [LAYER=] [SURF=<s> [DZ=] |
/// ELEV=<z> | START=<z> [GRADE=<%>]]`, `RD_FEATLINE ALIGN=<a> [PROFILE=]
/// [STEP=10]`, `RD_FEATLINE CORRIDOR=<c> CODE=<code> [RUN=<n>]`,
/// `RD_FEATLINE DRAW=<name|*>`: see docs/HELP.md. Bare, [`FeatLineDialog`].
pub fn feat_line(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            host.start_interactive(crate::commands::polished(Box::new(FeatLineDialog::from_project(&p))));
            return Ok(());
        }
        let a = line_args(args)?;
        if let Some(which) = &a.draw {
            let lines: Vec<FeatureLine> = if which == "*" { fline::all(&p.dir) } else { vec![fline::find(&p.dir, which)?] };
            if lines.is_empty() {
                return Err(format!("Project '{}' has no feature lines.", p.name));
            }
            host.push_undo(&undo_cmd("RD_FEATLINE"));
            for fl in &lines {
                draw_feature_line(host, fl);
            }
            let mut n = 0;
            for g in featgrade::all(&p.dir).into_iter().filter(|g| lines.iter().any(|f| f.name.eq_ignore_ascii_case(&g.feature_line))) {
                match draw_feat_grading(host, &p, &g) {
                    Ok(_) => n += 1,
                    Err(e) => host.push_output(&format!("  {e}")),
                }
            }
            host.bump_geometry();
            host.set_dirty();
            host.push_info(&format!("Civil-OCS: drew {} and {}.", plural(lines.len(), "feature line"), plural(n, "grading")));
            return Ok(());
        }
        let name = match &a.name {
            Some(n) => n.clone(),
            None => free_name(&p, "Feature Line"),
        };
        if fline::all(&p.dir).iter().any(|f| f.name.eq_ignore_ascii_case(&name)) {
            return Err(format!("Feature line '{name}' exists: RD_FEATEDIT changes it, RD_FEATDELETE {} deletes it.", name.replace(' ', "_")));
        }
        let mut fl = match &a.source {
            Source::Poly => {
                let Some(hex) = &a.hex else {
                    host.start_interactive(crate::commands::polished(Box::new(PickObject { command: "RD_FEATLINE", args: opts_text(&a.opts), prompt: "Select a polyline, 3D polyline or line (the feature line):" })));
                    return Ok(());
                };
                let h = Handle::from(u64::from_str_radix(hex, 16).map_err(|_| format!("bad handle '{hex}'"))?);
                let e = host.entities_batch(&[h])?.into_iter().next().flatten().ok_or_else(|| format!("Object {hex} is not in the drawing."))?;
                let (pts, bulges, closed) = polyline_of(&e).map_err(|e| format!("Object {hex}: {e}"))?;
                let mut fl = FeatureLine::new(&name, pts, closed).map_err(|e| format!("Object {hex}: {e}"))?;
                fl.bulges = bulges;
                fl.check().map_err(|e| format!("Object {hex}: {e}"))?;
                fl.source = Some(format!("polyline #{hex}"));
                fl
            }
            Source::Align { align, profile, step } => {
                let d = p.alignment(align)?;
                let an = d.name.clone().unwrap_or_else(|| align.clone());
                let al = Alignment::new(&d).map_err(|e| e.to_string())?;
                let profiles = p.profiles(&an);
                let names: Vec<&str> = profiles.iter().map(|q| q.name.as_str()).collect();
                let pr = match profile {
                    Some(pn) => &profiles[find_named(&names, pn).ok_or_else(|| format!("Alignment '{an}' has no profile '{pn}' (profiles: {}).", names.join(", ")))?],
                    None if profiles.len() == 1 => &profiles[0],
                    None if profiles.is_empty() => return Err(format!("Alignment '{an}' has no profile; make one first.")),
                    None => return Err(format!("Name the profile: PROFILE=<name> ({}).", names.join(", "))),
                };
                let prof = pr.profile().map_err(|e| e.to_string())?;
                let chords = al.chords(0.0, *step).map_err(|e| e.to_string())?;
                let mut fl = fline::along_alignment(&name, &chords, &|s| prof.elevation_at(s), *step, &[]).map_err(|e| format!("Alignment '{an}', profile '{}': {e}", pr.name))?;
                fl.source = Some(format!("alignment {an} / {}", pr.name));
                fl
            }
            Source::Corridor { corridor, code, run } => {
                let all = p.corridors();
                let c = super::align_from_corr::corridor_named(&all, corridor)?;
                let features = super::align_from_corr::corridor_features(&p, c)?;
                let codes: Vec<&str> = features.iter().map(|(k, _)| k.as_str()).collect();
                let i = find_named(&codes, code).ok_or_else(|| format!("Corridor '{}' has no feature line '{code}' (codes: {}).", c.name, codes.join(", ")))?;
                let (code, runs) = &features[i];
                let r = match (run, runs.len()) {
                    (Some(n), _) => runs.get(n - 1).ok_or_else(|| format!("Code '{code}' has {}; RUN={n} is not one.", plural(runs.len(), "run")))?,
                    (None, 1) => &runs[0],
                    (None, _) => return Err(format!("Code '{code}' has {} runs; choose one: {}.", runs.len(), runs.iter().enumerate().map(|(k, r)| format!("RUN={} ({:.2} m)", k + 1, r.length())).collect::<Vec<_>>().join(", "))),
                };
                let pts: Vec<[f64; 3]> = r.points.iter().map(|(q, z)| [q.n, q.e, *z]).collect();
                let mut fl = fline::from_points(&name, &pts, false).map_err(|e| format!("Corridor '{}' code '{code}': {e}", c.name))?;
                fl.source = Some(format!("corridor {} code {code}", c.name));
                fl
            }
        };
        fl.site = a.site.clone();
        fl.layer = a.layer.clone();
        let how = apply_elev(&p, &mut fl, &a.elev)?;
        fl.check().map_err(|e| e.to_string())?;
        fline::save(&p.dir, &fl)?;
        host.push_undo(&undo_cmd("RD_FEATLINE"));
        draw_feature_line(host, &fl);
        host.bump_geometry();
        host.set_dirty();
        let flat0 = a.elev == ElevFrom::Keep && fl.nodes().iter().all(|n| n.z == 0.0);
        host.push_info(&say_the_buttons(&format!(
            "Civil-OCS: feature line '{}' ({}){}, saved in featurelines/{}/.{}",
            fl.name,
            summary(&fl),
            how.map(|h| format!(", elevations {h}")).unwrap_or_default(),
            fl.site_name(),
            if flat0 { " Its elevations are all 0: set them with RD_FEATEDIT (SURF=, RAISE=, ELEV=)." } else { "" }
        )));
        Ok(())
    });
}

/// The bare `RD_FEATLINE` dialog: page 1 the source, the name and the site;
/// page 2 that source's options. OK on page 2 dispatches the typed line, or
/// for a polyline asks for it here (a dispatch may not lead into a pick).
struct FeatLineDialog {
    page: usize,
    source: usize,
    name: String,
    surfaces: Vec<String>,
    /// (alignment, profile) pairs.
    profiles: Vec<(String, String)>,
    corridors: Vec<String>,
    elev_mode: usize,
    surf: usize,
    pair: usize,
    corr: usize,
    texts: std::collections::HashMap<String, String>,
    error: Option<String>,
    closed: bool,
    then: Option<PickObject>,
}

const SOURCES: [&str; 3] = ["A drawn polyline, 3D polyline or line (pick it)", "An alignment and its profile", "A corridor feature line (code)"];
const ELEV_MODES: [&str; 4] = ["Keep the polyline's own", "From a surface (+ DZ)", "Flat at an elevation", "By grade from a start elevation"];

impl FeatLineDialog {
    fn from_project(p: &Project) -> Self {
        let mut profiles = Vec::new();
        for a in p.alignments().into_iter().filter_map(|d| d.name) {
            for pr in p.profiles(&a) {
                profiles.push((a.clone(), pr.name));
            }
        }
        Self {
            page: 0,
            source: 0,
            name: free_name(p, "Feature Line"),
            surfaces: p.surfaces().into_iter().map(|s| s.name).collect(),
            profiles,
            corridors: p.corridors().into_iter().map(|c| c.name).collect(),
            elev_mode: 0,
            surf: 0,
            pair: 0,
            corr: 0,
            texts: Default::default(),
            error: None,
            closed: false,
            then: None,
        }
    }

    fn text(&self, id: &str, default: &str) -> String {
        self.texts.get(id).cloned().unwrap_or_else(|| default.to_owned())
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Create Feature Line").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not made: {e}"), align_h: None });
        }
        let list = |v: &[String], none: &str| if v.is_empty() { vec![none.to_owned()] } else { v.to_vec() };
        if self.page == 0 {
            return d
                .with_control(DialogControl::InfoText { text: "A feature line is a 3D line saved in the project (featurelines/<site>/). Page 2 takes the source's options.".into(), align_h: None })
                .with_control(DialogControl::Choice { id: "source".into(), label: "Make it from:".into(), options: SOURCES.map(String::from).to_vec(), default_index: self.source })
                .with_control(DialogControl::Text { id: "name".into(), label: "Name (blank: the next Feature Line <n>):".into(), default: self.text("name", &self.name) })
                .with_control(DialogControl::Text { id: "site".into(), label: "Site:".into(), default: self.text("site", fline::DEFAULT_SITE) })
                .submit_label("Next");
        }
        d = match self.source {
            0 => d
                .with_control(DialogControl::Choice { id: "elev".into(), label: "Elevations:".into(), options: ELEV_MODES.map(String::from).to_vec(), default_index: self.elev_mode })
                .with_control(DialogControl::Choice { id: "surf".into(), label: "Surface:".into(), options: list(&self.surfaces, "(no surfaces)"), default_index: self.surf.min(self.surfaces.len().saturating_sub(1)) })
                .with_control(DialogControl::Text { id: "dz".into(), label: "DZ above the surface (m):".into(), default: self.text("dz", "0") })
                .with_control(DialogControl::Text { id: "offz".into(), label: "Elevation of vertices off the surface (m; blank: refuse a 2D polyline off it):".into(), default: self.text("offz", "") })
                .with_control(DialogControl::Text { id: "z".into(), label: "Elevation, or start elevation (m):".into(), default: self.text("z", "0") })
                .with_control(DialogControl::Text { id: "grade".into(), label: "Grade from the start (%):".into(), default: self.text("grade", "0") })
                .with_control(DialogControl::InfoText { text: "Next asks you to pick the polyline.".into(), align_h: None }),
            1 => {
                let pairs: Vec<String> = self.profiles.iter().map(|(a, p)| format!("{a} / {p}")).collect();
                d.with_control(DialogControl::Choice { id: "pair".into(), label: "Alignment / profile:".into(), options: list(&pairs, "(no profiles)"), default_index: self.pair.min(pairs.len().saturating_sub(1)) })
                    .with_control(DialogControl::Text { id: "step".into(), label: "Vertex spacing on curves and elevation points (m):".into(), default: self.text("step", "10") })
            }
            _ => d
                .with_control(DialogControl::Choice { id: "corr".into(), label: "Corridor:".into(), options: list(&self.corridors, "(no corridors)"), default_index: self.corr.min(self.corridors.len().saturating_sub(1)) })
                .with_control(DialogControl::Text { id: "code".into(), label: "Point code (feature line):".into(), default: self.text("code", "") })
                .with_control(DialogControl::Text { id: "run".into(), label: "Run (blank: the only one):".into(), default: self.text("run", "") }),
        };
        d.with_control(DialogControl::Checkbox { id: "back".into(), label: "Back to the page before instead".into(), default: false }).submit_label("Next")
    }

    fn keep(&mut self, values: &std::collections::HashMap<String, DialogValue>) {
        for (k, v) in values {
            match v {
                DialogValue::Text(t) => {
                    self.texts.insert(k.clone(), t.trim().to_owned());
                }
                DialogValue::Choice { index, .. } => match k.as_str() {
                    "source" => self.source = (*index).min(SOURCES.len() - 1),
                    "elev" => self.elev_mode = (*index).min(ELEV_MODES.len() - 1),
                    "surf" => self.surf = *index,
                    "pair" => self.pair = *index,
                    "corr" => self.corr = *index,
                    _ => {}
                },
                _ => {}
            }
        }
    }

    /// Page 2's typed line, checked as the typed form reads it.
    fn line(&self) -> Result<String, String> {
        let mut words = vec!["RD_FEATLINE".to_owned()];
        let name = self.text("name", "");
        if !name.is_empty() {
            words.push(format!("NAME={}", carried(&name)?));
        }
        // The site shown as the dialog opens is the one a line with no
        // site goes to: left as it is, nothing is sent.
        let site = self.text("site", fline::DEFAULT_SITE);
        if !site.is_empty() && !site.eq_ignore_ascii_case(fline::DEFAULT_SITE) {
            words.push(format!("SITE={}", carried(&site)?));
        }
        let one = |id: &str, what: &str| -> Result<String, String> {
            let t = self.text(id, "");
            if t.is_empty() || t.contains(char::is_whitespace) {
                return Err(format!("{what}: one value"));
            }
            Ok(t)
        };
        match self.source {
            0 => match self.elev_mode {
                0 => {}
                1 => {
                    let s = self.surfaces.get(self.surf).ok_or("the project has no surfaces")?;
                    words.push(format!("SURF={}", carried(s)?));
                    words.push(format!("DZ={}", one("dz", "DZ")?));
                    if !self.text("offz", "").is_empty() {
                        words.push(format!("OFFZ={}", one("offz", "Elevation off the surface")?));
                    }
                }
                2 => words.push(format!("ELEV={}", one("z", "Elevation")?)),
                _ => {
                    words.push(format!("START={}", one("z", "Start elevation")?));
                    words.push(format!("GRADE={}", one("grade", "Grade")?));
                }
            },
            1 => {
                let (a, pr) = self.profiles.get(self.pair).ok_or("the project has no profiles")?;
                words.push(format!("ALIGN={}", carried(a)?));
                words.push(format!("PROFILE={}", carried(pr)?));
                words.push(format!("STEP={}", one("step", "Spacing")?));
            }
            _ => {
                let c = self.corridors.get(self.corr).ok_or("the project has no corridors")?;
                words.push(format!("CORRIDOR={}", carried(c)?));
                words.push(format!("CODE={}", one("code", "Point code")?));
                let run = self.text("run", "");
                if !run.is_empty() {
                    words.push(format!("RUN={run}"));
                }
            }
        }
        let line = words.join(" ");
        line_args(line.strip_prefix("RD_FEATLINE ").unwrap_or_default())?;
        Ok(line)
    }
}

impl InteractiveCommand for FeatLineDialog {
    fn prompt(&self) -> String {
        if let Some(t) = &self.then {
            return t.prompt();
        }
        match &self.error {
            Some(e) => format!("RD_FEATLINE  {e}. Fix the values:"),
            None => "RD_FEATLINE  Create feature line:".into(),
        }
    }
    fn needs_object_pick(&self) -> bool {
        self.then.as_ref().is_some_and(|t| t.needs_object_pick())
    }
    fn on_object_pick(&mut self, handle: Handle, pt: [f64; 3]) -> CommandStep {
        match self.then.take() {
            Some(mut t) => t.on_object_pick(handle, pt),
            None => CommandStep::NeedPoint,
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        self.then.as_mut().map(|t| t.on_point(pt)).unwrap_or(CommandStep::NeedPoint)
    }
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
        self.keep(&values);
        if self.page == 0 {
            let name = self.text("name", "");
            let site = self.text("site", fline::DEFAULT_SITE);
            for (v, what) in [(name, "Name"), (site, "Site")] {
                if !v.is_empty() {
                    if let Err(e) = carried(&v) {
                        self.error = Some(format!("{what}: {e}"));
                        return CommandStep::NeedPoint;
                    }
                }
            }
            self.error = None;
            self.page = 1;
            return CommandStep::NeedPoint;
        }
        if matches!(values.get("back"), Some(DialogValue::Bool(true))) {
            self.error = None;
            self.page = 0;
            return CommandStep::NeedPoint;
        }
        match self.line() {
            Ok(line) => {
                self.closed = true;
                self.error = None;
                if self.source == 0 {
                    self.then = Some(PickObject { command: "RD_FEATLINE", args: line.strip_prefix("RD_FEATLINE").unwrap_or_default().trim().to_owned(), prompt: "Select a polyline, 3D polyline or line (the feature line):" });
                    CommandStep::NeedPoint
                } else {
                    CommandStep::Dispatch(line)
                }
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

// ── RD_FEATEDIT ─────────────────────────────────────────────────────────

/// One edit, in the order typed.
#[derive(Debug, Clone, PartialEq)]
enum Edit {
    Elev { pt: usize, z: f64 },
    Grade { a: usize, b: usize, g: f64 },
    Raise { dz: f64 },
    Surface { surf: String },
    Insert { station: f64, z: Option<f64> },
    Delete { pt: usize },
    Fillet { pi: usize, r: f64 },
    Smooth { r: Option<f64> },
    Weed { angle: f64, grade: f64, length: f64 },
    Reverse,
    Break { station: f64 },
    Trim { from: f64, to: f64 },
    Join { other: String },
    AddTo { surface: String },
    RemoveFrom { surface: String },
    Site(String),
    Layer(String),
}

#[derive(Debug, Clone, PartialEq, Default)]
struct EditArgs {
    opts: Vec<(String, String)>,
    hex: Option<String>,
    name: String,
    edits: Vec<Edit>,
    /// FROM=/TO= stations for RAISE= and SURF=.
    range: Option<(f64, f64)>,
    /// DZ= with SURF=.
    dz: f64,
    /// REST= for BREAK='s second part.
    name2: Option<String>,
    /// TOL= for JOIN= (m).
    tol: f64,
}

const EDIT_KEYS: &str = "ELEV, GRADE, RAISE, SURF, DZ, FROM, TO, INSERT, DELETE, FILLET, SMOOTH, WEED, REVERSE, BREAK, REST, TRIM, JOIN, TOL, ADDTO, REMOVEFROM, SITE, LAYER";

/// `a:b` split in two.
fn pair<'a>(k: &str, v: &'a str) -> Result<(&'a str, &'a str), String> {
    v.split_once(':').ok_or_else(|| format!("{k}={v}: write it as <a>:<b>"))
}

fn edit_args(args: &str) -> Result<EditArgs, String> {
    let (opts, hex, name) = split_args(args);
    let mut a = EditArgs { opts: opts.clone(), hex, name, tol: 0.01, ..Default::default() };
    let (mut from, mut to) = (None, None);
    for (k, v) in &opts {
        let e = match k.as_str() {
            "ELEV" => {
                for item in v.split(',') {
                    let (pt, z) = pair(k, item)?;
                    a.edits.push(Edit::Elev { pt: index(k, pt)?, z: number(k, z)? });
                }
                continue;
            }
            "GRADE" => {
                let (ab, g) = pair(k, v)?;
                let (x, y) = ab.split_once('-').ok_or_else(|| format!("GRADE={v}: write it as <point>-<point>:<percent>"))?;
                Edit::Grade { a: index(k, x)?, b: index(k, y)?, g: percent(k, g)? }
            }
            "RAISE" => Edit::Raise { dz: number(k, v)? },
            "SURF" => Edit::Surface { surf: v.clone() },
            "DZ" => {
                a.dz = number(k, v)?;
                continue;
            }
            "FROM" => {
                from = Some(parse_station(v)?);
                continue;
            }
            "TO" => {
                to = Some(parse_station(v)?);
                continue;
            }
            "INSERT" => match v.split_once(':') {
                Some((s, z)) => Edit::Insert { station: parse_station(s)?, z: Some(number(k, z)?) },
                None => Edit::Insert { station: parse_station(v)?, z: None },
            },
            "DELETE" => Edit::Delete { pt: index(k, v)? },
            "FILLET" => {
                let (pi, r) = pair(k, v)?;
                Edit::Fillet { pi: index(k, pi)?, r: positive(k, r)? }
            }
            "SMOOTH" => Edit::Smooth { r: if v.eq_ignore_ascii_case("MAX") { None } else { Some(positive(k, v)?) } },
            "WEED" => {
                let parts: Vec<&str> = v.split(':').collect();
                if parts.len() != 3 {
                    return Err(format!("WEED={v}: write it as <angle°>:<grade %>:<length m>"));
                }
                let nn = |s: &str| number(k, s).and_then(|x| if x >= 0.0 { Ok(x) } else { Err(format!("WEED={v}: 0 or more")) });
                Edit::Weed { angle: nn(parts[0])?, grade: nn(parts[1])?, length: nn(parts[2])? }
            }
            "REVERSE" => {
                if !yes_no(k, v)? {
                    continue;
                }
                Edit::Reverse
            }
            "BREAK" => Edit::Break { station: parse_station(v)? },
            "REST" => {
                a.name2 = Some(spaced_name(v)?);
                continue;
            }
            "TRIM" => {
                let (f, t) = pair(k, v)?;
                Edit::Trim { from: parse_station(f)?, to: parse_station(t)? }
            }
            "JOIN" => Edit::Join { other: v.clone() },
            "TOL" => {
                a.tol = positive(k, v)?;
                continue;
            }
            "ADDTO" => Edit::AddTo { surface: v.clone() },
            "REMOVEFROM" => Edit::RemoveFrom { surface: v.clone() },
            "SITE" => Edit::Site(spaced_name(v)?),
            "LAYER" => Edit::Layer(v.clone()),
            _ => return Err(format!("Unknown option '{k}' ({EDIT_KEYS})")),
        };
        a.edits.push(e);
    }
    a.range = match (from, to) {
        (None, None) => None,
        (f, t) => Some((f.unwrap_or(f64::NEG_INFINITY), t.unwrap_or(f64::INFINITY))),
    };
    if a.range.is_some() && !a.edits.iter().any(|e| matches!(e, Edit::Raise { .. } | Edit::Surface { .. })) {
        return Err("FROM=/TO= go with RAISE= or SURF=".into());
    }
    if a.dz != 0.0 && !a.edits.iter().any(|e| matches!(e, Edit::Surface { .. })) {
        return Err("DZ= goes with SURF= (RAISE=<dz> moves the line)".into());
    }
    if a.name2.is_some() && !a.edits.iter().any(|e| matches!(e, Edit::Break { .. })) {
        return Err("REST= goes with BREAK=".into());
    }
    if a.edits.iter().filter(|e| matches!(e, Edit::Break { .. })).count() > 1 {
        return Err("One BREAK= at a time".into());
    }
    Ok(a)
}

/// What the edits did, for the message; the second part of a break and the
/// joined line (to delete) come back too.
struct Applied {
    words: Vec<String>,
    second: Option<FeatureLine>,
    joined: Option<FeatureLine>,
    add_to: Vec<String>,
    remove_from: Vec<String>,
}

fn apply_edits(p: &Project, fl: &mut FeatureLine, a: &EditArgs) -> Result<Applied, String> {
    let mut out = Applied { words: Vec::new(), second: None, joined: None, add_to: Vec::new(), remove_from: Vec::new() };
    let e = |r: civil_engine::Result<()>| r.map_err(|e| e.to_string());
    for edit in &a.edits {
        match edit {
            Edit::Elev { pt, z } => {
                e(fl.set_elevation(*pt, *z))?;
                out.words.push(format!("point {} at {z:.3}", pt + 1));
            }
            Edit::Grade { a: x, b: y, g } => {
                e(fl.set_grade(*x, *y, *g))?;
                out.words.push(format!("{:.2}% from point {} to {}", g * 100.0, x.min(y) + 1, x.max(y) + 1));
            }
            Edit::Raise { dz } => {
                let n = fl.raise(*dz, a.range).map_err(|e| e.to_string())?;
                out.words.push(format!("{} moved {dz:+.3} m", plural(n, "point")));
            }
            Edit::Surface { surf } => {
                let s = p.surface(surf)?;
                let idx = civil_engine::surface::TinIndex::new(&s.tin);
                let (set, off) = fl.from_surface(&|q| idx.elevation_at(q), a.dz, a.range);
                if set == 0 {
                    return Err(format!("No point of the feature line is on surface '{}'.", s.name));
                }
                out.words.push(format!("{} from surface '{}'{}{}", plural(set, "point"), s.name, if a.dz != 0.0 { format!(" {:+.3} m", a.dz) } else { String::new() }, if off > 0 { format!(" ({off} off it unchanged)") } else { String::new() }));
            }
            Edit::Insert { station, z } => {
                let k = fl.insert_elevation_point(*station, *z).map_err(|e| e.to_string())?;
                out.words.push(format!("elevation point {} at station {station:.3}", k + 1));
            }
            Edit::Delete { pt } => {
                e(fl.delete_node(*pt))?;
                out.words.push(format!("point {} deleted", pt + 1));
            }
            Edit::Fillet { pi, r } => {
                let dropped = fl.fillet(*pi, *r).map_err(|e| e.to_string())?;
                out.words.push(format!("vertex {} filleted R {r}{}", pi + 1, if dropped > 0 { format!(" ({} on the arc dropped)", plural(dropped, "elevation point")) } else { String::new() }));
            }
            Edit::Smooth { r } => {
                let n = fl.smooth(*r).map_err(|e| e.to_string())?;
                out.words.push(format!("{} smoothed", plural(n, "corner")));
            }
            Edit::Weed { angle, grade, length } => {
                let n = fl.weed(*angle, *grade, *length).map_err(|e| e.to_string())?;
                out.words.push(format!("{} weeded", plural(n, "vertex")));
            }
            Edit::Reverse => {
                fl.reverse();
                out.words.push("reversed".into());
            }
            Edit::Break { station } => {
                let second = match &a.name2 {
                    Some(n) => n.clone(),
                    None => free_name(p, &fl.name),
                };
                if fline::all(&p.dir).iter().any(|f| f.name.eq_ignore_ascii_case(&second)) {
                    return Err(format!("Feature line '{second}' exists; give the second part another REST=."));
                }
                let (first, rest) = fl.break_at(*station, &second).map_err(|e| e.to_string())?;
                *fl = first;
                match rest {
                    Some(r) => {
                        // Checked before the first part is saved, so a
                        // clash leaves the line whole.
                        civil_engine::names::check_file_free(&fline::path(&p.dir, &r), &r.name, "feature line")?;
                        out.words.push(format!("broken at station {station:.3}; the rest is '{}'", r.name));
                        out.second = Some(r);
                    }
                    None => out.words.push(format!("opened at station {station:.3}")),
                }
            }
            Edit::Trim { from, to } => {
                *fl = fl.trim(*from, *to).map_err(|e| e.to_string())?;
                out.words.push(format!("trimmed to stations {from:.3} to {to:.3}"));
            }
            Edit::Join { other } => {
                let o = fline::find(&p.dir, other)?;
                if o.name.eq_ignore_ascii_case(&fl.name) {
                    return Err("A feature line can't be joined to itself.".into());
                }
                if let Some(g) = featgrade::all(&p.dir).into_iter().find(|g| g.feature_line.eq_ignore_ascii_case(&o.name)) {
                    return Err(format!("Feature line '{}' is graded by '{}'; delete that grading first (RD_FEATDELETE GRADING={}).", o.name, g.name, g.name.replace(' ', "_")));
                }
                *fl = fl.join(&o, a.tol).map_err(|e| e.to_string())?;
                out.words.push(format!("joined with '{}'", o.name));
                out.joined = Some(o);
            }
            Edit::AddTo { surface } => out.add_to.push(surface.clone()),
            Edit::RemoveFrom { surface } => out.remove_from.push(surface.clone()),
            Edit::Site(s) => {
                fl.site = Some(s.clone());
                out.words.push(format!("site '{s}'"));
            }
            Edit::Layer(l) => {
                fl.layer = Some(l.clone());
                out.words.push(format!("layer {l}"));
            }
        }
    }
    Ok(out)
}

/// Add feature line `fl` to surface `name` as a breakline (or take it off),
/// then rebuild that surface.
fn surface_link(host: &mut dyn HostApi, p: &Project, fl: &FeatureLine, name: &str, add: bool, sum: &mut Summary) -> Result<String, String> {
    let mut s = p.surface(name)?;
    let Definition::Points { breaklines, .. } = &mut s.definition else {
        return Err(format!("Surface '{}' isn't made from points; feature lines can only be added to those as breaklines.", s.name));
    };
    let has = breaklines.iter().any(|b| b.feature_line().is_some_and(|n| n.eq_ignore_ascii_case(&fl.name)));
    if add {
        if has {
            return Err(format!("Feature line '{}' is already a breakline of surface '{}'.", fl.name, s.name));
        }
        breaklines.push(Breakline::Feature(FeatureBreakline { feature_line: fl.name.clone(), points: fl.points3d(0.05) }));
    } else {
        if !has {
            return Err(format!("Feature line '{}' is not a breakline of surface '{}'.", fl.name, s.name));
        }
        breaklines.retain(|b| !b.feature_line().is_some_and(|n| n.eq_ignore_ascii_case(&fl.name)));
    }
    p.save_surface(&s)?;
    let store = p.points()?;
    super::rebuild::rebuild_surface_into(host, p, &store, &s, sum);
    Ok(format!("{} surface '{}'", if add { "added to" } else { "taken off" }, s.name))
}

/// `RD_FEATEDIT [line | #<handle>] <edits…>`: see docs/HELP.md. With a line
/// and no edits, or bare, it opens [`FeatEditDialog`].
pub fn feat_edit(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            let lines = fline::all(&p.dir);
            if lines.is_empty() {
                return Err(format!("Project '{}' has no feature lines. Make one with RD_FEATLINE.", p.name));
            }
            host.start_interactive(crate::commands::polished(Box::new(FeatEditDialog::of(&p, lines, None))));
            return Ok(());
        }
        let a = edit_args(args)?;
        let Some(mut fl) = line_target(host, &p, "RD_FEATEDIT", &opts_text(&a.opts), a.hex.clone(), &a.name)? else {
            return Ok(());
        };
        if a.edits.is_empty() {
            host.start_interactive(crate::commands::polished(Box::new(FeatEditDialog::of(&p, fline::all(&p.dir), Some(&fl.name)))));
            return Ok(());
        }
        let old_name = fl.name.clone();
        let old_layer = fl.layer_name().to_owned();
        let applied = apply_edits(&p, &mut fl, &a)?;
        fl.check().map_err(|e| e.to_string())?;
        fline::save(&p.dir, &fl)?;
        host.push_undo(&undo_cmd("RD_FEATEDIT"));
        if old_layer != fl.layer_name() {
            draw::erase_tagged(host, &[old_layer.as_str()], &Tag::feature_line(&old_name));
        }
        draw_feature_line(host, &fl);
        if let Some(second) = &applied.second {
            fline::save(&p.dir, second)?;
            draw_feature_line(host, second);
        }
        if let Some(o) = &applied.joined {
            fline::delete(&p.dir, o)?;
            draw::erase_tagged(host, &[draw::LAYER_FEAT, o.layer_name()], &Tag::feature_line(&o.name));
            // Surfaces that used the joined line keep its last points.
        }
        // Hunt (LAS-Testing): ADDTO rebuilt the surface, then the "line
        // changed" pass rebuilt it (and its corridors, views) again and
        // printed a second Updated line. A link-only edit leaves the line as
        // it was, so nothing else follows; otherwise the surfaces just linked
        // are left out of the follow-up.
        let line_changed = !applied.words.is_empty();
        let mut words = applied.words;
        let mut sum = Summary::default();
        for s in &applied.add_to {
            words.push(surface_link(host, &p, &fl, s, true, &mut sum)?);
        }
        for s in &applied.remove_from {
            words.push(surface_link(host, &p, &fl, s, false, &mut sum)?);
        }
        if line_changed {
            let linked: Vec<String> = applied.add_to.iter().filter_map(|s| p.surface(s).ok().map(|x| x.name)).collect();
            after_feature_line_but(host, &p, &fl.name, &linked, sum);
        } else {
            super::rebuild::push_summary(host, &sum);
        }
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!("Civil-OCS: feature line '{}': {}; {}.", fl.name, if words.is_empty() { "unchanged".to_owned() } else { words.join(", ") }, summary(&fl)));
        Ok(())
    });
}

/// Rows a page of the elevation editor shows (no scrolling dialogs).
/// Every point is in the table at once (user, 2026-11-25: no pages; the
/// host scrolls a tall dialog). The paging below is inert at this length.
const TABLE_ROWS: usize = usize::MAX;

/// The actions page 1 of [`FeatEditDialog`] offers. Hunt 4 (answer C): the
/// last seven were typed only (`INSERT=`, `DELETE=`, `GRADE=`, `FILLET=`,
/// `BREAK=`, `TRIM=`, `JOIN=`), behind a help line that named them.
const EDIT_ACTIONS: [&str; 13] = [
    "Elevation editor (table)",
    "Raise / lower (DZ, station range)",
    "Elevations from a surface (+ DZ)",
    "Weed vertices",
    "Smooth (round the corners)",
    "Add to a surface as a breakline",
    "Insert an elevation point",
    "Delete a point",
    "Set the grade between two points",
    "Fillet a corner",
    "Break in two at a station",
    "Trim to a station range",
    "Join another feature line",
];

/// The bare `RD_FEATEDIT` dialog (Civil 3D's Edit Elevations): page 1 the
/// feature line and the edit; page 2 that edit's values, or the elevation
/// editor table (station, elevation, grade back and ahead, length) in pages
/// of [`TABLE_ROWS`] points. Typed elevations and grades are kept across
/// table pages and OK dispatches them all as one typed `RD_FEATEDIT` line.
struct FeatEditDialog {
    lines: Vec<FeatureLine>,
    surfaces: Vec<String>,
    /// The surfaces made from points: the ones a breakline can be added to.
    point_surfaces: Vec<String>,
    line: usize,
    action: usize,
    page: usize,
    /// First row shown in the table.
    rows_from: usize,
    surf: usize,
    /// Typed edits per node: (elevation, grade ahead as text).
    typed: std::collections::BTreeMap<usize, (Option<String>, Option<String>)>,
    texts: std::collections::HashMap<String, String>,
    /// The lists of page 2 as answered (a point, a corner, another line).
    choices: std::collections::HashMap<String, usize>,
    /// The project, to try an edit on a copy of the line before it is sent.
    project: Option<Project>,
    error: Option<String>,
    closed: bool,
}

impl FeatEditDialog {
    fn new(lines: Vec<FeatureLine>, surfaces: Vec<String>, name: Option<&str>) -> Self {
        let line = name.and_then(|n| lines.iter().position(|f| f.name.eq_ignore_ascii_case(n))).unwrap_or(0);
        let page = usize::from(name.is_some());
        Self { lines, point_surfaces: surfaces.clone(), surfaces, line, action: 0, page, rows_from: 0, surf: 0, typed: Default::default(), texts: Default::default(), choices: Default::default(), project: None, error: None, closed: false }
    }

    /// The dialog of project `p`: with its lines and surfaces, and which
    /// of the surfaces are made from points (hunt 4, E: the others were
    /// offered for a breakline, and refused after the dialog closed).
    fn of(p: &Project, lines: Vec<FeatureLine>, name: Option<&str>) -> Self {
        let surfaces = p.surfaces();
        let mut d = Self::new(lines, surfaces.iter().map(|s| s.name.clone()).collect(), name);
        d.point_surfaces = surfaces.into_iter().filter(|s| matches!(s.definition, Definition::Points { .. })).map(|s| s.name).collect();
        d.project = Some(Project { name: p.name.clone(), dir: p.dir.clone() });
        d
    }

    /// The row of the list `id` (the first, before it is answered).
    fn chosen(&self, id: &str) -> usize {
        self.choices.get(id).copied().unwrap_or(0)
    }

    /// The line's points as a list names them: number, kind, station and
    /// elevation, in the order the elevation editor numbers them.
    fn point_rows(&self) -> Vec<String> {
        self.fl()
            .nodes()
            .iter()
            .enumerate()
            .map(|(k, n)| {
                let kind = match n.kind {
                    NodeKind::Pi(i) => format!("vertex {}", i + 1),
                    NodeKind::Elev(_) => "elevation point".into(),
                };
                format!("{}: {kind} at {:.3}, elevation {:.3}", k + 1, n.station, n.z)
            })
            .collect()
    }

    /// The line's vertices (its corners in plan), as (vertex number, row).
    fn vertex_rows(&self) -> Vec<(usize, String)> {
        self.fl().nodes().iter().filter_map(|n| match n.kind {
            NodeKind::Pi(i) => Some((i + 1, format!("Vertex {} at {:.3}", i + 1, n.station))),
            NodeKind::Elev(_) => None,
        }).collect()
    }

    /// The other feature lines, for a join.
    fn other_lines(&self) -> Vec<String> {
        let me = &self.fl().name;
        self.lines.iter().filter(|f| !f.name.eq_ignore_ascii_case(me)).map(|f| f.name.clone()).collect()
    }

    fn fl(&self) -> &FeatureLine {
        &self.lines[self.line.min(self.lines.len() - 1)]
    }

    fn text(&self, id: &str, default: &str) -> String {
        self.texts.get(id).cloned().unwrap_or_else(|| default.to_owned())
    }

    /// The table's rows for points `from..from + TABLE_ROWS`, as shown (typed
    /// values where given).
    fn rows(&self, from: usize) -> Vec<Vec<String>> {
        let nodes = self.fl().profile_nodes();
        let unique = self.fl().nodes().len();
        (from..unique.min(from.saturating_add(TABLE_ROWS)))
            .map(|k| {
                let n = nodes[k];
                let back = if k > 0 { FeatureLine::grade(&nodes, k - 1, k).map(|g| format!("{:.3}", g * 100.0)).unwrap_or_default() } else { String::new() };
                let ahead = FeatureLine::grade(&nodes, k, k + 1).map(|g| format!("{:.3}", g * 100.0)).unwrap_or_default();
                let len = nodes.get(k + 1).map(|q| format!("{:.3}", q.station - n.station)).unwrap_or_default();
                let kind = match n.kind {
                    NodeKind::Pi(i) => format!("PI {}", i + 1),
                    NodeKind::Elev(_) => "Elev".into(),
                };
                let (tz, tg) = self.typed.get(&k).cloned().unwrap_or_default();
                vec![(k + 1).to_string(), kind, format!("{:.3}", n.station), tz.unwrap_or_else(|| format!("{:.3}", n.z)), back, tg.unwrap_or(ahead), len]
            })
            .collect()
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Edit Feature Line Elevations").width(620.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        if self.page == 0 {
            let names: Vec<String> = self.lines.iter().map(|f| format!("{} ({:.1} m, {} points)", f.name, f.length(), f.nodes().len())).collect();
            return d
                .with_control(DialogControl::Choice { id: "line".into(), label: "Feature line:".into(), options: names, default_index: self.line.min(self.lines.len() - 1) })
                .with_control(DialogControl::Choice { id: "action".into(), label: "Edit:".into(), options: EDIT_ACTIONS.map(String::from).to_vec(), default_index: self.action })
                .with_control(DialogControl::InfoText { text: "Choose the edit; the next page takes its values. Stations run along the feature line from 0 at its start.".into(), align_h: None })
                .submit_label("Next");
        }
        let list = |v: &[String], none: &str| if v.is_empty() { vec![none.to_owned()] } else { v.to_vec() };
        d = match self.action {
            0 => {
                let unique = self.fl().nodes().len();
                let pages: Vec<String> = (0..unique).step_by(TABLE_ROWS).map(|s| format!("Points {} to {}", s + 1, s.saturating_add(TABLE_ROWS).min(unique))).collect();
                let mut d = d.with_control(DialogControl::InfoText { text: format!("'{}': type an elevation or a grade ahead (%, to the next point); the rest follow. Grades are applied after the elevations, top to bottom.", self.fl().name), align_h: None })
                    .with_control(DialogControl::Table {
                        id: "table".into(),
                        label: None,
                        headers: ["No.", "Point", "Station", "Elevation", "Grade back %", "Grade ahead %", "Length"].map(String::from).to_vec(),
                        rows: self.rows(self.rows_from),
                        allow_add: false,
                        allow_delete: false,
                    })
                ;
                // Every point is in the one table: there are no pages to choose.
                if pages.len() > 1 {
                    d = d
                        .with_control(DialogControl::Choice { id: "rows".into(), label: "Rows:".into(), options: pages, default_index: self.rows_from / TABLE_ROWS })
                        .with_control(DialogControl::Checkbox { id: "show".into(), label: "Show the chosen rows instead of applying (typed values are kept)".into(), default: false });
                }
                d
            }
            1 => d
                .with_control(DialogControl::Text { id: "dz".into(), label: "DZ (m, negative lowers):".into(), default: self.text("dz", "0") })
                .with_control(DialogControl::Text { id: "from".into(), label: "From station (blank: start):".into(), default: self.text("from", "") })
                .with_control(DialogControl::Text { id: "to".into(), label: "To station (blank: end):".into(), default: self.text("to", "") }),
            2 => d
                .with_control(DialogControl::Choice { id: "surf".into(), label: "Surface:".into(), options: list(&self.surfaces, "(no surfaces)"), default_index: self.surf.min(self.surfaces.len().saturating_sub(1)) })
                .with_control(DialogControl::Text { id: "dz".into(), label: "DZ above the surface (m):".into(), default: self.text("dz", "0") }),
            3 => d
                .with_control(DialogControl::Text { id: "angle".into(), label: "Deflection at most (°):".into(), default: self.text("angle", "1") })
                .with_control(DialogControl::Text { id: "grade".into(), label: "Grade change at most (%):".into(), default: self.text("grade", "0.1") })
                .with_control(DialogControl::Text { id: "length".into(), label: "Or closer than (m, 0: off):".into(), default: self.text("length", "0") }),
            4 => d.with_control(DialogControl::Text { id: "radius".into(), label: "Radius (m; MAX: the largest that fits):".into(), default: self.text("radius", "MAX") }),
            5 => d.with_control(DialogControl::Choice { id: "surf".into(), label: "Surface (made from points):".into(), options: list(&self.point_surfaces, "(no surface made from points)"), default_index: self.surf.min(self.point_surfaces.len().saturating_sub(1)) }),
            6 => d
                .with_control(DialogControl::Text { id: "at".into(), label: format!("Station (between 0 and {:.3}):", self.fl().length()), default: self.text("at", "") })
                .with_control(DialogControl::Text { id: "z".into(), label: "Elevation (blank: on the line as it is):".into(), default: self.text("z", "") }),
            7 => {
                let rows = self.point_rows();
                d.with_control(DialogControl::InfoText { text: "An elevation point goes alone; a vertex takes its corner with it.".into(), align_h: None })
                    .with_control(DialogControl::Choice { id: "pt".into(), label: "Point:".into(), default_index: self.chosen("pt").min(rows.len().saturating_sub(1)), options: rows })
            }
            8 => {
                let rows = self.point_rows();
                let last = rows.len().saturating_sub(1);
                d.with_control(DialogControl::InfoText { text: "The first point keeps its elevation; the points after it, to the second, take the grade.".into(), align_h: None })
                    .with_control(DialogControl::Choice { id: "pa".into(), label: "From point:".into(), default_index: self.chosen("pa").min(last), options: rows.clone() })
                    .with_control(DialogControl::Choice { id: "pb".into(), label: "To point:".into(), default_index: self.choices.get("pb").copied().unwrap_or(last).min(last), options: rows })
                    .with_control(DialogControl::Text { id: "g".into(), label: "Grade (%, up is +):".into(), default: self.text("g", "") })
            }
            9 => {
                let rows: Vec<String> = self.vertex_rows().into_iter().map(|(_, r)| r).collect();
                // An open line's ends are no corners: the second vertex first.
                let first = usize::from(rows.len() > 2 && !self.fl().closed);
                d.with_control(DialogControl::Choice { id: "pi".into(), label: "Corner:".into(), default_index: self.choices.get("pi").copied().unwrap_or(first).min(rows.len().saturating_sub(1)), options: rows })
                    .with_control(DialogControl::Text { id: "fr".into(), label: "Radius (m):".into(), default: self.text("fr", "") })
            }
            10 => d
                .with_control(DialogControl::Text { id: "at".into(), label: format!("Station (between 0 and {:.3}):", self.fl().length()), default: self.text("at", "") })
                .with_control(DialogControl::Text { id: "rest".into(), label: "Name of the second part (blank: numbered):".into(), default: self.text("rest", "") }),
            11 => d
                .with_control(DialogControl::Text { id: "from".into(), label: "From station:".into(), default: self.text("from", "") })
                .with_control(DialogControl::Text { id: "to".into(), label: "To station:".into(), default: self.text("to", "") }),
            _ => {
                let others = self.other_lines();
                d.with_control(DialogControl::InfoText { text: "The other line is joined where the two meet end to end, and is deleted.".into(), align_h: None })
                    .with_control(DialogControl::Choice { id: "other".into(), label: "Join with:".into(), default_index: self.chosen("other").min(others.len().saturating_sub(1)), options: list(&others, "(no other feature line)") })
                    .with_control(DialogControl::Text { id: "tol".into(), label: "The ends may be apart by at most (m):".into(), default: self.text("tol", "0.01") })
            }
        };
        d.with_control(DialogControl::Checkbox { id: "back".into(), label: "Back to the page before instead".into(), default: false }).submit_label("Apply")
    }

    /// Keep the table's typed cells that differ from the line's own.
    fn keep_table(&mut self, rows: &[Vec<String>]) -> Result<(), String> {
        let shown = self.rows(self.rows_from);
        for (r, row) in rows.iter().enumerate() {
            let k = self.rows_from + r;
            let Some(was) = shown.get(r) else { continue };
            let cell = |c: usize| row.get(c).map(|s| s.trim().to_owned()).unwrap_or_default();
            let (z, g) = (cell(3), cell(5));
            let entry = self.typed.entry(k).or_default();
            if z != was[3] {
                entry.0 = Some(z);
            }
            if g != was[5] {
                entry.1 = Some(g);
            }
        }
        Ok(())
    }

    fn line_name(&self) -> Result<String, String> {
        carried(&self.fl().name)
    }

    /// The typed line for page 2's values.
    fn edit_line(&self) -> Result<Option<String>, String> {
        let mut words = vec![format!("RD_FEATEDIT {}", self.line_name()?)];
        let one = |id: &str, what: &str| -> Result<String, String> {
            let t = self.text(id, "");
            if t.is_empty() || t.contains(char::is_whitespace) {
                return Err(format!("{what}: one value"));
            }
            Ok(t)
        };
        match self.action {
            0 => {
                let nodes = self.fl().profile_nodes();
                let mut elevs = Vec::new();
                let mut grades = Vec::new();
                for (k, (z, g)) in &self.typed {
                    if let Some(z) = z {
                        number(&format!("Point {} elevation", k + 1), z)?;
                        elevs.push(format!("{}:{z}", k + 1));
                    }
                    if let Some(g) = g {
                        percent(&format!("Point {} grade", k + 1), g)?;
                        if k + 1 >= nodes.len() {
                            return Err(format!("point {} is the last: it has no grade ahead", k + 1));
                        }
                        grades.push(format!("GRADE={}-{}:{g}", k + 1, k + 2));
                    }
                }
                if elevs.is_empty() && grades.is_empty() {
                    return Ok(None);
                }
                if !elevs.is_empty() {
                    words.push(format!("ELEV={}", elevs.join(",")));
                }
                words.extend(grades);
            }
            1 => {
                words.push(format!("RAISE={}", one("dz", "DZ")?));
                for (id, key) in [("from", "FROM"), ("to", "TO")] {
                    let t = self.text(id, "");
                    if !t.is_empty() {
                        words.push(format!("{key}={}", one(id, key)?));
                    }
                }
            }
            2 => {
                let s = self.surfaces.get(self.surf).ok_or("the project has no surfaces")?;
                words.push(format!("SURF={} DZ={}", carried(s)?, one("dz", "DZ")?));
            }
            3 => words.push(format!("WEED={}:{}:{}", one("angle", "Angle")?, one("grade", "Grade")?, one("length", "Length")?)),
            4 => words.push(format!("SMOOTH={}", one("radius", "Radius")?)),
            5 => {
                let s = self.point_surfaces.get(self.surf).ok_or("the project has no surface made from points: a breakline goes into one of those (a corridor, grid or volume surface is built another way)")?;
                words.push(format!("ADDTO={}", carried(s)?));
            }
            6 => {
                let z = self.text("z", "");
                words.push(if z.is_empty() { format!("INSERT={}", one("at", "Station")?) } else { format!("INSERT={}:{}", one("at", "Station")?, one("z", "Elevation")?) });
            }
            7 => words.push(format!("DELETE={}", self.chosen("pt") + 1)),
            8 => {
                let last = self.fl().nodes().len().saturating_sub(1);
                let (a, b) = (self.chosen("pa"), self.choices.get("pb").copied().unwrap_or(last));
                if a == b {
                    return Err("To point: choose another point than From point".into());
                }
                words.push(format!("GRADE={}-{}:{}", a + 1, b + 1, one("g", "Grade")?));
            }
            9 => {
                let rows = self.vertex_rows();
                let first = usize::from(rows.len() > 2 && !self.fl().closed);
                let (vertex, _) = rows.get(self.choices.get("pi").copied().unwrap_or(first)).ok_or("the feature line has no corner to fillet")?;
                words.push(format!("FILLET={vertex}:{}", one("fr", "Radius")?));
            }
            10 => {
                words.push(format!("BREAK={}", one("at", "Station")?));
                let rest = self.text("rest", "");
                if !rest.is_empty() {
                    words.push(format!("REST={}", carried(&rest)?));
                }
            }
            11 => words.push(format!("TRIM={}:{}", one("from", "From station")?, one("to", "To station")?)),
            _ => {
                let others = self.other_lines();
                let other = others.get(self.chosen("other")).ok_or("the project has no other feature line to join")?;
                words.push(format!("JOIN={}", carried(other)?));
                let tol = self.text("tol", "0.01");
                if !tol.is_empty() && tol != "0.01" {
                    words.push(format!("TOL={}", one("tol", "The ends may be apart by at most")?));
                }
            }
        }
        // In the dialog's words: the typed line's refusals name its keys.
        const WORDS: &[(&str, &str)] = &[
            ("INSERT", "Station"), ("DELETE", "Point"), ("GRADE", "Grade"), ("FILLET", "Radius"), ("BREAK", "Station"), ("REST", "Name of the second part"),
            ("TRIM", "Station range"), ("JOIN", "Join with"), ("TOL", "The ends may be apart by at most"), ("RAISE", "DZ"), ("SMOOTH", "Radius"),
        ];
        let line = words.join(" ");
        let a = edit_args(line.strip_prefix("RD_FEATEDIT ").unwrap_or_default()).map_err(|e| super::common::plain_words(&e, WORDS))?;
        if a.edits.is_empty() {
            return Err("nothing to apply".into());
        }
        // Hunt 4 (E): tried on a copy of the line first, so what the data
        // refuses (a station off the line, a corner that can't be filleted,
        // two lines that don't meet) is said here and not after the dialog
        // has closed.
        if let Some(p) = &self.project {
            apply_edits(p, &mut self.fl().clone(), &a).map_err(|e| super::common::plain_words(&e, WORDS))?;
        }
        Ok(Some(line))
    }
}

impl InteractiveCommand for FeatEditDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_FEATEDIT  {e}. Fix the values:"),
            None => "RD_FEATEDIT  Edit feature line:".into(),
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
        for (k, v) in &values {
            match v {
                DialogValue::Text(t) => {
                    self.texts.insert(k.clone(), t.trim().to_owned());
                }
                DialogValue::Choice { index, .. } => match k.as_str() {
                    "line" if *index < self.lines.len() => {
                        if *index != self.line {
                            self.typed.clear();
                            self.rows_from = 0;
                            // Another line: its own points and corners.
                            self.choices.clear();
                        }
                        self.line = *index;
                    }
                    "action" => self.action = (*index).min(EDIT_ACTIONS.len() - 1),
                    "surf" => self.surf = *index,
                    other => {
                        self.choices.insert(other.to_owned(), *index);
                    }
                },
                _ => {}
            }
        }
        if self.page == 0 {
            self.error = None;
            self.page = 1;
            return CommandStep::NeedPoint;
        }
        if matches!(values.get("back"), Some(DialogValue::Bool(true))) {
            self.error = None;
            self.page = 0;
            return CommandStep::NeedPoint;
        }
        if self.action == 0 {
            if let Some(DialogValue::Table(rows)) = values.get("table") {
                if let Err(e) = self.keep_table(rows) {
                    self.error = Some(e);
                    return CommandStep::NeedPoint;
                }
            }
            if matches!(values.get("show"), Some(DialogValue::Bool(true))) {
                if let Some(DialogValue::Choice { index, .. }) = values.get("rows") {
                    self.rows_from = index.saturating_mul(TABLE_ROWS).min(self.fl().nodes().len().saturating_sub(1) / TABLE_ROWS * TABLE_ROWS);
                }
                self.error = None;
                return CommandStep::NeedPoint;
            }
        }
        match self.edit_line() {
            Ok(Some(line)) => {
                self.closed = true;
                self.error = None;
                CommandStep::Dispatch(line)
            }
            Ok(None) => {
                self.closed = true;
                CommandStep::Done
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

// ── RD_FEATGRADE ────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Default)]
struct GradeArgs {
    opts: Vec<(String, String)>,
    hex: Option<String>,
    rest: String,
    name: Option<String>,
    side: Option<GradeSide>,
    target: Option<Target>,
    surf: Option<String>,
    step: Option<f64>,
    max_dist: Option<f64>,
    infill: Option<bool>,
}

const GRADE_KEYS: &str = "NAME, SIDE, TARGET, SURF, CUT, FILL, DIST, GRADE, ELEV, DZ, SLOPE, STEP, MAXDIST, INFILL";

fn grade_args(args: &str) -> Result<GradeArgs, String> {
    let (opts, hex, rest) = split_args(args);
    let get = |k: &str| opts.iter().rev().find(|(o, _)| o == k).map(|(_, v)| v.clone());
    for (k, _) in &opts {
        if !GRADE_KEYS.split(", ").any(|x| x == k) {
            return Err(format!("Unknown option '{k}' ({GRADE_KEYS})"));
        }
    }
    let side = get("SIDE").map(|v| GradeSide::parse(&v).ok_or_else(|| format!("SIDE={v}: LEFT or RIGHT"))).transpose()?;
    let num = |k: &str| get(k).map(|v| number(k, &v)).transpose();
    let pos = |k: &str| get(k).map(|v| positive(k, &v)).transpose();
    let kind = match get("TARGET") {
        Some(t) => Some(t.to_ascii_uppercase()),
        None if get("DIST").is_some() => Some("DISTANCE".into()),
        None if get("ELEV").is_some() => Some("ELEVATION".into()),
        None if get("DZ").is_some() => Some("RELATIVE".into()),
        None if get("CUT").is_some() || get("FILL").is_some() => Some("SURFACE".into()),
        None => None,
    };
    let slope = pos("SLOPE")?.unwrap_or(2.0);
    let target = match kind.as_deref() {
        None => None,
        Some("SURFACE" | "S") => Some(Target::Surface { cut: pos("CUT")?.unwrap_or(2.0), fill: pos("FILL")?.unwrap_or(2.0) }),
        Some("DISTANCE" | "D") => Some(Target::Distance { distance: pos("DIST")?.ok_or("TARGET=DISTANCE needs DIST=<m>")?, grade: get("GRADE").map(|v| percent("GRADE", &v)).transpose()?.unwrap_or(0.0) }),
        Some("ELEVATION" | "E") => Some(Target::Elevation { elevation: num("ELEV")?.ok_or("TARGET=ELEVATION needs ELEV=<z>")?, slope }),
        Some("RELATIVE" | "R") => Some(Target::Relative { dz: num("DZ")?.ok_or("TARGET=RELATIVE needs DZ=<m>")?, slope }),
        Some(other) => return Err(format!("TARGET={other}: SURFACE, DISTANCE, ELEVATION or RELATIVE")),
    };
    // Options that don't go with the target.
    if let Some(t) = &target {
        let fits = |k: &str| match t {
            Target::Surface { .. } => matches!(k, "CUT" | "FILL"),
            Target::Distance { .. } => matches!(k, "DIST" | "GRADE"),
            Target::Elevation { .. } => matches!(k, "ELEV" | "SLOPE"),
            Target::Relative { .. } => matches!(k, "DZ" | "SLOPE"),
        };
        for k in ["CUT", "FILL", "DIST", "GRADE", "ELEV", "DZ", "SLOPE"] {
            if get(k).is_some() && !fits(k) {
                return Err(format!("{k}= doesn't go with this TARGET"));
            }
        }
    }
    Ok(GradeArgs {
        name: get("NAME").map(|n| spaced_name(&n)).transpose()?,
        side,
        target,
        surf: get("SURF"),
        step: pos("STEP")?,
        max_dist: pos("MAXDIST")?,
        infill: get("INFILL").map(|v| yes_no("INFILL", &v)).transpose()?,
        opts,
        hex,
        rest,
    })
}

/// The project's surfaces that can be a ground (not a grading's own).
fn grounds(p: &Project) -> Vec<String> {
    p.surfaces().into_iter().filter(|s| !matches!(s.definition, Definition::Grading { .. })).map(|s| s.name).collect()
}

fn print_feat_volumes(host: &mut dyn HostApi, g: &FeatGrading, v: Option<(f64, f64, f64)>) {
    match v {
        Some((cut, fill, area)) => {
            let (ac, af, net) = featgrade::adjusted(cut, fill, g.cut_factor, g.fill_factor);
            let factors = if g.cut_factor != 1.0 || g.fill_factor != 1.0 { format!(" (adjusted: cut {ac:.3} m³, fill {af:.3} m³)") } else { String::new() };
            host.push_info(&format!(
                "Civil-OCS: grading '{}' of '{}' ({} side, {}) against '{}': cut {cut:.3} m³, fill {fill:.3} m³{factors}, net {net:+.3} m³ (fill positive), over {area:.3} m².",
                g.name,
                g.feature_line,
                g.side.word(),
                g.target.text(),
                g.surface.as_deref().unwrap_or("")
            ));
        }
        None => host.push_info(&format!("Civil-OCS: grading '{}' of '{}' ({} side, {}); no ground surface, so no volumes (SURF= sets one).", g.name, g.feature_line, g.side.word(), g.target.text())),
    }
}

/// `RD_FEATGRADE <line | #handle> [NAME=] [SIDE=] [TARGET=…] …`,
/// `RD_FEATGRADE <grading> <changed options>`, `RD_FEATGRADE LIST`: see
/// docs/HELP.md. Bare, [`FeatGradeDialog`].
pub fn feat_grade(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            let lines = fline::all(&p.dir);
            if lines.is_empty() {
                return Err(format!("Project '{}' has no feature lines to grade. Make one with RD_FEATLINE.", p.name));
            }
            host.start_interactive(crate::commands::polished(Box::new(FeatGradeDialog::new(&p, lines))));
            return Ok(());
        }
        let a = grade_args(args)?;
        if a.rest.eq_ignore_ascii_case("LIST") {
            let list = featgrade::all(&p.dir);
            if list.is_empty() {
                host.push_info(&say_the_buttons(&format!("Civil-OCS: project '{}' has no feature-line gradings. Make one with RD_FEATGRADE.", p.name)));
            }
            for g in &list {
                host.push_output(&format!(
                    "  {}: '{}' {} side, {}{}, step {} m{}",
                    g.name,
                    g.feature_line,
                    g.side.word(),
                    g.target.text(),
                    g.surface.as_ref().map(|s| format!(", ground '{s}'")).unwrap_or_default(),
                    g.step,
                    if g.infill { ", infill" } else { "" }
                ));
            }
            return Ok(());
        }
        let resolve_surf = |s: &str| p.surface(s).map(|x| x.name);
        // An existing grading with changed options.
        if a.hex.is_none() && !a.rest.is_empty() {
            if let Ok(mut g) = featgrade::find(&p.dir, &a.rest) {
                if a.name.is_some() {
                    return Err("To rename a grading, delete it (RD_FEATDELETE GRADING=) and make it again.".into());
                }
                if let Some(s) = a.side {
                    g.side = s;
                }
                if let Some(t) = a.target {
                    g.target = t;
                }
                if let Some(s) = &a.surf {
                    g.surface = Some(resolve_surf(s)?);
                }
                if let Some(s) = a.step {
                    g.step = s;
                }
                if let Some(m) = a.max_dist {
                    g.max_dist = m;
                }
                if let Some(i) = a.infill {
                    g.infill = i;
                }
                if g.target.needs_surface() && g.surface.is_none() {
                    return Err("TARGET=SURFACE needs SURF=<ground surface>.".into());
                }
                featgrade::save(&p.dir, &g)?;
                host.push_undo(&undo_cmd("RD_FEATGRADE"));
                let v = draw_feat_grading(host, &p, &g)?;
                host.bump_geometry();
                host.set_dirty();
                print_feat_volumes(host, &g, v);
                return Ok(());
            }
        }
        let Some(fl) = line_target(host, &p, "RD_FEATGRADE", &opts_text(&a.opts), a.hex.clone(), &a.rest)? else {
            return Ok(());
        };
        let name = match &a.name {
            Some(n) => n.clone(),
            None => free_name(&p, "Grading"),
        };
        if featgrade::all(&p.dir).iter().any(|g| g.name.eq_ignore_ascii_case(&name)) || p.grading_stored(&name).is_ok() {
            return Err(format!("Grading '{name}' exists: RD_FEATGRADE {} <options> changes it.", name.replace(' ', "_")));
        }
        if p.surface_stored(&name).is_ok() {
            return Err(format!("There is already a surface named '{name}'; give the grading another NAME=."));
        }
        let target = a.target.unwrap_or(Target::Surface { cut: 2.0, fill: 2.0 });
        let surface = match &a.surf {
            Some(s) => Some(resolve_surf(s)?),
            None if target.needs_surface() => {
                let g = grounds(&p);
                match g.as_slice() {
                    [one] => Some(one.clone()),
                    [] => return Err(format!("Project '{}' has no surface to grade to. Make one with RD_SURFCREATE, or give TARGET=DISTANCE, ELEVATION or RELATIVE.", p.name)),
                    _ => return Err(format!("Name the ground surface: SURF=<name> ({}).", g.join(", "))),
                }
            }
            None => None,
        };
        let g = FeatGrading {
            name,
            feature_line: fl.name.clone(),
            side: a.side.unwrap_or(GradeSide::Right),
            target,
            surface,
            step: a.step.unwrap_or(civil_engine::grading::DEFAULT_STEP),
            max_dist: a.max_dist.unwrap_or(civil_engine::grading::DEFAULT_MAX_DIST),
            infill: a.infill.unwrap_or(true),
            cut_factor: 1.0,
            fill_factor: 1.0,
        };
        // Graded before anything is saved, so a refusal leaves nothing.
        let idx_ground = g.surface.as_ref().map(|s| p.surface_stored(s)).transpose()?;
        featgrade::build_on(&fl.points3d(0.05), fl.closed, &g.options(), idx_ground.as_ref().map(|s| &s.tin)).map_err(|e| format!("Feature line '{}': {e}", fl.name))?;
        featgrade::save(&p.dir, &g)?;
        host.push_undo(&undo_cmd("RD_FEATGRADE"));
        let v = draw_feat_grading(host, &p, &g)?;
        host.bump_geometry();
        host.set_dirty();
        print_feat_volumes(host, &g, v);
        Ok(())
    });
}

const TARGETS: [&str; 4] = ["To a surface (cut / fill slopes)", "To a distance at a grade", "To an elevation at a slope", "To a relative elevation at a slope"];

/// The bare `RD_FEATGRADE` dialog: page 1 the feature line, the name, the
/// side and the target; page 2 the target's values, the ground, the step
/// and the infill. OK dispatches the typed line.
struct FeatGradeDialog {
    lines: Vec<String>,
    surfaces: Vec<String>,
    line: usize,
    side: usize,
    target: usize,
    surf: usize,
    page: usize,
    name: String,
    texts: std::collections::HashMap<String, String>,
    infill: bool,
    error: Option<String>,
    closed: bool,
}

impl FeatGradeDialog {
    fn new(p: &Project, lines: Vec<FeatureLine>) -> Self {
        let mut surfaces = grounds(p);
        surfaces.insert(0, "(none)".into());
        Self {
            lines: lines.into_iter().map(|f| f.name).collect(),
            surf: usize::from(surfaces.len() > 1),
            surfaces,
            line: 0,
            side: 1,
            target: 0,
            page: 0,
            name: free_name(p, "Grading"),
            texts: Default::default(),
            infill: true,
            error: None,
            closed: false,
        }
    }

    fn text(&self, id: &str, default: &str) -> String {
        self.texts.get(id).cloned().unwrap_or_else(|| default.to_owned())
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Grade from Feature Line").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not graded: {e}"), align_h: None });
        }
        if self.page == 0 {
            return d
                .with_control(DialogControl::Choice { id: "line".into(), label: "Feature line:".into(), options: self.lines.clone(), default_index: self.line.min(self.lines.len() - 1) })
                .with_control(DialogControl::Text { id: "name".into(), label: "Grading name (blank: the next Grading <n>):".into(), default: self.text("name", &self.name) })
                .with_control(DialogControl::Choice { id: "side".into(), label: "Side (looking along the line):".into(), options: vec!["Left".into(), "Right".into()], default_index: self.side })
                .with_control(DialogControl::Choice { id: "target".into(), label: "Grading criteria:".into(), options: TARGETS.map(String::from).to_vec(), default_index: self.target })
                .submit_label("Next");
        }
        d = d.with_control(DialogControl::Choice { id: "surf".into(), label: "Ground surface (target, and volumes):".into(), options: self.surfaces.clone(), default_index: self.surf.min(self.surfaces.len() - 1) });
        d = match self.target {
            0 => d
                .with_control(DialogControl::Text { id: "cut".into(), label: "Cut slope (H:1):".into(), default: self.text("cut", "2") })
                .with_control(DialogControl::Text { id: "fill".into(), label: "Fill slope (H:1):".into(), default: self.text("fill", "2") })
                .with_control(DialogControl::Text { id: "maxdist".into(), label: "Search distance (m):".into(), default: self.text("maxdist", "100") }),
            1 => d
                .with_control(DialogControl::Text { id: "dist".into(), label: "Distance (m):".into(), default: self.text("dist", "5") })
                .with_control(DialogControl::Text { id: "grade".into(), label: "Grade (%, negative falls):".into(), default: self.text("grade", "-2") }),
            2 => d
                .with_control(DialogControl::Text { id: "elev".into(), label: "Elevation (m):".into(), default: self.text("elev", "0") })
                .with_control(DialogControl::Text { id: "slope".into(), label: "Slope (H:1):".into(), default: self.text("slope", "2") }),
            _ => d
                .with_control(DialogControl::Text { id: "dz".into(), label: "Relative elevation DZ (m):".into(), default: self.text("dz", "-1") })
                .with_control(DialogControl::Text { id: "slope".into(), label: "Slope (H:1):".into(), default: self.text("slope", "2") }),
        };
        d.with_control(DialogControl::Text { id: "step".into(), label: "Projection spacing (m):".into(), default: self.text("step", "5") })
            .with_control(DialogControl::Checkbox { id: "infill".into(), label: "Fill the area a closed line encloses (infill)".into(), default: self.infill })
            .with_control(DialogControl::Checkbox { id: "back".into(), label: "Back to the page before instead".into(), default: false })
            .submit_label("Grade")
    }

    fn line(&self) -> Result<String, String> {
        let one = |id: &str, key: &str| -> Result<String, String> {
            let t = self.text(id, "");
            if t.is_empty() || t.contains(char::is_whitespace) {
                return Err(format!("{key}: one value"));
            }
            Ok(format!("{key}={t}"))
        };
        let mut words = vec!["RD_FEATGRADE".to_owned(), carried(self.lines.get(self.line).ok_or("no feature line")?)?];
        let name = self.text("name", "");
        if !name.is_empty() {
            words.push(format!("NAME={}", carried(&name)?));
        }
        words.push(format!("SIDE={}", if self.side == 0 { "LEFT" } else { "RIGHT" }));
        if self.surf > 0 {
            words.push(format!("SURF={}", carried(&self.surfaces[self.surf.min(self.surfaces.len() - 1)])?));
        }
        match self.target {
            0 => {
                words.push("TARGET=SURFACE".into());
                words.push(one("cut", "CUT")?);
                words.push(one("fill", "FILL")?);
                words.push(one("maxdist", "MAXDIST")?);
            }
            1 => {
                words.push("TARGET=DISTANCE".into());
                words.push(one("dist", "DIST")?);
                words.push(one("grade", "GRADE")?);
            }
            2 => {
                words.push("TARGET=ELEVATION".into());
                words.push(one("elev", "ELEV")?);
                words.push(one("slope", "SLOPE")?);
            }
            _ => {
                words.push("TARGET=RELATIVE".into());
                words.push(one("dz", "DZ")?);
                words.push(one("slope", "SLOPE")?);
            }
        }
        words.push(one("step", "STEP")?);
        words.push(format!("INFILL={}", if self.infill { "yes" } else { "no" }));
        if self.target == 0 && self.surf == 0 {
            return Err("grading to a surface needs the ground surface".into());
        }
        let line = words.join(" ");
        grade_args(line.strip_prefix("RD_FEATGRADE ").unwrap_or_default())?;
        Ok(line)
    }
}

impl InteractiveCommand for FeatGradeDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_FEATGRADE  {e}. Fix the values:"),
            None => "RD_FEATGRADE  Grade from feature line:".into(),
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
        for (k, v) in &values {
            match v {
                DialogValue::Text(t) => {
                    self.texts.insert(k.clone(), t.trim().to_owned());
                }
                DialogValue::Choice { index, .. } => match k.as_str() {
                    "line" => self.line = (*index).min(self.lines.len() - 1),
                    "side" => self.side = (*index).min(1),
                    "target" => self.target = (*index).min(TARGETS.len() - 1),
                    "surf" => self.surf = (*index).min(self.surfaces.len() - 1),
                    _ => {}
                },
                DialogValue::Bool(b) if k == "infill" => self.infill = *b,
                _ => {}
            }
        }
        if self.page == 0 {
            let name = self.text("name", "");
            if !name.is_empty() {
                if let Err(e) = carried(&name) {
                    self.error = Some(e);
                    return CommandStep::NeedPoint;
                }
            }
            self.error = None;
            self.page = 1;
            return CommandStep::NeedPoint;
        }
        if matches!(values.get("back"), Some(DialogValue::Bool(true))) {
            self.error = None;
            self.page = 0;
            return CommandStep::NeedPoint;
        }
        match self.line() {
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

// ── RD_FEATVOLUME ───────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
struct VolumeArgs {
    name: String,
    cut: Option<f64>,
    fill: Option<f64>,
    balance: bool,
    max: f64,
}

fn volume_args(args: &str) -> Result<VolumeArgs, String> {
    let (opts, hex, rest) = split_args(args);
    if hex.is_some() {
        return Err("Name the grading (or *); this command takes no pick.".into());
    }
    let (name, balance) = split_flag(&rest, "BALANCE", std::iter::empty());
    let mut a = VolumeArgs { name, cut: None, fill: None, balance, max: 10.0 };
    let factor = |k: &str, v: &str| v.parse::<f64>().ok().filter(|f| f.is_finite() && *f > 0.0).ok_or_else(|| format!("{k}={v}: needs a factor above 0"));
    for (k, v) in &opts {
        match k.as_str() {
            "CUT" => a.cut = Some(factor(k, v)?),
            "FILL" => a.fill = Some(factor(k, v)?),
            "MAXDZ" => a.max = positive(k, v)?,
            _ => return Err(format!("Unknown option '{k}' (CUT, FILL, MAXDZ)")),
        }
    }
    if a.name == "*" && a.balance {
        return Err("BALANCE takes one grading, not *".into());
    }
    Ok(a)
}

/// `RD_FEATVOLUME <grading | *> [CUT=<f>] [FILL=<f>] [BALANCE] [MAXDZ=10]`:
/// see docs/HELP.md. Bare, [`FeatVolumeDialog`].
pub fn feat_volume(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let all = featgrade::all(&p.dir);
        if args.trim().is_empty() {
            if all.is_empty() {
                return Err(format!("Project '{}' has no feature-line gradings. Make one with RD_FEATGRADE.", p.name));
            }
            host.start_interactive(crate::commands::polished(Box::new(FeatVolumeDialog::new(all.into_iter().map(|g| g.name).collect()))));
            return Ok(());
        }
        let a = volume_args(args)?;
        let list = if a.name == "*" {
            all
        } else if a.name.is_empty() {
            match all.len() {
                1 => all,
                0 => return Err(format!("Project '{}' has no feature-line gradings. Make one with RD_FEATGRADE.", p.name)),
                _ => return Err(format!("Name the grading: {}.", all.iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(", "))),
            }
        } else {
            vec![featgrade::find(&p.dir, &a.name)?]
        };
        if list.is_empty() {
            return Err(format!("Project '{}' has no feature-line gradings. Make one with RD_FEATGRADE.", p.name));
        }
        // Factors given are kept with the grading (Civil 3D's grading group).
        let mut list = list;
        for g in &mut list {
            let changed = a.cut.is_some_and(|c| c != g.cut_factor) || a.fill.is_some_and(|f| f != g.fill_factor);
            g.cut_factor = a.cut.unwrap_or(g.cut_factor);
            g.fill_factor = a.fill.unwrap_or(g.fill_factor);
            if changed {
                featgrade::save(&p.dir, g)?;
            }
        }
        if a.balance {
            let g = &list[0];
            let ground = p.surface_stored(g.surface.as_deref().ok_or_else(|| format!("Grading '{}' has no ground surface to balance against (RD_FEATGRADE {} SURF=…).", g.name, g.name.replace(' ', "_")))?)?;
            let mut fl = fline::find(&p.dir, &g.feature_line)?;
            let pts = fl.points3d(0.05);
            let o = g.options();
            let idx = civil_engine::surface::TinIndex::new(&ground.tin);
            let at = |dz: f64| -> civil_engine::Result<(f64, f64)> {
                let moved: Vec<[f64; 3]> = pts.iter().map(|q| [q[0], q[1], q[2] + dz]).collect();
                let gr = featgrade::build(&moved, fl.closed, &o, &|q| idx.elevation_at(q))?;
                if let Some(w) = gr.warnings.first() {
                    return Err(civil_engine::Error(format!("at {dz:+.3} m a projection {}; the volumes would be cut short", w.text)));
                }
                let (c, f, _) = featgrade::volumes(&gr, &ground.tin);
                Ok((c, f))
            };
            let (dz, cut, fill) = featgrade::balance(&at, g.cut_factor, g.fill_factor, a.max).map_err(|e| format!("Grading '{}': {e}", g.name))?;
            fl.raise(dz, None).map_err(|e| e.to_string())?;
            fline::save(&p.dir, &fl)?;
            host.push_undo(&undo_cmd("RD_FEATVOLUME"));
            draw_feature_line(host, &fl);
            after_feature_line(host, &p, &fl.name);
            host.bump_geometry();
            host.set_dirty();
            let (ac, af, net) = featgrade::adjusted(cut, fill, g.cut_factor, g.fill_factor);
            host.push_info(&format!(
                "Civil-OCS: grading '{}' balanced: feature line '{}' moved {dz:+.3} m; cut {cut:.3} m³, fill {fill:.3} m³ (adjusted {ac:.3} / {af:.3}), net {net:+.3} m³ (fill positive).",
                g.name, fl.name
            ));
            return Ok(());
        }
        let mut csv = String::from("Grading,Feature Line,Side,Criteria,Surface,Area,Cut,Fill,CutFactor,FillFactor,AdjustedCut,AdjustedFill,Net (fill positive)\n");
        let mut total = (0.0, 0.0, 0.0, 0.0, 0.0);
        let mut written = 0;
        for g in &list {
            let v = match feat_grade_of(&p, g) {
                Ok((gr, Some(ground))) => {
                    if !gr.warnings.is_empty() {
                        host.push_output(&format!("  {}: {} didn't reach the ground, so the volume is short.", g.name, plural(gr.warnings.len(), "projection")));
                    }
                    featgrade::volumes(&gr, &ground.tin)
                }
                Ok((_, None)) => {
                    host.push_output(&say_the_buttons(&format!("  {}: no ground surface, no volumes (RD_FEATGRADE {} SURF=…).", g.name, g.name.replace(' ', "_"))));
                    continue;
                }
                Err(e) if list.len() > 1 => {
                    host.push_output(&format!("  {e}"));
                    continue;
                }
                Err(e) => return Err(e),
            };
            let (cut, fill, area) = v;
            let (ac, af, net) = featgrade::adjusted(cut, fill, g.cut_factor, g.fill_factor);
            host.push_output(&format!("  {}: over {area:.3} m²: cut {cut:.3} m³, fill {fill:.3} m³, adjusted {ac:.3} / {af:.3}, net {net:+.3} m³ (fill positive)", g.name));
            csv.push_str(&format!(
                "{},{},{},{},{},{area:.3},{cut:.3},{fill:.3},{},{},{ac:.3},{af:.3},{net:.3}\n",
                crate::sview::csv_field(&g.name),
                crate::sview::csv_field(&g.feature_line),
                g.side.word(),
                crate::sview::csv_field(&g.target.text()),
                crate::sview::csv_field(g.surface.as_deref().unwrap_or("")),
                g.cut_factor,
                g.fill_factor
            ));
            total = (total.0 + area, total.1 + cut, total.2 + fill, total.3 + ac, total.4 + af);
            written += 1;
        }
        if written == 0 {
            return Err(format!("None of the {} has volumes to report; nothing was written.", plural(list.len(), "grading")));
        }
        if list.len() > 1 {
            let (area, cut, fill, ac, af) = total;
            csv.push_str(&format!("Total,,,,,{area:.3},{cut:.3},{fill:.3},,,{ac:.3},{af:.3},{:.3}\n", af - ac));
        }
        let dir = p.dir.join("reports");
        std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        let path = dir.join(if a.name == "*" { "FeatureGradings_Volume.csv".to_owned() } else { format!("{}_FeatVolume.csv", project::file_stem(&list[0].name)) });
        civil_engine::history::write(&path, &csv).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
        let html = crate::rptout::html_beside(&path, &csv, "Feature Line Grading Volumes", &p.name)?;
        host.push_output(&format!("  HTML: {}", html.display()));
        host.push_info(&format!("Civil-OCS: volumes of {} written to {}.", plural(written, "grading"), path.display()));
        Ok(())
    });
}

/// The bare `RD_FEATVOLUME` dialog: all gradings or one, the cut and fill
/// factors, and whether to balance (one grading). OK dispatches the line.
struct FeatVolumeDialog {
    names: Vec<String>,
    /// 0: all (`*`); then `names[choice - 1]`.
    choice: usize,
    cut: String,
    fill: String,
    balance: bool,
    error: Option<String>,
    closed: bool,
}

impl FeatVolumeDialog {
    fn new(names: Vec<String>) -> Self {
        Self { names, choice: 0, cut: "1".into(), fill: "1".into(), balance: false, error: None, closed: false }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Feature Line Grading Volumes").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not run: {e}"), align_h: None });
        }
        let mut options = vec!["All gradings (*)".to_owned()];
        options.extend(self.names.iter().cloned());
        d.with_control(DialogControl::Choice { id: "grading".into(), label: "Grading:".into(), options, default_index: self.choice })
            .with_control(DialogControl::Text { id: "cut".into(), label: "Cut factor (above 0):".into(), default: self.cut.clone() })
            .with_control(DialogControl::Text { id: "fill".into(), label: "Fill factor (above 0):".into(), default: self.fill.clone() })
            .with_control(DialogControl::Checkbox { id: "balance".into(), label: "Balance: raise or lower the feature line until adjusted cut = adjusted fill".into(), default: self.balance })
            .submit_label("Compute")
    }

    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("grading") {
            self.choice = (*index).min(self.names.len());
        }
        if let Some(DialogValue::Text(t)) = values.get("cut") {
            self.cut = t.trim().to_owned();
        }
        if let Some(DialogValue::Text(t)) = values.get("fill") {
            self.fill = t.trim().to_owned();
        }
        if let Some(DialogValue::Bool(b)) = values.get("balance") {
            self.balance = *b;
        }
        let name = if self.choice == 0 { "*".to_owned() } else { carried(&self.names[self.choice - 1])? };
        if self.cut.contains(char::is_whitespace) || self.fill.contains(char::is_whitespace) {
            return Err("one factor each".into());
        }
        let line = format!("RD_FEATVOLUME {name} CUT={} FILL={}{}", self.cut, self.fill, if self.balance { " BALANCE" } else { "" });
        volume_args(line.strip_prefix("RD_FEATVOLUME ").unwrap())?;
        Ok(line)
    }
}

impl InteractiveCommand for FeatVolumeDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_FEATVOLUME  {e}. Fix the values:"),
            None => "RD_FEATVOLUME  Grading volumes:".into(),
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

// ── RD_FEATDELETE ───────────────────────────────────────────────────────

/// `RD_FEATDELETE <line>` or `RD_FEATDELETE GRADING=<name>`: see
/// docs/HELP.md. Bare, [`FeatDeleteDialog`].
pub fn feat_delete(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            let mut items: Vec<String> = fline::all(&p.dir).into_iter().map(|f| format!("Feature line: {}", f.name)).collect();
            items.extend(featgrade::all(&p.dir).into_iter().map(|g| format!("Grading: {}", g.name)));
            if items.is_empty() {
                return Err(format!("Project '{}' has no feature lines or feature-line gradings.", p.name));
            }
            // Hunt 4 (E): the gradings of each line, to refuse a graded
            // one in the dialog (the line it sent was refused after it closed).
            let grads = featgrade::all(&p.dir);
            let graded = items.iter().map(|i| i.strip_prefix("Feature line: ").map(|n| grads.iter().filter(|g| g.feature_line.eq_ignore_ascii_case(n)).map(|g| g.name.clone()).collect()).unwrap_or_default()).collect();
            host.start_interactive(crate::commands::polished(Box::new(FeatDeleteDialog { items, graded, choice: 0, error: None, closed: false })));
            return Ok(());
        }
        let (opts, hex, rest) = split_args(args);
        let mut grading = None;
        for (k, v) in &opts {
            match k.as_str() {
                "GRADING" => grading = Some(v.clone()),
                _ => return Err(format!("Unknown option '{k}' (GRADING)")),
            }
        }
        if let Some(name) = grading {
            if !rest.is_empty() || hex.is_some() {
                return Err("GRADING=<name> deletes a grading; give the line or the grading, not both.".into());
            }
            let g = featgrade::find(&p.dir, &name)?;
            let own = format!("grading '{}' (its own surface", g.name);
            let users: Vec<String> = p.core().surface_dependents(&g.name).blockers().into_iter().filter(|u| !u.starts_with(&own)).collect();
            if !users.is_empty() {
                return Err(format!("Surface '{}' is used by {}; change those first.{}", g.name, users.join(", "), polyline_section_remove_hint(&users)));
            }
            host.push_undo(&undo_cmd("RD_FEATDELETE"));
            draw::erase_tagged(host, &draw::FEAT_GRADING_LAYERS, &Tag::feat_grading(&g.name));
            draw::erase_tagged(host, &draw::SURFACE_LAYERS, &Tag::surface(&g.name));
            featgrade::delete(&p.dir, &g.name)?;
            let surf = p.core().surface_path(&g.name);
            if surf.is_file() {
                let to = featgrade::root(&p.dir).join("deleted").join(format!("{}.surface.json", project::file_stem(&g.name)));
                civil_engine::history::rename(&surf, &to).map_err(|e| format!("Cannot move {}: {e}", surf.display()))?;
            }
            host.bump_geometry();
            host.set_dirty();
            host.push_info(&format!("Civil-OCS: deleted grading '{}' and its surface (kept in featgradings/deleted/).", g.name));
            return Ok(());
        }
        let Some(fl) = line_target(host, &p, "RD_FEATDELETE", "", hex, &rest)? else {
            return Ok(());
        };
        let users: Vec<String> = featgrade::all(&p.dir).into_iter().filter(|g| g.feature_line.eq_ignore_ascii_case(&fl.name)).map(|g| g.name).collect();
        if !users.is_empty() {
            return Err(format!("Feature line '{}' is graded by {}; delete those first (RD_FEATDELETE GRADING=<name>).", fl.name, users.join(", ")));
        }
        let surfaces: Vec<String> = p
            .surfaces()
            .into_iter()
            .filter(|s| matches!(&s.definition, Definition::Points { breaklines, .. } if breaklines.iter().any(|b| b.feature_line().is_some_and(|n| n.eq_ignore_ascii_case(&fl.name)))))
            .map(|s| s.name)
            .collect();
        host.push_undo(&undo_cmd("RD_FEATDELETE"));
        fline::delete(&p.dir, &fl)?;
        draw::erase_tagged(host, &[draw::LAYER_FEAT, fl.layer_name()], &Tag::feature_line(&fl.name));
        host.bump_geometry();
        host.set_dirty();
        let kept = if surfaces.is_empty() { String::new() } else { format!(" {} {} {} it as a breakline at its last position.", one_or(surfaces.len(), "Surface", "Surfaces"), surfaces.join(", "), one_or(surfaces.len(), "keeps", "keep")) };
        host.push_info(&format!("Civil-OCS: deleted feature line '{}' (kept in featurelines/deleted/).{kept}", fl.name));
        Ok(())
    });
}

/// The bare `RD_FEATDELETE` dialog: one feature line or grading to delete.
struct FeatDeleteDialog {
    items: Vec<String>,
    /// For each item, the gradings that use it (a feature line's).
    graded: Vec<Vec<String>>,
    choice: usize,
    error: Option<String>,
    closed: bool,
}

impl FeatDeleteDialog {
    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Delete Feature Line or Grading").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not deleted: {e}"), align_h: None });
        }
        d.with_control(DialogControl::Choice { id: "item".into(), label: "Delete:".into(), options: self.items.clone(), default_index: self.choice.min(self.items.len() - 1) })
            .with_control(DialogControl::InfoText { text: "A feature line a grading uses stays until its grading is deleted: delete the grading first. The files are kept in featurelines/deleted/ and featgradings/deleted/.".into(), align_h: None })
            .submit_label("Delete")
    }

    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("item") {
            self.choice = (*index).min(self.items.len() - 1);
        }
        let item = &self.items[self.choice];
        if let Some(users) = self.graded.get(self.choice).filter(|u| !u.is_empty()) {
            let name = item.strip_prefix("Feature line: ").unwrap_or(item);
            let rows = users.iter().map(|g| format!("'Grading: {g}'")).collect::<Vec<_>>().join(", ");
            return Err(format!("'{name}' is graded by {}. Delete {} first: choose {rows} in the list", users.iter().map(|g| format!("'{g}'")).collect::<Vec<_>>().join(", "), if users.len() == 1 { "that grading" } else { "those gradings" }));
        }
        Ok(match item.strip_prefix("Grading: ") {
            Some(g) => format!("RD_FEATDELETE GRADING={}", carried(g)?),
            None => format!("RD_FEATDELETE {}", carried(item.strip_prefix("Feature line: ").unwrap_or(item))?),
        })
    }
}

impl InteractiveCommand for FeatDeleteDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_FEATDELETE  {e}:"),
            None => "RD_FEATDELETE  Delete:".into(),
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

// ── RD_FEATLIST ─────────────────────────────────────────────────────────

/// The elevation report's CSV: one row per point of each line.
pub(super) fn elevations_csv(lines: &[FeatureLine]) -> String {
    let mut csv = String::from("Feature Line,Site,Point,Kind,Station,Northing,Easting,Elevation,Grade Back (%),Grade Ahead (%),Length\n");
    for fl in lines {
        let nodes = fl.profile_nodes();
        for k in 0..fl.nodes().len() {
            let n = nodes[k];
            let back = if k > 0 { FeatureLine::grade(&nodes, k - 1, k).map(|g| format!("{:.3}", g * 100.0)).unwrap_or_default() } else { String::new() };
            let ahead = FeatureLine::grade(&nodes, k, k + 1).map(|g| format!("{:.3}", g * 100.0)).unwrap_or_default();
            let len = nodes.get(k + 1).map(|q| format!("{:.3}", q.station - n.station)).unwrap_or_default();
            let kind = match n.kind {
                NodeKind::Pi(i) => format!("PI {}", i + 1),
                NodeKind::Elev(_) => "Elevation point".into(),
            };
            csv.push_str(&format!(
                "{},{},{},{kind},{:.3},{:.3},{:.3},{:.3},{back},{ahead},{len}\n",
                crate::sview::csv_field(&fl.name),
                crate::sview::csv_field(fl.site_name()),
                k + 1,
                n.station,
                n.n,
                n.e,
                n.z
            ));
        }
    }
    csv
}

/// `RD_FEATLIST` (every feature line and grading), `RD_FEATLIST <line>`
/// (its points), `RD_FEATLIST *` (the elevation report file): see
/// docs/HELP.md.
pub fn feat_list(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let (opts, hex, rest) = split_args(args);
        if let Some((k, _)) = opts.first() {
            return Err(format!("Unknown option '{k}' (RD_FEATLIST takes a feature line's name or *)"));
        }
        let lines = fline::all(&p.dir);
        if rest.is_empty() && hex.is_none() {
            if lines.is_empty() {
                host.push_info(&say_the_buttons(&format!("Civil-OCS: project '{}' has no feature lines. Make one with RD_FEATLINE.", p.name)));
            }
            for fl in &lines {
                host.push_output(&format!("  {} (site {}): {}{}", fl.name, fl.site_name(), summary(fl), fl.source.as_ref().map(|s| format!(", from {s}")).unwrap_or_default()));
            }
            for g in featgrade::all(&p.dir) {
                host.push_output(&format!("  grading {}: '{}' {} side, {}", g.name, g.feature_line, g.side.word(), g.target.text()));
            }
            return Ok(());
        }
        if rest == "*" {
            if lines.is_empty() {
                return Err(format!("Project '{}' has no feature lines. Make one with RD_FEATLINE.", p.name));
            }
            let csv = elevations_csv(&lines);
            let dir = p.dir.join("reports");
            std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
            let path = dir.join("FeatureLines_Elevations.csv");
            civil_engine::history::write(&path, &csv).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
            let html = crate::rptout::html_beside(&path, &csv, "Feature Line Elevations", &p.name)?;
            host.push_output(&format!("  HTML: {}", html.display()));
            host.push_info(&format!("Civil-OCS: elevations of {} written to {}.", plural(lines.len(), "feature line"), path.display()));
            return Ok(());
        }
        let Some(fl) = line_target(host, &p, "RD_FEATLIST", "", hex, &rest)? else {
            return Ok(());
        };
        host.push_output(&format!("  {} (site {}): {}", fl.name, fl.site_name(), summary(&fl)));
        for line in elevations_csv(std::slice::from_ref(&fl)).lines().skip(1) {
            host.push_output(&format!("    {}", line.split_once(',').map_or(line, |(_, r)| r)));
        }
        Ok(())
    });
}

#[cfg(test)]
#[path = "featline_tests.rs"]
mod tests;
