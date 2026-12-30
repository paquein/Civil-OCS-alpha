//! Assembly, corridor and superelevation commands.

use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// The group named by GROUP=, or the alignment's only group.
pub(super) fn sample_group(p: &Project, alignment: &str, opts: &mut Vec<(String, String)>) -> Result<civil_engine::section::SampleLines, String> {
    let wanted = opts.iter().position(|(k, _)| k == "GROUP").map(|i| opts.remove(i).1);
    let mut groups = p.sample_groups(alignment);
    match wanted {
        Some(w) => {
            let names: Vec<&str> = groups.iter().map(|g| g.name.as_str()).collect();
            let i = find_named(&names, &w).ok_or_else(|| format!("'{alignment}' has no sample line group '{}'", w.replace('_', " ")))?;
            Ok(groups.swap_remove(i))
        }
        None if groups.len() == 1 => Ok(groups.into_iter().next().unwrap()),
        None if groups.is_empty() => Err(sample_lines_first(alignment)),
        None => Err(format!(
            "'{alignment}' has several sample line groups; name one with GROUP= ({})",
            groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// Sections of every project surface along a group's lines.
pub(super) fn group_sections(p: &Project, a: &Alignment, g: &civil_engine::section::SampleLines) -> Result<(Vec<civil_engine::section::SampleLine>, Vec<civil_engine::surface::SurfaceData>), String> {
    let lines = g.lines(a).map_err(|e| e.to_string())?;
    Ok((lines, p.surfaces()))
}

/// Draw (or redraw) the plan lines of a group and its section views, if any.
pub(super) fn draw_group(host: &mut dyn HostApi, p: &Project, a: &Alignment, g: &civil_engine::section::SampleLines) -> Result<(usize, usize), String> {
    draw_group_counted(host, p, a, g).map(|(lines, views, _)| (lines, views))
}

/// [`draw_group`], with how the views' projected objects fared
/// (`RD_SECTIONPROJECT`).
pub(super) fn draw_group_counted(host: &mut dyn HostApi, p: &Project, a: &Alignment, g: &civil_engine::section::SampleLines) -> Result<(usize, usize, crate::sproj::Counts), String> {
    let (lines, surfaces) = group_sections(p, a, g)?;
    draw::ensure_layers(host);
    let set = p.label_set_for(&g.alignment);
    let tag = Tag::sample_lines(&g.alignment, &g.name);
    draw::erase_tagged(host, &crate::sview::SECTION_LAYERS, &tag);
    // The labels already in the drawing (alignment labels, other views)
    // stay legible: a station label that would land on one is left out.
    let avoid = crate::plabel::document_texts(host);
    draw::add_tagged(host, crate::sview::plan_entities(&lines, set.station_format, set.text_height, &avoid), &tag);
    let drawn = {
        let found = |hs: &[String]| host_objects(&*host, hs);
        section_view_entities_of(p, a, g, &lines, &surfaces, &found)
    };
    let Some((entities, counts)) = drawn else {
        return Ok((lines.len(), 0, Default::default()));
    };
    let tag = Tag::section_views(&g.alignment, &g.name);
    draw::erase_tagged(host, &crate::sview::SECTION_LAYERS, &tag);
    draw::add_tagged(host, entities, &tag);
    Ok((lines.len(), lines.len(), counts))
}

/// The drawing objects with these handles (hex) that are still there.
pub(super) fn host_objects(host: &dyn HostApi, handles: &[String]) -> Vec<EntityType> {
    let hs: Vec<Handle> = handles.iter().filter_map(|h| u64::from_str_radix(h, 16).ok()).map(Handle::from).collect();
    host.entities_batch(&hs).unwrap_or_default().into_iter().flatten().collect()
}

/// Redraw what of a group is already drawn: its plan sample lines when
/// `plan`, its section views when `views`; the rest stays undrawn. The
/// group is built first, so a failure leaves the old drawing as it was.
pub(super) fn redraw_group(
    host: &mut dyn HostApi,
    p: &Project,
    a: &Alignment,
    g: &civil_engine::section::SampleLines,
    plan: bool,
    views: bool,
) -> Result<(), String> {
    let (lines, surfaces) = group_sections(p, a, g)?;
    let set = p.label_set_for(&g.alignment);
    let new_views = if views {
        let found = |hs: &[String]| host_objects(&*host, hs);
        section_view_entities_of(p, a, g, &lines, &surfaces, &found).map(|d| d.0)
    } else {
        None
    };
    draw::ensure_layers(host);
    if plan {
        let tag = Tag::sample_lines(&g.alignment, &g.name);
        draw::erase_tagged(host, &crate::sview::SECTION_LAYERS, &tag);
        let avoid = crate::plabel::document_texts(host);
        draw::add_tagged(host, crate::sview::plan_entities(&lines, set.station_format, set.text_height, &avoid), &tag);
    }
    if views {
        let tag = Tag::section_views(&g.alignment, &g.name);
        draw::erase_tagged(host, &crate::sview::SECTION_LAYERS, &tag);
        if let Some(entities) = new_views {
            draw::add_tagged(host, entities, &tag);
        }
    }
    Ok(())
}

/// The entities of a group's section views as the project has them now, or
/// `None` when the group has no section views. Nothing is drawn or erased:
/// the history watcher draws them through its own sender. `found` looks up
/// the projected drawing objects (`RD_SECTIONPROJECT OBJ=`) by handle.
pub(crate) fn section_view_entities(p: &Project, a: &Alignment, g: &civil_engine::section::SampleLines, found: &dyn Fn(&[String]) -> Vec<EntityType>) -> Result<Option<Vec<EntityType>>, String> {
    if !has_section_views(p, g) {
        return Ok(None);
    }
    let (lines, surfaces) = group_sections(p, a, g)?;
    Ok(section_view_entities_of(p, a, g, &lines, &surfaces, found).map(|d| d.0))
}

fn has_section_views(p: &Project, g: &civil_engine::section::SampleLines) -> bool {
    p.section_views().iter().any(|v| v.alignment.eq_ignore_ascii_case(&g.alignment) && v.group.eq_ignore_ascii_case(&g.name))
}

/// [`section_view_entities`] with the group's lines and surfaces already loaded.
fn section_view_entities_of(
    p: &Project,
    a: &Alignment,
    g: &civil_engine::section::SampleLines,
    lines: &[civil_engine::section::SampleLine],
    surfaces: &[civil_engine::surface::SurfaceData],
    found: &dyn Fn(&[String]) -> Vec<EntityType>,
) -> Option<(Vec<EntityType>, crate::sproj::Counts)> {
    let v = p.section_views().into_iter().find(|v| v.alignment.eq_ignore_ascii_case(&g.alignment) && v.group.eq_ignore_ascii_case(&g.name))?;
    let set = p.label_set_for(&g.alignment);
    // A volume surface's elevations are depths (comparison minus base),
    // not ground: cut as a surface it drew a line near elevation 0, and
    // every view grew to span from there to the road (hunt 3, Campbell: a
    // TIN volume surface over L200 turned 640 section view entities into
    // 19 537, the views 1.7 km tall). The views leave them out, as a pipe
    // network's choice of ground does.
    let surf: Vec<_> = surfaces.iter().filter(|s| !s.definition.is_volume()).map(|s| (s.name.as_str(), &s.tin)).collect();
    let sections = civil_engine::section::sections(lines, &surf);
    let (designs, shapes) = corridor_tops(p, a, surfaces, &g.alignment, lines);
    // Projected objects (RD_SECTIONPROJECT), placed again from the project
    // and the drawing as they are now.
    let (marks, mut counts) = if v.projects() {
        let objects = if v.objects.is_empty() { Vec::new() } else { found(&v.objects) };
        let (sources, missing) = crate::sproj::sources(p, &v, &objects);
        let (marks, counts) = crate::sproj::marks(lines, crate::sproj::swath(&v), &sources);
        (marks, crate::sproj::Counts { missing, ..counts })
    } else {
        Default::default()
    };
    // RD_RIVERRUN's water surfaces at the river's cross sections.
    let rivers = crate::rivdraw::results_on(p, &g.alignment);
    let stations: Vec<f64> = lines.iter().map(|l| l.station).collect();
    let waters = crate::rivdraw::section_waters(&rivers, &g.name, &stations);
    // RD_PIPENET's pipes crossing the sample lines.
    let nets = crate::pipedraw::all_networks(p);
    let pipes = crate::pipedraw::section_cuts(&nets, lines);
    // RD_CONFLICTS's markers when its alignment is this group's (U3).
    let conflicts = civil_engine::hydraulics::interference::load_conflicts(&p.dir)
        .filter(|s| crate::confdraw::shows_on(s, &g.alignment))
        .map(|s| crate::confdraw::section_marks(&s, lines))
        .unwrap_or_default();
    let (entities, outside) = crate::sview::view_entities_full(&v, g, lines, &sections, &designs, &shapes, &marks, &waters, &pipes, &conflicts, &set);
    counts.outside = outside;
    counts.placed = marks.iter().map(Vec::len).sum::<usize>() - outside;
    Some((entities, counts))
}

/// Everything a corridor needs from the project (loaded by
/// [`civil_engine::corridor_inputs`], as the composer's preview is).
pub(super) use civil_engine::corridor_inputs::CorridorInputs;

/// Names a corridor can use as its assembly: the project's composer copies.
pub(crate) fn corridor_assembly_names(p: &Project) -> Vec<String> {
    p.core().assembly_copies()
}

/// The real name of the composer copy `name` for a corridor, or the
/// project's only one when blank.
pub(super) fn find_corridor_assembly(p: &Project, name: &str) -> Result<String, String> {
    let names = corridor_assembly_names(p);
    let name = name.trim();
    if name.is_empty() {
        return match names.len() {
            0 => Err("The project has no assemblies. Save one from RD_COMPOSER (Assembly tab, Save to project).".into()),
            1 => Ok(names[0].clone()),
            _ => Err(format!("Name the assembly: {}.", names.join(", "))),
        };
    }
    match find_named(&names.iter().map(String::as_str).collect::<Vec<_>>(), name) {
        Some(i) => Ok(names[i].clone()),
        None if names.is_empty() => Err(format!(
            "No assembly '{}'. Save one from RD_COMPOSER (Assembly tab, Save to project).{}",
            name.replace('_', " "),
            civil_engine::project::unreadable_note("assembly", &p.damaged_assembly_files())
        )),
        None => Err(format!(
            "No assembly '{}' (assemblies: {}){}",
            name.replace('_', " "),
            names.join(", "),
            civil_engine::project::unreadable_note("assembly", &p.damaged_assembly_files())
        )),
    }
}

/// The composer's library folder, where RD_CORRIDOR finds library
/// assemblies. Tests never read the user's own: theirs is a folder that
/// does not exist, so only the built-in starters are offered.
pub(crate) fn library_folder() -> std::path::PathBuf {
    #[cfg(test)]
    return std::path::PathBuf::from("/nonexistent/civil-ocs-test-library");
    #[cfg(not(test))]
    civil_engine::starter::default_library_folder()
}

/// The library assemblies (the folder's, then the starters it lacks) the
/// project has no copy of: what RD_CORRIDOR can copy in.
pub(super) fn library_assembly_names(p: &Project, library: &std::path::Path) -> Vec<String> {
    let have = corridor_assembly_names(p);
    civil_engine::starter::library_choices(library).into_iter().filter(|n| !have.iter().any(|h| h.eq_ignore_ascii_case(n))).collect()
}

/// RD_CORRIDOR's `ASSEMBLY=`: a project copy ([`find_corridor_assembly`]),
/// else a library assembly to copy in first (`true`).
pub(super) fn corridor_assembly_or_library(p: &Project, name: &str, library: &std::path::Path) -> Result<(String, bool), String> {
    match find_corridor_assembly(p, name) {
        Ok(n) => Ok((n, false)),
        Err(e) => {
            let lib = library_assembly_names(p, library);
            match find_named(&lib.iter().map(String::as_str).collect::<Vec<_>>(), name.trim()) {
                Some(i) if !name.trim().is_empty() => Ok((lib[i].clone(), true)),
                _ => Err(e),
            }
        }
    }
}

/// Surfaces a corridor can daylight to: not a corridor's own surface, a
/// grading's or a volume surface (workflow review F6).
fn daylight_surface(s: &civil_engine::surface::SurfaceData) -> bool {
    use civil_engine::surface::Definition;
    !matches!(s.definition, Definition::Corridor { .. } | Definition::Grading { .. } | Definition::GridVolume { .. } | Definition::TinVolume { .. })
}

/// `SURF=` naming one of corridor `corridor`'s own surfaces is refused: it
/// would daylight to itself.
fn own_surface_refusal(p: &Project, corridor: &str, surface: &str) -> Result<(), String> {
    let own = p.surfaces().into_iter().any(|s| {
        s.name.eq_ignore_ascii_case(surface)
            && matches!(&s.definition, civil_engine::surface::Definition::Corridor { corridor: c, .. } if c.eq_ignore_ascii_case(corridor))
    });
    match own {
        true => Err(format!("Surface '{surface}' is built from corridor '{corridor}' itself; daylight to the ground surface instead")),
        false => Ok(()),
    }
}

pub(super) use civil_engine::corridor_inputs::ground_of;

/// The project's side of building corridor `c`, loaded once in the engine so
/// the composer's preview places what the rebuild will.
pub(super) fn corridor_inputs(p: &Project, c: &civil_engine::corridor::CorridorData, surfaces: &[civil_engine::surface::SurfaceData]) -> Result<CorridorInputs, String> {
    p.core().corridor_inputs(c, surfaces)
}

/// Per sample line, the top lines of the alignment's corridors there, and
/// their shape outlines (absolute elevations).
pub(crate) type SectionRuns = Vec<Vec<Vec<(f64, f64)>>>;
pub(crate) fn corridor_tops(p: &Project, a: &Alignment, surfaces: &[civil_engine::surface::SurfaceData], alignment: &str, lines: &[civil_engine::section::SampleLine]) -> (SectionRuns, Vec<crate::sview::Shapes>) {
    let mut out = vec![Vec::new(); lines.len()];
    let mut shapes = vec![Vec::new(); lines.len()];
    for c in p.corridors().into_iter().filter(|c| c.alignment.eq_ignore_ascii_case(alignment)) {
        let Ok(inp) = corridor_inputs(p, &c, surfaces) else { continue };
        let ground = inp.surface.as_ref().map(ground_of);
        let tg = inp.targets();
        inp.with_slots(|slotted, slines| {
            for (k, l) in lines.iter().enumerate() {
                let g = ground.as_ref().map(|g| g as civil_engine::corridor::GroundAt);
                if let Ok(Some(s)) = civil_engine::corridor::section_slotted(a, &inp.profile, slotted, &c, l.station, g, &tg, slines) {
                    out[k].push(civil_engine::corridor::top_line(&s));
                    shapes[k].extend(s.placed.shapes.iter().enumerate().map(|(i, (_, m, pts))| (m.clone(), s.placed.shape_info.get(i).and_then(|f| f.look.clone()), pts.iter().map(|&(x, y)| (x, s.grade + y)).collect())));
                }
            }
        });
    }
    (out, shapes)
}

/// A corridor built from the project, not yet written or drawn.
pub(crate) struct Rebuilt {
    pub(crate) sections: Vec<civil_engine::corridor::CorridorSection>,
    /// The corridor's surfaces with their TINs rebuilt from the sections.
    pub(crate) surfaces: Vec<civil_engine::surface::SurfaceData>,
    /// Output lines, one per surface warning or surface left as it was.
    pub(crate) lines: Vec<String>,
    /// Its RME quantities (SPEC F5.2): the coded elements and the earthwork
    /// per region, captured from these sections. `None` when they could
    /// not be measured (said in `lines`).
    pub(crate) rme: Option<civil_engine::rme_corridor::CorridorQuantities>,
    /// The corridor's stored name.
    pub(crate) name: String,
}

impl Rebuilt {
    /// Keep the capture in the project (`rme/corridors/<name>.json`), as
    /// every rebuild that is written does. A failed write is not the
    /// rebuild's failure: Export to RME measures the corridor again.
    ///
    /// When the quantities could not be measured (or written), the capture
    /// of the build before goes: it is another design's numbers, and Export
    /// to RME would send them as this one's. Without one the export
    /// measures the corridor itself and says why it can't.
    pub(crate) fn save_rme(&self, p: &Project) {
        let kept = self.rme.as_ref().is_some_and(|q| q.save(&p.dir).is_ok());
        if !kept {
            civil_engine::rme_corridor::remove(&p.dir, &self.name);
        }
    }
}

/// Build corridor `c` and the corridor surfaces that follow it, from the
/// project's files. Writes and draws nothing, so the OCS history watcher can
/// do the same on its worker. A corridor that does not build (a stored To
/// past a shortened alignment, a profile that is gone) is an `Err` with the
/// reason; its old files stay as they are. Profiles sampled from its surfaces
/// are not resampled here, so a corridor can't loop through its own target.
/// Hunt 2: Delete Alignment keeps the corridors that use the alignment.
/// Why such a corridor can't be rebuilt, in the same words wherever it is
/// tried (Rebuild, Export to RME, the rebuild after a save), rather than a
/// bare `No alignment named …` that reads like a typing mistake.
pub(crate) fn needs_its_alignment(p: &Project, c: &civil_engine::corridor::CorridorData) -> Result<(), String> {
    if p.alignment(&c.alignment).is_ok() {
        return Ok(());
    }
    Err(format!(
        "Corridor '{}' needs its alignment '{}', which is no longer in the project. Bring the alignment back from the version history (type RD_RESTORE LIST) or delete the corridor (RD_CORRDELETE).",
        c.name, c.alignment
    ))
}

pub(crate) fn rebuild_corridor(p: &Project, c: &civil_engine::corridor::CorridorData) -> Result<Rebuilt, String> {
    needs_its_alignment(p, c)?;
    let a = Alignment::new(&p.alignment(&c.alignment)?).map_err(|e| e.to_string())?;
    rebuild_corridor_on(p, &a, c)
}

fn rebuild_corridor_on(p: &Project, a: &Alignment, c: &civil_engine::corridor::CorridorData) -> Result<Rebuilt, String> {
    let surfaces = p.surfaces();
    let inp = corridor_inputs(p, c, &surfaces)?;
    let sections = inp.build(a, c)?;
    let mut out = Rebuilt { sections, surfaces: Vec::new(), lines: Vec::new(), rme: None, name: c.name.clone() };
    match inp.rme_quantities(&p.core(), a, c, &out.sections) {
        Ok(q) => out.rme = Some(q),
        Err(e) => out.lines.push(format!("  {}: its RME quantities were not measured: {e}", c.name)),
    }
    // B3: a daylight surface no piece uses is said, not silently ignored.
    out.lines.extend(inp.unused_surface(c).map(|w| format!("  {}: {w}", c.name)));
    // Its corridor surfaces follow it, each on its own link code (the top
    // when it has none). A code the new assembly no longer places keeps the
    // old surface and says why.
    for mut sd in surfaces.into_iter().filter(|sd| matches!(&sd.definition, civil_engine::surface::Definition::Corridor { corridor, .. } if corridor.eq_ignore_ascii_case(&c.name))) {
        let (code, opts) = match &sd.definition {
            civil_engine::surface::Definition::Corridor { code, boundary, overhang, .. } => (
                code.clone(),
                civil_engine::corridor::CorridorSurfaceOptions { boundary: boundary.clone(), overhang: *overhang },
            ),
            _ => (None, Default::default()),
        };
        // A boundary code the new assembly no longer places keeps the old
        // surface too, said as a gone code is.
        let codes = civil_engine::corridor::link_codes(&out.sections);
        let gone = opts.boundary.as_ref().and_then(|b| [&b.left, &b.right].into_iter().find(|c| !codes.iter().any(|k| k.eq_ignore_ascii_case(c))));
        if let Some(b) = gone {
            out.lines.push(format!("  Surface '{}' not rebuilt: boundary link code '{b}' is gone from corridor '{}'; it keeps its old surface.", sd.name, c.name));
            continue;
        }
        let tin = match &code {
            None => civil_engine::corridor::code_surface_with(&out.sections, civil_engine::corridor::TOP_CODE, &opts),
            Some(code) => match codes.into_iter().find(|k| k.eq_ignore_ascii_case(code)) {
                Some(k) => civil_engine::corridor::code_surface_with(&out.sections, &k, &opts),
                None => {
                    out.lines.push(format!("  Surface '{}' not rebuilt: link code '{code}' is gone from corridor '{}'; it keeps its old surface.", sd.name, c.name));
                    continue;
                }
            },
        };
        match tin {
            Ok(tin) => {
                sd.tin = tin;
                let (boundaries, edits) = (std::mem::take(&mut sd.boundaries), std::mem::take(&mut sd.edits));
                match sd.finish_with(boundaries, edits, &|n| p.surface_tin(n)) {
                    Ok(warnings) => {
                        out.lines.extend(warnings.into_iter().map(|w| format!("  {}: {w}", sd.name)));
                        out.surfaces.push(sd);
                    }
                    Err(e) => out.lines.push(format!("  Surface '{}' not rebuilt: {e}", sd.name)),
                }
            }
            Err(e) => out.lines.push(format!("  Surface '{}' not rebuilt: {e}", sd.name)),
        }
    }
    Ok(out)
}

/// Build and draw one corridor; returns (stations, entities, corridor
/// surfaces rebuilt with it).
pub(super) fn draw_corridor(host: &mut dyn HostApi, p: &Project, c: &civil_engine::corridor::CorridorData) -> Result<(usize, usize, usize), String> {
    needs_its_alignment(p, c)?;
    let a = load(host, &c.alignment)?;
    let built = rebuild_corridor_on(p, &a, c)?;
    // A superelevation file made before Method 5 says once what the new
    // formula changes, then records the formula; hand overrides are kept.
    if let Some(file) = p.load_super_file(&c.alignment).filter(|f| f.formula.is_none()) {
        if let Some(line) = civil_engine::superelevation::method5_changes(&a, &file) {
            host.push_output(&format!("  {}: {line}", c.alignment));
        }
        let mut marked = file;
        marked.formula = Some(civil_engine::superelevation::SuperFormula::Method5);
        if let Err(e) = p.save_super_file(&c.alignment, &marked) {
            host.push_output(&format!("  {}: the superelevation file could not record the formula: {e}", c.alignment));
        }
    }
    let tag = Tag::corridor(&c.name);
    // With the project's corridor styles (RD_CORRSTYLE): each code's
    // colour, layer and linetype, and the region boundaries and labels.
    let style = crate::corrstyle::DrawStyle::of(p, c);
    let layers = crate::corrstyle::layers(&style.styles);
    let layers: Vec<&str> = layers.iter().map(String::as_str).collect();
    // Only the layers a corridor is drawn on (its codes' own layers come
    // with `corrstyle::ensure` below), and one read of the corridor layer
    // family for the old drawing: fewer host requests at every rebuild.
    draw::ensure_layers_of(host, &layers);
    draw::erase_tagged_family(host, crate::corrstyle::CORR_FAMILY, &layers, &tag);
    let drawing = crate::corrstyle::corridor_drawing(&built.sections, &style);
    crate::corrstyle::ensure(host, &drawing);
    let n = draw::add_tagged(host, drawing.entities, &tag);
    for line in &built.lines {
        host.push_output(line);
    }
    for sd in &built.surfaces {
        p.save_surface(sd)?;
        draw_surface(host, p, sd);
    }
    built.save_rme(p);
    // A rebuild from the project is what an out-of-date mark waits for.
    let _ = civil_engine::corridor_state::clear_out_of_date(&p.dir, &c.name);
    Ok((built.sections.len(), n, built.surfaces.len()))
}

/// `RD_CORRIDORSURF <corridor> [CODE=<link code>] [NAME=<surface>]
/// [BOUNDARY=<code>[,<right code>]] [OVERHANG=TOP|BOTTOM]`: a surface of the
/// corridor on a link code (Q5); no CODE is its top (Civil 3D's corridor
/// surface: feature lines as breaklines, the outermost points as the
/// boundary). `BOUNDARY` follows the codes' points instead (one code, or a
/// left,right pair), and `OVERHANG` is Civil 3D's overhang correction: where
/// links fold back over each other (curbs, cut-unders), the surface keeps
/// the top or bottom sheet. It is rebuilt with the corridor. Bare, it opens
/// [`CorridorSurfDialog`] (with no corridors, the error).
pub fn corridor_surf(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let mut list = p.corridors();
        if args.trim().is_empty() && !list.is_empty() {
            let corridors = std::mem::take(&mut list);
            host.start_interactive(crate::commands::polished(Box::new(CorridorSurfDialog::opened(&p, corridors))));
            return Ok(());
        }
        let (corridor, s) = corridor_surf_make(&p, args)?;
        let sname = s.name.clone();
        p.save_surface(&s)?;
        host.push_undo(&undo_cmd("RD_CORRIDORSURF"));
        draw_surface(host, &p, &s);
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!(
            "Civil-OCS: surface '{sname}' from corridor '{corridor}': {} triangles. It follows the corridor.",
            s.tin.triangles.len()
        ));
        next_in_job(host, "RD_CORRIDORSURF");
        Ok(())
    });
}

/// The options `RD_CORRIDORSURF` reads, shared with [`CorridorSurfDialog`]
/// so its line reads as the typed form does.
#[derive(Debug, Default, PartialEq)]
struct CorridorSurfArgs {
    /// The corridor, as the typed rest.
    corridor: String,
    name: Option<String>,
    /// None: the top.
    code: Option<String>,
    /// A code pair (or one code on both sides); None: the outermost links.
    boundary: Option<civil_engine::corridor::CorridorBoundary>,
    /// None: no overhang correction (the surface as it always was).
    overhang: Option<civil_engine::corridor::OverhangCorrection>,
}

fn corridor_surf_args(args: &str) -> Result<CorridorSurfArgs, String> {
    use civil_engine::corridor::{CorridorBoundary, OverhangCorrection};
    let (opts, _, rest) = split_args(args);
    let mut out = CorridorSurfArgs { corridor: rest, ..Default::default() };
    for (k, v) in &opts {
        match k.as_str() {
            "NAME" => out.name = Some(v.clone()),
            "CODE" if v.trim().is_empty() => return Err("CODE=: needs a link code (leave CODE out for the top)".into()),
            "CODE" => out.code = Some(v.clone()),
            "BOUNDARY" if v.trim().is_empty() => {
                return Err("BOUNDARY=: needs a link code (leave BOUNDARY out for the outermost links)".into());
            }
            "BOUNDARY" => {
                let parts: Vec<&str> = v.split(',').map(str::trim).collect();
                out.boundary = Some(match parts[..] {
                    [one] if !one.is_empty() => CorridorBoundary { left: one.to_owned(), right: one.to_owned() },
                    [l, r] if !l.is_empty() && !r.is_empty() => CorridorBoundary { left: l.to_owned(), right: r.to_owned() },
                    _ => return Err(format!("BOUNDARY={v}: use one link code, or a left,right pair")),
                });
            }
            "OVERHANG" => {
                let key = v.trim().replace('_', " ").to_ascii_lowercase();
                out.overhang = Some(match key.as_str() {
                    "top" | "top links" | "toplinks" => OverhangCorrection::Top,
                    "bottom" | "bottom links" | "bottomlinks" => OverhangCorrection::Bottom,
                    "" => return Err("OVERHANG=: needs TOP or BOTTOM (leave OVERHANG out for no correction)".into()),
                    _ => return Err(format!("OVERHANG={v}: use TOP (top links) or BOTTOM (bottom links)")),
                });
            }
            _ => return Err(format!("Unknown option '{k}' (BOUNDARY, CODE, NAME, OVERHANG)")),
        }
    }
    Ok(out)
}

/// What `RD_CORRIDORSURF` makes from the project: the corridor and its
/// surface on the link code asked for (None: the top), built from the
/// project's files and nothing written. `CODE` names a code case-insensitively
/// (`_` for a space); an unknown code lists the corridor's codes, and `TOP`
/// is the top.
fn corridor_surf_make(p: &Project, args: &str) -> Result<(String, civil_engine::surface::SurfaceData), String> {
    use civil_engine::surface::Definition;
    let a = corridor_surf_args(args)?;
    let mut list = p.corridors();
    let c = match a.corridor.is_empty() {
        false => match find_named(&list.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), &a.corridor) {
            Some(i) => list.swap_remove(i),
            None => return Err(format!("No corridor '{}'", a.corridor)),
        },
        true if list.len() == 1 => list.into_iter().next().unwrap(),
        true if list.is_empty() => return Err(Need::Corridor.line()),
        true => return Err(format!("Name the corridor: {}.", list.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", "))),
    };
    let secs = corridor_sections(p, &c)?;
    let codes = civil_engine::corridor::link_codes(&secs);
    let code = match &a.code {
        None => None,
        Some(want) => {
            let i = find_named(&codes, want)
                .ok_or_else(|| format!("Corridor '{}' has no link code '{}' (codes: {}).", c.name, want.replace('_', " "), codes.join(", ")))?;
            Some(codes[i].clone()).filter(|k| !k.eq_ignore_ascii_case(civil_engine::corridor::TOP_CODE))
        }
    };
    // Boundary codes are read as CODE= is, and kept in the corridor's
    // spelling, so a rebuild finds them.
    let resolve_boundary = |want: &str| -> Result<String, String> {
        let i = find_named(&codes, want)
            .ok_or_else(|| format!("Corridor '{}' has no link code '{}' for its boundary (codes: {}).", c.name, want.replace('_', " "), codes.join(", ")))?;
        Ok(codes[i].clone())
    };
    let boundary = match &a.boundary {
        None => None,
        Some(b) => Some(civil_engine::corridor::CorridorBoundary { left: resolve_boundary(&b.left)?, right: resolve_boundary(&b.right)? }),
    };
    let opts = civil_engine::corridor::CorridorSurfaceOptions { boundary: boundary.clone(), overhang: a.overhang };
    let given = match a.name {
        Some(name) => name,
        None => match &code {
            Some(code) => format!("{} {code}", c.name),
            None => format!("{} Top", c.name),
        },
    };
    let surfaces = p.surfaces();
    let kinds: Vec<(String, bool)> = surfaces.iter().map(|s| (s.name.clone(), matches!(&s.definition, Definition::Corridor { .. }))).collect();
    let sname = corridor_surf_name(&given, c.surface.as_deref(), &kinds)?;
    let what = match &code {
        None => format!("Top of corridor {}", c.name),
        Some(code) => format!("Link code {code} of corridor {}", c.name),
    };
    let tin = civil_engine::corridor::code_surface_with(&secs, code.as_deref().unwrap_or(civil_engine::corridor::TOP_CODE), &opts)
        .map_err(|e| match &code {
            Some(code) => format!("Link code '{code}' of corridor '{}': {e}", c.name),
            None => e.to_string(),
        })?;
    let mut desc = what;
    if let Some(b) = &boundary {
        desc.push_str(&format!(" (boundary: {}{})", b.left, if b.right.eq_ignore_ascii_case(&b.left) { String::new() } else { format!(", {}", b.right) }));
    }
    if let Some(o) = &opts.overhang {
        desc.push_str(&format!(" (overhang: {})", match o {
            civil_engine::corridor::OverhangCorrection::Top => "top links",
            civil_engine::corridor::OverhangCorrection::Bottom => "bottom links",
        }));
    }
    let s = civil_engine::surface::SurfaceData {
        name: sname,
        desc: Some(desc),
        definition: Definition::Corridor { corridor: c.name.clone(), code, boundary, overhang: opts.overhang },
        style: Default::default(),
        edits: Vec::new(),
        boundaries: Vec::new(),
        base: None,
        tin,
    };
    Ok((c.name, s))
}

