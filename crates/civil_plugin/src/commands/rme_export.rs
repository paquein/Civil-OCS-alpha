//! `RD_RMEEXPORT` (Export to RME): the quantities for RME, the Regina
//! Master Estimator (SPEC F5; the file is `docs/rme-exchange-spec.md`).
//!
//! The main lines come **from the corridors** (decisions 9 and 13): every
//! shape, link or point of a subassembly that carries an RME code
//! (`CON-19`, typed in the composer) gives one line per corridor region
//! with every measure it has, from the capture each rebuild keeps
//! (`rme/corridors/<name>.json`), plus the region's cut and fill.
//!
//! The **extras** are loose items no object covers: plain drawing objects
//! measured by layer, closed shapes as area, open ones as length, points
//! and blocks as count. The user types the RME item of each layer once
//! (kept in the project's `rme/layers.json`).
//!
//! The export is written whole to `rme/civil-ocs-estimate.json`, which
//! RME's **Civil 3D / OCS Sync** page loads. Nothing is drawn or changed
//! in the drawing, so there is no undo step, except that a corridor that is
//! out of date is rebuilt and redrawn first (`rebuild_stale`), in one step.

use super::*;
use civil_engine::rme::{self, By, Changes, Export, LayerMap, LayerTotal, Measure, Shape};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// Layer rows on one dialog page: more pages instead of a scroll.
/// Every name is listed at once (user, 2026-11-25: one name per line,
/// no pages; OCS v2026.47 scrolls a tall dialog). The paging code below
/// is inert with a page this long.
const PER_PAGE: usize = usize::MAX;
/// Objects asked from the host in one message (a reply over 64 MiB is lost).
const BATCH: usize = 400;
const NO_ALIGNMENT: &str = "(no stations)";
const BY_LABELS: [&str; 2] = ["Layer (one total per layer)", "Object (one line each, with its stations)"];

/// `RD_RMEEXPORT`: bare, the **Export to RME** dialog. Typed:
/// `SET LAYER=<layer> ITEM=<item>[,<item>…] [MEASURE=area|length|count]`
/// (`ITEM=-` clears), `WRITE [ALIGN=<alignment>|NONE] [BY=LAYER|OBJECT]`,
/// `LIST` and `LAST`.
pub fn rme_export(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let (opts, _, rest) = split_args(args);
        let verb = rest.split_whitespace().next().unwrap_or_default().to_ascii_uppercase();
        match verb.as_str() {
            "" if opts.is_empty() => open_dialog(host, p),
            "SET" => set(host, &p, &opts),
            "WRITE" => write(host, &p, &opts),
            "LIST" => list(host, &p),
            "LAST" => last(host, &p),
            _ => Err("Use RD_RMEEXPORT (the dialog), or RD_RMEEXPORT SET LAYER=<layer> ITEM=<item> [MEASURE=area|length|count] | WRITE [ALIGN=<alignment>|NONE] [BY=LAYER|OBJECT] | LIST | LAST.".into()),
        }
    });
}

/// What was measured: the shapes, how many objects were selected (`None`:
/// the whole drawing) and how many Civil-OCS objects were left out.
struct Measured {
    shapes: Vec<Shape>,
    selected: Option<usize>,
    own: usize,
}

/// The shape a plain drawing object measures as; `None` for kinds that are
/// not measured (text, dimensions, hatches…).
fn shape_of(e: &EntityType) -> Option<Shape> {
    let c = e.common();
    let (layer, h) = (c.layer.as_str(), u64::from(c.handle));
    match e {
        EntityType::Line(l) => Shape::path(layer, h, &[(l.start.x, l.start.y, 0.0), (l.end.x, l.end.y, 0.0)], false),
        EntityType::LwPolyline(l) => Shape::path(layer, h, &l.vertices.iter().map(|v| (v.location.x, v.location.y, v.bulge)).collect::<Vec<_>>(), l.is_closed),
        EntityType::Polyline2D(l) => Shape::path(layer, h, &l.vertices.iter().map(|v| (v.location.x, v.location.y, v.bulge)).collect::<Vec<_>>(), l.is_closed()),
        EntityType::Polyline(l) => Shape::path(layer, h, &l.vertices.iter().map(|v| (v.location.x, v.location.y, 0.0)).collect::<Vec<_>>(), l.is_closed()),
        EntityType::Polyline3D(l) => Shape::path(layer, h, &l.vertices.iter().map(|v| (v.position.x, v.position.y, 0.0)).collect::<Vec<_>>(), l.is_closed()),
        EntityType::Circle(k) => Shape::circle(layer, h, [k.center.x, k.center.y], k.radius),
        EntityType::Arc(a) => Shape::arc(layer, h, [a.center.x, a.center.y], a.radius, a.start_angle, a.end_angle),
        EntityType::Point(q) => Some(Shape::each(layer, h, [q.location.x, q.location.y])),
        EntityType::Insert(i) => Some(Shape::each(layer, h, [i.insert_point.x, i.insert_point.y])),
        _ => None,
    }
}

/// Measure the selected objects, or with none selected every object in the
/// drawing. Objects Civil-OCS drew (its layers, its `CIVIL` tag) are left
/// out: they are project objects, not take-off linework.
fn measure(host: &dyn HostApi) -> Result<Measured, String> {
    let picked = host.selection();
    let selected = (!picked.is_empty()).then_some(picked.len());
    let handles = if picked.is_empty() {
        let mut all = Vec::new();
        host.document_reader().for_each_entity(&mut |e| {
            let own = draw::LAYER_COLORS.iter().any(|(l, _)| l.eq_ignore_ascii_case(e.layer_name));
            if !own && e.kind != ocs_plugin_api::host::ReaderEntityKind::Text {
                all.push(e.handle);
            }
        });
        all
    } else {
        picked
    };
    let (mut shapes, mut own) = (Vec::new(), 0);
    for chunk in handles.chunks(BATCH) {
        for e in host.entities_batch(chunk)?.into_iter().flatten() {
            // The batch carries each entity's XDATA. `Tag::read` is one host
            // request per entity, far too slow for a whole drawing: it is
            // only for the test host, which keeps its records apart.
            if e.common().extended_data.get_record(draw::XDATA_APP).is_some() || (cfg!(test) && Tag::read(host, e.common().handle).is_some()) {
                own += 1;
            } else if let Some(s) = shape_of(&e) {
                shapes.push(s);
            }
        }
    }
    Ok(Measured { shapes, selected, own })
}

/// The drawing's name for the lines' `source`.
fn drawing_name(host: &dyn HostApi) -> String {
    host.document_path(host.tab_id()).and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned())).unwrap_or_else(|| "unsaved drawing".into())
}

/// Where the RME codes are typed, for every "nothing to send" message.
const HOW_TO_CODE: &str = "To send corridor quantities, open the composer (Subassembly tab), select a shape, link or point, type its RME item (CON-19) and save to the project";

fn nothing_to_measure(m: &Measured) -> String {
    match m.selected {
        Some(n) => format!("No corridor element has an RME item yet, and none of the {n} selected objects can be measured. {HOW_TO_CODE}. For loose items, select closed polylines (area), lines or open polylines (length), points or blocks (count)."),
        None => format!("Nothing to send yet: no corridor element has an RME item, and this drawing has nothing to measure. {HOW_TO_CODE}. For loose items, draw closed polylines (area), lines (length) or points and blocks (count) on a layer per item."),
    }
}

