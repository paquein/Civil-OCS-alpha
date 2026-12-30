//! `RD_SECTIONPROJECT`: Civil 3D's Project Objects to Section View.

use super::*;
use civil_engine::section_project::project;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// `RD_SECTIONPROJECT [VIEW=<group>] POINTS=<range> | GROUP=<group> |
/// ALIGN=<name>[,...] [PROFILE=<profile>] | OBJ=<handle>[,...] [ELEV=<z>]
/// [FEAT=<feature line>[,...]] [SWATH=<m>] [CLEAR]`: projects COGO points,
/// crossing alignments, feature lines (marked where they cross a sample
/// line, at their elevation there) and drawing objects onto a sample line group's section views. Each sample
/// line takes what lies in a strip `SWATH=` wide about it (half before,
/// half after; 10 m unless set) at its offset and elevation, drawn as an X
/// with a label on `C-SECT-PROJ` (see [`civil_engine::section_project`]).
/// What is projected is saved with the views (`sectionviews.json`), so
/// every redraw of them places it again. `CLEAR` removes the given points,
/// alignments or objects, or all. With nothing to project it asks for the
/// objects to pick; bare it opens [`SectProjectDialog`].
pub fn section_project(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            let views = p.section_views();
            if views.is_empty() {
                return Err("No section views. Make them with RD_SECTIONVIEWS.".into());
            }
            host.start_interactive(crate::commands::polished(Box::new(SectProjectDialog::new(views, p.alignments().into_iter().filter_map(|d| d.name).collect(), alignment_profiles(&p), p.points()?))));
            return Ok(());
        }
        let SectArgs { view, clear, group, range, aligns, profile, objs, feats, swath, elev } = sect_args(args)?;
        let mut views = p.section_views();
        let i = find_section_views(&views, &view)?;
        let mut v = views[i].clone();
        let label = format!("section views of '{}/{}'", v.alignment, v.group);
        let nothing = group.is_none() && range.is_none() && aligns.is_empty() && feats.is_empty() && objs.as_ref().is_none_or(|o| o.is_empty());
        if !clear && nothing && swath.is_none() && elev.is_none() {
            host.start_interactive(crate::commands::polished(Box::new(PickSectObjects::new(format!("VIEW={}", view_token(&v)), label))));
            return Ok(());
        }
        let a = load(host, &v.alignment)?;
        let g = p
            .sample_groups(&v.alignment)
            .into_iter()
            .find(|g| g.name.eq_ignore_ascii_case(&v.group))
            .ok_or_else(|| format!("The sample line group '{}' of '{}' is gone.", v.group, v.alignment))?;
        let lines = g.lines(&a).map_err(|e| e.to_string())?;
        if let Some(s) = swath {
            v.swath = Some(s);
        }
        if let Some(z) = elev {
            v.elev = Some(z);
        }
        let width = crate::sproj::swath(&v);
        // How a new source fares on the group's lines: placed somewhere,
        // reached only without an elevation, or near no line.
        let fate = |s: &civil_engine::section_project::ProjSource| {
            let hits: Vec<_> = lines.iter().map(|l| project(l, width, s)).collect();
            (hits.iter().any(|h| !h.marks.is_empty()), hits.iter().any(|h| h.no_z > 0))
        };
        let store = p.points()?;
        let chosen: Option<Vec<u32>> = match (&group, &range) {
            (Some(g), _) => Some(store.select(Some(g)).map_err(|e| e.to_string())?.iter().map(|q| q.number).collect()),
            (_, Some(r)) => Some(r.iter().copied().filter(|n| store.get(*n).is_some()).collect()),
            _ => None,
        };
        let mut notes = Vec::new();
        if clear {
            let (before, crossed, had, feat_had) = (v.points.len(), v.crossings.len(), v.objects.len(), v.featurelines.len());
            if chosen.is_none() && aligns.is_empty() && objs.is_none() && feats.is_empty() {
                v.points.clear();
                v.crossings.clear();
                v.objects.clear();
                v.featurelines.clear();
            } else {
                v.featurelines.retain(|f| !feats.iter().any(|n| find_named(std::slice::from_ref(f), n).is_some()));
                if let Some(c) = &chosen {
                    v.points.retain(|n| !c.contains(n));
                }
                v.crossings.retain(|c| !aligns.iter().any(|n| find_named(std::slice::from_ref(&c.alignment), n).is_some()));
                match &objs {
                    Some(o) if o.is_empty() => v.objects.clear(),
                    Some(o) => v.objects.retain(|h| !o.contains(h)),
                    None => {}
                }
            }
            notes.push(format!("removed {}, {}, {} and {}", plural(before - v.points.len(), "point"), plural(crossed - v.crossings.len(), "crossing alignment"), plural(had - v.objects.len(), "object"), plural(feat_had - v.featurelines.len(), "feature line")));
        } else {
            for n in &feats {
                let fl = civil_engine::featureline::find(&p.dir, n)?;
                let src = crate::sproj::featureline_line(&fl);
                let crossings = lines.iter().filter(|l| { let h = project(l, width, &src); h.marks.len() + h.no_z > 0 }).count();
                v.featurelines.retain(|k| !k.eq_ignore_ascii_case(&fl.name));
                if crossings == 0 {
                    notes.push(format!("feature line {} crosses no sample line, skipped", fl.name));
                    continue;
                }
                notes.push(format!("feature line {} crosses {crossings_sample_line}", fl.name, crossings_sample_line = plural(crossings, "sample line")));
                v.featurelines.push(fl.name.clone());
            }
            for n in &aligns {
                let d = p.alignment(n)?;
                let n = d.name.clone().unwrap_or_else(|| n.clone());
                if n.eq_ignore_ascii_case(&v.alignment) {
                    return Err(format!("'{n}' is the views' own alignment."));
                }
                let mark = match &profile {
                    Some(pn) => {
                        let prs = p.profiles(&n);
                        let names: Vec<&str> = prs.iter().map(|q| q.name.as_str()).collect();
                        let k = find_named(&names, pn).ok_or_else(|| format!("Alignment '{n}' has no profile '{pn}'."))?;
                        Some(prs[k].name.clone())
                    }
                    None => None,
                };
                let c = crate::pview::CrossingRef { alignment: n.clone(), profile: mark.clone() };
                let src = crate::sproj::crossing_source(&p, &c).ok_or_else(|| format!("Alignment '{n}' can't be read."))?;
                // Sample lines it crosses (one crossing it twice counts once).
                let crossings = lines.iter().filter(|l| { let h = project(l, width, &src); h.marks.len() + h.no_z > 0 }).count();
                v.crossings.retain(|k| !k.alignment.eq_ignore_ascii_case(&n));
                if crossings == 0 {
                    notes.push(format!("{n} crosses no sample line, skipped"));
                    continue;
                }
                let mut note = format!("{n} crosses {crossings_sample_line}", crossings_sample_line = plural(crossings, "sample line"));
                if mark.is_none() {
                    note += " (no PROFILE=, so no elevation: give its profile to place it)";
                }
                notes.push(note);
                v.crossings.push(c);
            }
            if let Some(list) = &objs {
                let hs: Vec<Handle> = list.iter().map(|h| Handle::from(u64::from_str_radix(h, 16).unwrap_or_default())).collect();
                let (mut placed, mut far, mut no_z) = (0, 0, 0);
                for (h, e) in list.iter().zip(host.entities_batch(&hs)?) {
                    let e = e.ok_or_else(|| format!("Object {h} is not in the drawing."))?;
                    let src = crate::sproj::object_source(&e, v.elev).ok_or_else(|| format!("Object {h} can't be projected. Pick points, lines, polylines, 3D polylines or blocks."))?;
                    match fate(&src) {
                        (true, _) => placed += 1,
                        (false, true) => no_z += 1,
                        (false, false) => {
                            far += 1;
                            continue;
                        }
                    }
                    if !v.objects.contains(h) {
                        v.objects.push(h.clone());
                    }
                }
                let mut note = format!("projected {placed_object}", placed_object = plural(placed, "object"));
                if no_z > 0 {
                    note += &format!("; {} kept without an elevation (give ELEV=)", plural(no_z, "2D object"));
                }
                if far > 0 {
                    note += &format!("; skipped {far} near no sample line");
                }
                notes.push(note);
            }
            if let Some(chosen) = &chosen {
                if chosen.is_empty() {
                    return Err("No such points in the project.".into());
                }
                let keys = p.desc_keys();
                let (mut placed, mut far, mut no_z) = (0, 0, 0);
                for q in chosen.iter().filter_map(|n| store.get(*n)) {
                    let src = civil_engine::section_project::ProjSource::Point {
                        at: civil_engine::Point::new(q.northing, q.easting),
                        z: q.elevation,
                        label: civil_engine::points::shown_description(&keys, &q.desc),
                    };
                    match fate(&src) {
                        (true, _) => {
                            placed += 1;
                            v.points.push(q.number);
                        }
                        (false, true) => no_z += 1,
                        (false, false) => far += 1,
                    }
                }
                v.points.sort_unstable();
                v.points.dedup();
                let mut note = format!("projected {placed_point}", placed_point = plural(placed, "point"));
                let skipped = [(far, "near no sample line"), (no_z, "without an elevation")];
                let skipped: Vec<String> = skipped.iter().filter(|(n, _)| *n > 0).map(|(n, why)| format!("{n} {why}")).collect();
                if !skipped.is_empty() {
                    note += &format!("; skipped {}", skipped.join(", "));
                }
                notes.push(note);
            }
            if nothing {
                notes.push(format!("swath {width} m{}", v.elev.map(|z| format!(", 2D objects at elevation {z}")).unwrap_or_default()));
            }
        }
        views[i] = v.clone();
        p.save_section_views(&views)?;
        host.push_undo(&undo_cmd("RD_SECTIONPROJECT"));
        let (_, _, counts) = super::corridor::draw_group_counted(host, &p, &a, &g)?;
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!(
            "Civil-OCS: {label}: {}; {}, {}, {} and {} in all; {}.",
            notes.join("; "),
            plural(v.points.len(), "point"),
            plural(v.crossings.len(), "crossing alignment"),
            plural(v.objects.len(), "object"),
            plural(v.featurelines.len(), "feature line"),
            counts.text()
        ));
        Ok(())
    });
}