/// The corridor built from the project's files: what its link codes (and so
/// its surfaces) are read from. Writes nothing.
pub(crate) fn corridor_sections(p: &Project, c: &civil_engine::corridor::CorridorData) -> Result<Vec<civil_engine::corridor::CorridorSection>, String> {
    let a = Alignment::new(&p.alignment(&c.alignment)?).map_err(|e| e.to_string())?;
    let surfaces = p.surfaces();
    let inp = corridor_inputs(p, c, &surfaces)?;
    inp.build(&a, c)
}

/// RD_CORRIDORSURF's surface name from `given` (a typed name: exact first,
/// then `_` as a space, so a real `_Existing Ground` is found by
/// `_Existing_Ground`), against the corridor's daylight surface `target` and
/// the project's surfaces (name, made from a corridor). An existing
/// surface's real name is returned; a new name keeps its `_` as spaces but
/// is trimmed, and one that is then empty is refused. A name of the target,
/// or of an existing surface of another kind, is refused.
fn corridor_surf_name(given: &str, target: Option<&str>, surfaces: &[(String, bool)]) -> Result<String, String> {
    let names: Vec<&str> = surfaces.iter().map(|(n, _)| n.as_str()).collect();
    let sname = match find_named(&names, given) {
        Some(i) => surfaces[i].0.clone(),
        None => match given.replace('_', " ").trim() {
            "" => return Err("NAME=: needs a surface name".into()),
            name => name.to_owned(),
        },
    };
    if target.is_some_and(|t| t.eq_ignore_ascii_case(&sname)) {
        return Err(format!("'{sname}' is the corridor's own target surface; choose another NAME="));
    }
    match surfaces.iter().find(|(n, _)| n.eq_ignore_ascii_case(&sname)) {
        Some((_, false)) => Err(format!("Surface '{sname}' already exists and is not a corridor surface")),
        _ => Ok(sname),
    }
}

/// The bare `RD_CORRIDORSURF` dialog: the corridor, the link code (blank:
/// the top), the surface name (blank: `<corridor> <code>`, or
/// `<corridor> Top`), boundary codes (blank: the outermost links) and the
/// overhang correction. OK checks them as the typed form does and dispatches
/// that line; a refusal reopens it with the error. The host can't refresh
/// the choices while the dialog is open, so an OK with another corridor
/// reopens it showing that corridor's codes, to be checked.
struct CorridorSurfDialog {
    /// The project when the dialog opened: what OK checks against.
    project: Project,
    corridors: Vec<civil_engine::corridor::CorridorData>,
    /// Project surfaces, and whether each was made from a corridor.
    surfaces: Vec<(String, bool)>,
    chosen: usize,
    /// The chosen corridor's link codes, or why it can't be built.
    codes: Result<Vec<String>, String>,
    /// 0: the top; n: `codes[n - 1]`.
    code: usize,
    /// Blank: `<corridor> <code>` (`<corridor> Top` for the top).
    name: String,
    /// Blank: the outermost links; otherwise one code or a left,right pair.
    boundary: String,
    /// 0: no correction; 1: top links; 2: bottom links.
    overhang: usize,
    error: Option<String>,
    /// OK or Cancel was given (see [`CorridorDialog`]).
    closed: bool,
}

impl CorridorSurfDialog {
    /// The name the dialog suggests, the one a blank name gives: `<corridor>
    /// Top`, or `<corridor> <code>` for a code's surface. (It is the
    /// corridor's own surface name, so creating it again updates it; it is
    /// not numbered apart.) Left as suggested, it follows the corridor and
    /// the code chosen.
    fn suggestion(&self) -> String {
        let corridor = self.corridors.get(self.chosen).map_or("", |c| c.name.as_str());
        let shown: Vec<&String> = self.codes.as_ref().map(|c| c.iter().filter(|k| !k.eq_ignore_ascii_case(civil_engine::corridor::TOP_CODE)).collect()).unwrap_or_default();
        match self.code.checked_sub(1).and_then(|i| shown.get(i)) {
            Some(code) => format!("{corridor} {code}"),
            None => format!("{corridor} Top"),
        }
    }

    /// Whether `name` is a corridor surface the project has: Create
    /// rebuilds it.
    fn rebuilds(&self, name: &str) -> bool {
        let name = name.replace('_', " ");
        let name = if name.trim().is_empty() { self.suggestion() } else { name.trim().to_owned() };
        self.surfaces.iter().any(|(n, corridor)| *corridor && n.eq_ignore_ascii_case(&name))
    }

    /// The dialog as the button opens it: with its suggested name filled
    /// in (user, 2026-11-25).
    fn opened(p: &Project, corridors: Vec<civil_engine::corridor::CorridorData>) -> Self {
        let mut d = Self::from_project(p, corridors);
        d.name = d.suggestion();
        d
    }

    fn from_project(p: &Project, corridors: Vec<civil_engine::corridor::CorridorData>) -> Self {
        use civil_engine::surface::Definition;
        let surfaces = p.surfaces().into_iter().map(|s| (s.name, matches!(&s.definition, Definition::Corridor { .. }))).collect();
        let codes = corridor_codes(p, &corridors[0]);
        Self {
            project: Project { name: p.name.clone(), dir: p.dir.clone() },
            corridors,
            surfaces,
            chosen: 0,
            codes,
            code: 0,
            name: String::new(),
            boundary: String::new(),
            overhang: 0,
            error: None,
            closed: false,
        }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Corridor Surface").width(460.0);
        let failure = self.error.clone().or_else(|| self.codes.as_ref().err().cloned());
        if let Some(e) = failure {
            d = d.with_control(DialogControl::InfoText { text: format!("Not made: {e}"), align_h: None });
        }
        d = d
            .with_control(DialogControl::InfoText { text: "A surface of the corridor, rebuilt with it.".into(), align_h: None })
            .with_control(super::dialog_rules::rebuilds_line("Create", &self.name, self.rebuilds(&self.name)))
            .with_control(DialogControl::Choice {
                id: "corridor".into(),
                label: "Corridor".into(),
                options: self.corridors.iter().map(|c| c.name.clone()).collect(),
                default_index: self.chosen,
            });
        if let Ok(codes) = &self.codes {
            // The top first, then the corridor's other codes; TOP itself is
            // the top.
            let options: Vec<String> = std::iter::once("(top)".to_string())
                .chain(codes.iter().filter(|k| !k.eq_ignore_ascii_case(civil_engine::corridor::TOP_CODE)).cloned())
                .collect();
            d = d.with_control(DialogControl::Choice { id: "code".into(), label: "Link code".into(), options: options.clone(), default_index: self.code.min(options.len() - 1) });
        }
        // Its name, then the boundary and overhang most runs leave alone
        // under Options (AGREED section 7).
        d.with_control(DialogControl::Text { id: "name".into(), label: "Name".into(), default: self.name.clone() })
            .with_control(super::dialog_rules::options_group_shown(
                vec![
                    DialogControl::Text { id: "boundary".into(), label: "Boundary codes".into(), default: self.boundary.clone() },
                    DialogControl::InfoText { text: "One link code, or left,right; blank: the outermost links.".into(), align_h: None },
                    DialogControl::Choice { id: "overhang".into(), label: "Overhang".into(), options: vec!["(none)".into(), "Top links".into(), "Bottom links".into()], default_index: self.overhang },
                    DialogControl::InfoText { text: "Overhang keeps the top or bottom sheet where a curb folds back.".into(), align_h: None },
                ],
                self.error.is_some() || !self.boundary.trim().is_empty() || self.overhang != 0,
            ))
            .submit_label("Create")
    }

    /// Keep the submitted values, then the line to dispatch, or why the
    /// command would refuse them. A changed corridor refreshes the code
    /// choice and asks for another OK.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let suggested = self.suggestion();
        if let Some(DialogValue::Text(t)) = values.get("name") {
            self.name = t.trim().to_owned();
        }
        if let Some(DialogValue::Text(t)) = values.get("boundary") {
            self.boundary = t.trim().to_owned();
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("overhang") {
            self.overhang = (*index).min(2);
        }
        let mut chosen = self.chosen;
        if let Some(DialogValue::Choice { index, .. }) = values.get("corridor") {
            if *index < self.corridors.len() {
                chosen = *index;
            }
        }
        if chosen != self.chosen {
            self.chosen = chosen;
            self.codes = corridor_codes(&self.project, &self.corridors[chosen]);
            self.code = 0;
            // The suggested name left as it was follows the corridor.
            if self.name == suggested {
                self.name = self.suggestion();
            }
            return Err(format!("the codes now show corridor '{}'; check them", self.corridors[chosen].name));
        }
        let codes = self.codes.as_ref().map_err(|e| e.clone())?;
        // The choice's codes: the corridor's, with TOP shown as the top.
        let shown: Vec<String> = codes.iter().filter(|k| !k.eq_ignore_ascii_case(civil_engine::corridor::TOP_CODE)).cloned().collect();
        let mut code = self.code.min(shown.len());
        if let Some(DialogValue::Choice { index, .. }) = values.get("code") {
            if *index <= shown.len() {
                code = *index;
            }
        }
        self.code = code;
        // The suggested name left as it was follows the code chosen.
        if self.name == suggested {
            self.name = self.suggestion();
        }
        let code_name = code.checked_sub(1).map(|i| shown[i].clone());
        let under = |s: &str| s.split_whitespace().collect::<Vec<_>>().join("_");
        let corridor = self.corridors[self.chosen].name.clone();
        let name = under(&self.name);
        // As the command reads NAME= and CODE=: `_` for a space, and an
        // existing surface's real name.
        let given = match (&code_name, name.is_empty()) {
            (Some(c), true) => format!("{corridor} {c}"),
            (None, true) => format!("{corridor} Top"),
            (_, false) => name.clone(),
        };
        corridor_surf_name(&given, self.corridors[self.chosen].surface.as_deref(), &self.surfaces)?;
        let code_token = match &code_name {
            Some(c) => Some(carried_token(c).ok_or_else(|| format!("'{c}': the typed line can't carry this link code's name (no = or #)"))?),
            None => None,
        };
        let corridor_token = carried_token(&corridor).ok_or_else(|| format!("'{corridor}': the typed line can't carry this corridor's name (no = or #)"))?;
        // Boundary codes: one code, or a left,right pair, in the corridor's
        // spelling; they must be codes it has.
        let boundary = if self.boundary.is_empty() { None } else { Some(self.boundary.clone()) };
        let (boundary_token, boundary_want) = match &boundary {
            None => (None, None),
            Some(text) => {
                let parts: Vec<&str> = text.split(',').map(str::trim).collect();
                if parts.len() > 2 || parts.iter().any(|p| p.is_empty()) {
                    return Err(format!("'{text}': boundary codes are one link code, or a left,right pair"));
                }
                let mut canon = Vec::new();
                for p in &parts {
                    let i = find_named(codes, p).ok_or_else(|| {
                        format!("Corridor '{corridor}' has no link code '{}' for its boundary (codes: {}).", p.replace('_', " "), codes.join(", "))
                    })?;
                    canon.push(codes[i].clone());
                }
                let token = parts.iter().map(|p| p.replace(' ', "_")).collect::<Vec<_>>().join(",");
                if token.contains(['=', '#']) {
                    return Err(format!("'{text}': the typed line can't carry these boundary codes (names with = or #)"));
                }
                let (l, r) = (canon[0].clone(), canon.get(1).cloned().unwrap_or_else(|| canon[0].clone()));
                (Some(token), Some((l, r)))
            }
        };
        let overhang_want = match self.overhang {
            1 => Some(civil_engine::corridor::OverhangCorrection::Top),
            2 => Some(civil_engine::corridor::OverhangCorrection::Bottom),
            _ => None,
        };
        let mut line = vec!["RD_CORRIDORSURF".to_string()];
        if !name.is_empty() {
            line.push(format!("NAME={name}"));
        }
        if let Some(c) = &code_token {
            line.push(format!("CODE={c}"));
        }
        if let Some(b) = &boundary_token {
            line.push(format!("BOUNDARY={b}"));
        }
        if let Some(o) = overhang_want {
            line.push(format!("OVERHANG={}", if o == civil_engine::corridor::OverhangCorrection::Top { "TOP" } else { "BOTTOM" }));
        }
        line.push(corridor_token);
        // Read the line back as the typed form does, so the dialog never
        // dispatches into a pick, or to another corridor or code than the
        // ones chosen.
        let read = corridor_surf_args(&line[1..].join(" "))?;
        let names: Vec<&str> = self.corridors.iter().map(|c| c.name.as_str()).collect();
        if find_named(&names, &read.corridor) != Some(self.chosen) {
            return Err(format!("'{corridor}': the typed line would read another corridor"));
        }
        match (&read.code, code) {
            (None, 0) => {}
            (Some(want), n) if n > 0 && find_named(&shown, want) == Some(n - 1) => {}
            _ => return Err("The typed line would read another link code.".into()),
        }
        let read_boundary = read.boundary.as_ref().map(|b| (b.left.clone(), b.right.clone()));
        // The read-back names are the line's tokens (`_` for a space), so
        // both sides are read as the corridor's spelling of its codes before
        // they are compared.
        let canon = |c: &str| find_named(codes, c).map(|i| codes[i].clone());
        let same_boundary = match (&read_boundary, &boundary_want) {
            (None, None) => true,
            (Some((l, r)), Some((wl, wr))) => canon(l) == canon(wl) && canon(r) == canon(wr),
            _ => false,
        };
        if !same_boundary {
            return Err("The typed line would read another boundary.".into());
        }
        if read.overhang != overhang_want {
            return Err("The typed line would read another overhang correction.".into());
        }
        Ok(line.join(" "))
    }
}

/// The link codes a corridor's links carry, or why it can't be built.
fn corridor_codes(p: &Project, c: &civil_engine::corridor::CorridorData) -> Result<Vec<String>, String> {
    corridor_sections(p, c).map(|secs| civil_engine::corridor::link_codes(&secs))
}