/// The lines the corridors give, and what to say about them.
#[derive(Default)]
struct FromCorridors {
    lines: Vec<rme::Line>,
    /// `Main Road: CON-19, SOD-1, EARTHWORK-CUT (6 lines)` per corridor
    /// that sends anything.
    summary: Vec<String>,
    /// A corridor that is out of date, or could not be measured.
    notes: Vec<String>,
}

/// What [`rebuild_stale`] did before an export.
#[derive(Default)]
struct Fresh {
    /// The corridors rebuilt, by name.
    rebuilt: Vec<String>,
    /// Those that did not rebuild, each with why.
    failed: Vec<(String, String)>,
}

/// Whether corridor `c` sends anything to RME: its last capture has lines,
/// or (no capture, or an empty one from before its elements were coded) it
/// measures some now. One that no longer builds counts: the rebuild then
/// says why.
fn coded(p: &Project, c: &civil_engine::corridor::CorridorData) -> bool {
    use civil_engine::rme_corridor::CorridorQuantities;
    if CorridorQuantities::read(&p.dir, &c.name).is_some_and(|q| !q.is_empty()) {
        return true;
    }
    match rebuild_corridor(p, c) {
        Ok(built) => built.rme.is_some_and(|q| !q.is_empty()),
        Err(_) => true,
    }
}

/// An estimate never goes out on old numbers (user, 2026-11-20): before an
/// export, every corridor that is out of date (auto rebuild paused, its own
/// rebuild after save off, or a rebuild that failed) and sends lines to RME
/// is rebuilt, as `RD_REBUILD <corridor>` would, in one undo step. One that
/// still does not build keeps its last numbers, and the export says so.
fn rebuild_stale(host: &mut dyn HostApi, p: &Project) -> Fresh {
    let mut list: Vec<_> = p.corridors().into_iter().filter(|c| civil_engine::corridor_state::read(&p.dir, &c.name).out_of_date.is_some() && coded(p, c)).collect();
    list.sort_by_key(|c| c.name.to_lowercase());
    let mut fresh = Fresh::default();
    if list.is_empty() {
        return fresh;
    }
    host.push_undo(&undo_label("Rebuild corridors for Export to RME", ""));
    let mut sum = civil_engine::update::Summary::default();
    super::rebuild::rebuild_corridors_into(host, p, &list, &mut sum);
    host.bump_geometry();
    host.set_dirty();
    super::rebuild::push_summary(host, &sum);
    for c in list {
        match sum.failed.iter().find(|f| f.kind == civil_engine::update::Kind::Corridor && f.name.eq_ignore_ascii_case(&c.name)) {
            Some(f) => fresh.failed.push((c.name, f.why.clone())),
            None => fresh.rebuilt.push(c.name),
        }
    }
    fresh
}

/// Every corridor's lines from its capture (SPEC F5.2). A corridor with no
/// capture yet (built before captures, or renamed by hand) is measured now
/// and its capture kept; nothing is drawn.
///
/// `fresh` is what [`rebuild_stale`] did for this export (`None`: a
/// preview, which rebuilds nothing). The notes say which corridors were
/// rebuilt first, and name plainly any whose lines are still old numbers.
fn from_corridors(p: &Project, fresh: Option<&Fresh>) -> FromCorridors {
    use civil_engine::rme_corridor::CorridorQuantities;
    let mut out = FromCorridors::default();
    if let Some(f) = fresh.filter(|f| !f.rebuilt.is_empty()) {
        let n = f.rebuilt.len();
        out.notes.push(format!("Rebuilt first ({} out of date): {}.", if n == 1 { "it was" } else { "they were" }, f.rebuilt.join(", ")));
    }
    for c in p.corridors() {
        let failed = fresh.and_then(|f| f.failed.iter().find(|(n, _)| n.eq_ignore_ascii_case(&c.name))).map(|(_, why)| why.as_str());
        let q = match CorridorQuantities::read(&p.dir, &c.name) {
            Some(q) => Some(q),
            None => match rebuild_corridor(p, &c) {
                Ok(built) => {
                    built.save_rme(p);
                    built.rme
                }
                Err(e) => {
                    out.notes.push(format!("Corridor '{}' could not be measured, so it sends nothing: {e}", c.name));
                    None
                }
            },
        };
        let Some(mut q) = q else { continue };
        // The capture names the alignment and the surface as they were at
        // the rebuild; a rename since rebuilt nothing. The lines name them
        // as the project does now.
        q.alignment = c.alignment.clone();
        if let (Some(_), Some(now)) = (&q.surface, &c.surface) {
            q.surface = Some(now.clone());
        }
        let lines = q.lines();
        if lines.is_empty() {
            if let Some(why) = failed {
                out.notes.push(format!("Corridor '{}' could not be rebuilt, so it sends nothing: {why}", c.name));
            }
            continue;
        }
        if let Some(note) = stale_note(p, &c.name, fresh.is_some(), failed) {
            out.notes.push(note);
        }
        let codes: Vec<String> = q.totals().into_iter().map(|t| t.code).collect();
        out.summary.push(format!("{}: {} ({} line{})", c.name, codes.join(", "), lines.len(), if lines.len() == 1 { "" } else { "s" }));
        out.lines.extend(lines);
    }
    out
}

/// `OLD NUMBERS: …`: an export's line for a corridor whose rebuild failed.
fn old_numbers(name: &str, why: &str) -> String {
    format!("OLD NUMBERS: corridor '{name}' is out of date and could not be rebuilt, so its lines are from its last rebuild, not the design as it is now. Why: {why}. Fix it and export again.")
}

/// What to say of corridor `name`'s lines when it is out of date, if it
/// is. In a preview (`exporting` false) they are its last rebuild's and the
/// export will rebuild it. In an export the rebuild was tried and failed
/// (`failed`: why), so the lines are old numbers and that is said plainly.
fn stale_note(p: &Project, name: &str, exporting: bool, failed: Option<&str>) -> Option<String> {
    let reason = civil_engine::corridor_state::read(&p.dir, name).out_of_date?;
    Some(if exporting {
        old_numbers(name, failed.unwrap_or_else(|| reason.trim_start_matches("Rebuild failed: ")))
    } else {
        format!("Corridor '{name}' is out of date: these are its last rebuild's numbers. Export to RME rebuilds it first.")
    })
}

fn open_dialog(host: &mut dyn HostApi, p: Project) -> Result<(), String> {
    let m = measure(host)?;
    // Before the dialog (it has no drawing to edit once it is open): what
    // it shows is then what Export sends.
    let fresh = rebuild_stale(host, &p);
    let corridors = from_corridors(&p, Some(&fresh));
    if m.shapes.is_empty() {
        // No loose items to ask about: the corridors' lines go as they are.
        if corridors.lines.is_empty() {
            return Err(nothing_to_measure(&m));
        }
        return write_now(host, &p, &m, &LayerMap::load(&p.dir), false, &fresh);
    }
    let alignments = p.alignments().into_iter().filter_map(|a| a.name).collect();
    let mut d = RmeDialog::new(Some(p.clone()), drawing_name(host), m, alignments, LayerMap::load(&p.dir));
    d.corridor_lines = corridors.lines.len();
    d.corridors = corridors.summary;
    d.corridor_notes = corridors.notes;
    host.start_interactive(crate::commands::polished(Box::new(d)));
    Ok(())
}

