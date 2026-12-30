//! `RD_LAYOUTALIGN`: a new alignment built from layout entities (W5 part 5,
//! Civil 3D's fixed / free / best-fit layout tools): drawn lines and arcs in
//! travel order, a free curve or spiral-curve-spiral between a pair, and
//! best-fit lines or arcs through points. The geometry is
//! `civil_engine::alignment::layout_entities`; this file reads the command
//! line (or the picks), orients the pieces, and saves and draws the result.

use super::*;
use civil_engine::alignment::data::Rotation;
use civil_engine::alignment::layout_entities::{
    alignment_from_chain, arc_entity, best_fit_arc, best_fit_line, fixed_line, free_curve, free_scs, ChainPiece, Entity, LayoutCurve, Scs,
};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use std::collections::HashMap;
use std::f64::consts::TAU;

const USAGE: &str = "RD_LAYOUTALIGN NAME=<new> [STA=<start>] #<line or arc> [JOIN=...] #<line or arc> ... \
                     (FITLINE=<pts> and FITARC=<CW|CCW>/<pts> for best fit; JOIN=NONE | CURVE:R[:CW|CCW] | SCS:R:Ls1:Ls2[:CW|CCW])";

/// How two neighbouring pieces are joined.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Join {
    /// They already meet (end to start); nothing is added.
    None,
    /// A free curve of `radius`; `turn` is chosen from the geometry when
    /// the line leaves it out and only one turn fits.
    Curve { radius: f64, turn: Option<Rotation> },
    /// A free spiral-curve-spiral.
    Scs { radius: f64, ls1: f64, ls2: f64, turn: Option<Rotation> },
}

/// A point of a best-fit: a coordinate pair or a project point number.
#[derive(Debug, Clone, PartialEq)]
enum FitPoint {
    At(f64, f64),
    Number(u32),
}

/// One piece of the chain as typed.
#[derive(Debug, Clone, PartialEq)]
enum Piece {
    /// A drawn LINE or ARC, by handle (hex).
    Drawn(String),
    Line(Vec<FitPoint>),
    Arc(Rotation, Vec<FitPoint>),
}

/// `RD_LAYOUTALIGN`'s arguments as the typed form reads them.
#[derive(Debug, Clone, PartialEq)]
struct LayoutArgs {
    name: String,
    sta: f64,
    pieces: Vec<Piece>,
    /// `joins[i]` joins `pieces[i]` to `pieces[i + 1]`.
    joins: Vec<Join>,
    /// The join before the first piece: every gap with none of its own.
    default_join: Join,
}

fn parse_turn(text: &str, what: &str) -> Result<Rotation, String> {
    match text.to_ascii_uppercase().as_str() {
        "CW" => Ok(Rotation::Cw),
        "CCW" => Ok(Rotation::Ccw),
        _ => Err(format!("{what}: the turn is CW or CCW, not '{text}'")),
    }
}

fn parse_len(text: &str, what: &str) -> Result<f64, String> {
    text.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0).ok_or_else(|| format!("{what}: '{text}' needs a number above 0"))
}

/// `JOIN=NONE`, `JOIN=CURVE:R[:CW|CCW]`, `JOIN=SCS:R:Ls1:Ls2[:CW|CCW]`.
fn parse_join(text: &str) -> Result<Join, String> {
    let parts: Vec<&str> = text.split(':').collect();
    let turn = |t: Option<&&str>| t.map(|t| parse_turn(t, "JOIN")).transpose();
    match (parts[0].to_ascii_uppercase().as_str(), parts.len()) {
        ("NONE", 1) => Ok(Join::None),
        ("CURVE", 2 | 3) => Ok(Join::Curve { radius: parse_len(parts[1], "JOIN=CURVE radius")?, turn: turn(parts.get(2))? }),
        ("SCS", 4 | 5) => Ok(Join::Scs {
            radius: parse_len(parts[1], "JOIN=SCS radius")?,
            ls1: parse_len(parts[2], "JOIN=SCS entry spiral length")?,
            ls2: parse_len(parts[3], "JOIN=SCS exit spiral length")?,
            turn: turn(parts.get(4))?,
        }),
        _ => Err(format!("JOIN={text}: write JOIN=NONE, JOIN=CURVE:R[:CW|CCW] or JOIN=SCS:R:Ls1:Ls2[:CW|CCW]")),
    }
}

/// A best-fit point list: `x,y` pairs and `P<number>` project points,
/// separated by `/`.
fn parse_fit_points(text: &str, what: &str) -> Result<Vec<FitPoint>, String> {
    let bad = |t: &str| format!("{what}: '{t}' is not a point (write x,y or P<number>)");
    text.split('/')
        .filter(|t| !t.is_empty())
        .map(|t| {
            if let Some(n) = t.strip_prefix(['P', 'p']) {
                return n.parse::<u32>().map(FitPoint::Number).map_err(|_| bad(t));
            }
            let (x, y) = t.split_once(',').ok_or_else(|| bad(t))?;
            match (x.parse::<f64>(), y.parse::<f64>()) {
                (Ok(x), Ok(y)) if x.is_finite() && y.is_finite() => Ok(FitPoint::At(x, y)),
                _ => Err(bad(t)),
            }
        })
        .collect()
}

/// `args` as `RD_LAYOUTALIGN` reads them, in order: the order of the pieces
/// is the travel order, and a `JOIN=` between two pieces is the join
/// between them.
fn layout_args(args: &str) -> Result<LayoutArgs, String> {
    let (mut name, mut sta) = (None, 0.0);
    let mut pieces: Vec<Piece> = Vec::new();
    let mut joins: Vec<Option<Join>> = Vec::new();
    let mut default_join = Join::None;
    let mut default_set = false;
    // A JOIN typed since the last piece.
    let mut pending: Option<Join> = None;
    for tok in args.split_whitespace() {
        if let Some(list) = tok.strip_prefix('#') {
            for h in list.split(',').filter(|h| !h.is_empty()) {
                if u64::from_str_radix(h, 16).is_err() {
                    return Err(format!("bad handle '#{h}'"));
                }
                add_piece(&mut pieces, &mut joins, &mut pending, Piece::Drawn(h.to_owned()));
            }
            continue;
        }
        let Some((k, v)) = tok.split_once('=') else {
            return Err(format!("'{tok}': {USAGE}"));
        };
        match k.to_ascii_uppercase().as_str() {
            "NAME" => name = Some(v.replace('_', " ").split_whitespace().collect::<Vec<_>>().join(" ")),
            "STA" => sta = v.parse::<f64>().ok().filter(|s| s.is_finite()).ok_or_else(|| format!("STA={v}: needs a number"))?,
            "JOIN" => {
                let j = parse_join(v)?;
                if pending.is_some() {
                    return Err("Two JOIN= in a row: a join sits between two pieces".into());
                }
                if pieces.is_empty() {
                    if default_set {
                        return Err("Two JOIN= before the first piece".into());
                    }
                    default_set = true;
                    default_join = j;
                } else {
                    pending = Some(j);
                }
            }
            "FITLINE" => {
                let pts = parse_fit_points(v, "FITLINE")?;
                add_piece(&mut pieces, &mut joins, &mut pending, Piece::Line(pts));
            }
            "FITARC" => {
                let (turn, rest) = v.split_once('/').ok_or("FITARC=<CW|CCW>/<points>: write the turn, a /, then the points")?;
                let pts = parse_fit_points(rest, "FITARC")?;
                add_piece(&mut pieces, &mut joins, &mut pending, Piece::Arc(parse_turn(turn, "FITARC")?, pts));
            }
            _ => return Err(format!("Unknown option '{k}' (NAME, STA, JOIN, FITLINE, FITARC)")),
        }
    }
    if pending.is_some() {
        return Err("A JOIN= after the last piece joins nothing; put it between two pieces".into());
    }
    let name = name.ok_or("Give the new alignment's name: NAME=<new> (spaces as _)")?;
    if name.trim().is_empty() {
        return Err("NAME= needs the new alignment's name".into());
    }
    // `joins` was filled as pieces arrived: one entry per piece after the first.
    let joins = joins.into_iter().map(|j| j.unwrap_or(default_join)).collect();
    Ok(LayoutArgs { name, sta, pieces, joins, default_join })
}