impl InteractiveCommand for CorridorSurfDialog {
    /// Hunt (pattern 1): the link codes and the suggested name follow the corridor, in the open dialog. It took an
    /// OK and a reopened dialog ("the fields now show ...") before. What
    /// the user typed is kept, as `take` keeps it.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        if let Some(set) = super::dialog_rules::rebuilds_follow(&event, "name", "Create", |n| self.rebuilds(n)) {
            return super::dialog_rules::set_values(set);
        }
        if !super::dialog_rules::is_list_change(&event, &["corridor", "code"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let _ = self.take(&super::dialog_rules::event_values(&event));
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_CORRIDORSURF  {e}. Fix the values:"),
            None => "RD_CORRIDORSURF  Corridor surface:".into(),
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

/// `RD_CORRIDOR [alignment] PROFILE=<name> ASSEMBLY=<name> [SURF=<name>]
/// [FREQ=10] [FROM=] [TO=] [NAME=]`: place an assembly along an alignment
/// and profile (Road's Road object) and draw its feature lines and
/// frequency lines in 3D. `RD_CORRIDOR *` rebuilds every corridor.
pub fn corridor(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let (opts, hex, rest) = split_args(args);
        // The project before anything is asked (workflow pass A3): with no
        // project this used to ask "Select an alignment:" and refuse only
        // after the click. Bare, the Project dialog has opened before this
        // (`project_door`); the typed route is refused here.
        project::current(host)?;
        if args.trim().is_empty() {
            // Bare: the dialog, or at once what is missing (no pick).
            let p = project::current(host)?;
            host.start_interactive(crate::commands::polished(Box::new(CorridorDialog::from_project(&p)?)));
            return Ok(());
        }
        if rest == "*" {
            // The same as RD_REBUILD CORRIDORS ALL: every corridor, then
            // the section views and volume tables of their alignments.
            let p = project::current(host)?;
            host.push_undo(&undo_cmd("RD_CORRIDOR"));
            let mut sum = civil_engine::update::Summary::default();
            let mut corridors = p.corridors();
            corridors.sort_by_key(|c| c.name.to_lowercase());
            super::rebuild::rebuild_corridors_into(host, &p, &corridors, &mut sum);
            host.bump_geometry();
            host.set_dirty();
            super::rebuild::push_summary(host, &sum);
            return Ok(());
        }
        let Some(alignment) = alignment_or_pick(host, "RD_CORRIDOR", &opts, hex, rest)? else { return Ok(()) };
        let p = project::current(host)?;
        let a = load(host, &alignment)?;
        let alignment = a.name.clone().unwrap_or(alignment);
        let get = |k: &str| opts.iter().find(|(o, _)| o == k).map(|(_, v)| v.replace('_', " "));
        // NAME= as the dialog reads it: an existing corridor (exact, then
        // `_` as a space) on this alignment, or a new one with spaces.
        // No NAME: the alignment's own name, as it is (not spaced).
        let named = opts.iter().find(|(o, _)| o == "NAME").map(|(_, v)| v.as_str());
        let given = named.unwrap_or(&alignment);
        let mut all = p.corridors();
        let old = find_named(&all.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), given).map(|i| all.swap_remove(i));
        let is_new = old.is_none();
        if let Some(o) = &old {
            corridor_owner(&o.name, &o.alignment, &alignment)?;
        }
        let library = library_folder();
        // A library assembly named by ASSEMBLY=, copied into the project
        // once every option has been read.
        let mut from_library = false;
        let mut c = match old {
            Some(c) => c,
            None => civil_engine::corridor::CorridorData {
                name: new_corridor_name(named, &alignment)?,
                alignment: alignment.clone(),
                // Not given: the alignment's only design profile and the
                // project's only assembly. Given: set (resolved) below.
                profile: match get("PROFILE") {
                    Some(_) => String::new(),
                    None => find_profile(&p, "", Some(&alignment)).map_err(|e| format!("PROFILE=<name> is needed: {e}"))?.name,
                },
                assembly: match get("ASSEMBLY") {
                    Some(_) => String::new(),
                    None => find_corridor_assembly(&p, "").map_err(|e| format!("ASSEMBLY=<name> is needed: {e}"))?,
                },
                surface: None,
                start: None,
                end: None,
                frequency: 10.0,
                targets: Vec::new(),
                elevation_targets: Vec::new(),
                regions: Vec::new(),
                slots: Default::default(),
                curve_frequency: None,
            },
        };
        for (k, x) in &opts {
            match k.as_str() {
                "NAME" => {}
                // The stored names are the real ones: exact first, then `_`
                // as a space (so `my_road` and `My_Road` for `My Road`).
                "PROFILE" => c.profile = find_profile(&p, x, Some(&c.alignment))?.name,
                "ASSEMBLY" => (c.assembly, from_library) = corridor_assembly_or_library(&p, x, &library)?,
                "SURF" => {
                    c.surface = corridor_surface(&p, x)?;
                    if let Some(n) = &c.surface {
                        own_surface_refusal(&p, &c.name, n)?;
                    }
                }
                "FREQ" => c.frequency = corridor_freq(x)?,
                // CURVEFREQ=<m> samples curves and spirals at their own
                // spacing; CURVEFREQ=- goes back to FREQ= there.
                "CURVEFREQ" => c.curve_frequency = if x == "-" { None } else { Some(corridor_freq(x).map_err(|e| e.replacen("FREQ=", "CURVEFREQ=", 1))?) },
                "FROM" => c.start = if x == "*" { None } else { Some(parse_station(x)?) },
                "TO" => c.end = if x == "*" { None } else { Some(parse_station(x)?) },
                // TARGET=<point>:<alignment> makes the point's width follow
                // the alignment; TARGET=<point>:- removes it.
                "TARGET" => {
                    let (pt, al) = x.split_once(':').ok_or("TARGET=<point>:<alignment> (or <point>:- to remove)")?;
                    c.targets.retain(|t| !t.point.eq_ignore_ascii_case(pt));
                    if al != "-" {
                        let d = p.alignment(al)?;
                        let al = d.name.unwrap_or_else(|| al.to_owned());
                        c.targets.push(civil_engine::corridor::Target { point: pt.to_owned(), alignment: al });
                    }
                }
                // ELEV=<point>:<alignment>:<profile> makes the point's
                // elevation follow the profile; ELEV=<point>:- removes it.
                "ELEV" => {
                    let usage = "ELEV=<point>:<alignment>:<profile> (or <point>:- to remove)";
                    let (pt, rest) = x.split_once(':').ok_or(usage)?;
                    c.elevation_targets.retain(|t| !t.point.eq_ignore_ascii_case(pt));
                    if rest != "-" {
                        let (al, pr) = rest.rsplit_once(':').ok_or(usage)?;
                        let d = p.alignment(al)?;
                        let al = d.name.unwrap_or_else(|| al.to_owned());
                        let profs = p.profiles(&al);
                        let names: Vec<&str> = profs.iter().map(|q| q.name.as_str()).collect();
                        let q = find_named(&names, pr).ok_or_else(|| format!("'{al}' has no profile '{pr}'"))?;
                        c.elevation_targets.push(civil_engine::corridor::ElevationTarget { point: pt.to_owned(), alignment: al, profile: profs[q].name.clone() });
                    }
                }
                // REGION=<from>:<to>:<assembly>[:<freq>] puts an assembly on
                // a station range (Civil 3D regions); <assembly> `-` leaves a
                // gap; REGION=- goes back to one assembly.
                "REGION" => {
                    if x == "-" {
                        c.regions.clear();
                        continue;
                    }
                    let usage = "REGION=<from>:<to>:<assembly>[:<frequency>] (assembly - for a gap; REGION=- clears)";
                    let f: Vec<&str> = x.split(':').collect();
                    if !(3..=4).contains(&f.len()) {
                        return Err(usage.into());
                    }
                    let asm = match f[2] {
                        "-" => None,
                        n => {
                            let all = corridor_assembly_names(&p);
                            let names: Vec<&str> = all.iter().map(String::as_str).collect();
                            let i = find_named(&names, n).ok_or_else(|| format!("No assembly '{n}' (save it from RD_COMPOSER)"))?;
                            Some(all[i].clone())
                        }
                    };
                    let freq = match f.get(3) {
                        Some(v) => Some(v.parse().ok().filter(|v: &f64| *v > 0.0).ok_or_else(|| format!("Region frequency '{v}': needs a positive number"))?),
                        None => None,
                    };
                    c.set_region(&a, parse_station(f[0])?, parse_station(f[1])?, asm.as_deref(), freq).map_err(|e| e.to_string())?;
                }
                _ => return Err(format!("Unknown option '{k}' (PROFILE, ASSEMBLY, SURF, FREQ, CURVEFREQ, FROM, TO, NAME, TARGET, ELEV, REGION)")),
            }
        }
        corridor_range(c.start, c.end)?;
        corridor_range_on(&a, c.start, c.end).map_err(|e| format!("Corridor '{}': {e}", c.name))?;
        if from_library {
            let (name, lines) = p.core().copy_library_assembly(&library, &c.assembly).map_err(|e| e.to_string())?;
            c.assembly = name;
            for l in lines {
                host.push_output(&format!("  {}", capitalized(&l)));
            }
        }
        host.push_undo(&undo_cmd("RD_CORRIDOR"));
        // A new corridor makes every Civil layer, as each first draw does;
        // a rebuild asks only for the corridor's own (`draw_corridor`).
        draw::ensure_layers(host);
        let (n, _, surfaces) = draw_corridor(host, &p, &c)?;
        p.save_corridor(&c)?;
        let mut sum = civil_engine::update::Summary::default();
        // A20: a first build is "Created", in the closing line; only a
        // rebuild (or the surfaces a new corridor took along) is "Updated".
        if !is_new || surfaces > 0 {
            sum.updated(civil_engine::update::Kind::Corridor, super::rebuild::corridor_label(&c.name, surfaces));
        }
        refresh_sections_into(host, &p, Some(&alignment), &mut sum);
        host.bump_geometry();
        host.set_dirty();
        super::rebuild::push_summary(host, &sum);
        host.push_info(&format!(
            "Civil-OCS: {} corridor '{}' on '{alignment}': {n} stations{}.",
            if is_new { "Created" } else { "Updated" },
            c.name,
            if c.surface.is_none() { "; no target surface, so daylights are left out (SURF=)" } else { "" }
        ));
        for r in &c.regions {
            let f = r.frequency.map(|f| format!(", every {f} m")).unwrap_or_default();
            let ov = match r.overrides.len() {
                0 => String::new(),
                1 => ", 1 parameter override".to_owned(),
                n => format!(", {n} parameter overrides"),
            };
            host.push_output(&format!("  Region {} to {}: {}{f}{ov}", crate::draw::format_station(r.start, 2), crate::draw::format_station(r.end, 2), r.assembly));
        }
        // A rebuild is no step: the Project Browser's tick and a rerun come
        // here too, and what follows a corridor was said when it was made.
        if is_new {
            next_in_job(host, "RD_CORRIDOR");
        }
        Ok(())
    });
}

/// `text` with its first letter upper case.
pub(super) fn capitalized(text: &str) -> String {
    let mut c = text.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// A new corridor's name: NAME= with `_` as a space, trimmed. No NAME: the
/// alignment's name as it is. A NAME that is blank or only spaces and `_` is
/// refused rather than saved as an empty name.
fn new_corridor_name(named: Option<&str>, alignment: &str) -> Result<String, String> {
    match named {
        None => Ok(alignment.to_owned()),
        Some(n) => match n.replace('_', " ").trim() {
            "" => Err("NAME=: needs a corridor name".into()),
            name => Ok(name.to_owned()),
        },
    }
}

/// An existing corridor is updated only on its own alignment.
fn corridor_owner(name: &str, on: &str, alignment: &str) -> Result<(), String> {
    match on.eq_ignore_ascii_case(alignment) {
        true => Ok(()),
        false => Err(format!("corridor '{name}' is on '{on}': pick that alignment or another name")),
    }
}

/// RD_CORRIDOR's `SURF=`: `-` for none, else the surface's real name
/// (exact, then `_` as a space, so a surface named `old_ground` works).
fn corridor_surface(p: &Project, x: &str) -> Result<Option<String>, String> {
    if x == "-" {
        return Ok(None);
    }
    let names: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
    match find_named(&names, x) {
        Some(i) => Ok(Some(names[i].clone())),
        None => Err(p.surface(x).err().unwrap_or_else(|| format!("No surface '{x}'"))),
    }
}

/// RD_CORRIDOR's `FROM=`/`TO=` together: TO past FROM.
fn corridor_range(start: Option<f64>, end: Option<f64>) -> Result<(), String> {
    match (start, end) {
        (Some(a), Some(b)) if b <= a => Err(format!("TO ({}) must be past FROM ({})", crate::draw::format_station(b, 2), crate::draw::format_station(a, 2))),
        _ => Ok(()),
    }
}

/// RD_CORRIDOR's `FROM=`/`TO=` on alignment `a`: inside its stations and
/// not in a station equation's gap. A value outside cannot be built, and
/// with regions it would otherwise be stored unseen and fail a later
/// `REGION=-`, so the command refuses it before anything is saved. Each end
/// allows the same 0.5 mm past the built end that `snap_end` accepts.
fn corridor_range_on(a: &Alignment, start: Option<f64>, end: Option<f64>) -> Result<(), String> {
    let i = |s: f64| a.station_to_internal(s);
    let (lo, hi) = (a.sta_start, a.built_sta_end());
    let at = |s: f64| crate::draw::format_station(s, 2);
    let (lo_s, hi_s) = (at(lo), at(hi));
    if let Some(s) = start.filter(|s| i(*s) < i(lo) - 1e-9) {
        return Err(format!("FROM ({}) is before the alignment's start ({lo_s})", at(s)));
    }
    if let Some(s) = start.filter(|s| i(*s) - i(hi) > 5e-4 + 1e-9) {
        return Err(format!("FROM ({}) is past the end of the alignment ({hi_s})", at(s)));
    }
    if let Some(e) = end.filter(|e| i(*e) < i(lo) - 1e-9) {
        return Err(format!("TO ({}) is before the alignment's start ({lo_s})", at(e)));
    }
    if let Some(e) = end.filter(|e| i(*e) - i(hi) > 5e-4 + 1e-9) {
        return Err(format!("TO ({}) is past the end of the alignment ({hi_s})", at(e)));
    }
    for (opt, s) in [("FROM", start), ("TO", end)] {
        let Some(s) = s else { continue };
        let Some(e) = a.equation_gap(s) else { continue };
        return Err(format!(
            "{opt} ({}) is in the gap of a station equation ({} to {}); change {opt}= (RD_CORRIDOR) or the equation (RD_ALIGNSTATION)",
            at(s),
            at(e.sta_back),
            at(e.sta_ahead)
        ));
    }
    Ok(())
}

/// RD_CORRIDOR's `FREQ=` (and `CURVEFREQ=`, a region's `FREQ=`): metres
/// between sections, positive and no less than
/// [`civil_engine::corridor::MIN_FREQUENCY`].
pub(super) fn corridor_freq(x: &str) -> Result<f64, String> {
    let least = civil_engine::corridor::MIN_FREQUENCY;
    let v = x.parse().ok().filter(|v: &f64| v.is_finite() && *v > 0.0).ok_or_else(|| format!("FREQ={x}: needs a positive number"))?;
    if v < least - 1e-9 {
        return Err(format!("FREQ={x}: sections can't be closer than {least} m apart. Give {least} or more."));
    }
    Ok(v)
}

/// The Create Corridor dialog's one help line.
const CORRIDOR_HELP: &str = "Builds the road along the alignment: the assembly at every section, on the design profile.";

/// Where the bare `RD_CORRIDOR` command is: its dialog, or (F1.9, **Pick
/// From and To on plan** ticked) the two station picks that follow it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum CorridorStage {
    Form,
    /// Picking the From station.
    From,
    /// Picking the To station; From as picked (`None`: the alignment's start).
    To(Option<f64>),
    Done,
}

/// Half the width the station picks' tick and outline show, each side (the
/// corridor is not built yet).
const CORRIDOR_PICK_HALF_WIDTH: f64 = 10.0;

/// The bare `RD_CORRIDOR` dialog: alignment and design profile (one
/// choice), assembly, surface, frequency, station range and name. OK
/// checks them as the typed form does and dispatches it; a refusal
/// reopens it with the error and the values as given.
///
/// F1.9: with **Pick From and To on plan** ticked, OK checks everything
/// else, closes the dialog and asks for the two stations on the chosen
/// alignment (the station tick and label follow the cursor, the outline
/// grows from From; Enter is the alignment's start, then its end). The
/// second pick dispatches the same typed line. Nothing opens a dialog after
/// a pick, and the line dispatched opens none either (host rule).
///
/// The host can't refresh one dropdown from another while the dialog is
/// open, so the alignment and its design profile are one choice, an
/// `ALIGNMENT — PROFILE` pair, read by index.
pub(super) struct CorridorDialog {
    /// Alignments that have a design profile, with those profiles and the
    /// built alignment (for checking FROM/TO inside its stations).
    aligns: Vec<(String, Vec<String>, Alignment)>,
    /// The project's copies, then the library's assemblies it has none of
    /// (from `library` on): picking one of those copies it in on Create.
    assemblies: Vec<String>,
    library: usize,
    /// Per assembly: whether it finds the ground (a daylight piece). True
    /// when it can't be told, so nothing is said of it.
    daylights: Vec<bool>,
    /// Surfaces a daylight can target: not corridor, grading or volume
    /// surfaces (F6).
    surfaces: Vec<String>,
    /// Existing corridors and their alignments.
    corridors: Vec<(String, String)>,
    /// Every (alignment, design profile) pair as indices into `aligns`:
    /// alignments in order, each one's profiles in order.
    pairs: Vec<(usize, usize)>,
    /// The chosen entry of `pairs`.
    pair: usize,
    assembly: usize,
    /// 0: none; else `surfaces[surf - 1]`.
    surf: usize,
    freq: String,
    /// Spacing on curves and spirals; blank: `freq` there too.
    curve_freq: String,
    from: String,
    to: String,
    /// Opens as [`CorridorDialog::suggestion`]; blank: the alignment's name.
    name: String,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
    /// F1.9: pick From and To on plan after OK; the typed ones are ignored.
    pick: bool,
    stage: CorridorStage,
    /// Batch 9: Create named a corridor the project already has. The
    /// question, and the line that waits for its answer.
    confirm: Option<(String, String)>,
    /// The drawn text height of each alignment's labels, for the picks'
    /// station label (`aligns` order; the mark size where it has none).
    heights: Vec<f64>,
}

impl CorridorDialog {
    /// `Err` (what is missing) without an alignment that has a design
    /// profile. The assemblies are the project's copies and the library's
    /// (with the starters, so there is always one).
    fn from_project(p: &Project) -> Result<Self, String> {
        Self::from_project_with(p, &library_folder())
    }

    pub(super) fn from_project_with(p: &Project, library: &std::path::Path) -> Result<Self, String> {
        let aligns: Vec<(String, Vec<String>, Alignment)> = p
            .alignments()
            .iter()
            .filter_map(|d| {
                let a = Alignment::new(d).ok()?;
                let name = a.name.clone()?;
                let design = p.profiles(&name).into_iter().filter(|q| q.source == civil_engine::profile::Source::Layout).map(|q| q.name).collect::<Vec<_>>();
                (!design.is_empty()).then_some((name, design, a))
            })
            .collect();
        if aligns.is_empty() {
            return Err(Need::DesignProfile.line());
        }
        let own = corridor_assembly_names(p);
        let mut daylights: Vec<bool> = own
            .iter()
            .map(|n| p.core().load_assembly_copy(n).map(|(_, subs)| subs.iter().any(civil_engine::starter::finds_ground)).unwrap_or(true))
            .collect();
        let lib = library_assembly_names(p, library);
        daylights.extend(lib.iter().map(|n| civil_engine::starter::library_assembly_finds_ground(library, n).unwrap_or(true)));
        let library_at = own.len();
        let assemblies = own.into_iter().chain(lib).collect();
        let surfaces: Vec<String> = p.surfaces().into_iter().filter(daylight_surface).map(|s| s.name).collect();
        // Civil 3D's default target: the surface the alignment's ground
        // profile was sampled from (the first alignment's, as listed first).
        let ground = p.profiles(&aligns[0].0).into_iter().find_map(|q| match q.source {
            civil_engine::profile::Source::Surface { surface, .. } => surfaces.iter().find(|s| s.eq_ignore_ascii_case(&surface)).cloned(),
            civil_engine::profile::Source::Layout => None,
        });
        let corridors = p.corridors().into_iter().map(|c| (c.name, c.alignment)).collect();
        let heights = aligns.iter().map(|(name, _, _)| p.label_set_for(name).text_height).collect();
        let mut d = Self::new(aligns, assemblies, surfaces, corridors);
        // The dialog opens with a real name (user, 2026-11-25), free in the
        // project; left as suggested it follows the alignment chosen.
        d.name = d.suggestion();
        d.heights = heights;
        d.library = library_at;
        d.daylights = daylights;
        d.default_to(ground.as_deref());
        Ok(d)
    }

    /// The name the dialog suggests: `<alignment> Corridor`, with ` 2`, ` 3`…
    /// when a corridor of the project has it already.
    fn suggestion(&self) -> String {
        let alignment = self.pairs.get(self.pair).map_or("", |&(a, _)| self.aligns[a].0.as_str());
        let taken: Vec<&str> = self.corridors.iter().map(|(n, _)| n.as_str()).collect();
        unique_name(&format!("{alignment} Corridor"), &taken)
    }

    /// Default the daylight surface to `ground` (when listed) and, with a
    /// daylight surface picked, the assembly to the first that daylights.
    fn default_to(&mut self, ground: Option<&str>) {
        if let Some(i) = ground.and_then(|g| self.surfaces.iter().position(|s| s == g)) {
            self.surf = i + 1;
        }
        if self.surf > 0 {
            if let Some(i) = self.daylights.iter().position(|d| *d) {
                self.assembly = i;
            }
        }
    }

    /// The B3 warning for the chosen assembly and surface, if it applies.
    fn unused_surface(&self) -> Option<String> {
        let surface = self.surfaces.get(self.surf.checked_sub(1)?)?;
        let assembly = self.assemblies.get(self.assembly)?;
        (!self.daylights.get(self.assembly).copied().unwrap_or(true))
            .then(|| civil_engine::corridor_inputs::unused_surface_text(surface, std::slice::from_ref(assembly)))
    }

    fn new(aligns: Vec<(String, Vec<String>, Alignment)>, assemblies: Vec<String>, surfaces: Vec<String>, corridors: Vec<(String, String)>) -> Self {
        // A single surface is the likely target; with several, pick none.
        let surf = usize::from(surfaces.len() == 1);
        let pairs = aligns.iter().enumerate().flat_map(|(a, (_, profiles, _))| (0..profiles.len()).map(move |q| (a, q))).collect();
        let (library, daylights) = (assemblies.len(), vec![true; assemblies.len()]);
        Self {
            aligns,
            assemblies,
            library,
            daylights,
            surfaces,
            corridors,
            pairs,
            pair: 0,
            assembly: 0,
            surf,
            freq: "10".into(),
            curve_freq: String::new(),
            from: String::new(),
            to: String::new(),
            name: String::new(),
            error: None,
            closed: false,
            pick: false,
            stage: CorridorStage::Form,
            confirm: None,
            heights: Vec::new(),
        }
    }

    /// The station pick on the chosen alignment (F1.9).
    fn station_pick(&self) -> crate::station_pick::StationPick {
        let align = self.pairs[self.pair].0;
        crate::station_pick::StationPick {
            alignment: self.aligns[align].2.clone(),
            left: CORRIDOR_PICK_HALF_WIDTH,
            right: CORRIDOR_PICK_HALF_WIDTH,
            boundaries: Vec::new(),
            text_height: self.heights.get(align).copied().unwrap_or_else(crate::station_pick::mark_size),
        }
    }

    /// A picked station as the typed line carries it: plain metres.
    fn picked_text(s: Option<f64>) -> String {
        s.map(|s| format!("{s:.2}")).unwrap_or_default()
    }

    /// The picks are in: the line for them, in station order. A refusal
    /// (none is expected: everything else was checked at OK) restarts the
    /// picks and is said in the prompt, as no dialog may open now.
    fn dispatch_picked(&mut self, from: Option<f64>, to: Option<f64>) -> CommandStep {
        let (from, to) = match (from, to) {
            (Some(f), Some(t)) if t < f => (Some(t), Some(f)),
            other => other,
        };
        // A pick on the alignment's start or end (the END snap) is that
        // end, as Enter is: sent as two decimals, an end of 100.046 would
        // read 100.05, past the alignment, and be refused at every try.
        let a = &self.aligns[self.pairs[self.pair].0].2;
        let at = |s: f64, end: f64| (a.station_to_internal(s) - a.station_to_internal(end)).abs() < 0.006;
        let from = from.filter(|s| !at(*s, a.sta_start));
        let to = to.filter(|s| !at(*s, a.built_sta_end()) && !at(*s, a.sta_end()));
        match self.line_for(&Self::picked_text(from), &Self::picked_text(to)) {
            Ok(line) => {
                self.stage = CorridorStage::Done;
                self.error = None;
                CommandStep::Dispatch(line)
            }
            Err(e) => {
                self.error = Some(e);
                self.stage = CorridorStage::From;
                CommandStep::NeedPoint
            }
        }
    }

    /// What Create would update: the corridor that has the name the
    /// command will read (blank: the alignment's name), as `line_for`
    /// looks it up.
    fn updates(&self) -> Option<String> {
        let alignment = &self.aligns[self.pairs.get(self.pair)?.0].0;
        let name = self.name.split_whitespace().collect::<Vec<_>>().join("_");
        let target = if name.is_empty() { alignment.clone() } else { name };
        let old = find_named(&self.corridors.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), &target)?;
        Some(format!("Updates the existing corridor '{}'. Its regions and targets are kept.", self.corridors[old].0))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Create Corridor").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not built: {e}"), align_h: None });
        }
        let choice = |id: &str, label: &str, options: Vec<String>, i: usize| DialogControl::Choice { id: id.into(), label: label.into(), options, default_index: i };
        let surfaces = std::iter::once("(none)".to_string()).chain(self.surfaces.iter().cloned()).collect();
        // One help line (batch 9): the list of corridors is gone (a name
        // in use is asked about after Create), and what an assembly is
        // (from the library, without a daylight piece) is said in its row
        // of the list, not in two more lines.
        let mut d = d.with_control(DialogControl::InfoText { text: CORRIDOR_HELP.into(), align_h: None });
        // B3, said before the build, when it applies to what is chosen.
        if let Some(w) = self.unused_surface() {
            d = d.with_control(DialogControl::InfoText { text: w, align_h: None });
        }
        let labels = self
            .assemblies
            .iter()
            .enumerate()
            .map(|(i, n)| match (i < self.library, self.daylights.get(i).copied().unwrap_or(true) || self.surfaces.is_empty()) {
                (true, true) => n.clone(),
                (true, false) => format!("{n} (no daylight)"),
                (false, true) => format!("{n} (library)"),
                (false, false) => format!("{n} (library, no daylight)"),
            })
            .collect();
        // What it acts on, then its name, then the settings most runs
        // leave alone under Options (AGREED section 7, rule 9).
        d.with_control(choice("alignment", "Alignment and design profile", self.pairs.iter().map(|&(a, q)| format!("{} \u{2014} {}", self.aligns[a].0, self.aligns[a].1[q])).collect(), self.pair))
            .with_control(choice("assembly", "Assembly", labels, self.assembly))
            .with_control(choice("surface", "Daylight surface (none: no daylight)", surfaces, self.surf))
            .with_control(DialogControl::Text { id: "name".into(), label: "Name".into(), default: self.name.clone() })
            // Open when the dialog came back with a refusal or an option is
            // already set: nothing the user must see is behind a fold.
            .with_control(super::dialog_rules::options_group_shown(
                vec![
                DialogControl::Text { id: "freq".into(), label: "Section spacing (m)".into(), default: self.freq.clone() },
                DialogControl::Text { id: "curvefreq".into(), label: "On curves (m)".into(), default: self.curve_freq.clone() },
                DialogControl::InfoText { text: "On curves and spirals: blank uses the section spacing.".into(), align_h: None },
                // Short labels: inside a group the host gives a label 110 px
                // (plugin_dialog.rs, LABEL_WIDTH) and wraps the rest.
                DialogControl::Text { id: "from".into(), label: "From station".into(), default: self.from.clone() },
                DialogControl::Text { id: "to".into(), label: "To station".into(), default: self.to.clone() },
                DialogControl::Checkbox { id: "pick".into(), label: "Pick From and To on plan, after Create".into(), default: self.pick },
                DialogControl::InfoText { text: "Blank From or To: the alignment's start or end.".into(), align_h: None },
                ],
                self.error.is_some() || self.pick || !self.from.trim().is_empty() || !self.to.trim().is_empty() || self.freq.trim() != "10" || !self.curve_freq.trim().is_empty(),
            ))
        .submit_label("Create")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let suggested = self.suggestion();
        for (id, i, n) in [
            ("alignment", &mut self.pair, self.pairs.len()),
            ("assembly", &mut self.assembly, self.assemblies.len()),
            ("surface", &mut self.surf, self.surfaces.len() + 1),
        ] {
            if let Some(DialogValue::Choice { index, .. }) = values.get(id) {
                if *index < n {
                    *i = *index;
                }
            }
        }
        for (id, v) in [("freq", &mut self.freq), ("curvefreq", &mut self.curve_freq), ("from", &mut self.from), ("to", &mut self.to), ("name", &mut self.name)] {
            match values.get(id) {
                Some(DialogValue::Text(t)) => *v = t.trim().to_owned(),
                Some(DialogValue::Number(x)) => *v = x.to_string(),
                _ => {}
            }
        }
        if let Some(DialogValue::Bool(b)) = values.get("pick") {
            self.pick = *b;
        }
        // The suggested name left as it was follows the alignment chosen.
        if self.name == suggested {
            self.name = self.suggestion();
        }
        // Picked on plan: the typed stations are ignored (and kept in their
        // boxes); the rest is checked now, for the whole alignment.
        let (from, to): (String, String) = if self.pick { Default::default() } else { (self.from.split_whitespace().collect(), self.to.split_whitespace().collect()) };
        self.line_for(&from, &to)
    }

    /// The line to dispatch for the kept values with this station range
    /// (blank: the alignment's start or end), or why the command would
    /// refuse them.
    fn line_for(&self, from: &str, to: &str) -> Result<String, String> {
        let (align, chosen) = self.pairs[self.pair];
        let (alignment, profiles, geometry) = &self.aligns[align];
        // As the typed form reads them: `_` for a space; stations and the
        // frequency with no spaces.
        let under = |s: &str| s.split_whitespace().collect::<Vec<_>>().join("_");
        let freq: String = self.freq.split_whitespace().collect();
        let f = corridor_freq(&freq)?;
        let curve_freq: String = self.curve_freq.split_whitespace().collect();
        if !curve_freq.is_empty() {
            corridor_freq(&curve_freq).map_err(|e| e.replacen("FREQ=", "CURVEFREQ=", 1))?;
        }
        let range = [("FROM", &from), ("TO", &to)].map(|(k, s)| if s.is_empty() { Ok(None) } else { parse_station(s).map(Some).map_err(|e| format!("{k}: {e}")) });
        let [start, end] = range;
        let (start, end) = (start?, end?);
        corridor_range(start, end)?;
        let name = self.name.split_whitespace().collect::<Vec<_>>().join(" ");
        // The same check the command makes: a range off the picked
        // alignment reopens this dialog instead of dispatching a line the
        // command would refuse.
        let shown = if name.is_empty() { alignment.clone() } else { name.clone() };
        corridor_range_on(geometry, start, end).map_err(|e| format!("Corridor '{shown}': {e}"))?;
        // The line carries the alignment as its trailing words.
        if let Some(e) = rest_name_refusal("alignment", alignment) {
            return Err(e);
        }
        // Look up what the command will read: NAME= as sent (spaces as `_`),
        // or the alignment's name when blank.
        let target = if name.is_empty() { alignment.clone() } else { under(&name) };
        let old = find_named(&self.corridors.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), &target).map(|i| &self.corridors[i]);
        if let Some((n, a)) = old {
            corridor_owner(n, a, alignment)?;
        } else {
            // A new corridor's name is the typed one, trimmed; empty is refused.
            new_corridor_name((!name.is_empty()).then(|| target.as_str()), alignment)?;
        }
        // PROFILE=, ASSEMBLY= and SURF= carry a name as one `_`-for-space
        // token; the command's find_named could read another name when a
        // real `_` sits beside the spaced spelling, so each token must read
        // back as the one chosen.
        let carried = |what: &str, list: &[String], token: &str, chosen: usize| -> Result<String, String> {
            match find_named(list, token) {
                Some(i) if i == chosen => Ok(token.to_owned()),
                Some(i) => Err(format!("'{}': the typed line would read another {what} ('{}'); choose another", list[chosen], list[i])),
                None => Err(format!("'{}': the typed line can't carry this {what}'s name", list[chosen])),
            }
        };
        let profile = carried("profile", profiles, &under(&profiles[chosen]), chosen)?;
        let assembly = carried("assembly", &self.assemblies, &under(&self.assemblies[self.assembly]), self.assembly)?;
        let mut line = vec!["RD_CORRIDOR".to_string(), format!("PROFILE={profile}"), format!("ASSEMBLY={assembly}")];
        // A new corridor leaves the defaults out; an update states them,
        // as it keeps whatever is left out.
        match self.surf {
            0 if old.is_some() => line.push("SURF=-".into()),
            0 => {}
            i => line.push(format!("SURF={}", carried("surface", &self.surfaces, &under(&self.surfaces[i - 1]), i - 1)?)),
        }
        if f != 10.0 || old.is_some() {
            line.push(format!("FREQ={freq}"));
        }
        // An update states it, as it keeps whatever is left out.
        match (curve_freq.is_empty(), old.is_some()) {
            (false, _) => line.push(format!("CURVEFREQ={curve_freq}")),
            (true, true) => line.push("CURVEFREQ=-".into()),
            (true, false) => {}
        }
        for (k, s) in [("FROM", &from), ("TO", &to)] {
            match (s.is_empty(), old.is_some()) {
                (false, _) => line.push(format!("{k}={s}")),
                (true, true) => line.push(format!("{k}=*")),
                (true, false) => {}
            }
        }
        if !name.is_empty() {
            line.push(format!("NAME={}", under(&name)));
        }
        line.push(alignment.clone());
        Ok(line.join(" "))
    }
}