/// A layer as typed: exact (case ignored), else with `_` read as a space.
fn typed_layer(totals: &[LayerTotal], map: &LayerMap, typed: &str) -> String {
    let known = totals.iter().map(|t| t.layer.as_str()).chain(map.layers.iter().map(|l| l.layer.as_str()));
    let spaced = typed.replace('_', " ");
    let mut by_space = None;
    for k in known {
        if k.eq_ignore_ascii_case(typed) {
            return k.to_owned();
        }
        if by_space.is_none() && k.eq_ignore_ascii_case(&spaced) {
            by_space = Some(k.to_owned());
        }
    }
    by_space.unwrap_or_else(|| typed.to_owned())
}

fn set(host: &mut dyn HostApi, p: &Project, opts: &[(String, String)]) -> Result<(), String> {
    let (mut layer, mut item, mut measure_opt) = (None, None, None);
    for (k, v) in opts {
        match k.as_str() {
            "LAYER" => layer = Some(v.clone()),
            "ITEM" => item = Some(v.clone()),
            "MEASURE" => measure_opt = Some(Measure::parse(v).filter(|m| *m != Measure::Volume).ok_or_else(|| format!("MEASURE={v}: use area, length or count"))?),
            _ => return Err(format!("Unknown option {k}= (LAYER, ITEM, MEASURE)")),
        }
    }
    let (Some(layer), Some(item)) = (layer, item) else {
        return Err("Give the layer and its RME item: RD_RMEEXPORT SET LAYER=<layer> ITEM=<item> (ITEM=- clears it).".into());
    };
    let totals = rme::totals(&measure(host)?.shapes);
    let mut map = LayerMap::load(&p.dir);
    let layer = typed_layer(&totals, &map, &layer);
    // Without MEASURE=: whatever the layer holds in this drawing.
    let measures: Vec<Measure> = match measure_opt {
        Some(m) => vec![m],
        None => totals.iter().filter(|t| t.layer.eq_ignore_ascii_case(&layer)).map(|t| t.measure).collect(),
    };
    if measures.is_empty() {
        return Err(format!("Layer '{layer}' has nothing to measure in this drawing; give MEASURE=area, length or count to set it anyway."));
    }
    let element = if item == "-" { String::new() } else { item };
    for m in &measures {
        map.set(&layer, *m, &element);
    }
    map.save(&p.dir)?;
    let what = measures.iter().map(|m| m.word()).collect::<Vec<_>>().join(" and ");
    host.push_info(&match element.as_str() {
        "" => format!("Civil-OCS: layer '{layer}' ({what}) is no longer sent to RME."),
        e => format!("Civil-OCS: layer '{layer}' ({what}) goes to RME as {}.", rme::elements(e).join(", ")),
    });
    next_step(host, &format!("RD_RMEEXPORT WRITE (or {})", ribbon_path("RD_RMEEXPORT")));
    Ok(())
}

fn list(host: &mut dyn HostApi, p: &Project) -> Result<(), String> {
    let m = measure(host)?;
    let corridors = from_corridors(p, None);
    if m.shapes.is_empty() && corridors.lines.is_empty() {
        return Err(nothing_to_measure(&m));
    }
    let map = LayerMap::load(&p.dir);
    if !corridors.lines.is_empty() {
        host.push_info(&format!("Civil-OCS: RME quantities from the corridors ({} line{}):", corridors.lines.len(), if corridors.lines.len() == 1 { "" } else { "s" }));
        for l in &corridors.lines {
            host.push_output(&line_text(l));
        }
    }
    for n in &corridors.notes {
        host.push_output(&format!("  {n}"));
    }
    if m.shapes.is_empty() {
        return Ok(());
    }
    host.push_info(&format!("Civil-OCS: RME take-off of {} ({}):", drawing_name(host), scope_text(&m)));
    for t in rme::totals(&m.shapes) {
        let item = match map.element(&t.layer, t.measure) {
            "" => "not sent".to_owned(),
            e => format!("→ {e}"),
        };
        host.push_output(&format!("  {} · {} · {item}", t.layer, t.text()));
    }
    Ok(())
}

fn scope_text(m: &Measured) -> String {
    match m.selected {
        Some(n) => format!("the {n} selected objects"),
        None => "the whole drawing".into(),
    }
}

/// The export: the corridors' lines, then the extras (`shapes` under
/// `map`). Written, with what changed and what to say about the corridors.
fn export(p: &Project, drawing: &str, shapes: &[Shape], map: &LayerMap, fresh: &Fresh) -> Result<(Export, Changes, std::path::PathBuf, Vec<String>), String> {
    let alignment = match &map.alignment {
        Some(name) => {
            let data = p.alignment_stored(name).map_err(|_| format!("Alignment '{name}' (the stations) is no longer in the project. Choose another in Export to RME, or RD_RMEEXPORT WRITE ALIGN=NONE."))?;
            Some((data.name.clone().unwrap_or_else(|| name.clone()), Alignment::new(&data).map_err(|e| e.to_string())?))
        }
        None => None,
    };
    let corridors = from_corridors(p, Some(fresh));
    let mut lines = corridors.lines;
    lines.extend(rme::drawing_lines(shapes, map, drawing, alignment.as_ref().map(|(n, a)| (n.as_str(), a))));
    if lines.is_empty() {
        let mut why = format!("Nothing to send yet: no corridor element has an RME item, and no layer measured here has one. {HOW_TO_CODE}; for loose items run Export to RME ({}) and type the item beside each layer.", ribbon_group_path("RD_RMEEXPORT"));
        for n in &corridors.notes {
            why.push(' ');
            why.push_str(n);
        }
        return Err(why);
    }
    let new = Export::new(&p.name, &civil_engine::history::now_utc(), lines);
    let changes = Changes::between(Export::read(&p.dir).as_ref(), &new);
    let path = new.write(&p.dir)?;
    Ok((new, changes, path, corridors.notes))
}

/// Measure, write and report, with the saved layer items.
fn write_now(host: &mut dyn HostApi, p: &Project, m: &Measured, map: &LayerMap, save_map: bool, fresh: &Fresh) -> Result<(), String> {
    let old = Export::read(&p.dir);
    let (new, changes, path, notes) = export(p, &drawing_name(host), &m.shapes, map, fresh)?;
    if save_map {
        map.save(&p.dir)?;
    }
    say(host, &new, old.as_ref(), Some(&changes), &path, &notes);
    Ok(())
}

fn write(host: &mut dyn HostApi, p: &Project, opts: &[(String, String)]) -> Result<(), String> {
    let mut map = LayerMap::load(&p.dir);
    for (k, v) in opts {
        match k.as_str() {
            "ALIGN" if v.eq_ignore_ascii_case("NONE") => map.alignment = None,
            "ALIGN" => map.alignment = Some(p.alignment(v)?.name.unwrap_or_else(|| v.replace('_', " "))),
            "BY" => map.by = By::parse(v).ok_or_else(|| format!("BY={v}: use LAYER or OBJECT"))?,
            _ => return Err(format!("Unknown option {k}= (ALIGN, BY)")),
        }
    }
    let m = measure(host)?;
    let fresh = rebuild_stale(host, p);
    write_now(host, p, &m, &map, true, &fresh)
}