/// Every profile as (alignment, profile name).
fn alignment_profiles(p: &Project) -> Vec<(String, String)> {
    p.alignments().into_iter().filter_map(|d| d.name).flat_map(|a| p.profiles(&a).into_iter().map(move |f| (a.clone(), f.name))).collect()
}

/// `<alignment>/<group>` as the typed line carries it (`VIEW=`).
fn view_token(v: &crate::sview::SectionViews) -> String {
    format!("{}/{}", v.alignment, v.group).replace(' ', "_")
}

/// The section view group `name` finds: `<alignment>/<group>`, or the
/// sample line group's name alone when only one alignment has views of a
/// group so named (`_` for spaces, case ignored); with no name, the only
/// group of views.
fn find_section_views(views: &[crate::sview::SectionViews], name: &str) -> Result<usize, String> {
    if views.is_empty() {
        return Err("No section views. Make them with RD_SECTIONVIEWS.".into());
    }
    let full: Vec<String> = views.iter().map(|v| format!("{}/{}", v.alignment, v.group)).collect();
    let list = full.join(", ");
    if name.is_empty() {
        return match views.len() {
            1 => Ok(0),
            _ => Err(format!("Name the section views with VIEW=<alignment>/<group> or VIEW=<group> ({list}).")),
        };
    }
    if let Some(i) = find_named(&full, name) {
        return Ok(i);
    }
    let groups: Vec<&str> = views.iter().map(|v| v.group.as_str()).collect();
    let i = find_named(&groups, name).ok_or_else(|| format!("No section views named '{name}' ({list})."))?;
    if views.iter().filter(|v| v.group.eq_ignore_ascii_case(&views[i].group)).count() > 1 {
        return Err(format!("Several alignments have section views of '{}': give VIEW=<alignment>/<group> ({list}).", views[i].group));
    }
    Ok(i)
}