impl InteractiveCommand for CorridorDialog {
    /// U6: the suggested name (`<alignment> Corridor`) follows the
    /// alignment chosen in the open dialog, until the user types a name.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        use ocs_plugin_api::dialog::DialogActionResponse;
        if self.stage != CorridorStage::Form || self.confirm.is_some() || event.control_id != "alignment" || event.action != "change" {
            return DialogActionResponse::None;
        }
        let old = self.suggestion();
        if let Some(DialogValue::Choice { index, .. }) = &event.value {
            if *index < self.pairs.len() {
                self.pair = *index;
            }
        }
        let new = self.suggestion();
        super::dialog_rules::follow_name(&event, "name", &old, new, &mut self.name).map_or(DialogActionResponse::None, DialogActionResponse::UpdateValues)
    }
    fn prompt(&self) -> String {
        let alignment = &self.aligns[self.pairs[self.pair].0];
        let station = |s: f64| civil_engine::format::format_station(s, 2);
        let again = self.error.as_ref().map(|e| format!("{e}. Pick again. ")).unwrap_or_default();
        match self.stage {
            CorridorStage::From => format!("RD_CORRIDOR  {again}'{}': pick the From station, Enter to start at the alignment's start ({}):", alignment.0, station(alignment.2.sta_start)),
            CorridorStage::To(from) => format!(
                "RD_CORRIDOR  '{}': from {}, pick the To station, Enter to run to the alignment's end ({}):",
                alignment.0,
                station(from.unwrap_or(alignment.2.sta_start)),
                station(alignment.2.sta_end())
            ),
            _ => match &self.error {
                Some(e) => format!("RD_CORRIDOR  {e}. Fix the values:"),
                None => "RD_CORRIDOR  Corridor:".into(),
            },
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.stage {
            CorridorStage::From => {
                if let Some((s, _)) = self.station_pick().station_at(pt) {
                    self.error = None;
                    self.stage = CorridorStage::To(Some(s));
                }
                CommandStep::NeedPoint
            }
            CorridorStage::To(from) => {
                let Some((s, _)) = self.station_pick().station_at(pt) else { return CommandStep::NeedPoint };
                let start = from.unwrap_or(self.aligns[self.pairs[self.pair].0].2.sta_start);
                // The same station twice is no range: keep asking.
                if (s - start).abs() < 1e-6 {
                    return CommandStep::NeedPoint;
                }
                self.dispatch_picked(from, Some(s))
            }
            _ => CommandStep::NeedPoint,
        }
    }
    /// An Enter while the dialog is open (such as the one ending a
    /// dispatched line) keeps it; once answered it just ends. At the picks
    /// it is the alignment's start, then its end.
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            CorridorStage::From => {
                self.error = None;
                self.stage = CorridorStage::To(None);
                CommandStep::NeedPoint
            }
            CorridorStage::To(from) => {
                let a = &self.aligns[self.pairs[self.pair].0].2;
                // From picked at the very end leaves nothing to build.
                if from.is_some_and(|f| (a.sta_end() - f).abs() < 1e-6) {
                    return CommandStep::NeedPoint;
                }
                self.dispatch_picked(from, None)
            }
            _ if self.closed => CommandStep::Done,
            _ => CommandStep::NeedPoint,
        }
    }
    /// The station tick and label under the cursor; at To, From's tick
    /// stays and the corridor's outline grows from it to the cursor.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        let pick = self.station_pick();
        match self.stage {
            CorridorStage::From => pick.wires(pt),
            CorridorStage::To(from) => {
                let start = from.unwrap_or(pick.alignment.sta_start);
                let mut w = pick.wires_at(start, &civil_engine::corridor_region_edit::Snap::Rounded);
                if let Some((s, snap)) = pick.station_at(pt) {
                    if let Some(ring) = civil_engine::region_live::outline(&pick.alignment, start, s, pick.left, pick.right) {
                        let mut points: Vec<[f64; 3]> = ring.iter().map(|p| [p[0], p[1], 0.0]).collect();
                        points.extend(points.first().copied());
                        w.push(PreviewWire::Polyline { points, color: Some(crate::station_pick::CONTEXT) });
                    }
                    w.extend(pick.wires_at(s, &snap));
                }
                w
            }
            _ => Vec::new(),
        }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        if self.closed {
            return None;
        }
        Some(match &self.confirm {
            Some((question, _)) => super::dialog_rules::confirm("Create Corridor", question, "Update"),
            None => self.dialog(),
        })
    }
    /// Create on a name the project already has asks first (a dialog after
    /// a dialog, before any pick); Cancel there goes back to the values.
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            if self.confirm.take().is_some() {
                return CommandStep::NeedPoint;
            }
            self.closed = true;
            self.stage = CorridorStage::Done;
            return CommandStep::Done;
        };
        let taken = match self.confirm.take() {
            Some((_, line)) => Ok(line),
            None => match (self.take(&values), self.updates()) {
                (Ok(line), Some(question)) => {
                    self.error = None;
                    self.confirm = Some((question, line));
                    return CommandStep::NeedPoint;
                }
                (taken, _) => taken,
            },
        };
        match taken {
            // F1.9: everything but the stations is good; they are picked
            // next, and the last pick dispatches.
            Ok(_) if self.pick => {
                self.closed = true;
                self.error = None;
                self.stage = CorridorStage::From;
                CommandStep::NeedPoint
            }
            Ok(line) => {
                self.closed = true;
                self.error = None;
                self.stage = CorridorStage::Done;
                CommandStep::Dispatch(line)
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// The `BALANCE` switch if given, and the other options.
type BalanceSplit = (Option<bool>, Vec<(String, String)>);

/// Take `BALANCE=on|off` out of `RD_SUPERELEV`'s options.
fn split_balance(opts: Vec<(String, String)>) -> Result<BalanceSplit, String> {
    let mut balance = None;
    let mut rest = Vec::new();
    for (k, v) in opts {
        if k == "BALANCE" {
            balance = Some(match v.to_ascii_lowercase().as_str() {
                "on" | "yes" | "true" | "1" => true,
                "off" | "no" | "false" | "0" => false,
                _ => return Err(format!("BALANCE={v}: use on or off")),
            });
        } else {
            rest.push((k, v));
        }
    }
    Ok((balance, rest))
}

/// `RD_SUPERELEV` options applied to `base`, then checked.
pub(super) fn super_settings(base: SuperelevationSettings, opts: &[(String, String)]) -> Result<SuperelevationSettings, String> {
    // Every value is finite (`num`), so plain comparisons are enough below.
    let mut s = base;
    for (k, v) in opts {
        let num = || v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{k}={v}: needs a number"));
        match k.as_str() {
            "SPEED" => s.design_speed_kmh = num()?,
            "EMAX" => s.e_max = num()?,
            "NC" => s.normal_crown = num()?,
            "LANE" => s.lane_width = num()?,
            "LANES" => s.lanes_rotated = v.parse().ok().filter(|n| *n >= 1).ok_or_else(|| format!("LANES={v}: needs a whole number of at least 1"))?,
            "TANGENT" => s.runoff_on_tangent = num()?,
            "ROLLOVER" => s.max_rollover = num()?,
            _ => return Err(format!("Unknown option '{k}' (SPEED, EMAX, NC, LANE, LANES, TANGENT, ROLLOVER, BALANCE)")),
        }
    }
    if !(20.0..=130.0).contains(&s.design_speed_kmh) {
        return Err(format!("SPEED={}: the design speed must be 20 to 130 km/h", s.design_speed_kmh));
    }
    if s.normal_crown <= 0.0 {
        return Err(format!("NC={}: the normal crown must be more than 0%", s.normal_crown));
    }
    if s.e_max <= s.normal_crown {
        return Err(format!("EMAX={}: e max must be more than the normal crown ({}%)", s.e_max, s.normal_crown));
    }
    if s.lane_width <= 0.0 {
        return Err(format!("LANE={}: the lane width must be more than 0", s.lane_width));
    }
    if s.max_rollover <= 0.0 {
        return Err(format!("ROLLOVER={}: the maximum shoulder rollover must be more than 0%", s.max_rollover));
    }
    if !(0.0..=1.0).contains(&s.runoff_on_tangent) {
        return Err(format!("TANGENT={}: the share of runoff on the tangent must be 0 to 1", s.runoff_on_tangent));
    }
    Ok(s)
}

/// `RD_SUPERELEV [alignment] [SPEED=<km/h>] [EMAX=<%>] [NC=<%>] [LANE=<m>]
/// [LANES=<n>] [TANGENT=<fraction>] [ROLLOVER=<%>] [BALANCE=on|off]`: superelevate an alignment (Civil 3D's
/// Calculate Superelevation, AASHTO metric). Starts from its stored settings
/// (or 80 km/h, 6%, 2%, 3.6 m, 1 lane, 2/3), saves them in
/// `super/<alignment>.json`, lists the curves, writes
/// `reports/<alignment>_Superelevation.csv` and rebuilds the corridors on the
/// alignment, whose superelevated lanes follow it. The critical stations are
/// recalculated whenever the alignment changes. `RD_SUPERELEV <alignment> -`
/// removes it, with its stored settings and superelevation table. Bare, it
/// opens [`SuperDialog`] (with no alignments, pick one); with options and no
/// alignment, pick it. `BALANCE=on` takes the rows from the whole-alignment
/// balance (`civil_engine::balance::calculate_balanced`; spiral curves and
/// refused pairs keep the plain row, with a warning saying so); it is saved
/// in the file and stays until `BALANCE=off`. Off by default.
pub fn super_elev(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            if let Some(d) = SuperDialog::from_project(&project::current(host)?) {
                host.start_interactive(crate::commands::polished(Box::new(d)));
                return Ok(());
            }
        }
        let (opts, hex, rest) = split_args(args);
        let (remove, rest) = match rest.strip_suffix('-') {
            Some(r) if r.is_empty() || r.ends_with(' ') => (true, r.trim_end().to_owned()),
            _ => (false, rest),
        };
        if remove && rest.is_empty() && hex.is_none() {
            project::current(host)?;
            PickAlignment { command: "RD_SUPERELEV", args: "-".into() }.start(host);
            return Ok(());
        }
        let Some(name) = alignment_or_pick(host, "RD_SUPERELEV", &opts, hex, rest)? else { return Ok(()) };
        let p = project::current(host)?;
        let data = p.alignment(&name)?;
        let name = data.name.clone().unwrap_or(name);
        let report_path = p.dir.join("reports").join(format!("{}_Superelevation.csv", project::file_stem(&name)));
        if remove {
            if !opts.is_empty() {
                return Err("RD_SUPERELEV <alignment> - takes no options".into());
            }
            let gone = p.load_super_file(&name);
            if !p.delete_super(&name)? {
                return Err(format!("'{name}' has no superelevation"));
            }
            let _ = civil_engine::history::remove_file(&report_path);
            host.push_undo(&undo_cmd("RD_SUPERELEV"));
            draw_alignment(host, &data)?;
            refresh_dependents(host, &p, &name);
            host.bump_geometry();
            host.set_dirty();
            let lost = gone.map_or_else(String::new, |f| {
                let mut parts = Vec::new();
                if !f.overrides.is_empty() {
                    parts.push(plural(f.overrides.len(), "hand override"));
                }
                if f.plan.choices() > 0 {
                    parts.push(plural(f.plan.choices(), "balance choice"));
                }
                if parts.is_empty() { String::new() } else { format!(" (with its {})", parts.join(" and ")) }
            });
            host.push_info(&format!("Civil-OCS: removed the superelevation of '{name}'{lost}; its corridors are at normal crown."));
            return Ok(());
        }
        let a = Alignment::new(&data).map_err(|e| e.to_string())?;
        // A file that is there but unreadable is not "no superelevation":
        // writing the settings over it would drop its hand overrides.
        let file_path = p.core().super_path(&name);
        if file_path.exists() && p.load_super_file(&name).is_none() {
            return Err(format!("{} cannot be read; fix or remove it, nothing was changed.", file_path.display()));
        }
        let (balance, opts) = split_balance(opts)?;
        let base = super_base(&p, &name, &a);
        // A8: the speed is the alignment's own. With none set and none
        // typed, say what is used and where it is set, before the result.
        if !opts.iter().any(|(k, _)| k == "SPEED") {
            if a.design_speeds.is_empty() {
                host.push_output(&format!("  {}", no_speed_line(&name, base.design_speed_kmh)));
            } else if let Some(old) = p.load_super(&name).map(|s| s.design_speed_kmh).filter(|old| (old - base.design_speed_kmh).abs() > 1e-9) {
                // The Design Speeds replace the speed of the last
                // calculation, which may have been typed on purpose: say
                // so, and how to keep another.
                host.push_output(&format!(
                    "  Design speed {} km/h, from the Design Speeds of '{name}'. The last calculation used {old} km/h; SPEED= sets another for one run.",
                    base.design_speed_kmh
                ));
            }
        }
        let s = super_settings(base, &opts)?;
        // A table written by RD_SUPEREDIT and not edited since describes the
        // rows as they are now. Once these settings change them it is stale,
        // and applying it would read its old values as hand edits.
        let table_path = p.super_table_path(&name);
        let table_untouched = p.load_super_file(&name).is_some_and(|old| {
            let (rows, _) = civil_engine::superelevation::calculate_file(&a, &old);
            crate::supertable::read(&table_path, &a).is_ok_and(|t| crate::supertable::matches(&t, &rows))
        });
        // Before these settings are saved, to tell a table edited after the
        // last export from one left behind by a later change.
        let data_before = super_data_modified(&p, &name);
        p.save_super(&name, &s)?;
        let mut file = p.load_super_file(&name).unwrap_or_default();
        let mut mode_note = None;
        if let Some(b) = balance.filter(|b| *b != file.balance) {
            file.balance = b;
            // BALANCE=on on a manual file: the choices stay and apply, but
            // curves and pairs without one are automatic again.
            if b && file.plan.mode == civil_engine::superelevation::BalanceMode::Manual {
                file.plan.mode = civil_engine::superelevation::BalanceMode::Auto;
                mode_note = Some("BALANCE=on: the saved balance choices are kept and applied; curves and pairs without a choice are balanced automatically again.");
            }
            p.save_super_file(&name, &file)?;
        }
        let (curves, warnings) = civil_engine::superelevation::calculate_file(&a, &file);
        let st = |x: f64| draw::format_station(a.internal_to_station(x), 2);
        if table_untouched {
            if !crate::supertable::read(&table_path, &a).is_ok_and(|t| crate::supertable::matches(&t, &curves)) {
                crate::supertable::write(&table_path, &a, &curves)?;
                host.push_output("  The superelevation table was rewritten to the new rows.");
            }
        } else if table_path.exists() {
            let stale = data_before.zip(modified(&table_path)).is_some_and(|(data, csv)| data > csv);
            if stale {
                host.push_output(&format!(
                    "  The superelevation table is older than the alignment or its superelevation (they changed after it was written); {} shows the current rows.",
                    ribbon_path("RD_SUPEREDIT")
                ));
            } else {
                host.push_output(&format!("  The superelevation table has edits that were not applied; {} shows them, and its OK applies them.", ribbon_path("RD_SUPEREDIT")));
            }
        }
        let spiral_at = |x: f64| a.elements.iter().any(|e| matches!(e, Element::Spiral(_)) && ((a.station_to_internal(e.sta_start()) - x).abs() < 1e-6 || (a.station_to_internal(e.sta_start()) + e.length() - x).abs() < 1e-6));
        host.push_output(&format!(
            "  {name}: {} km/h, e max {}%, normal crown {}%, {} × {} m {}, {:.0}% of runoff on the tangent{}",
            s.design_speed_kmh,
            s.e_max,
            s.normal_crown,
            s.lanes_rotated,
            s.lane_width,
            one_or(s.lanes_rotated, "lane", "lanes"),
            s.runoff_on_tangent * 100.0,
            if file.balance { ", balanced as a whole" } else { "" }
        ));
        for (i, c) in curves.iter().enumerate() {
            let (b, e) = if spiral_at(c.start) { ("TS", "ST") } else { ("PC", "PT") };
            let side = if c.side == civil_engine::alignment::Side::Right { "right" } else { "left" };
            host.push_output(&format!("  Curve {}: {b} {} – {e} {}, R {:.3} m {side}, e {:.2}%", i + 1, st(c.start), st(c.end), c.radius, c.e_design));
        }
        if let Some(n) = mode_note {
            host.push_output(&format!("  {n}"));
        }
        let line = balance_choices_line(&a, &file);
        if !line.is_empty() {
            host.push_output(&line);
        }
        // A8: the warnings are in the report, one per row; the closing
        // line counts them and names the file.
        if let Some(dir) = report_path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        }
        civil_engine::history::write(&report_path, report::super_report(&a, &s, &curves, &warnings)).map_err(|e| format!("Cannot write {}: {e}", report_path.display()))?;
        host.push_undo(&undo_cmd("RD_SUPERELEV"));
        draw_alignment(host, &data)?;
        refresh_dependents(host, &p, &name);
        host.bump_geometry();
        host.set_dirty();
        let counted = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
        host.push_info(&format!(
            "Civil-OCS: '{name}' superelevated: {}, {}. {} {}.",
            counted(curves.len(), "curve"),
            counted(warnings.len(), "warning"),
            if warnings.is_empty() { "Report:" } else { "Listed in" },
            report_path.display()
        ));
        next_in_job(host, "RD_SUPERELEV");
        Ok(())
    });
}

/// The settings `RD_SUPERELEV` starts from for alignment `name`: its stored
/// ones, or the defaults. The design speed is the alignment's own (A8): the
/// first row of its Design Speeds, whenever it has any, so a speed set
/// there after a first calculation is the one the next calculation uses.
/// With none set it is the stored speed, or the default 80 km/h (which
/// [`no_speed_line`] then says). A typed `SPEED=` is applied on top.
fn super_base(p: &Project, name: &str, a: &Alignment) -> SuperelevationSettings {
    let mut s = p.load_super(name).unwrap_or_default();
    if let Some(&(_, v)) = a.design_speeds.first() {
        s.design_speed_kmh = v;
    }
    s
}

/// Said before a superelevation is calculated on an alignment that has no
/// Design Speeds: the speed used, and the button that sets it.
fn no_speed_line(name: &str, kmh: f64) -> String {
    format!("No design speed set for '{name}': using {kmh} km/h. Set it in {}.", ribbon_path("RD_ALIGNSPEED"))
}

/// `RD_SUPERELEV`'s options, in dialog order.
const SUPER_KEYS: [&str; 7] = ["SPEED", "EMAX", "NC", "LANE", "LANES", "TANGENT", "ROLLOVER"];

/// The option values of `s`, as [`SUPER_KEYS`] (exact, so they read back
/// the same).
fn super_fields(s: &SuperelevationSettings) -> [String; 7] {
    [s.design_speed_kmh, s.e_max, s.normal_crown, s.lane_width, f64::from(s.lanes_rotated), s.runoff_on_tangent, s.max_rollover].map(|x| x.to_string())
}

/// The bare `RD_SUPERELEV` dialog: the alignment and every option,
/// prefilled from its stored settings (or the command's defaults). OK
/// checks them as the typed form does and dispatches it; a refusal reopens
/// it with the error.
///
/// The host can't refresh the fields while the dialog is open, so an OK
/// with another alignment reopens it with that alignment's values in the
/// fields left as they were (edited ones are kept), unless they are the same.
struct SuperDialog {
    /// Alignments and the settings each starts from.
    aligns: Vec<(String, SuperelevationSettings)>,
    align: usize,
    /// The alignment whose settings the fields were filled from.
    shown: usize,
    /// As [`SUPER_KEYS`].
    values: [String; 7],
    /// Whether each alignment's file has the whole-alignment balance on.
    balances: Vec<bool>,
    /// Whether each alignment lacks Design Speeds (the dialog then says
    /// which speed is used and where it is set).
    no_speed: Vec<bool>,
    /// The tick, filled from `balances[shown]`.
    balance: bool,
    error: Option<String>,
    /// OK or Cancel was given (see [`CorridorDialog`]).
    closed: bool,
}

impl SuperDialog {
    /// `None` without an alignment.
    fn from_project(p: &Project) -> Option<Self> {
        let (mut balances, mut no_speed) = (Vec::new(), Vec::new());
        let aligns: Vec<(String, SuperelevationSettings)> = p
            .alignments()
            .iter()
            .filter_map(|d| {
                let a = Alignment::new(d).ok()?;
                let n = a.name.clone()?;
                let s = super_base(p, &n, &a);
                balances.push(p.load_super_file(&n).is_some_and(|f| f.balance));
                no_speed.push(a.design_speeds.is_empty());
                Some((n, s))
            })
            .collect();
        (!aligns.is_empty()).then(|| Self { no_speed, ..Self::new(aligns, balances) })
    }