/// What the last export holds, what it changed against the one before,
/// and the step that follows in RME.
fn last(host: &mut dyn HostApi, p: &Project) -> Result<(), String> {
    let e = Export::read(&p.dir).ok_or_else(|| format!("Project '{}' has no RME export yet: {}.", p.name, ribbon_path("RD_RMEEXPORT")))?;
    let old = Export::read_previous(&p.dir);
    let changes = old.as_ref().map(|o| Changes::between(Some(o), &e));
    // The notes a dialog export could not print: a corridor still out of
    // date (the export's rebuild of it failed, or it changed since).
    let notes: Vec<String> = p
        .corridors()
        .iter()
        .filter(|c| e.lines.iter().any(|l| l.source.get("corridor").and_then(|v| v.as_str()) == Some(c.name.as_str())))
        .filter_map(|c| {
            let reason = civil_engine::corridor_state::read(&p.dir, &c.name).out_of_date?;
            Some(match reason.strip_prefix("Rebuild failed: ") {
                Some(why) => old_numbers(&c.name, why),
                None => format!("Corridor '{}' has changed since this export ({reason}): export again to rebuild it and send its new numbers.", c.name),
            })
        })
        .collect();
    say(host, &e, old.as_ref(), changes.as_ref(), &rme::export_path(&p.dir), &notes);
    Ok(())
}

/// Lines shown on the command line before `… and n more`.
const SHOWN: usize = 24;

/// One line as the command line lists it: its item, what it carries and
/// where: `CON-19 · 71.50 m³ · 220.00 m · … · Main Road R1 · 0+000.00 to
/// 0+220.00`.
fn line_text(l: &rme::Line) -> String {
    let region = match (l.source.get("corridor").and_then(|v| v.as_str()), l.source.get("region").and_then(|v| v.as_u64())) {
        (Some(c), Some(r)) => format!(" · corridor {c} R{r}"),
        _ => String::new(),
    };
    let stations = match (&l.alignment, l.from, l.to) {
        (Some(_), Some(f), Some(t)) if !region.is_empty() => format!(" · {} to {}", civil_engine::format::format_station(f, 2), civil_engine::format::format_station(t, 2)),
        (Some(a), Some(f), Some(t)) => format!(" · {a} {} to {}", civil_engine::format::format_station(f, 2), civil_engine::format::format_station(t, 2)),
        _ => String::new(),
    };
    format!("  {} · {}{region}{stations}", l.element, l.quantity_text())
}

fn say(host: &mut dyn HostApi, e: &Export, old: Option<&Export>, changes: Option<&Changes>, path: &std::path::Path, notes: &[String]) {
    let n = e.lines.len();
    let first = changes.is_some_and(|c| c.added == n && c.removed == 0);
    let since = match changes {
        Some(_) if first => String::new(),
        Some(c) => format!(" ({} since the last export)", c.text()),
        None => format!(" (exported {})", e.exported),
    };
    host.push_info(&format!("Civil-OCS: {n} RME line{} written{since}: {}", if n == 1 { "" } else { "s" }, path.display()));
    // Every line new is the first export: nothing to mark.
    let old = old.filter(|_| !first);
    for l in e.lines.iter().take(SHOWN) {
        host.push_output(&format!("{}{}", line_text(l), Changes::mark(old, l)));
    }
    if n > SHOWN {
        host.push_output(&format!("  … and {} more.", n - SHOWN));
    }
    for l in Changes::gone(old, e).into_iter().take(SHOWN) {
        host.push_output(&format!("  gone: {} · {}", l.element, l.quantity_text()));
    }
    for note in notes {
        host.push_output(&format!("  {note}"));
    }
    next_step(host, "in RME open Civil 3D / OCS Sync, choose Open CAD Studio, and load this file");
}

/// The **Export to RME** dialog: what was measured, by layer, with a box
/// for each layer's RME item (remembered per project), the alignment the
/// stations come from, and one line per layer or per object. Export writes
/// the choices and the file, then dispatches `RD_RMEEXPORT LAST`, which
/// reports it (the dialog has no command line of its own).
struct RmeDialog {
    p: Option<Project>,
    drawing: String,
    shapes: Vec<Shape>,
    totals: Vec<LayerTotal>,
    selected: Option<usize>,
    own: usize,
    alignments: Vec<String>,
    map: LayerMap,
    /// The first row of the page shown.
    start: usize,
    note: Option<String>,
    closed: bool,
    /// What the corridors send whatever is typed here: how many lines, a
    /// summary per corridor, and notes (one out of date).
    corridor_lines: usize,
    corridors: Vec<String>,
    corridor_notes: Vec<String>,
}

impl RmeDialog {
    fn new(p: Option<Project>, drawing: String, m: Measured, alignments: Vec<String>, mut map: LayerMap) -> Self {
        // A stored alignment that is gone falls back; one alignment is the
        // obvious default.
        if map.alignment.as_ref().is_some_and(|a| !alignments.iter().any(|n| n.eq_ignore_ascii_case(a))) {
            map.alignment = None;
        }
        if map.alignment.is_none() && map.layers.is_empty() && alignments.len() == 1 {
            map.alignment = Some(alignments[0].clone());
        }
        let totals = rme::totals(&m.shapes);
        Self { p, drawing, shapes: m.shapes, totals, selected: m.selected, own: m.own, alignments, map, start: 0, note: None, closed: false, corridor_lines: 0, corridors: Vec::new(), corridor_notes: Vec::new() }
    }

    fn last_page(&self) -> bool {
        self.start.saturating_add(PER_PAGE) >= self.totals.len()
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Export to RME").width(560.0);
        if self.start == 0 {
            let from = if self.corridor_lines == 0 {
                "From the corridors: nothing yet. To send corridor quantities, type an RME item on a shape, link or point in the composer (Subassembly tab).".to_owned()
            } else {
                format!("From the corridors, sent as they are: {}.", self.corridors.join("; "))
            };
            d = d.with_control(DialogControl::InfoText { text: from, align_h: None });
            for n in &self.corridor_notes {
                d = d.with_control(DialogControl::InfoText { text: n.clone(), align_h: None });
            }
        }
        let mut text = match self.selected {
            Some(n) => format!("Extras, for loose items no corridor covers: measured the {n} selected objects of {}.", self.drawing),
            None => format!("Extras, for loose items no corridor covers: measured every object in {} (select objects first to measure only those).", self.drawing),
        };
        if self.own > 0 {
            text.push_str(&format!(" {} Civil-OCS objects were left out.", self.own));
        }
        text.push_str(" Type the RME item beside each layer to send (PAV-9; several with commas); leave the others blank. The items are remembered for this project.");
        if self.totals.len() > PER_PAGE {
            text.push_str(&format!(" Layers {}–{} of {}.", self.start + 1, self.start.saturating_add(PER_PAGE).min(self.totals.len()), self.totals.len()));
        }
        d = d.with_control(DialogControl::InfoText { text, align_h: None });
        if let Some(n) = &self.note {
            d = d.with_control(DialogControl::InfoText { text: n.clone(), align_h: None });
        }
        for (i, t) in self.totals.iter().enumerate().skip(self.start).take(PER_PAGE) {
            d = d.with_control(DialogControl::Text { id: format!("e{i}"), label: format!("{} · {}:", t.layer, t.text()), default: self.map.element(&t.layer, t.measure).to_owned() });
        }
        if self.last_page() {
            let mut options = vec![NO_ALIGNMENT.to_owned()];
            options.extend(self.alignments.iter().cloned());
            let at = self.map.alignment.as_ref().and_then(|a| self.alignments.iter().position(|n| n.eq_ignore_ascii_case(a))).map_or(0, |i| i + 1);
            d = d
                .with_control(DialogControl::Choice { id: "alignment".into(), label: "Stations from alignment:".into(), options, default_index: at })
                .with_control(DialogControl::Choice { id: "by".into(), label: "One line per:".into(), options: BY_LABELS.map(String::from).to_vec(), default_index: if self.map.by == By::Object { 1 } else { 0 } });
        }
        d.submit_label(if self.last_page() { "Export" } else { "Next" })
    }