/// Push a piece; the join typed since the last piece (if any) sits before it.
fn add_piece(pieces: &mut Vec<Piece>, joins: &mut Vec<Option<Join>>, pending: &mut Option<Join>, piece: Piece) {
    if !pieces.is_empty() {
        joins.push(pending.take());
    }
    pieces.push(piece);
}

/// `RD_LAYOUTALIGN NAME=<new> [STA=0] #<h1> [JOIN=...] #<h2> ...`: a new
/// alignment from layout entities, in travel order.
///
/// * `#<handle>`: a drawn LINE or ARC (a plain drawing object, not
///   Civil-OCS's own). Each is turned to run the way the chain does: the
///   first so its end is the one nearest the second piece, the others so
///   their start is the one nearest the piece before. Handles may be joined
///   with commas (`#A1,B2,C3`).
/// * `FITLINE=x,y/x,y/...` and `FITARC=CW|CCW/x,y/...`: a best-fit line
///   (total least squares) or arc (geometric least squares, running from
///   the first point to the last in the given turn) through at least 2 / 3
///   points; `P<number>` names a project point. A fit is as fixed as a drawn
///   piece. The fit's deviation is reported.
/// * `JOIN=` between two pieces says how they join: `NONE` (they meet),
///   `CURVE:R[:CW|CCW]` (a free curve of radius R), `SCS:R:Ls1:Ls2[:CW|CCW]`
///   (a free spiral-curve-spiral). With the turn left out, the shorter of
///   the two curves is used (equal lengths are refused). A `JOIN=` before the first piece is the default for every
///   gap with none of its own.
///
/// Lines and arcs are trimmed to the curves beside them. The engine refuses
/// a gap over 1 mm and a tangent break over 0.002° at a join, naming it.
/// The alignment is saved to the project and drawn in one undo step; an
/// existing name is refused. With no pieces typed, pick the lines and arcs
/// one at a time in travel order, Enter to finish (every gap takes the
/// default `JOIN=`). Bare, it opens [`LayoutDialog`].
pub fn layout_align(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            host.start_interactive(crate::commands::polished(Box::new(LayoutDialog::from_project(&p))));
            return Ok(());
        }
        // `ASKJOINS …` is the picked pieces coming back from the bare dialog.
        if let Some(rest) = args.trim().strip_prefix("ASKJOINS ") {
            let a = layout_args(rest)?;
            let p = project::current(host)?;
            check_name_free(&p, &a.name)?;
            let (res, _) = resolve_pieces(host, &p, &a)?;
            host.start_interactive(crate::commands::polished(Box::new(JoinsDialog::new(rest, &a, res)?)));
            return Ok(());
        }
        let a = layout_args(args)?;
        let p = project::current(host)?;
        if a.pieces.is_empty() {
            check_name_free(&p, &a.name)?;
            host.start_interactive(crate::commands::polished(Box::new(PickLayout { line: args.trim().to_owned(), name: a.name, picked: 0 })));
            return Ok(());
        }
        run_layout(host, &p, &a)
    });
}

fn check_name_free(p: &Project, name: &str) -> Result<(), String> {
    if p.alignments().into_iter().filter_map(|d| d.name).any(|n| n.eq_ignore_ascii_case(name)) {
        return Err(format!("There is already an alignment named '{name}'."));
    }
    Ok(())
}

/// A piece with its entity, whether its direction is fixed, and what it
/// came from (for messages).
struct Resolved {
    entity: Entity,
    fixed: bool,
    what: String,
}

/// A drawn LINE or ARC as an entity, running as drawn.
fn drawn_entity(host: &mut dyn HostApi, hex: &str) -> Result<Resolved, String> {
    let h = u64::from_str_radix(hex, 16).map_err(|_| format!("bad handle '#{hex}'"))?;
    let e = host
        .entities_batch(&[Handle::from(h)])?
        .into_iter()
        .next()
        .flatten()
        .ok_or_else(|| format!("Object {h:X} is not in this drawing. Pick a line or an arc."))?;
    if let Some(tag) = draw::Tag::read(host, Handle::from(h)) {
        return Err(format!(
            "Object {h:X} is Civil-OCS's own drawing ({} '{}'), not a drawn line or arc; draw a new LINE or ARC.",
            tag.kind, tag.name
        ));
    }
    if !matches!(e, EntityType::Line(_) | EntityType::Arc(_)) {
        return Err(format!("Object {h:X} is {}, not a LINE or ARC. Chain polylines with RD_ALIGNDEFINE.", draw::entity_kind(&e)));
    }
    let seg = draw::entity_segments(&e).and_then(|v| v.into_iter().next()).ok_or_else(|| format!("Object {h:X} has no plan geometry."))?;
    let entity = segment_entity(seg.start, seg.end, seg.bulge).map_err(|m| format!("Object {h:X}: {m}"))?;
    Ok(Resolved { entity, fixed: false, what: format!("{} #{h:X}", if matches!(e, EntityType::Line(_)) { "line" } else { "arc" }) })
}

/// The line (bulge 0) or arc a segment draws, as a layout entity.
fn segment_entity(start: Point, end: Point, bulge: f64) -> Result<Entity, String> {
    if bulge.abs() < 1e-12 {
        return fixed_line(start, end).map_err(|e| e.0);
    }
    let theta = 4.0 * bulge.abs().atan();
    let chord = ((end.e - start.e).powi(2) + (end.n - start.n).powi(2)).sqrt();
    if chord < 1e-9 || theta >= TAU - 1e-9 {
        return Err("a full circle or a zero-length arc can't be a layout piece".into());
    }
    let radius = chord / (2.0 * (theta / 2.0).sin());
    // Left-hand normal of the chord (x = east, y = north); a CCW arc's
    // centre is on the left, a CW arc's on the right.
    let (dx, dy) = ((end.e - start.e) / chord, (end.n - start.n) / chord);
    let (lx, ly) = (-dy, dx);
    let off = radius * (theta / 2.0).cos() * if bulge > 0.0 { 1.0 } else { -1.0 };
    let center = Point::new((start.n + end.n) / 2.0 + ly * off, (start.e + end.e) / 2.0 + lx * off);
    let turn = if bulge > 0.0 { Rotation::Ccw } else { Rotation::Cw };
    arc_entity(center, radius, turn, start, end).map_err(|e| e.0)
}

/// The same entity travelled the other way.
fn reversed(e: Entity) -> Entity {
    match e {
        Entity::Line { p1, p2 } => Entity::Line { p1: p2, p2: p1 },
        Entity::Arc { center, radius, turn, start, end } => Entity::Arc {
            center,
            radius,
            turn: match turn {
                Rotation::Cw => Rotation::Ccw,
                Rotation::Ccw => Rotation::Cw,
            },
            start: end,
            end: start,
        },
    }
}

