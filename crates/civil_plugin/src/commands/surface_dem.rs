//! `RD_SURFDEM`: a DEM file (ESRI ASCII grid) as surface data (Civil 3D's
//! Add DEM File), `RD_SURFGRID`: a grid surface made from one, and
//! `RD_SURFVOLGRID`: a stored grid volume surface.

use super::surface_voltin::{apply_map, map_controls, map_note, parse_depth_labels, take_map, CutFillMap};
use super::*;
use civil_engine::surface::{parse_ascii_grid, Definition, DrawingObjects, GridData, ObjectKind, SurfaceData};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// What `RD_SURFDEM` was given: the surface (words, or a `#hex` pick), the
/// file and the step.
#[derive(Debug, Default, PartialEq)]
pub(super) struct DemArgs {
    pub(super) surface: String,
    pub(super) hex: Option<String>,
    pub(super) path: Option<String>,
    pub(super) step: usize,
}

/// Read `[surface] FILE=<path> [STEP=n] [#hex]` or `[surface] <path> …`.
/// Paths may hold spaces: `FILE=` takes the rest of the line up to the next
/// option, and a bare path is the longest run of trailing words that
/// `is_file` accepts (the DEM File button sends the path alone).
pub(super) fn dem_args(args: &str, is_file: &dyn Fn(&str) -> bool) -> Result<DemArgs, String> {
    let mut out = DemArgs { step: 1, ..Default::default() };
    // Tokens with their byte spans, so a path keeps its spacing.
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut start = None;
    for (i, c) in args.char_indices().chain(std::iter::once((args.len(), ' '))) {
        match (c.is_whitespace(), start) {
            (true, Some(s)) => {
                spans.push((s, i));
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    // Options: STEP=, FILE= and a #hex (from the surface pick); the other
    // tokens are words, kept with their token index so a path is one run.
    let (mut words, mut file_at): (Vec<(usize, usize, usize)>, Option<usize>) = (Vec::new(), None);
    for (t, &(s, e)) in spans.iter().enumerate() {
        let tok = &args[s..e];
        match tok.split_once('=').map(|(k, v)| (k.to_ascii_uppercase(), v)) {
            Some((k, v)) if k == "STEP" => {
                out.step = v.parse().ok().filter(|n| *n > 0).ok_or_else(|| format!("STEP={v}: use a whole number, 1 or more"))?;
            }
            Some((k, v)) if k == "FILE" => {
                if file_at.is_some() {
                    return Err("FILE= given twice".into());
                }
                file_at = Some(words.len());
                if !v.is_empty() {
                    words.push((s + 5, e, t));
                }
            }
            _ if tok.len() > 1 && tok.starts_with('#') && tok[1..].chars().all(|c| c.is_ascii_hexdigit()) => out.hex = Some(tok[1..].to_owned()),
            _ => words.push((s, e, t)),
        }
    }
    let join = |w: &[(usize, usize, usize)]| w.iter().map(|&(s, e, _)| &args[s..e]).collect::<Vec<_>>().join(" ");
    // The end of the run of words that starts at i.
    let run_end = |i: usize| (i + 1..=words.len()).take_while(|&j| j == i + 1 || words[j - 1].2 == words[j - 2].2 + 1).last().unwrap_or(i);
    let path_at = match file_at {
        Some(f) if f == words.len() || words[f].0 == words[f].1 => return Err("FILE= needs a path".into()),
        Some(f) => {
            let end = run_end(f);
            if end < words.len() {
                return Err(format!("'{}' after the path; put the surface before FILE=", join(&words[end..])));
            }
            Some(f)
        }
        // The longest run of trailing words that is a file (the button
        // sends the path alone).
        None => (0..words.len()).find(|&i| run_end(i) == words.len() && is_file(&args[words[i].0..words[words.len() - 1].1])),
    };
    match path_at {
        Some(f) => {
            out.path = Some(args[words[f].0..words[words.len() - 1].1].to_owned());
            out.surface = join(&words[..f]);
        }
        None => out.surface = join(&words),
    }
    Ok(out)
}

/// The line a submitted DEM import dispatches: `RD_SURFDEM [surface]
/// FILE=<path>` (or `RD_SURFGRID [name] FILE=<path>`), read back with
/// [`dem_args`] so the dialog refuses a path or surface name the typed line
/// would read as something else, and reopens with the values. `names` is
/// the project's surfaces: the chosen one must read back as itself.
fn dem_import_line(command: &'static str, path: &str, target: Option<&str>, names: &[String]) -> Result<String, String> {
    let token = target
        .map(|n| carried_token(n).ok_or_else(|| format!("'{n}': the typed line can't carry this surface's name (single spaces between words; no = or #)")))
        .transpose()?;
    let args = match &token {
        Some(t) => format!("{t} FILE={path}"),
        None => format!("FILE={path}"),
    };
    let a = dem_args(&args, &|_| false).map_err(|e| format!("The typed line can't carry this file: {e}. Choose another file."))?;
    if a.path.as_deref() != Some(path) {
        return Err(format!("The typed line can't carry the file '{path}'; choose another file."));
    }
    if let (Some(name), Some(_)) = (target, &token) {
        // The surface the line names must be the one chosen: a name with a
        // real `_` can read as another surface's spaced name.
        if find_named(names, &a.surface) != names.iter().position(|n| n.as_str() == name) {
            return Err(format!("The typed line would read the surface as '{}'; choose another.", a.surface));
        }
    }
    Ok(format!("{command} {args}"))
}

/// The bare RD_SURFDEM dialog: the file, and (with two or more surfaces)
/// which surface, so the dispatched line needs no pick.
fn dem_import_dialog(names: Vec<String>) -> ImportDialog {
    let line_names = names.clone();
    ImportDialog::new("RD_SURFDEM", "New Surface: From DEM File", "ESRI ASCII grids", &["asc"])
        .line(move |path, target| dem_import_line("RD_SURFDEM", path, target, &line_names))
        .target("Surface:", names)
}

/// The bare RD_SURFGRID dialog: the file; the new surface takes the file's
/// name, so there is nothing else to ask.
fn grid_import_dialog() -> ImportDialog {
    ImportDialog::new("RD_SURFGRID", "Grid Surface from DEM", "ESRI ASCII grids", &["asc"])
        .line(|path, _| dem_import_line("RD_SURFGRID", path, None, &[]))
}

/// `RD_SURFDEM [surface] FILE=<path> [STEP=n]` (or a bare path; the DEM
/// File button sends it alone): add an ESRI ASCII grid's cell centers to a
/// surface as data (Civil 3D's Add DEM File). STEP keeps every nth row and
/// column. The points are stored with the surface definition as one set
/// of drawing objects (`RD_SURFADDOBJ LIST` / `DEL=`), so a rebuild needs no
/// file. With several surfaces and none named, one is picked.
pub fn surf_dem(host: &mut dyn HostApi, args: &str) {
    // The ribbon entry is a dropdown item, which can't open the host's file
    // picker; bare, offer a dialog with one (see ImportDialog). With two or
    // more surfaces the dialog also asks which one: a dispatched line may
    // not start the pick (its Enter would cancel it).
    if args.trim().is_empty() {
        let names = project::current(host).map(|p| p.surfaces().into_iter().map(|s| s.name).collect::<Vec<String>>()).unwrap_or_default();
        host.start_interactive(crate::commands::polished(Box::new(dem_import_dialog(names))));
        return;
    }
    report(host, |host| {
        let a = dem_args(args, &|p| std::path::Path::new(p).is_file())?;
        let Some(path) = a.path else {
            let what = if a.surface.is_empty() { String::new() } else { format!(" (no file named '{}')", a.surface) };
            return Err(format!("RD_SURFDEM needs a file{what}: run it with no arguments for the file dialog, or type RD_SURFDEM [surface] FILE=<path> [STEP=n]."));
        };
        let p = project::current(host)?;
        let name = if let Some(h) = &a.hex {
            p.surface_stored(&picked_surface(host, h)?)?.name
        } else if !a.surface.is_empty() {
            a.surface
        } else {
            let names: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
            match names.len() {
                0 => return Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
                1 => names[0].clone(),
                _ => {
                    host.start_interactive(crate::commands::polished(Box::new(PickSurface { command: "RD_SURFDEM", args: format!("STEP={} FILE={path}", a.step) })));
                    return Ok(());
                }
            }
        };
        let s = p.surface(&name)?;
        let Definition::Points { groups, breaklines, contours, mut objects, max_length, max_angle } = s.definition.clone() else {
            return Err(format!("Surface '{}' isn't made from points; a DEM can only be added to those for now.", s.name));
        };
        let text = read_dem_text(host, &path)?;
        let file = std::path::Path::new(&path).file_name().map_or(path.clone(), |f| f.to_string_lossy().into_owned());
        let g = parse_ascii_grid(&text, a.step).map_err(|e| format!("{file}: {e}"))?;
        if g.points.is_empty() {
            return Err(format!("{file}: no cells with data{}.", if a.step > 1 { format!(" at STEP={}", a.step) } else { String::new() }));
        }
        let added = g.points.len();
        let source = if a.step > 1 { format!("{file}, STEP={}", a.step) } else { file.clone() };
        objects.push(DrawingObjects { kind: ObjectKind::Dem, points: g.points, edges: Vec::new(), source: Some(source) });
        let def = Definition::Points { groups, breaklines, contours, objects, max_length, max_angle };
        let with = civil_engine::surface::SurfaceData { definition: def, ..s.clone() };
        let n = rebuild_surface(host, &p, &with, s.boundaries.clone(), s.edits.clone())?;
        p.save_surface(&n)?;
        host.push_undo(&undo_cmd("RD_SURFDEM"));
        draw_surface(host, &p, &n);
        refresh_surface_profiles(host, &p, &n);
        host.bump_geometry();
        host.set_dirty();
        let h = g.header;
        let skipped = if g.no_data > 0 { format!(", {} skipped", plural(g.no_data, "NODATA cell")) } else { String::new() };
        host.push_info(&format!(
            "Civil-OCS: surface '{}': added {} from {file} ({} × {} cells of {} m{}{skipped}); {} triangles.",
            n.name, plural(added, "DEM point"),
            h.ncols,
            h.nrows,
            if h.dx == h.dy { h.dx.to_string() } else { format!("{} × {}", h.dx, h.dy) },
            if a.step > 1 { format!(", every {}", a.step) } else { String::new() },
            n.tin.triangles.len()
        ));
        Ok(())
    });
}

/// `RD_SURFGRID [name] FILE=<path> [STEP=n]` (or a bare path; the Grid
/// Surface button sends it alone): a new grid surface from an ESRI ASCII
/// grid (Civil 3D's grid surface from a DEM). Each cell is two triangles;
/// no point limit. The grid is stored in the surface, so a rebuild needs no
/// file. Without a name, the surface takes the file's name.
pub fn surf_grid(host: &mut dyn HostApi, args: &str) {
    // The ribbon entry is a dropdown item, which can't open the host's file
    // picker; bare, offer a dialog with one (see ImportDialog).
    if args.trim().is_empty() {
        host.start_interactive(crate::commands::polished(Box::new(grid_import_dialog())));
        return;
    }
    report(host, |host| {
        let a = dem_args(args, &|p| std::path::Path::new(p).is_file())?;
        let Some(path) = a.path else {
            let what = if a.surface.is_empty() { String::new() } else { format!(" (no file named '{}')", a.surface) };
            return Err(format!("RD_SURFGRID needs a file{what}: run it with no arguments for the file dialog, or type RD_SURFGRID [name] FILE=<path> [STEP=n]."));
        };
        let file_path = std::path::Path::new(&path);
        let file = file_path.file_name().map_or(path.clone(), |f| f.to_string_lossy().into_owned());
        let name = if a.surface.is_empty() { file_path.file_stem().map_or(file.clone(), |f| f.to_string_lossy().into_owned()) } else { a.surface };
        let p = project::current(host)?;
        if let Some(old) = p.surfaces().into_iter().find(|s| s.name.eq_ignore_ascii_case(&name)) {
            return Err(format!("Surface '{}' already exists; give another name: RD_SURFGRID <name> FILE=<path>.", old.name));
        }
        let text = read_dem_text(host, &path)?;
        let g = GridData::from_ascii(&text, a.step).map_err(|e| format!("{file}: {e}"))?;
        drop(text);
        let (ncols, nrows, nodes, dx, dy) = (g.ncols, g.nrows, g.data_count(), g.dx, g.dy);
        let (s, _, _) = SurfaceData::build(&name, Definition::Grid { grid: g }, &Default::default()).map_err(|e| format!("{file}: {e}"))?;
        p.save_surface(&s)?;
        host.push_undo(&undo_cmd("RD_SURFGRID"));
        draw_surface(host, &p, &s);
        host.bump_geometry();
        host.set_dirty();
        let (lo, hi) = s.tin.z_range();
        host.push_info(&format!(
            "Civil-OCS: grid surface '{name}' from {file}: {ncols} × {nrows} nodes{} at {} m, {nodes} with data; {} triangles, elevation {lo:.3} to {hi:.3}.",
            if a.step > 1 { format!(" (every {})", a.step) } else { String::new() },
            if dx == dy { dx.to_string() } else { format!("{dx} × {dy}") },
            s.tin.triangles.len()
        ));
        Ok(())
    });
}

/// The `GridVolume` definition of volume surface `s` sampled again from
/// its sources as they are now, on the same spacing; `surfaces` is the
/// project's surfaces. Any other surface's definition comes back as is.
pub(super) fn resampled(s: &SurfaceData, surfaces: &[SurfaceData]) -> Result<Definition, String> {
    let Definition::GridVolume { base, comparison, grid } = &s.definition else {
        return Ok(s.definition.clone());
    };
    let find = |n: &str, role: &str| {
        surfaces.iter().find(|x| x.name.eq_ignore_ascii_case(n)).ok_or_else(|| format!("Surface '{n}', the {role} of volume surface '{}', is gone.", s.name))
    };
    let (b, c) = (find(base, "base")?, find(comparison, "comparison")?);
    Definition::grid_volume(&s.name, &b.name, &c.name, &b.tin, &c.tin, grid.dx, grid.dy).map_err(|e| format!("Surface '{}': {e}", s.name))
}

/// The `GridVolume` definition of volume surface `s` sampled again from
/// its sources as saved in `p` now; the project's surfaces are read only
/// for a volume surface. Any other surface's definition comes back as is.
/// The error is the line RD_SURFREBUILD prints: "<name>: not sampled: …".
pub(super) fn resample_saved(p: &Project, s: &SurfaceData) -> Result<Definition, String> {
    if let Definition::Points { breaklines, .. } = &s.definition {
        // Feature-line breaklines follow their lines as saved now; a line
        // that is gone keeps its last points.
        let mut d = s.definition.clone();
        if breaklines.iter().any(|b| b.feature_line().is_some()) {
            if let Definition::Points { breaklines, .. } = &mut d {
                civil_engine::surface::Breakline::refresh_features(breaklines, &|n| civil_engine::featureline::find(&p.dir, n).ok().map(|f| f.points3d(0.05)));
            }
        }
        return Ok(d);
    }
    if !matches!(s.definition, Definition::GridVolume { .. }) {
        return Ok(s.definition.clone());
    }
    resampled(s, &p.surfaces()).map_err(|e| format!("{}: not sampled: {e}", s.name))
}

/// The order RD_SURFREBUILD rebuilds `list` in: every other surface first,
/// as listed, then the volume surfaces (grid and TIN), each after any
/// volume surface it samples, so each samples its sources as rebuilt in
/// the same run.
pub(super) fn rebuild_order(list: Vec<SurfaceData>) -> Vec<SurfaceData> {
    let (mut volumes, mut out): (Vec<_>, Vec<_>) = list.into_iter().partition(|s| s.definition.is_volume());
    while !volumes.is_empty() {
        // The first one whose sources aren't still to come (they can't
        // loop, as a volume surface is never its own source; if they
        // somehow did, the first one).
        let i = {
            let waiting = |n: &str| volumes.iter().any(|v| v.name.eq_ignore_ascii_case(n));
            volumes
                .iter()
                .position(|v| v.definition.volume_sources().is_none_or(|(base, comparison)| !waiting(base) && !waiting(comparison)))
                .unwrap_or(0)
        };
        out.push(volumes.remove(i));
    }
    out
}

/// "cut … m³, fill … m³, net … over … m²" for a volume grid; `edited`:
/// the surface has boundaries or edits, which the figures are before.
pub(super) fn cut_fill_text(g: &GridData, edited: bool) -> String {
    let before = if edited { " (from the grid before its boundaries and edits)" } else { "" };
    format!("{}{before}", cut_fill_line(g.cut_fill()))
}

/// "cut … m³, fill … m³, net … m³ (fill positive) over … m²", as the volume
/// surface commands and RD_SURFREBUILD print it.
pub(super) fn cut_fill_line((cut, fill, area): (f64, f64, f64)) -> String {
    format!("cut {cut:.1} m³, fill {fill:.1} m³, net {:+.1} m³ (fill positive) over {area:.1} m²", fill - cut)
}

/// The next free `Volume Surface n` among `surfaces`, for a volume surface
/// dialog's name box. A literal `Volume_Surface_n` counts as taken too,
/// since the typed form reads the new name's `_` token as that surface.
pub(super) fn next_volume_name(surfaces: &[String]) -> String {
    let free = |n: &str| !surfaces.iter().any(|s| s.eq_ignore_ascii_case(n) || s.eq_ignore_ascii_case(&n.replace(' ', "_")));
    (1..).map(|i| format!("Volume Surface {i}")).find(|n| free(n)).unwrap()
}

/// What a volume surface dialog dispatches for its name box and its base
/// and comparison choices: (name, name token, base token, comparison
/// token), the tokens as the typed line carries them (`_` for spaces); or
/// why the command would refuse them (no name, one the line can't carry,
/// one already used, the same surface twice).
pub(super) fn volume_name_tokens(surfaces: &[String], name: &str, base: usize, comp: usize) -> Result<(String, String, String, String), String> {
    // The name as the typed line carries it: words with single spaces.
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err("the surface needs a name".into());
    }
    if name.contains('=') || name.starts_with('#') {
        return Err(format!("'{name}': a surface name can't hold = or start with #"));
    }
    if name.contains('_') {
        return Err(format!("'{name}': the typed line reads _ as a space, so a name with _ can't be given here"));
    }
    // The typed line carries an existing name as one word with _ for
    // its spaces; a real _ is kept, and the caller's read-back decides
    // whether it would find another surface.
    let token = |n: &str| {
        carried_token(n).ok_or_else(|| format!("'{n}': the typed line can't carry this surface's name (single spaces between words; no = or #)"))
    };
    let name_token = name.replace(' ', "_");
    // A name the command would take for one already there (the name, or
    // its token) is refused, as the typed form refuses it.
    if let Some(old) = surfaces.iter().find(|s| s.eq_ignore_ascii_case(&name) || s.eq_ignore_ascii_case(&name_token)) {
        return Err(format!("Surface '{}' already exists; give another name.", old));
    }
    let (base, comp) = (&surfaces[base], &surfaces[comp]);
    if base.eq_ignore_ascii_case(comp) {
        return Err(format!("The base and comparison surfaces are both '{base}'; compare two different surfaces"));
    }
    Ok((name, name_token, token(base)?, token(comp)?))
}

/// Whether the typed line's tokens, read back as the command reads them
/// (`find_named`, so a real `_` reads its own surface), give the name and
/// the surfaces the dialog meant; one that reads another is refused.
pub(super) fn volume_reads_back(surfaces: &[String], name_token: &str, base: usize, comp: usize, parsed: (&str, &str, &str)) -> Result<(), String> {
    let reads = |t: &str| find_named(surfaces, t).map(|i| surfaces[i].as_str());
    if parsed.0 != name_token || reads(parsed.1) != Some(surfaces[base].as_str()) || reads(parsed.2) != Some(surfaces[comp].as_str()) {
        return Err(format!("the typed line would read the names as '{}', '{}' and '{}'", parsed.0, parsed.1, parsed.2));
    }
    Ok(())
}

/// The typed `RD_SURFVOLGRID` arguments, or a message. Shared with
/// [`SurfVolGridDialog`], so its line reads as the typed form does.
struct VolGridArgs {
    /// The new surface's name token: `_` for each space, as typed (the
    /// command reads it back as the name, or as a surface already there).
    name: String,
    base: String,
    comp: String,
    dx: f64,
    dy: f64,
    /// `MAP=`: the cut/fill map from the start (off when not given).
    map: CutFillMap,
    /// `DEPTHLABELS=on`: depth labels from the start.
    depth_labels: bool,
}

/// `args` as `RD_SURFVOLGRID` reads them.
fn volgrid_args(args: &str) -> Result<VolGridArgs, String> {
    let usage = "Usage: RD_SURFVOLGRID <name> BASE=<surface> COMP=<surface> GRID=<dx>[,<dy>] [MAP=on|two|off] [DEPTHLABELS=on|off] (spaces in names as _)";
    let (opts, _, name) = split_args(args);
    if name.is_empty() {
        return Err(usage.into());
    }
    let (mut base, mut comp, mut spacing, mut map, mut depth_labels) = (None, None, None, CutFillMap::Off, false);
    for (k, v) in &opts {
        match k.as_str() {
            "BASE" => base = Some(v.clone()),
            "COMP" => comp = Some(v.clone()),
            "GRID" => {
                let num = |t: &str| t.trim().parse::<f64>().ok().filter(|d| d.is_finite() && *d > 0.0);
                let (dx, dy) = match v.split_once(',') {
                    Some((a, b)) => (num(a), num(b)),
                    None => (num(v), num(v)),
                };
                spacing = Some(dx.zip(dy).ok_or_else(|| format!("GRID={v}: needs a positive spacing, or two as dx,dy"))?);
            }
            "MAP" => map = CutFillMap::parse(v)?,
            "DEPTHLABELS" => depth_labels = parse_depth_labels(v)?,
            _ => return Err(format!("Unknown option '{k}' (BASE, COMP, GRID, MAP, DEPTHLABELS). {usage}")),
        }
    }
    let (Some(base), Some(comp), Some((dx, dy))) = (base, comp, spacing) else {
        return Err(usage.into());
    };
    Ok(VolGridArgs { name, base, comp, dx, dy, map, depth_labels })
}

/// `RD_SURFVOLGRID <name> BASE=<surface> COMP=<surface> GRID=<dx>[,<dy>]`:
/// a new stored grid volume surface (Civil 3D's grid volume surface):
/// a node at the centre of each grid cell where both surfaces exist, its
/// elevation the comparison's minus the base's (cut below zero, fill
/// above). The volume comes from the nodes, as RD_SURFVOLUME GRID= gives
/// it. RD_SURFREBUILD samples the two surfaces again. Spaces in names as `_`.
/// Bare, with two surfaces, [`SurfVolGridDialog`] asks for them; with fewer
/// it says so.
pub fn surf_volgrid(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match SurfVolGridDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' needs two surfaces for a grid volume. Make them with RD_SURFCREATE.", p.name)),
            };
        }
        let a = volgrid_args(args)?;
        let p = project::current(host)?;
        let surfaces = p.surfaces();
        let names: Vec<&str> = surfaces.iter().map(|s| s.name.as_str()).collect();
        // A new surface's name: the same only in the same spelling (any
        // case); a typed `_` stands for a space unless a surface has that
        // name already.
        let name = if find_stored(&names, &a.name).is_some() { a.name.clone() } else { a.name.replace('_', " ") };
        if let Some(i) = find_stored(&names, &name) {
            return Err(format!("Surface '{}' already exists; give another name.", surfaces[i].name));
        }
        let list = || names.join(", ");
        let source = |n: &str| find_named(&names, n).map(|i| &surfaces[i]).ok_or_else(|| format!("No surface named '{n}' in project '{}' (surfaces: {})", p.name, list()));
        let (b, c) = (source(&a.base)?, source(&a.comp)?);
        let def = Definition::grid_volume(&name, &b.name, &c.name, &b.tin, &c.tin, a.dx, a.dy).map_err(|e| e.to_string())?;
        let Definition::GridVolume { grid, .. } = &def else { unreachable!() };
        let (ncols, nrows, nodes, volume) = (grid.ncols, grid.nrows, grid.data_count(), cut_fill_text(grid, false));
        let (mut s, _, _) = SurfaceData::build(&name, def, &Default::default()).map_err(|e| format!("'{}' → '{}': {e}", b.name, c.name))?;
        apply_map(&mut s.style, a.map, a.depth_labels);
        host.push_undo(&undo_cmd("RD_SURFVOLGRID"));
        p.save_surface(&s)?;
        draw_surface(host, &p, &s);
        host.bump_geometry();
        host.set_dirty();
        let (lo, hi) = s.tin.z_range();
        host.push_info(&format!(
            "Civil-OCS: grid volume surface '{name}' ('{}' → '{}'), {ncols} × {nrows} nodes at {}, {nodes} with both surfaces: {volume}; depth {lo:.3} to {hi:.3}{}.",
            b.name,
            c.name,
            if a.dx == a.dy { format!("{} m", a.dx) } else { format!("{} × {} m", a.dx, a.dy) },
            map_note(&name, a.map, a.depth_labels),
        ));
        Ok(())
    });
}