/// `RD_SECTIONPROJECT`'s arguments as the typed form reads them.
#[derive(Debug, Default, PartialEq)]
struct SectArgs {
    /// VIEW= (or the words) as typed.
    view: String,
    clear: bool,
    group: Option<String>,
    range: Option<Vec<u32>>,
    aligns: Vec<String>,
    profile: Option<String>,
    /// OBJ=, as upper-case hex handles without repeats.
    objs: Option<Vec<String>>,
    /// FEAT=, feature line names as typed.
    feats: Vec<String>,
    swath: Option<f64>,
    elev: Option<f64>,
}

fn sect_args(args: &str) -> Result<SectArgs, String> {
    let (opts, hex, rest) = split_args(args);
    if let Some(h) = hex {
        return Err(format!("'#{h}': give the objects as OBJ=<handle>,…"));
    }
    let mut words: Vec<&str> = rest.split_whitespace().collect();
    let clear = words.iter().position(|w| w.eq_ignore_ascii_case("CLEAR")).map(|i| words.remove(i)).is_some();
    let mut out = SectArgs { view: words.join(" "), clear, ..Default::default() };
    for (k, x) in &opts {
        match k.as_str() {
            "VIEW" => out.view = x.clone(),
            "GROUP" => out.group = Some(x.clone()),
            "POINTS" => out.range = Some(civil_engine::points::parse_range(x).map_err(|e| e.to_string())?),
            "ALIGN" => out.aligns = x.split(',').map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()).collect(),
            "PROFILE" => out.profile = Some(x.clone()),
            "OBJ" => {
                let mut list: Vec<String> = Vec::new();
                for h in x.split(',').map(|h| h.trim().trim_start_matches('#')).filter(|h| !h.is_empty()) {
                    let h = format!("{:X}", u64::from_str_radix(h, 16).map_err(|_| format!("bad handle '{h}'"))?);
                    if !list.contains(&h) {
                        list.push(h);
                    }
                }
                out.objs = Some(list);
            }
            "FEAT" => out.feats = x.split(',').map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()).collect(),
            "SWATH" => out.swath = Some(x.parse::<f64>().ok().filter(|s| s.is_finite() && *s > 0.0).ok_or_else(|| format!("SWATH={x}: needs a positive width in metres"))?),
            "ELEV" => out.elev = Some(x.parse::<f64>().ok().filter(|z| z.is_finite()).ok_or_else(|| format!("ELEV={x}: needs an elevation"))?),
            _ => return Err(format!("Unknown option '{k}' (VIEW, POINTS, GROUP, ALIGN, PROFILE, OBJ, FEAT, ELEV, SWATH)")),
        }
    }
    if out.group.is_some() && out.range.is_some() {
        return Err("Give POINTS= or GROUP=, not both.".into());
    }
    if out.profile.is_some() && (out.aligns.is_empty() || out.clear) {
        return Err("PROFILE= goes with ALIGN= (the crossing alignments' profile giving their elevation).".into());
    }
    if out.clear && (out.swath.is_some() || out.elev.is_some()) {
        return Err("SWATH= and ELEV= don't go with CLEAR.".into());
    }
    Ok(out)
}