    fn new(aligns: Vec<(String, SuperelevationSettings)>, balances: Vec<bool>) -> Self {
        let values = super_fields(&aligns[0].1);
        Self { balance: balances[0], no_speed: vec![false; aligns.len()], balances, aligns, align: 0, shown: 0, values, error: None, closed: false }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Calculate Superelevation").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not calculated: {e}"), align_h: None });
        }
        let (shown_name, shown_set) = &self.aligns[self.shown];
        let kept = format!("hand overrides made in the {} are kept", civil_ribbon::place_of("RD_SUPEREDIT").map_or("Superelevation Table", |p| p.label));
        d = d.with_control(DialogControl::InfoText {
            text: if self.no_speed[self.shown] {
                format!("{} AASHTO metric; {kept}.", no_speed_line(shown_name, shown_set.design_speed_kmh))
            } else {
                format!("AASHTO metric. Values of '{shown_name}', at the first of its Design Speeds; {kept}.")
            },
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "alignment".into(), label: "Alignment".into(), options: self.aligns.iter().map(|(a, _)| a.clone()).collect(), default_index: self.align });
        let labels = ["Design speed (km/h)", "e max (%)", "Normal crown (%)", "Lane width (m)", "Lanes rotated (per side)", "Runoff on tangent", "Max rollover (%)"];
        let steps = [10.0, 0.5, 0.5, 0.05, 1.0, 0.05, 0.5];
        // Numbers (rule 4); a value refused stays as it came, NaN for none.
        let field = |i: usize| DialogControl::Number {
            id: SUPER_KEYS[i].to_lowercase(),
            label: labels[i].into(),
            default: self.values[i].trim().parse().unwrap_or(f64::NAN),
            min: Some(0.0),
            max: (i == 5).then_some(1.0),
            step: Some(steps[i]),
        };
        for i in 0..5 {
            d = d.with_control(field(i));
        }
        let shown = super_fields(&self.aligns[self.shown].1);
        let changed = self.balance != self.balances[self.shown] || self.values[5..] != shown[5..];
        d.with_control(super::dialog_rules::options_group_shown(
            vec![
                field(5),
                DialogControl::InfoText { text: "Runoff on tangent: the share of the runoff before the curve, 0 to 1.".into(), align_h: None },
                field(6),
                DialogControl::Checkbox { id: "balance".into(), label: "Balance the curves as a whole (clashing transitions fixed; spiral curves keep the plain row)".into(), default: self.balance },
            ],
            self.error.is_some() || changed,
        ))
        .submit_label("Calculate")
    }

    /// Keep the submitted values, then the line to dispatch, or why the
    /// command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("alignment") {
            if *index < self.aligns.len() {
                self.align = *index;
            }
        }
        for (k, v) in SUPER_KEYS.iter().zip(&mut self.values) {
            match values.get(&k.to_lowercase()) {
                // As the typed form reads a value: no spaces.
                Some(DialogValue::Text(t)) => *v = t.split_whitespace().collect(),
                Some(DialogValue::Number(x)) => *v = x.to_string(),
                _ => {}
            }
        }
        if let Some(DialogValue::Bool(b)) = values.get("balance") {
            self.balance = *b;
        }
        let (alignment, base) = &self.aligns[self.align];
        if self.align != self.shown {
            // The fields were the other alignment's: refill the untouched ones.
            let (old, new) = (super_fields(&self.aligns[self.shown].1), super_fields(base));
            let was = self.shown;
            self.shown = self.align;
            let mut changed = false;
            if self.balance == self.balances[was] && self.balances[self.align] != self.balance {
                self.balance = self.balances[self.align];
                changed = true;
            }
            for ((v, o), n) in self.values.iter_mut().zip(&old).zip(new) {
                if v == o && *o != n {
                    *v = n;
                    changed = true;
                }
            }
            if changed {
                return Err(format!("the fields now show the settings of '{alignment}'; check them"));
            }
        }
        let opts: Vec<(String, String)> = SUPER_KEYS.iter().zip(&self.values).map(|(k, v)| (k.to_string(), v.clone())).collect();
        super_settings(base.clone(), &opts)?;
        // The line carries the alignment as its trailing words.
        if let Some(e) = rest_name_refusal("alignment", alignment) {
            return Err(e);
        }
        let mut line = vec!["RD_SUPERELEV".to_string()];
        line.extend(opts.iter().map(|(k, v)| format!("{k}={v}")));
        // Only a change of the stored switch goes on the line.
        if self.balance != self.balances[self.align] {
            line.push(format!("BALANCE={}", if self.balance { "on" } else { "off" }));
        }
        line.push(alignment.clone());
        Ok(line.join(" "))
    }
}

impl InteractiveCommand for SuperDialog {
    /// Hunt (pattern 1): the untouched fields follow the alignment, in the open dialog. It took an
    /// OK and a reopened dialog ("the fields now show ...") before. What
    /// the user typed is kept, as `take` keeps it.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || !super::dialog_rules::is_list_change(&event, &["alignment"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let _ = self.take(&super::dialog_rules::event_values(&event));
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SUPERELEV  {e}. Fix the values:"),
            None => "RD_SUPERELEV  Superelevation:".into(),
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

/// `RD_SUPEREDIT <alignment>`: edit the superelevation table (Civil 3D's
/// Superelevation Tabular Editor) in a dialog: one row per curve with e and
/// the 8 critical stations. OK applies the rows as `RD_SUPERAPPLY` does (a
/// value that differs from the calculated one is a hand override, a
/// calculated value clears it, and the critical stations must stay in
/// order). Cancel changes nothing. The table is also written to
/// `super/<alignment>.csv` as an export. A table with changes not applied
/// yet is shown as it is, and kept if the dialog is cancelled.
pub fn super_edit(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.is_empty() {
            project::current(host)?;
            PickAlignment { command: "RD_SUPEREDIT", args: String::new() }.start(host);
            return Ok(());
        }
        let name = alignment_arg(host, args)?;
        let p = project::current(host)?;
        let a = load(host, &name)?;
        let name = a.name.clone().unwrap_or(name);
        // OK dispatches RD_SUPERAPPLY <name>: a name the line can't carry
        // could never be applied, so refuse it before the dialog opens.
        if let Some(e) = rest_name_refusal("alignment", &name) {
            return Err(e);
        }
        let file = p.load_super_file(&name).ok_or_else(|| format!("'{name}' has no superelevation. Calculate it with RD_SUPERELEV {name}."))?;
        let (curves, warnings) = civil_engine::superelevation::calculate_file(&a, &file);
        for w in &warnings {
            host.push_output(&format!("  Warning: {w}"));
        }
        let path = p.super_table_path(&name);
        let (rows, notice) = super_rows_to_open(host, &p, &a, &name, &path, &curves)?;
        // What the rows came from, for OK's line: the apply refuses if the
        // alignment or its superelevation changed while the dialog was open
        // (the Superelevation window's Save can, in its own process, and
        // applying the rows shown here would silently undo it).
        let expect = source_fingerprint(&[p.core().alignment_path(&name), p.core().super_path(&name)]);
        let dispatch = format!("RD_SUPERAPPLY {name} EXPECT={expect}");
        let stored = p.alignment_stored(&name)?;
        host.push_info(&format!(
            "Civil-OCS: superelevation table of '{name}': {}. Edit e and the critical stations; OK applies them.",
            plural(curves.len(), "curve")
        ));
        host.start_interactive(crate::commands::polished(Box::new(SuperEditDialog { a, name, path, file, curves, rows, notice, project: p, stored, dispatch, error: None, closed: false })));
        Ok(())
    });
}

/// When the alignment's superelevation data was last written: the rows come
/// from both the alignment and `super/<alignment>.json`.
/// RD_SUPERELEV's line about the balance choices a rerun kept: how many
/// apply, how many match nothing now, and that they are inert with the balance
/// off. Empty when the file has none.
fn balance_choices_line(a: &Alignment, file: &civil_engine::superelevation::SuperFile) -> String {
    use civil_engine::balance::{alignment_curve_info, resolve_plan};
    let n = file.plan.choices();
    if n == 0 {
        return String::new();
    }
    if !file.balance {
        return format!("  {} {} ignored while the balance is off.", plural(n, "saved balance choice"), one_or(n, "is", "are"));
    }
    let r = resolve_plan(a, &alignment_curve_info(a), &file.plan);
    let off = r.orphan_curves.len() + r.orphan_pairs.len();
    format!("  {} kept, {off} not applied (see warnings).", plural(n - off, "balance choice"))
}

fn super_data_modified(p: &Project, name: &str) -> Option<std::time::SystemTime> {
    [p.core().alignment_path(name), p.core().super_path(name)].into_iter().filter_map(|f| modified(&f)).max()
}

/// The rows the RD_SUPEREDIT dialog opens with, and a notice for the dialog
/// when it does not show a current table. The calculated rows are shown
/// when the table file is missing, unreadable, or matches them. A table
/// with real differences is shown when it is an edit (the file is newer
/// than the alignment's data, and kept until OK); when the data is newer the
/// table is stale and the current rows are shown instead, the file kept
/// until OK. Says what happens to the file in either case.
pub(super) fn super_rows_to_open(host: &mut dyn HostApi, p: &Project, a: &Alignment, name: &str, path: &std::path::Path, curves: &[civil_engine::superelevation::CurveSuper]) -> Result<(Vec<Vec<String>>, Option<String>), String> {
    use crate::supertable;
    if !path.exists() {
        supertable::write(path, a, curves)?;
        return Ok((supertable::rows(a, curves), None));
    }
    match supertable::read(path, a) {
        Ok(t) if !supertable::matches(&t, curves) => {
            let stale = super_data_modified(p, name).zip(modified(path)).is_some_and(|(data, csv)| data > csv);
            if stale {
                host.push_output(&format!(
                    "  The superelevation table of '{name}' is older than the alignment or its superelevation (they changed after it was written); the current rows are shown, not the table's. OK rewrites the file with them; Cancel leaves it as it is."
                ));
                let notice = "This table file is older than the alignment or its superelevation data: it was written before they last changed, so the current rows are shown. OK rewrites the file; Cancel leaves it as it is.".to_string();
                Ok((supertable::rows(a, curves), Some(notice)))
            } else {
                host.push_output(&format!("  The superelevation table of '{name}' has changes not applied yet; they are shown here. OK applies them and rewrites the file; Cancel leaves it as it is."));
                let notice = "This table file has changes not applied yet; they are shown here. OK applies them; Cancel leaves the file as it is.".to_string();
                Ok((supertable::cells(a, &t, curves), Some(notice)))
            }
        }
        Ok(_) => {
            supertable::write(path, a, curves)?;
            Ok((supertable::rows(a, curves), None))
        }
        Err(e) => {
            host.push_output(&format!("  The superelevation table of '{name}' cannot be read ({e}); the calculated rows are shown. OK replaces it; Cancel leaves it as it is."));
            Ok((supertable::rows(a, curves), None))
        }
    }
}

/// The overrides `rows` (curve number, 8 internal stations, e) give against
/// the calculated rows of `file`: a value more than 1 mm (or 0.001% for e)
/// away is an override; a calculated value is not. Errors when a row names no
/// curve or would put its critical stations out of order.
fn overrides_of_rows(a: &Alignment, name: &str, file: &civil_engine::superelevation::SuperFile, rows: &[crate::supertable::Row]) -> Result<Vec<civil_engine::superelevation::CurveOverride>, String> {
    use civil_engine::superelevation::{apply_override, calculate, calculate_file, matching_curve, overrides_from_table};
    // What the file's own formula gives without hand overrides.
    let (calc, _) = if file.balance {
        let mut bare = file.clone();
        bare.overrides.clear();
        calculate_file(a, &bare)
    } else {
        calculate(a, &file.settings)
    };
    // Rows by curve number; a curve with no row keeps its calculated values.
    let mut table: Vec<([f64; 8], f64)> = calc.iter().map(|c| (c.stations(), c.e_design)).collect();
    for (n, st, e) in rows {
        let slot = table.get_mut(n.wrapping_sub(1)).ok_or_else(|| format!("The table has a curve {n}, but '{name}' has {}.", plural(calc.len(), "curve")))?;
        *slot = (*st, *e);
    }
    let overrides = overrides_from_table(&calc, &table);
    let st = shown(a);
    for o in &overrides {
        let i = matching_curve(&calc, o).expect("made from these curves");
        let mut c = calc[i].clone();
        apply_override(&mut c, o, &st).map_err(|e| format!("Curve {}: {e}. Nothing applied.", i + 1))?;
    }
    Ok(overrides)
}

/// The RD_SUPEREDIT table dialog. OK checks the rows, writes the table as
/// the CSV export and dispatches `RD_SUPERAPPLY <name>`, which applies them.
/// A bad table opens the dialog again with the error and the rows as typed;
/// nothing is written.
struct SuperEditDialog {
    a: Alignment,
    name: String,
    path: std::path::PathBuf,
    file: civil_engine::superelevation::SuperFile,
    /// The calculated rows with overrides applied, for Side and Radius.
    curves: Vec<civil_engine::superelevation::CurveSuper>,
    rows: Vec<Vec<String>>,
    /// Shown inside the dialog: why these rows (an unapplied edit, a stale
    /// table file).
    notice: Option<String>,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
    /// The project and the alignment as read when the dialog opened: OK
    /// refuses when either the alignment or the superelevation file changed
    /// while it was open (the Superelevation window saves in its own
    /// process), so the rows on screen cannot undo that change.
    project: Project,
    stored: AlignmentData,
    /// The line OK dispatches, with the source fingerprint `EXPECT=`.
    dispatch: String,
}

impl SuperEditDialog {
    /// Check the submitted rows; on success, the table to write and apply.
    fn check(&self, rows: &[Vec<String>]) -> Result<Vec<crate::supertable::Row>, String> {
        let t = crate::supertable::from_rows(&self.a, rows)?;
        overrides_of_rows(&self.a, &self.name, &self.file, &t)?;
        Ok(t)
    }

    /// Read the alignment and superelevation file as they are now into the
    /// dialog, so the current rows are shown. What the dialog writes is
    /// rebuilt from them.
    fn reload(&mut self) -> Result<(), String> {
        let data = self.project.alignment_stored(&self.name)?;
        let a = Alignment::new(&data).map_err(|e| format!("'{0}' doesn't build now: {e}", self.name))?;
        let file = self
            .project
            .core()
            .read_super_file(&self.name)?
            .ok_or_else(|| format!("'{0}' has no superelevation now (it was removed)", self.name))?;
        let (curves, _) = civil_engine::superelevation::calculate_file(&a, &file);
        let expect = source_fingerprint(&[self.project.core().alignment_path(&self.name), self.project.core().super_path(&self.name)]);
        self.dispatch = format!("RD_SUPERAPPLY {} EXPECT={expect}", self.name);
        self.a = a;
        self.file = file;
        self.stored = data;
        self.curves = curves;
        self.rows = crate::supertable::rows(&self.a, &self.curves);
        self.error = Some(format!(
            "The alignment or superelevation of '{}' changed while this dialog was open (the Superelevation window's Save, RD_SUPERELEV or an alignment edit); nothing was applied.",
            self.name
        ));
        self.notice = Some("The current rows are shown; the rows typed here were not applied. OK applies the current rows as they are.".to_owned());
        Ok(())
    }

    /// The rows to show again: the submitted cells, blank ones dropped,
    /// widened to the table's columns.
    fn kept(rows: &[Vec<String>]) -> Vec<Vec<String>> {
        rows.iter()
            .filter(|r| !r.iter().skip(3).all(|c| c.trim().is_empty()))
            .map(|r| {
                let mut r = r.clone();
                r.resize(crate::supertable::HEADERS.len(), String::new());
                r
            })
            .collect()
    }
}

impl InteractiveCommand for SuperEditDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SUPEREDIT  {e}. Fix the table:"),
            None => format!("RD_SUPEREDIT  Superelevation table of '{}':", self.name),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// After a pick, the host ends the dispatched line with an Enter: keep
    /// the dialog.
    fn on_enter(&mut self) -> CommandStep {
        if self.closed { CommandStep::Done } else { CommandStep::NeedPoint }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| super_edit_dialog(&self.name, &self.rows, self.error.as_deref(), self.notice.as_deref()))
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
        let same_alignment = self.project.alignment_stored(&self.name).ok().as_ref() == Some(&self.stored);
        let same_file = self.project.core().read_super_file(&self.name).ok().flatten().as_ref() == Some(&self.file);
        if !(same_alignment && same_file) {
            if let Err(e) = self.reload() {
                self.error = Some(format!(
                    "The alignment or superelevation of '{}' changed while this dialog was open and cannot be read now: {e}. Nothing was applied.",
                    self.name
                ));
            }
            return CommandStep::NeedPoint;
        }
        let result = self
            .check(rows)
            .and_then(|t| crate::supertable::write_rows(&self.path, &self.a, &t, &self.curves));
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

/// The RD_SUPEREDIT dialog: one row per curve; rows are matched by Curve.
fn super_edit_dialog(name: &str, rows: &[Vec<String>], error: Option<&str>, notice: Option<&str>) -> DialogDef {
    let mut d = DialogDef::new(format!("Superelevation table of '{name}'")).width(1280.0);
    if let Some(e) = error {
        d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}. Nothing changed."), align_h: None });
    }
    if let Some(n) = notice {
        d = d.with_control(DialogControl::InfoText { text: n.to_owned(), align_h: None });
    }
    d.with_control(DialogControl::InfoText {
        text: "One row per curve: E and the 8 critical stations, as displayed stations. Curve, Side, Radius and the runout and runoff \
               at each end (metres, from the row's stations) are for reading; rows are matched by Curve. A value equal to the calculated \
               one clears its override, and the critical stations must stay in order."
            .into(),
        align_h: None,
    })
    .with_control(DialogControl::Table {
        id: "table".into(),
        label: None,
        headers: crate::supertable::HEADERS.iter().map(|h| h.to_string()).collect(),
        rows: rows.to_vec(),
        allow_add: true,
        allow_delete: true,
    })
}