/// The bare `RD_SURFVOLGRID` dialog: the new surface's name (the next free
/// `Volume Surface n`), the base and comparison surfaces, the GRID
/// spacing, the cut/fill map to show (shaded ranges by default) and
/// whether to add depth labels (off). OK checks the values as the typed
/// form would and dispatches it; a refusal reopens the dialog with the
/// message and the values as given. Cancel changes nothing.
struct SurfVolGridDialog {
    surfaces: Vec<String>,
    name: String,
    base: usize,
    comp: usize,
    grid: String,
    map: CutFillMap,
    depth_labels: bool,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl SurfVolGridDialog {
    fn new(surfaces: Vec<String>) -> Self {
        let name = next_volume_name(&surfaces);
        let comp = usize::from(surfaces.len() > 1);
        Self { surfaces, name, base: 0, comp, grid: String::new(), map: CutFillMap::Ranges, depth_labels: false, error: None, closed: false }
    }

    /// `None` with fewer than two surfaces.
    fn from_project(p: &Project) -> Option<Self> {
        let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        (surfaces.len() >= 2).then(|| Self::new(surfaces))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Grid Volume Surface").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not created: {e}"), align_h: None });
        }
        let d = d
            .with_control(DialogControl::InfoText {
                text: "A new surface of the comparison's elevations over the base's, sampled at the centre of each grid cell. The cut/fill map shades depth ranges (cut in reds, fill in blues) or uses two plain colours.".into(),
                align_h: None,
            })
            .with_control(DialogControl::Text { id: "name".into(), label: "New surface name:".into(), default: self.name.clone() })
            .with_control(DialogControl::Choice { id: "base".into(), label: "Base surface:".into(), options: self.surfaces.clone(), default_index: self.base })
            .with_control(DialogControl::Choice { id: "comp".into(), label: "Comparison surface:".into(), options: self.surfaces.clone(), default_index: self.comp })
            .with_control(DialogControl::Text { id: "grid".into(), label: "Grid cell (m: one number for square cells, or dx,dy):".into(), default: self.grid.clone() });
        map_controls(d, self.map, self.depth_labels).submit_label("Create")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("GRID", "Grid cell"), ("BASE", "Base surface"), ("COMP", "Comparison surface")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let choice = |id: &str, n: usize, was: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => *index,
            _ => was,
        };
        self.base = choice("base", self.surfaces.len(), self.base);
        self.comp = choice("comp", self.surfaces.len(), self.comp);
        if let Some(DialogValue::Text(t)) = values.get("name") {
            self.name = t.trim().to_owned();
        }
        if let Some(DialogValue::Text(t)) = values.get("grid") {
            self.grid = t.trim().to_owned();
        }
        (self.map, self.depth_labels) = take_map(values, (self.map, self.depth_labels));
        let (_, name_token, base_token, comp_token) = volume_name_tokens(&self.surfaces, &self.name, self.base, self.comp)?;
        // The typed form's own checks, on the line OK would dispatch.
        let args = format!(
            "{name_token} BASE={base_token} COMP={comp_token} GRID={} MAP={} DEPTHLABELS={}",
            self.grid.split_whitespace().collect::<String>(),
            self.map.token(),
            if self.depth_labels { "on" } else { "off" }
        );
        let parsed = volgrid_args(&args)?;
        // As RD_SURFVOLGRID resolves them: find_named, so a real _ reads
        // its own surface; one that reads another is refused.
        volume_reads_back(&self.surfaces, &name_token, self.base, self.comp, (&parsed.name, &parsed.base, &parsed.comp))?;
        Ok(format!("RD_SURFVOLGRID {args}"))
    }
}