/// Pick drawing objects to project; Enter projects them with one `OBJ=`
/// line.
struct PickSectObjects {
    /// `VIEW=<alignment>/<group>`.
    target: String,
    label: String,
    picked: Vec<Handle>,
}

impl PickSectObjects {
    fn new(target: String, label: String) -> Self {
        Self { target, label, picked: Vec::new() }
    }
}

impl InteractiveCommand for PickSectObjects {
    fn prompt(&self) -> String {
        format!(
            "RD_SECTIONPROJECT  {}: select points, lines, polylines, 3D polylines or blocks to project ({} picked), Enter to project them:",
            self.label,
            self.picked.len()
        )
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
        let hs: Vec<String> = self.picked.iter().map(|h| format!("{:X}", u64::from(*h))).collect();
        CommandStep::Dispatch(line(&["RD_SECTIONPROJECT", &format!("OBJ={}", hs.join(",")), &self.target]))
    }
}

/// What the [`SectProjectDialog`] projects.
#[derive(Debug, Clone, Copy, PartialEq)]
enum SectWhat {
    Pick,
    Points,
    Group,
    Align,
    Clear,
}

impl SectWhat {
    const ALL: [Self; 5] = [Self::Pick, Self::Points, Self::Group, Self::Align, Self::Clear];
    fn label(self) -> &'static str {
        match self {
            Self::Pick => "Pick objects (points, lines, polylines, blocks)",
            Self::Points => "Point numbers (typed below)",
            Self::Group => "A point group (chosen below)",
            Self::Align => "Crossing alignments (typed below)",
            Self::Clear => "Remove everything projected",
        }
    }
}