/// `RD_SUPERAPPLY <alignment> [EXPECT=<fingerprint>]`: read the
/// superelevation table back. A value that differs from the calculated one
/// (by more than 1 mm, or 0.001% for e) becomes a hand override; a
/// calculated value clears it. Critical stations must stay in order. Saves,
/// rewrites the report and rebuilds the alignment's corridors. Typed only:
/// the RD_SUPEREDIT dialog's OK runs it, with `EXPECT=` the fingerprint of
/// the files its rows came from, so a change made while the dialog was open
/// is refused instead of undone.
pub fn super_apply(host: &mut dyn HostApi, args: &str) {
    use civil_engine::superelevation::{calculate_file, STATION_NAMES};
    report(host, |host| {
        // The table dialog's OK carries EXPECT= (the alignment and
        // superelevation files its rows were built from) and TABLE= (the
        // table file it wrote).
        let DialogTokens { args, expect, table } = split_dialog_tokens(args)?;
        if args.is_empty() {
            project::current(host)?;
            PickAlignment { command: "RD_SUPERAPPLY", args: String::new() }.start(host);
            return Ok(());
        }
        let name = alignment_arg(host, args)?;
        let p = project::current(host)?;
        let a = load(host, &name)?;
        let name = a.name.clone().unwrap_or(name);
        let path = p.super_table_path(&name);
        if let Some(expect) = expect.as_deref() {
            let now = source_fingerprint(&[p.core().alignment_path(&name), p.core().super_path(&name)]);
            if now != expect {
                let note = drop_unapplied_table(&path, table.as_deref());
                return Err(format!(
                    "The alignment or superelevation of '{name}' changed while its table was open in the dialog (the Superelevation window's Save, RD_SUPERELEV or an alignment edit wrote it); nothing was applied.{note} Open it again with RD_SUPEREDIT {name} to get the current rows."
                ));
            }
        }
        let mut file = p.load_super_file(&name).ok_or_else(|| format!("'{name}' has no superelevation. Calculate it with RD_SUPERELEV {name}."))?;
        if !path.exists() {
            return Err(format!("'{name}' has no superelevation table; open it with RD_SUPEREDIT {name}."));
        }
        let rows = crate::supertable::read(&path, &a)?;
        let (before, _) = calculate_file(&a, &file);
        // A cell showing a current value keeps its exact one: the table's 3
        // decimals are display only, so OK with no edits must not save
        // rounded overrides (or any change at all).
        let rows = crate::supertable::keep_exact(&before, rows);
        let overrides = overrides_of_rows(&a, &name, &file, &rows)?;
        if overrides == file.overrides {
            host.push_info(&format!("Civil-OCS: the superelevation table of '{name}' has no changes."));
            return Ok(());
        }
        // A table written before the alignment or its superelevation last
        // changed would apply as a hand edit and revert that change: refuse it.
        if super_data_modified(&p, &name).zip(modified(&path)).is_some_and(|(data, csv)| data > csv) {
            return Err(format!(
                "The superelevation table of '{name}' is older than the alignment or its superelevation (they changed after the table was written), so it was not applied. Open it again with RD_SUPEREDIT {name} to get its current rows."
            ));
        }
        file.overrides = overrides;
        p.save_super_file(&name, &file)?;
        let (after, warnings) = calculate_file(&a, &file);
        // What changed, value by value.
        let st = shown(&a);
        let mut changes = Vec::new();
        for (i, (b, n)) in before.iter().zip(&after).enumerate() {
            let (bs, ns) = (b.stations(), n.stations());
            for k in 0..8 {
                if (bs[k] - ns[k]).abs() > 0.0005 || b.overridden[k] != n.overridden[k] {
                    changes.push(format!("  Curve {}: {} {} → {}{}", i + 1, STATION_NAMES[k].to_lowercase(), st(bs[k]), st(ns[k]), if n.overridden[k] { " (override)" } else { " (calculated)" }));
                }
            }
            if (b.e_design - n.e_design).abs() > 0.0005 || b.overridden[8] != n.overridden[8] {
                changes.push(format!("  Curve {}: e {:.2}% → {:.2}%{}", i + 1, b.e_design, n.e_design, if n.overridden[8] { " (override)" } else { " (calculated)" }));
            }
        }
        for c in &changes {
            host.push_output(c);
        }
        let report_path = p.dir.join("reports").join(format!("{}_Superelevation.csv", project::file_stem(&name)));
        if let Some(dir) = report_path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        }
        civil_engine::history::write(&report_path, report::super_report(&a, &file.settings, &after, &warnings)).map_err(|e| format!("Cannot write {}: {e}", report_path.display()))?;
        crate::supertable::write(&path, &a, &after)?;
        host.push_undo(&undo_cmd("RD_SUPERAPPLY"));
        draw_alignment(host, &p.alignment(&name)?)?;
        refresh_dependents(host, &p, &name);
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!(
            "Civil-OCS: applied the superelevation table of '{name}': {}, {} with overrides; corridors rebuilt.",
            plural(changes.len(), "change"),
            plural(file.overrides.len(), "curve")
        ));
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::common::testutil::{dispatched, line, opts};

    #[test]
    fn super_options() {
        let d = SuperelevationSettings::default();
        assert_eq!(super_settings(d.clone(), &[]).unwrap(), d);
        let s = super_settings(d.clone(), &opts("SPEED=100 EMAX=8 NC=2.5 LANE=3.5 LANES=2 TANGENT=0.5")).unwrap();
        assert_eq!((s.design_speed_kmh, s.e_max, s.normal_crown, s.lane_width, s.lanes_rotated, s.runoff_on_tangent), (100.0, 8.0, 2.5, 3.5, 2, 0.5));
        // Keys are case-insensitive; stored values are the base.
        assert_eq!(super_settings(s.clone(), &opts("speed=60")).unwrap().e_max, 8.0);
        for bad in ["SPEED=10", "SPEED=140", "SPEED=x", "EMAX=2", "EMAX=1", "NC=0", "NC=-1", "LANE=0", "LANES=0", "LANES=1.5", "TANGENT=1.2", "TANGENT=-0.1", "FOO=1", "SPEED=NaN"] {
            assert!(super_settings(d.clone(), &opts(bad)).is_err(), "{bad}");
        }
        assert!(super_settings(d.clone(), &opts("TANGENT=0")).is_ok());
        assert!(super_settings(d, &opts("TANGENT=1")).is_ok());
    }

    /// Bare dialog: what is missing is said at once, with no pick.
    #[test]
    fn corridor_dialog_refuses_what_is_missing() {
        let p = crate::project::tests::temp_project("cor-bare-missing");
        let e = CorridorDialog::from_project(&p).err().unwrap();
        assert_eq!(e, "Create a design profile first: Road Design › Profiles › Edit Profile.");
    }

    /// A design profile but no composer copy: the dialog opens on the
    /// library's starters (F1), Basic Road first.
    #[test]
    fn corridor_dialog_offers_the_starters_without_composer_copy() {
        use civil_engine::profile::{ProfileData, Pvi, Source};
        let p = crate::project::tests::temp_project("cor-bare-no-copy");
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        p.save_profile(&ProfileData { name: "FG".into(), alignment: "Main".into(), source: Source::Layout, pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(100.0, 12.0)], ..Default::default() }).unwrap();
        let d = CorridorDialog::from_project(&p).expect("the starters are offered");
        assert_eq!(d.assemblies, ["Basic Road", "Sample"]);
        assert_eq!((d.library, d.assembly), (0, 0));
    }

    /// A dialog's info texts, joined.
    fn info_texts(def: &DialogDef) -> String {
        def.rows.iter().flat_map(|r| r.controls.iter()).filter_map(|c| match c {
            DialogControl::InfoText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("|")
    }

    /// A named straight alignment of `length` metres, starting at 0+000.
    fn named_line(name: &str, length: f64) -> Alignment {
        use civil_engine::alignment::build::{self, Pi};
        use civil_engine::alignment::AlignmentData;
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(length, 0.0), None)];
        let mut a = Alignment::new(&AlignmentData { sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        a.name = Some(name.into());
        a
    }

    fn cor_dialog(surfaces: &[&str], corridors: &[(&str, &str)]) -> CorridorDialog {
        CorridorDialog::new(
            vec![
                ("Main Road".into(), vec!["FG".into(), "Final Grade".into()], named_line("Main Road", 2000.0)),
                ("B".into(), vec!["B FG".into()], named_line("B", 2000.0)),
                ("C".into(), vec!["C1".into(), "C2".into()], named_line("C", 2000.0)),
            ],
            vec!["my_road".into(), "Two Lane".into()],
            surfaces.iter().map(|s| s.to_string()).collect(),
            corridors.iter().map(|(n, a)| (n.to_string(), a.to_string())).collect(),
        )
    }

    /// Submit: alignment / profile pair, assembly, surface (0 none)
    /// indices, then FREQ, FROM, TO, NAME. The pairs of [`cor_dialog`]:
    /// 0 Main Road — FG, 1 Main Road — Final Grade, 2 B — B FG, 3 C — C1,
    /// 4 C — C2.
    fn cor_submit(d: &mut CorridorDialog, ch: [usize; 3], t: [&str; 4]) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        for (id, i) in ["alignment", "assembly", "surface"].into_iter().zip(ch) {
            v.insert(id.to_string(), DialogValue::Choice { index: i, text: String::new() });
        }
        for (id, x) in ["freq", "from", "to", "name"].into_iter().zip(t) {
            v.insert(id.to_string(), DialogValue::Text(x.into()));
        }
        cor_create(d, v)
    }

    /// Create, then **Update** when it asks about a corridor of that name
    /// (batch 9; `corridor_dialog_asks_before_it_updates` holds the
    /// question itself).
    fn cor_create(d: &mut CorridorDialog, v: std::collections::HashMap<String, DialogValue>) -> CommandStep {
        let step = d.on_dialog_response(DialogResponse::Submitted(v));
        if d.confirm.is_none() {
            return step;
        }
        assert!(matches!(step, CommandStep::NeedPoint));
        assert_eq!(d.modal_dialog().expect("the confirm").submit_label, "Update");
        d.on_dialog_response(DialogResponse::Submitted(Default::default()))
    }

    /// Batch 9 (B20): no list of the project's corridors, one help line.
    /// A name the project already has (typed, or the blank name's default:
    /// the alignment's) is asked about after Create. Cancel goes back to
    /// the values; Update dispatches, or goes on to the station picks when
    /// they are ticked. No dialog follows a pick.
    #[test]
    fn corridor_dialog_asks_before_it_updates() {
        let info = |d: &CorridorDialog| -> Vec<String> {
            let def = d.modal_dialog().unwrap();
            def.rows.iter().flat_map(|r| r.controls.iter()).filter_map(|c| match c { DialogControl::InfoText { text, .. } => Some(text.clone()), _ => None }).collect()
        };
        let values = |name: &str, pick: bool| -> std::collections::HashMap<String, DialogValue> {
            let mut v: std::collections::HashMap<String, DialogValue> =
                ["alignment", "assembly", "surface"].into_iter().map(|id| (id.to_string(), DialogValue::Choice { index: 0, text: String::new() })).collect();
            for (id, x) in [("freq", "10"), ("from", ""), ("to", ""), ("name", name)] {
                v.insert(id.to_string(), DialogValue::Text(x.into()));
            }
            v.insert("pick".into(), DialogValue::Bool(pick));
            v
        };
        let existing = [("West Side", "Main Road"), ("main road", "Main Road")];
        let d = cor_dialog(&["EG"], &existing);
        assert_eq!(info(&d), [CORRIDOR_HELP], "one help line, no list of corridors");
        for (name, shown) in [("west side", "West Side"), ("", "main road")] {
            let mut d = cor_dialog(&["EG"], &existing);
            assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values(name, false))), CommandStep::NeedPoint), "{name}");
            let def = d.modal_dialog().expect("the confirm");
            assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Create Corridor", "Update"));
            assert_eq!(info(&d), [format!("Updates the existing corridor '{shown}'. Its regions and targets are kept.")]);
            assert_eq!(def.rows.iter().flat_map(|r| r.controls.iter()).count(), 1, "one sentence and no field");
            // Cancel: back to the values.
            assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::NeedPoint));
            assert_eq!(d.modal_dialog().unwrap().submit_label, "Create");
            assert_eq!(d.stage, CorridorStage::Form);
            // Create again, then Update.
            d.on_dialog_response(DialogResponse::Submitted(values(name, false)));
            let line = dispatched(d.on_dialog_response(DialogResponse::Submitted(Default::default())));
            assert!(line.starts_with("RD_CORRIDOR ") && line.ends_with(" Main Road"), "{line}");
            assert!(d.modal_dialog().is_none());
        }
        // A new name is not asked about.
        let mut d = cor_dialog(&["EG"], &existing);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values("East Side", false))), CommandStep::Dispatch(_)));
        // Picks ticked: the question comes before them, and nothing opens after.
        let mut d = cor_dialog(&["EG"], &existing);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values("West Side", true))), CommandStep::NeedPoint));
        assert_eq!((d.modal_dialog().unwrap().submit_label.as_str(), d.stage), ("Update", CorridorStage::Form));
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(Default::default())), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none() && d.stage == CorridorStage::From, "{:?}", d.stage);
        // A refused value is said first.
        let mut d = cor_dialog(&["EG"], &existing);
        let mut v = values("West Side", false);
        v.insert("freq".into(), DialogValue::Text("x".into()));
        d.on_dialog_response(DialogResponse::Submitted(v));
        assert!(d.error.is_some() && d.confirm.is_none());
    }

    /// The alignment rides as the trailing words; PROFILE=, ASSEMBLY= and
    /// SURF= are one `_`-for-space token each. A name the command would
    /// read as another (or can't read at all) reopens the dialog.
    #[test]
    fn corridor_dialog_refuses_names_that_would_read_another() {
        // "FG Side" and a literal "FG_Side": the token sent for the spaced
        // one would find the literal one first.
        let mut d = CorridorDialog::new(
            vec![("Main Road".into(), vec!["FG Side".into(), "FG_Side".into()], named_line("Main Road", 2000.0))],
            vec!["C1".into()],
            vec![],
            vec![],
        );
        assert!(matches!(cor_submit(&mut d, [0, 0, 0], ["10", "", "", ""]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("another profile"), "{:?}", d.error);

        let mut d = CorridorDialog::new(
            vec![("A=B".into(), vec!["FG".into()], named_line("A=B", 2000.0))],
            vec!["C1".into()],
            vec![],
            vec![],
        );
        assert!(matches!(cor_submit(&mut d, [0, 0, 0], ["10", "", "", ""]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("can't carry this alignment's name"), "{:?}", d.error);
    }

    fn choices(def: &DialogDef) -> Vec<(Vec<String>, usize)> {
        def.rows.iter().flat_map(|r| r.controls.iter()).filter_map(|c| match c {
            DialogControl::Choice { options, default_index, .. } => Some((options.clone(), *default_index)),
            _ => None,
        })
        .collect()
    }

    /// RD_CORRIDOR's dialog: every alignment / design profile pair (the
    /// first picked), the assemblies, surfaces with none (the only one picked), FREQ 10,
    /// blank range and name; corridors listed with what reusing one does.
    #[test]
    fn corridor_dialog_fill() {
        let d = cor_dialog(&["EG", "Old Ground"], &[("Main Road", "Main Road")]);
        assert_eq!((d.freq.as_str(), d.from.as_str(), d.to.as_str(), d.name.as_str()), ("10", "", "", ""));
        let def = d.modal_dialog().unwrap();
        let info = info_texts(&def);
        assert!(info.contains(CORRIDOR_HELP) && !info.contains("Corridors:") && !info.contains("Main Road (Main Road)"), "{info}");
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            choices(&def),
            [
                (s(&["Main Road \u{2014} FG", "Main Road \u{2014} Final Grade", "B \u{2014} B FG", "C \u{2014} C1", "C \u{2014} C2"]), 0),
                (s(&["my_road", "Two Lane"]), 0),
                (s(&["(none)", "EG", "Old Ground"]), 0)
            ]
        );
        assert!(!info.contains("after changing the alignment"), "{info}");
        // One surface: picked.
        let d = cor_dialog(&["EG"], &[]);
        assert_eq!(d.surf, 1);
        assert!(!info_texts(&d.modal_dialog().unwrap()).contains("Corridors:"));
        assert_eq!(cor_dialog(&[], &[]).surf, 0);
    }

    /// F1.9 submit: [`cor_submit`]'s values with **Pick From and To on
    /// plan** ticked.
    fn cor_submit_pick(d: &mut CorridorDialog, ch: [usize; 3], t: [&str; 4]) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        for (id, i) in ["alignment", "assembly", "surface"].into_iter().zip(ch) {
            v.insert(id.to_string(), DialogValue::Choice { index: i, text: String::new() });
        }
        for (id, x) in ["freq", "from", "to", "name"].into_iter().zip(t) {
            v.insert(id.to_string(), DialogValue::Text(x.into()));
        }
        v.insert("pick".into(), DialogValue::Bool(true));
        cor_create(d, v)
    }

    /// F1.9: the box is in the dialog, off; left off, OK dispatches as
    /// before. Ticked, OK closes the dialog and two station picks follow
    /// (tick and growing outline under the cursor), then the same typed
    /// line with the picked stations. No dialog shows after OK.
    #[test]
    fn corridor_dialog_picks_from_and_to_on_plan() {
        // `named_line` runs north from the origin: station s is at (0, s).
        let at = |s: f64| [0.4, s, 0.0];
        let d = cor_dialog(&["EG", "Old Ground"], &[]);
        let def = d.modal_dialog().unwrap();
        // The tick is under Options (2026-11-24).
        let boxes: Vec<(String, bool)> = def.rows.iter().flat_map(|r| &r.controls).flat_map(|c| match c { DialogControl::Fields { controls, .. } => controls.iter().collect::<Vec<_>>(), other => vec![other] }).filter_map(|c| match c { DialogControl::Checkbox { id, label, default } if id == "pick" => Some((label.clone(), *default)), _ => None }).collect();
        assert_eq!(boxes, [("Pick From and To on plan, after Create".to_string(), false)]);

        // Not ticked: the line at once, typed stations and all.
        let mut d = cor_dialog(&["EG", "Old Ground"], &[]);
        assert_eq!(dispatched(cor_submit(&mut d, [0, 0, 0], ["10", "0+050", "1+000", ""])), "RD_CORRIDOR PROFILE=FG ASSEMBLY=my_road FROM=0+050 TO=1+000 Main Road");

        // Ticked: the typed stations are ignored, two picks follow.
        let mut d = cor_dialog(&["EG", "Old Ground"], &[]);
        assert!(matches!(cor_submit_pick(&mut d, [1, 1, 2], ["20", "0+050", "1+000", "West Side"]), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none(), "picking: no dialog");
        assert!(d.prompt().contains("'Main Road': pick the From station, Enter to start at the alignment's start"), "{}", d.prompt());
        assert!(!d.on_cursor_move(at(120.0)).is_empty(), "the station tick follows the cursor");
        assert!(matches!(d.on_point(at(120.004)), CommandStep::NeedPoint));
        assert!(d.prompt().contains("from 0+120.00, pick the To station, Enter to run to the alignment's end (2+000.00)"), "{}", d.prompt());
        let points = |w: Vec<PreviewWire>| w.iter().map(|x| if let PreviewWire::Polyline { points, .. } = x { points.len() } else { 0 }).sum::<usize>();
        let near = points(d.on_cursor_move(at(124.0)));
        let far = points(d.on_cursor_move(at(340.0)));
        assert!(far > near + 20, "the outline grows from From to the cursor: {near} to {far}");
        assert!(matches!(d.on_point(at(120.0)), CommandStep::NeedPoint), "the same station twice is no range");
        let line = dispatched(d.on_point(at(340.3)));
        assert_eq!(line, "RD_CORRIDOR PROFILE=Final_Grade ASSEMBLY=Two_Lane SURF=Old_Ground FREQ=20 FROM=120.00 TO=340.30 NAME=West_Side Main Road");
        assert!(d.modal_dialog().is_none(), "never a dialog after a pick");
        assert!(matches!(d.on_enter(), CommandStep::Done));

        // Picked backwards: ordered. Enter at To: the alignment's end,
        // left out of a new corridor's line as a blank To is.
        let mut d = cor_dialog(&[], &[]);
        cor_submit_pick(&mut d, [0, 0, 0], ["10", "", "", ""]);
        d.on_point(at(900.0));
        assert_eq!(dispatched(d.on_point(at(250.0))), "RD_CORRIDOR PROFILE=FG ASSEMBLY=my_road FROM=250.00 TO=900.00 Main Road");
        let mut d = cor_dialog(&[], &[]);
        cor_submit_pick(&mut d, [0, 0, 0], ["10", "", "", ""]);
        d.on_point(at(400.0));
        assert_eq!(dispatched(d.on_enter()), "RD_CORRIDOR PROFILE=FG ASSEMBLY=my_road FROM=400.00 Main Road");
        // Enter at both: the whole alignment; an update says so.
        let mut d = cor_dialog(&[], &[("Main Road", "Main Road")]);
        cor_submit_pick(&mut d, [0, 0, 0], ["10", "", "", ""]);
        assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
        assert!(d.prompt().contains("from 0+000.00"), "{}", d.prompt());
        assert_eq!(dispatched(d.on_enter()), "RD_CORRIDOR PROFILE=FG ASSEMBLY=my_road SURF=- FREQ=10 CURVEFREQ=- FROM=* TO=* Main Road");
        // Enter at From, then a pick.
        let mut d = cor_dialog(&[], &[]);
        cor_submit_pick(&mut d, [2, 0, 0], ["10", "", "", ""]);
        d.on_enter();
        assert_eq!(dispatched(d.on_point(at(75.0))), "RD_CORRIDOR PROFILE=B_FG ASSEMBLY=my_road TO=75.00 B");

        // A bad value is said in the dialog, before any pick; Cancel ends.
        let mut d = cor_dialog(&[], &[]);
        assert!(matches!(cor_submit_pick(&mut d, [0, 0, 0], ["zero", "", "", ""]), CommandStep::NeedPoint));
        let again = d.modal_dialog().expect("a bad frequency reopens the dialog");
        assert!(info_texts(&again).contains("Not built: FREQ=zero"), "{}", info_texts(&again));
        // The tick is kept, and Options is open so the refused value shows.
        let options = again.rows.iter().flat_map(|r| &r.controls).find_map(|c| match c { DialogControl::Fields { controls, collapsed, .. } => Some((controls, *collapsed)), _ => None }).expect("the Options group");
        assert!(!options.1, "Options must be open when the dialog comes back with a refusal");
        assert!(options.0.iter().any(|c| matches!(c, DialogControl::Checkbox { id, default: true, .. } if id == "pick")), "the tick is kept");
        assert!(d.on_cursor_move(at(10.0)).is_empty());
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }

    /// OK dispatches the typed form; names with spaces or `_` read back to
    /// the real ones; an update states every shown setting.
    #[test]
    fn corridor_dialog_ok() {
        let cases = [
            ([0, 0, 0], ["10", "", "", ""], &[][..], "RD_CORRIDOR PROFILE=FG ASSEMBLY=my_road Main Road"),
            ([1, 1, 2], [" 20 ", "0+050", "1+000", "  West  Side "], &[][..], "RD_CORRIDOR PROFILE=Final_Grade ASSEMBLY=Two_Lane SURF=Old_Ground FREQ=20 FROM=0+050 TO=1+000 NAME=West_Side Main Road"),
            ([0, 0, 1], ["10.0", "", "", ""], &[][..], "RD_CORRIDOR PROFILE=FG ASSEMBLY=my_road SURF=EG Main Road"),
            // An update: none, FREQ and the range said, so nothing old stays.
            ([0, 0, 0], ["10", "", "", ""], &[("main road", "Main Road")][..], "RD_CORRIDOR PROFILE=FG ASSEMBLY=my_road SURF=- FREQ=10 CURVEFREQ=- FROM=* TO=* Main Road"),
            ([0, 0, 1], ["5", "", "200", "Mine"], &[("MINE", "main road")][..], "RD_CORRIDOR PROFILE=FG ASSEMBLY=my_road SURF=EG FREQ=5 CURVEFREQ=- FROM=* TO=200 NAME=Mine Main Road"),
        ];
        for (ch, t, corridors, want) in cases {
            let mut d = cor_dialog(&["EG", "Old Ground"], corridors);
            assert_eq!(dispatched(cor_submit(&mut d, ch, t)), want);
            assert!(d.modal_dialog().is_none(), "closed after OK");
            assert!(matches!(d.on_enter(), CommandStep::Done));
        }
        // The line reads back as the command reads it.
        let mut d = cor_dialog(&["Old Ground"], &[]);
        let line = dispatched(cor_submit(&mut d, [1, 1, 1], ["10", "", "", "West Side"]));
        let (o, hex, alignment) = split_args(line.strip_prefix("RD_CORRIDOR").unwrap());
        assert!(hex.is_none());
        assert_eq!(alignment, "Main Road");
        let get = |k: &str| o.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(get("NAME").replace('_', " "), "West Side");
        assert_eq!(get("SURF").replace('_', " "), "Old Ground");
        // ASSEMBLY=my_road (and Two_Lane) resolve to the stored names.
        assert_eq!(get("ASSEMBLY"), "Two_Lane");
        assert_eq!(find_named(&["my_road", "Two Lane"], &get("ASSEMBLY")), Some(1));
        let mut d = cor_dialog(&[], &[]);
        let line = dispatched(cor_submit(&mut d, [0, 0, 0], ["10", "", "", ""]));
        let (o, _, _) = split_args(&line);
        let asm = &o.iter().find(|(k, _)| k == "ASSEMBLY").unwrap().1;
        assert_eq!(find_named(&["my road", "my_road"], asm), Some(1));
    }

    /// A pair dispatches that alignment with that profile, at the first
    /// OK; an index past a list is ignored.
    #[test]
    fn corridor_dialog_pair() {
        let mut d = cor_dialog(&[], &[]);
        assert_eq!(dispatched(cor_submit(&mut d, [4, 1, 0], ["10", "", "", "X"])), "RD_CORRIDOR PROFILE=C2 ASSEMBLY=Two_Lane NAME=X C");
        let mut d = cor_dialog(&[], &[]);
        assert_eq!(dispatched(cor_submit(&mut d, [3, 0, 0], ["10", "", "", ""])), "RD_CORRIDOR PROFILE=C1 ASSEMBLY=my_road C");
        let mut d = cor_dialog(&[], &[]);
        assert_eq!(dispatched(cor_submit(&mut d, [2, 0, 0], ["10", "", "", ""])), "RD_CORRIDOR PROFILE=B_FG ASSEMBLY=my_road B");
        let mut d = cor_dialog(&[], &[]);
        assert_eq!(dispatched(cor_submit(&mut d, [7, 9, 9], ["10", "", "", ""])), "RD_CORRIDOR PROFILE=FG ASSEMBLY=my_road Main Road");
        // A refusal reopens with the pair kept.
        let mut d = cor_dialog(&[], &[]);
        assert!(matches!(cor_submit(&mut d, [4, 0, 0], ["0", "", "", ""]), CommandStep::NeedPoint));
        assert_eq!(choices(&d.modal_dialog().expect("reopened"))[0].1, 4);
        // Names holding the separator: read by index, so the pair is exact.
        let mut d = CorridorDialog::new(
            vec![
                ("A \u{2014} B".into(), vec!["C".into()], named_line("A \u{2014} B", 2000.0)),
                ("A".into(), vec!["B \u{2014} C".into()], named_line("A", 2000.0)),
            ],
            vec!["Asm".into()],
            vec![],
            vec![],
        );
        let def = d.modal_dialog().unwrap();
        assert_eq!(choices(&def)[0].0, ["A \u{2014} B \u{2014} C", "A \u{2014} B \u{2014} C"]);
        assert_eq!(dispatched(cor_submit(&mut d, [1, 0, 0], ["10", "", "", ""])), "RD_CORRIDOR PROFILE=B_\u{2014}_C ASSEMBLY=Asm A");
    }

    #[test]
    fn corridor_dialog_bad_and_cancel() {
        type Bad<'a> = ([&'a str; 4], &'a [(&'a str, &'a str)], &'a str);
        let bad: [Bad; 11] = [
            (["0", "", "", ""], &[], "FREQ=0: needs a positive number"),
            (["-5", "", "", ""], &[], "positive"),
            (["abc", "", "", ""], &[], "positive"),
            (["", "", "", ""], &[], "positive"),
            (["10", "x", "", ""], &[], "FROM: 'x' is not a station"),
            (["10", "", "1+0a", ""], &[], "TO: '1+0a' is not a station"),
            (["10", "0+500", "0+100", ""], &[], "TO (0+100.00) must be past FROM (0+500.00)"),
            // FROM past the end with no TO, and TO before the start with no
            // FROM: both were dispatched and refused by the command before.
            (["10", "2+600", "", ""], &[], "FROM (2+600.00) is past the end of the alignment (2+000.00)"),
            (["10", "", "-1", ""], &[], "TO (-0+001.00) is before the alignment's start (0+000.00)"),
            // A NAME that trims to nothing is refused here, as typed.
            (["10", "", "", "_"], &[], "NAME=: needs a corridor name"),
            (["10", "", "", "B road"], &[("b ROAD", "B")], "corridor 'b ROAD' is on 'B'"),
        ];
        for (t, corridors, want) in bad {
            let mut d = cor_dialog(&["EG"], corridors);
            assert!(matches!(cor_submit(&mut d, [1, 1, 0], t), CommandStep::NeedPoint), "{t:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{t:?}: {:?}", d.error);
            assert!(d.prompt().contains("Fix the values"));
            let def = d.modal_dialog().expect("reopened");
            assert!(info_texts(&def).starts_with("Not built: "));
            assert_eq!((d.pair, d.assembly, d.surf), (1, 1, 0), "kept");
            assert_eq!([d.freq.as_str(), d.from.as_str(), d.to.as_str(), d.name.as_str()], t.map(str::trim), "kept");
            assert!(matches!(d.on_point([0.0; 3]), CommandStep::NeedPoint), "no dispatch while open");
            assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
        }
        let mut d = cor_dialog(&["EG"], &[]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        assert_eq!(corridor_range(Some(10.0), None), Ok(()));
        assert!(corridor_range(Some(10.0), Some(10.0)).is_err());
        // Typed FROM/TO must lie on the alignment: a value outside it is
        // refused before the corridor is drawn or saved.
        let a = line(0.0);
        assert_eq!(corridor_range_on(&a, Some(0.0), Some(500.0)), Ok(()));
        assert_eq!(corridor_range_on(&a, None, None), Ok(()));
        assert_eq!(corridor_range_on(&a, None, Some(500.0002)), Ok(()), "within the 0.5 mm snap");
        assert_eq!(corridor_range_on(&a, Some(500.0002), None), Ok(()), "within the 0.5 mm snap");
        assert!(corridor_range_on(&a, Some(-1.0), None).unwrap_err().contains("before the alignment's start"));
        assert!(corridor_range_on(&a, None, Some(-1.0)).unwrap_err().contains("before the alignment's start"));
        assert!(corridor_range_on(&a, Some(500.5), None).unwrap_err().contains("past the end of the alignment"));
        assert!(corridor_range_on(&a, None, Some(500.5)).unwrap_err().contains("past the end of the alignment"));
        assert!(corridor_range_on(&a, None, Some(9999.0)).unwrap_err().contains("past the end of the alignment"));
    }

    /// NAME= reads the same in the dialog and the typed form: exact (case
    /// ignored), then `_` as a space; a corridor on another alignment is
    /// refused either way.
    #[test]
    fn corridor_name_lookup() {
        assert_eq!(corridor_owner("West Side", "B", "b"), Ok(()));
        assert!(corridor_owner("West Side", "B", "Main Road").unwrap_err().contains("corridor 'West Side' is on 'B'"));
        // Dialog: 'West_Side' as typed is the corridor 'West Side' on B.
        let mut d = cor_dialog(&[], &[("West Side", "B")]);
        assert!(matches!(cor_submit(&mut d, [0, 0, 0], ["10", "", "", "West_Side"]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("corridor 'West Side' is on 'B'"), "{:?}", d.error);
        // Its own alignment: an update.
        let mut d = cor_dialog(&[], &[("West Side", "B")]);
        assert_eq!(dispatched(cor_submit(&mut d, [2, 0, 0], ["10", "", "", "West_Side"])), "RD_CORRIDOR PROFILE=B_FG ASSEMBLY=my_road SURF=- FREQ=10 CURVEFREQ=- FROM=* TO=* NAME=West_Side B");
        // 'my_road' reused by name, and its line finds it again.
        let mut d = cor_dialog(&[], &[("my_road", "Main Road")]);
        let line = dispatched(cor_submit(&mut d, [0, 0, 0], ["10", "", "", "my_road"]));
        assert_eq!(line, "RD_CORRIDOR PROFILE=FG ASSEMBLY=my_road SURF=- FREQ=10 CURVEFREQ=- FROM=* TO=* NAME=my_road Main Road");
        let mut d = cor_dialog(&[], &[("my_road", "B")]);
        assert!(matches!(cor_submit(&mut d, [0, 0, 0], ["10", "", "", "My_Road"]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("corridor 'my_road' is on 'B'"));
    }

    /// No NAME: the alignment's name unchanged; a NAME given is spaced and
    /// trimmed, and one that is only `_`/spaces is refused. The dialog looks
    /// up the NAME it sends, so typing 'my road' updates the corridor
    /// 'my_road' the command will find.
    #[test]
    fn corridor_default_and_sent_name() {
        assert_eq!(new_corridor_name(None, "my_align").unwrap(), "my_align");
        assert_eq!(new_corridor_name(Some("West_Side"), "my_align").unwrap(), "West Side");
        assert_eq!(new_corridor_name(Some("_West_Side"), "my_align").unwrap(), "West Side");
        assert!(new_corridor_name(Some("_"), "my_align").unwrap_err().contains("needs a corridor name"));
        assert!(new_corridor_name(Some(""), "my_align").unwrap_err().contains("needs a corridor name"));
        let mut d = cor_dialog(&[], &[("my_road", "Main Road")]);
        let line = dispatched(cor_submit(&mut d, [0, 0, 0], ["10", "", "", "my road"]));
        assert_eq!(line, "RD_CORRIDOR PROFILE=FG ASSEMBLY=my_road SURF=- FREQ=10 CURVEFREQ=- FROM=* TO=* NAME=my_road Main Road");
        // 'my road' on B but the line's my_road is on Main Road: an update there.
        let mut d = cor_dialog(&[], &[("my road", "B"), ("my_road", "Main Road")]);
        assert!(dispatched(cor_submit(&mut d, [0, 0, 0], ["10", "", "", "my road"])).contains("SURF=-"));
        // And the other way: my_road is on B, so refused on Main Road.
        let mut d = cor_dialog(&[], &[("my road", "Main Road"), ("my_road", "B")]);
        assert!(matches!(cor_submit(&mut d, [0, 0, 0], ["10", "", "", "my road"]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("corridor 'my_road' is on 'B'"), "{:?}", d.error);
    }

    /// SURF= stores the real name: exact first, so `old_ground` stays.
    #[test]
    fn corridor_surface_lookup() {
        use civil_engine::surface::{Definition, SurfaceData, Tin};
        use civil_engine::Point;
        let flat = |name: &str| {
            let pts: Vec<_> = [(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (100.0, 100.0)].iter().map(|&(n, e)| (Point::new(n, e), 1.0)).collect();
            let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
            SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
        };
        let p = crate::project::tests::temp_project("corsurf");
        p.save_surface(&flat("old_ground")).unwrap();
        p.save_surface(&flat("Existing Ground")).unwrap();
        p.save_surface(&flat("Old Ground")).unwrap();
        assert_eq!(corridor_surface(&p, "Old_Ground").unwrap().as_deref(), Some("Old Ground"));
        assert_eq!(corridor_surface(&p, "old_ground").unwrap().as_deref(), Some("old_ground"));
        assert_eq!(corridor_surface(&p, "OLD_GROUND").unwrap().as_deref(), Some("old_ground"));
        assert_eq!(corridor_surface(&p, "existing_ground").unwrap().as_deref(), Some("Existing Ground"));
        assert_eq!(corridor_surface(&p, "-").unwrap(), None);
        assert!(corridor_surface(&p, "nope").is_err());
        // A real `_` in a stored name is found through the typed `_` too, so
        // a daylight surface named `_Existing Ground` is refused instead of
        // becoming a new surface with a leading space.
        let surfaces = |v: &[(&str, bool)]| v.iter().map(|&(n, corridor)| (n.to_string(), corridor)).collect::<Vec<_>>();
        let eg = surfaces(&[("_Existing Ground", false)]);
        assert!(corridor_surf_name("_Existing_Ground", Some("_Existing Ground"), &eg).unwrap_err().contains("target surface"));
        // With no such surface the typed name is a new one, `_` as spaces,
        // trimmed so it doesn't start with one.
        assert_eq!(corridor_surf_name("_Existing_Ground", Some("_Existing Ground"), &surfaces(&[])).unwrap(), "Existing Ground");
        // A new name that is only `_` or spaces is refused.
        assert!(corridor_surf_name("_", None, &surfaces(&[])).unwrap_err().contains("needs a surface name"));
        assert!(corridor_surf_name("__", None, &surfaces(&[])).unwrap_err().contains("needs a surface name"));
        // An existing corridor surface is reused by its real name; a new
        // name still turns `_` into spaces.
        assert_eq!(corridor_surf_name("Main_Top", None, &surfaces(&[("Main Top", true)])).unwrap(), "Main Top");
        assert_eq!(corridor_surf_name("New_Top", None, &surfaces(&[("Main Top", true)])).unwrap(), "New Top");
        assert!(corridor_surf_name("Pad", None, &surfaces(&[("Pad", false)])).unwrap_err().contains("not a corridor surface"));

        // The dialog's line for it resolves back.
        let mut d = cor_dialog(&["old_ground", "Existing Ground", "Old Ground"], &[]);
        for (i, want) in [(1, "old_ground"), (3, "Old Ground")] {
            let line = dispatched(cor_submit(&mut d, [0, 0, i], ["10", "", "", ""]));
            d.closed = false;
            let (o, _, _) = split_args(&line);
            let sf = &o.iter().find(|(k, _)| k == "SURF").unwrap().1;
            assert_eq!(corridor_surface(&p, sf).unwrap().as_deref(), Some(want));
        }
    }

    /// A project with alignment `Main` (0 to 100), design profile `FG` at
    /// 50, composer copy `Road` (3.5 m lanes at -2 %, 1.5 m shoulders at
    /// -4 %, 0.3 m deep, so a DATUM link), corridors `Main Road` (targeting
    /// `Old Ground`) and `Z`, and surfaces `Old Ground`, `Main Road Top` (a
    /// corridor surface) and `Pad`.
    fn surf_project(tag: &str) -> Project {
        use civil_engine::profile::{ProfileData, Pvi, Source};
        use civil_engine::surface::{Definition, SurfaceData, Tin};
        let p = crate::project::tests::temp_project(tag);
        let pis = vec![Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        p.save_profile(&ProfileData {
            name: "FG".into(),
            alignment: "Main".into(),
            source: Source::Layout,
            pvis: vec![Pvi::new(0.0, 50.0), Pvi::new(100.0, 50.0)],
            ..Default::default()
        })
        .unwrap();
        crate::project::tests::save_road_copy(&p, "Road", 0.3);
        let corridor = |name: &str, surface: Option<&str>| civil_engine::corridor::CorridorData {
            name: name.into(),
            alignment: "Main".into(),
            profile: "FG".into(),
            assembly: "Road".into(),
            surface: surface.map(str::to_owned),
            start: None,
            end: None,
            frequency: 25.0,
            targets: vec![],
            elevation_targets: vec![],
            regions: vec![],
            slots: Default::default(),
            curve_frequency: None,
        };
        p.save_corridor(&corridor("Main Road", Some("Old Ground"))).unwrap();
        p.save_corridor(&corridor("Z", None)).unwrap();
        let flat = |name: &str, definition: Definition| {
            let pts: Vec<_> = [(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (100.0, 100.0)].iter().map(|&(n, e)| (Point::new(n, e), 1.0)).collect();
            let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
            SurfaceData { name: name.into(), desc: None, definition, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
        };
        p.save_surface(&flat("Old Ground", Definition::Tin)).unwrap();
        p.save_surface(&flat("Main Road Top", Definition::Corridor { corridor: "Main Road".into(), code: None, boundary: None, overhang: None })).unwrap();
        p.save_surface(&flat("Pad", Definition::Tin)).unwrap();
        p
    }

    fn surf_submit(d: &mut CorridorSurfDialog, i: usize, code: usize, name: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("corridor".to_string(), DialogValue::Choice { index: i, text: String::new() }),
            ("code".to_string(), DialogValue::Choice { index: code, text: String::new() }),
            ("name".to_string(), DialogValue::Text(name.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn surf_dialog(tag: &str) -> CorridorSurfDialog {
        let p = surf_project(tag);
        CorridorSurfDialog::from_project(&p, p.corridors())
    }

    #[test]
    fn corridor_surf_dialog() {
        // OK: blank name (the default, here replacing a corridor surface),
        // a name with spaces, and the second corridor — whose codes the
        // dialog must show first (the host can't refresh them itself).
        for (i, name, want) in [
            (0, "", "RD_CORRIDORSURF Main_Road"),
            (0, "  Main  Top ", "RD_CORRIDORSURF NAME=Main_Top Main_Road"),
            (1, "Z surf", "RD_CORRIDORSURF NAME=Z_surf Z"),
        ] {
            let mut d = surf_dialog("corsurf-dialog");
            assert!(d.modal_dialog().is_some());
            if i == 1 {
                assert!(matches!(surf_submit(&mut d, 1, 0, name), CommandStep::NeedPoint));
                assert!(d.error.as_deref().unwrap().contains("now show corridor 'Z'"), "{:?}", d.error);
            }
            match surf_submit(&mut d, i, 0, name) {
                CommandStep::Dispatch(l) => assert_eq!(l, want),
                _ => panic!("{name:?}: {:?}", d.error),
            }
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
        }
        // Bad NAME: the corridor's own target surface, or a surface that
        // isn't a corridor's. Reopens with the error and the values kept.
        for (name, want) in [("old ground", "corridor's own target surface"), ("Old_Ground", "corridor's own target surface"), ("Pad", "not a corridor surface"), ("_", "needs a surface name")] {
            let mut d = surf_dialog("corsurf-dialog-bad");
            assert!(matches!(surf_submit(&mut d, 0, 0, name), CommandStep::NeedPoint), "{name}");
            assert!(d.error.as_deref().unwrap().contains(want), "{name}: {:?}", d.error);
            assert!(d.prompt().contains("Fix the values"));
            let def = d.modal_dialog().expect("reopened");
            assert!(info_texts(&def).starts_with("Not made: "));
            assert_eq!((d.chosen, d.name.as_str()), (0, name));
            assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
        }
        // Cancel: nothing dispatched, closed.
        let mut d = surf_dialog("corsurf-dialog-cancel");
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// The dialog's code list is the corridor's link codes, the top first,
    /// and the default name follows the code. OK dispatches one line, never
    /// a pick.
    #[test]
    fn corridor_surf_dialog_codes() {
        let mut d = surf_dialog("corsurf-dialog-codes");
        let codes = |d: &CorridorSurfDialog| {
            d.modal_dialog().unwrap().rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } if id == "code" => Some((options.clone(), *default_index)),
                _ => None,
            })
        };
        // link_codes is TOP, DATUM; TOP is the top, so the list shows it
        // once, as the blank first option.
        assert_eq!(codes(&d), Some((vec!["(top)".to_string(), "DATUM".to_string()], 0)));
        let CommandStep::Dispatch(line) = surf_submit(&mut d, 0, 1, "") else { panic!("{:?}", d.error) };
        assert_eq!(line, "RD_CORRIDORSURF CODE=DATUM Main_Road");
        // The line reads back as the chosen corridor and code, and it names
        // the corridor (the typed command never takes a pick).
        let read = corridor_surf_args(line.strip_prefix("RD_CORRIDORSURF ").unwrap()).unwrap();
        assert_eq!(read.code.as_deref(), Some("DATUM"));
        let names: Vec<&str> = d.corridors.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(find_named(&names, &read.corridor), Some(0));
        // A blank name with a code: `<corridor> <code>`.
        let mut d = surf_dialog("corsurf-dialog-codes2");
        assert!(matches!(surf_submit(&mut d, 0, 1, ""), CommandStep::Dispatch(_)));
        assert!(d.name.is_empty(), "the default is the command's, not typed");
        // The top (the first code option) leaves CODE out.
        let mut d = surf_dialog("corsurf-dialog-codes3");
        let CommandStep::Dispatch(l) = surf_submit(&mut d, 0, 0, "") else { panic!("{:?}", d.error) };
        assert_eq!(l, "RD_CORRIDORSURF Main_Road");
    }

    /// The command's surface is built on the link code asked for, with the
    /// worked elevations of the corridor: the top at 50 at the centre
    /// (49.87 to 50.17 across the road) and the datum 0.3 m below the
    /// pavement.
    #[test]
    fn corridor_surf_code_surface_worked_elevations() {
        let p = surf_project("corsurf-elev");
        let (corridor, top) = corridor_surf_make(&p, "Main_Road").unwrap();
        assert_eq!(corridor, "Main Road");
        assert_eq!(top.name, "Main Road Top", "blank NAME: '<corridor> Top'");
        assert_eq!(top.definition, civil_engine::surface::Definition::Corridor { corridor: "Main Road".into(), code: None, boundary: None, overhang: None });
        assert!((top.tin.elevation_at(Point::new(0.0, 50.0)).unwrap() - 50.0).abs() < 1e-9, "{:?}", top.tin.elevation_at(Point::new(0.0, 50.0)));

        let (_, datum) = corridor_surf_make(&p, "Main_Road CODE=datum").unwrap();
        assert_eq!(datum.name, "Main Road DATUM", "blank NAME: '<corridor> <code>'");
        assert_eq!(datum.definition, civil_engine::surface::Definition::Corridor { corridor: "Main Road".into(), code: Some("DATUM".into()), boundary: None, overhang: None });
        // The pavement bottom at the centre is 0.3 m under the top.
        assert!((datum.tin.elevation_at(Point::new(0.0, 50.0)).unwrap() - 49.7).abs() < 1e-9, "{:?}", datum.tin.elevation_at(Point::new(0.0, 50.0)));
        // The datum stops at the pavement edge: 4.5 m out either way is on
        // the top only.
        for n in [4.5, -4.5] {
            assert!(datum.tin.elevation_at(Point::new(n, 50.0)).is_none(), "{n}");
            assert!(top.tin.elevation_at(Point::new(n, 50.0)).is_some(), "{n}");
        }

        // An explicit TOP is the top; a name with spaces is kept.
        let (_, same) = corridor_surf_make(&p, "Main_Road CODE=TOP NAME=Datum_Surface").unwrap();
        assert_eq!((same.name.as_str(), &same.definition), ("Datum Surface", &civil_engine::surface::Definition::Corridor { corridor: "Main Road".into(), code: None, boundary: None, overhang: None }));
        assert_eq!(same.tin.vertices, top.tin.vertices);
        // An unknown code lists the corridor's codes, and CODE= is refused.
        let e = corridor_surf_make(&p, "Main_Road CODE=Ditch").unwrap_err();
        assert!(e.contains("no link code 'Ditch'") && e.contains("TOP, DATUM"), "{e}");
        assert!(corridor_surf_make(&p, "Main_Road CODE=").unwrap_err().contains("needs a link code"));
        // The name check still applies to a code surface.
        assert!(corridor_surf_make(&p, "Main_Road CODE=DATUM NAME=Pad").unwrap_err().contains("not a corridor surface"));
    }

    #[test]
    fn corridor_surf_option_args() {
        use civil_engine::corridor::{CorridorBoundary, OverhangCorrection};
        let read = |s: &str| corridor_surf_args(s).unwrap();
        // Civil 3D's names, one code or a pair, case and `_` ignored.
        let a = read("Main_Road BOUNDARY=datum OVERHANG=top");
        assert_eq!(a.boundary, Some(CorridorBoundary { left: "datum".into(), right: "datum".into() }));
        assert_eq!(a.overhang, Some(OverhangCorrection::Top));
        let b = read("Main_Road BOUNDARY=EOP_L,EOP_R OVERHANG=Bottom_Links");
        assert_eq!(b.boundary, Some(CorridorBoundary { left: "EOP_L".into(), right: "EOP_R".into() }));
        assert_eq!(b.overhang, Some(OverhangCorrection::Bottom));
        assert_eq!(read("Main_Road OVERHANG=TOP_LINKS").overhang, Some(OverhangCorrection::Top));
        assert_eq!(read("Main_Road").boundary, None);
        for (bad, want) in [
            ("Main_Road OVERHANG=", "needs TOP or BOTTOM"),
            ("Main_Road OVERHANG=side", "use TOP (top links)"),
            ("Main_Road BOUNDARY=", "needs a link code"),
            ("Main_Road BOUNDARY=A,B,C", "one link code, or a left,right pair"),
            ("Main_Road BOUNDARY=,B", "one link code, or a left,right pair"),
            ("Main_Road FOO=1", "Unknown option"),
        ] {
            let e = corridor_surf_args(bad).unwrap_err();
            assert!(e.contains(want), "{bad}: {e}");
        }
    }

    /// A boundary code pair is kept in the definition and clips the surface
    /// to that code's points: the top goes to the shoulders (±5 m), the
    /// datum to the pavement edge (±3.5 m).
    #[test]
    fn corridor_surf_boundary_codes_clip_and_are_kept() {
        use civil_engine::corridor::CorridorBoundary;
        let p = surf_project("corsurf-boundary");
        let (_, open) = corridor_surf_make(&p, "Main_Road").unwrap();
        let (_, clipped) = corridor_surf_make(&p, "Main_Road BOUNDARY=DATUM NAME=Pave_Top").unwrap();
        assert_eq!(
            clipped.definition,
            civil_engine::surface::Definition::Corridor {
                corridor: "Main Road".into(),
                code: None,
                boundary: Some(CorridorBoundary { left: "DATUM".into(), right: "DATUM".into() }),
                overhang: None,
            }
        );
        for n in [4.5, -4.5] {
            assert!(open.tin.elevation_at(Point::new(n, 50.0)).is_some(), "open, {n}");
            assert!(clipped.tin.elevation_at(Point::new(n, 50.0)).is_none(), "clipped, {n}");
        }
        for n in [3.0, -3.0] {
            assert!(clipped.tin.elevation_at(Point::new(n, 50.0)).is_some(), "inside, {n}");
        }
        // A left,right pair: the left (local offsets are mirrored in the
        // plan, so this is north +4.5 here) follows DATUM and is clipped;
        // the right follows TOP and stays open.
        let (_, pair) = corridor_surf_make(&p, "Main_Road BOUNDARY=DATUM,TOP NAME=Half_Top").unwrap();
        assert!(pair.tin.elevation_at(Point::new(4.5, 50.0)).is_none(), "left clipped");
        assert!(pair.tin.elevation_at(Point::new(-4.5, 50.0)).is_some(), "right open");
        // An unknown boundary code lists the corridor's codes.
        let e = corridor_surf_make(&p, "Main_Road BOUNDARY=EDGE").unwrap_err();
        assert!(e.contains("no link code 'EDGE' for its boundary") && e.contains("TOP, DATUM"), "{e}");
    }

    /// A project with a one-sided curb whose top link folds 0.2 m back over
    /// the gutter (an overhang), a corridor on it and the design profile.
    fn curb_project(tag: &str) -> Project {
        use civil_engine::profile::{ProfileData, Pvi, Source};
        use civil_engine::subassembly::*;
        let p = crate::project::tests::temp_project(tag);
        let pis = vec![Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        p.save_profile(&ProfileData {
            name: "FG".into(),
            alignment: "Main".into(),
            source: Source::Layout,
            pvis: vec![Pvi::new(0.0, 50.0), Pvi::new(100.0, 50.0)],
            ..Default::default()
        })
        .unwrap();
        let pt = |name: &str, code: &str, from: Option<&str>, rule: RuleTemplate| PointTemplate { rme: Vec::new(),
            name: name.into(),
            codes: vec![code.into()],
            line_by_name: false,
            from: from.map(str::to_owned),
            rule,
            reverse: false,
            superelevation: false,
            shoulder: false,
            target: None,
            elevation_target: None,
            mark: Mark::Always,
            auxiliary: false,
        };
        let link = |from: &str, to: &str, code: &str| LinkTemplate { rme: Vec::new(), from: from.into(), to: to.into(), codes: vec![code.into()], mark: Mark::Always, auxiliary: false };
        // The gutter runs 5 m out at grade; the curb face rises 0.15 m and
        // the curb top runs 0.2 m back: over 4.8–5 m it hangs over the
        // gutter.
        let points = vec![
            pt("G", "GUTTER", None, RuleTemplate::WidthSlope { width: ParamValue::Number(5.0), slope: ParamValue::Number(0.0) }),
            pt("CTF", "CURB", Some("G"), RuleTemplate::Depth { depth: ParamValue::Number(-0.15) }),
            pt("CTB", "CURB", Some("CTF"), RuleTemplate::WidthSlope { width: ParamValue::Number(-0.2), slope: ParamValue::Number(0.0) }),
        ];
        let links = vec![link("Origin", "G", "Top"), link("G", "CTF", "Top"), link("CTF", "CTB", "Top")];
        let sub = Subassembly {
            version: VERSION,
            name: "Curb Lane".into(),
            side: civil_engine::corridor::Side::Right,
            parameters: Vec::new(),
            targets: Vec::new(),
            geometry: Vec::new(),
            points,
            links,
            shapes: Vec::new(),
            logic: None,
        };
        let file = AssemblyFile { version: ASSEMBLY_VERSION, name: "Curb".into(), pieces: vec![Piece { subassembly: "Curb Lane".into(), side: None, attach: None, values: Vec::new(), mirror: false }] };
        let dir = p.dir.join("composer");
        sub.save(&dir.join("subassemblies").join("Curb Lane.json")).unwrap();
        file.save(&dir.join("assemblies").join("Curb.json")).unwrap();
        p.save_corridor(&civil_engine::corridor::CorridorData {
            name: "Curb Rd".into(),
            alignment: "Main".into(),
            profile: "FG".into(),
            assembly: "Curb".into(),
            surface: None,
            start: None,
            end: None,
            frequency: 25.0,
            targets: vec![],
            elevation_targets: vec![],
            regions: vec![],
            slots: Default::default(),
            curve_frequency: None,
        })
        .unwrap();
        p
    }

    /// Overhang correction on a real corridor: over the curb top's fold the
    /// top surface is the curb top (0.15 m up) and the bottom surface is the
    /// gutter; the option is kept through a rebuild.
    #[test]
    fn corridor_surf_overhang_correction_keeps_the_chosen_sheet() {
        use civil_engine::corridor::OverhangCorrection;
        let p = curb_project("corsurf-overhang");
        let (_, top) = corridor_surf_make(&p, "Curb_Rd OVERHANG=TOP NAME=Curb_Top").unwrap();
        assert_eq!(
            top.definition,
            civil_engine::surface::Definition::Corridor { corridor: "Curb Rd".into(), code: None, boundary: None, overhang: Some(OverhangCorrection::Top) }
        );
        // The curb is on one side only; find it.
        let side = if top.tin.elevation_at(Point::new(4.9, 50.0)).is_some() { 1.0 } else { -1.0 };
        let at = |off: f64| Point::new(side * off, 50.0);
        let z = top.tin.elevation_at(at(4.9)).expect("the top sheet over the fold");
        assert!((z - 50.15).abs() < 1e-9, "{z}");
        let z = top.tin.elevation_at(at(4.5)).expect("the gutter before the fold");
        assert!((z - 50.0).abs() < 1e-9, "{z}");

        let (_, bottom) = corridor_surf_make(&p, "Curb_Rd OVERHANG=BOTTOM NAME=Curb_Bottom").unwrap();
        for off in [4.5, 4.9] {
            let z = bottom.tin.elevation_at(at(off)).expect("the bottom sheet");
            assert!((z - 50.0).abs() < 1e-9, "{off}: {z}");
        }
        // Kept through a rebuild.
        p.save_surface(&top).unwrap();
        p.save_surface(&bottom).unwrap();
        let c = p.corridors().into_iter().find(|c| c.name == "Curb Rd").unwrap();
        let built = rebuild_corridor(&p, &c).unwrap();
        let kept = built.surfaces.iter().find(|s| s.name == "Curb Top").expect("the top surface is rebuilt");
        assert!(matches!(kept.definition, civil_engine::surface::Definition::Corridor { overhang: Some(OverhangCorrection::Top), .. }));
        let z = kept.tin.elevation_at(at(4.9)).expect("the rebuilt top sheet");
        assert!((z - 50.15).abs() < 1e-9, "{z}");
        assert!(built.surfaces.iter().any(|s| matches!(s.definition, civil_engine::surface::Definition::Corridor { overhang: Some(OverhangCorrection::Bottom), .. })));
    }

    /// The bare dialog's boundary code and overhang choice dispatch as the
    /// typed form reads them; a bad boundary code reopens with the corridor's
    /// codes.
    #[test]
    fn corridor_surf_dialog_options() {
        let p = surf_project("corsurf-dialog-options");
        let mut d = CorridorSurfDialog::from_project(&p, p.corridors());
        let submit = |d: &mut CorridorSurfDialog, boundary: &str, overhang: usize| {
            let v = std::collections::HashMap::from([
                ("corridor".to_string(), DialogValue::Choice { index: 0, text: String::new() }),
                ("code".to_string(), DialogValue::Choice { index: 0, text: String::new() }),
                ("name".to_string(), DialogValue::Text(String::new())),
                ("boundary".to_string(), DialogValue::Text(boundary.into())),
                ("overhang".to_string(), DialogValue::Choice { index: overhang, text: String::new() }),
            ]);
            d.on_dialog_response(DialogResponse::Submitted(v))
        };
        match submit(&mut d, " datum ", 1) {
            CommandStep::Dispatch(line) => assert_eq!(line, "RD_CORRIDORSURF BOUNDARY=datum OVERHANG=TOP Main_Road"),
            _ => panic!("{:?}", d.error),
        }
        // A bad boundary code: reopened with the error and the codes there are.
        let mut d = CorridorSurfDialog::from_project(&p, p.corridors());
        assert!(matches!(submit(&mut d, "Edge", 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("has no link code 'Edge' for its boundary"), "{:?}", d.error);
        assert!(d.modal_dialog().is_some());
        // The controls are there, with the values just tried kept.
        let def = d.modal_dialog().unwrap();
        // They sit in the Options group, open after a refusal.
        let options: Vec<&DialogControl> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .flat_map(|c| match c {
                DialogControl::Fields { controls, collapsed: false, .. } => controls.iter().collect(),
                _ => Vec::new(),
            })
            .collect();
        assert!(options.iter().any(|c| matches!(c, DialogControl::Text { id, .. } if id == "boundary")));
        assert!(options.iter().any(|c| matches!(
            c,
            DialogControl::Choice { id, options, .. } if id == "overhang" && options == &vec!["(none)".to_string(), "Top links".into(), "Bottom links".into()]
        )));
    }

    /// [`surf_project`] with a third corridor, `Base Rd`, on an assembly whose
    /// top link carries the code `Base Course`: a link code with a space in
    /// it, as a user types one.
    fn spaced_code_project(tag: &str) -> Project {
        use civil_engine::subassembly::*;
        let p = surf_project(tag);
        let pt = |name: &str, code: &str, from: Option<&str>, rule: RuleTemplate| PointTemplate { rme: Vec::new(),
            name: name.into(),
            codes: vec![code.into()],
            line_by_name: false,
            from: from.map(str::to_owned),
            rule,
            reverse: false,
            superelevation: false,
            shoulder: false,
            target: None,
            elevation_target: None,
            mark: Mark::Always,
            auxiliary: false,
        };
        let link = |from: &str, to: &str, code: &str| LinkTemplate { rme: Vec::new(), from: from.into(), to: to.into(), codes: vec![code.into()], mark: Mark::Always, auxiliary: false };
        let points = vec![
            pt("E", "ETW", None, RuleTemplate::WidthSlope { width: ParamValue::Number(3.5), slope: ParamValue::Number(-2.0) }),
            pt("S", "EPS", Some("E"), RuleTemplate::WidthSlope { width: ParamValue::Number(1.5), slope: ParamValue::Number(-4.0) }),
        ];
        let links = vec![link("Origin", "E", "Base Course"), link("E", "S", "Base Course")];
        let sub = Subassembly {
            version: VERSION,
            name: "Base Lane".into(),
            side: civil_engine::corridor::Side::Right,
            parameters: Vec::new(),
            targets: Vec::new(),
            geometry: Vec::new(),
            points,
            links,
            shapes: Vec::new(),
            logic: None,
        };
        let file = AssemblyFile { version: ASSEMBLY_VERSION, name: "Base".into(), pieces: vec![Piece { subassembly: "Base Lane".into(), side: None, attach: None, values: Vec::new(), mirror: false }] };
        let dir = p.dir.join("composer");
        sub.save(&dir.join("subassemblies").join("Base Lane.json")).unwrap();
        file.save(&dir.join("assemblies").join("Base.json")).unwrap();
        p.save_corridor(&civil_engine::corridor::CorridorData {
            name: "Base Rd".into(),
            alignment: "Main".into(),
            profile: "FG".into(),
            assembly: "Base".into(),
            surface: None,
            start: None,
            end: None,
            frequency: 25.0,
            targets: vec![],
            elevation_targets: vec![],
            regions: vec![],
            slots: Default::default(),
            curve_frequency: None,
        })
        .unwrap();
        p
    }

    /// A boundary code with a space is not refused: the dialog's line carries
    /// it as `Base_Course`, which reads back as the corridor's own spelling;
    /// the typed form makes the surface from it, and a rebuild finds it.
    #[test]
    fn corridor_surf_dialog_spaced_boundary_code() {
        use civil_engine::surface::Definition;
        let p = spaced_code_project("corsurf-spaced");
        let only = |p: &Project| p.corridors().into_iter().filter(|c| c.name == "Base Rd").collect::<Vec<_>>();
        for (typed, want, boundary) in [
            ("Base Course", "RD_CORRIDORSURF BOUNDARY=Base_Course Base_Rd", ("Base Course", "Base Course")),
            ("Base_Course", "RD_CORRIDORSURF BOUNDARY=Base_Course Base_Rd", ("Base Course", "Base Course")),
            ("base course", "RD_CORRIDORSURF BOUNDARY=base_course Base_Rd", ("Base Course", "Base Course")),
            ("Base Course,Top", "RD_CORRIDORSURF BOUNDARY=Base_Course,Top Base_Rd", ("Base Course", "TOP")),
            ("Base_Course,top", "RD_CORRIDORSURF BOUNDARY=Base_Course,top Base_Rd", ("Base Course", "TOP")),
        ] {
            let mut d = CorridorSurfDialog::from_project(&p, only(&p));
            let v = std::collections::HashMap::from([
                ("corridor".to_string(), DialogValue::Choice { index: 0, text: String::new() }),
                ("code".to_string(), DialogValue::Choice { index: 0, text: String::new() }),
                ("name".to_string(), DialogValue::Text(String::new())),
                ("boundary".to_string(), DialogValue::Text(typed.into())),
            ]);
            let line = match d.on_dialog_response(DialogResponse::Submitted(v)) {
                CommandStep::Dispatch(line) => line,
                step => panic!("{typed}: {step:?}, {:?}", d.error),
            };
            assert_eq!(line, want);
            // The typed command reads the line and stores the code's spelling.
            let want_def = Definition::Corridor {
                corridor: "Base Rd".into(),
                code: None,
                boundary: Some(civil_engine::corridor::CorridorBoundary { left: boundary.0.into(), right: boundary.1.into() }),
                overhang: None,
            };
            let (_, s) = corridor_surf_make(&p, line.strip_prefix("RD_CORRIDORSURF ").unwrap()).unwrap();
            assert_eq!(s.definition, want_def, "{typed}");
            // A rebuild finds the boundary code again.
            p.save_surface(&s).unwrap();
            let c = p.corridors().into_iter().find(|c| c.name == "Base Rd").unwrap();
            let built = rebuild_corridor(&p, &c).unwrap();
            let kept = built.surfaces.iter().find(|s| s.name == "Base Rd Top").expect("the boundary surface is rebuilt");
            assert_eq!(kept.definition, want_def, "{typed}");
            assert!(built.lines.is_empty(), "{typed}: {:?}", built.lines);
        }
    }

    /// A boundary code the rebuilt corridor no longer has keeps its old
    /// surface file and says why.
    #[test]
    fn a_boundary_code_gone_on_rebuild_keeps_the_old_surface() {
        let p = surf_project("corsurf-boundary-gone");
        let (_, s) = corridor_surf_make(&p, "Main_Road BOUNDARY=DATUM NAME=Bound_Top").unwrap();
        p.save_surface(&s).unwrap();
        let file = p.dir.join("surface").join("Bound Top.json");
        let before = std::fs::read(&file).unwrap();
        // The assembly no longer lays the DATUM link.
        crate::project::tests::save_road_copy(&p, "Road", 0.0);
        let c = p.corridors().into_iter().find(|c| c.name == "Main Road").unwrap();
        let built = rebuild_corridor(&p, &c).unwrap();
        assert!(built.surfaces.iter().all(|s| s.name != "Bound Top"), "the surface is not rebuilt");
        let line = built.lines.iter().find(|l| l.contains("Bound Top")).unwrap_or_else(|| panic!("{:?}", built.lines));
        assert!(line.contains("not rebuilt") && line.contains("boundary link code 'DATUM' is gone from corridor 'Main Road'") && line.contains("keeps its old surface"), "{line}");
        assert_eq!(std::fs::read(&file).unwrap(), before, "the old surface file is untouched");
    }

    fn super_submit(d: &mut SuperDialog, i: usize, vals: [&str; 7]) -> CommandStep {
        let mut v = std::collections::HashMap::from([("alignment".to_string(), DialogValue::Choice { index: i, text: String::new() })]);
        for (k, x) in SUPER_KEYS.iter().zip(vals) {
            v.insert(k.to_lowercase(), DialogValue::Text(x.into()));
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn super_dialog() -> SuperDialog {
        let b = SuperelevationSettings { design_speed_kmh: 100.0, e_max: 8.0, ..Default::default() };
        let c = SuperelevationSettings { lane_width: 3.5, ..Default::default() };
        SuperDialog::new(vec![("Main Road".into(), Default::default()), ("B".into(), b), ("C".into(), c), ("D".into(), Default::default())], vec![false, true, false, false])
    }

    #[test]
    fn super_dialog_ok_bad_change_cancel() {
        let def = |d: &SuperDialog| d.values.clone();
        let mut d = super_dialog();
        assert!(d.modal_dialog().is_some());
        assert_eq!(def(&d)[..5], ["80", "6", "2", "3.6", "1"].map(String::from));
        // OK as shown, and with an edit (spaces dropped); the line reads back.
        let shown = def(&d);
        let v: [&str; 7] = std::array::from_fn(|i| shown[i].as_str());
        let line = dispatched(super_submit(&mut d, 0, v));
        assert!(line.starts_with("RD_SUPERELEV SPEED=80 EMAX=6 NC=2 LANE=3.6 LANES=1 TANGENT=0.666") && line.ends_with(" ROLLOVER=8 Main Road"), "{line}");
        let (o, _, rest) = split_args(line.strip_prefix("RD_SUPERELEV ").unwrap());
        assert_eq!(rest, "Main Road");
        assert_eq!(super_settings(SuperelevationSettings { design_speed_kmh: 50.0, ..Default::default() }, &o).unwrap(), SuperelevationSettings::default());
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let mut d = super_dialog();
        let mut v2 = v;
        v2[0] = " 6 0 ";
        let line = dispatched(super_submit(&mut d, 0, v2));
        assert!(line.starts_with("RD_SUPERELEV SPEED=60 EMAX=6 "), "{line}");
        // Bad values: reopens with the error and the values kept.
        for (i, x, want) in [(0, "fast", "SPEED=fast: needs a number"), (0, "200", "20 to 130"), (1, "1", "more than the normal crown"), (4, "0", "LANES=0"), (5, "", "TANGENT=: needs a number")] {
            let mut d = super_dialog();
            let mut vb = v;
            vb[i] = x;
            assert!(matches!(super_submit(&mut d, 0, vb), CommandStep::NeedPoint), "{x}");
            assert!(d.error.as_deref().unwrap().contains(want), "{x}: {:?}", d.error);
            assert!(d.prompt().contains("Fix the values"));
            let dd = d.modal_dialog().expect("reopened");
            assert!(info_texts(&dd).starts_with("Not calculated: "));
            assert_eq!(d.values[i], x.split_whitespace().collect::<String>());
            assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
        }
        // Alignment change: the old alignment's values are not applied.
        // The untouched fields take B's, the edited one (NC) is kept, and
        // it reopens; the next OK calculates B.
        let mut d = super_dialog();
        let mut vc = v;
        vc[2] = "2.5";
        assert!(matches!(super_submit(&mut d, 1, vc), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("settings of 'B'"), "{:?}", d.error);
        assert_eq!(d.values[..3], ["100", "8", "2.5"].map(String::from));
        assert!(info_texts(&d.modal_dialog().unwrap()).contains("Values of 'B'"));
        let now = def(&d);
        let line = dispatched(super_submit(&mut d, 1, std::array::from_fn(|i| now[i].as_str())));
        assert!(line.starts_with("RD_SUPERELEV SPEED=100 EMAX=8 NC=2.5 LANE=3.6 ") && line.ends_with(" B"), "{line}");
        // C differs only in LANE; edited LANE kept means nothing to refill,
        // so it calculates C at once. D has the same values: at once too.
        let mut d = super_dialog();
        let mut vd = v;
        vd[3] = "3.7";
        assert!(dispatched(super_submit(&mut d, 2, vd)).contains("LANE=3.7 "));
        let mut d = super_dialog();
        assert!(dispatched(super_submit(&mut d, 3, v)).ends_with(" D"));
        // Cancel: nothing dispatched, closed.
        let mut d = super_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// The balance tick rides the line only when it differs from the file's.
    #[test]
    fn super_dialog_balance_tick_goes_on_the_line_only_when_it_changes() {
        // Main Road's file has balance off; B's has it on.
        let ticked = |d: &SuperDialog| format!("{:?}", d.dialog()).contains("Checkbox") && format!("{:?}", d.dialog()).contains("\"balance\"");
        let mut d = super_dialog();
        assert!(ticked(&d) && !d.balance);
        let submit = |d: &mut SuperDialog, i: usize, b: bool| {
            let mut vals = std::collections::HashMap::from([("alignment".to_string(), DialogValue::Choice { index: i, text: String::new() }), ("balance".to_string(), DialogValue::Bool(b))]);
            let sh = d.values.clone();
            for (k, x) in SUPER_KEYS.iter().zip(sh) {
                vals.insert(k.to_lowercase(), DialogValue::Text(x));
            }
            d.on_dialog_response(DialogResponse::Submitted(vals))
        };
        assert!(!dispatched(submit(&mut d, 0, false)).contains("BALANCE"));
        let mut d = super_dialog();
        assert!(dispatched(submit(&mut d, 0, true)).ends_with(" BALANCE=on Main Road"));
        // Moving to B with the tick untouched refills it from B (on) and reopens.
        let mut d = super_dialog();
        assert!(matches!(submit(&mut d, 1, false), CommandStep::NeedPoint));
        assert!(d.balance);
        assert!(!dispatched(submit(&mut d, 1, true)).contains("BALANCE"));
        // Unticking B's stored tick says so.
        let mut d = super_dialog();
        let _ = submit(&mut d, 1, false);
        let line = dispatched(submit(&mut d, 1, false));
        assert!(line.ends_with(" BALANCE=off B"), "{line}");
    }

    /// The alignment rides the line as its trailing words: = and # would
    /// read as an option or a pick.
    #[test]
    fn super_dialog_refuses_a_name_the_line_cannot_carry() {
        let mut d = SuperDialog::new(vec![("A=B".into(), Default::default())], vec![false]);
        let shown = d.values.clone();
        let v: [&str; 7] = std::array::from_fn(|i| shown[i].as_str());
        assert!(matches!(super_submit(&mut d, 0, v), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("can't carry this alignment's name"), "{:?}", d.error);
    }

    /// Bad typed arguments to RD_CORRIDOR: refused with a message, never a
    /// panic.
    #[test]
    fn bad_corridor_arguments_are_refused() {
        for v in ["", "0", "-1", "NaN", "inf", "1e400", "x"] {
            assert!(corridor_freq(v).is_err(), "corridor_freq({v:?})");
        }
        assert_eq!(corridor_freq("10").unwrap(), 10.0);
        for n in ["", " ", "_"] {
            assert!(new_corridor_name(Some(n), "Main").is_err(), "new_corridor_name({n:?})");
        }
        assert_eq!(new_corridor_name(Some("Main_Road"), "X").unwrap(), "Main Road");
        assert!(corridor_owner("C", "Other", "Main").is_err());
        assert!(corridor_owner("C", "MAIN", "Main").is_ok());
    }

    /// An RD_SUPEREDIT dialog on a 500 m + R 200 curve alignment, its table
    /// file written as the command opens it.
    fn super_edit_dialog(tag: &str) -> (SuperEditDialog, std::path::PathBuf) {
        use civil_engine::alignment::build::{from_pis, Pi};
        let p = crate::project::tests::temp_project(tag);
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), Some(200.0)), Pi::new(Point::new(1000.0, 500.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Main Road".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
        p.save_super("Main Road", &SuperelevationSettings::default()).unwrap();
        let file = p.load_super_file("Main Road").unwrap();
        let (curves, _) = civil_engine::superelevation::calculate_file(&a, &file);
        let path = p.super_table_path("Main Road");
        crate::supertable::write(&path, &a, &curves).unwrap();
        let rows = crate::supertable::rows(&a, &curves);
        let expect = source_fingerprint(&[p.core().alignment_path("Main Road"), p.core().super_path("Main Road")]);
        let d = SuperEditDialog {
            a,
            name: "Main Road".into(),
            path: path.clone(),
            file,
            curves,
            rows,
            notice: None,
            error: None,
            closed: false,
            stored: p.alignment_stored("Main Road").unwrap(),
            dispatch: format!("RD_SUPERAPPLY Main Road EXPECT={expect}"),
            project: Project { name: p.name.clone(), dir: p.dir.clone() },
        };
        (d, path)
    }

    fn super_edit_submit(rows: Vec<Vec<String>>) -> DialogResponse {
        DialogResponse::Submitted([("table".to_string(), DialogValue::Table(rows))].into_iter().collect())
    }

    fn super_table_of(def: &DialogDef) -> (&Vec<String>, &Vec<Vec<String>>) {
        def.rows
            .iter()
            .flat_map(|r| &r.controls)
            .find_map(|c| match c {
                DialogControl::Table { id, headers, rows, .. } if id == "table" => Some((headers, rows)),
                _ => None,
            })
            .expect("the superelevation table")
    }

    #[test]
    fn super_edit_dialog_shows_the_table() {
        let (d, path) = super_edit_dialog("supereditshow");
        let def = d.modal_dialog().expect("the dialog is offered");
        assert_eq!(def.title, "Superelevation table of 'Main Road'");
        assert_eq!(def.submit_label, "OK", "the dialog's button is the default OK");
        let (headers, rows) = super_table_of(&def);
        assert_eq!(headers, &crate::supertable::HEADERS.iter().map(|h| h.to_string()).collect::<Vec<_>>());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0], "1");
        assert_eq!(rows[0][3], format!("{:.3}", d.curves[0].e_design));
        assert!(path.exists(), "opening writes the export");
        assert_eq!(d.prompt(), "RD_SUPEREDIT  Superelevation table of 'Main Road':");
    }

    #[test]
    fn super_edit_ok_writes_the_table_and_dispatches_apply() {
        let (mut d, path) = super_edit_dialog("supereditok");
        let mut rows = d.rows.clone();
        rows[0][3] = "5.000".into();
        match d.on_dialog_response(super_edit_submit(rows)) {
            CommandStep::Dispatch(s) => {
                let t = split_dialog_tokens(s.strip_prefix("RD_SUPERAPPLY ").unwrap()).unwrap();
                assert_eq!((t.args, t.expect.is_some(), t.table.is_some()), ("Main Road", true, true), "{s}");
                assert_eq!(t.table, Some(source_fingerprint(&[path.clone()])), "TABLE= is the file just written: {s}");
                assert_eq!(t.expect, Some(source_fingerprint(&[d.project.core().alignment_path("Main Road"), d.project.core().super_path("Main Road")])), "{s}");
            }
            _ => panic!("OK applies through RD_SUPERAPPLY"),
        }
        assert!(d.modal_dialog().is_none(), "the dialog doesn't open again after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.starts_with(&format!("{}\n", crate::supertable::HEADERS.join(","))), "{written}");
        let t = crate::supertable::read(&path, &d.a).unwrap();
        assert!((t[0].2 - 5.0).abs() < 1e-9);
    }

    /// Hunt 33: the superelevation table file the dialog wrote at OK is
    /// removed when its apply is refused, so nothing applies it later over
    /// the window's Save; a file edited since is kept.
    #[test]
    fn a_refused_super_dialog_line_removes_the_table_it_wrote() {
        use crate::commands::profiles_hunt::{with_config, TestHost};
        let (mut d, path) = super_edit_dialog("superedit-refused-drop");
        let rows = d.rows.clone();
        let line = match d.on_dialog_response(super_edit_submit(rows)) {
            CommandStep::Dispatch(s) => s,
            other => panic!("OK dispatches: {other:?}"),
        };
        assert!(path.exists(), "OK wrote the table");
        // The alignment changes before the line runs.
        let mut changed = d.project.alignment("Main Road").unwrap();
        changed.sta_start = Some(5.0);
        d.project.save_alignment(&changed).unwrap();
        let saved = std::fs::read(d.project.core().alignment_path("Main Road")).unwrap();
        let mut host = TestHost::new();
        with_config(&d.project, || super_apply(&mut host, line.strip_prefix("RD_SUPERAPPLY ").unwrap()));
        assert!(host.errors.iter().any(|e| e.contains("changed while its table was open")), "{:?}", host.errors);
        assert!(!path.exists(), "the refused dialog's table file is removed");
        assert_eq!(std::fs::read(d.project.core().alignment_path("Main Road")).unwrap(), saved);
        // A file edited since the dialog wrote it is kept by the refusal.
        std::fs::write(&path, "hand edit\n").unwrap();
        let mut host = TestHost::new();
        with_config(&d.project, || super_apply(&mut host, line.strip_prefix("RD_SUPERAPPLY ").unwrap()));
        assert!(host.errors.iter().any(|e| e.contains("edited since")), "{:?}", host.errors);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hand edit\n", "the hand edit is kept");
    }

    /// A bad row (here e at 0%) reopens the dialog with the error and the
    /// typed rows, and the file is untouched.
    #[test]
    fn super_edit_bad_rows_reopen_with_the_error() {
        let (mut d, path) = super_edit_dialog("supereditbad");
        let old = std::fs::read_to_string(&path).unwrap();
        let mut rows = d.rows.clone();
        rows[0][3] = "0".into();
        assert!(matches!(d.on_dialog_response(super_edit_submit(rows)), CommandStep::NeedPoint));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old, "the table is untouched");
        assert!(d.error.as_deref().unwrap().contains("must be above 0"), "{:?}", d.error);
        assert!(d.prompt().contains("must be above 0"));
        let def = d.modal_dialog().expect("the dialog opens again");
        assert!(def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
        let (_, back) = super_table_of(&def);
        assert_eq!(back[0][3], "0");
        // A curve number the alignment doesn't have is refused the same way.
        let mut rows = d.rows.clone();
        rows[0][0] = "9".into();
        assert!(matches!(d.on_dialog_response(super_edit_submit(rows)), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("has a curve 9"), "{:?}", d.error);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
    }

    #[test]
    fn super_edit_cancel_changes_nothing() {
        let (mut d, path) = super_edit_dialog("supereditcancel");
        let old = std::fs::read_to_string(&path).unwrap();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// The Corridor tab's preview and the corridor's rebuild load the project
    /// through one engine loader, slot lines included, so the preview places
    /// the section the rebuild would.
    #[test]
    fn the_preview_and_the_rebuild_place_the_same_section() {
        use civil_engine::alignment::build::Pi;
        use civil_engine::corridor::CorridorData;
        use civil_engine::corridor_slots::{SlotLine, SlotMap, SlotRange};
        use civil_engine::profile::{ProfileData, Pvi, Source};
        let p = crate::project::tests::temp_project("cor-preview-same");
        for (name, east) in [("Main", 0.0), ("Edge", 5.0)] {
            let pis = [Pi::new(Point::new(0.0, east), None), Pi::new(Point::new(100.0, east), None)];
            p.save_alignment(&AlignmentData { name: Some(name.into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        }
        p.save_profile(&ProfileData {
            name: "FG".into(),
            alignment: "Main".into(),
            source: Source::Layout,
            pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(100.0, 12.0)],
            ..Default::default()
        })
        .unwrap();
        crate::project::tests::save_composer_copy(&p, "Road");
        // A slot line, so the loader's slot maps are compared too.
        let c = CorridorData {
            name: "Main Road".into(),
            alignment: "Main".into(),
            profile: "FG".into(),
            assembly: "Road".into(),
            surface: None,
            start: None,
            end: None,
            frequency: 10.0,
            targets: vec![],
            elevation_targets: vec![],
            regions: vec![],
            slots: SlotMap { ranges: vec![SlotRange { piece: 1, slot: "Edge".into(), mirrored: false, start: 0.0, end: 100.0, line: SlotLine::Alignment { alignment: "Edge".into() } }] },
            curve_frequency: None,
        };
        let built = rebuild_corridor(&p, &c).unwrap();
        let want = built.sections.iter().find(|s| (s.station - 50.0).abs() < 1e-9).expect("the rebuild has no section at station 50");
        let preview = p.core().corridor_preview(&c, 50.0).unwrap();
        assert_eq!(&preview, want);
    }
}