fn ends(e: &Entity) -> (Point, Point) {
    match *e {
        Entity::Line { p1, p2 } => (p1, p2),
        Entity::Arc { start, end, .. } => (start, end),
    }
}

fn dist(a: Point, b: Point) -> f64 {
    ((a.n - b.n).powi(2) + (a.e - b.e).powi(2)).sqrt()
}

/// Turn the drawn (not fixed) pieces to run along the chain: the first so
/// its end is the one nearest the second piece, each later one so its start
/// is the one nearest the end of the piece before.
fn orient(pieces: &mut [Resolved]) {
    if pieces.len() > 1 && !pieces[0].fixed {
        let (a0, a1) = ends(&pieces[0].entity);
        let (b0, b1) = ends(&pieces[1].entity);
        let near_end = dist(a1, b0).min(dist(a1, b1));
        let near_start = dist(a0, b0).min(dist(a0, b1));
        if near_start < near_end {
            pieces[0].entity = reversed(pieces[0].entity);
        }
    }
    for i in 1..pieces.len() {
        if pieces[i].fixed {
            continue;
        }
        let prev_end = ends(&pieces[i - 1].entity).1;
        let (s, e) = ends(&pieces[i].entity);
        if dist(prev_end, e) < dist(prev_end, s) {
            pieces[i].entity = reversed(pieces[i].entity);
        }
    }
}

fn fit_points(p: &Project, pts: &[FitPoint]) -> Result<Vec<Point>, String> {
    let mut store = None;
    pts.iter()
        .map(|q| match q {
            // The drawing's x is east, y north.
            FitPoint::At(x, y) => Ok(Point::new(*y, *x)),
            FitPoint::Number(n) => {
                if store.is_none() {
                    store = Some(p.points()?);
                }
                store.as_ref().and_then(|s| s.get(*n)).map(|c| c.point()).ok_or_else(|| format!("There is no point {n} in the project."))
            }
        })
        .collect()
}

/// The turn of a free curve or spiral-curve-spiral between two pieces: the
/// one typed, else the shorter of the two that can be built (the other goes
/// the long way round); equal lengths are ambiguous.
fn pick_turn<T>(
    typed: Option<Rotation>,
    length: impl Fn(&T) -> f64,
    build: impl Fn(Rotation) -> Result<T, civil_engine::Error>,
) -> Result<T, String> {
    if let Some(t) = typed {
        return build(t).map_err(|e| e.0);
    }
    match (build(Rotation::Ccw), build(Rotation::Cw)) {
        (Ok(a), Err(_)) => Ok(a),
        (Err(_), Ok(b)) => Ok(b),
        (Ok(a), Ok(b)) => {
            let (la, lb) = (length(&a), length(&b));
            if (la - lb).abs() <= 1e-6 * la.max(lb) {
                Err("both turns fit equally; add :CW or :CCW to say which".into())
            } else if la < lb {
                Ok(a)
            } else {
                Ok(b)
            }
        }
        (Err(a), Err(b)) => Err(format!("no curve fits (CCW: {}; CW: {})", a.0, b.0)),
    }
}

/// [`layout_align`]'s body: resolve the pieces, join them, build, save and
/// draw.
fn run_layout(host: &mut dyn HostApi, p: &Project, a: &LayoutArgs) -> Result<(), String> {
    check_name_free(p, &a.name)?;
    let (res, mut notes) = resolve_pieces(host, p, a)?;
    let (data, built, chain_notes) = build_layout(a, &res)?;
    notes.extend(chain_notes);
    save_and_draw(host, p, a, &data, &built, &notes)
}

/// Resolve every piece to an entity (drawn ones from the host, fitted ones
/// from their points), oriented to travel order, with the fit notes.
fn resolve_pieces(host: &mut dyn HostApi, p: &Project, a: &LayoutArgs) -> Result<(Vec<Resolved>, Vec<String>), String> {
    let mut res: Vec<Resolved> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    for (i, piece) in a.pieces.iter().enumerate() {
        let n = i + 1;
        match piece {
            Piece::Drawn(hex) => res.push(drawn_entity(host, hex).map_err(|e| format!("Piece {n}: {e}"))?),
            Piece::Line(pts) => {
                let f = best_fit_line(&fit_points(p, pts).map_err(|e| format!("Piece {n}: {e}"))?).map_err(|e| format!("Piece {n}: {}", e.0))?;
                notes.push(format!("  piece {n}: best-fit line, max deviation {:.3} m, RMS {:.3} m.", f.max_residual, f.rms));
                res.push(Resolved { entity: f.entity, fixed: true, what: "best-fit line".into() });
            }
            Piece::Arc(turn, pts) => {
                let f = best_fit_arc(&fit_points(p, pts).map_err(|e| format!("Piece {n}: {e}"))?, *turn)
                    .map_err(|e| format!("Piece {n}: {}", e.0))?;
                notes.push(format!("  piece {n}: best-fit arc, max deviation {:.3} m, RMS {:.3} m.", f.max_residual, f.rms));
                res.push(Resolved { entity: f.entity, fixed: true, what: "best-fit arc".into() });
            }
        }
    }
    orient(&mut res);
    Ok((res, notes))
}

/// Join the resolved pieces as `a.joins` says and build the alignment,
/// without touching the drawing or the project: every refusal comes from
/// here, so the dialog can run it before it dispatches.
fn build_layout(a: &LayoutArgs, res: &[Resolved]) -> Result<(AlignmentData, Alignment, Vec<String>), String> {
    let mut notes: Vec<String> = Vec::new();
    let mut chain: Vec<ChainPiece> = Vec::new();
    for (i, r) in res.iter().enumerate() {
        chain.push(r.entity.into());
        let Some(next) = res.get(i + 1) else { continue };
        let join = a.joins.get(i).copied().unwrap_or(a.default_join);
        let (e1, e2) = (&r.entity, &next.entity);
        let fail = |m: String| format!("Join {} ({} to {}): {m}.", i + 1, r.what, next.what);
        match join {
            Join::None => {}
            Join::Curve { radius, turn } => {
                let c = pick_turn(turn, |c: &LayoutCurve| c.length(), |t| free_curve(e1, e2, radius, t)).map_err(fail)?;
                notes.push(format!("  join {}: free curve R {radius} m, {:.3} m.", i + 1, c.length()));
                chain.push(c.into());
            }
            Join::Scs { radius, ls1, ls2, turn } => {
                let s = pick_turn(turn, |c: &Scs| c.length(), |t| free_scs(e1, e2, radius, ls1, ls2, t)).map_err(fail)?;
                notes.push(format!("  join {}: spiral-curve-spiral R {radius} m, Ls {ls1}/{ls2} m, {:.3} m.", i + 1, s.length()));
                chain.push(s.into());
            }
        }
    }

    let mut data = alignment_from_chain(&a.name, a.sta, &chain).map_err(|e| format!("Can't build '{}': {}.", a.name, e.0))?;
    data.desc = Some(format!("Layout of {}", plural(a.pieces.len(), "piece")));
    let built = Alignment::new(&data).map_err(|e| format!("Can't build '{}': {e}.", a.name))?;
    Ok((data, built, notes))
}