/// The bare `RD_SECTIONPROJECT` dialog: the section view group, what to
/// project (picked objects, point numbers, a point group, crossing
/// alignments with the profile giving their elevation, or CLEAR), one
/// value, and the swath and 2D elevation. OK builds the typed line, reads
/// it back through [`sect_args`] and dispatches it; with Pick objects it
/// keeps the line and takes the picks itself ([`PickSectObjects`]), so the
/// dispatch comes once, at their Enter. A refusal reopens it with the
/// message and the values as given; Cancel changes nothing.
struct SectProjectDialog {
    views: Vec<crate::sview::SectionViews>,
    aligns: Vec<String>,
    /// Every profile as (alignment, profile name).
    profiles: Vec<(String, String)>,
    /// Distinct profile names, offered for PROFILE=.
    names: Vec<String>,
    store: civil_engine::points::PointStore,
    view: usize,
    what: SectWhat,
    value: String,
    /// 0 is none, then `names[profile - 1]`.
    profile: usize,
    swath: String,
    elev: String,
    error: Option<String>,
    closed: bool,
    then: Option<PickSectObjects>,
}

impl SectProjectDialog {
    fn new(views: Vec<crate::sview::SectionViews>, aligns: Vec<String>, profiles: Vec<(String, String)>, store: civil_engine::points::PointStore) -> Self {
        let mut names: Vec<String> = Vec::new();
        for (_, f) in &profiles {
            if !names.iter().any(|n| n.eq_ignore_ascii_case(f)) {
                names.push(f.clone());
            }
        }
        let swath = views.first().map(|v| crate::sproj::swath(v).to_string()).unwrap_or_default();
        let elev = views.first().and_then(|v| v.elev).map(|z| z.to_string()).unwrap_or_default();
        Self { views, aligns, profiles, names, store, view: 0, what: SectWhat::Pick, value: String::new(), profile: 0, swath, elev, error: None, closed: false, then: None }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Project Objects to Section Views").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let groups = if self.store.groups.is_empty() { "none".to_owned() } else { self.store.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(", ") };
        let now = self
            .views
            .iter()
            .map(|v| format!("{}/{}: {}, {}, {}", v.alignment, v.group, plural(v.points.len(), "point"), plural(v.crossings.len(), "crossing alignment"), plural(v.objects.len(), "object")))
            .collect::<Vec<_>>()
            .join("; ");
        d.with_control(DialogControl::InfoText {
            text: format!(
                "Projects onto each section view what lies within the swath of its sample line (half before, half after): points at their elevation, \
                 lines and polylines where they cross it, crossing alignments at their profile's elevation. They are saved with the views and redrawn with them. \
                 The project has {}; groups: {groups}. Projected now: {now}.",
                plural(self.store.points.len(), "point")
            ),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "view".into(), label: "Section views:".into(), options: self.views.iter().map(|v| format!("{}/{}", v.alignment, v.group)).collect(), default_index: self.view })
        .with_control(DialogControl::Choice {
            id: "what".into(),
            label: "Project:".into(),
            options: SectWhat::ALL.iter().map(|m| m.label().to_owned()).collect(),
            default_index: SectWhat::ALL.iter().position(|m| *m == self.what).unwrap_or(0),
        })
        .with_control(DialogControl::Text { id: "value".into(), label: "Point numbers (10-20,25) or alignments (A, B):".into(), default: if self.what == SectWhat::Group { String::new() } else { self.value.clone() } })
        .with_control(super::group_pick::one_control("Point group", &super::group_pick::names(&self.store), if self.what == SectWhat::Group { &self.value } else { "" }))
        .with_control(DialogControl::Choice {
            id: "profile".into(),
            label: "Crossing alignments' profile:".into(),
            options: std::iter::once("None".to_owned()).chain(self.names.iter().cloned()).collect(),
            default_index: self.profile,
        })
        .with_control(DialogControl::Text { id: "swath".into(), label: "Swath width (m):".into(), default: self.swath.clone() })
        .with_control(DialogControl::Text { id: "elev".into(), label: "Elevation of 2D lines (blank: skip them):".into(), default: self.elev.clone() })
        .submit_label("Project")
    }

