//! Profile and profile view commands.

use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::codec::entities::Text;

/// The stored views `redraw_views` would try (all, or the given alignment's
/// and those with profiles superimposed from it).
fn all_views_to_redraw(p: &Project, alignment: Option<&str>) -> Vec<crate::pview::ProfileView> {
    // With an alignment: its views, and those of alignments with profiles
    // superimposed from it (rebuilt when it or its profiles change).
    let mut aligns: Vec<String> = alignment.map(|a| vec![a.to_owned()]).unwrap_or_default();
    if let Some(a) = alignment {
        for ad in p.alignments() {
            let Some(n) = ad.name else { continue };
            if p.profiles(&n).iter().any(|pr| pr.superimposed_of.as_ref().is_some_and(|l| l.alignment.eq_ignore_ascii_case(a))) {
                aligns.push(n);
            }
        }
    }
    // The stored file as it is, undrawable views included: the command
    // says whether there was nothing stored or nothing it could redraw.
    let views: Vec<crate::pview::ProfileView> = civil_engine::damaged::read_or_default(&p.dir.join("profileviews.json"));
    views.into_iter().filter(|v| alignment.is_none() || aligns.iter().any(|a| v.alignment.eq_ignore_ascii_case(a))).collect()
}

fn views_to_redraw(p: &Project, alignment: Option<&str>) -> Vec<crate::pview::ProfileView> {
    all_views_to_redraw(p, alignment).into_iter().filter(|v| v.drawable()).collect()
}

/// Redraw every profile view of `alignment` (all views if `None`).
pub(super) fn redraw_views(host: &mut dyn HostApi, p: &Project, alignment: Option<&str>) -> Result<usize, String> {
    let views = views_to_redraw(p, alignment);
    if views.is_empty() {
        return Ok(0);
    }
    let views: Vec<&crate::pview::ProfileView> = views.iter().collect();
    Ok(redraw_view_list(host, p, &views))
}

/// Redraw the profile views already drawn here of the alignments `names`
/// (case-insensitively). A view not drawn is left undrawn (it is not created
/// here), and one that fails is reported while the rest still draw. Returns
/// how many were redrawn.
pub(super) fn any_drawn_views(host: &dyn HostApi, p: &Project, names: &[String]) -> bool {
    p.profile_views().iter().any(|v| names.iter().any(|n| n.eq_ignore_ascii_case(&v.alignment)) && view_drawn(host, &v.name))
}

pub(super) fn redraw_drawn_views(host: &mut dyn HostApi, p: &Project, names: &[String]) -> usize {
    let views: Vec<crate::pview::ProfileView> = p
        .profile_views()
        .into_iter()
        .filter(|v| names.iter().any(|n| n.eq_ignore_ascii_case(&v.alignment)) && view_drawn(host, &v.name))
        .collect();
    let views: Vec<&crate::pview::ProfileView> = views.iter().collect();
    redraw_view_list(host, p, &views)
}

/// For each drawn profile view of network `name`'s own alignment that
/// shows nothing of it: `nothing of it falls in profile view '<view>'
/// (<why, and how far>)`. A redraw of those views is counted like any
/// other, so without this the result line reads as if the network were
/// drawn there (hunt 3).
pub(super) fn network_out_of_view(host: &dyn HostApi, p: &Project, name: &str, net: &civil_engine::hydraulics::pipenet::PipeNetwork) -> Vec<String> {
    if net.alignment.trim().is_empty() {
        return Vec::new();
    }
    let Ok(Ok(a)) = p.alignment(&net.alignment).map(|d| Alignment::new(&d)) else { return Vec::new() };
    let profiles = p.profiles(&net.alignment);
    let set = p.label_set_for(&net.alignment);
    let drawn = (name.to_owned(), net.clone(), None);
    p.profile_views()
        .iter()
        .filter(|v| v.alignment.eq_ignore_ascii_case(&net.alignment) && view_drawn(host, &v.name))
        .filter_map(|v| {
            let v = &*scaled_view(v, &set);
            let shown = v.shown(&profiles);
            let f = crate::pview::Frame::new(&a, &shown, v);
            let sta = |s: f64| draw::format_station(a.internal_to_station(s), 2);
            crate::pipedraw::out_of_view(v, &f, &a, &drawn, v.text_height_or(set.text_height), &sta).map(|why| format!("nothing of it falls in profile view '{}' ({why})", v.name))
        })
        .collect()
}

/// The texts a redraw of `views` must lay its labels around: the drawn texts
/// of the other profile views, except the old texts of the views being
/// redrawn themselves. Their drawing is about to be replaced, so avoiding it
/// would thin labels against what is going away — and a second run would
/// then differ from the first. Plan labels and other drawing texts are not
/// profile labels' concern (#2461).
fn texts_outside(host: &mut dyn HostApi, views: &[&crate::pview::ProfileView]) -> Vec<Text> {
    let in_scope = |t: &Tag| t.kind == "PVIEW" && views.iter().any(|v| t.name.eq_ignore_ascii_case(&v.name));
    profile_layer_texts(host)
        .into_iter()
        .filter(|t| {
            let tag = t
                .common
                .extended_data
                .get_record(draw::XDATA_APP)
                .and_then(Tag::from_record)
                // A test host keeps records outside the entity; the host
                // answers for it (the read is cached per entity).
                .or_else(|| Tag::read(host, t.common.handle));
            // Pipe network plan labels share the C-<kind>-LABL layers
            // with the views' pipe labels (U1); the plan's are not the
            // profile labels' concern either.
            !tag.is_some_and(|tag| in_scope(&tag) || tag.kind == crate::pipedraw::TAG_KIND)
        })
        .collect()
}

/// The texts drawn on profile layers: what a profile view's labels keep
/// clear of. Other commands' texts (plan labels, tables) do not thin them.
pub(super) fn profile_layer_texts(host: &mut dyn HostApi) -> Vec<Text> {
    crate::plabel::texts_on_layers(host, &crate::pview::PROFILE_LAYERS)
}

/// The texts a built view draws (its own and its profiles').
pub(super) fn view_texts(drawing: &ViewDrawing) -> Vec<Text> {
    drawing
        .view
        .iter()
        .chain(drawing.profiles.iter().flat_map(|(_, entities)| entities.iter()))
        .filter_map(|e| match e {
            EntityType::Text(t) => Some(t.clone()),
            _ => None,
        })
        .collect()
}

/// Redraw these views in their given order: each lays its labels around the
/// drawing's other texts and around the views redrawn before it, so no view's
/// labels land on another's (#2461). One view that cannot be drawn is
/// reported and keeps its old drawing; the rest still draw.
pub(super) fn redraw_view_list(host: &mut dyn HostApi, p: &Project, views: &[&crate::pview::ProfileView]) -> usize {
    draw::ensure_layers(host);
    let mut avoid = texts_outside(host, views);
    let mut redrawn = 0;
    for &v in views {
        let built = (|| {
            let set = p.label_set_for(&v.alignment);
            let a = Alignment::new(&p.alignment(&v.alignment)?).map_err(|e| e.to_string())?;
            let profiles = p.profiles(&v.alignment);
            Ok::<_, String>(build_view(host, p, v, &a, &profiles, &set, &avoid))
        })();
        match built {
            Ok(drawing) => {
                avoid.extend(view_texts(&drawing));
                erase_profile_view(host, &v.name);
                add_view(host, &v.name, drawing);
                redrawn += 1;
            }
            Err(e) => host.push_output(&format!("  Profile view '{}' not redrawn: {e}", v.name)),
        }
    }
    redrawn
}

/// Draw (or redraw) one profile view.
pub(super) fn draw_profile_view(host: &mut dyn HostApi, p: &Project, v: &crate::pview::ProfileView) -> Result<(), String> {
    draw::ensure_layers(host);
    let set = p.label_set_for(&v.alignment);
    // `p` is the project every caller works on (project::current); reading
    // the alignment from it, not from the host again, keeps the view drawn
    // from the same data as the rest of the command (and is testable).
    let a = Alignment::new(&p.alignment(&v.alignment)?).map_err(|e| e.to_string())?;
    let profiles = p.profiles(&v.alignment);
    erase_profile_view(host, &v.name);
    // Its old labels are gone, so they do not count; the other views' texts
    // do.
    let avoid = profile_layer_texts(host);
    let drawing = build_view(host, p, v, &a, &profiles, &set, &avoid);
    add_view(host, &v.name, drawing);
    Ok(())
}

/// Erase what a profile view drew: its own `PVIEW` entities and every
/// `PROFILE` line tagged as drawn by it, whatever profile that line names
/// (so a profile renamed or gone since the view was drawn leaves nothing
/// behind).
pub(super) fn erase_profile_view(host: &mut dyn HostApi, view: &str) -> usize {
    draw::erase_tagged(host, &crate::pview::PROFILE_LAYERS, &Tag::profile_view(view))
        + draw::erase_owned(host, &crate::pview::PROFILE_LAYERS, "PROFILE", view)
}

/// Add a view's entities with their tags: its own with the view's `PVIEW`
/// tag, each profile's lines with a `PROFILE` tag naming that profile (so a
/// click on a line shows the profile in Civil Properties).
pub(super) fn add_view(host: &mut dyn HostApi, view: &str, drawing: ViewDrawing) -> usize {
    let mut n = draw::add_tagged(host, drawing.view, &Tag::profile_view(view));
    for (profile, entities) in drawing.profiles {
        n += draw::add_tagged(host, entities, &Tag::profile(view, &profile));
    }
    n
}

/// A view's entities split by the tag they take: everything the view itself
/// draws, and each profile's lines (which carry that profile's name).
pub struct ViewDrawing {
    pub view: Vec<EntityType>,
    /// `(profile name, its clipped polylines)`, in the alignment's order.
    pub profiles: Vec<(String, Vec<EntityType>)>,
}

impl ViewDrawing {
    /// All of them in one list, for measurements that don't care which tag
    /// an entity takes (a view's extent, a test's comparison).
    pub fn flatten(self) -> Vec<EntityType> {
        let mut out = self.view;
        for (_, mut entities) in self.profiles {
            out.append(&mut entities);
        }
        out
    }
}

/// A view's grid, profiles and labels, the design check markers of its
/// design profiles (when the alignment has design speeds or the project a
/// maximum grade) and the spec check issue markers of the profiles
/// `RD_PROFSPECCHECK` checked.
pub(super) fn profile_view_drawing(
    p: &Project,
    v: &crate::pview::ProfileView,
    a: &Alignment,
    profiles: &[civil_engine::profile::ProfileData],
    set: &draw::LabelSet,
    avoid: &[Text],
) -> ViewDrawing {
    // The view's own text height (`RD_PROFVIEWSTYLE TEXT=`) covers its
    // labels, bands and projections too; the label scale multiplies it.
    let v = &*scaled_view(v, set);
    // Only the profiles the view shows (`PROFILES=`): their lines, labels,
    // bands, hatch, check and issue markers, and the frame's height.
    let profiles = &*v.shown(profiles);
    let h = v.text_height_or(set.text_height);
    let f = crate::pview::Frame::new(a, profiles, v);
    let fmt = set.station_format;
    let mut view = crate::pview::entities_without_profiles(v, a, profiles, set.major_station, fmt, h, &f, avoid);
    view.extend(crate::plabel::labels(v, a, profiles, &p.profile_label_set(), fmt, h, avoid));
    view.extend(crate::plabel::band(v, a, profiles, set.major_station, fmt, h, avoid));
    let max_grade = p.criteria().max_grade;
    if !a.design_speeds.is_empty() || max_grade.is_some() {
        let failures: Vec<(String, Vec<_>)> = profiles
            .iter()
            .filter(|pr| pr.source == civil_engine::profile::Source::Layout && pr.superimposed_of.is_none())
            .filter_map(|pr| civil_engine::profile_design::check_profile(a, &pr.pvis, max_grade).ok().map(|f| (pr.name.clone(), f)))
            .collect();
        view.extend(crate::pview::check_markers(v, a, profiles, &failures, h));
    }
    // RD_PROFSPECCHECK's numbered issue markers, from the stored checks.
    let issues = p.profile_issues(&v.alignment);
    if !issues.is_empty() {
        view.extend(crate::pissue::issue_markers(v, a, profiles, &issues, h));
    }
    if !v.points.is_empty() {
        let (proj, _) = view_projection(p, v, a, profiles, &v.points);
        view.extend(crate::pview::projection_entities(v, &f, &proj.placed, h));
    }
    if !v.crossings.is_empty() {
        let marks: Vec<_> = v.crossings.iter().filter_map(|c| view_crossing(p, a, &f, c).ok()).flat_map(|(m, _)| m).collect();
        view.extend(crate::pview::crossing_entities(v, &f, &marks, h));
    }
    // RD_RIVERRUN's water surface, energy grade and critical WS lines.
    let rivers = crate::rivdraw::results_on(p, &v.alignment);
    if !rivers.is_empty() {
        view.extend(crate::rivdraw::profile_view_entities(v, &f, a, &rivers, h));
    }
    // RD_PIPENET's networks on this alignment: pipes, structures, HGL,
    // EGL; other networks' pipes crossing it as ellipses (U1).
    let nets = crate::pipedraw::networks_on(p, &v.alignment);
    let others = crate::pipedraw::networks_off(p, &v.alignment);
    if !nets.is_empty() || !others.is_empty() {
        view.extend(crate::pipedraw::profile_view_entities(v, &f, a, &nets, &others, h));
    }
    // RD_CONFLICTS's markers when its alignment is this view's (U3).
    if let Some(set) = civil_engine::hydraulics::interference::load_conflicts(&p.dir).filter(|s| crate::confdraw::shows_on(s, &v.alignment)) {
        view.extend(crate::confdraw::profile_view_entities(v, &f, a, &set, h));
    }
    let profiles = profiles
        .iter()
        .map(|pr| (pr.name.clone(), crate::pview::profile_entities(&f, v, pr)))
        .filter(|(_, entities)| !entities.is_empty())
        .collect();
    ViewDrawing { view, profiles }
}

/// A view's entities (profile_view_drawing) flattened into one list, for
/// tests that compare whole views.
#[cfg(test)]
pub(super) fn profile_view_entities(p: &Project, v: &crate::pview::ProfileView, a: &Alignment, profiles: &[civil_engine::profile::ProfileData], set: &draw::LabelSet) -> Vec<EntityType> {
    profile_view_drawing(p, v, a, profiles, set, &[]).flatten()
}

/// A view's entities (profile_view_drawing) and the drawing objects
/// projected onto it, looked up in the drawing now. Its labels keep clear
/// of the other profile views' texts.
pub(super) fn view_entities(host: &mut dyn HostApi, p: &Project, v: &crate::pview::ProfileView, a: &Alignment, profiles: &[civil_engine::profile::ProfileData], set: &draw::LabelSet) -> ViewDrawing {
    let avoid = profile_layer_texts(host);
    build_view(host, p, v, a, profiles, set, &avoid)
}

/// [`view_entities`] with the texts the view's labels must keep clear of
/// given by the caller, so a command redrawing several views lays each out
/// around the ones drawn before it.
pub(super) fn build_view(host: &dyn HostApi, p: &Project, v: &crate::pview::ProfileView, a: &Alignment, profiles: &[civil_engine::profile::ProfileData], set: &draw::LabelSet, avoid: &[Text]) -> ViewDrawing {
    let objects = if v.objects.is_empty() { Vec::new() } else { view_objects(host, &v.objects).0 };
    view_entities_with_objects(p, v, a, profiles, set, objects, avoid)
}

/// [`profile_view_drawing`] plus the drawing objects `objects` projected
/// onto the view (the objects `v.objects` names that are still in the
/// drawing). The shared drawing code of `RD_PROFILEDRAW` and the
/// version-history redraw.
fn view_entities_with_objects(
    p: &Project,
    v: &crate::pview::ProfileView,
    a: &Alignment,
    profiles: &[civil_engine::profile::ProfileData],
    set: &draw::LabelSet,
    objects: Vec<crate::pview::ProjObject>,
    avoid: &[Text],
) -> ViewDrawing {
    let mut drawing = profile_view_drawing(p, v, a, profiles, set, avoid);
    let mut objects = objects;
    objects.extend(crate::pview::featureline_objects(&p.dir, &v.featurelines).0);
    if !objects.is_empty() {
        let v = &*scaled_view(v, set);
        let f = crate::pview::Frame::new(a, profiles, v);
        drawing.view.extend(crate::pview::object_entities(v, &f, &crate::pview::project_objects(a, &f, &objects), v.text_height_or(set.text_height)));
    }
    drawing
}

/// `v` with its own `TEXT=` height multiplied by the label scale `set` was
/// scaled by, so an explicit view height grows with every other label.
/// Unchanged (not copied) when it has none or the scale is 1.
fn scaled_view<'a>(v: &'a crate::pview::ProfileView, set: &draw::LabelSet) -> std::borrow::Cow<'a, crate::pview::ProfileView> {
    match v.text_height {
        Some(h) if set.label_scale != 1.0 => {
            let mut v = v.clone();
            v.text_height = Some(set.label_height(h));
            std::borrow::Cow::Owned(v)
        }
        _ => std::borrow::Cow::Borrowed(v),
    }
}

/// A drawn view's entities for the version-history redraw, its projected
/// drawing objects being `found` (one entry per handle in `v.objects`,
/// `None` for one no longer in the drawing). Reads the alignment and the
/// profiles from `p`, like `RD_PROFILEDRAW`.
pub(crate) fn view_entities_from(p: &Project, v: &crate::pview::ProfileView, found: &[Option<EntityType>]) -> Result<ViewDrawing, String> {
    // The version-history redraw takes the view from its own snapshot, which
    // `Project::profile_views` never checked: a bad grid step would loop
    // forever drawing it, so it is skipped with a reason.
    if !v.drawable() {
        return Err("its name, origin, grid or vertical scale is not usable (a damaged view); not drawn".into());
    }
    let data = p.alignment_stored(&v.alignment)?;
    let a = Alignment::new(&data).map_err(|e| e.to_string())?;
    let profiles = p.profiles(&v.alignment);
    let set = p.label_set_for(&v.alignment);
    let objects: Vec<_> = found.iter().flatten().filter_map(crate::pview::ProjObject::from_entity).collect();
    Ok(view_entities_with_objects(p, v, &a, &profiles, &set, objects, &[]))
}

/// The objects with these handles (hex) in the drawing, and how many are
/// gone or no longer a 3D polyline or block (skipped).
fn view_objects(host: &dyn HostApi, handles: &[String]) -> (Vec<crate::pview::ProjObject>, usize) {
    let hs: Vec<Handle> = handles.iter().filter_map(|h| u64::from_str_radix(h, 16).ok()).map(Handle::from).collect();
    let found = host.entities_batch(&hs).unwrap_or_default();
    let objects: Vec<_> = found.iter().flatten().filter_map(crate::pview::ProjObject::from_entity).collect();
    let missing = handles.len() - objects.len();
    (objects, missing)
}

/// Where `c`'s alignment crosses the view's alignment `a` inside frame `f`,
/// and how many crossings fall outside it. Refused when the alignment or
/// its marked profile is not in the project (a redraw then skips it).
fn view_crossing(p: &Project, a: &Alignment, f: &crate::pview::Frame, c: &crate::pview::CrossingRef) -> Result<(Vec<crate::pview::CrossMark>, usize), String> {
    let other = Alignment::new(&p.alignment_stored(&c.alignment)?).map_err(|e| e.to_string())?;
    let profiles = p.profiles(&c.alignment);
    let profile = match &c.profile {
        Some(n) => Some(profiles.iter().find(|q| q.name.eq_ignore_ascii_case(n)).ok_or_else(|| format!("Alignment '{}' has no profile '{n}'.", c.alignment))?),
        None => None,
    };
    // The mark shows a station on the crossing alignment, in its format.
    crate::pview::cross_marks(a, f, &other, &c.alignment, p.label_set_for(&c.alignment).station_format, profile).map_err(|e| e.to_string())
}

/// The points `numbers` projected onto `v` (those still in the project),
/// and how many of `numbers` are no longer points.
fn view_projection(p: &Project, v: &crate::pview::ProfileView, a: &Alignment, profiles: &[civil_engine::profile::ProfileData], numbers: &[u32]) -> (crate::pview::Projection, usize) {
    let store = p.points().unwrap_or_default();
    let keys = p.desc_keys();
    let pts: Vec<_> = numbers.iter().filter_map(|n| store.get(*n)).collect();
    let gone = numbers.len() - pts.len();
    let f = crate::pview::Frame::new(a, profiles, v);
    (crate::pview::project_points(a, &f, pts, |q| civil_engine::points::shown_description(&keys, &q.desc)), gone)
}

/// The views projecting any of `numbers` (every view with projected points
/// when `None`).
pub(super) fn views_projecting(views: &[crate::pview::ProfileView], numbers: Option<&[u32]>) -> Vec<crate::pview::ProfileView> {
    views.iter().filter(|v| !v.points.is_empty() && numbers.is_none_or(|ns| v.points.iter().any(|n| ns.contains(n)))).cloned().collect()
}

/// Rewrite each view's projected numbers through `map` (`None` drops the
/// number); the views that changed, with their new lists.
pub(super) fn remap_view_points(views: &mut [crate::pview::ProfileView], map: impl Fn(u32) -> Option<u32>) -> Vec<crate::pview::ProfileView> {
    let mut changed = Vec::new();
    for v in views.iter_mut() {
        let mut new: Vec<u32> = v.points.iter().filter_map(|n| map(*n)).collect();
        new.sort_unstable();
        new.dedup();
        if new != v.points {
            v.points = new;
            changed.push(v.clone());
        }
    }
    changed
}

/// Whether profile view `name` is drawn in this drawing.
pub(super) fn view_drawn(host: &dyn HostApi, name: &str) -> bool {
    let mut handles = Vec::new();
    host.document_reader().for_each_entity(&mut |e| {
        if crate::pview::PROFILE_LAYERS.contains(&e.layer_name) {
            handles.push(e.handle);
        }
    });
    let tag = Tag::profile_view(name);
    handles.into_iter().any(|h| Tag::read(host, h).is_some_and(|t| t.kind == tag.kind && t.name.eq_ignore_ascii_case(&tag.name)))
}

/// After points changed (inside the command's undo group), redraw the
/// profile views and section views drawn here that project them.
/// `numbers` are the changed points (`None`: any, e.g. a description key
/// change); `map` renumbers or drops (deletes) saved numbers first, and
/// saves the views it changes.
pub(super) fn refresh_point_views(host: &mut dyn HostApi, p: &Project, numbers: Option<&[u32]>, map: Option<&dyn Fn(u32) -> Option<u32>>) {
    refresh_point_sections(host, p, numbers, map);
    let mut views = p.profile_views();
    let mut todo = views_projecting(&views, numbers);
    if let Some(map) = map {
        let remapped = remap_view_points(&mut views, map);
        if !remapped.is_empty() {
            if let Err(e) = p.save_profile_views(&views) {
                host.push_output(&format!("  Profile views not updated: {e}"));
                return;
            }
        }
        // Redraw from the saved lists (a view emptied by deletes too).
        let mut names: Vec<String> = todo.iter().map(|v| v.name.clone()).collect();
        names.extend(remapped.iter().map(|v| v.name.clone()));
        todo = views.iter().filter(|v| names.iter().any(|n| n.eq_ignore_ascii_case(&v.name))).cloned().collect();
    }
    todo.retain(|v| view_drawn(host, &v.name));
    let mut redrawn = Vec::new();
    for v in &todo {
        match draw_profile_view(host, p, v) {
            Ok(()) => redrawn.push(v.name.clone()),
            Err(e) => host.push_output(&format!("  Profile view '{}' not redrawn: {e}", v.name)),
        }
    }
    if !redrawn.is_empty() {
        host.bump_geometry();
        host.push_output(&format!("  {} {} redrawn with {} projected points.", one_or(redrawn.len(), "Profile view", "Profile views"), redrawn.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", "), one_or(redrawn.len(), "its", "their")));
    }
}

/// [`refresh_point_views`] for the section view groups projecting points
/// (`RD_SECTIONPROJECT`): their saved numbers renumbered or dropped through
/// `map`, then the groups whose views are drawn here redrawn (the views
/// only; the plan sample lines don't show points).
fn refresh_point_sections(host: &mut dyn HostApi, p: &Project, numbers: Option<&[u32]>, map: Option<&dyn Fn(u32) -> Option<u32>>) {
    let mut views = p.section_views();
    let touches = |v: &crate::sview::SectionViews| !v.points.is_empty() && numbers.is_none_or(|ns| v.points.iter().any(|n| ns.contains(n)));
    let mut todo: Vec<(String, String)> = views.iter().filter(|v| touches(v)).map(|v| (v.alignment.clone(), v.group.clone())).collect();
    if let Some(map) = map {
        let mut changed = false;
        for v in views.iter_mut() {
            let mut new: Vec<u32> = v.points.iter().filter_map(|n| map(*n)).collect();
            new.sort_unstable();
            new.dedup();
            if new != v.points {
                v.points = new;
                changed = true;
                if !todo.iter().any(|(a, g)| a.eq_ignore_ascii_case(&v.alignment) && g.eq_ignore_ascii_case(&v.group)) {
                    todo.push((v.alignment.clone(), v.group.clone()));
                }
            }
        }
        if changed {
            if let Err(e) = p.save_section_views(&views) {
                host.push_output(&format!("  Section views not updated: {e}"));
                return;
            }
        }
    }
    let mut redrawn = Vec::new();
    for (alignment, group) in todo {
        if draw::count_tagged(host, &crate::sview::SECTION_LAYERS, &Tag::section_views(&alignment, &group)) == 0 {
            continue;
        }
        let Some(g) = p.sample_groups(&alignment).into_iter().find(|g| g.name.eq_ignore_ascii_case(&group)) else { continue };
        let a = match load(host, &alignment) {
            Ok(a) => a,
            Err(e) => {
                host.push_output(&format!("  Section views of '{alignment}/{group}' not redrawn: {e}"));
                continue;
            }
        };
        match super::corridor::redraw_group(host, p, &a, &g, false, true) {
            Ok(()) => redrawn.push(format!("'{alignment}/{group}'")),
            Err(e) => host.push_output(&format!("  Section views of '{alignment}/{group}' not redrawn: {e}")),
        }
    }
    if !redrawn.is_empty() {
        host.bump_geometry();
        host.push_output(&format!("  Section views of {} redrawn with their projected points.", redrawn.join(", ")));
    }
}

/// The report files in `dir` written from corridors on the changed surface:
/// exactly `<corridor>_<group>_Volumes.csv` and `<alignment>_<group>_Sections.csv`
/// for each corridor's alignment's sample line groups (`corridors` is
/// `(corridor, alignment, group names)`). Only names that exist are returned.
/// They are exports of a run; a surface change leaves them as they were.
fn stale_report_files(dir: &std::path::Path, corridors: &[(&str, &str, Vec<String>)]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (c, a, groups) in corridors {
        for g in groups {
            for name in [
                format!("{}_{}_Volumes.csv", project::file_stem(c), project::file_stem(g)),
                format!("{}_{}_Sections.csv", project::file_stem(a), project::file_stem(g)),
            ] {
                if dir.join(&name).is_file() && !out.contains(&name) {
                    out.push(name);
                }
            }
        }
    }
    out.sort();
    out
}

/// Resample the surface profiles made from `s` (Civil 3D keeps them
/// dynamic) and redraw their views, rebuild the gradings and corridors on
/// it, and redraw the section views; then one line says what was updated.
pub(super) fn refresh_surface_profiles(host: &mut dyn HostApi, p: &Project, s: &civil_engine::surface::SurfaceData) {
    let mut sum = civil_engine::update::Summary::default();
    refresh_surface_profiles_into(host, p, s, &mut sum);
    super::rebuild::push_summary(host, &sum);
}

/// [`refresh_surface_profiles`], recording what it did in `sum` for the
/// caller's own line. The corridors on the surface follow the one update
/// model: every one is marked out of date, those set to rebuild after a
/// save are rebuilt here, the rest stay marked and are listed as out of date.
pub(super) fn refresh_surface_profiles_into(host: &mut dyn HostApi, p: &Project, s: &civil_engine::surface::SurfaceData, sum: &mut civil_engine::update::Summary) {
    use civil_engine::profile::{ProfileData, Source};
    use civil_engine::update::Kind;
    // Gradings to this surface follow it (a grading's own surface is never a ground).
    for g in p.gradings().into_iter().filter(|g| g.surface.eq_ignore_ascii_case(&s.name)) {
        match draw_grading(host, p, &g) {
            Ok((cut, fill, _)) => {
                host.push_output(&format!("  Grading '{}' regraded: cut {cut:.3} m³, fill {fill:.3} m³.", g.name));
                sum.updated(Kind::Grading, &g.name);
            }
            Err(e) => sum.failed(Kind::Grading, &g.name, e),
        }
    }
    // Feature-line gradings to this surface follow it too.
    for g in civil_engine::featgrade::all(&p.dir).into_iter().filter(|g| g.surface.as_ref().is_some_and(|n| n.eq_ignore_ascii_case(&s.name))) {
        match super::featline::draw_feat_grading(host, p, &g) {
            Ok(_) => sum.updated(Kind::Grading, &g.name),
            Err(e) => sum.failed(Kind::Grading, &g.name, e),
        }
    }
    let targeting: Vec<_> = p.corridors().into_iter().filter(|c| c.surface.as_ref().is_some_and(|n| n.eq_ignore_ascii_case(&s.name))).collect();
    let names: Vec<String> = targeting.iter().map(|c| c.name.clone()).collect();
    let split = civil_engine::update::corridors_after(&p.dir, &names, &format!("Surface '{}' was rebuilt", s.name));
    for (n, why) in split.waiting {
        sum.out_of_date(Kind::Corridor, n, why);
    }
    let rebuild: Vec<_> = targeting.iter().filter(|c| split.rebuild.iter().any(|n| n.eq_ignore_ascii_case(&c.name))).cloned().collect();
    for c in &rebuild {
        match draw_corridor(host, p, c) {
            Ok((_, _, surfaces)) => sum.updated(Kind::Corridor, super::rebuild::corridor_label(&c.name, surfaces)),
            Err(e) => {
                let _ = civil_engine::corridor_state::mark_out_of_date(&p.dir, &c.name, &format!("Rebuild failed: {e}"));
                sum.failed(Kind::Corridor, &c.name, e);
            }
        }
    }
    let old_reports = stale_report_files(&p.dir.join("reports"), &targeting.iter().map(|c| (c.name.as_str(), c.alignment.as_str(), p.sample_groups(&c.alignment).into_iter().map(|g| g.name).collect::<Vec<_>>())).collect::<Vec<_>>());
    if !old_reports.is_empty() {
        host.push_output(&say_the_buttons(&format!(
            "  Still describe the ground before this change (run RD_SECTIONREPORT and RD_VOLUMES again): {}.",
            old_reports.join(", ")
        )));
    }
    for ad in p.alignments() {
        let Some(name) = ad.name.clone() else { continue };
        let mut changed = false;
        for old in p.profiles(&name) {
            let Source::Surface { surface, offset } = &old.source else { continue };
            if !surface.eq_ignore_ascii_case(&s.name) {
                continue;
            }
            let Ok(a) = Alignment::new(&ad) else { continue };
            match civil_engine::surface::sample_alignment(&a, &s.tin, *offset)
                .map_err(|e| e.to_string())
                .and_then(|runs| ProfileData::from_runs(&old.name, &name, old.source.clone(), &runs).map_err(|e| e.to_string()))
            {
                Ok(mut n) => {
                    n.desc = old.desc.clone();
                    match p.save_profile(&n) {
                        Ok(_) => {
                            changed = true;
                            sum.updated(Kind::Profile, format!("{} ({name})", old.name));
                        }
                        Err(e) => sum.failed(Kind::Profile, format!("{} ({name})", old.name), e),
                    }
                }
                Err(e) => sum.failed(Kind::Profile, format!("{} ({name})", old.name), e),
            }
        }
        refresh_sections_into(host, p, Some(&name), sum);
        if changed {
            match redraw_views(host, p, Some(&name)) {
                Ok(n) if n > 0 => {
                    for v in views_to_redraw(p, Some(&name)) {
                        sum.updated(Kind::ProfileView, v.name.clone());
                    }
                }
                Ok(_) => {}
                Err(e) => sum.failed(Kind::ProfileView, format!("of {name}"), e),
            }
        }
    }
}

/// `RD_PROFILESURF [alignment] [SURF=<name>] [OFFSET=<m>] [NAME=<name>]
/// [AT=<x>:<y>]`: the profile of a surface along an alignment (Civil 3D's
/// Create Profile from Surface), sampled at every triangle edge crossing;
/// OFFSET is to the right (negative: left). It follows the surface when the
/// surface changes. `AT=` also draws a profile view of the alignment with
/// its lower-left corner there (B10c: the dialog's tick, one command for
/// the workflow's step 6), as `RD_PROFILEVIEW AT=` does.
pub fn profile_surf(host: &mut dyn HostApi, args: &str) {
    use civil_engine::profile::{ProfileData, Source};
    report(host, |host| {
        let (mut opts, hex, name) = split_args(args);
        let at = opts.iter().position(|(k, _)| k == "AT").map(|i| opts.remove(i).1);
        if let Some(at) = &at {
            let corner = at.split_once(':').filter(|(x, y)| [x, y].iter().all(|t| t.parse::<f64>().is_ok_and(f64::is_finite)));
            corner.ok_or_else(|| format!("AT={at}: the profile view's corner is written AT=<x>:<y>"))?;
        }
        let p = project::current(host)?;
        if args.trim().is_empty() {
            // Bare: the dialog (no alignments or surfaces: today's path).
            let aligns: Vec<String> = p.alignments().iter().filter_map(|d| Alignment::new(d).ok()?.name).collect();
            let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
            if !aligns.is_empty() && !surfaces.is_empty() {
                let all: Vec<_> = aligns.iter().flat_map(|a| p.profiles(a).into_iter().map(move |pr| (pr, a.clone()))).collect();
                let samples = all
                    .iter()
                    .filter_map(|(pr, a)| match &pr.source {
                        Source::Surface { surface, offset } => Some((pr.name.clone(), a.clone(), surface.clone(), *offset)),
                        Source::Layout => None,
                    })
                    .collect();
                let profiles = all.into_iter().map(|(pr, a)| (pr.name, a)).collect();
                // The tick starts on for a road that has no view yet. The
                // dialog itself opens on the selected (else the working)
                // alignment, so the tick and the suggested name are that
                // road's from the start.
                let views = p.profile_views();
                let viewed = aligns.iter().map(|a| views.iter().any(|v| v.alignment.eq_ignore_ascii_case(a))).collect();
                let on = super::dialog_rules::selection().alignment;
                host.start_interactive(crate::commands::polished(Box::new(SurfProfileDialog::new(aligns, surfaces, profiles).with_samples(samples).with_views(viewed, on.as_deref()))));
                return Ok(());
            }
        }
        let alignment = match (hex, name.is_empty()) {
            (Some(h), _) => picked_alignment(host, &h)?,
            (None, false) => name,
            (None, true) => {
                let at = at.map(|at| format!("AT={at}")).unwrap_or_default();
                PickAlignment { command: "RD_PROFILESURF", args: format!("{} {at}", opts_text(&opts)).trim().to_owned() }.start(host);
                return Ok(());
            }
        };
        let (mut surf, mut offset, mut pname) = (None, 0.0, None);
        // `VIEW=OFF`: the dialog's view tick was off (see `SurfProfileDialog`).
        let mut view_off = false;
        for (k, v) in &opts {
            match k.as_str() {
                "VIEW" if v.eq_ignore_ascii_case("OFF") => view_off = true,
                // `VIEW=ON` is today's behaviour: read, so the pair is whole.
                "VIEW" if v.eq_ignore_ascii_case("ON") => {}
                "VIEW" => return Err(format!("VIEW={v}: only VIEW=OFF is read (no profile view wanted; the result then says so)")),
                "SURF" | "SURFACE" => surf = Some(v.clone()),
                "OFFSET" => offset = surf_offset(v)?,
                "NAME" => pname = Some(v.replace('_', " ")),
                _ => return Err(format!("Unknown option '{k}' (SURF, OFFSET, NAME, AT, VIEW)")),
            }
        }
        let s = match surf {
            Some(n) => p.surface(&n)?,
            None => {
                let mut list = p.surfaces();
                match list.len() {
                    0 => return Err(Need::Surface.line()),
                    1 => list.remove(0),
                    _ => return Err(format!("Name the surface: SURF=<name> ({})", list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", "))),
                }
            }
        };
        let a = load(host, &alignment)?;
        let alignment = a.name.clone().unwrap_or(alignment);
        let runs = civil_engine::surface::sample_alignment(&a, &s.tin, offset).map_err(|e| e.to_string())?;
        let pname = p.profile_name(&alignment, &pname.unwrap_or_else(|| surf_profile_name(&s.name, offset)));
        let prof = ProfileData::from_runs(&pname, &alignment, Source::Surface { surface: s.name.clone(), offset }, &runs).map_err(|e| e.to_string())?;
        let replaced = p.save_profile(&prof)?;
        host.push_undo(&undo_cmd("RD_PROFILESURF"));
        let views = redraw_views(host, &p, Some(&alignment))?;
        host.bump_geometry();
        host.set_dirty();
        let (lo, hi) = prof.pvis.iter().fold((f64::MAX, f64::MIN), |(l, h), q| (l.min(q.elevation), h.max(q.elevation)));
        let gaps = if prof.gaps.is_empty() { String::new() } else { format!(", {} off the surface", plural(prof.gaps.len(), "gap")) };
        host.push_info(&format!(
            "Civil-OCS: {} profile '{pname}' of '{alignment}' from surface '{}': {} points, elevation {lo:.3} to {hi:.3}{gaps}.",
            if replaced { "updated" } else { "created" },
            s.name,
            prof.pvis.len()
        ));
        // B10c: the view in the same command, at the corner picked after
        // the dialog. The profile is saved by now, so the view shows it;
        // the view says its own result and the step after it.
        if let Some(at) = at {
            profile_view(host, &format!("AT={at} {alignment}"));
            return Ok(());
        }
        // The dialog's tick was off and nothing shows the profile: said,
        // so a click on the drawing with nothing waiting is not a puzzle.
        if view_off && views == 0 {
            host.push_info(&format!("Civil-OCS: no profile view drawn ('Draw a profile view' was off). {} draws one.", ribbon_path("RD_PROFILEVIEW")));
        }
        // Its view is the other half of the step: named until one shows
        // the profile, then the step after.
        next_in_job(host, if views == 0 { "RD_PROFILESURF" } else { "RD_PROFILEVIEW" });
        Ok(())
    });
}

/// RD_PROFILESURF's `OFFSET=`: metres to the right (negative: left).
fn surf_offset(v: &str) -> Result<f64, String> {
    v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("OFFSET={v}: needs a number"))
}

/// RD_PROFILESURF's default profile name: the surface's, with the side
/// and offset when off the centreline (`EG R5`, `EG L2.5`).
fn surf_profile_name(surface: &str, offset: f64) -> String {
    match offset {
        o if o > 0.0 => format!("{surface} R{o}"),
        o if o < 0.0 => format!("{surface} L{}", -o),
        _ => surface.to_owned(),
    }
}

/// The bare `RD_PROFILESURF` dialog: alignment, surface, offset and name.
/// OK checks them as the typed form does and dispatches it, defaults left
/// out (SURF= too when the project has one surface); a refusal reopens it
/// with the error and the values as given.
struct SurfProfileDialog {
    aligns: Vec<String>,
    surfaces: Vec<String>,
    /// Existing profiles and their alignments, to ask before one is replaced.
    profiles: Vec<(String, String)>,
    align: usize,
    surf: usize,
    offset: String,
    /// Starts as [`SurfProfileDialog::suggestion`]; blank: [`surf_profile_name`].
    name: String,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
    /// B10c, the `Draw a profile view` tick: Create goes on to the view's
    /// corner pick in this same command (a dialog's OK may not dispatch a
    /// command that picks; a pick step of the dialog's own command is what
    /// the host allows, as Profile View's dialog does).
    view: bool,
    /// Whether each alignment has a profile view already (one per
    /// alignment): the tick's default is on for a road with none.
    viewed: Vec<bool>,
    /// The line Create made, waiting for the view's corner.
    picking: Option<String>,
    /// Create was pressed with the view tick off.
    no_view: bool,
    /// Batch 9: Create named a profile the alignment already has. The
    /// question, and the line that waits for its answer.
    confirm: Option<(String, String)>,
    /// The profiles that are already surface samples, as (name, alignment,
    /// surface, offset). Sampling the same surface at the same offset
    /// again only refreshes one, so it is not asked about.
    samples: Vec<(String, String, String, f64)>,
}

/// The one sentence of the confirm a dialog shows when its name is a
/// profile the alignment already has (batch 9; it replaces the standing
/// list of every profile in the project).
fn replaces_profile(name: &str, alignment: &str) -> String {
    format!("Replaces the existing profile '{name}' on '{alignment}'.")
}

impl SurfProfileDialog {
    fn new(aligns: Vec<String>, surfaces: Vec<String>, profiles: Vec<(String, String)>) -> Self {
        let mut d = Self { aligns, surfaces, profiles, align: 0, surf: 0, offset: "0".into(), name: String::new(), error: None, closed: false, view: false, viewed: Vec::new(), picking: None, no_view: false, confirm: None, samples: Vec::new() };
        d.name = d.suggestion();
        d
    }

    /// The profiles that are surface samples already (see `samples`).
    fn with_samples(mut self, samples: Vec<(String, String, String, f64)>) -> Self {
        self.samples = samples;
        self
    }

    /// The dialog on alignment `on` (the selected or the working one),
    /// with the view tick on when that road has no profile view yet
    /// (`viewed`, one per alignment).
    fn with_views(mut self, viewed: Vec<bool>, on: Option<&str>) -> Self {
        if let Some(i) = on.and_then(|on| self.aligns.iter().position(|a| a.eq_ignore_ascii_case(on))) {
            self.align = i;
            self.name = self.suggestion();
        }
        self.viewed = viewed;
        self.view = self.view_default();
        self
    }

    /// The view tick as the dialog sets it for the chosen alignment: on
    /// when that road has no profile view yet.
    fn view_default(&self) -> bool {
        !self.viewed.get(self.align).copied().unwrap_or(false)
    }

    /// U6 (user, 2026-11-30): the alignment, the surface or the offset was
    /// changed in the open dialog. The name and the view tick follow the
    /// new choice, each only while it is still what the dialog had set
    /// (a name the user typed, or a tick the user changed, stays). The
    /// answer holds the values to change in the open dialog.
    fn follow(&mut self, event: &ocs_plugin_api::dialog::DialogEvent) -> std::collections::HashMap<String, DialogValue> {
        let mut out = std::collections::HashMap::new();
        if event.action != "change" || !["alignment", "surface", "offset"].contains(&event.control_id.as_str()) {
            return out;
        }
        // The values as the dialog has them, the changed one from the event.
        let mut values = event.current_values.clone();
        if let Some(v) = &event.value {
            values.insert(event.control_id.clone(), v.clone());
        }
        let (old_name, old_view) = (self.suggestion(), self.view_default());
        let name_now = match values.get("name") {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            _ => self.name.clone(),
        };
        let view_now = match values.get("view") {
            Some(DialogValue::Bool(b)) => *b,
            _ => self.view,
        };
        for (id, i, n) in [("alignment", &mut self.align, self.aligns.len()), ("surface", &mut self.surf, self.surfaces.len())] {
            if let Some(DialogValue::Choice { index, .. }) = values.get(id) {
                if *index < n {
                    *i = *index;
                }
            }
        }
        match values.get("offset") {
            Some(DialogValue::Text(t)) => self.offset = t.trim().to_owned(),
            Some(DialogValue::Number(x)) => self.offset = x.to_string(),
            _ => {}
        }
        self.name = name_now;
        if self.name == old_name && self.suggestion() != old_name {
            self.name = self.suggestion();
            out.insert("name".to_string(), DialogValue::Text(self.name.clone()));
        }
        self.view = view_now;
        if self.view == old_view && self.view_default() != old_view {
            self.view = self.view_default();
            out.insert("view".to_string(), DialogValue::Bool(self.view));
        }
        out
    }

    /// The name the dialog suggests: `<alignment> - <surface>`, with the
    /// side and offset when off the centreline (`Main St - EG R5`). Left as
    /// suggested, it follows the alignment, surface and offset chosen.
    fn suggestion(&self) -> String {
        let offset = surf_offset(&self.offset.split_whitespace().collect::<String>()).unwrap_or(0.0);
        let (a, s) = (self.aligns.get(self.align).map_or("", |a| a.as_str()), self.surfaces.get(self.surf).map_or("", |s| s.as_str()));
        format!("{a} - {}", surf_profile_name(s, offset))
    }

    /// What Create would replace: the profile of the chosen alignment that
    /// has the name the command will read (blank: the surface's name with
    /// its offset; `_` reads as a space; case ignored). Not a profile that
    /// is this same sample already (the chosen surface at the chosen
    /// offset): running the command again on the same road loses nothing,
    /// and the closing line says `updated`.
    fn replaces(&self) -> Option<String> {
        let alignment = self.aligns.get(self.align)?;
        let surface = self.surfaces.get(self.surf)?;
        let offset = surf_offset(&self.offset.split_whitespace().collect::<String>()).unwrap_or(0.0);
        let typed = self.name.replace('_', " ").split_whitespace().collect::<Vec<_>>().join(" ");
        let name = if typed.is_empty() { surf_profile_name(surface, offset) } else { typed };
        let same = |(n, a, s, o): &(String, String, String, f64)| a.eq_ignore_ascii_case(alignment) && n.eq_ignore_ascii_case(&name) && s.eq_ignore_ascii_case(surface) && (o - offset).abs() < 1e-9;
        if self.samples.iter().any(same) {
            return None;
        }
        self.profiles.iter().find(|(n, a)| a.eq_ignore_ascii_case(alignment) && n.eq_ignore_ascii_case(&name)).map(|(n, a)| replaces_profile(n, a))
    }

    /// Whether `name` (blank: the surface's own) is a profile of the
    /// chosen alignment already: Create rebuilds it (a profile that is not
    /// this sample is asked about first, see [`Self::replaces`]).
    fn rebuilds(&self, name: &str) -> bool {
        let (Some(alignment), Some(surface)) = (self.aligns.get(self.align), self.surfaces.get(self.surf)) else { return false };
        let offset = surf_offset(&self.offset.split_whitespace().collect::<String>()).unwrap_or(0.0);
        let typed = name.replace('_', " ").split_whitespace().collect::<Vec<_>>().join(" ");
        let name = if typed.is_empty() { surf_profile_name(surface, offset) } else { typed };
        self.profiles.iter().any(|(n, a)| a.eq_ignore_ascii_case(alignment) && n.eq_ignore_ascii_case(&name))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Ground Profile from Surface").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not created: {e}"), align_h: None });
        }
        let offset = surf_offset(&self.offset.split_whitespace().collect::<String>()).ok();
        // What it acts on, then its name, then the offset most runs leave
        // at 0 under Options (AGREED section 7).
        d.with_control(DialogControl::InfoText { text: "The ground along the alignment, as a profile that follows the surface.".into(), align_h: None })
            .with_control(super::dialog_rules::rebuilds_line("Create", &self.name, self.rebuilds(&self.name)))
            .with_control(DialogControl::Choice { id: "alignment".into(), label: "Alignment".into(), options: self.aligns.clone(), default_index: self.align })
            .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface".into(), options: self.surfaces.clone(), default_index: self.surf })
            .with_control(DialogControl::Text { id: "name".into(), label: "Name".into(), default: self.name.clone() })
            .with_control(DialogControl::Checkbox { id: "view".into(), label: "Draw a profile view (pick its corner next)".into(), default: self.view })
            .with_control(super::dialog_rules::options_group_shown(
                vec![DialogControl::Number { id: "offset".into(), label: "Offset (m, + right)".into(), default: offset.unwrap_or(0.0), min: None, max: None, step: Some(0.5) }],
                self.error.is_some() || offset != Some(0.0),
            ))
        .submit_label("Create")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let suggested = self.suggestion();
        for (id, i, n) in [("alignment", &mut self.align, self.aligns.len()), ("surface", &mut self.surf, self.surfaces.len())] {
            if let Some(DialogValue::Choice { index, .. }) = values.get(id) {
                if *index < n {
                    *i = *index;
                }
            }
        }
        for (id, v) in [("offset", &mut self.offset), ("name", &mut self.name)] {
            match values.get(id) {
                Some(DialogValue::Text(t)) => *v = t.trim().to_owned(),
                Some(DialogValue::Number(x)) => *v = x.to_string(),
                _ => {}
            }
        }
        // The suggestion left as it was: the one for the values chosen.
        if self.name == suggested {
            self.name = self.suggestion();
        }
        // The tick as answered (the host sends every control's value).
        self.view = matches!(values.get("view"), Some(DialogValue::Bool(true)));
        // No view asked for: the line says so, and the command's closing
        // line then tells why nothing waits for a click.
        self.no_view = !self.view;
        // The line carries the alignment as its trailing words; SURF= is
        // one `_`-for-space token the command must read back as the chosen
        // surface (a real `_` could read another's spaced spelling).
        if let Some(e) = rest_name_refusal("alignment", &self.aligns[self.align]) {
            return Err(e);
        }
        let mut line = vec!["RD_PROFILESURF".to_string()];
        // As the typed form reads them: `_` for a space.
        if self.surfaces.len() > 1 {
            let token = self.surfaces[self.surf].replace(' ', "_");
            match find_named(&self.surfaces, &token) {
                Some(i) if i == self.surf => {}
                Some(i) => return Err(format!("'{}': the typed line would read another surface ('{}'); choose another", self.surfaces[self.surf], self.surfaces[i])),
                None => return Err(format!("'{}': the typed line can't carry this surface's name", self.surfaces[self.surf])),
            }
            line.push(format!("SURF={token}"));
        }
        let offset = self.offset.split_whitespace().collect::<String>();
        if surf_offset(&offset)? != 0.0 {
            line.push(format!("OFFSET={offset}"));
        }
        let name = self.name.split_whitespace().collect::<Vec<_>>().join("_");
        if !name.is_empty() {
            line.push(format!("NAME={name}"));
        }
        line.push(self.aligns[self.align].clone());
        Ok(line.join(" "))
    }
}

impl InteractiveCommand for SurfProfileDialog {
    fn prompt(&self) -> String {
        match (&self.picking, &self.error) {
            (Some(_), _) => "RD_PROFILESURF  Pick the lower-left corner of the profile view (Enter: the profile only):".into(),
            (None, Some(e)) => format!("RD_PROFILESURF  {e}. Fix the values:"),
            (None, None) if self.closed && self.no_view => "RD_PROFILESURF  Making the profile; no profile view (the tick was off):".into(),
            (None, None) => "RD_PROFILESURF  Surface profile:".into(),
        }
    }
    /// The view's corner: the profile and its view, in one line (`AT=`).
    /// Nothing follows it but the drawing: no dialog opens after a pick.
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.picking.take() {
            Some(line) => CommandStep::Dispatch(format!("{line} {}", at_token(pt))),
            None => CommandStep::NeedPoint,
        }
    }
    /// The corner mark follows the cursor at the corner pick.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        if self.picking.is_none() {
            return Vec::new();
        }
        crate::station_pick::frame(pt, None, None, false)
    }
    /// An Enter at the corner prompt makes the profile without a view;
    /// while the dialog is open (such as the one ending a dispatched line)
    /// it keeps it; once answered it just ends.
    fn on_enter(&mut self) -> CommandStep {
        if let Some(line) = self.picking.take() {
            CommandStep::Dispatch(line)
        } else if self.closed {
            CommandStep::Done
        } else {
            CommandStep::NeedPoint
        }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        if self.closed {
            return None;
        }
        Some(match &self.confirm {
            Some((question, _)) => super::dialog_rules::confirm("Ground Profile from Surface", question, "Replace"),
            None => self.dialog(),
        })
    }
    /// Create on a name the alignment already has asks first (a dialog
    /// after a dialog, before any pick); Cancel there goes back to the
    /// values.
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            if self.confirm.take().is_some() {
                return CommandStep::NeedPoint;
            }
            self.closed = true;
            return CommandStep::Done;
        };
        let taken = match self.confirm.take() {
            Some((_, line)) => Ok(line),
            None => match (self.take(&values), self.replaces()) {
                (Ok(line), Some(question)) => {
                    self.error = None;
                    self.confirm = Some((question, line));
                    return CommandStep::NeedPoint;
                }
                (taken, _) => taken,
            },
        };
        match taken {
            // Ticked: the view's corner next, in this command.
            Ok(line) if self.view => {
                self.closed = true;
                self.error = None;
                self.picking = Some(line);
                CommandStep::NeedPoint
            }
            // Not ticked: the profile only. `VIEW=OFF` makes the command
            // say that no view was drawn (a click then has nothing waiting).
            Ok(line) => {
                self.closed = true;
                self.error = None;
                CommandStep::Dispatch(line.replacen("RD_PROFILESURF", "RD_PROFILESURF VIEW=OFF", 1))
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
    /// U6: the name and the view tick follow the alignment chosen in the
    /// open dialog.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        use ocs_plugin_api::dialog::DialogActionResponse;
        if self.closed || self.confirm.is_some() {
            return DialogActionResponse::None;
        }
        if let Some(set) = super::dialog_rules::rebuilds_follow(&event, "name", "Create", |n| self.rebuilds(n)) {
            return DialogActionResponse::UpdateValues(set);
        }
        // The help line under the lists follows what they now make.
        let shown = super::dialog_rules::shown_text(&event, "name").unwrap_or_else(|| self.name.clone());
        let before = super::dialog_rules::rebuilds_text("Create", &shown, self.rebuilds(&shown));
        let mut set = self.follow(&event);
        if event.action == "change" && ["alignment", "surface", "offset"].contains(&event.control_id.as_str()) {
            let after = super::dialog_rules::rebuilds_text("Create", &self.name, self.rebuilds(&self.name));
            if after != before {
                set.insert(super::dialog_rules::REBUILDS.into(), DialogValue::Text(after));
            }
        }
        if set.is_empty() { DialogActionResponse::None } else { DialogActionResponse::UpdateValues(set) }
    }
}

/// `RD_PROFILEVIEW [alignment] [NAME=<view>] [VEXAG=10] [HGRID=10]
/// [VGRID=1] [FROM=<sta>] [TO=<sta>] [DATUM=<elev>] [HEIGHT=<m>]
/// [HATCH=ON|OFF] [EVERY=<m>] [PROFILES=<name>,<name>|*]`: pick where the
/// view's lower-left corner goes; draws the grid and every profile of the
/// alignment, or only those `PROFILES=` names (saved with the view). Re-using a view name
/// moves it. `EVERY=` makes views `'<name> 1'..'<name> n'` of that many
/// metres each, stacked downward (Civil 3D's Create Multiple Profile Views).
/// Bare, with alignments, it opens [`ViewDialog`] first.
pub fn profile_view(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let (mut opts, hex, rest) = split_args(args);
        let at = opts.iter().position(|(k, _)| k == "AT").map(|i| opts.remove(i).1);
        let p = project::current(host)?;
        if args.trim().is_empty() {
            // Bare: the dialog, then the corner (no alignments: the pick).
            let aligns: Vec<Alignment> = p.alignments().iter().filter_map(|d| Alignment::new(d).ok().filter(|a| a.name.is_some())).collect();
            if !aligns.is_empty() {
                let views = p.profile_views().into_iter().map(|v| (v.name, v.alignment)).collect();
                host.start_interactive(crate::commands::polished(Box::new({
                    let majors = aligns.iter().map(|a| p.label_set_for(a.name.as_deref().unwrap_or_default()).major_station).collect();
                    let data: Vec<Vec<civil_engine::profile::ProfileData>> = aligns.iter().map(|a| p.profiles(a.name.as_deref().unwrap_or_default())).collect();
                    let profiles = data.iter().map(|l| l.iter().map(|pr| pr.name.clone()).collect()).collect();
                    ViewDialog::new(aligns, views, majors).with_profiles(profiles).with_profile_data(data).with_used(view_names_used(&p.profile_views()))
                })));
                return Ok(());
            }
        }
        let alignment = match (hex, rest.is_empty()) {
            (Some(h), _) => picked_alignment(host, &h)?,
            (None, false) => rest,
            (None, true) => {
                // One interactive for both picks: a Dispatch that opens a
                // second prompt gets cancelled by the host (see
                // PickAlignmentThenPoint).
                let mut args = opts_text(&opts);
                if let Some(at) = &at {
                    args = format!("{args} AT={at}").trim().to_owned();
                }
                PickAlignmentThenPoint::new("RD_PROFILEVIEW", args, "Pick the lower-left corner of the profile view:", at.is_some()).start(host);
                return Ok(());
            }
        };
        let a = load(host, &alignment)?;
        let alignment = a.name.clone().unwrap_or(alignment);
        let band_profiles = p.profiles(&alignment);
        let used = view_names_used(&p.profile_views());
        let (mut v, every) = view_options(&a, &alignment, &opts, p.label_set_for(&alignment).major_station, &band_profiles, &used)?;
        let Some(at) = at else {
            let opts = opts_text(&opts);
            // Several views (EVERY=) have no one frame: the corner mark.
            let size = every.is_none().then(|| view_size(&a, &band_profiles, &v));
            host.start_interactive(crate::commands::polished(Box::new(PickViewOrigin { args: format!("{opts} {alignment}").trim().to_owned(), size })));
            return Ok(());
        };
        v.origin = at_xy(&at)?;
        // Projected points stay with a view that is made again.
        let old = p.profile_views();
        let was = old.iter().find(|o| o.name.eq_ignore_ascii_case(&v.name));
        v.points = was.map(|o| o.points.clone()).unwrap_or_default();
        // Crossing alignments too (each part view finds its own crossings).
        v.crossings = was.map(|o| o.crossings.clone()).unwrap_or_default();
        // And projected objects.
        v.objects = was.map(|o| o.objects.clone()).unwrap_or_default();
        // Its own style too (`RD_PROFVIEWSTYLE`): moving a view keeps it.
        carry_style(&mut v, &old);
        if let Some(every) = every {
            // ...and with views cut again: each keeps those in its range.
            v.points.extend(old.iter().filter(|o| crate::pview::view_number(&o.name, &v.name).is_some()).flat_map(|o| o.points.iter().copied()));
            v.points.sort_unstable();
            v.points.dedup();
            for o in old.iter().filter(|o| crate::pview::view_number(&o.name, &v.name).is_some()) {
                for c in &o.crossings {
                    if !v.crossings.iter().any(|k| k.alignment.eq_ignore_ascii_case(&c.alignment)) {
                        v.crossings.push(c.clone());
                    }
                }
                for h in &o.objects {
                    if !v.objects.contains(h) {
                        v.objects.push(h.clone());
                    }
                }
            }
            return multiple_profile_views(host, &p, &a, &v, every);
        }
        let mut views = p.profile_views();
        views.retain(|o| !o.name.eq_ignore_ascii_case(&v.name));
        views.push(v.clone());
        p.save_profile_views(&views)?;
        host.push_undo(&undo_cmd("RD_PROFILEVIEW"));
        draw::ensure_layers(host);
        let set = p.label_set_for(&v.alignment);
        let profiles = p.profiles(&alignment);
        erase_profile_view(host, &v.name);
        let drawing = view_entities(host, &p, &v, &a, &profiles, &set);
        let n = add_view(host, &v.name, drawing);
        host.bump_geometry();
        host.set_dirty();
        let shown = v.shown(&profiles).len();
        host.push_info(&format!(
            "Civil-OCS: profile view '{}' with {}, {n_entities}.{}",
            v.name,
            // `2 of 5 profiles`: the word follows the number before it.
            if shown < profiles.len() { format!("{shown} of {}", plural(profiles.len(), "profile")) } else { plural(shown, "profile") },
            if profiles.is_empty() { format!(" Add a ground profile: {}.", ribbon_path("RD_PROFILESURF")) } else { String::new() }, n_entities = plural(n, "entity")
        ));
        next_in_job(host, "RD_PROFILEVIEW");
        Ok(())
    });
}

/// Give `v` the style of the saved view it takes over: the one with its
/// exact name or, for a re-cut base that is not saved itself, its first
/// old part (`'<name> k'`, lowest `k`), so every new part keeps it.
/// The view names a default name must not repeat: every saved view's, and
/// for an `EVERY=` part (`'<base> k'`) its base too, so a project holding
/// only `'L101 - PV 1 1'`..`'L101 - PV 1 3'` goes on to `'L101 - PV 2'`.
pub(super) fn view_names_used(views: &[crate::pview::ProfileView]) -> Vec<String> {
    let mut used: Vec<String> = views.iter().map(|v| v.name.clone()).collect();
    for v in views {
        if let Some((base, k)) = v.name.rsplit_once(' ') {
            if !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()) && crate::pview::view_number(&v.name, base).is_some() {
                used.push(base.to_owned());
            }
        }
    }
    used
}

pub(super) fn carry_style(v: &mut crate::pview::ProfileView, old: &[crate::pview::ProfileView]) {
    if let Some(o) = crate::pview::style_source(old, &v.name) {
        v.title = o.title.clone();
        v.grid_color = o.grid_color;
        v.text_height = o.text_height;
        (v.sta_tick, v.elev_tick, v.stagger) = (o.sta_tick, o.elev_tick, o.stagger);
        (v.hmajor, v.hminor, v.vmajor, v.vminor) = (o.hmajor, o.hminor, o.vmajor, o.vminor);
    }
}

/// Gap between stacked views (`EVERY=`, and `RD_PROFVIEWBATCH`'s default
/// `GAP=`), in drawing units.
pub(super) const VIEW_STACK_GAP: f64 = 10.0;

/// `RD_PROFILEVIEW ... EVERY=<m>`: replace `base`'s numbered views with one
/// per `every` metres, stacked down from `base.origin`, and delete the
/// numbered views a previous run made beyond the new count. One undo group.
fn multiple_profile_views(host: &mut dyn HostApi, p: &Project, a: &Alignment, base: &crate::pview::ProfileView, every: f64) -> Result<(), String> {
    let set = p.label_set_for(&base.alignment);
    let profiles = p.profiles(&base.alignment);
    let mut new = crate::pview::multiple_views(base, a, every);
    crate::pview::stack_views(&mut new, VIEW_STACK_GAP, |v| {
        crate::pview::y_extent(&view_entities(&mut *host, p, v, a, &profiles, &set).flatten()).unwrap_or((0.0, 0.0))
    });
    let mut views = p.profile_views();
    let leftover = crate::pview::leftover_views(&views, &base.name, new.len());
    views.retain(|o| !leftover.iter().chain(new.iter().map(|v| &v.name)).any(|n| n.eq_ignore_ascii_case(&o.name)));
    views.extend(new.iter().cloned());
    p.save_profile_views(&views)?;
    host.push_undo(&undo_cmd("RD_PROFILEVIEW"));
    draw::ensure_layers(host);
    for name in &leftover {
        erase_profile_view(host, name);
    }
    // Every old part's drawing goes before any new one is laid out, so the
    // labels of a part are not thinned against an old version of the next.
    for v in &new {
        erase_profile_view(host, &v.name);
    }
    let mut avoid = profile_layer_texts(host);
    let mut n = 0;
    for v in &new {
        let drawing = build_view(host, p, v, a, &profiles, &set, &avoid);
        avoid.extend(view_texts(&drawing));
        n += add_view(host, &v.name, drawing);
    }
    host.bump_geometry();
    host.set_dirty();
    let shown = |s: Option<f64>| s.map(|s| draw::format_station(s, 2)).unwrap_or_default();
    host.push_info(&format!(
        "Civil-OCS: {} profile views '{} 1'..'{} {}' ({} to {}, every {every} m), {n_entities}.{}{}",
        new.len(),
        base.name,
        base.name,
        new.len(),
        shown(new.first().and_then(|v| v.from)),
        shown(new.last().and_then(|v| v.to)),
        if leftover.is_empty() { String::new() } else { format!(" Deleted {}.", leftover.join(", ")) },
        if profiles.is_empty() { format!(" Add a ground profile: {}.", ribbon_path("RD_PROFILESURF")) } else { String::new() }, n_entities = plural(n, "entity")
    ));
    next_in_job(host, "RD_PROFILEVIEW");
    Ok(())
}

/// RD_PROFILEVIEW's options (all but `AT=`) for alignment `a`, named
/// `alignment`, checked as the command checks them: the view (at 0,0)
/// and `EVERY=`. `major` is the label set's major station interval, the
/// columns of a split view. `profiles` are the alignment's, which a
/// typed `BAND=` pair is resolved to (stored names). `used` are the
/// project's view names (see [`view_names_used`]): without `NAME=` the
/// view is `<alignment> - PV n`, the first not among them. Shared by the
/// typed form and the dialog.
pub(super) fn view_options(a: &Alignment, alignment: &str, opts: &[(String, String)], major: f64, profiles: &[civil_engine::profile::ProfileData], used: &[String]) -> Result<(crate::pview::ProfileView, Option<f64>), String> {
    let default = civil_engine::names::default_name(alignment, civil_engine::names::PROFILE_VIEW, used);
    let mut v = crate::pview::ProfileView::new(&default, alignment, [0.0, 0.0]);
    let mut every = None;
    let mut split = false;
    let num = |k: &str, x: &str| x.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("{k}={x}: needs a positive number"));
    // A tiny grid would draw millions of lines; the stored views are
    // bounded the same way (ProfileView::drawable).
    let grid = |k: &str, x: &str| {
        x.parse::<f64>()
            .ok()
            .filter(|x| x.is_finite() && *x >= crate::pview::MIN_GRID)
            .ok_or_else(|| format!("{k}={x}: needs a number of at least {} m", crate::pview::MIN_GRID))
    };
    for (k, x) in opts {
        match k.as_str() {
            "NAME" => v.name = x.replace('_', " "),
            "VEXAG" => v.vexag = num(k, x)?,
            "HGRID" => v.hgrid = grid(k, x)?,
            "VGRID" => v.vgrid = grid(k, x)?,
            "BAND" => v.band = crate::pview::Band::parse(x)?,
            "BANDS" => v.bands = crate::pview::BandKind::parse_list(x)?,
            "FROM" => v.from = Some(parse_station(x)?),
            "TO" => v.to = Some(parse_station(x)?),
            "DATUM" => v.datum = Some(x.parse::<f64>().ok().filter(|z| z.is_finite()).ok_or_else(|| format!("DATUM={x}: needs an elevation"))?),
            "HEIGHT" => v.height = Some(num(k, x)?),
            "EVERY" => every = Some(num(k, x)?),
            "PROFILES" => v.profiles = shown_profiles(alignment, profiles, x)?,
            "HATCH" => {
                v.hatch = match x.to_ascii_uppercase().as_str() {
                    "ON" | "YES" | "1" => true,
                    "OFF" | "NO" | "0" => false,
                    _ => return Err(format!("HATCH={x}: ON or OFF")),
                }
            }
            "SPLIT" => {
                split = match x.to_ascii_uppercase().as_str() {
                    "ON" | "YES" | "1" => true,
                    "OFF" | "NO" | "0" => false,
                    _ => return Err(format!("SPLIT={x}: ON or OFF")),
                }
            }
            _ => return Err(format!("Unknown option '{k}' (NAME, VEXAG, HGRID, VGRID, BAND, BANDS, PROFILES, FROM, TO, DATUM, HEIGHT, HATCH, SPLIT, EVERY)")),
        }
    }
    // A typed band pair names the alignment's profiles as find_named reads
    // it; the view keeps the stored spelling. A name that finds nothing
    // stays as typed, leaving that row empty as before.
    if let crate::pview::Band::Pair { surface, layout } = &mut v.band {
        let names: Vec<&str> = profiles.iter().map(|pr| pr.name.as_str()).collect();
        let resolve = |n: &mut String| {
            if !n.is_empty() {
                if let Some(i) = find_named(&names, n.as_str()) {
                    *n = profiles[i].name.clone();
                }
            }
        };
        resolve(surface);
        resolve(layout);
    }
    // A split view's columns are the major stations of the label set.
    if split {
        if v.height.is_none() {
            return Err("SPLIT=ON needs HEIGHT=<m>: the grid height every column keeps.".into());
        }
        if major <= 0.0 {
            return Err("SPLIT=ON needs a major station interval (RD_ALIGNLABELS MAJOR=).".into());
        }
        v.split = Some(major);
    }
    view_range_check(a, &v)?;
    // EVERY= makes one view per slice: a distance small enough to make
    // billions of them (a typo) is refused before they are built. The range
    // is the one `multiple_views` cuts.
    if let Some(every) = every {
        let (a0, a1) = (a.internal_start(), a.internal_start() + a.length);
        let s0 = v.from.map_or(a0, |s| a.station_to_internal(s).clamp(a0, a1));
        let s1 = v.to.map_or(a1, |s| a.station_to_internal(s).clamp(a0, a1));
        const MAX_VIEWS: f64 = 10_000.0;
        if (s1 - s0) / every > MAX_VIEWS {
            return Err(format!("EVERY={every}: too small; it would make more than {MAX_VIEWS} profile views"));
        }
    }
    Ok((v, every))
}

/// `PROFILES=<name>,<name>|*`: the profiles of `alignment` a view shows.
/// `*` is all of them (`None`: the ones made later too). A list is read
/// as typed names ([`find_named`], `_` for a space) and kept in the stored
/// spelling, in the alignment's order; a name the alignment does not have
/// is refused.
pub(super) fn shown_profiles(alignment: &str, profiles: &[civil_engine::profile::ProfileData], x: &str) -> Result<Option<Vec<String>>, String> {
    if x == "*" {
        return Ok(None);
    }
    let names: Vec<&str> = profiles.iter().map(|pr| pr.name.as_str()).collect();
    let mut picked = vec![false; names.len()];
    for n in x.split(',').filter(|n| !n.is_empty()) {
        let i = find_named(&names, n).ok_or_else(|| {
            let has = if names.is_empty() { "it has none".to_string() } else { format!("it has {}", names.join(", ")) };
            format!("PROFILES={x}: '{alignment}' has no profile '{}' ({has})", n.replace('_', " "))
        })?;
        picked[i] = true;
    }
    if !picked.contains(&true) {
        return Err(format!("PROFILES={x}: name at least one profile, or * for all"));
    }
    Ok(Some(names.iter().zip(&picked).filter(|(_, on)| **on).map(|(n, _)| (*n).to_owned()).collect()))
}

/// `names` as a `PROFILES=` value: `_` for spaces, commas between. `None`
/// when a name holds a character the typed lists split on (`,`, and the
/// `:` and `+` of `RD_PROFVIEWBATCH ALIGNS=`).
pub(super) fn profiles_token(names: &[&str], sep: &str) -> Option<String> {
    if names.iter().any(|n| n.contains([',', ':', '+'])) {
        return None;
    }
    Some(names.iter().map(|n| n.split_whitespace().collect::<Vec<_>>().join("_")).collect::<Vec<_>>().join(sep))
}

/// A view's `FROM=`/`TO=` must run forwards and overlap the alignment.
fn view_range_check(a: &Alignment, v: &crate::pview::ProfileView) -> Result<(), String> {
    let (a0, a1) = (a.internal_start(), a.internal_start() + a.length);
    let shown = |s: f64| draw::format_station(a.internal_to_station(s), 2);
    let (s0, s1) = (v.from.map_or(a0, |s| a.station_to_internal(s)), v.to.map_or(a1, |s| a.station_to_internal(s)));
    if s1 <= a0 + 1e-6 || s0 >= a1 - 1e-6 {
        return Err(format!("The view's stations miss the alignment ({} to {}).", shown(a0), shown(a1)));
    }
    if s1 <= s0 + 1e-6 {
        return Err(format!("FROM= must come before TO= (view from {} to {}).", shown(s0), shown(s1)));
    }
    Ok(())
}

pub(super) struct PickViewOrigin {
    args: String,
    /// The view's width and height in the drawing, when one view is made.
    size: Option<(f64, f64)>,
}

/// The drawn frame of view `v` (width, height): what the corner pick
/// previews. The same [`crate::pview::Frame`] the draw uses.
pub(super) fn view_size(a: &Alignment, profiles: &[civil_engine::profile::ProfileData], v: &crate::pview::ProfileView) -> (f64, f64) {
    let f = crate::pview::Frame::new(a, profiles, v);
    (f.sta1 - f.sta0, (f.top - f.datum) * v.vexag)
}

impl InteractiveCommand for PickViewOrigin {
    fn prompt(&self) -> String {
        "RD_PROFILEVIEW  Pick the lower-left corner of the profile view:".into()
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        CommandStep::Dispatch(format!("RD_PROFILEVIEW AT={}:{} {}", pt[0], pt[1], self.args))
    }
    /// The view's frame follows the cursor, so it is seen to fit before
    /// the click.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::frame(pt, self.size.map(|s| s.0), self.size.map(|s| s.1), false)
    }
}

/// The bare `RD_PROFILEVIEW` dialog: the alignment and every option. OK
/// checks them as the typed form does ([`view_options`]) and goes on to the
/// corner pick in this same interactive (a Dispatch that opens a second
/// prompt gets cancelled; see PickAlignmentThenPoint), which dispatches
/// the typed form with `AT=`, defaults left out. A refusal reopens the
/// dialog with the error and the values as given.
struct ViewDialog {
    aligns: Vec<Alignment>,
    /// Existing views and their alignments, to list.
    views: Vec<(String, String)>,
    /// Per alignment (same order): its label set's major station interval
    /// (split view columns).
    majors: Vec<f64>,
    /// The values shown: alignment index, then the text fields in
    /// [`ViewDialog::FIELDS`] order, then HATCH and SPLIT.
    align: usize,
    fields: [String; 11],
    hatch: bool,
    split: bool,
    /// Per alignment (same order): its profiles' names, a tick each. Empty
    /// (no list given): no ticks, the view shows all.
    profiles: Vec<Vec<String>>,
    /// The ticks of the alignment shown (`align`), in its profiles' order.
    ticks: Vec<bool>,
    /// The first page is up: the alignment alone, so the profile ticks
    /// that follow are always that alignment's (a dialog cannot refill
    /// itself while open, so one page listing both went stale).
    choosing: bool,
    error: Option<String>,
    /// After OK: the line's options and alignment, waiting for the corner.
    picking: Option<(String, String)>,
    /// Per alignment (same order): its profiles, to size the frame the
    /// corner pick previews. Empty: the corner mark alone.
    data: Vec<Vec<civil_engine::profile::ProfileData>>,
    /// The frame of the view the corner pick places (width, height).
    size: Option<(f64, f64)>,
    /// The project's view names ([`view_names_used`]): the suggested name
    /// is none of them.
    used: Vec<String>,
    /// OK or Cancel was given: the host asks for the dialog again, and
    /// must not get it.
    closed: bool,
}

impl ViewDialog {
    /// The name the dialog suggests, the one a blank name gives: `<alignment>
    /// - PV n`, the first free (user, 2026-11-25: a real name, never blank).
    fn suggestion(&self) -> String {
        let alignment = self.aligns.get(self.align).and_then(|a| a.name.clone()).unwrap_or_default();
        civil_engine::names::default_name(&alignment, civil_engine::names::PROFILE_VIEW, &self.used)
    }

    /// With the project's view names: the name field opens with the
    /// suggestion.
    fn with_used(mut self, used: Vec<String>) -> Self {
        self.used = used;
        self.fields[0] = self.suggestion();
        self
    }

    /// Text fields: id (the typed option), label, default.
    const FIELDS: [(&'static str, &'static str, &'static str); 11] = [
        ("NAME", "View name:", ""),
        ("VEXAG", "Vertical exaggeration:", "10"),
        ("HGRID", "Station grid (m):", "10"),
        ("VGRID", "Elevation grid (m):", "1"),
        ("FROM", "From station:", ""),
        ("TO", "To station:", ""),
        ("DATUM", "Datum elevation:", ""),
        ("HEIGHT", "Height (m):", ""),
        ("BAND", "Band profiles:", ""),
        ("BANDS", "Bands:", "DATA"),
        ("EVERY", "Views every (m):", ""),
    ];

    /// The band ticks, in the order the bands stack, top to bottom.
    const BAND_TICKS: [(&'static str, &'static str, crate::pview::BandKind); 3] = [
        ("BAND_DATA", "Data band", crate::pview::BandKind::Data),
        ("BAND_VERT", "Vertical geometry band", crate::pview::BandKind::Vert),
        ("BAND_HORIZ", "Horizontal geometry band", crate::pview::BandKind::Horiz),
    ];

    fn new(aligns: Vec<Alignment>, views: Vec<(String, String)>, majors: Vec<f64>) -> Self {
        let fields = Self::FIELDS.map(|(_, _, d)| d.to_string());
        Self { aligns, views, majors, align: 0, fields, hatch: false, split: false, profiles: Vec::new(), ticks: Vec::new(), choosing: false, error: None, picking: None, data: Vec::new(), size: None, used: Vec::new(), closed: false }
    }

    /// With each alignment's profiles (same order as the alignments): the
    /// corner pick then shows the view's frame, not only its corner.
    fn with_profile_data(mut self, data: Vec<Vec<civil_engine::profile::ProfileData>>) -> Self {
        self.data = data;
        self
    }

    /// With each alignment's profile names (same order as the alignments):
    /// the dialog shows a tick per profile of the chosen alignment, all on.
    fn with_profiles(mut self, profiles: Vec<Vec<String>>) -> Self {
        self.profiles = profiles;
        self.ticks = vec![true; self.listed().len()];
        self.choosing = self.aligns.len() > 1;
        self
    }

    /// The profile names of the alignment shown.
    fn listed(&self) -> &[String] {
        self.profiles.get(self.align).map_or(&[], |l| l.as_slice())
    }

    fn names(&self) -> Vec<String> {
        self.aligns.iter().map(|a| a.name.clone().unwrap_or_default()).collect()
    }

    /// The first page: which alignment, with how many profiles each.
    fn choose_dialog(&self) -> DialogDef {
        let options = self
            .aligns
            .iter()
            .zip(self.profiles.iter().map(|l| l.len()).chain(std::iter::repeat(0)))
            .map(|(a, n)| format!("{} ({n} profile{})", a.name.clone().unwrap_or_default(), if n == 1 { "" } else { "s" }))
            .collect();
        DialogDef::new("Profile View")
            .width(480.0)
            .with_control(DialogControl::InfoText { text: "Choose the alignment. Next lists its profiles to show, and the view's options.".into(), align_h: None })
            .with_control(DialogControl::Choice { id: "alignment".into(), label: "Alignment:".into(), options, default_index: self.align })
            .submit_label("Next")
    }

    fn dialog(&self) -> DialogDef {
        if self.choosing {
            return self.choose_dialog();
        }
        let mut d = DialogDef::new("Profile View").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not created: {e}"), align_h: None });
        }
        let views = if self.views.is_empty() { "none".to_string() } else { self.views.iter().map(|(v, a)| format!("{v} ({a})")).collect::<Vec<_>>().join(", ") };
        // The one help line: a pick follows (AGREED section 7, rule 3).
        d = d.with_control(DialogControl::InfoText {
            text: format!("Views: {views}. Pick Corner places the view's lower-left corner; a view's name reused moves that view."),
            align_h: None,
        });
        let name = self.aligns[self.align].name.clone().unwrap_or_default();
        if self.profiles.is_empty() {
            // No profile lists given: one page, the alignment from a list.
            d = d.with_control(DialogControl::Choice { id: "alignment".into(), label: "Alignment".into(), options: self.names(), default_index: self.align });
        } else {
            d = d.with_control(DialogControl::InfoText { text: format!("Alignment: {name}"), align_h: None });
            if self.aligns.len() > 1 {
                d = d.with_control(DialogControl::Checkbox { id: "BACK".into(), label: "Choose another alignment instead (Pick Corner goes back)".into(), default: false });
            }
        }
        if !self.listed().is_empty() {
            d = d.with_control(DialogControl::InfoText {
                text: format!("Profiles of '{name}' the view shows (all ticked: every profile, also those made later)."),
                align_h: None,
            });
            // Tick All / Untick All sit above their list.
            if self.listed().len() > 1 {
                d = d.with_row(super::ticklist::buttons());
            }
            for row in tick_rows(self.listed().iter().zip(&self.ticks).enumerate().map(|(j, (n, on))| (format!("PROF{j}"), n.clone(), *on)).collect()) {
                d = d.with_control(row);
            }
        }
        // The exaggeration and the two grids are numbers (rule 4); the rest
        // stay text, where blank means automatic.
        let field = |i: usize| {
            let (id, label, _) = Self::FIELDS[i];
            let label = super::dialog_rules::plain_label(label);
            if [1, 2, 3].contains(&i) {
                let x = self.fields[i].parse::<f64>().unwrap_or(f64::NAN);
                DialogControl::Number { id: id.into(), label, default: x, min: Some(0.0), max: None, step: Some(1.0) }
            } else {
                DialogControl::Text { id: id.into(), label, default: self.fields[i].clone() }
            }
        };
        // Name and the main settings, then Options (AGREED section 7).
        for i in [0, 1, 2, 3] {
            d = d.with_control(field(i));
        }
        // Bands are ticks, not keywords (rule 7), top to bottom.
        let bands = crate::pview::BandKind::parse_list(&self.fields[9]).unwrap_or_default();
        let mut options: Vec<DialogControl> = [4, 5, 6, 7].map(field).into();
        for (id, label, kind) in Self::BAND_TICKS {
            options.push(DialogControl::Checkbox { id: id.into(), label: label.into(), default: bands.contains(&kind) });
        }
        options.extend([field(8), field(10)]);
        options.push(DialogControl::Checkbox { id: "HATCH".into(), label: "Hatch cut and fill".into(), default: self.hatch });
        options.push(DialogControl::Checkbox { id: "SPLIT".into(), label: "Split view".into(), default: self.split });
        let changed = self.hatch || self.split || [4, 5, 6, 7, 8, 10].iter().any(|&i| self.fields[i] != Self::FIELDS[i].2) || self.fields[9] != Self::FIELDS[9].2;
        d.with_control(super::dialog_rules::options_group_shown(options, self.error.is_some() || changed))
            .submit_label("Pick Corner")
    }

    /// Keep the submitted values, then the options and alignment of the
    /// line to dispatch, or why the command would refuse them. `Ok(None)`:
    /// the alignment was changed to one with profiles to choose from, so
    /// the dialog opens again listing them (all ticked).
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<Option<(String, String)>, String> {
        let before = self.align;
        let was = self.suggestion();
        if let Some(DialogValue::Choice { index, .. }) = values.get("alignment") {
            if *index < self.aligns.len() {
                self.align = *index;
            }
        }
        // The suggested name left as it was follows the alignment chosen.
        if self.fields[0] == was {
            self.fields[0] = self.suggestion();
        }
        if self.choosing {
            // Page one: the alignment; its profiles come next, all on.
            self.choosing = false;
            if self.align != before {
                self.ticks = vec![true; self.listed().len()];
            }
            return Ok(None);
        }
        if self.align != before {
            self.ticks = vec![true; self.listed().len()];
        } else {
            for (j, on) in self.ticks.iter_mut().enumerate() {
                if let Some(DialogValue::Bool(x)) = values.get(&format!("PROF{j}")) {
                    *on = *x;
                }
            }
        }
        for ((id, _, _), v) in Self::FIELDS.iter().zip(self.fields.iter_mut()) {
            match values.get(*id) {
                Some(DialogValue::Text(t)) => *v = t.trim().to_owned(),
                Some(DialogValue::Number(x)) => *v = x.to_string(),
                _ => {}
            }
        }
        if self.fields[0] == was {
            self.fields[0] = self.suggestion();
        }
        for (id, b) in [("HATCH", &mut self.hatch), ("SPLIT", &mut self.split)] {
            if let Some(DialogValue::Bool(x)) = values.get(id) {
                *b = *x;
            }
        }
        // The band ticks, when the dialog sent them, are the BANDS list.
        if Self::BAND_TICKS.iter().any(|(id, _, _)| values.contains_key(*id)) {
            let on: Vec<&str> = Self::BAND_TICKS.iter().filter(|(id, _, _)| matches!(values.get(*id), Some(DialogValue::Bool(true)))).map(|(id, _, _)| id.trim_start_matches("BAND_")).collect();
            self.fields[9] = on.join(",");
        }
        // As the typed form reads them: `_` for a space.
        let words = |s: &str| s.split_whitespace().collect::<Vec<_>>().join("_");
        let mut opts: Vec<(String, String)> = Vec::new();
        for ((id, _, default), v) in Self::FIELDS.iter().zip(&self.fields) {
            let v = match *id {
                "NAME" => words(v),
                "BAND" => match v.split_once(':') {
                    Some((s, l)) => format!("{}:{}", words(s), words(l)),
                    None => words(v),
                },
                _ => v.split_whitespace().collect::<String>(),
            };
            let same = |d: &str| match *id {
                "BANDS" => crate::pview::BandKind::parse_list(&v).ok() == crate::pview::BandKind::parse_list(d).ok(),
                _ => v.parse::<f64>().ok().is_some_and(|x| d.parse::<f64>().ok() == Some(x)),
            };
            // Blank is the default, except BANDS (blank: no bands); the
            // suggested name is the one the command gives without NAME=.
            if (v.is_empty() && *id != "BANDS") || same(default) || (*id == "NAME" && self.fields[0] == self.suggestion()) {
                continue;
            }
            opts.push(((*id).to_owned(), v));
        }
        for (id, on) in [("HATCH", self.hatch), ("SPLIT", self.split)] {
            if on {
                opts.push((id.to_owned(), "ON".into()));
            }
        }
        let a = &self.aligns[self.align];
        let name = a.name.clone().unwrap_or_default();
        let used: Vec<String> = self.views.iter().map(|(v, _)| v.clone()).collect();
        // Back to the alignment: the dialog again, the values typed so far
        // kept.
        if matches!(values.get("BACK"), Some(DialogValue::Bool(true))) {
            self.choosing = true;
            return Ok(None);
        }
        view_options(a, &name, &opts, self.majors.get(self.align).copied().unwrap_or_default(), &[], &used)?;
        // The ticks: all on is every profile (no option); else the list.
        if self.ticks.contains(&false) {
            let on: Vec<&str> = self.listed().iter().zip(&self.ticks).filter(|(_, t)| **t).map(|(n, _)| n.as_str()).collect();
            if on.is_empty() {
                return Err("tick at least one profile".into());
            }
            let list = profiles_token(&on, ",").ok_or("a profile name with a comma, colon or plus cannot be listed; tick all the profiles")?;
            opts.push(("PROFILES".into(), list));
        }
        // The frame the corner pick shows: the view as these options draw
        // it (several views, or no profile data: the corner mark alone).
        self.size = match (self.data.get(self.align), view_options(a, &name, &opts, self.majors.get(self.align).copied().unwrap_or_default(), &[], &used)) {
            (Some(data), Ok((v, None))) => Some(view_size(a, data, &v)),
            _ => None,
        };
        Ok(Some((opts_text(&opts), name)))
    }
}

impl InteractiveCommand for ViewDialog {
    /// Tick All and Untick All set the profile ticks of the open dialog.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.choosing || self.picking.is_some() || self.closed {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let rows: Vec<(String, String)> = self.listed().iter().enumerate().map(|(j, n)| (format!("PROF{j}"), n.clone())).collect();
        super::ticklist::answer(&event, &rows, &mut self.ticks)
    }
    fn prompt(&self) -> String {
        match (&self.picking, &self.error) {
            (Some(_), _) => "RD_PROFILEVIEW  Pick the lower-left corner of the profile view:".into(),
            (None, Some(e)) => format!("RD_PROFILEVIEW  {e}. Fix the values:"),
            (None, None) => "RD_PROFILEVIEW  Profile view:".into(),
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.picking.take() {
            Some((opts, alignment)) => {
                let line = [String::from("RD_PROFILEVIEW"), opts, at_token(pt), alignment];
                CommandStep::Dispatch(line.into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" "))
            }
            None => CommandStep::NeedPoint,
        }
    }
    /// At the corner pick the view's frame follows the cursor.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        if self.picking.is_none() {
            return Vec::new();
        }
        crate::station_pick::frame(pt, self.size.map(|s| s.0), self.size.map(|s| s.1), false)
    }
    /// An Enter at the corner prompt cancels, as at any point prompt; while
    /// the dialog is open it keeps it; once answered it just ends.
    fn on_enter(&mut self) -> CommandStep {
        if self.picking.take().is_some() {
            CommandStep::Cancel
        } else if self.closed {
            CommandStep::Done
        } else {
            CommandStep::NeedPoint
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
            Ok(Some(line)) => {
                self.closed = true;
                self.error = None;
                self.picking = Some(line);
                CommandStep::NeedPoint
            }
            // Next page, back, or the ticks flipped: the dialog again.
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

/// Tick boxes `(id, label, on)`, one name per line (user, 2026-11-25: a
/// straight list, never several names packed in a row; the host scrolls a
/// tall dialog since v2026.47).
pub(super) fn tick_rows(ticks: Vec<(String, String, bool)>) -> Vec<DialogControl> {
    ticks.into_iter().map(|(id, label, on)| DialogControl::Checkbox { id, label, default: on }).collect()
}

/// `RD_PROFILEDRAW [alignment | *]`: redraw profile views (all by default)
/// with the alignment's current profiles.
pub fn profile_draw(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        // The alignment as every command reads it: spaces may be typed `_`
        // (hunt 2: `RD_PROFILEDRAW Hunt_Blvd` matched no view and said the
        // project had none). One that is not in the project keeps the text
        // typed: its views, if any, say that their alignment has gone.
        let named = (!args.is_empty() && args != "*").then(|| p.alignment(args).ok().and_then(|a| a.name).unwrap_or_else(|| args.to_owned()));
        let which = named.as_deref();
        // Every stored view in scope, so "nothing stored" and "none could
        // be redrawn" are told apart (a hand-edited view is skipped).
        let views = all_views_to_redraw(&p, which);
        host.push_undo(&undo_cmd("RD_PROFILEDRAW"));
        let n = redraw_views(host, &p, which)?;
        if n == 0 {
            // Say which of the two: nothing stored to draw, or every stored
            // view failed or was skipped (each failure already reported).
            return Err(if views.is_empty() {
                match which {
                    // The project may well have views: of other alignments.
                    Some(a) => match p.alignment(a) {
                        Err(no_such_alignment) => no_such_alignment,
                        Ok(_) => format!("'{a}' has no profile views to draw. Make one with RD_PROFILEVIEW."),
                    },
                    None => "No profile views to draw. Make one with RD_PROFILEVIEW.".into(),
                }
            } else {
                format!("None of the {} could be redrawn; see the messages above.", plural(views.len(), "profile view"))
            });
        }
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!("Civil-OCS: redrew {n_profile_view}.", n_profile_view = plural(n, "profile view")));
        Ok(())
    });
}

/// `RD_PROFILEPROJECT [view] [VIEW=<name>] [POINTS=<range> | GROUP=<group>]
/// [CLEAR]`: Civil 3D's Project Objects to Profile View for COGO points.
/// Each point is stationed perpendicular to the view's alignment and drawn
/// at its elevation as an X with `<number> <description>` on `C-PROF-PROJ`;
/// points not beside the alignment, outside the view's stations or without
/// an elevation are skipped. The numbers are saved with the view, so its
/// redraws place them again. `ALIGN=<name>[,...] [PROFILE=<profile>]`
/// marks where those alignments cross the view's (Civil 3D's crossing
/// marks): a vertical line with `<alignment> <its station>`, and with
/// `PROFILE=` a circle at that profile's elevation; crossings outside the
/// view are skipped, and the alignments are saved with the view (those that
/// cross it). `OBJ=<handle>[,...]` projects 3D polylines (a line through
/// their vertices' stations and elevations, broken where a vertex is off
/// the alignment or outside the view) and blocks (the same block at its
/// insertion point's station and elevation, with its name); the handles
/// are saved with the view and looked up again on each redraw (gone ones
/// skipped). `FEAT=<feature line>[,...]` projects feature lines the same
/// way as 3D polylines, read again from the project on each redraw.
/// With nothing to project it asks for objects to pick. `CLEAR`
/// removes the given points, alignments or objects, or all. Bare, with a
/// project that has views, it opens [`ProjectDialog`]; with none it says so.
pub fn profile_project(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            if p.profile_views().is_empty() {
                return Err("No profile views. Make one with RD_PROFILEVIEW.".into());
            }
            host.start_interactive(crate::commands::polished(Box::new(ProjectDialog::from_project(&p)?)));
            return Ok(());
        }
        let ProjectArgs { opts, hex, view, clear, group, range, aligns, profile, objs, feats } = project_args(args)?;
        // Nothing to project: pick the objects (after the view, unless it
        // is known), all in one interactive.
        let pick = !clear && group.is_none() && range.is_none() && aligns.is_empty() && feats.is_empty() && objs.as_ref().is_none_or(|o| o.is_empty());
        let p = project::current(host)?;
        let found = find_view(host, &p, &view, hex.as_deref())?;
        if pick {
            match found {
                Some(v) => host.start_interactive(crate::commands::polished(Box::new(PickObjects::new(format!("VIEW={}", v.name.replace(' ', "_")), format!("profile view '{}'", v.name))))),
                None => pick_first(host, "RD_PROFILEPROJECT", A_PROFILE_VIEW, PickObjects::new(String::new(), String::new())),
            }
            return Ok(());
        }
        let Some(mut v) = found else {
            let mut args = opts_text(&opts);
            if clear {
                args.push_str(" CLEAR");
            }
            PickView { command: "RD_PROFILEPROJECT", args: args.trim().to_owned() }.start(host);
            return Ok(());
        };
        let store = p.points()?;
        let chosen: Option<Vec<u32>> = match (&group, &range) {
            (Some(g), _) => Some(store.select(Some(g)).map_err(|e| e.to_string())?.iter().map(|q| q.number).collect()),
            (_, Some(r)) => Some(r.iter().copied().filter(|n| store.get(*n).is_some()).collect()),
            _ => None,
        };
        let a = load(host, &v.alignment)?;
        let profiles = p.profiles(&v.alignment);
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
        } else if !aligns.is_empty() {
            let f = crate::pview::Frame::new(&a, &profiles, &v);
            for n in &aligns {
                // The typed name finds the alignment (see find_named); the
                // crossing keeps the stored spelling.
                let d = p.alignment(n)?;
                let n = d.name.clone().unwrap_or_else(|| n.clone());
                if n.eq_ignore_ascii_case(&v.alignment) {
                    return Err(format!("'{n}' is the view's own alignment."));
                }
                let mark = match &profile {
                    Some(pn) => {
                        let prs = p.profiles(&n);
                        let names: Vec<&str> = prs.iter().map(|q| q.name.as_str()).collect();
                        let i = find_named(&names, pn).ok_or_else(|| format!("Alignment '{n}' has no profile '{pn}'."))?;
                        Some(prs[i].name.clone())
                    }
                    None => None,
                };
                let c = crate::pview::CrossingRef { alignment: n.clone(), profile: mark.clone() };
                let (marks, outside) = view_crossing(&p, &a, &f, &c)?;
                let mut note = format!("{n} crosses {}", plural(marks.len(), "time"));
                if outside > 0 {
                    note += &format!(" ({outside} outside the view's stations, skipped)");
                }
                if mark.is_some() && marks.iter().any(|m| m.z.is_none()) {
                    note += &format!(" ({} beyond its profile, no elevation)", marks.iter().filter(|m| m.z.is_none()).count());
                }
                notes.push(note);
                v.crossings.retain(|k| !k.alignment.eq_ignore_ascii_case(&n));
                if !marks.is_empty() {
                    v.crossings.push(c);
                }
            }
        }
        if !clear && !feats.is_empty() {
            let f = crate::pview::Frame::new(&a, &profiles, &v);
            for n in &feats {
                let fl = civil_engine::featureline::find(&p.dir, n)?;
                let o = crate::pview::ProjObject::Polyline(fl.points3d(0.05));
                v.featurelines.retain(|k| !k.eq_ignore_ascii_case(&fl.name));
                if crate::pview::project_objects(&a, &f, std::slice::from_ref(&o)).skipped > 0 {
                    notes.push(format!("feature line {} is not beside the alignment or is outside the view's stations, skipped", fl.name));
                    continue;
                }
                notes.push(format!("projected feature line {}", fl.name));
                v.featurelines.push(fl.name.clone());
            }
        }
        if let (false, Some(list)) = (clear, &objs) {
            let f = crate::pview::Frame::new(&a, &profiles, &v);
            let hs: Vec<Handle> = list.iter().map(|h| Handle::from(u64::from_str_radix(h, 16).unwrap_or_default())).collect();
            let (mut placed, mut skipped) = (0, 0);
            for (h, e) in list.iter().zip(host.entities_batch(&hs)?) {
                let e = e.ok_or_else(|| format!("Object {h} is not in the drawing."))?;
                let o = crate::pview::ProjObject::from_entity(&e).ok_or_else(|| format!("Object {h} is not a 3D polyline or a block. Pick 3D polylines or block references."))?;
                if crate::pview::project_objects(&a, &f, std::slice::from_ref(&o)).skipped > 0 {
                    skipped += 1;
                    continue;
                }
                placed += 1;
                if !v.objects.contains(h) {
                    v.objects.push(h.clone());
                }
            }
            let mut note = format!("projected {placed_object}", placed_object = plural(placed, "object"));
            if skipped > 0 {
                note += &format!("; skipped {skipped} not beside the alignment or outside the view's stations");
            }
            notes.push(note);
        }
        if !clear && chosen.is_some() {
            let chosen = chosen.unwrap_or_default();
            if chosen.is_empty() {
                return Err("No such points in the project.".into());
            }
            let (proj, _) = view_projection(&p, &v, &a, &profiles, &chosen);
            v.points.extend(proj.placed.iter().map(|q| q.number));
            v.points.sort_unstable();
            v.points.dedup();
            let mut note = format!("projected {}", plural(proj.placed.len(), "point"));
            let skipped = [(proj.off, "not beside the alignment"), (proj.outside, "outside the view's stations"), (proj.no_z, "without an elevation")];
            let skipped: Vec<String> = skipped.iter().filter(|(n, _)| *n > 0).map(|(n, why)| format!("{n} {why}")).collect();
            if !skipped.is_empty() {
                note += &format!("; skipped {}", skipped.join(", "));
            }
            notes.push(note);
        }
        let note = notes.join("; ");
        let mut views = p.profile_views();
        if let Some(o) = views.iter_mut().find(|o| o.name.eq_ignore_ascii_case(&v.name)) {
            o.points = v.points.clone();
            o.crossings = v.crossings.clone();
            o.objects = v.objects.clone();
            o.featurelines = v.featurelines.clone();
        }
        p.save_profile_views(&views)?;
        host.push_undo(&undo_cmd("RD_PROFILEPROJECT"));
        draw_profile_view(host, &p, &v)?;
        host.bump_geometry();
        host.set_dirty();
        let missing = if v.objects.is_empty() { 0 } else { view_objects(host, &v.objects).1 };
        let missing = if missing > 0 { format!(" ({missing} no longer in the drawing, skipped)") } else { String::new() };
        host.push_info(&format!(
            "Civil-OCS: profile view '{}': {note}; {}, {}, {}{missing} and {} in all.",
            v.name,
            plural(v.points.len(), "point"),
            plural(v.crossings.len(), "crossing alignment"),
            plural(v.objects.len(), "object"),
            plural(v.featurelines.len(), "feature line")
        ));
        Ok(())
    });
}

/// `RD_PROFILEPROJECT`'s arguments as the typed form reads them.
#[derive(Debug, Default, PartialEq)]
struct ProjectArgs {
    /// The options as given (a view pick re-runs the command with them).
    opts: Vec<(String, String)>,
    hex: Option<String>,
    /// The view's name: the words, or VIEW= as typed.
    view: String,
    clear: bool,
    /// GROUP=, as typed.
    group: Option<String>,
    /// POINTS=, as point numbers.
    range: Option<Vec<u32>>,
    /// ALIGN=, as typed.
    aligns: Vec<String>,
    /// PROFILE=, as typed.
    profile: Option<String>,
    /// OBJ=, as upper-case hex handles without repeats.
    objs: Option<Vec<String>>,
    /// FEAT=, feature line names as typed.
    feats: Vec<String>,
}

/// `args` as `RD_PROFILEPROJECT` reads them. Shared with
/// [`ProjectDialog`], so its line reads as the typed form does.
fn project_args(args: &str) -> Result<ProjectArgs, String> {
    let (opts, hex, rest) = split_args(args);
    let mut words: Vec<&str> = rest.split_whitespace().collect();
    let clear = words.iter().position(|w| w.eq_ignore_ascii_case("CLEAR")).map(|i| words.remove(i)).is_some();
    let mut out = ProjectArgs { hex, view: words.join(" "), clear, ..Default::default() };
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
            _ => return Err(format!("Unknown option '{k}' (VIEW, POINTS, GROUP, ALIGN, PROFILE, OBJ, FEAT)")),
        }
    }
    if out.group.is_some() && out.range.is_some() {
        return Err("Give POINTS= or GROUP=, not both.".into());
    }
    if out.profile.is_some() && (out.aligns.is_empty() || out.clear) {
        return Err("PROFILE= goes with ALIGN= (the crossing alignments' profile to mark).".into());
    }
    out.opts = opts;
    Ok(out)
}

/// What the [`ProjectDialog`] projects onto the view.
#[derive(Debug, Clone, Copy, PartialEq)]
enum ProjectWhat {
    Pick,
    Points,
    Group,
    Align,
    Clear,
}

impl ProjectWhat {
    const ALL: [Self; 5] = [Self::Pick, Self::Points, Self::Group, Self::Align, Self::Clear];
    fn label(self) -> &'static str {
        match self {
            Self::Pick => "Pick objects (3D polylines, blocks)",
            Self::Points => "Point numbers (typed below)",
            Self::Group => "A point group (chosen below)",
            Self::Align => "Crossing alignments (typed below)",
            Self::Clear => "Remove everything projected",
        }
    }
}

/// Whether the typed line carries a **new** `name` as a `_`-for-space
/// token: single spaces between words and no real `_` (a new name's `_`
/// would read as a space). Names of existing objects use
/// [`carried_token`] instead.
fn carries(name: &str) -> bool {
    !name.is_empty() && !name.contains('_') && name.split_whitespace().collect::<Vec<_>>().join(" ") == name
}

/// What OK does with the project dialog's values: dispatch the typed line
/// now, or keep it (its view) for the object pick.
enum ProjectOk {
    Dispatch(String),
    Pick { target: String, label: String },
}

/// The bare `RD_PROFILEPROJECT` dialog: the view, what to project onto it
/// (picked objects, a range of points, a point group, crossing alignments
/// with an optional profile to mark, or CLEAR) and one value for the
/// range, group or alignment list. OK builds the typed line, reads it back
/// through [`project_args`] and dispatches it when it reads as chosen;
/// with Pick objects it keeps the line and picks the 3D polylines and
/// blocks itself ([`PickObjects`]), whose Enter dispatches once: a
/// dispatched line ends with an Enter that would cancel a pick it started.
/// A refusal reopens the dialog with the message and the values as given.
/// Cancel changes nothing.
struct ProjectDialog {
    /// The project's views as (name, alignment, points, crossings, objects).
    views: Vec<(String, String, usize, usize, usize)>,
    /// The project's named alignments.
    aligns: Vec<String>,
    /// Every profile as (alignment, profile name).
    profiles: Vec<(String, String)>,
    /// Distinct profile names, offered for PROFILE=.
    names: Vec<String>,
    /// The project's points, to check groups and ranges.
    store: civil_engine::points::PointStore,
    /// `views[view]`.
    view: usize,
    what: ProjectWhat,
    /// The range, group or alignment list.
    value: String,
    /// 0 is none, then `names[profile - 1]`.
    profile: usize,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfProfileDialog::closed`).
    closed: bool,
    /// After OK with Pick objects: the object pick.
    then: Option<PickObjects>,
}

impl ProjectDialog {
    fn from_project(p: &Project) -> Result<Self, String> {
        let views = p.profile_views().into_iter().map(|v| (v.name, v.alignment, v.points.len(), v.crossings.len(), v.objects.len())).collect();
        let aligns: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
        let profiles: Vec<(String, String)> = aligns.iter().flat_map(|a| p.profiles(a).into_iter().map(move |f| (a.clone(), f.name))).collect();
        Ok(Self::new(views, aligns, profiles, p.points()?))
    }

    fn new(views: Vec<(String, String, usize, usize, usize)>, aligns: Vec<String>, profiles: Vec<(String, String)>, store: civil_engine::points::PointStore) -> Self {
        let mut names: Vec<String> = Vec::new();
        for (_, f) in &profiles {
            if !names.iter().any(|n| n.eq_ignore_ascii_case(f)) {
                names.push(f.clone());
            }
        }
        Self { views, aligns, profiles, names, store, view: 0, what: ProjectWhat::Pick, value: String::new(), profile: 0, error: None, closed: false, then: None }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Project Objects to Profile View").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let groups = if self.store.groups.is_empty() {
            "none".to_owned()
        } else {
            self.store.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(", ")
        };
        let now = self.views.iter().map(|(v, _, n, c, o)| format!("{v}: {}, {}, {}", plural(*n, "point"), plural(*c, "crossing alignment"), plural(*o, "object"))).collect::<Vec<_>>().join("; ");
        d.with_control(DialogControl::InfoText {
            text: format!(
                "Projects onto the view: points (an X at their elevation), crossing alignments (a line, and a circle at the profile's elevation) \
                 or picked 3D polylines and blocks. They are saved with the view and redrawn with it. \
                 The project has {}; groups: {groups}. Projected now: {now}.",
                plural(self.store.points.len(), "point")
            ),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "view".into(), label: "Profile view:".into(), options: self.views.iter().map(|(v, a, ..)| format!("{v} (of {a})")).collect(), default_index: self.view })
        .with_control(DialogControl::Choice {
            id: "what".into(),
            label: "Project:".into(),
            options: ProjectWhat::ALL.iter().map(|m| m.label().to_owned()).collect(),
            default_index: ProjectWhat::ALL.iter().position(|m| *m == self.what).unwrap_or(0),
        })
        .with_control(DialogControl::Text { id: "value".into(), label: "Point numbers (10-20,25) or alignments (A, B):".into(), default: if self.what == ProjectWhat::Group { String::new() } else { self.value.clone() } })
        .with_control(super::group_pick::one_control("Point group", &super::group_pick::names(&self.store), if self.what == ProjectWhat::Group { &self.value } else { "" }))
        .with_control(DialogControl::Choice {
            id: "profile".into(),
            label: "Crossing alignments' profile:".into(),
            options: std::iter::once("None".to_owned()).chain(self.names.iter().cloned()).collect(),
            default_index: self.profile,
        })
        .submit_label("Project")
    }

    /// Keep the submitted values, then what OK does with them: dispatch the
    /// line now, or keep it for the object pick, or why the command would
    /// refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<ProjectOk, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("view") {
            if *index < self.views.len() {
                self.view = *index;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("what") {
            if let Some(m) = ProjectWhat::ALL.get(*index) {
                self.what = *m;
            }
        }
        if let Some(DialogValue::Text(t)) = values.get("value") {
            self.value = t.trim().to_owned();
        }
        // The group comes from its list (U5); a dialog answered without
        // the list gives it in the value, as before.
        if self.what == ProjectWhat::Group {
            if let Some(g) = super::group_pick::one_read(&super::group_pick::names(&self.store), values) {
                self.value = g;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("profile") {
            if *index <= self.names.len() {
                self.profile = *index;
            }
        }
        let (view, on) = (self.views[self.view].0.as_str(), self.views[self.view].1.as_str());
        // A chosen name goes as a `_`-for-space token; a real `_` is kept,
        // and the read-back below refuses one that reads another object.
        let Some(view_token) = carried_token(view) else {
            return Err(format!("'{view}': the typed line can't carry this view's name in VIEW= (single spaces between words; no = or #)"));
        };
        let profile = (self.profile > 0).then(|| self.names[self.profile - 1].as_str());
        if profile.is_some() && self.what != ProjectWhat::Align {
            return Err("a profile goes with crossing alignments only; set it to None".into());
        }
        let mut line = format!("RD_PROFILEPROJECT VIEW={view_token}");
        let (mut group, mut aligns) = (None, Vec::new());
        match self.what {
            // The value box is only read by the other modes: a typed range
            // left there would be ignored (Pick) or clear everything (Clear).
            ProjectWhat::Pick | ProjectWhat::Clear if !self.value.is_empty() => {
                return Err(format!("'{}' is not used with {}; clear the value box, or choose point numbers, a point group or crossing alignments.", self.value, if self.what == ProjectWhat::Pick { "Pick objects" } else { "Remove everything projected" }));
            }
            ProjectWhat::Pick => {}
            ProjectWhat::Clear => line += " CLEAR",
            ProjectWhat::Points => {
                // Spaces beside , and - are dropped; any others split the token.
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
            ProjectWhat::Group => {
                let g = self.value.as_str();
                if g.is_empty() {
                    return Err("Give the point group's name (* for every point).".into());
                }
                if g == "*" {
                    // As typed: GROUP=* takes every point.
                    line += " GROUP=*";
                    group = Some("*".to_owned());
                } else {
                let Some(stored) = self.store.group(g) else {
                    return Err(format!("No point group named '{g}' (groups: {})", self.store.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(", ")));
                };
                let g = stored.name.as_str();
                let Some(group_token) = carried_token(g) else {
                    return Err(format!("'{g}': the typed line can't carry this group's name in GROUP= (single spaces between words; no = or #)"));
                };
                line += &format!(" GROUP={group_token}");
                group = Some(stored.name.clone());
                }
            }
            ProjectWhat::Align => {
                for n in self.value.split(',').map(str::trim).filter(|n| !n.is_empty()) {
                    let Some(a) = self.aligns.iter().find(|a| a.eq_ignore_ascii_case(n)) else {
                        return Err(format!("No alignment named '{n}'"));
                    };
                    if a.eq_ignore_ascii_case(on) {
                        return Err(format!("'{a}' is the view's own alignment"));
                    }
                    // ALIGN= is a comma-separated list, so a `,` in the
                    // name splits it; the rest is the same token rule.
                    if carried_token(a).filter(|_| !a.contains(',')).is_none() {
                        return Err(format!("'{a}': the typed line can't carry this alignment's name in ALIGN= (single spaces between words; no =, # or ,)"));
                    }
                    if let Some(f) = profile {
                        if !self.profiles.iter().any(|(x, g)| x == a && g.eq_ignore_ascii_case(f)) {
                            return Err(format!("Alignment '{a}' has no profile '{f}'"));
                        }
                    }
                    if !aligns.contains(a) {
                        aligns.push(a.clone());
                    }
                }
                if aligns.is_empty() {
                    return Err("Give the crossing alignments, such as Main Road, Ramp.".into());
                }
                line += &format!(" ALIGN={}", aligns.iter().map(|a| a.replace(' ', "_")).collect::<Vec<_>>().join(","));
                if let Some(f) = profile {
                    let Some(profile_token) = carried_token(f) else {
                        return Err(format!("'{f}': the typed line can't carry this profile's name in PROFILE= (single spaces between words; no = or #)"));
                    };
                    line += &format!(" PROFILE={profile_token}");
                }
            }
        }
        // The typed form's own reading of the line OK would dispatch.
        let read = project_args(line.strip_prefix("RD_PROFILEPROJECT ").unwrap())?;
        let pick = !read.clear && read.group.is_none() && read.range.is_none() && read.aligns.is_empty() && read.objs.is_none();
        // Each typed name must read back as the one chosen: the view, the
        // crossing alignments and the marked profile, by find_named.
        let view_names: Vec<&str> = self.views.iter().map(|v| v.0.as_str()).collect();
        let read_view = find_named(&view_names, &read.view).map(|i| view_names[i]);
        let read_aligns: Vec<&str> = read.aligns.iter().map(|n| find_named(&self.aligns, n).map_or(n.as_str(), |i| self.aligns[i].as_str())).collect();
        let read_profile = read.profile.as_deref().and_then(|n| find_named(&self.names, n).map(|i| self.names[i].as_str()));
        let ok = read_view == Some(view)
            && read.hex.is_none()
            && read.clear == (self.what == ProjectWhat::Clear)
            && pick == (self.what == ProjectWhat::Pick)
            && read.group.as_deref().and_then(|g| if g == "*" { Some(g) } else { self.store.group(g).map(|g| g.name.as_str()) }) == group.as_deref()
            && read_aligns.iter().copied().eq(aligns.iter().map(String::as_str))
            && read_profile == profile;
        if !ok {
            return Err(format!("the typed line '{line}' would read other values"));
        }
        // Pick objects goes on to the picks, as the typed line with nothing
        // to project does; the view token is its target.
        Ok(if self.what == ProjectWhat::Pick {
            ProjectOk::Pick { target: format!("VIEW={view_token}"), label: format!("profile view '{view}'") }
        } else {
            ProjectOk::Dispatch(line)
        })
    }
}

impl InteractiveCommand for ProjectDialog {
    fn prompt(&self) -> String {
        if let Some(t) = &self.then {
            return t.prompt();
        }
        match &self.error {
            Some(e) => format!("RD_PROFILEPROJECT  {e}. Fix the values:"),
            None => "RD_PROFILEPROJECT  Project objects to profile view:".into(),
        }
    }
    fn needs_object_pick(&self) -> bool {
        self.then.as_ref().is_some_and(|t| t.needs_object_pick())
    }
    /// After OK with Pick objects, the clicks are the typed [`PickObjects`]'.
    fn on_object_pick(&mut self, handle: Handle, pt: [f64; 3]) -> CommandStep {
        match self.then.as_mut() {
            Some(t) => t.on_object_pick(handle, pt),
            None => CommandStep::NeedPoint,
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        self.then.as_mut().map(|t| t.on_point(pt)).unwrap_or(CommandStep::NeedPoint)
    }
    /// An Enter while the dialog is open keeps it; at the object picks it is
    /// the typed form's Enter (project every pick once, or end with none);
    /// once answered it ends.
    fn on_enter(&mut self) -> CommandStep {
        match self.then.as_mut() {
            Some(t) => {
                let step = t.on_enter();
                // The host's script ends here: a later Enter must not run
                // the same picks again.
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
            Ok(ProjectOk::Pick { target, label }) => {
                // Keep the line and pick the objects here: a Dispatch may
                // not lead into start_interactive, or the host's Enter
                // cancels the pick.
                self.closed = true;
                self.error = None;
                self.then = Some(PickObjects::new(target, label));
                CommandStep::NeedPoint
            }
            Ok(ProjectOk::Dispatch(line)) => {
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

/// `RD_PROFILELIST [alignment | *]`: profiles and views of one alignment or
/// all, printed. Bare (as from the ribbon) it also shows them in a table
/// dialog (A14: the Project Browser has the profiles, but not the views'
/// corners and exaggeration beside them); an alignment or `*` only prints.
pub fn profile_list(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let bare = args.trim().is_empty();
        let args = if args.trim() == "*" { "" } else { args };
        // The dialog's two tables, filled as the lines are printed.
        let (mut profile_rows, mut view_rows) = (Vec::new(), Vec::new());
        // A typed name finds the alignment as elsewhere (`_` as a space, case
        // ignored); an unknown one is refused, not listed as having none.
        let mut names_filter: Option<String> = None;
        let names: Vec<String> = if args.trim().is_empty() {
            p.alignments().into_iter().filter_map(|a| a.name).collect()
        } else {
            let d = p.alignment(args.trim())?;
            let n = d.name.unwrap_or_else(|| args.trim().to_owned());
            names_filter = Some(n.clone());
            vec![n]
        };
        let mut count = 0;
        for a in names {
            for pr in p.profiles(&a) {
                count += 1;
                let kind = match &pr.source {
                    civil_engine::profile::Source::Surface { surface, offset } if *offset != 0.0 => format!("surface {surface}, offset {offset}"),
                    civil_engine::profile::Source::Surface { surface, .. } => format!("surface {surface}"),
                    civil_engine::profile::Source::Layout => "design".into(),
                };
                // As the alignment shows them (its equations applied), in
                // the one station format, as RD_ALIGNLIST writes its own.
                let shown = p.alignment(&a).ok().and_then(|d| civil_engine::alignment::Alignment::new(&d).ok());
                let sta = |q: Option<&civil_engine::profile::Pvi>| {
                    let s = q.map_or(0.0, |q| q.station);
                    draw::format_station(shown.as_ref().map_or(s, |a| a.internal_to_station(s)), 2)
                };
                host.push_output(&format!("  {a} / {}: {kind}, {} PVIs, stations {} to {}", pr.name, pr.pvis.len(), sta(pr.pvis.first()), sta(pr.pvis.last())));
                profile_rows.push(vec![a.clone(), pr.name.clone(), kind, pr.pvis.len().to_string(), sta(pr.pvis.first()), sta(pr.pvis.last())]);
            }
        }
        // With an alignment named, only its views are listed.
        let wanted = names_filter.as_deref();
        for v in p.profile_views() {
            if wanted.is_some_and(|w| !v.alignment.eq_ignore_ascii_case(w)) {
                continue;
            }
            host.push_output(&format!("  view {} of {} at ({:.3}, {:.3}), ×{}", v.name, v.alignment, v.origin[0], v.origin[1], v.vexag));
            view_rows.push(vec![v.name.clone(), v.alignment.clone(), format!("{:.3}, {:.3}", v.origin[0], v.origin[1]), format!("{}", v.vexag)]);
        }
        host.push_info(&format!("Civil-OCS: {count_profile}.", count_profile = plural(count, "profile")));
        if bare && !(profile_rows.is_empty() && view_rows.is_empty()) {
            use super::list_dialog::{ListDialog, ListPart};
            let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
            let note = format!("{}, {}.", plural(profile_rows.len(), "profile"), plural(view_rows.len(), "profile view"));
            let parts = vec![
                ListPart { label: "Profiles".into(), headers: vec!["Alignment", "Profile", "Source", "PVIs", "From station", "To station"], rows: profile_rows },
                ListPart { label: "Profile views".into(), headers: vec!["View", "Alignment", "Corner (x, y)", "Vertical exaggeration"], rows: view_rows },
            ];
            host.start_interactive(crate::commands::polished(Box::new(ListDialog::new("RD_PROFILELIST", "List Profiles", note, parts))));
        }
        Ok(())
    });
}

/// The profile view named, the one a picked entity belongs to, or the
/// project's only view; `None` when the user has to pick one.
pub(super) fn find_view(host: &dyn HostApi, p: &Project, name: &str, hex: Option<&str>) -> Result<Option<crate::pview::ProfileView>, String> {
    let views = p.profile_views();
    if let Some(h) = hex {
        let h = u64::from_str_radix(h, 16).map_err(|_| format!("bad handle '{h}'"))?;
        return match Tag::picked(host, Handle::from(h)) {
            // A picked view, or one of its profile lines (whose tag names
            // the view it was drawn by). A stored name: exact, then
            // ignoring case.
            Some(t) if matches!(t.kind.as_str(), "PVIEW" | "PROFILE") => {
                let picked = if t.kind == "PVIEW" { t.name.clone() } else { t.owner.clone().unwrap_or_default() };
                let names: Vec<&str> = views.iter().map(|v| v.name.as_str()).collect();
                find_stored(&names, &picked).map(|i| views[i].clone()).map(Some).ok_or_else(|| format!("Profile view '{picked}' is no longer in the project"))
            }
            _ => Err("That is not part of a profile view drawn by Civil-OCS.".into()),
        };
    }
    if !name.is_empty() {
        // A typed name: exact, `_` as a space, then ignoring case.
        let names: Vec<&str> = views.iter().map(|v| v.name.as_str()).collect();
        return find_named(&names, name).map(|i| views[i].clone()).map(Some).ok_or_else(|| format!("No profile view named '{name}'"));
    }
    match views.len() {
        0 => Err("No profile views. Make one with RD_PROFILEVIEW.".into()),
        1 => Ok(views.into_iter().next()),
        _ => Ok(None),
    }
}

/// Pick a drawn profile view, then re-dispatch `<command> [args] #<handle>`.
pub(super) struct PickView {
    command: &'static str,
    args: String,
}

impl InteractiveCommand for PickView {
    fn prompt(&self) -> String {
        format!("{}  Select {A_PROFILE_VIEW}:", self.command)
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

impl PickView {
    /// Ask for the view, or take the selected one ([`start_pick`]).
    pub(super) fn start(self, host: &mut dyn HostApi) {
        start_pick(host, A_PROFILE_VIEW, self);
    }
    #[cfg(test)]
    pub(super) fn for_test(command: &'static str, args: &str) -> Self {
        Self { command, args: args.to_owned() }
    }
}

/// Pick 3D polylines and blocks to project onto a profile view; Enter
/// projects them with one `OBJ=` line.
pub(super) struct PickObjects {
    /// The view on the line: `VIEW=<name>`, or `#<handle>` of its grid.
    target: String,
    label: String,
    picked: Vec<Handle>,
}

impl PickObjects {
    pub(super) fn new(target: String, label: String) -> Self {
        Self { target, label, picked: Vec::new() }
    }
}

impl PickTarget for PickObjects {
    fn set_target(&mut self, target: String) {
        self.target = target;
        self.label = "the selected profile view".into();
    }
}

impl InteractiveCommand for PickObjects {
    fn prompt(&self) -> String {
        format!("RD_PROFILEPROJECT  {}: select 3D polylines or blocks to project ({} picked), Enter to project them:", self.label, self.picked.len())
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
        CommandStep::Dispatch(line(&["RD_PROFILEPROJECT", &format!("OBJ={}", hs.join(",")), &self.target]))
    }
}

/// `RD_PVI [view] [NAME=FG] [L=<length>[,…] | K=<K>[,…]]`: lay out a
/// design profile by clicking PVIs in a profile view, from left to right
/// (Civil 3D's Profile Creation Tools, curves off, all alike or one list);
/// Enter saves it and redraws the view. Every PVI between the ends gets a
/// parabola of length L, or of the given K: one value for all, or one per
/// interior PVI in click order (`-` or 0: no curve there), as
/// RD_ALIGNLAYOUT's `R=`; edit them one by one with RD_PROFEDIT. No
/// arguments opens [`PviDialog`].
pub fn pvi(host: &mut dyn HostApi, args: &str) {
    use civil_engine::profile::{Profile, ProfileData, Pvi, Source};
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            // Several views, one of them selected: the clicks go to it,
            // with no view pick after the dialog.
            let selected = if p.profile_views().len() > 1 { use_selected(host, A_PROFILE_VIEW).map(|h| format!("{:X}", u64::from(h))) } else { None };
            let d = PviDialog::from_project(host, &p, selected.as_deref())?;
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let (opts, hex, name) = split_args(args);
        let PviArgs { name: pname, curve, mut pts, xys } = pvi_args(args)?;
        let Some(view) = find_view(host, &p, &name, hex.as_deref())? else {
            if pts.is_some() || xys.is_some() {
                PickView { command: "RD_PVI", args: opts_text(&opts) }.start(host);
            } else {
                pick_first(host, "RD_PVI", A_PROFILE_VIEW, PickViewPoints::new("RD_PVI", opts_text(&opts)));
            }
            return Ok(());
        };
        let a = load(host, &view.alignment)?;
        let (s0, s1) = (a.internal_start(), a.internal_start() + a.length);
        // XYS=: the clicks after a view pick, as plan points (PickViewPoints).
        let clicked = xys.is_some();
        if let Some(xys) = xys {
            let frame = crate::pview::Frame::new(&a, &p.profiles(&view.alignment), &view);
            let mut list = Vec::new();
            for xy in xys.split('/').filter(|x| !x.is_empty()) {
                let q = xy_point("XYS", xy)?;
                let (s, z) = frame.sta_z(&view, q.e, q.n);
                list.push(format!("{s:.4}:{z:.4}"));
            }
            pts = Some(list.join("/"));
        }
        let Some(pts) = pts else {
            let frame = crate::pview::Frame::new(&a, &p.profiles(&view.alignment), &view);
            let opts = opts_text(&opts);
            host.start_interactive(crate::commands::polished(Box::new(PickPvis { view, frame, picks: Vec::new(), opts, s0, s1, warn: None })));
            return Ok(());
        };
        let mut pvis: Vec<Pvi> = Vec::new();
        for pair in pts.split('/').filter(|x| !x.is_empty()) {
            let (s, z) = pair.split_once(':').ok_or("bad PVI list")?;
            pvis.push(Pvi::new(s.parse().map_err(|_| "bad PVI list")?, z.parse().map_err(|_| "bad PVI list")?));
        }
        // A click on an end lands on the end: `PTS=`/`XYS=` carry 4
        // decimals, and rounding can push the value past the 1e-6 check
        // (#2227: 238.2240 read as outside an end at 238.22396).
        for q in pvis.iter_mut() {
            q.station = snap_to_alignment_end(q.station, s0, s1);
        }
        if clicked {
            // A clicked PVI outside drops only itself: the other picks are
            // kept and the profile is still made from them.
            let mut dropped = Vec::new();
            pvis.retain(|q| {
                let inside = q.station >= s0 - 1e-6 && q.station <= s1 + 1e-6;
                if !inside {
                    dropped.push(q.station);
                }
                inside
            });
            for s in dropped {
                host.push_output(&format!("  A picked PVI at station {} is off the alignment ({} to {}); that pick was dropped.", draw::format_station(s, 2), draw::format_station(s0, 2), draw::format_station(s1, 2)));
            }
            if pvis.len() < 2 {
                return Err(format!("{} of the picked PVIs are on the alignment ({} to {}); pick at least two inside the view.", pvis.len(), draw::format_station(s0, 2), draw::format_station(s1, 2)));
            }
        } else if let Some(q) = pvis.iter().find(|q| q.station < s0 - 1e-6 || q.station > s1 + 1e-6) {
            return Err(format!("A PVI at station {} is off the alignment ({} to {}); pick inside the view.", draw::format_station(q.station, 2), draw::format_station(s0, 2), draw::format_station(s1, 2)));
        }
        let n = pvis.len();
        pvi_apply_curves(&mut pvis, curve.as_ref())?;
        // Too-long curves: say which, rather than saving a broken profile.
        Profile::build(&pvis).map_err(|e| format!("{}. Pick PVIs from left to right, with room for the curves (or a smaller L/K).", e.message(&shown(&a))))?;
        // No NAME=: the alignment's next free `<alignment> - FG n` (so a
        // bare run adds a profile rather than replacing one).
        let pname = pname.unwrap_or_else(|| default_design_name(&p, &view.alignment));
        let pname = p.profile_name(&view.alignment, &pname);
        let prof = ProfileData { name: pname.clone(), alignment: view.alignment.clone(), desc: None, source: Source::Layout, pvis, gaps: Vec::new(), offset_of: None, superimposed_of: None };
        let replaced = p.save_profile(&prof)?;
        // Laid out in a view with a fixed choice of profiles (`PROFILES=`):
        // the view it was drawn in shows it. Other such views do not.
        if !view.shows(&pname) {
            let mut views = p.profile_views();
            if let Some(list) = views.iter_mut().find(|o| o.name.eq_ignore_ascii_case(&view.name)).and_then(|o| o.profiles.as_mut()) {
                list.push(pname.clone());
                p.save_profile_views(&views)?;
                host.push_output(&format!("  Profile view '{}' now shows '{pname}' too.", view.name));
            }
        }
        host.push_undo(&undo_cmd("RD_PVI"));
        redraw_views(host, &p, Some(&view.alignment))?;
        refresh_profile_dependents(host, &p, &view.alignment, &pname);
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!(
            "Civil-OCS: {} design profile '{pname}' of '{}' with {n} PVIs. Its curves are edited in {}.",
            if replaced { "replaced" } else { "created" },
            view.alignment,
            ribbon_path("RD_PROFEDIT")
        ));
        next_in_job(host, "RD_PVI");
        Ok(())
    });
}

/// `PTS=` and `XYS=` carry stations at 4 decimals (`{s:.4}`), but the
/// alignment check allows 1e-6: a click on the end can round to a station
/// just past it. A station within half of the carried unit of an end is
/// that end.
pub(super) fn snap_to_alignment_end(station: f64, s0: f64, s1: f64) -> f64 {
    const HALF_UNIT: f64 = 0.5e-4;
    if (station - s0).abs() <= HALF_UNIT {
        s0
    } else if (station - s1).abs() <= HALF_UNIT {
        s1
    } else {
        station
    }
}

/// `Station <displayed> is off the alignment (<first> to <last>)` for an
/// internal station outside `a`'s ends, or `None` when it is on them.
fn off_alignment(a: &Alignment, s: f64) -> Option<String> {
    let (s0, s1) = (a.internal_start(), a.internal_start() + a.length);
    (s < s0 - 1e-6 || s > s1 + 1e-6).then(|| {
        format!(
            "Station {} is off the alignment ({} to {})",
            draw::format_station(a.internal_to_station(s), 2),
            draw::format_station(a.internal_to_station(s0), 2),
            draw::format_station(a.internal_to_station(s1), 2)
        )
    })
}

/// `RD_PVI`'s options as the typed form reads them.
#[derive(Debug, PartialEq)]
struct PviArgs {
    /// `NAME=` with `_` read as spaces; `None` is the default, the view's
    /// alignment's next `<alignment> - FG n` ([`default_design_name`]).
    name: Option<String>,
    curve: Option<PviCurves>,
    pts: Option<String>,
    xys: Option<String>,
}

/// `RD_PVI`'s curves from `L=` or `K=`: one value for every PVI between
/// the ends, or one per interior PVI in click order, as RD_ALIGNLAYOUT's
/// `R=`. `-` or 0 is no curve there.
#[derive(Debug, Clone, PartialEq)]
struct PviCurves {
    /// The values are K; else they are curve lengths.
    by_k: bool,
    /// One value, or one per interior PVI (`None`: no curve there).
    values: Vec<Option<f64>>,
}

impl PviCurves {
    /// `key` is `L` or `K`; `v` its comma-separated list.
    fn parse(key: &str, v: &str) -> Result<Self, String> {
        let what = if key == "K" { "a K value (a number above 0, or - for no curve)" } else { "a curve length (a number above 0, or - for no curve)" };
        let values = v
            .split(',')
            .map(|t| {
                let t = t.trim();
                if t == "-" {
                    return Ok(None);
                }
                let x = t.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0).ok_or_else(|| format!("{key}={v}: '{t}' is not {what}"))?;
                Ok((x > 0.0).then_some(x))
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Self { by_k: key == "K", values })
    }

    fn key(&self) -> &'static str {
        if self.by_k { "K" } else { "L" }
    }

    /// The curve a value makes.
    fn curve(&self, x: Option<f64>) -> Option<civil_engine::profile::VCurve> {
        use civil_engine::profile::VCurve;
        x.map(|x| VCurve::Parabola { length: (!self.by_k).then_some(x), k: self.by_k.then_some(x) })
    }
}

/// Give each PVI of `pvis` between the ends its curve from `curves`
/// (`None`: no curves): the one value for all, or one per interior PVI in
/// click order. A list of another length is refused, as RD_ALIGNLAYOUT
/// refuses `R=`/`L=`; overlapping curves are refused by the
/// `Profile::build` after this.
fn pvi_apply_curves(pvis: &mut [civil_engine::profile::Pvi], curves: Option<&PviCurves>) -> Result<(), String> {
    let Some(c) = curves else { return Ok(()) };
    let inner = pvis.len().saturating_sub(2);
    if c.values.len() > 1 && c.values.len() != inner {
        return Err(format!(
            "{}= has {} values but the profile has {inner} PVI{} between the first and last: give one value for all, or one per interior PVI in click order",
            c.key(),
            c.values.len(),
            if inner == 1 { "" } else { "s" }
        ));
    }
    let at = |i: usize| if c.values.len() == 1 { c.values[0] } else { c.values.get(i).copied().flatten() };
    for i in 1..pvis.len().saturating_sub(1) {
        pvis[i].curve = c.curve(at(i - 1));
    }
    Ok(())
}

fn pvi_args(args: &str) -> Result<PviArgs, String> {
    let (opts, _, _) = split_args(args);
    let mut out = PviArgs { name: None, curve: None, pts: None, xys: None };
    for (k, v) in &opts {
        match k.as_str() {
            "NAME" => out.name = Some(v.replace('_', " ")),
            "L" | "K" => out.curve = Some(PviCurves::parse(k, v)?),
            "PTS" => out.pts = Some(v.clone()),
            "XYS" => out.xys = Some(v.clone()),
            _ => return Err(format!("Unknown option '{k}' (NAME, L, K)")),
        }
    }
    Ok(out)
}

/// The next free design profile name on `alignment`: `<alignment> - FG 1`,
/// `- FG 2`, … ([`civil_engine::names::default_name`]). Every command that
/// lays out a design profile defaults to it, so their numbers run together.
pub(super) fn default_design_name(p: &Project, alignment: &str) -> String {
    let used: Vec<String> = p.profiles(alignment).into_iter().map(|f| f.name).collect();
    civil_engine::names::default_name(alignment, civil_engine::names::DESIGN_PROFILE, &used)
}

/// The bare `RD_PVI` dialog: the design profile's NAME (the view's
/// alignment's next `<alignment> - FG n` when the view is known, else
/// blank, which the command fills in the same way once the view is picked)
/// and its curves (None, or every PVI between the ends by L or by K, with
/// one value or one per interior PVI). OK builds the typed line
/// `RD_PVI [NAME=…] [L=…|K=…]` and reads it back through [`pvi_args`]; when
/// it reads as chosen the dialog goes on to the view pick (several views)
/// and the clicks itself, as the typed form does, and Enter dispatches
/// once with `PTS=` or `XYS=`: a Dispatch
/// into a prompt would be cancelled by the host's Enter (see
/// `PickAlignmentThenPoint`). A profile of that name on the view's
/// alignment is replaced (as typed): with one view the dialog asks first
/// ([`PviDialog::replaces`], batch 9). Cancel changes nothing.
struct PviDialog {
    /// Every profile as (alignment, name), to ask before one is replaced.
    profiles: Vec<(String, String)>,
    name: String,
    /// 0 None, 1 L, 2 K.
    curve: usize,
    value: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfProfileDialog::closed`).
    closed: bool,
    /// What OK goes on to; taken then.
    next: Option<PviNext>,
    /// After OK: the clicks, as the typed form takes them.
    then: Option<Box<dyn InteractiveCommand>>,
    /// Batch 9: Next named a profile the view's alignment already has.
    /// The question, and the line that waits for its answer.
    confirm: Option<(String, String)>,
}

/// Where [`PviDialog`]'s clicks go: the project's only view, or a view
/// pick first. `One` holds the view, its frame and the alignment's
/// internal station range.
enum PviNext {
    One(Box<(crate::pview::ProfileView, crate::pview::Frame, f64, f64)>),
    Pick,
}

impl PviNext {
    /// The clicks for the typed options `opts`, as `pvi` starts them.
    fn start(self, opts: String) -> Box<dyn InteractiveCommand> {
        match self {
            PviNext::One(b) => {
                let (view, frame, s0, s1) = *b;
                Box::new(PickPvis { view, frame, picks: Vec::new(), opts, s0, s1, warn: None })
            }
            PviNext::Pick => Box::new(PickFirst::new("RD_PVI", A_PROFILE_VIEW, PickViewPoints::new("RD_PVI", opts))),
        }
    }
}

/// The Design Profile by PVIs dialog's one help line (A25).
const PVI_HELP: &str = "After Next, click the PVIs left to right, then Enter.";

const PVI_CURVES: [&str; 3] = ["None", "Length (m)", "K value"];

impl PviDialog {
    fn new(profiles: Vec<(String, String)>, next: PviNext) -> Self {
        // The view's alignment is known only with one view: its next
        // default. With a pick to come, blank means the same for the
        // picked view's alignment.
        let name = match &next {
            PviNext::One(b) => {
                let used: Vec<&str> = profiles.iter().filter(|(a, _)| a.eq_ignore_ascii_case(&b.0.alignment)).map(|(_, n)| n.as_str()).collect();
                civil_engine::names::default_name(&b.0.alignment, civil_engine::names::DESIGN_PROFILE, &used)
            }
            PviNext::Pick => String::new(),
        };
        Self { profiles, name, curve: 0, value: String::new(), error: None, closed: false, next: Some(next), then: None, confirm: None }
    }

    /// Refuses as the typed form does with no profile views. `picked`: a
    /// piece of the view selected when the command started (`#hex`), which
    /// then is the view, as after a pick.
    fn from_project(host: &dyn HostApi, p: &Project, picked: Option<&str>) -> Result<Self, String> {
        let next = match find_view(host, p, "", picked)? {
            Some(view) => {
                let a = load(host, &view.alignment)?;
                let frame = crate::pview::Frame::new(&a, &p.profiles(&view.alignment), &view);
                PviNext::One(Box::new((view, frame, a.internal_start(), a.internal_start() + a.length)))
            }
            None => PviNext::Pick,
        };
        let profiles = p.alignments().into_iter().filter_map(|d| d.name).flat_map(|a| p.profiles(&a).into_iter().map(move |f| (a.clone(), f.name))).collect();
        let mut d = Self::new(profiles, next);
        // A view pick to come, but every view is of one alignment: the
        // name is known all the same (user, 2026-12-02: shown where it can
        // be known). Views of several alignments: blank, filled by the
        // command once the view is picked.
        if d.name.is_empty() {
            let views = p.profile_views();
            if let Some(first) = views.first().filter(|f| views.iter().all(|v| v.alignment.eq_ignore_ascii_case(&f.alignment))) {
                d.name = default_design_name(p, &first.alignment);
            }
        }
        Ok(d)
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Design Profile by PVIs").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        // One help line, then plain labels with their units (A25). With
        // one view the name box holds the default; with a view pick to
        // come, the label says what a blank name becomes.
        let name = if matches!(self.next, Some(PviNext::Pick)) { "Name (blank: '<alignment> - FG n')" } else { "Name" };
        d.with_control(DialogControl::InfoText { text: PVI_HELP.into(), align_h: None })
            .with_control(DialogControl::Text { id: "name".into(), label: name.into(), default: self.name.clone() })
            .with_control(DialogControl::Choice { id: "curve".into(), label: "Vertical curves".into(), options: PVI_CURVES.iter().map(|s| s.to_string()).collect(), default_index: self.curve })
            .with_control(DialogControl::Text { id: "value".into(), label: "Length or K (one, or a list: 100,80,-)".into(), default: self.value.clone() })
            .submit_label("Next")
    }

    /// What Next would replace: the profile of the view's alignment with
    /// the name typed (case ignored). Known only with one view: with a
    /// view pick to come the alignment is not known until after it, and no
    /// dialog may open then, so the command's closing line says "replaced".
    fn replaces(&self) -> Option<String> {
        let Some(PviNext::One(b)) = &self.next else { return None };
        let alignment = &b.0.alignment;
        self.profiles.iter().find(|(a, n)| a.eq_ignore_ascii_case(alignment) && n.eq_ignore_ascii_case(&self.name)).map(|(a, n)| replaces_profile(n, a))
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Text(t)) = values.get("name") {
            self.name = t.trim().to_owned();
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("curve") {
            if *index < PVI_CURVES.len() {
                self.curve = *index;
            }
        }
        if let Some(DialogValue::Text(t)) = values.get("value") {
            self.value = t.trim().to_owned();
        }
        // NAME= is one word, with _ for spaces; blank is left out, for
        // the command's default.
        let token = self.name.replace(' ', "_");
        if self.name.contains('_') || token.contains(char::is_whitespace) || self.name.contains("  ") {
            return Err(format!("'{}': a name takes single spaces and no _", self.name));
        }
        let mut line = if token.is_empty() { "RD_PVI".to_owned() } else { format!("RD_PVI NAME={token}") };
        let want = match self.curve {
            0 if !self.value.is_empty() => return Err(format!("value {}: choose Length or K value for it, or clear it for no curves", self.value)),
            0 => None,
            i => {
                let key = if i == 1 { "L" } else { "K" };
                if self.value.is_empty() {
                    return Err(format!("{}: give a value above 0, or choose None", if i == 1 { "Length" } else { "K value" }));
                }
                // Spaces around the commas are dropped so the typed line
                // carries the list; a space inside a value stays and is
                // refused by the list's reading (as before).
                let list = self.value.split(',').map(str::trim).collect::<Vec<_>>().join(",");
                let curves = PviCurves::parse(key, &list)?;
                line += &format!(" {key}={list}");
                Some(curves)
            }
        };
        // The typed form's own reading of the line OK would dispatch.
        let read = pvi_args(line.strip_prefix("RD_PVI").unwrap())?;
        let name = (!self.name.is_empty()).then(|| self.name.clone());
        if read != (PviArgs { name, curve: want, pts: None, xys: None }) {
            return Err(format!("the typed line '{line}' would read other values"));
        }
        Ok(line)
    }
}

impl InteractiveCommand for PviDialog {
    fn prompt(&self) -> String {
        match (&self.then, &self.error) {
            (Some(t), _) => t.prompt(),
            (None, Some(e)) => format!("RD_PVI  {e}. Fix the values:"),
            (None, None) => "RD_PVI  Design Profile by PVIs:".into(),
        }
    }
    fn needs_object_pick(&self) -> bool {
        self.then.as_ref().is_some_and(|t| t.needs_object_pick())
    }
    fn on_object_pick(&mut self, handle: Handle, pt: [f64; 3]) -> CommandStep {
        match &mut self.then {
            Some(t) => t.on_object_pick(handle, pt),
            None => CommandStep::NeedPoint,
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match &mut self.then {
            Some(t) => t.on_point(pt),
            None => CommandStep::NeedPoint,
        }
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        self.then.as_mut().map(|t| t.on_cursor_move(pt)).unwrap_or_default()
    }
    /// Enter while the dialog is open keeps it; at the clicks it is the
    /// typed form's Enter (finish, or cancel with fewer than two PVIs);
    /// after Cancel it ends.
    fn on_enter(&mut self) -> CommandStep {
        match &mut self.then {
            Some(t) => t.on_enter(),
            None if self.closed => CommandStep::Done,
            None => CommandStep::NeedPoint,
        }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        if self.closed {
            return None;
        }
        Some(match &self.confirm {
            Some((question, _)) => super::dialog_rules::confirm("Design Profile by PVIs", question, "Replace"),
            None => self.dialog(),
        })
    }
    /// Next on a name the view's alignment already has asks first (a
    /// dialog after a dialog, before the clicks); Cancel there goes back
    /// to the values.
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            if self.confirm.take().is_some() {
                return CommandStep::NeedPoint;
            }
            self.closed = true;
            return CommandStep::Done;
        };
        let taken = match self.confirm.take() {
            Some((_, line)) => Ok(line),
            None => match (self.take(&values), self.replaces()) {
                (Ok(line), Some(question)) => {
                    self.error = None;
                    self.confirm = Some((question, line));
                    return CommandStep::NeedPoint;
                }
                (taken, _) => taken,
            },
        };
        match taken {
            Ok(line) => {
                self.closed = true;
                self.error = None;
                let opts = line.strip_prefix("RD_PVI").unwrap().trim().to_owned();
                self.then = self.next.take().map(|n| n.start(opts));
                CommandStep::NeedPoint
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

pub(super) struct PickPvis {
    view: crate::pview::ProfileView,
    frame: crate::pview::Frame,
    /// Picked (station, elevation), in order.
    picks: Vec<(f64, f64)>,
    opts: String,
    /// The alignment's internal station range, for checking each click.
    s0: f64,
    s1: f64,
    /// Why the last click was dropped, shown with the prompt.
    warn: Option<String>,
}

impl PickPvis {
    /// The picked PVIs where they sit in the drawn view.
    fn marks(&self) -> Vec<[f64; 3]> {
        self.picks
            .iter()
            .map(|&(s, z)| {
                let (x, y) = self.frame.xy(&self.view, s, z);
                [x, y, 0.0]
            })
            .collect()
    }
}

impl InteractiveCommand for PickPvis {
    fn prompt(&self) -> String {
        let last = self.picks.last().map(|(s, z)| format!(" (last: station {}, elevation {z:.3})", draw::format_station(*s, 2))).unwrap_or_default();
        let warn = self.warn.as_deref().map(|w| format!(" {w}")).unwrap_or_default();
        let hint = if self.picks.is_empty() { "" } else { crate::station_pick::TAKE_BACK_HINT };
        format!("RD_PVI  {}: pick PVI {}{last}{hint}, Enter to finish:{warn}", self.view.name, self.picks.len() + 1)
    }
    /// Each click is checked here, so one outside the alignment is warned
    /// about and dropped alone: the earlier picks stay and the picking goes
    /// on (the dispatched `PTS=` list never carries a bad station).
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        // A click on the last PVI's mark takes that PVI back (D4).
        if crate::station_pick::on_last_mark(self.marks().last().copied(), pt) {
            self.picks.pop();
            self.warn = None;
            return CommandStep::NeedPoint;
        }
        let (s, z) = self.frame.sta_z(&self.view, pt[0], pt[1]);
        let s = snap_to_alignment_end(s, self.s0, self.s1);
        if s < self.s0 - 1e-6 || s > self.s1 + 1e-6 {
            self.warn = Some(format!("A PVI at station {} is off the alignment ({} to {}); that pick was dropped.", draw::format_station(s, 2), draw::format_station(self.s0, 2), draw::format_station(self.s1, 2)));
            return CommandStep::NeedPoint;
        }
        self.warn = None;
        self.picks.push((s, z));
        CommandStep::NeedPoint
    }
    /// The grade lines so far and on to the cursor, and a cross on every
    /// PVI (the last one red under the cursor: a click there removes it).
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        let picked = self.marks();
        let mut pts = picked.clone();
        pts.push(pt);
        let mut out: Vec<PreviewWire> = pts.windows(2).map(|w| PreviewWire::line(w[0], w[1], None)).collect();
        out.extend(crate::station_pick::marks_with_take_back(&picked, pt));
        out
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.picks.len() < 2 {
            return CommandStep::Cancel;
        }
        let list: Vec<String> = self.picks.iter().map(|(s, z)| format!("{s:.4}:{z:.4}")).collect();
        CommandStep::Dispatch(line(&["RD_PVI", &format!("PTS={}", list.join("/")), &self.opts, &self.view.name]))
    }
}

/// The design profile a layout tool edits in `view`: `NAME=`, else the
/// alignment's only design profile, else one called FG.
pub(super) fn view_profile(p: &Project, view: &crate::pview::ProfileView, name: Option<&str>) -> Result<civil_engine::profile::ProfileData, String> {
    let mut all: Vec<_> = p.profiles(&view.alignment).into_iter().filter(|pr| pr.source == civil_engine::profile::Source::Layout).collect();
    if let Some(n) = name {
        let names: Vec<&str> = all.iter().map(|pr| pr.name.as_str()).collect();
        return match find_named(&names, n) {
            Some(i) => Ok(all.swap_remove(i)),
            None => Err(format!("'{}' has no design profile '{n}'", view.alignment)),
        };
    }
    match all.len() {
        0 => Err(design_profile_first(&view.alignment)),
        1 => Ok(all.into_iter().next().unwrap()),
        _ => all.into_iter().find(|pr| pr.name.eq_ignore_ascii_case("FG")).ok_or_else(|| format!("'{}' has several design profiles; add NAME=<profile>.", view.alignment)),
    }
}

/// Writes an internal station of `a` as its displayed station (1+150.000),
/// for messages from the engine.
pub(super) fn shown(a: &Alignment) -> impl Fn(f64) -> String + '_ {
    move |s| draw::format_station(a.internal_to_station(s), 2)
}

/// Refuse a displayed `station` that falls in the gap of a station equation.
/// [`Alignment::station_to_internal`] maps such a station to the equation
/// point (Road's mapping), so a PVI tool would silently edit a station the
/// user did not type; sample lines, corridors and sections refuse a gap
/// station the same way.
fn refuse_equation_gap(a: &Alignment, station: f64, opt: &str, command: &str) -> Result<(), String> {
    let Some(e) = a.equation_gap(station) else { return Ok(()) };
    Err(format!(
        "{opt} ({}) is in the gap of a station equation ({} to {}); change {opt}= ({command}) or the equation (RD_ALIGNSTATION)",
        draw::format_station(station, 2),
        draw::format_station(e.sta_back, 2),
        draw::format_station(e.sta_ahead, 2)
    ))
}

/// `<displayed station>:<elevation>` → (internal station, elevation).
/// A station in a station equation's gap is refused (`command` names the
/// command in the message).
pub(super) fn sta_elev(a: &Alignment, v: &str, command: &str) -> Result<(f64, f64), String> {
    let (s, z) = v.split_once(':').ok_or_else(|| format!("'{v}': write <station>:<elevation>"))?;
    let z = z.parse::<f64>().ok().filter(|z| z.is_finite()).ok_or_else(|| format!("'{z}' is not an elevation"))?;
    let sta = parse_station(s)?;
    refuse_equation_gap(a, sta, "AT", command)?;
    Ok((a.station_to_internal(sta), z))
}

/// Save an edited design profile and redraw what shows or uses it (views
/// with their check markers, corridors, sample lines), in one undo group;
/// say how many design checks fail, quietly.
pub(super) fn save_profile_edit(host: &mut dyn HostApi, p: &Project, a: &Alignment, pr: &civil_engine::profile::ProfileData, undo: &str) -> Result<(), String> {
    let mut pr = pr.clone();
    detach(host, &mut pr);
    save_profile_and_refresh(host, p, a, &pr, undo)
}

/// Editing an offset or superimposed profile's own PVIs makes it a
/// profile of its own (the engine's [`civil_engine::project::detach`] rule;
/// the messages stay here).
pub(super) fn detach(host: &mut dyn HostApi, pr: &mut civil_engine::profile::ProfileData) {
    let (detached, links) = civil_engine::project::detach(pr);
    *pr = detached;
    if let Some(link) = links.offset_of {
        host.push_output(&format!("  '{}' no longer follows '{}': its PVIs were edited.", pr.name, link.parent));
    }
    if let Some(link) = links.superimposed_of {
        host.push_output(&format!("  '{}' no longer follows '{}' of '{}': its PVIs were edited.", pr.name, link.profile, link.alignment));
    }
}

/// Save a profile (its offset profiles follow) and redraw what shows or
/// uses it, as [`save_profile_edit`] without detaching.
pub(super) fn save_profile_and_refresh(host: &mut dyn HostApi, p: &Project, a: &Alignment, pr: &civil_engine::profile::ProfileData, undo: &str) -> Result<(), String> {
    p.save_profile(pr)?;
    host.push_undo(&undo_cmd(undo));
    redraw_views(host, p, Some(&pr.alignment))?;
    refresh_profile_dependents(host, p, &pr.alignment, &pr.name);
    host.bump_geometry();
    host.set_dirty();
    let max_grade = p.criteria().max_grade;
    if let Some(f) = civil_engine::profile_design::check_profile(a, &pr.pvis, max_grade).ok().filter(|_| pr.superimposed_of.is_none()) {
        if !f.is_empty() {
            host.push_output(&say_the_buttons(&format!("  {} on '{}'; RD_PROFCHECK lists {}.", plural(f.len(), "profile design check failure"), pr.name, one_or(f.len(), "it", "them"))));
        }
    }
    Ok(())
}

/// Common start of the view-based layout tools: options (NAME=, AT=,
/// FROM=), the view, its alignment and design profile. `None` when it
/// started a view pick.
#[allow(clippy::type_complexity)]
pub(super) fn layout_tool_start(
    host: &mut dyn HostApi,
    command: &'static str,
    args: &str,
    keys: &[&str],
) -> Result<Option<(Project, crate::pview::ProfileView, Alignment, civil_engine::profile::ProfileData, Vec<(String, String)>)>, String> {
    let (mut opts, hex, name) = split_args(args);
    // XY= and FROMXY= are AT= and FROM= as plan points in the view, from
    // the clicks after a view pick (PickViewPoints).
    let raw = |k: &str| (k == "XY" && keys.contains(&"AT")) || (k == "FROMXY" && keys.contains(&"FROM"));
    if let Some((k, _)) = opts.iter().find(|(k, _)| k != "NAME" && !keys.contains(&k.as_str()) && !raw(k)) {
        return Err(format!("Unknown option '{k}' (NAME, {})", keys.join(", ")));
    }
    let p = project::current(host)?;
    let Some(view) = find_view(host, &p, &name, hex.as_deref())? else {
        if opts.iter().any(|(k, _)| k == "AT" || k == "FROM") {
            // The edit is given: the view pick is the last step.
            PickView { command, args: opts_text(&opts) }.start(host);
        } else {
            pick_first(host, command, A_PROFILE_VIEW, PickViewPoints::new(command, opts_text(&opts)));
        }
        return Ok(None);
    };
    let a = load(host, &view.alignment)?;
    if opts.iter().any(|(k, _)| raw(k)) {
        let frame = crate::pview::Frame::new(&a, &p.profiles(&view.alignment), &view);
        for (k, v) in opts.iter_mut() {
            if raw(k) {
                let (s, z) = view_sta_z(&a, &frame, &view, k, v)?;
                (*k, *v) = if k == "XY" { ("AT".into(), format!("{s:.4}:{z:.4}")) } else { ("FROM".into(), format!("{s:.4}")) };
            }
        }
    }
    let pname = opts.iter().find(|(k, _)| k == "NAME").map(|(_, v)| v.clone());
    let pr = view_profile(&p, &view, pname.as_deref())?;
    Ok(Some((p, view, a, pr, opts)))
}

/// A plan point `x:y` in a profile view as (station, elevation).
pub(super) fn view_sta_z(a: &Alignment, frame: &crate::pview::Frame, view: &crate::pview::ProfileView, k: &str, v: &str) -> Result<(f64, f64), String> {
    let q = xy_point(k, v)?;
    let (s, z) = frame.sta_z(view, q.e, q.n);
    Ok((a.internal_to_station(s), z))
}

/// The clicks in a profile view picked by [`PickFirst`] (several views):
/// plan points, `XY=x:y` (`FROMXY=` for a move's PVI, `XYS=` for RD_PVI's
/// list), which the command turns into stations with the view's frame.
/// One line per edit, run at Enter.
pub(super) struct PickViewPoints {
    command: &'static str,
    opts: String,
    target: String,
    picks: Vec<[f64; 3]>,
    lines: Vec<String>,
}

impl PickViewPoints {
    pub(super) fn new(command: &'static str, opts: String) -> Self {
        Self { command, opts, target: String::new(), picks: Vec::new(), lines: Vec::new() }
    }
}

impl PickTarget for PickViewPoints {
    fn set_target(&mut self, target: String) {
        self.target = target;
    }
}

pub(super) fn xy_text(pt: [f64; 3]) -> String {
    format!("{}:{}", pt[0], pt[1])
}

impl InteractiveCommand for PickViewPoints {
    fn prompt(&self) -> String {
        let n = self.lines.len();
        let what = match self.command {
            "RD_PVI" => return format!("RD_PVI  selected view: pick PVI {}, Enter to finish:", self.picks.len() + 1),
            "RD_PVIMOVE" if !self.picks.is_empty() => return "RD_PVIMOVE  selected view: pick the new location of the PVI:".into(),
            "RD_PVIMOVE" => "pick the PVI to move",
            "RD_PVIDELETE" => "pick near the PVI to delete",
            _ => "pick the new PVI",
        };
        format!("{}  selected view: {what} ({n} picked; Enter to apply):", self.command)
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.command {
            "RD_PVI" => self.picks.push(pt),
            "RD_PVIMOVE" if self.picks.is_empty() => self.picks.push(pt),
            "RD_PVIMOVE" => {
                let from = self.picks.remove(0);
                let l = line(&["RD_PVIMOVE", &format!("FROMXY={}", xy_text(from)), &format!("XY={}", xy_text(pt)), &self.opts, &self.target]);
                self.lines.push(l);
            }
            c => {
                let l = line(&[c, &format!("XY={}", xy_text(pt)), &self.opts, &self.target]);
                self.lines.push(l);
            }
        }
        CommandStep::NeedPoint
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        let mut pts = self.picks.clone();
        pts.push(pt);
        pts.windows(2).map(|w| PreviewWire::line(w[0], w[1], None)).collect()
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.command != "RD_PVI" {
            return dispatch_lines(&self.lines);
        }
        if self.picks.len() < 2 {
            return CommandStep::Cancel;
        }
        let list: Vec<String> = self.picks.iter().map(|p| xy_text(*p)).collect();
        CommandStep::Dispatch(line(&["RD_PVI", &format!("XYS={}", list.join("/")), &self.opts, &self.target]))
    }
}

/// `RD_PVIINSERT [view] [NAME=<profile>] [AT=<station>:<elevation>]`: pick
/// points in a profile view; each inserts a PVI there (no curve) between
/// its neighbours (Civil 3D's Insert PVI). Enter ends.
pub fn pvi_insert(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let Some((p, view, a, mut pr, opts)) = layout_tool_start(host, "RD_PVIINSERT", args, &["AT"])? else { return Ok(()) };
        let keep: Vec<(String, String)> = opts.iter().filter(|(k, _)| k == "NAME").cloned().collect();
        if let Some((_, at)) = opts.iter().find(|(k, _)| k == "AT") {
            let (s, z) = sta_elev(&a, at, "RD_PVIINSERT")?;
            let (s0, s1) = (a.internal_start(), a.internal_start() + a.length);
            let s = snap_to_alignment_end(s, s0, s1);
            if let Some(m) = off_alignment(&a, s) {
                return Err(format!("{m}."));
            }
            pr.pvis = civil_engine::profile_edit::insert(&pr.pvis, s, z).map_err(|e| e.message(&shown(&a)))?;
            save_profile_edit(host, &p, &a, &pr, "RD_PVIINSERT")?;
            host.push_info(&format!("Civil-OCS: '{}': PVI inserted at {} elevation {z:.3} ({} PVIs).", pr.name, draw::format_station(a.internal_to_station(s), 2), pr.pvis.len()));
            return Ok(());
        }
        let frame = crate::pview::Frame::new(&a, &p.profiles(&view.alignment), &view);
        let bounds = (a.internal_start(), a.internal_start() + a.length);
        host.start_interactive(crate::commands::polished(Box::new(PickProfilePoint { command: "RD_PVIINSERT", what: "the new PVI", view, frame, a, opts: opts_text(&keep), lines: Vec::new(), bounds: Some(bounds), warn: None, marks: Vec::new() })));
        Ok(())
    });
}

/// `RD_PVIDELETE [view] [NAME=<profile>] [AT=<station>]`: pick near PVIs in
/// a profile view; each deletes the PVI nearest in station (Civil 3D's
/// Delete PVI, ends included while 2 remain). Enter ends.
pub fn pvi_delete(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let Some((p, view, a, mut pr, opts)) = layout_tool_start(host, "RD_PVIDELETE", args, &["AT"])? else { return Ok(()) };
        let keep: Vec<(String, String)> = opts.iter().filter(|(k, _)| k == "NAME").cloned().collect();
        if let Some((_, at)) = opts.iter().find(|(k, _)| k == "AT") {
            let sta = parse_station(at.split(':').next().unwrap_or(at))?;
            refuse_equation_gap(&a, sta, "AT", "RD_PVIDELETE")?;
            let s = a.station_to_internal(sta);
            let i = civil_engine::profile_edit::nearest(&pr.pvis, s).ok_or("The profile has no PVIs")?;
            let gone = pr.pvis[i];
            pr.pvis = civil_engine::profile_edit::delete(&pr.pvis, i).map_err(|e| e.message(&shown(&a)))?;
            save_profile_edit(host, &p, &a, &pr, "RD_PVIDELETE")?;
            host.push_info(&format!("Civil-OCS: '{}': PVI at {} deleted ({} PVIs).", pr.name, draw::format_station(a.internal_to_station(gone.station), 2), pr.pvis.len()));
            return Ok(());
        }
        let frame = crate::pview::Frame::new(&a, &p.profiles(&view.alignment), &view);
        host.start_interactive(crate::commands::polished(Box::new(PickProfilePoint { command: "RD_PVIDELETE", what: "near the PVI to delete", view, frame, a, opts: opts_text(&keep), lines: Vec::new(), bounds: None, warn: None, marks: Vec::new() })));
        Ok(())
    });
}

/// `RD_PVIMOVE [view] [NAME=<profile>] [FROM=<station> AT=<station>:<elevation>]`:
/// pick a PVI (nearest in station), then where it goes (Civil 3D's Move
/// PVI), with a rubber band through its neighbours. It can't pass a
/// neighbour's station, and its curve must still fit.
pub fn pvi_move(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let Some((p, view, a, mut pr, opts)) = layout_tool_start(host, "RD_PVIMOVE", args, &["AT", "FROM"])? else { return Ok(()) };
        let keep: Vec<(String, String)> = opts.iter().filter(|(k, _)| k == "NAME").cloned().collect();
        let from = opts.iter().find(|(k, _)| k == "FROM").map(|(_, v)| v.clone());
        let at = opts.iter().find(|(k, _)| k == "AT").map(|(_, v)| v.clone());
        if let (Some(from), Some(at)) = (&from, &at) {
            let from_sta = parse_station(from.split(':').next().unwrap_or(from))?;
            refuse_equation_gap(&a, from_sta, "FROM", "RD_PVIMOVE")?;
            let f = a.station_to_internal(from_sta);
            let i = civil_engine::profile_edit::nearest(&pr.pvis, f).ok_or("The profile has no PVIs")?;
            let (s, z) = sta_elev(&a, at, "RD_PVIMOVE")?;
            let (s0, s1) = (a.internal_start(), a.internal_start() + a.length);
            // As RD_PVI: a click on the end, carried at 4 decimals, lands on it.
            let s = snap_to_alignment_end(s, s0, s1);
            if s < s0 - 1e-6 || s > s1 + 1e-6 {
                return Err(format!("Station {} is off the alignment.", draw::format_station(a.internal_to_station(s), 2)));
            }
            let old = pr.pvis[i].station;
            pr.pvis = civil_engine::profile_edit::move_to(&pr.pvis, i, s, z).map_err(|e| e.message(&shown(&a)))?;
            save_profile_edit(host, &p, &a, &pr, "RD_PVIMOVE")?;
            host.push_info(&format!(
                "Civil-OCS: '{}': PVI {} moved from {} to {} elevation {z:.3}.",
                pr.name,
                i + 1,
                draw::format_station(a.internal_to_station(old), 2),
                draw::format_station(a.internal_to_station(s), 2)
            ));
            return Ok(());
        } else if from.is_some() || at.is_some() {
            return Err("RD_PVIMOVE needs both FROM=<station> and AT=<station>:<elevation> (or pick them).".into());
        }
        let frame = crate::pview::Frame::new(&a, &p.profiles(&view.alignment), &view);
        host.start_interactive(crate::commands::polished(Box::new(PickPviMove { view, frame, a, pvis: pr.pvis.clone(), from: None, opts: opts_text(&keep), lines: Vec::new() })));
        Ok(())
    });
}

/// `RD_PVICURVE <profile> [ALIGN=] STA=<station> (L=<m> | K=<K> | R=<radius> |
/// TYPE=PARABOLA|UNSYMMETRIC|CIRCULAR [L=|K=|R=|LIN= LOUT=] | -)`: set (or
/// with `-` clear) the vertical curve at the PVI nearest STA (within 0.5 m).
/// `THRU=<station>:<elevation> [TYPE=PARABOLA|CIRCULAR]` instead of a
/// length: the symmetric curve through that point (Civil 3D's Free Vertical
/// Curve through point), at the PVI nearest STA or, without STA, nearest
/// the point. Bare, with a project open, it opens [`PviCurveDialog`].
pub fn pvi_curve(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            let d = PviCurveDialog::from_project(p);
            if d.profiles.is_empty() {
                return Err(d.none_why);
            }
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let e = pvi_curve_edit(&p, args)?;
        save_profile_edit(host, &p, &e.a, &e.pr, "RD_PVICURVE")?;
        host.push_info(&format!(
            "Civil-OCS: '{}': curve at PVI {} ({}) {}{}.",
            e.pr.name,
            e.index + 1,
            draw::format_station(e.a.internal_to_station(e.pr.pvis[e.index].station), 2),
            if e.clear { "removed" } else { "set" },
            e.note
        ));
        Ok(())
    });
}

/// A typed `RD_PVICURVE` line worked out, not saved.
pub(super) struct PviCurveEdit {
    /// The profile with the new curve.
    pub(super) pr: civil_engine::profile::ProfileData,
    a: Alignment,
    /// The PVI changed.
    index: usize,
    clear: bool,
    /// What a THRU= curve came out as.
    note: String,
}

/// The typed `RD_PVICURVE` line read and applied to its profile, with
/// every refusal the command makes before saving.
pub(super) fn pvi_curve_edit(p: &Project, args: &str) -> Result<PviCurveEdit, String> {
    use civil_engine::profile::VCurve;
    {
        let (opts, _, rest) = split_args(args);
        let mut words: Vec<&str> = rest.split_whitespace().collect();
        let clear = words.last() == Some(&"-");
        if clear {
            words.pop();
        }
        let name = words.join(" ");
        if name.is_empty() {
            return Err("Name the profile (RD_PROFILELIST lists them).".into());
        }
        let (mut align, mut sta, mut kind) = (None, None, None::<String>);
        let (mut l, mut k, mut r, mut lin, mut lout) = (None, None, None, None, None);
        let mut thru: Option<(f64, f64)> = None;
        for (key, v) in &opts {
            let num = || v.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("{key}={v}: needs a positive number"));
            match key.as_str() {
                "ALIGN" | "ALIGNMENT" => align = Some(v.clone()),
                "STA" => sta = Some(parse_station(v)?),
                "TYPE" => kind = Some(v.to_ascii_uppercase()),
                "L" => l = Some(num()?),
                "K" => k = Some(num()?),
                "R" => r = Some(num()?),
                "LIN" => lin = Some(num()?),
                "LOUT" => lout = Some(num()?),
                "THRU" => {
                    let (a, b) = v.split_once(':').ok_or_else(|| format!("THRU={v}: give <station>:<elevation>"))?;
                    let z = b.parse::<f64>().ok().filter(|z| z.is_finite()).ok_or_else(|| format!("THRU={v}: bad elevation '{b}'"))?;
                    thru = Some((parse_station(a)?, z));
                }
                _ => return Err(format!("Unknown option '{key}' (ALIGN, STA, TYPE, L, K, R, LIN, LOUT, THRU; or - to clear)")),
            }
        }
        if thru.is_some() && (clear || l.is_some() || k.is_some() || r.is_some() || lin.is_some() || lout.is_some()) {
            return Err("THRU= sets the length itself: give it without L, K, R, LIN, LOUT or -.".into());
        }
        let circular = match (thru, kind.as_deref()) {
            (Some(_), None | Some("PARABOLA" | "P")) => false,
            (Some(_), Some("CIRCULAR" | "C")) => true,
            (Some(_), Some(t)) => return Err(format!("TYPE={t}: a curve through a point is PARABOLA or CIRCULAR (symmetric).")),
            _ => false,
        };
        let sta = match (sta, thru) {
            (Some(s), _) => s,
            (None, Some((s, _))) => s,
            (None, None) => return Err("Give STA=<station> of the PVI.".into()),
        };
        let near_pvi = thru.is_none() || opts.iter().any(|(k, _)| k == "STA");
        let curve = if clear || thru.is_some() {
            None
        } else {
            let kind = kind.unwrap_or_else(|| if r.is_some() { "CIRCULAR".into() } else if lin.is_some() || lout.is_some() { "UNSYMMETRIC".into() } else { "PARABOLA".into() });
            Some(match kind.as_str() {
                "PARABOLA" | "P" => match (l, k) {
                    (Some(l), None) => VCurve::Parabola { length: Some(l), k: None },
                    (None, Some(k)) => VCurve::Parabola { length: None, k: Some(k) },
                    _ => return Err("A parabola needs L=<length> or K=<K> (one of them).".into()),
                },
                "UNSYMMETRIC" | "U" => match (lin, lout) {
                    (Some(a), Some(b)) => VCurve::Unsymmetric { length_in: a, length_out: b },
                    _ => return Err("An unsymmetric parabola needs LIN=<m> and LOUT=<m>.".into()),
                },
                "CIRCULAR" | "C" => match (l, r) {
                    (Some(l), None) => VCurve::Circular { length: Some(l), radius: None },
                    (None, Some(r)) => VCurve::Circular { length: None, radius: Some(r) },
                    _ => return Err("A circular curve needs R=<radius> or L=<length> (one of them).".into()),
                },
                _ => return Err(format!("TYPE={kind}: use PARABOLA, UNSYMMETRIC or CIRCULAR")),
            })
        };
        let mut pr = find_profile(p, &name, align.as_deref())?;
        if pr.source != civil_engine::profile::Source::Layout {
            return Err(format!("'{}' is a surface profile; curves go on design profiles.", pr.name));
        }
        let a = Alignment::new(&p.alignment_stored(&pr.alignment)?).map_err(|e| e.to_string())?;
        // The PVI is found by its station (STA=, or the point's without one);
        // neither may name a station the equation's gap swallows.
        let sta_opt = if opts.iter().any(|(k, _)| k == "STA") { "STA" } else { "THRU" };
        refuse_equation_gap(&a, sta, sta_opt, "RD_PVICURVE")?;
        if let Some((ts, _)) = thru {
            refuse_equation_gap(&a, ts, "THRU", "RD_PVICURVE")?;
        }
        let s = a.station_to_internal(sta);
        let i = civil_engine::profile_edit::nearest(&pr.pvis, s).ok_or("The profile has no PVIs")?;
        if near_pvi && (pr.pvis[i].station - s).abs() > 0.5 {
            return Err(format!("No PVI within 0.5 m of {}; the nearest is at {}.", draw::format_station(sta, 2), draw::format_station(a.internal_to_station(pr.pvis[i].station), 2)));
        }
        let mut note = String::new();
        let curve = match thru {
            Some((ts, tz)) => {
                if i == 0 || i + 1 == pr.pvis.len() {
                    return Err("The nearest PVI is an end of the profile: curves go on PVIs between the ends.".into());
                }
                let (p0, p, p1) = (pr.pvis[i - 1], pr.pvis[i], pr.pvis[i + 1]);
                let (g1, g2) = ((p.elevation - p0.elevation) / (p.station - p0.station), (p1.elevation - p.elevation) / (p1.station - p.station));
                let l = civil_engine::profile_edit::curve_length_through(g1, g2, (p.station, p.elevation), (a.station_to_internal(ts), tz)).map_err(|e| e.0)?;
                note = if circular {
                    format!(" (circular, L {l:.3} m, R {:.3} m, through {} at {tz:.3})", l / (g2.atan() - g1.atan()).abs(), draw::format_station(ts, 2))
                } else {
                    format!(" (parabola, L {l:.3} m, K {:.3}, through {} at {tz:.3})", l / ((g2 - g1) * 100.0).abs(), draw::format_station(ts, 2))
                };
                Some(if circular { VCurve::Circular { length: Some(l), radius: None } } else { VCurve::Parabola { length: Some(l), k: None } })
            }
            None => curve,
        };
        pr.pvis = civil_engine::profile_edit::set_curve(&pr.pvis, i, curve).map_err(|e| format!("{}. The curve must fit between its neighbours' curves.", e.message(&shown(&a))))?;
        Ok(PviCurveEdit { pr, a, index: i, clear, note })
    }
}

/// The curve kinds [`PviCurveDialog`] offers, in its Choice's order.
const PVI_CURVE_KINDS: [&str; 8] = [
    "Parabola, length L",
    "Parabola, K",
    "Circular, radius R",
    "Circular, length L",
    "Unsymmetric parabola, LIN and LOUT",
    "Through a point (THRU), parabola",
    "Through a point (THRU), circular",
    "Clear the curve",
];

/// The value texts of [`PviCurveDialog`]: (control id and option key, label).
const PVI_CURVE_VALUES: [(&str, &str); 6] =
    [("L", "L (m):"), ("K", "K:"), ("R", "R (m):"), ("LIN", "LIN (m):"), ("LOUT", "LOUT (m):"), ("THRU", "THRU (station:elevation):")];

/// One design profile in [`PviCurveDialog`].
struct PviCurveProfile {
    name: String,
    alignment: String,
    /// Its interior PVIs: (index in the profile, displayed station for STA=,
    /// Choice label, curve).
    pvis: Vec<(usize, String, String, Option<civil_engine::profile::VCurve>)>,
}

/// A curve as the dialog's kind and value texts.
fn pvi_curve_fill(c: Option<civil_engine::profile::VCurve>) -> (usize, [String; 6]) {
    use civil_engine::profile::VCurve;
    let n = |x: f64| {
        let t = format!("{x:.4}");
        t.trim_end_matches('0').trim_end_matches('.').to_owned()
    };
    let mut v: [String; 6] = Default::default();
    let kind = match c {
        None => 0,
        Some(VCurve::Parabola { length: Some(l), .. }) => {
            v[0] = n(l);
            0
        }
        Some(VCurve::Parabola { k, .. }) => {
            v[1] = k.map(n).unwrap_or_default();
            1
        }
        Some(VCurve::Circular { radius: Some(r), .. }) => {
            v[2] = n(r);
            2
        }
        Some(VCurve::Circular { length, .. }) => {
            v[0] = length.map(n).unwrap_or_default();
            3
        }
        Some(VCurve::Unsymmetric { length_in, length_out }) => {
            v[3] = n(length_in);
            v[4] = n(length_out);
            4
        }
    };
    (kind, v)
}

/// The bare `RD_PVICURVE` dialog: a Choice of design profile (labelled
/// with its alignment), a Choice of its interior PVIs (station and curve),
/// the curve kind and one text per value (L, K, R, LIN, LOUT, THRU; those
/// the kind doesn't use are ignored). The kind and values start as the
/// PVI's own curve. A change of profile refills the PVI list, and a change
/// of PVI with the values untouched refills them from that PVI, each
/// reopening to check. OK dispatches `RD_PVICURVE <profile> [ALIGN=]
/// STA=<station> <kind's options>` (or `-` to clear), first run through
/// [`pvi_curve_edit`] on a copy, so a bad value, an overlap or a THRU point
/// the curve can't pass through reopens with the message and values.
struct PviCurveDialog {
    project: Project,
    /// Design profiles with an interior PVI.
    profiles: Vec<PviCurveProfile>,
    /// Why `profiles` is empty (said instead of opening).
    none_why: String,
    pick: usize,
    /// Into `profiles[pick].pvis`.
    pvi: usize,
    kind: usize,
    values: [String; 6],
    /// The kind and values last filled from `pvi`'s curve.
    suggested: (usize, [String; 6]),
    error: Option<String>,
    /// OK or Cancel was given (see `SurfProfileDialog::closed`).
    closed: bool,
}

impl PviCurveDialog {
    fn from_project(project: Project) -> Self {
        use civil_engine::profile::{Source, VCurve};
        let (mut profiles, mut design) = (Vec::new(), 0);
        for data in project.alignments() {
            let Some(an) = data.name.clone() else { continue };
            let Ok(a) = Alignment::new(&data) else { continue };
            for pr in project.profiles(&an).into_iter().filter(|f| f.source == Source::Layout) {
                design += 1;
                let n = pr.pvis.len();
                let pvis = pr.pvis.iter().enumerate().take(n.saturating_sub(1)).skip(1).map(|(i, q)| {
                    let sta = a.internal_to_station(q.station);
                    let curve = match q.curve {
                        None => "no curve".to_owned(),
                        Some(VCurve::Parabola { length: Some(l), .. }) => format!("parabola L {l:.3}"),
                        Some(VCurve::Parabola { k, .. }) => format!("parabola K {:.3}", k.unwrap_or(0.0)),
                        Some(VCurve::Circular { radius: Some(r), .. }) => format!("circular R {r:.3}"),
                        Some(VCurve::Circular { length, .. }) => format!("circular L {:.3}", length.unwrap_or(0.0)),
                        Some(VCurve::Unsymmetric { length_in, length_out }) => format!("unsymmetric LIN {length_in:.3} LOUT {length_out:.3}"),
                    };
                    (i, format!("{sta:.4}"), format!("PVI {} at {}, elevation {:.3}: {curve}", i + 1, draw::format_station(sta, 2), q.elevation), q.curve)
                });
                let pvis: Vec<_> = pvis.collect();
                if !pvis.is_empty() {
                    profiles.push(PviCurveProfile { name: pr.name, alignment: an.clone(), pvis });
                }
            }
        }
        let none_why = if design == 0 {
            format!("The project has no design profiles for a curve. {}", Need::DesignProfile.line())
        } else {
            format!("No design profile has a PVI between its ends; curves go there. Add one first: {}.", ribbon_path("RD_PVIINSERT"))
        };
        let mut d = Self { project, profiles, none_why, pick: 0, pvi: 0, kind: 0, values: Default::default(), suggested: Default::default(), error: None, closed: false };
        d.refill();
        d
    }

    /// Kind and values from the chosen PVI's curve.
    fn refill(&mut self) {
        let c = self.profiles.get(self.pick).and_then(|f| f.pvis.get(self.pvi)).and_then(|q| q.3);
        let (kind, values) = pvi_curve_fill(c);
        self.kind = kind;
        self.values = values.clone();
        self.suggested = (kind, values);
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Vertical Curve").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not run: {e}"), align_h: None });
        }
        let labels = self.profiles.iter().map(|f| format!("{} ({})", f.name, f.alignment)).collect();
        let pvis = self.profiles.get(self.pick).map(|f| f.pvis.iter().map(|q| q.2.clone()).collect()).unwrap_or_default();
        d = d
            .with_control(DialogControl::Choice { id: "profile".into(), label: "Design profile:".into(), options: labels, default_index: self.pick })
            .with_control(DialogControl::Choice { id: "pvi".into(), label: "PVI:".into(), options: pvis, default_index: self.pvi })
            .with_control(DialogControl::Choice { id: "kind".into(), label: "Curve:".into(), options: PVI_CURVE_KINDS.iter().map(|k| k.to_string()).collect(), default_index: self.kind });
        for ((id, label), v) in PVI_CURVE_VALUES.iter().zip(&self.values) {
            d = d.with_control(DialogControl::Text { id: (*id).into(), label: (*label).into(), default: v.clone() });
        }
        d.with_control(DialogControl::InfoText {
            text: "Only the values the curve uses are read. THRU works out the length of the symmetric curve through that point (displayed station). A curve must fit between its neighbours' curves. Editing an offset or superimposed profile's PVIs unlinks it.".into(),
            align_h: None,
        })
        .submit_label("Set curve")
    }

    /// Keep the submitted values, then the line to dispatch for them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let choice = |id: &str| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) => Some(*index),
            _ => None,
        };
        let old = (self.pick, self.pvi);
        if let Some(i) = choice("profile").filter(|&i| i < self.profiles.len()) {
            self.pick = i;
        }
        if self.pick == old.0 {
            if let Some(i) = choice("pvi").filter(|&i| i < self.profiles[self.pick].pvis.len()) {
                self.pvi = i;
            }
        }
        if let Some(i) = choice("kind").filter(|&i| i < PVI_CURVE_KINDS.len()) {
            self.kind = i;
        }
        for ((id, _), v) in PVI_CURVE_VALUES.iter().zip(self.values.iter_mut()) {
            match values.get(*id) {
                Some(DialogValue::Text(t)) => *v = t.trim().to_owned(),
                Some(DialogValue::Number(x)) => *v = x.to_string(),
                _ => {}
            }
        }
        let f = &self.profiles[self.pick];
        let (name, align) = (f.name.clone(), f.alignment.clone());
        // A change of profile: its own PVIs; of PVI, its curve if untouched.
        if self.pick != old.0 {
            self.pvi = 0;
            // A curve the user has typed stays (review B): only one left
            // as the dialog filled it follows the other profile's PVI.
            if (self.kind, &self.values) == (self.suggested.0, &self.suggested.1) {
                self.refill();
            }
            return Err(format!("the PVIs are now those of '{name}' on '{align}'; check them"));
        }
        if self.pvi != old.1 && (self.kind, &self.values) == (self.suggested.0, &self.suggested.1) {
            self.refill();
            return Err(format!("the curve now shows PVI {}'s own; check it", self.profiles[self.pick].pvis[self.pvi].0 + 1));
        }
        let (index, sta) = {
            let q = &self.profiles[self.pick].pvis[self.pvi];
            (q.0, q.1.clone())
        };
        let val = |key: &str, label: &str| -> Result<(String, String), String> {
            let i = PVI_CURVE_VALUES.iter().position(|(k, _)| *k == key).unwrap_or(0);
            let v = &self.values[i];
            if v.is_empty() {
                return Err(format!("give {label}"));
            }
            if v.chars().any(char::is_whitespace) {
                return Err(format!("{key} '{v}': no spaces"));
            }
            Ok((key.to_owned(), v.clone()))
        };
        let mut want = vec![("STA".to_owned(), sta)];
        match self.kind {
            0 => want.push(val("L", "the parabola's length L")?),
            1 => want.push(val("K", "the parabola's K")?),
            2 => want.push(val("R", "the circular curve's radius R")?),
            3 => want.extend([("TYPE".into(), "CIRCULAR".into()), val("L", "the circular curve's length L")?]),
            4 => want.extend([("TYPE".into(), "UNSYMMETRIC".into()), val("LIN", "LIN, the length before the PVI")?, val("LOUT", "LOUT, the length after the PVI")?]),
            5 | 6 => {
                want.push(val("THRU", "the THRU point as <station>:<elevation>")?);
                want.push(("TYPE".into(), if self.kind == 5 { "PARABOLA" } else { "CIRCULAR" }.into()));
            }
            _ => {}
        }
        let clear = self.kind == 7;
        let opts = opts_text(&want);
        let tail = if clear { " -" } else { "" };
        let with = format!("RD_PVICURVE {name} ALIGN={} {opts}{tail}", align.replace(' ', "_"));
        let without = format!("RD_PVICURVE {name} {opts}{tail}");
        // Read each line back as the typed command will, and run the one
        // that names this profile on a copy.
        for l in [with, without] {
            let args = l.strip_prefix("RD_PVICURVE").unwrap_or_default();
            let (o, hex, rest) = split_args(args);
            let a = o.iter().find(|(k, _)| k == "ALIGN").map(|(_, v)| v.clone());
            let o: Vec<_> = o.into_iter().filter(|(k, _)| k != "ALIGN").collect();
            let mut words: Vec<&str> = rest.split_whitespace().collect();
            if clear && words.last() == Some(&"-") {
                words.pop();
            }
            let named = find_profile(&self.project, &words.join(" "), a.as_deref()).is_ok_and(|f| f.name == name && f.alignment == align);
            if hex.is_some() || o != want || !named || words.last() == Some(&"-") {
                continue;
            }
            return match pvi_curve_edit(&self.project, args) {
                Ok(e) if e.index == index && e.clear == clear => Ok(l),
                Ok(_) => Err(format!("the line reaches another PVI than {}; report this", index + 1)),
                Err(e) => Err(e.trim_end_matches('.').to_owned()),
            };
        }
        Err(format!("the typed line can't name '{name}' on '{align}' (it reads as another name, an option or a pick); rename it first"))
    }
}

impl InteractiveCommand for PviCurveDialog {
    /// Hunt (pattern 1): the PVIs follow the profile, and the curve the PVI, in the open dialog. It took an
    /// OK and a reopened dialog ("the fields now show ...") before. What
    /// the user typed is kept, as `take` keeps it.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || !super::dialog_rules::is_list_change(&event, &["profile", "pvi"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let _ = self.take(&super::dialog_rules::event_values(&event));
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_PVICURVE  {e}. Fix the values:"),
            None => "RD_PVICURVE  Vertical curve:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter while the dialog is open keeps it; once answered it ends.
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

/// Pick one point in a profile view, re-dispatched as `AT=<station>:<elevation>`
/// (displayed station); the command starts it again until Enter.
pub(super) struct PickProfilePoint {
    command: &'static str,
    what: &'static str,
    view: crate::pview::ProfileView,
    frame: crate::pview::Frame,
    a: Alignment,
    opts: String,
    /// One `AT=` line per click, run at Enter.
    lines: Vec<String>,
    /// The alignment's internal station range when a click off the alignment
    /// is to be warned about and dropped (Add PVI); `None` keeps every click
    /// (Delete PVI, which takes the PVI nearest the click).
    bounds: Option<(f64, f64)>,
    /// Why the last click was dropped, shown with the prompt.
    warn: Option<String>,
    /// Where the kept clicks were, for their marks.
    marks: Vec<[f64; 3]>,
}

impl InteractiveCommand for PickProfilePoint {
    fn prompt(&self) -> String {
        let warn = self.warn.as_deref().map(|w| format!(" {w}")).unwrap_or_default();
        format!("{}  {}: pick {} ({} picked{}; Enter to apply):{warn}", self.command, self.view.name, self.what, self.lines.len(), crate::station_pick::take_back_hint(self.marks.len()))
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        // A click on the last mark takes that click back.
        if crate::station_pick::took_back(&mut self.marks, &mut self.lines, pt) {
            self.warn = None;
            return CommandStep::NeedPoint;
        }
        let (mut s, z) = self.frame.sta_z(&self.view, pt[0], pt[1]);
        if let Some((s0, s1)) = self.bounds {
            s = snap_to_alignment_end(s, s0, s1);
            if let Some(m) = off_alignment(&self.a, s) {
                self.warn = Some(format!("{m}; that pick was dropped."));
                return CommandStep::NeedPoint;
            }
            self.warn = None;
        }
        let at = format!("AT={:.4}:{z:.4}", self.a.internal_to_station(s));
        self.lines.push(line(&[self.command, &at, &self.opts, &self.view.name]));
        self.marks.push(pt);
        CommandStep::NeedPoint
    }
    /// The clicks kept so far (they are applied at Enter); the last one is
    /// red under the cursor: a click there takes it back.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::marks_with_take_back(&self.marks, pt)
    }
    fn on_enter(&mut self) -> CommandStep {
        dispatch_lines(&self.lines)
    }
}

/// RD_PVIMOVE's two picks: the PVI, then where it goes.
pub(super) struct PickPviMove {
    view: crate::pview::ProfileView,
    frame: crate::pview::Frame,
    a: Alignment,
    pvis: Vec<civil_engine::profile::Pvi>,
    /// The PVI picked first (its index).
    from: Option<usize>,
    opts: String,
    /// One line per move, run at Enter; `pvis` already has the moves.
    lines: Vec<String>,
}

impl InteractiveCommand for PickPviMove {
    fn prompt(&self) -> String {
        match self.from {
            None => format!("RD_PVIMOVE  {}: pick the PVI to move ({} moved), Enter to apply:", self.view.name, self.lines.len()),
            Some(i) => format!("RD_PVIMOVE  {}: pick the new location of PVI {}:", self.view.name, i + 1),
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        let (s, z) = self.frame.sta_z(&self.view, pt[0], pt[1]);
        match self.from {
            None => {
                self.from = civil_engine::profile_edit::nearest(&self.pvis, s);
                CommandStep::NeedPoint
            }
            Some(i) => {
                let from = format!("FROM={:.4}", self.a.internal_to_station(self.pvis[i].station));
                let at = format!("AT={:.4}:{z:.4}", self.a.internal_to_station(s));
                self.lines.push(line(&["RD_PVIMOVE", &from, &at, &self.opts, &self.view.name]));
                // As the command will; a move it refuses changes nothing.
                if let Ok(moved) = civil_engine::profile_edit::move_to(&self.pvis, i, s, z) {
                    self.pvis = moved;
                }
                self.from = None;
                CommandStep::NeedPoint
            }
        }
    }
    /// The profile as the moves so far leave it (they are applied at
    /// Enter), and while a PVI is held, its two grade lines to the cursor.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        let at = |q: &civil_engine::profile::Pvi| {
            let (x, y) = self.frame.xy(&self.view, q.station, q.elevation);
            [x, y, 0.0]
        };
        let mut out = Vec::new();
        if !self.lines.is_empty() {
            out.push(PreviewWire::Polyline { points: self.pvis.iter().map(at).collect(), color: Some(crate::station_pick::CONTEXT) });
        }
        let Some(i) = self.from else { return out };
        if i > 0 {
            out.push(PreviewWire::line(at(&self.pvis[i - 1]), pt, None));
        }
        if let Some(n) = self.pvis.get(i + 1) {
            out.push(PreviewWire::line(pt, at(n), None));
        }
        out.push(PreviewWire::line(at(&self.pvis[i]), pt, None));
        out
    }
    fn on_enter(&mut self) -> CommandStep {
        dispatch_lines(&self.lines)
    }
}

/// A profile by name (`ALIGN=` when several alignments have one). The typed
/// name is read as [`find_named`] reads it; `ALIGN=` finds the stored
/// alignment the same way.
pub(super) fn find_profile(p: &Project, name: &str, align: Option<&str>) -> Result<civil_engine::profile::ProfileData, String> {
    let aligns: Vec<String> = match align {
        Some(a) => {
            let mut d = p.alignment(a)?;
            vec![d.name.take().unwrap_or_else(|| a.to_owned())]
        }
        None => p.alignments().into_iter().filter_map(|a| a.name).collect(),
    };
    let all: Vec<_> = aligns.iter().flat_map(|a| p.profiles(a)).collect();
    let listed = |list: &[&civil_engine::profile::ProfileData]| {
        list.iter().map(|f| format!("{} ({})", f.name, f.alignment)).collect::<Vec<_>>().join(", ")
    };
    if name.trim().is_empty() {
        // A click on a ribbon button: the only design (layout) profile.
        let design: Vec<_> = all.iter().filter(|f| f.source == civil_engine::profile::Source::Layout).collect();
        return match design.as_slice() {
            [one] => Ok((*one).clone()),
            [] if all.is_empty() => Err("There are no profiles yet. Make one with RD_PROFILESURF or RD_PVI.".into()),
            [] => Err(format!("There is no design profile; name a profile: {}.", listed(&all.iter().collect::<Vec<_>>()))),
            _ => Err(format!("Name the profile: {}.", listed(&design))),
        };
    }
    // The tiers of find_named, kept apart so several alignments sharing a
    // name are still seen: exact, `_` as a space, then each ignoring case,
    // then both sides with `_` as a space.
    let spaced = name.replace('_', " ");
    let exact: fn(&str, &str) -> bool = |a, b| a == b;
    let fold: fn(&str, &str) -> bool = |a, b| a.eq_ignore_ascii_case(b);
    let pick = |w: &str, same: fn(&str, &str) -> bool| -> Vec<_> { all.iter().filter(|pr| same(pr.name.as_str(), w)).cloned().collect() };
    let mut found = pick(name, exact);
    if found.is_empty() {
        found = pick(&spaced, exact);
    }
    if found.is_empty() {
        found = pick(name, fold);
    }
    if found.is_empty() {
        found = pick(&spaced, fold);
    }
    if found.is_empty() {
        let key = |n: &str| n.replace('_', " ").to_lowercase();
        let want = key(name);
        found = all.iter().filter(|pr| key(&pr.name) == want).cloned().collect();
    }
    match found.len() {
        0 if all.is_empty() => Err(format!(
            "No profile named '{name}'{}{}",
            align.map(|a| format!(" on '{a}'")).unwrap_or_default(),
            civil_engine::project::unreadable_note("profile", &p.damaged_profile_files())
        )),
        0 => Err(format!(
            "No profile named '{name}'{} (profiles: {}){}",
            align.map(|a| format!(" on '{a}'")).unwrap_or_default(),
            listed(&all.iter().collect::<Vec<_>>()),
            civil_engine::project::unreadable_note("profile", &p.damaged_profile_files())
        )),
        1 => Ok(found.into_iter().next().unwrap()),
        _ => Err(format!(
            "Several alignments have a profile '{name}' ({}); add ALIGN=<alignment>.",
            found.iter().map(|f| f.alignment.as_str()).collect::<Vec<_>>().join(", ")
        )),
    }
}

pub(super) fn profile_args(args: &str) -> Result<(String, Option<String>), String> {
    let (opts, _, name) = split_args(args);
    let mut align = None;
    for (k, v) in opts {
        match k.as_str() {
            "ALIGN" | "ALIGNMENT" => align = Some(v.clone()),
            _ => return Err(format!("Unknown option '{k}' (ALIGN)")),
        }
    }
    Ok((name, align))
}

pub(super) fn proftable_path(p: &Project, pr: &civil_engine::profile::ProfileData) -> std::path::PathBuf {
    p.dir.join("profile").join(project::file_stem(&pr.alignment)).join(format!("{}.pvi.csv", project::file_stem(&pr.name)))
}

/// The design (layout) profiles of every named alignment, in the order
/// [`find_profile`] reads them for a bare command.
fn design_profiles(p: &Project) -> Vec<civil_engine::profile::ProfileData> {
    p.alignments()
        .into_iter()
        .filter_map(|a| a.name)
        .flat_map(|a| p.profiles(&a))
        .filter(|f| f.source == civil_engine::profile::Source::Layout)
        .collect()
}

/// The bare `RD_PROFEDIT`/`RD_PROFAPPLY` dialog: which design profile,
/// when the project has several. OK dispatches the typed form; Cancel
/// changes nothing.
struct ProfilePickDialog {
    /// The design profiles, as (name, alignment).
    profiles: Vec<(String, String)>,
    /// The project, to read the typed line back as the command would.
    project: Project,
    /// `true` for RD_PROFAPPLY, `false` for RD_PROFEDIT.
    apply: bool,
    choice: usize,
    error: Option<String>,
    /// OK or Cancel was given (see `PviDialog`).
    closed: bool,
}

impl ProfilePickDialog {
    fn new(profiles: Vec<(String, String)>, project: Project, apply: bool) -> Self {
        Self { profiles, project, apply, choice: 0, error: None, closed: false }
    }

    /// `None` when there is nothing to ask: no design profile, or only one
    /// (the command uses it as before).
    fn from_project(p: &Project, apply: bool) -> Option<Self> {
        let profiles: Vec<(String, String)> = design_profiles(p).into_iter().map(|f| (f.name, f.alignment)).collect();
        (profiles.len() > 1).then(|| Self::new(profiles, Project { name: p.name.clone(), dir: p.dir.clone() }, apply))
    }

    fn dialog(&self) -> DialogDef {
        let (title, verb) = if self.apply { ("Apply PVI table", "Apply") } else { ("PVI table", "Open") };
        let mut d = DialogDef::new(title).width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not {}: {e}", if self.apply { "applied" } else { "opened" }), align_h: None });
        }
        let what = if self.apply {
            "Applies the chosen design profile's edited PVI table and redraws its profile views."
        } else {
            "Opens the chosen design profile's PVI table: edit the stations, elevations and curves, and OK applies them."
        };
        let options = self.profiles.iter().map(|(n, a)| format!("{n} ({a})")).collect();
        d.with_control(DialogControl::InfoText { text: what.into(), align_h: None })
            .with_control(DialogControl::Choice { id: "profile".into(), label: "Design profile:".into(), options, default_index: self.choice })
            .submit_label(verb)
    }

    /// Keep the submitted values, then the line to dispatch for them. The
    /// line names the alignment too, so a profile name shared by two
    /// alignments still reads back as the chosen one; a name the typed line
    /// would read as another object is refused.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("profile") {
            if *index < self.profiles.len() {
                self.choice = *index;
            }
        }
        let (name, alignment) = &self.profiles[self.choice];
        let token = carried_token(name).ok_or_else(|| format!("'{name}': the typed line can't carry this profile's name (single spaces between words; no = or #)"))?;
        let align_token = carried_token(alignment)
            .ok_or_else(|| format!("'{alignment}': the typed line can't carry this alignment's name in ALIGN= (single spaces between words; no = or #)"))?;
        let args = format!("{token} ALIGN={align_token}");
        let line = format!("RD_{} {args}", if self.apply { "PROFAPPLY" } else { "PROFEDIT" });
        // The typed form's own reading of the line OK would dispatch.
        let (read_name, read_align) = profile_args(&args)?;
        match find_profile(&self.project, &read_name, read_align.as_deref()) {
            Ok(pr) if pr.name == *name && pr.alignment == *alignment => Ok(line),
            Ok(pr) => Err(format!("'{name}' ({alignment}): the typed line would read '{}' ({}); choose another", pr.name, pr.alignment)),
            Err(e) => Err(e),
        }
    }
}

impl InteractiveCommand for ProfilePickDialog {
    fn prompt(&self) -> String {
        let verb = if self.apply { "RD_PROFAPPLY" } else { "RD_PROFEDIT" };
        match &self.error {
            Some(e) => format!("{verb}  {e}. Fix the values:"),
            None => format!("{verb}  {}:", if self.apply { "Apply the PVI table" } else { "Open the PVI table" }),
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

/// `RD_PROFEDIT [profile] [ALIGN=<alignment>]`: edit a design profile's PVI
/// table in a dialog (one row per PVI: station, elevation and its curve). OK
/// applies the rows as `RD_PROFAPPLY` does and redraws the profile's views;
/// Cancel changes nothing. Bare, it picks the alignment first; with several
/// design profiles on it, [`ProfilePickDialog`] asks which one. The table is
/// also written to `profile/<alignment>/<profile>.pvi.csv` as an export; a
/// table with changes not applied yet is shown as it is, and kept if the
/// dialog is cancelled.
pub fn prof_edit(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            PickAlignment { command: "RD_PROFEDIT", args: String::new() }.start(host);
            return Ok(());
        }
        // Bare, the pick re-dispatches `RD_PROFEDIT #<handle>`: open the
        // design profile of the picked alignment (or ask which one).
        if let Some(hex) = args.strip_prefix('#').filter(|h| !h.is_empty() && !h.contains(char::is_whitespace)) {
            let align = picked_alignment(host, hex)?;
            let profiles = design_profiles_on(&p, &align);
            return match profiles.len() {
                0 => Err(design_profile_first(&align)),
                1 => open_pvi_dialog(host, &p, &profiles[0].0, Some(&align)),
                _ => {
                    host.start_interactive(crate::commands::polished(Box::new(ProfilePickDialog::new(profiles, Project { name: p.name.clone(), dir: p.dir.clone() }, false))));
                    Ok(())
                }
            };
        }
        let (name, align) = profile_args(args)?;
        open_pvi_dialog(host, &p, &name, align.as_deref())
    });
}

/// The design (layout) profiles of `alignment`, as (name, alignment).
fn design_profiles_on(p: &Project, alignment: &str) -> Vec<(String, String)> {
    p.profiles(alignment)
        .into_iter()
        .filter(|f| f.source == civil_engine::profile::Source::Layout)
        .map(|f| (f.name, f.alignment))
        .collect()
}

/// The rows the RD_PROFEDIT dialog opens with, and a notice for the dialog
/// when it does not show a current table. The profile's rows are shown when
/// the table file is missing, unreadable, or only differs by its display
/// rounding (the file is then rewritten from the exact values). A table
/// with real differences is shown when it is an edit (the file is newer
/// than the profile, and kept until OK); when the profile is newer the
/// table is stale and the current rows are shown instead, the file kept
/// until OK. Says what happens to the file in either case.
fn pvi_rows_to_open(host: &mut dyn HostApi, p: &Project, pr: &civil_engine::profile::ProfileData, path: &std::path::Path) -> Result<(Vec<Vec<String>>, Option<String>), String> {
    use crate::proftable;
    if !path.exists() {
        proftable::write(path, &pr.pvis)?;
        return Ok((proftable::rows(&pr.pvis)?, None));
    }
    match proftable::read(path) {
        Ok(t) if proftable::keep_exact(&pr.pvis, t.clone()) == pr.pvis => {
            // The cells show the profile's values: nothing is pending, and
            // the file is rewritten from the exact ones.
            proftable::write(path, &pr.pvis)?;
            Ok((proftable::rows(&pr.pvis)?, None))
        }
        Ok(t) => {
            let stale = modified(&p.core().profile_path(&pr.alignment, &pr.name)).zip(modified(path)).is_some_and(|(data, csv)| data > csv);
            if stale {
                host.push_output(&format!(
                    "  The PVI table of '{}' is older than the profile (the profile changed after it was written); the profile's current rows are shown, not the table's. OK rewrites the file with them; Cancel leaves it as it is.",
                    pr.name
                ));
                let notice = "This table file is older than the profile: it was written before the profile last changed, so the current rows are shown. OK rewrites the file; Cancel leaves it as it is.".to_string();
                Ok((proftable::rows(&pr.pvis)?, Some(notice)))
            } else {
                host.push_output(&format!(
                    "  The PVI table of '{}' has changes not applied yet; they are shown here. OK applies them and rewrites the file; Cancel leaves it as it is.",
                    pr.name
                ));
                let notice = "This table file has changes not applied yet; they are shown here. OK applies them; Cancel leaves the file as it is.".to_string();
                Ok((proftable::rows_lossy(&t), Some(notice)))
            }
        }
        Err(e) => {
            host.push_output(&format!(
                "  The PVI table of '{}' cannot be read ({e}); the profile's rows are shown. OK replaces it; Cancel leaves it as it is.",
                pr.name
            ));
            Ok((proftable::rows(&pr.pvis)?, None))
        }
    }
}

/// Open the RD_PROFEDIT table dialog for a design profile found by `name`
/// and `align`, as `RD_PROFEDIT <profile> [ALIGN=<alignment>]` reads them.
fn open_pvi_dialog(host: &mut dyn HostApi, p: &Project, name: &str, align: Option<&str>) -> Result<(), String> {
    let pr = find_profile(p, name, align)?;
    if pr.source != civil_engine::profile::Source::Layout {
        return Err(format!("'{}' is a surface profile; it follows its surface and is not edited by hand.", pr.name));
    }
    let a = load(host, &pr.alignment)?;
    // OK dispatches RD_PROFAPPLY with the profile named: a name the line
    // can't carry (or that reads back as another profile) could never be
    // applied, so refuse it before the dialog opens.
    let token = carried_token(&pr.name).ok_or_else(|| format!("'{}': the typed line can't carry this profile's name (single spaces between words; no = or #)", pr.name))?;
    let align_token = carried_token(&pr.alignment)
        .ok_or_else(|| format!("'{}': the typed line can't carry this alignment's name in ALIGN= (single spaces between words; no = or #)", pr.alignment))?;
    let dispatch = format!("RD_PROFAPPLY {token} ALIGN={align_token}");
    let (rn, ra) = profile_args(dispatch.strip_prefix("RD_PROFAPPLY ").unwrap())?;
    match find_profile(p, &rn, ra.as_deref()) {
        Ok(x) if x.name == pr.name && x.alignment == pr.alignment => {}
        Ok(x) => return Err(format!("'{}' ({}): the typed line would read '{}' ({}); rename it first", pr.name, pr.alignment, x.name, x.alignment)),
        Err(e) => return Err(e),
    }
    // OK's line carries the fingerprint of the profile file its rows came
    // from: the apply refuses if the profile changed while the dialog was
    // open (the profile window's Save can, in its own process).
    let expect = source_fingerprint(&[p.core().profile_path(&pr.alignment, &pr.name)]);
    let dispatch = format!("{dispatch} EXPECT={expect}");
    let path = proftable_path(p, &pr);
    let (rows, notice) = pvi_rows_to_open(host, p, &pr, &path)?;
    host.push_info(&format!(
        "Civil-OCS: PVI table of '{}' ({}): {}. Edit the stations, elevations and curves; OK applies them.",
        pr.name,
        pr.alignment,
        plural(pr.pvis.len(), "PVI")
    ));
    host.start_interactive(crate::commands::polished(Box::new(ProfEditDialog { pr, a, path, rows, notice, dispatch, error: None, closed: false, project: Project { name: p.name.clone(), dir: p.dir.clone() } })));
    Ok(())
}

/// The RD_PROFEDIT table dialog. OK checks the rows, writes the table as the
/// CSV export and dispatches `RD_PROFAPPLY`, which applies them. A bad table
/// opens the dialog again with the error and the rows as typed; nothing is
/// written.
struct ProfEditDialog {
    pr: civil_engine::profile::ProfileData,
    /// The profile's alignment, to show stations in the engine's messages.
    a: Alignment,
    path: std::path::PathBuf,
    rows: Vec<Vec<String>>,
    /// Shown inside the dialog: why these rows (an unapplied edit, a stale
    /// table file).
    notice: Option<String>,
    /// The line OK dispatches: `RD_PROFAPPLY <profile> ALIGN=<alignment>
    /// EXPECT=<fingerprint>`.
    dispatch: String,
    error: Option<String>,
    /// OK or Cancel was given (see [`SuperEditDialog`]).
    closed: bool,
    /// The project, to see whether the profile changed while the dialog was
    /// open (the profile window saves in its own process).
    project: Project,
}

impl ProfEditDialog {
    /// Check the submitted rows; on success, the PVIs to write and apply.
    /// A cell that still shows the profile's value keeps its exact value
    /// (the table displays 3 decimals), so OK with no edits changes nothing.
    fn check(&self, rows: &[Vec<String>]) -> Result<Vec<civil_engine::profile::Pvi>, String> {
        let pvis = crate::proftable::keep_exact(&self.pr.pvis, crate::proftable::from_rows(rows)?);
        civil_engine::profile::Profile::build(&pvis).map_err(|e| e.message(&shown(&self.a)))?;
        Ok(pvis)
    }

    /// Read the profile as it is now into the dialog, so its current rows
    /// are shown; what OK writes and dispatches is rebuilt from them.
    fn reload(&mut self) -> Result<(), String> {
        let current = self
            .project
            .profiles(&self.pr.alignment)
            .into_iter()
            .find(|f| f.name == self.pr.name)
            .ok_or_else(|| format!("profile '{}' of '{}' was removed", self.pr.name, self.pr.alignment))?;
        let data = self.project.alignment(&current.alignment)?;
        let a = Alignment::new(&data).map_err(|e| format!("'{}' doesn't build now: {e}", current.alignment))?;
        let token = carried_token(&current.name).ok_or_else(|| format!("'{}': the typed line can't carry its name", current.name))?;
        let align_token = carried_token(&current.alignment).ok_or_else(|| format!("'{}': the typed line can't carry its name", current.alignment))?;
        let expect = source_fingerprint(&[self.project.core().profile_path(&current.alignment, &current.name)]);
        self.rows = crate::proftable::rows(&current.pvis)?;
        self.pr = current;
        self.a = a;
        self.dispatch = format!("RD_PROFAPPLY {token} ALIGN={align_token} EXPECT={expect}");
        self.error = Some(format!(
            "The profile '{}' on '{}' changed while this dialog was open (the profile window's Save or a profile command wrote it); nothing was applied.",
            self.pr.name, self.pr.alignment
        ));
        self.notice = Some("The current rows are shown; the rows typed here were not applied. OK applies them as they are.".to_owned());
        Ok(())
    }

    /// The rows to show again: the submitted cells, blank ones dropped, PVI
    /// renumbered so "PVI n" in the error is the row that shows n.
    fn kept(rows: &[Vec<String>]) -> Vec<Vec<String>> {
        rows.iter()
            .filter(|r| r.iter().skip(1).any(|c| !c.trim().is_empty()))
            .enumerate()
            .map(|(i, r)| {
                let mut r = r.clone();
                r.resize(crate::proftable::HEADERS.len(), String::new());
                r[0] = (i + 1).to_string();
                r
            })
            .collect()
    }
}

impl InteractiveCommand for ProfEditDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_PROFEDIT  {e}. Fix the table:"),
            None => format!("RD_PROFEDIT  PVI table of '{}' ({}):", self.pr.name, self.pr.alignment),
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
        (!self.closed).then(|| prof_edit_dialog(&self.pr, &self.rows, self.error.as_deref(), self.notice.as_deref()))
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.closed = true;
            return CommandStep::Done;
        };
        let Some(DialogValue::Table(rows)) = values.get("table") else {
            self.closed = true;
            return CommandStep::Done;
        };
        // Nothing is applied over a change made in another process while the
        // dialog was open; the current rows replace the stale ones on screen.
        let current = self.project.profiles(&self.pr.alignment).into_iter().find(|f| f.name == self.pr.name);
        if current.as_ref() != Some(&self.pr) {
            if let Err(e) = self.reload() {
                self.error = Some(format!(
                    "The profile '{}' on '{}' changed while this dialog was open and cannot be read now: {e}. Nothing was applied.",
                    self.pr.name, self.pr.alignment
                ));
            }
            return CommandStep::NeedPoint;
        }
        let result = self.check(rows).and_then(|pvis| crate::proftable::write(&self.path, &pvis));
        match result {
            Ok(()) => {
                self.closed = true;
                self.error = None;
                // TABLE= is the file just written: a refused apply removes it,
                // so it cannot be applied later over the change.
                let table = source_fingerprint(&[self.path.clone()]);
                CommandStep::Dispatch(format!("{} TABLE={table}", self.dispatch))
            }
            Err(e) => {
                self.rows = Self::kept(rows);
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// The RD_PROFEDIT dialog: one row per PVI; rows can be added and deleted.
fn prof_edit_dialog(pr: &civil_engine::profile::ProfileData, rows: &[Vec<String>], error: Option<&str>, notice: Option<&str>) -> DialogDef {
    let mut d = DialogDef::new(format!("PVI table of '{}' ({})", pr.name, pr.alignment)).width(980.0);
    if let Some(e) = error {
        d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}. The profile is unchanged."), align_h: None });
    }
    if let Some(n) = notice {
        d = d.with_control(DialogControl::InfoText { text: n.to_owned(), align_h: None });
    }
    d.with_control(DialogControl::InfoText {
        text: "One row per PVI: Station and Elevation, then Curve and the value that defines it (Length or K for Parabola, \
               LengthIn and LengthOut for Unsymmetric, Radius or Length for Circular). PVI and the grades are for reading."
            .into(),
        align_h: None,
    })
    .with_control(DialogControl::Table {
        id: "table".into(),
        label: None,
        headers: crate::proftable::HEADERS.iter().map(|h| h.to_string()).collect(),
        rows: rows.to_vec(),
        allow_add: true,
        allow_delete: true,
    })
}

/// `RD_PROFAPPLY <profile> [ALIGN=<alignment>]`: apply the PVI table file,
/// save the profile and redraw its views. Typed only: the RD_PROFEDIT
/// dialog's OK runs it. Bare, with several design profiles,
/// [`ProfilePickDialog`] asks which one.
pub fn prof_apply(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // The table dialog's OK carries EXPECT= (the profile file its rows
        // were built from) and TABLE= (the table file it wrote).
        let DialogTokens { args, expect, table } = split_dialog_tokens(args)?;
        let (name, align) = profile_args(args)?;
        let p = project::current(host)?;
        if args.trim().is_empty() {
            if let Some(d) = ProfilePickDialog::from_project(&p, true) {
                host.start_interactive(crate::commands::polished(Box::new(d)));
                return Ok(());
            }
        }
        let mut pr = find_profile(&p, &name, align.as_deref())?;
        let path = proftable_path(&p, &pr);
        if let Some(expect) = expect.as_deref() {
            let now = source_fingerprint(&[p.core().profile_path(&pr.alignment, &pr.name)]);
            if now != expect {
                let note = drop_unapplied_table(&path, table.as_deref());
                return Err(format!(
                    "The profile '{}' on '{}' changed while its PVI table was open in the dialog (the profile window's Save or a profile command wrote it); nothing was applied.{note} Open it again with RD_PROFEDIT {} to get the current rows.",
                    pr.name, pr.alignment, pr.name
                ));
            }
        }
        // A cell showing the profile's value keeps its exact value: the
        // table's 3 decimals are display only, so a table with no edits (one
        // written from the dialog, say) must not round the profile.
        let pvis = crate::proftable::keep_exact(&pr.pvis, crate::proftable::read(&path)?);
        let a = load(host, &pr.alignment)?;
        civil_engine::profile::Profile::build(&pvis).map_err(|e| e.message(&shown(&a)))?;
        if pvis == pr.pvis {
            host.push_info(&format!("Civil-OCS: the table of '{}' has no changes.", pr.name));
            return Ok(());
        }
        // A table written before the profile last changed would apply as a
        // hand edit and revert that change: refuse it.
        if modified(&p.core().profile_path(&pr.alignment, &pr.name)).zip(modified(&path)).is_some_and(|(data, csv)| data > csv) {
            return Err(format!(
                "The PVI table of '{}' is older than the profile (it changed after the table was written), so it was not applied. Open it again with RD_PROFEDIT {} to get its current rows.",
                pr.name, pr.name
            ));
        }
        pr.pvis = pvis;
        detach(host, &mut pr);
        p.save_profile(&pr)?;
        crate::proftable::write(&path, &pr.pvis)?;
        host.push_undo(&undo_cmd("RD_PROFAPPLY"));
        redraw_views(host, &p, Some(&pr.alignment))?;
        refresh_profile_dependents(host, &p, &pr.alignment, &pr.name);
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!("Civil-OCS: applied the PVI table of '{}' ({} PVIs).", pr.name, pr.pvis.len()));
        Ok(())
    });
}

/// Options of the whole-profile commands: ALIGN= and the others named, as
/// (key, value); unknown keys refused.
pub(super) type ProfileOpts = (String, Option<String>, Vec<(String, String)>);

pub(super) fn profile_opts(args: &str, keys: &[&str]) -> Result<ProfileOpts, String> {
    let (opts, _, rest) = split_args(args);
    let mut align = None;
    let mut out = Vec::new();
    for (k, v) in opts {
        match k.as_str() {
            "ALIGN" | "ALIGNMENT" => align = Some(v.clone()),
            k2 if keys.contains(&k2) => out.push((k, v)),
            _ => return Err(format!("Unknown option '{k}' (ALIGN, {})", keys.join(", "))),
        }
    }
    Ok((rest, align, out))
}

pub(super) fn opt<'a>(opts: &'a [(String, String)], key: &str) -> Option<&'a str> {
    opts.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

pub(super) fn opt_num(opts: &[(String, String)], key: &str) -> Result<Option<f64>, String> {
    opt(opts, key).map(|v| v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{key}={v}: needs a number"))).transpose()
}

/// A displayed station option as an internal station of `a`.
pub(super) fn opt_station(a: &Alignment, opts: &[(String, String)], key: &str) -> Result<Option<f64>, String> {
    opt(opts, key).map(|v| parse_station(v).map(|s| a.station_to_internal(s))).transpose()
}

/// The largest elevation (m) a profile command accepts, and the largest
/// raise or offset: past it the grades and curves overflow.
pub(super) const MAX_ELEVATION: f64 = 1e6;
/// The largest station (m) a profile file may give.
pub(super) const MAX_STATION: f64 = 1e9;

/// A raise or offset of `dz` m that stays in range.
pub(super) fn check_dz(dz: f64) -> Result<f64, String> {
    if dz.is_finite() && dz.abs() <= MAX_ELEVATION {
        Ok(dz)
    } else {
        Err(format!("DZ={dz}: out of range (at most {MAX_ELEVATION} m up or down)."))
    }
}

/// Whether `start` follows `target` (alignment, profile), directly or
/// through other offset and superimposed profiles: linking `target` to it
/// would then make a loop that no rebuild could settle.
fn follows(p: &Project, start: &civil_engine::profile::ProfileData, target: (&str, &str)) -> bool {
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut cur = Some(start.clone());
    while let Some(c) = cur {
        if c.alignment.eq_ignore_ascii_case(target.0) && c.name.eq_ignore_ascii_case(target.1) {
            return true;
        }
        let key = (c.alignment.to_lowercase(), c.name.to_lowercase());
        if seen.contains(&key) {
            return false;
        }
        seen.push(key);
        let next = match (&c.offset_of, &c.superimposed_of) {
            (Some(l), _) => Some((c.alignment.clone(), l.parent.clone())),
            (None, Some(l)) => Some((l.alignment.clone(), l.profile.clone())),
            _ => None,
        };
        cur = next.and_then(|(a, n)| p.profiles(&a).into_iter().find(|q| q.name.eq_ignore_ascii_case(&n)));
    }
    false
}

/// `RD_PROFCOPY <profile> NAME=<new> [ALIGN=] [FROM=<sta>] [TO=<sta>]
/// [TOALIGN=<alignment>]`: copy a profile (Civil 3D's Copy Profile Data),
/// or the part from FROM to TO, cut with PVIs on the profile there; curves
/// crossing a cut are dropped. A surface profile is frozen into a design
/// profile (its sampled points become PVIs, no curves). TOALIGN puts the
/// copy on another alignment at the same displayed stations. Bare, with a
/// project open, it opens [`CopyDialog`] first.
pub fn prof_copy(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let d = CopyDialog::from_project(project::current(host)?);
            if d.profiles.is_empty() {
                return Err("The project has no profiles to copy (make one with RD_PROFILESURF or RD_PVI).".into());
            }
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let (name, align, opts) = profile_opts(args, &["NAME", "FROM", "TO", "TOALIGN"])?;
        let new_name = opt(&opts, "NAME").map(|v| v.replace('_', " ")).ok_or("Give the copy a name: NAME=<new>")?;
        if name.is_empty() {
            return Err("Name the profile to copy (RD_PROFILELIST lists them).".into());
        }
        let p = project::current(host)?;
        let src = find_profile(&p, &name, align.as_deref())?;
        let a = load(host, &src.alignment)?;
        let (from, to) = (opt_station(&a, &opts, "FROM")?, opt_station(&a, &opts, "TO")?);
        let c = civil_engine::profile_edit::cut(&src.pvis, from, to).map_err(|e| e.to_string())?;
        let (lo, hi) = (c.pvis[0].station, c.pvis[c.pvis.len() - 1].station);
        let gaps: Vec<[f64; 2]> = src.gaps.iter().filter(|g| g[1] > lo && g[0] < hi).map(|g| [g[0].max(lo), g[1].min(hi)]).collect();
        let target = match opt(&opts, "TOALIGN") {
            Some(t) => load(host, t)?,
            None => a.clone(),
        };
        let tname = target.name.clone().unwrap_or_default();
        let new_name = p.profile_name(&tname, &new_name);
        if tname.eq_ignore_ascii_case(&src.alignment) && new_name.eq_ignore_ascii_case(&src.name) {
            return Err("The copy needs a name of its own.".into());
        }
        // Onto another alignment by displayed station.
        let map = |s: f64| target.station_to_internal(a.internal_to_station(s));
        let pvis: Vec<_> = c.pvis.iter().map(|q| civil_engine::profile::Pvi { station: map(q.station), ..*q }).collect();
        let gaps: Vec<[f64; 2]> = gaps.iter().map(|g| [map(g[0]), map(g[1])]).collect();
        civil_engine::profile::Profile::build(&pvis).map_err(|e| e.message(&shown(&target)))?;
        let (t0, t1) = (target.internal_start(), target.internal_start() + target.length);
        if pvis[0].station < t0 - 1e-6 || pvis[pvis.len() - 1].station > t1 + 1e-6 {
            host.push_output(&format!("  The copy runs past the ends of '{tname}' ({} to {}).", draw::format_station(target.internal_to_station(t0), 2), draw::format_station(target.internal_to_station(t1), 2)));
        }
        if let civil_engine::profile::Source::Surface { surface, .. } = &src.source {
            host.push_output(&format!("  '{}' is a surface profile of '{surface}': the copy is a design profile of its {} sampled points (no curves) and won't follow the surface.", src.name, pvis.len()));
        }
        for s in &c.dropped {
            host.push_output(&format!("  The curve at PVI {} crossed a cut and was dropped (its PVI stays).", draw::format_station(a.internal_to_station(*s), 2)));
        }
        let copy = civil_engine::profile::ProfileData { name: new_name.clone(), alignment: tname.clone(), desc: src.desc.clone(), pvis, gaps, ..Default::default() };
        let replaced = p.profiles(&tname).iter().any(|q| q.name.eq_ignore_ascii_case(&new_name));
        save_profile_and_refresh(host, &p, &target, &copy, "RD_PROFCOPY")?;
        host.push_info(&format!(
            "Civil-OCS: copied '{}' to '{new_name}' on '{tname}' ({} PVIs, {} to {}){}.",
            src.name,
            copy.pvis.len(),
            draw::format_station(target.internal_to_station(copy.pvis[0].station), 2),
            draw::format_station(target.internal_to_station(copy.pvis[copy.pvis.len() - 1].station), 2),
            if replaced { ", replacing the old one" } else { "" }
        ));
        Ok(())
    });
}

/// `<name> <word>`, or `<name> <word> 2`, 3, … : the first not on `align`.
/// A `_` in the name becomes a space, as the typed line can't carry one.
fn free_profile_name(project: &Project, name: &str, align: &str, word: &str) -> String {
    let name = name.replace('_', " ");
    let used: Vec<String> = project.profiles(align).into_iter().map(|f| f.name.to_lowercase()).collect();
    (1..)
        .map(|i| if i == 1 { format!("{name} {word}") } else { format!("{name} {word} {i}") })
        .find(|n| !used.contains(&n.to_lowercase()))
        .unwrap()
}

/// The bare `RD_PROFCOPY` dialog: a Choice of profile (labelled with its
/// alignment; surface ones marked, as the copy freezes them), NAME
/// (suggested free on the first profile's alignment), optional FROM and TO
/// stations and the target alignment (first entry: the profile's own). OK
/// dispatches `RD_PROFCOPY <profile> NAME=<new> [FROM=] [TO=] [TOALIGN=]
/// ALIGN=<alignment>`, read back with the typed form's own parsing as in
/// [`RaiseDialog`]. A NAME or TOALIGN the line can't spell (a real `_`),
/// a name already used on the target, or a bad station or range reopens
/// with a message; the typed form would replace a profile of that name.
struct CopyDialog {
    project: Project,
    /// Every profile: (profile, alignment, is a surface profile).
    profiles: Vec<(String, String, bool)>,
    /// Alignment names, for the target Choice (after "same alignment").
    aligns: Vec<String>,
    pick: usize,
    name: String,
    /// The NAME last suggested (for `pick` onto `target`): a NAME left at
    /// it follows a change of profile or target, an edited one stays.
    suggested: String,
    from: String,
    to: String,
    /// 0: the profile's own alignment; i: `aligns[i - 1]`.
    target: usize,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfProfileDialog::closed`).
    closed: bool,
}

impl CopyDialog {
    fn from_project(project: Project) -> Self {
        let aligns: Vec<String> = project.alignments().into_iter().filter_map(|a| a.name).collect();
        let profiles: Vec<(String, String, bool)> = aligns
            .iter()
            .flat_map(|a| project.profiles(a).into_iter().map(move |f| (f.name, a.clone(), f.source != civil_engine::profile::Source::Layout)))
            .collect();
        let name = profiles.first().map(|(n, a, _)| Self::free_name(&project, n, a)).unwrap_or_default();
        Self { project, profiles, aligns, pick: 0, suggested: name.clone(), name, from: String::new(), to: String::new(), target: 0, error: None, closed: false }
    }

    /// `<name> copy`, or `<name> copy 2`, 3, … : the first not on `align`.
    /// A `_` in the name becomes a space, as the line can't carry one.
    fn free_name(project: &Project, name: &str, align: &str) -> String {
        free_profile_name(project, name, align, "copy")
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Copy Profile").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not run: {e}"), align_h: None });
        }
        let labels = self.profiles.iter().map(|(n, a, s)| if *s { format!("{n} ({a}, surface)") } else { format!("{n} ({a})") }).collect();
        let targets = std::iter::once("Same alignment".to_string()).chain(self.aligns.iter().cloned()).collect();
        // One help line, then plain labels (batch 9).
        d.with_control(DialogControl::InfoText { text: "Copies the profile, or only the part between two stations, as a design profile.".into(), align_h: None })
            .with_control(DialogControl::Choice { id: "profile".into(), label: "Profile to copy".into(), options: labels, default_index: self.pick })
            .with_control(DialogControl::Text { id: "name".into(), label: "Name of the copy".into(), default: self.name.clone() })
            .with_control(DialogControl::Text { id: "from".into(), label: "From station (blank: start)".into(), default: self.from.clone() })
            .with_control(DialogControl::Text { id: "to".into(), label: "To station (blank: end)".into(), default: self.to.clone() })
            .with_control(DialogControl::Choice { id: "target".into(), label: "Onto alignment".into(), options: targets, default_index: self.target })
            .submit_label("Copy")
    }

    /// Keep the submitted values, then the line to dispatch for them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("profile") {
            if *index < self.profiles.len() {
                self.pick = *index;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("target") {
            if *index <= self.aligns.len() {
                self.target = *index;
            }
        }
        for (id, slot) in [("name", &mut self.name), ("from", &mut self.from), ("to", &mut self.to)] {
            match values.get(id) {
                Some(DialogValue::Text(t)) => *slot = t.trim().to_owned(),
                Some(DialogValue::Number(x)) => *slot = x.to_string(),
                _ => {}
            }
        }
        let (src, align, _) = self.profiles[self.pick].clone();
        let target = if self.target == 0 { align.clone() } else { self.aligns[self.target - 1].clone() };
        // A NAME left at the suggestion made for another profile or target
        // follows the change: refill it and let the user check it.
        let fresh = Self::free_name(&self.project, &src, &target);
        if self.name == self.suggested && fresh != self.suggested {
            self.name = fresh.clone();
            self.suggested = fresh;
            return Err(format!("The name now suggests '{}' for '{src}' on '{target}'; check it", self.name));
        }
        let new = self.name.clone();
        if new.is_empty() {
            return Err("Give the copy a name".into());
        }
        if new.contains('_') {
            return Err(format!("Name '{new}': an underscore reads as a space here; use a space"));
        }
        if new.chars().any(|c| c.is_whitespace() && c != ' ') {
            return Err(format!("Name '{new}': use plain spaces"));
        }
        if self.project.profiles(&target).iter().any(|q| q.name.eq_ignore_ascii_case(&new)) {
            return Err(format!("'{target}' already has a profile '{new}'; pick another name"));
        }
        let mut want: Vec<(String, String)> = vec![("NAME".into(), new.replace(' ', "_"))];
        for (k, v) in [("FROM", &self.from), ("TO", &self.to)] {
            if !v.is_empty() {
                if v.contains(char::is_whitespace) || v.starts_with('#') {
                    return Err(format!("{k}={v}: give one value, with no spaces"));
                }
                parse_station(v).map_err(|e| format!("{k}: {e}"))?;
                want.push((k.into(), v.clone()));
            }
        }
        // The range as the typed form cuts it.
        let pr = find_profile(&self.project, &src, Some(&align))?;
        let a = Alignment::new(&self.project.alignment(&align)?).map_err(|e| e.to_string())?;
        civil_engine::profile_edit::cut(&pr.pvis, opt_station(&a, &want, "FROM")?, opt_station(&a, &want, "TO")?).map_err(|e| e.to_string())?;
        if target != align {
            let Some(token) = carried_token(&target) else {
                return Err(format!("'{target}': the typed line can't carry this alignment's name (single spaces between words; no = or #); rename it first"));
            };
            want.push(("TOALIGN".into(), token));
        }
        let opts = opts_text(&want);
        let with = format!("RD_PROFCOPY {src} {opts} ALIGN={}", align.replace(' ', "_"));
        let without = format!("RD_PROFCOPY {src} {opts}");
        // Read each line back as the typed command will.
        let reads = |line: &str| {
            let Ok((rest, a, o)) = profile_opts(line.strip_prefix("RD_PROFCOPY").unwrap_or_default(), &["NAME", "FROM", "TO", "TOALIGN"]) else { return false };
            let (_, hex, _) = split_args(line);
            let to_ok = opt(&o, "TOALIGN").is_none_or(|t| self.project.alignment(t).is_ok_and(|d| d.name.as_deref() == Some(target.as_str())));
            hex.is_none()
                && o == want
                && to_ok
                && opt(&o, "NAME").map(|v| v.replace('_', " ")).as_deref() == Some(new.as_str())
                && !rest.is_empty()
                && find_profile(&self.project, &rest, a.as_deref()).is_ok_and(|f| f.name == src && f.alignment == align)
        };
        [with, without].into_iter().find(|l| reads(l)).ok_or_else(|| {
            format!("the typed line can't name '{src}' on '{align}' (it reads as another name, an option or a pick); rename it first")
        })
    }
}

impl InteractiveCommand for CopyDialog {
    /// Hunt (pattern 1): the suggested name follows the profile and the target alignment, in the open dialog. It took an
    /// OK and a reopened dialog ("the fields now show ...") before. What
    /// the user typed is kept, as `take` keeps it.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || !super::dialog_rules::is_list_change(&event, &["profile", "target"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let _ = self.take(&super::dialog_rules::event_values(&event));
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_PROFCOPY  {e}. Fix the values:"),
            None => "RD_PROFCOPY  Copy profile:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter while the dialog is open keeps it; once answered it ends.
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

/// `RD_PROFRAISE <profile> DZ=<m> [ALIGN=] [FROM=<sta>] [TO=<sta>]`: raise
/// (or lower) the PVIs in the range (all by default), Civil 3D's
/// Raise/Lower PVIs. An offset profile raised whole keeps following its
/// parent, at the new offset; raised in part, it no longer follows.
/// Bare, with a project open, it opens [`RaiseDialog`] first.
pub fn prof_raise(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let d = RaiseDialog::from_project(project::current(host)?);
            if d.design.is_empty() {
                return Err("The project has no design profiles to raise (surface profiles can't be; RD_PROFCOPY makes a design copy).".into());
            }
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let (name, align, opts) = profile_opts(args, &["DZ", "FROM", "TO"])?;
        let dz = check_dz(opt_num(&opts, "DZ")?.ok_or("Give DZ=<m> (negative lowers).")?)?;
        if name.is_empty() {
            return Err("Name the profile (RD_PROFILELIST lists them).".into());
        }
        let p = project::current(host)?;
        let mut pr = find_profile(&p, &name, align.as_deref())?;
        if pr.source != civil_engine::profile::Source::Layout {
            return Err(format!("'{}' is a surface profile; copy it to a design profile first (RD_PROFCOPY).", pr.name));
        }
        let a = load(host, &pr.alignment)?;
        let (from, to) = (opt_station(&a, &opts, "FROM")?, opt_station(&a, &opts, "TO")?);
        let (pvis, n) = civil_engine::profile_edit::raise(&pr.pvis, dz, from, to);
        if n == 0 {
            return Err("No PVIs in that range.".into());
        }
        let whole = n == pr.pvis.len();
        pr.pvis = pvis;
        match pr.offset_of.as_mut() {
            Some(link) if whole => {
                link.dz += dz;
                host.push_output(&format!("  '{}' still follows '{}', now {:+.3} m from it.", pr.name, link.parent, link.dz));
            }
            _ => detach(host, &mut pr),
        }
        save_profile_and_refresh(host, &p, &a, &pr, "RD_PROFRAISE")?;
        host.push_info(&format!("Civil-OCS: '{}': {n_pvi} {} {:.3} m.", pr.name, if dz >= 0.0 { "raised" } else { "lowered" }, dz.abs(), n_pvi = plural(n, "PVI")));
        Ok(())
    });
}

/// The bare `RD_PROFRAISE` dialog: a Choice of design profile (labelled
/// with its alignment; surface profiles can't be raised), DZ and optional
/// FROM and TO stations. OK dispatches the typed line
/// `RD_PROFRAISE <profile> DZ=<m> ALIGN=<alignment> [FROM=] [TO=]`. The
/// values are checked as the typed form checks them, and the line is read
/// back with the typed form's own lookup ([`find_profile`]): when ALIGN=
/// can't carry the alignment's name (a real `_` reads as a space) the line
/// goes without it if the profile name alone finds it; a name that still
/// reads as another profile, an option or a pick reopens with a message.
struct RaiseDialog {
    project: Project,
    /// Design profiles: (profile, alignment).
    design: Vec<(String, String)>,
    pick: usize,
    dz: String,
    from: String,
    to: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfProfileDialog::closed`).
    closed: bool,
}

impl RaiseDialog {
    fn from_project(project: Project) -> Self {
        let design = project
            .alignments()
            .into_iter()
            .filter_map(|a| a.name)
            .flat_map(|a| project.profiles(&a).into_iter().filter(|f| f.source == civil_engine::profile::Source::Layout).map(move |f| (f.name, a.clone())))
            .collect();
        Self { project, design, pick: 0, dz: String::new(), from: String::new(), to: String::new(), error: None, closed: false }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Raise / Lower Profile").width(440.0);
        if let Some(e) = &self.error {
            // In the dialog's words (hunt 4: `Give DZ=<m>` named a key the
            // dialog does not show).
            let e = super::common::plain_refusal(e, &[("DZ", "Raise by"), ("FROM", "From station"), ("TO", "To station")]);
            d = d.with_control(DialogControl::InfoText { text: format!("Not run: {e}"), align_h: None });
        }
        let labels = self.design.iter().map(|(n, a)| format!("{n} ({a})")).collect();
        // One help line, then plain labels with their units (batch 9).
        d.with_control(DialogControl::InfoText { text: "Moves the PVIs between the two stations up or down. Curves keep their lengths.".into(), align_h: None })
            .with_control(DialogControl::Choice { id: "profile".into(), label: "Design profile".into(), options: labels, default_index: self.pick })
            .with_control(DialogControl::Text { id: "dz".into(), label: "Raise by (m, negative lowers)".into(), default: self.dz.clone() })
            .with_control(DialogControl::Text { id: "from".into(), label: "From station (blank: start)".into(), default: self.from.clone() })
            .with_control(DialogControl::Text { id: "to".into(), label: "To station (blank: end)".into(), default: self.to.clone() })
            .submit_label("Raise / Lower")
    }

    /// Keep the submitted values, then the line to dispatch for them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("profile") {
            if *index < self.design.len() {
                self.pick = *index;
            }
        }
        for (id, slot) in [("dz", &mut self.dz), ("from", &mut self.from), ("to", &mut self.to)] {
            match values.get(id) {
                Some(DialogValue::Text(t)) => *slot = t.trim().to_owned(),
                Some(DialogValue::Number(x)) => *slot = x.to_string(),
                _ => {}
            }
        }
        let mut want: Vec<(String, String)> = vec![("DZ".into(), self.dz.clone())];
        for (k, v) in [("FROM", &self.from), ("TO", &self.to)] {
            if !v.is_empty() {
                want.push((k.into(), v.clone()));
            }
        }
        if self.dz.is_empty() {
            return Err("Give DZ=<m> (negative lowers)".into());
        }
        for (k, v) in &want {
            if v.contains(char::is_whitespace) || v.starts_with('#') {
                return Err(format!("{k}={v}: give one value, with no spaces"));
            }
        }
        // The typed command's own range check, so a DZ it would refuse
        // reopens the dialog instead of closing it.
        check_dz(opt_num(&want, "DZ")?.unwrap_or(0.0))?;
        for (k, v) in &want[1..] {
            parse_station(v).map_err(|e| format!("{k}: {e}"))?;
        }
        let (name, align) = &self.design[self.pick];
        let opts = opts_text(&want);
        let with = format!("RD_PROFRAISE {name} {opts} ALIGN={}", align.replace(' ', "_"));
        let without = format!("RD_PROFRAISE {name} {opts}");
        // Read each line back as the typed command will.
        let reads = |line: &str| {
            let Ok((rest, a, o)) = profile_opts(line.strip_prefix("RD_PROFRAISE").unwrap_or_default(), &["DZ", "FROM", "TO"]) else { return false };
            let (_, hex, _) = split_args(line);
            hex.is_none() && o == want && !rest.is_empty() && find_profile(&self.project, &rest, a.as_deref()).is_ok_and(|f| &f.name == name && &f.alignment == align)
        };
        [with, without].into_iter().find(|l| reads(l)).ok_or_else(|| {
            format!("the typed line can't name '{name}' on '{align}' (it reads as another name, an option or a pick); rename it first")
        })
    }
}

impl InteractiveCommand for RaiseDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_PROFRAISE  {e}. Fix the values:"),
            None => "RD_PROFRAISE  Raise / lower profile:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter while the dialog is open keeps it; once answered it ends.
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

/// `RD_PROFOFFSET <profile> NAME=<new> [ALIGN=] (DZ=<m> | SLOPE=<%>
/// WIDTH=<m>)`: a profile following another `dz` above it (or across a
/// width at a cross slope: dz = slope·width/100, so −2 % over 3.6 m is
/// −0.072). It stays linked: whenever the parent is saved, it is rebuilt.
/// Bare, with a project open, it opens [`OffsetDialog`] first.
pub fn prof_offset(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let d = OffsetDialog::from_project(project::current(host)?);
            if d.profiles.is_empty() {
                return Err("The project has no profiles to follow (make one with RD_PROFILESURF or RD_PVI).".into());
            }
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let p = project::current(host)?;
        let (pr, parent, dz, replaced) = offset_profile(&p, args)?;
        let a = load(host, &pr.alignment)?;
        save_profile_and_refresh(host, &p, &a, &pr, "RD_PROFOFFSET")?;
        host.push_info(&format!(
            "Civil-OCS: '{}' follows '{parent}' at {dz:+.3} m{}.",
            pr.name,
            if replaced { " (replaced)" } else { "" }
        ));
        Ok(())
    });
}

/// The typed `RD_PROFOFFSET` line read into the offset profile to save:
/// (profile, parent name, DZ, replaces an existing offset). An existing
/// offset of the parent named again in another case keeps its stored
/// name, so it is replaced rather than joined by a second file.
fn offset_profile(p: &Project, args: &str) -> Result<(civil_engine::profile::ProfileData, String, f64, bool), String> {
    let (name, align, opts) = profile_opts(args, &["NAME", "DZ", "SLOPE", "WIDTH"])?;
    let new_name = opt(&opts, "NAME").map(|v| v.replace('_', " ")).ok_or("Give the offset profile a name: NAME=<new>")?;
    if name.is_empty() {
        return Err("Name the profile to follow (RD_PROFILELIST lists them).".into());
    }
    let dz = match (opt_num(&opts, "DZ")?, opt_num(&opts, "SLOPE")?, opt_num(&opts, "WIDTH")?) {
        (Some(dz), None, None) => dz,
        (None, Some(sl), Some(w)) => sl * w / 100.0,
        _ => return Err("Give DZ=<m>, or SLOPE=<%> and WIDTH=<m>.".into()),
    };
    let dz = check_dz(dz)?;
    let parent = find_profile(p, &name, align.as_deref())?;
    if new_name.eq_ignore_ascii_case(&parent.name) {
        return Err("The offset profile needs a name of its own.".into());
    }
    let existing = p.profiles(&parent.alignment).into_iter().find(|q| q.name.eq_ignore_ascii_case(&new_name));
    if existing.as_ref().is_some_and(|e| e.offset_of.is_none()) {
        return Err(format!("'{}' already has a profile '{new_name}' that isn't an offset profile; pick another name.", parent.alignment));
    }
    if follows(p, &parent, (&parent.alignment, &new_name)) {
        return Err(format!("'{}' already follows '{new_name}' (directly or through other profiles); that would make a loop.", parent.name));
    }
    let link = civil_engine::profile::ProfileLink { parent: parent.name.clone(), dz };
    let pr = civil_engine::profile::ProfileData {
        name: existing.as_ref().map_or(new_name, |e| e.name.clone()),
        alignment: parent.alignment.clone(),
        desc: None,
        pvis: civil_engine::profile_edit::offset_pvis(&parent.pvis, dz),
        gaps: parent.gaps.clone(),
        offset_of: Some(link),
        ..Default::default()
    };
    Ok((pr, parent.name, dz, existing.is_some()))
}

/// The bare `RD_PROFOFFSET` dialog: a Choice of the profile to follow
/// (every profile, as the typed form takes any; labelled with its
/// alignment, surface ones marked), NAME (suggested free, following a
/// change of profile as in [`CopyDialog`]), a Choice of DZ or SLOPE and
/// WIDTH, and the three values. OK dispatches `RD_PROFOFFSET <profile>
/// NAME=<new> (DZ= | SLOPE= WIDTH=) [ALIGN=<alignment>]`, read back with
/// the typed form's own parsing as in [`RaiseDialog`]. A NAME the line
/// can't spell, one used on that alignment (except by an offset profile
/// already following this one: the line changes its offset, as typed),
/// bad numbers or values for the other mode reopen with a message.
struct OffsetDialog {
    project: Project,
    /// Every profile: (profile, alignment, is a surface profile).
    profiles: Vec<(String, String, bool)>,
    pick: usize,
    name: String,
    /// The NAME last suggested (for `pick`); see `CopyDialog::suggested`.
    suggested: String,
    /// 0: DZ; 1: SLOPE and WIDTH.
    mode: usize,
    dz: String,
    slope: String,
    width: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfProfileDialog::closed`).
    closed: bool,
}

impl OffsetDialog {
    fn from_project(project: Project) -> Self {
        let profiles: Vec<(String, String, bool)> = project
            .alignments()
            .into_iter()
            .filter_map(|a| a.name)
            .flat_map(|a| project.profiles(&a).into_iter().map(move |f| (f.name, a.clone(), f.source != civil_engine::profile::Source::Layout)))
            .collect();
        let name = profiles.first().map(|(n, a, _)| Self::free_name(&project, n, a)).unwrap_or_default();
        Self {
            project,
            profiles,
            pick: 0,
            suggested: name.clone(),
            name,
            mode: 0,
            dz: String::new(),
            slope: String::new(),
            width: String::new(),
            error: None,
            closed: false,
        }
    }

    fn free_name(project: &Project, name: &str, align: &str) -> String {
        free_profile_name(project, name, align, "offset")
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Offset Profile").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not run: {e}"), align_h: None });
        }
        let labels = self.profiles.iter().map(|(n, a, s)| if *s { format!("{n} ({a}, surface)") } else { format!("{n} ({a})") }).collect();
        // One help line, then plain labels with their units (batch 9).
        d.with_control(DialogControl::InfoText { text: "A profile a fixed height above or below another, which it follows. By slope and width: -2 % over 3.6 m is 0.072 m below.".into(), align_h: None })
            .with_control(DialogControl::Choice { id: "profile".into(), label: "Profile to follow".into(), options: labels, default_index: self.pick })
            .with_control(DialogControl::Text { id: "name".into(), label: "Name of the offset profile".into(), default: self.name.clone() })
            .with_control(DialogControl::Choice {
                id: "mode".into(),
                label: "Offset given as".into(),
                options: vec!["Height".into(), "Slope and width".into()],
                default_index: self.mode,
            })
            .with_control(DialogControl::Text { id: "dz".into(), label: "Height (m, negative is below)".into(), default: self.dz.clone() })
            .with_control(DialogControl::Text { id: "slope".into(), label: "Slope (%)".into(), default: self.slope.clone() })
            .with_control(DialogControl::Text { id: "width".into(), label: "Width (m)".into(), default: self.width.clone() })
            .submit_label("Offset")
    }

    /// Keep the submitted values, then the line to dispatch for them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("profile") {
            if *index < self.profiles.len() {
                self.pick = *index;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("mode") {
            if *index < 2 {
                self.mode = *index;
            }
        }
        for (id, slot) in [("name", &mut self.name), ("dz", &mut self.dz), ("slope", &mut self.slope), ("width", &mut self.width)] {
            match values.get(id) {
                Some(DialogValue::Text(t)) => *slot = t.trim().to_owned(),
                Some(DialogValue::Number(x)) => *slot = x.to_string(),
                _ => {}
            }
        }
        let (src, align, _) = self.profiles[self.pick].clone();
        // A NAME left at the suggestion made for another profile follows
        // the change: refill it and let the user check it.
        let fresh = Self::free_name(&self.project, &src, &align);
        if self.name == self.suggested && fresh != self.suggested {
            self.name = fresh.clone();
            self.suggested = fresh;
            return Err(format!("The name now suggests '{}' for '{src}' on '{align}'; check it", self.name));
        }
        let new = self.name.clone();
        if new.is_empty() {
            return Err("Give the offset profile a name".into());
        }
        if new.contains('_') {
            return Err(format!("Name '{new}': an underscore reads as a space here; use a space"));
        }
        if new.chars().any(|c| c.is_whitespace() && c != ' ') {
            return Err(format!("Name '{new}': use plain spaces"));
        }
        if new.eq_ignore_ascii_case(&src) {
            return Err("The offset profile needs a name of its own".into());
        }
        if let Some(q) = self.project.profiles(&align).into_iter().find(|q| q.name.eq_ignore_ascii_case(&new)) {
            if !q.offset_of.as_ref().is_some_and(|l| l.parent.eq_ignore_ascii_case(&src)) {
                return Err(format!("'{align}' already has a profile '{new}'; pick another name"));
            }
        }
        let mut want: Vec<(String, String)> = vec![("NAME".into(), new.replace(' ', "_"))];
        let (dz, slope, width) = (("DZ", &self.dz), ("SLOPE", &self.slope), ("WIDTH", &self.width));
        let (use_keys, other_keys) = if self.mode == 0 { (vec![dz], vec![slope, width]) } else { (vec![slope, width], vec![dz]) };
        // Refusals in the dialog's labels (hunt 4: `Give DZ`, `Give SLOPE`
        // named the line's keys).
        const WORDS: &[(&str, &str)] = &[("DZ", "Height"), ("SLOPE", "Slope"), ("WIDTH", "Width")];
        let label = |k: &str| WORDS.iter().find(|(key, _)| *key == k).map_or(k, |(_, w)| w).to_owned();
        if let Some((k, _)) = other_keys.iter().find(|(_, v)| !v.is_empty()) {
            let (mode, other) = if self.mode == 0 { ("Height", "Slope and width") } else { ("Slope and width", "Height") };
            return Err(format!("{} is for '{other}', but the offset is given as {mode}; clear it or change 'Offset given as'", label(k)));
        }
        for &(k, v) in &use_keys {
            if v.is_empty() {
                return Err(format!("Give the {}", label(k).to_lowercase()));
            }
            if v.contains(char::is_whitespace) || v.starts_with('#') {
                return Err(format!("{} '{v}': give one value, with no spaces", label(k)));
            }
            want.push((k.into(), v.clone()));
        }
        for (k, _) in &use_keys {
            opt_num(&want, k).map_err(|e| super::common::plain_words(&e, WORDS))?;
        }
        // The typed command's range check on the resulting offset (DZ, or
        // SLOPE × WIDTH / 100): a value it would refuse reopens the dialog.
        let dz = if self.mode == 0 {
            opt_num(&want, "DZ")?.unwrap_or(0.0)
        } else {
            opt_num(&want, "SLOPE")?.unwrap_or(0.0) * opt_num(&want, "WIDTH")?.unwrap_or(0.0) / 100.0
        };
        check_dz(dz).map_err(|e| super::common::plain_words(&e, WORDS))?;
        let opts = opts_text(&want);
        let with = format!("RD_PROFOFFSET {src} {opts} ALIGN={}", align.replace(' ', "_"));
        let without = format!("RD_PROFOFFSET {src} {opts}");
        // Read each line back as the typed command will.
        let reads = |line: &str| {
            let Ok((rest, a, o)) = profile_opts(line.strip_prefix("RD_PROFOFFSET").unwrap_or_default(), &["NAME", "DZ", "SLOPE", "WIDTH"]) else { return false };
            let (_, hex, _) = split_args(line);
            hex.is_none()
                && o == want
                && opt(&o, "NAME").map(|v| v.replace('_', " ")).as_deref() == Some(new.as_str())
                && !rest.is_empty()
                && find_profile(&self.project, &rest, a.as_deref()).is_ok_and(|f| f.name == src && f.alignment == align)
        };
        [with, without].into_iter().find(|l| reads(l)).ok_or_else(|| {
            format!("the typed line can't name '{src}' on '{align}' (it reads as another name, an option or a pick); rename it first")
        })
    }
}

impl InteractiveCommand for OffsetDialog {
    /// Hunt (pattern 1): the suggested name follows the profile, in the open dialog. It took an
    /// OK and a reopened dialog ("the fields now show ...") before. What
    /// the user typed is kept, as `take` keeps it.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || !super::dialog_rules::is_list_change(&event, &["profile"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let _ = self.take(&super::dialog_rules::event_values(&event));
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_PROFOFFSET  {e}. Fix the values:"),
            None => "RD_PROFOFFSET  Offset profile:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter while the dialog is open keeps it; once answered it ends.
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

/// `RD_PROFSUPERIMPOSE <profile> [ALIGN=<source alignment>] TO=<target
/// alignment> [NAME=<new>]`: Civil 3D's Superimpose Profile. A profile on
/// TO with the source profile's elevations carried square across (samples
/// every 5 m, at the source's PVIs, BVCs and EVCs, and closer where the
/// polyline would miss by over a millimetre); gaps where TO runs past the
/// source alignment or profile. It stays linked: rebuilt whenever the
/// source profile or either alignment changes. NAME defaults to
/// `<profile> (<source alignment>)`. Bare, with a project open, it opens
/// [`SuperimposeDialog`] first.
pub fn prof_superimpose(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let d = SuperimposeDialog::from_project(project::current(host)?);
            if d.aligns.len() < 2 {
                return Err(format!("Superimposing needs two alignments; the project has {}.", d.aligns.len()));
            }
            if d.profiles.is_empty() {
                return Err("The project has no profiles to superimpose (make one with RD_PROFILESURF or RD_PVI).".into());
            }
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let p = project::current(host)?;
        let (pr, src, replaced) = superimpose_profile(&p, args)?;
        let (new_name, target) = (pr.name.clone(), pr.alignment.clone());
        let a = load(host, &target)?;
        save_profile_and_refresh(host, &p, &a, &pr, "RD_PROFSUPERIMPOSE")?;
        let (first, last) = (pr.pvis[0].station, pr.pvis[pr.pvis.len() - 1].station);
        host.push_info(&format!(
            "Civil-OCS: '{new_name}' on '{target}' follows '{}' of '{}' ({} points, {} to {}{}){}.",
            src.name,
            src.alignment,
            pr.pvis.len(),
            draw::format_station(a.internal_to_station(first), 2),
            draw::format_station(a.internal_to_station(last), 2),
            match pr.gaps.len() {
                0 => String::new(),
                n => format!(", {n_gap}", n_gap = plural(n, "gap")),
            },
            if replaced { ", replacing the old one" } else { "" }
        ));
        Ok(())
    });
}

/// The typed `RD_PROFSUPERIMPOSE` line read into the superimposed profile
/// to save: (profile, its source profile, replaces an existing one). A
/// NAME in another case keeps the stored spelling.
fn superimpose_profile(p: &Project, args: &str) -> Result<(civil_engine::profile::ProfileData, civil_engine::profile::ProfileData, bool), String> {
    let (name, align, opts) = profile_opts(args, &["TO", "NAME"])?;
    let to = opt(&opts, "TO").map(str::to_owned).ok_or("Give the alignment to superimpose onto: TO=<alignment>")?;
    let src = find_profile(p, &name, align.as_deref())?;
    let target = p.alignment(&to)?.name.unwrap_or(to);
    if target.eq_ignore_ascii_case(&src.alignment) {
        return Err(format!("'{}' is already on '{target}'; superimpose it onto another alignment.", src.name));
    }
    let new_name = opt(&opts, "NAME").map(|v| v.replace('_', " ")).unwrap_or_else(|| format!("{} ({})", src.name, src.alignment));
    let new_name = p.profile_name(&target, &new_name);
    let existing = p.profiles(&target).into_iter().find(|q| q.name.eq_ignore_ascii_case(&new_name));
    if existing.as_ref().is_some_and(|e| e.superimposed_of.is_none()) {
        return Err(format!("'{target}' already has a profile '{new_name}' that isn't superimposed; pick another NAME=."));
    }
    if follows(p, &src, (&target, &new_name)) {
        return Err(format!("'{}' already follows '{new_name}' of '{target}' (directly or through other profiles); that would make a loop.", src.name));
    }
    let link = civil_engine::profile::SuperimposeLink { profile: src.name.clone(), alignment: src.alignment.clone() };
    let stub = civil_engine::profile::ProfileData { name: new_name, alignment: target, superimposed_of: Some(link), ..Default::default() };
    Ok((p.superimposed(&stub)?, src, existing.is_some()))
}

/// The bare `RD_PROFSUPERIMPOSE` dialog: a Choice of source profile
/// (labelled with its alignment), a Choice of target alignment (every
/// other one; it follows a change of profile onto the profile's own
/// alignment) and NAME, suggested as the typed default `<profile>
/// (<alignment>)` and following a change of profile until edited. OK
/// dispatches `RD_PROFSUPERIMPOSE <profile> TO=<alignment> [NAME=<new>]
/// [ALIGN=<alignment>]`, read back with the typed form's own parsing as in
/// [`CopyDialog`]; NAME is left off when it is the typed default, so a
/// default with a `_` in it still goes through. A NAME the line can't
/// spell, one used on the target by a profile that isn't superimposed (a
/// superimposed one is replaced, as typed), or a TO the line can't spell
/// reopens with a message.
struct SuperimposeDialog {
    project: Project,
    /// Every profile: (profile, alignment).
    profiles: Vec<(String, String)>,
    /// Every alignment name.
    aligns: Vec<String>,
    pick: usize,
    /// The target alignment's name (never `pick`'s own alignment).
    target: String,
    name: String,
    /// The NAME last suggested (for `pick`); see `CopyDialog::suggested`.
    suggested: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfProfileDialog::closed`).
    closed: bool,
}

impl SuperimposeDialog {
    fn from_project(project: Project) -> Self {
        let aligns: Vec<String> = project.alignments().into_iter().filter_map(|a| a.name).collect();
        let profiles: Vec<(String, String)> = aligns.iter().flat_map(|a| project.profiles(a).into_iter().map(move |f| (f.name, a.clone()))).collect();
        let mut d = Self { project, profiles, aligns, pick: 0, target: String::new(), name: String::new(), suggested: String::new(), error: None, closed: false };
        d.target = d.targets().first().cloned().unwrap_or_default();
        d.name = d.default_name();
        d.suggested = d.name.clone();
        d
    }

    /// The alignments `pick` can go onto: all but its own.
    fn targets(&self) -> Vec<String> {
        let Some((_, own)) = self.profiles.get(self.pick) else { return Vec::new() };
        self.aligns.iter().filter(|a| !a.eq_ignore_ascii_case(own)).cloned().collect()
    }

    /// The typed form's default NAME for `pick`.
    fn default_name(&self) -> String {
        self.profiles.get(self.pick).map(|(n, a)| format!("{n} ({a})")).unwrap_or_default()
    }

    /// Whether `name` is a superimposed profile of the target alignment
    /// already: Superimpose rebuilds it.
    fn rebuilds(&self, name: &str) -> bool {
        let name = name.trim();
        self.project.profiles(&self.target).iter().any(|q| q.superimposed_of.is_some() && q.name.eq_ignore_ascii_case(name))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Superimpose Profile").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not run: {e}"), align_h: None });
        }
        let labels = self.profiles.iter().map(|(n, a)| format!("{n} ({a})")).collect();
        let targets = self.targets();
        let t = targets.iter().position(|a| *a == self.target).unwrap_or(0);
        d.with_control(DialogControl::Choice { id: "profile".into(), label: "Profile to superimpose:".into(), options: labels, default_index: self.pick })
            .with_control(DialogControl::Choice { id: "target".into(), label: "Onto alignment:".into(), options: targets, default_index: t })
            .with_control(DialogControl::Text { id: "name".into(), label: "Name on that alignment:".into(), default: self.name.clone() })
            .with_control(DialogControl::InfoText {
                text: "A profile on the other alignment with this one's elevations carried square across, with gaps where the other alignment runs past this one or the profile. It stays linked: rebuilt whenever the profile or either alignment changes.".into(),
                align_h: None,
            })
            .with_control(super::dialog_rules::rebuilds_line("Superimpose", &self.name, self.rebuilds(&self.name)))
            .submit_label("Superimpose")
    }

    /// Keep the submitted values, then the line to dispatch for them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        // The target index is into the list shown, made for the old pick.
        let shown = self.targets();
        if let Some(DialogValue::Choice { index, .. }) = values.get("target") {
            if let Some(t) = shown.get(*index) {
                self.target = t.clone();
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("profile") {
            if *index < self.profiles.len() {
                self.pick = *index;
            }
        }
        match values.get("name") {
            Some(DialogValue::Text(t)) => self.name = t.trim().to_owned(),
            Some(DialogValue::Number(x)) => self.name = x.to_string(),
            _ => {}
        }
        let (src, align) = self.profiles[self.pick].clone();
        // A change of profile: the target can't be its own alignment, and
        // a NAME left at the old suggestion follows. Refill, let them check.
        let mut moved = Vec::new();
        if self.target.eq_ignore_ascii_case(&align) || !self.targets().contains(&self.target) {
            self.target = self.targets().first().cloned().unwrap_or_default();
            moved.push(format!("'Onto alignment' is now '{}' ('{src}' is on '{align}')", self.target));
        }
        let fresh = self.default_name();
        if self.name == self.suggested && fresh != self.suggested {
            self.name = fresh.clone();
            self.suggested = fresh.clone();
            moved.push(format!("the name now suggests '{fresh}'"));
        }
        if !moved.is_empty() {
            return Err(format!("{}; check it", moved.join(", ")));
        }
        let (new, target) = (self.name.clone(), self.target.clone());
        if new.is_empty() {
            return Err("Give the superimposed profile a name".into());
        }
        if new.chars().any(|c| c.is_whitespace() && c != ' ') {
            return Err(format!("Name '{new}': use plain spaces"));
        }
        // The typed default needs no NAME= (and so may hold a `_`).
        let named = new != fresh;
        if named && new.contains('_') {
            return Err(format!("Name '{new}': an underscore reads as a space here; use a space"));
        }
        if let Some(q) = self.project.profiles(&target).into_iter().find(|q| q.name.eq_ignore_ascii_case(&new)) {
            if q.superimposed_of.is_none() {
                return Err(format!("'{target}' already has a profile '{}' that isn't superimposed; pick another name", q.name));
            }
        }
        let Some(to_token) = carried_token(&target) else {
            return Err(format!("'{target}': the typed line can't carry this alignment's name (single spaces between words; no = or #); rename it first"));
        };
        let mut want: Vec<(String, String)> = vec![("TO".into(), to_token)];
        if named {
            want.push(("NAME".into(), new.replace(' ', "_")));
        }
        let opts = opts_text(&want);
        let with = format!("RD_PROFSUPERIMPOSE {src} {opts} ALIGN={}", align.replace(' ', "_"));
        let without = format!("RD_PROFSUPERIMPOSE {src} {opts}");
        // Read each line back as the typed command will.
        let reads = |line: &str| {
            let Ok((rest, a, o)) = profile_opts(line.strip_prefix("RD_PROFSUPERIMPOSE").unwrap_or_default(), &["TO", "NAME"]) else { return false };
            let (_, hex, _) = split_args(line);
            let to_ok = opt(&o, "TO").is_some_and(|t| self.project.alignment(t).is_ok_and(|d| d.name.as_deref() == Some(target.as_str())));
            let name_ok = match opt(&o, "NAME") {
                Some(v) => v.replace('_', " ") == new,
                None => !named,
            };
            hex.is_none()
                && o == want
                && to_ok
                && name_ok
                && !rest.is_empty()
                && find_profile(&self.project, &rest, a.as_deref()).is_ok_and(|f| f.name == src && f.alignment == align)
        };
        [with, without].into_iter().find(|l| reads(l)).ok_or_else(|| {
            format!("the typed line can't name '{src}' on '{align}' (it reads as another name, an option or a pick); rename it first")
        })
    }
}

impl InteractiveCommand for SuperimposeDialog {
    /// Hunt (pattern 1): the target alignments and the suggested name
    /// follow the profile chosen in the open dialog. It took an OK and a
    /// reopened dialog ("The name now suggests ...; check it") before. What
    /// the user typed is kept, as `take` keeps it.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        if let Some(set) = super::dialog_rules::rebuilds_follow(&event, "name", "Superimpose", |n| self.rebuilds(n)) {
            return super::dialog_rules::set_values(set);
        }
        if !super::dialog_rules::is_list_change(&event, &["profile", "target"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let _ = self.take(&super::dialog_rules::event_values(&event));
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_PROFSUPERIMPOSE  {e}. Fix the values:"),
            None => "RD_PROFSUPERIMPOSE  Superimpose profile:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter while the dialog is open keeps it; once answered it ends.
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

/// The line a submitted profile import dispatches: `RD_PROFIMPORT <path>
/// [ALIGN=<alignment>]`, read back with [`profile_opts`] so the dialog
/// refuses a path the typed line would read as another file (or an
/// alignment another name would read as), and reopens with the values.
fn prof_import_line(path: &str, target: Option<&str>, aligns: &[String]) -> Result<String, String> {
    let token = target
        .map(|a| carried_token(a).ok_or_else(|| format!("'{a}': the typed line can't carry this alignment's name (single spaces between words; no = or #)")))
        .transpose()?;
    let args = match &token {
        Some(t) => format!("{path} ALIGN={t}"),
        None => path.to_owned(),
    };
    let (file, align, _) = profile_opts(&args, &["NAME"]).map_err(|e| format!("The typed line can't carry this file: {e}. Choose another file."))?;
    if file != path {
        return Err(format!("The typed line can't carry the file '{path}'; choose another file."));
    }
    if let (Some(name), Some(_)) = (target, &token) {
        // The alignment the line names must be the one chosen: a name with
        // a real `_` can read as another alignment's spaced name.
        let read = align.as_deref().unwrap_or("");
        if find_named(aligns, read) != aligns.iter().position(|a| a.as_str() == name) {
            return Err(format!("The typed line would read the alignment as '{read}'; choose another."));
        }
    }
    Ok(format!("RD_PROFIMPORT {args}"))
}

/// The bare RD_PROFIMPORT dialog: the file, and (with two or more
/// alignments) which alignment, so the dispatched line needs no pick.
fn prof_import_dialog(aligns: Vec<String>) -> ImportDialog {
    let line_aligns = aligns.clone();
    ImportDialog::new("RD_PROFIMPORT", "New Profile: From File", "Station, elevation files", &["csv", "txt"])
        .line(move |path, target| prof_import_line(path, target, &line_aligns))
        .target("Alignment:", aligns)
}

/// `RD_PROFIMPORT <file> NAME=<new> [ALIGN=]`: a design profile from a
/// file of station, elevation[, curve length] rows (Civil 3D's Create
/// Profile from File). Stations are displayed stations.
pub fn prof_import(host: &mut dyn HostApi, args: &str) {
    // The ribbon entry is a dropdown item, which can't open the host's file
    // picker; bare, offer a dialog with one (see ImportDialog). With two or
    // more alignments the dialog also asks which one: a dispatched line may
    // not start the pick (its Enter would cancel it).
    if args.trim().is_empty() {
        let aligns = project::current(host).map(|p| p.alignments().into_iter().filter_map(|a| a.name).collect::<Vec<String>>()).unwrap_or_default();
        host.start_interactive(crate::commands::polished(Box::new(prof_import_dialog(aligns))));
        return;
    }
    report(host, |host| {
        let (file, align, opts) = profile_opts(args, &["NAME"])?;
        if file.is_empty() {
            return Err("RD_PROFIMPORT needs a file: run it with no arguments for the file dialog, or type RD_PROFIMPORT <file> [NAME=<new>] [ALIGN=<alignment>].".into());
        }
        // From the ribbon dropdown the dialog supplies only the file: use
        // the file's name.
        let new_name = match opt(&opts, "NAME") {
            Some(v) => v.replace('_', " "),
            None => std::path::Path::new(&file).file_stem().map(|s| s.to_string_lossy().into_owned()).ok_or("Give the profile a name: NAME=<new>")?,
        };
        let p = project::current(host)?;
        let align = match align {
            Some(a) => a,
            None => {
                let all: Vec<String> = p.alignments().into_iter().filter_map(|a| a.name).collect();
                match all.as_slice() {
                    [one] => one.clone(),
                    _ => return Err("The project has several alignments; add ALIGN=<alignment>.".into()),
                }
            }
        };
        let a = load(host, &align)?;
        let aname = a.name.clone().unwrap_or(align);
        let text = std::fs::read_to_string(&file).map_err(|e| format!("Cannot read {file}: {e}"))?;
        let rows = civil_engine::profile_edit::parse_profile_file(&text).map_err(|e| format!("{file}: {e}"))?;
        let n = rows.len();
        if let Some(r) = rows.iter().find(|r| r.elevation.abs() > MAX_ELEVATION || r.station.abs() > MAX_STATION) {
            return Err(format!("{file}: station {} elevation {} is out of range (stations to {MAX_STATION} m, elevations to {MAX_ELEVATION} m).", r.station, r.elevation));
        }
        let mut pvis = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            let mut q = civil_engine::profile::Pvi::new(a.station_to_internal(r.station), r.elevation);
            if let Some(l) = r.curve {
                if i == 0 || i + 1 == n {
                    host.push_output(&format!("  The curve length on the {} row is ignored: end PVIs have no curve.", if i == 0 { "first" } else { "last" }));
                } else {
                    q.curve = Some(civil_engine::profile::VCurve::Parabola { length: Some(l), k: None });
                }
            }
            pvis.push(q);
        }
        civil_engine::profile::Profile::build(&pvis).map_err(|e| e.message(&shown(&a)))?;
        let (t0, t1) = (a.internal_start(), a.internal_start() + a.length);
        if pvis[0].station < t0 - 1e-6 || pvis[n - 1].station > t1 + 1e-6 {
            host.push_output(&format!("  The profile runs past the ends of '{aname}'."));
        }
        let new_name = p.profile_name(&aname, &new_name);
        let replaced = p.profiles(&aname).iter().any(|q| q.name == new_name);
        let pr = civil_engine::profile::ProfileData { name: new_name.clone(), alignment: aname.clone(), desc: None, pvis, ..Default::default() };
        save_profile_and_refresh(host, &p, &a, &pr, "RD_PROFIMPORT")?;
        host.push_info(&format!("Civil-OCS: imported '{new_name}' on '{aname}' ({n} PVIs){}.", if replaced { ", replacing the old one" } else { "" }));
        Ok(())
    });
}

/// `RD_PROFLABELS [GRADES=ON|OFF] [CURVES=] [BVCEVC=] [HIGHLOW=] [DEFAULT]`:
/// the project's profile label set (Civil 3D's profile label sets), drawn
/// with every profile view. Changing it redraws all views; `*` lists it,
/// and no options opens [`LabelsDialog`].
pub fn prof_labels(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let before = p.profile_label_set();
        if args.trim().is_empty() {
            host.start_interactive(crate::commands::polished(Box::new(LabelsDialog::new(before))));
            return Ok(());
        }
        let set = label_args(args, before)?;
        let yn = |b: bool| if b { "on" } else { "off" };
        host.push_output(&format!("  Grades {}, curves {}, BVC/EVC {}, high/low points {}.", yn(set.grades), yn(set.curves), yn(set.bvc_evc), yn(set.high_low)));
        if set == before {
            return Ok(());
        }
        p.save_profile_label_set(&set)?;
        host.push_undo(&undo_cmd("RD_PROFLABELS"));
        let n = redraw_views(host, &p, None)?;
        if n > 0 {
            host.bump_geometry();
            host.set_dirty();
        }
        host.push_info(&format!("Civil-OCS: profile label set saved; {n_profile_view} redrawn.", n_profile_view = plural(n, "profile view")));
        Ok(())
    });
}

/// `RD_PROFLABELS`'s options as the typed form reads them, applied in
/// order to `set` (the saved one); `*` is skipped.
fn label_args(args: &str, mut set: crate::plabel::ProfileLabelSet) -> Result<crate::plabel::ProfileLabelSet, String> {
    for tok in args.split_whitespace().filter(|t| *t != "*") {
        if tok.eq_ignore_ascii_case("DEFAULT") {
            set = crate::plabel::ProfileLabelSet::default();
            continue;
        }
        let (k, v) = tok.split_once('=').ok_or_else(|| format!("'{tok}': write KEY=ON or OFF (GRADES, CURVES, BVCEVC, HIGHLOW), or DEFAULT"))?;
        let on = match v.to_ascii_uppercase().as_str() {
            "ON" | "YES" | "1" | "TRUE" => true,
            "OFF" | "NO" | "0" | "FALSE" => false,
            _ => return Err(format!("{tok}: use ON or OFF")),
        };
        match k.to_ascii_uppercase().as_str() {
            "GRADES" => set.grades = on,
            "CURVES" => set.curves = on,
            "BVCEVC" => set.bvc_evc = on,
            "HIGHLOW" => set.high_low = on,
            _ => return Err(format!("Unknown option '{k}' (GRADES, CURVES, BVCEVC, HIGHLOW, DEFAULT)")),
        }
    }
    Ok(set)
}

/// The bare `RD_PROFLABELS` dialog: one box per label, filled from the
/// saved set, and Restore defaults (which overrides the boxes). OK builds
/// the typed line with only what changed, reads it back through
/// [`label_args`] and dispatches it when it reads as chosen. Nothing
/// changed reopens the dialog saying so (Cancel leaves). Cancel changes
/// nothing.
struct LabelsDialog {
    /// The saved set.
    saved: crate::plabel::ProfileLabelSet,
    /// The boxes as last given.
    set: crate::plabel::ProfileLabelSet,
    restore: bool,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfProfileDialog::closed`).
    closed: bool,
}

impl LabelsDialog {
    fn new(saved: crate::plabel::ProfileLabelSet) -> Self {
        Self { saved, set: saved, restore: false, error: None, closed: false }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Profile Labels").width(420.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let check = |id: &str, label: &str, on: bool| DialogControl::Checkbox { id: id.into(), label: label.into(), default: on };
        d.with_control(DialogControl::InfoText {
            text: "The project's profile label set, drawn with every profile view. A change redraws all views.".into(),
            align_h: None,
        })
        .with_control(check("grades", "Grades", self.set.grades))
        .with_control(check("curves", "Vertical curves", self.set.curves))
        .with_control(check("bvcevc", "BVC/EVC stations and elevations", self.set.bvc_evc))
        .with_control(check("highlow", "High and low points", self.set.high_low))
        .with_control(check("restore", "Restore defaults (every label on; overrides the boxes)", self.restore))
        .submit_label("Apply")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why nothing would be applied.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let get = |id: &str, old: bool| match values.get(id) {
            Some(DialogValue::Bool(b)) => *b,
            _ => old,
        };
        self.set.grades = get("grades", self.set.grades);
        self.set.curves = get("curves", self.set.curves);
        self.set.bvc_evc = get("bvcevc", self.set.bvc_evc);
        self.set.high_low = get("highlow", self.set.high_low);
        self.restore = get("restore", self.restore);
        let want = if self.restore { crate::plabel::ProfileLabelSet::default() } else { self.set };
        if want == self.saved {
            return Err("nothing changed; change a label, or Cancel".into());
        }
        let mut line = "RD_PROFLABELS".to_owned();
        if self.restore {
            line += " DEFAULT";
        } else {
            let onoff = |b: bool| if b { "ON" } else { "OFF" };
            for (key, old, new) in [
                ("GRADES", self.saved.grades, want.grades),
                ("CURVES", self.saved.curves, want.curves),
                ("BVCEVC", self.saved.bvc_evc, want.bvc_evc),
                ("HIGHLOW", self.saved.high_low, want.high_low),
            ] {
                if old != new {
                    line += &format!(" {key}={}", onoff(new));
                }
            }
        }
        // The typed form's own reading of the line OK would dispatch.
        if label_args(line.strip_prefix("RD_PROFLABELS").unwrap(), self.saved)? != want {
            return Err(format!("the typed line '{line}' would read other values"));
        }
        Ok(line)
    }
}

impl InteractiveCommand for LabelsDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_PROFLABELS  {e}:"),
            None => "RD_PROFLABELS  Profile labels:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter while the dialog is open keeps it; once answered it ends.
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

/// `RD_PROFCHECK`'s options as the typed form reads them.
#[derive(Debug, PartialEq)]
struct CheckArgs {
    /// The profile's name as the line gives it (empty: none named).
    name: String,
    align: Option<String>,
    /// `MAXGRADE=`: `Some(None)` clears it (`-`), `None` leaves it.
    max: Option<Option<f64>>,
}

fn check_args(args: &str) -> Result<CheckArgs, String> {
    let (opts, _, name) = split_args(args);
    let (mut align, mut max) = (None, None);
    for (k, v) in &opts {
        match k.as_str() {
            "ALIGN" | "ALIGNMENT" => align = Some(v.clone()),
            "MAXGRADE" => {
                max = Some(if v == "-" { None } else { Some(v.parse::<f64>().ok().filter(|g| g.is_finite() && *g > 0.0).ok_or_else(|| format!("MAXGRADE={v}: needs a grade in % above 0, or -"))?) })
            }
            _ => return Err(format!("Unknown option '{k}' (ALIGN, MAXGRADE)")),
        }
    }
    Ok(CheckArgs { name, align, max })
}

/// `RD_PROFCHECK <profile> [ALIGN=<alignment>] [MAXGRADE=<%>|-]`: check a
/// profile against its alignment's design speeds (Civil 3D's profile
/// design criteria, AASHTO 2011 metric: crest and sag K, minimum curve
/// length, grade breaks without a curve) and the project's maximum grade.
/// `MAXGRADE` sets (or with `-` clears) that maximum for the project
/// (`criteria.json`); with MAXGRADE= and no profile it only sets it; with
/// only options and no profile, the only design profile is checked. No
/// arguments opens [`CheckDialog`]. Profile views of the alignment are
/// redrawn with their markers.
pub fn prof_check(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            host.start_interactive(crate::commands::polished(Box::new(CheckDialog::from_project(&p))));
            return Ok(());
        }
        let CheckArgs { name, align, max } = check_args(args)?;
        // A refused check leaves the setting as it was.
        let found = if name.is_empty() && max.is_some() { None } else { Some(find_profile(&p, &name, align.as_deref())?) };
        let a = found.as_ref().map(|pr| load(host, &pr.alignment)).transpose()?;
        if let Some(m) = max {
            p.save_criteria(&project::ProfileCriteria { max_grade: m, ..p.criteria() })?;
            host.push_output(&format!("  Maximum grade: {}.", m.map(|m| format!("{m}%")).unwrap_or_else(|| "not checked".into())));
        }
        // MAXGRADE= and no profile only saves the setting.
        if name.is_empty() && max.is_some() {
            host.push_undo(&undo_cmd("RD_PROFCHECK"));
            let n = redraw_views(host, &p, None)?;
            if n > 0 {
                host.bump_geometry();
                host.set_dirty();
            }
            host.push_info(&format!("Civil-OCS: profile criteria saved; {n_profile_view} redrawn.", n_profile_view = plural(n, "profile view")));
            return Ok(());
        }
        let (Some(pr), Some(a)) = (found, a) else { return Ok(()) };
        let max_grade = p.criteria().max_grade;
        let failures = civil_engine::profile_design::check_profile(&a, &pr.pvis, max_grade).map_err(|e| e.to_string())?;
        if a.design_speeds.is_empty() {
            host.push_output(&name_the_buttons(&format!("  Alignment '{}' has no design speeds (RD_ALIGNSPEED): vertical curves not checked.", pr.alignment)));
        }
        for f in &failures {
            host.push_output(&format!("  {}", crate::report::profile_check_message(f)));
        }
        host.push_undo(&undo_cmd("RD_PROFCHECK"));
        let n = redraw_views(host, &p, Some(&pr.alignment))?;
        if n > 0 {
            host.bump_geometry();
            host.set_dirty();
        }
        host.push_info(&if failures.is_empty() {
            format!("Civil-OCS: '{}': no profile design check failures.", pr.name)
        } else {
            format!("Civil-OCS: '{}': {}.", pr.name, plural(failures.len(), "profile design check failure"))
        });
        Ok(())
    });
}

/// The bare `RD_PROFCHECK` dialog: the design profile to check (or None:
/// only save the setting) and the project's MAXGRADE (blank: off), filled
/// from `criteria.json`. OK builds the typed line, with MAXGRADE= only if
/// it changed, reads it back through [`check_args`] and dispatches it when
/// it reads as chosen. Cancel changes nothing.
struct CheckDialog {
    /// Every profile as (alignment, name, design); the Choice lists the
    /// design ones, the rest only tell when ALIGN= is needed.
    profiles: Vec<(String, String, bool)>,
    /// The saved maximum grade (%).
    saved: Option<f64>,
    /// Index into the design profiles; their count is None.
    profile: usize,
    max: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfProfileDialog::closed`).
    closed: bool,
}

impl CheckDialog {
    fn new(profiles: Vec<(String, String, bool)>, saved: Option<f64>) -> Self {
        Self { profiles, saved, profile: 0, max: saved.map(|g| g.to_string()).unwrap_or_default(), error: None, closed: false }
    }

    fn from_project(p: &Project) -> Self {
        let profiles = p
            .alignments()
            .into_iter()
            .filter_map(|d| d.name)
            .flat_map(|a| p.profiles(&a).into_iter().map(move |f| (a.clone(), f.name, f.source == civil_engine::profile::Source::Layout)))
            .collect();
        Self::new(profiles, p.criteria().max_grade)
    }

    fn design(&self) -> Vec<&(String, String, bool)> {
        self.profiles.iter().filter(|f| f.2).collect()
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Design Check (Profile)").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let options = self.design().iter().map(|f| format!("{} ({})", f.1, f.0)).chain(std::iter::once("None: only save the setting".to_owned())).collect();
        // One help line, then plain labels with their units (batch 9).
        d.with_control(DialogControl::InfoText { text: "Checks a design profile against its alignment's design speeds and the project's maximum grade.".into(), align_h: None })
            .with_control(DialogControl::Choice { id: "profile".into(), label: "Profile".into(), options, default_index: self.profile })
            .with_control(DialogControl::Text { id: "maxgrade".into(), label: "Maximum grade (%, blank: not checked)".into(), default: self.max.clone() })
            .submit_label("Check")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let design: Vec<(String, String, bool)> = self.design().into_iter().cloned().collect();
        if let Some(DialogValue::Choice { index, .. }) = values.get("profile") {
            if *index <= design.len() {
                self.profile = *index;
            }
        }
        if let Some(DialogValue::Text(t)) = values.get("maxgrade") {
            self.max = t.trim().to_owned();
        }
        let want = if self.max.is_empty() {
            None
        } else {
            match self.max.parse::<f64>() {
                Ok(g) if g.is_finite() && g > 0.0 && !self.max.contains(char::is_whitespace) => Some(g),
                _ => return Err(format!("Maximum grade {}: a grade in % above 0, or blank for not checked", self.max)),
            }
        };
        let changed = want != self.saved;
        let chosen = design.get(self.profile);
        if chosen.is_none() && !changed {
            return Err("nothing to do: choose a profile, or change the maximum grade".into());
        }
        let mut line = "RD_PROFCHECK".to_owned();
        if let Some((align, name, _)) = chosen {
            // The line reads the profile's name as words; = and # read as options and handles.
            let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
            if words != *name || name.contains(['=', '#']) {
                return Err(format!("'{name}': the typed line can't carry this profile's name (spaces between words, no = or #)"));
            }
            line += &format!(" {name}");
            // ALIGN= only when another alignment has a profile of that name.
            if self.profiles.iter().filter(|q| q.1.eq_ignore_ascii_case(name)).count() > 1 {
                let Some(token) = carried_token(align) else {
                    return Err(format!("'{align}': the typed line can't carry this alignment's name in ALIGN= (single spaces between words; no = or #)"));
                };
                line += &format!(" ALIGN={token}");
            }
        }
        if changed {
            line += &format!(" MAXGRADE={}", if want.is_some() { self.max.as_str() } else { "-" });
        }
        // The typed form's own reading of the line OK would dispatch.
        let read = check_args(line.strip_prefix("RD_PROFCHECK").unwrap())?;
        let name_ok = match chosen {
            Some((align, name, _)) => {
                // ALIGN= is a typed name: find_named reads it among the
                // project's alignments, and it must read the chosen one.
                let mut aligns: Vec<&str> = self.profiles.iter().map(|q| q.0.as_str()).collect();
                aligns.sort_unstable();
                aligns.dedup();
                let read_align = read.align.as_deref().and_then(|t| find_named(&aligns, t).map(|i| aligns[i]));
                read.name == *name && (read.align.is_none() || read_align == Some(align.as_str()))
            }
            None => read.name.is_empty(),
        };
        if !name_ok || read.max != changed.then_some(want) {
            return Err(format!("the typed line '{line}' would read other values"));
        }
        Ok(line)
    }
}

impl InteractiveCommand for CheckDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_PROFCHECK  {e}. Fix the values:"),
            None => "RD_PROFCHECK  Profile check:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter while the dialog is open keeps it; once answered it ends.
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

/// Profile Designer marks the profiles it makes with this description, so
/// a rerun may replace them but never a hand-made profile of the same name.
const DESIGNER_DESC: &str = "Profile Designer";

/// Back-of-walk check input of `RD_PROFILEDESIGN`.
pub(super) struct BowSpec<'a> {
    pub profile: &'a civil_engine::profile::ProfileData,
    /// Curb rise (m): 0.16 standard curb and gutter, 0.075 rolled.
    pub curb_rise: f64,
    pub walk_width: f64,
}

/// What `RD_PROFILEDESIGN` makes: the profile to save, the report and
/// the notes to print first.
#[derive(Debug)]
pub(super) struct DesignOutcome {
    pub profile: civil_engine::profile::ProfileData,
    /// Catch basin list, then `review_text`.
    pub review: String,
    /// The report file: `review`, a blank line, then `design_txt`.
    pub file: String,
    pub notes: Vec<String>,
}

/// A profile as designer ground: its PVIs (or samples) at displayed
/// stations, which the designer's review prints.
pub(super) fn designer_ground(a: &Alignment, pr: &civil_engine::profile::ProfileData, notes: &mut Vec<String>) -> Result<Vec<civil_engine::profile_designer::GroundPoint>, String> {
    let pts: Vec<_> = pr.pvis.iter().map(|q| civil_engine::profile_designer::GroundPoint { station: a.internal_to_station(q.station), elevation: q.elevation }).collect();
    if pts.windows(2).any(|w| w[1].station <= w[0].station) {
        return Err(format!("'{}': its displayed stations don't increase (a station equation?); the designer needs them to.", pr.name));
    }
    if pts.len() < 2 {
        return Err(format!("'{}' has fewer than 2 points.", pr.name));
    }
    if pr.pvis.iter().any(|q| q.curve.is_some()) {
        notes.push(format!("'{}' has vertical curves; the designer uses only its PVIs.", pr.name));
    }
    if !pr.gaps.is_empty() {
        notes.push(format!("'{}' has {} off its surface; the designer joins across them.", pr.name, plural(pr.gaps.len(), "gap")));
    }
    Ok(pts)
}

/// The design of `RD_PROFILEDESIGN`, from the project but without the
/// host: ground from `eg`, catch basins from COGO points stationed on `a`
/// (points off the alignment are skipped with a note; a point's elevation
/// is its rim), the optional back-of-walk check, and the project's
/// maximum grade.
pub(super) fn profile_design_run(
    p: &Project,
    a: &Alignment,
    eg: &civil_engine::profile::ProfileData,
    cbs: Option<&[&civil_engine::points::CogoPoint]>,
    bow: Option<BowSpec>,
    name: &str,
) -> Result<DesignOutcome, String> {
    profile_design_run_spaced(p, a, eg, cbs, bow, name, None)
}

/// [`profile_design_run`] with `SPACING=`: the minimum PVI spacing in m
/// (`None`: the designer's 5 m; 0 turns the spacing check off).
pub(super) fn profile_design_run_spaced(
    p: &Project,
    a: &Alignment,
    eg: &civil_engine::profile::ProfileData,
    cbs: Option<&[&civil_engine::points::CogoPoint]>,
    bow: Option<BowSpec>,
    name: &str,
    spacing: Option<f64>,
) -> Result<DesignOutcome, String> {
    use civil_engine::profile_designer as pd;
    let aname = a.name.clone().unwrap_or_default();
    if name.eq_ignore_ascii_case(&eg.name) || bow.as_ref().is_some_and(|b| name.eq_ignore_ascii_case(&b.profile.name)) {
        return Err("The designed profile needs a name of its own.".into());
    }
    if let Some(old) = p.profiles(&aname).into_iter().find(|q| q.name.eq_ignore_ascii_case(name)) {
        if old.desc.as_deref().is_none_or(|d| !d.starts_with(DESIGNER_DESC)) {
            return Err(format!("'{aname}' already has a profile '{}' the designer didn't make; pick another name.", old.name));
        }
    }
    let mut notes = Vec::new();
    let ground = designer_ground(a, eg, &mut notes)?;
    let mut header = String::new();
    let cb_list: Option<Vec<pd::CatchBasin>> = match cbs {
        None => None,
        Some(pts) => {
            let mut list = Vec::new();
            for k in crate::report::stakes(a, pts.iter().copied()) {
                match k.at {
                    Some((sta, off)) => {
                        header += &format!(
                            "Catch basin: point {} at sta {} offset {off:.3}, rim {}\n",
                            k.point.number,
                            draw::format_station(sta, 2),
                            k.point.elevation.map_or("set by the design".to_string(), |z| format!("{z:.4}"))
                        );
                        list.push(pd::CatchBasin { station: sta, elevation: k.point.elevation });
                    }
                    None => notes.push(format!("Point {} is not beside '{aname}': skipped.", k.point.number)),
                }
            }
            if list.is_empty() {
                return Err(format!("None of the catch basin points is beside '{aname}'."));
            }
            list.sort_by(|x, y| x.station.total_cmp(&y.station));
            Some(list)
        }
    };
    if !header.is_empty() {
        header.push('\n');
    }
    let bow_pts = match &bow {
        Some(b) => Some(designer_ground(a, b.profile, &mut notes)?),
        None => None,
    };
    let bow_in = bow.as_ref().zip(bow_pts.as_deref()).map(|(b, pts)| pd::BowInput { pts, curb_rise: b.curb_rise, walk_width: b.walk_width });
    let mut params = pd::DesignParams::default();
    if let Some(g) = p.criteria().max_grade {
        params.max_grade = g / 100.0;
    }
    if let Some(s) = spacing {
        params.min_pvi_spacing = s;
    }
    let run = pd::run_design(&ground, cb_list.as_deref(), bow_in, &params).map_err(|e| e.to_string())?;
    let review = header + &pd::review_text(&run, &params);
    let file = format!("{review}\n{}", pd::design_txt(&run.pvis));
    let profile = civil_engine::profile::ProfileData {
        name: name.to_owned(),
        alignment: aname,
        desc: Some(format!("{DESIGNER_DESC} from {}", eg.name)),
        pvis: run.pvis.iter().map(|q| civil_engine::profile::Pvi::new(a.station_to_internal(q.station), q.elevation)).collect(),
        ..Default::default()
    };
    civil_engine::profile::Profile::build(&profile.pvis).map_err(|e| e.message(&shown(a)))?;
    Ok(DesignOutcome { profile, review, file, notes })
}

/// `RD_PROFILEDESIGN [alignment] [EG=<profile>] [NAME=<new>] [CB=<point
/// numbers> | CBGROUP=<group>] [BOW=<profile> [CURB=STANDARD|ROLLED]
/// [WALK=<m>]]`: the Profile Designer. Designs a finished-grade profile of
/// tangents from the EG profile (by default the alignment's only or first
/// surface profile), draining to the catch basins (COGO points stationed
/// on the alignment), optionally kept at or below the existing back of
/// walk. Prints the review and writes it with the PVI list to
/// `reports/<alignment>_<name>_design.txt`. Bare, with a project that has
/// alignments, it opens [`DesignDialog`]; with none it says so.
pub fn profile_design(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            let d = DesignDialog::from_project(&p)?;
            if d.aligns.is_empty() {
                return Err(format!("Project '{}' has no alignments. Make one with RD_ALIGNLAYOUT or RD_ALIGNDEFINE.", p.name));
            }
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let DesignArgs { opts, hex, alignment, eg, name: new_name, cb, group, bow, curb, walk, spacing } = design_args(args)?;
        let alignment = match (hex, alignment.is_empty()) {
            (Some(h), _) => picked_alignment(host, &h)?,
            (None, false) => alignment,
            (None, true) => {
                PickAlignment { command: "RD_PROFILEDESIGN", args: opts_text(&opts) }.start(host);
                return Ok(());
            }
        };
        let a = load(host, &alignment)?;
        let aname = a.name.clone().unwrap_or(alignment);
        let eg = match eg {
            Some(n) => find_profile(&p, &n, Some(&aname))?,
            None => p
                .profiles(&aname)
                .into_iter()
                .find(|q| matches!(q.source, civil_engine::profile::Source::Surface { .. }))
                .ok_or_else(|| format!("'{aname}' has no surface profile; name the ground profile: EG=<profile>."))?,
        };
        let new_name = p.profile_name(&aname, &new_name.unwrap_or_else(|| default_design_name(&p, &aname)));
        let bow_pr = bow.map(|n| find_profile(&p, &n, Some(&aname))).transpose()?;
        let store;
        let cbs: Option<Vec<&civil_engine::points::CogoPoint>> = if cb.is_some() || group.is_some() {
            store = p.points()?;
            let pts: Vec<_> = match (&group, &cb) {
                (Some(g), _) => store.select(Some(g)).map_err(|e| e.to_string())?,
                (_, Some(r)) => store.points.iter().filter(|q| r.binary_search(&q.number).is_ok()).collect(),
                _ => unreachable!(),
            };
            if pts.is_empty() {
                return Err("No catch basin points found.".into());
            }
            Some(pts)
        } else {
            None
        };
        let bow_spec = bow_pr.as_ref().map(|pr| BowSpec { profile: pr, curb_rise: curb.unwrap_or(0.16), walk_width: walk.unwrap_or(1.5) });
        let out = profile_design_run_spaced(&p, &a, &eg, cbs.as_deref(), bow_spec, &new_name, spacing)?;
        for n in &out.notes {
            host.push_output(&format!("  {n}"));
        }
        for line in out.review.lines() {
            host.push_output(line);
        }
        let path = p.dir.join("reports").join(format!("{}_{}_design.txt", project::file_stem(&aname), project::file_stem(&new_name)));
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| format!("Cannot create {}: {e}", path.parent().unwrap().display()))?;
        civil_engine::history::write(&path, &out.file).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
        let replaced = p.profiles(&aname).iter().any(|q| q.name.eq_ignore_ascii_case(&new_name));
        save_profile_and_refresh(host, &p, &a, &out.profile, "RD_PROFILEDESIGN")?;
        host.push_info(&format!(
            "Civil-OCS: designed '{new_name}' on '{aname}' from '{}' ({} PVIs){}; review in {}.",
            eg.name,
            out.profile.pvis.len(),
            if replaced { ", replacing the old one" } else { "" },
            path.display()
        ));
        Ok(())
    });
}

/// `RD_PROFILEDESIGN`'s arguments as the typed form reads them.
#[derive(Debug, Default, PartialEq)]
struct DesignArgs {
    /// The options as given (an alignment pick re-runs the command with them).
    opts: Vec<(String, String)>,
    hex: Option<String>,
    /// The alignment's name: the words, `_` read as a space.
    alignment: String,
    /// EG=, as given ([`find_profile`] tries it as is, then `_` as a space).
    eg: Option<String>,
    /// NAME=, `_` read as a space.
    name: Option<String>,
    /// CB=, as point numbers.
    cb: Option<Vec<u32>>,
    /// CBGROUP=, `_` read as a space.
    group: Option<String>,
    /// BOW=, as given (read as EG= is).
    bow: Option<String>,
    /// CURB=, as the curb rise in m.
    curb: Option<f64>,
    /// WALK=, in m.
    walk: Option<f64>,
    /// SPACING=, the minimum PVI spacing in m (0: no spacing check).
    spacing: Option<f64>,
}

/// `args` as `RD_PROFILEDESIGN` reads them. Shared with [`DesignDialog`],
/// so its line reads as the typed form does.
fn design_args(args: &str) -> Result<DesignArgs, String> {
    let (opts, hex, rest) = split_args(args);
    let mut out = DesignArgs { hex, alignment: rest, ..Default::default() };
    for (k, v) in &opts {
        match k.as_str() {
            "EG" => out.eg = Some(v.clone()),
            "NAME" => out.name = Some(v.replace('_', " ")),
            "CB" => out.cb = Some(civil_engine::points::parse_range(v).map_err(|e| e.to_string())?),
            "CBGROUP" => out.group = Some(v.clone()),
            "BOW" => out.bow = Some(v.clone()),
            "CURB" => {
                out.curb = Some(match v.to_ascii_uppercase().as_str() {
                    "STANDARD" => 0.16,
                    "ROLLED" => 0.075,
                    _ => return Err(format!("CURB={v}: STANDARD or ROLLED")),
                })
            }
            "WALK" => out.walk = Some(v.parse::<f64>().ok().filter(|w| w.is_finite() && *w >= 0.0).ok_or_else(|| format!("WALK={v}: needs a width in m"))?),
            "SPACING" => out.spacing = Some(v.parse::<f64>().ok().filter(|w| w.is_finite() && *w >= 0.0).ok_or_else(|| format!("SPACING={v}: needs a distance in m (0 for no minimum)"))?),
            _ => return Err(format!("Unknown option '{k}' (EG, NAME, CB, CBGROUP, BOW, CURB, WALK, SPACING)")),
        }
    }
    if out.cb.is_some() && out.group.is_some() {
        return Err("Give CB= or CBGROUP=, not both.".into());
    }
    if out.bow.is_none() && (out.curb.is_some() || out.walk.is_some()) {
        return Err("CURB= and WALK= go with BOW=<profile>.".into());
    }
    out.opts = opts;
    Ok(out)
}

/// How the [`DesignDialog`] gives the catch basins.
#[derive(Debug, Clone, Copy, PartialEq)]
enum CbMode {
    None,
    Numbers,
    Group,
}

impl CbMode {
    const ALL: [Self; 3] = [Self::None, Self::Numbers, Self::Group];
    fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Numbers => "Point numbers (typed below)",
            Self::Group => "A point group (chosen below)",
        }
    }
}

/// One profile as the [`DesignDialog`] checks it.
#[derive(Debug, Clone, PartialEq)]
struct DesignProfile {
    alignment: String,
    name: String,
    /// Sampled from a surface (offered for EG).
    surface: bool,
    /// Made by the Profile Designer (one it may replace).
    designer: bool,
}

/// The walk width the typed form takes when WALK= is not given.
const DESIGN_WALK: f64 = 1.5;

/// The minimum PVI spacing the designer keeps when SPACING= is not given
/// (`DesignParams::min_pvi_spacing`).
const DESIGN_SPACING: f64 = 5.0;

/// The typed line's token for a stored profile name that EG= or BOW=
/// resolves as [`find_profile`] does: single spaces as `_`, a real `_` kept
/// (`find_named` reads it back); `None` when the line can't carry it.
fn profile_token(name: &str) -> Option<String> {
    carried_token(name)
}

/// The bare `RD_PROFILEDESIGN` dialog: the alignment, the ground profile
/// (EG, default the alignment's first surface profile), the new profile's
/// name, the catch basins (none, point numbers or a point group, with one
/// value), the back-of-walk profile (BOW) with its curb and walk width.
/// OK builds the typed line, reads it back through [`design_args`] and
/// dispatches it when it reads as chosen; a refusal reopens the dialog
/// with the message and the values as given. Cancel changes nothing.
struct DesignDialog {
    /// The project's named alignments.
    aligns: Vec<String>,
    /// Every profile of those alignments.
    profiles: Vec<DesignProfile>,
    /// The chosen alignment's surface profiles, offered for EG after
    /// Default (hunt 4: every alignment's were listed, and refused).
    egs: Vec<String>,
    /// The chosen alignment's profiles, offered for BOW after None.
    bows: Vec<String>,
    /// The project's points, to check groups and ranges.
    store: civil_engine::points::PointStore,
    /// `aligns[align]`.
    align: usize,
    /// 0 is Default, then `egs[eg - 1]`.
    eg: usize,
    name: String,
    /// The NAME last suggested (the alignment's next `<alignment> - FG n`):
    /// a NAME left at it follows a change of alignment, an edited one stays.
    suggested: String,
    cbs: CbMode,
    /// The catch basins' numbers or group.
    value: String,
    /// 0 is none, then `bows[bow - 1]`.
    bow: usize,
    rolled: bool,
    walk: String,
    /// Minimum PVI spacing in m, as typed.
    spacing: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfProfileDialog::closed`).
    closed: bool,
}

impl DesignDialog {
    fn from_project(p: &Project) -> Result<Self, String> {
        let aligns: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
        let profiles = aligns
            .iter()
            .flat_map(|a| {
                p.profiles(a).into_iter().map(move |f| DesignProfile {
                    alignment: a.clone(),
                    surface: matches!(f.source, civil_engine::profile::Source::Surface { .. }),
                    designer: f.desc.as_deref().is_some_and(|d| d.starts_with(DESIGNER_DESC)),
                    name: f.name,
                })
            })
            .collect();
        Ok(Self::new(aligns, profiles, p.points()?))
    }

    /// The profiles of `aligns[align]` the EG list (`surface_only`) or the
    /// BOW list offers.
    fn listed(aligns: &[String], profiles: &[DesignProfile], align: usize, surface_only: bool) -> Vec<String> {
        let Some(a) = aligns.get(align) else { return Vec::new() };
        profiles.iter().filter(|f| f.alignment == *a && (f.surface || !surface_only)).map(|f| f.name.clone()).collect()
    }

    /// Go to alignment `align`: its profiles fill the two lists, and a
    /// chosen EG or BOW stays when the new alignment has one of that name
    /// (else Default, None).
    fn go_to(&mut self, align: usize, eg: usize, bow: usize) {
        let kept = |list: &[String], i: usize| i.checked_sub(1).and_then(|i| list.get(i)).cloned();
        let (eg_name, bow_name) = (kept(&self.egs, eg), kept(&self.bows, bow));
        self.align = align;
        self.egs = Self::listed(&self.aligns, &self.profiles, align, true);
        self.bows = Self::listed(&self.aligns, &self.profiles, align, false);
        let at = |list: &[String], name: Option<String>| name.and_then(|n| list.iter().position(|x| x.eq_ignore_ascii_case(&n))).map_or(0, |i| i + 1);
        self.eg = at(&self.egs, eg_name);
        self.bow = at(&self.bows, bow_name);
    }

    fn new(aligns: Vec<String>, profiles: Vec<DesignProfile>, store: civil_engine::points::PointStore) -> Self {
        let (egs, bows) = (Self::listed(&aligns, &profiles, 0, true), Self::listed(&aligns, &profiles, 0, false));
        let name = Self::suggest(&aligns, &profiles, 0);
        Self {
            aligns,
            profiles,
            egs,
            bows,
            store,
            align: 0,
            eg: 0,
            name: name.clone(),
            suggested: name,
            cbs: CbMode::None,
            value: String::new(),
            bow: 0,
            rolled: false,
            walk: DESIGN_WALK.to_string(),
            spacing: DESIGN_SPACING.to_string(),
            error: None,
            closed: false,
        }
    }

    /// The default NAME for `aligns[i]`: its next free `<alignment> - FG n`
    /// (blank with no alignments).
    fn suggest(aligns: &[String], profiles: &[DesignProfile], i: usize) -> String {
        let Some(a) = aligns.get(i) else { return String::new() };
        let used: Vec<&str> = profiles.iter().filter(|f| f.alignment == *a).map(|f| f.name.as_str()).collect();
        civil_engine::names::default_name(a, civil_engine::names::DESIGN_PROFILE, &used)
    }

    /// The stored name of the profile on `align` that `token` names, as
    /// [`find_named`] resolves it: exact first, then `_` as a space, then
    /// ignoring case.
    fn resolve(&self, align: &str, token: &str) -> Option<&str> {
        let on: Vec<&DesignProfile> = self.profiles.iter().filter(|f| f.alignment == align).collect();
        let names: Vec<&str> = on.iter().map(|f| f.name.as_str()).collect();
        find_named(&names, token).map(|i| on[i].name.as_str())
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Design Profile").width(500.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let groups = if self.store.groups.is_empty() {
            "none".to_owned()
        } else {
            self.store.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(", ")
        };
        let number = |id: &str, label: &str, v: &str| DialogControl::Number { id: id.into(), label: label.into(), default: v.trim().parse().unwrap_or(f64::NAN), min: Some(0.0), max: None, step: Some(0.5) };
        let changed = self.bow != 0 || self.rolled || self.walk.trim().parse::<f64>().ok() != Some(DESIGN_WALK) || self.spacing.trim().parse::<f64>().ok() != Some(DESIGN_SPACING);
        // What it acts on, its name, the catch basins, then the back-of-walk
        // check and the spacing under Options (AGREED section 7).
        d.with_control(DialogControl::InfoText {
            text: format!("Tangents from the ground profile, draining to the catch basins (COGO points beside the alignment). The project has {}; groups: {groups}.", plural(self.store.points.len(), "point")),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "align".into(), label: "Alignment".into(), options: self.aligns.clone(), default_index: self.align })
        .with_control(DialogControl::Choice {
            id: "eg".into(),
            label: "Ground profile (EG)".into(),
            options: std::iter::once("Default (the alignment's first surface profile)".to_owned()).chain(self.egs.iter().cloned()).collect(),
            default_index: self.eg,
        })
        .with_control(DialogControl::Text { id: "name".into(), label: "Name".into(), default: self.name.clone() })
        .with_control(DialogControl::Choice {
            id: "cb".into(),
            label: "Catch basins".into(),
            options: CbMode::ALL.iter().map(|m| m.label().to_owned()).collect(),
            default_index: CbMode::ALL.iter().position(|m| *m == self.cbs).unwrap_or(0),
        })
        .with_control(DialogControl::Text { id: "value".into(), label: "Catch basin numbers (10-20,25)".into(), default: if self.cbs == CbMode::Group { String::new() } else { self.value.clone() } })
        .with_control(super::group_pick::one_control("Catch basins' point group", &super::group_pick::names(&self.store), if self.cbs == CbMode::Group { &self.value } else { "" }))
        .with_control(super::dialog_rules::options_group_shown(
            vec![
                DialogControl::Choice {
                    id: "bow".into(),
                    label: "Back of walk (BOW)".into(),
                    options: std::iter::once("None".to_owned()).chain(self.bows.iter().cloned()).collect(),
                    default_index: self.bow,
                },
                DialogControl::Choice { id: "curb".into(), label: "Curb (with BOW)".into(), options: vec!["Standard (160 mm rise)".into(), "Rolled (75 mm rise)".into()], default_index: usize::from(self.rolled) },
                number("walk", "Walk width (m)", &self.walk),
                number("spacing", "PVI spacing (m)", &self.spacing),
                DialogControl::InfoText { text: "Curb and walk width go with a back-of-walk profile; PVI spacing is the least between PVIs (0: none).".into(), align_h: None },
            ],
            self.error.is_some() || changed,
        ))
        .submit_label("Design")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let choice = |id: &str, n: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => Some(*index),
            _ => None,
        };
        let text = |id: &str| match values.get(id) {
            Some(DialogValue::Text(t)) => Some(t.trim().to_owned()),
            _ => None,
        };
        // The two profile lists are the chosen alignment's: read as shown
        // (for the alignment before this answer), then follow a change.
        let (eg, bow) = (choice("eg", self.egs.len() + 1).unwrap_or(self.eg), choice("bow", self.bows.len() + 1).unwrap_or(self.bow));
        let align = choice("align", self.aligns.len()).unwrap_or(self.align);
        if align != self.align {
            self.go_to(align, eg, bow);
        } else {
            (self.eg, self.bow) = (eg, bow);
        }
        self.name = text("name").unwrap_or_else(|| self.name.clone());
        self.cbs = choice("cb", CbMode::ALL.len()).map_or(self.cbs, |i| CbMode::ALL[i]);
        self.value = text("value").unwrap_or_else(|| self.value.clone());
        // The group comes from its list (U5); a dialog answered without
        // the list gives it in the value, as before.
        if self.cbs == CbMode::Group {
            if let Some(g) = super::group_pick::one_read(&super::group_pick::names(&self.store), values) {
                self.value = g;
            }
        }
        self.rolled = choice("curb", 2).map_or(self.rolled, |i| i == 1);
        self.walk = text("walk").unwrap_or_else(|| self.walk.clone());
        self.spacing = text("spacing").unwrap_or_else(|| self.spacing.clone());

        let a = self.aligns[self.align].clone();
        let a = a.as_str();
        // A NAME left at the suggestion made for another alignment follows
        // the change: refill it and let the user check it.
        let fresh = Self::suggest(&self.aligns, &self.profiles, self.align);
        if self.name == self.suggested && fresh != self.suggested {
            self.name = fresh.clone();
            self.suggested = fresh;
            return Err(format!("The name now suggests '{}' for '{a}'; check it", self.name));
        }
        let Some(align_token) = carried_token(a) else {
            return Err(format!("'{a}': the typed line can't carry this alignment's name (single spaces between words; no = or #)"));
        };
        let mut line = format!("RD_PROFILEDESIGN {align_token}");
        let on = |n: &str| self.profiles.iter().find(|f| f.alignment == a && f.name.eq_ignore_ascii_case(n)).map(|f| f.name.clone());
        let eg = match self.eg {
            0 => match self.profiles.iter().find(|f| f.alignment == a && f.surface) {
                Some(f) => (f.name.clone(), None),
                None => return Err(format!("'{a}' has no surface profile to design from; make one with RD_PROFILESURF, or choose the ground profile")),
            },
            i => {
                let n = &self.egs[i - 1];
                let stored = on(n).ok_or_else(|| format!("'{a}' has no profile '{n}' (EG is on another alignment)"))?;
                let token = profile_token(&stored).ok_or_else(|| format!("'{stored}': the typed line can't carry this profile's name (single spaces only)"))?;
                line += &format!(" EG={token}");
                (stored.clone(), Some(stored))
            }
        };
        let bow = match self.bow {
            0 => None,
            i => {
                let n = &self.bows[i - 1];
                Some(on(n).ok_or_else(|| format!("'{a}' has no profile '{n}' (BOW is on another alignment)"))?)
            }
        };
        let name = self.name.clone();
        if name.is_empty() {
            return Err("Give the new profile's name.".into());
        }
        if !carries(&name) {
            return Err(format!("'{name}': the typed line can't carry this name (NAME= reads _ as a space; single spaces only)"));
        }
        if name.eq_ignore_ascii_case(&eg.0) || bow.as_ref().is_some_and(|b| name.eq_ignore_ascii_case(b)) {
            return Err(format!("'{name}' is the ground or back-of-walk profile; the designed profile needs a name of its own"));
        }
        if let Some(old) = self.profiles.iter().find(|f| f.alignment == a && f.name.eq_ignore_ascii_case(&name) && !f.designer) {
            return Err(format!("'{a}' already has a profile '{}' the designer didn't make; give another name", old.name));
        }
        line += &format!(" NAME={}", name.replace(' ', "_"));
        let (mut cb, mut group) = (None, None);
        match self.cbs {
            CbMode::None if !self.value.is_empty() => {
                return Err(format!("'{}' is not used with no catch basins; clear the box, or choose point numbers or a point group", self.value));
            }
            CbMode::None => {}
            CbMode::Numbers => {
                // Spaces beside , and - are dropped; any others split the token.
                let r = self.value.split(',').map(|part| part.split('-').map(str::trim).collect::<Vec<_>>().join("-")).collect::<Vec<_>>().join(",");
                if r.is_empty() {
                    return Err("Give the catch basins' point numbers, such as 10-20,25.".into());
                }
                if r.contains(char::is_whitespace) {
                    return Err(format!("CB={}: numbers need a comma or - between them", self.value));
                }
                let nums = civil_engine::points::parse_range(&r).map_err(|e| format!("CB={r}: {e}"))?;
                if !nums.iter().any(|n| self.store.get(*n).is_some()) {
                    return Err(format!("CB={r}: no such points in the project"));
                }
                line += &format!(" CB={r}");
                cb = Some(nums);
            }
            CbMode::Group => {
                let g = self.value.as_str();
                if g.is_empty() {
                    return Err("Give the catch basins' point group (* for every point).".into());
                }
                if g == "*" {
                    // As typed: CBGROUP=* takes every point.
                    line += " CBGROUP=*";
                    group = Some("*".to_owned());
                } else {
                    let Some(stored) = self.store.group(g) else {
                        return Err(format!("No point group named '{g}' (groups: {})", self.store.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(", ")));
                    };
                    let Some(group_token) = carried_token(&stored.name) else {
                        return Err(format!("'{}': the typed line can't carry this group's name in CBGROUP= (single spaces between words; no = or #)", stored.name));
                    };
                    line += &format!(" CBGROUP={group_token}");
                    group = Some(stored.name.clone());
                }
            }
        }
        if let Some(b) = &bow {
            let token = profile_token(b).ok_or_else(|| format!("'{b}': the typed line can't carry this profile's name (single spaces only)"))?;
            line += &format!(" BOW={token}");
        }
        let walk = match self.walk.as_str() {
            "" => None,
            w => Some(w.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0 && !w.contains(char::is_whitespace)).ok_or_else(|| format!("WALK={w}: needs a width in m"))?),
        };
        let walk = walk.filter(|w| *w != DESIGN_WALK);
        if bow.is_none() && (self.rolled || walk.is_some()) {
            return Err("a rolled curb or a walk width other than 1.5 goes with a back-of-walk profile; choose BOW, or set the curb to Standard and the walk to 1.5".into());
        }
        if self.rolled {
            line += " CURB=ROLLED";
        }
        if walk.is_some() {
            line += &format!(" WALK={}", self.walk);
        }
        let spacing = match self.spacing.as_str() {
            "" => None,
            w => Some(w.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0 && !w.contains(char::is_whitespace)).ok_or_else(|| format!("SPACING={w}: needs a distance in m (0 for no minimum)"))?),
        };
        let spacing = spacing.filter(|w| *w != DESIGN_SPACING);
        if spacing.is_some() {
            line += &format!(" SPACING={}", self.spacing);
        }
        // The typed form's own reading of the line OK would dispatch.
        let read = design_args(line.strip_prefix("RD_PROFILEDESIGN ").unwrap())?;
        let read_align = find_named(&self.aligns, &read.alignment).map(|i| self.aligns[i].as_str());
        let ok = read_align == Some(a)
            && read.hex.is_none()
            && read.eg.as_deref().map(|t| self.resolve(a, t)) == eg.1.as_deref().map(Some)
            && read.name.as_deref() == Some(name.as_str())
            && read.cb == cb
            && read.group.as_deref().and_then(|g| if g == "*" { Some(g) } else { self.store.group(g).map(|g| g.name.as_str()) }) == group.as_deref()
            && read.bow.as_deref().map(|t| self.resolve(a, t)) == bow.as_deref().map(Some)
            && read.curb == self.rolled.then_some(0.075)
            && read.walk == walk
            && read.spacing == spacing;
        if !ok {
            return Err(format!("the typed line '{line}' would read other values"));
        }
        Ok(line)
    }
}

impl InteractiveCommand for DesignDialog {
    /// Hunt (pattern 1): the suggested name and the profile lists follow the alignment, in the open dialog. It took an
    /// OK and a reopened dialog ("the fields now show ...") before. What
    /// the user typed is kept, as `take` keeps it.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || !super::dialog_rules::is_list_change(&event, &["align"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let _ = self.take(&super::dialog_rules::event_values(&event));
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_PROFILEDESIGN  {e}. Fix the values:"),
            None => "RD_PROFILEDESIGN  Design Profile:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter while the dialog is open keeps it; once answered it ends.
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

/// `RD_PROFILEDELETE <profile> [ALIGN=<alignment>]`: remove a profile from
/// the project through its version history. Its file moves to
/// `profile/<alignment>/deleted/`, offset profiles that followed it keep
/// their elevations and stop following, and a version-history watcher
/// redraws the profile views that showed it (and the ones that marked it
/// where they cross), with no command. Refused while a corridor uses it.
///
/// `NAMES=align/prof,…` (or `ALIGN=x NAMES=prof,…`) and `ALIGN=x MATCH=FG*`
/// delete several in one history save (a name's spaces are written `_`, a
/// comma `%2C`, a `/` `%2F`); an unknown name, or a corridor using any of
/// them, refuses them all. Bare, a tick list of "alignment / profile" rows
/// across every alignment (see [`super::batch_delete::BatchDeleteDialog`])
/// asks once more and dispatches the `NAMES=` form. With no profiles it
/// says so.
pub fn prof_delete(host: &mut dyn HostApi, args: &str) {
    use super::batch_delete::{self, Kind};
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return batch_delete::open_dialog(host, Kind::Profile, &p);
        }
        if args.split_whitespace().any(|w| ["NAMES=", "MATCH="].iter().any(|k| w.get(..k.len()).is_some_and(|h| h.eq_ignore_ascii_case(k)))) {
            let p = project::current(host)?;
            batch_delete::run_typed(host, Kind::Profile, &p, args)?;
            return Ok(());
        }
        let (name, align) = profile_args(args)?;
        let p = project::current(host)?;
        if name.trim().is_empty() {
            return Err("Name the profile (RD_PROFILELIST lists them).".into());
        }
        let pr = find_profile(&p, &name, align.as_deref())?;
        let deps = p.core().profile_dependents(&pr.alignment, &pr.name);
        let recorded = civil_engine::history::apply_profile_delete(&p.core(), &pr.alignment, &pr.name, "RD_PROFILEDELETE")?;
        let applied = &recorded.applied;
        host.push_info(&format!(
            "Civil-OCS: deleted profile '{}' from '{}' (kept in {}).",
            applied.name,
            applied.alignment,
            applied.bin.display()
        ));
        for child in &applied.unlinked {
            host.push_output(&format!("  Offset profile '{child}' keeps its shape and stops following it."));
        }
        for view in &deps.views {
            host.push_output(&format!("  Profile view '{view}' redraws without it."));
        }
        for sup in &deps.superimposed {
            host.push_output(&format!("  Superimposed profile '{sup}' keeps its last elevations."));
        }
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::common::testutil::dispatched;

    #[test]
    fn reports_of_a_corridor_on_the_edited_surface_are_named() {
        let tmp = civil_engine::test_support::TempDir::new("stale-reports");
        let dir = tmp.path();
        for f in ["Road_SL_Volumes.csv", "Road_2_SL_Volumes.csv", "Main_SL_Sections.csv", "Main_2_SL_Sections.csv", "Other_SL_Volumes.csv", "Main_Superelevation.csv", "notes.txt"] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        let got = stale_report_files(dir, &[("Road", "Main", vec!["SL".to_string()])]);
        assert_eq!(got, vec!["Main_SL_Sections.csv".to_string(), "Road_SL_Volumes.csv".to_string()], "Road_2 and Main_2 belong to other corridors");
        assert!(stale_report_files(dir, &[]).is_empty());
        assert!(stale_report_files(&dir.join("none"), &[("Road", "Main", vec!["SL".to_string()])]).is_empty());
    }

    #[test]
    fn pick_objects_dispatches_one_obj_line() {
        let mut c = PickObjects::new("VIEW=Main_1".into(), "profile view 'Main 1'".into());
        assert!(c.needs_object_pick() && c.prompt().contains("0 picked"));
        assert!(matches!(c.on_enter(), CommandStep::Done), "nothing picked: nothing runs");
        for h in [0x2Au64, 0xB1, 0x2A] {
            assert!(matches!(c.on_object_pick(Handle::from(h), [0.0; 3]), CommandStep::NeedPoint));
        }
        let CommandStep::Dispatch(d) = c.on_enter() else { panic!() };
        assert_eq!(d, "RD_PROFILEPROJECT OBJ=2A,B1 VIEW=Main_1");
        // After a view pick: its handle is the target.
        c.set_target("#7F".into());
        let CommandStep::Dispatch(d) = c.on_enter() else { panic!() };
        assert_eq!(d, "RD_PROFILEPROJECT OBJ=2A,B1 #7F");
    }

    #[test]
    fn projected_points_redrawn_from_the_project() {
        use civil_engine::points::{CogoPoint, PointStore};
        use civil_engine::profile::{ProfileData, Pvi, Source};
        let p = crate::project::tests::temp_project("profproject");
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 400.0), None)];
        let a = Alignment::new(&AlignmentData { sta_start: Some(1000.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let fg = ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(1000.0, 98.0), Pvi::new(1400.0, 102.0)], gaps: vec![], offset_of: None, superimposed_of: None };
        let pt = |number, e: f64, z| CogoPoint { number, name: None, northing: 3.0, easting: e, elevation: Some(z), desc: "TP".into(), layer: None };
        p.save_points(&PointStore { points: vec![pt(1, 100.0, 99.0), pt(2, 300.0, 101.0)], groups: vec![], ..Default::default() }).unwrap();
        let mut v = crate::pview::ProfileView::new("V", "A", [0.0, 0.0]);
        v.points = vec![1, 2, 99]; // 99 was deleted since
        p.save_profile_views(std::slice::from_ref(&v)).unwrap();
        let v = p.profile_views().remove(0);
        assert_eq!(v.points, [1, 2, 99]);
        let proj = |v: &crate::pview::ProfileView| {
            profile_view_entities(&p, v, &a, std::slice::from_ref(&fg), &p.label_set())
                .into_iter()
                .filter_map(|e| if let EntityType::Text(t) = e { (t.common.layer == crate::pview::LAYER_PROF_PROJ).then_some(t.value) } else { None })
                .collect::<Vec<_>>()
        };
        assert_eq!(proj(&v), ["1 TP", "2 TP"]);
        // A point moved since is placed where it is now; one moved out of range drops out.
        p.save_points(&PointStore { points: vec![pt(1, 100.0, 99.0), pt(2, 500.0, 101.0)], groups: vec![], ..Default::default() }).unwrap();
        assert_eq!(proj(&v), ["1 TP"]);
        let _ = std::fs::remove_dir_all(&p.dir);
    }

    /// A re-cut split view takes its style from the first old part (the
    /// base itself is not saved as a view), so every new part keeps it.
    #[test]
    fn recut_keeps_the_split_views_style() {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 400.0), None)];
        let a = Alignment::new(&AlignmentData { sta_start: Some(1000.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let styled = |name: &str, color: i16, title: &str| crate::pview::ProfileView {
            title: Some(title.into()),
            grid_color: Some(color),
            text_height: Some(2.5),
            ..crate::pview::ProfileView::new(name, "A", [0.0, 0.0])
        };
        // Saved in reverse: 'V 1' is the first part whatever the file order.
        let old = [styled("V 2", 5, "second"), styled("V 1", 3, "first")];
        let mut v = crate::pview::ProfileView::new("V", "A", [0.0, 0.0]);
        carry_style(&mut v, &old);
        let parts = crate::pview::multiple_views(&v, &a, 150.0);
        assert_eq!(parts.len(), 3);
        for part in &parts {
            assert_eq!((part.title.as_deref(), part.grid_color, part.text_height), (Some("first"), Some(3), Some(2.5)), "part {}", part.name);
        }
        // A saved view with the exact name keeps its own style over its parts.
        let old = [styled("V", 7, "base"), styled("V 1", 3, "first")];
        let mut v = crate::pview::ProfileView::new("V", "A", [0.0, 0.0]);
        carry_style(&mut v, &old);
        assert_eq!((v.title.as_deref(), v.grid_color, v.text_height), (Some("base"), Some(7), Some(2.5)));
        // No exact view and no parts: the defaults stay.
        let mut v = crate::pview::ProfileView::new("V", "A", [0.0, 0.0]);
        carry_style(&mut v, &[styled("Other", 9, "other")]);
        assert_eq!((v.title, v.grid_color, v.text_height), (None, None, None));
    }

    #[test]
    fn crossings_redrawn_from_the_project() {
        use civil_engine::profile::{ProfileData, Pvi, Source};
        let p = crate::project::tests::temp_project("profcross");
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 400.0), None)];
        let a = Alignment::new(&AlignmentData { sta_start: Some(1000.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let fg = ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(1000.0, 98.0), Pvi::new(1400.0, 102.0)], gaps: vec![], offset_of: None, superimposed_of: None };
        let across = |e: f64| {
            let pis = [Pi::new(Point::new(-50.0, e), None), Pi::new(Point::new(50.0, e), None)];
            AlignmentData { name: Some("B".into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
        };
        p.save_alignment(&across(150.0)).unwrap();
        p.save_profile(&ProfileData { name: "BP".into(), alignment: "B".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 100.0)], gaps: vec![], offset_of: None, superimposed_of: None }).unwrap();
        let mut v = crate::pview::ProfileView::new("V", "A", [0.0, 0.0]);
        v.crossings = vec![crate::pview::CrossingRef { alignment: "B".into(), profile: Some("BP".into()) }, crate::pview::CrossingRef { alignment: "GONE".into(), profile: None }];
        p.save_profile_views(std::slice::from_ref(&v)).unwrap();
        let v = p.profile_views().remove(0);
        assert_eq!(v.crossings.len(), 2);
        let marks = |v: &crate::pview::ProfileView| {
            profile_view_entities(&p, v, &a, std::slice::from_ref(&fg), &p.label_set())
                .into_iter()
                .filter_map(|e| match e {
                    EntityType::Text(t) if t.common.layer == crate::pview::LAYER_PROF_PROJ => Some(t.value),
                    EntityType::Line(l) if l.common.layer == crate::pview::LAYER_PROF_PROJ => Some(format!("| {:.3}", l.start.x)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        // A deleted alignment is skipped; B's mark follows B when it moves.
        assert_eq!(marks(&v), ["| 150.000", "B 0+050.00", "EL 100.000"]);
        p.save_alignment(&across(220.0)).unwrap();
        assert_eq!(marks(&v), ["| 220.000", "B 0+050.00", "EL 100.000"]);
        let _ = std::fs::remove_dir_all(&p.dir);
    }

    #[test]
    fn point_edits_pick_the_views_to_redraw() {
        use civil_engine::points::{CogoPoint, PointEdit, PointStore};
        use civil_engine::profile::{ProfileData, Pvi, Source};
        let p = crate::project::tests::temp_project("pointviews");
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 400.0), None)];
        let a = Alignment::new(&AlignmentData { sta_start: Some(1000.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let fg = ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(1000.0, 98.0), Pvi::new(1400.0, 102.0)], gaps: vec![], offset_of: None, superimposed_of: None };
        let pt = |number, e: f64, z| CogoPoint { number, name: None, northing: 3.0, easting: e, elevation: Some(z), desc: "TP".into(), layer: None };
        let mut store = PointStore { points: vec![pt(1, 100.0, 99.0), pt(2, 300.0, 101.0)], groups: vec![], ..Default::default() };
        p.save_points(&store).unwrap();
        let (mut v1, mut v2) = (crate::pview::ProfileView::new("V1", "A", [0.0, 0.0]), crate::pview::ProfileView::new("V2", "A", [0.0, 500.0]));
        (v1.points, v2.points) = (vec![1], vec![2]);
        let views = [v1.clone(), v2.clone(), crate::pview::ProfileView::new("V3", "A", [0.0, 900.0])];
        let draw = |v: &crate::pview::ProfileView| format!("{:?}", profile_view_entities(&p, v, &a, std::slice::from_ref(&fg), &p.label_set()));
        let (before1, before2) = (draw(&v1), draw(&v2));
        // Edit point 1's elevation: only V1 projects it.
        store.edit(&[1], &PointEdit { elevation: Some(Some(100.5)), ..Default::default() }).unwrap();
        p.save_points(&store).unwrap();
        let names = |vs: Vec<crate::pview::ProfileView>| vs.into_iter().map(|v| v.name).collect::<Vec<_>>();
        assert_eq!(names(views_projecting(&views, Some(&[1]))), ["V1"]);
        assert_ne!(draw(&v1), before1, "V1's marker moves with the point");
        assert_eq!(draw(&v2), before2, "V2 is untouched");
        // A description key change touches every view with projected points.
        assert_eq!(names(views_projecting(&views, None)), ["V1", "V2"]);
        // Renumber 1 → 11 and delete 2: the saved lists follow.
        let mut vs = views.clone();
        assert_eq!(names(remap_view_points(&mut vs, |n| Some(if n == 1 { 11 } else { n }))), ["V1"]);
        assert_eq!(vs[0].points, [11]);
        assert_eq!(names(remap_view_points(&mut vs, |n| (n != 2).then_some(n))), ["V2"]);
        assert!(vs[1].points.is_empty());
        assert!(remap_view_points(&mut vs, Some).is_empty());
        let _ = std::fs::remove_dir_all(&p.dir);
    }

    #[test]
    fn view_range() {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(400.0, 0.0), None)];
        let a = Alignment::new(&AlignmentData { sta_start: Some(1000.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let mut v = crate::pview::ProfileView::new("V", "A", [0.0, 0.0]);
        assert!(view_range_check(&a, &v).is_ok());
        (v.from, v.to) = (Some(1100.0), Some(1300.0));
        assert!(view_range_check(&a, &v).is_ok());
        v.to = Some(9000.0);
        assert!(view_range_check(&a, &v).is_ok(), "past the end clamps");
        v.to = Some(1050.0);
        assert!(view_range_check(&a, &v).unwrap_err().contains("before TO="));
        (v.from, v.to) = (Some(2000.0), None);
        assert!(view_range_check(&a, &v).unwrap_err().contains("miss the alignment"));
    }

    #[test]
    fn edit_messages_use_displayed_stations() {
        use civil_engine::alignment::data::StaEquationData;
        use civil_engine::profile::{Pvi, VCurve};
        // Starts at 1+000; at internal 1200 (displayed 1+200) the stations jump ahead to 2+000.
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(400.0, 0.0), None)];
        let mut data = AlignmentData { sta_start: Some(1000.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() };
        data.sta_equations = vec![StaEquationData { sta_back: 1200.0, sta_ahead: 2000.0, sta_internal: None, desc: None }];
        let a = Alignment::new(&data).unwrap();
        assert_eq!(shown(&a)(1150.0), "1+150.00");
        assert_eq!(shown(&a)(1300.0), "2+100.00", "past the equation");
        let l40 = Some(VCurve::Parabola { length: Some(40.0), k: None });
        let fg = vec![Pvi::new(1000.0, 100.0), Pvi { curve: l40, ..Pvi::new(1150.0, 103.0) }, Pvi { curve: l40, ..Pvi::new(1300.0, 100.0) }, Pvi::new(1400.0, 107.0)];
        let e = civil_engine::profile_edit::move_to(&fg, 1, 1310.0, 1.0).unwrap_err();
        assert_eq!(e.message(&shown(&a)), "Station 2+110.00 would pass the next PVI at 2+100.00");
        let e = civil_engine::profile_edit::insert(&fg, 1300.0004, 1.0).unwrap_err();
        assert_eq!(e.message(&shown(&a)), "There is already a PVI at 2+100.00");
        let e = civil_engine::profile_edit::set_curve(&fg, 1, Some(VCurve::Parabola { length: None, k: Some(100.0) })).unwrap_err();
        assert_eq!(e.message(&shown(&a)), "The vertical curve at station 1+150.00 overlaps the next or previous one");
    }

    #[test]
    fn view_station_round_trip() {
        use civil_engine::profile::{ProfileData, Pvi, Source};
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(400.0, 0.0), None)];
        let a = Alignment::new(&AlignmentData { sta_start: Some(1000.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let pr = ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(1000.0, 100.0), Pvi::new(1400.0, 107.0)], gaps: vec![], offset_of: None, superimposed_of: None };
        let v = crate::pview::ProfileView::new("V", "A", [50.0, -20.0]);
        assert_eq!(v.vexag, 10.0);
        let f = crate::pview::Frame::new(&a, std::slice::from_ref(&pr), &v);
        for (s, z) in [(1000.0, 100.0), (1220.0, 101.5), (1399.25, 106.875)] {
            let (x, y) = f.xy(&v, s, z);
            let (s2, z2) = f.sta_z(&v, x, y);
            assert!((s2 - s).abs() < 1e-9 && (z2 - z).abs() < 1e-9, "{s} {z} → {x} {y} → {s2} {z2}");
        }
        // One metre up is 10 view units; one metre along is one.
        let (x0, y0) = f.xy(&v, 1100.0, 101.0);
        let (x1, y1) = f.xy(&v, 1101.0, 102.0);
        assert_eq!((x1 - x0, y1 - y0), (1.0, 10.0));
        // AT= takes displayed stations.
        assert_eq!(sta_elev(&a, "1+220:101.5", "RD_PVIMOVE").unwrap(), (1220.0, 101.5));
        assert!(sta_elev(&a, "1220", "RD_PVIMOVE").is_err() && sta_elev(&a, "1+220:x", "RD_PVIMOVE").is_err());
    }

    #[test]
    fn profile_and_assembly_with_no_name_are_the_only_ones() {
        use civil_engine::profile::{ProfileData, Pvi, Source};
        let p = crate::project::tests::temp_project("onlyprof");
        let prof = |name: &str, al: &str, source: Source| ProfileData {
            name: name.into(),
            alignment: al.into(),
            desc: None,
            source,
            pvis: vec![Pvi::new(0.0, 1.0), Pvi::new(100.0, 1.0)],
            gaps: vec![],
            offset_of: None,
            superimposed_of: None,
        };
        assert!(find_profile(&p, "", None).unwrap_err().contains("no profiles"));
        // find_profile looks through the project's alignments.
        let line = |n: &str| civil_engine::alignment::AlignmentData {
            name: Some(n.into()),
            coord_geom: civil_engine::alignment::build::from_pis(&[
                civil_engine::alignment::build::Pi::new(civil_engine::Point::new(0.0, 0.0), None),
                civil_engine::alignment::build::Pi::new(civil_engine::Point::new(100.0, 0.0), None),
            ])
            .unwrap(),
            ..Default::default()
        };
        p.save_alignment(&line("A")).unwrap();
        p.save_alignment(&line("B")).unwrap();
        p.save_profile(&prof("EG", "A", Source::Surface { surface: "EG".into(), offset: 0.0 })).unwrap();
        assert!(find_profile(&p, "", None).unwrap_err().contains("no design profile"));
        p.save_profile(&prof("FG", "A", Source::Layout)).unwrap();
        assert_eq!(find_profile(&p, "", None).unwrap().name, "FG");
        p.save_profile(&prof("FG2", "B", Source::Layout)).unwrap();
        let e = find_profile(&p, "", None).unwrap_err();
        assert!(e.starts_with("Name the profile") && e.contains("FG (A)") && e.contains("FG2 (B)"), "{e}");
        assert_eq!(find_profile(&p, "", Some("B")).unwrap().name, "FG2");
        assert!(find_profile(&p, "XX", None).unwrap_err().contains("profiles: "));
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn profile_designer_command() {
        use civil_engine::points::{CogoPoint, PointStore};
        use civil_engine::profile::{ProfileData, Pvi, Source};
        use civil_engine::profile_designer as pd;
        let p = crate::project::tests::temp_project("profdesign");
        // A 200 m line along north, stationed from 1+000.
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 0.0), None)];
        let data = AlignmentData { name: Some("Main".into()), sta_start: Some(1000.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() };
        p.save_alignment(&data).unwrap();
        let a = Alignment::new(&data).unwrap();
        // Internal stations are the displayed ones (no station equation).
        let z = |s: f64| 100.0 + 0.02 * (s - 1000.0) + 0.3 * ((s - 1000.0) / 25.0).sin();
        let eg = ProfileData {
            name: "EG".into(),
            alignment: "Main".into(),
            source: Source::Surface { surface: "EG".into(), offset: 0.0 },
            pvis: (0..=100).map(|i| Pvi::new(1000.0 + 2.0 * i as f64, z(1000.0 + 2.0 * i as f64))).collect(),
            ..Default::default()
        };
        p.save_profile(&eg).unwrap();
        let pt = |number: u32, n: f64, e: f64, elevation: Option<f64>| CogoPoint { number, name: None, northing: n, easting: e, elevation, desc: "CB".into(), layer: None };
        let store = PointStore { points: vec![pt(1, 61.0, 3.0, None), pt(2, 150.0, -3.0, Some(z(1150.0) - 0.02)), pt(3, -40.0, 0.0, None)], ..Default::default() };
        let cbs: Vec<&CogoPoint> = store.points.iter().collect();

        let out = profile_design_run(&p, &a, &eg, Some(&cbs), None, "FG Design").unwrap();
        assert_eq!(out.notes, vec!["Point 3 is not beside 'Main': skipped.".to_string()]);
        assert!(out.review.starts_with("Catch basin: point 1 at sta 1+061.00 offset 3.000, rim set by the design\nCatch basin: point 2 at sta 1+150.00 offset -3.000, rim "), "{}", out.review);
        assert!(out.review.contains("Design parameters: min_grade=0.50% (target)") && out.review.contains("Catch basin violations (should be zero): 0"), "{}", out.review);
        assert!(out.file.starts_with(&out.review) && out.file.contains("\n# station elevation note\n"));
        // Same as the engine on the same ground and catch basins.
        let ground: Vec<_> = eg.pvis.iter().map(|q| pd::GroundPoint { station: q.station, elevation: q.elevation }).collect();
        let cb = [pd::CatchBasin { station: 1061.0, elevation: None }, pd::CatchBasin { station: 1150.0, elevation: Some(z(1150.0) - 0.02) }];
        let run = pd::run_design(&ground, Some(&cb), None, &pd::DesignParams::default()).unwrap();
        assert!(out.file.ends_with(&pd::design_txt(&run.pvis)));
        let want: Vec<_> = run.pvis.iter().map(|q| (q.station, q.elevation)).collect();
        let got: Vec<_> = out.profile.pvis.iter().map(|q| (q.station, q.elevation)).collect();
        assert_eq!(got, want);
        assert!(out.profile.pvis.iter().all(|q| q.curve.is_none()));
        assert_eq!((out.profile.source.clone(), out.profile.desc.as_deref()), (Source::Layout, Some("Profile Designer from EG")));

        // The project's maximum grade is used; BOW adds its check.
        p.save_criteria(&crate::project::ProfileCriteria { max_grade: Some(6.0), ..Default::default() }).unwrap();
        let bow = ProfileData { name: "BOW".into(), pvis: eg.pvis.iter().map(|q| Pvi::new(q.station, q.elevation + 0.25)).collect(), ..eg.clone() };
        let b = profile_design_run(&p, &a, &eg, None, Some(BowSpec { profile: &bow, curb_rise: 0.075, walk_width: 2.0 }), "FG Design").unwrap();
        assert!(b.review.starts_with("Design parameters: min_grade=0.50% (target), hard floor=0.35%, max_grade=6.00%"), "{}", b.review);
        assert!(b.review.contains("Back of walk check: 101 samples, BOW = design + 75mm curb + 2% x 2.0m walk = design + 115mm"), "{}", b.review);

        // Ground with the user's real curb steps (board #2226): the
        // command designs it with the warning in its review, not refuses.
        let stepped = ProfileData {
            name: "StepEG".into(),
            alignment: "Main".into(),
            source: Source::Surface { surface: "StepEG".into(), offset: 0.0 },
            pvis: [1000.0, 1017.50, 1017.55, 1036.20, 1036.21, 1037.80, 1037.86, 1100.0]
                .iter()
                .copied()
                .zip([100.0, 100.0, 100.14, 100.14, 100.41, 100.41, 100.82, 100.82])
                .map(|(s, e)| Pvi::new(s, e))
                .collect(),
            ..Default::default()
        };
        let stepped_run = profile_design_run(&p, &a, &stepped, None, None, "Step Design").expect("ground steps must not refuse");
        assert!(stepped_run.review.contains("large steps between neighbouring samples"), "{}", stepped_run.review);
        assert!(stepped_run.review.contains("sta 1017.500") && stepped_run.review.contains("sta 1036.200"), "{}", stepped_run.review);

        // A rerun may replace its own profile, but not a hand-made one or its inputs.
        p.save_profile(&out.profile).unwrap();
        assert!(profile_design_run(&p, &a, &eg, None, None, "fg design").is_ok());
        p.save_profile(&ProfileData { name: "FG".into(), source: Source::Layout, desc: None, ..eg.clone() }).unwrap();
        assert!(profile_design_run(&p, &a, &eg, None, None, "FG").unwrap_err().contains("didn't make"));
        assert!(profile_design_run(&p, &a, &eg, None, None, "eg").unwrap_err().contains("name of its own"));
        let off = [&store.points[2]];
        assert!(profile_design_run(&p, &a, &eg, Some(&off), None, "X").unwrap_err().starts_with("None of the catch basin points"));
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    /// Text fields to set in a dialog test: (option, text).
    type Set = &'static [(&'static str, &'static str)];

    fn view_dialog(major: f64) -> ViewDialog {
        let line = |n: &str, x: f64| {
            let pis = [Pi::new(Point::new(x, 0.0), None), Pi::new(Point::new(x, 400.0), None)];
            Alignment::new(&AlignmentData { name: Some(n.into()), sta_start: Some(1000.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
        };
        ViewDialog::new(vec![line("Main Road", 0.0), line("B", 50.0)], vec![("Main Road".into(), "Main Road".into()), ("Old".into(), "B".into())], vec![major; 2])
    }

    /// Submit: alignment index, text fields by option name (the rest
    /// blank-or-default as given by `ViewDialog::new`), HATCH, SPLIT.
    fn view_submit(d: &mut ViewDialog, align: usize, set: &[(&str, &str)], hatch: bool, split: bool) -> CommandStep {
        let mut v = std::collections::HashMap::from([
            ("alignment".to_string(), DialogValue::Choice { index: align, text: String::new() }),
            ("HATCH".to_string(), DialogValue::Bool(hatch)),
            ("SPLIT".to_string(), DialogValue::Bool(split)),
        ]);
        for (id, _, default) in ViewDialog::FIELDS {
            let t = set.iter().find(|(k, _)| *k == id).map_or(default, |(_, t)| t);
            v.insert(id.to_string(), DialogValue::Text(t.into()));
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn view_info(def: &DialogDef) -> Vec<String> {
        def.rows.iter().flat_map(|r| r.controls.iter()).filter_map(|c| match c {
            DialogControl::InfoText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
    }

    /// RD_PROFILEVIEW's dialog: defaults as ProfileView::new, alignments
    /// to choose and the views listed.
    #[test]
    fn profile_view_dialog_fill() {
        let d = view_dialog(100.0);
        let v = crate::pview::ProfileView::new("x", "x", [0.0, 0.0]);
        let get = |id: &str| d.fields[ViewDialog::FIELDS.iter().position(|f| f.0 == id).unwrap()].clone();
        assert_eq!((get("VEXAG").parse::<f64>().unwrap(), get("HGRID").parse::<f64>().unwrap(), get("VGRID").parse::<f64>().unwrap()), (v.vexag, v.hgrid, v.vgrid));
        assert_eq!(crate::pview::BandKind::parse_list(&get("BANDS")).unwrap(), v.bands);
        assert_eq!(crate::pview::Band::Auto, v.band);
        assert!(["NAME", "FROM", "TO", "DATUM", "HEIGHT", "BAND", "EVERY"].iter().all(|k| get(k).is_empty()));
        assert!(!d.hatch && !v.hatch && !d.split && v.split.is_none());
        let def = d.modal_dialog().unwrap();
        let all = view_info(&def).join("|");
        assert!(all.contains("Views: Main Road (Main Road), Old (B).") && all.contains("moves that view"), "{all}");
        let options = def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
            DialogControl::Choice { options, .. } => Some(options.clone()),
            _ => None,
        });
        assert_eq!(options.unwrap(), ["Main Road", "B"]);
        assert!(d.prompt().ends_with("Profile view:"));
    }

    /// OK goes on to the corner in the same interactive, which dispatches
    /// the typed form (defaults left out, spaces as _), and that line reads
    /// back to the same view.
    #[test]
    fn profile_view_dialog_ok() {
        let cases: [(usize, Set, bool, bool, &str); 5] = [
            (0, &[], false, false, "RD_PROFILEVIEW AT=5:-7.5 Main Road"),
            (1, &[("VEXAG", "10.0"), ("BANDS", " data ")], false, false, "RD_PROFILEVIEW AT=5:-7.5 B"),
            (0, &[("NAME", "  Main   Road  North "), ("VEXAG", "5"), ("FROM", "1+050"), ("TO", "1300"), ("BAND", " EG ground : Final grade"), ("BANDS", "DATA, VERT,HORIZ")], true, false,
             "RD_PROFILEVIEW NAME=Main_Road_North VEXAG=5 FROM=1+050 TO=1300 BAND=EG_ground:Final_grade BANDS=DATA,VERT,HORIZ HATCH=ON AT=5:-7.5 Main Road"),
            (0, &[("DATUM", "95"), ("HEIGHT", "12"), ("HGRID", "20"), ("VGRID", "2"), ("EVERY", "150")], false, true,
             "RD_PROFILEVIEW HGRID=20 VGRID=2 DATUM=95 HEIGHT=12 EVERY=150 SPLIT=ON AT=5:-7.5 Main Road"),
            (1, &[("BANDS", ""), ("BAND", "-")], false, false, "RD_PROFILEVIEW BAND=- BANDS= AT=5:-7.5 B"),
        ];
        for (align, set, hatch, split, want) in cases {
            let mut d = view_dialog(100.0);
            assert!(matches!(view_submit(&mut d, align, set, hatch, split), CommandStep::NeedPoint), "{want}");
            assert!(d.modal_dialog().is_none(), "closed after OK");
            assert!(d.prompt().contains("lower-left corner"));
            let CommandStep::Dispatch(line) = d.on_point([5.0, -7.5, 0.0]) else { panic!("{want}") };
            assert_eq!(line, want);
            assert!(matches!(d.on_enter(), CommandStep::Done));
            // Read back as RD_PROFILEVIEW would.
            let (mut opts, hex, rest) = split_args(line.strip_prefix("RD_PROFILEVIEW ").unwrap());
            opts.retain(|(k, _)| k != "AT");
            assert!(hex.is_none());
            let a = &d.aligns[align];
            assert_eq!(rest, a.name.clone().unwrap());
            // The alignment's profiles, which a typed BAND= pair is resolved to.
            let profiles: Vec<civil_engine::profile::ProfileData> = ["EG ground", "Final grade"]
                .iter()
                .map(|n| civil_engine::profile::ProfileData { name: (*n).into(), alignment: rest.clone(), ..Default::default() })
                .collect();
            let used = ["Main Road - PV 1".to_owned()];
            let (v, every) = view_options(a, &rest, &opts, 100.0, &profiles, &used).unwrap();
            if want.contains("NAME=") {
                assert_eq!(v.name, "Main Road North");
                assert_eq!(v.band, crate::pview::Band::Pair { surface: "EG ground".into(), layout: "Final grade".into() });
                assert!(v.hatch && v.from == Some(1050.0) && v.vexag == 5.0);
            } else {
                // No NAME=: the alignment's next default, past the one in use.
                assert_eq!(v.name, if rest == "Main Road" { "Main Road - PV 2" } else { "B - PV 1" }, "{want}");
            }
            if split {
                assert_eq!((v.split, v.height, every), (Some(100.0), Some(12.0), Some(150.0)));
            }
            if want.contains("BANDS= ") {
                assert!(v.bands.is_empty() && v.band == crate::pview::Band::Off);
            }
        }
        // Enter at the corner cancels.
        let mut d = view_dialog(100.0);
        view_submit(&mut d, 0, &[], false, false);
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        assert!(d.modal_dialog().is_none());
    }

    /// The ticks of the chosen alignment's profiles: all on by default
    /// (no option: the view shows all), unticked ones give `PROFILES=`,
    /// and another alignment opens the dialog again with its profiles.
    #[test]
    fn profile_view_dialog_profile_ticks() {
        let ticks = |def: &DialogDef| -> Vec<(String, String, bool)> {
            def.rows
                .iter()
                .flat_map(|r| r.controls.iter())
                .flat_map(|c| match c {
                    DialogControl::Row { controls, .. } => controls.clone(),
                    c => vec![c.clone()],
                })
                .filter_map(|c| match c {
                    DialogControl::Checkbox { id, label, default } if id.starts_with("PROF") => Some((id, label, default)),
                    _ => None,
                })
                .collect()
        };
        let first_page = || view_dialog(100.0).with_profiles(vec![vec!["EG".into(), "Final grade".into(), "Kerb".into()], vec!["EG".into(), "FG".into()]]);
        // Page one, the alignment alone (with its profile count); Next
        // opens page two with that alignment's ticks.
        let dialog = || {
            let mut d = first_page();
            let def = d.modal_dialog().unwrap();
            assert!(ticks(&def).is_empty(), "no ticks on page one");
            assert_eq!(def.submit_label, "Next");
            assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(super::super::dialogs_hunt::defaults(&def))), CommandStep::NeedPoint));
            d
        };
        let d = dialog();
        let def = d.modal_dialog().unwrap();
        assert_eq!(ticks(&def), [("PROF0".to_string(), "EG".to_string(), true), ("PROF1".to_string(), "Final grade".to_string(), true), ("PROF2".to_string(), "Kerb".to_string(), true)]);
        // A dialog made without the lists (no profiles known) has no ticks.
        assert!(ticks(&view_dialog(100.0).modal_dialog().unwrap()).is_empty());
        // Untouched: no PROFILES=, the view shows all.
        let mut d = dialog();
        view_submit(&mut d, 0, &[], false, false);
        let CommandStep::Dispatch(line) = d.on_point([5.0, -7.5, 0.0]) else { panic!() };
        assert_eq!(line, "RD_PROFILEVIEW AT=5:-7.5 Main Road");
        // One unticked: the others listed, a space as _; the typed form
        // reads the list back to the stored names.
        let mut d = dialog();
        let mut values = super::super::dialogs_hunt::defaults(&d.modal_dialog().unwrap());
        values.insert("PROF0".into(), DialogValue::Bool(false));
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values)), CommandStep::NeedPoint));
        let CommandStep::Dispatch(line) = d.on_point([5.0, -7.5, 0.0]) else { panic!() };
        assert_eq!(line, "RD_PROFILEVIEW PROFILES=Final_grade,Kerb AT=5:-7.5 Main Road");
        let profiles: Vec<civil_engine::profile::ProfileData> =
            ["EG", "Final grade", "Kerb"].iter().map(|n| civil_engine::profile::ProfileData { name: (*n).into(), alignment: "Main Road".into(), ..Default::default() }).collect();
        let (v, _) = view_options(&d.aligns[0], "Main Road", &[("PROFILES".into(), "Final_grade,Kerb".into())], 100.0, &profiles, &[]).unwrap();
        assert_eq!(v.profiles, Some(vec!["Final grade".to_string(), "Kerb".to_string()]));
        assert_eq!(view_options(&d.aligns[0], "Main Road", &[("PROFILES".into(), "*".into())], 100.0, &profiles, &[]).unwrap().0.profiles, None);
        // None ticked: refused, the dialog stays.
        let mut d = dialog();
        let mut values = super::super::dialogs_hunt::defaults(&d.modal_dialog().unwrap());
        for j in 0..3 {
            values.insert(format!("PROF{j}"), DialogValue::Bool(false));
        }
        d.on_dialog_response(DialogResponse::Submitted(values));
        assert_eq!(d.error.as_deref(), Some("tick at least one profile"));
        assert!(d.picking.is_none() && d.modal_dialog().is_some());
        // Untick All: the open list is cleared, with no answer to the
        // dialog; then Tick All ticks them all.
        let mut d = dialog();
        assert_eq!(super::super::ticklist::controls(&d.modal_dialog().unwrap()), [super::super::ticklist::TICK_ALL, super::super::ticklist::UNTICK_ALL]);
        let values = super::super::dialogs_hunt::defaults(&d.modal_dialog().unwrap());
        let r = d.on_dialog_action(super::super::ticklist::event(super::super::ticklist::UNTICK_ALL, None, values.clone()));
        let ocs_plugin_api::dialog::DialogActionResponse::UpdateValues(set) = r else { panic!("{r:?}") };
        assert!((0..3).all(|j| set[&format!("PROF{j}")] == DialogValue::Bool(false)), "{set:?}");
        assert!(d.picking.is_none() && d.error.is_none());
        assert_eq!(d.ticks, [false; 3]);
        let def = d.modal_dialog().unwrap();
        assert!(ticks(&def).iter().all(|t| !t.2));
        d.on_dialog_action(super::super::ticklist::event(super::super::ticklist::TICK_ALL, None, values));
        assert_eq!(d.ticks, [true; 3]);
        // Another alignment: back to page one, then its profiles, all on
        // (the first alignment's unticks do not carry over), no pick yet.
        let mut d = dialog();
        let mut values = super::super::dialogs_hunt::defaults(&d.modal_dialog().unwrap());
        values.insert("BACK".into(), DialogValue::Bool(true));
        values.insert("PROF1".into(), DialogValue::Bool(false));
        values.insert("VEXAG".into(), DialogValue::Text("5".into()));
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values)), CommandStep::NeedPoint));
        assert!(d.picking.is_none() && d.error.is_none());
        assert!(matches!(d.on_point([0.0, 0.0, 0.0]), CommandStep::NeedPoint));
        let def = d.modal_dialog().expect("page one again");
        assert!(ticks(&def).is_empty());
        let mut values = super::super::dialogs_hunt::defaults(&def);
        values.insert("alignment".into(), DialogValue::Choice { index: 1, text: String::new() });
        d.on_dialog_response(DialogResponse::Submitted(values));
        let def = d.modal_dialog().expect("open again with B's profiles");
        assert_eq!(ticks(&def), [("PROF0".to_string(), "EG".to_string(), true), ("PROF1".to_string(), "FG".to_string(), true)]);
        assert!(view_info(&def).iter().any(|t| t == "Alignment: B"));
        let mut values = super::super::dialogs_hunt::defaults(&def);
        values.insert("PROF0".into(), DialogValue::Bool(false));
        d.on_dialog_response(DialogResponse::Submitted(values));
        let CommandStep::Dispatch(line) = d.on_point([5.0, -7.5, 0.0]) else { panic!() };
        assert_eq!(line, "RD_PROFILEVIEW VEXAG=5 PROFILES=FG AT=5:-7.5 B", "the values typed before the alignment change are kept");
    }

    #[test]
    fn profile_view_dialog_bad_and_cancel() {
        let cases: [(Set, bool, f64, &str); 9] = [
            (&[("VEXAG", "abc")], false, 100.0, "VEXAG=abc: needs a positive number"),
            (&[("HGRID", "0")], false, 100.0, "HGRID=0"),
            (&[("DATUM", "low")], false, 100.0, "DATUM=low: needs an elevation"),
            (&[("FROM", "x")], false, 100.0, "'x' is not a station"),
            (&[("FROM", "1300"), ("TO", "1100")], false, 100.0, "FROM= must come before TO="),
            (&[("FROM", "2000")], false, 100.0, "miss the alignment"),
            (&[("BANDS", "DATA,PIPES")], false, 100.0, "'PIPES' isn't"),
            (&[("BAND", "EG")], false, 100.0, "BAND=EG"),
            (&[], true, 100.0, "SPLIT=ON needs HEIGHT"),
        ];
        for (set, split, major, want) in cases {
            let mut d = view_dialog(major);
            assert!(matches!(view_submit(&mut d, 1, set, true, split), CommandStep::NeedPoint), "{want}");
            let e = d.error.clone().unwrap();
            assert!(e.contains(want), "{e} / {want}");
            assert!(d.picking.is_none() && d.prompt().contains("Fix the values"));
            let def = d.modal_dialog().expect("reopened");
            assert!(view_info(&def).iter().any(|t| t.starts_with("Not created:")));
            for (k, v) in set {
                assert_eq!(d.fields[ViewDialog::FIELDS.iter().position(|f| f.0 == *k).unwrap()], v.trim(), "kept");
            }
            assert!((d.align, d.hatch, d.split) == (1, true, split), "kept");
            assert!(matches!(d.on_point([0.0; 3]), CommandStep::NeedPoint), "no dispatch while open");
        }
        let mut d = view_dialog(0.0);
        view_submit(&mut d, 0, &[("HEIGHT", "10")], false, true);
        assert!(d.error.as_deref().unwrap().contains("major station interval"));

        let mut d = view_dialog(100.0);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        assert!(matches!(d.on_point([0.0; 3]), CommandStep::NeedPoint), "Cancel dispatches nothing");
    }

    /// A split view's columns are the chosen alignment's major station
    /// interval: one alignment with none refuses SPLIT, the other takes it.
    #[test]
    fn view_dialog_split_uses_the_chosen_alignments_major() {
        let mut d = view_dialog(100.0);
        d.majors = vec![0.0, 100.0];
        view_submit(&mut d, 0, &[("HEIGHT", "10")], false, true);
        assert!(d.error.as_deref().unwrap().contains("major station interval"), "{:?}", d.error);
        assert!(matches!(view_submit(&mut d, 1, &[("HEIGHT", "10")], false, true), CommandStep::NeedPoint));
        assert!(d.error.is_none() && d.picking.is_some(), "{:?}", d.error);
    }

    /// `EVERY=` small enough to make more than 10 000 views (billions of
    /// entities) is refused, typed or in the dialog; a distance that fits
    /// still makes its views.
    #[test]
    fn profile_view_every_is_bounded() {
        let d = view_dialog(100.0);
        let a = &d.aligns[0];
        let every = |v: &str| vec![("EVERY".to_string(), v.to_string())];
        let e = view_options(a, "Main Road", &every("1e-9"), 100.0, &[], &[]).unwrap_err();
        assert!(e.contains("too small") && e.contains("10000"), "{e}");
        let mut d = view_dialog(100.0);
        view_submit(&mut d, 0, &[("EVERY", "1e-9")], false, false);
        assert!(d.error.as_deref().unwrap().contains("too small"), "{:?}", d.error);
        // The alignment in `view_dialog` is 400 m: 0.04 m is 10 000 views.
        assert_eq!(view_options(a, "Main Road", &every("0.04"), 100.0, &[], &[]).unwrap().1, Some(0.04));
        assert!(view_options(a, "Main Road", &every("0.039"), 100.0, &[], &[]).is_err());
        assert_eq!(view_options(a, "Main Road", &every("150"), 100.0, &[], &[]).unwrap().1, Some(150.0));
    }

    fn surf_dialog(surfaces: &[&str]) -> SurfProfileDialog {
        SurfProfileDialog::new(
            vec!["Main Road".into(), "B".into()],
            surfaces.iter().map(|s| s.to_string()).collect(),
            vec![("EG".into(), "Main Road".into()), ("FG".into(), "B".into())],
        )
    }

    fn surf_submit(d: &mut SurfProfileDialog, align: usize, surf: usize, offset: &str, name: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("alignment".to_string(), DialogValue::Choice { index: align, text: d.aligns[align].clone() }),
            ("surface".to_string(), DialogValue::Choice { index: surf, text: d.surfaces[surf].clone() }),
            ("offset".to_string(), DialogValue::Text(offset.into())),
            ("name".to_string(), DialogValue::Text(name.into())),
        ]);
        // No view tick in these answers: the line says so (`VIEW=OFF`,
        // held by `the_view_tick_and_the_name_follow_the_alignment`); the
        // tests of the rest of the line read it without.
        match d.on_dialog_response(DialogResponse::Submitted(v)) {
            CommandStep::Dispatch(line) => CommandStep::Dispatch(line.replacen("RD_PROFILESURF VIEW=OFF", "RD_PROFILESURF", 1)),
            step => step,
        }
    }

    /// U6 (user, 2026-11-30). The dialog opens on L100, which has a view,
    /// so the view tick is off. L200 chosen in the open dialog: the name
    /// and the tick become L200's, so Create goes on to the corner pick
    /// and the click draws the view. A name the user typed and a tick the
    /// user set stay. With the tick off, the line says no view is drawn.
    #[test]
    fn the_view_tick_and_the_name_follow_the_alignment() {
        use ocs_plugin_api::dialog::{DialogActionResponse, DialogEvent};
        let dialog = || SurfProfileDialog::new(vec!["L100".into(), "L200".into()], vec!["EG".into(), "Rock".into()], vec![]).with_views(vec![true, false], Some("L100"));
        let change = |d: &mut SurfProfileDialog, id: &str, index: usize, name: &str, view: bool| {
            let text = if id == "alignment" { d.aligns[index].clone() } else { d.surfaces[index].clone() };
            let mut current = super::super::dialogs_hunt::defaults(&d.modal_dialog().unwrap());
            current.insert("name".into(), DialogValue::Text(name.into()));
            current.insert("view".into(), DialogValue::Bool(view));
            current.insert(id.into(), DialogValue::Choice { index, text: text.clone() });
            d.on_dialog_action(DialogEvent { control_id: id.into(), action: "change".into(), value: Some(DialogValue::Choice { index, text }), current_values: current })
        };
        let mut d = dialog();
        assert_eq!((d.name.as_str(), d.view), ("L100 - EG", false), "L100 has a view: the tick starts off");
        // The exact sequence: L200 from the dropdown, then Create.
        let DialogActionResponse::UpdateValues(set) = change(&mut d, "alignment", 1, "L100 - EG", false) else { panic!("the dialog must follow the alignment") };
        assert_eq!(set.get("name"), Some(&DialogValue::Text("L200 - EG".into())));
        assert_eq!(set.get("view"), Some(&DialogValue::Bool(true)), "L200 has no view yet: the tick comes on");
        let mut values = super::super::dialogs_hunt::defaults(&d.modal_dialog().unwrap());
        assert_eq!(values.get("view"), Some(&DialogValue::Bool(true)), "the dialog asked for again shows the same");
        values.insert("alignment".into(), DialogValue::Choice { index: 1, text: "L200".into() });
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values)), CommandStep::NeedPoint));
        assert!(d.prompt().contains("Pick the lower-left corner"), "{}", d.prompt());
        let CommandStep::Dispatch(line) = d.on_point([10.0, 20.0, 0.0]) else { panic!("the corner click must draw") };
        assert_eq!(line, "RD_PROFILESURF SURF=EG NAME=L200_-_EG L200 AT=10:20");
        // The surface changes the name too; back on L100 the tick goes off.
        let mut d = dialog();
        let DialogActionResponse::UpdateValues(set) = change(&mut d, "surface", 1, "L100 - EG", false) else { panic!() };
        assert_eq!(set, std::collections::HashMap::from([("name".to_string(), DialogValue::Text("L100 - Rock".into())), ("rebuilds".to_string(), DialogValue::Text("Create makes 'L100 - Rock'. The same name again rebuilds it.".into()))]));
        change(&mut d, "alignment", 1, "L100 - Rock", false);
        let DialogActionResponse::UpdateValues(set) = change(&mut d, "alignment", 0, "L200 - Rock", true) else { panic!() };
        assert_eq!(set.get("view"), Some(&DialogValue::Bool(false)));
        // The user's own name and tick are kept.
        let mut d = dialog();
        assert_eq!(change(&mut d, "alignment", 1, "My ground", true), DialogActionResponse::None, "typed name, tick set by hand: nothing to change");
        assert_eq!((d.name.as_str(), d.view), ("My ground", true));
        assert_eq!(change(&mut d, "alignment", 0, "My ground", false), DialogActionResponse::None, "unticked by hand on L200: it stays off");
        assert_eq!((d.name.as_str(), d.view, d.align), ("My ground", false, 0));
    }

    /// Create with the view tick off: the line carries `VIEW=OFF`, the
    /// prompt says no view, and the command's closing line says why
    /// nothing waits for a click and where the view is made.
    #[test]
    fn create_without_the_view_says_so() {
        let mut d = SurfProfileDialog::new(vec!["L100".into()], vec!["EG".into()], vec![]).with_views(vec![true], None);
        let mut values = super::super::dialogs_hunt::defaults(&d.modal_dialog().unwrap());
        values.insert("view".into(), DialogValue::Bool(false));
        let CommandStep::Dispatch(line) = d.on_dialog_response(DialogResponse::Submitted(values)) else { panic!() };
        assert_eq!(line, "RD_PROFILESURF VIEW=OFF NAME=L100_-_EG L100");
        assert!(d.prompt().contains("no profile view"), "{}", d.prompt());
        assert!(matches!(d.on_point([1.0, 2.0, 0.0]), CommandStep::NeedPoint));
    }

    /// RD_PROFILESURF's dialog: defaults, the choices, and the profiles
    /// listed with what reusing a name does.
    #[test]
    fn surf_profile_dialog_fill() {
        let d = surf_dialog(&["EG", "Old Ground"]);
        assert_eq!((d.align, d.surf, d.offset.as_str(), d.name.as_str()), (0, 0, "0", "Main Road - EG"));
        let def = d.modal_dialog().unwrap();
        let all = view_info(&def).join("|");
        assert!(!all.contains("Profiles:") && !all.contains("EG (Main Road)"), "no list of the profiles (batch 9): {all}");
        let choices: Vec<Vec<String>> = def.rows.iter().flat_map(|r| r.controls.iter()).filter_map(|c| match c {
            DialogControl::Choice { options, .. } => Some(options.clone()),
            _ => None,
        })
        .collect();
        assert_eq!(choices, [vec!["Main Road".to_string(), "B".into()], vec!["EG".into(), "Old Ground".into()]]);
        let d = SurfProfileDialog::new(vec!["A".into()], vec!["EG".into()], vec![]);
        assert_eq!(view_info(&d.modal_dialog().unwrap()).len(), 1, "the help line alone");
        assert_eq!((surf_profile_name("EG", 0.0), surf_profile_name("EG", 5.0), surf_profile_name("EG", -2.5)), ("EG".into(), "EG R5".into(), "EG L2.5".into()));
    }

    /// The suggested name follows what is chosen while left as it was; a
    /// typed name is kept.
    #[test]
    fn surf_profile_dialog_suggests_a_name_from_the_alignment() {
        let mut d = surf_dialog(&["EG", "Old Ground"]);
        let suggested = d.name.clone();
        let CommandStep::Dispatch(line) = surf_submit(&mut d, 1, 1, "-2", &suggested) else { panic!() };
        assert_eq!(line, "RD_PROFILESURF SURF=Old_Ground OFFSET=-2 NAME=B_-_Old_Ground_L2 B");
        let mut d = surf_dialog(&["EG"]);
        let CommandStep::Dispatch(line) = surf_submit(&mut d, 0, 0, "0", &suggested) else { panic!() };
        assert_eq!(line, "RD_PROFILESURF NAME=Main_Road_-_EG Main Road");
        let mut d = surf_dialog(&["EG"]);
        let CommandStep::Dispatch(line) = surf_submit(&mut d, 1, 0, "0", "Mine") else { panic!() };
        assert_eq!(line, "RD_PROFILESURF NAME=Mine B");
    }

    /// The alignment rides as the trailing words; SURF= is one
    /// `_`-for-space token the command must read back as the chosen
    /// surface. Names it can't carry reopen the dialog.
    #[test]
    fn surf_profile_dialog_refuses_names_that_would_read_another() {
        let mut d = surf_dialog(&["Old Ground", "Old_Ground"]);
        assert!(matches!(surf_submit(&mut d, 0, 0, "0", ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("another surface"), "{:?}", d.error);

        let mut d = SurfProfileDialog::new(vec!["A=B".into()], vec!["EG".into()], vec![]);
        assert!(matches!(surf_submit(&mut d, 0, 0, "0", ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("can't carry this alignment's name"), "{:?}", d.error);
    }

    /// OK dispatches the typed form, defaults left out, spaces as the
    /// typed form reads them; the line reads back to the same values.
    #[test]
    fn surf_profile_dialog_ok() {
        let cases = [
            (&["EG"][..], (0, 0, "0", ""), "RD_PROFILESURF Main Road"),
            (&["EG"][..], (1, 0, " 0.0 ", "  "), "RD_PROFILESURF B"),
            (&["EG", "Old Ground"][..], (0, 0, "0", ""), "RD_PROFILESURF SURF=EG Main Road"),
            (&["EG", "Old Ground"][..], (1, 1, "-2.5", " My  Ground  L "), "RD_PROFILESURF SURF=Old_Ground OFFSET=-2.5 NAME=My_Ground_L B"),
            (&["EG"][..], (0, 0, "5", "x=y"), "RD_PROFILESURF OFFSET=5 NAME=x=y Main Road"),
        ];
        for (surfaces, (a, s, o, n), want) in cases {
            let mut d = surf_dialog(surfaces);
            // A blank name on Main Road with EG is its 'EG' (the blank name's
            // default): asked first, then Replace (batch 9).
            let mut step = surf_submit(&mut d, a, s, o, n);
            assert_eq!(d.confirm.is_some(), ["RD_PROFILESURF Main Road", "RD_PROFILESURF SURF=EG Main Road"].contains(&want), "{want}");
            if d.confirm.is_some() {
                step = d.on_dialog_response(DialogResponse::Submitted(Default::default()));
            }
            let CommandStep::Dispatch(line) = step else { panic!("{want}") };
            assert_eq!(line.replacen("RD_PROFILESURF VIEW=OFF", "RD_PROFILESURF", 1), want);
            assert!(d.modal_dialog().is_none(), "closed after OK");
            assert!(matches!(d.on_enter(), CommandStep::Done));
        }
        // The names with spaces reach the command as it reads them.
        let mut d = surf_dialog(&["EG", "Old Ground"]);
        let CommandStep::Dispatch(line) = surf_submit(&mut d, 0, 1, "3", "Old Ground R3 b") else { panic!() };
        let (opts, hex, alignment) = split_args(line.strip_prefix("RD_PROFILESURF").unwrap());
        assert!(hex.is_none());
        assert_eq!(alignment, "Main Road");
        // SURF= and NAME= go as the dialog writes them; the command's
        // find_named reads SURF= and NAME= is a new name (its `_` a space).
        let get = |k: &str| opts.iter().find(|(o, _)| o == k).map(|(_, v)| v.clone());
        assert_eq!((get("SURF").as_deref(), get("NAME").as_deref()), (Some("Old_Ground"), Some("Old_Ground_R3_b")));
        assert_eq!(surf_offset(&get("OFFSET").unwrap()), Ok(3.0));
    }

    /// Batch 9 (B20): no list of the project's profiles. A name the chosen
    /// alignment already has (typed, or the blank name's default; case
    /// ignored) is asked about after Create: Cancel goes back to the
    /// values, Replace dispatches, or goes on to the view's corner when
    /// the view is ticked. No dialog follows that pick.
    #[test]
    fn surf_profile_dialog_asks_before_it_replaces() {
        let def = surf_dialog(&["EG"]).modal_dialog().unwrap();
        assert_eq!(view_info(&def), ["The ground along the alignment, as a profile that follows the surface."]);
        // 'EG' is a profile of Main Road, 'FG' of B.
        for (align, name, shown) in [(0, "eg", "EG"), (0, "", "EG"), (1, "FG", "FG")] {
            let mut d = surf_dialog(&["EG"]);
            assert!(matches!(surf_submit(&mut d, align, 0, "0", name), CommandStep::NeedPoint), "{name}");
            let def = d.modal_dialog().expect("the confirm");
            assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Ground Profile from Surface", "Replace"));
            assert_eq!(view_info(&def), [format!("Replaces the existing profile '{shown}' on '{}'.", d.aligns[align])]);
            assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::NeedPoint), "back to the values");
            assert_eq!(d.modal_dialog().unwrap().submit_label, "Create");
            assert!(matches!(surf_submit(&mut d, align, 0, "0", name), CommandStep::NeedPoint));
            let CommandStep::Dispatch(line) = d.on_dialog_response(DialogResponse::Submitted(Default::default())) else { panic!("{name}") };
            assert!(line.starts_with("RD_PROFILESURF") && line.ends_with(&d.aligns[align]), "{line}");
            assert!(d.modal_dialog().is_none());
        }
        // Not asked: a new name, the other alignment's name, an offset
        // that makes the blank name another one.
        for (align, offset, name) in [(0, "0", "New"), (0, "0", "FG"), (1, "0", "EG R5"), (0, "5", "")] {
            let mut d = surf_dialog(&["EG"]);
            assert!(matches!(surf_submit(&mut d, align, 0, offset, name), CommandStep::Dispatch(_)), "{align} {offset} {name}");
        }
        // Not asked either (B, batch 9 review): the profile is this same
        // sample already, so Create only refreshes it. Another surface, or
        // another offset under the same name, is asked about.
        let sampled = |surfaces: &[&str]| surf_dialog(surfaces).with_samples(vec![("EG".into(), "Main Road".into(), "eg".into(), 0.0)]);
        for name in ["EG", ""] {
            assert!(matches!(surf_submit(&mut sampled(&["EG"]), 0, 0, "0", name), CommandStep::Dispatch(_)), "{name}");
        }
        let mut d = sampled(&["EG", "Old Ground"]);
        assert!(matches!(surf_submit(&mut d, 0, 1, "0", "EG"), CommandStep::NeedPoint) && d.confirm.is_some(), "another surface");
        let mut d = sampled(&["EG"]);
        assert!(matches!(surf_submit(&mut d, 0, 0, "5", "EG"), CommandStep::NeedPoint) && d.confirm.is_some(), "another offset");
        // With the view ticked, Replace goes on to the corner, and the
        // corner dispatches: nothing opens after the pick.
        let mut d = surf_dialog(&["EG"]);
        let mut v = std::collections::HashMap::from([
            ("alignment".to_string(), DialogValue::Choice { index: 0, text: "Main Road".into() }),
            ("surface".to_string(), DialogValue::Choice { index: 0, text: "EG".into() }),
            ("offset".to_string(), DialogValue::Text("0".into())),
            ("name".to_string(), DialogValue::Text("EG".into())),
        ]);
        v.insert("view".to_string(), DialogValue::Bool(true));
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
        assert_eq!(d.modal_dialog().unwrap().submit_label, "Replace");
        assert!(d.picking.is_none(), "no corner pick while it asks");
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(Default::default())), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none() && d.prompt().contains("Pick the lower-left corner"), "{}", d.prompt());
        assert!(matches!(d.on_point([1.0, 2.0, 0.0]), CommandStep::Dispatch(_)));
        assert!(d.modal_dialog().is_none());
    }

    #[test]
    fn surf_profile_dialog_bad_and_cancel() {
        for o in ["abc", "", "inf", "1,5"] {
            let mut d = surf_dialog(&["EG", "Old Ground"]);
            assert!(matches!(surf_submit(&mut d, 1, 1, o, "Mine"), CommandStep::NeedPoint), "{o}");
            assert!(d.error.as_deref().unwrap().contains("needs a number"));
            assert!(d.prompt().contains("Fix the values"));
            let def = d.modal_dialog().expect("reopened");
            assert!(view_info(&def).iter().any(|t| t.starts_with("Not created: OFFSET=")));
            assert_eq!((d.align, d.surf, d.offset.as_str(), d.name.as_str()), (1, 1, o, "Mine"), "kept");
            assert!(matches!(d.on_point([0.0; 3]), CommandStep::NeedPoint), "no dispatch while open");
        }
        let mut d = surf_dialog(&["EG"]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    // --- RD_PROFILEPROJECT dialog ---

    /// Views (one named with a real `_`), alignments (one with `_`),
    /// profiles (one with `_`, one on two alignments), points 1-5 and
    /// groups (one with `_`).
    fn proj_dialog() -> ProjectDialog {
        use civil_engine::points::{CogoPoint, PointGroup, PointStore};
        let pt = |number| CogoPoint { number, name: None, northing: 0.0, easting: 0.0, elevation: Some(100.0), desc: "TP".into(), layer: None };
        let group = |name: &str| PointGroup { name: name.into(), points: vec![1, 2], ..Default::default() };
        let store = PointStore { points: (1..=5).map(pt).collect(), groups: vec![group("Curb Line"), group("Odd_Grp")], ..Default::default() };
        let views = vec![("V 1".into(), "Main Road".into(), 2, 1, 0), ("Odd_View".into(), "Ramp".into(), 0, 0, 3)];
        let aligns = ["Main Road", "Ramp", "Cross A", "Side_St"].map(String::from).to_vec();
        let profiles = [("Ramp", "FG Line"), ("Cross A", "FG Line"), ("Cross A", "EG"), ("Ramp", "Lane_1")].map(|(a, f)| (a.to_string(), f.to_string())).to_vec();
        ProjectDialog::new(views, aligns, profiles, store)
    }

    fn proj_index(d: &ProjectDialog, profile: &str) -> usize {
        if profile.is_empty() { 0 } else { 1 + d.names.iter().position(|n| n == profile).unwrap_or_else(|| panic!("{profile} not offered")) }
    }

    fn proj_submit(d: &mut ProjectDialog, view: usize, what: ProjectWhat, value: &str, profile: &str) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        v.insert("view".to_string(), DialogValue::Choice { index: view, text: String::new() });
        let w = ProjectWhat::ALL.iter().position(|m| *m == what).unwrap();
        v.insert("what".to_string(), DialogValue::Choice { index: w, text: what.label().into() });
        v.insert("value".to_string(), DialogValue::Text(value.into()));
        let p = proj_index(d, profile);
        v.insert("profile".to_string(), DialogValue::Choice { index: p, text: profile.into() });
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// The dialog's controls: (view index, view labels, what index, value,
    /// profile index, profile labels).
    fn proj_shown(def: &DialogDef) -> (usize, Vec<String>, usize, String, usize, Vec<String>) {
        let controls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let choice = |want: &str| controls.iter().find_map(|c| match c {
            DialogControl::Choice { id, default_index, options, .. } if id == want => Some((*default_index, options.clone())),
            _ => None,
        }).unwrap();
        let value = controls.iter().find_map(|c| match c {
            DialogControl::Text { id, default, .. } if id == "value" => Some(default.clone()),
            _ => None,
        }).unwrap();
        let ((v, vl), (w, _), (p, pl)) = (choice("view"), choice("what"), choice("profile"));
        (v, vl, w, value, p, pl)
    }

    /// Views labelled with their alignment, Pick objects first, no value, no
    /// profile; profiles offered once each. From a project: its views and
    /// what they hold.
    #[test]
    fn project_dialog_fill() {
        let d = proj_dialog();
        let (v, views, w, value, p, profiles) = proj_shown(&d.modal_dialog().expect("open"));
        assert_eq!((v, w, value.as_str(), p), (0, 0, "", 0));
        assert_eq!(views, ["V 1 (of Main Road)", "Odd_View (of Ramp)"]);
        assert_eq!(profiles, ["None", "FG Line", "EG", "Lane_1"]);
        assert_eq!(d.prompt(), "RD_PROFILEPROJECT  Project objects to profile view:");
        let p = crate::project::tests::temp_project("projdialogfill");
        let mut view = crate::pview::ProfileView::new("Main 1", "A", [0.0, 0.0]);
        view.points = vec![4, 7];
        p.save_profile_views(std::slice::from_ref(&view)).unwrap();
        let d = ProjectDialog::from_project(&p).unwrap();
        assert_eq!(d.views, [("Main 1".to_string(), "A".to_string(), 2, 0, 0)]);
        assert!(d.aligns.is_empty() && d.names.is_empty() && d.store.points.is_empty());
    }

    /// Each choice gives the typed line, which the typed form reads back as
    /// chosen. Pick objects keeps the line and takes the object pick itself,
    /// whose Enter dispatches once with OBJ=.
    #[test]
    fn project_dialog_lines() {
        let cases = [
            (ProjectWhat::Clear, "", "", "RD_PROFILEPROJECT VIEW=V_1 CLEAR"),
            (ProjectWhat::Group, " * ", "", "RD_PROFILEPROJECT VIEW=V_1 GROUP=*"),
            (ProjectWhat::Points, "1-3, 5", "", "RD_PROFILEPROJECT VIEW=V_1 POINTS=1-3,5"),
            (ProjectWhat::Points, "2 - 4,9", "", "RD_PROFILEPROJECT VIEW=V_1 POINTS=2-4,9"),
            (ProjectWhat::Group, "curb line", "", "RD_PROFILEPROJECT VIEW=V_1 GROUP=Curb_Line"),
            (ProjectWhat::Align, "ramp, Cross A, Ramp", "", "RD_PROFILEPROJECT VIEW=V_1 ALIGN=Ramp,Cross_A"),
            (ProjectWhat::Align, "Ramp,Cross A", "FG Line", "RD_PROFILEPROJECT VIEW=V_1 ALIGN=Ramp,Cross_A PROFILE=FG_Line"),
            (ProjectWhat::Align, "Cross A", "EG", "RD_PROFILEPROJECT VIEW=V_1 ALIGN=Cross_A PROFILE=EG"),
        ];
        for (what, value, profile, want) in cases {
            let mut d = proj_dialog();
            let line = dispatched(proj_submit(&mut d, 0, what, value, profile));
            assert_eq!(line, want);
            let read = project_args(line.strip_prefix("RD_PROFILEPROJECT ").unwrap()).unwrap();
            // VIEW= is read as typed; the command's find_view resolves it.
            assert_eq!(read.view, "V_1");
            assert_eq!(read.clear, what == ProjectWhat::Clear);
            assert!(read.objs.is_none() && read.hex.is_none());
            if value.trim() == "*" {
                assert_eq!(read.group.as_deref(), Some("*"), "GROUP=* takes every point, as typed");
            }
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
        }
        // Pick objects must not dispatch at OK: a Dispatch may not lead into
        // the pick, or the host's Enter would cancel it. The clicks are the
        // typed PickObjects', and their Enter dispatches them once.
        let mut d = proj_dialog();
        let step = proj_submit(&mut d, 0, ProjectWhat::Pick, "", "");
        assert!(matches!(step, CommandStep::NeedPoint), "OK must not dispatch before the pick: {step:?}");
        assert!(d.modal_dialog().is_none(), "the dialog closes at OK");
        assert!(d.needs_object_pick(), "the object pick follows OK");
        assert!(d.prompt().contains("profile view 'V 1'"), "{}", d.prompt());
        for h in [0x1Au64, 0x2B, 0x1A] {
            assert!(matches!(d.on_object_pick(Handle::from(h), [0.0; 3]), CommandStep::NeedPoint));
        }
        assert_eq!(dispatched(d.on_enter()), "RD_PROFILEPROJECT OBJ=1A,2B VIEW=V_1");
        assert!(matches!(d.on_enter(), CommandStep::Done), "one dispatch only");
        // Enter with nothing picked ends without dispatching, as the typed
        // PickObjects does.
        let mut d = proj_dialog();
        assert!(matches!(proj_submit(&mut d, 0, ProjectWhat::Pick, "", ""), CommandStep::NeedPoint));
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // The typed form is unchanged: words, OBJ= and CLEAR read as before.
        let read = project_args("Main  View OBJ=#2a,b1,2A ALIGN=Ramp CLEAR").unwrap();
        assert_eq!((read.view.as_str(), read.clear, read.objs), ("Main View", true, Some(vec!["2A".to_string(), "B1".to_string()])));
        assert_eq!(read.aligns, ["Ramp"]);
        assert!(project_args("POINTS=1 GROUP=A").is_err() && project_args("PROFILE=EG").is_err() && project_args("X=1").is_err());
    }

    /// Bad values reopen with the message and the values as given.
    #[test]
    fn project_dialog_refusals() {
        for (view, what, value, profile, msg) in [
            (0, ProjectWhat::Points, "", "", "Give the point numbers"),
            (0, ProjectWhat::Points, "1 2", "", "need a comma or -"),
            (0, ProjectWhat::Points, "x-3", "", "POINTS=x-3"),
            (0, ProjectWhat::Points, "8-9", "", "no such points"),
            (0, ProjectWhat::Group, "", "", "Give the point group"),
            (0, ProjectWhat::Group, "Nope", "", "No point group named 'Nope'"),
            (0, ProjectWhat::Align, "", "", "Give the crossing alignments"),
            (0, ProjectWhat::Align, "Ramp, Nope", "", "No alignment named 'Nope'"),
            (0, ProjectWhat::Align, "main road", "", "is the view's own alignment"),
            (0, ProjectWhat::Align, "Ramp", "EG", "Alignment 'Ramp' has no profile 'EG'"),
            (0, ProjectWhat::Points, "1", "EG", "a profile goes with crossing alignments only"),
            (0, ProjectWhat::Pick, "10-20", "", "'10-20' is not used with Pick objects"),
            (0, ProjectWhat::Clear, "1-3", "", "'1-3' is not used with Remove everything projected"),
        ] {
            let mut d = proj_dialog();
            assert!(matches!(proj_submit(&mut d, view, what, value, profile), CommandStep::NeedPoint), "{value}");
            assert!(d.error.as_deref().unwrap().contains(msg), "{value}: {:?}", d.error);
            assert!(d.prompt().contains("Fix the values"));
            let def = d.modal_dialog().expect("reopened");
            let w = ProjectWhat::ALL.iter().position(|m| *m == what).unwrap();
            let (v, _, sw, sv, sp, _) = proj_shown(&def);
            assert_eq!((v, sw, sv.as_str(), sp), (view, w, if what == ProjectWhat::Group { "" } else { value.trim() }, proj_index(&d, profile)));
            assert!(matches!(d.on_point([0.0; 3]), CommandStep::NeedPoint), "no dispatch while open");
        }
        // A name with a real `_` goes as it is when the project has it.
        for (view, what, value, profile, want) in [
            (0, ProjectWhat::Group, "Odd_Grp", "", "RD_PROFILEPROJECT VIEW=V_1 GROUP=Odd_Grp"),
            (0, ProjectWhat::Align, "Side_St", "", "RD_PROFILEPROJECT VIEW=V_1 ALIGN=Side_St"),
            (0, ProjectWhat::Align, "Ramp", "Lane_1", "RD_PROFILEPROJECT VIEW=V_1 ALIGN=Ramp PROFILE=Lane_1"),
        ] {
            let mut d = proj_dialog();
            assert_eq!(dispatched(proj_submit(&mut d, view, what, value, profile)), want);
        }
        // The object pick's target keeps a view's real `_` too.
        let mut d = proj_dialog();
        assert!(matches!(proj_submit(&mut d, 1, ProjectWhat::Pick, "", ""), CommandStep::NeedPoint));
        assert!(d.prompt().contains("profile view 'Odd_View'"), "{}", d.prompt());
        assert!(matches!(d.on_object_pick(Handle::from(0x1A), [0.0; 3]), CommandStep::NeedPoint));
        assert_eq!(dispatched(d.on_enter()), "RD_PROFILEPROJECT OBJ=1A VIEW=Odd_View");
        // Where the token would find another object, it is refused: a view
        // named Odd View beside Odd_View, and a group or alignment likewise.
        let views = vec![("Odd View".into(), "Main Road".into(), 2, 1, 0), ("Odd_View".into(), "Ramp".into(), 0, 0, 3)];
        let mut d = ProjectDialog::new(views, vec!["Main Road".into()], Vec::new(), civil_engine::points::PointStore::default());
        assert!(matches!(proj_submit(&mut d, 0, ProjectWhat::Pick, "", ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("would read other values"), "{:?}", d.error);
        let mut d = proj_dialog();
        d.store.groups.push(civil_engine::points::PointGroup { name: "Odd Grp".into(), ..Default::default() });
        assert!(matches!(proj_submit(&mut d, 0, ProjectWhat::Group, "Odd Grp", ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("would read other values"), "{:?}", d.error);
        let mut d = proj_dialog();
        d.aligns.push("Side St".into());
        assert!(matches!(proj_submit(&mut d, 0, ProjectWhat::Align, "Side St", ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("would read other values"), "{:?}", d.error);
    }

    /// Cancel dispatches nothing and closes.
    #[test]
    fn project_dialog_cancel() {
        let mut d = proj_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn design_dialog() -> DesignDialog {
        use civil_engine::points::{CogoPoint, PointGroup, PointStore};
        let pt = |number| CogoPoint { number, name: None, northing: 0.0, easting: 0.0, elevation: Some(100.0), desc: "CB".into(), layer: None };
        let group = |name: &str| PointGroup { name: name.into(), points: vec![1, 2], ..Default::default() };
        let store = PointStore { points: (1..=5).map(pt).collect(), groups: vec![group("Catch Basins"), group("Odd_Grp")], ..Default::default() };
        let aligns = ["Main Road", "Ramp", "Side_St"].map(String::from).to_vec();
        let f = |a: &str, n: &str, surface: bool, designer: bool| DesignProfile { alignment: a.into(), name: n.into(), surface, designer };
        let profiles = vec![
            f("Main Road", "EG", true, false),
            f("Main Road", "Ground 2", true, false),
            f("Main Road", "Back Walk", false, false),
            f("Main Road", "Design", false, true),
            f("Main Road", "FG", false, false),
            f("Main Road", "Lane_1", true, false),
            f("Ramp", "BOW", false, false),
            f("Ramp", "Ramp EG", true, false),
            f("Side_St", "EG", true, false),
        ];
        DesignDialog::new(aligns, profiles, store)
    }

    /// One submit: (alignment, EG name or "", NAME, catch basins, value,
    /// BOW name or "", rolled, walk).
    #[allow(clippy::too_many_arguments)]
    fn design_submit(d: &mut DesignDialog, align: usize, eg: &str, name: &str, cbs: CbMode, value: &str, bow: &str, rolled: bool, walk: &str) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        let choice = |index: usize| DialogValue::Choice { index, text: String::new() };
        // As the host does it: the alignment chosen in the open dialog
        // first (the two profile lists then hold its profiles), then OK.
        if align != d.align {
            let typed = [("name", DialogValue::Text(name.into()))];
            let _ = d.on_dialog_action(super::super::dialog_rules::choice_event("align", align, &typed));
        }
        v.insert("align".to_string(), choice(align));
        v.insert("eg".to_string(), choice(design_index(&d.egs, eg)));
        v.insert("name".to_string(), DialogValue::Text(name.into()));
        v.insert("cb".to_string(), choice(CbMode::ALL.iter().position(|m| *m == cbs).unwrap()));
        v.insert("value".to_string(), DialogValue::Text(value.into()));
        v.insert("bow".to_string(), choice(design_index(&d.bows, bow)));
        v.insert("curb".to_string(), choice(usize::from(rolled)));
        v.insert("walk".to_string(), DialogValue::Text(walk.into()));
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn design_index(names: &[String], name: &str) -> usize {
        if name.is_empty() { 0 } else { 1 + names.iter().position(|n| n == name).unwrap_or_else(|| panic!("{name} not offered")) }
    }

    /// Choices by id as (index, options), and texts by id.
    type Shown = (std::collections::HashMap<String, (usize, Vec<String>)>, std::collections::HashMap<String, String>);

    /// The dialog's controls.
    fn design_shown(def: &DialogDef) -> Shown {
        let (mut choices, mut texts) = (std::collections::HashMap::new(), std::collections::HashMap::new());
        // Into the Options group too; a number field reads as its text.
        fn walk(c: &DialogControl, choices: &mut std::collections::HashMap<String, (usize, Vec<String>)>, texts: &mut std::collections::HashMap<String, String>) {
            match c {
                DialogControl::Choice { id, default_index, options, .. } => {
                    choices.insert(id.clone(), (*default_index, options.clone()));
                }
                DialogControl::Text { id, default, .. } => {
                    texts.insert(id.clone(), default.clone());
                }
                DialogControl::Number { id, default, .. } => {
                    texts.insert(id.clone(), default.to_string());
                }
                DialogControl::Fields { controls, .. } => controls.iter().for_each(|c| walk(c, choices, texts)),
                _ => {}
            }
        }
        for c in def.rows.iter().flat_map(|r| r.controls.iter()) {
            walk(c, &mut choices, &mut texts);
        }
        (choices, texts)
    }

    /// First alignment, Default EG, NAME Design, no catch basins, no BOW,
    /// standard curb, walk 1.5; EG offers surface profiles once each, BOW
    /// every profile once. From a project: its alignments and profiles.
    #[test]
    fn design_dialog_fill() {
        let d = design_dialog();
        let def = d.modal_dialog().expect("open");
        let (c, t) = design_shown(&def);
        assert_eq!(c["align"], (0, ["Main Road", "Ramp", "Side_St"].map(String::from).to_vec()));
        assert_eq!(c["eg"].0, 0);
        // The two profile lists hold the chosen alignment's profiles (hunt
        // 4: Ramp's were offered on Main Road, and refused).
        assert_eq!(c["eg"].1[1..], ["EG", "Ground 2", "Lane_1"]);
        assert_eq!(c["bow"].1, ["None", "EG", "Ground 2", "Back Walk", "Design", "FG", "Lane_1"]);
        let mut ramp = design_dialog();
        let mut held = super::super::dialog_rules::untouched(&def);
        held.insert("eg".into(), DialogValue::Choice { index: 1, text: "EG".into() });
        held.insert("bow".into(), DialogValue::Choice { index: 3, text: "Back Walk".into() });
        let event = ocs_plugin_api::dialog::DialogEvent { control_id: "align".into(), action: "change".into(), value: Some(DialogValue::Choice { index: 1, text: "Ramp".into() }), current_values: held.clone() };
        let ocs_plugin_api::dialog::DialogActionResponse::ReplaceDialog(shown) = ramp.on_dialog_action(event) else { panic!("the lists follow the alignment") };
        let (c2, t2) = design_shown(&shown);
        assert_eq!((c2["eg"].clone(), c2["bow"].clone()), ((0, ["Default (the alignment's first surface profile)", "Ramp EG"].map(String::from).to_vec()), (0, ["None", "BOW", "Ramp EG"].map(String::from).to_vec())), "Ramp has no EG and no Back Walk: Default, None");
        assert_eq!(t2["name"], "Ramp - FG 1");
        // A profile of the same name on the new alignment stays chosen.
        let event = ocs_plugin_api::dialog::DialogEvent { control_id: "align".into(), action: "change".into(), value: Some(DialogValue::Choice { index: 2, text: "Side_St".into() }), current_values: held };
        let ocs_plugin_api::dialog::DialogActionResponse::ReplaceDialog(shown) = design_dialog().on_dialog_action(event) else { panic!() };
        assert_eq!(design_shown(&shown).0["eg"], (1, ["Default (the alignment's first surface profile)", "EG"].map(String::from).to_vec()));
        assert_eq!((c["cb"].0, c["bow"].0, c["curb"].0), (0, 0, 0));
        // NAME: the first alignment's next `<alignment> - FG n`.
        assert_eq!((t["name"].as_str(), t["value"].as_str(), t["walk"].as_str()), ("Main Road - FG 1", "", "1.5"));
        // Left at the suggestion, it follows a change of alignment (the
        // dialog reopens for a look); an edited name stays.
        let mut d = design_dialog();
        let mut answer = super::super::dialog_rules::untouched(&def);
        answer.insert("align".into(), DialogValue::Choice { index: 1, text: "Ramp".into() });
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(answer)), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("The name now suggests 'Ramp - FG 1'"), "{:?}", d.error);
        assert_eq!(d.name, "Ramp - FG 1");
        let mut d = design_dialog();
        d.profiles.push(DesignProfile { alignment: "Main Road".into(), name: "main road - fg 1".into(), surface: false, designer: true });
        assert_eq!(DesignDialog::suggest(&d.aligns, &d.profiles, 0), "Main Road - FG 2");
        let info = def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
            DialogControl::InfoText { text, .. } if text.contains("groups:") => Some(text.clone()),
            _ => None,
        }).unwrap();
        assert!(info.contains("groups: Catch Basins, Odd_Grp"), "{info}");
        assert_eq!(d.prompt(), "RD_PROFILEDESIGN  Design Profile:");
        use civil_engine::profile::{ProfileData, Pvi, Source};
        let p = crate::project::tests::temp_project("designdialogfill");
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 400.0), None)];
        p.save_alignment(&AlignmentData { name: Some("A".into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let pr = |name: &str, source, desc: Option<&str>| ProfileData { name: name.into(), alignment: "A".into(), desc: desc.map(String::from), source, pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(400.0, 101.0)], gaps: vec![], offset_of: None, superimposed_of: None };
        p.save_profile(&pr("EG", Source::Surface { surface: "S".into(), offset: 0.0 }, None)).unwrap();
        p.save_profile(&pr("Design", Source::Layout, Some("Profile Designer from EG"))).unwrap();
        let d = DesignDialog::from_project(&p).unwrap();
        assert_eq!(d.aligns, ["A"]);
        assert_eq!(d.profiles, [
            DesignProfile { alignment: "A".into(), name: "Design".into(), surface: false, designer: true },
            DesignProfile { alignment: "A".into(), name: "EG".into(), surface: true, designer: false },
        ]);
        assert!(d.store.points.is_empty());
        let _ = std::fs::remove_dir_all(&p.dir);
    }

    /// The spacing field writes SPACING= only when it is not the default.
    #[test]
    fn design_dialog_spacing() {
        let mut d = design_dialog();
        let mut v = std::collections::HashMap::new();
        v.insert("align".to_string(), DialogValue::Choice { index: 0, text: String::new() });
        v.insert("name".to_string(), DialogValue::Text("Design".into()));
        v.insert("spacing".to_string(), DialogValue::Text("2".into()));
        assert_eq!(dispatched(d.on_dialog_response(DialogResponse::Submitted(v.clone()))), "RD_PROFILEDESIGN Main_Road NAME=Design SPACING=2");
        // The default 5 m is not written; 0 is.
        let mut d = design_dialog();
        v.insert("spacing".to_string(), DialogValue::Text("5".into()));
        assert_eq!(dispatched(d.on_dialog_response(DialogResponse::Submitted(v.clone()))), "RD_PROFILEDESIGN Main_Road NAME=Design");
        let mut d = design_dialog();
        v.insert("spacing".to_string(), DialogValue::Text("0".into()));
        assert_eq!(dispatched(d.on_dialog_response(DialogResponse::Submitted(v.clone()))), "RD_PROFILEDESIGN Main_Road NAME=Design SPACING=0");
        // A bad value keeps the dialog open.
        let mut d = design_dialog();
        v.insert("spacing".to_string(), DialogValue::Text("-1".into()));
        assert!(!matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::Dispatch(_)));
        assert_eq!(design_args("Main SPACING=2.5").unwrap().spacing, Some(2.5));
        assert!(design_args("Main SPACING=x").unwrap_err().contains("SPACING=x"));
        assert!(design_args("Main SPACING=-1").is_err());
    }

    /// Each choice gives the typed line, which the typed form reads back as
    /// chosen.
    #[test]
    fn design_dialog_lines() {
        use CbMode::*;
        let cases = [
            (0, "", "Design", None, "", "", false, "1.5", "RD_PROFILEDESIGN Main_Road NAME=Design"),
            (0, "", "design", None, "", "", false, "", "RD_PROFILEDESIGN Main_Road NAME=design"),
            (0, "Ground 2", "FG 2", Numbers, "1 - 3, 5", "", false, "1.5", "RD_PROFILEDESIGN Main_Road EG=Ground_2 NAME=FG_2 CB=1-3,5"),
            (0, "Lane_1", "Design", Group, "catch basins", "", false, "1.5", "RD_PROFILEDESIGN Main_Road EG=Lane_1 NAME=Design CBGROUP=Catch_Basins"),
            (0, "", "Design", Group, " * ", "Back Walk", false, "1.5", "RD_PROFILEDESIGN Main_Road NAME=Design CBGROUP=* BOW=Back_Walk"),
            (0, "EG", "Design", None, "", "Back Walk", true, "2", "RD_PROFILEDESIGN Main_Road EG=EG NAME=Design BOW=Back_Walk CURB=ROLLED WALK=2"),
            (1, "Ramp EG", "Design", Numbers, "4", "BOW", false, "", "RD_PROFILEDESIGN Ramp EG=Ramp_EG NAME=Design CB=4 BOW=BOW"),
            // A real `_` in a chosen name goes as it is.
            (2, "", "Design", None, "", "", false, "1.5", "RD_PROFILEDESIGN Side_St NAME=Design"),
            (0, "", "Design", Group, "Odd_Grp", "", false, "1.5", "RD_PROFILEDESIGN Main_Road NAME=Design CBGROUP=Odd_Grp"),
        ];
        for (align, eg, name, cbs, value, bow, rolled, walk, want) in cases {
            let mut d = design_dialog();
            let line = dispatched(design_submit(&mut d, align, eg, name, cbs, value, bow, rolled, walk));
            assert_eq!(line, want);
            let read = design_args(line.strip_prefix("RD_PROFILEDESIGN ").unwrap()).unwrap();
            // The alignment is read as typed; the command's load resolves it.
            assert_eq!(find_named(&d.aligns, &read.alignment).map(|i| d.aligns[i].as_str()), Some(d.aligns[align].as_str()));
            assert_eq!(read.name.as_deref(), Some(name));
            assert!(read.hex.is_none());
            assert_eq!(read.curb, rolled.then_some(0.075));
            if value.trim() == "*" {
                assert_eq!(read.group.as_deref(), Some("*"), "CBGROUP=* takes every point, as typed");
            }
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
        }
        // The typed form is unchanged.
        let read = design_args("Main_Road EG=Lane_1 NAME=New_FG CB=1-3 BOW=BW CURB=rolled WALK=2").unwrap();
        assert_eq!((read.alignment.as_str(), read.eg.as_deref(), read.name.as_deref(), read.bow.as_deref()), ("Main_Road", Some("Lane_1"), Some("New FG"), Some("BW")));
        assert_eq!((read.cb, read.curb, read.walk), (Some(vec![1, 2, 3]), Some(0.075), Some(2.0)));
        assert_eq!(design_args("#2A").unwrap().hex.as_deref(), Some("2A"));
        for bad in ["CB=1 CBGROUP=A", "CURB=1", "WALK=-1", "WALK=2", "CURB=STANDARD", "X=1"] {
            assert!(design_args(bad).is_err(), "{bad}");
        }
    }

    /// Bad values reopen with the message and the values as given.
    #[test]
    fn design_dialog_refusals() {
        use CbMode::*;
        for (align, eg, name, cbs, value, bow, rolled, walk, msg) in [
            (0, "", "Design", Numbers, "", "", false, "1.5", "Give the catch basins' point numbers"),
            (0, "", "Design", Numbers, "1 2", "", false, "1.5", "need a comma or -"),
            (0, "", "Design", Numbers, "x-3", "", false, "1.5", "CB=x-3"),
            (0, "", "Design", Numbers, "8-9", "", false, "1.5", "no such points"),
            (0, "", "Design", Group, "", "", false, "1.5", "Give the catch basins' point group"),
            (0, "", "Design", Group, "Nope", "", false, "1.5", "No point group named 'Nope'"),
            (0, "", "Design", None, "1-3", "", false, "1.5", "'1-3' is not used with no catch basins"),
            (0, "", "Design", None, "", "Back Walk", false, "-2", "WALK=-2: needs a width"),
            (0, "", "Design", None, "", "Back Walk", false, "-1", "WALK=-1"),
            (0, "", "Design", None, "", "", false, "-3", "WALK=-3"),
            (0, "", "Design", None, "", "", true, "1.5", "goes with a back-of-walk profile"),
            (0, "", "Design", None, "", "", false, "2", "goes with a back-of-walk profile"),
            (0, "", "", None, "", "", false, "1.5", "Give the new profile's name"),
            (0, "", "New_FG", None, "", "", false, "1.5", "can't carry this name"),
            (0, "", "New  FG", None, "", "", false, "1.5", "can't carry this name"),
            (0, "", "eg", None, "", "", false, "1.5", "needs a name of its own"),
            (0, "", "Back Walk", None, "", "Back Walk", false, "1.5", "needs a name of its own"),
            (0, "", "fg", None, "", "", false, "1.5", "already has a profile 'FG' the designer didn't make"),
            (1, "", "Design", None, "", "", false, "1.5", "'Ramp' has no surface profile"),
        ] {
            let mut d = design_dialog();
            if align == 1 {
                // Ramp with no surface profile: Default has nothing to take.
                d.profiles.retain(|f| f.name != "Ramp EG");
            }
            assert!(matches!(design_submit(&mut d, align, eg, name, cbs, value, bow, rolled, walk), CommandStep::NeedPoint), "{msg}");
            assert!(d.error.as_deref().unwrap().contains(msg), "{msg}: {:?}", d.error);
            assert!(d.prompt().contains("Fix the values"));
            let (c, t) = design_shown(&d.modal_dialog().expect("reopened"));
            assert_eq!((c["align"].0, c["eg"].0, c["cb"].0, c["bow"].0, c["curb"].0), (align, design_index(&d.egs, eg), CbMode::ALL.iter().position(|m| *m == cbs).unwrap(), design_index(&d.bows, bow), usize::from(rolled)));
            assert_eq!((t["name"].as_str(), t["value"].as_str(), t["walk"].as_str()), (name.trim(), if cbs == CbMode::Group { "" } else { value.trim() }, walk.trim()), "a group is shown in its list, not in the numbers box");
            assert!(matches!(d.on_point([0.0; 3]), CommandStep::NeedPoint), "no dispatch while open");
        }
        // Where a chosen token would read another object, it is refused: a
        // group Odd Grp beside Odd_Grp.
        let mut d = design_dialog();
        d.store.groups.push(civil_engine::points::PointGroup { name: "Odd Grp".into(), ..Default::default() });
        assert!(matches!(design_submit(&mut d, 0, "", "Design", Group, "Odd Grp", "", false, "1.5"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("would read other values"), "{:?}", d.error);
    }

    /// Cancel dispatches nothing and closes.
    #[test]
    fn design_dialog_cancel() {
        let mut d = design_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    // --- RD_PROFLABELS dialog ---

    fn labels_values(g: bool, c: bool, b: bool, h: bool, r: bool) -> std::collections::HashMap<String, DialogValue> {
        [("grades", g), ("curves", c), ("bvcevc", b), ("highlow", h), ("restore", r)].into_iter().map(|(k, v)| (k.to_string(), DialogValue::Bool(v))).collect()
    }

    /// The boxes come from the saved set; Restore defaults starts off.
    #[test]
    fn labels_dialog_fill() {
        use crate::plabel::ProfileLabelSet;
        let d = LabelsDialog::new(ProfileLabelSet { grades: true, curves: false, bvc_evc: true, high_low: false });
        let def = d.modal_dialog().expect("open");
        let boxes: std::collections::HashMap<String, bool> = def.rows.iter().flat_map(|r| r.controls.iter()).filter_map(|c| match c {
            DialogControl::Checkbox { id, default, .. } => Some((id.clone(), *default)),
            _ => None,
        }).collect();
        assert_eq!(boxes.len(), 5);
        assert_eq!((boxes["grades"], boxes["curves"], boxes["bvcevc"], boxes["highlow"], boxes["restore"]), (true, false, true, false, false));
        assert_eq!(d.prompt(), "RD_PROFLABELS  Profile labels:");
    }

    /// Only what changed goes on the line, which the typed form reads back
    /// as chosen; Restore defaults sends DEFAULT whatever the boxes say.
    #[test]
    fn labels_dialog_lines() {
        use crate::plabel::ProfileLabelSet;
        let all = ProfileLabelSet::default();
        let mut d = LabelsDialog::new(all);
        assert_eq!(dispatched(d.on_dialog_response(DialogResponse::Submitted(labels_values(true, false, true, true, false)))), "RD_PROFLABELS CURVES=OFF");
        assert!(d.modal_dialog().is_none());
        let mut d = LabelsDialog::new(all);
        assert_eq!(dispatched(d.on_dialog_response(DialogResponse::Submitted(labels_values(false, true, false, false, false)))), "RD_PROFLABELS GRADES=OFF BVCEVC=OFF HIGHLOW=OFF");
        let saved = ProfileLabelSet { grades: false, curves: true, bvc_evc: false, high_low: true };
        let mut d = LabelsDialog::new(saved);
        assert_eq!(dispatched(d.on_dialog_response(DialogResponse::Submitted(labels_values(true, true, false, false, false)))), "RD_PROFLABELS GRADES=ON HIGHLOW=OFF");
        let mut d = LabelsDialog::new(saved);
        assert_eq!(dispatched(d.on_dialog_response(DialogResponse::Submitted(labels_values(false, false, false, false, true)))), "RD_PROFLABELS DEFAULT");
        assert_eq!(label_args(" DEFAULT", saved).unwrap(), all);
        assert_eq!(label_args("GRADES=ON HIGHLOW=OFF", saved).unwrap(), ProfileLabelSet { grades: true, curves: true, bvc_evc: false, high_low: false });
        assert_eq!(label_args("*", saved).unwrap(), saved);
    }

    /// Nothing changed (boxes as saved, or Restore defaults on the default
    /// set) reopens saying so and dispatches nothing; the values are kept.
    #[test]
    fn labels_dialog_no_change() {
        use crate::plabel::ProfileLabelSet;
        let saved = ProfileLabelSet { grades: true, curves: false, bvc_evc: true, high_low: true };
        let mut d = LabelsDialog::new(saved);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(labels_values(true, false, true, true, false))), CommandStep::NeedPoint));
        assert!(d.prompt().contains("nothing changed"), "{}", d.prompt());
        let def = d.modal_dialog().expect("reopens");
        assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied: nothing changed"))));
        assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
        let mut d = LabelsDialog::new(ProfileLabelSet::default());
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(labels_values(false, false, true, true, true))), CommandStep::NeedPoint));
        assert!(d.restore && !d.set.grades, "values as given are kept");
        // Then a real change goes through.
        assert_eq!(dispatched(d.on_dialog_response(DialogResponse::Submitted(labels_values(false, true, true, true, false)))), "RD_PROFLABELS GRADES=OFF");
    }

    /// Cancel dispatches nothing and closes.
    #[test]
    fn labels_dialog_cancel() {
        let mut d = LabelsDialog::new(crate::plabel::ProfileLabelSet::default());
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    // --- RD_PROFCHECK dialog ---

    fn check_values(profile: usize, max: &str) -> std::collections::HashMap<String, DialogValue> {
        [
            ("profile".to_string(), DialogValue::Choice { index: profile, text: String::new() }),
            ("maxgrade".to_string(), DialogValue::Text(max.into())),
        ]
        .into_iter()
        .collect()
    }

    /// Design profiles (the same name on two alignments, one with spaces), a
    /// surface profile of that name too, and names the line can't carry.
    fn check_list() -> Vec<(String, String, bool)> {
        [("Main St", "FG", true), ("Side", "FG", true), ("Side", "Top Of Curb", true), ("Main St", "EG", false), ("Main St", "A=B", true), ("Odd_Al", "FG", true)]
            .into_iter()
            .map(|(a, n, d)| (a.to_string(), n.to_string(), d))
            .collect()
    }

    fn choice_options(d: &CheckDialog) -> (Vec<String>, usize, String) {
        let def = d.modal_dialog().expect("open");
        let mut out = (Vec::new(), 99, String::new());
        for c in def.rows.iter().flat_map(|r| r.controls.iter()) {
            match c {
                DialogControl::Choice { id, options, default_index, .. } if id == "profile" => (out.0, out.1) = (options.clone(), *default_index),
                DialogControl::Text { id, default, .. } if id == "maxgrade" => out.2 = default.clone(),
                _ => {}
            }
        }
        out
    }

    /// The Choice lists the design profiles and None; MAXGRADE comes from
    /// the saved criteria (blank when off). No profiles: only None.
    #[test]
    fn check_dialog_fill() {
        let d = CheckDialog::new(check_list(), Some(6.5));
        let (opts, idx, max) = choice_options(&d);
        assert_eq!(opts, ["FG (Main St)", "FG (Side)", "Top Of Curb (Side)", "A=B (Main St)", "FG (Odd_Al)", "None: only save the setting"]);
        assert_eq!((idx, max.as_str()), (0, "6.5"));
        assert_eq!(d.prompt(), "RD_PROFCHECK  Profile check:");
        let d = CheckDialog::new(Vec::new(), None);
        let (opts, idx, max) = choice_options(&d);
        assert_eq!((opts, idx, max.as_str()), (vec!["None: only save the setting".to_string()], 0, ""));
    }

    /// The line names the profile (ALIGN= only when the name is on several
    /// alignments) and sends MAXGRADE= only when it changed; the typed
    /// form reads it back as chosen.
    #[test]
    fn check_dialog_lines() {
        let line = |saved: Option<f64>, i: usize, max: &str| {
            let mut d = CheckDialog::new(check_list(), saved);
            let l = dispatched(d.on_dialog_response(DialogResponse::Submitted(check_values(i, max))));
            assert!(d.modal_dialog().is_none());
            l
        };
        assert_eq!(line(Some(6.0), 2, "6"), "RD_PROFCHECK Top Of Curb");
        assert_eq!(line(Some(6.0), 2, "6.0"), "RD_PROFCHECK Top Of Curb");
        assert_eq!(line(Some(6.0), 0, "8"), "RD_PROFCHECK FG ALIGN=Main_St MAXGRADE=8");
        assert_eq!(line(Some(6.0), 1, ""), "RD_PROFCHECK FG ALIGN=Side MAXGRADE=-");
        // ALIGN= keeps a real `_`, which find_named reads as that alignment.
        assert_eq!(line(Some(6.0), 4, ""), "RD_PROFCHECK FG ALIGN=Odd_Al MAXGRADE=-");
        assert_eq!(line(None, 5, " 5.5 "), "RD_PROFCHECK MAXGRADE=5.5");
        assert_eq!(line(Some(4.0), 5, ""), "RD_PROFCHECK MAXGRADE=-");
        let mut d = CheckDialog::new(Vec::new(), None);
        assert_eq!(dispatched(d.on_dialog_response(DialogResponse::Submitted(check_values(0, "7")))), "RD_PROFCHECK MAXGRADE=7");
        assert_eq!(check_args("Top Of Curb MAXGRADE=-").unwrap(), CheckArgs { name: "Top Of Curb".into(), align: None, max: Some(None) });
        assert_eq!(check_args("FG ALIGN=Main_St MAXGRADE=8").unwrap(), CheckArgs { name: "FG".into(), align: Some("Main_St".into()), max: Some(Some(8.0)) });
        assert!(check_args("FG STEP=2").unwrap_err().contains("Unknown option"));
    }

    /// A bad grade, None with nothing changed, or a name the line can't
    /// carry reopens with the message and the values as given.
    #[test]
    fn check_dialog_refusals() {
        for (saved, i, max, want) in [
            (None, 0, "0", "Maximum grade 0"),
            (None, 0, "-3", "Maximum grade -3"),
            (None, 0, "abc", "Maximum grade abc"),
            (None, 0, "6 7", "Maximum grade 6 7"),
            (None, 0, "inf", "Maximum grade inf"),
            (Some(6.0), 5, "6", "nothing to do"),
            (None, 5, "", "nothing to do"),
            (None, 3, "", "can't carry this profile's name"),
        ] {
            let mut d = CheckDialog::new(check_list(), saved);
            assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(check_values(i, max))), CommandStep::NeedPoint), "{max:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{max:?}: {:?}", d.error);
            assert!(d.prompt().contains(want), "{}", d.prompt());
            let (_, idx, kept) = choice_options(&d);
            assert_eq!((idx, kept.as_str()), (i, max.trim()), "values kept");
            assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
        }
        // An alignment named Odd Al beside Odd_Al: its token reads
        // Odd_Al, so the ALIGN= would name another alignment.
        let mut list = check_list();
        list.push(("Odd Al".into(), "FG".into(), true));
        let mut d = CheckDialog::new(list, None);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(check_values(5, ""))), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("would read other values"), "{:?}", d.error);
        // No profiles, nothing changed.
        let mut d = CheckDialog::new(Vec::new(), Some(6.0));
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(check_values(0, "6"))), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("nothing to do"));
        // Then a good value goes through.
        assert_eq!(dispatched(d.on_dialog_response(DialogResponse::Submitted(check_values(0, "")))), "RD_PROFCHECK MAXGRADE=-");
    }

    /// Cancel dispatches nothing and closes.
    #[test]
    fn check_dialog_cancel() {
        let mut d = CheckDialog::new(check_list(), Some(6.0));
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    // --- RD_PVI dialog ---

    fn pvi_values(name: &str, curve: usize, value: &str) -> std::collections::HashMap<String, DialogValue> {
        [
            ("name".to_string(), DialogValue::Text(name.into())),
            ("curve".to_string(), DialogValue::Choice { index: curve, text: String::new() }),
            ("value".to_string(), DialogValue::Text(value.into())),
        ]
        .into_iter()
        .collect()
    }

    /// (name, curve index, value, info text) as the dialog shows them.
    fn pvi_shown(d: &PviDialog) -> (String, usize, String, String) {
        let def = d.modal_dialog().unwrap();
        let mut out = (String::new(), 99, String::new(), String::new());
        for c in def.rows.iter().flat_map(|r| r.controls.iter()) {
            match c {
                DialogControl::Text { id, default, .. } if id == "name" => out.0 = default.clone(),
                DialogControl::Choice { id, default_index, options, .. } if id == "curve" => {
                    assert_eq!(options.len(), 3);
                    out.1 = *default_index;
                }
                DialogControl::Text { id, default, .. } if id == "value" => out.2 = default.clone(),
                DialogControl::InfoText { text, .. } if !text.starts_with("Not applied") => out.3 = text.clone(),
                _ => {}
            }
        }
        out
    }

    /// Batch 9 (A25): the dialog is its button's name, one help line and
    /// plain labels; nothing lists the names in use.
    #[test]
    fn pvi_dialog_is_in_plain_words() {
        let taken = vec![("A".to_string(), "FG".to_string())];
        for (next, name) in [(pvi_one(), "Name"), (PviNext::Pick, "Name (blank: '<alignment> - FG n')")] {
            let def = PviDialog::new(taken.clone(), next).modal_dialog().unwrap();
            assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Design Profile by PVIs", "Next"));
            assert_eq!(view_info(&def), ["After Next, click the PVIs left to right, then Enter."]);
            let mut labels = Vec::new();
            for c in def.rows.iter().flat_map(|r| r.controls.iter()) {
                match c {
                    DialogControl::Text { label, .. } => labels.push(label.clone()),
                    DialogControl::Choice { label, options, .. } => {
                        assert_eq!(options, &["None", "Length (m)", "K value"]);
                        labels.push(label.clone());
                    }
                    _ => {}
                }
            }
            assert_eq!(labels, [name, "Vertical curves", "Length or K (one, or a list: 100,80,-)"]);
        }
    }

    /// Batch 9: a name the view's alignment already has (case ignored) is
    /// asked about after Next and before any click. Cancel goes back to
    /// the values; Replace goes on to the clicks. A name of another
    /// alignment, a new name, and a view pick to come (the alignment is
    /// not known, and no dialog may follow the pick) are not asked.
    #[test]
    fn pvi_dialog_asks_before_it_replaces() {
        let taken = || vec![("A".to_string(), "FG".to_string()), ("B".to_string(), "Other".to_string())];
        let mut d = PviDialog::new(taken(), pvi_one());
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(pvi_values("fg", 0, ""))), CommandStep::NeedPoint));
        let def = d.modal_dialog().expect("the confirm");
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Design Profile by PVIs", "Replace"));
        assert_eq!(view_info(&def), ["Replaces the existing profile 'FG' on 'A'."]);
        assert_eq!(def.rows.iter().flat_map(|r| r.controls.iter()).count(), 1, "one sentence and no field");
        assert!(!d.needs_object_pick() && d.then.is_none(), "no click is taken while it asks");
        assert!(matches!(d.on_enter(), CommandStep::NeedPoint), "Enter keeps the question");
        // Cancel: back to the values, nothing started.
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::NeedPoint));
        assert_eq!(pvi_shown(&d).0, "fg");
        assert!(d.then.is_none());
        // Next again, then Replace: the clicks, with the name on the line.
        d.on_dialog_response(DialogResponse::Submitted(pvi_values("fg", 0, "")));
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(Default::default())), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none() && d.prompt().contains("pick PVI 1"), "{}", d.prompt());
        d.on_point([0.0, 0.0, 0.0]);
        d.on_point([400.0, 4.0, 0.0]);
        assert!(dispatched(d.on_enter()).contains(" NAME=fg "));
        // A second Cancel at the values closes the command.
        let mut d = PviDialog::new(taken(), pvi_one());
        d.on_dialog_response(DialogResponse::Submitted(pvi_values("FG", 0, "")));
        d.on_dialog_response(DialogResponse::Cancelled);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        // Not asked.
        for (next, name) in [(pvi_one(), "Other"), (pvi_one(), "New"), (pvi_one(), ""), (PviNext::Pick, "FG")] {
            let mut d = PviDialog::new(taken(), next);
            d.on_dialog_response(DialogResponse::Submitted(pvi_values(name, 0, "")));
            assert!(d.modal_dialog().is_none() && d.error.is_none(), "{name}: {:?}", d.error);
        }
        // A refused value is said first; the question waits for good ones.
        let mut d = PviDialog::new(taken(), pvi_one());
        d.on_dialog_response(DialogResponse::Submitted(pvi_values("FG", 1, "")));
        assert!(d.error.is_some() && d.confirm.is_none());
    }

    /// A view and its frame, for the dialog's clicks: station 0 at x 0,
    /// elevation 100 at y 0 (datum 100, vertical exaggeration 1).
    fn pvi_one() -> PviNext {
        use civil_engine::profile::{ProfileData, Pvi, Source};
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(400.0, 0.0), None)];
        let a = Alignment::new(&AlignmentData { coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let pr = ProfileData { name: "EG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(400.0, 107.0)], gaps: vec![], offset_of: None, superimposed_of: None };
        let mut v = crate::pview::ProfileView::new("V 1", "A", [0.0, 0.0]);
        (v.vexag, v.datum) = (1.0, Some(100.0));
        let f = crate::pview::Frame::new(&a, std::slice::from_ref(&pr), &v);
        PviNext::One(Box::new((v, f, a.internal_start(), a.internal_start() + a.length)))
    }

    /// OK, then the clicks the typed form takes: (with several views) a
    /// view pick, two points, Enter. OK itself must not dispatch: the
    /// host's Enter after a Dispatch would cancel the click prompt.
    fn pvi_run(next: PviNext, name: &str, c: usize, v: &str) -> String {
        let several = matches!(next, PviNext::Pick);
        let mut d = PviDialog::new(Vec::new(), next);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(pvi_values(name, c, v))), CommandStep::NeedPoint), "OK must not dispatch");
        assert!(d.modal_dialog().is_none());
        if several {
            assert!(d.needs_object_pick());
            assert_eq!(d.prompt(), "RD_PVI  Select a profile view (its grid):");
            assert!(matches!(d.on_object_pick(Handle::from(0xA2u64), [0.0; 3]), CommandStep::NeedPoint));
        }
        assert!(!d.needs_object_pick());
        assert!(d.prompt().contains("pick PVI 1"), "{}", d.prompt());
        assert!(matches!(d.on_point([0.0, 0.0, 0.0]), CommandStep::NeedPoint));
        assert!(matches!(d.on_point([400.0, 4.0, 0.0]), CommandStep::NeedPoint));
        assert!(d.prompt().contains("pick PVI 3"), "{}", d.prompt());
        dispatched(d.on_enter())
    }

    /// NAME starts at the view's alignment's next `<alignment> - FG n`
    /// with one view, blank (the same, for the picked view) with several;
    /// no curves. The text says a name in use is replaced and lists the
    /// names.
    #[test]
    fn pvi_dialog_fill() {
        let d = PviDialog::new(vec![("Main St".into(), "FG".into()), ("Main St".into(), "EG".into())], PviNext::Pick);
        let (name, curve, value, text) = pvi_shown(&d);
        assert_eq!((name.as_str(), curve, value.as_str()), ("", 0, ""));
        assert_eq!(text, PVI_HELP, "one help line; the names in use are not listed (batch 9)");
        assert_eq!(d.prompt(), "RD_PVI  Design Profile by PVIs:");
        let (_, _, _, text) = pvi_shown(&PviDialog::new(Vec::new(), PviNext::Pick));
        assert!(!text.contains("Names in use"), "{text}");
        // One view (on "A"): its alignment's next free default, counted
        // over that alignment's profiles only, case ignored.
        assert_eq!(pvi_shown(&PviDialog::new(Vec::new(), pvi_one())).0, "A - FG 1");
        let taken = vec![("A".into(), "a - fg 1".into()), ("B".into(), "B - FG 2".into()), ("A".into(), "A - FG 3".into())];
        assert_eq!(pvi_shown(&PviDialog::new(taken, pvi_one())).0, "A - FG 2");
    }

    /// OK goes on to the clicks; Enter dispatches one line, NAME= (spaces
    /// as _) with L= or K= as typed (one value or a list), and the typed
    /// form reads it back as chosen.
    #[test]
    fn pvi_dialog_lines() {
        assert_eq!(pvi_run(pvi_one(), "FG", 0, ""), "RD_PVI PTS=0.0000:100.0000/400.0000:104.0000 NAME=FG V 1");
        assert_eq!(pvi_run(pvi_one(), " Top Of Curb ", 1, "60"), "RD_PVI PTS=0.0000:100.0000/400.0000:104.0000 NAME=Top_Of_Curb L=60 V 1");
        assert_eq!(pvi_run(PviNext::Pick, "FG", 2, " 12.5 "), "RD_PVI XYS=0:0/400:4 NAME=FG K=12.5 #A2");
        // A list: spaces around the commas are dropped for the line.
        assert_eq!(pvi_run(pvi_one(), "FG", 1, " 60, - , 30 "), "RD_PVI PTS=0.0000:100.0000/400.0000:104.0000 NAME=FG L=60,-,30 V 1");
        assert_eq!(pvi_args(" NAME=Top_Of_Curb L=60").unwrap(), PviArgs { name: Some("Top Of Curb".into()), curve: Some(PviCurves { by_k: false, values: vec![Some(60.0)] }), pts: None, xys: None });
        assert_eq!(pvi_args("V1 K=12.5").unwrap().curve, Some(PviCurves { by_k: true, values: vec![Some(12.5)] }));
        // No NAME=: the default is filled in once the view is known.
        assert_eq!(pvi_args("").unwrap().name, None);
        assert_eq!(pvi_run(pvi_one(), "", 0, ""), "RD_PVI PTS=0.0000:100.0000/400.0000:104.0000 V 1");
        assert_eq!(pvi_run(PviNext::Pick, "", 1, "40"), "RD_PVI XYS=0:0/400:4 L=40 #A2");
        assert_eq!(pvi_args("L=100,80,-").unwrap().curve, Some(PviCurves { by_k: false, values: vec![Some(100.0), Some(80.0), None] }));
        assert_eq!(pvi_args("K=12.5,0").unwrap().curve, Some(PviCurves { by_k: true, values: vec![Some(12.5), None] }));
        // A single 0 or - is no curves, as RD_ALIGNLAYOUT's 0.
        assert_eq!(pvi_args("L=0").unwrap().curve, Some(PviCurves { by_k: false, values: vec![None] }));
        assert_eq!(pvi_run(pvi_one(), "FG", 1, "0"), "RD_PVI PTS=0.0000:100.0000/400.0000:104.0000 NAME=FG L=0 V 1");
        assert!(pvi_args("L=100,x").unwrap_err().contains("'x' is not a curve length"));
        assert!(pvi_args("K=-4").unwrap_err().contains("'-4' is not a K value"));
        assert!(pvi_args("R=50").unwrap_err().contains("Unknown option"));
        // Enter at the clicks with fewer than two PVIs cancels, as typed.
        for next in [pvi_one(), PviNext::Pick] {
            let mut d = PviDialog::new(Vec::new(), next);
            assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(pvi_values("FG", 0, ""))), CommandStep::NeedPoint));
            assert!(matches!(d.on_enter(), CommandStep::Cancel));
        }
    }

    /// Each click is checked as it comes: one on the end lands on the end
    /// (the typed line's 4 decimals can round past the 1e-6 check), and
    /// one outside warns and drops that pick alone, keeping the rest.
    #[test]
    fn pick_pvis_checks_each_click() {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(400.0, 0.0), None)];
        let a = Alignment::new(&AlignmentData { coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let mut v = crate::pview::ProfileView::new("V 1", "A", [0.0, 0.0]);
        (v.vexag, v.datum) = (1.0, Some(100.0));
        let f = crate::pview::Frame::new(&a, &[], &v);
        let (s0, s1) = (a.internal_start(), a.internal_start() + a.length);
        let (end, outside, inside) = (f.xy(&v, s1, 100.0), f.xy(&v, s1 + 50.0, 100.0), f.xy(&v, 50.0, 100.0));
        let mut pk = PickPvis { view: v.clone(), frame: f, picks: Vec::new(), opts: "NAME=FG".into(), s0, s1, warn: None };
        // The exact end: kept, no warning.
        assert!(matches!(pk.on_point([end.0, end.1, 0.0]), CommandStep::NeedPoint));
        assert!(pk.warn.is_none(), "{:?}", pk.warn);
        assert_eq!(pk.picks.len(), 1);
        assert!((pk.picks[0].0 - s1).abs() < 1e-9 && (pk.picks[0].1 - 100.0).abs() < 1e-9, "{:?}", pk.picks[0]);
        // Outside: warned, dropped alone, the earlier pick stays.
        assert!(matches!(pk.on_point([outside.0, outside.1, 0.0]), CommandStep::NeedPoint));
        assert_eq!(pk.picks.len(), 1, "the outside click is dropped alone");
        assert!(pk.prompt().contains("off the alignment") && pk.prompt().contains("dropped"), "{}", pk.prompt());
        // A click inside again clears the warning and appends.
        assert!(matches!(pk.on_point([inside.0, inside.1, 0.0]), CommandStep::NeedPoint));
        assert!(pk.warn.is_none());
        assert_eq!(pk.picks.len(), 2);
        // D4: a click on the last PVI's mark takes it back, and the prompt
        // says so while there is one to take back.
        assert!(pk.prompt().contains("click the last mark again to remove it"), "{}", pk.prompt());
        assert_eq!(pk.on_cursor_move([inside.0 + 30.0, inside.1, 0.0]).len(), 2 + 4, "two grade lines and a cross per PVI");
        assert!(matches!(pk.on_point([inside.0 + 0.15, inside.1 - 0.1, 0.0]), CommandStep::NeedPoint));
        assert_eq!(pk.picks.len(), 1, "the last PVI is taken back");
        assert!(matches!(pk.on_point([inside.0, inside.1, 0.0]), CommandStep::NeedPoint));
        assert_eq!(pk.picks.len(), 2, "and picked again");
    }

    /// RD_PVIINSERT checks each click against the alignment as it comes: one
    /// off it warns and is dropped, and the picks before and after it stay
    /// (a click past the profile's own ends is on the alignment, so kept).
    #[test]
    fn pick_profile_points_drop_only_the_off_alignment_click() {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(400.0, 0.0), None)];
        let a = Alignment::new(&AlignmentData { coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let mut v = crate::pview::ProfileView::new("V 1", "A", [0.0, 0.0]);
        (v.vexag, v.datum) = (1.0, Some(100.0));
        let f = crate::pview::Frame::new(&a, &[], &v);
        let (s0, s1) = (a.internal_start(), a.internal_start() + a.length);
        let (inside, outside, after) = (f.xy(&v, 200.0, 100.0), f.xy(&v, 450.0, 100.0), f.xy(&v, 300.0, 95.0));
        let mut pk = PickProfilePoint {
            command: "RD_PVIINSERT",
            what: "the new PVI",
            view: v,
            frame: f,
            a,
            opts: "NAME=FG".into(),
            lines: Vec::new(),
            bounds: Some((s0, s1)),
            warn: None,
            marks: Vec::new(),
        };
        assert!(matches!(pk.on_point([inside.0, inside.1, 0.0]), CommandStep::NeedPoint));
        assert_eq!(pk.lines, ["RD_PVIINSERT AT=200.0000:100.0000 NAME=FG V 1"]);
        assert!(matches!(pk.on_point([outside.0, outside.1, 0.0]), CommandStep::NeedPoint));
        assert_eq!(pk.lines.len(), 1, "the off-alignment click is dropped: {:?}", pk.lines);
        assert!(pk.prompt().contains("off the alignment") && pk.prompt().contains("dropped"), "{}", pk.prompt());
        assert!(matches!(pk.on_point([after.0, after.1, 0.0]), CommandStep::NeedPoint));
        assert!(pk.warn.is_none());
        assert_eq!(pk.lines.len(), 2);
        // The kept clicks stay marked until Enter; the dropped one is not.
        assert_eq!(pk.on_cursor_move([0.0, 0.0, 0.0]).len(), 4, "a cross per kept click");
    }

    /// Each PVI between the ends gets its value from the list, in click
    /// order; one value goes on all of them; `-`/0 is no curve there; a
    /// list of another length is refused, as RD_ALIGNLAYOUT refuses `R=`.
    #[test]
    fn pvi_curve_lists_apply() {
        use civil_engine::profile::{Pvi, VCurve};
        let pvis = |n: usize| -> Vec<Pvi> { (0..n).map(|i| Pvi::new((i * 100) as f64, 100.0)).collect() };
        let len = |x: f64| Some(VCurve::Parabola { length: Some(x), k: None });
        // Four PVIs: two between the ends, each its own length (the
        // second off).
        let mut v = pvis(4);
        pvi_apply_curves(&mut v, Some(&PviCurves { by_k: false, values: vec![Some(100.0), None] })).unwrap();
        assert_eq!((v[0].curve, v[1].curve, v[2].curve, v[3].curve), (None, len(100.0), None, None));
        // One value goes on every interior PVI.
        let mut v = pvis(4);
        pvi_apply_curves(&mut v, Some(&PviCurves { by_k: false, values: vec![Some(60.0)] })).unwrap();
        assert_eq!((v[0].curve, v[1].curve, v[2].curve, v[3].curve), (None, len(60.0), len(60.0), None));
        // K lists keep their K.
        let mut v = pvis(4);
        pvi_apply_curves(&mut v, Some(&PviCurves { by_k: true, values: vec![Some(12.5), Some(20.0)] })).unwrap();
        assert_eq!(v[1].curve, Some(VCurve::Parabola { length: None, k: Some(12.5) }));
        assert_eq!(v[2].curve, Some(VCurve::Parabola { length: None, k: Some(20.0) }));
        // 0 and - are no curve; two values for two interior PVIs.
        let mut v = pvis(4);
        pvi_apply_curves(&mut v, Some(&PviCurves { by_k: false, values: vec![None, None] })).unwrap();
        assert_eq!((v[1].curve, v[2].curve), (None, None));
        // A list of another length is refused with the count, before the
        // profile is built.
        let mut v = pvis(4);
        let e = pvi_apply_curves(&mut v, Some(&PviCurves { by_k: false, values: vec![Some(60.0), Some(30.0), Some(10.0)] })).unwrap_err();
        assert!(e.contains("L= has 3 values") && e.contains("2 PVIs between the first and last"), "{e}");
        assert!(e.contains("one per interior PVI in click order"), "{e}");
        // Two PVIs have none between them: one value is fine, a list is not.
        let mut v = pvis(2);
        pvi_apply_curves(&mut v, Some(&PviCurves { by_k: false, values: vec![Some(60.0)] })).unwrap();
        assert!(pvi_apply_curves(&mut v, Some(&PviCurves { by_k: false, values: vec![Some(60.0), Some(30.0)] })).unwrap_err().contains("has 2 values but the profile has 0"));
        // Overlapping curves are still refused by Profile::build.
        let mut v = pvis(3);
        pvi_apply_curves(&mut v, Some(&PviCurves { by_k: false, values: vec![Some(250.0)] })).unwrap();
        assert!(civil_engine::profile::Profile::build(&v).is_err());
    }

    /// A bad or missing value, a value with None, a blank name or one the
    /// line can't carry reopens with the message and the values as given.
    #[test]
    fn pvi_dialog_refusals() {
        for (name, c, v, want) in [
            ("FG", 1, "", "Length: give a value"),
            ("FG", 2, "", "K value: give a value"),
            ("FG", 2, "-4", "K=-4"),
            ("FG", 1, "abc", "L=abc"),
            ("FG", 1, "6 7", "L=6 7"),
            ("FG", 1, "100,,80", "L=100,,80"),
            ("FG", 2, "inf", "K=inf"),
            ("FG", 0, "60", "choose Length or K value"),
            ("Top_Curb", 0, "", "single spaces and no _"),
            ("Top  Curb", 0, "", "single spaces and no _"),
            ("Top\tCurb", 0, "", "single spaces and no _"),
        ] {
            let mut d = PviDialog::new(Vec::new(), PviNext::Pick);
            assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(pvi_values(name, c, v))), CommandStep::NeedPoint), "{name:?} {v:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{v:?}: {:?}", d.error);
            assert!(d.prompt().contains(want), "{}", d.prompt());
            let (n, i, kept, _) = pvi_shown(&d);
            assert_eq!((n.as_str(), i, kept.as_str()), (name.trim(), c, v.trim()), "values kept");
            assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
            assert!(!d.needs_object_pick());
        }
        // Then good values go on to the clicks.
        let mut d = PviDialog::new(Vec::new(), PviNext::Pick);
        let _ = d.on_dialog_response(DialogResponse::Submitted(pvi_values("FG", 1, "")));
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(pvi_values("FG", 1, "40"))), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none() && d.needs_object_pick());
    }

    /// Cancel dispatches nothing and closes.
    #[test]
    fn pvi_dialog_cancel() {
        let mut d = PviDialog::new(Vec::new(), pvi_one());
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        assert!(matches!(d.on_point([1.0, 2.0, 0.0]), CommandStep::NeedPoint));
    }

    // --- RD_PROFRAISE dialog ---

    /// Alignments (with a real `_` in two) and their profiles: design ones
    /// with spaces, `_` and the same name on two alignments, one surface
    /// profile, and (`odd`) names the line can't carry.
    fn raise_project(tag: &str, odd: bool) -> Project {
        raise_project_with(tag, odd, &["Main Road", "Main Road_offset_5", "Ring Road", "Ring_Road"])
    }

    /// [`raise_project`] with the alignments named: a project without the
    /// `Ring_Road` twin lets a typed `Ring_Road` mean `Ring Road` (the
    /// exact name is not there to win).
    fn raise_project_with(tag: &str, odd: bool, aligns: &[&str]) -> Project {
        use civil_engine::profile::{ProfileData, Pvi, Source};
        let p = crate::project::tests::temp_project(tag);
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
        for name in aligns {
            p.save_alignment(&AlignmentData { name: Some((*name).into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        }
        let save = |name: &str, align: &str, source: Source| {
            if !aligns.contains(&align) {
                return;
            }
            let pvis = vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 101.0)];
            p.save_profile(&ProfileData { name: name.into(), alignment: align.into(), source, pvis, ..Default::default() }).unwrap();
        };
        save("Design 1", "Main Road", Source::Layout);
        save("EG", "Main Road", Source::Surface { surface: "Ground".into(), offset: 0.0 });
        save("Lane_1", "Main Road", Source::Layout);
        save("Edge", "Main Road_offset_5", Source::Layout);
        save("FG", "Ring Road", Source::Layout);
        save("FG", "Ring_Road", Source::Layout);
        if odd {
            for n in ["A=1", "#1", "Design  2"] {
                save(n, "Main Road", Source::Layout);
            }
        }
        p
    }

    fn raise_index(d: &RaiseDialog, name: &str, align: &str) -> usize {
        d.design.iter().position(|(n, a)| n == name && a == align).unwrap_or_else(|| panic!("{name} ({align}) not listed"))
    }

    fn raise_submit(d: &mut RaiseDialog, name: &str, align: &str, dz: &str, from: &str, to: &str) -> CommandStep {
        let i = raise_index(d, name, align);
        let mut v = std::collections::HashMap::new();
        v.insert("profile".to_string(), DialogValue::Choice { index: i, text: format!("{name} ({align})") });
        for (id, t) in [("dz", dz), ("from", from), ("to", to)] {
            v.insert(id.to_string(), DialogValue::Text(t.into()));
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// The dialog's controls: (profile index, labels, DZ, FROM, TO).
    fn raise_shown(def: &DialogDef) -> (usize, Vec<String>, String, String, String) {
        let controls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let text = |want: &str| controls.iter().find_map(|c| match c {
            DialogControl::Text { id, default, .. } if id == want => Some(default.clone()),
            _ => None,
        }).unwrap();
        let (i, labels) = controls.iter().find_map(|c| match c {
            DialogControl::Choice { id, default_index, options, .. } if id == "profile" => Some((*default_index, options.clone())),
            _ => None,
        }).unwrap();
        (i, labels, text("dz"), text("from"), text("to"))
    }

    /// The line read back as `prof_raise` reads it: the profile found and
    /// the options.
    fn raise_read(p: &Project, line: &str) -> ((String, String), Vec<(String, String)>) {
        let (rest, align, opts) = profile_opts(line.strip_prefix("RD_PROFRAISE").expect("RD_PROFRAISE"), &["DZ", "FROM", "TO"]).unwrap();
        let f = find_profile(p, &rest, align.as_deref()).expect("finds the profile");
        ((f.name, f.alignment), opts)
    }

    fn kv(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    /// Design profiles only, labelled with their alignment; DZ, FROM and TO
    /// blank. A project with no design profiles offers none (the command
    /// says so).
    #[test]
    fn raise_dialog_fill() {
        let p = raise_project("raisefill", false);
        let d = RaiseDialog::from_project(Project { name: p.name.clone(), dir: p.dir.clone() });
        let (i, labels, dz, from, to) = raise_shown(&d.modal_dialog().expect("open"));
        assert_eq!((i, dz.as_str(), from.as_str(), to.as_str()), (0, "", "", ""));
        let mut labels = labels;
        labels.sort();
        assert_eq!(labels, ["Design 1 (Main Road)", "Edge (Main Road_offset_5)", "FG (Ring Road)", "FG (Ring_Road)", "Lane_1 (Main Road)"]);
        assert_eq!(d.prompt(), "RD_PROFRAISE  Raise / lower profile:");
        let none = crate::project::tests::temp_project("raisenone");
        assert!(RaiseDialog::from_project(none).design.is_empty());
    }

    /// Raise and lower, whole or in a range, give the typed line with ALIGN=,
    /// which reads back as the same profile and options.
    #[test]
    fn raise_dialog_lines() {
        let p = raise_project("raiseline", false);
        let cases = [
            ("0.5", "", "", "RD_PROFRAISE Design 1 DZ=0.5 ALIGN=Main_Road", kv(&[("DZ", "0.5")])),
            ("-1.25", "", "", "RD_PROFRAISE Design 1 DZ=-1.25 ALIGN=Main_Road", kv(&[("DZ", "-1.25")])),
            (" 2 ", "0+020", "", "RD_PROFRAISE Design 1 DZ=2 FROM=0+020 ALIGN=Main_Road", kv(&[("DZ", "2"), ("FROM", "0+020")])),
            ("-0.3", "", "80", "RD_PROFRAISE Design 1 DZ=-0.3 TO=80 ALIGN=Main_Road", kv(&[("DZ", "-0.3"), ("TO", "80")])),
            ("1", "10", "0+090.5", "RD_PROFRAISE Design 1 DZ=1 FROM=10 TO=0+090.5 ALIGN=Main_Road", kv(&[("DZ", "1"), ("FROM", "10"), ("TO", "0+090.5")])),
        ];
        for (dz, from, to, want, opts) in cases {
            let mut d = RaiseDialog::from_project(Project { name: p.name.clone(), dir: p.dir.clone() });
            let line = dispatched(raise_submit(&mut d, "Design 1", "Main Road", dz, from, to));
            assert_eq!(line, want);
            assert_eq!(raise_read(&p, &line), (("Design 1".into(), "Main Road".into()), opts));
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
        }
    }

    /// Blank or bad DZ and bad stations reopen with the message and the
    /// values kept.
    #[test]
    fn raise_dialog_value_refusals() {
        let p = raise_project("raisebad", false);
        for (dz, from, to, msg) in [
            ("", "", "", "Give DZ"),
            ("abc", "", "", "DZ=abc: needs a number"),
            ("inf", "", "", "needs a number"),
            ("1 5", "", "", "DZ=1 5: give one value"),
            ("1000001", "", "", "out of range"),
            ("1", "x", "", "FROM: 'x' is not a station"),
            ("1", "", "1+0+a", "TO: '1+0+a' is not a station"),
            ("1", "0 +20", "", "FROM=0 +20: give one value"),
            ("1", "", "#3", "TO=#3: give one value"),
        ] {
            let mut d = RaiseDialog::from_project(Project { name: p.name.clone(), dir: p.dir.clone() });
            let i = raise_index(&d, "Lane_1", "Main Road");
            assert!(matches!(raise_submit(&mut d, "Lane_1", "Main Road", dz, from, to), CommandStep::NeedPoint), "{dz} {from} {to}");
            assert!(d.error.as_deref().unwrap().contains(msg), "{dz} {from} {to}: {:?}", d.error);
            assert!(d.prompt().contains("Fix the values"));
            let (j, _, sdz, sfrom, sto) = raise_shown(&d.modal_dialog().expect("reopened"));
            assert_eq!((j, sdz.as_str(), sfrom.as_str(), sto.as_str()), (i, dz.trim(), from.trim(), to.trim()));
        }
    }

    /// Names with spaces and `_` read back as themselves; an alignment name
    /// ALIGN= can't carry goes without it when the profile name alone finds
    /// it; a name that reads as an option, a pick or another profile is
    /// refused. Cancel dispatches nothing.
    #[test]
    fn raise_dialog_names_and_cancel() {
        let p = raise_project("raisenames", true);
        for (name, align, want) in [
            ("Design 1", "Main Road", "RD_PROFRAISE Design 1 DZ=1 ALIGN=Main_Road"),
            ("Lane_1", "Main Road", "RD_PROFRAISE Lane_1 DZ=1 ALIGN=Main_Road"),
            ("FG", "Ring_Road", "RD_PROFRAISE FG DZ=1 ALIGN=Ring_Road"),
            ("Edge", "Main Road_offset_5", "RD_PROFRAISE Edge DZ=1 ALIGN=Main_Road_offset_5"),
        ] {
            let mut d = RaiseDialog::from_project(Project { name: p.name.clone(), dir: p.dir.clone() });
            let line = dispatched(raise_submit(&mut d, name, align, "1", "", ""));
            assert_eq!(line, want);
            assert_eq!(raise_read(&p, &line).0, (name.to_string(), align.to_string()), "{line}");
        }
        for (name, align) in [("FG", "Ring Road"), ("A=1", "Main Road"), ("#1", "Main Road"), ("Design  2", "Main Road")] {
            let mut d = RaiseDialog::from_project(Project { name: p.name.clone(), dir: p.dir.clone() });
            let i = raise_index(&d, name, align);
            assert!(matches!(raise_submit(&mut d, name, align, "-2", "5", ""), CommandStep::NeedPoint), "{name}");
            assert!(d.error.as_deref().unwrap().starts_with("the typed line can't name"), "{name}: {:?}", d.error);
            let (j, _, dz, from, to) = raise_shown(&d.modal_dialog().expect("reopened"));
            assert_eq!((j, dz.as_str(), from.as_str(), to.as_str()), (i, "-2", "5", ""));
        }
        let mut d = RaiseDialog::from_project(Project { name: p.name.clone(), dir: p.dir.clone() });
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    // --- RD_PROFCOPY dialog ---

    fn copy_index(d: &CopyDialog, name: &str, align: &str) -> usize {
        d.profiles.iter().position(|(n, a, _)| n == name && a == align).unwrap_or_else(|| panic!("{name} ({align}) not listed"))
    }

    /// Submit (profile, alignment), NAME, FROM, TO and the target index.
    fn copy_submit(d: &mut CopyDialog, name: &str, align: &str, new: &str, from: &str, to: &str, target: usize) -> CommandStep {
        let i = copy_index(d, name, align);
        let mut v = std::collections::HashMap::new();
        v.insert("profile".to_string(), DialogValue::Choice { index: i, text: String::new() });
        v.insert("target".to_string(), DialogValue::Choice { index: target, text: String::new() });
        for (id, t) in [("name", new), ("from", from), ("to", to)] {
            v.insert(id.to_string(), DialogValue::Text(t.into()));
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// The dialog's controls: (profile index, labels, NAME, FROM, TO,
    /// target index, targets).
    fn copy_shown(def: &DialogDef) -> (usize, Vec<String>, String, String, String, usize, Vec<String>) {
        let controls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let text = |want: &str| controls.iter().find_map(|c| match c {
            DialogControl::Text { id, default, .. } if id == want => Some(default.clone()),
            _ => None,
        }).unwrap();
        let choice = |want: &str| controls.iter().find_map(|c| match c {
            DialogControl::Choice { id, default_index, options, .. } if id == want => Some((*default_index, options.clone())),
            _ => None,
        }).unwrap();
        let ((i, labels), (t, targets)) = (choice("profile"), choice("target"));
        (i, labels, text("name"), text("from"), text("to"), t, targets)
    }

    fn copy_dialog(p: &Project) -> CopyDialog {
        CopyDialog::from_project(Project { name: p.name.clone(), dir: p.dir.clone() })
    }

    /// Every profile, labelled with its alignment (surface ones marked);
    /// a free NAME suggested; FROM and TO blank; the target is the same
    /// alignment, then every alignment. No profiles: none offered.
    #[test]
    fn copy_dialog_fill() {
        let p = raise_project("copyfill", false);
        let d = copy_dialog(&p);
        let (i, labels, name, from, to, t, targets) = copy_shown(&d.modal_dialog().expect("open"));
        assert_eq!((i, from.as_str(), to.as_str(), t), (0, "", "", 0));
        assert_eq!(name, format!("{} copy", d.profiles[0].0));
        let mut sorted = labels.clone();
        sorted.sort();
        assert_eq!(sorted, ["Design 1 (Main Road)", "EG (Main Road, surface)", "Edge (Main Road_offset_5)", "FG (Ring Road)", "FG (Ring_Road)", "Lane_1 (Main Road)"]);
        assert_eq!(targets, ["Same alignment", "Main Road", "Main Road_offset_5", "Ring Road", "Ring_Road"]);
        assert_eq!(d.prompt(), "RD_PROFCOPY  Copy profile:");
        // The suggestion skips names in use on that alignment.
        assert_eq!(CopyDialog::free_name(&p, "FG", "Ring Road"), "FG copy");
        p.save_profile(&civil_engine::profile::ProfileData { name: "fg COPY".into(), alignment: "Ring Road".into(), pvis: vec![civil_engine::profile::Pvi::new(0.0, 1.0), civil_engine::profile::Pvi::new(9.0, 1.0)], ..Default::default() }).unwrap();
        assert_eq!(CopyDialog::free_name(&p, "FG", "Ring Road"), "FG copy 2");
        assert!(CopyDialog::from_project(crate::project::tests::temp_project("copynone")).profiles.is_empty());
    }

    /// Whole, in a range, onto another alignment, from a surface profile:
    /// the typed line, which reads back as the same profile, NAME and
    /// target.
    #[test]
    fn copy_dialog_lines() {
        let p = raise_project_with("copyline", false, &["Main Road", "Main Road_offset_5", "Ring Road"]);
        // Targets: 1 Main Road, 2 Main Road_offset_5, 3 Ring Road.
        let cases = [
            ("Design 1", "Main Road", "Design 2", "", "", 0, "RD_PROFCOPY Design 1 NAME=Design_2 ALIGN=Main_Road"),
            ("Design 1", "Main Road", " Part ", "0+020", "80", 1, "RD_PROFCOPY Design 1 NAME=Part FROM=0+020 TO=80 ALIGN=Main_Road"),
            ("Design 1", "Main Road", "On Ring", "", "0+050", 3, "RD_PROFCOPY Design 1 NAME=On_Ring TO=0+050 TOALIGN=Ring_Road ALIGN=Main_Road"),
            ("EG", "Main Road", "EG frozen", "", "", 0, "RD_PROFCOPY EG NAME=EG_frozen ALIGN=Main_Road"),
            ("Lane_1", "Main Road", "Lane 1 copy", "10", "", 0, "RD_PROFCOPY Lane_1 NAME=Lane_1_copy FROM=10 ALIGN=Main_Road"),
            ("FG", "Ring Road", "FG main", "", "", 1, "RD_PROFCOPY FG NAME=FG_main TOALIGN=Main_Road ALIGN=Ring_Road"),
            ("Edge", "Main Road_offset_5", "Edge 2", "", "", 0, "RD_PROFCOPY Edge NAME=Edge_2 ALIGN=Main_Road_offset_5"),
        ];
        for (name, align, new, from, to, target, want) in cases {
            let mut d = copy_dialog(&p);
            let line = dispatched(copy_submit(&mut d, name, align, new, from, to, target));
            assert_eq!(line, want);
            let (rest, a, o) = profile_opts(line.strip_prefix("RD_PROFCOPY").unwrap(), &["NAME", "FROM", "TO", "TOALIGN"]).unwrap();
            let f = find_profile(&p, &rest, a.as_deref()).expect("finds the profile");
            assert_eq!((f.name.as_str(), f.alignment.as_str()), (name, align), "{line}");
            assert_eq!(opt(&o, "NAME").unwrap().replace('_', " "), new.trim());
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
        }
    }

    /// A NAME left at the suggestion follows a change of profile or
    /// target (refilled, reopened with a message, then OK copies under the
    /// new suggestion); an edited NAME stays, and a used one onto another
    /// target is still refused. A `_` in a name is suggested as a space.
    #[test]
    fn copy_dialog_refill() {
        let p = raise_project("copyrefill", false);
        assert_eq!(CopyDialog::free_name(&p, "Lane_1", "Main Road"), "Lane 1 copy");
        // Profile changed, NAME left alone: refilled for it.
        for (name, align, want) in [("FG", "Ring_Road", "FG copy"), ("Lane_1", "Main Road", "Lane 1 copy")] {
            let mut d = copy_dialog(&p);
            if d.profiles[0].0 == name {
                continue;
            }
            let first = d.name.clone();
            assert!(matches!(copy_submit(&mut d, name, align, &first, "", "", 0), CommandStep::NeedPoint));
            assert!(d.error.as_deref().unwrap().contains(&format!("The name now suggests '{want}' for '{name}'")), "{:?}", d.error);
            let (j, _, sn, ..) = copy_shown(&d.modal_dialog().expect("reopened"));
            assert_eq!((j, sn.as_str()), (copy_index(&d, name, align), want));
            let line = dispatched(copy_submit(&mut d, name, align, want, "", "", 0));
            assert!(line.contains(&format!("NAME={}", want.replace(' ', "_"))), "{line}");
        }
        // Target changed, NAME left alone: refilled free on the target.
        p.save_profile(&civil_engine::profile::ProfileData { name: "FG copy".into(), alignment: "Main Road".into(), pvis: vec![civil_engine::profile::Pvi::new(0.0, 1.0), civil_engine::profile::Pvi::new(9.0, 1.0)], ..Default::default() }).unwrap();
        let mut d = copy_dialog(&p);
        let i = copy_index(&d, "FG", "Ring_Road");
        d.pick = i;
        d.name = CopyDialog::free_name(&p, "FG", "Ring_Road");
        d.suggested = d.name.clone();
        assert_eq!(d.name, "FG copy");
        assert!(matches!(copy_submit(&mut d, "FG", "Ring_Road", "FG copy", "", "", 1), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("The name now suggests 'FG copy 2' for 'FG' on 'Main Road'"), "{:?}", d.error);
        assert_eq!(dispatched(copy_submit(&mut d, "FG", "Ring_Road", "FG copy 2", "", "", 1)), "RD_PROFCOPY FG NAME=FG_copy_2 TOALIGN=Main_Road ALIGN=Ring_Road");
        // Edited NAME stays through a change; used on the new target: refused.
        let mut d = copy_dialog(&p);
        assert!(matches!(copy_submit(&mut d, "FG", "Ring_Road", "fg COPY", "", "", 1), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("'Main Road' already has a profile 'fg COPY'"), "{:?}", d.error);
        let (_, _, sn, _, _, t, _) = copy_shown(&d.modal_dialog().expect("reopened"));
        assert_eq!((sn.as_str(), t), ("fg COPY", 1));
        let mut d = copy_dialog(&p);
        assert_eq!(dispatched(copy_submit(&mut d, "Lane_1", "Main Road", "Mine", "", "", 0)), "RD_PROFCOPY Lane_1 NAME=Mine ALIGN=Main_Road");
    }

    /// A blank, `_` or used NAME, bad stations, a range with no length, a
    /// TOALIGN whose token would read another alignment and profile names
    /// it can't carry reopen with the message and the values kept. Cancel
    /// dispatches nothing.
    #[test]
    fn copy_dialog_refusals_and_cancel() {
        let p = raise_project("copybad", true);
        for (name, align, new, from, to, target, msg) in [
            ("Design 1", "Main Road", "", "", "", 0, "Give the copy a name"),
            ("Design 1", "Main Road", "My_copy", "", "", 0, "an underscore reads as a space"),
            ("Design 1", "Main Road", "a\tb", "", "", 0, "use plain spaces"),
            ("Design 1", "Main Road", "design 1", "", "", 0, "'Main Road' already has a profile 'design 1'"),
            ("Design 1", "Main Road", "EG", "", "", 0, "already has a profile 'EG'"),
            ("Design 1", "Main Road", "FG", "", "", 3, "'Ring Road' already has a profile 'FG'"),
            ("FG", "Ring Road", "FG", "", "", 0, "already has a profile 'FG'"),
            ("Design 1", "Main Road", "X", "x", "", 0, "FROM: 'x' is not a station"),
            ("Design 1", "Main Road", "X", "0 +20", "", 0, "FROM=0 +20: give one value"),
            ("Design 1", "Main Road", "X", "", "#3", 0, "TO=#3: give one value"),
            ("Design 1", "Main Road", "X", "50", "50", 0, "has no length"),
            ("FG", "Ring Road", "X", "", "", 0, "the typed line can't name 'FG' on 'Ring Road'"),
            ("A=1", "Main Road", "X", "", "", 0, "the typed line can't name"),
            ("#1", "Main Road", "X", "", "", 0, "the typed line can't name"),
            ("Design  2", "Main Road", "X", "", "", 0, "the typed line can't name"),
        ] {
            let mut d = copy_dialog(&p);
            let i = copy_index(&d, name, align);
            assert!(matches!(copy_submit(&mut d, name, align, new, from, to, target), CommandStep::NeedPoint), "{name} {new}");
            assert!(d.error.as_deref().unwrap().contains(msg), "{name} {new}: {:?}", d.error);
            assert!(d.prompt().contains("Fix the values"));
            let (j, _, sn, sf, st, t, _) = copy_shown(&d.modal_dialog().expect("reopened"));
            assert_eq!((j, sn.as_str(), sf.as_str(), st.as_str(), t), (i, new.trim(), from, to, target));
        }
        // A target alignment really named with a `_` goes as it is.
        let mut d = copy_dialog(&p);
        assert_eq!(dispatched(copy_submit(&mut d, "Design 1", "Main Road", "X", "", "", 4)), "RD_PROFCOPY Design 1 NAME=X TOALIGN=Ring_Road ALIGN=Main_Road");
        let mut d = copy_dialog(&p);
        assert_eq!(
            dispatched(copy_submit(&mut d, "Design 1", "Main Road", "X", "", "", 2)),
            "RD_PROFCOPY Design 1 NAME=X TOALIGN=Main_Road_offset_5 ALIGN=Main_Road"
        );
        // With Ring Road beside Ring_Road, Ring Road's token would read the
        // twin, so that target is refused.
        let mut d = copy_dialog(&p);
        assert!(matches!(copy_submit(&mut d, "Design 1", "Main Road", "X", "", "", 3), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("can't name"), "{:?}", d.error);
        let mut d = copy_dialog(&p);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }


    // --- RD_PROFOFFSET dialog ---

    fn offset_dialog(p: &Project) -> OffsetDialog {
        OffsetDialog::from_project(Project { name: p.name.clone(), dir: p.dir.clone() })
    }

    fn offset_index(d: &OffsetDialog, name: &str, align: &str) -> usize {
        d.profiles.iter().position(|(n, a, _)| n == name && a == align).unwrap_or_else(|| panic!("{name} ({align}) not listed"))
    }

    /// Submit (profile, alignment), NAME, the mode and DZ, SLOPE, WIDTH.
    fn offset_submit(d: &mut OffsetDialog, name: &str, align: &str, new: &str, mode: usize, vals: [&str; 3]) -> CommandStep {
        let i = offset_index(d, name, align);
        let mut v = std::collections::HashMap::new();
        v.insert("profile".to_string(), DialogValue::Choice { index: i, text: String::new() });
        v.insert("mode".to_string(), DialogValue::Choice { index: mode, text: String::new() });
        for (id, t) in [("name", new), ("dz", vals[0]), ("slope", vals[1]), ("width", vals[2])] {
            v.insert(id.to_string(), DialogValue::Text(t.into()));
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// The dialog's controls: (profile index, labels, NAME, mode, [DZ,
    /// SLOPE, WIDTH]).
    fn offset_shown(def: &DialogDef) -> (usize, Vec<String>, String, usize, [String; 3]) {
        let controls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let text = |want: &str| controls.iter().find_map(|c| match c {
            DialogControl::Text { id, default, .. } if id == want => Some(default.clone()),
            _ => None,
        }).unwrap();
        let choice = |want: &str| controls.iter().find_map(|c| match c {
            DialogControl::Choice { id, default_index, options, .. } if id == want => Some((*default_index, options.clone())),
            _ => None,
        }).unwrap();
        let ((i, labels), (m, modes)) = (choice("profile"), choice("mode"));
        assert_eq!(modes, ["Height", "Slope and width"]);
        (i, labels, text("name"), m, [text("dz"), text("slope"), text("width")])
    }

    /// Every profile (the typed form follows any), labelled with its
    /// alignment, surface ones marked; a free NAME suggested; DZ mode with
    /// blank values. No profiles: none offered.
    #[test]
    fn offset_dialog_fill() {
        let p = raise_project("offfill", false);
        let d = offset_dialog(&p);
        let (i, labels, name, m, vals) = offset_shown(&d.modal_dialog().expect("open"));
        assert_eq!((i, m, vals), (0, 0, [String::new(), String::new(), String::new()]));
        assert_eq!(name, format!("{} offset", d.profiles[0].0.replace('_', " ")));
        let mut sorted = labels.clone();
        sorted.sort();
        assert_eq!(sorted, ["Design 1 (Main Road)", "EG (Main Road, surface)", "Edge (Main Road_offset_5)", "FG (Ring Road)", "FG (Ring_Road)", "Lane_1 (Main Road)"]);
        assert_eq!(d.prompt(), "RD_PROFOFFSET  Offset profile:");
        assert_eq!(OffsetDialog::free_name(&p, "Lane_1", "Main Road"), "Lane 1 offset");
        p.save_profile(&civil_engine::profile::ProfileData { name: "fg OFFSET".into(), alignment: "Ring Road".into(), pvis: vec![civil_engine::profile::Pvi::new(0.0, 1.0), civil_engine::profile::Pvi::new(9.0, 1.0)], ..Default::default() }).unwrap();
        assert_eq!(OffsetDialog::free_name(&p, "FG", "Ring Road"), "FG offset 2");
        assert_eq!(CopyDialog::free_name(&p, "FG", "Ring Road"), "FG copy");
        assert!(OffsetDialog::from_project(crate::project::tests::temp_project("offnone")).profiles.is_empty());
    }

    /// DZ and SLOPE+WIDTH, names with spaces and `_`, a surface parent:
    /// the typed line, which reads back as the same profile, NAME and
    /// values. An offset profile already following the parent may be
    /// named again (the line changes its offset).
    #[test]
    fn offset_dialog_lines() {
        let p = raise_project("offline", false);
        let cases = [
            ("Design 1", "Main Road", "Edge L", 0, ["-0.15", "", ""], "RD_PROFOFFSET Design 1 NAME=Edge_L DZ=-0.15 ALIGN=Main_Road"),
            ("Design 1", "Main Road", " Lane edge ", 1, ["", "-2", "3.6"], "RD_PROFOFFSET Design 1 NAME=Lane_edge SLOPE=-2 WIDTH=3.6 ALIGN=Main_Road"),
            ("EG", "Main Road", "EG strip", 0, ["-0.3", "", ""], "RD_PROFOFFSET EG NAME=EG_strip DZ=-0.3 ALIGN=Main_Road"),
            ("Lane_1", "Main Road", "Lane 1 offset", 0, ["1", "", ""], "RD_PROFOFFSET Lane_1 NAME=Lane_1_offset DZ=1 ALIGN=Main_Road"),
            ("FG", "Ring_Road", "FG top", 1, ["", "2.5", "4"], "RD_PROFOFFSET FG NAME=FG_top SLOPE=2.5 WIDTH=4 ALIGN=Ring_Road"),
            ("Edge", "Main Road_offset_5", "Edge low", 0, ["-1", "", ""], "RD_PROFOFFSET Edge NAME=Edge_low DZ=-1 ALIGN=Main_Road_offset_5"),
        ];
        for (name, align, new, mode, vals, want) in cases {
            let mut d = offset_dialog(&p);
            let line = dispatched(offset_submit(&mut d, name, align, new, mode, vals));
            assert_eq!(line, want);
            let (rest, a, o) = profile_opts(line.strip_prefix("RD_PROFOFFSET").unwrap(), &["NAME", "DZ", "SLOPE", "WIDTH"]).unwrap();
            let f = find_profile(&p, &rest, a.as_deref()).expect("finds the profile");
            assert_eq!((f.name.as_str(), f.alignment.as_str()), (name, align), "{line}");
            assert_eq!(opt(&o, "NAME").unwrap().replace('_', " "), new.trim());
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
        }
        // An existing offset of this parent: named again, the offset changes.
        let pvis = vec![civil_engine::profile::Pvi::new(0.0, 99.0), civil_engine::profile::Pvi::new(100.0, 100.0)];
        let link = civil_engine::profile::ProfileLink { parent: "Design 1".into(), dz: -1.0 };
        p.save_profile(&civil_engine::profile::ProfileData { name: "Kerb".into(), alignment: "Main Road".into(), pvis, offset_of: Some(link), ..Default::default() }).unwrap();
        let mut d = offset_dialog(&p);
        assert_eq!(dispatched(offset_submit(&mut d, "Design 1", "Main Road", "kerb", 0, ["-0.2", "", ""])), "RD_PROFOFFSET Design 1 NAME=kerb DZ=-0.2 ALIGN=Main_Road");
        // Run for real: 'Kerb' is replaced under its stored spelling, no
        // second kerb.json beside it, and the new offset applies.
        let (pr, parent, dz, replaced) = offset_profile(&p, "Design 1 NAME=kerb DZ=-0.2 ALIGN=Main_Road").unwrap();
        assert_eq!((pr.name.as_str(), parent.as_str(), replaced), ("Kerb", "Design 1", true));
        assert!((dz + 0.2).abs() < 1e-12);
        p.save_profile(&pr).unwrap();
        let kerbs: Vec<_> = p.profiles("Main Road").into_iter().filter(|q| q.name.eq_ignore_ascii_case("kerb")).collect();
        assert_eq!(kerbs.len(), 1, "{:?}", kerbs.iter().map(|q| &q.name).collect::<Vec<_>>());
        assert_eq!(kerbs[0].name, "Kerb");
        assert_eq!(kerbs[0].offset_of.as_ref().map(|l| (l.parent.as_str(), l.dz)), Some(("Design 1", -0.2)));
        assert!((kerbs[0].pvis[0].elevation - 99.8).abs() < 1e-9, "{:?}", kerbs[0].pvis);
        // ... but not onto another parent's offset.
        let mut d = offset_dialog(&p);
        assert!(matches!(offset_submit(&mut d, "Lane_1", "Main Road", "Kerb", 0, ["1", "", ""]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("'Main Road' already has a profile 'Kerb'"), "{:?}", d.error);
    }

    /// A NAME left at the suggestion follows a change of profile; an
    /// edited NAME stays.
    #[test]
    fn offset_dialog_refill() {
        let p = raise_project("offrefill", false);
        let mut d = offset_dialog(&p);
        let (first, first_align) = (d.profiles[0].0.clone(), d.profiles[0].1.clone());
        let (name, align) = if first == "FG" { ("Lane_1", "Main Road") } else { ("FG", "Ring_Road") };
        let want = format!("{} offset", name.replace('_', " "));
        let suggested = d.name.clone();
        assert_eq!(suggested, OffsetDialog::free_name(&p, &first, &first_align));
        assert!(matches!(offset_submit(&mut d, name, align, &suggested, 0, ["1", "", ""]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains(&format!("The name now suggests '{want}' for '{name}' on '{align}'")), "{:?}", d.error);
        let (j, _, sn, m, vals) = offset_shown(&d.modal_dialog().expect("reopened"));
        assert_eq!((j, sn.as_str(), m, vals[0].as_str()), (offset_index(&d, name, align), want.as_str(), 0, "1"));
        let line = dispatched(offset_submit(&mut d, name, align, &want, 0, ["1", "", ""]));
        assert!(line.contains(&format!("NAME={} DZ=1", want.replace(' ', "_"))), "{line}");
        // Edited: kept through the change.
        let mut d = offset_dialog(&p);
        assert_eq!(dispatched(offset_submit(&mut d, "FG", "Ring_Road", "Mine", 0, ["1", "", ""])), "RD_PROFOFFSET FG NAME=Mine DZ=1 ALIGN=Ring_Road");
    }

    /// A blank, `_`, odd or used NAME (or the parent's own), blank or bad
    /// numbers, values for the other mode and profile names the line
    /// can't carry reopen with the message and the values kept. Cancel
    /// dispatches nothing.
    #[test]
    fn offset_dialog_refusals_and_cancel() {
        let p = raise_project("offbad", true);
        for (name, align, new, mode, vals, msg) in [
            ("Design 1", "Main Road", "", 0, ["1", "", ""], "Give the offset profile a name"),
            ("Design 1", "Main Road", "My_edge", 0, ["1", "", ""], "an underscore reads as a space"),
            ("Design 1", "Main Road", "a\tb", 0, ["1", "", ""], "use plain spaces"),
            ("Design 1", "Main Road", "design 1", 0, ["1", "", ""], "needs a name of its own"),
            ("Design 1", "Main Road", "EG", 0, ["1", "", ""], "'Main Road' already has a profile 'EG'"),
            ("FG", "Ring_Road", "Design 1", 0, ["1", "", ""], "X"),
            ("Design 1", "Main Road", "X", 0, ["", "", ""], "Give the height"),
            ("Design 1", "Main Road", "X", 0, ["up", "", ""], "Height 'up': needs a number"),
            ("Design 1", "Main Road", "X", 0, ["1 2", "", ""], "Height '1 2': give one value"),
            ("Design 1", "Main Road", "X", 0, ["#1", "", ""], "Height '#1': give one value"),
            ("Design 1", "Main Road", "X", 0, ["inf", "", ""], "Height 'inf': needs a number"),
            ("Design 1", "Main Road", "X", 0, ["1000001", "", ""], "out of range"),
            ("Design 1", "Main Road", "X", 1, ["", "100001", "1000"], "out of range"),
            ("Design 1", "Main Road", "X", 0, ["1", "-2", ""], "Slope is for 'Slope and width'"),
            ("Design 1", "Main Road", "X", 0, ["1", "", "3"], "Width is for 'Slope and width'"),
            ("Design 1", "Main Road", "X", 1, ["1", "-2", "3"], "Height is for 'Height'"),
            ("Design 1", "Main Road", "X", 1, ["", "-2", ""], "Give the width"),
            ("Design 1", "Main Road", "X", 1, ["", "", "3"], "Give the slope"),
            ("Design 1", "Main Road", "X", 1, ["", "-2%", "3"], "Slope '-2%': needs a number"),
            ("FG", "Ring Road", "X", 0, ["1", "", ""], "the typed line can't name 'FG' on 'Ring Road'"),
            ("A=1", "Main Road", "X", 0, ["1", "", ""], "the typed line can't name"),
            ("#1", "Main Road", "X", 0, ["1", "", ""], "the typed line can't name"),
            ("Design  2", "Main Road", "X", 0, ["1", "", ""], "the typed line can't name"),
        ] {
            if msg == "X" {
                // A name used on another alignment is free here.
                let mut d = offset_dialog(&p);
                assert_eq!(dispatched(offset_submit(&mut d, name, align, new, mode, vals)), "RD_PROFOFFSET FG NAME=Design_1 DZ=1 ALIGN=Ring_Road");
                continue;
            }
            let mut d = offset_dialog(&p);
            let i = offset_index(&d, name, align);
            assert!(matches!(offset_submit(&mut d, name, align, new, mode, vals), CommandStep::NeedPoint), "{name} {new} {vals:?}");
            assert!(d.error.as_deref().unwrap().contains(msg), "{name} {new} {vals:?}: {:?}", d.error);
            assert!(d.prompt().contains("Fix the values"));
            let (j, _, sn, m, shown) = offset_shown(&d.modal_dialog().expect("reopened"));
            assert_eq!((j, sn.as_str(), m), (i, new.trim(), mode));
            assert_eq!(shown, vals.map(String::from));
        }
        let mut d = offset_dialog(&p);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }


    // --- RD_PROFSUPERIMPOSE dialog ---

    fn sup_dialog(p: &Project) -> SuperimposeDialog {
        SuperimposeDialog::from_project(Project { name: p.name.clone(), dir: p.dir.clone() })
    }

    fn sup_index(d: &SuperimposeDialog, name: &str, align: &str) -> usize {
        d.profiles.iter().position(|(n, a)| n == name && a == align).unwrap_or_else(|| panic!("{name} ({align}) not listed"))
    }

    /// Submit (profile, alignment), the target (by name, in the list shown
    /// now) and NAME.
    fn sup_submit(d: &mut SuperimposeDialog, name: &str, align: &str, target: &str, new: &str) -> CommandStep {
        let i = sup_index(d, name, align);
        let t = d.targets().iter().position(|a| a == target).unwrap_or_else(|| panic!("{target} not offered"));
        let mut v = std::collections::HashMap::new();
        v.insert("profile".to_string(), DialogValue::Choice { index: i, text: String::new() });
        v.insert("target".to_string(), DialogValue::Choice { index: t, text: String::new() });
        v.insert("name".to_string(), DialogValue::Text(new.into()));
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// The dialog's controls: (profile index, labels, target index,
    /// targets, NAME).
    fn sup_shown(def: &DialogDef) -> (usize, Vec<String>, usize, Vec<String>, String) {
        let controls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let choice = |want: &str| controls.iter().find_map(|c| match c {
            DialogControl::Choice { id, default_index, options, .. } if id == want => Some((*default_index, options.clone())),
            _ => None,
        }).unwrap();
        let name = controls.iter().find_map(|c| match c {
            DialogControl::Text { id, default, .. } if id == "name" => Some(default.clone()),
            _ => None,
        }).unwrap();
        let ((i, labels), (t, targets)) = (choice("profile"), choice("target"));
        (i, labels, t, targets, name)
    }

    /// Every profile labelled with its alignment; the targets are the
    /// other alignments; NAME is the typed default. No profiles, or one
    /// alignment: the bare command says so (checked on these fields).
    #[test]
    fn superimpose_dialog_fill() {
        let p = raise_project("supfill", false);
        let d = sup_dialog(&p);
        let (i, labels, t, targets, name) = sup_shown(&d.modal_dialog().expect("open"));
        assert_eq!((i, t), (0, 0));
        let (first, own) = d.profiles[0].clone();
        assert_eq!(name, format!("{first} ({own})"));
        assert_eq!(targets.len(), 3);
        assert!(!targets.contains(&own), "{targets:?}");
        let mut sorted = labels.clone();
        sorted.sort();
        assert_eq!(sorted, ["Design 1 (Main Road)", "EG (Main Road)", "Edge (Main Road_offset_5)", "FG (Ring Road)", "FG (Ring_Road)", "Lane_1 (Main Road)"]);
        assert_eq!(d.prompt(), "RD_PROFSUPERIMPOSE  Superimpose profile:");
        let none = crate::project::tests::temp_project("supnone");
        let d = SuperimposeDialog::from_project(Project { name: none.name.clone(), dir: none.dir.clone() });
        assert!(d.profiles.is_empty() && d.aligns.is_empty());
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
        none.save_alignment(&AlignmentData { name: Some("Solo".into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        assert_eq!(SuperimposeDialog::from_project(Project { name: none.name.clone(), dir: none.dir.clone() }).aligns.len(), 1);
    }

    /// The default NAME (left off the line, even with a `_` in it), a
    /// NAME of its own with spaces, a superimposed profile named again in
    /// another case: the typed line, which reads back as the same profile,
    /// TO and NAME, and runs for real (one file, stored spelling).
    #[test]
    fn superimpose_dialog_lines() {
        let p = raise_project_with("supline", false, &["Main Road", "Main Road_offset_5", "Ring Road"]);
        for (name, align, target, new, want) in [
            ("Design 1", "Main Road", "Ring Road", "Design 1 (Main Road)", "RD_PROFSUPERIMPOSE Design 1 TO=Ring_Road ALIGN=Main_Road"),
            ("Design 1", "Main Road", "Ring Road", " Main top ", "RD_PROFSUPERIMPOSE Design 1 TO=Ring_Road NAME=Main_top ALIGN=Main_Road"),
            ("Lane_1", "Main Road", "Ring Road", "Lane_1 (Main Road)", "RD_PROFSUPERIMPOSE Lane_1 TO=Ring_Road ALIGN=Main_Road"),
            ("EG", "Main Road", "Ring Road", "Ground (EG)", "RD_PROFSUPERIMPOSE EG TO=Ring_Road NAME=Ground_(EG) ALIGN=Main_Road"),
            ("FG", "Ring Road", "Main Road", "FG (Ring Road)", "RD_PROFSUPERIMPOSE FG TO=Main_Road ALIGN=Ring_Road"),
            ("Edge", "Main Road_offset_5", "Main Road", "Edge (Main Road_offset_5)", "RD_PROFSUPERIMPOSE Edge TO=Main_Road ALIGN=Main_Road_offset_5"),
        ] {
            let mut d = sup_dialog(&p);
            let i = sup_index(&d, name, align);
            if i != d.pick {
                // Move to the profile first: the NAME follows.
                let shown = d.targets()[0].clone();
                let suggested = d.name.clone();
                let _ = sup_submit(&mut d, name, align, &shown, &suggested);
                d.error = None;
            }
            let line = dispatched(sup_submit(&mut d, name, align, target, new));
            assert_eq!(line, want);
            let (rest, a, o) = profile_opts(line.strip_prefix("RD_PROFSUPERIMPOSE").unwrap(), &["TO", "NAME"]).unwrap();
            let f = find_profile(&p, &rest, a.as_deref()).expect("finds the profile");
            assert_eq!((f.name.as_str(), f.alignment.as_str()), (name, align), "{line}");
            assert!(find_named(&[target.to_string()], opt(&o, "TO").unwrap()).is_some(), "{line}");
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
            // Run for real.
            let (pr, src, replaced) = superimpose_profile(&p, line.strip_prefix("RD_PROFSUPERIMPOSE").unwrap()).unwrap();
            assert_eq!((pr.name.as_str(), pr.alignment.as_str(), src.name.as_str(), replaced), (new.trim(), target, name, false));
            p.save_profile(&pr).unwrap();
        }
        // A superimposed profile named again in another case: replaced.
        let mut d = sup_dialog(&p);
        let suggested = d.name.clone();
        let _ = sup_submit(&mut d, "Lane_1", "Main Road", "Ring Road", &suggested);
        let line = dispatched(sup_submit(&mut d, "Lane_1", "Main Road", "Ring Road", "main TOP"));
        assert_eq!(line, "RD_PROFSUPERIMPOSE Lane_1 TO=Ring_Road NAME=main_TOP ALIGN=Main_Road");
        let (pr, _, replaced) = superimpose_profile(&p, line.strip_prefix("RD_PROFSUPERIMPOSE").unwrap()).unwrap();
        assert_eq!((pr.name.as_str(), replaced), ("Main top", true));
        assert_eq!(pr.superimposed_of.as_ref().map(|l| l.profile.as_str()), Some("Lane_1"));
        p.save_profile(&pr).unwrap();
        let tops: Vec<_> = p.profiles("Ring Road").into_iter().filter(|q| q.name.eq_ignore_ascii_case("main top")).collect();
        assert_eq!(tops.len(), 1);
        assert_eq!(tops[0].name, "Main top");
    }

    /// A change of profile: the target leaves the profile's own alignment
    /// and a NAME left at the suggestion follows; an edited NAME stays.
    #[test]
    fn superimpose_dialog_follow() {
        let p = raise_project_with("supfollow", false, &["Main Road", "Main Road_offset_5", "Ring Road"]);
        let mut d = sup_dialog(&p);
        let ring = sup_index(&d, "FG", "Ring Road");
        let main = sup_index(&d, "Design 1", "Main Road");
        // Start on Design 1 onto Ring Road.
        d.pick = main;
        d.target = "Ring Road".into();
        d.name = d.default_name();
        d.suggested = d.name.clone();
        let mut v = std::collections::HashMap::new();
        let t = d.targets().iter().position(|a| a == "Ring Road").unwrap();
        v.insert("profile".to_string(), DialogValue::Choice { index: ring, text: String::new() });
        v.insert("target".to_string(), DialogValue::Choice { index: t, text: String::new() });
        v.insert("name".to_string(), DialogValue::Text("Design 1 (Main Road)".into()));
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
        let e = d.error.clone().unwrap();
        assert!(e.contains("'Onto alignment' is now") && e.contains("('FG' is on 'Ring Road')") && e.contains("the name now suggests 'FG (Ring Road)'"), "{e}");
        let (i, _, ti, targets, name) = sup_shown(&d.modal_dialog().expect("reopened"));
        assert_eq!((i, name.as_str()), (ring, "FG (Ring Road)"));
        assert!(!targets.contains(&"Ring Road".to_string()));
        assert_eq!(targets[ti], d.target);
        assert_eq!(dispatched(sup_submit(&mut d, "FG", "Ring Road", "Main Road", "FG (Ring Road)")), "RD_PROFSUPERIMPOSE FG TO=Main_Road ALIGN=Ring_Road");
        // Another profile on the same alignment keeps the target; an
        // edited NAME stays.
        let mut d = sup_dialog(&p);
        d.pick = main;
        d.target = "Ring Road".into();
        d.suggested = d.default_name();
        assert_eq!(dispatched(sup_submit(&mut d, "EG", "Main Road", "Ring Road", "Mine")), "RD_PROFSUPERIMPOSE EG TO=Ring_Road NAME=Mine ALIGN=Main_Road");
    }

    /// A blank, `_` or odd NAME, one used by a profile that isn't
    /// superimposed, a TO whose token would read another alignment, or a
    /// profile the line can't carry reopen with the message and the values
    /// kept. Cancel dispatches nothing.
    #[test]
    fn superimpose_dialog_refusals_and_cancel() {
        let p = raise_project("supbad", true);
        for (name, align, target, new, msg) in [
            ("Design 1", "Main Road", "Ring Road", "", "Give the superimposed profile a name"),
            ("Design 1", "Main Road", "Ring Road", "My_top", "an underscore reads as a space"),
            ("Design 1", "Main Road", "Ring Road", "a\tb", "use plain spaces"),
            ("Design 1", "Main Road", "Ring Road", "fg", "'Ring Road' already has a profile 'FG' that isn't superimposed"),
            ("FG", "Ring Road", "Main Road", "design 1", "'Main Road' already has a profile 'Design 1' that isn't superimposed"),
            ("FG", "Ring Road", "Main Road", "X", "the typed line can't name 'FG' on 'Ring Road'"),
            ("A=1", "Main Road", "Ring Road", "X", "the typed line can't name"),
            ("#1", "Main Road", "Ring Road", "X", "the typed line can't name"),
            ("Design  2", "Main Road", "Ring Road", "X", "the typed line can't name"),
        ] {
            let mut d = sup_dialog(&p);
            // Start on the profile, so nothing follows.
            d.pick = sup_index(&d, name, align);
            d.target = target.into();
            d.suggested = d.default_name();
            assert!(matches!(sup_submit(&mut d, name, align, target, new), CommandStep::NeedPoint), "{name} {new}");
            assert!(d.error.as_deref().unwrap().contains(msg), "{name} {target} {new}: {:?}", d.error);
            assert!(d.prompt().contains("Fix the values"));
            let (j, _, ti, targets, sn) = sup_shown(&d.modal_dialog().expect("reopened"));
            assert_eq!((j, targets[ti].as_str(), sn.as_str()), (d.pick, target, new.trim()));
        }
        // A target really named with a `_` goes as it is.
        let mut d = sup_dialog(&p);
        d.pick = sup_index(&d, "Design 1", "Main Road");
        d.suggested = d.default_name();
        assert_eq!(
            dispatched(sup_submit(&mut d, "Design 1", "Main Road", "Ring_Road", "X")),
            "RD_PROFSUPERIMPOSE Design 1 TO=Ring_Road NAME=X ALIGN=Main_Road"
        );
        let mut d = sup_dialog(&p);
        d.pick = sup_index(&d, "Design 1", "Main Road");
        d.suggested = d.default_name();
        assert_eq!(
            dispatched(sup_submit(&mut d, "Design 1", "Main Road", "Main Road_offset_5", "X")),
            "RD_PROFSUPERIMPOSE Design 1 TO=Main_Road_offset_5 NAME=X ALIGN=Main_Road"
        );
        // With Ring Road beside Ring_Road, Ring Road's token would read the
        // twin, so that target is refused.
        let mut d = sup_dialog(&p);
        d.pick = sup_index(&d, "Design 1", "Main Road");
        d.suggested = d.default_name();
        assert!(matches!(sup_submit(&mut d, "Design 1", "Main Road", "Ring Road", "X"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("can't name"), "{:?}", d.error);
        let mut d = sup_dialog(&p);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }


    // --- RD_PVICURVE dialog ---

    /// Main Road: FG 0:100, 30:103 (parabola L 20), 60:100, 100:104 (a
    /// crest then a sag), EG (surface) and Flat (no interior PVI). Ring_Road
    /// (ALIGN= finds its stored `_` as itself): Lane 2 0:100, 50:95
    /// (circular R 400), 100:100.
    fn curve_project(tag: &str) -> Project {
        use civil_engine::profile::{ProfileData, Pvi, Source, VCurve};
        let p = crate::project::tests::temp_project(tag);
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
        for name in ["Main Road", "Ring_Road"] {
            p.save_alignment(&AlignmentData { name: Some(name.into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        }
        let save = |name: &str, align: &str, source: Source, pvis: Vec<Pvi>| {
            p.save_profile(&ProfileData { name: name.into(), alignment: align.into(), source, pvis, ..Default::default() }).unwrap();
        };
        let l20 = Some(VCurve::Parabola { length: Some(20.0), k: None });
        save("FG", "Main Road", Source::Layout, vec![Pvi::new(0.0, 100.0), Pvi { curve: l20, ..Pvi::new(30.0, 103.0) }, Pvi::new(60.0, 100.0), Pvi::new(100.0, 104.0)]);
        save("EG", "Main Road", Source::Surface { surface: "Ground".into(), offset: 0.0 }, vec![Pvi::new(0.0, 99.0), Pvi::new(50.0, 98.0), Pvi::new(100.0, 99.0)]);
        save("Flat", "Main Road", Source::Layout, vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 100.0)]);
        let r400 = Some(VCurve::Circular { length: None, radius: Some(400.0) });
        save("Lane 2", "Ring_Road", Source::Layout, vec![Pvi::new(0.0, 100.0), Pvi { curve: r400, ..Pvi::new(50.0, 95.0) }, Pvi::new(100.0, 100.0)]);
        p
    }

    fn curve_dialog(p: &Project) -> PviCurveDialog {
        PviCurveDialog::from_project(Project { name: p.name.clone(), dir: p.dir.clone() })
    }

    fn curve_index(d: &PviCurveDialog, name: &str) -> usize {
        d.profiles.iter().position(|f| f.name == name).unwrap_or_else(|| panic!("{name} not listed"))
    }

    /// Submit the profile, the PVI (by its number in the profile), the kind
    /// and the six value texts (L, K, R, LIN, LOUT, THRU).
    fn curve_submit(d: &mut PviCurveDialog, name: &str, pvi: usize, kind: usize, vals: [&str; 6]) -> CommandStep {
        let i = curve_index(d, name);
        let j = d.profiles[i].pvis.iter().position(|q| q.0 + 1 == pvi).unwrap_or(0);
        let mut v = std::collections::HashMap::new();
        v.insert("profile".to_string(), DialogValue::Choice { index: i, text: String::new() });
        v.insert("pvi".to_string(), DialogValue::Choice { index: j, text: String::new() });
        v.insert("kind".to_string(), DialogValue::Choice { index: kind, text: String::new() });
        for ((id, _), t) in PVI_CURVE_VALUES.iter().zip(vals) {
            v.insert(id.to_string(), DialogValue::Text(t.into()));
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// The dialog's controls: (profile index, labels, PVI index, PVI
    /// labels, kind, the six values).
    #[allow(clippy::type_complexity)]
    fn curve_shown(def: &DialogDef) -> (usize, Vec<String>, usize, Vec<String>, usize, Vec<String>) {
        let controls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let choice = |want: &str| controls.iter().find_map(|c| match c {
            DialogControl::Choice { id, default_index, options, .. } if id == want => Some((*default_index, options.clone())),
            _ => None,
        }).unwrap();
        let text = |want: &str| controls.iter().find_map(|c| match c {
            DialogControl::Text { id, default, .. } if id == want => Some(default.clone()),
            _ => None,
        }).unwrap();
        let ((i, labels), (j, pvis), (k, kinds)) = (choice("profile"), choice("pvi"), choice("kind"));
        assert_eq!(kinds.len(), PVI_CURVE_KINDS.len());
        (i, labels, j, pvis, k, PVI_CURVE_VALUES.iter().map(|(id, _)| text(id)).collect())
    }

    /// Design profiles with an interior PVI only, each PVI with its
    /// station and curve; kind and values start as the PVI's curve. None
    /// at all, or none with an interior PVI: said instead.
    #[test]
    fn pvi_curve_dialog_fill() {
        let p = curve_project("curvefill");
        let d = curve_dialog(&p);
        let (i, labels, j, pvis, k, vals) = curve_shown(&d.modal_dialog().expect("open"));
        assert_eq!(labels, ["FG (Main Road)", "Lane 2 (Ring_Road)"]);
        assert_eq!((i, j, k), (0, 0, 0));
        assert_eq!(pvis, ["PVI 2 at 0+030.00, elevation 103.000: parabola L 20.000", "PVI 3 at 0+060.00, elevation 100.000: no curve"]);
        assert_eq!(vals, ["20", "", "", "", "", ""]);
        assert_eq!(d.prompt(), "RD_PVICURVE  Vertical curve:");
        let mut d = curve_dialog(&p);
        d.pick = 1;
        d.refill();
        let (_, _, _, pvis, k, vals) = curve_shown(&d.modal_dialog().unwrap());
        assert_eq!(pvis, ["PVI 2 at 0+050.00, elevation 95.000: circular R 400.000"]);
        assert_eq!((k, vals), (2, vec!["".to_string(), "".into(), "400".into(), "".into(), "".into(), "".into()]));
        for (c, kind, vals) in [
            (civil_engine::profile::VCurve::Parabola { length: None, k: Some(12.5) }, 1, ["", "12.5", "", "", "", ""]),
            (civil_engine::profile::VCurve::Circular { length: Some(33.3333), radius: None }, 3, ["33.3333", "", "", "", "", ""]),
            (civil_engine::profile::VCurve::Unsymmetric { length_in: 10.0, length_out: 25.25 }, 4, ["", "", "", "10", "25.25", ""]),
        ] {
            assert_eq!(pvi_curve_fill(Some(c)), (kind, vals.map(String::from)));
        }
        let none = crate::project::tests::temp_project("curvenone");
        let d = PviCurveDialog::from_project(Project { name: none.name.clone(), dir: none.dir.clone() });
        assert!(d.profiles.is_empty() && d.none_why.contains("no design profiles"), "{}", d.none_why);
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
        none.save_alignment(&AlignmentData { name: Some("Solo".into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let pvis = vec![civil_engine::profile::Pvi::new(0.0, 1.0), civil_engine::profile::Pvi::new(100.0, 2.0)];
        none.save_profile(&civil_engine::profile::ProfileData { name: "Two".into(), alignment: "Solo".into(), pvis, ..Default::default() }).unwrap();
        let d = PviCurveDialog::from_project(Project { name: none.name.clone(), dir: none.dir.clone() });
        assert!(d.profiles.is_empty() && d.none_why.contains("between its ends"), "{}", d.none_why);
    }

    /// Each kind's line, read back to the same profile and PVI and run for
    /// real: the curve stored is the one asked for.
    #[test]
    fn pvi_curve_dialog_lines() {
        use civil_engine::profile::VCurve;
        let p = curve_project("curveline");
        for (name, pvi, kind, vals, want, curve) in [
            ("FG", 2, 0, [" 30 ", "", "", "", "", ""], "RD_PVICURVE FG ALIGN=Main_Road STA=30.0000 L=30", Some(VCurve::Parabola { length: Some(30.0), k: None })),
            ("FG", 2, 1, ["99", "1.5", "", "", "", ""], "RD_PVICURVE FG ALIGN=Main_Road STA=30.0000 K=1.5", Some(VCurve::Parabola { length: None, k: Some(1.5) })),
            ("FG", 3, 2, ["", "", "150", "", "", ""], "RD_PVICURVE FG ALIGN=Main_Road STA=60.0000 R=150", Some(VCurve::Circular { length: None, radius: Some(150.0) })),
            ("FG", 3, 3, ["12", "", "150", "", "", ""], "RD_PVICURVE FG ALIGN=Main_Road STA=60.0000 TYPE=CIRCULAR L=12", Some(VCurve::Circular { length: Some(12.0), radius: None })),
            ("FG", 2, 4, ["", "", "", "8", "12", ""], "RD_PVICURVE FG ALIGN=Main_Road STA=30.0000 TYPE=UNSYMMETRIC LIN=8 LOUT=12", Some(VCurve::Unsymmetric { length_in: 8.0, length_out: 12.0 })),
            ("FG", 2, 5, ["", "", "", "", "", "30:102"], "RD_PVICURVE FG ALIGN=Main_Road STA=30.0000 THRU=30:102 TYPE=PARABOLA", Some(VCurve::Parabola { length: Some(40.0), k: None })),
            ("FG", 2, 6, ["", "", "", "", "", "0+030:102"], "RD_PVICURVE FG ALIGN=Main_Road STA=30.0000 THRU=0+030:102 TYPE=CIRCULAR", Some(VCurve::Circular { length: Some(40.0), radius: None })),
            ("FG", 2, 7, ["20", "", "", "", "", ""], "RD_PVICURVE FG ALIGN=Main_Road STA=30.0000 -", None),
            ("Lane 2", 2, 0, ["10", "", "", "", "", ""], "RD_PVICURVE Lane 2 ALIGN=Ring_Road STA=50.0000 L=10", Some(VCurve::Parabola { length: Some(10.0), k: None })),
        ] {
            let mut d = curve_dialog(&p);
            let i = curve_index(&d, name);
            let j = d.profiles[i].pvis.iter().position(|q| q.0 + 1 == pvi).unwrap();
            // Move to the PVI first (the values follow it), as a user would.
            d.pick = i;
            d.pvi = j;
            d.refill();
            let line = dispatched(curve_submit(&mut d, name, pvi, kind, vals));
            assert_eq!(line, want);
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
            let e = pvi_curve_edit(&p, line.strip_prefix("RD_PVICURVE").unwrap()).unwrap();
            assert_eq!((e.pr.name.as_str(), e.index + 1, e.pr.pvis[e.index].curve), (name, pvi, curve), "{line}");
            if let Some(VCurve::Parabola { length: Some(l), .. } | VCurve::Circular { length: Some(l), .. }) = curve {
                assert!((l - 40.0).abs() > 1e-9 || e.note.contains("through 0+030.00 at 102.000"), "{}", e.note);
            }
        }
    }

    /// A change of profile refills the PVI list; a change of PVI refills
    /// untouched values from its curve, but keeps edited ones.
    #[test]
    fn pvi_curve_dialog_follow() {
        let p = curve_project("curvefollow");
        let mut d = curve_dialog(&p);
        assert!(matches!(curve_submit(&mut d, "Lane 2", 2, 0, ["20", "", "", "", "", ""]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("now those of 'Lane 2' on 'Ring_Road'"), "{:?}", d.error);
        let (i, _, j, pvis, k, vals) = curve_shown(&d.modal_dialog().unwrap());
        assert_eq!((i, j, k, pvis.len(), vals[2].as_str()), (1, 0, 2, 1, "400"));
        assert_eq!(dispatched(curve_submit(&mut d, "Lane 2", 2, 2, ["", "", "400", "", "", ""])), "RD_PVICURVE Lane 2 ALIGN=Ring_Road STA=50.0000 R=400");
        // PVI 3 with PVI 2's values untouched: they become PVI 3's (none).
        let mut d = curve_dialog(&p);
        assert!(matches!(curve_submit(&mut d, "FG", 3, 0, ["20", "", "", "", "", ""]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("PVI 3's own"), "{:?}", d.error);
        let (_, _, j, _, k, vals) = curve_shown(&d.modal_dialog().unwrap());
        assert_eq!((j, k, vals[0].as_str()), (1, 0, ""));
        // Edited values go to the PVI chosen.
        let mut d = curve_dialog(&p);
        assert_eq!(dispatched(curve_submit(&mut d, "FG", 3, 0, ["25", "", "", "", "", ""])), "RD_PVICURVE FG ALIGN=Main_Road STA=60.0000 L=25");
        let mut d = curve_dialog(&p);
        assert_eq!(dispatched(curve_submit(&mut d, "FG", 3, 7, ["20", "", "", "", "", ""])), "RD_PVICURVE FG ALIGN=Main_Road STA=60.0000 -");
    }

    /// Bad values and what the typed command refuses before saving reopen
    /// with the message and the values; Cancel ends with nothing run.
    #[test]
    fn pvi_curve_dialog_refusals() {
        let p = curve_project("curverefuse");
        for (pvi, kind, vals, msg) in [
            (2, 0, ["", "", "", "", "", ""], "give the parabola's length L"),
            (2, 1, ["20", "", "", "", "", ""], "give the parabola's K"),
            (2, 2, ["", "", "", "", "", ""], "give the circular curve's radius R"),
            (2, 4, ["", "", "", "8", "", ""], "give LOUT"),
            (2, 5, ["", "", "", "", "", ""], "give the THRU point"),
            (2, 0, ["2 0", "", "", "", "", ""], "L '2 0': no spaces"),
            (2, 0, ["abc", "", "", "", "", ""], "L=abc: needs a positive number"),
            (2, 0, ["-5", "", "", "", "", ""], "L=-5: needs a positive number"),
            (2, 0, ["0", "", "", "", "", ""], "L=0: needs a positive number"),
            (2, 0, ["inf", "", "", "", "", ""], "L=inf: needs a positive number"),
            (2, 0, ["20=1", "", "", "", "", ""], "L=20=1: needs a positive number"),
            (3, 0, ["50", "", "", "", "", ""], "overlaps"),
            (2, 0, ["80", "", "", "", "", ""], "overlaps"),
            (2, 5, ["", "", "", "", "", "30:104"], "above the tangents of this crest"),
            (2, 5, ["", "", "", "", "", "25:103"], "above the tangents of this crest"),
            (3, 6, ["", "", "", "", "", "60:99"], "below the tangents of this sag"),
            (2, 5, ["", "", "", "", "", "30:103"], "the PVI itself"),
            (2, 5, ["", "", "", "", "", "30"], "THRU=30: give <station>:<elevation>"),
            (2, 5, ["", "", "", "", "", "30:x"], "bad elevation 'x'"),
        ] {
            let mut d = curve_dialog(&p);
            d.pvi = pvi - 2;
            d.refill();
            assert!(matches!(curve_submit(&mut d, "FG", pvi, kind, vals), CommandStep::NeedPoint), "{vals:?}");
            assert!(d.error.as_deref().unwrap().contains(msg), "{vals:?}: {:?}", d.error);
            assert!(d.prompt().contains("Fix the values"));
            let (i, _, j, _, k, shown) = curve_shown(&d.modal_dialog().expect("reopened"));
            assert_eq!((i, j + 2, k), (0, pvi, kind));
            assert_eq!(shown, vals.map(|v| v.trim().to_string()));
        }
        // Nothing was saved by the checks.
        assert_eq!(find_profile(&p, "FG", Some("Main Road")).unwrap().pvis[2].curve, None);
        let mut d = curve_dialog(&p);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// `ALIGN=` is passed as typed; find_profile resolves it with
    /// find_named: the literal `Old_Ground` first, then `_` as a space, so
    /// Old_Ground and Old Ground each find their own.
    #[test]
    fn typed_align_finds_the_literal_underscore() {
        use civil_engine::profile::{Pvi, ProfileData};
        let make = |tag: &str, aligns: &[&str]| {
            let p = crate::project::tests::temp_project(tag);
            let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
            for a in aligns {
                p.save_alignment(&AlignmentData { name: Some((*a).into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
                p.save_profile(&ProfileData { name: "FG".into(), alignment: (*a).into(), pvis: vec![Pvi::new(0.0, 1.0), Pvi::new(100.0, 2.0)], ..Default::default() }).unwrap();
            }
            p
        };
        let (rest, a, _) = profile_opts("FG ALIGN=Old_Ground", &[]).unwrap();
        assert_eq!(a.as_deref(), Some("Old_Ground"), "ALIGN= is passed as typed");
        let both = make("typedalignnames", &["Old Ground", "Old_Ground"]);
        assert_eq!(find_profile(&both, &rest, a.as_deref()).unwrap().alignment, "Old_Ground");
        let spaced = make("typedalignspaced", &["Old Ground"]);
        assert_eq!(find_profile(&spaced, &rest, a.as_deref()).unwrap().alignment, "Old Ground");
    }

    fn prof_import_options(d: &ImportDialog) -> Option<(String, Vec<String>, usize)> {
        d.modal_dialog().expect("the dialog is open").rows.iter().flat_map(|r| r.controls.clone()).find_map(|c| match c {
            DialogControl::Choice { id, label, options, default_index } if id == "target" => Some((label, options, default_index)),
            _ => None,
        })
    }

    fn prof_import_submit(d: &mut ImportDialog, file: &str, target: Option<usize>) -> CommandStep {
        let mut values = std::collections::HashMap::from([("file".to_string(), DialogValue::FilePath(file.into()))]);
        if let Some(i) = target {
            let (_, options, _) = prof_import_options(d).expect("a target dropdown");
            values.insert("target".to_string(), DialogValue::Choice { index: i, text: options[i].clone() });
        }
        d.on_dialog_response(DialogResponse::Submitted(values))
    }

    /// The bare profile import asks which alignment when there are several,
    /// and its line names it: no drawing pick follows the Dispatch (its
    /// Enter would cancel the pick).
    #[test]
    fn prof_import_dialog_asks_the_alignment() {
        let mut d = prof_import_dialog(vec!["Main Road".into(), "Side Street".into()]);
        let (label, options, index) = prof_import_options(&d).unwrap();
        assert_eq!((label.as_str(), index), ("Alignment:", 0));
        assert_eq!(options, ["Main Road".to_string(), "Side Street".to_string()]);
        let CommandStep::Dispatch(line) = prof_import_submit(&mut d, "/tmp/pvis.csv", Some(1)) else { panic!("expected a Dispatch") };
        assert_eq!(line, "RD_PROFIMPORT /tmp/pvis.csv ALIGN=Side_Street");
        // The typed parser reads the file and the alignment back.
        let (file, align, _) = profile_opts(line.strip_prefix("RD_PROFIMPORT ").unwrap(), &["NAME"]).unwrap();
        assert_eq!(file, "/tmp/pvis.csv");
        assert_eq!(align.as_deref(), Some("Side_Street"));
        assert_eq!(find_named(&["Main Road".to_string(), "Side Street".to_string()], align.as_deref().unwrap()), Some(1));
        assert!(d.modal_dialog().is_none());
    }

    /// One alignment (or none) is found by the command itself: no dropdown,
    /// and the line carries the file alone.
    #[test]
    fn prof_import_dialog_asks_nothing_with_one_alignment() {
        for aligns in [vec!["Main Road".to_string()], Vec::new()] {
            let mut d = prof_import_dialog(aligns);
            assert!(prof_import_options(&d).is_none());
            let CommandStep::Dispatch(line) = prof_import_submit(&mut d, "/tmp/pvis.csv", None) else { panic!("expected a Dispatch") };
            assert_eq!(line, "RD_PROFIMPORT /tmp/pvis.csv");
        }
    }

    /// A path or name the typed line can't carry keeps the dialog open with
    /// what was submitted.
    #[test]
    fn prof_import_dialog_refuses_what_the_line_cannot_carry() {
        // A relative path whose first word looks like KEY=value.
        let mut d = prof_import_dialog(vec!["Main Road".into(), "Side Street".into()]);
        assert!(matches!(prof_import_submit(&mut d, "data=1.csv", Some(1)), CommandStep::NeedPoint));
        let def = d.modal_dialog().expect("the dialog is open");
        let controls: Vec<_> = def.rows.iter().flat_map(|r| &r.controls).collect();
        assert!(controls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.contains("can't carry"))));
        assert!(controls.iter().any(|c| matches!(c, DialogControl::FilePicker { default_path, .. } if default_path == "data=1.csv")));
        // Spaces collapse on the typed line: a doubled space can't be carried.
        assert!(matches!(prof_import_submit(&mut d, "/home/me/my  profile.csv", Some(1)), CommandStep::NeedPoint));
        assert!(matches!(prof_import_submit(&mut d, "/tmp/pvis.csv", Some(0)), CommandStep::Dispatch(_)));
        // Two spellings the line would read as the other alignment: refused.
        let mut d = prof_import_dialog(vec!["Old Ground".into(), "Old_Ground".into()]);
        assert!(matches!(prof_import_submit(&mut d, "/tmp/pvis.csv", Some(0)), CommandStep::NeedPoint));
        let def = d.modal_dialog().unwrap();
        assert!(def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.contains("would read the alignment as 'Old_Ground'"))));
    }

    fn prof_pick_project(tag: &str, alignments: &[&str]) -> Project {
        let p = crate::project::tests::temp_project(tag);
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)];
        for a in alignments {
            p.save_alignment(&AlignmentData { name: Some((*a).into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        }
        p
    }

    fn save_profile(p: &Project, name: &str, alignment: &str, source: civil_engine::profile::Source) {
        p.save_profile(&civil_engine::profile::ProfileData { name: name.into(), alignment: alignment.into(), desc: None, source, pvis: vec![], gaps: vec![], offset_of: None, superimposed_of: None }).unwrap();
    }

    fn prof_pick_submit(d: &mut ProfilePickDialog, choice: usize) -> CommandStep {
        let v = [("profile".to_string(), DialogValue::Choice { index: choice, text: String::new() })];
        d.on_dialog_response(DialogResponse::Submitted(v.into_iter().collect()))
    }

    fn prof_pick_line(d: &mut ProfilePickDialog, choice: usize) -> String {
        match prof_pick_submit(d, choice) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}: {:?}", d.error),
        }
    }

    /// The bare buttons ask only when there are several design profiles; a
    /// surface profile or a single design profile keeps the old path.
    #[test]
    fn profile_pick_dialog_asks_only_with_several_design_profiles() {
        use civil_engine::profile::Source;
        let p = prof_pick_project("profpick", &["Main Road", "Ramp"]);
        assert!(ProfilePickDialog::from_project(&p, false).is_none());
        // A surface profile is not a design profile: still nothing to ask.
        save_profile(&p, "EG", "Main Road", Source::Surface { surface: "EG".into(), offset: 0.0 });
        assert!(ProfilePickDialog::from_project(&p, false).is_none());
        save_profile(&p, "FG", "Main Road", Source::Layout);
        assert!(ProfilePickDialog::from_project(&p, false).is_none(), "one behaves as before");
        save_profile(&p, "FG", "Ramp", Source::Layout);
        let d = ProfilePickDialog::from_project(&p, true).unwrap();
        assert!(d.apply && d.choice == 0);
        assert_eq!(d.profiles, [("FG".to_string(), "Main Road".to_string()), ("FG".into(), "Ramp".into())]);
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Apply PVI table", "Apply"));
        let ctrls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let choice = ctrls.iter().find_map(|c| match c {
            DialogControl::Choice { id, options, default_index, .. } if id == "profile" => Some((options.clone(), *default_index)),
            _ => None,
        });
        assert_eq!(choice, Some((vec!["FG (Main Road)".to_string(), "FG (Ramp)".into()], 0)));
        let e = ProfilePickDialog::from_project(&p, false).unwrap();
        let def = e.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("PVI table", "Open"));
    }

    /// OK dispatches the typed form naming the profile and its alignment
    /// (so two alignments sharing a profile name stay apart); the typed
    /// parser reads both back.
    #[test]
    fn profile_pick_dialog_lines() {
        use civil_engine::profile::Source;
        let p = prof_pick_project("profpicklines", &["Main Road", "Ramp"]);
        save_profile(&p, "FG", "Main Road", Source::Layout);
        save_profile(&p, "FG", "Ramp", Source::Layout);
        let mut d = ProfilePickDialog::from_project(&p, false).unwrap();
        let line = prof_pick_line(&mut d, 1);
        assert_eq!(line, "RD_PROFEDIT FG ALIGN=Ramp");
        let (name, align) = profile_args(line.strip_prefix("RD_PROFEDIT ").unwrap()).unwrap();
        assert_eq!((name.as_str(), align.as_deref()), ("FG", Some("Ramp")));
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let mut d = ProfilePickDialog::from_project(&p, true).unwrap();
        assert_eq!(prof_pick_line(&mut d, 0), "RD_PROFAPPLY FG ALIGN=Main_Road");
        assert!(d.prompt().contains("RD_PROFAPPLY"));
        let mut d = ProfilePickDialog::from_project(&p, false).unwrap();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// A profile name or alignment the typed line would read as another
    /// object reopens the dialog with the choice kept.
    #[test]
    fn profile_pick_dialog_refusals() {
        use civil_engine::profile::Source;
        let p = prof_pick_project("profpickmisread", &["Main Road"]);
        // Both spellings stored: `_` would read the other one.
        save_profile(&p, "Main St", "Main Road", Source::Layout);
        save_profile(&p, "Main_St", "Main Road", Source::Layout);
        let mut d = ProfilePickDialog::from_project(&p, false).unwrap();
        assert_eq!(d.profiles.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["Main St", "Main_St"]);
        assert!(matches!(prof_pick_submit(&mut d, 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("would read 'Main_St'"), "{:?}", d.error);
        assert_eq!(d.choice, 0, "kept");
        assert!(d.modal_dialog().unwrap().rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not opened:"))));
        // The other one dispatches.
        let mut d2 = ProfilePickDialog::from_project(&p, false).unwrap();
        assert_eq!(prof_pick_line(&mut d2, 1), "RD_PROFEDIT Main_St ALIGN=Main_Road");
        // Names the line can't carry are refused by the dialog itself.
        let project = |p: &Project| Project { name: p.name.clone(), dir: p.dir.clone() };
        for (name, align) in [("A=B", "Main Road"), ("FG", "A=B"), (" Main", "Main Road")] {
            let mut d = ProfilePickDialog::new(vec![("FG".into(), "Main Road".into()), (name.into(), align.into())], project(&p), false);
            assert!(matches!(prof_pick_submit(&mut d, 1), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
            assert_eq!(d.choice, 1);
        }
    }

    /// Two alignments whose names `_` reads alike: the line names the
    /// chosen profile's alignment and is read back, so the other is refused.
    #[test]
    fn profile_pick_dialog_alignment_read_back() {
        use civil_engine::profile::Source;
        let p = prof_pick_project("profpickalign", &["Old Ground", "Old_Ground"]);
        for a in ["Old Ground", "Old_Ground"] {
            save_profile(&p, "FG", a, Source::Layout);
        }
        let mut d = ProfilePickDialog::from_project(&p, false).unwrap();
        // "Old Ground" sorts before "Old_Ground".
        assert_eq!(d.profiles[0], ("FG".to_string(), "Old Ground".to_string()));
        assert!(matches!(prof_pick_submit(&mut d, 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("would read 'FG' (Old_Ground)"), "{:?}", d.error);
        // The other alignment's profile dispatches.
        let mut d2 = ProfilePickDialog::from_project(&p, false).unwrap();
        assert_eq!(prof_pick_line(&mut d2, 1), "RD_PROFEDIT FG ALIGN=Old_Ground");
    }

    /// The project the dialogs hold: a copy, as the command makes it.
    fn dialog_project(p: &Project) -> Project {
        Project { name: p.name.clone(), dir: p.dir.clone() }
    }

    /// The dispatch line the command builds: the profile's fingerprint at
    /// open, so the apply refuses a profile saved while the dialog is open.
    fn pvi_dispatch(p: &Project, pr: &civil_engine::profile::ProfileData) -> String {
        let expect = source_fingerprint(&[p.core().profile_path(&pr.alignment, &pr.name)]);
        format!("RD_PROFAPPLY {} ALIGN={} EXPECT={expect}", carried_token(&pr.name).unwrap(), carried_token(&pr.alignment).unwrap())
    }

    /// An RD_PROFEDIT dialog on "FG" (two PVIs) of "Main Road", its table
    /// file written as the command opens it.
    fn pvi_dialog(tag: &str) -> (ProfEditDialog, std::path::PathBuf) {
        use civil_engine::profile::{Pvi, ProfileData, Source};
        let p = prof_pick_project(tag, &["Main Road"]);
        let pr = ProfileData {
            name: "FG".into(),
            alignment: "Main Road".into(),
            source: Source::Layout,
            pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 101.0)],
            ..Default::default()
        };
        p.save_profile(&pr).unwrap();
        let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
        let path = proftable_path(&p, &pr);
        crate::proftable::write(&path, &pr.pvis).unwrap();
        let rows = crate::proftable::rows(&pr.pvis).unwrap();
        let dispatch = pvi_dispatch(&p, &pr);
        let d = ProfEditDialog { pr, a, path: path.clone(), rows, notice: None, dispatch, error: None, closed: false, project: dialog_project(&p) };
        (d, path)
    }

    fn pvi_submit(rows: Vec<Vec<String>>) -> DialogResponse {
        DialogResponse::Submitted([("table".to_string(), DialogValue::Table(rows))].into_iter().collect())
    }

    fn pvi_table_of(def: &DialogDef) -> (&Vec<String>, &Vec<Vec<String>>) {
        def.rows
            .iter()
            .flat_map(|r| &r.controls)
            .find_map(|c| match c {
                DialogControl::Table { id, headers, rows, .. } if id == "table" => Some((headers, rows)),
                _ => None,
            })
            .expect("the PVI table")
    }

    #[test]
    fn prof_edit_dialog_shows_the_pvi_table() {
        let (d, path) = pvi_dialog("pviedit-show");
        let def = d.modal_dialog().expect("the dialog is offered");
        assert_eq!(def.title, "PVI table of 'FG' (Main Road)");
        assert_eq!(def.submit_label, "OK", "the dialog's button is the default OK");
        let (headers, rows) = pvi_table_of(&def);
        assert_eq!(headers, &crate::proftable::HEADERS.iter().map(|h| h.to_string()).collect::<Vec<_>>());
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][1], "0.000");
        assert_eq!(rows[1][2], "101.000");
        assert!(path.exists(), "opening writes the export");
        assert_eq!(d.prompt(), "RD_PROFEDIT  PVI table of 'FG' (Main Road):");
    }

    #[test]
    fn prof_edit_ok_writes_the_table_and_dispatches_apply() {
        let (mut d, path) = pvi_dialog("pviedit-ok");
        let mut rows = d.rows.clone();
        rows[1][2] = "102.500".into();
        match d.on_dialog_response(pvi_submit(rows)) {
            CommandStep::Dispatch(s) => {
                let t = split_dialog_tokens(s.strip_prefix("RD_PROFAPPLY ").unwrap()).unwrap();
                assert_eq!(t.args, "FG ALIGN=Main_Road", "{s}");
                assert_eq!(t.expect, Some(source_fingerprint(&[d.project.core().profile_path(&d.pr.alignment, &d.pr.name)])), "{s}");
                assert_eq!(t.table, Some(source_fingerprint(&[path.clone()])), "TABLE= is the file just written: {s}");
            }
            _ => panic!("OK applies through RD_PROFAPPLY"),
        }
        assert!(d.modal_dialog().is_none(), "the dialog doesn't open again after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let pvis = crate::proftable::read(&path).unwrap();
        assert!((pvis[1].elevation - 102.5).abs() < 1e-9);
    }

    /// The PVI dialog's rows and a profile window Save in another process
    /// (#2476): OK does not apply the rows it showed over the window's
    /// change. The dialog keeps itself open with the current rows, writes no
    /// table file, and its dispatch line's fingerprint refuses a stale line.
    #[test]
    fn prof_edit_refuses_rows_over_a_profile_saved_while_it_was_open() {
        use crate::commands::profiles_hunt::{hunt_project, reloaded, save_design, with_config, TestHost};
        use civil_engine::profile::Pvi;
        let p = hunt_project("pviedit-race", 200.0, false, 10.0);
        save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 101.0)]);
        let pr = find_profile(&p, "FG", None).unwrap();
        let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
        let path = proftable_path(&p, &pr);
        crate::proftable::write(&path, &pr.pvis).unwrap();
        let rows = crate::proftable::rows(&pr.pvis).unwrap();
        let old_expect = source_fingerprint(&[p.core().profile_path(&pr.alignment, &pr.name)]);
        let dispatch = pvi_dispatch(&p, &pr);
        let mut d = ProfEditDialog { pr: pr.clone(), a, path: path.clone(), rows: rows.clone(), notice: None, dispatch, error: None, closed: false, project: dialog_project(&p) };
        // The profile window saves a moved PVI while the dialog waits.
        let mut moved = pr.clone();
        moved.pvis[1] = Pvi::new(110.0, 102.0);
        p.save_profile(&moved).unwrap();
        // OK with the rows on screen: kept open, nothing written.
        assert!(matches!(d.on_dialog_response(pvi_submit(rows)), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("changed while this dialog was open"), "{:?}", d.error);
        let def = d.modal_dialog().expect("the dialog stays open");
        let (_, shown) = pvi_table_of(&def);
        assert_eq!((shown[1][1].as_str(), shown[1][2].as_str()), ("110.000", "102.000"), "the current rows are shown");
        assert_eq!(crate::proftable::read(&path).unwrap(), pr.pvis, "the table file is not rewritten with the stale rows");
        // OK again, with the current rows, applies cleanly.
        let current = shown.clone();
        let line = dispatched(d.on_dialog_response(pvi_submit(current)));
        assert!(line.starts_with("RD_PROFAPPLY FG ALIGN=Main_Road EXPECT="), "{line}");
        let mut host = TestHost::new();
        with_config(&p, || prof_apply(&mut host, line.strip_prefix("RD_PROFAPPLY ").unwrap()));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(host.infos.last().unwrap().contains("has no changes"), "{:?}", host.infos);
        // A line kept from before the change is refused by its fingerprint.
        let mut host = TestHost::new();
        with_config(&p, || prof_apply(&mut host, &format!("FG ALIGN=Main_Road EXPECT={old_expect}")));
        assert!(host.errors.iter().any(|e| e.contains("changed while its PVI table was open")), "{:?}", host.errors);
        let kept = reloaded(&p).profiles("Main Road").into_iter().find(|q| q.name == "FG").unwrap();
        assert_eq!(kept.pvis[1], Pvi::new(110.0, 102.0), "the window's save is kept");
    }

    /// Hunt 33: the PVI table file the dialog wrote at OK is removed when
    /// its apply is refused, so nothing applies it later over the window's
    /// Save; a file edited since is kept.
    #[test]
    fn a_refused_pvi_dialog_line_removes_the_table_it_wrote() {
        use crate::commands::profiles_hunt::{hunt_project, save_design, with_config, TestHost};
        use civil_engine::profile::Pvi;
        let p = hunt_project("pviedit-refused-drop", 200.0, false, 10.0);
        save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 101.0)]);
        let pr = find_profile(&p, "FG", None).unwrap();
        let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
        let path = proftable_path(&p, &pr);
        crate::proftable::write(&path, &pr.pvis).unwrap();
        let rows = crate::proftable::rows(&pr.pvis).unwrap();
        let dispatch = pvi_dispatch(&p, &pr);
        let mut d = ProfEditDialog { pr: pr.clone(), a, path: path.clone(), rows: rows.clone(), notice: None, dispatch, error: None, closed: false, project: dialog_project(&p) };
        let line = dispatched(d.on_dialog_response(pvi_submit(rows)));
        assert!(path.exists(), "OK wrote the table");
        // The profile window saves a moved PVI before the line runs.
        let mut moved = pr.clone();
        moved.pvis[1] = Pvi::new(110.0, 102.0);
        p.save_profile(&moved).unwrap();
        let saved = std::fs::read(p.core().profile_path(&pr.alignment, &pr.name)).unwrap();
        let mut host = TestHost::new();
        with_config(&p, || prof_apply(&mut host, line.strip_prefix("RD_PROFAPPLY ").unwrap()));
        assert!(host.errors.iter().any(|e| e.contains("changed while its PVI table was open")), "{:?}", host.errors);
        assert!(!path.exists(), "the refused dialog's table file is removed");
        assert_eq!(std::fs::read(p.core().profile_path(&pr.alignment, &pr.name)).unwrap(), saved);
        // The bare form now has no file to read, so nothing is applied.
        let mut host = TestHost::new();
        with_config(&p, || prof_apply(&mut host, "FG"));
        assert!(!host.errors.is_empty(), "no table file to apply");
        assert_eq!(std::fs::read(p.core().profile_path(&pr.alignment, &pr.name)).unwrap(), saved);
        // A file edited since the dialog wrote it is kept by the refusal.
        std::fs::write(&path, "hand edit\n").unwrap();
        let mut host = TestHost::new();
        with_config(&p, || prof_apply(&mut host, line.strip_prefix("RD_PROFAPPLY ").unwrap()));
        assert!(host.errors.iter().any(|e| e.contains("edited since")), "{:?}", host.errors);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hand edit\n", "the hand edit is kept");
    }

    /// An added row is a PVI; rows are renumbered on OK. A bad one reopens
    /// the dialog with the error and the typed rows, and the file is
    /// untouched.
    #[test]
    fn prof_edit_adds_rows_and_refuses_bad_ones() {
        let (mut d, path) = pvi_dialog("pviedit-add");
        let mut rows = d.rows.clone();
        rows.push(vec!["".into(), "150.000".into(), "103.000".into(), String::new(), String::new(), String::new(), String::new(), String::new(), String::new(), String::new(), String::new()]);
        assert!(matches!(d.on_dialog_response(pvi_submit(rows)), CommandStep::Dispatch(_)));
        assert_eq!(crate::proftable::read(&path).unwrap().len(), 3);
        // A bad table in a fresh dialog: the error keeps the typed rows.
        let (mut d, path) = pvi_dialog("pviedit-bad");
        let old = std::fs::read_to_string(&path).unwrap();
        let mut rows = d.rows.clone();
        rows[1][1] = "0.000".into();
        assert!(matches!(d.on_dialog_response(pvi_submit(rows)), CommandStep::NeedPoint));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old, "the table is untouched");
        assert!(d.error.as_deref().unwrap().contains("PVI stations must increase"), "{:?}", d.error);
        assert!(d.prompt().contains("PVI stations must increase"));
        let def = d.modal_dialog().expect("the dialog opens again");
        assert!(def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
        let (_, back) = pvi_table_of(&def);
        assert_eq!(back[1][1], "0.000");
        // Delete down to one PVI: refused, nothing written.
        let mut rows = d.rows.clone();
        rows.truncate(1);
        assert!(matches!(d.on_dialog_response(pvi_submit(rows)), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("at least 2 PVIs"), "{:?}", d.error);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
    }

    /// A table file whose rows do not form a profile (the user is fixing
    /// one) still opens in the dialog, which says it is unapplied; its OK
    /// then reopens with the error instead of failing to open at all.
    #[test]
    fn prof_edit_opens_on_a_table_that_does_not_form_a_profile() {
        use crate::commands::profiles_hunt::{hunt_project, save_design, with_config, TestHost};
        use civil_engine::profile::Pvi;
        let p = hunt_project("pviedit-badfile", 200.0, false, 10.0);
        save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 101.0)]);
        let mut host = TestHost::new();
        with_config(&p, || prof_edit(&mut host, "FG"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let pr = find_profile(&p, "FG", None).unwrap();
        let path = proftable_path(&p, &pr);
        std::fs::write(&path, "PVI,Station,Elevation\n1,0.000,100.000\n2,0.000,101.000\n").unwrap();
        let mut host = TestHost::new();
        with_config(&p, || prof_edit(&mut host, "FG"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let pr = find_profile(&p, "FG", None).unwrap();
        let (rows, notice) = pvi_rows_to_open(&mut host, &p, &pr, &path).unwrap();
        assert!(notice.as_deref().unwrap_or("").contains("changes not applied"), "{notice:?}");
        assert_eq!((rows[1][1].as_str(), rows[1][2].as_str()), ("0.000", "101.000"));
        let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
        let dispatch = pvi_dispatch(&p, &pr);
        let mut d = ProfEditDialog { pr, a, path: path.clone(), rows: rows.clone(), notice, dispatch, error: None, closed: false, project: dialog_project(&p) };
        assert!(matches!(d.on_dialog_response(pvi_submit(rows)), CommandStep::NeedPoint), "the dialog reopens with the error");
        assert!(d.error.as_deref().unwrap().contains("PVI stations must increase"), "{:?}", d.error);
        assert!(d.modal_dialog().is_some());
    }

    #[test]
    fn prof_edit_cancel_changes_nothing() {
        let (mut d, path) = pvi_dialog("pviedit-cancel");
        let old = std::fs::read_to_string(&path).unwrap();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// The PVI cells show 3 decimals but the profile keeps its exact values
    /// (#2275): OK with no edits changes nothing (no save, no detach, and a
    /// reopen never claims "changes not applied"), and an edited cell applies
    /// while its row's untouched values stay exact.
    #[test]
    fn prof_edit_ok_with_no_edits_keeps_exact_values_and_saves_nothing() {
        use crate::commands::profiles_hunt::{hunt_project, reloaded, save_design, with_config, TestHost};
        use civil_engine::profile::{ProfileData, ProfileLink, Pvi, Source};
        let p = hunt_project("pviedit-exact", 200.0, false, 10.0);
        let pvis = vec![Pvi::new(0.0, 100.0004), Pvi::new(100.1234, 101.9876), Pvi::new(200.0, 100.0)];
        save_design(&p, "FG", pvis.clone());
        let link = ProfileLink { parent: "FG".into(), dz: -0.5 };
        p.save_profile(&ProfileData {
            name: "Edge".into(),
            alignment: "Main Road".into(),
            source: Source::Layout,
            pvis: civil_engine::profile_edit::offset_pvis(&pvis, -0.5),
            offset_of: Some(link.clone()),
            ..Default::default()
        })
        .unwrap();
        let pr = find_profile(&p, "FG", None).unwrap();
        let path = proftable_path(&p, &pr);
        let mut host = TestHost::new();
        let (rows, notice) = pvi_rows_to_open(&mut host, &p, &pr, &path).unwrap();
        assert!(host.infos.is_empty(), "a current table is not called unapplied: {:?}", host.infos);
        assert!(notice.is_none());
        assert_eq!((rows[1][1].as_str(), rows[1][2].as_str()), ("100.123", "101.988"), "the cells show 3 decimals");
        let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
        let json = p.core().profile_path("Main Road", "FG");
        let before = std::fs::read(&json).unwrap();
        let dispatch = pvi_dispatch(&p, &pr);
        let mut d = ProfEditDialog { pr: pr.clone(), a, path: path.clone(), rows: rows.clone(), notice, dispatch, error: None, closed: false, project: dialog_project(&p) };
        assert!(matches!(d.on_dialog_response(pvi_submit(rows.clone())), CommandStep::Dispatch(_)));
        with_config(&p, || prof_apply(&mut host, "FG"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(host.infos.last().unwrap().contains("has no changes"), "{:?}", host.infos);
        assert_eq!(std::fs::read(&json).unwrap(), before, "the profile is not saved (so nothing is detached or rebuilt)");
        let after = reloaded(&p);
        let profiles = after.profiles("Main Road");
        assert_eq!(profiles.iter().find(|q| q.name == "FG").unwrap().pvis, pvis, "the exact values are kept");
        assert_eq!(profiles.iter().find(|q| q.name == "Edge").unwrap().offset_of, Some(link), "the offset profile still follows");
        // Reopening is not "changes not applied": only the display rounds.
        let (_, notice) = pvi_rows_to_open(&mut TestHost::new(), &p, &find_profile(&p, "FG", None).unwrap(), &path).unwrap();
        assert!(notice.is_none());
        // An edit applies; the row's untouched values stay exact.
        let mut edited = rows;
        edited[1][2] = "102.000".into();
        let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
        let dispatch = pvi_dispatch(&p, &pr);
        let mut d = ProfEditDialog { pr, a, path, rows: edited.clone(), notice: None, dispatch, error: None, closed: false, project: dialog_project(&p) };
        assert!(matches!(d.on_dialog_response(pvi_submit(edited)), CommandStep::Dispatch(_)));
        with_config(&p, || prof_apply(&mut host, "FG"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let fg = reloaded(&p).profiles("Main Road").into_iter().find(|q| q.name == "FG").unwrap();
        assert_eq!((fg.pvis[1].station, fg.pvis[1].elevation), (100.1234, 102.0));
        assert_eq!((fg.pvis[0].elevation, fg.pvis[2].elevation), (100.0004, 100.0));
    }

    /// A PVI table older than the profile is stale, not an edit (#2275): the
    /// dialog shows the profile's current rows and says so, the file is kept
    /// until OK, and neither OK nor a typed apply reverts the change.
    #[test]
    fn prof_edit_shows_current_rows_for_a_stale_table_and_keeps_it_until_ok() {
        use crate::commands::profiles_hunt::{hunt_project, reloaded, save_design, with_config, TestHost};
        use civil_engine::profile::Pvi;
        let p = hunt_project("pviedit-stale", 200.0, false, 10.0);
        save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 101.0), Pvi::new(200.0, 100.0)]);
        let mut host = TestHost::new();
        with_config(&p, || prof_edit(&mut host, "FG"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let path = proftable_path(&p, &find_profile(&p, "FG", None).unwrap());
        let exported = std::fs::read_to_string(&path).unwrap();
        // RD_PVIMOVE moves a PVI: the profile is written after the table.
        let mut pr = find_profile(&p, "FG", None).unwrap();
        pr.pvis[1] = Pvi::new(110.0, 102.0);
        p.save_profile(&pr).unwrap();
        let f = std::fs::File::options().write(true).open(&path).unwrap();
        f.set_times(std::fs::FileTimes::new().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))).unwrap();
        drop(f);
        let mut host = TestHost::new();
        with_config(&p, || prof_edit(&mut host, "FG"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(host.infos.iter().any(|l| l.contains("older than the profile")), "{:?}", host.infos);
        assert!(!host.infos.iter().any(|l| l.contains("changes not applied")), "{:?}", host.infos);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), exported, "the stale file is kept until OK");
        // A typed apply on the stale table would revert the move: refused.
        let mut host = TestHost::new();
        with_config(&p, || prof_apply(&mut host, "FG"));
        assert!(host.errors.iter().any(|e| e.contains("older than the profile")), "{:?}", host.errors);
        assert_eq!(reloaded(&p).profiles("Main Road").into_iter().find(|q| q.name == "FG").unwrap().pvis[1], Pvi::new(110.0, 102.0));
        // The dialog shows the current rows and says why; its OK rewrites the
        // file with them, and the apply then finds nothing to change.
        let pr = find_profile(&p, "FG", None).unwrap();
        let (rows, notice) = pvi_rows_to_open(&mut host, &p, &pr, &path).unwrap();
        assert!(notice.as_deref().unwrap_or("").contains("older than the profile"), "{notice:?}");
        assert_eq!((rows[1][1].as_str(), rows[1][2].as_str()), ("110.000", "102.000"), "the current rows are shown");
        let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
        let dispatch = pvi_dispatch(&p, &pr);
        let mut d = ProfEditDialog { pr, a, path: path.clone(), rows: rows.clone(), notice, dispatch, error: None, closed: false, project: dialog_project(&p) };
        assert!(matches!(d.on_dialog_response(pvi_submit(rows)), CommandStep::Dispatch(_)));
        assert!(std::fs::read_to_string(&path).unwrap().contains("110.000"), "OK rewrites the file with the current rows");
        let mut host = TestHost::new();
        with_config(&p, || prof_apply(&mut host, "FG"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(host.infos.last().unwrap().contains("has no changes"), "{:?}", host.infos);
        assert_eq!(reloaded(&p).profiles("Main Road").into_iter().find(|q| q.name == "FG").unwrap().pvis[1], Pvi::new(110.0, 102.0), "the move is not reverted");
    }

    /// Bad typed arguments to the profile commands: refused with a message,
    /// never a panic.
    #[test]
    fn bad_profile_arguments_are_refused() {
        for a in ["X=1", "NAME=x X=1"] {
            assert!(profile_opts(a, &["NAME"]).is_err(), "profile_opts({a:?})");
        }
        assert!(profile_opts("FG NAME=New ALIGN=Main", &["NAME"]).is_ok());
        for v in ["nan", "inf", "-inf", "1e400", "x", ""] {
            let opts = vec![("STEP".to_string(), v.to_string())];
            assert!(opt_num(&opts, "STEP").is_err(), "opt_num(STEP={v:?})");
        }
        for a in ["", " ", "=", "==", "#", "#zz", "\u{feff}", "é=1", "A=B=C", "--", "\u{0}"] {
            let _ = profile_opts(a, &["NAME", "STEP"]);
        }
    }
}

#[cfg(test)]
mod frame_preview_tests {
    use super::*;

    /// Break 3: the corner pick shows the frame the view will take, sized
    /// by the same `Frame` the draw uses; several views show the corner.
    #[test]
    fn the_corner_pick_shows_the_views_frame() {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 400.0), None)];
        let a = Alignment::new(&AlignmentData { name: Some("A".into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let mut v = crate::pview::ProfileView::new("V 1", "A", [0.0, 0.0]);
        (v.vexag, v.datum, v.height) = (10.0, Some(100.0), Some(8.0));
        assert_eq!(view_size(&a, &[], &v), (400.0, 80.0));
        let mut pk = PickViewOrigin { args: "A".into(), size: Some(view_size(&a, &[], &v)) };
        let wires = pk.on_cursor_move([50.0, 60.0, 0.0]);
        match &wires[0] {
            PreviewWire::Polyline { points, .. } => assert_eq!(points[2], [450.0, 140.0, 0.0], "the far corner"),
            other => panic!("{other:?}"),
        }
        assert_eq!(wires.len(), 2, "the frame and the corner mark");
        assert_eq!(PickViewOrigin { args: "A".into(), size: None }.on_cursor_move([0.0; 3]).len(), 1, "the corner mark alone");
    }
}