impl InteractiveCommand for SurfVolGridDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SURFVOLGRID  {e}. Fix the values:"),
            None => "RD_SURFVOLGRID  Grid volume surface:".into(),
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

/// A DEM file's text: UTF-8, or else Latin-1 (ISO 8859-1, where every
/// byte is a character, so nothing is refused or dropped). The grid's
/// keywords and numbers are ASCII in both, so only a stray header or
/// comment character differs.
fn dem_text(bytes: Vec<u8>) -> (String, bool) {
    match String::from_utf8(bytes) {
        Ok(t) => (t, false),
        Err(e) => (e.into_bytes().into_iter().map(char::from).collect(), true),
    }
}

/// Read a DEM file for `RD_SURFDEM` and `RD_SURFGRID` ([`dem_text`]),
/// saying so on the command line when it was read as Latin-1.
fn read_dem_text(host: &mut dyn HostApi, path: &str) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Cannot read {path}: {e}"))?;
    let (text, latin1) = dem_text(bytes);
    if latin1 {
        host.push_output(&format!("  {path}: not UTF-8 text; read as Latin-1 (ISO 8859-1)."));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file that is not UTF-8 is read as Latin-1, not refused: the grid
    /// comes out the same as from the UTF-8 file.
    #[test]
    fn dem_text_falls_back_to_latin1() {
        let grid = "ncols 2\nnrows 2\nxllcorner 0\nyllcorner 0\ncellsize 10\nNODATA_value -9999\n1 2\n3 4\n";
        let (t, latin1) = dem_text(grid.as_bytes().to_vec());
        assert!(!latin1);
        assert_eq!(t, grid);
        // "Höhe" in a trailing line, as Latin-1 (0xF6) and as UTF-8.
        let mut bytes = grid.as_bytes().to_vec();
        bytes.extend_from_slice(b"H\xF6he\n");
        assert!(String::from_utf8(bytes.clone()).is_err());
        let (t, latin1) = dem_text(bytes);
        assert!(latin1);
        assert_eq!(t, format!("{grid}H\u{f6}he\n"));
        let (t8, latin1) = dem_text(format!("{grid}H\u{f6}he\n").into_bytes());
        assert!(!latin1);
        assert_eq!(t8, t);
        // The numbers are read the same from a Latin-1 header comment.
        let mut bytes = b"ncols 2\nnrows 2\nxllcorner 0\nyllcorner 0\ncellsize 10\n".to_vec();
        bytes.extend_from_slice(b"1 2\n3 4\n");
        let plain = parse_ascii_grid(&dem_text(bytes.clone()).0, 1).unwrap();
        assert_eq!(plain.points.len(), 4);
    }

    const F: &str = "/home/me/Open Cad/site dem.asc";

    fn args(s: &str) -> Result<DemArgs, String> {
        dem_args(s, &|p| p == F || p == "eg.asc")
    }

    fn want(surface: &str, path: Option<&str>, step: usize, hex: Option<&str>) -> Result<DemArgs, String> {
        Ok(DemArgs { surface: surface.into(), path: path.map(Into::into), step, hex: hex.map(Into::into) })
    }

    #[test]
    fn paths_with_spaces_bare_or_after_file() {
        // The button: the path alone.
        assert_eq!(args(F), want("", Some(F), 1, None));
        // A surface named before a bare path; options after it.
        assert_eq!(args(&format!("Existing Ground {F} STEP=3")), want("Existing Ground", Some(F), 3, None));
        // FILE= takes the rest up to the next option, file or not.
        assert_eq!(args("EG FILE=/x/my dem.asc step=2"), want("EG", Some("/x/my dem.asc"), 2, None));
        assert_eq!(args("EG FILE= eg.asc"), want("EG", Some("eg.asc"), 1, None));
        // The surface pick's re-dispatch.
        assert_eq!(args(&format!("STEP=2 FILE={F} #1A2")), want("", Some(F), 2, Some("1A2")));
        // No file: the words are the surface (the command then says so).
        assert_eq!(args("EG"), want("EG", None, 1, None));
        assert_eq!(args(""), want("", None, 1, None));
    }

    #[test]
    fn bad_options() {
        assert!(args("EG FILE=").unwrap_err().contains("needs a path"));
        assert!(args("FILE=a FILE=b").unwrap_err().contains("twice"));
        assert!(args("FILE=a.asc STEP=2 EG").unwrap_err().contains("'EG' after the path"));
        // An option inside a bare path splits it: no file.
        assert_eq!(args("/home/me/Open STEP=2 Cad/site dem.asc"), want("/home/me/Open Cad/site dem.asc", None, 2, None));
        for s in ["STEP=0", "STEP=x", "STEP=1.5"] {
            assert!(args(&format!("{F} {s}")).unwrap_err().contains("whole number"), "{s}");
        }
    }

    /// A surface over the square 0–100 at elevation `z`, made from a TIN.
    fn flat(name: &str, z: f64) -> SurfaceData {
        use civil_engine::{surface::Tin, Point};
        let pts: Vec<_> = [(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (100.0, 100.0), (40.0, 60.0)].iter().map(|&(n, e)| (Point::new(n, e), z)).collect();
        let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
        SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
    }

    fn volume(p: &Project, name: &str, base: &str, comp: &str) -> SurfaceData {
        let all = p.surfaces();
        let tin = |n: &str| all.iter().find(|s| s.name == n).unwrap().tin.clone();
        let def = Definition::grid_volume(name, base, comp, &tin(base), &tin(comp), 10.0, 10.0).unwrap();
        SurfaceData::build(name, def, &Default::default()).unwrap().0
    }

    fn nodes(d: &Definition) -> Vec<f64> {
        let Definition::GridVolume { grid, .. } = d else { panic!("{d:?}") };
        grid.z.iter().flatten().copied().collect()
    }

    #[test]
    fn rebuild_puts_volumes_after_their_sources() {
        let p = crate::project::tests::temp_project("volorder");
        for s in [flat("EG", 10.0), flat("FG", 12.0)] {
            p.save_surface(&s).unwrap();
        }
        // "A_vol" sorts before its sources; "0 deeper" samples A_vol itself.
        p.save_surface(&volume(&p, "A_vol", "EG", "FG")).unwrap();
        p.save_surface(&flat("Z0", 0.0)).unwrap();
        p.save_surface(&volume(&p, "0 deeper", "Z0", "A_vol")).unwrap();
        let order: Vec<String> = rebuild_order(p.surfaces()).into_iter().map(|s| s.name).collect();
        assert_eq!(order, ["EG", "FG", "Z0", "A_vol", "0 deeper"]);
        // FG raised and saved (as the run rebuilds it before A_vol): A_vol samples the new FG.
        p.save_surface(&flat("FG", 15.0)).unwrap();
        let a = p.surface("A_vol").unwrap();
        assert!(nodes(&a.definition).iter().all(|z| (z - 2.0).abs() < 1e-9));
        let d = resample_saved(&p, &a).unwrap();
        assert!(nodes(&d).iter().all(|z| (z - 5.0).abs() < 1e-9));
        // Any other surface comes back as is.
        assert_eq!(resample_saved(&p, &p.surface("EG").unwrap()).unwrap(), Definition::Tin);
    }

    #[test]
    fn a_volume_that_cant_sample_is_reported_not_fatal() {
        let p = crate::project::tests::temp_project("volgone");
        for s in [flat("EG", 10.0), flat("FG", 12.0), flat("Old", 11.0)] {
            p.save_surface(&s).unwrap();
        }
        p.save_surface(&volume(&p, "V1", "EG", "FG")).unwrap();
        p.save_surface(&volume(&p, "V2", "EG", "Old")).unwrap();
        std::fs::remove_file(p.dir.join("surface").join("Old.json")).unwrap();
        // RD_SURFREBUILD prints the error line for V2 and still rebuilds V1.
        let got: Vec<_> = rebuild_order(p.surfaces()).iter().map(|s| (s.name.clone(), resample_saved(&p, s))).collect();
        let (v1, v2) = (&got[2], &got[3]);
        assert_eq!((v1.0.as_str(), v2.0.as_str()), ("V1", "V2"));
        assert!(nodes(v1.1.as_ref().unwrap()).iter().all(|z| (z - 2.0).abs() < 1e-9));
        let e = v2.1.as_ref().unwrap_err();
        assert!(e.starts_with("V2: not sampled: ") && e.contains("'Old', the comparison of volume surface 'V2', is gone"), "{e}");
    }

    #[test]
    fn cut_fill_says_when_before_boundaries_and_edits() {
        let p = crate::project::tests::temp_project("volnote");
        p.save_surface(&flat("EG", 10.0)).unwrap();
        p.save_surface(&flat("FG", 12.0)).unwrap();
        let Definition::GridVolume { grid, .. } = volume(&p, "V", "EG", "FG").definition else { panic!() };
        assert!(!cut_fill_text(&grid, false).contains("before"));
        assert!(cut_fill_text(&grid, true).ends_with("(from the grid before its boundaries and edits)"));
    }

    #[test]
    fn pick_re_dispatch_reads_back() {
        let mut c = PickSurface { command: "RD_SURFDEM", args: format!("STEP=4 FILE={F}") };
        let CommandStep::Dispatch(line) = c.on_object_pick(Handle::from(0x2Bu64), [0.0; 3]) else { panic!() };
        let rest = line.strip_prefix("RD_SURFDEM ").unwrap();
        assert_eq!(args(rest), want("", Some(F), 4, Some("2B")));
    }

    fn import_dialog(names: &[&str]) -> ImportDialog {
        dem_import_dialog(names.iter().map(|&s| s.to_string()).collect())
    }

    fn import_controls(d: &ImportDialog) -> Vec<DialogControl> {
        d.modal_dialog().expect("the dialog is open").rows.iter().flat_map(|r| r.controls.clone()).collect()
    }

    /// The target dropdown's label, options and choice.
    fn import_options(d: &ImportDialog) -> Option<(String, Vec<String>, usize)> {
        import_controls(d).into_iter().find_map(|c| match c {
            DialogControl::Choice { id, label, options, default_index } if id == "target" => Some((label, options, default_index)),
            _ => None,
        })
    }

    fn import_submit(d: &mut ImportDialog, file: &str, target: Option<usize>) -> CommandStep {
        let mut values = std::collections::HashMap::from([("file".to_string(), DialogValue::FilePath(file.into()))]);
        if let Some(i) = target {
            let (_, options, _) = import_options(d).expect("a target dropdown");
            values.insert("target".to_string(), DialogValue::Choice { index: i, text: options[i].clone() });
        }
        d.on_dialog_response(DialogResponse::Submitted(values))
    }

    fn import_dispatched(step: CommandStep) -> String {
        match step {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a Dispatch, got {other:?}"),
        }
    }

    /// The bare DEM import asks which surface when there are several, and
    /// its line names it: no drawing pick follows the Dispatch (its Enter
    /// would cancel the pick).
    #[test]
    fn dem_import_dialog_asks_the_surface() {
        let mut d = import_dialog(&["EG", "Finished Grade"]);
        let (label, options, index) = import_options(&d).unwrap();
        assert_eq!(label, "Surface:");
        assert_eq!(options, ["EG".to_string(), "Finished Grade".to_string()]);
        assert_eq!(index, 0);
        let line = import_dispatched(import_submit(&mut d, F, Some(1)));
        assert_eq!(line, format!("RD_SURFDEM Finished_Grade FILE={F}"));
        // The typed parser reads back the chosen surface and the file.
        let a = args(line.strip_prefix("RD_SURFDEM ").unwrap()).unwrap();
        assert_eq!((a.surface.as_str(), a.path.as_deref(), a.hex.as_deref()), ("Finished_Grade", Some(F), None));
        assert_eq!(find_named(&["EG".to_string(), "Finished Grade".to_string()], &a.surface), Some(1));
        assert!(d.modal_dialog().is_none());
    }

    /// One surface (or none) is found by the command itself: no dropdown,
    /// and the line carries the file alone.
    #[test]
    fn dem_import_dialog_asks_nothing_with_one_surface() {
        for names in [&["EG"][..], &[][..]] {
            let mut d = import_dialog(names);
            assert!(import_options(&d).is_none(), "{names:?}");
            assert_eq!(import_dispatched(import_submit(&mut d, F, None)), format!("RD_SURFDEM FILE={F}"));
        }
    }

    /// A path or name the typed line can't carry keeps the dialog open with
    /// what was submitted.
    #[test]
    fn dem_import_dialog_refuses_what_the_line_cannot_carry() {
        // A " STEP=" inside the path would be read as the STEP option.
        let mut d = import_dialog(&["EG", "Finished Grade"]);
        let bad = "/home/me/Open STEP=2 Cad/site dem.asc";
        assert!(matches!(import_submit(&mut d, bad, Some(1)), CommandStep::NeedPoint));
        let controls = import_controls(&d);
        assert!(controls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.contains("can't carry"))));
        assert!(controls.iter().any(|c| matches!(c, DialogControl::FilePicker { default_path, .. } if default_path == bad)));
        assert_eq!(import_options(&d).map(|(_, _, i)| i), Some(1), "the choice is kept");
        // The good path dispatches, still naming the surface.
        let line = import_dispatched(import_submit(&mut d, F, None));
        assert_eq!(line, format!("RD_SURFDEM Finished_Grade FILE={F}"));
        // Two spellings the line would read as the other surface: refused.
        let mut d = import_dialog(&["Old Ground", "Old_Ground"]);
        assert!(matches!(import_submit(&mut d, F, Some(0)), CommandStep::NeedPoint));
        let text = import_controls(&d).into_iter().find_map(|c| match c {
            DialogControl::InfoText { text, .. } => Some(text),
            _ => None,
        });
        assert!(text.unwrap().contains("would read the surface as 'Old_Ground'"));
    }

    /// The bare grid import reads its line back too (same parser, no name).
    #[test]
    fn grid_import_dialog_reads_the_line_back() {
        let mut d = grid_import_dialog();
        assert!(import_options(&d).is_none());
        assert_eq!(import_dispatched(import_submit(&mut d, F, None)), format!("RD_SURFGRID FILE={F}"));
        let mut d = grid_import_dialog();
        assert!(matches!(import_submit(&mut d, "/x/Open STEP=2/site.asc", None), CommandStep::NeedPoint));
    }

    fn volgrid_dialog() -> SurfVolGridDialog {
        SurfVolGridDialog::new(vec!["EG".into(), "Finished Grade".into()])
    }

    fn volgrid_submit(d: &mut SurfVolGridDialog, name: &str, base: usize, comp: usize, grid: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("name".to_string(), DialogValue::Text(name.into())),
            ("base".to_string(), DialogValue::Choice { index: base, text: d.surfaces[base].clone() }),
            ("comp".to_string(), DialogValue::Choice { index: comp, text: d.surfaces[comp].clone() }),
            ("grid".to_string(), DialogValue::Text(grid.into())),
            ("map".to_string(), DialogValue::Choice { index: 1, text: CutFillMap::CHOICES[1].into() }),
            ("depthlabels".to_string(), DialogValue::Bool(false)),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn volgrid_line(d: &mut SurfVolGridDialog, name: &str, base: usize, comp: usize, grid: &str) -> String {
        match volgrid_submit(d, name, base, comp, grid) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The dialog opens on the next free name, the first two surfaces and a
    /// blank GRID, and only with two surfaces.
    #[test]
    fn surf_volgrid_dialog_fill() {
        let d = volgrid_dialog();
        assert_eq!((d.name.as_str(), d.base, d.comp, d.grid.as_str()), ("Volume Surface 1", 0, 1, ""));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Grid Volume Surface", "Create"));
        // Names already taken, as spaces and as the typed `_` token, are skipped.
        let d = SurfVolGridDialog::new(vec!["Volume Surface 1".into(), "Volume_Surface_2".into(), "EG".into()]);
        assert_eq!(d.name, "Volume Surface 3");
        // Fewer than two surfaces: no dialog.
        assert!(SurfVolGridDialog::from_project(&crate::project::tests::temp_project("volgridfill")).is_none());
    }

    /// OK dispatches the typed form for the values shown, with one or two
    /// spacings; the typed parser reads back exactly those.
    #[test]
    fn surf_volgrid_dialog_ok() {
        let mut d = volgrid_dialog();
        let line = volgrid_line(&mut d, "Volume Surface 1", 0, 1, "10");
        assert_eq!(line, "RD_SURFVOLGRID Volume_Surface_1 BASE=EG COMP=Finished_Grade GRID=10 MAP=on DEPTHLABELS=off");
        let a = volgrid_args(line.strip_prefix("RD_SURFVOLGRID ").unwrap()).unwrap();
        assert_eq!((a.name.as_str(), a.base.as_str(), a.comp.as_str(), a.dx, a.dy), ("Volume_Surface_1", "EG", "Finished_Grade", 10.0, 10.0));
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));

        // Two spacings, around spaces, from the second surface to the first.
        let mut d = volgrid_dialog();
        let line = volgrid_line(&mut d, "Volume Surface 1", 1, 0, " 5, 2.5 ");
        assert_eq!(line, "RD_SURFVOLGRID Volume_Surface_1 BASE=Finished_Grade COMP=EG GRID=5,2.5 MAP=on DEPTHLABELS=off");
        let a = volgrid_args(line.strip_prefix("RD_SURFVOLGRID ").unwrap()).unwrap();
        assert_eq!((a.base.as_str(), a.comp.as_str(), a.dx, a.dy), ("Finished_Grade", "EG", 5.0, 2.5));
        // A name given with odd spacing is carried as words with one space.
        let mut d = volgrid_dialog();
        let line = volgrid_line(&mut d, "  New   Grade ", 0, 1, "10");
        assert_eq!(line, "RD_SURFVOLGRID New_Grade BASE=EG COMP=Finished_Grade GRID=10 MAP=on DEPTHLABELS=off");
    }

    /// Names with spaces round-trip through the typed form's `_` token; a
    /// source really named with `_` goes as it is; a new name already used,
    /// or one whose token names one there, is refused.
    #[test]
    fn surf_volgrid_dialog_names() {
        let p = crate::project::tests::temp_project("volgridnames");
        for s in [flat("EG", 10.0), flat("Finished Grade", 12.0), flat("old_ground", 11.0)] {
            p.save_surface(&s).unwrap();
        }
        let mut d = SurfVolGridDialog::from_project(&p).expect("surfaces");
        assert_eq!(d.surfaces, ["EG", "Finished Grade", "old_ground"]);
        let i = d.surfaces.iter().position(|s| s == "Finished Grade").unwrap();
        let line = volgrid_line(&mut d, "New Volume", 0, i, "10");
        assert_eq!(line, "RD_SURFVOLGRID New_Volume BASE=EG COMP=Finished_Grade GRID=10 MAP=on DEPTHLABELS=off");
        let a = volgrid_args(line.strip_prefix("RD_SURFVOLGRID ").unwrap()).unwrap();
        // The command's lookup: the token as itself, else with _ read as a space.
        let find = |n: &str| {
            let spaced = n.replace('_', " ");
            d.surfaces.iter().find(|s| s.eq_ignore_ascii_case(n)).or_else(|| d.surfaces.iter().find(|s| s.eq_ignore_ascii_case(&spaced))).cloned()
        };
        assert_eq!((find(&a.base).as_deref(), find(&a.comp).as_deref()), (Some("EG"), Some("Finished Grade")));
        assert_eq!(a.name.replace('_', " "), "New Volume");

        // A source really named old_ground goes as it is: find_named reads
        // the literal spelling back to it.
        let mut d = SurfVolGridDialog::from_project(&p).unwrap();
        let i = d.surfaces.iter().position(|s| s == "old_ground").unwrap();
        assert_eq!(volgrid_line(&mut d, "V", 0, i, "10"), "RD_SURFVOLGRID V BASE=EG COMP=old_ground GRID=10 MAP=on DEPTHLABELS=off");
        // Beside Old Ground, each finds its own where it can: Old_Ground is
        // the literal spelling, while Old Ground's token would find
        // Old_Ground, so it is refused.
        let both = crate::project::tests::temp_project("volgridboth");
        for s in [flat("EG", 10.0), flat("Old Ground", 10.0), flat("Old_Ground", 11.0)] {
            both.save_surface(&s).unwrap();
        }
        let mut d = SurfVolGridDialog::from_project(&both).unwrap();
        let underscore = d.surfaces.iter().position(|s| s == "Old_Ground").unwrap();
        assert_eq!(volgrid_line(&mut d, "V", 0, underscore, "10"), "RD_SURFVOLGRID V BASE=EG COMP=Old_Ground GRID=10 MAP=on DEPTHLABELS=off");
        let mut d = SurfVolGridDialog::from_project(&both).unwrap();
        let spaced = d.surfaces.iter().position(|s| s == "Old Ground").unwrap();
        assert!(matches!(volgrid_submit(&mut d, "V", 0, spaced, "10"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("would read the names"), "{:?}", d.error);
        let _ = std::fs::remove_dir_all(&both.dir);
        // A new name with a literal _ would be read back as spaces.
        let mut d = SurfVolGridDialog::from_project(&p).unwrap();
        assert!(matches!(volgrid_submit(&mut d, "Vol_1", 0, 1, "10"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("reads _ as a space"), "{:?}", d.error);
        // A name already there, whatever its case.
        let mut d = SurfVolGridDialog::from_project(&p).unwrap();
        assert!(matches!(volgrid_submit(&mut d, "finished grade", 0, 1, "10"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("Surface 'Finished Grade' already exists"), "{:?}", d.error);
        // Even when only its `_` token names one there.
        let mut d = SurfVolGridDialog::from_project(&p).unwrap();
        assert!(matches!(volgrid_submit(&mut d, "old ground", 0, 1, "10"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("Surface 'old_ground' already exists"), "{:?}", d.error);
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn surf_volgrid_dialog_bad_and_cancel() {
        // The same surface twice: the engine's message.
        let mut d = volgrid_dialog();
        assert!(matches!(volgrid_submit(&mut d, "V", 0, 0, "10"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("both 'EG'"), "{:?}", d.error);
        assert_eq!((d.name.as_str(), d.base, d.comp, d.grid.as_str()), ("V", 0, 0, "10"), "kept");
        let def = d.modal_dialog().unwrap();
        assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not created:"))));
        // Bad GRID: blank, not a number, zero, negative, or a bad second number.
        for (g, want) in [
            ("", "Grid cell: needs a positive spacing"),
            ("abc", "Grid cell 'abc'"),
            ("0", "Grid cell '0'"),
            ("-5", "Grid cell '-5'"),
            ("10,abc", "Grid cell '10,abc'"),
            ("10,0", "Grid cell '10,0'"),
        ] {
            let mut d = volgrid_dialog();
            assert!(matches!(volgrid_submit(&mut d, "V", 0, 1, g), CommandStep::NeedPoint), "{g:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{g:?}: {:?}", d.error);
            assert!(d.modal_dialog().is_some(), "{g:?}: reopened");
            assert_eq!((d.base, d.comp, d.grid.as_str()), (0, 1, g), "{g:?}: kept");
        }
        // Bad names.
        for (n, want) in [("", "needs a name"), ("a=b", "can't hold ="), ("#5", "start with #")] {
            let mut d = volgrid_dialog();
            assert!(matches!(volgrid_submit(&mut d, n, 0, 1, "10"), CommandStep::NeedPoint), "{n:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{n:?}: {:?}", d.error);
        }
        // Cancel: nothing dispatched.
        let mut d = volgrid_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// Bad typed arguments to the DEM and grid commands: refused with a
    /// message, never a panic.
    #[test]
    fn bad_dem_arguments_are_refused() {
        let no_file = |_: &str| false;
        for a in ["FILE=", "STEP=0", "STEP=-1", "STEP=nan", "STEP=inf", "STEP=x", "FILE=a FILE=b", "EG FILE="] {
            assert!(dem_args(a, &no_file).is_err(), "dem_args({a:?})");
        }
        let a = dem_args("EG FILE=C:/my grid.asc STEP=2", &no_file).unwrap();
        assert_eq!((a.surface.as_str(), a.path.as_deref(), a.step), ("EG", Some("C:/my grid.asc"), 2));
        assert!(volgrid_args("V BASE=EG COMP=Top GRID=5").is_ok());
        for a in ["V BASE=EG COMP=Top GRID=5,0", "V BASE=EG COMP=Top GRID=nan", "V BASE=EG COMP=Top GRID=inf", "V BASE=EG GRID=5", "V BASE=EG COMP=Top", "V BASE=EG COMP=Top X=1"] {
            assert!(volgrid_args(a).is_err(), "volgrid_args({a:?})");
        }
        for a in ["", " ", "=", "==", "#", "#zz", "\u{feff}", "é=1", "A=B=C", "--", "\u{0}"] {
            let _ = dem_args(a, &no_file);
            let _ = volgrid_args(a);
        }
    }
}