    /// Keep the submitted values, then the typed line OK runs (its object
    /// pick still to come with Pick objects), or why it is refused.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("view") {
            if *index < self.views.len() {
                self.view = *index;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("what") {
            if let Some(m) = SectWhat::ALL.get(*index) {
                self.what = *m;
            }
        }
        for (id, field) in [("value", &mut self.value), ("swath", &mut self.swath), ("elev", &mut self.elev)] {
            if let Some(DialogValue::Text(t)) = values.get(id) {
                *field = t.trim().to_owned();
            }
        }
        // The group comes from its list (U5); a dialog answered without
        // the list gives it in the value, as before.
        if self.what == SectWhat::Group {
            if let Some(g) = super::group_pick::one_read(&super::group_pick::names(&self.store), values) {
                self.value = g;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("profile") {
            if *index <= self.names.len() {
                self.profile = *index;
            }
        }
        let v = &self.views[self.view];
        let token = view_token(v);
        if carried_token(&format!("{}/{}", v.alignment, v.group)).is_none() {
            return Err(format!("'{}/{}': the typed line can't carry this name in VIEW= (single spaces between words; no = or #)", v.alignment, v.group));
        }
        let profile = (self.profile > 0).then(|| self.names[self.profile - 1].as_str());
        if profile.is_some() && self.what != SectWhat::Align {
            return Err("a profile goes with crossing alignments only; set it to None".into());
        }
        let mut line = format!("RD_SECTIONPROJECT VIEW={token}");
        match self.what {
            SectWhat::Pick | SectWhat::Clear if !self.value.is_empty() => {
                return Err(format!("'{}' is not used with {}; clear the value box, or choose point numbers, a point group or crossing alignments.", self.value, if self.what == SectWhat::Pick { "Pick objects" } else { "Remove everything projected" }));
            }
            SectWhat::Pick => {}
            SectWhat::Clear => line += " CLEAR",
            SectWhat::Points => {
                let r = self.value.split(',').map(|part| part.split('-').map(str::trim).collect::<Vec<_>>().join("-")).collect::<Vec<_>>().join(",");
                if r.is_empty() {
                    return Err("Give the point numbers, such as 10-20,25.".into());
                }
                if r.contains(char::is_whitespace) {
                    return Err(format!("POINTS={}: numbers need a comma or - between them", self.value));
                }
                let nums = civil_engine::points::parse_range(&r).map_err(|e| format!("POINTS={r}: {e}"))?;
                if !nums.iter().any(|n| self.store.get(*n).is_some()) {
                    return Err(format!("POINTS={r}: no such points in the project"));
                }
                line += &format!(" POINTS={r}");
            }
            SectWhat::Group => {
                let g = self.value.as_str();
                if g.is_empty() {
                    return Err("Give the point group's name (* for every point).".into());
                }
                if g == "*" {
                    line += " GROUP=*";
                } else {
                    let Some(stored) = self.store.group(g) else {
                        return Err(format!("No point group named '{g}' (groups: {})", self.store.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(", ")));
                    };
                    let Some(t) = carried_token(&stored.name) else {
                        return Err(format!("'{}': the typed line can't carry this group's name in GROUP= (single spaces between words; no = or #)", stored.name));
                    };
                    line += &format!(" GROUP={t}");
                }
            }
            SectWhat::Align => {
                let mut aligns: Vec<&String> = Vec::new();
                for n in self.value.split(',').map(str::trim).filter(|n| !n.is_empty()) {
                    let Some(a) = self.aligns.iter().find(|a| a.eq_ignore_ascii_case(n)) else {
                        return Err(format!("No alignment named '{n}'"));
                    };
                    if a.eq_ignore_ascii_case(&v.alignment) {
                        return Err(format!("'{a}' is the views' own alignment"));
                    }
                    if carried_token(a).filter(|_| !a.contains(',')).is_none() {
                        return Err(format!("'{a}': the typed line can't carry this alignment's name in ALIGN= (single spaces between words; no =, # or ,)"));
                    }
                    if let Some(f) = profile {
                        if !self.profiles.iter().any(|(x, g)| x == a && g.eq_ignore_ascii_case(f)) {
                            return Err(format!("Alignment '{a}' has no profile '{f}'"));
                        }
                    }
                    if !aligns.contains(&a) {
                        aligns.push(a);
                    }
                }
                if aligns.is_empty() {
                    return Err("Give the crossing alignments, such as Main Road, Ramp.".into());
                }
                line += &format!(" ALIGN={}", aligns.iter().map(|a| a.replace(' ', "_")).collect::<Vec<_>>().join(","));
                if let Some(f) = profile {
                    let Some(t) = carried_token(f) else {
                        return Err(format!("'{f}': the typed line can't carry this profile's name in PROFILE= (single spaces between words; no = or #)"));
                    };
                    line += &format!(" PROFILE={t}");
                }
            }
        }
        if self.what != SectWhat::Clear {
            // The swath rides only when changed from the views' own.
            if !self.swath.is_empty() && crate::sproj::swath(&self.views[self.view]).to_string() != self.swath {
                line += &format!(" SWATH={}", self.swath);
            }
            if !self.elev.is_empty() {
                line += &format!(" ELEV={}", self.elev);
            }
        }
        // The typed form's own reading of the line OK would run.
        let read = sect_args(line.strip_prefix("RD_SECTIONPROJECT ").unwrap()).map_err(|e| e.trim_end_matches('.').to_owned())?;
        if find_section_views(&self.views, &read.view) != Ok(self.view) {
            return Err(format!("the typed line '{line}' would name other section views"));
        }
        Ok(line)
    }
}

impl InteractiveCommand for SectProjectDialog {
    fn prompt(&self) -> String {
        if let Some(t) = &self.then {
            return t.prompt();
        }
        match &self.error {
            Some(e) => format!("RD_SECTIONPROJECT  {e}. Fix the values:"),
            None => "RD_SECTIONPROJECT  Project objects to section views:".into(),
        }
    }
    fn needs_object_pick(&self) -> bool {
        self.then.as_ref().is_some_and(|t| t.needs_object_pick())
    }
    fn on_object_pick(&mut self, handle: Handle, pt: [f64; 3]) -> CommandStep {
        match self.then.as_mut() {
            Some(t) => t.on_object_pick(handle, pt),
            None => CommandStep::NeedPoint,
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// At the object picks, the typed form's Enter (project the picks
    /// once, or end with none); while the dialog is open it keeps it.
    fn on_enter(&mut self) -> CommandStep {
        match self.then.as_mut() {
            Some(t) => {
                let step = t.on_enter();
                if matches!(step, CommandStep::Dispatch(_)) {
                    self.then = None;
                }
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
                if self.what == SectWhat::Pick {
                    // The picks are taken here: a dispatched line's Enter
                    // would cancel a pick it started. The swath and
                    // elevation ride on the line their Enter dispatches.
                    let v = &self.views[self.view];
                    let rest = line.strip_prefix("RD_SECTIONPROJECT ").unwrap_or_default().to_owned();
                    self.then = Some(PickSectObjects::new(rest, format!("section views of '{}/{}'", v.alignment, v.group)));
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

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::common::testutil::dispatched;
    use civil_engine::points::{CogoPoint, PointStore};

    fn views() -> Vec<crate::sview::SectionViews> {
        vec![crate::sview::SectionViews::new("Main Road", "SL 1", [0.0, 0.0]), crate::sview::SectionViews::new("Ramp", "SL 1", [0.0, 0.0]), crate::sview::SectionViews::new("Ramp", "Other", [0.0, 0.0])]
    }

    #[test]
    fn views_are_found_by_alignment_and_group_or_a_unique_group() {
        let vs = views();
        assert_eq!(find_section_views(&vs, "Main_Road/SL_1"), Ok(0));
        assert_eq!(find_section_views(&vs, "ramp/sl 1"), Ok(1));
        assert_eq!(find_section_views(&vs, "Other"), Ok(2));
        assert!(find_section_views(&vs, "SL_1").unwrap_err().contains("Several alignments"));
        assert!(find_section_views(&vs, "").unwrap_err().contains("Name the section views"));
        assert_eq!(find_section_views(&vs[..1], ""), Ok(0));
        assert!(find_section_views(&vs, "Nope").unwrap_err().contains("No section views named"));
    }

    #[test]
    fn typed_arguments() {
        let a = sect_args("VIEW=Ramp/Other OBJ=#1a,1A,2b ELEV=3.5 SWATH=6").unwrap();
        assert_eq!((a.view.as_str(), a.objs.unwrap(), a.elev, a.swath), ("Ramp/Other", vec!["1A".to_string(), "2B".to_string()], Some(3.5), Some(6.0)));
        assert!(sect_args("SWATH=0").is_err());
        assert!(sect_args("PROFILE=FG").is_err());
        assert!(sect_args("POINTS=1 GROUP=A").is_err());
        assert!(sect_args("CLEAR SWATH=3").is_err());
        assert!(sect_args("FOO=1").unwrap_err().contains("Unknown option"));
        assert!(sect_args("Ramp/Other CLEAR").unwrap().clear);
    }

    fn dialog() -> SectProjectDialog {
        let pt = |number| CogoPoint { number, name: None, northing: 0.0, easting: 0.0, elevation: Some(1.0), desc: String::new(), layer: None };
        let store = PointStore { points: vec![pt(1), pt(2)], ..Default::default() };
        SectProjectDialog::new(views(), vec!["Main Road".into(), "Ramp".into()], vec![("Ramp".into(), "FG".into())], store)
    }

    fn submit(d: &mut SectProjectDialog, view: usize, what: SectWhat, value: &str, profile: usize, swath: &str, elev: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("view".to_string(), DialogValue::Choice { index: view, text: String::new() }),
            ("what".to_string(), DialogValue::Choice { index: SectWhat::ALL.iter().position(|w| *w == what).unwrap(), text: String::new() }),
            ("value".to_string(), DialogValue::Text(value.into())),
            ("profile".to_string(), DialogValue::Choice { index: profile, text: String::new() }),
            ("swath".to_string(), DialogValue::Text(swath.into())),
            ("elev".to_string(), DialogValue::Text(elev.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    #[test]
    fn dialog_dispatches_the_typed_line() {
        let cases = [
            (0, SectWhat::Points, "1 - 2", 0, "10", "", "RD_SECTIONPROJECT VIEW=Main_Road/SL_1 POINTS=1-2"),
            (0, SectWhat::Group, "*", 0, "6", "", "RD_SECTIONPROJECT VIEW=Main_Road/SL_1 GROUP=* SWATH=6"),
            (0, SectWhat::Align, "ramp", 1, "10", "", "RD_SECTIONPROJECT VIEW=Main_Road/SL_1 ALIGN=Ramp PROFILE=FG"),
            (2, SectWhat::Clear, "", 0, "10", "", "RD_SECTIONPROJECT VIEW=Ramp/Other CLEAR"),
        ];
        for (view, what, value, profile, swath, elev, want) in cases {
            let mut d = dialog();
            assert_eq!(dispatched(submit(&mut d, view, what, value, profile, swath, elev)), want);
        }
        // Refused, reopened with the message.
        for (view, what, value, profile) in [(0, SectWhat::Points, "9", 0), (0, SectWhat::Align, "Main Road", 0), (0, SectWhat::Points, "1", 1), (0, SectWhat::Pick, "1", 0)] {
            let mut d = dialog();
            assert!(matches!(submit(&mut d, view, what, value, profile, "10", ""), CommandStep::NeedPoint));
            assert!(d.error.is_some() && d.modal_dialog().is_some());
        }
    }

    /// Pick objects: the dialog takes the picks itself and dispatches once
    /// at their Enter, with the swath and elevation on the line.
    #[test]
    fn dialog_pick_keeps_the_line_for_the_picks() {
        let mut d = dialog();
        assert!(matches!(submit(&mut d, 1, SectWhat::Pick, "", 0, "10", "2.5"), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none() && d.needs_object_pick());
        d.on_object_pick(Handle::from(0x2A), [0.0; 3]);
        d.on_object_pick(Handle::from(0xB1), [0.0; 3]);
        assert_eq!(dispatched(d.on_enter()), "RD_SECTIONPROJECT OBJ=2A,B1 VIEW=Ramp/SL_1 ELEV=2.5");
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }
}