fn save_and_draw(host: &mut dyn HostApi, p: &Project, a: &LayoutArgs, data: &AlignmentData, built: &Alignment, notes: &[String]) -> Result<(), String> {
    p.save_alignment(data)?;
    host.push_undo(&undo_cmd("RD_LAYOUTALIGN"));
    draw_alignment(host, data)?;
    host.bump_geometry();
    host.set_dirty();

    for n in notes {
        host.push_output(n);
    }
    host.push_info(&format!(
        "Civil-OCS: layout alignment '{}': {}, {}, {:.3} m, {} to {}.",
        a.name,
        plural(a.pieces.len(), "piece"),
        plural(built.elements.len(), "element"),
        built.length,
        draw::format_station(built.sta_start, 2),
        draw::format_station(built.sta_end(), 2)
    ));
    Ok(())
}

/// The picks of a bare `RD_LAYOUTALIGN NAME=…`: lines and arcs one at a
/// time in travel order, Enter to finish. Dispatches the typed form.
struct PickLayout {
    /// The typed line so far (name, station, default join).
    line: String,
    name: String,
    picked: usize,
}

impl InteractiveCommand for PickLayout {
    fn prompt(&self) -> String {
        if self.picked == 0 {
            format!("RD_LAYOUTALIGN  {}: select the first line or arc:", self.name)
        } else {
            format!("RD_LAYOUTALIGN  {}: select the next line or arc in travel order ({} picked), Enter to finish:", self.name, self.picked)
        }
    }
    fn needs_object_pick(&self) -> bool {
        true
    }
    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        self.line.push_str(&format!(" #{:X}", u64::from(handle)));
        self.picked += 1;
        CommandStep::NeedPoint
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.picked == 0 {
            CommandStep::Cancel
        } else {
            CommandStep::Dispatch(format!("RD_LAYOUTALIGN {}", self.line))
        }
    }
}

/// One join as the dialogs ask for it: kind, radius, spiral lengths, turn.
#[derive(Debug, Clone, PartialEq, Default)]
struct JoinForm {
    /// 0: none, 1: free curve, 2: spiral-curve-spiral.
    kind: usize,
    r: String,
    ls1: String,
    ls2: String,
    /// 0: from the geometry, 1: CW, 2: CCW.
    turn: usize,
}

impl JoinForm {
    /// The form for a parsed join (the dialog's starting values).
    fn from_join(j: Join) -> Self {
        let turn = |t: Option<Rotation>| match t {
            None => 0,
            Some(Rotation::Cw) => 1,
            Some(Rotation::Ccw) => 2,
        };
        match j {
            Join::None => Self::default(),
            Join::Curve { radius, turn: t } => Self { kind: 1, r: radius.to_string(), turn: turn(t), ..Self::default() },
            Join::Scs { radius, ls1, ls2, turn: t } => {
                Self { kind: 2, r: radius.to_string(), ls1: ls1.to_string(), ls2: ls2.to_string(), turn: turn(t) }
            }
        }
    }

    /// The controls; `sfx` ends every id so several forms can share a dialog.
    fn controls(&self, d: DialogDef, sfx: &str) -> DialogDef {
        let text = |id: &str, label: &str, default: &str| DialogControl::Text { id: format!("{id}{sfx}"), label: label.into(), default: default.into() };
        d.with_control(DialogControl::Choice {
            id: format!("kind{sfx}"),
            label: "Join:".into(),
            options: vec!["None (they meet)".into(), "Free curve".into(), "Spiral-curve-spiral".into()],
            default_index: self.kind,
        })
        .with_control(text("r", "Radius R (m):", &self.r))
        .with_control(text("ls1", "Entry spiral length Ls1 (m), spiral only:", &self.ls1))
        .with_control(text("ls2", "Exit spiral length Ls2 (m), spiral only:", &self.ls2))
        .with_control(DialogControl::Choice {
            id: format!("turn{sfx}"),
            label: "Turn:".into(),
            options: vec!["From the geometry (shorter curve)".into(), "Clockwise".into(), "Counter-clockwise".into()],
            default_index: self.turn,
        })
    }

    /// The same controls on one row (labels short), for the many-pair dialog.
    fn row(&self, sfx: &str, caption: &str) -> DialogControl {
        let text = |id: &str, label: &str, default: &str| DialogControl::Text { id: format!("{id}{sfx}"), label: label.into(), default: default.into() };
        DialogControl::Row {
            controls: vec![
                DialogControl::InfoText { text: caption.into(), align_h: None },
                DialogControl::Choice {
                    id: format!("kind{sfx}"),
                    label: "Join".into(),
                    options: vec!["None".into(), "Curve".into(), "Spiral".into()],
                    default_index: self.kind,
                },
                text("r", "R", &self.r),
                text("ls1", "Ls1", &self.ls1),
                text("ls2", "Ls2", &self.ls2),
                DialogControl::Choice {
                    id: format!("turn{sfx}"),
                    label: "Turn".into(),
                    options: vec!["Auto".into(), "CW".into(), "CCW".into()],
                    default_index: self.turn,
                },
            ],
            align_h: None,
            align_v: None,
        }
    }

    /// Read the values; the join as the typed `JOIN=` token, checked by the
    /// typed form's own reader.
    fn take(&mut self, values: &HashMap<String, DialogValue>, sfx: &str) -> Result<String, String> {
        let text = |id: &str| match values.get(&format!("{id}{sfx}")) {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            Some(DialogValue::Number(v)) => v.to_string(),
            _ => String::new(),
        };
        let index = |id: &str, max: usize, old: usize| match values.get(&format!("{id}{sfx}")) {
            Some(DialogValue::Choice { index, .. }) if *index < max => *index,
            _ => old,
        };
        self.kind = index("kind", 3, self.kind);
        self.turn = index("turn", 3, self.turn);
        (self.r, self.ls1, self.ls2) = (text("r"), text("ls1"), text("ls2"));
        let turn = ["", ":CW", ":CCW"][self.turn];
        let token = match self.kind {
            0 => "NONE".to_owned(),
            1 => format!("CURVE:{}{turn}", self.r),
            _ => format!("SCS:{}:{}:{}{turn}", self.r, self.ls1, self.ls2),
        };
        parse_join(&token)?;
        Ok(token)
    }
}

/// Where [`LayoutDialog`] is.
#[derive(Debug, Clone, Copy, PartialEq)]
enum LayoutStage {
    Form,
    /// Taking the picks.
    Pick,
    Done,
}

/// The bare `RD_LAYOUTALIGN` dialog: name, start station and the default
/// join, with a tick to choose each pair's join. OK takes the picks here (a
/// Dispatch may not lead into a pick): lines and arcs in travel order,
/// Enter to finish. It then dispatches the typed form once, or, ticked with
/// two or more picked, `ASKJOINS <typed form>`, which opens
/// [`JoinsDialog`] (a Dispatch may lead into a dialog: the host calls
/// `modal_dialog` from `start_interactive`, and the Enter it feeds after the
/// line lands on that dialog's `on_enter`, which ignores it). A refusal of
/// the values reopens the form with them kept. Cancel changes nothing.
struct LayoutDialog {
    project: Project,
    name: String,
    sta: String,
    ask: bool,
    join: JoinForm,
    error: Option<String>,
    stage: LayoutStage,
    /// The typed line so far.
    line: String,
    picked: usize,
}

impl LayoutDialog {
    fn from_project(p: &Project) -> Self {
        let existing: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
        let name = (1..).map(|i| format!("Layout {i}")).find(|n| !existing.iter().any(|e| e.eq_ignore_ascii_case(n))).unwrap_or_default();
        Self {
            project: Project { name: p.name.clone(), dir: p.dir.clone() },
            name,
            sta: "0".into(),
            ask: false,
            join: JoinForm::default(),
            error: None,
            stage: LayoutStage::Form,
            line: String::new(),
            picked: 0,
        }
    }

