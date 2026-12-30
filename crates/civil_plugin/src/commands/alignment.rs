//! Alignment commands: define, layout, draw, tables, stationing, speeds and inquiry.

use super::*;
use civil_engine::history;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// `RD_ALIGNDRAW <name>` (or `*` for all, or `NAMES=a,b` / `MATCH=L*`
/// for several): draw from the project, replacing
/// whatever was drawn for that alignment before. Drawing one alignment also
/// redraws the offsets that follow it and are drawn here, so the parent's
/// labels win over theirs where the two clash. Bare, with alignments,
/// `AlignTicksDialog` asks which (all ticked); with none it says so.
pub fn align_draw(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.is_empty() {
            let names: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
            if names.is_empty() {
                return Err(format!("Project '{}' has no alignments. Import some with RD_LANDXMLIMPORT.", p.name));
            }
            host.start_interactive(crate::commands::polished(Box::new(super::align_ticks::AlignTicksDialog::new(super::align_ticks::TickMode::Draw, names))));
            return Ok(());
        }
        let batch = super::alignment_edit::batch_args(&p, args).map_err(|e| e.replace("nothing was deleted", "nothing was drawn"))?;
        let list = match batch {
            Some(names) => names.iter().map(|n| p.alignment(n)).collect::<Result<Vec<_>, _>>()?,
            None if args == "*" => p.alignments(),
            None => vec![p.alignment(args)?],
        };
        if list.is_empty() {
            return Err(format!("Project '{}' has no alignments. Import some with RD_LANDXMLIMPORT.", p.name));
        }
        let list = with_drawn_offsets(host, &p, list);
        host.push_output(&format!("Project '{}':", p.name));
        host.push_undo(&undo_cmd("RD_ALIGNDRAW"));
        for (name, result) in draw_alignments_with(host, Some(&p), &list) {
            if let Err(e) = result {
                return Err(format!("{name}: {e}"));
            }
        }
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!("Civil-OCS: drew {}.", plural(list.len(), "alignment")));
        Ok(())
    });
}

/// `list` with the offsets that follow its alignments and are drawn in this
/// drawing, their offsets too: drawing a parent redraws them in the same
/// pass, so its labels are thinned in first and win over theirs.
pub(super) fn with_drawn_offsets(host: &dyn HostApi, p: &Project, mut list: Vec<AlignmentData>) -> Vec<AlignmentData> {
    let drawn = draw::drawn_alignments(host);
    let all = p.alignments();
    let has = |list: &[AlignmentData], name: &str| list.iter().any(|d| d.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name)));
    let mut i = 0;
    while i < list.len() {
        let Some(parent) = list[i].name.clone() else { i += 1; continue };
        let children: Vec<AlignmentData> = all
            .iter()
            .filter(|d| d.offset_of.as_ref().is_some_and(|l| l.parent.eq_ignore_ascii_case(&parent)))
            .filter(|d| d.name.as_deref().is_some_and(|n| drawn.iter().any(|m| m.eq_ignore_ascii_case(n))))
            .filter(|d| d.name.as_deref().is_some_and(|n| !has(&list, n)))
            .cloned()
            .collect();
        list.extend(children);
        i += 1;
    }
    list
}

/// Rebuild, save and redraw the offset alignments that follow `parent`
/// (and theirs in turn), after `parent` has been saved. An offset that no
/// longer fits keeps its old geometry, with a warning. Each rebuilt offset's
/// existing PI table is kept in step, so the next edit on it is not blocked
/// as an unapplied table; one with changes not applied yet is left as it is,
/// with a warning naming it.
pub(super) fn update_offsets(host: &mut dyn HostApi, p: &Project, parent: &str) {
    // The engine rebuilds and saves every child (and theirs); drawing and
    // messages stay here, in the same order as the rebuild.
    refresh_dependents(host, p, parent);
    // Note the followers' PI tables before the rebuild: only one that is the
    // offset's own derived copy may be rewritten; one with changes not
    // applied yet is the user's, and leaving it is what blocks the next edit
    // on the offset until they are applied.
    let core = p.core();
    let states: Vec<(String, Option<bool>)> = civil_engine::save_review::offsets_of(&core, parent)
        .into_iter()
        .map(|n| {
            let state = pitable::state(&core, &n);
            (n, state)
        })
        .collect();
    let tree = core.rebuild_offsets(parent);
    let tables = civil_engine::save_review::keep_offset_pi_tables(&core, &tree, &states);
    for name in &tables.left {
        host.push_output(&say_the_buttons(&format!(
            "  warning: the PI table of '{name}' has changes not applied yet; it was left as it is. Apply them (RD_ALIGNREDRAW) or delete the table first."
        )));
    }
    for (name, e) in &tables.failed {
        host.push_output(&format!("  warning: the PI table of '{name}' was not updated: {e}"));
    }
    draw_offset_rebuilds(host, p, parent, 0, &tree);
    // Intersections and cul-de-sacs on it were rebuilt with its save.
    super::intersection::redraw_following(host, p, parent);
}

/// Draw the offset alignments the engine rebuilt, recursing into theirs.
/// `depth` is `parent`'s level; a chain past 8 is a loop.
fn draw_offset_rebuilds(host: &mut dyn HostApi, p: &Project, parent: &str, depth: usize, tree: &[civil_engine::project::OffsetRebuild]) {
    for c in tree {
        match &c.result {
            Ok(new) => {
                host.push_output(&format!("  {}: follows '{parent}', rebuilt.", c.name));
                if let Err(e) = draw_alignment(host, new) {
                    host.push_output(&format!("  {}: {e}", c.name));
                }
                if depth + 1 <= 8 {
                    refresh_dependents(host, p, &c.name);
                    draw_offset_rebuilds(host, p, &c.name, depth + 1, &c.children);
                }
            }
            Err(e) => host.push_output(&format!("  warning: {} (offset of '{parent}') not updated: {e}", c.name)),
        }
    }
}

/// The station naming the same point on `new` that `station` names on
/// `old`: displayed station → the distance along → displayed station. Used
/// after RD_ALIGNSTATION, which moves neither geometry nor equations.
fn restationed_station(old: &Alignment, new: &Alignment, station: f64) -> f64 {
    let along = old.station_to_internal(station) - old.internal_start();
    new.internal_to_station(new.internal_start() + along)
}

/// Keep the stored station ranges of the offsets that follow `name` on the
/// same ground after `name` was restationed from `old` to `new`: each range
/// and widening is a displayed station of `name`, so it goes old station →
/// distance along → new station. The offsets' own offsets follow in turn
/// (their start station, [`OffsetOf::start`], moves with the range).
/// Returns the data to write, without saving it: the caller hands it to the
/// history save, which writes it after the entry is recorded and before the
/// offsets are rebuilt from it ([`history::apply_drawn_adjusting`]).
fn restationed_offsets(
    p: &civil_engine::project::Project,
    name: &str,
    old: &Alignment,
    new: &Alignment,
    depth: usize,
    out: &mut Vec<AlignmentData>,
) {
    // A chain this deep is a loop (A follows B follows A); stop.
    if depth > 8 {
        return;
    }
    for child in p.alignments() {
        let Some(link) = child.offset_of.as_ref().filter(|l| l.parent.eq_ignore_ascii_case(name)) else { continue };
        let cname = child.name.clone().unwrap_or_default();
        let mut link = link.clone();
        for s in [&mut link.start, &mut link.end].into_iter().flatten() {
            *s = restationed_station(old, new, *s);
        }
        for w in &mut link.widenings {
            w.start = restationed_station(old, new, w.start);
            w.end = restationed_station(old, new, w.end);
        }
        let updated = AlignmentData { sta_start: Some(link.start.unwrap_or(new.sta_start)), offset_of: Some(link), ..child.clone() };
        let (old_child, new_child) = (Alignment::new(&child), Alignment::new(&updated));
        out.push(updated);
        // Unreadable child data is left for update_offsets to warn about.
        if let (Ok(oc), Ok(nc)) = (old_child, new_child) {
            restationed_offsets(p, &cname, &oc, &nc, depth + 1, out);
        }
    }
}

/// The entities and geometry tables that drawing `data` needs. `p` supplies
/// the label set, geometry tables, station/offset labels, superelevation and
/// design speeds; without a project the defaults are used.
///
/// Shared by `RD_ALIGNREDRAW` (through [`draw_alignment`]) and the history
/// watcher, which sends the same entities through a worker-thread request
/// sender instead of a [`HostApi`].
pub(crate) struct AlignmentDrawing {
    pub(crate) entities: Vec<EntityType>,
    pub(crate) warnings: Vec<String>,
    /// Each geometry table's tag and entities.
    pub(crate) tables: Vec<(Tag, Vec<EntityType>)>,
}

/// Build the drawing of one alignment, without touching the drawing. The
/// tests use it as the whole drawing's oracle; the commands draw through
/// [`alignment_drawing_in`], which the label space goes into.
#[cfg(test)]
pub(crate) fn alignment_drawing(p: Option<&Project>, data: &AlignmentData) -> Result<AlignmentDrawing, String> {
    let name = data.name.clone().unwrap_or_default();
    // The alignment's own label set when it has one; else the project's.
    let set = p.map(|p| p.label_set_for(&name)).unwrap_or_default();
    alignment_drawing_with_set(p, data, &set)
}

/// [`alignment_drawing`] in the given label space: the history watcher
/// shares one across the alignments a save redrew, so their labels thin
/// against each other.
pub(crate) fn alignment_drawing_with_space(
    p: Option<&Project>,
    data: &AlignmentData,
    labels: &mut draw::LabelSpace,
) -> Result<AlignmentDrawing, String> {
    let name = data.name.clone().unwrap_or_default();
    let set = p.map(|p| p.label_set_for(&name)).unwrap_or_default();
    alignment_drawing_in(p, data, &set, labels)
}

/// [`alignment_drawing`] with the label set given: `RD_ALIGNLABELS ALIGN=`
/// builds with the set a pending change resolves to, so one the alignment
/// can't draw is refused before it is saved.
pub(crate) fn alignment_drawing_with_set(p: Option<&Project>, data: &AlignmentData, set: &draw::LabelSet) -> Result<AlignmentDrawing, String> {
    alignment_drawing_in(p, data, set, &mut draw::LabelSpace::default())
}

/// [`alignment_drawing_with_set`] in the given label space. One space is
/// shared by every alignment drawn together, so their labels thin against
/// each other; the space may also be seeded with what other alignments have
/// already drawn (see [`draw::plan_label_seed`]).
pub(crate) fn alignment_drawing_in(
    p: Option<&Project>,
    data: &AlignmentData,
    set: &draw::LabelSet,
    labels: &mut draw::LabelSpace,
) -> Result<AlignmentDrawing, String> {
    let name = data.name.clone().unwrap_or_default();
    let a = Alignment::new(data).map_err(|e| format!("{name}: {e}"))?;
    draw::check_arrows(&a, set)?;
    let mut entities = draw::alignment_plan(&a, set);
    // One space for every plan label, in priority order: a label that would
    // overlap one already kept is thinned out.
    let stationing = draw::alignment_stationing(&a, set, labels)?;
    labels.add_linework(&stationing);
    entities.extend(stationing);
    let points = draw::alignment_key_points(&a, set, labels);
    labels.add_linework(&points);
    entities.extend(points);
    let equations = draw::alignment_equations(&a, set, labels);
    labels.add_linework(&equations);
    entities.extend(equations);
    let pi_lines = draw::alignment_pi_lines(&a, set);
    if let Some(line) = &pi_lines {
        labels.add_linework(std::slice::from_ref(line));
    }
    entities.extend(pi_lines);
    entities.extend(draw::alignment_pi_labels(&a, set, labels));
    // The superelevation curves are read here so their critical-station
    // ticks are obstacles the curve data can stand clear of: the label
    // texts come later, in the order the thinning gives them (after the
    // segment labels).
    let super_curves = p.and_then(|p| p.load_super_file(&name)).map(|f| civil_engine::superelevation::calculate_file(&a, &f).0);
    if let Some(curves) = &super_curves {
        labels.add_linework(&draw::alignment_super_ticks(&a, curves, set));
    }
    let tables = p.map(|p| p.alignment_tables(&name)).unwrap_or_default();
    let kinds: Vec<_> = tables.iter().map(|t| t.kind).collect();
    entities.extend(draw::alignment_segment_labels(&a, set, &kinds, labels));
    let staoff = p.map(|p| p.staoff_labels(&name)).unwrap_or_default();
    let (ents, warnings) = draw::staoff_label_entities(&a, set.station_format, &staoff, set.text_height);
    entities.extend(ents);
    if let Some(curves) = &super_curves {
        entities.extend(draw::alignment_super_labels(&a, curves, set, labels));
    }
    // Design check warnings, at the superelevation's e max (6% without).
    if !a.design_speeds.is_empty() {
        let e_max = p.and_then(|p| p.load_super(&name)).map_or(6.0, |s| s.e_max);
        entities.extend(draw::check_markers(&a, &civil_engine::alignment::design::check(&a, e_max), set.text_height));
    }
    let tables = tables
        .iter()
        .map(|t| (table_tag(&name, t.kind), crate::geotable::table_entities(&a, t, set.text_height)))
        .collect();
    Ok(AlignmentDrawing { entities, warnings, tables })
}

/// Draw one alignment, replacing what was drawn for it before. Call inside
/// an undo group, then `bump_geometry` and `set_dirty`.
pub(super) fn draw_alignment(host: &mut dyn HostApi, data: &AlignmentData) -> Result<(), String> {
    let p = project::current(host).ok();
    draw_alignment_with(host, p.as_ref(), data)
}

/// [`draw_alignment`] with the project already found: its label sets and
/// tables. `None` draws with the default labels and no tables.
pub(super) fn draw_alignment_with(host: &mut dyn HostApi, p: Option<&Project>, data: &AlignmentData) -> Result<(), String> {
    match draw_alignments_with(host, p, std::slice::from_ref(data)).into_iter().next() {
        Some((_, result)) => result,
        None => Ok(()),
    }
}

/// Text already drawn on the section and profile layers: sample-line
/// station labels in plan and profile view texts. Plan labels are seeded
/// separately (see [`draw::plan_label_seed`]); these are the texts a plan
/// label redraw must also stand clear of (#2470).
fn other_layer_texts(host: &mut dyn HostApi) -> Vec<EntityType> {
    let layers = [
        crate::sview::LAYER_SECT_TEXT,
        crate::pview::LAYER_PROF_TEXT,
        crate::plabel::LAYER_PROF_LBL,
        crate::plabel::LAYER_PROF_BAND,
    ];
    crate::plabel::texts_on_layers(host, &layers).into_iter().map(EntityType::Text).collect()
}

/// Add every alignment's plan linework (ticks and PI tangent lines) to
/// `labels` before any of their labels is placed: in a tight pair one
/// alignment's ticks run through another's labels, and a label can shift
/// clear only of linework the space already holds (#2469). An alignment
/// that cannot be built adds nothing here; drawing it reports its error.
pub(crate) fn add_plan_linework<'a>(p: Option<&Project>, list: impl IntoIterator<Item = &'a AlignmentData>, labels: &mut draw::LabelSpace) {
    for data in list {
        let name = data.name.clone().unwrap_or_default();
        let set = p.map(|p| p.label_set_for(&name)).unwrap_or_default();
        let Ok(a) = Alignment::new(data) else { continue };
        let curves = p.and_then(|p| p.load_super_file(&name)).map(|f| civil_engine::superelevation::calculate_file(&a, &f).0);
        labels.add_linework(&draw::alignment_plan_linework(&a, &set, curves.as_deref()));
    }
}

/// Draw `list` with one label space, so their plan labels thin against
/// each other (parents first, so a parent's labels win over its offsets').
/// The space is seeded with the plan labels and linework of the alignments
/// that are in the drawing but not in `list`, so a redraw also stands clear
/// of what is already there. Each alignment is built before its old drawing
/// is touched, so a failure leaves that drawing in place.
///
/// Returns each alignment's result with its name, in drawing order; one
/// failure stops nothing, so a caller can draw the rest and report it. Call
/// inside an undo group, then `bump_geometry` and `set_dirty`.
pub(super) fn draw_alignments_with(host: &mut dyn HostApi, p: Option<&Project>, list: &[AlignmentData]) -> Vec<(String, Result<(), String>)> {
    draw::ensure_layers(host);
    let names: Vec<String> = list.iter().filter_map(|d| d.name.clone()).collect();
    let mut labels = draw::plan_label_seed(host, &names);
    // A redraw (RD_ALIGNTABLE turns segment labels into tags) must not land
    // on a sample-line or profile label drawn before it (#2470).
    labels.seed(&other_layer_texts(host));
    add_plan_linework(p, list, &mut labels);
    let mut out = Vec::new();
    for i in draw::parents_first(list) {
        let data = &list[i];
        let name = data.name.clone().unwrap_or_default();
        let set = p.map(|p| p.label_set_for(&name)).unwrap_or_default();
        // Build first, so a failure leaves what was drawn for this alignment
        // in place instead of erasing it and drawing nothing.
        let drawing = match alignment_drawing_in(p, data, &set, &mut labels) {
            Ok(d) => d,
            Err(e) => {
                out.push((name, Err(e)));
                continue;
            }
        };
        let tag = Tag::alignment(&name);
        let erased = draw::erase_tagged(host, &draw::ALIGN_LAYERS, &tag);
        for w in drawing.warnings {
            host.push_output(&format!("  {name}: {w}"));
        }
        let n = draw::add_tagged(host, drawing.entities, &tag);
        let redrawn = if erased > 0 { " (redrawn)" } else { "" };
        host.push_output(&format!("  {name}: {n_entities}{redrawn}", n_entities = plural(n, "entity")));
        // Its geometry tables, in place, with the values as they are now.
        for (ttag, entities) in drawing.tables {
            draw::erase_tagged(host, &[crate::sview::LAYER_TABLE], &ttag);
            draw::add_tagged(host, entities, &ttag);
        }
        out.push((name, Ok(())));
    }
    out
}

/// Tag of an alignment's geometry table of one type.
pub(super) fn table_tag(alignment: &str, kind: crate::geotable::TableKind) -> Tag {
    Tag::bare("ATABLE", &kind.tag_name(alignment))
}

/// Erase every geometry table drawn for `alignment`.
pub(super) fn erase_tables(host: &mut dyn HostApi, alignment: &str) {
    use crate::geotable::TableKind as K;
    for k in [K::Line, K::Curve, K::Spiral, K::Segment] {
        draw::erase_tagged(host, &[crate::sview::LAYER_TABLE], &table_tag(alignment, k));
    }
}

/// The typed `RD_ALIGNTABLE` arguments, or a message. Shared with
/// [`AlignTableDialog`], so its line reads as the typed form does.
#[derive(Debug)]
struct AlignTableArgs {
    opts: Vec<(String, String)>,
    hex: Option<String>,
    /// The alignment's name (single-spaced words), `LIST` taken off.
    rest: String,
    list: bool,
    kind: crate::geotable::TableKind,
    at: Option<[f64; 2]>,
    /// `DEL=`: one type or `*`.
    del: Option<String>,
}

/// `args` as `RD_ALIGNTABLE` reads them.
fn align_table_args(args: &str) -> Result<AlignTableArgs, String> {
    use crate::geotable::TableKind;
    let (opts, hex, rest) = split_args(args);
    let mut words: Vec<&str> = rest.split_whitespace().collect();
    let list = words.last().is_some_and(|w| w.eq_ignore_ascii_case("LIST"));
    if list {
        words.pop();
    }
    let rest = words.join(" ");
    let (mut kind, mut at, mut del) = (TableKind::Segment, None, None);
    for (k, v) in &opts {
        match k.as_str() {
            "TYPE" => kind = TableKind::parse(v).ok_or_else(|| format!("TYPE={v}: LINE, CURVE, SPIRAL or SEGMENT"))?,
            "AT" => {
                let (x, y) = v.split_once([',', ':']).ok_or_else(|| format!("AT={v}: write AT=x,y"))?;
                // NaN and inf parse as numbers but are not a point.
                let num = |t: &str| t.trim().parse::<f64>().ok().filter(|v| v.is_finite());
                let (Some(x), Some(y)) = (num(x), num(y)) else { return Err(format!("AT={v}: write AT=x,y")) };
                at = Some([x, y]);
            }
            "DEL" => del = Some(v.clone()),
            _ => return Err(format!("Unknown option '{k}' (TYPE, AT, DEL; or LIST)")),
        }
    }
    Ok(AlignTableArgs { opts, hex, rest, list, kind, at, del })
}

/// `RD_ALIGNTABLE [alignment] [TYPE=LINE|CURVE|SPIRAL|SEGMENT] [AT=x,y]`,
/// `RD_ALIGNTABLE <alignment> LIST`, `… DEL=<type>|*`: Civil 3D's alignment
/// geometry tables (Add Tables), drawn with the upper-left corner at the
/// picked point on `C-ANNO-TABL`. Elements of a tabled type are labelled
/// with their tag only (L1, C1, S1; tag mode). Tables are kept with the
/// project and redrawn in place with their alignment, values updated.
/// Bare, with a project open, [`AlignTableDialog`] asks for the alignment
/// and what to do; with no alignments it says so.
pub fn align_table(host: &mut dyn HostApi, args: &str) {
    use crate::geotable::{TableDef, TableKind};
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match AlignTableDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no alignments. Make one with RD_ALIGNLAYOUT or RD_ALIGNDEFINE.", p.name)),
            };
        }
        let AlignTableArgs { opts, hex, rest, list, kind, at, del } = align_table_args(args)?;
        if hex.is_none() && rest.is_empty() && !list && del.is_none() && at.is_none() {
            project::current(host)?;
            PickAlignmentThenPoint::new("RD_ALIGNTABLE", opts_text(&opts), "Pick the upper-left corner of the table:", false).start(host);
            return Ok(());
        }
        if list && hex.is_none() && rest.is_empty() {
            // LIST is a word, not an option: carry it through the pick.
            PickAlignment { command: "RD_ALIGNTABLE", args: format!("{} LIST", opts_text(&opts)).trim().to_owned() }.start(host);
            return Ok(());
        }
        let Some(name) = alignment_or_pick(host, "RD_ALIGNTABLE", &opts, hex, rest)? else { return Ok(()) };
        let p = project::current(host)?;
        let data = super::alignment_edit::named_alignment(&p, &name)?;
        let name = data.name.clone().unwrap_or(name);
        let mut tables = p.alignment_tables(&name);
        if list {
            if tables.is_empty() {
                host.push_info(&format!("Civil-OCS: '{name}' has no geometry tables."));
            }
            for t in &tables {
                host.push_output(&format!("  {} table at ({:.3}, {:.3})", t.kind.name(), t.corner[0], t.corner[1]));
            }
            return Ok(());
        }
        let what = if let Some(d) = del {
            if d == "*" {
                let n = tables.len();
                tables.clear();
                format!("removed {}", plural(n, "table"))
            } else {
                let k = TableKind::parse(&d).ok_or_else(|| format!("DEL={d}: LINE, CURVE, SPIRAL, SEGMENT or *"))?;
                let before = tables.len();
                tables.retain(|t| t.kind != k);
                if tables.len() == before {
                    return Err(format!("'{name}' has no {} table", k.name().to_lowercase()));
                }
                format!("removed the {} table", k.name().to_lowercase())
            }
        } else {
            let Some(corner) = at else {
                let args = opts_text(&opts);
                host.start_interactive(crate::commands::polished(Box::new(PickAlignTableCorner { args: format!("{args} {name}").trim().to_owned() })));
                return Ok(());
            };
            tables.retain(|t| t.kind != kind);
            tables.push(TableDef { kind, corner });
            format!("drew the {} table", kind.name().to_lowercase())
        };
        p.save_alignment_tables(&name, &tables)?;
        host.push_undo(&undo_cmd("RD_ALIGNTABLE"));
        draw::ensure_layers(host);
        erase_tables(host, &name);
        draw_alignment(host, &data)?;
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!("Civil-OCS: '{name}': {what} ({}).", plural(tables.len(), "table")));
        Ok(())
    });
}

/// The default `MAXOFF=`: how far a point may be from the alignment when
/// adding a station/offset label.
const STAOFF_MAXOFF: f64 = 500.0;

/// `MAXOFF=`: a distance in metres above 0.
fn parse_maxoff(v: &str) -> Result<f64, String> {
    v.parse::<f64>().ok().filter(|m| m.is_finite() && *m > 0.0).ok_or_else(|| format!("MAXOFF={v}: needs a number above 0"))
}

/// The typed `RD_STAOFFLABEL` arguments, or a message. Shared with
/// [`StaOffDialog`], so its line reads as the typed form does.
#[derive(Debug)]
struct StaOffArgs {
    opts: Vec<(String, String)>,
    hex: Option<String>,
    /// The alignment's name (single-spaced words), `LIST` taken off.
    rest: String,
    list: bool,
    at: Option<String>,
    /// `DEL=`: a label number or `*`.
    del: Option<String>,
    /// `MAXOFF=`: how far an added point may be from the alignment.
    maxoff: f64,
}

/// `args` as `RD_STAOFFLABEL` reads them.
fn staoff_label_args(args: &str) -> Result<StaOffArgs, String> {
    let (opts, hex, rest) = split_args(args);
    let mut words: Vec<&str> = rest.split_whitespace().collect();
    let list = words.last().is_some_and(|w| w.eq_ignore_ascii_case("LIST"));
    if list {
        words.pop();
    }
    let rest = words.join(" ");
    let (mut at, mut del) = (None, None);
    let mut maxoff = STAOFF_MAXOFF;
    for (k, v) in &opts {
        match k.as_str() {
            "AT" => at = Some(v.clone()),
            "DEL" => del = Some(v.clone()),
            "MAXOFF" => maxoff = parse_maxoff(v)?,
            _ => return Err(format!("Unknown option '{k}' (AT, MAXOFF, DEL; or LIST)")),
        }
    }
    Ok(StaOffArgs { opts, hex, rest, list, at, del, maxoff })
}

/// The points an Add takes: those within `maxoff` metres of the alignment,
/// and those beyond it with their distance. A point with no perpendicular
/// foot on the alignment is refused, as before.
fn staoff_within(a: &Alignment, name: &str, pts: &[Point], maxoff: f64) -> Result<(Vec<Point>, Vec<(Point, f64)>), String> {
    let (mut kept, mut beyond) = (Vec::new(), Vec::new());
    for &q in pts {
        let Some((_, off)) = a.station_offset(q) else {
            return Err(format!("({:.3}, {:.3}) is not beside '{name}'. Nothing added.", q.e, q.n));
        };
        if off.abs() > maxoff {
            beyond.push((q, off.abs()));
        } else {
            kept.push(q);
        }
    }
    Ok((kept, beyond))
}

/// `RD_STAOFFLABEL [alignment] [AT=x,y;…] [MAXOFF=<m>]`,
/// `… <alignment> LIST`, `… <alignment> DEL=<n>|*`: station/offset labels
/// (Civil 3D's Add Labels → Station Offset) on `C-ALIGN-LBL`, kept with the
/// project by plan position and redrawn with the alignment, values updated.
/// An added point farther than `MAXOFF` metres (500 by default) gets no
/// label, with a message; stored labels redraw as they are.
/// Bare, with a project open, [`StaOffDialog`] asks for the alignment and
/// what to do; with no alignments it says so.
pub fn staoff_label(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match StaOffDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no alignments. Make one with RD_ALIGNLAYOUT or RD_ALIGNDEFINE.", p.name)),
            };
        }
        let StaOffArgs { opts, hex, rest, list, at, del, maxoff } = staoff_label_args(args)?;
        if hex.is_none() && rest.is_empty() && !list && del.is_none() && at.is_none() {
            project::current(host)?;
            pick_first(host, "RD_STAOFFLABEL", AN_ALIGNMENT, PickStaOff::with_maxoff(String::new(), maxoff));
            return Ok(());
        }
        if list && hex.is_none() && rest.is_empty() {
            // LIST is a word, not an option: carry it through the pick.
            PickAlignment { command: "RD_STAOFFLABEL", args: format!("{} LIST", opts_text(&opts)).trim().to_owned() }.start(host);
            return Ok(());
        }
        let Some(name) = alignment_or_pick(host, "RD_STAOFFLABEL", &opts, hex, rest)? else { return Ok(()) };
        let p = project::current(host)?;
        let data = super::alignment_edit::named_alignment(&p, &name)?;
        let name = data.name.clone().unwrap_or(name);
        let a = Alignment::new(&data).map_err(|e| e.to_string())?;
        let mut labels = p.staoff_labels(&name);
        if list {
            if labels.is_empty() {
                host.push_info(&format!("Civil-OCS: '{name}' has no station/offset labels."));
            }
            for (k, l) in labels.iter().enumerate() {
                let t = draw::staoff_text(&a, p.label_set_for(&name).station_format, *l).map(|t| t.join(", ")).unwrap_or_else(|| "? (not beside the alignment)".into());
                host.push_output(&format!("  {}: ({:.3}, {:.3}) {t}", k + 1, l[1], l[0]));
            }
            return Ok(());
        }
        let what = if let Some(d) = del {
            if d == "*" {
                let n = labels.len();
                labels.clear();
                format!("removed {}", plural(n, "label"))
            } else {
                let k: usize = d.parse().ok().filter(|k| (1..=labels.len()).contains(k)).ok_or_else(|| format!("DEL={d}: use 1 to {} or *", labels.len()))?;
                labels.remove(k - 1);
                format!("removed label {k}")
            }
        } else {
            let Some(at) = at else {
                host.start_interactive(crate::commands::polished(Box::new(PickStaOff::with_maxoff(name.clone(), maxoff))));
                return Ok(());
            };
            let pts: Vec<Point> = point_picks(&at)?.into_iter().map(|(q, _)| q).collect();
            let (kept, beyond) = staoff_within(&a, &name, &pts, maxoff)?;
            for (q, dist) in &beyond {
                host.push_output(&format!(
                    "  ({:.3}, {:.3}) is {dist:.3} m from '{name}', beyond MAXOFF={maxoff} m; no label.",
                    q.e, q.n
                ));
            }
            if kept.is_empty() {
                return Err(format!("Nothing added: {} {} beyond MAXOFF={maxoff} m.", plural(beyond.len(), "point"), one_or(beyond.len(), "is", "are")));
            }
            let added = kept.len();
            labels.extend(kept.iter().map(|q| [q.n, q.e]));
            if beyond.is_empty() {
                format!("added {}", plural(added, "label"))
            } else {
                format!("added {}, {} beyond MAXOFF", plural(added, "label"), beyond.len())
            }
        };
        p.save_staoff_labels(&name, &labels)?;
        host.push_undo(&undo_cmd("RD_STAOFFLABEL"));
        draw_alignment(host, &data)?;
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!("Civil-OCS: '{name}': {what} ({} in all).", labels.len()));
        Ok(())
    });
}

/// What the bare `RD_STAOFFLABEL` dialog does, in its Choice's order.
#[derive(Debug, Clone, Copy, PartialEq)]
enum StaOffAction {
    Add,
    List,
    DeleteOne,
    DeleteAll,
}

impl StaOffAction {
    const ALL: [Self; 4] = [Self::Add, Self::List, Self::DeleteOne, Self::DeleteAll];

    fn label(self) -> &'static str {
        match self {
            Self::Add => "Add labels",
            Self::List => "List its labels",
            Self::DeleteOne => "Delete one label",
            Self::DeleteAll => "Delete all its labels",
        }
    }
}

/// The bare `RD_STAOFFLABEL` dialog: the alignment, what to do with its
/// station/offset labels (add, list, delete one or all) and the label
/// number for Delete one, with each alignment's label count shown. OK
/// checks the values as the typed form would. List and Delete dispatch
/// their line; Add keeps the command and takes the label points itself,
/// as the typed form does ([`PickStaOff`]), whose Enter dispatches once
/// with `AT=`: a dispatched line ends with an Enter that would cancel a
/// pick it started. A refusal reopens the dialog with the message and the
/// values as given. Cancel changes nothing.
struct StaOffDialog {
    /// Each named alignment and how many labels it has.
    aligns: Vec<(String, usize)>,
    align: usize,
    /// Index into [`StaOffAction::ALL`].
    action: usize,
    /// The label number, as typed.
    number: String,
    /// The `MAXOFF=` distance, as typed (Add labels).
    maxoff: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
    /// After OK on Add: the label points.
    then: Option<PickStaOff>,
}

impl StaOffDialog {
    fn new(aligns: Vec<(String, usize)>) -> Self {
        Self { aligns, align: 0, action: 0, number: String::new(), maxoff: format!("{STAOFF_MAXOFF}"), error: None, closed: false, then: None }
    }

    /// `None` when the project has no named alignments.
    fn from_project(p: &Project) -> Option<Self> {
        let aligns: Vec<_> = p.alignments().into_iter().filter_map(|d| d.name).map(|n| {
            let k = p.staoff_labels(&n).len();
            (n, k)
        }).collect();
        (!aligns.is_empty()).then(|| Self::new(aligns))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Station / Offset Label").width(460.0).submit_label("Apply");
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let have = self.aligns.iter().map(|(n, k)| format!("{n}: {k}")).collect::<Vec<_>>().join("; ");
        d.with_control(DialogControl::InfoText {
            text: format!(
                "Station/offset labels on C-ALIGN-LBL. Add asks for the points (Enter to finish); List shows their numbers. \
                 Labels now: {have}."
            ),
            align_h: None,
        })
        .with_control(DialogControl::Choice {
            id: "alignment".into(),
            label: "Alignment:".into(),
            options: self.aligns.iter().map(|(n, _)| n.clone()).collect(),
            default_index: self.align,
        })
        .with_control(DialogControl::Choice {
            id: "action".into(),
            label: "Action:".into(),
            options: StaOffAction::ALL.iter().map(|a| a.label().to_owned()).collect(),
            default_index: self.action,
        })
        .with_control(DialogControl::Text { id: "number".into(), label: "Label number (Delete one):".into(), default: self.number.clone() })
        .with_control(DialogControl::Text { id: "maxoff".into(), label: "Max offset (m) (Add labels):".into(), default: self.maxoff.clone() })
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("alignment") {
            if *index < self.aligns.len() {
                self.align = *index;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("action") {
            if *index < StaOffAction::ALL.len() {
                self.action = *index;
            }
        }
        if let Some(DialogValue::Text(t)) = values.get("number") {
            self.number = t.clone();
        }
        if let Some(DialogValue::Text(t)) = values.get("maxoff") {
            self.maxoff = t.clone();
        }
        let (name, count) = &self.aligns[self.align];
        // The line reads the name as words, and a last word LIST as the flag.
        let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if words != *name || name.contains(['=', '#']) || name.split_whitespace().last().is_some_and(|w| w.eq_ignore_ascii_case("LIST")) {
            return Err(format!("'{name}': the typed line can't carry this alignment's name (spaces between words, no = or #, no last word LIST)"));
        }
        let action = StaOffAction::ALL[self.action];
        // Add's distance limit: a bad value keeps the dialog open.
        if action == StaOffAction::Add {
            parse_maxoff(self.maxoff.trim())?;
        }
        let del = match action {
            StaOffAction::DeleteOne => {
                if *count == 0 {
                    return Err(format!("'{name}' has no labels to delete"));
                }
                let t = self.number.trim();
                if t.is_empty() {
                    return Err(format!("give the label number to delete (1 to {count})"));
                }
                let k: usize = t.parse().map_err(|_| format!("label number '{t}': use a whole number, 1 to {count}"))?;
                if !(1..=*count).contains(&k) {
                    return Err(format!("'{name}' has no label {k}: use 1 to {count}"));
                }
                Some(k.to_string())
            }
            StaOffAction::DeleteAll => {
                if *count == 0 {
                    return Err(format!("'{name}' has no labels to delete"));
                }
                Some("*".to_owned())
            }
            _ => None,
        };
        let line = match (action, &del) {
            (StaOffAction::List, _) => format!("RD_STAOFFLABEL {name} LIST"),
            (_, Some(d)) => format!("RD_STAOFFLABEL DEL={d} {name}"),
            _ => format!("RD_STAOFFLABEL MAXOFF={} {name}", self.maxoff.trim()),
        };
        // The typed form's own reading of the line OK would dispatch.
        let a = staoff_label_args(line.strip_prefix("RD_STAOFFLABEL ").unwrap())?;
        if a.hex.is_some() || a.rest != *name || a.list != (action == StaOffAction::List) || a.del != del || a.at.is_some() {
            return Err(format!("the typed line would read the alignment as '{}'", a.rest));
        }
        Ok(line)
    }
}

impl InteractiveCommand for StaOffDialog {
    fn prompt(&self) -> String {
        match (&self.then, &self.error) {
            (Some(t), _) => t.prompt(),
            (None, Some(e)) => format!("RD_STAOFFLABEL  {e}. Fix the values:"),
            (None, None) => "RD_STAOFFLABEL  Station/offset labels:".into(),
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
    /// An Enter while the dialog is open (such as the one ending a
    /// dispatched line) keeps it; at Add's points it is the typed form's
    /// Enter (dispatch with `AT=`, or cancel with none); otherwise, once
    /// answered, it just ends.
    fn on_enter(&mut self) -> CommandStep {
        match &mut self.then {
            Some(t) => t.on_enter(),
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
                if StaOffAction::ALL[self.action] == StaOffAction::Add {
                    // The typed `RD_STAOFFLABEL <name>` starts this same picker,
                    // carrying the dialog's MAXOFF.
                    let a = staoff_label_args(line.strip_prefix("RD_STAOFFLABEL ").unwrap()).expect("take read the line");
                    self.then = Some(PickStaOff::with_maxoff(self.aligns[self.align].0.clone(), a.maxoff));
                    return CommandStep::NeedPoint;
                }
                CommandStep::Dispatch(line)
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// Pick label points; Enter adds them.
pub(super) struct PickStaOff {
    /// The alignment on the line: its name, or `#<handle>`.
    alignment: String,
    label: String,
    picks: Vec<[f64; 3]>,
    /// `MAXOFF=`, carried to the dispatched line.
    maxoff: f64,
}

impl PickStaOff {
    pub(super) fn with_maxoff(alignment: String, maxoff: f64) -> Self {
        Self { label: alignment.clone(), alignment, picks: Vec::new(), maxoff }
    }
}

impl PickTarget for PickStaOff {
    fn set_target(&mut self, target: String) {
        self.alignment = target;
        self.label = "the selected alignment".into();
    }
}

impl InteractiveCommand for PickStaOff {
    fn prompt(&self) -> String {
        format!("RD_STAOFFLABEL  {}: pick label point {}{}, Enter to finish:", self.label, self.picks.len() + 1, crate::station_pick::take_back_hint(self.picks.len()))
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        super::points::pick_or_take_back(&mut self.picks, pt);
        CommandStep::NeedPoint
    }
    /// The label points clicked so far (the labels are drawn at Enter); the
    /// last one is red under the cursor: a click there takes it back.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::marks_with_take_back(&self.picks, pt)
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.picks.is_empty() {
            return CommandStep::Cancel;
        }
        let at: Vec<String> = self.picks.iter().map(|p| format!("{},{}", p[0], p[1])).collect();
        CommandStep::Dispatch(format!("RD_STAOFFLABEL MAXOFF={} AT={} {}", self.maxoff, at.join(";"), self.alignment))
    }
}

pub(super) struct PickAlignTableCorner {
    args: String,
}

impl InteractiveCommand for PickAlignTableCorner {
    fn prompt(&self) -> String {
        "RD_ALIGNTABLE  Pick the upper-left corner of the table:".into()
    }
    /// The corner mark follows the cursor: where the click will put it.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::frame(pt, None, None, true)
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        CommandStep::Dispatch(format!("RD_ALIGNTABLE {} {}", at_token(pt), self.args))
    }
}

/// What the bare `RD_ALIGNTABLE` dialog does, in its Choice's order.
#[derive(Debug, Clone, Copy, PartialEq)]
enum TableAction {
    Draw(crate::geotable::TableKind),
    Delete(crate::geotable::TableKind),
    DeleteAll,
    List,
}

impl TableAction {
    fn all() -> Vec<Self> {
        use crate::geotable::TableKind as K;
        let kinds = [K::Line, K::Curve, K::Spiral, K::Segment];
        kinds.iter().map(|&k| Self::Draw(k)).chain(kinds.iter().map(|&k| Self::Delete(k))).chain([Self::DeleteAll, Self::List]).collect()
    }

    fn label(self) -> String {
        match self {
            Self::Draw(k) => format!("Draw the {} table", k.name().to_lowercase()),
            Self::Delete(k) => format!("Delete the {} table", k.name().to_lowercase()),
            Self::DeleteAll => "Delete all its tables".into(),
            Self::List => "List its tables".into(),
        }
    }
}

/// The bare `RD_ALIGNTABLE` dialog: the alignment and what to do with its
/// geometry tables (draw, delete one type or all, list), with each
/// alignment's tables shown. OK checks the choice as the typed form would.
/// Delete and List dispatch their line; Draw keeps the command and takes
/// the corner itself, as the typed form does ([`PickAlignTableCorner`]),
/// whose click dispatches once with `AT=`: a dispatched line ends with an
/// Enter that would cancel a pick it started. A refusal reopens the dialog
/// with the message and the values as given. Cancel changes nothing.
struct AlignTableDialog {
    /// Each named alignment and the types of the tables it has.
    aligns: Vec<(String, Vec<crate::geotable::TableKind>)>,
    align: usize,
    /// Index into [`TableAction::all`].
    action: usize,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
    /// After OK on Draw: the corner.
    then: Option<PickAlignTableCorner>,
}

impl AlignTableDialog {
    fn new(aligns: Vec<(String, Vec<crate::geotable::TableKind>)>) -> Self {
        // Draw the segment table, the typed form's default.
        let action = TableAction::all().iter().position(|a| *a == TableAction::Draw(crate::geotable::TableKind::Segment)).unwrap_or(0);
        Self { aligns, align: 0, action, error: None, closed: false, then: None }
    }

    /// `None` when the project has no named alignments.
    fn from_project(p: &Project) -> Option<Self> {
        let aligns: Vec<_> = p
            .alignments()
            .into_iter()
            .filter_map(|d| d.name)
            .map(|n| {
                let kinds = p.alignment_tables(&n).into_iter().map(|t| t.kind).collect();
                (n, kinds)
            })
            .collect();
        (!aligns.is_empty()).then(|| Self::new(aligns))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Geometry Tables").width(460.0).submit_label("Apply");
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let have = self
            .aligns
            .iter()
            .map(|(n, k)| {
                let k = if k.is_empty() { "none".to_owned() } else { k.iter().map(|k| k.name()).collect::<Vec<_>>().join(", ") };
                format!("{n}: {k}")
            })
            .collect::<Vec<_>>()
            .join("; ");
        d.with_control(DialogControl::InfoText {
            text: format!(
                "Civil 3D's geometry tables on C-ANNO-TABL. Draw asks for the table's upper-left corner; drawing a type again \
                 moves its table. Tables now: {have}."
            ),
            align_h: None,
        })
        .with_control(DialogControl::Choice {
            id: "alignment".into(),
            label: "Alignment:".into(),
            options: self.aligns.iter().map(|(n, _)| n.clone()).collect(),
            default_index: self.align,
        })
        .with_control(DialogControl::Choice {
            id: "action".into(),
            label: "Action:".into(),
            options: TableAction::all().into_iter().map(TableAction::label).collect(),
            default_index: self.action,
        })
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("alignment") {
            if *index < self.aligns.len() {
                self.align = *index;
            }
        }
        let actions = TableAction::all();
        if let Some(DialogValue::Choice { index, .. }) = values.get("action") {
            if *index < actions.len() {
                self.action = *index;
            }
        }
        let (name, kinds) = &self.aligns[self.align];
        // The line reads the name as words, and a last word LIST as the flag.
        let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if words != *name || name.contains(['=', '#']) || name.split_whitespace().last().is_some_and(|w| w.eq_ignore_ascii_case("LIST")) {
            return Err(format!("'{name}': the typed line can't carry this alignment's name (spaces between words, no = or #, no last word LIST)"));
        }
        let action = actions[self.action];
        let line = match action {
            TableAction::Draw(k) => format!("RD_ALIGNTABLE TYPE={} {name}", k.name().to_uppercase()),
            TableAction::Delete(k) => {
                if !kinds.contains(&k) {
                    return Err(format!("'{name}' has no {} table", k.name().to_lowercase()));
                }
                format!("RD_ALIGNTABLE DEL={} {name}", k.name().to_uppercase())
            }
            TableAction::DeleteAll => {
                if kinds.is_empty() {
                    return Err(format!("'{name}' has no tables to delete"));
                }
                format!("RD_ALIGNTABLE DEL=* {name}")
            }
            TableAction::List => format!("RD_ALIGNTABLE {name} LIST"),
        };
        // The typed form's own reading of the line OK would dispatch.
        let a = align_table_args(line.strip_prefix("RD_ALIGNTABLE ").unwrap())?;
        let del = match action {
            TableAction::Delete(k) => Some(k.name().to_uppercase()),
            TableAction::DeleteAll => Some("*".into()),
            _ => None,
        };
        if a.hex.is_some() || a.rest != *name || a.list != (action == TableAction::List) || a.del != del || a.at.is_some() {
            return Err(format!("the typed line would read the alignment as '{}'", a.rest));
        }
        Ok(line)
    }
}

impl InteractiveCommand for AlignTableDialog {
    fn prompt(&self) -> String {
        match (&self.then, &self.error) {
            (Some(t), _) => t.prompt(),
            (None, Some(e)) => format!("RD_ALIGNTABLE  {e}. Fix the values:"),
            (None, None) => "RD_ALIGNTABLE  Geometry tables:".into(),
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
    /// An Enter while the dialog is open (such as the one ending a
    /// dispatched line) keeps it; at Draw's corner it is the typed form's
    /// Enter; otherwise, once answered, it just ends.
    fn on_enter(&mut self) -> CommandStep {
        match &mut self.then {
            Some(t) => t.on_enter(),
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
                if let TableAction::Draw(_) = TableAction::all()[self.action] {
                    // The typed `RD_ALIGNTABLE TYPE=<k> <name>` starts this same picker.
                    let args = line.strip_prefix("RD_ALIGNTABLE ").unwrap_or_default().to_owned();
                    self.then = Some(PickAlignTableCorner { args });
                    return CommandStep::NeedPoint;
                }
                CommandStep::Dispatch(line)
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// Curves for the interior PIs of a new alignment, from `R=` and `L=`:
/// one value for every interior PI, or one per interior PI in order.
/// A radius of `-` or 0 is no curve there; L is the spiral length in and out.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct PiCurves {
    radii: Vec<Option<f64>>,
    spirals: Vec<f64>,
}

impl PiCurves {
    pub(super) fn parse(r: Option<&str>, l: Option<&str>) -> Result<Self, String> {
        let list = |k: &str, v: &str, f: &dyn Fn(&str) -> Option<Option<f64>>| -> Result<Vec<Option<f64>>, String> {
            v.split(',').map(|t| f(t.trim()).ok_or_else(|| format!("{k}={v}: '{}' is not a {}", t.trim(), if k == "R" { "radius (a number, 0 or -)" } else { "spiral length (a number, 0 or -)" }))).collect()
        };
        let num = |t: &str| -> Option<Option<f64>> {
            if t == "-" {
                return Some(None);
            }
            let x = t.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0)?;
            Some((x > 0.0).then_some(x))
        };
        let radii = r.map(|v| list("R", v, &num)).transpose()?.unwrap_or_default();
        let spirals = l.map(|v| list("L", v, &num)).transpose()?.unwrap_or_default().into_iter().map(|x| x.unwrap_or(0.0)).collect();
        Ok(Self { radii, spirals })
    }

    /// Refuse a spiral at an interior PI that has no radius, before the
    /// picks. Lists of different lengths are left to `pis`, which refuses
    /// a wrong count once the PIs are known.
    pub(super) fn check_spirals(&self) -> Result<(), String> {
        let at = |v: &[Option<f64>], i: usize| if v.len() == 1 { v[0] } else { v.get(i).copied().flatten() };
        for i in 0..self.radii.len().max(self.spirals.len()) {
            let spiral = if self.spirals.len() == 1 { self.spirals[0] } else { self.spirals.get(i).copied().unwrap_or(0.0) };
            if spiral > 0.0 && at(&self.radii, i).is_none() {
                return Err(format!("L gives a spiral at interior PI {} with no radius: give R there too", i + 1));
            }
        }
        Ok(())
    }

    fn is_empty(&self) -> bool {
        self.radii.iter().all(Option::is_none) && self.spirals.iter().all(|l| *l == 0.0)
    }

    /// PIs through `points` (the ends without curves), each interior one
    /// with its radius and spirals. Refuses a list of the wrong length and
    /// a spiral where there is no radius.
    fn pis(&self, points: &[Point]) -> Result<Vec<Pi>, String> {
        let inner = points.len().saturating_sub(2);
        let pick = |k: &str, n: usize| -> Result<(), String> {
            if n > 1 && n != inner {
                return Err(format!(
                    "{k}= has {n} values but the alignment has {inner} interior PI{}: give one value for all, or one per interior PI in order",
                    if inner == 1 { "" } else { "s" }
                ));
            }
            Ok(())
        };
        pick("R", self.radii.len())?;
        pick("L", self.spirals.len())?;
        let at = |v: &[Option<f64>], i: usize| if v.len() == 1 { v[0] } else { v.get(i).copied().flatten() };
        let mut out = Vec::with_capacity(points.len());
        for (k, &p) in points.iter().enumerate() {
            if k == 0 || k + 1 == points.len() {
                out.push(Pi::new(p, None));
                continue;
            }
            let i = k - 1;
            let radius = at(&self.radii, i);
            let spiral = if self.spirals.len() == 1 { self.spirals[0] } else { self.spirals.get(i).copied().unwrap_or(0.0) };
            if spiral > 0.0 && radius.is_none() {
                return Err(format!("L= gives a spiral at interior PI {} (PI {}), which has no radius: give R= there too", i + 1, k + 1));
            }
            out.push(Pi { spiral_in: spiral, spiral_out: spiral, ..Pi::new(p, radius) });
        }
        Ok(out)
    }
}

/// Options for `RD_ALIGNDEFINE`: `R=<radius>[,…]`, `L=<spiral length>[,…]`,
/// `S=<start station>`, `DEL=on|off` (delete the source objects after the
/// alignment is made, off by default), `REV=on|off` (run it the other way
/// along the objects, off by default; the direction arrow sets it), and
/// everything else is the name.
pub(super) struct DefineArgs {
    name: Option<String>,
    curves: PiCurves,
    sta_start: f64,
    delete: bool,
    reverse: bool,
}

impl DefineArgs {
    fn parse(args: &str) -> Result<Self, String> {
        let (mut name, mut r, mut l, mut sta_start) = (Vec::new(), None, None, 0.0);
        let (mut delete, mut reverse) = (false, false);
        for tok in args.split_whitespace() {
            match tok.split_once('=') {
                Some((k, v)) if k.eq_ignore_ascii_case("DEL") => delete = super::surface_objects::parse_on_off("DEL", v)?,
                Some((k, v)) if k.eq_ignore_ascii_case("REV") => reverse = super::surface_objects::parse_on_off("REV", v)?,
                Some((k, v)) if k.eq_ignore_ascii_case("R") => r = Some(v),
                Some((k, v)) if k.eq_ignore_ascii_case("S") => {
                    sta_start = v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("'{tok}' is not a number"))?
                }
                Some((k, v)) if k.eq_ignore_ascii_case("L") => l = Some(v),
                _ => name.push(tok),
            }
        }
        Ok(Self { name: (!name.is_empty()).then(|| name.join(" ")), curves: PiCurves::parse(r, l)?, sta_start, delete, reverse })
    }
}

/// `RD_ALIGNDEFINE [name] [R=<radius>[,…]] [L=<spiral length>[,…]] [S=<start station>] [DEL=on|off]`:
/// pick a polyline (lightweight, heavy 2D or 3D, flattened), a line or an
/// arc near the end the alignment starts from, then any more lines, arcs
/// and polylines that continue it (Civil 3D's Create Alignment from
/// Objects); Enter finishes. The objects are chained end to end (1 mm).
/// Arcs and polyline arcs become curves, kept as drawn even where they
/// aren't tangent (with a warning); with no arcs, each vertex is a PI,
/// curved with radius R when given, with spirals of length L before and
/// after each curve. Saved to the project and drawn. The name defaults to
/// "Alignment N".
///
/// After the picks, an arrow on the chain shows which way the alignment
/// will run; a click puts the start at the end nearer it (the arrow redraws on the next mouse move) and Enter
/// accepts. `DEL=on` erases the source objects in the same undo step once
/// the alignment is made; objects on a locked layer, and Civil-OCS's own
/// objects, are kept with a message.
///
/// After the picks the command re-dispatches as
/// `RD_ALIGNDEFINE #<handle>[,<handle>…]@<x>,<y> [args]` (with `REV=on`
/// when the arrow was reversed), the first handle the object picked first
/// and x,y the pick point.
pub fn align_define(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.is_empty() {
            project::current(host)?;
            let taken: Vec<String> = project::current(host)?.alignments().into_iter().filter_map(|a| a.name).collect();
            let paths = cache_drawn_paths(host);
            // The dialog opens with a real, free name (user, 2026-11-25).
            let mut d = DefineDialog::new(paths);
            d.name = numbered_name("Alignment", &taken);
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let Some(rest) = args.strip_prefix('#') else {
            DefineArgs::parse(args)?; // complain before the pick, not after
            project::current(host)?;
            let paths = cache_drawn_paths(host);
            host.start_interactive(crate::commands::polished(Box::new(PickPolyline::new(args.to_owned(), Some(paths)))));
            return Ok(());
        };
        let (pick, opts) = rest.split_once(' ').unwrap_or((rest, ""));
        let bad = || "bad pick".to_string();
        let (hex, xy) = pick.split_once('@').ok_or_else(bad)?;
        let (x, y) = xy.split_once(',').ok_or_else(bad)?;
        let mut handles: Vec<Handle> = Vec::new();
        for h in hex.split(',') {
            let h = Handle::from(u64::from_str_radix(h.trim().trim_start_matches('#'), 16).map_err(|_| bad())?);
            if !handles.contains(&h) {
                handles.push(h);
            }
        }
        let (x, y): (f64, f64) = (x.parse().map_err(|_| bad())?, y.parse().map_err(|_| bad())?);
        if !(x.is_finite() && y.is_finite()) {
            return Err("bad pick: the point is not finite".to_string());
        }
        let near = Point::new(y, x);
        let opts = DefineArgs::parse(opts)?;
        let p = project::current(host)?;

        let entities = host.entities_batch(&handles)?;
        let mut pieces = Vec::new();
        for (h, e) in handles.iter().zip(entities) {
            // Say what was picked: a click can land on a label or another
            // object that merely overlaps the line.
            let Some(e) = e.as_ref() else {
                return Err(format!(
                    "Object {:X} is not in this drawing. Pick lines, arcs or polylines.",
                    u64::from(*h)
                ));
            };
            let segs = draw::entity_segments(e).ok_or_else(|| {
                format!(
                    "Object {:X} is {} on layer '{}', not a line, arc or polyline. Pick lines, arcs or polylines.",
                    u64::from(*h),
                    draw::entity_kind(e),
                    e.common().layer
                )
            })?;
            if segs.is_empty() {
                return Err(format!("The polyline {:X} has fewer than 2 vertices.", u64::from(*h)));
            }
            pieces.push(segs);
        }
        // Chained end to end, from the end nearest the pick.
        let mut segments = build::chain(&pieces, near, 1e-3).map_err(|e| e.to_string())?;
        if opts.reverse {
            segments = reverse_path(&segments);
        }
        let has_arcs = segments.iter().any(|s| s.bulge != 0.0);
        let geom = if has_arcs {
            if !opts.curves.is_empty() {
                host.push_output("  The polyline has arcs; using them as the curves and ignoring R and L.");
            }
            build::from_segments(&segments)
        } else {
            let mut points: Vec<Point> = segments.iter().map(|s| s.start).collect();
            points.push(segments[segments.len() - 1].end);
            build::from_pis(&opts.curves.pis(&points)?)
        }
        .map_err(|e| e.to_string())?;

        let existing: Vec<String> = p.alignments().into_iter().filter_map(|a| a.name).collect();
        let name = opts.name.unwrap_or_else(|| {
            (1..).map(|i| format!("Alignment {i}")).find(|n| !existing.iter().any(|e| e.eq_ignore_ascii_case(n))).unwrap()
        });
        let data = AlignmentData {
            name: Some(name.clone()),
            sta_start: Some(opts.sta_start),
            coord_geom: geom,
            ..Default::default()
        };
        let a = Alignment::new(&data).map_err(|e| e.to_string())?;
        let replaced = p.save_alignment(&data)?;
        host.push_undo(&undo_cmd("RD_ALIGNDEFINE"));
        // Civil 3D keeps objects that aren't tangent as they are; say where.
        for (sta, turn) in build::kinks(&a, 0.01) {
            host.push_output(&format!("  Warning: not tangent at {}: the path turns {turn:.3}° there (kept as drawn).", draw::format_station(sta, 2)));
        }
        draw_alignment(host, &data)?;
        if replaced {
            update_offsets(host, &p, &name);
        }
        // After the drawing, so a failed draw leaves the objects alone.
        let erased = if opts.delete { erase_sources(host, &handles) } else { Vec::new() };
        for line in &erased {
            host.push_output(line);
        }
        host.bump_geometry();
        host.set_dirty();
        let curves = a.elements.iter().filter(|e| matches!(e, Element::Curve(_))).count();
        host.push_info(&format!(
            "Civil-OCS: {} alignment '{name}' in project '{}': {} elements ({curves} curves), {} to {}.",
            if replaced { "replaced" } else { "defined" },
            p.name,
            a.elements.len(),
            draw::format_station(a.sta_start, 2),
            draw::format_station(a.sta_end(), 2),
        ));
        super::label_size::suggest_label_size(host, &p, a.length);
        next_in_job(host, "RD_ALIGNDEFINE");
        Ok(())
    });
}

/// The alignment `RD_ALIGNLAYOUT` makes from picked PIs (engine (N, E)
/// points): tangents through them, each interior PI curved with `radius`
/// (none: tangent-tangent with no curves) and spirals of `spiral` before
/// and after each curve. Built with `from_pis`, as RD_ALIGNDEFINE's
/// vertex mode, so a radius too large for its tangents is the same error.
/// `curves` gives each interior PI its radius and spirals.
pub(super) fn layout_alignment(name: &str, points: &[Point], curves: &PiCurves, sta_start: f64) -> Result<AlignmentData, String> {
    if points.len() < 2 {
        return Err(format!("An alignment needs at least 2 PIs ({} picked); nothing saved.", points.len()));
    }
    let pis = curves.pis(points).map_err(|e| format!("{e}; nothing saved."))?;
    let geom = build::from_pis(&pis).map_err(|e| format!("{e}; nothing saved."))?;
    let data = AlignmentData { name: Some(name.to_owned()), sta_start: Some(sta_start), coord_geom: geom, ..Default::default() };
    Alignment::new(&data).map_err(|e| format!("{e}; nothing saved."))?;
    Ok(data)
}

/// `AT=x1,y1;x2,y2;…` (drawing coordinates) as engine points.
pub(super) fn layout_points(v: &str) -> Result<Vec<Point>, String> {
    v.split(';')
        .filter(|t| !t.trim().is_empty())
        .map(|t| {
            let (x, y) = t.split_once(',').ok_or_else(|| format!("AT: '{t}' is not x,y"))?;
            let n = |s: &str| s.trim().parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(|| format!("AT: '{t}' is not x,y"));
            Ok(Point::new(n(y)?, n(x)?))
        })
        .collect()
}

/// `RD_ALIGNLAYOUT [NAME=<name>] [R=<radius>[,…]] [L=<spiral length>[,…]]
/// [S=<start station>] [AT=x1,y1;x2,y2;…]`: lay out an alignment by
/// picking its PIs in plan (Civil 3D's Alignment Creation Tools,
/// tangent-tangent with or without curves). Enter finishes. Every interior
/// PI gets radius R (none by default) and spirals of length L in and out.
/// NAME defaults to "Alignment N" (spaces as `_`) and must be new; S
/// defaults to 0. `AT=` gives the PIs instead of picking them.
pub fn align_layout(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let (mut opts, _, rest) = split_args(args);
        if !rest.is_empty() {
            return Err(format!("'{rest}': write NAME=<name> (spaces as _), R=, L=, S= or AT="));
        }
        let at = opts.iter().position(|(k, _)| k == "AT").map(|i| opts.remove(i).1);
        let (mut name, mut r, mut l, mut sta_start) = (None, None, None, 0.0);
        for (k, v) in &opts {
            match k.as_str() {
                "NAME" => name = Some(v.replace('_', " ")),
                "R" => r = Some(v.as_str()),
                "L" => l = Some(v.as_str()),
                "S" => sta_start = parse_station(v)?,
                _ => return Err(format!("Unknown option '{k}' (NAME, R, L, S, AT)")),
            }
        }
        let curves = PiCurves::parse(r, l)?;
        let p = project::current(host)?;
        let existing: Vec<String> = p.alignments().into_iter().filter_map(|a| a.name).collect();
        if args.trim().is_empty() {
            // The dialog opens with a real, free name (user, 2026-11-25).
            let name = numbered_name("Alignment", &existing);
            let mut d = LayoutDialog::new(existing);
            d.name = name;
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        if let Some(n) = &name {
            if existing.iter().any(|e| e.eq_ignore_ascii_case(n)) {
                return Err(format!("There is already an alignment named '{n}'."));
            }
            if n.starts_with('#') || n == "*" {
                return Err(format!("'{n}' can't be an alignment name."));
            }
        }
        let Some(at) = at else {
            host.start_interactive(crate::commands::polished(Box::new(PickPis { picks: Vec::new(), opts: opts_text(&opts) })));
            return Ok(());
        };
        let name = name.unwrap_or_else(|| (1..).map(|i| format!("Alignment {i}")).find(|n| !existing.iter().any(|e| e.eq_ignore_ascii_case(n))).unwrap());
        let points = layout_points(&at)?;
        let data = layout_alignment(&name, &points, &curves, sta_start)?;
        let a = Alignment::new(&data).map_err(|e| e.to_string())?;
        p.save_alignment(&data)?;
        host.push_undo(&undo_cmd("RD_ALIGNLAYOUT"));
        draw_alignment(host, &data)?;
        host.bump_geometry();
        host.set_dirty();
        let curves = a.elements.iter().filter(|e| matches!(e, Element::Curve(_))).count();
        host.push_info(&format!(
            "Civil-OCS: laid out '{name}' through {} PIs: {:.3} m, {} elements ({curves} curves), {} to {}.",
            points.len(),
            a.length,
            a.elements.len(),
            draw::format_station(a.sta_start, 2),
            draw::format_station(a.sta_end(), 2),
        ));
        super::label_size::suggest_label_size(host, &p, a.length);
        next_in_job(host, "RD_ALIGNLAYOUT");
        Ok(())
    });
}

/// The bare `RD_ALIGNLAYOUT` dialog: NAME, R, L and S. OK keeps the
/// command and goes on to the PI clicks itself, as the typed form takes
/// them ([`PickPis`]), whose Enter dispatches once with `AT=`: a dispatched
/// line ends with an Enter that would cancel a pick it started. `S=` is
/// always written (0 when blank). Bad values or a name already used reopen
/// it with the error and the values as typed.
struct LayoutDialog {
    /// Alignments in the project, for the name check.
    existing: Vec<String>,
    /// The values shown: name, R, L, S.
    name: String,
    r: String,
    l: String,
    s: String,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again, and
    /// must not get it.
    closed: bool,
    /// After OK: the PI clicks.
    then: Option<PickPis>,
}

impl LayoutDialog {
    fn new(existing: Vec<String>) -> Self {
        Self { existing, name: String::new(), r: String::new(), l: String::new(), s: String::new(), error: None, closed: false, then: None }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("New Alignment: Draw by PIs").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not started: {e}"), align_h: None });
        }
        let text = |id: &str, label: &str, default: &str| DialogControl::Text { id: id.into(), label: label.into(), default: default.into() };
        // The one help line: a pick follows (AGREED section 7, rule 3).
        d.with_control(DialogControl::InfoText {
            text: "Pick PIs, then pick them in plan and press Enter. Radius and spiral take one value for every PI or one per interior PI (100,-,200); blank: none.".into(),
            align_h: None,
        })
        .with_control(text("name", "Name", &self.name))
        .with_control(text("r", "Radius (m)", &self.r))
        .with_control(text("l", "Spiral length (m)", &self.l))
        .with_control(super::dialog_rules::options_group_shown(vec![text("s", "Start station", &self.s)], self.error.is_some() || !self.s.trim().is_empty()))
        .submit_label("Pick PIs")
    }

    /// Keep the submitted values, then the line to dispatch for them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let text = |id: &str| match values.get(id) {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            Some(DialogValue::Number(v)) => v.to_string(),
            _ => String::new(),
        };
        (self.name, self.r, self.l, self.s) = (text("name"), text("r"), text("l"), text("s"));
        let list = |v: &str| v.split_whitespace().collect::<String>();
        let (r, l) = (list(&self.r), list(&self.l));
        PiCurves::parse((!r.is_empty()).then_some(r.as_str()), (!l.is_empty()).then_some(l.as_str()))?.check_spirals()?;
        let sta = if self.s.is_empty() { "0".to_owned() } else { self.s.clone() };
        parse_station(&sta)?;
        let mut line = vec!["RD_ALIGNLAYOUT".to_owned()];
        // The typed form reads `_` as a space, so this is the name it saves.
        let name = self.name.split_whitespace().collect::<Vec<_>>().join(" ").replace('_', " ");
        if !name.is_empty() {
            if name.starts_with('#') || name == "*" {
                return Err(format!("'{name}' can't be an alignment name"));
            }
            if self.existing.iter().any(|e| e.eq_ignore_ascii_case(&name)) {
                return Err(format!("there is already an alignment named '{name}'"));
            }
            line.push(format!("NAME={}", name.replace(' ', "_")));
        }
        for (k, v) in [("R", r), ("L", l)] {
            if !v.is_empty() {
                line.push(format!("{k}={v}"));
            }
        }
        line.push(format!("S={sta}"));
        Ok(line.join(" "))
    }
}

impl InteractiveCommand for LayoutDialog {
    fn prompt(&self) -> String {
        match (&self.then, &self.error) {
            (Some(t), _) => t.prompt(),
            (None, Some(e)) => format!("RD_ALIGNLAYOUT  {e}. Fix the values:"),
            (None, None) => "RD_ALIGNLAYOUT  Lay out alignment:".into(),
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
    /// typed form's Enter (dispatch with `AT=`); after Cancel it ends.
    fn on_enter(&mut self) -> CommandStep {
        match &mut self.then {
            Some(t) => t.on_enter(),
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
                let opts = line.strip_prefix("RD_ALIGNLAYOUT ").unwrap_or_default().to_owned();
                self.then = Some(PickPis { picks: Vec::new(), opts });
                CommandStep::NeedPoint
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// Pick PIs in plan; Enter re-dispatches `RD_ALIGNLAYOUT AT=… <opts>`,
/// which checks the count and builds the alignment. The host offers no
/// keywords, so "Undo last PI" is a click on the last PI's mark (D4).
pub(super) struct PickPis {
    /// Picked points, drawing coordinates.
    picks: Vec<[f64; 2]>,
    opts: String,
}

impl InteractiveCommand for PickPis {
    fn prompt(&self) -> String {
        let finish = if self.picks.len() >= 2 { ", Enter to finish" } else { "" };
        let hint = if self.picks.is_empty() { "" } else { crate::station_pick::TAKE_BACK_HINT };
        format!("RD_ALIGNLAYOUT  Pick PI {}{hint}{finish}:", self.picks.len() + 1)
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        // A click on the last PI's mark takes that PI back.
        if crate::station_pick::on_last_mark(self.picks.last().map(|p| [p[0], p[1], 0.0]), pt) {
            self.picks.pop();
        } else {
            self.picks.push([pt[0], pt[1]]);
        }
        CommandStep::NeedPoint
    }
    /// Preview: the tangents so far and the one from the last PI to the
    /// cursor, and a cross on every PI (the last one red under the cursor:
    /// a click there removes it).
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        let picked: Vec<[f64; 3]> = self.picks.iter().map(|p| [p[0], p[1], 0.0]).collect();
        let mut pts = picked.clone();
        pts.push(pt);
        let mut out: Vec<PreviewWire> = pts.windows(2).map(|w| PreviewWire::line(w[0], w[1], None)).collect();
        out.extend(crate::station_pick::marks_with_take_back(&picked, pt));
        out
    }
    fn on_enter(&mut self) -> CommandStep {
        let at: Vec<String> = self.picks.iter().map(|p| format!("{},{}", p[0], p[1])).collect();
        CommandStep::Dispatch(format!("RD_ALIGNLAYOUT AT={} {}", at.join(";"), self.opts).trim().to_owned())
    }
}

/// The bare `RD_ALIGNDEFINE` dialog: name, R, L and S. OK keeps the
/// command and goes on to the object picks itself, as the typed form takes
/// them ([`PickPolyline`]), whose Enter dispatches once with `#<handles>@x,y`:
/// a dispatched line ends with an Enter that would cancel a pick it
/// started. `S=` is always written (0 when blank). Bad values reopen it
/// with the error and the values as typed.
#[derive(Default)]
struct DefineDialog {
    /// The drawing's paths, cached when the command started: the pick loop
    /// that follows gets no host to read them with.
    paths: Option<DrawnPaths>,
    /// The values shown: name, R, L, S.
    name: String,
    r: String,
    l: String,
    s: String,
    /// Delete the source objects once the alignment is made.
    delete: bool,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again, and
    /// must not get it.
    closed: bool,
    /// After OK: the object picks.
    then: Option<PickPolyline>,
}

impl DefineDialog {
    fn new(paths: DrawnPaths) -> Self {
        Self { paths: Some(paths), ..Self::default() }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("New Alignment: From Objects").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not started: {e}"), align_h: None });
        }
        let text = |id: &str, label: &str, default: &str| DialogControl::Text { id: id.into(), label: label.into(), default: default.into() };
        // The one help line: a pick follows (AGREED section 7, rule 3).
        d.with_control(DialogControl::InfoText {
            text: "Pick Objects, then pick the first object near its start, any that continue it, and press Enter. Radius and spiral take one value for every PI or one per interior PI (100,-,200); blank: none.".into(),
            align_h: None,
        })
        .with_control(text("name", "Name", &self.name))
        .with_control(text("r", "Radius (m)", &self.r))
        .with_control(text("l", "Spiral length (m)", &self.l))
        .with_control(super::dialog_rules::options_group_shown(
            vec![
                text("s", "Start station", &self.s),
                DialogControl::Checkbox {
                    id: "delete".into(),
                    label: "Delete the source objects after creating the alignment (not Civil-OCS objects or locked layers)".into(),
                    default: self.delete,
                },
            ],
            self.error.is_some() || !self.s.trim().is_empty() || self.delete,
        ))
        .submit_label("Pick Objects")
    }

    /// Keep the submitted values, then the line to dispatch for them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let text = |id: &str| match values.get(id) {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            Some(DialogValue::Number(v)) => v.to_string(),
            _ => String::new(),
        };
        (self.name, self.r, self.l, self.s) = (text("name"), text("r"), text("l"), text("s"));
        self.delete = matches!(values.get("delete"), Some(DialogValue::Bool(true)));
        let name = self.name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.starts_with('#') || name.contains('=') {
            return Err(format!("the name '{name}' can't start with # or contain ="));
        }
        let list = |v: &str| v.split_whitespace().collect::<String>();
        let mut line = vec!["RD_ALIGNDEFINE".to_owned()];
        if !name.is_empty() {
            line.push(name);
        }
        for (k, v) in [("R", list(&self.r)), ("L", list(&self.l))] {
            if !v.is_empty() {
                line.push(format!("{k}={v}"));
            }
        }
        // `nan` and `inf` parse as numbers but are not a station; a value
        // that isn't a number at all is named by the typed parser below.
        if !self.s.is_empty() && self.s.parse::<f64>().is_ok_and(|v| !v.is_finite()) {
            return Err(format!("'{}' is not a station", self.s));
        }
        line.push(format!("S={}", if self.s.is_empty() { "0" } else { &self.s }));
        if self.delete {
            line.push("DEL=on".into());
        }
        let line = line.join(" ");
        let args = DefineArgs::parse(&line["RD_ALIGNDEFINE ".len()..])?;
        if !args.sta_start.is_finite() {
            return Err(format!("'{}' is not a station", self.s));
        }
        Ok(line)
    }
}

impl InteractiveCommand for DefineDialog {
    fn prompt(&self) -> String {
        match (&self.then, &self.error) {
            (Some(t), _) => t.prompt(),
            (None, Some(e)) => format!("RD_ALIGNDEFINE  {e}. Fix the values:"),
            (None, None) => "RD_ALIGNDEFINE  Create alignment from objects:".into(),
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
    fn is_selection_gathering(&self) -> bool {
        self.then.as_ref().is_some_and(|t| t.is_selection_gathering())
    }
    fn accepts_drag_selection(&self) -> bool {
        self.then.as_ref().is_some_and(|t| t.accepts_drag_selection())
    }
    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        match &mut self.then {
            Some(t) => t.on_selection_complete(handles),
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
    /// Enter while the dialog is open keeps it; at the picks it is the
    /// typed form's Enter (dispatch, or cancel with nothing picked); after
    /// Cancel it ends.
    fn on_enter(&mut self) -> CommandStep {
        match &mut self.then {
            Some(t) => t.on_enter(),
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
                let args = line.strip_prefix("RD_ALIGNDEFINE ").unwrap_or_default().to_owned();
                self.then = Some(PickPolyline::new(args, self.paths.clone()));
                CommandStep::NeedPoint
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

pub(super) struct PickPolyline {
    args: String,
    /// The paths of the drawing this command started in (see [`DrawnPaths`]).
    paths: Option<DrawnPaths>,
    /// The first object and its pick point (drawing x, y).
    first: Option<(Handle, [f64; 2])>,
    /// Objects selected after it.
    more: Vec<Handle>,
    /// After the picks: the arrow that asks which way the alignment runs.
    direction: Option<Direction>,
}

/// Step 1 picks the first object and the point it starts near; step 2
/// gathers more objects (pick or window) until Enter.
impl InteractiveCommand for PickPolyline {
    fn prompt(&self) -> String {
        match self.first {
            None => "RD_ALIGNDEFINE  Select a polyline, line or arc near its start:".into(),
            Some(_) if self.direction.is_some() => {
                "RD_ALIGNDEFINE  The yellow arrow marks the start. Click near the end where the alignment should start, Enter to accept:".into()
            }
            Some(_) => format!("RD_ALIGNDEFINE  Select more lines, arcs or polylines that continue it ({} picked), Enter to finish:", 1 + self.more.len()),
        }
    }
    fn needs_object_pick(&self) -> bool {
        self.first.is_none()
    }
    fn on_object_pick(&mut self, handle: Handle, pt: [f64; 3]) -> CommandStep {
        self.first = Some((handle, [pt[0], pt[1]]));
        CommandStep::NeedPoint
    }
    fn is_selection_gathering(&self) -> bool {
        self.first.is_some() && self.direction.is_none()
    }
    fn accepts_drag_selection(&self) -> bool {
        self.direction.is_none()
    }
    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        self.more = handles;
        CommandStep::NeedPoint
    }
    /// A click while the arrow shows puts the start at the chain's end
    /// nearer the click; otherwise nothing. Nearest-end, not a toggle, so a
    /// click the host delivers twice still lands where the user meant.
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        if let Some(d) = &mut self.direction {
            d.start_near(pt);
        }
        CommandStep::NeedPoint
    }
    fn on_cursor_move(&mut self, _pt: [f64; 3]) -> Vec<PreviewWire> {
        self.direction.as_ref().map(Direction::wires).unwrap_or_default()
    }
    /// The first Enter after the picks shows the arrow (when the drawing's
    /// paths are known and join up); the next accepts it. Otherwise it
    /// dispatches, and the command says what is wrong with the picks.
    fn on_enter(&mut self) -> CommandStep {
        let Some((first, pt)) = self.first else { return CommandStep::Cancel };
        let handles: Vec<Handle> = std::iter::once(first).chain(self.more.iter().copied().filter(|h| *h != first)).collect();
        if self.direction.is_none() {
            if let Some(path) = drawn_chain(self.paths.as_ref(), &handles, pt) {
                self.direction = Some(Direction { path, reversed: false });
                return CommandStep::NeedPoint;
            }
        }
        let list: Vec<String> = handles.iter().map(|h| format!("{:X}", u64::from(*h))).collect();
        let rev = if self.direction.as_ref().is_some_and(|d| d.reversed) { " REV=on" } else { "" };
        CommandStep::Dispatch(format!("RD_ALIGNDEFINE #{}@{},{} {}{rev}", list.join(","), pt[0], pt[1], self.args).trim_end().to_owned())
    }
}

impl PickPolyline {
    fn new(args: String, paths: Option<DrawnPaths>) -> Self {
        Self { args, paths, first: None, more: Vec::new(), direction: None }
    }
}

/// The chain as it will run, and whether the arrow has been reversed.
struct Direction {
    path: Vec<build::Segment>,
    reversed: bool,
}

impl Direction {
    /// Runs the chain from the end nearer `pt`.
    fn start_near(&mut self, pt: [f64; 3]) {
        let (Some(first), Some(last)) = (self.path.first(), self.path.last()) else { return };
        let click = Point::new(pt[1], pt[0]);
        self.reversed = click.distance(last.end) < click.distance(first.start);
    }

    /// The chain in a highlight colour, with a ring at its start and an
    /// arrow there pointing the way the alignment runs.
    fn wires(&self) -> Vec<PreviewWire> {
        let path = if self.reversed { reverse_path(&self.path) } else { self.path.clone() };
        let pts: Vec<[f64; 3]> = path.iter().flat_map(segment_points).map(|p| [p.e, p.n, 0.0]).collect();
        let length: f64 = path.iter().map(|s| s.start.distance(s.end)).sum();
        let color = [1.0, 0.75, 0.0, 1.0];
        let mut out = Vec::new();
        if pts.len() >= 2 {
            out.push(PreviewWire::with_color(pts, color));
        }
        let first = path[0];
        let size = (length * 0.04).max(1e-6);
        let a = start_angle(&first);
        let from = [first.start.e, first.start.n, 0.0];
        let tip = [from[0] + size * 2.0 * a.cos(), from[1] + size * 2.0 * a.sin(), 0.0];
        out.push(PreviewWire::circle(from, size * 0.5, Some(color)));
        out.push(PreviewWire::line(from, tip, Some(color)));
        for side in [0.5f64, -0.5] {
            let b = a + std::f64::consts::PI + side;
            out.push(PreviewWire::line(tip, [tip[0] + size * b.cos(), tip[1] + size * b.sin(), 0.0], Some(color)));
        }
        out
    }
}

/// The segments in the opposite direction.
fn reverse_path(path: &[build::Segment]) -> Vec<build::Segment> {
    path.iter().rev().map(|s| s.reversed()).collect()
}

/// Direction of travel (radians from east) at a segment's start.
fn start_angle(s: &build::Segment) -> f64 {
    (s.end.n - s.start.n).atan2(s.end.e - s.start.e) - 2.0 * s.bulge.atan()
}

/// Points along a segment, an arc sampled about every 5° of sweep.
fn segment_points(s: &build::Segment) -> Vec<Point> {
    let chord = s.start.distance(s.end);
    if s.bulge.abs() < 1e-12 || chord < 1e-12 {
        return vec![s.start, s.end];
    }
    let theta = 4.0 * s.bulge.atan();
    let radius = chord / (2.0 * (theta.abs() / 2.0).sin());
    let (de, dn) = (s.end.e - s.start.e, s.end.n - s.start.n);
    // The centre lies left of start→end for a counter-clockwise arc, right
    // for a clockwise one, `radius·cos(sweep/2)` from the chord's midpoint.
    let off = theta.signum() * radius * (theta.abs() / 2.0).cos();
    let centre = (s.start.e + de / 2.0 - dn / chord * off, s.start.n + dn / 2.0 + de / chord * off);
    let a0 = (s.start.n - centre.1).atan2(s.start.e - centre.0);
    let steps = ((theta.abs() / 0.087).ceil() as usize).max(2);
    (0..=steps)
        .map(|i| {
            let a = a0 + theta * i as f64 / steps as f64;
            Point::new(centre.1 + radius * a.sin(), centre.0 + radius * a.cos())
        })
        .collect()
}

/// Segments of every line, arc and polyline of the drawing, by handle,
/// taken when `RD_ALIGNDEFINE` starts: the pick loop gets no host to read
/// entities with, and the direction arrow needs them. The cache belongs to
/// the command that took it, so two drawings (host tabs) can each be
/// part-way through a define: handle 5 in one names another object than
/// handle 5 in the other.
type DrawnPaths = std::sync::Arc<std::collections::HashMap<u64, Vec<build::Segment>>>;

fn cache_drawn_paths(host: &dyn HostApi) -> DrawnPaths {
    use ocs_plugin_api::host::ReaderEntityKind as K;
    let mut handles = Vec::new();
    host.document_reader().for_each_entity(&mut |e| {
        if matches!(e.kind, K::Line | K::Arc | K::Polyline) {
            handles.push(e.handle);
        }
    });
    let mut map = std::collections::HashMap::new();
    for chunk in handles.chunks(2000) {
        let Ok(entities) = host.entities_batch(chunk) else { continue };
        for (h, e) in chunk.iter().zip(entities) {
            if let Some(segs) = e.as_ref().and_then(draw::entity_segments).filter(|s| !s.is_empty()) {
                map.insert(u64::from(*h), segs);
            }
        }
    }
    std::sync::Arc::new(map)
}

/// The picked objects chained as `RD_ALIGNDEFINE` will chain them, from the
/// command's own cache; `None` when it has none, a handle is unknown, or the
/// objects don't join up.
fn drawn_chain(paths: Option<&DrawnPaths>, handles: &[Handle], pick: [f64; 2]) -> Option<Vec<build::Segment>> {
    let map = paths?;
    let pieces: Option<Vec<Vec<build::Segment>>> = handles.iter().map(|h| map.get(&u64::from(*h)).cloned()).collect();
    build::chain(&pieces?, Point::new(pick[1], pick[0]), 1e-3).ok()
}

/// Erase the picked source objects, except those on a locked layer or that
/// are Civil-OCS's own (tagged). The lines to print: what was kept and why,
/// then how many were erased.
fn erase_sources(host: &mut dyn HostApi, handles: &[Handle]) -> Vec<String> {
    let entities = match host.entities_batch(handles) {
        Ok(e) => e,
        Err(e) => return vec![format!("  Error: could not read the source objects, none deleted: {e}")],
    };
    let mut notes = Vec::new();
    let mut erased = 0;
    // One read of the layer table for the whole loop (it cannot change here).
    let locked: std::collections::HashSet<String> = if entities.iter().any(Option::is_some) {
        // The host has no call that reads layer locks but `document()`, which
        // sends the whole drawing and kills the plugin on a big one (#2531):
        // there, nothing is erased rather than guess which layers are locked.
        if let Some(bytes) = crate::draw::too_big_for_document(host) {
            return vec![format!(
                "  Kept all source objects: the drawing is too large ({} MB) to check which layers are locked. Delete them yourself.",
                bytes >> 20
            )];
        }
        host.document().layers.iter().filter(|l| l.is_locked()).map(|l| l.name.clone()).collect()
    } else {
        Default::default()
    };
    for (h, e) in handles.iter().zip(entities) {
        let Some(e) = e else { continue };
        let layer = e.common().layer.clone();
        let hex = format!("{:X}", u64::from(*h));
        if locked.contains(&layer) {
            notes.push(format!("  Kept object {hex}: its layer '{layer}' is locked."));
        } else if Tag::read(host, *h).is_some() {
            notes.push(format!("  Kept object {hex}: it belongs to a Civil-OCS object."));
        } else if host.remove_entity(*h) {
            erased += 1;
        }
    }
    notes.push(format!("  Deleted {}.", plural(erased, "source object")));
    notes
}

/// Name of the alignment from command arguments: `#<handle>` after a pick,
/// else the name itself.
pub(super) fn alignment_arg(host: &dyn HostApi, args: &str) -> Result<String, String> {
    match args.strip_prefix('#') {
        Some(hex) => picked_alignment(host, hex),
        None => Ok(args.to_owned()),
    }
}

/// `RD_ALIGNEDIT [name]`: edit an alignment's PIs in a table dialog. OK
/// writes the table (`align/<name>.pi.csv`) and applies it through
/// `RD_ALIGNREDRAW`; Cancel changes nothing. A table with changes not yet
/// applied (edited outside) opens as it is. With no name, pick the alignment
/// in the drawing.
pub fn align_edit(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.is_empty() {
            project::current(host)?;
            PickAlignment { command: "RD_ALIGNEDIT", args: String::new() }.start(host);
            return Ok(());
        }
        let name = alignment_arg(host, args)?;
        let p = project::current(host)?;
        let data = p.alignment(&name)?;
        let name = data.name.clone().unwrap_or(name);
        let a = Alignment::new(&data).map_err(|e| e.to_string())?;
        let with_sta =
            build::to_pi_table_with_stations(&a).map_err(|e| format!("'{name}' can't be edited as a PI table: {e}"))?;
        let current: Vec<_> = with_sta.iter().map(|(p, _)| *p).collect();
        let path = p.pi_table_path(&name);

        let current_rows = pitable::rows(&with_sta.iter().map(|(p, s)| (*p, Some(*s))).collect::<Vec<_>>());
        let pending = path.exists().then(|| pitable::read(&path).ok()).flatten().filter(|t| pitable::unchanged(&a, t) == Some(false));
        // A table written before the alignment last changed (the alignment
        // window's Save leaves a pending table alone) is stale: show the
        // alignment's current rows, as RD_PROFEDIT and RD_SUPEREDIT do, so
        // its OK cannot re-apply the old rows over the save.
        let stale = path.exists()
            && modified(&p.core().alignment_path(&name)).zip(modified(&path)).is_some_and(|(data, csv)| data > csv);
        let (rows, notice) = if let Some(table) = pending {
            if stale {
                host.push_output(&format!(
                    "  The PI table of '{name}' is older than the alignment (it changed after the table was written); the current rows are shown, not the table's. OK rewrites the file with them; Cancel leaves it as it is."
                ));
                if let Some(note) = untangent_note(&name, &a, &data, &current)? {
                    host.push_output(&note);
                }
                (current_rows, Some("This table file is older than the alignment: it was written before the alignment last changed, so the current rows are shown. OK rewrites the file; Cancel leaves it as it is.".to_string()))
            } else {
                host.push_output(&format!("  The table of '{name}' has changes not applied yet; opening it as it is."));
                let stations = stations_of(&data, &table);
                let pis: Vec<_> = table.iter().enumerate().map(|(i, p)| (*p, stations.as_ref().and_then(|s| s.get(i).copied()))).collect();
                (pitable::rows(&pis), None)
            }
        } else {
            if let Some(note) = untangent_note(&name, &a, &data, &current)? {
                host.push_output(&note);
            }
            (current_rows, None)
        };
        // The fingerprint of the alignment the rows came from: OK's line
        // carries it, so RD_ALIGNREDRAW refuses a table whose alignment was
        // saved while the dialog was open (the editor window's Save can, in
        // its own process).
        let expect = source_fingerprint(&[p.core().alignment_path(&name)]);
        host.start_interactive(crate::commands::polished(Box::new(AlignEditDialog {
            data,
            name,
            path,
            rows,
            error: None,
            notice,
            closed: false,
            project: Project { name: p.name.clone(), dir: p.dir.clone() },
            expect,
        })));
        Ok(())
    });
}

/// The alignment `data` rebuilt from the PIs `pis`, as `RD_ALIGNREDRAW`
/// stores it.
fn rebuilt_from_pis(data: &AlignmentData, pis: &[Pi]) -> Result<Alignment, String> {
    civil_engine::project::rebuilt_from_pis(data, pis).map(|(_, a)| a)
}

/// The note RD_ALIGNEDIT and RD_ALIGNELEMENTS print when `a`'s curves aren't
/// tangent to its lines: applying a changed table goes through the PI table,
/// which rebuilds them as tangents and curves. `None` when the geometry
/// round-trips (or a PI table can't be built, so nothing would change).
fn untangent_note(name: &str, a: &Alignment, data: &AlignmentData, pis: &[Pi]) -> Result<Option<String>, String> {
    let Ok(geom) = build::from_pis(pis) else { return Ok(None) };
    let rebuilt = Alignment::new(&AlignmentData { coord_geom: geom, ..data.clone() }).map_err(|e| e.to_string())?;
    Ok((!build::same_geometry(a, &rebuilt, 1e-3)).then(|| {
        format!("  Note: '{name}' has curves that aren't tangent to their lines. Applying a changed table rebuilds it as tangents and curves.")
    }))
}

/// Stations of the PIs `pis` once applied, if they build an alignment.
fn stations_of(data: &AlignmentData, pis: &[Pi]) -> Option<Vec<f64>> {
    let b = rebuilt_from_pis(data, pis).ok()?;
    let s: Vec<f64> = build::to_pi_table_with_stations(&b).ok()?.into_iter().map(|(_, s)| s).collect();
    (s.len() == pis.len()).then_some(s)
}

/// The RD_ALIGNEDIT table dialog. OK checks the cells and that the PIs
/// build an alignment, writes the table and dispatches `RD_ALIGNREDRAW
/// <name>`, which applies it as for a table edited outside. A bad table
/// opens the dialog again with the error and the rows as typed, and the
/// alignment stays as it was.
struct AlignEditDialog {
    data: AlignmentData,
    name: String,
    path: std::path::PathBuf,
    rows: Vec<Vec<String>>,
    error: Option<String>,
    /// Shown inside the dialog: why these rows (the alignment changed while
    /// it was open, and the current rows replaced the stale ones).
    notice: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
    /// The project, to see whether the alignment changed while the dialog was
    /// open (the alignment window saves in its own process).
    project: Project,
    /// The alignment file's fingerprint at open; OK's line carries it and the
    /// apply refuses a file that changed since.
    expect: String,
}

impl AlignEditDialog {
    /// Check the submitted rows; on success, the table to write and apply.
    fn check(&self, rows: &[Vec<String>]) -> Result<Vec<(Pi, f64)>, String> {
        let pis = pitable::from_rows(rows)?;
        civil_engine::project::checked_pi_table(&self.data, &pis)
    }

    /// Read the alignment as it is now into the dialog, so its current rows
    /// are shown; what OK writes and dispatches is rebuilt from them.
    fn reload(&mut self) -> Result<(), String> {
        let current = self.project.alignment(&self.name)?;
        let name = current.name.clone().unwrap_or_else(|| self.name.clone());
        let a = Alignment::new(&current).map_err(|e| format!("'{name}' doesn't build now: {e}"))?;
        let with_sta = build::to_pi_table_with_stations(&a).map_err(|e| format!("'{name}' can't be edited as a PI table: {e}"))?;
        self.rows = pitable::rows(&with_sta.iter().map(|(p, s)| (*p, Some(*s))).collect::<Vec<_>>());
        self.expect = source_fingerprint(&[self.project.core().alignment_path(&name)]);
        self.name = name;
        self.data = current;
        self.error = Some(format!(
            "The alignment '{}' changed while this dialog was open (the alignment window's Save or a command wrote it); nothing was applied.",
            self.name
        ));
        self.notice = Some("The current rows are shown; the rows typed here were not applied. OK applies them as they are.".to_owned());
        Ok(())
    }
}

impl InteractiveCommand for AlignEditDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_ALIGNEDIT  {e}. Fix the table:"),
            None => format!("RD_ALIGNEDIT  PI table of '{}':", self.name),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// After a pick, the host ends the dispatched line with an Enter: keep
    /// the dialog.
    fn on_enter(&mut self) -> CommandStep {
        CommandStep::NeedPoint
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| align_edit_dialog(&self.name, &self.rows, self.error.as_deref(), self.notice.as_deref()))
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.closed = true;
            return CommandStep::Done;
        };
        let Some(DialogValue::Table(rows)) = values.get("pis") else {
            self.closed = true;
            return CommandStep::Done;
        };
        // RD_ALIGNREDRAW reads a name starting with # as a picked object.
        if self.name.starts_with('#') {
            self.error = Some(format!("'{}': the redraw line would read this name as a pick; rename the alignment first", self.name));
            return CommandStep::NeedPoint;
        }
        // Nothing is applied over a change made in another process while the
        // dialog was open (the alignment window's Save); the current rows
        // replace the stale ones on screen.
        if self.project.alignment(&self.name).ok().as_ref() != Some(&self.data) {
            if let Err(e) = self.reload() {
                self.error = Some(format!(
                    "The alignment '{}' changed while this dialog was open and cannot be read now: {e}. Nothing was applied.",
                    self.name
                ));
            }
            return CommandStep::NeedPoint;
        }
        let result = self.check(rows).and_then(|t| pitable::write(&self.path, &t));
        match result {
            Ok(()) => {
                self.closed = true;
                // TABLE= is the file just written: a refused apply removes
                // it, so it cannot be applied later over the change.
                let table = source_fingerprint(&[self.path.clone()]);
                CommandStep::Dispatch(format!("RD_ALIGNREDRAW {} EXPECT={} TABLE={table}", self.name, self.expect))
            }
            Err(e) => {
                // Renumber the kept rows so "PI n" in the error is the row
                // that shows n.
                self.rows = rows
                    .iter()
                    .filter(|r| !pitable::is_blank(r))
                    .enumerate()
                    .map(|(i, r)| {
                        let mut r = r.clone();
                        r.resize(pitable::HEADERS.len(), String::new());
                        r[0] = (i + 1).to_string();
                        r
                    })
                    .collect();
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// The RD_ALIGNEDIT dialog: one row per PI; rows can be added and deleted.
fn align_edit_dialog(name: &str, rows: &[Vec<String>], error: Option<&str>, notice: Option<&str>) -> DialogDef {
    let mut d = DialogDef::new(format!("PI table of '{name}'")).width(720.0);
    if let Some(e) = error {
        d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}. The alignment is unchanged."), align_h: None });
    }
    if let Some(n) = notice {
        d = d.with_control(DialogControl::InfoText { text: n.to_owned(), align_h: None });
    }
    d.with_control(DialogControl::InfoText {
        text: "An empty or 0 radius is an angle point; an empty spiral length, no spiral. PI and Station are for reading: stations are recomputed on OK.".into(),
        align_h: None,
    })
    .with_control(DialogControl::Table {
        id: "pis".into(),
        label: None,
        headers: pitable::HEADERS.iter().map(|h| h.to_string()).collect(),
        rows: rows.to_vec(),
        allow_add: true,
        allow_delete: true,
    })
}

// ── Element grid (W11 step 1) ──────────────────────────────────────────

/// Column headers of the RD_ALIGNELEMENTS grid: one row per element.
const ELEMENT_HEADERS: [&str; 7] = ["Type", "Start station", "End station", "Length", "Radius", "Spiral A", "Delta"];

const COL_LENGTH: usize = 3;
const COL_RADIUS: usize = 4;

/// What an element-grid row is, and the PI its editable cell belongs to
/// (index into the alignment's PI list).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ElementRowKind {
    Line,
    Curve(usize),
    SpiralIn(usize),
    SpiralOut(usize),
}

impl ElementRowKind {
    fn type_name(self) -> &'static str {
        match self {
            Self::Line => "Line",
            Self::Curve(_) => "Curve",
            Self::SpiralIn(_) | Self::SpiralOut(_) => "Spiral",
        }
    }

    /// The only cell a row lets the user change: a curve's radius or a
    /// spiral's length. Every other cell is put back.
    fn editable(self) -> Option<usize> {
        match self {
            Self::Line => None,
            Self::Curve(_) => Some(COL_RADIUS),
            Self::SpiralIn(_) | Self::SpiralOut(_) => Some(COL_LENGTH),
        }
    }
}

/// Which value an editable cell sets on its PI.
#[derive(Clone, Copy)]
enum EditCell {
    Radius,
    SpiralIn,
    SpiralOut,
}

/// Start and end station of an element as displayed, the end through the
/// station equations as `RD_ALIGNINQ` does.
fn element_stations(a: &Alignment, e: &Element) -> (String, String) {
    let st = |d: f64| draw::format_station(a.internal_to_station(a.station_to_internal(e.sta_start()) + d), 2);
    (st(0.0), st(e.length()))
}

/// One grid row's cells, in [`ELEMENT_HEADERS`] order.
fn element_row(a: &Alignment, e: &Element) -> Vec<String> {
    let (start, end) = element_stations(a, e);
    let num = |v: f64| if v.is_finite() { pitable::fmt(v) } else { String::new() };
    match e {
        Element::Line(l) => vec!["Line".into(), start, end, num(l.length), String::new(), String::new(), String::new()],
        Element::Curve(c) => {
            vec!["Curve".into(), start, end, num(c.length), num(c.radius), String::new(), report::dms(c.delta.to_degrees())]
        }
        Element::Spiral(s) => {
            // The radius at the sharp end: radius_end for an entry spiral,
            // radius_start for an exit spiral.
            let radius = if s.radius_end.is_finite() { s.radius_end } else { s.radius_start };
            vec!["Spiral".into(), start, end, num(s.length), num(radius), num(s.constant), report::dms(s.theta.to_degrees())]
        }
    }
}

/// The grid rows and what each edits, walking the elements as
/// [`build::to_pis_with_stations`] does: `pis[0]` is the start, every curve
/// group (spiral in, curve, spiral out) is one PI, and two touching lines
/// make an angle-point PI.
fn element_grid(a: &Alignment) -> Result<(Vec<Vec<String>>, Vec<ElementRowKind>), String> {
    let mut rows = Vec::new();
    let mut kinds = Vec::new();
    let els = &a.elements;
    let mut next_pi = 1usize;
    let mut i = 0;
    while i < els.len() {
        match &els[i] {
            Element::Line(_) => {
                rows.push(element_row(a, &els[i]));
                kinds.push(ElementRowKind::Line);
                if matches!(els.get(i + 1), Some(Element::Line(_))) {
                    next_pi += 1;
                }
                i += 1;
            }
            Element::Curve(_) => {
                let pi = next_pi;
                rows.push(element_row(a, &els[i]));
                kinds.push(ElementRowKind::Curve(pi));
                next_pi += 1;
                i += 1;
                if let Some(Element::Spiral(s)) = els.get(i) {
                    if s.radius_start.is_finite() {
                        rows.push(element_row(a, &els[i]));
                        kinds.push(ElementRowKind::SpiralOut(pi));
                        i += 1;
                    }
                }
            }
            Element::Spiral(s) => {
                if s.radius_start.is_finite() {
                    return Err(format!("Element {} is a spiral that doesn't start from a tangent", i + 1));
                }
                let pi = next_pi;
                rows.push(element_row(a, &els[i]));
                kinds.push(ElementRowKind::SpiralIn(pi));
                i += 1;
                if !matches!(els.get(i), Some(Element::Curve(_))) {
                    return Err(format!("Element {i} is a spiral without a curve after it"));
                }
                rows.push(element_row(a, &els[i]));
                kinds.push(ElementRowKind::Curve(pi));
                next_pi += 1;
                i += 1;
                if let Some(Element::Spiral(s)) = els.get(i) {
                    if s.radius_start.is_finite() {
                        rows.push(element_row(a, &els[i]));
                        kinds.push(ElementRowKind::SpiralOut(pi));
                        i += 1;
                    }
                }
            }
        }
    }
    Ok((rows, kinds))
}

/// A curve radius cell: empty or 0 is no curve (an angle point), as in the
/// PI table.
fn element_radius(v: &str, at: &str) -> Result<Option<f64>, String> {
    match v {
        "" => Ok(None),
        _ => match v.parse::<f64>() {
            Ok(r) if r < 0.0 => Err(format!("{at}: negative radius")),
            Ok(0.0) => Ok(None),
            Ok(r) if r.is_finite() => Ok(Some(r)),
            _ => Err(format!("{at}: radius '{v}' is not a number")),
        },
    }
}

/// A spiral length cell: empty or 0 is no spiral, as in the PI table.
fn element_length(v: &str, at: &str) -> Result<f64, String> {
    match v {
        "" => Ok(0.0),
        _ => match v.parse::<f64>() {
            Ok(l) if l >= 0.0 && l.is_finite() => Ok(l),
            _ => Err(format!("{at}: length '{v}' is not a length")),
        },
    }
}

/// `RD_ALIGNELEMENTS [name]`: edit an alignment's lines, curves and spirals
/// in a table dialog. Only a curve's radius and a spiral's length can be
/// changed; OK saves through the PI table (`align/<name>.pi.csv`) and applies
/// it with `RD_ALIGNREDRAW`, the path RD_ALIGNEDIT uses. With no name, pick
/// the alignment in the drawing.
pub fn align_elements(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.is_empty() {
            project::current(host)?;
            PickAlignment { command: "RD_ALIGNELEMENTS", args: String::new() }.start(host);
            return Ok(());
        }
        let name = alignment_arg(host, args)?;
        let p = project::current(host)?;
        let data = p.alignment(&name)?;
        let name = data.name.clone().unwrap_or(name);
        let a = Alignment::new(&data).map_err(|e| e.to_string())?;
        let path = p.pi_table_path(&name);
        let current = build::to_pis(&a).map_err(|e| format!("'{name}' can't be edited as an element grid: {e}"))?;

        // A PI table changed outside but not applied yet is what RD_ALIGNEDIT
        // shows and RD_ALIGNREDRAW would apply: show its elements too. The
        // same table written as one row with two curves or as the older two
        // rows is not a change.
        let pending = path.exists().then(|| pitable::read(&path).ok()).flatten().filter(|t| pitable::unchanged(&a, t) == Some(false));
        // A table written before the alignment last changed is stale: show
        // the current elements, as RD_ALIGNEDIT does with its rows.
        let stale = path.exists()
            && modified(&p.core().alignment_path(&name)).zip(modified(&path)).is_some_and(|(data, csv)| data > csv);
        let (shown, notice) = match &pending {
            Some(_) if stale => {
                host.push_output(&format!(
                    "  The PI table of '{name}' is older than the alignment (it changed after the table was written); the current elements are shown, not the table's. OK rewrites the file with them; Cancel leaves it as it is."
                ));
                if let Some(note) = untangent_note(&name, &a, &data, &current)? {
                    host.push_output(&note);
                }
                (a, Some("This PI table file is older than the alignment: it was written before the alignment last changed, so the current elements are shown. OK rewrites the file; Cancel leaves it as it is.".to_string()))
            }
            Some(table) => {
                host.push_output(&format!("  The PI table of '{name}' has changes not applied yet; their elements are shown."));
                (
                    rebuilt_from_pis(&data, table).map_err(|e| format!("'{name}' has PI table changes that don't build: {e}"))?,
                    None,
                )
            }
            None => {
                // Applying an edit through the PI table would rebuild the
                // curves as tangents: say so, as RD_ALIGNEDIT does.
                if let Some(note) = untangent_note(&name, &a, &data, &current)? {
                    host.push_output(&note);
                }
                (a, None)
            }
        };
        let with_sta = build::to_pis_with_stations(&shown).map_err(|e| format!("'{name}' can't be edited as an element grid: {e}"))?;
        let (rows, kinds) = element_grid(&shown)?;
        let pis = with_sta.into_iter().map(|(pi, _)| pi).collect();
        // The fingerprint of the alignment the grid came from: OK's line
        // carries it, so RD_ALIGNREDRAW refuses a table whose alignment was
        // saved while the dialog was open (the editor window's Save can, in
        // its own process).
        let expect = source_fingerprint(&[p.core().alignment_path(&name)]);
        host.start_interactive(crate::commands::polished(Box::new(AlignElementsDialog {
            data,
            name,
            path,
            pis,
            rows,
            kinds,
            error: None,
            notice,
            closed: false,
            project: Project { name: p.name.clone(), dir: p.dir.clone() },
            expect,
        })));
        Ok(())
    });
}

/// The RD_ALIGNELEMENTS table dialog. OK reads only the curve-radius and
/// spiral-length cells (the others are put back), checks that the PIs build,
/// writes the PI table and dispatches `RD_ALIGNREDRAW <name>`, so an edit
/// takes the same path as the same change made in RD_ALIGNEDIT.
struct AlignElementsDialog {
    data: AlignmentData,
    name: String,
    path: std::path::PathBuf,
    /// The PIs the rows were built from (the pending table's, when there is one).
    pis: Vec<Pi>,
    rows: Vec<Vec<String>>,
    kinds: Vec<ElementRowKind>,
    error: Option<String>,
    /// Shown inside the dialog: why these rows (the alignment changed while
    /// it was open, and the current elements replaced the stale ones).
    notice: Option<String>,
    /// OK or Cancel was given (see `AlignEditDialog`).
    closed: bool,
    /// The project, to see whether the alignment changed while the dialog was
    /// open (the alignment window saves in its own process).
    project: Project,
    /// The alignment file's fingerprint at open; OK's line carries it and the
    /// apply refuses a file that changed since.
    expect: String,
}

impl AlignElementsDialog {
    /// Read the alignment as it is now into the dialog, so its current
    /// elements are shown; what OK writes and dispatches is rebuilt from them.
    fn reload(&mut self) -> Result<(), String> {
        let current = self.project.alignment(&self.name)?;
        let name = current.name.clone().unwrap_or_else(|| self.name.clone());
        let a = Alignment::new(&current).map_err(|e| format!("'{name}' doesn't build now: {e}"))?;
        let pis = build::to_pis(&a).map_err(|e| format!("'{name}' can't be edited as an element grid: {e}"))?;
        let (rows, kinds) = element_grid(&a)?;
        self.expect = source_fingerprint(&[self.project.core().alignment_path(&name)]);
        self.rows = rows;
        self.kinds = kinds;
        self.pis = pis;
        self.name = name;
        self.data = current;
        self.error = Some(format!(
            "The alignment '{}' changed while this dialog was open (the alignment window's Save or a command wrote it); nothing was applied.",
            self.name
        ));
        self.notice = Some("The current elements are shown; the values typed here were not applied. OK applies them as they are.".to_owned());
        Ok(())
    }
    /// Check the submitted rows; on success, the table to write and apply.
    fn check(&self, rows: &[Vec<String>]) -> Result<Vec<(Pi, f64)>, String> {
        if rows.len() != self.kinds.len() {
            return Err("the grid has one row per element and elements can't be added or cut here (use RD_ALIGNEDIT to add or delete a PI)".to_owned());
        }
        let mut pis = self.pis.clone();
        for (i, (row, kind)) in rows.iter().zip(&self.kinds).enumerate() {
            let at = format!("Element {} ({})", i + 1, kind.type_name());
            let cell = |col: usize| row.get(col).map(|c| c.trim().replace(',', ".")).unwrap_or_default();
            let (pi, edit) = match *kind {
                ElementRowKind::Line => continue,
                ElementRowKind::Curve(pi) => (pi, EditCell::Radius),
                ElementRowKind::SpiralIn(pi) => (pi, EditCell::SpiralIn),
                ElementRowKind::SpiralOut(pi) => (pi, EditCell::SpiralOut),
            };
            let Some(p) = pis.get_mut(pi) else { return Err(format!("{at}: the row has no PI")) };
            match edit {
                EditCell::Radius => p.radius = element_radius(&cell(COL_RADIUS), &at)?,
                EditCell::SpiralIn => p.spiral_in = element_length(&cell(COL_LENGTH), &at)?,
                EditCell::SpiralOut => p.spiral_out = element_length(&cell(COL_LENGTH), &at)?,
            }
        }
        let b = rebuilt_from_pis(&self.data, &pis)?;
        let with_sta = build::to_pis_with_stations(&b).map_err(|e| e.to_string())?;
        let stations = (with_sta.len() == pis.len()).then(|| with_sta.iter().map(|(_, s)| *s).collect::<Vec<_>>());
        Ok(pis.iter().enumerate().map(|(i, p)| (*p, stations.as_ref().map_or(0.0, |s| s[i]))).collect())
    }

    /// Keep the typed editable cells and put every other cell back. A row
    /// count the grid can't have leaves the shown rows alone.
    fn put_back(&mut self, rows: &[Vec<String>]) {
        if rows.len() != self.rows.len() {
            return;
        }
        for (i, (row, kind)) in self.rows.iter_mut().zip(&self.kinds).enumerate() {
            let Some(col) = kind.editable() else { continue };
            if let Some(value) = rows.get(i).and_then(|r| r.get(col)) {
                row[col] = value.clone();
            }
        }
    }
}

impl InteractiveCommand for AlignElementsDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_ALIGNELEMENTS  {e}. Fix the grid:"),
            None => format!("RD_ALIGNELEMENTS  Elements of '{}':", self.name),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// After a pick, the host ends the dispatched line with an Enter: keep
    /// the dialog.
    fn on_enter(&mut self) -> CommandStep {
        CommandStep::NeedPoint
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| align_elements_dialog(&self.name, &self.rows, self.error.as_deref(), self.notice.as_deref()))
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.closed = true;
            return CommandStep::Done;
        };
        let Some(DialogValue::Table(rows)) = values.get("elements") else {
            self.closed = true;
            return CommandStep::Done;
        };
        // RD_ALIGNREDRAW reads a name starting with # as a picked object.
        if self.name.starts_with('#') {
            self.error = Some(format!("'{}': the redraw line would read this name as a pick; rename the alignment first", self.name));
            return CommandStep::NeedPoint;
        }
        // Nothing is applied over a change made in another process while the
        // dialog was open (the alignment window's Save); the current elements
        // replace the stale ones on screen.
        if self.project.alignment(&self.name).ok().as_ref() != Some(&self.data) {
            if let Err(e) = self.reload() {
                self.error = Some(format!(
                    "The alignment '{}' changed while this dialog was open and cannot be read now: {e}. Nothing was applied.",
                    self.name
                ));
            }
            return CommandStep::NeedPoint;
        }
        match self.check(rows).and_then(|t| pitable::write(&self.path, &t)) {
            Ok(()) => {
                self.closed = true;
                // TABLE= is the file just written (see AlignEditDialog).
                let table = source_fingerprint(&[self.path.clone()]);
                CommandStep::Dispatch(format!("RD_ALIGNREDRAW {} EXPECT={} TABLE={table}", self.name, self.expect))
            }
            Err(e) => {
                self.put_back(rows);
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// The RD_ALIGNELEMENTS dialog: one row per line, curve and spiral.
fn align_elements_dialog(name: &str, rows: &[Vec<String>], error: Option<&str>, notice: Option<&str>) -> DialogDef {
    let mut d = DialogDef::new(format!("Elements of '{name}'")).width(780.0);
    if let Some(e) = error {
        d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}. The alignment is unchanged."), align_h: None });
    }
    if let Some(n) = notice {
        d = d.with_control(DialogControl::InfoText { text: n.to_owned(), align_h: None });
    }
    d.with_control(DialogControl::InfoText {
        text: "One row per line, curve and spiral. Only a curve's Radius and a spiral's Length can be changed; \
               the other cells are put back. OK applies the grid through the alignment's PI table, as RD_ALIGNEDIT does."
            .into(),
        align_h: None,
    })
    .with_control(DialogControl::Table {
        id: "elements".into(),
        label: None,
        headers: ELEMENT_HEADERS.iter().map(|h| h.to_string()).collect(),
        rows: rows.to_vec(),
        allow_add: false,
        allow_delete: false,
    })
}

/// `RD_ALIGNREDRAW [name]`: apply the alignment's PI table if it was changed
/// (rebuild, save to the project), then redraw it. With no name, pick it.
/// A trailing `EXPECT=<fingerprint>` (the table dialogs' OK line) refuses a
/// table whose alignment file changed since the dialog opened it.
pub fn align_redraw(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // The table dialog's OK carries EXPECT= (the alignment file its rows
        // were built from) and TABLE= (the table file it wrote).
        let DialogTokens { args, expect, table } = split_dialog_tokens(args)?;
        if args.is_empty() {
            project::current(host)?;
            PickAlignment { command: "RD_ALIGNREDRAW", args: String::new() }.start(host);
            return Ok(());
        }
        let name = alignment_arg(host, args)?;
        let p = project::current(host)?;
        let data = p.alignment(&name)?;
        let name = data.name.clone().unwrap_or(name);
        if let Some(expect) = expect.as_deref() {
            let now = source_fingerprint(&[p.core().alignment_path(&name)]);
            if now != expect {
                let note = drop_unapplied_table(&p.pi_table_path(&name), table.as_deref());
                return Err(format!(
                    "The alignment '{name}' changed while its table was open in the dialog (the alignment window's Save or a command wrote it); nothing was applied.{note} Open it again with RD_ALIGNEDIT {name} to get the current rows."
                ));
            }
        }
        let core = p.core();
        // An alignment that has no PI table form can't have been edited.
        let changed = core.changed_pi_table(&name, &data)?;

        let Some(table) = changed else {
            host.push_undo(&undo_cmd("RD_ALIGNREDRAW"));
            draw_alignment(host, &data)?;
            refresh_dependents(host, &p, &name);
            host.bump_geometry();
            host.set_dirty();
            host.push_info(&format!("Civil-OCS: redrew '{name}' (its PI table has no changes)."));
            return Ok(());
        };
        // A table written before the alignment last changed would apply as a
        // hand edit and revert that change (the alignment window's Save
        // leaves a pending table alone): refuse it, as RD_PROFAPPLY and
        // RD_SUPERAPPLY do. The dialog's line carries EXPECT=, and its
        // fingerprints already catch that race.
        if expect.is_none()
            && modified(&core.alignment_path(&name)).zip(modified(&p.pi_table_path(&name))).is_some_and(|(data, csv)| data > csv)
        {
            return Err(format!(
                "The PI table of '{name}' is older than the alignment (it changed after the table was written), so it was not applied. Open it again with RD_ALIGNEDIT {name} to get the current rows, or delete the table to keep the alignment as it is."
            ));
        }

        let applied = core.pi_table_rebuild(&data, &table)?;
        // Editing an offset's own PIs makes it an alignment of its own.
        if let Some(parent) = &applied.unlinked_from {
            host.push_output(&say_the_buttons(&format!("  '{name}' no longer follows '{parent}': its PI table was edited (RD_ALIGNWIDEN widens an offset that keeps following).")));
        }
        let b = Alignment::new(&applied.data).map_err(|e| e.to_string())?;
        // Through the version history, as the editor's Save, the PI grips and
        // the PI tools are: existing-ground profiles are re-sampled and the
        // corridors that use the alignment are marked out of date (then
        // rebuilt below). A direct save would leave both stale.
        let recorded = history::apply_drawn(&p.core(), &name, &applied.data, "Redraw alignment from its PI table")?;
        pitable::write(&p.pi_table_path(&name), &applied.table)?;
        if !recorded.applied.resampled.is_empty() {
            host.push_output(&format!("  Re-sampled {}.", plural(recorded.applied.resampled.len(), "existing-ground profile")));
        }
        for s in &recorded.applied.skipped {
            host.push_output(&format!("  warning: profile '{}' not re-sampled: {}", s.name, s.reason));
        }
        host.push_undo(&undo_cmd("RD_ALIGNREDRAW"));
        draw_alignment(host, &applied.data)?;
        update_offsets(host, &p, &name);
        super::profile::redraw_drawn_views(host, &p, &recorded.save.alignments);
        host.bump_geometry();
        host.set_dirty();
        let curves = applied.curves;
        host.push_info(&format!(
            "Civil-OCS: updated '{name}' from its PI table: {} PIs, {curves} curves, {} to {}.",
            applied.table.len(),
            draw::format_station(b.sta_start, 2),
            draw::format_station(b.sta_end(), 2),
        ));
        Ok(())
    });
}

// ── PI editing by picking in plan (Civil 3D's Insert/Delete/Move PI) ────

/// `RD_STAOFF`: pick a drawn alignment, then pick points to report their
/// station and offset. `RD_STAOFF <name>` skips the pick.
///
/// Interactive steps can't reach the host under API 13, so each step
/// re-dispatches the command with what it collected:
/// `RD_STAOFF #<handle>` after the pick, `RD_STAOFF @<x>,<y> <name>` per point.
pub fn sta_off(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let (opts, hex, rest) = split_args(args);
        if let Some((k, _)) = opts.iter().find(|(k, _)| k != "AT") {
            return Err(format!("Unknown option '{k}' (AT)"));
        }
        let name = match (hex, rest.is_empty()) {
            (Some(h), _) => picked_alignment(host, &h)?,
            (None, false) => rest,
            (None, true) => {
                project::current(host)?;
                pick_first(host, "RD_STAOFF", AN_ALIGNMENT, PickPoints::new(String::new(), None, "RD_STAOFF"));
                return Ok(());
            }
        };
        let a = load(host, &name)?;
        let label = a.name.clone().unwrap_or(name);
        // Each click of the loop below comes back as one `AT=` line.
        if let Some((_, at)) = opts.iter().find(|(k, _)| k == "AT") {
            let pt = xy_point("AT", at)?;
            match a.station_offset(pt) {
                Some((s, o)) => {
                    let side = if o < 0.0 { "L" } else if o > 0.0 { "R" } else { "" };
                    host.push_output(&format!(
                        "{label}: station {}  offset {:.3} {side}",
                        draw::format_station(s, 2),
                        o.abs()
                    ));
                }
                None => host.push_output(&format!("{label}: point is not beside the alignment")),
            }
            return Ok(());
        }
        let h = project::current(host).map(|p| p.label_set_for(&label).text_height).unwrap_or(0.0);
        host.start_interactive(crate::commands::polished(Box::new(PickPoints::new(label.clone(), Some(a), "RD_STAOFF").with_readout(h))));
        Ok(())
    });
}

/// `RD_ALIGNINQ [alignment] [AT=x,y]`: Civil 3D's alignment inquiry. Pick
/// the alignment, then a point near an element; it prints the element's
/// parameters (stations, coordinates, length, direction; radius, Δ,
/// tangent, chord, external, mid-ordinate, centre; spiral A, radii, turn,
/// local X/Y) and the deflection to the next element.
pub fn align_inq(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let (opts, hex, rest) = split_args(args);
        if hex.is_none() && rest.is_empty() && opts.is_empty() {
            project::current(host)?;
            PickAlignmentThenPoint::new("RD_ALIGNINQ", String::new(), "Pick a point near an element:", false).start(host);
            return Ok(());
        }
        let Some(name) = alignment_or_pick(host, "RD_ALIGNINQ", &opts, hex, rest)? else { return Ok(()) };
        let a = load(host, &name)?;
        let name = a.name.clone().unwrap_or(name);
        let mut at = None;
        for (k, v) in &opts {
            match k.as_str() {
                "AT" => {
                    let (x, y) = v.split_once([',', ':']).ok_or_else(|| format!("AT={v}: write AT=x,y"))?;
                    let num = |t: &str| t.trim().parse::<f64>().ok().filter(|v| v.is_finite());
                    let (Some(x), Some(y)) = (num(x), num(y)) else { return Err(format!("AT={v}: write AT=x,y")) };
                    at = Some(Point::new(y, x));
                }
                _ => return Err(format!("Unknown option '{k}' (AT)")),
            }
        }
        let Some(pt) = at else {
            host.start_interactive(crate::commands::polished(Box::new(PickPoints::new(name, Some(a), "RD_ALIGNINQ"))));
            return Ok(());
        };
        let (s, _) = a.station_offset(pt).ok_or_else(|| format!("That point is not beside '{name}'."))?;
        let si = a.station_to_internal(s);
        let i = a
            .elements
            .iter()
            .position(|e| {
                let s0 = a.station_to_internal(e.sta_start());
                s0 - 1e-9 <= si && si <= s0 + e.length() + 1e-9
            })
            .ok_or_else(|| format!("No element of '{name}' at {}", draw::format_station(s, 2)))?;
        let rows = report::element_info(&a, i).expect("index from the elements");
        host.push_output(&format!("  {name} at {}:", draw::format_station(s, 2)));
        for (k, v) in &rows {
            host.push_output(&format!("    {k}: {v}"));
        }
        host.push_info(&format!("Civil-OCS: '{name}' element {}: {}.", i + 1, rows[0].1));
        Ok(())
    });
}

/// `RD_ALIGNLIST`: the project's alignments with their stations, length,
/// elements, the alignment each offset follows, and whether it is drawn
/// here (Civil 3D's Prospector list).
pub fn align_list(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if !args.trim().is_empty() {
            return Err(format!("RD_ALIGNLIST takes no options (got '{}')", args.trim()));
        }
        let p = project::current(host)?;
        let list = p.alignments();
        if list.is_empty() {
            return Err(format!("Project '{}' has no alignments. Import some with RD_LANDXMLIMPORT.", p.name));
        }
        let drawn = draw::drawn_alignments(host);
        host.push_output(&format!("Alignments in '{}':", p.name));
        for d in &list {
            let name = d.name.clone().unwrap_or_default();
            let line = match Alignment::new(d) {
                Ok(a) => {
                    let count = |t: &str| a.elements.iter().filter(|e| e.type_name() == t).count();
                    format!(
                        "{} to {}, {:.3} m, {} lines, {} curves, {} spirals{}",
                        draw::format_station(a.sta_start, 2),
                        draw::format_station(a.sta_end(), 2),
                        a.length,
                        count("Line"),
                        count("Curve"),
                        count("Spiral"),
                        if a.station_equations.is_empty() { String::new() } else { format!(", {} equations", a.station_equations.len()) }
                    )
                }
                Err(e) => format!("does not build: {e}"),
            };
            let link = d.offset_of.as_ref().map(|l| format!(", offset {} of '{}'", l.offset, l.parent)).unwrap_or_default();
            let here = if drawn.iter().any(|n| n.eq_ignore_ascii_case(&name)) { ", drawn" } else { "" };
            host.push_output(&format!("  {name} ({}): {line}{link}{here}", d.kind().label()));
        }
        host.push_info(&format!("Civil-OCS: {}.", plural(list.len(), "alignment")));
        Ok(())
    });
}

/// `RD_ALIGNSTATION <name> [S=<start>] [EQ=<back>:<ahead>]... [DEL=<n>|DEL=*]`:
/// Civil 3D's Station Control. `S=` sets the start station; `EQ=` adds a
/// station equation where the station is `back` (with the new start station
/// and the equations before it), making it `ahead` from there; `DEL=` removes
/// equation n (as listed) or all. Equations stay where they are along the
/// alignment when the start station changes, and the offsets that follow it
/// keep their ranges in the same place on the ground. No options lists the
/// stationing; the name is matched with `_` as a space. With no name, a
/// dialog of the stationing (or, with no alignment in the project, pick one).
pub fn align_station(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.is_empty() {
            let p = project::current(host)?;
            match StationDialog::from_project(&p) {
                Some(d) => host.start_interactive(crate::commands::polished(Box::new(d))),
                None => PickAlignment { command: "RD_ALIGNSTATION", args: String::new() }.start(host),
            }
            return Ok(());
        }
        let (mut name, mut edits) = (Vec::new(), StationEdits::default());
        for tok in args.split_whitespace() {
            match tok.split_once('=') {
                Some((k, v)) if k.eq_ignore_ascii_case("S") => edits.start = Some(parse_station(v)?),
                Some((k, v)) if k.eq_ignore_ascii_case("EQ") => {
                    let (b, a) = v.split_once(':').ok_or_else(|| format!("EQ={v}: write EQ=<back>:<ahead>, e.g. EQ=1+250:2+000"))?;
                    edits.adds.push((parse_station(b)?, parse_station(a)?));
                }
                Some((k, "*")) if k.eq_ignore_ascii_case("DEL") => edits.del_all = true,
                Some((k, v)) if k.eq_ignore_ascii_case("DEL") => {
                    edits.dels.push(v.parse::<usize>().ok().filter(|n| *n > 0).ok_or_else(|| format!("DEL={v}: give an equation number"))?)
                }
                _ => name.push(tok),
            }
        }
        let name = alignment_arg(host, &name.join(" "))?;
        let p = project::current(host)?;
        let data = p.alignment(&name)?;
        let name = data.name.clone().unwrap_or(name);
        if edits.is_empty() {
            let a = Alignment::new(&data).map_err(|e| e.to_string())?;
            list_stationing(host, &name, &a);
            return Ok(());
        }
        let new = restationed(&data, &name, edits)?;
        let b = Alignment::new(&new).map_err(|e| e.to_string())?;
        let old = Alignment::new(&data).map_err(|e| e.to_string())?;
        // The offsets keep their place on the ground: their link stations go
        // to the new stationing before the save rebuilds them, so their
        // existing-ground profiles are sampled there and not at the old
        // stations read on the new stationing.
        let mut adjust = Vec::new();
        restationed_offsets(&p.core(), &name, &old, &b, 0, &mut adjust);
        // Through the version history, as the PI tools are: existing-ground
        // profiles are re-sampled and the corridors that use the alignment
        // are marked out of date. A direct save would leave both stale.
        let recorded = history::apply_drawn_adjusting(&p.core(), &name, &new, "Restation the alignment", &adjust)?;
        report_resampled(host, &recorded.applied);
        warn_design_profiles_kept(host, &recorded.applied.review, "restationing does not move it");
        host.push_undo(&undo_cmd("RD_ALIGNSTATION"));
        draw_alignment(host, &new)?;
        update_offsets(host, &p, &name);
        super::profile::redraw_drawn_views(host, &p, &recorded.save.alignments);
        host.bump_geometry();
        host.set_dirty();
        list_stationing(host, &name, &b);
        host.push_info(&format!("Civil-OCS: restationed '{name}'."));
        Ok(())
    });
}

/// The `RD_ALIGNSTATION` options: start station, equations to add
/// (displayed back and ahead stations), numbers to remove, or all.
#[derive(Default)]
struct StationEdits {
    start: Option<f64>,
    adds: Vec<(f64, f64)>,
    dels: Vec<usize>,
    del_all: bool,
}

impl StationEdits {
    fn is_empty(&self) -> bool {
        self.start.is_none() && self.adds.is_empty() && self.dels.is_empty() && !self.del_all
    }
}

/// `data` (named `name` in errors) with `edits` applied as RD_ALIGNSTATION
/// applies them: removals first, then the start station, then each added
/// equation placed by its back station in the stationing so far.
fn restationed(data: &AlignmentData, name: &str, mut edits: StationEdits) -> Result<AlignmentData, String> {
    let a = Alignment::new(data).map_err(|e| e.to_string())?;
    let mut eqs = a.equations_at();
    if edits.del_all {
        eqs.clear();
    } else {
        edits.dels.sort_unstable();
        edits.dels.dedup();
        for n in edits.dels.iter().rev() {
            if *n > eqs.len() {
                return Err(format!("'{name}' has no station equation {n}."));
            }
            eqs.remove(n - 1);
        }
    }
    let sta_start = edits.start.unwrap_or(a.sta_start);
    for (back, ahead) in edits.adds {
        // Where `back` falls with the stationing so far.
        let partial = Alignment::new(&civil_engine::alignment::restation(data, sta_start, &eqs).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        // A station in a gap does not exist on the alignment; the mapping
        // would put the equation somewhere else than the station typed.
        if let Some(e) = partial.equation_gap(back) {
            return Err(format!(
                "EQ= back station {} is in the gap of a station equation ({} to {}); change EQ= or the equation (RD_ALIGNSTATION)",
                draw::format_station(back, 2),
                draw::format_station(e.sta_back, 2),
                draw::format_station(e.sta_ahead, 2)
            ));
        }
        if !(back >= partial.sta_start && back <= partial.sta_end()) {
            return Err(format!(
                "Station {} is not on '{name}' ({} to {}).",
                draw::format_station(back, 2),
                draw::format_station(partial.sta_start, 2),
                draw::format_station(partial.sta_end(), 2)
            ));
        }
        let at = partial.station_to_internal(back) - partial.station_to_internal(partial.sta_start);
        eqs.push(civil_engine::alignment::EquationAt { at, ahead, desc: None });
    }
    civil_engine::alignment::restation(data, sta_start, &eqs).map_err(|e| e.to_string())
}

/// The start station and equation rows (back, ahead) the dialog shows
/// for `a`.
type StationFields = (String, Vec<Vec<String>>);

fn station_fields(a: &Alignment) -> StationFields {
    // Edited fields keep their millimetres (see speed_fields).
    let st = |x: f64| draw::format_station(x, 3);
    (st(a.sta_start), a.station_equations.iter().map(|e| vec![st(e.sta_back), st(e.sta_ahead)]).collect())
}

/// The bare RD_ALIGNSTATION dialog: alignment, start station and its
/// equations (back, ahead), rows added and deleted. OK dispatches the
/// typed form: shown rows still in the table unchanged keep their place
/// (a new start station or a deleted row before them doesn't move them,
/// as `S=` and `DEL=`); the other shown rows are removed (`DEL=`) and the
/// changed or new rows added (`EQ=`), each placed by its back station. Nothing changed lists the stationing. A
/// value the command would refuse reopens the dialog with the error and
/// the values as typed.
///
/// The host can't refresh the fields while the dialog is open, so an OK
/// with another alignment chosen reopens it with that alignment's values
/// in the fields left as they were (edited ones are kept).
struct StationDialog {
    aligns: Vec<(AlignmentData, Alignment)>,
    names: Vec<String>,
    align: usize,
    /// The fields as filled from the chosen alignment.
    shown: StationFields,
    start: String,
    rows: Vec<Vec<String>>,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
}

impl StationDialog {
    /// `None` without a named alignment that builds.
    fn from_project(p: &project::Project) -> Option<Self> {
        Self::new(p.alignments())
    }

    fn new(datas: Vec<AlignmentData>) -> Option<Self> {
        let aligns: Vec<_> = datas.into_iter().filter(|d| d.name.is_some()).filter_map(|d| Some((d.clone(), Alignment::new(&d).ok()?))).collect();
        let names = aligns.iter().filter_map(|(d, _)| d.name.clone()).collect();
        let shown = station_fields(&aligns.first()?.1);
        Some(Self { aligns, names, align: 0, start: shown.0.clone(), rows: shown.1.clone(), shown, error: None, closed: false })
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Stations & Equations").width(480.0).submit_label("Apply");
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Each equation makes the station Back become Ahead. Rows left as they are keep their place, even when the start station or other rows change. A changed or new row is placed by its Back station, read with the start station and the rows kept.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "alignment".into(), label: "Alignment:".into(), options: self.names.clone(), default_index: self.align })
        .with_control(DialogControl::Text { id: "start".into(), label: "Start station:".into(), default: self.start.clone() })
        .with_control(DialogControl::Table {
            id: "equations".into(),
            label: Some("Station equations:".into()),
            headers: vec!["Back station".into(), "Ahead station".into()],
            rows: self.rows.clone(),
            allow_add: true,
            allow_delete: true,
        })
    }

    /// Keep the submitted values, then the line to dispatch, or why the
    /// command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("alignment") {
            if *index < self.aligns.len() {
                self.align = *index;
            }
        }
        match values.get("start") {
            Some(DialogValue::Text(t)) => self.start = t.split_whitespace().collect(),
            Some(DialogValue::Number(x)) => self.start = x.to_string(),
            _ => {}
        }
        if let Some(DialogValue::Table(rows)) = values.get("equations") {
            self.rows = rows
                .iter()
                .map(|r| {
                    let mut r: Vec<String> = r.iter().take(2).map(|c| c.split_whitespace().collect()).collect();
                    r.resize(2, String::new());
                    r
                })
                .filter(|r| r.iter().any(|c| !c.is_empty()))
                .collect();
        }
        let (data, a) = &self.aligns[self.align];
        let name = &self.names[self.align];
        let new = station_fields(a);
        if new != self.shown {
            // The fields were another alignment's: refill the untouched ones.
            let mut changed = false;
            if self.start == self.shown.0 && self.start != new.0 {
                self.start.clone_from(&new.0);
                changed = true;
            }
            if self.rows == self.shown.1 && self.rows != new.1 {
                self.rows.clone_from(&new.1);
                changed = true;
            }
            self.shown = new;
            if changed {
                return Err(format!("the fields now show the stationing of '{name}'; check them"));
            }
        }
        let start = parse_station(&self.start).map_err(|e| format!("start station: {e}"))?;
        let mut adds = Vec::new();
        for (i, r) in self.rows.iter().enumerate() {
            if r.iter().any(String::is_empty) {
                return Err(format!("row {}: give both the back and the ahead station", i + 1));
            }
            let back = parse_station(&r[0]).map_err(|e| format!("row {}: {e}", i + 1))?;
            let ahead = parse_station(&r[1]).map_err(|e| format!("row {}: {e}", i + 1))?;
            adds.push((back, ahead));
        }
        let shown = &self.shown.1;
        // Shown rows still in the table, in order, keep their place; the
        // other shown rows go (DEL=) and the other table rows are added
        // (EQ=), each placed by its back station.
        let (kept_shown, kept_rows) = matched_rows(shown, &self.rows);
        let mut edits = StationEdits {
            adds: adds.into_iter().enumerate().filter(|(i, _)| !kept_rows.contains(i)).map(|(_, a)| a).collect(),
            ..Default::default()
        };
        let mut opts = Vec::new();
        if self.start != self.shown.0 {
            edits.start = Some(start);
            opts.push(format!("S={}", self.start));
        }
        if kept_shown.is_empty() && !shown.is_empty() {
            edits.del_all = true;
            opts.push("DEL=*".into());
        } else {
            edits.dels = (1..=shown.len()).filter(|n| !kept_shown.contains(&(n - 1))).collect();
            opts.extend(edits.dels.iter().map(|n| format!("DEL={n}")));
        }
        opts.extend(self.rows.iter().enumerate().filter(|(i, _)| !kept_rows.contains(i)).map(|(_, r)| format!("EQ={}:{}", r[0], r[1])));
        let token = name.split_whitespace().collect::<Vec<_>>().join("_");
        if station_name_finds(&self.names, &token) != Some(self.align) {
            return Err(format!(
                "the typed line can't name '{name}' (spaces are written as '_', so it reads as another name or an option); rename it first"
            ));
        }
        if !edits.is_empty() {
            restationed(data, name, edits)?;
        }
        let mut line = vec!["RD_ALIGNSTATION".to_string()];
        line.extend(opts);
        line.push(token);
        Ok(line.join(" "))
    }
}

/// Which of `names` the name token `token` of an RD_ALIGNSTATION line
/// finds: a `#hex` is a pick and `S=`, `EQ=` or `DEL=` an option (no name);
/// then [`find_named`]'s reading of the name.
fn station_name_finds(names: &[String], token: &str) -> Option<usize> {
    let option = token.split_once('=').is_some_and(|(k, _)| ["S", "EQ", "DEL"].iter().any(|o| k.eq_ignore_ascii_case(o)));
    if token.is_empty() || token.starts_with('#') || option {
        return None;
    }
    find_named(names, token)
}

/// The longest run of `shown` rows found unchanged, in order, in `rows`:
/// their indexes in `shown` and in `rows`.
fn matched_rows(shown: &[Vec<String>], rows: &[Vec<String>]) -> (Vec<usize>, Vec<usize>) {
    let (n, m) = (shown.len(), rows.len());
    // lcs[i][j]: the longest match of shown[i..] and rows[j..].
    let mut lcs = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if shown[i] == rows[j] { lcs[i + 1][j + 1] + 1 } else { lcs[i + 1][j].max(lcs[i][j + 1]) };
        }
    }
    let (mut i, mut j, mut a, mut b) = (0, 0, Vec::new(), Vec::new());
    while i < n && j < m {
        if shown[i] == rows[j] {
            a.push(i);
            b.push(j);
            (i, j) = (i + 1, j + 1);
        } else if lcs[i + 1][j] >= lcs[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    (a, b)
}

impl InteractiveCommand for StationDialog {
    /// Hunt (pattern 1): the start station and the equations follow the alignment, in the open dialog. It took an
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
            Some(e) => format!("RD_ALIGNSTATION  {e}. Fix the values:"),
            None => "RD_ALIGNSTATION  Stations & equations:".into(),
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

/// `RD_ALIGNSPEED` arguments: the alignment name, a `#hex` pick, and the
/// edits (displayed station, km/h or `None` to remove).
pub(super) type SpeedEdits = Vec<(f64, Option<f64>)>;
pub(super) fn parse_speed_args(args: &str) -> Result<(String, Option<String>, SpeedEdits), String> {
    let (mut name, mut hex, mut edits) = (Vec::new(), None, Vec::new());
    for tok in args.split_whitespace() {
        if let Some(h) = tok.strip_prefix('#') {
            hex = Some(h.to_owned());
            continue;
        }
        match tok.split_once('=').filter(|(k, _)| parse_station(k).is_ok()) {
            Some((k, "-")) => edits.push((parse_station(k)?, None)),
            Some((k, v)) => {
                let speed = v.parse::<f64>().ok().filter(|x| (20.0..=130.0).contains(x)).ok_or_else(|| format!("{tok}: the design speed must be 20 to 130 km/h"))?;
                edits.push((parse_station(k)?, Some(speed)));
            }
            None => name.push(tok),
        }
    }
    Ok((name.join(" "), hex, edits))
}

/// The design speed table after `edits`: a speed at a station adds or
/// replaces that row, `None` removes it. Stations must be on `a`.
pub(super) fn apply_speeds(table: &[DesignSpeed], edits: &[(f64, Option<f64>)], a: &Alignment) -> Result<Vec<DesignSpeed>, String> {
    let mut t = table.to_vec();
    let (lo, hi) = (a.internal_start(), a.internal_start() + a.length);
    for &(station, speed) in edits {
        let at = t.iter().position(|r| (r.station - station).abs() < 1e-6);
        match (speed, at) {
            (None, Some(i)) => {
                t.remove(i);
            }
            (None, None) => return Err(format!("There is no design speed at {}.", draw::format_station(station, 2))),
            (Some(v), Some(i)) => t[i].speed_kmh = v,
            (Some(v), None) => {
                let x = a.station_to_internal(station);
                if !(x >= lo - 1e-6 && x <= hi + 1e-6) {
                    return Err(format!(
                        "Station {} is not on the alignment ({} to {}).",
                        draw::format_station(station, 2),
                        draw::format_station(a.sta_start, 2),
                        draw::format_station(a.sta_end(), 2)
                    ));
                }
                t.push(DesignSpeed { station, speed_kmh: v });
            }
        }
    }
    t.sort_by(|x, y| a.station_to_internal(x.station).total_cmp(&a.station_to_internal(y.station)));
    Ok(t)
}

pub(super) fn list_speeds(host: &mut dyn HostApi, name: &str, a: &Alignment) {
    if a.design_speeds.is_empty() {
        host.push_output(&say_the_buttons(&format!("  {name}: no design speeds. Add one with <station>=<km/h>, e.g. RD_ALIGNSPEED {name} 0+000=80.")));
        return;
    }
    host.push_output(&format!("  {name}: design speeds"));
    let end = a.internal_start() + a.length;
    for (i, &(x, v)) in a.design_speeds.iter().enumerate() {
        let to = a.design_speeds.get(i + 1).map_or(end, |n| n.0);
        host.push_output(&format!("  {} to {}: {v} km/h", draw::format_station(a.internal_to_station(x), 2), draw::format_station(a.internal_to_station(to), 2)));
    }
}

/// `RD_ALIGNSPEED [alignment] [<station>=<km/h> ...] [<station>=-]`: the
/// alignment's design speed table (Civil 3D's Design Speeds). Each speed
/// applies from its station to the next one's. A pair adds or replaces the
/// row at that station, `=-` removes it; stations are displayed stations
/// (1+234.5 or 1234.5). No pairs lists the table; the name is matched with
/// `_` as a space. With no arguments, a dialog of the table (or, with no
/// alignment in the project, pick one).
pub fn align_speed(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let (name, hex, edits) = parse_speed_args(args)?;
        if name.is_empty() && hex.is_none() {
            let p = project::current(host)?;
            match SpeedDialog::from_project(&p).filter(|_| edits.is_empty()) {
                Some(d) => host.start_interactive(crate::commands::polished(Box::new(d))),
                None => PickAlignment { command: "RD_ALIGNSPEED", args: args.to_owned() }.start(host),
            }
            return Ok(());
        }
        let name = match hex {
            Some(h) => picked_alignment(host, &h)?,
            None => name,
        };
        let p = project::current(host)?;
        let data = p.alignment(&name)?;
        let name = data.name.clone().unwrap_or(name);
        let a = Alignment::new(&data).map_err(|e| e.to_string())?;
        if edits.is_empty() {
            list_speeds(host, &name, &a);
            return Ok(());
        }
        let new = AlignmentData { design_speeds: apply_speeds(&data.design_speeds, &edits, &a)?, ..data };
        let b = Alignment::new(&new).map_err(|e| e.to_string())?;
        p.save_alignment(&new)?;
        host.push_undo(&undo_cmd("RD_ALIGNSPEED"));
        draw_alignment(host, &new)?;
        update_offsets(host, &p, &name);
        // Profile design check markers follow the speeds.
        redraw_views(host, &p, Some(&name))?;
        host.bump_geometry();
        host.set_dirty();
        list_speeds(host, &name, &b);
        host.push_info(&format!("Civil-OCS: design speeds of '{name}' updated ({}).", plural(new.design_speeds.len(), "row")));
        next_in_job(host, "RD_ALIGNSPEED");
        Ok(())
    });
}

/// The speed rows (station, km/h) the dialog shows for `data`.
fn speed_fields(data: &AlignmentData) -> Vec<Vec<String>> {
    // A field the user edits keeps its millimetres: a shorter value would
    // read back as a change (hunt 5: shown numbers are 2 decimals, typed
    // fields are not shown numbers).
    data.design_speeds.iter().map(|r| vec![draw::format_station(r.station, 3), r.speed_kmh.to_string()]).collect()
}

/// A station as typed on an RD_ALIGNSPEED line: as shown when that reads
/// back as `x`, else in full, so `=-` finds the stored row.
fn speed_station_token(x: f64) -> String {
    let t = draw::format_station(x, 3);
    if parse_station(&t).is_ok_and(|v| (v - x).abs() < 1e-6) { t } else { x.to_string() }
}

/// The bare RD_ALIGNSPEED dialog: alignment and its design speed table
/// (station, km/h), rows added and deleted. OK dispatches the typed
/// form: `<station>=-` for each stored row whose station is no longer in
/// the table (so a row with a changed station removes the old one), and
/// `<station>=<km/h>` for each new row or changed speed. Nothing changed
/// lists the table. A value the command would refuse reopens the dialog
/// with the error and the values as typed.
///
/// As StationDialog, an OK with another alignment chosen reopens it with
/// that alignment's speeds when the table was left as it was.
struct SpeedDialog {
    aligns: Vec<(AlignmentData, Alignment)>,
    names: Vec<String>,
    align: usize,
    /// The rows as filled from the chosen alignment.
    shown: Vec<Vec<String>>,
    rows: Vec<Vec<String>>,
    error: Option<String>,
    /// OK or Cancel was given.
    closed: bool,
}

impl SpeedDialog {
    /// `None` without a named alignment that builds.
    fn from_project(p: &project::Project) -> Option<Self> {
        Self::new(p.alignments())
    }

    fn new(datas: Vec<AlignmentData>) -> Option<Self> {
        let aligns: Vec<_> = datas.into_iter().filter(|d| d.name.is_some()).filter_map(|d| Some((d.clone(), Alignment::new(&d).ok()?))).collect();
        let names = aligns.iter().filter_map(|(d, _)| d.name.clone()).collect();
        let shown = speed_fields(&aligns.first()?.0);
        Some(Self { aligns, names, align: 0, rows: shown.clone(), shown, error: None, closed: false })
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Design Speeds").width(420.0).submit_label("Apply");
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Each speed applies from its station to the next row's station. Speeds are 20 to 130 km/h.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "alignment".into(), label: "Alignment:".into(), options: self.names.clone(), default_index: self.align })
        .with_control(DialogControl::Table {
            id: "speeds".into(),
            label: Some("Design speeds:".into()),
            headers: vec!["Station".into(), "Speed (km/h)".into()],
            rows: self.rows.clone(),
            allow_add: true,
            allow_delete: true,
        })
    }

    /// Keep the submitted values, then the line to dispatch, or why the
    /// command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("alignment") {
            if *index < self.aligns.len() {
                self.align = *index;
            }
        }
        if let Some(DialogValue::Table(rows)) = values.get("speeds") {
            self.rows = rows
                .iter()
                .map(|r| {
                    let mut r: Vec<String> = r.iter().take(2).map(|c| c.split_whitespace().collect()).collect();
                    r.resize(2, String::new());
                    r
                })
                .filter(|r| r.iter().any(|c| !c.is_empty()))
                .collect();
        }
        let (data, a) = &self.aligns[self.align];
        let name = &self.names[self.align];
        let new = speed_fields(data);
        if new != self.shown {
            // The table was another alignment's: refill it if untouched.
            let untouched = self.rows == self.shown;
            self.shown = new;
            if untouched && self.rows != self.shown {
                self.rows.clone_from(&self.shown);
                return Err(format!("the table now shows the design speeds of '{name}'; check it"));
            }
        }
        let mut table: Vec<(f64, f64)> = Vec::new();
        for (i, r) in self.rows.iter().enumerate() {
            if r.iter().any(String::is_empty) {
                return Err(format!("row {}: give both the station and the speed", i + 1));
            }
            let station = parse_station(&r[0]).map_err(|e| format!("row {}: {e}", i + 1))?;
            let speed = r[1]
                .parse::<f64>()
                .ok()
                .filter(|x| (20.0..=130.0).contains(x))
                .ok_or_else(|| format!("row {}: the design speed must be 20 to 130 km/h", i + 1))?;
            if let Some(j) = table.iter().position(|(s, _)| (s - station).abs() < 1e-6) {
                return Err(format!("rows {} and {} are both at station {}", j + 1, i + 1, r[0]));
            }
            table.push((station, speed));
        }
        // A shown row's station, as the table reads it, stands for the
        // stored row (whose station may have more decimals than shown).
        let stored: Vec<(f64, f64, f64)> = data
            .design_speeds
            .iter()
            .zip(&self.shown)
            .map(|(d, s)| (parse_station(&s[0]).unwrap_or(d.station), d.station, d.speed_kmh))
            .collect();
        let find = |x: f64| stored.iter().find(|(shown, _, _)| (shown - x).abs() < 1e-6);
        let (mut edits, mut opts) = (SpeedEdits::new(), Vec::new());
        for &(shown, station, _) in &stored {
            if !table.iter().any(|(s, _)| (s - shown).abs() < 1e-6) {
                edits.push((station, None));
                opts.push(format!("{}=-", speed_station_token(station)));
            }
        }
        for (r, &(station, speed)) in self.rows.iter().zip(&table) {
            match find(station) {
                Some(&(_, _, v)) if v == speed => {}
                Some(&(_, at, _)) => {
                    edits.push((at, Some(speed)));
                    opts.push(format!("{}={}", speed_station_token(at), r[1]));
                }
                None => {
                    edits.push((station, Some(speed)));
                    opts.push(format!("{}={}", r[0], r[1]));
                }
            }
        }
        if !edits.is_empty() {
            apply_speeds(&data.design_speeds, &edits, a)?;
        }
        let token = name.split_whitespace().collect::<Vec<_>>().join("_");
        // The token reads `_` as a space; a real `_` beside the spaced
        // spelling would name another alignment.
        if station_name_finds(&self.names, &token) != Some(self.align) {
            return Err(format!(
                "the typed line can't name '{name}' (spaces are written as '_', so it reads as another name or an option); rename it first"
            ));
        }
        let mut line = vec!["RD_ALIGNSPEED".to_string(), token];
        line.extend(opts);
        Ok(line.join(" "))
    }
}

impl InteractiveCommand for SpeedDialog {
    /// Hunt (pattern 1): the design speed table follows the alignment, in the open dialog. It took an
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
            Some(e) => format!("RD_ALIGNSPEED  {e}. Fix the values:"),
            None => "RD_ALIGNSPEED  Design speeds:".into(),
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

/// `RD_ALIGNCHECK [alignment]`: check the alignment against its design
/// speeds (Civil 3D's design checks, AASHTO 2011 metric): minimum curve
/// radius at the superelevation e max (6% without superelevation),
/// minimum spiral length, and broken-back tangents. With no name, pick it.
pub fn align_check(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.is_empty() {
            project::current(host)?;
            PickAlignment { command: "RD_ALIGNCHECK", args: String::new() }.start(host);
            return Ok(());
        }
        let name = alignment_arg(host, args)?;
        let p = project::current(host)?;
        let data = p.alignment(&name)?;
        let name = data.name.clone().unwrap_or(name);
        let a = Alignment::new(&data).map_err(|e| e.to_string())?;
        if a.design_speeds.is_empty() {
            host.push_info(&format!("Civil-OCS: '{name}' has no design speeds, so nothing is checked. Set them first: {}.", ribbon_path("RD_ALIGNSPEED")));
            return Ok(());
        }
        let e_max = p.load_super(&name).map_or(6.0, |s| s.e_max);
        let failures = civil_engine::alignment::design::check(&a, e_max);
        // Its warning markers are part of its drawing.
        if draw::drawn_alignments(host).iter().any(|n| n.eq_ignore_ascii_case(&name)) {
            host.push_undo(&undo_cmd("RD_ALIGNCHECK"));
            draw_alignment(host, &data)?;
            host.bump_geometry();
            host.set_dirty();
        }
        for f in &failures {
            host.push_output(&format!("  {}", report::check_message(&a, f)));
        }
        if a.design_speeds[0].0 > a.internal_start() + 1e-6 {
            host.push_output(&format!("  Note: no design speed before {}; elements starting there are not checked.", draw::format_station(a.internal_to_station(a.design_speeds[0].0), 2)));
        }
        if failures.is_empty() {
            host.push_info(&format!("Civil-OCS: '{name}': no design check failures (e max {e_max}%)."));
            next_in_job(host, "RD_ALIGNCHECK");
        } else {
            host.push_info(&format!("Civil-OCS: '{name}': {} (e max {e_max}%).", plural(failures.len(), "design check failure")));
        }
        Ok(())
    });
}

pub(super) fn list_stationing(host: &mut dyn HostApi, name: &str, a: &Alignment) {
    host.push_output(&format!(
        "  {name}: {} to {}, {:.3} m",
        draw::format_station(a.sta_start, 2),
        draw::format_station(a.sta_end(), 2),
        a.length
    ));
    if a.station_equations.is_empty() {
        host.push_output("  No station equations. Add one with EQ=<back>:<ahead>.");
    }
    for (i, (e, at)) in a.station_equations.iter().zip(a.equations_at()).enumerate() {
        host.push_output(&format!(
            "  {}. {:.3} m along: back {} = ahead {}{}",
            i + 1,
            at.at,
            draw::format_station(e.sta_back, 2),
            draw::format_station(e.sta_ahead, 2),
            e.desc.as_deref().map(|d| format!(" ({d})")).unwrap_or_default()
        ));
    }
}

pub(super) struct PickOffsetPoint {
    pub(super) name: String,
    pub(super) a: Alignment,
    /// FROM/TO options carried to the dispatched line, as typed.
    pub(super) opts: String,
}

impl InteractiveCommand for PickOffsetPoint {
    fn prompt(&self) -> String {
        format!("RD_ALIGNOFFSET  {}: pick a point the offset goes through:", self.name)
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match offset_through(&self.a, Point::new(pt[1], pt[0])) {
            Some(o) => CommandStep::Dispatch(offset_line(o, &self.opts, &self.name)),
            None => CommandStep::NeedPoint,
        }
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        let Some((s, _)) = self.a.station_offset(Point::new(pt[1], pt[0])) else { return Vec::new() };
        let Ok(foot) = self.a.point_at_station(s) else { return Vec::new() };
        vec![PreviewWire::line([foot.e, foot.n, 0.0], pt, None)]
    }
}

// ── Editor windows (steps 4–5) ─────────────────────────────────────────

/// Which canvas `civil-editor` starts on: the plan (`RD_ALIGNWINDOW`) or the
/// profile (`RD_PROFWINDOW`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditorStart {
    Plan,
    Profile,
    /// The read-only superelevation window (`RD_SUPERWINDOW`).
    Super,
    /// The read-only drainage window (`RD_DRAINAGE`).
    Drainage,
    /// The cross-section window (`RD_SECTIONWINDOW`).
    Sections,
}

impl EditorStart {
    /// The typed command the bare dialog dispatches.
    fn command(self) -> &'static str {
        match self {
            Self::Plan => "RD_ALIGNWINDOW",
            Self::Profile => "RD_PROFWINDOW",
            Self::Super => "RD_SUPERWINDOW",
            Self::Drainage => "RD_DRAINAGE",
            Self::Sections => "RD_SECTIONWINDOW",
        }
    }

    fn dialog_title(self) -> &'static str {
        match self {
            Self::Plan => "Edit Alignment",
            Self::Profile => "Edit Profile",
            Self::Super => "Edit Superelevation",
            Self::Drainage => "Road Drainage",
            Self::Sections => "Section Viewer",
        }
    }

    /// What the window shows; the bare dialog's note.
    fn dialog_note(self) -> &'static str {
        match self {
            Self::Plan => {
                "The editor window shows the alignment over the project data and a read-only copy of \
                 the drawing's lines. Save writes the project and the drawing follows."
            }
            Self::Profile => {
                "The editor window shows the alignment's ground and design profiles with their PVIs \
                 and curves and a PVI table, linked by station to the plan."
            }
            Self::Super => {
                "The superelevation window shows the alignment's curves, lane slopes along it and \
                 the events table. It reads the project; nothing is written but an exported CSV."
            }
            Self::Drainage => {
                "The drainage window shows a design profile's high and low points, the reaches \
                 between them, D and Q, and the chosen corridor's cut sides. It reads the project; \
                 Save writes the two factors and Export CSV the reach table."
            }
            Self::Sections => {
                "The Section Viewer shows the cross section at any station along a free cut line: \
                 the surfaces and the corridors. Its Regions and Overrides tabs edit each corridor's \
                 assembly per region and per-region parameter overrides. It writes only the \
                 points table (Export CSV) and the corridor files its Save… reviews; rebuild the \
                 corridor afterwards."
            }
        }
    }

    /// The editor's start-view flag; the plan is the editor's default view.
    fn flag(self) -> Option<&'static str> {
        match self {
            Self::Plan => None,
            Self::Profile => Some("--profile"),
            Self::Super | Self::Drainage | Self::Sections => None,
        }
    }

    /// The flag that opens the read-only project window, which takes no
    /// drawing lines; the plan and profile windows have none.
    fn window_flag(self) -> Option<&'static str> {
        match self {
            Self::Super => Some("--superelevation"),
            Self::Drainage => Some("--drainage"),
            Self::Sections => Some("--sections"),
            Self::Plan | Self::Profile => None,
        }
    }

    /// What the command calls the window in its messages.
    fn editor_name(self) -> &'static str {
        match self {
            Self::Plan => "alignment editor",
            Self::Profile => "profile editor",
            Self::Super => "superelevation window",
            Self::Drainage => "drainage window",
            Self::Sections => "Section Viewer",
        }
    }
}

/// The bare `RD_ALIGNWINDOW` / `RD_PROFWINDOW` dialog: choose which alignment
/// to open when the project has several. OK dispatches the typed form, so the
/// window opens through the same path as the typed command. With one
/// alignment the command opens it at once; with none it says so.
struct EditorWindowDialog {
    start: EditorStart,
    /// The project's named alignments, in project order.
    aligns: Vec<String>,
    choice: usize,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
}

impl EditorWindowDialog {
    fn new(start: EditorStart, aligns: Vec<String>) -> Self {
        Self { start, aligns, choice: 0, error: None, closed: false }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new(self.start.dialog_title()).width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not opened: {e}"), align_h: None });
        }
        d.with_control(DialogControl::Choice {
            id: "alignment".into(),
            label: "Open in the editor:".into(),
            options: self.aligns.clone(),
            default_index: self.choice,
        })
        .with_control(DialogControl::InfoText {
            text: self.start.dialog_note().into(),
            align_h: None,
        })
        .submit_label("Open")
    }

    /// Keep the submitted choice, then the line to dispatch for it.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("alignment") {
            if *index < self.aligns.len() {
                self.choice = *index;
            }
        }
        let name = self.aligns[self.choice].as_str();
        // The typed line trims its ends, and a leading `#` reads as a pick.
        if name.trim() != name || name.is_empty() {
            return Err(format!("'{name}': the typed line can't carry this alignment's name (it has spaces at its ends)"));
        }
        if name.starts_with('#') {
            return Err(format!("'{name}': the typed line reads a name starting with # as a picked object"));
        }
        Ok(format!("{} {name}", self.start.command()))
    }
}

impl InteractiveCommand for EditorWindowDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("{}  {e}. Fix the values:", self.start.command()),
            None => format!("{}  Choose the alignment:", self.start.command()),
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

/// Variables the OCS AppImage's runtime sets for the libraries it bundles.
/// A child started with them loads the AppImage's copies instead of the
/// system's, which fails or crashes when the AppImage's mount is gone.
pub(super) const APPIMAGE_ENV: [&str; 15] = [
    "APPDIR",
    "APPIMAGE",
    "ARGV0",
    "OWD",
    "LD_LIBRARY_PATH",
    "LD_PRELOAD",
    "GIO_MODULE_DIR",
    "GDK_PIXBUF_MODULEDIR",
    "GDK_PIXBUF_MODULE_FILE",
    "GSETTINGS_SCHEMA_DIR",
    "QT_PLUGIN_PATH",
    "QT_QPA_PLATFORM_PLUGIN_PATH",
    "PYTHONHOME",
    "PYTHONPATH",
    "PERLLIB",
];

/// `RD_ALIGNWINDOW [name]`: open the alignment in `civil-editor`, the
/// separate editor window, over the project and the drawing's lines.
pub fn align_window(host: &mut dyn HostApi, args: &str) {
    open_editor_command(host, args, EditorStart::Plan);
}

/// `RD_PROFWINDOW [name]`: open the alignment's profile in `civil-editor`,
/// starting on the profile canvas. Bare, with one alignment, opens it; with
/// several, a dialog asks which; with none it says so.
pub fn prof_window(host: &mut dyn HostApi, args: &str) {
    open_editor_command(host, args, EditorStart::Profile);
}

/// `RD_SUPERWINDOW [name]`: open the alignment in the superelevation window
/// (`civil-editor --superelevation`). Bare, with one alignment, opens it; with
/// several, a dialog asks which; with none it says so.
pub fn super_window(host: &mut dyn HostApi, args: &str) {
    open_editor_command(host, args, EditorStart::Super);
}

/// `RD_DRAINAGE [name]`: open the alignment in the drainage window
/// (`civil-editor --drainage`). Bare, with one alignment, opens it; with
/// several, a dialog asks which; with none it says so.
pub fn drainage_window(host: &mut dyn HostApi, args: &str) {
    open_editor_command(host, args, EditorStart::Drainage);
}

/// `RD_SECTIONWINDOW [name] [STATION=<sta>]`: open the alignment in the
/// Section Viewer (`civil-editor --sections`), its cut line at `STATION=`.
/// Bare, it opens the alignment of the object selected in the drawing;
/// else the only alignment; with several, a dialog asks which; with none it
/// says so. `RD_SECTIONWINDOW PICK`: pick a point on a corridor and the
/// viewer opens at that station.
pub fn section_window(host: &mut dyn HostApi, args: &str) {
    let mut station = None;
    let mut words: Vec<&str> = Vec::new();
    for w in args.split_whitespace() {
        match w.split_once('=') {
            Some((k, v)) if k.eq_ignore_ascii_case("STATION") => match parse_station(v) {
                Ok(s) => station = Some(s),
                Err(e) => {
                    host.push_error(&format!("Civil-OCS: STATION={v}: {e}"));
                    return;
                }
            },
            _ => words.push(w),
        }
    }
    let name = words.join(" ");
    if station.is_none() && name.eq_ignore_ascii_case("PICK") {
        return super::corridor_region_dialog::section_viewer_pick(host);
    }
    let Some(station) = station else {
        return open_editor_command(host, &name, EditorStart::Sections);
    };
    report(host, |host| {
        let p = project::current(host)?;
        let name = if name.is_empty() {
            crate::panels::selected(host, &p).alignment.ok_or("STATION= needs the alignment's name: RD_SECTIONWINDOW <alignment> STATION=<sta>")?
        } else {
            alignment_arg(host, &name)?
        };
        let data = p.alignment(&name)?;
        let name = data.name.clone().unwrap_or(name);
        open_project_window_at(host, &p, &name, EditorStart::Sections, "--sections", Some(station))
    });
}

/// The bare command's shared path: a typed name opens at once, one alignment
/// in the project opens at once, several ask in a dialog whose OK dispatches
/// the typed form, and none says so.
fn open_editor_command(host: &mut dyn HostApi, args: &str, start: EditorStart) {
    report(host, |host| {
        let p = project::current(host)?;
        if !args.is_empty() {
            let name = alignment_arg(host, args)?;
            return open_editor_window(host, &p, &name, start);
        }
        // A Civil-OCS object selected in the drawing answers "which
        // alignment?": its own, or the one its corridor, profile view or
        // sample line group is on (Civil Properties' buttons run these
        // commands bare).
        if let Some(name) = crate::panels::selected(host, &p).alignment {
            // A4: the Section Viewer still opens (the ground is there to
            // see), and says that this road has no corridor to cut.
            if matches!(start, EditorStart::Sections) {
                if let Some(note) = super::corridor_edit::no_corridor_yet(&p, &name) {
                    host.push_info(&format!("Civil-OCS: {note}"));
                }
            }
            return open_editor_window(host, &p, &name, start);
        }
        let aligns: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
        match aligns.len() {
            0 => Err(Need::Alignment.line()),
            1 => open_editor_window(host, &p, &aligns[0], start),
            _ => {
                host.start_interactive(crate::commands::polished(Box::new(EditorWindowDialog::new(start, aligns))));
                Ok(())
            }
        }
    });
}

/// Open `name`'s editor window: export the drawing's lines for its read-only
/// background, then start `civil-editor` detached. The plugin never waits for
/// it: the window is its own program and outlives this command.
fn open_editor_window(host: &mut dyn HostApi, p: &Project, name: &str, start: EditorStart) -> Result<(), String> {
    let data = p.alignment(name)?;
    let name = data.name.clone().unwrap_or_else(|| name.to_owned());
    if let Some(flag) = start.window_flag() {
        return open_project_window(host, p, &name, start, flag);
    }
    let lines = export_drawing_lines(host)?;
    let program = editor_program();
    if launch_blocked(std::env::var_os("CIVIL_NO_OPEN")) {
        host.push_output(&not_opened_message(&program, &p.dir, &name, &lines, start));
        return Ok(());
    }
    if let Err(e) = check_editor(&program) {
        let _ = civil_engine::history::remove_file(&lines);
        return Err(e);
    }
    match editor_command(&program, &p.dir, &name, &lines, start).spawn() {
        Ok(mut child) => {
            // Reap it so it doesn't linger as a zombie of the plugin process,
            // then drop its lines file: the editor re-reads it after every
            // save until it exits, and /tmp has a quota (#1200).
            std::thread::spawn(move || {
                let _ = child.wait();
                let _ = civil_engine::history::remove_file(&lines);
            });
            host.push_info(&format!("Civil-OCS: opened '{name}' in the {}.", start.editor_name()));
            Ok(())
        }
        Err(e) => {
            let _ = civil_engine::history::remove_file(&lines);
            Err(format!("Cannot start the {} ({}): {e}", start.editor_name(), program.display()))
        }
    }
}

/// Open the read-only project window (`flag`; `civil-editor
/// --superelevation` or `--drainage`) detached. The window reads the
/// project, so there is no lines file.
fn open_project_window(host: &mut dyn HostApi, p: &Project, name: &str, start: EditorStart, flag: &str) -> Result<(), String> {
    open_project_window_at(host, p, name, start, flag, None)
}

/// [`open_project_window`] with the Section Viewer's cut line at `station`.
fn open_project_window_at(host: &mut dyn HostApi, p: &Project, name: &str, start: EditorStart, flag: &str, station: Option<f64>) -> Result<(), String> {
    let program = editor_program();
    if launch_blocked(std::env::var_os("CIVIL_NO_OPEN")) {
        let at = station.map(|s| format!(" --station {s:.3}")).unwrap_or_default();
        host.push_output(&format!(
            "  (not opened: CIVIL_NO_OPEN) {} {flag} --project {} --open '{name}'{at}",
            program.display(),
            p.dir.display()
        ));
        return Ok(());
    }
    check_editor(&program)?;
    let mut command = match start {
        EditorStart::Drainage => drainage_command(&program, &p.dir, name),
        EditorStart::Sections => project_window_command(&program, &p.dir, name, "--sections"),
        _ => super_command(&program, &p.dir, name),
    };
    if let Some(s) = station {
        command.arg("--station").arg(format!("{s:.3}"));
    }
    match command.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            host.push_info(&format!("Civil-OCS: opened '{name}' in the {}.", start.editor_name()));
            Ok(())
        }
        Err(e) => Err(format!("Cannot start the {} ({}): {e}", start.editor_name(), program.display())),
    }
}

/// `civil-editor --superelevation --project <dir> --open <name>`, detached,
/// with the AppImage's environment cleared.
fn super_command(program: &std::path::Path, project: &std::path::Path, name: &str) -> std::process::Command {
    project_window_command(program, project, name, "--superelevation")
}

/// `civil-editor --drainage --project <dir> --open <name>`, detached, with
/// the AppImage's environment cleared.
fn drainage_command(program: &std::path::Path, project: &std::path::Path, name: &str) -> std::process::Command {
    project_window_command(program, project, name, "--drainage")
}

/// A read-only project window's command line, detached, with the
/// AppImage's environment cleared.
fn project_window_command(program: &std::path::Path, project: &std::path::Path, name: &str, flag: &str) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    cmd.arg(flag).arg("--project").arg(project).arg("--open").arg(name);
    for var in APPIMAGE_ENV {
        cmd.env_remove(var);
    }
    detach(&mut cmd);
    cmd
}

/// Start `cmd` detached from OCS: no stdin/stdout/stderr; on Unix its own
/// process group, so signals aimed at OCS don't reach the window; on
/// Windows its own process group and no console window (civil-editor is a
/// console program, so a GUI parent would otherwise pop up an empty
/// console beside the window).
pub(super) fn detach(cmd: &mut std::process::Command) {
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
}

/// The editor installed beside the plugin by `tools/install.sh`.
pub(super) fn editor_program() -> std::path::PathBuf {
    project::install_dir().join(format!("civil-editor{}", std::env::consts::EXE_SUFFIX))
}

/// A missing editor is a clear error, not a silent failure: run the installer.
pub(super) fn check_editor(program: &std::path::Path) -> Result<(), String> {
    if program.is_file() {
        return Ok(());
    }
    Err(format!(
        "Cannot open the editor window: {} is missing. Run tools/install.sh to build and install it with the plugin.",
        program.display()
    ))
}

/// What a blocked launch (`CIVIL_NO_OPEN` set, or a test build) prints
/// instead of launching the window.
fn not_opened_message(
    program: &std::path::Path,
    project: &std::path::Path,
    name: &str,
    lines: &std::path::Path,
    start: EditorStart,
) -> String {
    let flag = start.flag().map(|f| format!(" {f}")).unwrap_or_default();
    format!(
        "  (not opened: CIVIL_NO_OPEN) {} {} '{name}' --lines {}{flag}",
        program.display(),
        project.display(),
        lines.display()
    )
}

/// The command that starts the editor window: `civil-editor <project>
/// <alignment> --lines <file> [--profile]`, detached, with the AppImage's
/// environment cleared so the child loads the system's libraries.
fn editor_command(
    program: &std::path::Path,
    project: &std::path::Path,
    name: &str,
    lines: &std::path::Path,
    start: EditorStart,
) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    cmd.arg(project).arg(name).arg("--lines").arg(lines);
    if let Some(flag) = start.flag() {
        cmd.arg(flag);
    }
    for var in APPIMAGE_ENV {
        cmd.env_remove(var);
    }
    detach(&mut cmd);
    cmd
}

/// `RD_COMPOSER`: open the Assembly Composer window on its Assembly tab
/// (`civil-editor --composer --tab assembly`): a road is assembled from
/// pieces far more often than a piece is authored. Bare takes no pick: the
/// window lists the library folder and opens a file from there.
pub fn composer(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if !args.trim().is_empty() {
            return Err("RD_COMPOSER takes no arguments; its window lists the library.".to_owned());
        }
        open_composer_window(host)
    });
}

/// Start `civil-editor --composer` detached. The plugin never waits for it:
/// the composer is its own program and outlives this command.
fn open_composer_window(host: &mut dyn HostApi) -> Result<(), String> {
    let program = editor_program();
    if launch_blocked(std::env::var_os("CIVIL_NO_OPEN")) {
        let project = project::current(host).ok().map(|p| p.dir);
        host.push_output(&composer_not_opened_message(&program, project.as_deref(), None));
        return Ok(());
    }
    if let Err(e) = check_editor(&program) {
        return Err(e);
    }
    match composer_with_project(composer_assembly_command(&program), host).spawn() {
        Ok(mut child) => {
            // Reap it so it doesn't linger as a zombie of the plugin process.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            host.push_info("Civil-OCS: opened the Assembly Composer.");
            Ok(())
        }
        Err(e) => Err(format!(
            "Cannot start the Assembly Composer ({}): {e}",
            program.display()
        )),
    }
}

/// What a blocked composer launch prints instead of launching: the command
/// it would have run, `--project <dir>` included when a project is current,
/// in the same order as [`composer_with_project`] adds it.
fn composer_not_opened_message(program: &std::path::Path, project: Option<&std::path::Path>, lines: Option<&std::path::Path>) -> String {
    let project = project.map(|p| format!(" --project {}", p.display())).unwrap_or_default();
    match lines {
        Some(lines) => format!(
            "  (not opened: CIVIL_NO_OPEN) {} --composer --lines {}{project}",
            program.display(),
            lines.display()
        ),
        None => format!("  (not opened: CIVIL_NO_OPEN) {} --composer --tab assembly{project}", program.display()),
    }
}

/// Add `--project <folder>` when a project is current, so the composer's
/// Assembly tab can save project copies. With no project the composer
/// still opens, and says so on that tab.
fn composer_with_project(mut cmd: std::process::Command, host: &dyn HostApi) -> std::process::Command {
    if let Ok(p) = project::current(host) {
        cmd.arg("--project").arg(&p.dir);
    }
    cmd
}

/// The command that starts the composer window: `civil-editor --composer`,
/// detached, with the AppImage's environment cleared.
pub(super) fn composer_command(program: &std::path::Path) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    cmd.arg("--composer");
    for var in APPIMAGE_ENV {
        cmd.env_remove(var);
    }
    detach(&mut cmd);
    cmd
}

/// `RD_COMPOSER`'s window: the composer on its **Assembly** tab, where a
/// road's section is put together. (The lines import and the library
/// browser open a piece, so they keep the Subassembly tab.)
pub(super) fn composer_assembly_command(program: &std::path::Path) -> std::process::Command {
    let mut cmd = composer_command(program);
    cmd.arg("--tab").arg("assembly");
    cmd
}

/// `RD_COMPOSERPLINES`: import the drawing's lines into the subassembly
/// composer as a new, unsaved piece.
///
/// Bare, it picks objects (lines, arcs and polylines; Enter finishes) and
/// then the base point that becomes the piece's origin. The picked objects
/// are written to a fresh temp `--lines` file, moved to that origin, and
/// `civil-editor --composer --lines` opens it as a new unsaved piece named
/// `Imported` (the first free name). The temp file goes when the window
/// exits, as the alignment window's does.
pub fn composer_plines(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            host.start_interactive(crate::commands::polished(Box::new(PickComposerLines::default())));
            return Ok(());
        }
        let (handles, base) = composer_lines_pick(args)?;
        let entities = host.entities_batch(&handles)?;
        let mut lines = Vec::with_capacity(handles.len());
        for (handle, entity) in handles.iter().zip(entities) {
            let Some(entity) = entity else {
                return Err(format!("Object {:X} is not in this drawing.", u64::from(*handle)));
            };
            lines.push(import_line(*handle, &entity, base)?);
        }
        // A composer that asked for lines (its "Import from drawing" button)
        // gets them, and no new window opens.
        let dir = civil_engine::composer_import::import_dir();
        if deliver_to_waiting_composer(host, &dir, &lines)? {
            return Ok(());
        }
        let path = write_imported_lines(&lines)?;
        open_composer_with_lines(host, path)
    });
}

/// Answer the newest live composer request in `dir` with `lines`. `false`
/// when none is waiting (no file, or its composer has exited), so the caller
/// opens a new composer as before.
fn deliver_to_waiting_composer(
    host: &mut dyn HostApi,
    dir: &std::path::Path,
    lines: &[civil_engine::view::PlanLine],
) -> Result<bool, String> {
    let Some(request) = civil_engine::composer_import::live_request(dir) else { return Ok(false) };
    civil_engine::composer_import::write_reply(dir, &request, lines)?;
    host.push_info(&format!(
        "Civil-OCS: sent {} line{} to the open composer piece '{}'.",
        lines.len(),
        if lines.len() == 1 { "" } else { "s" },
        request.piece
    ));
    Ok(true)
}

/// The typed form's `#<handle>[,<handle>…]@<x>,<y>`: the picked objects and
/// the base point (drawing x, y).
fn composer_lines_pick(args: &str) -> Result<(Vec<Handle>, [f64; 2]), String> {
    let usage = "RD_COMPOSERPLINES picks the objects itself: run it bare, pick lines, arcs or polylines, Enter, then the base point";
    let rest = args.trim().strip_prefix('#').ok_or_else(|| usage.to_owned())?;
    let (list, at) = rest.split_once('@').ok_or_else(|| usage.to_owned())?;
    let (x, y) = at.split_once(',').ok_or_else(|| usage.to_owned())?;
    let (Ok(x), Ok(y)) = (x.trim().parse::<f64>(), y.trim().parse::<f64>()) else {
        return Err(format!("The base point '{at}' is not x,y"));
    };
    if !(x.is_finite() && y.is_finite()) {
        return Err(format!("The base point '{at}' is not x,y"));
    }
    let bad = || "A picked object is not a hexadecimal handle".to_owned();
    let mut handles: Vec<Handle> = Vec::new();
    for text in list.split(',') {
        let handle =
            Handle::from(u64::from_str_radix(text.trim().trim_start_matches('#'), 16).map_err(|_| bad())?);
        if !handles.contains(&handle) {
            handles.push(handle);
        }
    }
    Ok((handles, [x, y]))
}

/// One picked object as the composer's line, its coordinates moved so `base`
/// (drawing x, y) is the piece's origin.
///
/// Civil-OCS's own drawn objects are refused: the project redraws them, so
/// a copy imported now would be stale.
fn import_line(
    handle: Handle,
    entity: &EntityType,
    base: [f64; 2],
) -> Result<civil_engine::view::PlanLine, String> {
    if entity.common().extended_data.get_record(draw::XDATA_APP).is_some() {
        return Err(format!(
            "Object {:X} is Civil-OCS's own drawing, redrawn from the project; pick the lines you drew.",
            u64::from(handle)
        ));
    }
    let segs = draw::entity_segments(entity).ok_or_else(|| {
        format!(
            "Object {:X} is {} on layer '{}', not a line, arc or polyline.",
            u64::from(handle),
            draw::entity_kind(entity),
            entity.common().layer
        )
    })?;
    let mut line = plan_line_from_segments(&segs, &entity.common().layer)
        .ok_or_else(|| format!("Object {:X} has fewer than 2 vertices.", u64::from(handle)))?;
    for p in &mut line.points {
        p.e -= base[0];
        p.n -= base[1];
    }
    Ok(line)
}

/// The picked lines as a fresh `--lines` file, laid out as
/// [`export_drawing_lines`] writes one.
fn write_imported_lines(lines: &[civil_engine::view::PlanLine]) -> Result<std::path::PathBuf, String> {
    #[derive(serde::Serialize)]
    struct File<'a> {
        lines: &'a [civil_engine::view::PlanLine],
    }
    let text = civil_engine::finite::json(&File { lines }, false, "the imported lines")?;
    let path = editor_lines_path();
    civil_engine::history::write(&path, text)
        .map_err(|e| format!("Cannot write the imported lines {}: {e}", path.display()))?;
    Ok(path)
}

/// Start `civil-editor --composer --lines <file>` detached and drop the file
/// when the window exits, as [`open_editor_window`] does with its lines.
fn open_composer_with_lines(host: &mut dyn HostApi, lines: std::path::PathBuf) -> Result<(), String> {
    let program = editor_program();
    if launch_blocked(std::env::var_os("CIVIL_NO_OPEN")) {
        let project = project::current(host).ok().map(|p| p.dir);
        host.push_output(&composer_not_opened_message(&program, project.as_deref(), Some(&lines)));
        return Ok(());
    }
    if let Err(e) = check_editor(&program) {
        let _ = civil_engine::history::remove_file(&lines);
        return Err(e);
    }
    match composer_with_project(composer_lines_command(&program, &lines), host).spawn() {
        Ok(mut child) => {
            // Reap it so it doesn't linger as a zombie of the plugin process,
            // then drop its lines file (it is read once, at start).
            std::thread::spawn(move || {
                let _ = child.wait();
                let _ = civil_engine::history::remove_file(&lines);
            });
            host.push_info("Civil-OCS: opened the subassembly composer with the picked lines.");
            Ok(())
        }
        Err(e) => {
            let _ = civil_engine::history::remove_file(&lines);
            Err(format!("Cannot start the subassembly composer ({}): {e}", program.display()))
        }
    }
}

/// The command that starts the composer on a lines file: `civil-editor
/// --composer --lines <file>`, detached.
fn composer_lines_command(program: &std::path::Path, lines: &std::path::Path) -> std::process::Command {
    let mut cmd = composer_command(program);
    cmd.arg("--lines").arg(lines);
    cmd
}

/// `RD_COMPOSERPLINES`'s picks: the objects (the first, then a set until
/// Enter), then the base point.
#[derive(Default)]
struct PickComposerLines {
    first: Option<Handle>,
    more: Vec<Handle>,
    /// The picks are done; the next click is the base point.
    base: bool,
}

impl PickComposerLines {
    /// The picked objects, each once, the first one included.
    fn handles(&self) -> Vec<Handle> {
        let mut out: Vec<Handle> = Vec::new();
        for handle in self.first.into_iter().chain(self.more.iter().copied()) {
            if !out.contains(&handle) {
                out.push(handle);
            }
        }
        out
    }
}

impl InteractiveCommand for PickComposerLines {
    fn prompt(&self) -> String {
        match (&self.first, self.base) {
            (None, _) => "RD_COMPOSERPLINES  Select a line, arc or polyline to import:".into(),
            (Some(_), false) => format!(
                "RD_COMPOSERPLINES  Select more lines, arcs or polylines ({} picked), Enter to finish:",
                self.handles().len()
            ),
            (Some(_), true) => "RD_COMPOSERPLINES  Pick the base point (the new piece's origin):".into(),
        }
    }
    fn needs_object_pick(&self) -> bool {
        self.first.is_none()
    }
    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        self.first = Some(handle);
        CommandStep::NeedPoint
    }
    fn is_selection_gathering(&self) -> bool {
        self.first.is_some() && !self.base
    }
    fn accepts_drag_selection(&self) -> bool {
        !self.base
    }
    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        self.more = handles;
        CommandStep::NeedPoint
    }
    /// The first Enter finishes the picks and asks for the base point.
    fn on_enter(&mut self) -> CommandStep {
        if self.first.is_some() && !self.base {
            self.base = true;
            CommandStep::NeedPoint
        } else {
            CommandStep::Cancel
        }
    }
    /// The base point: dispatch the typed form that reads the objects and
    /// opens the composer.
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        if !self.base {
            return CommandStep::NeedPoint;
        }
        let list: Vec<String> = self.handles().iter().map(|h| format!("{:X}", u64::from(*h))).collect();
        CommandStep::Dispatch(format!("RD_COMPOSERPLINES #{}@{},{}", list.join(","), pt[0], pt[1]))
    }
}

/// The drawing's line, arc and polyline entities as the editor's read-only
/// `--lines` file, written fresh for this launch (a second window must not
/// rewrite the file the first one re-reads after a save). Civil-OCS's own
/// drawn copy of an alignment (and its contours, offsets…) carries a `CIVIL`
/// record and is skipped: the project layers already draw it, and the copy
/// would ghost under the editor's live geometry at the old shape after a save.
/// Tagged by XDATA, not by `C-*` layer name: an NCS drawing's own lines on
/// `C-ROAD` are background, not ours (#1200).
fn export_drawing_lines(host: &mut dyn HostApi) -> Result<std::path::PathBuf, String> {
    const PAGE: u64 = 1000;
    let mut lines = Vec::new();
    let mut offset = 0;
    loop {
        let query = serde_json::json!({ "offset": offset, "limit": PAGE }).to_string();
        let page = host
            .query_entities(&query)
            .map_err(|e| format!("Cannot read the drawing's lines: {e}"))?;
        // How `history_watch` reads a tag: the entity's `CIVIL` record.
        let untagged = page
            .entities
            .iter()
            .filter(|e| e.common().extended_data.get_record(draw::XDATA_APP).is_none());
        lines.extend(untagged.filter_map(plan_line));
        match page.next_offset {
            Some(next) => offset = next,
            None => break,
        }
    }
    #[derive(serde::Serialize)]
    struct File<'a> {
        lines: &'a [civil_engine::view::PlanLine],
    }
    let text = civil_engine::finite::json(&File { lines: &lines }, false, "the drawing lines")?;
    let path = editor_lines_path();
    civil_engine::history::write(&path, text)
        .map_err(|e| format!("Cannot write the drawing lines {}: {e}", path.display()))?;
    Ok(path)
}

/// A fresh temp file for one launch.
fn editor_lines_path() -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!("civil-editor-lines-{}-{n}.json", std::process::id()))
}

/// One drawing entity as a plan line: bulges replaced by chords no more than
/// [`civil_engine::view::STROKE_SAGITTA`] from the arc. `None` for entities
/// that aren't lines, arcs or polylines (text, points, blocks, hatches…).
fn plan_line(e: &EntityType) -> Option<civil_engine::view::PlanLine> {
    let segs = draw::entity_segments(e)?;
    plan_line_from_segments(&segs, &e.common().layer)
}

/// [`plan_line`] from segments already read; `None` when there are none, so
/// the caller can give its own refusal.
fn plan_line_from_segments(
    segs: &[build::Segment],
    layer: &str,
) -> Option<civil_engine::view::PlanLine> {
    let first = segs.first()?;
    let mut points = vec![first.start];
    for s in segs {
        draw::bulge_points(s, civil_engine::view::STROKE_SAGITTA, &mut points);
        points.push(s.end);
    }
    let closed = points.len() > 2 && points.first().zip(points.last()).is_some_and(|(a, b)| a.distance(*b) < 1e-9);
    if closed {
        points.pop();
    }
    Some(civil_engine::view::PlanLine { points, closed, layer: (!layer.is_empty()).then(|| layer.to_owned()) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::common::testutil::line;
    // The round-trip and edit checks live in the engine, where the editor
    // window uses them too (Civil-OCS #1093).
    use civil_engine::edit_session::{max_offset, round_trip, EditSession, ElementChange, RoundTrip};
    use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord};

    /// A drawn alignment uses its own label set when it has one (here its
    /// station labels are on, with its own text height), and the project's
    /// otherwise; the project set still reaches it where it sets nothing.
    #[test]
    fn alignment_drawing_uses_its_own_label_set() {
        let p = crate::project::tests::temp_project("aligndrawinglabels");
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)];
        let data = |name: &str| AlignmentData { name: Some(name.into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() };
        let (a, b) = (data("A"), data("B"));
        p.save_alignment(&a).unwrap();
        p.save_alignment(&b).unwrap();
        // No station or segment labels anywhere: the drawings differ only by
        // A's own set.
        p.save_label_set(&draw::LabelSet { stations: false, segments: false, ..Default::default() }).unwrap();
        p.save_label_overrides("A", &draw::LabelOverrides { stations: Some(true), text_height: Some(5.0), ..Default::default() }).unwrap();
        let texts = |data: &AlignmentData| -> Vec<f64> {
            alignment_drawing(Some(&p), data)
                .unwrap()
                .entities
                .iter()
                .filter_map(|e| if let EntityType::Text(t) = e { Some(t.height) } else { None })
                .collect()
        };
        let ta = texts(&a);
        assert!(!ta.is_empty(), "A keeps its own station labels");
        assert!(ta.iter().all(|h| (h - 5.0).abs() < 1e-9), "A's labels take its own text height: {ta:?}");
        assert!(texts(&b).is_empty(), "B follows the project set, with no station labels");
        // Back to the project set: A draws like B.
        p.save_label_overrides("A", &draw::LabelOverrides::default()).unwrap();
        assert!(texts(&a).is_empty());
        let _ = std::fs::remove_dir_all(p.dir.parent().unwrap());
    }

    #[test]
    fn layout_from_pis() {
        let p = |x: f64, y: f64| Point::new(y, x);
        // 2 PIs: one line.
        let d = layout_alignment("A", &[p(0.0, 0.0), p(100.0, 0.0)], &PiCurves::parse(None, None).unwrap(), 0.0).unwrap();
        let a = Alignment::new(&d).unwrap();
        assert_eq!(a.elements.len(), 1);
        assert!((a.length - 100.0).abs() < 1e-9);
        // 3 PIs with R 200: a 90° turn; line, curve, line with stations from S.
        let pts = [p(0.0, 0.0), p(0.0, 500.0), p(500.0, 500.0)];
        let d = layout_alignment("B", &pts, &PiCurves::parse(Some("200.0"), None).unwrap(), 1000.0).unwrap();
        let a = Alignment::new(&d).unwrap();
        assert_eq!(a.elements.iter().map(Element::type_name).collect::<Vec<_>>(), ["Line", "Curve", "Line"]);
        let Element::Curve(c) = &a.elements[1] else { panic!() };
        assert!((c.radius - 200.0).abs() < 1e-9);
        assert!((a.elements[1].sta_start() - 1300.0).abs() < 1e-6); // 1000 + 500 − 200·tan 45°
        assert!((a.sta_end() - (1000.0 + 600.0 + 100.0 * std::f64::consts::PI)).abs() < 1e-6);
        // Without R the PIs are angle points: 2 lines.
        let d = layout_alignment("C", &pts, &PiCurves::parse(None, None).unwrap(), 0.0).unwrap();
        assert_eq!(d.coord_geom.len(), 2);
        // With L: spirals either side.
        let d = layout_alignment("D", &pts, &PiCurves::parse(Some("200.0"), Some("50")).unwrap(), 0.0).unwrap();
        let a = Alignment::new(&d).unwrap();
        assert_eq!(a.elements.iter().map(Element::type_name).collect::<Vec<_>>(), ["Line", "Spiral", "Curve", "Spiral", "Line"]);
        assert!((a.elements[1].length() - 50.0).abs() < 1e-9);
        // Errors save nothing.
        assert!(layout_alignment("E", &pts, &PiCurves::parse(Some("600.0"), None).unwrap(), 0.0).unwrap_err().contains("nothing saved"));
        assert!(layout_alignment("F", &pts[..1], &PiCurves::parse(None, None).unwrap(), 0.0).unwrap_err().contains("at least 2"));
        assert!(layout_alignment("G", &pts, &PiCurves::parse(None, Some("50")).unwrap(), 0.0).is_err());
        // AT= is x,y (drawing) → (N, E).
        assert_eq!(layout_points("1,2; 3.5,-4;").unwrap(), [Point::new(2.0, 1.0), Point::new(-4.0, 3.5)]);
        assert!(layout_points("1;2").is_err());
        assert!(layout_points("").unwrap().is_empty());
    }

    #[test]
    fn speed_args() {
        let (name, hex, edits) = parse_speed_args("Main Road 1+000=80 1+250.5=60 1300=-").unwrap();
        assert_eq!((name.as_str(), hex), ("Main Road", None));
        assert_eq!(edits, [(1000.0, Some(80.0)), (1250.5, Some(60.0)), (1300.0, None)]);
        assert_eq!(parse_speed_args("0+000=80 #1A").unwrap(), (String::new(), Some("1A".into()), vec![(0.0, Some(80.0))]));
        for bad in ["A 0=10", "A 0=140", "A 0=fast", "A 0=NaN"] {
            assert!(parse_speed_args(bad).is_err(), "{bad}");
        }
        // A name with '=' in it that isn't a station stays part of the name.
        assert_eq!(parse_speed_args("A=B").unwrap().0, "A=B");
    }

    #[test]
    fn speed_table_edits() {
        let a = line(1000.0);
        let t = apply_speeds(&[], &[(1300.0, Some(60.0)), (1000.0, Some(80.0))], &a).unwrap();
        assert_eq!(t, [DesignSpeed { station: 1000.0, speed_kmh: 80.0 }, DesignSpeed { station: 1300.0, speed_kmh: 60.0 }]);
        let t = apply_speeds(&t, &[(1300.0, Some(70.0))], &a).unwrap();
        assert_eq!(t[1].speed_kmh, 70.0);
        let t = apply_speeds(&t, &[(1300.0, None)], &a).unwrap();
        assert_eq!(t.len(), 1);
        assert!(apply_speeds(&t, &[(1300.0, None)], &a).unwrap_err().contains("no design speed"));
        assert!(apply_speeds(&t, &[(999.0, Some(80.0))], &a).unwrap_err().contains("not on the alignment"));
        assert!(apply_speeds(&t, &[(1500.001, Some(80.0))], &a).is_err());
        assert!(apply_speeds(&t, &[(1500.0, Some(80.0))], &a).is_ok());
    }

    #[test]
    fn restationing_keeps_offset_ranges_on_the_ground() {
        let data = |name: &str, sta: f64, link: Option<OffsetOf>| {
            let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 500.0), None)];
            AlignmentData { name: Some(name.into()), sta_start: Some(sta), coord_geom: build::from_pis(&pis).unwrap(), offset_of: link, ..Default::default() }
        };
        let link = |parent: &str, start: f64, end: f64| OffsetOf { parent: parent.into(), offset: 5.0, start: Some(start), end: Some(end), widenings: vec![] };
        // S=: the whole stationing shifts.
        let p = crate::project::tests::temp_project("restationoffsets");
        let main = data("Main", 0.0, None);
        p.save_alignment(&main).unwrap();
        p.save_alignment(&data("Off", 100.0, Some(link("Main", 100.0, 300.0)))).unwrap();
        p.save_alignment(&data("Off2", 120.0, Some(link("Off", 120.0, 280.0)))).unwrap();
        let new_main = restationed(&main, "Main", StationEdits { start: Some(1000.0), ..Default::default() }).unwrap();
        let (old_a, new_a) = (Alignment::new(&main).unwrap(), Alignment::new(&new_main).unwrap());
        // What the history save writes before it rebuilds the offsets.
        let mut adjust = Vec::new();
        restationed_offsets(&p.core(), "Main", &old_a, &new_a, 0, &mut adjust);
        for a in &adjust {
            p.save_alignment(a).unwrap();
        }
        let off = p.alignment("Off").unwrap();
        let l = off.offset_of.as_ref().unwrap();
        assert_eq!((l.start, l.end), (Some(1100.0), Some(1300.0)));
        assert_eq!(off.sta_start, Some(1100.0));
        assert!(build::offset_of(&new_a, l).is_ok());
        // The offset's own offset moves with its start station.
        let off2 = p.alignment("Off2").unwrap();
        let l2 = off2.offset_of.as_ref().unwrap();
        assert_eq!((l2.start, l2.end), (Some(1120.0), Some(1280.0)));
        assert_eq!(off2.sta_start, Some(1120.0));
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
        // EQ=: stations past the equation shift, the ones before stay.
        let p = crate::project::tests::temp_project("restationoffsetseq");
        let main = data("Main", 0.0, None);
        p.save_alignment(&main).unwrap();
        p.save_alignment(&data("Off", 250.0, Some(link("Main", 250.0, 450.0)))).unwrap();
        p.save_alignment(&data("Off2", 270.0, Some(link("Off", 270.0, 330.0)))).unwrap();
        let new_main = restationed(&main, "Main", StationEdits { adds: vec![(200.0, 250.0)], ..Default::default() }).unwrap();
        let (old_a, new_a) = (Alignment::new(&main).unwrap(), Alignment::new(&new_main).unwrap());
        // What the history save writes before it rebuilds the offsets.
        let mut adjust = Vec::new();
        restationed_offsets(&p.core(), "Main", &old_a, &new_a, 0, &mut adjust);
        for a in &adjust {
            p.save_alignment(a).unwrap();
        }
        let off = p.alignment("Off").unwrap();
        let l = off.offset_of.as_ref().unwrap();
        assert_eq!((l.start, l.end), (Some(300.0), Some(500.0)));
        assert_eq!(off.sta_start, Some(300.0));
        assert!(build::offset_of(&new_a, l).is_ok());
        let off2 = p.alignment("Off2").unwrap();
        let l2 = off2.offset_of.as_ref().unwrap();
        assert_eq!((l2.start, l2.end), (Some(320.0), Some(380.0)));
        assert_eq!(off2.sta_start, Some(320.0));
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn per_pi_curves_on_create() {
        let p = |x: f64, y: f64| Point::new(y, x);
        // 4 PIs: two interior ones, a right turn then a left turn.
        let pts = [p(0.0, 0.0), p(300.0, 0.0), p(500.0, -200.0), p(800.0, -200.0)];
        let c = PiCurves::parse(Some("100,-"), Some("30,0")).unwrap();
        let pis = c.pis(&pts).unwrap();
        assert_eq!((pis[1].radius, pis[1].spiral_in, pis[2].radius, pis[2].spiral_in), (Some(100.0), 30.0, None, 0.0));
        assert_eq!((pis[0].radius, pis[3].radius), (None, None), "ends never curve");
        let d = layout_alignment("A", &pts, &c, 0.0).unwrap();
        let a = Alignment::new(&d).unwrap();
        assert_eq!(a.elements.iter().map(Element::type_name).collect::<Vec<_>>(), ["Line", "Spiral", "Curve", "Spiral", "Line", "Line"]);
        // One value is for every interior PI; 0 is no curve too.
        let one = PiCurves::parse(Some("80"), None).unwrap().pis(&pts).unwrap();
        assert_eq!((one[1].radius, one[2].radius), (Some(80.0), Some(80.0)));
        assert_eq!(PiCurves::parse(Some("0,90"), None).unwrap().pis(&pts).unwrap()[1].radius, None);
        // Refusals: the wrong count says how many interior PIs there are; a spiral without a radius.
        let e = PiCurves::parse(Some("100,90,80"), None).unwrap().pis(&pts).unwrap_err();
        assert!(e.contains("R= has 3 values but the alignment has 2 interior PIs"), "{e}");
        let e = PiCurves::parse(Some("100"), Some("10,20,30")).unwrap().pis(&pts).unwrap_err();
        assert!(e.contains("L= has 3 values"), "{e}");
        let e = PiCurves::parse(Some("100,-"), Some("20,20")).unwrap().pis(&pts).unwrap_err();
        assert!(e.contains("interior PI 2 (PI 3), which has no radius"), "{e}");
        assert!(PiCurves::parse(Some("100,x"), None).unwrap_err().contains("'x' is not a radius"));
        assert!(PiCurves::parse(Some("-5"), None).is_err());
        // RD_ALIGNDEFINE's arguments: lists and the name.
        let d = DefineArgs::parse("Main Road R=100,200 L=20 S=1000").unwrap();
        assert_eq!((d.name.as_deref(), d.curves.radii.clone(), d.curves.spirals.clone(), d.sta_start), (Some("Main Road"), vec![Some(100.0), Some(200.0)], vec![20.0], 1000.0));
        assert!(PiCurves::parse(None, None).unwrap().is_empty() && !d.curves.is_empty());
    }

    fn define_submit(d: &mut DefineDialog, name: &str, r: &str, l: &str, s: &str) -> CommandStep {
        let v = [("name", name), ("r", r), ("l", l), ("s", s)].map(|(k, v)| (k.to_string(), DialogValue::Text(v.into())));
        d.on_dialog_response(DialogResponse::Submitted(v.into_iter().collect()))
    }

    fn define_shown(def: &DialogDef) -> [String; 4] {
        let shown = |id: &str| {
            crate::commands::dialogs_hunt::controls(def).into_iter().find_map(|c| match c {
                DialogControl::Text { id: i, default, .. } if i == id => Some(default.clone()),
                _ => None,
            })
        };
        ["name", "r", "l", "s"].map(|id| shown(id).unwrap_or_else(|| panic!("no {id} Text")))
    }

    /// RD_ALIGNLAYOUT's dialog opens with four blank fields.
    #[test]
    fn layout_dialog_fill() {
        let d = LayoutDialog::new(vec!["Main St".into()]);
        assert_eq!(define_shown(&d.modal_dialog().expect("open")), ["", "", "", ""].map(String::from));
    }

    /// OK doesn't dispatch: it goes on to the PI clicks, and only their
    /// Enter dispatches, once, with AT= and the typed options (always S=,
    /// spaces in NAME as _). Enter with no clicks dispatches a bare AT=, as
    /// the typed form's clicks do (the command then refuses it). Bad values
    /// or a name already used reopen with the error and the values kept;
    /// Cancel ends. Closed, the dialog is not offered again.
    #[test]
    fn layout_dialog_responses() {
        let open = || LayoutDialog::new(vec!["Main St".into()]);
        let submit = |d: &mut LayoutDialog, name: &str, r: &str, l: &str, s: &str| {
            let v = [("name", name), ("r", r), ("l", l), ("s", s)].map(|(k, v)| (k.to_string(), DialogValue::Text(v.into())));
            d.on_dialog_response(DialogResponse::Submitted(v.into_iter().collect()))
        };
        let ok = |name: &str, r: &str, l: &str, s: &str| {
            let mut d = open();
            let step = submit(&mut d, name, r, l, s);
            assert!(matches!(step, CommandStep::NeedPoint), "OK must not dispatch before the clicks: {step:?}");
            assert!(d.modal_dialog().is_none());
            assert_eq!(d.prompt(), "RD_ALIGNLAYOUT  Pick PI 1:");
            for pt in [[0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [100.0, 50.5, 0.0]] {
                assert!(matches!(d.on_point(pt), CommandStep::NeedPoint));
            }
            assert_eq!(d.on_cursor_move([0.0, 9.0, 0.0]).len(), 3 + 6, "three lines and a cross per PI");
            assert!(d.prompt().contains("Pick PI 4 (click the last mark again to remove it), Enter to finish"), "{}", d.prompt());
            match d.on_enter() {
                CommandStep::Dispatch(line) => line,
                other => panic!("expected one dispatch at Enter, got {other:?}"),
            }
        };
        let at = "AT=0,0;100,0;100,50.5";
        assert_eq!(ok("", "", "", ""), format!("RD_ALIGNLAYOUT {at} S=0"));
        assert_eq!(ok(" Side  Road ", "100, -, 200", "20, 0, 20", "1+000"), format!("RD_ALIGNLAYOUT {at} NAME=Side_Road R=100,-,200 L=20,0,20 S=1+000"));
        assert_eq!(ok("Main", "150", "", ""), format!("RD_ALIGNLAYOUT {at} NAME=Main R=150 S=0"));
        assert_eq!(ok("", "100,-,200", "20,0,30", ""), format!("RD_ALIGNLAYOUT {at} R=100,-,200 L=20,0,30 S=0"));
        // Enter with no clicks: what the typed form's clicks give.
        let mut d = open();
        submit(&mut d, "", "", "", "");
        let mut typed = PickPis { picks: Vec::new(), opts: "S=0".into() };
        match (d.on_enter(), typed.on_enter()) {
            (CommandStep::Dispatch(a), CommandStep::Dispatch(b)) => assert_eq!(a, b),
            other => panic!("{other:?}"),
        }

        for (name, r, l, s, err) in [
            ("", "x", "", "", "'x' is not a radius"),
            ("", "", "y", "", "L"),
            ("", "", "20", "", "spiral at interior PI 1 with no radius"),
            ("", "100,-,200", "20", "", "spiral at interior PI 2 with no radius"),
            ("", "100,-", "0,30", "", "spiral at interior PI 2 with no radius"),
            ("", "", "", "abc", "'abc' is not a station"),
            ("main st", "", "", "", "already an alignment named 'main st'"),
            ("Main_St", "", "", "", "already an alignment named 'Main St'"),
            ("#1A", "", "", "", "can't be an alignment name"),
            ("*", "", "", "", "can't be an alignment name"),
        ] {
            let mut d = open();
            assert!(matches!(submit(&mut d, name, r, l, s), CommandStep::NeedPoint), "{name} {r} {l} {s}");
            assert!(d.error.as_deref().unwrap().contains(err), "{:?}", d.error);
            assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
            let def = d.modal_dialog().expect("reopened");
            assert!(matches!(&def.rows[0].controls[0], DialogControl::InfoText { text, .. } if text.contains(err)));
            assert_eq!(define_shown(&def), [name, r, l, s].map(String::from));
        }

        let mut d = open();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }

    /// RD_ALIGNDEFINE's dialog opens with four blank fields.
    #[test]
    fn define_dialog_fill() {
        let d = DefineDialog::default();
        assert_eq!(define_shown(&d.modal_dialog().expect("open")), ["", "", "", ""].map(String::from));
    }

    /// OK doesn't dispatch: it goes on to the object picks (first object,
    /// then a gathering that takes windows), and only their Enter
    /// dispatches, once, with #handles@x,y and the typed arguments (always
    /// S=). Enter with nothing picked cancels, as in the typed form. Bad
    /// values reopen with the error and the values kept; Cancel ends.
    /// Closed, the dialog is not offered again.
    #[test]
    fn define_dialog_responses() {
        let ok = |name: &str, r: &str, l: &str, s: &str| {
            let mut d = DefineDialog::default();
            let step = define_submit(&mut d, name, r, l, s);
            assert!(matches!(step, CommandStep::NeedPoint), "OK must not dispatch before the pick: {step:?}");
            assert!(d.modal_dialog().is_none());
            assert!(d.needs_object_pick() && !d.is_selection_gathering());
            assert!(d.prompt().contains("near its start"), "{}", d.prompt());
            assert!(matches!(d.on_object_pick(Handle::from(0x1A), [5.0, 6.5, 0.0]), CommandStep::NeedPoint));
            assert!(!d.needs_object_pick() && d.is_selection_gathering() && d.accepts_drag_selection());
            assert!(matches!(d.on_selection_complete(vec![Handle::from(0x1A), Handle::from(0x2B)]), CommandStep::NeedPoint));
            match d.on_enter() {
                CommandStep::Dispatch(line) => line,
                other => panic!("expected one dispatch at Enter, got {other:?}"),
            }
        };
        assert_eq!(ok("", "", "", ""), "RD_ALIGNDEFINE #1A,2B@5,6.5 S=0");
        assert_eq!(ok(" Main  Road ", "100, -, 200", "20", "1000"), "RD_ALIGNDEFINE #1A,2B@5,6.5 Main Road R=100,-,200 L=20 S=1000");
        assert_eq!(ok("", "150", "", ""), "RD_ALIGNDEFINE #1A,2B@5,6.5 R=150 S=0");
        // Enter before any pick cancels, as the typed form does.
        let mut d = DefineDialog::default();
        define_submit(&mut d, "", "", "", "");
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        // A dialog not yet answered ignores picks.
        let mut d = DefineDialog::default();
        assert!(!d.needs_object_pick() && !d.is_selection_gathering() && !d.accepts_drag_selection());
        assert!(matches!(d.on_object_pick(Handle::from(1), [0.0; 3]), CommandStep::NeedPoint));

        for (name, r, l, s, err) in [
            ("", "x", "", "", "'x' is not a radius"),
            ("", "-5", "", "", "R"),
            ("", "", "", "abc", "'S=abc' is not a number"),
            ("", "", "", "nan", "'nan' is not a station"),
            ("#1A", "", "", "", "can't start with #"),
            ("A=B", "", "", "", "contain ="),
        ] {
            let mut d = DefineDialog::default();
            assert!(matches!(define_submit(&mut d, name, r, l, s), CommandStep::NeedPoint), "{name} {r} {l} {s}");
            assert!(d.error.as_deref().unwrap().contains(err), "{:?}", d.error);
            assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
            let def = d.modal_dialog().expect("reopened");
            assert!(matches!(&def.rows[0].controls[0], DialogControl::InfoText { text, .. } if text.contains(err)));
            assert_eq!(define_shown(&def), [name, r, l, s].map(String::from));
        }

        let mut d = DefineDialog::default();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }

    /// DEL= and REV= parse as on/off, off by default.
    #[test]
    fn define_args_take_del_and_rev() {
        let d = DefineArgs::parse("Main DEL=on REV=yes S=5").unwrap();
        assert_eq!((d.name.as_deref(), d.delete, d.reverse, d.sta_start), (Some("Main"), true, true, 5.0));
        let d = DefineArgs::parse("Main").unwrap();
        assert!(!d.delete && !d.reverse);
        assert!(!DefineArgs::parse("del=off").unwrap().delete);
        assert!(DefineArgs::parse("DEL=maybe").err().unwrap().contains("use on or off"));
    }

    /// The dialog's checkbox writes DEL=on, unticked writes nothing.
    #[test]
    fn define_dialog_delete_checkbox() {
        // Nothing cached: Enter at the picks dispatches at once.
        let def = DefineDialog::default().modal_dialog().unwrap();
        let tick = crate::commands::dialogs_hunt::controls(&def).into_iter().find_map(|c| match c {
            DialogControl::Checkbox { id, default, .. } if id == "delete" => Some(*default),
            _ => None,
        });
        assert_eq!(tick, Some(false), "off by default");
        for (on, want) in [(true, " DEL=on"), (false, "")] {
            let mut d = DefineDialog::default();
            let v: std::collections::HashMap<String, DialogValue> = [
                ("name", DialogValue::Text("Main".into())),
                ("r", DialogValue::Text(String::new())),
                ("l", DialogValue::Text(String::new())),
                ("s", DialogValue::Text(String::new())),
                ("delete", DialogValue::Bool(on)),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
            d.on_dialog_response(DialogResponse::Submitted(v));
            let mut pick = d.then.take().expect("the picks follow");
            assert_eq!(pick.args, format!("Main S=0{want}"));
            pick.on_object_pick(Handle::from(0x10u64), [1.0, 2.0, 0.0]);
            // Nothing cached for this handle: Enter dispatches at once.
            let line = super::super::common::testutil::dispatched(pick.on_enter());
            assert!(line.starts_with("RD_ALIGNDEFINE #10@1,2 Main S=0"), "{line}");
        }
    }

    fn pick_with_paths(paths: &[(u64, Vec<build::Segment>)]) -> PickPolyline {
        PickPolyline::new("S=0".into(), Some(std::sync::Arc::new(paths.iter().cloned().collect())))
    }

    /// After the picks, Enter shows the arrow; a click puts the start at the
    /// chain's end nearer it (twice in the same place changes nothing, so a
    /// click the host delivers twice still works), and Enter dispatches with
    /// REV=on when the start is the far end, without it otherwise.
    #[test]
    fn define_direction_arrow_starts_at_the_clicked_end() {
        let seg = |a: (f64, f64), b: (f64, f64)| build::Segment { start: Point::new(a.1, a.0), end: Point::new(b.1, b.0), bulge: 0.0 };
        let mut c = pick_with_paths(&[(0x20, vec![seg((0.0, 0.0), (100.0, 0.0))]), (0x21, vec![seg((100.0, 0.0), (100.0, 80.0))])]);
        c.on_object_pick(Handle::from(0x20u64), [1.0, 0.0, 0.0]);
        c.on_selection_complete(vec![Handle::from(0x21u64)]);
        assert!(c.prompt().contains("Select more"));
        assert!(matches!(c.on_enter(), CommandStep::NeedPoint), "Enter shows the arrow instead of dispatching");
        assert!(c.prompt().contains("Click near the end where the alignment should start"), "{}", c.prompt());
        assert!(!c.is_selection_gathering() && !c.accepts_drag_selection());
        let wires = |c: &mut PickPolyline| {
            let w = c.on_cursor_move([0.0, 0.0, 0.0]);
            assert!(w.len() >= 4, "chain, ring and an arrow of three lines: {}", w.len());
            format!("{w:?}")
        };
        let before = wires(&mut c);
        c.on_point([98.0, 75.0, 0.0]);
        let after = wires(&mut c);
        assert_ne!(before, after, "a click near the far end moves the start there at once");
        c.on_point([98.0, 75.0, 0.0]);
        assert_eq!(after, wires(&mut c), "the same click again keeps it there");
        c.on_point([3.0, -2.0, 0.0]);
        assert_eq!(before, wires(&mut c), "a click near the first end puts the start back");
        let line = super::super::common::testutil::dispatched(c.on_enter());
        assert_eq!(line, "RD_ALIGNDEFINE #20,21@1,0 S=0");
        // Started at the far end: the dispatch carries REV=on.
        let mut c = pick_with_paths(&[(0x20, vec![seg((0.0, 0.0), (100.0, 0.0))])]);
        c.on_object_pick(Handle::from(0x20u64), [1.0, 0.0, 0.0]);
        c.on_enter();
        c.on_point([90.0, 10.0, 0.0]);
        c.on_point([90.0, 10.0, 0.0]);
        assert_eq!(super::super::common::testutil::dispatched(c.on_enter()), "RD_ALIGNDEFINE #20@1,0 S=0 REV=on");
    }

    /// Two drawings (host tabs) can each be part-way through
    /// `RD_ALIGNDEFINE`. Handle 0x20 names a different object in each, so a
    /// pick loop must use the paths cached by its own command. A shared cache
    /// previews the other drawing's arrow, and an Enter the user aimed at
    /// their own chain would reverse the wrong one.
    #[test]
    fn each_define_pick_loop_uses_its_own_drawings_paths() {
        let seg = |a: (f64, f64), b: (f64, f64)| build::Segment { start: Point::new(a.1, a.0), end: Point::new(b.1, b.0), bulge: 0.0 };
        // The same handle is a 100 m line east in one drawing and north in
        // the other.
        let mut east = pick_with_paths(&[(0x20, vec![seg((0.0, 0.0), (100.0, 0.0))])]);
        let mut north = pick_with_paths(&[(0x20, vec![seg((0.0, 0.0), (0.0, 100.0))])]);
        for pick in [&mut east, &mut north] {
            pick.on_object_pick(Handle::from(0x20u64), [1.0, 0.0, 0.0]);
            assert!(matches!(pick.on_enter(), CommandStep::NeedPoint), "the arrow shows");
        }
        let east_wires = format!("{:?}", east.on_cursor_move([0.0; 3]));
        let north_wires = format!("{:?}", north.on_cursor_move([0.0; 3]));
        assert_ne!(east_wires, north_wires, "each loop previews its own drawing's line");
    }

    /// Objects that don't join up give no arrow: Enter dispatches and the
    /// command explains.
    #[test]
    fn define_direction_skips_a_broken_chain() {
        let seg = |a: (f64, f64), b: (f64, f64)| build::Segment { start: Point::new(a.1, a.0), end: Point::new(b.1, b.0), bulge: 0.0 };
        let mut c = pick_with_paths(&[(0x20, vec![seg((0.0, 0.0), (10.0, 0.0))]), (0x21, vec![seg((50.0, 50.0), (60.0, 50.0))])]);
        c.on_object_pick(Handle::from(0x20u64), [1.0, 0.0, 0.0]);
        c.on_selection_complete(vec![Handle::from(0x21u64)]);
        let line = super::super::common::testutil::dispatched(c.on_enter());
        assert!(line.starts_with("RD_ALIGNDEFINE #20,21@"), "{line}");
        assert!(c.on_cursor_move([0.0; 3]).is_empty());
    }

    /// The reversed path runs back to front and an arc keeps its sweep.
    #[test]
    fn reverse_path_flips_order_and_bulge() {
        let a = build::Segment { start: Point::new(0.0, 0.0), end: Point::new(0.0, 10.0), bulge: 0.0 };
        let b = build::Segment { start: Point::new(0.0, 10.0), end: Point::new(10.0, 20.0), bulge: 0.4 };
        let r = reverse_path(&[a, b]);
        assert_eq!((r[0].start, r[0].end, r[0].bulge), (b.end, b.start, -0.4));
        assert_eq!((r[1].start, r[1].end), (a.end, a.start));
        // A quarter circle sampled ends on both its ends.
        let q = build::Segment { start: Point::new(0.0, 10.0), end: Point::new(10.0, 0.0), bulge: (std::f64::consts::FRAC_PI_2 / 4.0).tan() };
        let pts = segment_points(&q);
        assert!(pts.first().unwrap().distance(q.start) < 1e-9 && pts.last().unwrap().distance(q.end) < 1e-9);
        // Every sample is one radius from the centre (10, 0) → radius 10.
        assert!(pts.iter().all(|p| (p.distance(Point::new(0.0, 0.0)) - 10.0).abs() < 1e-9), "{pts:?}");
    }

    /// Handles no longer in the drawing are skipped quietly.
    #[test]
    fn erase_sources_skips_missing_handles() {
        let mut host = TestHost::new();
        let notes = erase_sources(&mut host, &[Handle::from(0x99u64)]);
        assert_eq!(notes, vec!["  Deleted 0 source objects.".to_string()]);
    }

    /// DEL=on erases the sources, but keeps objects on a locked layer and
    /// Civil-OCS's own, and says so.
    #[test]
    fn erase_sources_keeps_locked_and_tagged() {
        let mut host = TestHost::new();
        let line = |h: &mut TestHost| h.add_entity(EntityType::Line(ocs_plugin_api::host::codec::entities::Line::from_coords(0.0, 0.0, 0.0, 10.0, 0.0, 0.0)));
        let (free, locked) = (line(&mut host), line(&mut host));
        let tag = Tag::alignment("Main");
        draw::add_tagged(&mut host, vec![EntityType::Line(ocs_plugin_api::host::codec::entities::Line::from_coords(0.0, 0.0, 0.0, 10.0, 0.0, 0.0))], &tag);
        let ours = host.tagged(&tag)[0];
        let mut layer = ocs_plugin_api::host::codec::tables::Layer::new("LOCKED");
        layer.flags.locked = true;
        host.doc.layers.add(layer).unwrap();
        host.doc.get_entity_mut(locked).unwrap().common_mut().layer = "LOCKED".into();
        let notes = erase_sources(&mut host, &[free, locked, ours]);
        assert!(host.doc.get_entity(free).is_none(), "the free line is erased");
        assert!(host.doc.get_entity(locked).is_some() && host.doc.get_entity(ours).is_some());
        let text = notes.join("\n");
        assert!(text.contains("layer 'LOCKED' is locked") && text.contains("Civil-OCS object") && text.contains("Deleted 1 source"), "{text}");
    }

    /// On a drawing too big to send whole (#2531) the lock check cannot read the
    /// layers, so nothing is erased and the notes say why; on a small one with a
    /// view the sources go as before.
    #[test]
    fn erase_sources_keeps_everything_on_a_big_drawing() {
        let dir = civil_engine::test_support::TempDir::new("erase-big");
        for (len, erased) in [(draw::BIG_DRAWING_BYTES + 1, false), (1 << 20, true)] {
            let mut host = TestHost::new();
            host.view = Some(draw::write_view_file(dir.path(), len));
            let line = host.add_entity(EntityType::Line(ocs_plugin_api::host::codec::entities::Line::from_coords(0.0, 0.0, 0.0, 10.0, 0.0, 0.0)));
            let notes = erase_sources(&mut host, &[line]).join("\n");
            assert_eq!(host.doc.get_entity(line).is_none(), erased, "{len}: {notes}");
            assert!(erased || notes.contains("too large"), "{notes}");
        }
    }

    /// A temporary PI table file: its folder goes when it does, so a failed
    /// assertion doesn't leave a `civil-*` folder behind. The folder is made
    /// through the shared test guard, so the thread's end removes it too.
    struct TableFile(std::path::PathBuf);

    impl std::ops::Deref for TableFile {
        type Target = std::path::Path;
        fn deref(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl AsRef<std::path::Path> for TableFile {
        fn as_ref(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TableFile {
        fn drop(&mut self) {
            if let Some(dir) = self.0.parent() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }

    /// A project holding `data` as "Main St", and the data as the commands
    /// read it back from the file (a 1-ULP difference can appear from the
    /// JSON round trip), for the dialogs that re-read the alignment at OK to
    /// see a change made while they were open.
    fn dialog_project_with(data: &AlignmentData, tag: &str) -> (Project, AlignmentData) {
        let p = crate::project::tests::temp_project(tag);
        p.save_alignment(data).unwrap();
        let read = p.alignment(data.name.as_deref().unwrap_or("Main St")).unwrap();
        (p, read)
    }

    /// An alignment of 3 PIs with a 200 m curve, its PI table rows, and a
    /// dialog whose table file is in a temporary folder.
    fn edit_dialog(tag: &str) -> (AlignEditDialog, TableFile) {
        let p = |x: f64, y: f64| Point::new(y, x);
        let pts = [p(0.0, 0.0), p(0.0, 500.0), p(500.0, 500.0)];
        let built = layout_alignment("Main St", &pts, &PiCurves::parse(Some("200.0"), None).unwrap(), 0.0).unwrap();
        let (project, data) = dialog_project_with(&built, &format!("alignedit-{tag}"));
        let a = Alignment::new(&data).unwrap();
        let with_sta = build::to_pis_with_stations(&a).unwrap();
        let rows = pitable::rows(&with_sta.iter().map(|(p, s)| (*p, Some(*s))).collect::<Vec<_>>());
        let path = TableFile(project.pi_table_path("Main St"));
        let expect = source_fingerprint(&[project.core().alignment_path("Main St")]);
        let d = AlignEditDialog { data, name: "Main St".into(), path: path.0.clone(), rows, error: None, notice: None, closed: false, project, expect };
        (d, path)
    }

    fn submit(rows: Vec<Vec<String>>) -> DialogResponse {
        DialogResponse::Submitted([("pis".to_string(), DialogValue::Table(rows))].into_iter().collect())
    }

    fn table_of(def: &DialogDef) -> (&Vec<String>, &Vec<Vec<String>>, bool, bool) {
        def.rows
            .iter()
            .flat_map(|r| &r.controls)
            .find_map(|c| match c {
                DialogControl::Table { id, headers, rows, allow_add, allow_delete, .. } if id == "pis" => {
                    Some((headers, rows, *allow_add, *allow_delete))
                }
                _ => None,
            })
            .expect("the PI table")
    }

    #[test]
    fn align_edit_dialog_shows_the_pi_table() {
        let (d, path) = edit_dialog("show");
        let def = d.modal_dialog().expect("the dialog is offered");
        assert_eq!(def.title, "PI table of 'Main St'");
        let (headers, rows, add, delete) = table_of(&def);
        assert_eq!(headers, &["PI", "Station", "Northing", "Easting", "Radius", "SpiralIn", "SpiralOut", "Radius2", "SpiralIn2", "SpiralOut2", "Turn1"]);
        assert!(add && delete);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1][4], "200.000000");
        assert_eq!(rows[0][1], "0+000.000");
        assert!(!path.exists(), "opening writes nothing");
        assert_eq!(d.prompt(), "RD_ALIGNEDIT  PI table of 'Main St':");
    }

    #[test]
    fn align_edit_ok_writes_the_table_and_applies_it() {
        let (mut d, path) = edit_dialog("ok");
        let mut rows = d.rows.clone();
        rows[1][4] = "150".into();
        rows[1][1] = "9+999".into(); // Station is only for reading.
        match d.on_dialog_response(submit(rows)) {
            CommandStep::Dispatch(s) => assert!(s.starts_with("RD_ALIGNREDRAW Main St EXPECT="), "{s}"),
            _ => panic!("OK applies through RD_ALIGNREDRAW"),
        }
        assert!(d.modal_dialog().is_none(), "the dialog doesn't open again after OK");
        let table = pitable::read(&path).unwrap();
        assert_eq!(table[1].radius, Some(150.0));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("9+999"), "{text}");
        assert!(text.lines().nth(1).unwrap().starts_with("1,0+000.000,"), "{text}");
    }

    /// The PI table dialog's rows and an alignment window Save in another
    /// process (#2476's race, Hunt 30): OK does not apply the rows it showed
    /// over the window's change. The dialog keeps itself open with the
    /// current rows, writes no table file, and its dispatch line's
    /// fingerprint refuses a stale line.
    #[test]
    fn a_pi_table_dialog_does_not_apply_rows_over_a_change_made_meanwhile() {
        use crate::commands::profiles_hunt::{with_config, TestHost};
        let (mut d, path) = edit_dialog("race");
        let rows = d.rows.clone();
        // The table as the dialog would write it at OK, from its rows.
        pitable::write(&path, &d.check(&rows).unwrap()).unwrap();
        let csv = std::fs::read_to_string(&path).unwrap();
        let old_expect = source_fingerprint(&[d.project.core().alignment_path("Main St")]);
        // The window saves a changed PI while the dialog waits.
        let mut changed = d.project.alignment("Main St").unwrap();
        let mut pis = build::to_pis(&Alignment::new(&changed).unwrap()).unwrap();
        pis[1].radius = None;
        changed.coord_geom = build::from_pis(&pis).unwrap();
        d.project.save_alignment(&changed).unwrap();
        let saved = std::fs::read(d.project.core().alignment_path("Main St")).unwrap();
        // OK with the rows on screen: kept open, nothing written or applied.
        assert!(matches!(d.on_dialog_response(submit(rows.clone())), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("changed while this dialog was open"), "{:?}", d.error);
        let def = d.modal_dialog().expect("the dialog stays open");
        let (_, shown, _, _) = table_of(&def);
        assert_ne!(shown, &rows, "the current rows replace the ones on screen");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), csv, "the table file is not rewritten with the stale rows");
        assert_eq!(std::fs::read(d.project.core().alignment_path("Main St")).unwrap(), saved, "the window's save is kept");
        // OK again, with the current rows: the line carries the new
        // fingerprint and applies cleanly.
        let shown = shown.clone();
        let line = match d.on_dialog_response(submit(shown)) {
            CommandStep::Dispatch(s) => s,
            other => panic!("the second OK applies: {other:?}"),
        };
        assert!(line.starts_with("RD_ALIGNREDRAW Main St EXPECT="), "{line}");
        let mut host = TestHost::new();
        with_config(&d.project, || align_redraw(&mut host, line.strip_prefix("RD_ALIGNREDRAW ").unwrap()));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(host.infos.last().unwrap().contains("has no changes"), "{:?}", host.infos.last());
        // A line kept from before the change is refused by its fingerprint.
        let mut host = TestHost::new();
        with_config(&d.project, || align_redraw(&mut host, &format!("Main St EXPECT={old_expect}")));
        assert!(host.errors.iter().any(|e| e.contains("changed while its table was open")), "{:?}", host.errors);
        assert_eq!(std::fs::read(d.project.core().alignment_path("Main St")).unwrap(), saved, "the refusal changed nothing");
    }

    /// The redraw line reads a name starting with # as a picked object;
    /// the dialog says so instead of dispatching it.
    #[test]
    fn align_edit_dialog_refuses_a_name_the_redraw_line_reads_as_a_pick() {
        let (mut d, path) = edit_dialog("pick-name");
        d.name = "#Main".into();
        let rows = d.rows.clone();
        assert!(matches!(d.on_dialog_response(submit(rows)), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("read this name as a pick"), "{:?}", d.error);
        assert!(!path.exists(), "nothing was written");
        assert!(d.modal_dialog().is_some(), "the dialog stays for the message");
    }

    #[test]
    fn align_elements_dialog_refuses_a_name_the_redraw_line_reads_as_a_pick() {
        let (mut d, path) = elements_dialog("pick-name");
        d.name = "#Main".into();
        let rows = d.rows.clone();
        assert!(matches!(d.on_dialog_response(elements_submit(rows)), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("read this name as a pick"), "{:?}", d.error);
        assert!(!path.exists(), "nothing was written");
    }

    #[test]
    fn align_edit_cancel_changes_nothing() {
        let (mut d, path) = edit_dialog("cancel");
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(!path.exists());
        // Enter (the end of a dispatched pick line) keeps the dialog.
        let (mut d, _path) = edit_dialog("enter");
        assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_some());
    }

    #[test]
    fn align_edit_bad_cells_reopen_with_the_error() {
        let (mut d, path) = edit_dialog("bad");
        std::fs::write(&path, "old").unwrap();
        let mut rows = d.rows.clone();
        rows.insert(1, vec![String::new(); 7]); // an added row left empty
        rows[2][2] = "abc".into();
        assert!(matches!(d.on_dialog_response(submit(rows)), CommandStep::NeedPoint));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old", "the table file is untouched");
        assert_eq!(d.error.as_deref(), Some("PI 2: northing 'abc' is not a number"));
        assert!(d.prompt().contains("PI 2: northing 'abc'"));
        let def = d.modal_dialog().expect("the dialog opens again");
        assert!(def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied: PI 2"))));
        // The typed rows come back, the blank one dropped and renumbered.
        let (_, back, _, _) = table_of(&def);
        assert_eq!(back.len(), 3);
        assert_eq!(back[1][0], "2");
        assert_eq!(back[1][2], "abc");

        // A radius that doesn't fit is refused the same way.
        let mut rows = back.clone();
        rows[1][2] = "500.000000".into();
        rows[1][4] = "900".into();
        assert!(matches!(d.on_dialog_response(submit(rows)), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("Radius 900 at PI 2 is too large"), "{:?}", d.error);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");

        // Fixed: OK goes through.
        let mut rows = back.clone();
        rows[1][2] = "500.000000".into();
        assert!(matches!(d.on_dialog_response(submit(rows)), CommandStep::Dispatch(_)));
        assert_eq!(pitable::read(&path).unwrap().len(), 3);
    }

    /// "Main St": two 500 m tangents meeting at a 90° PI with a 200 m curve
    /// and 30 m spirals on both sides.
    fn element_data() -> AlignmentData {
        let p = |x: f64, y: f64| Point::new(y, x);
        let pts = [p(0.0, 0.0), p(0.0, 500.0), p(500.0, 500.0)];
        layout_alignment("Main St", &pts, &PiCurves::parse(Some("200.0"), Some("30.0")).unwrap(), 0.0).unwrap()
    }

    /// An element-grid dialog on `data`, its PI table file in a temporary folder.
    fn elements_dialog_for(tag: &str, data: &AlignmentData) -> (AlignElementsDialog, TableFile) {
        let (project, data) = dialog_project_with(data, &format!("alignelements-{tag}"));
        let a = Alignment::new(&data).unwrap();
        let with_sta = build::to_pis_with_stations(&a).unwrap();
        let (rows, kinds) = element_grid(&a).unwrap();
        let pis = with_sta.into_iter().map(|(p, _)| p).collect();
        let path = TableFile(project.pi_table_path("Main St"));
        let expect = source_fingerprint(&[project.core().alignment_path("Main St")]);
        let d = AlignElementsDialog {
            data,
            name: "Main St".into(),
            path: path.0.clone(),
            pis,
            rows,
            kinds,
            error: None,
            notice: None,
            closed: false,
            project,
            expect,
        };
        (d, path)
    }

    fn elements_dialog(tag: &str) -> (AlignElementsDialog, TableFile) {
        elements_dialog_for(tag, &element_data())
    }

    /// An RD_ALIGNEDIT dialog on `data`, its PI table file in a temporary folder.
    fn pi_dialog_for(tag: &str, data: &AlignmentData) -> (AlignEditDialog, TableFile) {
        let (project, data) = dialog_project_with(data, &format!("alignedit-for-{tag}"));
        let a = Alignment::new(&data).unwrap();
        let with_sta = build::to_pis_with_stations(&a).unwrap();
        let rows = pitable::rows(&with_sta.iter().map(|(p, s)| (*p, Some(*s))).collect::<Vec<_>>());
        let path = TableFile(project.pi_table_path("Main St"));
        let expect = source_fingerprint(&[project.core().alignment_path("Main St")]);
        let d = AlignEditDialog { data, name: "Main St".into(), path: path.0.clone(), rows, error: None, notice: None, closed: false, project, expect };
        (d, path)
    }

    fn elements_submit(rows: Vec<Vec<String>>) -> DialogResponse {
        DialogResponse::Submitted([("elements".to_string(), DialogValue::Table(rows))].into_iter().collect())
    }

    fn elements_table_of(def: &DialogDef) -> (&Vec<String>, &Vec<Vec<String>>, bool, bool) {
        def.rows
            .iter()
            .flat_map(|r| &r.controls)
            .find_map(|c| match c {
                DialogControl::Table { id, headers, rows, allow_add, allow_delete, .. } if id == "elements" => {
                    Some((headers, rows, *allow_add, *allow_delete))
                }
                _ => None,
            })
            .expect("the element table")
    }

    /// Hunt 32: odd numbers in the radius and spiral cells are refused in the
    /// dialog and leave the PI table file unwritten.
    #[test]
    fn element_grid_refuses_odd_numbers_and_writes_nothing() {
        for (row, col, v) in [(2usize, 4usize, "nan"), (2, 4, "inf"), (2, 4, "-1"), (2, 4, "1e300"), (1, 3, "nan"), (1, 3, "-5"), (1, 3, "1e300"), (2, 4, "0.0000001")] {
            let (mut d, path) = elements_dialog(&format!("odd{row}{col}{}", v.len()));
            let mut rows = d.rows.clone();
            rows[row][col] = v.into();
            let step = d.on_dialog_response(elements_submit(rows));
            assert!(!matches!(step, CommandStep::Dispatch(_)), "{v} in ({row},{col}) must be refused");
            assert!(d.error.is_some(), "{v}: an error is shown");
            assert!(!path.0.exists(), "{v}: no PI table written");
        }
    }

    #[test]
    fn element_grid_shows_one_row_per_element() {
        let (d, path) = elements_dialog("show");
        let def = d.modal_dialog().expect("the dialog is offered");
        assert_eq!(def.title, "Elements of 'Main St'");
        let (headers, rows, add, delete) = elements_table_of(&def);
        assert_eq!(headers, &ELEMENT_HEADERS);
        assert!(!add && !delete, "elements can't be added or cut");
        let types: Vec<&str> = rows.iter().map(|r| r[0].as_str()).collect();
        assert_eq!(types, ["Line", "Spiral", "Curve", "Spiral", "Line"]);
        assert_eq!(rows[0][1], "0+000.00");
        assert_eq!(rows[2][4], "200.000000");
        assert_eq!(rows[1][3], "30.000000");
        assert_eq!(rows[3][3], "30.000000");
        assert_eq!(rows[1][5], "77.459667", "A = sqrt(200 · 30)");
        assert_eq!(rows[2][6], "81°24'20.3\"", "the 90° turn less both spirals");
        assert!(rows[1][6].contains('°'));
        let a = Alignment::new(&element_data()).unwrap();
        assert_eq!(rows[0][3], pitable::fmt(a.elements[0].length()));
        assert!(!path.exists(), "opening writes nothing");
        assert_eq!(d.prompt(), "RD_ALIGNELEMENTS  Elements of 'Main St':");
    }

    #[test]
    fn element_edits_match_the_pi_table() {
        let data = element_data();
        let (mut grid, grid_path) = elements_dialog_for("match", &data);
        let mut rows = grid.rows.clone();
        // Rows 1, 2 and 3 are the curve's spiral in, curve and spiral out.
        rows[1][COL_LENGTH] = "40".into();
        rows[2][COL_RADIUS] = "150".into();
        rows[3][COL_LENGTH] = "45".into();
        match grid.on_dialog_response(elements_submit(rows)) {
            CommandStep::Dispatch(s) => assert!(s.starts_with("RD_ALIGNREDRAW Main St EXPECT="), "{s}"),
            _ => panic!("OK applies through RD_ALIGNREDRAW: {:?}", grid.error),
        }
        let from_grid = pitable::read(&grid_path).unwrap();
        assert_eq!(from_grid[1].radius, Some(150.0));
        assert_eq!((from_grid[1].spiral_in, from_grid[1].spiral_out), (40.0, 45.0));

        // The same changes made in the PI table give the same table.
        let (mut pi, pi_path) = pi_dialog_for("match", &data);
        let mut prows = pi.rows.clone();
        prows[1][4] = "150".into();
        prows[1][5] = "40".into();
        prows[1][6] = "45".into();
        assert!(matches!(pi.on_dialog_response(submit(prows)), CommandStep::Dispatch(_)));
        let from_pi = pitable::read(&pi_path).unwrap();
        assert!(pitable::same(&from_grid, &from_pi), "{from_grid:?} vs {from_pi:?}");
    }

    /// The element grid's rows and an alignment window Save in another
    /// process (#2476's race, Hunt 30): OK does not apply the grid it showed
    /// over the window's change. As the PI table dialog, it keeps itself open
    /// with the current elements, writes no table file, and its dispatch
    /// line's fingerprint refuses a stale line.
    #[test]
    fn an_element_grid_does_not_apply_rows_over_a_change_made_meanwhile() {
        use crate::commands::profiles_hunt::{with_config, TestHost};
        let (mut d, path) = elements_dialog("race");
        let rows = d.rows.clone();
        pitable::write(&path, &d.check(&rows).unwrap()).unwrap();
        let csv = std::fs::read_to_string(&path).unwrap();
        let old_expect = source_fingerprint(&[d.project.core().alignment_path("Main St")]);
        // The window saves a changed PI while the dialog waits.
        let mut changed = d.project.alignment("Main St").unwrap();
        let mut pis = build::to_pis(&Alignment::new(&changed).unwrap()).unwrap();
        pis[1].radius = None;
        changed.coord_geom = build::from_pis(&pis).unwrap();
        d.project.save_alignment(&changed).unwrap();
        let saved = std::fs::read(d.project.core().alignment_path("Main St")).unwrap();
        // OK with the rows on screen: kept open, nothing written or applied.
        assert!(matches!(d.on_dialog_response(elements_submit(rows.clone())), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("changed while this dialog was open"), "{:?}", d.error);
        let def = d.modal_dialog().expect("the dialog stays open");
        let (_, shown, _, _) = elements_table_of(&def);
        assert_ne!(shown, &rows, "the current elements replace the ones on screen");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), csv, "the table file is not rewritten with the stale rows");
        assert_eq!(std::fs::read(d.project.core().alignment_path("Main St")).unwrap(), saved, "the window's save is kept");
        // OK again, with the current elements: the line carries the new
        // fingerprint and applies cleanly.
        let shown = shown.clone();
        let line = match d.on_dialog_response(elements_submit(shown)) {
            CommandStep::Dispatch(s) => s,
            other => panic!("the second OK applies: {other:?}"),
        };
        assert!(line.starts_with("RD_ALIGNREDRAW Main St EXPECT="), "{line}");
        let mut host = TestHost::new();
        with_config(&d.project, || align_redraw(&mut host, line.strip_prefix("RD_ALIGNREDRAW ").unwrap()));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(host.infos.last().unwrap().contains("has no changes"), "{:?}", host.infos.last());
        // A line kept from before the change is refused by its fingerprint.
        let mut host = TestHost::new();
        with_config(&d.project, || align_redraw(&mut host, &format!("Main St EXPECT={old_expect}")));
        assert!(host.errors.iter().any(|e| e.contains("changed while its table was open")), "{:?}", host.errors);
        assert_eq!(std::fs::read(d.project.core().alignment_path("Main St")).unwrap(), saved, "the refusal changed nothing");
    }

    /// A project whose PI table is older than its alignment and holds an
    /// edit (PI 2's curve removed): the stale table a Save from the alignment
    /// window leaves behind. Returns the current PI table rows too.
    fn stale_table_project(tag: &str) -> (Project, std::path::PathBuf, Vec<Vec<String>>) {
        let (project, data) = dialog_project_with(&element_data(), tag);
        let a = Alignment::new(&data).unwrap();
        let with_sta = build::to_pi_table_with_stations(&a).unwrap();
        let current_rows = pitable::rows(&with_sta.iter().map(|(p, s)| (*p, Some(*s))).collect::<Vec<_>>());
        let mut pis = build::to_pis(&a).unwrap();
        pis[1].radius = None;
        let temp = Alignment::new(&AlignmentData { coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let path = project.pi_table_path("Main St");
        pitable::write(&path, &build::to_pi_table_with_stations(&temp).unwrap()).unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(&path).unwrap().set_times(std::fs::FileTimes::new().set_modified(old)).unwrap();
        (project, path, current_rows)
    }

    /// Hunt 33: the table file a dialog writes at OK is removed when its
    /// apply is refused (nothing is left to apply later over the window's
    /// Save), while a file edited since the dialog wrote it is kept.
    #[test]
    fn a_refused_dialog_line_removes_the_table_it_wrote() {
        use crate::commands::profiles_hunt::{with_config, TestHost};
        let (mut d, path) = edit_dialog("refused-drop");
        let line = match d.on_dialog_response(submit(d.rows.clone())) {
            CommandStep::Dispatch(s) => s,
            other => panic!("OK dispatches: {other:?}"),
        };
        assert!(path.exists(), "OK wrote the table");
        // The alignment window saves a changed PI before the line runs.
        let mut changed = d.project.alignment("Main St").unwrap();
        let mut pis = build::to_pis(&Alignment::new(&changed).unwrap()).unwrap();
        pis[1].radius = None;
        changed.coord_geom = build::from_pis(&pis).unwrap();
        d.project.save_alignment(&changed).unwrap();
        let saved = std::fs::read(d.project.core().alignment_path("Main St")).unwrap();
        let mut host = TestHost::new();
        with_config(&d.project, || align_redraw(&mut host, line.strip_prefix("RD_ALIGNREDRAW ").unwrap()));
        assert!(host.errors.iter().any(|e| e.contains("changed while its table was open")), "{:?}", host.errors);
        assert!(!path.exists(), "the refused dialog's table file is removed");
        assert_eq!(std::fs::read(d.project.core().alignment_path("Main St")).unwrap(), saved);
        // The bare form has nothing left to apply; it just redraws.
        let mut host = TestHost::new();
        with_config(&d.project, || align_redraw(&mut host, "Main St"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(host.infos.last().unwrap().contains("has no changes"), "{:?}", host.infos.last());
        assert_eq!(std::fs::read(d.project.core().alignment_path("Main St")).unwrap(), saved, "the window's save is kept");
        // A file edited since the dialog wrote it is kept by the refusal.
        std::fs::write(&path, "hand edit\n").unwrap();
        let mut host = TestHost::new();
        with_config(&d.project, || align_redraw(&mut host, line.strip_prefix("RD_ALIGNREDRAW ").unwrap()));
        assert!(host.errors.iter().any(|e| e.contains("edited since")), "{:?}", host.errors);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hand edit\n", "the hand edit is kept");
    }

    /// Hunt 33: a table left by an earlier edit is refused when the alignment
    /// changed after it was written; a hand edit made after the change (its
    /// file newer) still applies.
    #[test]
    fn a_pi_table_older_than_the_alignment_is_refused() {
        use crate::commands::profiles_hunt::{with_config, TestHost};
        let (project, table, _) = stale_table_project("redraw-older");
        let before = std::fs::read(project.core().alignment_path("Main St")).unwrap();
        let mut host = TestHost::new();
        with_config(&project, || align_redraw(&mut host, "Main St"));
        assert!(host.errors.iter().any(|e| e.contains("older than the alignment")), "{:?}", host.errors);
        assert_eq!(std::fs::read(project.core().alignment_path("Main St")).unwrap(), before, "nothing was applied");
        assert!(table.exists(), "the stale table is kept for the message");
        // A hand edit made after the alignment changed applies.
        let now = std::time::SystemTime::now() + std::time::Duration::from_secs(1);
        std::fs::File::options().write(true).open(&table).unwrap().set_times(std::fs::FileTimes::new().set_modified(now)).unwrap();
        let mut host = TestHost::new();
        with_config(&project, || align_redraw(&mut host, "Main St"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_ne!(std::fs::read(project.core().alignment_path("Main St")).unwrap(), before, "the newer hand edit applies");
    }

    /// Hunt 33: a table older than the alignment opens as the current rows
    /// (the file is kept until OK), so its OK cannot re-apply the old rows.
    #[test]
    fn a_stale_pi_table_opens_with_the_current_rows() {
        use crate::commands::profiles_hunt::{with_config, TestHost};
        let (project, path, current_rows) = stale_table_project("alignedit-stale");
        let before = std::fs::read(&path).unwrap();
        let mut host = TestHost::new();
        with_config(&project, || align_edit(&mut host, "Main St"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(host.infos.iter().any(|l| l.contains("older than the alignment")), "{:?}", host.infos);
        assert_eq!(host.interactive, 1, "the dialog opens");
        let def = host.started.last().unwrap().modal_dialog().expect("the dialog is offered");
        let (_, rows, _, _) = table_of(&def);
        assert_eq!(rows, &current_rows, "the current rows are shown, not the table's");
        assert_eq!(std::fs::read(&path).unwrap(), before, "opening (Cancel) leaves the file");
    }

    /// Hunt 33: the element grid shows the current elements for a stale
    /// table too, not the pending one's.
    #[test]
    fn a_stale_pi_table_opens_the_current_elements() {
        use crate::commands::profiles_hunt::{with_config, TestHost};
        let (project, path, _) = stale_table_project("alignelements-stale");
        let before = std::fs::read(&path).unwrap();
        let a = Alignment::new(&project.alignment("Main St").unwrap()).unwrap();
        let (want, _) = element_grid(&a).unwrap();
        let mut host = TestHost::new();
        with_config(&project, || align_elements(&mut host, "Main St"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(host.infos.iter().any(|l| l.contains("older than the alignment")), "{:?}", host.infos);
        let def = host.started.last().unwrap().modal_dialog().expect("the grid is offered");
        let (_, rows, _, _) = elements_table_of(&def);
        assert_eq!(rows, &want, "the current elements are shown, not the table's");
        assert_eq!(std::fs::read(&path).unwrap(), before, "opening (Cancel) leaves the file");
    }

    #[test]
    fn non_tangent_elements_get_the_rebuild_note() {
        // A line, then a 90° cw arc leaving it 45° off: applying the PI table
        // would rebuild the arc as tangent to the line.
        let p = |x: f64, y: f64| Point::new(y, x);
        let bulge = -(std::f64::consts::FRAC_PI_2 / 4.0).tan();
        let segs = [
            build::Segment { start: p(0.0, 0.0), end: p(100.0, 0.0), bulge: 0.0 },
            build::Segment { start: p(100.0, 0.0), end: p(200.0, 0.0), bulge },
        ];
        let data = AlignmentData { name: Some("Kinked".into()), coord_geom: build::from_segments(&segs).unwrap(), ..Default::default() };
        let a = Alignment::new(&data).unwrap();
        let pis = build::to_pis(&a).unwrap();
        let note = untangent_note("Kinked", &a, &data, &pis).unwrap().expect("the note applies");
        assert!(note.contains("'Kinked' has curves that aren't tangent to their lines"), "{note}");

        // The tangent "Main St" round-trips, so no note is printed for it.
        let data = element_data();
        let a = Alignment::new(&data).unwrap();
        assert!(untangent_note("Main St", &a, &data, &build::to_pis(&a).unwrap()).unwrap().is_none());
    }

    #[test]
    fn element_grid_puts_the_other_cells_back() {
        let (mut d, path) = elements_dialog("readonly");
        let mut rows = d.rows.clone();
        let (line_len, start, end) = (rows[0][3].clone(), rows[2][1].clone(), rows[2][2].clone());
        rows[0][3] = "1".into(); // a line's length
        rows[2][1] = "9+999".into(); // a curve's start station
        rows[2][2] = "9+999".into(); // its end station
        rows[2][6] = "0°00'00.0\"".into(); // its delta
        rows[1][5] = "0".into(); // a spiral's A
        assert!(matches!(d.on_dialog_response(elements_submit(rows)), CommandStep::Dispatch(_)));
        // The saved table is the alignment's own PI table: those cells count for nothing.
        let original = Alignment::new(&element_data()).unwrap();
        assert!(pitable::same(&pitable::read(&path).unwrap(), &build::to_pis(&original).unwrap()));
        assert_eq!((&d.rows[0][3], &d.rows[2][1], &d.rows[2][2]), (&line_len, &start, &end));
    }

    #[test]
    fn element_grid_bad_edits_reopen_with_the_error() {
        let (mut d, path) = elements_dialog("bad");
        std::fs::write(&path, "old").unwrap();
        let original_start = d.rows[2][1].clone();
        let mut rows = d.rows.clone();
        rows[2][COL_RADIUS] = "abc".into();
        assert!(matches!(d.on_dialog_response(elements_submit(rows)), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("Element 3 (Curve): radius 'abc' is not a number"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old", "the table file is untouched");
        let def = d.modal_dialog().expect("the dialog opens again");
        assert!(def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied: Element 3"))));
        let (_, back, _, _) = elements_table_of(&def);
        assert_eq!(back[2][COL_RADIUS], "abc", "the typed cell comes back");
        assert_eq!(back[2][1], original_start, "the other cells are put back");

        // A radius that doesn't fit is refused by the same build as the PI table.
        let mut rows = back.clone();
        rows[2][COL_RADIUS] = "900".into();
        assert!(matches!(d.on_dialog_response(elements_submit(rows)), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("Radius 900 at PI 2 is too large"), "{:?}", d.error);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");

        // A negative spiral length.
        let mut rows = back.clone();
        rows[2][COL_RADIUS] = "200".into();
        rows[1][COL_LENGTH] = "-5".into();
        assert!(matches!(d.on_dialog_response(elements_submit(rows)), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("Element 2 (Spiral): length '-5' is not a length"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");

        // Fixed: OK goes through.
        let mut rows = back.clone();
        rows[2][COL_RADIUS] = "150".into();
        assert!(matches!(d.on_dialog_response(elements_submit(rows)), CommandStep::Dispatch(_)));
        assert_eq!(pitable::read(&path).unwrap()[1].radius, Some(150.0));
    }

    #[test]
    fn element_grid_cancel_changes_nothing() {
        let (mut d, path) = elements_dialog("cancel");
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(!path.exists());
        let (mut d, _path) = elements_dialog("elemententer");
        assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_some());
    }

    #[test]
    fn element_grid_cannot_add_or_cut_rows() {
        let (mut d, path) = elements_dialog("rows");
        let mut rows = d.rows.clone();
        rows.push(vec![String::new(); ELEMENT_HEADERS.len()]);
        assert!(matches!(d.on_dialog_response(elements_submit(rows)), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("can't be added or cut"), "{:?}", d.error);
        assert!(!path.exists());
    }

    /// "Main St" from 1+000 with one equation 300 m along (back 1+300 =
    /// ahead 2+000), and "Side Rd" from 0+000 with none.
    fn station_dialog() -> StationDialog {
        let p = |x: f64, y: f64| Point::new(y, x);
        let curves = PiCurves::parse(Some("200.0"), None).unwrap();
        let main = layout_alignment("Main St", &[p(0.0, 0.0), p(0.0, 500.0), p(500.0, 500.0)], &curves, 0.0).unwrap();
        let eq = civil_engine::alignment::EquationAt { at: 300.0, ahead: 2000.0, desc: None };
        let main = civil_engine::alignment::restation(&main, 1000.0, &[eq]).unwrap();
        let side = layout_alignment("Side Rd", &[p(0.0, 0.0), p(0.0, 400.0), p(400.0, 400.0)], &curves, 0.0).unwrap();
        StationDialog::new(vec![main, side]).unwrap()
    }

    fn station_submit(alignment: usize, start: &str, rows: &[[&str; 2]]) -> DialogResponse {
        let rows = rows.iter().map(|r| r.iter().map(|c| c.to_string()).collect()).collect();
        DialogResponse::Submitted(
            [
                ("alignment".to_string(), DialogValue::Choice { index: alignment, text: String::new() }),
                ("start".to_string(), DialogValue::Text(start.into())),
                ("equations".to_string(), DialogValue::Table(rows)),
            ]
            .into_iter()
            .collect(),
        )
    }

    fn station_line(d: &mut StationDialog, alignment: usize, start: &str, rows: &[[&str; 2]]) -> String {
        match d.on_dialog_response(station_submit(alignment, start, rows)) {
            CommandStep::Dispatch(line) => line,
            _ => panic!("not dispatched: {:?}", d.error),
        }
    }

    /// The dialog's (choice options and index, start, table rows).
    fn station_shown(def: &DialogDef) -> (Vec<String>, usize, String, Vec<Vec<String>>) {
        let controls: Vec<_> = def.rows.iter().flat_map(|r| &r.controls).collect();
        let choice = controls.iter().find_map(|c| match c {
            DialogControl::Choice { id, options, default_index, .. } if id == "alignment" => Some((options.clone(), *default_index)),
            _ => None,
        });
        let start = controls.iter().find_map(|c| match c {
            DialogControl::Text { id, default, .. } if id == "start" => Some(default.clone()),
            _ => None,
        });
        let table = controls.iter().find_map(|c| match c {
            DialogControl::Table { id, rows, allow_add, allow_delete, .. } if id == "equations" => {
                assert!(*allow_add && *allow_delete);
                Some(rows.clone())
            }
            _ => None,
        });
        let (options, index) = choice.expect("the alignment choice");
        (options, index, start.expect("the start station"), table.expect("the equation table"))
    }

    #[test]
    fn align_station_dialog_is_filled_from_the_stored_stationing() {
        let d = station_dialog();
        let (options, index, start, rows) = station_shown(&d.modal_dialog().expect("the dialog is offered"));
        assert_eq!(options, ["Main St", "Side Rd"]);
        assert_eq!(index, 0);
        assert_eq!(start, "1+000.000");
        assert_eq!(rows, [["1+300.000", "2+000.000"]]);
    }

    #[test]
    fn align_station_dialog_dispatches_only_what_changed() {
        let row = ["1+300.000", "2+000.000"];
        // Nothing changed: the name alone, which lists.
        assert_eq!(station_line(&mut station_dialog(), 0, "1+000.000", &[row]), "RD_ALIGNSTATION Main_St");
        // A new start keeps the equation where it is, as S= does.
        let mut d = station_dialog();
        assert_eq!(station_line(&mut d, 0, "0+500", &[row]), "RD_ALIGNSTATION S=0+500 Main_St");
        assert!(d.modal_dialog().is_none(), "answered");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // Cancel ends it.
        let mut d = station_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }

    #[test]
    fn align_station_dialog_adds_rows() {
        let mut d = station_dialog();
        let line = station_line(&mut d, 0, "1+000.000", &[["1+300.000", "2+000.000"], ["2+100", "3+000"], ["", ""]]);
        assert_eq!(line, "RD_ALIGNSTATION EQ=2+100:3+000 Main_St");
        // As the command applies it: the new one 400 m along.
        let (data, _) = &d.aligns[0];
        let new = restationed(data, "Main St", StationEdits { adds: vec![(2100.0, 3000.0)], ..Default::default() }).unwrap();
        let at: Vec<f64> = Alignment::new(&new).unwrap().equations_at().iter().map(|e| e.at).collect();
        assert_eq!(at.len(), 2);
        assert!((at[0] - 300.0).abs() < 1e-6 && (at[1] - 400.0).abs() < 1e-6, "{at:?}");
    }

    #[test]
    fn align_station_dialog_deletes_rows() {
        assert_eq!(station_line(&mut station_dialog(), 0, "1+000.000", &[]), "RD_ALIGNSTATION DEL=* Main_St");
        // An edited row goes and comes back as typed.
        assert_eq!(
            station_line(&mut station_dialog(), 0, "1+000.000", &[["1+250", "2+000"]]),
            "RD_ALIGNSTATION DEL=* EQ=1+250:2+000 Main_St"
        );
        // Rows kept at the top stay; the ones after go by number.
        let mut d = station_dialog();
        let two = [["1+300.000", "2+000.000"], ["2+100", "3+000"]];
        let line = station_line(&mut d, 0, "1+000.000", &two);
        let (data, _) = &d.aligns[0];
        let data = restationed(data, "Main St", StationEdits { adds: vec![(2100.0, 3000.0)], ..Default::default() }).unwrap();
        assert_eq!(line, "RD_ALIGNSTATION EQ=2+100:3+000 Main_St");
        let mut d = StationDialog::new(vec![data]).unwrap();
        assert_eq!(d.shown.1.len(), 2);
        assert_eq!(station_line(&mut d, 0, "1+000.000", &[["1+300.000", "2+000.000"]]), "RD_ALIGNSTATION DEL=2 Main_St");
    }

    /// Main St with equations 300, 400 and 500 m along: 1+300:2+000,
    /// 2+100:3+000, 3+100:5+000.
    fn station_dialog_three() -> StationDialog {
        let (data, _) = &station_dialog().aligns[0];
        let adds = vec![(2100.0, 3000.0), (3100.0, 5000.0)];
        let data = restationed(data, "Main St", StationEdits { adds, ..Default::default() }).unwrap();
        StationDialog::new(vec![data]).unwrap()
    }

    /// The line `rows` dispatch from the three-equation Main St, and the
    /// equations (at, ahead) the command leaves.
    fn station_three(rows: &[[&str; 2]]) -> (String, Vec<(f64, f64)>) {
        let mut d = station_dialog_three();
        let line = station_line(&mut d, 0, "1+000.000", rows);
        let (data, a) = &d.aligns[0];
        let shown = a.station_equations.len();
        let (kept, _) = matched_rows(&d.shown.1, &d.rows);
        let dels = (1..=shown).filter(|n| !kept.contains(&(n - 1))).collect();
        let adds = line.split_whitespace().filter_map(|t| t.strip_prefix("EQ=")).map(|v| {
            let (b, a) = v.split_once(':').unwrap();
            (parse_station(b).unwrap(), parse_station(a).unwrap())
        });
        let edits = StationEdits { dels, adds: adds.collect(), ..Default::default() };
        let new = restationed(data, "Main St", edits).unwrap();
        (line, Alignment::new(&new).unwrap().equations_at().iter().map(|e| (e.at, e.ahead)).collect())
    }

    fn assert_eqs(got: &[(f64, f64)], want: &[(f64, f64)]) {
        assert_eq!(got.len(), want.len(), "{got:?}");
        for (g, w) in got.iter().zip(want) {
            assert!((g.0 - w.0).abs() < 1e-6 && (g.1 - w.1).abs() < 1e-6, "{got:?} != {want:?}");
        }
    }

    #[test]
    fn align_station_dialog_keeps_later_rows_in_place() {
        assert_eqs(&station_three(&[["1+300.000", "2+000.000"], ["2+100.000", "3+000.000"], ["3+100.000", "5+000.000"]]).1, &[
            (300.0, 2000.0),
            (400.0, 3000.0),
            (500.0, 5000.0),
        ]);
        // Middle row deleted: only it goes, and the third stays 500 m along.
        let (line, eqs) = station_three(&[["1+300.000", "2+000.000"], ["3+100.000", "5+000.000"]]);
        assert_eq!(line, "RD_ALIGNSTATION DEL=2 Main_St");
        assert_eqs(&eqs, &[(300.0, 2000.0), (500.0, 5000.0)]);
        // Middle row edited: it alone goes and comes back as typed.
        let (line, eqs) = station_three(&[["1+300.000", "2+000.000"], ["2+150", "3+000"], ["3+100.000", "5+000.000"]]);
        assert_eq!(line, "RD_ALIGNSTATION DEL=2 EQ=2+150:3+000 Main_St");
        assert_eqs(&eqs, &[(300.0, 2000.0), (450.0, 3000.0), (500.0, 5000.0)]);
        // First row deleted: the others stay too.
        let (line, eqs) = station_three(&[["2+100.000", "3+000.000"], ["3+100.000", "5+000.000"]]);
        assert_eq!(line, "RD_ALIGNSTATION DEL=1 Main_St");
        assert_eqs(&eqs, &[(400.0, 3000.0), (500.0, 5000.0)]);
    }

    #[test]
    fn align_station_dialog_errors_reopen_with_the_values() {
        let mut d = station_dialog();
        let bad = [["1+300.000", "2+000.000"], ["abc", "3+000"]];
        assert!(matches!(d.on_dialog_response(station_submit(0, "1+000.000", &bad)), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().starts_with("row 2:"), "{:?}", d.error);
        let def = d.modal_dialog().expect("reopened");
        let (_, _, start, rows) = station_shown(&def);
        assert_eq!((start.as_str(), rows), ("1+000.000", bad.map(|r| r.map(String::from).to_vec()).to_vec()));
        let note = def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied: row 2:")));
        assert!(note, "the error is shown");
        assert!(d.prompt().contains("Fix the values"));
        // What the command refuses: a back station off the alignment, a
        // half row, a bad start.
        station_err(&[["1+300.000", "2+000.000"], ["9+000", "9+500"]], "1+000.000", "Station 9+000.00 is not on 'Main St'");
        // 1+500 is in the gap the first equation leaves: refused rather
        // than silently placed at the equation point.
        station_err(
            &[["1+300.000", "2+000.000"], ["1+500", "3+000"]],
            "1+000.000",
            "EQ= back station 1+500.00 is in the gap of a station equation (1+300.00 to 2+000.00)",
        );
        // A real station that lands on the equation point is the old case.
        station_err(&[["1+300.000", "2+000.000"], ["1+300.000", "3+000"]], "1+000.000", "Two station equations at 300.000 m");
        station_err(&[["1+300.000", ""]], "1+000.000", "row 1: give both");
        station_err(&[["1+300.000", "2+000.000"]], "x", "start station:");
        // Fixed, it goes.
        assert_eq!(station_line(&mut d, 0, "1+000.000", &[["1+300.000", "2+000.000"], ["2+100", "3+000"]]), "RD_ALIGNSTATION EQ=2+100:3+000 Main_St");
    }

    fn station_err(rows: &[[&str; 2]], start: &str, want: &str) {
        let mut d = station_dialog();
        assert!(matches!(d.on_dialog_response(station_submit(0, start, rows)), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().starts_with(want), "{:?}", d.error);
    }

    #[test]
    fn station_name_token_reads_back_as_the_command_does() {
        let names: Vec<String> = ["Main St", "Ring Road", "Ring_Road", "Main Road_offset_5", "A  B", "#1", "S=2", "Lane_A 1"].map(String::from).to_vec();
        let token = |n: &str| n.split_whitespace().collect::<Vec<_>>().join("_");
        let finds = |i: usize| station_name_finds(&names, &token(&names[i]));
        assert_eq!(finds(0), Some(0), "spaces as _");
        assert_eq!(finds(2), Some(2), "a real _ is literal");
        assert_eq!(finds(1), Some(2), "'Ring Road' reads as 'Ring_Road'");
        assert_eq!(finds(3), Some(3), "mixed space and _");
        assert_eq!(finds(4), None, "a doubled space is lost");
        assert_eq!(finds(5), None, "#.. is a pick");
        assert_eq!(finds(6), None, "S=.. is an option");
        assert_eq!(finds(7), Some(7));
        assert_eq!(station_name_finds(&names, "main_st"), Some(0), "case ignored");
    }

    #[test]
    fn align_station_dialog_refuses_names_the_line_cannot_carry() {
        let p = |x: f64, y: f64| Point::new(y, x);
        let curves = PiCurves::parse(Some("200.0"), None).unwrap();
        let al = |n: &str| layout_alignment(n, &[p(0.0, 0.0), p(0.0, 500.0), p(500.0, 500.0)], &curves, 0.0).unwrap();
        let mut d = StationDialog::new(vec![al("Ring Road"), al("Ring_Road"), al("S=2"), al("Main Road_offset_5")]).unwrap();
        for i in [0, 2] {
            assert!(matches!(d.on_dialog_response(station_submit(i, "0+100", &[])), CommandStep::NeedPoint));
            assert!(d.error.as_deref().unwrap().starts_with("the typed line can't name"), "{:?}", d.error);
            // Values kept for the fix.
            assert_eq!(d.start, "0+100");
        }
        assert_eq!(station_line(&mut d, 1, "0+100", &[]), "RD_ALIGNSTATION S=0+100 Ring_Road");
        let mut d = StationDialog::new(vec![al("Ring Road"), al("Main Road_offset_5")]).unwrap();
        assert!(matches!(d.on_dialog_response(station_submit(1, "0+000.000", &[])), CommandStep::Dispatch(_)));
        let mut d = StationDialog::new(vec![al("Ring Road"), al("Main Road_offset_5")]).unwrap();
        assert_eq!(station_line(&mut d, 0, "0+050", &[]), "RD_ALIGNSTATION S=0+050 Ring_Road");
        // Cancel ends it with nothing dispatched.
        let mut d = StationDialog::new(vec![al("Ring Road")]).unwrap();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }

    #[test]
    fn align_station_dialog_refills_for_another_alignment() {
        let mut d = station_dialog();
        let row = ["1+300.000", "2+000.000"];
        // Untouched fields take Side Rd's values and the dialog reopens.
        assert!(matches!(d.on_dialog_response(station_submit(1, "1+000.000", &[row])), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("'Side Rd'"));
        let (_, index, start, rows) = station_shown(&d.modal_dialog().unwrap());
        assert_eq!((index, start.as_str(), rows.len()), (1, "0+000.000", 0));
        assert_eq!(station_line(&mut d, 1, "0+000.000", &[]), "RD_ALIGNSTATION Side_Rd");
        // An edited start is kept for the other alignment.
        let mut d = station_dialog();
        assert!(matches!(d.on_dialog_response(station_submit(1, "0+100", &[row])), CommandStep::NeedPoint));
        assert_eq!((d.start.as_str(), d.rows.len()), ("0+100", 0));
        assert_eq!(station_line(&mut d, 1, "0+100", &[]), "RD_ALIGNSTATION S=0+100 Side_Rd");
    }

    /// "Main St" (0+000 to about 0+914) with speeds 80 from 0+000, 60 from
    /// 0+300 and 50 from 0+600.12345 (shown as 0+600.123), and "Side Rd"
    /// with none.
    fn speed_dialog() -> SpeedDialog {
        let p = |x: f64, y: f64| Point::new(y, x);
        let curves = PiCurves::parse(Some("200.0"), None).unwrap();
        let mut main = layout_alignment("Main St", &[p(0.0, 0.0), p(0.0, 500.0), p(500.0, 500.0)], &curves, 0.0).unwrap();
        main.design_speeds = [(0.0, 80.0), (300.0, 60.0), (600.12345, 50.0)].map(|(station, speed_kmh)| DesignSpeed { station, speed_kmh }).to_vec();
        let side = layout_alignment("Side Rd", &[p(0.0, 0.0), p(0.0, 400.0), p(400.0, 400.0)], &curves, 0.0).unwrap();
        SpeedDialog::new(vec![main, side]).unwrap()
    }

    fn speed_submit(alignment: usize, rows: &[[&str; 2]]) -> DialogResponse {
        let rows = rows.iter().map(|r| r.iter().map(|c| c.to_string()).collect()).collect();
        DialogResponse::Submitted(
            [
                ("alignment".to_string(), DialogValue::Choice { index: alignment, text: String::new() }),
                ("speeds".to_string(), DialogValue::Table(rows)),
            ]
            .into_iter()
            .collect(),
        )
    }

    fn speed_line(d: &mut SpeedDialog, alignment: usize, rows: &[[&str; 2]]) -> String {
        match d.on_dialog_response(speed_submit(alignment, rows)) {
            CommandStep::Dispatch(line) => line,
            _ => panic!("not dispatched: {:?}", d.error),
        }
    }

    /// The name rides as one `_`-for-space token; a real `_` beside the
    /// spaced spelling would name another alignment, so the dialog refuses
    /// it instead of dispatching onto the wrong one.
    #[test]
    fn speed_dialog_refuses_a_name_that_reads_as_another() {
        let p = |x: f64, y: f64| Point::new(y, x);
        let curves = PiCurves::parse(Some("200.0"), None).unwrap();
        let a = layout_alignment("Main_St", &[p(0.0, 0.0), p(0.0, 500.0)], &curves, 0.0).unwrap();
        let b = layout_alignment("Main St", &[p(0.0, 0.0), p(0.0, 500.0)], &curves, 0.0).unwrap();
        let mut d = SpeedDialog::new(vec![a, b]).unwrap();
        let spaced = d.names.iter().position(|n| n == "Main St").unwrap();
        assert!(matches!(d.on_dialog_response(speed_submit(spaced, &[])), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("reads as another name"), "{:?}", d.error);
    }

    /// The dialog's (choice options and index, table rows).
    fn speed_shown(def: &DialogDef) -> (Vec<String>, usize, Vec<Vec<String>>) {
        let controls: Vec<_> = def.rows.iter().flat_map(|r| &r.controls).collect();
        let choice = controls.iter().find_map(|c| match c {
            DialogControl::Choice { id, options, default_index, .. } if id == "alignment" => Some((options.clone(), *default_index)),
            _ => None,
        });
        let table = controls.iter().find_map(|c| match c {
            DialogControl::Table { id, rows, allow_add, allow_delete, .. } if id == "speeds" => {
                assert!(*allow_add && *allow_delete);
                Some(rows.clone())
            }
            _ => None,
        });
        let (options, index) = choice.expect("the alignment choice");
        (options, index, table.expect("the speed table"))
    }

    /// The table after the dispatched line's edits, as RD_ALIGNSPEED applies them.
    fn speeds_after(d: &SpeedDialog, line: &str) -> Vec<(f64, f64)> {
        let (name, hex, edits) = parse_speed_args(line.strip_prefix("RD_ALIGNSPEED ").unwrap()).unwrap();
        assert!(hex.is_none());
        let (data, a) = d.aligns.iter().find(|(x, _)| x.name.as_deref().map(|n| n.replace(' ', "_")) == Some(name.clone())).unwrap();
        apply_speeds(&data.design_speeds, &edits, a).unwrap().iter().map(|r| (r.station, r.speed_kmh)).collect()
    }

    const SPEEDS: [[&str; 2]; 3] = [["0+000.000", "80"], ["0+300.000", "60"], ["0+600.123", "50"]];

    #[test]
    fn align_speed_dialog_is_filled_from_the_stored_speeds() {
        let d = speed_dialog();
        let (options, index, rows) = speed_shown(&d.modal_dialog().expect("the dialog is offered"));
        assert_eq!(options, ["Main St", "Side Rd"]);
        assert_eq!(index, 0);
        assert_eq!(rows, SPEEDS);
    }

    #[test]
    fn align_speed_dialog_dispatches_only_what_changed() {
        // Nothing changed: the name alone, which lists.
        let mut d = speed_dialog();
        assert_eq!(speed_line(&mut d, 0, &SPEEDS), "RD_ALIGNSPEED Main_St");
        assert!(d.modal_dialog().is_none(), "answered");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // Cancel ends it.
        let mut d = speed_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        // Add a row.
        let mut d = speed_dialog();
        let line = speed_line(&mut d, 0, &[SPEEDS[0], SPEEDS[1], ["0+450", "70"], SPEEDS[2]]);
        assert_eq!(line, "RD_ALIGNSPEED Main_St 0+450=70");
        assert_eq!(speeds_after(&d, &line), [(0.0, 80.0), (300.0, 60.0), (450.0, 70.0), (600.12345, 50.0)]);
        // Edit a speed: the stored row, even with more decimals than shown.
        let mut d = speed_dialog();
        let line = speed_line(&mut d, 0, &[SPEEDS[0], SPEEDS[1], ["0+600.123", "40"]]);
        assert_eq!(line, "RD_ALIGNSPEED Main_St 600.12345=40");
        assert_eq!(speeds_after(&d, &line), [(0.0, 80.0), (300.0, 60.0), (600.12345, 40.0)]);
        // Delete rows.
        let mut d = speed_dialog();
        let line = speed_line(&mut d, 0, &[SPEEDS[0]]);
        assert_eq!(line, "RD_ALIGNSPEED Main_St 0+300.000=- 600.12345=-");
        assert_eq!(speeds_after(&d, &line), [(0.0, 80.0)]);
        // A changed station removes the old row and adds the new one.
        let mut d = speed_dialog();
        let line = speed_line(&mut d, 0, &[SPEEDS[0], ["0+350", "60"], SPEEDS[2]]);
        assert_eq!(line, "RD_ALIGNSPEED Main_St 0+300.000=- 0+350=60");
        assert_eq!(speeds_after(&d, &line), [(0.0, 80.0), (350.0, 60.0), (600.12345, 50.0)]);
        // All deleted.
        let mut d = speed_dialog();
        let line = speed_line(&mut d, 0, &[]);
        assert_eq!(speeds_after(&d, &line), []);
    }

    #[test]
    fn align_speed_dialog_reopens_on_errors() {
        for (rows, err) in [
            (vec![["0+000", "80"], ["0+300", ""]], "row 2: give both"),
            (vec![["0+000", "80"], ["abc", "60"]], "row 2: 'abc' is not a station"),
            (vec![["0+000", "150"]], "row 1: the design speed must be 20 to 130"),
            (vec![["0+000", "80"], ["0", "60"]], "rows 1 and 2 are both at station 0"),
            (vec![["0+000", "80"], ["5+000", "60"]], "Station 5+000.00 is not on the alignment"),
        ] {
            let mut d = speed_dialog();
            assert!(matches!(d.on_dialog_response(speed_submit(0, &rows)), CommandStep::NeedPoint), "{rows:?}");
            let e = d.error.clone().unwrap();
            assert!(e.contains(err), "{e}");
            // Reopened with the error and the values as typed.
            let def = d.modal_dialog().expect("reopened");
            let typed: Vec<Vec<String>> = rows.iter().map(|r| r.iter().map(|c| c.to_string()).collect()).collect();
            assert_eq!(speed_shown(&def).2, typed);
            assert!(def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.contains(&e))));
        }
    }

    #[test]
    fn align_speed_dialog_refills_for_another_alignment() {
        // An untouched table takes Side Rd's (empty) speeds and reopens.
        let mut d = speed_dialog();
        assert!(matches!(d.on_dialog_response(speed_submit(1, &SPEEDS)), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("'Side Rd'"));
        let (_, index, rows) = speed_shown(&d.modal_dialog().unwrap());
        assert_eq!((index, rows.len()), (1, 0));
        assert_eq!(speed_line(&mut d, 1, &[]), "RD_ALIGNSPEED Side_Rd");
        // An edited table is kept and applied to the other alignment.
        let mut d = speed_dialog();
        assert_eq!(speed_line(&mut d, 1, &[["0+000", "70"]]), "RD_ALIGNSPEED Side_Rd 0+000=70");
    }

    fn table_dialog() -> AlignTableDialog {
        use crate::geotable::TableKind as K;
        AlignTableDialog::new(vec![("Main St".into(), vec![K::Segment, K::Curve]), ("Ramp".into(), vec![])])
    }

    /// Submit alignment `align` and action `action` (index into TableAction::all).
    fn table_submit(d: &mut AlignTableDialog, align: usize, action: usize) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("alignment".to_string(), DialogValue::Choice { index: align, text: String::new() }),
            ("action".to_string(), DialogValue::Choice { index: action, text: String::new() }),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn action_index(a: TableAction) -> usize {
        TableAction::all().iter().position(|x| *x == a).unwrap()
    }

    /// The dialog lists the alignments, the actions (Draw segment first
    /// chosen, as the typed default) and each alignment's tables.
    #[test]
    fn align_table_dialog_fill() {
        use crate::geotable::{TableDef, TableKind as K};
        let d = table_dialog();
        let def = d.modal_dialog().unwrap();
        let ctrls: Vec<&DialogControl> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let choice = |want: &str| {
            ctrls
                .iter()
                .copied()
                .find_map(|c| match c {
                    DialogControl::Choice { id, options, default_index, .. } if id == want => Some((options.clone(), *default_index)),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(choice("alignment"), (vec!["Main St".to_string(), "Ramp".to_string()], 0));
        let (actions, default) = choice("action");
        assert_eq!(actions.len(), 10);
        assert_eq!(actions[default], "Draw the segment table");
        assert_eq!(&actions[8..], ["Delete all its tables", "List its tables"]);
        let info = ctrls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.contains("Tables now: Main St: Segment, Curve; Ramp: none.")));
        assert!(info);
        // From a project: none without alignments, then each one's tables.
        let p = crate::project::tests::temp_project("aligntablefill");
        assert!(AlignTableDialog::from_project(&p).is_none());
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), None)];
        for n in ["Main St", "Ramp"] {
            p.save_alignment(&AlignmentData { name: Some(n.into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        }
        p.save_alignment_tables("Ramp", &[TableDef { kind: K::Line, corner: [1.0, 2.0] }]).unwrap();
        let mut d = AlignTableDialog::from_project(&p).unwrap();
        d.aligns.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(d.aligns, [("Main St".to_string(), vec![]), ("Ramp".to_string(), vec![K::Line])]);
    }

    /// OK makes the typed form's line for each action, and the typed parser
    /// reads it back as the dialog meant it. Delete and List dispatch it at
    /// OK; Draw keeps the command and dispatches once, at the corner click,
    /// the line the typed picker sends.
    #[test]
    fn align_table_dialog_lines() {
        use crate::geotable::TableKind as K;
        let cases = [
            (0, TableAction::Draw(K::Line), "RD_ALIGNTABLE TYPE=LINE Main St"),
            (1, TableAction::Draw(K::Spiral), "RD_ALIGNTABLE TYPE=SPIRAL Ramp"),
            (0, TableAction::Draw(K::Segment), "RD_ALIGNTABLE TYPE=SEGMENT Main St"),
            (0, TableAction::Delete(K::Curve), "RD_ALIGNTABLE DEL=CURVE Main St"),
            (0, TableAction::Delete(K::Segment), "RD_ALIGNTABLE DEL=SEGMENT Main St"),
            (0, TableAction::DeleteAll, "RD_ALIGNTABLE DEL=* Main St"),
            (1, TableAction::List, "RD_ALIGNTABLE Ramp LIST"),
        ];
        for (align, action, want) in cases {
            let mut d = table_dialog();
            let step = table_submit(&mut d, align, action_index(action));
            assert!(d.modal_dialog().is_none(), "{want}: closed after OK");
            let line = if let TableAction::Draw(_) = action {
                // A dispatched line's trailing Enter would cancel the corner pick it started.
                assert!(matches!(step, CommandStep::NeedPoint), "{want}: OK must not dispatch before the corner: {step:?}");
                assert_eq!(d.prompt(), "RD_ALIGNTABLE  Pick the upper-left corner of the table:");
                // Enter at the corner does what the typed picker's does.
                let typed = || PickAlignTableCorner { args: want.strip_prefix("RD_ALIGNTABLE ").unwrap().into() };
                let mut d2 = table_dialog();
                table_submit(&mut d2, align, action_index(action));
                assert_eq!(format!("{:?}", d2.on_enter()), format!("{:?}", typed().on_enter()));
                // The one dispatch, at the click: the typed picker's line.
                let picked = super::super::common::testutil::dispatched(d.on_point([10.0, 20.5, 0.0]));
                assert_eq!(picked, super::super::common::testutil::dispatched(typed().on_point([10.0, 20.5, 0.0])));
                let a = align_table_args(picked.strip_prefix("RD_ALIGNTABLE ").unwrap()).unwrap();
                assert_eq!((a.at, a.rest.as_str(), a.kind), (Some([10.0, 20.5]), d.aligns[align].0.as_str(), match action {
                    TableAction::Draw(k) => k,
                    _ => unreachable!(),
                }));
                want.to_owned()
            } else {
                super::super::common::testutil::dispatched(step)
            };
            assert_eq!(line, want);
            let a = align_table_args(line.strip_prefix("RD_ALIGNTABLE ").unwrap()).unwrap();
            assert_eq!(a.rest, d.aligns[align].0);
            assert!(a.hex.is_none() && a.at.is_none());
            match action {
                TableAction::Draw(k) => assert!(a.kind == k && a.del.is_none() && !a.list),
                TableAction::Delete(k) => assert_eq!(a.del.as_deref(), Some(k.name().to_uppercase().as_str())),
                TableAction::DeleteAll => assert_eq!(a.del.as_deref(), Some("*")),
                TableAction::List => assert!(a.list && a.del.is_none()),
            }
        }
    }

    /// Refusals reopen the dialog with the message and the values as
    /// given; Cancel ends it with nothing dispatched.
    #[test]
    fn align_table_dialog_refusals_and_cancel() {
        use crate::geotable::TableKind as K;
        let refused = |d: &mut AlignTableDialog, align: usize, action: TableAction, msg: &str| {
            let step = table_submit(d, align, action_index(action));
            assert!(matches!(step, CommandStep::NeedPoint), "{msg}");
            let e = d.error.clone().unwrap();
            assert!(e.contains(msg), "{e}");
            assert_eq!((d.align, d.action), (align, action_index(action)));
            let def = d.modal_dialog().unwrap();
            assert!(matches!(&def.rows[0].controls[0], DialogControl::InfoText { text, .. } if text.starts_with("Not applied: ")));
            assert!(d.prompt().contains("Fix the values"));
        };
        // A type it doesn't have, or no tables at all.
        refused(&mut table_dialog(), 0, TableAction::Delete(K::Line), "'Main St' has no line table");
        refused(&mut table_dialog(), 1, TableAction::Delete(K::Segment), "'Ramp' has no segment table");
        refused(&mut table_dialog(), 1, TableAction::DeleteAll, "'Ramp' has no tables to delete");
        // Names the typed line can't carry.
        for name in ["Main  St", " Main", "A=B", "#1", "Old List", "Main\tSt"] {
            let mut d = AlignTableDialog::new(vec![(name.into(), vec![K::Segment])]);
            refused(&mut d, 0, TableAction::Draw(K::Segment), "can't carry");
        }
        // Fixed and OK'd again it goes through.
        let mut d = table_dialog();
        refused(&mut d, 1, TableAction::DeleteAll, "no tables");
        assert!(matches!(table_submit(&mut d, 1, action_index(TableAction::Draw(K::Curve))), CommandStep::NeedPoint));
        assert!(d.error.is_none());
        assert_eq!(super::super::common::testutil::dispatched(d.on_point([1.0, 2.0, 0.0])), "RD_ALIGNTABLE AT=1:2 TYPE=CURVE Ramp");
        // Cancel at the corner: the typed picker's Enter.
        let mut d = table_dialog();
        table_submit(&mut d, 0, action_index(TableAction::Draw(K::Line)));
        assert!(matches!(d.on_enter(), CommandStep::Cancel | CommandStep::Done));
        // Cancel.
        let mut d = table_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // Enter while open keeps the dialog.
        let mut d = table_dialog();
        assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_some());
    }

    fn staoff_dialog() -> StaOffDialog {
        StaOffDialog::new(vec![("Main St".into(), 3), ("Ramp".into(), 0)])
    }

    /// Submit alignment `align`, action `action` (index into StaOffAction::ALL) and the number text.
    fn staoff_submit(d: &mut StaOffDialog, align: usize, action: StaOffAction, number: &str) -> CommandStep {
        let action = StaOffAction::ALL.iter().position(|a| *a == action).unwrap();
        let v = std::collections::HashMap::from([
            ("alignment".to_string(), DialogValue::Choice { index: align, text: String::new() }),
            ("action".to_string(), DialogValue::Choice { index: action, text: String::new() }),
            ("number".to_string(), DialogValue::Text(number.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// Submit with the `MAXOFF=` field set to `maxoff`.
    fn staoff_submit_maxoff(d: &mut StaOffDialog, align: usize, action: StaOffAction, maxoff: &str) -> CommandStep {
        let action = StaOffAction::ALL.iter().position(|a| *a == action).unwrap();
        let v = std::collections::HashMap::from([
            ("alignment".to_string(), DialogValue::Choice { index: align, text: String::new() }),
            ("action".to_string(), DialogValue::Choice { index: action, text: String::new() }),
            ("maxoff".to_string(), DialogValue::Text(maxoff.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// The dialog lists the alignments, the actions (Add first), a blank
    /// label number and each alignment's label count.
    #[test]
    fn staoff_dialog_fill() {
        let d = staoff_dialog();
        let def = d.modal_dialog().unwrap();
        let ctrls: Vec<&DialogControl> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let choice = |want: &str| {
            ctrls
                .iter()
                .copied()
                .find_map(|c| match c {
                    DialogControl::Choice { id, options, default_index, .. } if id == want => Some((options.clone(), *default_index)),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(choice("alignment"), (vec!["Main St".to_string(), "Ramp".to_string()], 0));
        assert_eq!(choice("action"), (vec!["Add labels".to_string(), "List its labels".into(), "Delete one label".into(), "Delete all its labels".into()], 0));
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::Text { id, label, default } if id == "number" && label == "Label number (Delete one):" && default.is_empty())));
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::Text { id, label, default } if id == "maxoff" && label == "Max offset (m) (Add labels):" && default == "500")));
        assert!(ctrls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.contains("Labels now: Main St: 3; Ramp: 0."))));
        // From a project: none without alignments, then each one's count.
        let p = crate::project::tests::temp_project("staofffill");
        assert!(StaOffDialog::from_project(&p).is_none());
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), None)];
        for n in ["Main St", "Ramp"] {
            p.save_alignment(&AlignmentData { name: Some(n.into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        }
        p.save_staoff_labels("Ramp", &[[5.0, 100.0], [-5.0, 200.0]]).unwrap();
        let mut d = StaOffDialog::from_project(&p).unwrap();
        d.aligns.sort();
        assert_eq!(d.aligns, [("Main St".to_string(), 0), ("Ramp".to_string(), 2)]);
    }

    /// OK makes the typed form's line for each action, and the typed parser
    /// reads it back as the dialog meant it. List and Delete dispatch it at
    /// OK; Add keeps the command and dispatches once, at Enter after the
    /// points, the line the typed picker sends.
    #[test]
    fn staoff_dialog_lines() {
        let cases = [
            (0, StaOffAction::Add, "", "RD_STAOFFLABEL MAXOFF=500 Main St", None),
            (1, StaOffAction::Add, "junk", "RD_STAOFFLABEL MAXOFF=500 Ramp", None),
            (1, StaOffAction::List, "", "RD_STAOFFLABEL Ramp LIST", None),
            (0, StaOffAction::DeleteOne, " 2 ", "RD_STAOFFLABEL DEL=2 Main St", Some("2")),
            (0, StaOffAction::DeleteOne, "3", "RD_STAOFFLABEL DEL=3 Main St", Some("3")),
            (0, StaOffAction::DeleteAll, "", "RD_STAOFFLABEL DEL=* Main St", Some("*")),
        ];
        for (align, action, number, want, del) in cases {
            let mut d = staoff_dialog();
            let step = staoff_submit(&mut d, align, action, number);
            assert!(d.modal_dialog().is_none(), "{want}: closed after OK");
            let line = if action == StaOffAction::Add {
                // A dispatched line's trailing Enter would cancel the point pick it started.
                assert!(matches!(step, CommandStep::NeedPoint), "{want}: OK must not dispatch before the points: {step:?}");
                let name = d.aligns[align].0.clone();
                let mut typed = PickStaOff::with_maxoff(name.clone(), 500.0);
                assert_eq!(d.prompt(), typed.prompt());
                for pt in [[50.0, 5.0, 0.0], [120.5, -3.0, 0.0]] {
                    assert!(matches!(d.on_point(pt), CommandStep::NeedPoint));
                    typed.on_point(pt);
                }
                assert!(d.prompt().contains("pick label point 3 (click the last mark again to remove it), Enter to finish"), "{}", d.prompt());
                // The one dispatch, at Enter: the typed picker's line.
                let picked = super::super::common::testutil::dispatched(d.on_enter());
                assert_eq!(picked, super::super::common::testutil::dispatched(typed.on_enter()));
                assert_eq!(picked, format!("RD_STAOFFLABEL MAXOFF=500 AT=50,5;120.5,-3 {name}"));
                let a = staoff_label_args(picked.strip_prefix("RD_STAOFFLABEL ").unwrap()).unwrap();
                assert_eq!((a.at.as_deref(), a.rest.as_str(), a.maxoff), (Some("50,5;120.5,-3"), name.as_str(), 500.0));
                // Enter with no points: as the typed picker, cancel.
                let mut d = staoff_dialog();
                staoff_submit(&mut d, align, action, number);
                assert!(matches!(d.on_enter(), CommandStep::Cancel));
                want.to_owned()
            } else {
                super::super::common::testutil::dispatched(step)
            };
            assert_eq!(line, want);
            let a = staoff_label_args(line.strip_prefix("RD_STAOFFLABEL ").unwrap()).unwrap();
            assert_eq!(a.rest, d.aligns[align].0);
            assert!(a.hex.is_none() && a.at.is_none());
            assert_eq!(a.del.as_deref(), del);
            assert_eq!(a.list, action == StaOffAction::List);
            assert_eq!(a.maxoff, 500.0);
        }
        // Add carries the dialog's MAXOFF, as typed.
        let mut d = staoff_dialog();
        assert!(matches!(staoff_submit_maxoff(&mut d, 1, StaOffAction::Add, "250.5"), CommandStep::NeedPoint));
        assert!(matches!(d.on_point([50.0, 5.0, 0.0]), CommandStep::NeedPoint));
        let picked = super::super::common::testutil::dispatched(d.on_enter());
        assert_eq!(picked, "RD_STAOFFLABEL MAXOFF=250.5 AT=50,5 Ramp");
        assert_eq!(staoff_label_args(picked.strip_prefix("RD_STAOFFLABEL ").unwrap()).unwrap().maxoff, 250.5);
        // The typed forms read as before.
        let a = staoff_label_args("AT=1,2;3,4 Main St").unwrap();
        assert_eq!((a.at.as_deref(), a.rest.as_str(), a.list, a.maxoff), (Some("1,2;3,4"), "Main St", false, 500.0));
        assert_eq!(staoff_label_args("MAXOFF=250 AT=1,2 Main St").unwrap().maxoff, 250.0);
        for bad in ["0", "-1", "abc", "inf", "NaN", ""] {
            assert_eq!(staoff_label_args(&format!("MAXOFF={bad} Main")).unwrap_err(), format!("MAXOFF={bad}: needs a number above 0"));
        }
        assert!(staoff_label_args("TYPE=X Main").unwrap_err().contains("Unknown option 'TYPE'"));
    }

    /// Refusals reopen the dialog with the message and the values as
    /// given; Cancel ends it with nothing dispatched.
    #[test]
    fn staoff_dialog_refusals_and_cancel() {
        let refused = |d: &mut StaOffDialog, align: usize, action: StaOffAction, number: &str, msg: &str| {
            let step = staoff_submit(d, align, action, number);
            assert!(matches!(step, CommandStep::NeedPoint), "{msg}");
            let e = d.error.clone().unwrap();
            assert!(e.contains(msg), "{e}");
            assert_eq!((StaOffAction::ALL[d.action], d.align, d.number.as_str()), (action, align, number));
            let def = d.modal_dialog().unwrap();
            assert!(matches!(&def.rows[0].controls[0], DialogControl::InfoText { text, .. } if text.starts_with("Not applied: ")));
            let kept = def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::Text { id, default, .. } if id == "number" && default == number));
            assert!(kept, "number kept");
            assert!(d.prompt().contains("Fix the values"));
        };
        // Blank, bad, or a number it doesn't have.
        refused(&mut staoff_dialog(), 0, StaOffAction::DeleteOne, "", "give the label number");
        refused(&mut staoff_dialog(), 0, StaOffAction::DeleteOne, "  ", "give the label number");
        refused(&mut staoff_dialog(), 0, StaOffAction::DeleteOne, "x", "use a whole number");
        refused(&mut staoff_dialog(), 0, StaOffAction::DeleteOne, "1.5", "use a whole number");
        refused(&mut staoff_dialog(), 0, StaOffAction::DeleteOne, "-1", "use a whole number");
        refused(&mut staoff_dialog(), 0, StaOffAction::DeleteOne, "1 2", "use a whole number");
        refused(&mut staoff_dialog(), 0, StaOffAction::DeleteOne, "0", "no label 0: use 1 to 3");
        refused(&mut staoff_dialog(), 0, StaOffAction::DeleteOne, "4", "no label 4: use 1 to 3");
        // Deleting with none.
        refused(&mut staoff_dialog(), 1, StaOffAction::DeleteOne, "1", "'Ramp' has no labels to delete");
        refused(&mut staoff_dialog(), 1, StaOffAction::DeleteAll, "", "'Ramp' has no labels to delete");
        // Names the typed line can't carry.
        for name in ["Main  St", " Main", "A=B", "#1", "Old List", "Main\tSt"] {
            let mut d = StaOffDialog::new(vec![(name.into(), 2)]);
            refused(&mut d, 0, StaOffAction::Add, "", "can't carry");
        }
        // Add's MAXOFF: a bad value reopens the dialog with the text kept.
        for bad in ["", "0", "-1", "abc", "inf", "NaN"] {
            let mut d = staoff_dialog();
            assert!(matches!(staoff_submit_maxoff(&mut d, 0, StaOffAction::Add, bad), CommandStep::NeedPoint));
            assert_eq!(d.error.as_deref(), Some(format!("MAXOFF={bad}: needs a number above 0").as_str()));
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::Text { id, default, .. } if id == "maxoff" && default == bad)), "{bad}: kept");
        }
        // Only Add reads MAXOFF: List and Delete leave a bad one alone.
        assert!(matches!(staoff_submit_maxoff(&mut staoff_dialog(), 0, StaOffAction::List, "x"), CommandStep::Dispatch(_)));
        // Fixed and OK'd again it goes through.
        let mut d = staoff_dialog();
        refused(&mut d, 0, StaOffAction::DeleteOne, "9", "no label 9");
        assert_eq!(super::super::common::testutil::dispatched(staoff_submit(&mut d, 0, StaOffAction::DeleteOne, "1")), "RD_STAOFFLABEL DEL=1 Main St");
        assert!(d.error.is_none());
        // Cancel.
        let mut d = staoff_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // Add's picks carry the name as it is (Main_St isn't an alignment).
        let mut pick = PickStaOff::with_maxoff("Main St".into(), 500.0);
        assert!(matches!(pick.on_point([50.0, 5.0, 0.0]), CommandStep::NeedPoint));
        assert_eq!(super::super::common::testutil::dispatched(pick.on_enter()), "RD_STAOFFLABEL MAXOFF=500 AT=50,5 Main St");
        assert_eq!(staoff_label_args("AT=50,5 Main St").unwrap().rest, "Main St");
        // Enter while open keeps the dialog.
        let mut d = staoff_dialog();
        assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_some());
    }

    /// Adding: a point within MAXOFF gets a label, one beyond it is left
    /// out with its distance, and a typed MAXOFF moves the limit.
    #[test]
    fn staoff_add_respects_maxoff() {
        // The alignment runs north from (0, 0) to (500, 0); east is the offset.
        let a = line(0.0);
        let within = Point::new(250.0, 499.0);
        let edge = Point::new(100.0, -500.0);
        let beyond = Point::new(400.0, 500.001);
        let (kept, out) = staoff_within(&a, "Main", &[within, edge, beyond], STAOFF_MAXOFF).unwrap();
        assert_eq!(kept, [within, edge]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, beyond);
        assert!((out[0].1 - 500.001).abs() < 1e-9, "{}", out[0].1);
        // MAXOFF= overrides the default.
        let (kept, out) = staoff_within(&a, "Main", &[beyond], 600.0).unwrap();
        assert_eq!((kept, out.len()), (vec![beyond], 0));
        // No perpendicular foot on the alignment is still refused.
        let past = Point::new(500.1, 0.0);
        assert_eq!(staoff_within(&a, "Main", &[past], STAOFF_MAXOFF).unwrap_err(), "(0.000, 500.100) is not beside 'Main'. Nothing added.");
    }

    /// A curve's radius for the investigation tables; spirals (no single
    /// radius) and lines show "-".
    fn curve_radius(e: &Element) -> Option<f64> {
        match e {
            Element::Curve(c) => Some(c.radius),
            Element::Spiral(_) | Element::Line(_) => None,
        }
    }

    const ROW_HEADER: &str = "   #  type       length old   length new    change  radius old radius new  max offset   dstation";

    /// One investigation row: original element `x` against rebuilt element `y`.
    fn compare_row(i: usize, x: &Element, y: &Element) -> String {
        let number = |v: Option<f64>| v.map_or_else(|| "-".to_owned(), |v| format!("{v:.3}"));
        format!(
            "  {i:>2}  {:<7} {:>12.3} {:>12.3} {:>9.3} {:>10} {:>10} {:>11.3} {:>9.3}",
            x.type_name(),
            x.length(),
            y.length(),
            y.length() - x.length(),
            number(curve_radius(x)),
            number(curve_radius(y)),
            max_offset(x, y),
            y.sta_start() - x.sta_start(),
        )
    }

    /// Travel direction at an element's start and end.
    fn travel_dirs(e: &Element) -> (f64, f64) {
        match e {
            Element::Line(l) => (l.direction, l.direction),
            Element::Curve(c) => (c.dir_start, c.dir_end),
            Element::Spiral(s) => (s.dir_start, s.dir_end),
        }
    }

    /// Largest angle (degrees) between one element's end travel direction and
    /// the next element's start direction, at joins that involve a curve or
    /// spiral. A line-to-line join is an angle point by design, not a kink.
    fn max_join_kink(a: &Alignment) -> f64 {
        let mut worst: f64 = 0.0;
        for w in a.elements.windows(2) {
            if matches!(w[0], Element::Line(_)) && matches!(w[1], Element::Line(_)) {
                continue;
            }
            let d1 = travel_dirs(&w[0]).1;
            let d2 = travel_dirs(&w[1]).0;
            let kink = (d2 - d1 + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
            worst = worst.max(kink.abs().to_degrees());
        }
        worst
    }

    /// Step 1 of the alignment editor window (SPEC, 'Alignment and profile
    /// editor window'): 11th Avenue converted to PIs as RD_ALIGNEDIT does,
    /// rebuilt with [`rebuilt_from_pis`], then one PI moved and rebuilt
    /// again. Prints each element's type, length, radius, largest offset and
    /// station shift; asserts the round trip is exact and untouched elements
    /// stay put.
    ///
    /// Ignored: reads the user's LandXML export. Run with
    /// `cargo test -p civil_plugin --lib editor_step1_11th_avenue -- --ignored --nocapture`.
    #[test]
    #[ignore = "reads .local-test/11th-ave.xml; run explicitly with --ignored --nocapture"]
    fn editor_step1_11th_avenue_round_trip_and_pi_move() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.local-test/11th-ave.xml");
        let xml = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let file = civil_landxml::parse(&xml).expect("11th-ave.xml parses");
        let data = file.alignments.iter().find(|a| a.name.as_deref() == Some("11th Avenue")).expect("11th Avenue is in the file");
        let a = Alignment::new(data).expect("11th Avenue builds");

        // (1) RD_ALIGNEDIT's conversion, then its OK path.
        let with_sta = build::to_pis_with_stations(&a).expect("11th Avenue converts to PIs");
        let pis: Vec<Pi> = with_sta.iter().map(|(p, _)| *p).collect();
        let b = rebuilt_from_pis(data, &pis).expect("11th Avenue rebuilds from its own PIs");
        println!(
            "11th Avenue: {} elements, length {:.3} m, {} PIs; rebuilt: {} elements, length {:.3} m",
            a.elements.len(),
            a.length,
            pis.len(),
            b.elements.len(),
            b.length
        );
        println!("(1) PI round trip:");
        println!("{ROW_HEADER}");
        assert_eq!(a.elements.len(), b.elements.len(), "the round trip keeps the element count");
        for i in 0..a.elements.len() {
            let (x, y) = (&a.elements[i], &b.elements[i]);
            println!("{}", compare_row(i, x, y));
            assert_eq!(x.type_name(), y.type_name(), "element {i} keeps its type");
            assert!((x.length() - y.length()).abs() <= 1e-6, "element {i} keeps its length");
            assert!(max_offset(x, y) <= 1e-6, "element {i} stays put through the round trip");
        }

        // (2) Move the third PI 5 m to the right of the leg coming into it.
        let k = 2;
        let dir_in = pis[k - 1].point.angle_to(pis[k].point);
        let mut moved = pis.clone();
        moved[k].point = pis[k].point.polar(dir_in + std::f64::consts::FRAC_PI_2, 5.0);
        let c = rebuilt_from_pis(data, &moved).expect("the moved PI rebuilds");
        println!(
            "\n(2) PI {} moved 5 m right of the incoming leg: ({:.3}, {:.3}) -> ({:.3}, {:.3}); length {:.3} -> {:.3} m",
            k + 1,
            pis[k].point.n,
            pis[k].point.e,
            moved[k].point.n,
            moved[k].point.e,
            a.length,
            c.length
        );
        println!("{ROW_HEADER}");
        assert_eq!(a.elements.len(), c.elements.len(), "moving one PI keeps the element count");
        // An all-line alignment: the legs either side of the PI are elements
        // k-1 and k (0-based); every other element is untouched.
        for i in 0..a.elements.len() {
            let (x, y) = (&a.elements[i], &c.elements[i]);
            println!("{}", compare_row(i, x, y));
            if i == k - 1 || i == k {
                assert!(max_offset(x, y) > 0.1, "element {i} borders the moved PI and must change");
            } else {
                assert!(max_offset(x, y) <= 1e-6, "untouched element {i} stays put");
                assert!((x.length() - y.length()).abs() <= 1e-6, "untouched element {i} keeps its length");
            }
        }

        // (3) Supplementary, print only: which of the file's alignments
        // convert to PIs at all. The editor opens the others view-only.
        println!("\n(3) All alignments in the file, as the editor would open them:");
        for alt in &file.alignments {
            let name = alt.name.as_deref().unwrap_or("?");
            match Alignment::new(alt) {
                Ok(ca) => match build::to_pis_with_stations(&ca) {
                    Ok(ws) => println!("  {name:<16} {} elements, {} PIs", ca.elements.len(), ws.len()),
                    Err(e) => println!("  {name:<16} {} elements, cannot convert to PIs: {e}", ca.elements.len()),
                },
                Err(e) => println!("  {name:<16} does not build: {e}"),
            }
        }
    }

    /// Step 1b of the alignment editor window: PI round trips for every
    /// alignment in the user's LandXML, then curve edits on L4000 - North
    /// (move a PI; change one radius; add one spiral). Ignored: reads the
    /// user's file. Run with
    /// `cargo test -p civil_plugin --lib editor_step1b -- --ignored --nocapture`.
    #[test]
    #[ignore = "reads .local-test/11th-ave.xml; run explicitly with --ignored --nocapture"]
    fn editor_step1b_curves_round_trip_and_edits() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.local-test/11th-ave.xml");
        let xml = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let file = civil_landxml::parse(&xml).expect("11th-ave.xml parses");

        // (1) Every alignment: convert to PIs and rebuild, element by element.
        let (mut exact, mut shifted, mut refused) = (Vec::new(), Vec::new(), Vec::new());
        let mut differences = 0usize;
        for alt in &file.alignments {
            let name = alt.name.clone().unwrap_or_else(|| "?".into());
            let a = match Alignment::new(alt) {
                Ok(a) => a,
                Err(e) => {
                    println!("\n{name}: does not build: {e}");
                    refused.push(name);
                    continue;
                }
            };
            let kink = max_join_kink(&a);
            match round_trip(alt) {
                RoundTrip::Exact => {
                    println!("\n{name}: {} elements, max join kink {kink:.4}°: exact round trip", a.elements.len());
                    exact.push(name);
                }
                RoundTrip::Changes(changes) => {
                    println!(
                        "\n{name}: {} elements, max join kink {kink:.4}°: {} differences over 1 mm",
                        a.elements.len(),
                        changes.len()
                    );
                    for c in &changes {
                        println!("  {name} {c}");
                    }
                    differences += changes.len();
                    shifted.push(name);
                }
                RoundTrip::Refuses(message) => {
                    println!("\n{name}: {} elements, max join kink {kink:.4}°: rebuild REFUSED: {message}", a.elements.len());
                    refused.push(name);
                }
            }
        }
        println!("\n=== {differences} alignment/element round-trip differences over 1 mm ===");
        // The finding this test holds: every alignment with a curve fails the
        // 1 mm round trip; the six exact ones have no curves at all.
        // 87 is the appendix's element/insertion lines (its other 8 lines
        // are the refusal messages of the 8 alignments that do not rebuild).
        assert_eq!(differences, 87, "the step 1b appendix lists 87 element/insertion differences");
        assert_eq!(exact, ["11th Avenue", "Hamilton", "Lorne", "McIntyre", "Rose", "Smith"]);
        assert_eq!(shifted, ["Cornwall", "L1000 - North", "L4000 - North", "L6000 - North", "L6000 - South ", "L7000 - North"]);
        assert_eq!(
            refused,
            ["L1000 - South", "L2000 - North", "L2000 - South", "L3000 - North", "L3000 - South", "L4000 - South", "L5000 - South", "L7000 - South"]
        );
        for alt in &file.alignments {
            let name = alt.name.clone().unwrap_or_default();
            let a = Alignment::new(alt).unwrap();
            if exact.contains(&name) {
                assert!(a.elements.iter().all(|e| matches!(e, Element::Line(_))), "{name} is exact but has a curve");
                assert!(max_join_kink(&a) <= 1e-4, "{name} is exact and its joins are tangent");
            } else {
                assert!(max_join_kink(&a) > 1e-4, "{name} fails the round trip and has a join kink");
            }
        }

        // PIs of the curved alignment for the edit experiments.
        let Some(alt) = file.alignments.iter().find(|a| a.name.as_deref() == Some("L4000 - North")) else {
            panic!("L4000 - North is in the file");
        };
        let a = Alignment::new(alt).expect("L4000 - North builds");
        let ws = build::to_pis_with_stations(&a).expect("L4000 - North converts to PIs");
        let pis: Vec<Pi> = ws.iter().map(|(p, _)| *p).collect();
        println!("\nL4000 - North PIs:");
        for (i, (p, s)) in ws.iter().enumerate() {
            let delta = if i == 0 || i + 1 == pis.len() {
                f64::NAN
            } else {
                let din = pis[i - 1].point.angle_to(pis[i].point);
                let dout = pis[i].point.angle_to(pis[i + 1].point);
                let d = (dout - din + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
                d.to_degrees()
            };
            println!(
                "  PI {i:>2} @ {s:>10.3}: ({:.3}, {:.3})  R {}  spirals {:.1}/{:.1}  delta {:.3}°",
                p.point.n,
                p.point.e,
                p.radius.map_or_else(|| "-".to_owned(), |r| format!("{r:.3}")),
                p.spiral_in,
                p.spiral_out,
                delta
            );
        }

        // The PI model the editor would be editing, rebuilt from the same
        // PIs, and the session the window opens on it. The imported L4000 -
        // North does not round-trip (A2), so these edits are measured against
        // the model, which does.
        let (base_data, base) = civil_engine::project::rebuilt_from_pis(alt, &pis).expect("L4000 - North rebuilds from its PIs");
        assert_eq!(round_trip(&base_data), RoundTrip::Exact, "the PI model round-trips");
        let mut session = EditSession::open(&base_data).expect("the PI model opens for editing");

        // What an edit changes, against the opened (saved) alignment: the
        // base elements it changes or drops, and the elements it adds.
        let diff = |s: &EditSession| -> (Vec<usize>, Vec<ElementChange>) {
            let mut changed = Vec::new();
            let mut added = Vec::new();
            for c in s.changed_elements() {
                match c.original_index() {
                    Some(i) => changed.push(i),
                    None => added.push(c),
                }
            }
            changed.sort_unstable();
            (changed, added)
        };
        let show = |label: &str, s: &EditSession| {
            let a = s.alignment();
            println!("\n{label}: {} elements (base {}), length {:.3} -> {:.3}", a.elements.len(), base.elements.len(), base.length, a.length);
            for c in s.changed_elements() {
                println!("  {c}");
            }
            let (changed, added) = diff(s);
            println!(
                "  changed base elements: {changed:?}; new edited elements: {:?}",
                added.iter().map(ToString::to_string).collect::<Vec<_>>()
            );
        };

        // (2) Move PI 12 (the 90.9° R 6 curve) 1 m sideways.
        let k = 12;
        let dir_in = pis[k - 1].point.angle_to(pis[k].point);
        let to = pis[k].point.polar(dir_in + std::f64::consts::FRAC_PI_2, 1.0);
        println!(
            "\n(2) Move PI {k} 1 m right of the incoming leg: (N {:.3}, E {:.3}) -> (N {:.3}, E {:.3})",
            pis[k].point.n,
            pis[k].point.e,
            to.n,
            to.e
        );
        session.move_pi(k, to).expect("the moved PI rebuilds");
        show("moved", &session);
        // The two legs around the PI turn, so its curve, the two neighbouring
        // curves (whose tangents lie on those legs) and the lines around them
        // move; everything before base 18 and after base 24 stays exactly put.
        assert_eq!(diff(&session).0, [18, 19, 20, 21, 22, 23, 24]);
        assert!(diff(&session).1.is_empty());
        // Undo restores the saved PI model; redo puts the edit back.
        assert!(session.undo());
        assert!(session.changed_elements().is_empty(), "undo restores the opened alignment");
        assert!(session.redo());
        assert_eq!(diff(&session).0, [18, 19, 20, 21, 22, 23, 24]);
        assert!(session.undo());

        // (3) Change PI 12's radius 6 -> 7 m.
        println!("\n(3) Change PI {k}'s radius 6 -> 7 m");
        session.set_radius(k, Some(7.0)).expect("the changed radius rebuilds");
        show("radius", &session);
        // Only the curve and its two neighbouring lines move; a radius change
        // does not turn the PI legs, so the next curves stay put.
        assert_eq!(diff(&session).0, [20, 21, 22]);
        assert!(diff(&session).1.is_empty());
        assert!(matches!(session.alignment().elements[21], Element::Curve(ref c) if (c.radius - 7.0).abs() < 1e-9));
        assert!(session.undo());

        // (4) Add an entry spiral at PI 12: the file has no spirals at all,
        // so this is a spiral length going 0 -> 10 m.
        println!("\n(4) Add a 10 m entry spiral at PI {k}");
        session.set_spiral(k, 10.0, 0.0).expect("the added spiral rebuilds");
        show("spiral", &session);
        // The rebuilt chain gains one Spiral before the curve; the line
        // before, the curve and the line after it move; the rest stay put.
        assert_eq!(diff(&session).0, [20, 21, 22]);
        assert_eq!(session.alignment().elements.len(), base.elements.len() + 1);
        let added = diff(&session).1;
        assert_eq!(added.len(), 1, "one element added: {added:?}");
        let spirals: Vec<&Element> = session.alignment().elements.iter().filter(|e| matches!(e, Element::Spiral(_))).collect();
        assert_eq!(spirals.len(), 1, "one spiral added");
        assert!((spirals[0].length() - 10.0).abs() < 1e-9);
        assert!(matches!(session.alignment().elements[21], Element::Spiral(_)), "the spiral sits before the curve");
        assert!(matches!(session.alignment().elements[22], Element::Curve(ref c) if (c.radius - 6.0).abs() < 1e-9));
        println!("  rebuilt chain around the spiral:");
        for j in 19..24 {
            let e = &session.alignment().elements[j];
            println!(
                "    edited {j:>2} {:<7} {:>9.3} m{}",
                e.type_name(),
                e.length(),
                curve_radius(e).map_or_else(String::new, |r| format!("  R {r:.3}"))
            );
        }
        assert!(session.undo());

        // (5) A refused rebuild leaves the session as it was and says why.
        let before = session.pis().to_vec();
        let message = session.set_radius(k, Some(1000.0)).expect_err("a 1 km radius cannot fit");
        println!("\n(5) Refused 1 km radius at PI {k}: {message}");
        assert!(message.contains("too large"), "{message}");
        assert_eq!(session.pis(), before.as_slice());
        assert!(session.changed_elements().is_empty());
        assert!(!session.can_undo(), "a refused edit leaves no undo step");
    }

    /// Step 1c: evidence for the #1092 decision, option C — keep the imported
    /// geometry and rebuild only the elements around the edited PI, on every
    /// alignment with a curve in 11th-ave.xml. For each: one radius edit
    /// (+1 m) and one PI move (1 m to the right of the incoming leg), both at
    /// the first curved PI. Reports whether the local rebuild builds, the
    /// untouched elements' largest offset and the kinks at the window's
    /// joints. The table in docs/editor-window-step1.md, section A5, holds
    /// these figures; the assertions below are hard-coded from it.
    ///
    /// Ignored: reads the user's LandXML export. Run with
    /// `cargo test -p civil_plugin --lib editor_step1c -- --ignored --nocapture`.
    #[test]
    #[ignore = "reads .local-test/11th-ave.xml; run explicitly with --ignored --nocapture"]
    fn editor_step1c_local_rebuild_around_the_edited_pi() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.local-test/11th-ave.xml");
        let xml = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let file = civil_landxml::parse(&xml).expect("11th-ave.xml parses");

        /// A joint kink in degrees, with `max_join_kink`'s rule: a line to a
        /// line is an angle point, not a kink.
        fn joint_kink(x: &Element, y: &Element) -> Option<f64> {
            if matches!(x, Element::Line(_)) && matches!(y, Element::Line(_)) {
                return None;
            }
            let d1 = travel_dirs(x).1;
            let d2 = travel_dirs(y).0;
            let kink = (d2 - d1 + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
            Some(kink.abs().to_degrees())
        }

        println!(
            "\n{:<16} {:<10} {:>4} {:>9} {:<8} {:<6} {:>3} {:>10} {:>9} {:>9} {:>8}",
            "alignment", "edit", "PI", "R", "window", "result", "unt", "untouched", "joints°", "maxkink°", "was°"
        );
        // The A5 tables, hard-coded: (alignment, edit, PI, radius, window,
        // untouched elements, untouched max offset, joint kink, max kink
        // after, max kink before). All 14 curved alignments build both edits.
        type Row = (String, String, usize, f64, (usize, usize), usize, f64, f64, f64, f64);
        let expected: &[(&str, &str, usize, f64, (usize, usize), usize, f64, f64, f64)] = &[
            ("Cornwall", "radius", 2, 90.000, (0, 3), 0, 0.0000, 0.0736, 0.0526),
            ("Cornwall", "move", 2, 90.000, (0, 3), 0, 0.0000, 4.2812, 0.0526),
            ("L1000 - North", "radius", 3, 6.030, (1, 3), 9, 0.0810, 4.5233, 4.4423),
            ("L1000 - North", "move", 3, 6.030, (1, 3), 9, 0.0217, 10.4575, 4.4423),
            ("L1000 - South", "radius", 2, 15.014, (0, 4), 8, 0.2085, 1.0116, 1.0116),
            ("L1000 - South", "move", 2, 15.014, (0, 4), 8, 0.0146, 5.3972, 1.0116),
            ("L2000 - North", "radius", 2, 8.340, (0, 3), 13, 2.2147, 2.2147, 2.0666),
            ("L2000 - North", "move", 2, 8.340, (0, 3), 13, 8.4639, 8.4639, 2.0666),
            ("L2000 - South", "radius", 2, 9.000, (0, 3), 13, 2.3371, 2.6246, 2.6246),
            ("L2000 - South", "move", 2, 9.000, (0, 3), 13, 5.7650, 15.1039, 2.6246),
            ("L3000 - North", "radius", 4, 9.000, (2, 5), 16, 0.9792, 5.7167, 5.7167),
            ("L3000 - North", "move", 4, 9.000, (2, 5), 16, 7.1145, 44.3181, 5.7167),
            ("L3000 - South", "radius", 2, 9.000, (0, 3), 15, 0.9938, 0.9938, 0.7078),
            ("L3000 - South", "move", 2, 9.000, (0, 3), 15, 7.1219, 9.5747, 0.7078),
            ("L4000 - North", "radius", 2, 9.000, (0, 3), 20, 8.4770, 8.4770, 0.9637),
            ("L4000 - North", "move", 2, 9.000, (0, 3), 20, 36.5651, 36.5651, 0.9637),
            ("L4000 - South", "radius", 2, 9.000, (0, 3), 11, 1.0073, 1.0137, 1.0137),
            ("L4000 - South", "move", 2, 9.000, (0, 3), 11, 7.1244, 8.5955, 1.0137),
            ("L5000 - South", "radius", 2, 9.000, (0, 3), 17, 2.7862, 2.7862, 1.5625),
            ("L5000 - South", "move", 2, 9.000, (0, 3), 17, 0.0119, 4.1359, 1.5625),
            ("L6000 - North", "radius", 5, 9.000, (3, 6), 18, 2.2058, 2.2058, 1.1537),
            ("L6000 - North", "move", 5, 9.000, (3, 6), 18, 8.2728, 8.2728, 1.1537),
            ("L6000 - South ", "radius", 2, 8.622, (0, 3), 13, 2.1503, 2.1503, 1.4428),
            ("L6000 - South ", "move", 2, 8.622, (0, 3), 13, 6.0410, 15.9005, 1.4428),
            ("L7000 - North", "radius", 4, 9.000, (2, 5), 8, 7.4089, 7.4089, 6.2156),
            ("L7000 - North", "move", 4, 9.000, (2, 5), 8, 14.2257, 14.2257, 6.2156),
            ("L7000 - South", "radius", 2, 8.977, (0, 3), 8, 2.5403, 2.5403, 2.2414),
            ("L7000 - South", "move", 2, 8.977, (0, 3), 8, 5.5855, 7.1706, 2.2414),
        ];
        let mut rows: Vec<Row> = Vec::new();
        /// One A5c row: a move rebuilt with the leg rule, or its refusal.
        type LegRow = (String, usize, f64, Option<(usize, usize)>, usize, f64, f64, f64, f64, String);
        let mut leg_rows: Vec<LegRow> = Vec::new();
        for alt in &file.alignments {
            let name = alt.name.clone().unwrap_or_else(|| "?".into());
            let a = match Alignment::new(alt) {
                Ok(a) => a,
                Err(e) => panic!("{name} does not build: {e}"),
            };
            let pis = build::to_pis(&a).unwrap_or_else(|e| panic!("{name} does not convert to PIs: {e}"));
            let Some(k) = (1..pis.len().saturating_sub(1)).find(|&k| pis[k].radius.is_some()) else {
                continue;
            };
            let radius = pis[k].radius.expect("a curved PI");
            let dir_in = pis[k - 1].point.angle_to(pis[k].point);
            let moved = pis[k].point.polar(dir_in + std::f64::consts::FRAC_PI_2, 1.0);
            let edits: [(&str, Result<build::AroundEdit, civil_engine::Error>); 3] = [
                ("radius", build::radius_around(alt, k, Some(radius + 1.0))),
                ("move", build::move_pi_around(alt, k, moved)),
                ("move-legs", build::move_pi_around_with(alt, k, moved, build::MoveRule::FollowLegs)),
            ];
            for (what, edit) in edits {
                let edit = match edit {
                    Ok(edit) => edit,
                    Err(e) if what == "move-legs" => {
                        println!(
                            "{name:<16} {what:<10} {pi:>4} {radius:>9.3} {window:<8} {result:<8} {}",
                            e,
                            pi = k + 1,
                            window = "-",
                            result = "refused"
                        );
                        leg_rows.push((name.clone(), k + 1, radius, None, 0, 0.0, 0.0, 0.0, 0.0, e.to_string()));
                        continue;
                    }
                    Err(e) => panic!("{name} {what} at PI {}: refused: {e}", k + 1),
                };
                let new = Alignment::new(&AlignmentData { coord_geom: edit.geometry.clone(), ..alt.clone() })
                    .unwrap_or_else(|e| panic!("{name} {what}: the rebuilt chain does not build: {e}"));
                assert_eq!(edit.windows.len(), 1, "{name} {what}: one edited PI, one window");
                let (w1, w2) = edit.windows[0];
                // The untouched elements: everything outside the window.
                let delta = new.elements.len() as isize - a.elements.len() as isize;
                let mut untouched: f64 = 0.0;
                for i in 0..w1 {
                    untouched = untouched.max(max_offset(&a.elements[i], &new.elements[i]));
                }
                for i in w2 + 1..a.elements.len() {
                    let j = (i as isize + delta) as usize;
                    untouched = untouched.max(max_offset(&a.elements[i], &new.elements[j]));
                }
                // The window's two joints with the kept chain.
                let new_len = (w2 - w1 + 1) as isize + delta;
                let left = (w1 > 0).then(|| joint_kink(&new.elements[w1 - 1], &new.elements[w1])).flatten();
                let right = (w1 as isize + new_len < new.elements.len() as isize)
                    .then(|| joint_kink(&new.elements[(w1 as isize + new_len - 1) as usize], &new.elements[(w1 as isize + new_len) as usize]))
                    .flatten();
                let joints = left.into_iter().chain(right).fold(0.0, f64::max);
                let was = max_join_kink(&a);
                let now = max_join_kink(&new);
                let kept = w1 + a.elements.len() - w2 - 1;
                println!(
                    "{name:<16} {what:<10} {pi:>4} {radius:>9.3} {window:<8} {result:<6} {kept:>3} {untouched:>10.6} {joints:>9.4} {now:>9.4} {was:>8.4}",
                    pi = k + 1,
                    window = format!("{w1}..{w2}"),
                    result = "built"
                );
                if what == "move-legs" {
                    // Where the largest kink sits, by element index and types.
                    let mut worst = (0.0, 0usize);
                    for (i, w) in new.elements.windows(2).enumerate() {
                        if let Some(k) = joint_kink(&w[0], &w[1]) {
                            if k > worst.0 {
                                worst = (k, i);
                            }
                        }
                    }
                    // The moved group's own two joints (line-to-curve when its
                    // neighbours are lines, curve-to-curve in a compound run).
                    let group = build::pi_spans(&new).expect("the new chain converts")[k].expect("an interior PI");
                    let own = [group.0.checked_sub(1).map(|i| (i, group.0)), (group.1 + 1 < new.elements.len()).then_some((group.1, group.1 + 1))];
                    let own: Vec<String> = own
                        .into_iter()
                        .flatten()
                        .filter_map(|(i, j)| joint_kink(&new.elements[i], &new.elements[j]).map(|v| format!("{}->{} {}->{} {v:.4}", i, j, new.elements[i].type_name(), new.elements[j].type_name())))
                        .collect();
                    println!(
                        "  {name}: joints by knot: left {:>9.4} right {:>9.4}; group joints [{}]; worst joint {}->{} {}->{} at {:>9.4}",
                        left.unwrap_or(0.0),
                        right.unwrap_or(0.0),
                        own.join(", "),
                        worst.1,
                        worst.1 + 1,
                        new.elements[worst.1].type_name(),
                        new.elements[worst.1 + 1].type_name(),
                        worst.0
                    );
                    leg_rows.push((name.clone(), k + 1, radius, Some((w1, w2)), kept, untouched, joints, now, was, String::new()));
                    continue;
                }
                rows.push((name.clone(), what.to_owned(), k + 1, radius, (w1, w2), kept, untouched, joints, now, was));
                // The session's local mode gives the same chain for the
                // same edit, and opens the alignment that does not
                // round-trip without a whole-chain rebuild.
                {
                    use civil_engine::edit_session::{EditSession, RebuildMode};
                    let mut s = EditSession::open_around(alt).unwrap_or_else(|e| panic!("{name}: the local session opens: {e}"));
                    assert_eq!(s.mode(), RebuildMode::AroundEdited);
                    assert!(s.changed_elements().is_empty(), "{name}: opened as imported");
                    let applied = if what == "radius" {
                        s.set_radius(k, Some(radius + 1.0)).map(|_| ())
                    } else {
                        s.move_pi(k, moved).map(|_| ())
                    };
                    applied.unwrap_or_else(|e| panic!("{name}: the {what} edit applies: {e}"));
                    assert_eq!(s.alignment().elements.len(), new.elements.len(), "{name}: same chain length");
                    for (x, y) in s.alignment().elements.iter().zip(&new.elements) {
                        assert!(max_offset(x, y) < 1e-9, "{name}: the session and engine agree on {what}");
                    }
                }
            }
        }
        // The doc's A5 tables are asserted here, figure for figure.
        assert_eq!(rows.len(), expected.len(), "14 curved alignments, two edits each");
        for (row, want) in rows.iter().zip(expected) {
            let (name, what, pi, radius, window, kept, untouched, joints, now, was) = row;
            assert_eq!((name.as_str(), what.as_str()), (want.0, want.1), "row order");
            assert_eq!((*pi, *window, *kept), (want.2, want.4, want.5), "{name} {what}: PI, window, untouched count");
            assert!((*radius - want.3).abs() < 1e-2, "{name} {what}: radius {radius} vs {}", want.3);
            assert!(*untouched < 1e-6, "{name} {what}: untouched elements moved by {untouched} m");
            for (got, want, label) in [(*joints, want.6, "joint kink"), (*now, want.7, "max kink now"), (*was, want.8, "max kink before")] {
                assert!((got - want).abs() < 1e-3, "{name} {what}: {label} {got} vs {want}");
            }
        }
        // A5c: the same 14 moves with the leg rule. Figures are the doc's.
        // (alignment, PI, radius, window, untouched, untouched offset, joint
        // kink, max kink now, max kink before); `None` is a refusal.
        let leg_expected: &[(&str, usize, f64, Option<(usize, usize)>, usize, f64, f64, f64, f64)] = &[
            ("Cornwall", 2, 90.000, Some((0, 3)), 0, 0.0000, 0.0000, 3.3345, 0.0526),
            ("L1000 - North", 3, 6.030, Some((1, 3)), 9, 0.0000, 0.4088, 0.5001, 4.4423),
            ("L1000 - South", 2, 15.014, Some((0, 4)), 8, 0.0000, 0.0815, 1.0116, 1.0116),
            ("L2000 - North", 2, 8.340, Some((0, 3)), 13, 0.0000, 2.6016, 12.7007, 2.0666),
            ("L2000 - South", 2, 9.000, Some((0, 3)), 13, 0.0000, 4.3484, 9.2866, 2.6246),
            ("L3000 - North", 4, 9.000, Some((2, 5)), 16, 0.0000, 0.8500, 11.3978, 5.7167),
            ("L3000 - South", 2, 9.000, Some((0, 3)), 15, 0.0000, 1.7189, 9.2031, 0.7078),
            ("L4000 - North", 2, 9.000, Some((0, 3)), 20, 0.0000, 2.2059, 10.3459, 0.9637),
            ("L4000 - South", 2, 9.000, Some((0, 3)), 11, 0.0000, 1.3973, 8.9729, 1.0137),
            ("L5000 - South", 2, 9.000, Some((0, 3)), 17, 0.0000, 4.8270, 4.8270, 1.5625),
            ("L6000 - North", 5, 9.000, Some((3, 6)), 18, 0.0000, 2.2851, 10.8506, 1.1537),
            ("L6000 - South ", 2, 8.622, Some((0, 3)), 13, 0.0000, 3.6163, 9.2403, 1.4428),
            ("L7000 - North", 4, 9.000, Some((2, 5)), 8, 0.0000, 6.7950, 10.5897, 6.2156),
            ("L7000 - South", 2, 8.977, Some((0, 3)), 8, 0.0000, 2.6894, 9.2503, 2.2414),
        ];
        assert_eq!(leg_rows.len(), leg_expected.len(), "14 curved alignments, one leg-rule move each");
        for (row, want) in leg_rows.iter().zip(leg_expected) {
            let (name, pi, radius, window, kept, untouched, joints, now, was, refusal) = row;
            assert_eq!(name.as_str(), want.0, "row order");
            assert_eq!(*pi, want.1, "{name} leg move: PI");
            assert!((*radius - want.2).abs() < 1e-2, "{name} leg move: radius {radius} vs {}", want.2);
            if let (Some((w1, w2)), Some((want1, want2))) = (*window, want.3) {
                assert_eq!((w1, w2), (want1, want2), "{name} leg move: window");
                assert_eq!(*kept, want.4, "{name} leg move: untouched count");
                assert!(*untouched < 1e-6, "{name} leg move: untouched elements moved by {untouched} m");
                for (got, want, label) in
                    [(*joints, want.6, "joint kink"), (*now, want.7, "max kink now"), (*was, want.8, "max kink before")]
                {
                    assert!((got - want).abs() < 1e-3, "{name} leg move: {label} {got} vs {want}");
                }
            } else {
                assert!(window.is_none() && want.3.is_none(), "{name} leg move: built here, refused in the doc (or the reverse): {refusal}");
                assert!(!refusal.is_empty(), "{name} leg move: refused without a reason");
            }
        }
        // Every curved alignment in the file builds both edits, and the six
        // line-only ones have no curved PI to edit.
        let mut curved: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
        curved.dedup();
        assert_eq!(curved.len(), 14, "14 alignments have a curve: {curved:?}");
        assert!(curved.iter().all(|n| !["11th Avenue", "Hamilton", "Lorne", "McIntyre", "Rose", "Smith"].contains(n)));
        let built = leg_rows.iter().filter(|r| r.3.is_some()).count();
        println!("\n{} edits built, 0 refused; leg rule: {built} built, {} refused", rows.len(), leg_rows.len() - built);
    }

    /// The closest host these tests can build: a real `CadDocument`, `CIVIL`
    /// XDATA records and the command line, with the trait's default no-op
    /// layers, plugin state and interactives. Enough for `draw_alignment`.
    struct TestHost {
        doc: Document,
        records: std::collections::HashMap<u64, ExtendedDataRecord>,
        output: Vec<String>,
        /// The shared document view the host would open, if any.
        view: Option<std::path::PathBuf>,
    }

    impl TestHost {
        fn new() -> Self {
            Self { doc: Document::new(), records: Default::default(), output: Vec::new(), view: None }
        }

        /// Handles of the entities carrying `tag`.
        fn tagged(&self, tag: &Tag) -> Vec<Handle> {
            self.doc
                .entities()
                .filter(|e| Tag::read(self, e.common().handle).is_some_and(|t| &t == tag))
                .map(|e| e.common().handle)
                .collect()
        }
    }

    impl HostApi for TestHost {
        fn tab_index(&self) -> usize {
            0
        }
        fn entities_batch(&self, handles: &[Handle]) -> Result<Vec<Option<EntityType>>, String> {
            Ok(handles.iter().map(|h| self.doc.get_entity(*h).cloned()).collect())
        }
        fn document(&self) -> &Document {
            &self.doc
        }
        fn document_view_v4(&mut self, _tab_id: u64) -> Option<ocs_plugin_api::shm::DocumentViewInfo> {
            self.view.as_ref().map(|p| ocs_plugin_api::shm::DocumentViewInfo { path: p.display().to_string(), version: 1 })
        }
        fn document_mut(&mut self) -> &mut Document {
            &mut self.doc
        }
        fn add_entity(&mut self, entity: EntityType) -> Handle {
            crate::fake_xdata::add_entity(&mut self.doc, &mut self.records, entity)
        }
        fn bump_geometry(&mut self) {}
        fn read_record(&self, handle: Handle, app_name: &str) -> Option<&ExtendedDataRecord> {
            crate::fake_xdata::read_record(&self.doc, &self.records, handle, app_name)
        }
        fn write_record(&mut self, handle: Handle, record: ExtendedDataRecord) -> bool {
            crate::fake_xdata::write_record(&mut self.doc, &mut self.records, handle, record)
        }
        fn remove_record(&mut self, handle: Handle, app_name: &str) -> bool {
            crate::fake_xdata::remove_record(&mut self.doc, &mut self.records, handle, app_name)
        }
        fn push_undo(&mut self, _label: &str) {}
        fn set_dirty(&mut self) {}
        fn push_info(&mut self, msg: &str) {
            self.output.push(msg.into());
        }
        fn push_output(&mut self, msg: &str) {
            self.output.push(msg.into());
        }
        fn push_error(&mut self, msg: &str) {
            self.output.push(msg.into());
        }
        fn start_interactive(&mut self, _command: Box<dyn InteractiveCommand>) {}
        fn plugin_state_any(&self, _plugin_id: &str) -> Option<&(dyn std::any::Any + Send + Sync)> {
            None
        }
        fn plugin_state_any_mut(&mut self, _plugin_id: &str) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
            None
        }
        fn ensure_plugin_state_any(
            &mut self,
            _plugin_id: &'static str,
            _init: &mut dyn FnMut() -> Box<dyn std::any::Any + Send + Sync>,
        ) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
            None
        }
        fn document_reader(&self) -> Box<dyn DocumentReader + '_> {
            Box::new(CadDocumentReader(&self.doc))
        }
        /// The entities the test document holds, one page at a time, as the
        /// host's query answers. A record written through `write_record` rides
        /// on its entity, as the real host's entities do.
        fn query_entities(&mut self, query: &str) -> Result<ocs_plugin_api::host::EntityPage, String> {
            let q: serde_json::Value = serde_json::from_str(query).map_err(|e| e.to_string())?;
            let limit = q["limit"].as_u64().unwrap_or(1000) as usize;
            let offset = q["offset"].as_u64().unwrap_or(0) as usize;
            let all: Vec<EntityType> = self
                .doc
                .entities()
                .cloned()
                .map(|mut e| {
                    if let Some(r) = self.records.get(&u64::from(e.common().handle)) {
                        e.common_mut().extended_data.upsert_record(r.clone());
                    }
                    e
                })
                .collect();
            let start = offset.min(all.len());
            let end = (start + limit).min(all.len());
            Ok(ocs_plugin_api::host::EntityPage {
                entities: all[start..end].to_vec(),
                count: all.len() as u64,
                next_offset: (end < all.len()).then_some(end as u64),
            })
        }
    }

    #[test]
    fn a_failed_redraw_keeps_the_alignment_drawn() {
        // The drawing is built before the old one is erased, so bad data
        // (here: no elements) leaves what was drawn in place (Civil-OCS #1186).
        let mut host = TestHost::new();
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), None)];
        let data = AlignmentData {
            name: Some("Redraw Guard".into()),
            sta_start: Some(1000.0),
            coord_geom: build::from_pis(&pis).unwrap(),
            ..Default::default()
        };
        draw_alignment(&mut host, &data).unwrap();
        let tag = Tag::alignment("Redraw Guard");
        let drawn = host.tagged(&tag);
        assert!(!drawn.is_empty(), "the valid draw left tagged entities");

        let bad = AlignmentData { name: Some("Redraw Guard".into()), ..Default::default() };
        let err = draw_alignment(&mut host, &bad).unwrap_err();
        assert!(err.contains("no elements"), "{err}");
        assert_eq!(host.tagged(&tag), drawn, "a failed redraw keeps the tagged entities");
    }

    #[test]
    fn a_plan_redraw_keeps_labels_off_section_texts() {
        // #2470: RD_ALIGNTABLE redraws the alignment after the section views
        // exist, turning segment labels into tags. A label that would land on
        // a sample-line station label already drawn must be left out.
        let mut host = TestHost::new();
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), None)];
        let data = AlignmentData {
            name: Some("Table Redraw".into()),
            sta_start: Some(1000.0),
            coord_geom: build::from_pis(&pis).unwrap(),
            ..Default::default()
        };
        draw_alignment_with(&mut host, None, &data).unwrap();
        let first = host
            .doc
            .entities()
            .find_map(|e| match e {
                EntityType::Text(t) if t.common.layer == draw::LAYER_ALIGN_LBL => Some(t.clone()),
                _ => None,
            })
            .expect("the plan draw left a text on C-ALIGN-LBL");
        // A sample-line station label drawn later, exactly on that label.
        let mut section = ocs_plugin_api::host::codec::entities::Text::with_value(first.value.clone(), first.insertion_point);
        section.height = first.height;
        section.rotation = first.rotation;
        section.horizontal_alignment = first.horizontal_alignment;
        section.vertical_alignment = first.vertical_alignment;
        section.common.layer = crate::sview::LAYER_SECT_TEXT.into();
        host.add_entity(EntityType::Text(section.clone()));

        draw_alignment_with(&mut host, None, &data).unwrap();

        // Every plan label keeps clear of the section label: the one that
        // would land on it was thinned out.
        let mut space = draw::LabelSpace::default();
        space.seed(&[EntityType::Text(section)]);
        let mut checked = 0;
        for e in host.doc.entities() {
            let EntityType::Text(t) = e else { continue };
            if t.common.layer != draw::LAYER_ALIGN_LBL {
                continue;
            }
            checked += 1;
            assert!(space.keep(t), "{:?} was drawn over the section label", t.value);
        }
        assert!(checked > 0, "the redraw left no plan labels");
    }

    /// Submit a choice in the RD_ALIGNWINDOW / RD_PROFWINDOW picker.
    fn window_submit(d: &mut EditorWindowDialog, index: usize) -> CommandStep {
        let values = std::collections::HashMap::from([(
            "alignment".to_string(),
            DialogValue::Choice { index, text: String::new() },
        )]);
        d.on_dialog_response(DialogResponse::Submitted(values))
    }

    #[test]
    fn align_window_dialog_dispatches_the_typed_form() {
        let mut d = EditorWindowDialog::new(EditorStart::Plan, vec!["Main St".into(), "Ramp_2".into()]);
        let def = d.modal_dialog().expect("the picker is offered");
        assert_eq!(def.title, "Edit Alignment");
        match def.rows.iter().flat_map(|r| &r.controls).find(|c| matches!(c, DialogControl::Choice { .. })) {
            Some(DialogControl::Choice { id, options, default_index, .. }) => {
                assert_eq!(id, "alignment");
                assert_eq!(options, &["Main St".to_string(), "Ramp_2".to_string()]);
                assert_eq!(*default_index, 0);
            }
            other => panic!("expected the alignment choice, got {other:?}"),
        }
        let step = window_submit(&mut d, 1);
        assert_eq!(super::super::common::testutil::dispatched(step), "RD_ALIGNWINDOW Ramp_2");
        assert!(d.closed, "OK closes the dialog");
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));

        // Cancel changes nothing.
        let mut d = EditorWindowDialog::new(EditorStart::Plan, vec!["Main St".into()]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());

        // Names the typed line can't carry reopen the dialog with the message.
        for name in [" Main St", "Main St ", "#Odd"] {
            let mut d = EditorWindowDialog::new(EditorStart::Plan, vec![name.into()]);
            assert!(matches!(window_submit(&mut d, 0), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("typed line"), "{:?}", d.error);
            assert!(d.prompt().contains("Fix the values"));
            assert!(d.modal_dialog().is_some());
        }
    }

    /// The profile window's bare dialog opens the profile canvas through the
    /// typed form, exactly as `RD_PROFWINDOW <name>` would.
    #[test]
    fn prof_window_dialog_dispatches_the_typed_form() {
        let mut d = EditorWindowDialog::new(EditorStart::Profile, vec!["Main St".into(), "Ramp_2".into()]);
        let def = d.modal_dialog().expect("the picker is offered");
        assert_eq!(def.title, "Edit Profile");
        assert_eq!(d.prompt(), "RD_PROFWINDOW  Choose the alignment:");
        let step = window_submit(&mut d, 1);
        assert_eq!(super::super::common::testutil::dispatched(step), "RD_PROFWINDOW Ramp_2");
        assert!(d.closed, "OK closes the dialog");
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));

        // A name it can't carry reopens with the profile window's prompt.
        let mut d = EditorWindowDialog::new(EditorStart::Profile, vec!["#Odd".into()]);
        assert!(matches!(window_submit(&mut d, 0), CommandStep::NeedPoint));
        assert!(d.prompt().starts_with("RD_PROFWINDOW  "), "{:?}", d.prompt());
    }

    /// `RD_SUPERWINDOW`: the picker dispatches the typed form, and the window
    /// starts as `--superelevation --project <dir> --open <name>` with no lines.
    #[test]
    fn super_window_picker_and_command() {
        let mut d = EditorWindowDialog::new(EditorStart::Super, vec!["Main St".into(), "Ramp_2".into()]);
        assert_eq!(d.modal_dialog().expect("offered").title, "Edit Superelevation");
        let step = window_submit(&mut d, 1);
        assert_eq!(super::super::common::testutil::dispatched(step), "RD_SUPERWINDOW Ramp_2");
        assert!(d.modal_dialog().is_none());

        let cmd = super_command(
            std::path::Path::new("/cfg/plugins/civil-editor"),
            std::path::Path::new("/p/My Job"),
            "Main Road",
        );
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["--superelevation", "--project", "/p/My Job", "--open", "Main Road"]);
        let cleared = cmd.get_envs().filter(|(_, v)| v.is_none()).count();
        assert_eq!(cleared, APPIMAGE_ENV.len());
    }

    /// `RD_DRAINAGE`: the picker dispatches the typed form, and the window
    /// starts as `--drainage --project <dir> --open <name>` with no lines.
    #[test]
    fn drainage_window_picker_and_command() {
        let mut d = EditorWindowDialog::new(EditorStart::Drainage, vec!["Main St".into(), "Ramp_2".into()]);
        assert_eq!(d.modal_dialog().expect("offered").title, "Road Drainage");
        let step = window_submit(&mut d, 1);
        assert_eq!(super::super::common::testutil::dispatched(step), "RD_DRAINAGE Ramp_2");
        assert!(d.modal_dialog().is_none());

        let cmd = drainage_command(
            std::path::Path::new("/cfg/plugins/civil-editor"),
            std::path::Path::new("/p/My Job"),
            "Main Road",
        );
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["--drainage", "--project", "/p/My Job", "--open", "Main Road"]);
        let cleared = cmd.get_envs().filter(|(_, v)| v.is_none()).count();
        assert_eq!(cleared, APPIMAGE_ENV.len());
    }

    /// `RD_SECTIONWINDOW`: the picker dispatches the typed form, and the
    /// window starts as `--sections --project <dir> --open <name>`.
    #[test]
    fn section_window_picker_and_command() {
        let mut d = EditorWindowDialog::new(EditorStart::Sections, vec!["Main St".into(), "Ramp_2".into()]);
        assert_eq!(d.modal_dialog().expect("offered").title, "Section Viewer");
        let step = window_submit(&mut d, 1);
        assert_eq!(super::super::common::testutil::dispatched(step), "RD_SECTIONWINDOW Ramp_2");
        assert!(d.modal_dialog().is_none());
        assert_eq!(EditorStart::Sections.window_flag(), Some("--sections"));

        let cmd = project_window_command(std::path::Path::new("/cfg/plugins/civil-editor"), std::path::Path::new("/p/My Job"), "Main Road", "--sections");
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["--sections", "--project", "/p/My Job", "--open", "Main Road"]);
    }

    #[test]
    fn editor_command_passes_the_project_name_and_lines_and_clears_the_appimage_env() {
        use std::ffi::OsStr;
        let cmd = editor_command(
            std::path::Path::new("/cfg/plugins/civil-editor"),
            std::path::Path::new("/p/My Job"),
            "Main Road",
            std::path::Path::new("/tmp/lines.json"),
            EditorStart::Plan,
        );
        assert_eq!(cmd.get_program(), OsStr::new("/cfg/plugins/civil-editor"));
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["/p/My Job", "Main Road", "--lines", "/tmp/lines.json"]);
        let envs: std::collections::HashMap<String, Option<String>> = cmd
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
            .collect();
        for var in APPIMAGE_ENV {
            assert_eq!(envs.get(var), Some(&None), "{var} is cleared for the child");
        }
        // The child keeps the user's HOME and PATH: they aren't in the list.
        assert!(!envs.contains_key("HOME") && !envs.contains_key("PATH"));
    }

    /// `RD_PROFWINDOW` starts the editor on the profile canvas: its command
    /// carries `--profile`, and so does the line `CIVIL_NO_OPEN` prints.
    #[test]
    fn prof_window_starts_the_editor_on_the_profile_canvas() {
        let program = std::path::Path::new("/cfg/plugins/civil-editor");
        let project = std::path::Path::new("/p/My Job");
        let lines = std::path::Path::new("/tmp/lines.json");
        let cmd = editor_command(program, project, "Main Road", lines, EditorStart::Profile);
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["/p/My Job", "Main Road", "--lines", "/tmp/lines.json", "--profile"]);
        // The plan window keeps the editor's default view.
        let plan = editor_command(program, project, "Main Road", lines, EditorStart::Plan);
        assert!(!plan.get_args().any(|a| a == std::ffi::OsStr::new("--profile")));

        let msg = not_opened_message(program, project, "Main Road", lines, EditorStart::Profile);
        assert!(msg.contains("--profile"), "{msg}");
        assert!(msg.contains("/p/My Job"), "{msg}");
        assert!(msg.contains("'Main Road'"), "{msg}");
        let plan_msg = not_opened_message(program, project, "Main Road", lines, EditorStart::Plan);
        assert!(!plan_msg.contains("--profile"), "{plan_msg}");
    }

    #[test]
    fn the_composer_command_starts_the_composer_window() {
        use std::ffi::OsStr;
        let cmd = composer_command(std::path::Path::new("/cfg/plugins/civil-editor"));
        assert_eq!(cmd.get_program(), OsStr::new("/cfg/plugins/civil-editor"));
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["--composer"], "the composer takes no pick");
        // RD_COMPOSER opens it where a road is assembled.
        let cmd = composer_assembly_command(std::path::Path::new("/cfg/plugins/civil-editor"));
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["--composer", "--tab", "assembly"], "RD_COMPOSER starts on the Assembly tab");
        let cmd = composer_command(std::path::Path::new("/cfg/plugins/civil-editor"));
        let envs: std::collections::HashMap<String, Option<String>> = cmd
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
            .collect();
        for var in APPIMAGE_ENV {
            assert_eq!(envs.get(var), Some(&None), "{var} is cleared for the child");
        }
        assert!(!envs.contains_key("HOME") && !envs.contains_key("PATH"));
    }

    /// A composer waiting for lines gets them as a reply file and no window
    /// opens; with no waiting composer (none, or a dead one) the command
    /// carries on and opens one.
    #[test]
    fn picked_lines_go_to_a_waiting_composer_and_a_stale_request_is_ignored() {
        use civil_engine::composer_import as ci;
        use civil_engine::view::PlanLine;
        use civil_engine::Point;
        let dir = civil_engine::test_support::TempDir::new("plines-deliver");
        let lines = vec![PlanLine { points: vec![Point::new(0.0, 0.0), Point::new(1.0, 2.0)], closed: false, layer: None }];
        let mut host = TestHost::new();
        // Nothing waiting: not delivered.
        assert_eq!(deliver_to_waiting_composer(&mut host, dir.path(), &lines), Ok(false));
        // A request from a process that is gone is stale: not delivered, deleted.
        ci::write_request(dir.path(), u32::MAX - 1, "Gone").unwrap();
        assert_eq!(deliver_to_waiting_composer(&mut host, dir.path(), &lines), Ok(false));
        assert!(ci::live_request_with(dir.path(), |_| true).is_none());
        // This test process is alive: delivered, and the reply is the lines.
        let stale = ci::write_request(dir.path(), std::process::id(), "Lane").unwrap();
        assert_eq!(deliver_to_waiting_composer(&mut host, dir.path(), &lines), Ok(true));
        assert!(host.output.iter().any(|m| m.contains("Lane")), "{:?}", host.output);
        assert_eq!(ci::take_reply(dir.path(), &stale).unwrap().unwrap(), lines);
    }

    /// `RD_COMPOSERPLINES`'s picks: the first object, a set until Enter,
    /// then the base point, all in one Dispatch.
    #[test]
    fn composer_lines_picks_objects_then_the_base_point() {
        use super::super::common::testutil::dispatched;
        let mut p = PickComposerLines::default();
        assert!(p.needs_object_pick());
        assert!(!p.is_selection_gathering());
        assert_eq!(p.prompt(), "RD_COMPOSERPLINES  Select a line, arc or polyline to import:");
        // Enter before the first object cancels.
        assert!(matches!(p.on_enter(), CommandStep::Cancel));
        assert!(matches!(p.on_object_pick(Handle::from(0xA2u64), [0.0; 3]), CommandStep::NeedPoint));
        assert!(!p.needs_object_pick());
        assert!(p.is_selection_gathering() && p.accepts_drag_selection());
        assert!(p.prompt().contains("(1 picked)"), "{}", p.prompt());
        // The set may repeat the first object: it is one import.
        p.on_selection_complete(vec![
            Handle::from(0xA2u64),
            Handle::from(0x51u64),
            Handle::from(0xA2u64),
        ]);
        assert!(p.prompt().contains("(2 picked)"), "{}", p.prompt());
        // Enter finishes the picks and asks for the base point.
        assert!(matches!(p.on_enter(), CommandStep::NeedPoint));
        assert!(!p.is_selection_gathering() && !p.accepts_drag_selection());
        assert_eq!(p.prompt(), "RD_COMPOSERPLINES  Pick the base point (the new piece's origin):");
        assert_eq!(dispatched(p.on_point([12.5, -3.0, 0.0])), "RD_COMPOSERPLINES #A2,51@12.5,-3");
        // A second Enter changes nothing.
        assert!(matches!(p.on_enter(), CommandStep::Cancel));
    }

    #[test]
    fn composer_lines_typed_form_reads_the_handles_and_the_base_point() {
        let (handles, base) = composer_lines_pick("#A2,51@12.5,-3").unwrap();
        assert_eq!(handles, [Handle::from(0xA2u64), Handle::from(0x51u64)]);
        assert_eq!(base, [12.5, -3.0]);
        // Duplicates are one object; a repeated '#' is allowed.
        let (handles, _) = composer_lines_pick("#A2,#A2,51@0,0").unwrap();
        assert_eq!(handles.len(), 2);
        for bad in ["A2@1,2", "#A2", "#A2@1", "#A2@x,2", "#ZZ@1,2", "#A2@1,2 extra"] {
            assert!(composer_lines_pick(bad).is_err(), "{bad}");
        }
    }

    /// The import conversion: arcs become chords, the base point becomes the
    /// piece's origin, and Civil-OCS's own drawings and other objects are
    /// refused.
    #[test]
    fn composer_lines_convert_arcs_move_the_base_and_refuse_tagged_drawings() {
        use ocs_plugin_api::host::codec::entities::{Arc, Line, LwPolyline, LwVertex, Text};
        use ocs_plugin_api::host::codec::types::{Vector2, Vector3};
        use ocs_plugin_api::host::{ExtendedDataRecord, XDataValue};
        use std::f64::consts::FRAC_PI_2;

        // A line from (10, 20) to (14, 20), with the base at its start.
        let line = Line::from_coords(10.0, 20.0, 0.0, 14.0, 20.0, 0.0);
        let l = import_line(Handle::from(1u64), &EntityType::Line(line), [10.0, 20.0]).unwrap();
        assert_eq!(l.points, [Point::new(0.0, 0.0), Point::new(0.0, 4.0)]);
        assert!(!l.closed);

        // A quarter-circle of radius 1, turned into chords on the arc.
        let mut arc = Arc::new();
        (arc.center, arc.radius, arc.start_angle, arc.end_angle) =
            (Vector3::new(0.0, 0.0, 0.0), 1.0, 0.0, FRAC_PI_2);
        let l = import_line(Handle::from(2u64), &EntityType::Arc(arc), [0.0, 0.0]).unwrap();
        assert!(l.points.len() > 2, "the arc became {} points", l.points.len());
        let (first, last) = (l.points.first().unwrap(), l.points.last().unwrap());
        assert!((first.n).abs() < 1e-9 && (first.e - 1.0).abs() < 1e-9, "{first:?}");
        assert!((last.n - 1.0).abs() < 1e-9 && last.e.abs() < 1e-9, "{last:?}");
        for p in &l.points {
            assert!((p.e.hypot(p.n) - 1.0).abs() < 1e-9, "{p:?} is on the arc");
        }

        // A closed polyline keeps its closure, its last vertex once.
        let mut pl = LwPolyline::new();
        for (e, n) in [(0.0, 0.0), (4.0, 0.0), (4.0, 3.0), (0.0, 3.0)] {
            pl.add_vertex(LwVertex::with_bulge(Vector2::new(e, n), 0.0));
        }
        pl.is_closed = true;
        let l = import_line(Handle::from(3u64), &EntityType::LwPolyline(pl), [0.0, 0.0]).unwrap();
        assert!(l.closed);
        assert_eq!(l.points.len(), 4, "the first vertex is not repeated");

        // Civil-OCS's own drawn objects are refused, not imported stale.
        let mut line = Line::from_coords(0.0, 0.0, 0.0, 4.0, 0.0, 0.0);
        let mut record = ExtendedDataRecord::new(draw::XDATA_APP);
        record.add_value(XDataValue::String("alignment".into()));
        line.common.extended_data.upsert_record(record);
        let err = import_line(Handle::from(4u64), &EntityType::Line(line), [0.0, 0.0]).unwrap_err();
        assert!(err.contains("Civil-OCS's own drawing"), "{err}");

        // Anything that isn't a line, arc or polyline says what it is.
        let text = Text::with_value("x", Vector3::new(0.0, 0.0, 0.0));
        let err = import_line(Handle::from(5u64), &EntityType::Text(text), [0.0, 0.0]).unwrap_err();
        assert!(err.contains("not a line, arc or polyline"), "{err}");
        assert!(err.contains("a Text"), "{err}");
    }

    /// The blocked composer launch prints the command it would have run,
    /// `--project <dir>` included, as the spawned command carries it.
    #[test]
    fn a_blocked_composer_print_names_the_project() {
        let program = std::path::Path::new("/cfg/plugins/civil-editor");
        let project = std::path::Path::new("/p/My Job");
        assert_eq!(
            composer_not_opened_message(program, Some(project), None),
            "  (not opened: CIVIL_NO_OPEN) /cfg/plugins/civil-editor --composer --tab assembly --project /p/My Job"
        );
        let lines = std::path::Path::new("/tmp/lines.json");
        let with_lines = composer_not_opened_message(program, Some(project), Some(lines));
        assert!(with_lines.contains("--composer --lines /tmp/lines.json --project /p/My Job"), "{with_lines}");
        assert!(!composer_not_opened_message(program, None, None).contains("--project"), "no project, no flag");
    }

    #[test]
    fn composer_lines_command_passes_the_imported_lines() {
        use std::ffi::OsStr;
        let cmd = composer_lines_command(
            std::path::Path::new("/cfg/plugins/civil-editor"),
            std::path::Path::new("/tmp/civil-editor-lines-7-0.json"),
        );
        assert_eq!(cmd.get_program(), OsStr::new("/cfg/plugins/civil-editor"));
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["--composer", "--lines", "/tmp/civil-editor-lines-7-0.json"]);
        let envs: std::collections::HashMap<String, Option<String>> = cmd
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
            .collect();
        for var in APPIMAGE_ENV {
            assert_eq!(envs.get(var), Some(&None), "{var} is cleared for the child");
        }
    }

    #[test]
    fn a_missing_editor_is_refused_with_its_path_and_the_install_hint() {
        let dir = civil_engine::test_support::TempDir::new("editor-missing");
        let program = dir.join("civil-editor");
        let err = check_editor(&program).unwrap_err();
        assert!(err.contains(&program.display().to_string()), "{err}");
        assert!(err.contains("missing") && err.contains("install.sh"), "{err}");
        std::fs::write(&program, b"").unwrap();
        assert!(check_editor(&program).is_ok(), "an installed editor is accepted");
    }

    /// `plan_line` output as the editor reads it: bulges sampled, the layer
    /// kept, closed paths not repeating their first point, other entities
    /// skipped.
    #[test]
    fn drawing_lines_sample_arcs_keep_layers_and_skip_text() {
        use ocs_plugin_api::host::codec::entities::{Arc, Line, LwPolyline, LwVertex, Text};
        use ocs_plugin_api::host::codec::types::{Vector2, Vector3};
        use std::f64::consts::FRAC_PI_2;

        let mut line = Line::from_coords(0.0, 0.0, 0.0, 10.0, 0.0, 0.0);
        line.common.layer = "PROP".into();
        let l = plan_line(&EntityType::Line(line)).unwrap();
        assert_eq!(l.points, [Point::new(0.0, 0.0), Point::new(0.0, 10.0)]);
        assert!(!l.closed);
        assert_eq!(l.layer.as_deref(), Some("PROP"));

        // A closed triangle: its last vertex isn't repeated.
        let mut pl = LwPolyline::new();
        for (e, n) in [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)] {
            pl.add_vertex(LwVertex::with_bulge(Vector2::new(e, n), 0.0));
        }
        pl.is_closed = true;
        let l = plan_line(&EntityType::LwPolyline(pl)).unwrap();
        assert_eq!(l.points, [Point::new(0.0, 0.0), Point::new(0.0, 10.0), Point::new(10.0, 10.0)]);
        assert!(l.closed);
        assert_eq!(l.layer.as_deref(), Some("0"), "CAD's default layer is kept");

        // A quarter arc R 100 is sampled as chords, keeping its ends.
        let mut arc = Arc::new();
        (arc.center, arc.radius, arc.start_angle, arc.end_angle) =
            (Vector3::new(100.0, 100.0, 0.0), 100.0, 3.0 * FRAC_PI_2, 0.0);
        let l = plan_line(&EntityType::Arc(arc)).unwrap();
        assert!(l.points.len() > 10, "{} points", l.points.len());
        assert!(l.points[0].distance(Point::new(0.0, 100.0)) < 1e-9);
        assert!(l.points.last().unwrap().distance(Point::new(100.0, 200.0)) < 1e-9);
        for q in &l.points {
            assert!((q.distance(Point::new(100.0, 100.0)) - 100.0).abs() < 1e-9, "on the arc");
        }
        assert!(plan_line(&EntityType::Text(Text::with_value("x", Vector3::new(0.0, 0.0, 0.0)))).is_none());
    }

    /// The exported file is the editor's own `--lines` format; the editor's
    /// reader accepts it and sees every paged line.
    #[test]
    fn the_exported_file_reads_back_as_drawing_lines() {
        use ocs_plugin_api::host::codec::entities::{Line, Text};
        use ocs_plugin_api::host::codec::types::Vector3;
        let mut host = TestHost::new();
        let mut a = Line::from_coords(0.0, 0.0, 0.0, 10.0, 0.0, 0.0);
        a.common.layer = "PROP".into();
        host.add_entity(EntityType::Line(a));
        host.add_entity(EntityType::Text(Text::with_value("skip me", Vector3::new(0.0, 0.0, 0.0))));
        let mut b = Line::from_coords(0.0, 0.0, 0.0, 0.0, 20.0, 0.0);
        b.common.layer = "ROAD".into();
        host.add_entity(EntityType::Line(b));

        let path = export_drawing_lines(&mut host).unwrap();
        let lines = civil_engine::view::read_drawing_lines(&path).unwrap();
        assert_eq!(lines.len(), 2, "text is not a line");
        assert_eq!(lines[0].layer.as_deref(), Some("PROP"));
        assert_eq!(lines[1].layer.as_deref(), Some("ROAD"));
        assert_eq!(lines[1].points, [Point::new(0.0, 0.0), Point::new(20.0, 0.0)]);
        let _ = std::fs::remove_file(&path);
    }

    /// Civil-OCS's own drawn alignment carries a `CIVIL` tag and is left out
    /// of the editor's background, while the drawing's own line on `C-ROAD`
    /// (an NCS layer name, not a tag) stays: the filter is XDATA, not layer.
    #[test]
    fn the_export_skips_civil_tagged_entities() {
        use ocs_plugin_api::host::codec::entities::Line;
        let mut host = TestHost::new();
        let mut ours = Line::from_coords(0.0, 0.0, 0.0, 10.0, 0.0, 0.0);
        ours.common.layer = "C-ALIGN".into();
        let handle = host.add_entity(EntityType::Line(ours));
        assert!(host.write_record(handle, Tag::alignment("Main Road").record()));
        let mut ncs = Line::from_coords(0.0, 0.0, 0.0, 0.0, 20.0, 0.0);
        ncs.common.layer = "C-ROAD".into();
        host.add_entity(EntityType::Line(ncs));

        let path = export_drawing_lines(&mut host).unwrap();
        let lines = civil_engine::view::read_drawing_lines(&path).unwrap();
        assert_eq!(lines.len(), 1, "the tagged alignment is not background");
        assert_eq!(lines[0].layer.as_deref(), Some("C-ROAD"));
        assert_eq!(lines[0].points, [Point::new(0.0, 0.0), Point::new(20.0, 0.0)]);
        let _ = std::fs::remove_file(&path);
    }

    /// Bad typed arguments to the alignment commands: refused with a
    /// message, and no input panics the parser.
    #[test]
    fn bad_alignment_arguments_are_refused() {
        for a in ["TYPE=NOPE", "AT=1", "AT=NaN,1", "AT=inf:2", "AT=1e400,2", "X=1"] {
            assert!(align_table_args(a).is_err(), "align_table_args({a:?})");
        }
        assert!(align_table_args("Main TYPE=CURVE AT=10,20").is_ok());
        for a in ["S=nan", "S=inf", "S=1e400", "S=x", "R=abc"] {
            assert!(DefineArgs::parse(a).is_err(), "DefineArgs::parse({a:?})");
        }
        assert_eq!(DefineArgs::parse("Main S=100 R=50").unwrap().sta_start, 100.0);
        for a in ["0=nan", "100=nan", "100=inf", "100=0", "100=200", "100=-1"] {
            assert!(parse_speed_args(a).is_err(), "parse_speed_args({a:?})");
        }
        assert!(parse_speed_args("Main 1+000=80").is_ok());
        for a in ["", "0", "-1", "NaN", "inf", "1e400", "x"] {
            assert!(parse_maxoff(a).is_err(), "parse_maxoff({a:?})");
        }
        assert!(staoff_label_args("X=1").is_err());
        assert!(staoff_label_args("MAXOFF=0").is_err());
        assert!(staoff_label_args("MAXOFF=nan").is_err());
        assert!(staoff_label_args("Main MAXOFF=100 LIST").is_ok());
        for a in ["", " ", "=", "==", "#", "#zz", "\u{feff}", "é=1", "A=B=C", "--", "\u{0}"] {
            let _ = align_table_args(a);
            let _ = DefineArgs::parse(a);
            let _ = parse_speed_args(a);
            let _ = parse_maxoff(a);
            let _ = staoff_label_args(a);
        }
    }
}

#[cfg(test)]
mod take_back_tests {
    use super::*;

    /// D4: a click on the last PI's mark removes that PI (the host gives a
    /// plugin's prompt no "Undo" keyword), and the prompt says so.
    #[test]
    fn a_click_on_the_last_pi_takes_it_back() {
        let mut pk = PickPis { picks: Vec::new(), opts: "S=0".into() };
        assert_eq!(pk.prompt(), "RD_ALIGNLAYOUT  Pick PI 1:");
        for pt in [[0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [100.0, 80.0, 0.0]] {
            assert!(matches!(pk.on_point(pt), CommandStep::NeedPoint));
        }
        assert_eq!(pk.prompt(), "RD_ALIGNLAYOUT  Pick PI 4 (click the last mark again to remove it), Enter to finish:");
        // Two tangents, the rubber band, and a cross (two strokes) per PI.
        assert_eq!(pk.on_cursor_move([150.0, 150.0, 0.0]).len(), 3 + 6);
        assert!(matches!(pk.on_point([100.1, 79.9, 0.0]), CommandStep::NeedPoint));
        assert_eq!(pk.picks, [[0.0, 0.0], [100.0, 0.0]], "the third PI is gone");
        // A click near an earlier PI is a new PI, not a removal.
        assert!(matches!(pk.on_point([0.2, 0.2, 0.0]), CommandStep::NeedPoint));
        assert_eq!(pk.picks.len(), 3);
        match pk.on_enter() {
            CommandStep::Dispatch(line) => assert_eq!(line, "RD_ALIGNLAYOUT AT=0,0;100,0;0.2,0.2 S=0"),
            other => panic!("{other:?}"),
        }
    }
}