    /// Write the choices and the export.
    fn finish(&mut self) -> CommandStep {
        if self.corridor_lines == 0 && !self.totals.iter().any(|t| !self.map.element(&t.layer, t.measure).is_empty()) {
            self.start = 0;
            self.note = Some("Nothing to send yet: type an RME item (such as PAV-9) beside at least one layer.".into());
            return CommandStep::NeedPoint;
        }
        let Some(p) = &self.p else {
            self.closed = true;
            return CommandStep::Done;
        };
        // The corridors were rebuilt when the dialog opened.
        match export(p, &self.drawing, &self.shapes, &self.map, &Fresh::default()).and_then(|done| self.map.save(&p.dir).map(|()| done)) {
            Ok(_) => {
                self.closed = true;
                CommandStep::Dispatch("RD_RMEEXPORT LAST".into())
            }
            Err(e) => {
                self.start = 0;
                self.note = Some(format!("Not exported: {e}"));
                CommandStep::NeedPoint
            }
        }
    }
}

impl InteractiveCommand for RmeDialog {
    fn prompt(&self) -> String {
        "RD_RMEEXPORT  Export to RME:".into()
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
        self.note = None;
        let page = self.start..self.start.saturating_add(PER_PAGE).min(self.totals.len());
        for i in page {
            if let Some(DialogValue::Text(text)) = values.get(&format!("e{i}")) {
                let t = &self.totals[i];
                self.map.set(&t.layer, t.measure, text);
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("alignment") {
            self.map.alignment = index.checked_sub(1).and_then(|i| self.alignments.get(i).cloned());
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("by") {
            self.map.by = if *index == 1 { By::Object } else { By::Layer };
        }
        if !self.last_page() {
            self.start = self.start.saturating_add(PER_PAGE);
            return CommandStep::NeedPoint;
        }
        self.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::super::common::testutil::dispatched;
    use super::super::profiles_hunt::{hunt_project, with_config, TestHost};
    use super::*;
    use ocs_plugin_api::host::codec::entities::{Circle, Line, LwPolyline, LwVertex, Text};
    use ocs_plugin_api::host::codec::types::{Vector2, Vector3};

    fn poly(layer: &str, pts: &[(f64, f64)], closed: bool) -> EntityType {
        let mut pl = LwPolyline::new();
        for &(x, y) in pts {
            pl.add_vertex(LwVertex::with_bulge(Vector2::new(x, y), 0.0));
        }
        pl.is_closed = closed;
        pl.common.layer = layer.into();
        EntityType::LwPolyline(pl)
    }

    /// Synthetic take-off linework beside "Main Road" (north from 0,0):
    /// two 20 × 10 asphalt panels, a 60 m curb line, a circle, a label and
    /// one object Civil-OCS drew.
    fn drawing(host: &mut TestHost) {
        host.add_entity(poly("ROAD-ASPH", &[(5.0, 100.0), (25.0, 100.0), (25.0, 110.0), (5.0, 110.0)], true));
        host.add_entity(poly("ROAD-ASPH", &[(5.0, 150.0), (25.0, 150.0), (25.0, 160.0), (5.0, 160.0)], true));
        let mut curb = Line::from_points(Vector3::new(0.0, 100.0, 0.0), Vector3::new(0.0, 160.0, 0.0));
        curb.common.layer = "CURB".into();
        host.add_entity(EntityType::Line(curb));
        let mut mh = Circle::from_center_radius(Vector3::new(3.0, 120.0, 0.0), 1.0);
        mh.common.layer = "MH LIDS".into();
        host.add_entity(EntityType::Circle(mh));
        let mut label = Text::new();
        label.common.layer = "ROAD-ASPH".into();
        host.add_entity(EntityType::Text(label));
        let own = vec![poly(draw::LAYER_ALIGN, &[(0.0, 0.0), (0.0, 400.0)], false), poly("ROAD-ASPH", &[(0.0, 0.0), (9.0, 0.0), (9.0, 9.0)], true), poly("SITE", &[(0.0, 0.0), (9.0, 0.0), (9.0, 9.0)], true)];
        draw::add_tagged(host, own, &Tag::alignment("Main Road"));
    }

    fn submit(d: &mut RmeDialog, values: &[(&str, DialogValue)]) -> CommandStep {
        d.on_dialog_response(DialogResponse::Submitted(values.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect()))
    }

    fn text(s: &str) -> DialogValue {
        DialogValue::Text(s.into())
    }

    fn choice(index: usize) -> DialogValue {
        DialogValue::Choice { index, text: String::new() }
    }

    fn run(p: &Project, host: &mut TestHost, line: &str) {
        with_config(p, || assert!(crate::CivilPlugin::new().dispatch(host, line), "{line} is not dispatched"));
    }

    #[test]
    fn the_dialog_lists_the_layers_and_export_writes_the_file() {
        let p = hunt_project("rme-dialog", 400.0, false, 10.0);
        let mut host = TestHost::new();
        drawing(&mut host);
        run(&p, &mut host, "RD_RMEEXPORT");
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let mut d = host.started.pop().expect("the dialog");
        let def = d.modal_dialog().unwrap();
        assert_eq!(def.title, "Export to RME");
        let controls: Vec<&DialogControl> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let boxes: Vec<(String, String)> = controls.iter().filter_map(|c| match c { DialogControl::Text { label, default, .. } => Some((label.clone(), default.clone())), _ => None }).collect();
        assert_eq!(boxes, [
            ("CURB · 60.00 m · 1 line".to_string(), String::new()),
            ("MH LIDS · 3.14 m² · 1 closed shape".to_string(), String::new()),
            ("ROAD-ASPH · 400.00 m² · 2 closed shapes".to_string(), String::new()),
        ]);
        assert!(matches!(controls[0], DialogControl::InfoText { text, .. } if text.starts_with("From the corridors: nothing yet")), "{:?}", controls[0]);
        assert!(matches!(controls[1], DialogControl::InfoText { text, .. } if text.contains("every object") && text.contains("2 Civil-OCS objects were left out")), "{:?}", controls[1]);
        // One alignment in the project: it is the default for the stations.
        assert!(controls.iter().any(|c| matches!(c, DialogControl::Choice { id, options, default_index, .. } if id == "alignment" && options == &[NO_ALIGNMENT, "Main Road"] && *default_index == 1)));
        assert_eq!(def.submit_label, "Export");

        // Nothing typed: it stays open and says what to do.
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(Default::default())), CommandStep::NeedPoint));
        let def = d.modal_dialog().unwrap();
        assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Nothing to send yet"))));

        let step = d.on_dialog_response(DialogResponse::Submitted([("e0".to_string(), text("CON-1")), ("e2".to_string(), text("PAV-9")), ("alignment".to_string(), choice(1)), ("by".to_string(), choice(0))].into()));
        assert_eq!(dispatched(step), "RD_RMEEXPORT LAST");
        assert!(d.modal_dialog().is_none());
        let e = Export::read(&p.dir).expect("the export");
        assert_eq!(e.project, p.name);
        let got: Vec<(&str, &str, f64, Option<f64>, Option<f64>)> = e.lines.iter().map(|l| (l.element.as_str(), l.unit.as_str(), l.quantity, l.from, l.to)).collect();
        assert_eq!(got, [("CON-1", "m", 60.0, Some(100.0), Some(160.0)), ("PAV-9", "m2", 400.0, Some(100.0), Some(160.0))]);
        assert_eq!(e.lines[1].alignment.as_deref(), Some("Main Road"));

        // LAST reports it and names the next step; the items are remembered.
        run(&p, &mut host, "RD_RMEEXPORT LAST");
        let said = host.infos.join("\n");
        assert!(said.contains("2 RME lines written") && said.contains("civil-ocs-estimate.json"), "{said}");
        assert!(said.contains("PAV-9 · 400.00 m² · Main Road 0+100.00 to 0+160.00"), "{said}");
        assert!(said.contains("Next: in RME open Civil 3D / OCS Sync"), "{said}");
        run(&p, &mut host, "RD_RMEEXPORT");
        let d = host.started.pop().unwrap();
        let def = d.modal_dialog().unwrap();
        assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::Text { id, default, .. } if id == "e2" && default == "PAV-9")));
        assert!(host.undo.is_empty(), "the export changes nothing in the drawing");
    }

    #[test]
    fn the_typed_forms_set_list_and_write() {
        let p = hunt_project("rme-typed", 400.0, false, 10.0);
        let mut host = TestHost::new();
        run(&p, &mut host, "RD_RMEEXPORT");
        assert!(host.errors.last().unwrap().contains("this drawing has nothing to measure"), "{:?}", host.errors);
        run(&p, &mut host, "RD_RMEEXPORT LAST");
        assert!(host.errors.last().unwrap().contains("no RME export yet"), "{:?}", host.errors);
        drawing(&mut host);
        run(&p, &mut host, "RD_RMEEXPORT WRITE");
        assert!(host.errors.last().unwrap().contains("no layer measured here has one"), "{:?}", host.errors);
        let errors = host.errors.len();

        run(&p, &mut host, "RD_RMEEXPORT SET LAYER=road-asph ITEM=PAV-9,REM-2");
        run(&p, &mut host, "RD_RMEEXPORT SET LAYER=MH_LIDS ITEM=WS-40");
        run(&p, &mut host, "RD_RMEEXPORT SET LAYER=CURB ITEM=CON-1 MEASURE=length");
        run(&p, &mut host, "RD_RMEEXPORT SET LAYER=CURB ITEM=-");
        assert_eq!(host.errors.len(), errors, "{:?}", host.errors);
        let map = LayerMap::load(&p.dir);
        assert_eq!(map.layers.iter().map(|l| (l.layer.as_str(), l.measure, l.element.as_str())).collect::<Vec<_>>(), [("MH LIDS", Measure::Area, "WS-40"), ("ROAD-ASPH", Measure::Area, "PAV-9, REM-2")]);

        run(&p, &mut host, "RD_RMEEXPORT LIST");
        let said = host.infos.join("\n");
        assert!(said.contains("ROAD-ASPH · 400.00 m² · 2 closed shapes · → PAV-9, REM-2") && said.contains("CURB · 60.00 m · 1 line · not sent"), "{said}");

        run(&p, &mut host, "RD_RMEEXPORT WRITE ALIGN=Main_Road BY=OBJECT");
        assert_eq!(host.errors.len(), errors, "{:?}", host.errors);
        let e = Export::read(&p.dir).unwrap();
        assert_eq!(e.lines.len(), 5, "the lid, and two panels × two items");
        let panel = e.lines.iter().find(|l| l.element == "PAV-9").unwrap();
        assert_eq!((panel.quantity, panel.from, panel.to), (200.0, Some(100.0), Some(110.0)));
        assert!(host.infos.join("\n").contains("5 RME lines written:"));

        // Back to layers without stations: what changed is said.
        run(&p, &mut host, "RD_RMEEXPORT WRITE ALIGN=NONE BY=LAYER");
        let e = Export::read(&p.dir).unwrap();
        assert_eq!(e.lines.len(), 3);
        assert!(e.lines.iter().all(|l| l.alignment.is_none() && l.from.is_none()));
        assert!(host.infos.join("\n").contains("3 RME lines written (3 new, 5 gone since the last export)"), "{}", host.infos.join("\n"));

        run(&p, &mut host, "RD_RMEEXPORT WRITE ALIGN=Nowhere");
        run(&p, &mut host, "RD_RMEEXPORT BOGUS");
        run(&p, &mut host, "RD_RMEEXPORT SET LAYER=CURB");
        assert_eq!(host.errors.len(), errors + 3, "{:?}", host.errors);
    }

    #[test]
    fn many_layers_are_all_listed_at_once() {
        let shapes: Vec<Shape> = (0..13).map(|i| Shape::each(&format!("L{i:02}"), i, [0.0, 0.0])).collect();
        let mut d = RmeDialog::new(None, "Site".into(), Measured { shapes, selected: Some(13), own: 0 }, vec!["A".into(), "B".into()], LayerMap::default());
        let def = d.modal_dialog().unwrap();
        let count = |def: &DialogDef, f: fn(&DialogControl) -> bool| def.rows.iter().flat_map(|r| r.controls.iter()).filter(|c| f(c)).count();
        // All 13 layers in one list, with the choices and Export (user,
        // 2026-11-25: no "Layers 1–10 of 13" and no Next).
        assert_eq!((count(&def, |c| matches!(c, DialogControl::Text { .. })), count(&def, |c| matches!(c, DialogControl::Choice { .. })), def.submit_label.as_str()), (13, 2, "Export"));
        assert!(matches!(&def.rows[1].controls[0], DialogControl::InfoText { text, .. } if text.contains("the 13 selected objects") && !text.contains(" of 13")));
        // Two alignments: none is assumed.
        assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::Choice { id, default_index, .. } if id == "alignment" && *default_index == 0)));
        submit(&mut d, &[("e3", text("WS-1")), ("e12", text("WS-2")), ("alignment", choice(2)), ("by", choice(1))]);
        assert_eq!(d.map.layers.iter().map(|l| l.element.as_str()).collect::<Vec<_>>(), ["WS-1", "WS-2"]);
        assert_eq!((d.map.alignment.as_deref(), d.map.by), (Some("B"), By::Object));
        assert!(d.closed, "no project in this test: it closes without a file");
        // Cancel closes it.
        let mut d = RmeDialog::new(None, "Site".into(), Measured { shapes: vec![Shape::each("L", 1, [0.0, 0.0])], selected: None, own: 0 }, vec![], LayerMap::default());
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }

    /// A coded road in the project: 3.5 m lanes left and right, pavement
    /// 0.2 m deep (the `Pave` shape: 3.5 x 0.2 = 0.7 m² per metre each
    /// side), on "Main Road" (400 m) with a level profile 1 m above the
    /// flat ground. `shape` is the RME code on the pavement; the lane edge
    /// carries `CURB-1`.
    fn coded_road(p: &Project, shape: &str) {
        use super::super::corridors_hunt::save_assembly;
        save_assembly(p, "Road", 3.5, 0.0, 0.2, None);
        let path = p.dir.join("composer").join("subassemblies").join("Road Lane.json");
        let mut sub = civil_engine::subassembly::Subassembly::load(&path).unwrap();
        sub.shapes[0].rme = vec![shape.to_owned()];
        sub.points.iter_mut().find(|q| q.name == "E").unwrap().rme = vec!["CURB-1".to_owned()];
        sub.save(&path).unwrap();
    }

    #[test]
    fn a_coded_corridor_is_captured_at_the_build_and_exported() {
        use civil_engine::profile::Pvi;
        use civil_engine::rme_corridor::CorridorQuantities;
        let p = hunt_project("rme-corridor", 400.0, false, 10.0);
        super::super::profiles_hunt::save_design(&p, "FG", vec![Pvi::new(0.0, 11.0), Pvi::new(400.0, 11.0)]);
        coded_road(&p, "CON-19");
        let mut host = TestHost::new();
        run(&p, &mut host, "RD_CORRIDOR PROFILE=FG ASSEMBLY=Road SURF=EG FREQ=20 NAME=Main Main Road");
        assert!(host.errors.is_empty(), "{:?}", host.errors);

        // The build kept the capture: per region, each coded element.
        let q = CorridorQuantities::read(&p.dir, "Main").expect("rme/corridors/Main.json");
        assert_eq!(q.regions.len(), 1);
        assert_eq!(q.regions[0].elements.len(), 4, "a shape and a point, left and right");
        // Fill under the datum: 2 x 3.5 x (0.80 + 0.73) / 2 = 5.355 m² x 400 m.
        let w = q.regions[0].earthwork.expect("the daylight surface gives earthwork");
        assert!((w.fill - 2142.0).abs() < 1e-6 && w.cut.abs() < 1e-9, "{w:?}");

        // Civil Properties: the corridor's totals by code.
        let data = crate::panels::selection_data(&p, &Tag::corridor("Main")).expect("the corridor's record");
        let rows = crate::panels::properties_rows(Some(&p.name), Some(&Tag::corridor("Main")), Some(&data));
        let cell = |key: &str| rows.iter().find(|r| r[0] == key).map(|r| r[1].clone()).unwrap_or_else(|| panic!("no row {key}: {rows:?}"));
        assert_eq!(cell("Estimate CON-19"), "560.00 m\u{b3} \u{b7} 2,800.00 m\u{b2} \u{b7} 800.00 m");
        assert_eq!(cell("Estimate CURB-1"), "800.00 m");
        assert_eq!(cell("Estimate EARTHWORK-FILL"), "2,142.00 m\u{b3}");
        // And how they stand against the last Export to RME.
        let export_row = || {
            let data = crate::panels::selection_data(&p, &Tag::corridor("Main")).expect("the corridor's record");
            let rows = crate::panels::properties_rows(Some(&p.name), Some(&Tag::corridor("Main")), Some(&data));
            rows.iter().find(|r| r[0] == "RME export").map(|r| r[1].clone()).unwrap_or_default()
        };
        assert!(export_row().starts_with("not exported yet"), "{}", export_row());

        // Nothing loose in the drawing (the corridor's own linework is not
        // measured): Export writes straight away, no dialog.
        run(&p, &mut host, "RD_RMEEXPORT");
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(host.started.is_empty(), "no dialog when there are no extras to ask about");
        let e = Export::read(&p.dir).expect("the export");
        let got: Vec<(&str, &str, &str, f64)> = e.lines.iter().map(|l| (l.element.as_str(), l.kind.as_str(), l.unit.as_str(), l.quantity)).collect();
        assert_eq!(got, [
            ("CON-19", "corridor-shape", "m3", 280.0),
            ("CURB-1", "corridor-point", "m", 400.0),
            ("CON-19", "corridor-shape", "m3", 280.0),
            ("CURB-1", "corridor-point", "m", 400.0),
            ("EARTHWORK-FILL", "earthwork", "m3", 2142.0),
        ]);
        // One line carries every measure the shape has; RME picks.
        let m = |k: &str| e.lines[0].measures[k].as_f64().unwrap();
        assert_eq!((m("volume_m3"), m("length_m"), m("avg_width_m"), m("plan_area_m2"), m("avg_thickness_m")), (280.0, 400.0, 3.5, 1400.0, 0.2));
        assert_eq!((e.lines[0].alignment.as_deref(), e.lines[0].from, e.lines[0].to), (Some("Main Road"), Some(0.0), Some(400.0)));
        assert_eq!(e.lines[0].source["region"], 1);
        assert_eq!(export_row(), "matches the last export");
        // A rebuild that changes no number is no change for RME.
        run(&p, &mut host, "RD_REBUILD ALL");
        assert_eq!(export_row(), "matches the last export");
        assert_ne!(e.lines[0].uid, e.lines[2].uid, "left and right are lines of their own");
        let said = host.infos.join("\n");
        assert!(said.contains("5 RME lines written:"), "{said}");
        assert!(said.contains("CON-19 \u{b7} 280.00 m\u{b3} \u{b7} 400.00 m \u{b7} 3.50 m wide \u{b7} 1,400.00 m\u{b2} \u{b7} 0.200 m thick \u{b7} corridor Main R1 \u{b7} 0+000.00 to 0+400.00"), "{said}");
        assert!(said.contains("EARTHWORK-FILL \u{b7} 2,142.00 m\u{b3}"), "{said}");
        assert!(!said.contains(" new"), "a first export marks nothing");
        assert!(host.undo.is_empty() || !host.undo.iter().any(|u| u.contains("RMEEXPORT")), "the export changes nothing in the drawing");

        // The designer changes the code; the rebuild refreshes the capture
        // and the next export says what changed, line by line.
        coded_road(&p, "CON-20");
        run(&p, &mut host, "RD_REBUILD ALL");
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        // Civil Properties says the estimate in RME is behind, until the
        // next export.
        assert_eq!(export_row(), "RME out of date: changed since the last export");
        host.infos.clear();
        run(&p, &mut host, "RD_RMEEXPORT WRITE");
        assert_eq!(export_row(), "matches the last export");
        let said = host.infos.join("\n");
        assert!(said.contains("5 RME lines written (2 new, 2 gone since the last export)"), "{said}");
        assert!(said.contains("CON-20 \u{b7} 280.00 m\u{b3}") && said.contains("0+400.00 \u{b7} new"), "{said}");
        assert!(said.contains("gone: CON-19 \u{b7} 280.00 m\u{b3}"), "{said}");
        // LAST tells the same again.
        host.infos.clear();
        run(&p, &mut host, "RD_RMEEXPORT LAST");
        assert!(host.infos.join("\n").contains("(2 new, 2 gone since the last export)"), "{}", host.infos.join("\n"));

        // A loose patch on a layer is an extra: the dialog opens, says what
        // the corridors send, and Export works with no layer item typed.
        host.add_entity(poly("PATCH", &[(50.0, 100.0), (70.0, 100.0), (70.0, 110.0), (50.0, 110.0)], true));
        run(&p, &mut host, "RD_RMEEXPORT");
        let mut d = host.started.pop().expect("the dialog, for the extras");
        let def = d.modal_dialog().unwrap();
        let first = def.rows.iter().flat_map(|r| r.controls.iter()).next().unwrap();
        assert!(matches!(first, DialogControl::InfoText { text, .. } if text == "From the corridors, sent as they are: Main: CON-20, CURB-1, EARTHWORK-FILL (5 lines)."), "{first:?}");
        assert_eq!(dispatched(d.on_dialog_response(DialogResponse::Submitted([("e0".to_string(), text("PAV-9"))].into()))), "RD_RMEEXPORT LAST");
        let e = Export::read(&p.dir).unwrap();
        assert_eq!(e.lines.len(), 6);
        assert_eq!((e.lines[5].element.as_str(), e.lines[5].kind.as_str(), e.lines[5].quantity), ("PAV-9", "drawing", 200.0));

        // A corridor with no capture (built before captures) is measured
        // by the export itself.
        std::fs::remove_file(civil_engine::rme_corridor::path(&p.dir, "Main")).unwrap();
        run(&p, &mut host, "RD_RMEEXPORT LIST");
        assert!(CorridorQuantities::read(&p.dir, "Main").is_some());
        assert!(host.infos.join("\n").contains("RME quantities from the corridors (5 lines)"), "{}", host.infos.join("\n"));
    }

    /// Review F5: the capture holds the alignment's and the surface's names
    /// as they were at the rebuild. A rename rebuilds nothing, so the
    /// export must name them as the project does now, or RME's notes point
    /// at an alignment and a surface that no longer exist.
    #[test]
    fn a_renamed_alignment_or_surface_is_exported_by_its_new_name() {
        use civil_engine::profile::Pvi;
        let p = hunt_project("rme-renamed", 400.0, false, 10.0);
        super::super::profiles_hunt::save_design(&p, "FG", vec![Pvi::new(0.0, 11.0), Pvi::new(400.0, 11.0)]);
        coded_road(&p, "CON-19");
        let mut host = TestHost::new();
        run(&p, &mut host, "RD_CORRIDOR PROFILE=FG ASSEMBLY=Road SURF=EG FREQ=20 NAME=Main Main Road");
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        run(&p, &mut host, "RD_SURFRENAME EG = Ground");
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        p.rename_alignment(&p.alignment("Main Road").unwrap(), "Ring Road").unwrap();
        run(&p, &mut host, "RD_RMEEXPORT WRITE");
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let e = Export::read(&p.dir).expect("the export");
        assert!(!e.lines.is_empty());
        for l in &e.lines {
            assert_eq!(l.alignment.as_deref(), Some("Ring Road"), "{}", l.uid);
        }
        let fill = e.lines.iter().find(|l| l.kind == "earthwork").expect("earthwork");
        assert_eq!(fill.source["surface"], "Ground");
    }

    /// Review F5: a rebuild whose quantities could not be measured must not
    /// leave the capture of the build before it: Export to RME would send
    /// the old design's numbers without a word.
    #[test]
    fn a_rebuild_that_measures_nothing_drops_the_old_capture() {
        use civil_engine::rme_corridor::CorridorQuantities;
        let p = hunt_project("rme-unmeasured", 400.0, false, 10.0);
        let old = CorridorQuantities { version: civil_engine::rme_corridor::VERSION, corridor: "Main".into(), alignment: "Main Road".into(), surface: None, regions: Vec::new() };
        old.save(&p.dir).unwrap();
        assert!(CorridorQuantities::read(&p.dir, "Main").is_some());
        let built = super::super::corridor::Rebuilt { sections: Vec::new(), surfaces: Vec::new(), lines: Vec::new(), rme: None, name: "Main".into() };
        built.save_rme(&p);
        assert!(CorridorQuantities::read(&p.dir, "Main").is_none());
    }

    /// User, 2026-11-20: with auto rebuild paused an out-of-date corridor
    /// is rebuilt before the export, and the export says so. One that does
    /// not rebuild sends its last numbers, named plainly as old.
    #[test]
    fn an_out_of_date_corridor_is_rebuilt_before_the_export() {
        use civil_engine::corridor_state;
        use civil_engine::profile::Pvi;
        let p = hunt_project("rme-stale", 400.0, false, 10.0);
        super::super::profiles_hunt::save_design(&p, "FG", vec![Pvi::new(0.0, 11.0), Pvi::new(400.0, 11.0)]);
        coded_road(&p, "CON-19");
        let mut host = TestHost::new();
        run(&p, &mut host, "RD_CORRIDOR PROFILE=FG ASSEMBLY=Road SURF=EG FREQ=20 NAME=Main Main Road");
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        // Paused; the design changes and the corridor only gets its mark.
        civil_engine::update::set_auto_rebuild(&p.dir, false).unwrap();
        coded_road(&p, "CON-20");
        corridor_state::mark_out_of_date(&p.dir, "Main", "Assembly Road changed").unwrap();
        let said = |host: &mut TestHost| {
            let s = host.infos.join("\n");
            host.infos.clear();
            s
        };
        said(&mut host);

        // A preview rebuilds nothing and says whose numbers these are.
        run(&p, &mut host, "RD_RMEEXPORT LIST");
        let text = said(&mut host);
        assert!(text.contains("CON-19") && text.contains("Corridor 'Main' is out of date: these are its last rebuild's numbers. Export to RME rebuilds it first."), "{text}");
        assert!(corridor_state::read(&p.dir, "Main").out_of_date.is_some());

        // The export rebuilds it first, sends the new design and says so.
        let undo = host.undo.len();
        run(&p, &mut host, "RD_RMEEXPORT WRITE");
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let text = said(&mut host);
        assert!(text.contains("Rebuilt first (it was out of date): Main."), "{text}");
        assert!(!text.contains("OLD NUMBERS"), "{text}");
        assert!(corridor_state::read(&p.dir, "Main").out_of_date.is_none());
        assert!(!civil_engine::update::auto_rebuild_on(&p.dir), "still paused");
        let e = Export::read(&p.dir).unwrap();
        assert!(e.lines.iter().any(|l| l.element == "CON-20") && !e.lines.iter().any(|l| l.element == "CON-19"), "{:?}", e.lines.iter().map(|l| &l.element).collect::<Vec<_>>());
        assert_eq!(host.undo[undo..], ["Rebuild corridors for Export to RME".to_owned()], "the redraw is one undo step");

        // Up to date: the next export rebuilds nothing.
        let undo = host.undo.len();
        run(&p, &mut host, "RD_RMEEXPORT WRITE");
        assert!(!said(&mut host).contains("Rebuilt first"));
        assert_eq!(host.undo.len(), undo);

        // Its profile goes: the rebuild fails, the export still writes the
        // last numbers and names them as old, with why.
        std::fs::remove_file(p.core().profile_path("Main Road", "FG")).unwrap();
        corridor_state::mark_out_of_date(&p.dir, "Main", "Profile FG changed").unwrap();
        run(&p, &mut host, "RD_RMEEXPORT WRITE");
        let text = said(&mut host);
        assert!(text.contains("OLD NUMBERS: corridor 'Main' is out of date and could not be rebuilt, so its lines are from its last rebuild, not the design as it is now. Why: "), "{text}");
        assert!(!text.contains("Rebuilt first"), "{text}");
        assert!(Export::read(&p.dir).unwrap().lines.iter().any(|l| l.element == "CON-20"));
        // LAST says it again.
        run(&p, &mut host, "RD_RMEEXPORT LAST");
        assert!(said(&mut host).contains("OLD NUMBERS: corridor 'Main'"));

        // The dialog (a loose patch to ask about) rebuilds before it opens
        // and says so in its notes.
        super::super::profiles_hunt::save_design(&p, "FG", vec![Pvi::new(0.0, 11.0), Pvi::new(400.0, 11.0)]);
        corridor_state::mark_out_of_date(&p.dir, "Main", "Profile FG changed").unwrap();
        host.add_entity(poly("PATCH", &[(50.0, 100.0), (70.0, 100.0), (70.0, 110.0), (50.0, 110.0)], true));
        run(&p, &mut host, "RD_RMEEXPORT");
        let d = host.started.pop().expect("the dialog, for the extras");
        let def = d.modal_dialog().unwrap();
        assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text == "Rebuilt first (it was out of date): Main.")));
        assert!(corridor_state::read(&p.dir, "Main").out_of_date.is_none());
    }

    #[test]
    fn nothing_coded_and_nothing_drawn_says_where_the_codes_go() {
        let p = hunt_project("rme-nothing", 400.0, false, 10.0);
        let mut host = TestHost::new();
        run(&p, &mut host, "RD_RMEEXPORT WRITE");
        let e = host.errors.last().unwrap();
        assert!(e.contains("Nothing to send yet") && e.contains("composer (Subassembly tab)") && e.contains("RME item (CON-19)"), "{e}");
    }
}