    fn form(&self) -> DialogDef {
        let mut d = DialogDef::new("New Alignment: From a Chain of Lines and Arcs").width(480.0);
        if let Some(e) = &self.error {
            // In the dialog's words (hunt 4: `JOIN=CURVE radius: '' needs a
            // number` named the typed join).
            let e = super::common::plain_refusal(e, &[("JOIN=CURVE", "Free curve"), ("JOIN=SCS", "Spiral-curve-spiral"), ("NAME", "New alignment name"), ("STA", "Start station")]);
            d = d.with_control(DialogControl::InfoText { text: format!("Not created: {e}"), align_h: None });
        }
        let d = d
            .with_control(DialogControl::InfoText {
                text: "Chains the lines and arcs you pick next, in travel order, into a new alignment. The join below is \
                       used between every pair; tick the box to see and change each pair's join after the picks (it \
                       starts from this one). Lines and arcs are trimmed back to the curves beside them; a gap or a \
                       tangent break is refused."
                    .into(),
                align_h: None,
            })
            .with_control(DialogControl::Text { id: "name".into(), label: "New alignment name:".into(), default: self.name.clone() })
            .with_control(DialogControl::Text { id: "sta".into(), label: "Start station (m):".into(), default: self.sta.clone() })
            .with_control(DialogControl::Checkbox { id: "ask".into(), label: "Choose each pair's join after the picks".into(), default: self.ask });
        self.join.controls(d, "").submit_label("Pick Lines and Arcs")
    }

    /// Read the form: the typed line's start (name, station, default join).
    fn take(&mut self, values: &HashMap<String, DialogValue>) -> Result<String, String> {
        let text = |id: &str| match values.get(id) {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            _ => String::new(),
        };
        self.name = text("name");
        self.sta = text("sta");
        if let Some(DialogValue::Bool(b)) = values.get("ask") {
            self.ask = *b;
        }
        let token = self.join.take(values, "");
        if self.name.is_empty() {
            return Err("give the new alignment a name".into());
        }
        let name_token = carried_token(&self.name)
            .filter(|t| t.replace('_', " ") == self.name)
            .ok_or_else(|| format!("'{}': the typed line can't carry this name (single spaces between words; no =, # or _)", self.name))?;
        check_name_free(&self.project, &self.name)?;
        let sta = self.sta.parse::<f64>().ok().filter(|s| s.is_finite()).ok_or_else(|| format!("STA={}: needs a number", self.sta))?;
        let token = token?;
        let mut words = format!("NAME={name_token} STA={sta}");
        // Before the first piece, the join is every pair's default (and, with
        // the tick, what the per-pair dialog starts from).
        if token != "NONE" {
            words += &format!(" JOIN={token}");
        }
        // The typed line must read back the same.
        let read = layout_args(&words)?;
        if read.name != self.name || read.sta != sta {
            return Err("The typed line would read the values differently.".into());
        }
        Ok(words)
    }
}

impl InteractiveCommand for LayoutDialog {
    fn prompt(&self) -> String {
        match self.stage {
            LayoutStage::Form => match &self.error {
                Some(e) => format!("RD_LAYOUTALIGN  {e}. Fix the values:"),
                None => "RD_LAYOUTALIGN  Alignment from layout entities:".into(),
            },
            LayoutStage::Pick if self.picked == 0 => format!("RD_LAYOUTALIGN  {}: select the first line or arc:", self.name),
            LayoutStage::Pick => format!(
                "RD_LAYOUTALIGN  {}: select the next line or arc in travel order ({} picked), Enter to finish:",
                self.name, self.picked
            ),
            LayoutStage::Done => String::new(),
        }
    }

    fn needs_object_pick(&self) -> bool {
        self.stage == LayoutStage::Pick
    }

    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        if self.stage == LayoutStage::Pick {
            self.picked += 1;
            self.line.push_str(&format!(" #{:X}", u64::from(handle)));
        }
        CommandStep::NeedPoint
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    /// Enter keeps the form open, finishes (or, with nothing picked,
    /// cancels) at the pick.
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            LayoutStage::Form => CommandStep::NeedPoint,
            LayoutStage::Pick if self.picked == 0 => CommandStep::Cancel,
            LayoutStage::Pick => {
                self.stage = LayoutStage::Done;
                let ask = if self.ask && self.picked >= 2 { "ASKJOINS " } else { "" };
                CommandStep::Dispatch(format!("RD_LAYOUTALIGN {ask}{}", self.line.trim()))
            }
            LayoutStage::Done => CommandStep::Done,
        }
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == LayoutStage::Form).then(|| self.form())
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = LayoutStage::Done;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) => {
                self.error = None;
                self.line = line;
                self.stage = LayoutStage::Pick;
                CommandStep::NeedPoint
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// Most pairs the joins dialog takes (the host dialog does not scroll).
const MAX_ASK_PAIRS: usize = 8;

/// `RD_LAYOUTALIGN ASKJOINS NAME=… STA=… [JOIN=…] #a #b …`: one dialog with
/// a join for every pair of the picked pieces, each starting from the
/// default `JOIN=`. OK dispatches the typed form with each pair's own
/// `JOIN=`; a bad value reopens it with the error and keeps what was typed;
/// Cancel changes nothing. Its `on_enter` ignores the Enter the host feeds
/// after the dispatched line.
struct JoinsDialog {
    name: String,
    /// The pieces, resolved and oriented before the dialog opens.
    res: Vec<Resolved>,
    /// `NAME=… STA=…` as typed.
    head: String,
    handles: Vec<String>,
    forms: Vec<JoinForm>,
    error: Option<String>,
    closed: bool,
}

impl JoinsDialog {
    /// `res` is `a`'s pieces from [`resolve_pieces`].
    fn new(rest: &str, a: &LayoutArgs, res: Vec<Resolved>) -> Result<Self, String> {
        let handles: Vec<String> = a
            .pieces
            .iter()
            .map(|p| match p {
                Piece::Drawn(h) => Ok(h.clone()),
                _ => Err("ASKJOINS takes picked lines and arcs only".to_owned()),
            })
            .collect::<Result<_, _>>()?;
        if handles.len() < 2 {
            return Err("ASKJOINS needs at least two pieces".into());
        }
        if handles.len() - 1 > MAX_ASK_PAIRS {
            return Err(format!(
                "{} pieces is too many for the joins dialog (at most {} pairs). Type the joins instead: RD_LAYOUTALIGN NAME=… JOIN=… #a JOIN=… #b …",
                handles.len(),
                MAX_ASK_PAIRS
            ));
        }
        let head = rest.split_whitespace().filter(|t| t.to_ascii_uppercase().starts_with("NAME=") || t.to_ascii_uppercase().starts_with("STA=")).collect::<Vec<_>>().join(" ");
        Ok(Self { name: a.name.clone(), res, head, forms: a.joins.iter().map(|j| JoinForm::from_join(*j)).collect(), handles, error: None, closed: false })
    }

    fn form(&self) -> DialogDef {
        let mut d = DialogDef::new(format!("Joins for '{}'", self.name)).width(1180.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not accepted: {e}"), align_h: None });
        }
        d = d.with_control(DialogControl::InfoText {
            text: "Choose how each piece joins the next, in travel order. Every pair starts from the join you chose before the picks."
                .into(),
            align_h: None,
        });
        for (i, f) in self.forms.iter().enumerate() {
            d = d.with_control(f.row(&format!("_{i}"), &format!("{} to {}", i + 1, i + 2)));
        }
        d.submit_label("Create")
    }
}

impl InteractiveCommand for JoinsDialog {
    fn prompt(&self) -> String {
        if self.closed {
            String::new()
        } else {
            format!("RD_LAYOUTALIGN '{}'  Choose the joins:", self.name)
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.closed {
            CommandStep::Done
        } else {
            CommandStep::NeedPoint
        }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| self.form())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.closed = true;
            return CommandStep::Done;
        };
        // Read every form first so a bad pair does not lose later typed values.
        let mut tokens = Vec::new();
        let mut first_err: Option<String> = None;
        for (i, f) in self.forms.iter_mut().enumerate() {
            match f.take(&values, &format!("_{i}")) {
                Ok(t) => tokens.push(t),
                Err(e) => {
                    first_err.get_or_insert(format!("pair {} to {}: {e}", i + 1, i + 2));
                }
            }
        }
        if first_err.is_some() {
            self.error = first_err;
            return CommandStep::NeedPoint;
        }
        let mut line = format!("{} #{}", self.head, self.handles[0]);
        for (t, h) in tokens.iter().zip(&self.handles[1..]) {
            line += &format!(" JOIN={t} #{h}");
        }
        // Everything that can refuse, before the dialog closes.
        if let Err(e) = layout_args(&line).and_then(|a| build_layout(&a, &self.res).map(|_| ())) {
            self.error = Some(e);
            return CommandStep::NeedPoint;
        }
        self.error = None;
        self.closed = true;
        CommandStep::Dispatch(format!("RD_LAYOUTALIGN {line}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocs_plugin_api::host::codec::entities::{Arc, Line, LwPolyline, LwVertex};
    use ocs_plugin_api::host::codec::types::{Vector2, Vector3};
    use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};
    use std::collections::HashMap;
    use std::f64::consts::FRAC_PI_2;

    struct TestHost {
        doc: Document,
        layers: Vec<String>,
        records: HashMap<u64, ExtendedDataRecord>,
        output: Vec<String>,
        undos: Vec<String>,
    }

    impl TestHost {
        fn new() -> Self {
            Self { doc: Document::new(), layers: Vec::new(), records: Default::default(), output: Vec::new(), undos: Vec::new() }
        }
        fn line(&mut self, x1: f64, y1: f64, x2: f64, y2: f64) -> String {
            let h = self.doc.add_entity(EntityType::Line(Line::from_coords(x1, y1, 0.0, x2, y2, 0.0))).expect("add");
            format!("#{:X}", u64::from(h))
        }
    }

    impl HostApi for TestHost {
        fn tab_index(&self) -> usize {
            0
        }
        fn document(&self) -> &Document {
            &self.doc
        }
        fn document_mut(&mut self) -> &mut Document {
            &mut self.doc
        }
        fn add_entity(&mut self, entity: EntityType) -> Handle {
            crate::fake_xdata::add_entity(&mut self.doc, &mut self.records, entity)
        }
        fn add_layer(&mut self, config: LayerConfig) -> Option<Handle> {
            self.layers.push(config.name);
            None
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
        fn entities_batch(&self, handles: &[Handle]) -> Result<Vec<Option<EntityType>>, String> {
            Ok(handles.iter().map(|h| self.doc.get_entity(*h).cloned()).collect())
        }
        fn push_undo(&mut self, label: &str) {
            self.undos.push(label.into());
        }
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
    }

    fn run(host: &mut TestHost, p: &Project, line: &str) -> Result<(), String> {
        run_layout(host, p, &layout_args(line)?)
    }

    fn built(p: &Project, name: &str) -> Alignment {
        Alignment::new(&p.alignment(name).expect("saved")).expect("builds")
    }

    #[test]
    fn two_lines_with_a_free_curve_orient_themselves_and_save() {
        use crate::project::tests::temp_project;
        let p = temp_project("layoutalign-curve");
        let mut host = TestHost::new();
        // East along y = 0 to the PI (150, 0); the second is drawn from its
        // far end back to the PI, against the way the chain runs.
        let a = host.line(0.0, 0.0, 150.0, 0.0);
        let b = host.line(150.0, 200.0, 150.0, 0.0);
        run(&mut host, &p, &format!("NAME=Lay {a} JOIN=CURVE:50 {b}")).unwrap();
        let al = built(&p, "Lay");
        assert_eq!(al.elements.len(), 3);
        let want = 100.0 + 50.0 * FRAC_PI_2 + 150.0;
        assert!((al.length - want).abs() < 1e-6, "{} vs {want}", al.length);
        assert_eq!(host.undos, vec!["New Alignment: From a Chain of Lines and Arcs"]);
        assert!(host.output.iter().any(|m| m.contains("layout alignment 'Lay'")), "{:?}", host.output);
        // The command reads the project back the same way after a reopen.
        assert_eq!(p.alignment("Lay").unwrap().name.as_deref(), Some("Lay"));
    }

    #[test]
    fn an_arc_is_read_with_its_turn_and_a_none_join_checks_the_meeting() {
        use crate::project::tests::temp_project;
        let p = temp_project("layoutalign-arc");
        let mut host = TestHost::new();
        let a = host.line(0.0, 0.0, 100.0, 0.0);
        // Quarter arc, centre (100, 100), from (100, 0) to (200, 100): CCW.
        let mut arc = Arc::new();
        (arc.center, arc.radius, arc.start_angle, arc.end_angle) = (Vector3::new(100.0, 100.0, 0.0), 100.0, 3.0 * FRAC_PI_2, 0.0);
        let h = format!("#{:X}", u64::from(host.doc.add_entity(EntityType::Arc(arc)).unwrap()));
        run(&mut host, &p, &format!("NAME=Arc STA=1000 {a} {h}")).unwrap();
        let al = built(&p, "Arc");
        assert!((al.sta_start - 1000.0).abs() < 1e-9);
        assert!((al.length - (100.0 + 100.0 * FRAC_PI_2)).abs() < 1e-6, "{}", al.length);
        let Element::Curve(c) = &al.elements[1] else { panic!("{:?}", al.elements[1]) };
        assert!((c.radius - 100.0).abs() < 1e-9);

        // A gap is refused, naming the join, and saves nothing.
        let far = host.line(500.0, 0.0, 600.0, 0.0);
        let e = run(&mut host, &p, &format!("NAME=Gap {a} {far}")).unwrap_err();
        assert!(e.contains("Gap") && e.contains("gap between piece 1"), "{e}");
        assert!(p.alignment("Gap").is_err());
    }

    #[test]
    fn a_spiral_curve_spiral_and_a_default_join() {
        use crate::project::tests::temp_project;
        let p = temp_project("layoutalign-scs");
        let mut host = TestHost::new();
        let a = host.line(0.0, 0.0, 300.0, 0.0);
        let b = host.line(300.0, 0.0, 300.0, 300.0);
        run(&mut host, &p, &format!("NAME=S JOIN=SCS:100:40:40 {a} {b}")).unwrap();
        assert_eq!(built(&p, "S").elements.len(), 5, "line, spiral, curve, spiral, line");
        // A JOIN before the first piece is every gap's default; an own JOIN wins.
        let c = host.line(300.0, 300.0, 0.0, 300.0);
        let d = host.line(0.0, 300.0, 0.0, 0.0);
        run(&mut host, &p, &format!("NAME=D JOIN=CURVE:30:CCW {a} {b} JOIN=NONE {c}")).unwrap_err();
        run(&mut host, &p, &format!("NAME=D JOIN=CURVE:30 {a} {b} {c} {d}")).unwrap();
        assert_eq!(built(&p, "D").elements.len(), 7, "four lines and three curves");
    }

    #[test]
    fn best_fit_pieces_run_through_points_and_project_points() {
        use crate::project::tests::temp_project;
        let p = temp_project("layoutalign-fit");
        let mut host = TestHost::new();
        // Points along y = 0 (x east), then along x = 100 going north; the lines meet at the PI (100, 0).
        run(&mut host, &p, "NAME=F FITLINE=0,0/50,0.01/100,0 JOIN=CURVE:20 FITLINE=100,0/100.01,50/100,100/100,150").unwrap();
        assert_eq!(built(&p, "F").elements.len(), 3);
        assert!(host.output.iter().any(|m| m.contains("piece 1: best-fit line")), "{:?}", host.output);

        // A best-fit arc needs its turn and at least three points.
        let e = layout_args("NAME=A FITARC=0,0/10,5/20,0").unwrap_err();
        assert!(e.contains("FITARC"), "{e}");
        let e = run(&mut host, &p, "NAME=A FITARC=CCW/0,0/10,5").unwrap_err();
        assert!(e.contains("Piece 1"), "{e}");
        let e = run(&mut host, &p, "NAME=A FITLINE=P7/P8").unwrap_err();
        assert!(e.contains("no point 7"), "{e}");
    }

    #[test]
    fn refusals_change_nothing() {
        use crate::project::tests::temp_project;
        let p = temp_project("layoutalign-refuse");
        let mut host = TestHost::new();
        let a = host.line(0.0, 0.0, 100.0, 0.0);
        let b = host.line(100.0, 0.0, 100.0, 100.0);
        run(&mut host, &p, &format!("NAME=One {a} JOIN=CURVE:20 {b}")).unwrap();
        let undos = host.undos.len();
        // The name is taken (any case).
        let e = run(&mut host, &p, &format!("NAME=one {a} JOIN=CURVE:20 {b}")).unwrap_err();
        assert!(e.contains("already an alignment named 'one'"), "{e}");
        // A radius too big for the lines is the engine's refusal, shown with the join.
        let e = run(&mut host, &p, &format!("NAME=Big {a} JOIN=CURVE:5000:CCW {b}")).unwrap_err();
        assert!(e.contains("no length"), "{e}");
        // A polyline is not a layout entity.
        let mut pl = LwPolyline::new();
        pl.add_vertex(LwVertex::with_bulge(Vector2::new(0.0, 0.0), 0.0));
        pl.add_vertex(LwVertex::with_bulge(Vector2::new(50.0, 0.0), 0.0));
        let h = host.doc.add_entity(EntityType::LwPolyline(pl)).unwrap();
        let e = run(&mut host, &p, &format!("NAME=P {a} #{:X}", u64::from(h))).unwrap_err();
        assert!(e.contains("Piece 2") && e.contains("LINE or ARC"), "{e}");
        // A missing handle.
        let e = run(&mut host, &p, &format!("NAME=M {a} #FFFF")).unwrap_err();
        assert!(e.contains("not in this drawing"), "{e}");
        assert_eq!(host.undos.len(), undos, "no undo step for a refusal");
        assert_eq!(p.alignments().len(), 1);
    }

    #[test]
    fn a_blank_or_padded_name_is_refused_or_trimmed() {
        for bad in ["NAME=_ #A", "NAME=__ #A", "NAME= #A"] {
            assert!(layout_args(bad).is_err(), "{bad}");
        }
        assert_eq!(layout_args("NAME=_X__Y_ #A").unwrap().name, "X Y");
    }

    #[test]
    fn the_line_is_read_in_order() {
        let a = layout_args("NAME=X_Y STA=12.5 #A,B JOIN=SCS:100:30:40:CW #C").unwrap();
        assert_eq!(a.name, "X Y");
        assert_eq!(a.sta, 12.5);
        assert_eq!(a.pieces.len(), 3);
        assert_eq!(a.joins, vec![Join::Scs { radius: 100.0, ls1: 30.0, ls2: 40.0, turn: Some(Rotation::Cw) }, Join::None].into_iter().rev().collect::<Vec<_>>());
        for bad in [
            "#A", "NAME=X #A JOIN=CURVE:5", "NAME=X JOIN=CURVE:5 JOIN=NONE #A", "NAME=X JOIN=CURVE:0 #A #B",
            "NAME=X JOIN=SCS:5:1 #A #B", "NAME=X JOIN=CURVE:5:UP #A #B", "NAME=X STA=x #A", "NAME=X #ZZ", "NAME=X BOGUS=1 #A",
            "NAME=X #A #B JOIN=CURVE:5",
        ] {
            assert!(layout_args(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn picks_collect_in_order_and_dispatch_on_enter() {
        let mut pick = PickLayout { line: "NAME=Q JOIN=CURVE:40".into(), name: "Q".into(), picked: 0 };
        assert!(matches!(pick.on_enter(), CommandStep::Cancel), "nothing picked");
        assert!(pick.needs_object_pick());
        assert!(matches!(pick.on_object_pick(Handle::from(0x1Au64), [0.0; 3]), CommandStep::NeedPoint));
        assert!(matches!(pick.on_object_pick(Handle::from(0x2Bu64), [0.0; 3]), CommandStep::NeedPoint));
        assert!(pick.prompt().contains("2 picked"));
        let CommandStep::Dispatch(line) = pick.on_enter() else { panic!() };
        assert_eq!(line, "RD_LAYOUTALIGN NAME=Q JOIN=CURVE:40 #1A #2B");
        assert_eq!(layout_args(line.trim_start_matches("RD_LAYOUTALIGN ")).unwrap().pieces.len(), 2);
    }

    fn submitted(pairs: &[(&str, DialogValue)]) -> DialogResponse {
        DialogResponse::Submitted(pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect())
    }
    fn txt(s: &str) -> DialogValue {
        DialogValue::Text(s.into())
    }
    fn choice(i: usize) -> DialogValue {
        DialogValue::Choice { index: i, text: String::new() }
    }

    #[test]
    fn the_dialog_keeps_values_on_a_refusal_and_dispatches_the_default_join_once() {
        use crate::project::tests::temp_project;
        let p = temp_project("layoutalign-dialog");
        let mut host = TestHost::new();
        let a = host.line(0.0, 0.0, 150.0, 0.0);
        let b = host.line(150.0, 0.0, 150.0, 200.0);
        run(&mut host, &p, &format!("NAME=Taken {a} {b}")).unwrap_err();
        run(&mut host, &p, &format!("NAME=Taken {a} JOIN=CURVE:20 {b}")).unwrap();
        let mut d = LayoutDialog::from_project(&p);
        assert!(d.modal_dialog().is_some() && !d.needs_object_pick());
        // A taken name and a curve with no radius are refused; the values stay.
        let form = |name: &str, r: &str, kind: usize| {
            submitted(&[("name", txt(name)), ("sta", txt("500")), ("ask", DialogValue::Bool(false)), ("kind", choice(kind)), ("r", txt(r)), ("ls1", txt("")), ("ls2", txt("")), ("turn", choice(0))])
        };
        assert!(matches!(d.on_dialog_response(form("taken", "30", 1)), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("already an alignment"), "{:?}", d.error);
        assert_eq!(d.stage, LayoutStage::Form);
        assert!(matches!(d.on_dialog_response(form("Dlg One", "", 1)), CommandStep::NeedPoint));
        assert!(d.error.is_some() && d.name == "Dlg One" && d.sta == "500", "{:?}", d.error);
        assert!(matches!(d.on_dialog_response(form("Dlg One", "30", 1)), CommandStep::NeedPoint));
        assert_eq!(d.stage, LayoutStage::Pick);
        assert!(d.needs_object_pick() && d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Cancel), "nothing picked");
        d.on_object_pick(Handle::from(0xAu64), [0.0; 3]);
        d.on_object_pick(Handle::from(0xBu64), [0.0; 3]);
        let CommandStep::Dispatch(line) = d.on_enter() else { panic!() };
        assert_eq!(line, "RD_LAYOUTALIGN NAME=Dlg_One STA=500 JOIN=CURVE:30 #A #B");
        assert!(layout_args(line.trim_start_matches("RD_LAYOUTALIGN ")).is_ok());
    }

    #[test]
    fn a_ticked_dialog_dispatches_askjoins_and_one_dialog_asks_every_pair() {
        use crate::project::tests::temp_project;
        let p = temp_project("layoutalign-gaps");
        let mut d = LayoutDialog::from_project(&p);
        let r = submitted(&[("name", txt("G")), ("sta", txt("0")), ("ask", DialogValue::Bool(true)), ("kind", choice(1)), ("r", txt("50")), ("ls1", txt("")), ("ls2", txt("")), ("turn", choice(0))]);
        d.on_dialog_response(r);
        assert_eq!(d.stage, LayoutStage::Pick);
        for h in 1..=3u64 {
            assert!(matches!(d.on_object_pick(Handle::from(h), [0.0; 3]), CommandStep::NeedPoint));
            assert!(d.modal_dialog().is_none(), "no dialog between picks");
        }
        let CommandStep::Dispatch(line) = d.on_enter() else { panic!() };
        assert_eq!(line, "RD_LAYOUTALIGN ASKJOINS NAME=G STA=0 JOIN=CURVE:50 #1 #2 #3");
        assert!(d.modal_dialog().is_none(), "the host asks again after a Dispatch: no reopening");

        // The dispatched line starts JoinsDialog, every pair from the default.
        assert!(line.trim_start_matches("RD_LAYOUTALIGN ASKJOINS ").ends_with("#1 #2 #3"));
        // Three drawn lines turning left twice, so the pieces resolve for real.
        let mut host = TestHost::new();
        let (h1, h2, h3) = (host.line(0.0, 0.0, 300.0, 0.0), host.line(300.0, 0.0, 300.0, 300.0), host.line(300.0, 300.0, 0.0, 300.0));
        let rest = format!("NAME=G STA=0 JOIN=CURVE:50 {h1} {h2} {h3}");
        let rest = rest.as_str();
        let a = layout_args(rest).unwrap();
        let (res, _) = resolve_pieces(&mut host, &p, &a).unwrap();
        let mut j = JoinsDialog::new(rest, &a, res).unwrap();
        assert_eq!(j.forms.len(), 2);
        assert!(j.forms.iter().all(|f| f.kind == 1 && f.r == "50"));
        assert!(j.modal_dialog().is_some());
        // Enter, which the host feeds after the line, changes nothing.
        assert!(matches!(j.on_enter(), CommandStep::NeedPoint));
        assert!(j.modal_dialog().is_some());
        let pair = |v: &mut Vec<(String, DialogValue)>, i: usize, kind: usize, r: &str, l1: &str, l2: &str, turn: usize| {
            v.push((format!("kind_{i}"), choice(kind)));
            v.push((format!("r_{i}"), txt(r)));
            v.push((format!("ls1_{i}"), txt(l1)));
            v.push((format!("ls2_{i}"), txt(l2)));
            v.push((format!("turn_{i}"), choice(turn)));
        };
        let resp = |v: &Vec<(String, DialogValue)>| DialogResponse::Submitted(v.iter().cloned().collect());
        // A bad value in the second pair reopens with the error, values kept.
        let mut v = Vec::new();
        pair(&mut v, 0, 2, "100", "30", "40", 2);
        pair(&mut v, 1, 2, "100", "30", "", 0);
        assert!(matches!(j.on_dialog_response(resp(&v)), CommandStep::NeedPoint));
        assert!(j.error.as_deref().unwrap().contains("pair 2 to 3"));
        assert!(!j.closed && j.modal_dialog().is_some());
        assert_eq!(j.forms[0].ls2, "40");
        // A bad FIRST pair still keeps what was typed in the later pairs.
        let mut v = Vec::new();
        pair(&mut v, 0, 2, "100", "30", "", 0);
        pair(&mut v, 1, 1, "77", "", "", 2);
        assert!(matches!(j.on_dialog_response(resp(&v)), CommandStep::NeedPoint));
        assert!(j.error.as_deref().unwrap().contains("pair 1 to 2"));
        assert_eq!((j.forms[1].r.as_str(), j.forms[1].turn), ("77", 2));
        // A curve that does not fit is refused before anything dispatches, values kept.
        let mut v = Vec::new();
        pair(&mut v, 0, 1, "5000", "", "", 0);
        pair(&mut v, 1, 1, "50", "", "", 0);
        assert!(matches!(j.on_dialog_response(resp(&v)), CommandStep::NeedPoint));
        assert!(j.error.as_deref().unwrap().contains("leave it no length"), "{:?}", j.error);
        assert!(!j.closed && j.forms[0].r == "5000");
        // Good values dispatch the typed form with each pair's join.
        let mut v = Vec::new();
        pair(&mut v, 0, 2, "100", "30", "40", 2);
        pair(&mut v, 1, 1, "50", "", "", 0);
        let CommandStep::Dispatch(line) = j.on_dialog_response(resp(&v)) else { panic!() };
        assert_eq!(line, format!("RD_LAYOUTALIGN NAME=G STA=0 {h1} JOIN=SCS:100:30:40:CCW {h2} JOIN=CURVE:50 {h3}"));
        let a = layout_args(line.trim_start_matches("RD_LAYOUTALIGN ")).unwrap();
        assert_eq!(a.joins[0], Join::Scs { radius: 100.0, ls1: 30.0, ls2: 40.0, turn: Some(Rotation::Ccw) });
        assert_eq!(a.joins[1], Join::Curve { radius: 50.0, turn: None });
        assert!(j.modal_dialog().is_none(), "closed after the dispatch");
        // Cancel ends it with nothing dispatched.
        let a = layout_args(rest).unwrap();
        let (res, _) = resolve_pieces(&mut host, &p, &a).unwrap();
        let mut c = JoinsDialog::new(rest, &a, res).unwrap();
        assert!(matches!(c.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(c.modal_dialog().is_none());
        // Only picked pieces, and at least two.
        let a = layout_args("NAME=G FITLINE=0,0/1,1 FITLINE=2,2/3,3").unwrap();
        assert!(JoinsDialog::new("NAME=G", &a, Vec::new()).is_err());
        // Too many pieces: refused with a pointer to the typed form.
        let many: String = (0..=MAX_ASK_PAIRS + 1).map(|_| host.line(0.0, 0.0, 1.0, 0.0)).collect::<Vec<_>>().join(" ");
        let a = layout_args(&format!("NAME=G {many}")).unwrap();
        let e = JoinsDialog::new("NAME=G", &a, Vec::new()).err().unwrap();
        assert!(e.contains("JOIN="), "{e}");
        // Cancelling the first dialog ends the command.
        let mut c = LayoutDialog::from_project(&p);
        assert!(matches!(c.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
    }
}
