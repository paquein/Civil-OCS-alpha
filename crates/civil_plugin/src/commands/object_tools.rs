//! `RD_MOVE`, `RD_ERASE` and `RD_OFFSET`: Move, Erase and Offset on a Civil
//! object as a whole, acting on the project rather than on its entities.
//!
//! A Civil object is drawn from the project folder, so OCS's own Move or
//! Erase only changes entities the next redraw puts back. These commands
//! take the object a picked entity belongs to (by its `CIVIL` tag; a point
//! by matching its marker and labels to the project's points), change the
//! project, and redraw at once.
//!
//! Each command is one interactive: the object pick, the points and the
//! yes/no question, then a single typed line dispatched at the end. The
//! host can't open a plugin dialog after a pick and a dispatched line can't
//! lead into another prompt, so the question is a command-line prompt
//! (Enter is Yes, Esc is No) and the interactive must know what was picked
//! without a host call: it carries the drawing's tags, read when the
//! command starts. With whole-object selection on (`RD_SELECTOBJECT`), an
//! object already selected is used and nothing is read or picked.
//!
//! A typed line never prompts: where a question would be asked it must end
//! in `YES`.

use super::*;
use crate::objsel::{self, ObjectKey, Shape};
use std::collections::HashMap;

/// What a picked entity is a piece of.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CivilObject {
    Alignment(String),
    ProfileView(String),
    /// A profile's own line in a profile view.
    Profile { view: String, alignment: String, profile: String },
    SampleLines { alignment: String, group: String },
    SectionViews { alignment: String, group: String },
    /// The superelevation view of an alignment.
    SuperView(String),
    Point(u32),
    Surface(String),
    Corridor(String),
    /// Any other tagged drawing (a table, a legend, a quick profile…).
    Other(Tag),
}

impl CivilObject {
    fn describe(&self) -> String {
        match self {
            Self::Alignment(n) => format!("alignment '{n}'"),
            Self::ProfileView(n) => format!("profile view '{n}'"),
            Self::Profile { view, profile, alignment } => format!("profile '{profile}' of '{alignment}' (in view '{view}')"),
            Self::SampleLines { alignment, group } => format!("sample lines '{group}' of '{alignment}'"),
            Self::SectionViews { alignment, group } => format!("section views of '{alignment}/{group}'"),
            Self::SuperView(a) => format!("superelevation view of '{a}'"),
            Self::Point(n) => format!("point {n}"),
            Self::Surface(n) => format!("surface '{n}'"),
            Self::Corridor(n) => format!("corridor '{n}'"),
            Self::Other(t) => format!("{} '{}'", t.kind, t.name),
        }
    }
}

/// The stored profile views, undrawable ones included: a rewrite of the
/// file must not drop a view only because it cannot be drawn.
fn stored_profile_views(p: &Project) -> Vec<crate::pview::ProfileView> {
    civil_engine::damaged::read_or_default(&p.dir.join("profileviews.json"))
}

fn stored_section_views(p: &Project) -> Vec<crate::sview::SectionViews> {
    civil_engine::damaged::read_or_default(&p.dir.join("sectionviews.json"))
}

/// The (alignment, group) a `SAMP` or `SVIEW` tag names as
/// `alignment/group`, as the project stores them. Either name may hold a
/// `/`, so the project's own groups decide where the name splits.
pub(super) fn tagged_group(p: &Project, name: &str) -> Option<(String, String)> {
    for a in p.alignments().into_iter().filter_map(|a| a.name) {
        for g in p.sample_groups(&a) {
            if format!("{a}/{}", g.name).eq_ignore_ascii_case(name) {
                return Some((a, g.name));
            }
        }
    }
    None
}

/// The Civil object behind a tag. `shape` is the picked entity's, for a
/// point. An object the project no longer holds is an error naming it.
pub(crate) fn object_of(p: &Project, tag: &Tag, shape: Option<&Shape>) -> Result<CivilObject, String> {
    let gone = |what: &str| format!("The {what} is drawn here but is not in project '{}'.", p.name);
    Ok(match tag.kind.as_str() {
        "ALIGN" => {
            let data = p.alignment_stored(&tag.name).map_err(|_| gone(&format!("alignment '{}'", tag.name)))?;
            CivilObject::Alignment(data.name.unwrap_or_else(|| tag.name.clone()))
        }
        "PVIEW" => {
            let view = stored_profile_views(p).into_iter().find(|v| v.name.eq_ignore_ascii_case(&tag.name)).ok_or_else(|| gone(&format!("profile view '{}'", tag.name)))?;
            CivilObject::ProfileView(view.name)
        }
        "PROFILE" => {
            let owner = tag.owner.as_deref().ok_or("That profile line was drawn before lines named their view; redraw the view (RD_PROFILEVIEW) first.")?;
            let view = stored_profile_views(p).into_iter().find(|v| v.name.eq_ignore_ascii_case(owner)).ok_or_else(|| gone(&format!("profile view '{owner}'")))?;
            let profile = p.profiles(&view.alignment).into_iter().find(|q| q.name.eq_ignore_ascii_case(&tag.name)).ok_or_else(|| gone(&format!("profile '{}'", tag.name)))?;
            CivilObject::Profile { view: view.name, alignment: view.alignment, profile: profile.name }
        }
        "SAMP" => {
            let (alignment, group) = tagged_group(p, &tag.name).ok_or_else(|| gone(&format!("sample line group '{}'", tag.name)))?;
            CivilObject::SampleLines { alignment, group }
        }
        "SVIEW" => {
            let (alignment, group) = tagged_group(p, &tag.name).ok_or_else(|| gone(&format!("sample line group '{}'", tag.name)))?;
            CivilObject::SectionViews { alignment, group }
        }
        "SUPERVIEW" => CivilObject::SuperView(tag.name.clone()),
        objsel::POINTS_KIND => {
            let number = shape.and_then(|s| objsel::point_of_shape(p, s)).map(|(n, _)| n);
            CivilObject::Point(number.ok_or("That marker or label does not match the project's points as they are now; draw them again with RD_POINTDRAW first.")?)
        }
        "SURF" => CivilObject::Surface(p.surface_stored(&tag.name).map_err(|_| gone(&format!("surface '{}'", tag.name)))?.name),
        "CORR" => {
            let c = p.corridors().into_iter().find(|c| c.name.eq_ignore_ascii_case(&tag.name)).ok_or_else(|| gone(&format!("corridor '{}'", tag.name)))?;
            CivilObject::Corridor(c.name)
        }
        _ => CivilObject::Other(tag.clone()),
    })
}

/// The object a drawn entity belongs to (the typed forms' `#<handle>`).
fn object_at(host: &dyn HostApi, p: &Project, handle: Handle) -> Result<CivilObject, String> {
    let tag = Tag::picked(host, handle).ok_or("That is not an object drawn by Civil-OCS.")?;
    let shape = if tag.kind == objsel::POINTS_KIND {
        host.entities_batch(&[handle]).ok().and_then(|mut v| v.pop().flatten()).as_ref().and_then(Shape::of)
    } else {
        None
    };
    object_of(p, &tag, shape.as_ref())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    Move,
    Erase,
    Offset,
}

impl Op {
    fn command(self) -> &'static str {
        match self {
            Self::Move => "RD_MOVE",
            Self::Erase => "RD_ERASE",
            Self::Offset => "RD_OFFSET",
        }
    }
}

fn list(items: &[String]) -> String {
    items.join(", ")
}

/// The yes/no question `op` asks about `obj` (`None`: it asks nothing), or
/// why it can't be done at all. Everything a delete takes with it is named
/// in the question.
pub(crate) fn question(p: &Project, op: Op, obj: &CivilObject) -> Result<Option<String>, String> {
    use CivilObject as O;
    let what = obj.describe();
    match op {
        Op::Move => match obj {
            O::ProfileView(_) | O::Profile { .. } | O::SectionViews { .. } | O::SuperView(_) => Ok(None),
            O::Point(n) => {
                let store = p.points()?;
                if store.is_locked(*n) {
                    return Err(format!("Point {n} is locked (RD_POINTLOCK)."));
                }
                Ok(Some(format!("Move point {n}? Its coordinates change in the project.")))
            }
            O::Alignment(name) => {
                let data = p.alignment(name)?;
                if let Some(link) = &data.offset_of {
                    return Err(format!("'{name}' follows '{}' as its offset: move '{}', or change the offset.", link.parent, link.parent));
                }
                let users = alignment_users(p, name);
                let with = if users.is_empty() { String::new() } else { format!(" These follow it or are rebuilt on it: {}.", list(&users)) };
                Ok(Some(format!("Move alignment '{name}'? All its geometry moves in the project.{with}")))
            }
            O::SampleLines { .. } => Err("Sample lines follow their alignment; change them with RD_SAMPLELINES.".into()),
            O::Surface(_) | O::Corridor(_) => Err(format!("The {what} is built from its data and can't be moved.")),
            O::Other(_) => Err(format!("RD_MOVE can't move {what}.")),
        },
        Op::Erase => match obj {
            O::Alignment(name) => {
                let deps = p.core().alignment_dependents(name);
                if !deps.corridors.is_empty() {
                    return Err(format!("Alignment '{name}' is used by {} {}; delete {} first (RD_CORRDELETE).", one_or(deps.corridors.len(), "corridor", "corridors"), list(&deps.corridors), one_or(deps.corridors.len(), "it", "those")));
                }
                let users = deps.summary();
                let with = if users.is_empty() { String::new() } else { format!(" With it go: {}.", list(&users)) };
                Ok(Some(format!("Delete alignment '{name}' from the project?{with}")))
            }
            O::ProfileView(name) => Ok(Some(format!("Delete profile view '{name}'? Its profiles stay in the project."))),
            O::Profile { alignment, profile, .. } => {
                let deps = p.core().profile_dependents(alignment, profile);
                if !deps.corridors.is_empty() {
                    return Err(format!("Profile '{profile}' is used by {} {}; change {} first.", one_or(deps.corridors.len(), "corridor", "corridors"), list(&deps.corridors), one_or(deps.corridors.len(), "it", "those")));
                }
                let users = deps.summary();
                let with = if users.is_empty() { String::new() } else { format!(" It is used by: {}.", list(&users)) };
                Ok(Some(format!("Delete profile '{profile}' of '{alignment}' from the project?{with}")))
            }
            O::SampleLines { alignment, group } => {
                let views = stored_section_views(p).iter().any(|v| v.alignment.eq_ignore_ascii_case(alignment) && v.group.eq_ignore_ascii_case(group));
                Ok(Some(format!("Delete sample line group '{group}' of '{alignment}' from the project?{}", if views { " Its section views go with it." } else { "" })))
            }
            O::SectionViews { alignment, group } => Ok(Some(format!("Delete the section views of '{alignment}/{group}'? The sample lines stay."))),
            O::SuperView(a) => Ok(Some(format!("Delete the superelevation view of '{a}'? The superelevation itself stays."))),
            O::Point(n) => {
                if p.points()?.is_locked(*n) {
                    return Err(format!("Point {n} is locked (RD_POINTLOCK)."));
                }
                Ok(Some(format!("Delete point {n} from the project?")))
            }
            O::Surface(name) => {
                let deps = p.core().surface_dependents(name);
                if deps.is_blocked() {
                    return Err(format!("Surface '{name}' is used by {}; change those first.", list(&deps.blockers())));
                }
                Ok(Some(format!("Delete surface '{name}' from the project?")))
            }
            O::Corridor(name) => {
                let deps = p.core().corridor_dependents(name);
                if deps.is_blocked() {
                    return Err(format!("Corridor '{name}' is used by {}; delete those first.", list(&deps.blockers())));
                }
                Ok(Some(format!("Delete corridor '{name}' from the project?")))
            }
            O::Other(t) => Err(format!("RD_ERASE can't delete {what} yet; use the command that drew it ({} tag).", t.kind)),
        },
        Op::Offset => match obj {
            O::Alignment(_) | O::Profile { .. } => Ok(None),
            O::ProfileView(_) => Err("Pick a profile's own line in the view, not the grid.".into()),
            _ => Err(format!("RD_OFFSET makes an offset of an alignment or of a profile, not of the {what}.")),
        },
    }
}

/// `<x>:<y>` (drawing coordinates), the form a pick is carried in.
fn colon_point(k: &str, v: &str) -> Result<[f64; 2], String> {
    let bad = || format!("{k}={v}: write {k}=<x>:<y>");
    let (x, y) = v.split_once([':', ',']).ok_or_else(bad)?;
    let num = |t: &str| t.trim().parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(bad);
    Ok([num(x)?, num(y)?])
}

fn colon_token(k: &str, pt: [f64; 3]) -> String {
    format!("{k}={}:{}", pt[0], pt[1])
}

fn handle_of(hex: &str) -> Result<Handle, String> {
    u64::from_str_radix(hex, 16).map(Handle::from).map_err(|_| format!("bad handle '{hex}'"))
}

// --- The interactive ---

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Pick,
    /// Move: the base point. Offset of a profile chosen without a pick: a
    /// point on its line.
    Base,
    /// Move: the destination. Offset: the point the new object goes through.
    Dest,
    Confirm,
}

/// One drawn entity as the command start read it.
type Piece = (Tag, Option<Shape>);

struct ObjectTool {
    op: Op,
    project: Project,
    /// Handle → its tag (and shape, for a point): what a pick resolves from.
    catalog: HashMap<u64, Piece>,
    stage: Stage,
    target: Option<(Handle, CivilObject)>,
    question: Option<String>,
    base: Option<[f64; 3]>,
    dest: Option<[f64; 3]>,
    /// Why the last pick was not taken; shown in the prompt.
    note: Option<String>,
}

impl ObjectTool {
    fn new(op: Op, project: Project, catalog: HashMap<u64, Piece>) -> Self {
        Self { op, project, catalog, stage: Stage::Pick, target: None, question: None, base: None, dest: None, note: None }
    }

    /// Take `obj` as the target and move to the stage after the pick.
    /// `at` is the pick point, when it was picked.
    fn take(&mut self, handle: Handle, obj: CivilObject, at: Option<[f64; 3]>) -> Result<(), String> {
        self.question = question(&self.project, self.op, &obj)?;
        self.stage = match (self.op, &obj) {
            (Op::Erase, _) => Stage::Confirm,
            (Op::Move, _) => Stage::Base,
            // An alignment's offset needs only the through point; a
            // profile's is measured from a point on its line.
            (Op::Offset, CivilObject::Profile { .. }) if at.is_none() => Stage::Base,
            (Op::Offset, _) => {
                self.base = at;
                Stage::Dest
            }
        };
        self.target = Some((handle, obj));
        self.note = None;
        Ok(())
    }

    fn what(&self) -> String {
        self.target.as_ref().map(|(_, o)| o.describe()).unwrap_or_default()
    }

    /// The typed line that does it.
    fn line(&self) -> String {
        let Some((handle, _)) = &self.target else { return String::new() };
        let h = format!("#{:X}", u64::from(*handle));
        let from = self.base.map(|b| colon_token("FROM", b)).unwrap_or_default();
        match self.op {
            Op::Erase => line(&["RD_ERASE", &h, "YES"]),
            Op::Move => line(&["RD_MOVE", &h, &from, &self.dest.map(|d| colon_token("TO", d)).unwrap_or_default(), "YES"]),
            Op::Offset => line(&["RD_OFFSET", &h, &from, &self.dest.map(|d| colon_token("AT", d)).unwrap_or_default()]),
        }
    }
}

impl InteractiveCommand for ObjectTool {
    fn prompt(&self) -> String {
        let cmd = self.op.command();
        match self.stage {
            Stage::Pick => {
                let note = self.note.as_deref().map(|n| format!("{n} ")).unwrap_or_default();
                let what = if self.op == Op::Offset { "an alignment or a profile line" } else { "a Civil object" };
                format!("{cmd}  {note}Select {what}:")
            }
            Stage::Base if self.op == Op::Offset => format!("{cmd}  {}: pick a point on its line:", self.what()),
            Stage::Base => format!("{cmd}  {}: pick the base point:", self.what()),
            Stage::Dest if self.op == Op::Offset => format!("{cmd}  {}: pick a point the new one goes through:", self.what()),
            Stage::Dest => format!("{cmd}  {}: pick the destination:", self.what()),
            Stage::Confirm => format!("{cmd}  {} Enter = Yes, Esc = No:", self.question.as_deref().unwrap_or_default()),
        }
    }
    fn needs_object_pick(&self) -> bool {
        self.stage == Stage::Pick
    }
    fn on_object_pick(&mut self, handle: Handle, pt: [f64; 3]) -> CommandStep {
        if self.stage != Stage::Pick {
            return self.on_point(pt);
        }
        let resolved = match self.catalog.get(&u64::from(handle)) {
            Some((tag, shape)) => object_of(&self.project, tag, shape.as_ref()),
            None => Err("That is not an object drawn by Civil-OCS.".into()),
        };
        if let Err(e) = resolved.and_then(|obj| self.take(handle, obj, Some(pt))) {
            self.note = Some(e);
        }
        CommandStep::NeedPoint
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.stage {
            // A click on nothing, or a click while the question is open.
            Stage::Pick | Stage::Confirm => CommandStep::NeedPoint,
            Stage::Base => {
                self.base = Some(pt);
                self.stage = Stage::Dest;
                CommandStep::NeedPoint
            }
            Stage::Dest => {
                self.dest = Some(pt);
                if self.question.is_some() {
                    self.stage = Stage::Confirm;
                    CommandStep::NeedPoint
                } else {
                    CommandStep::Dispatch(self.line())
                }
            }
        }
    }
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            Stage::Confirm => CommandStep::Dispatch(self.line()),
            _ => CommandStep::Cancel,
        }
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        match (self.stage, self.base) {
            (Stage::Dest, Some(base)) => vec![PreviewWire::line(base, pt, None)],
            _ => Vec::new(),
        }
    }
}

/// Every `CIVIL`-tagged entity of the drawing, by handle, with a point
/// entity's shape: what the interactive resolves a pick from. One host
/// request per page, sized as [`draw::tagged_on_layers`] sizes its pages; a
/// host that can't answer the query is read entity by entity.
fn catalog(host: &mut dyn HostApi) -> HashMap<u64, Piece> {
    let piece = |e: &EntityType| {
        let tag = e.common().extended_data.get_record(draw::XDATA_APP).and_then(Tag::from_record)?;
        let shape = if tag.kind == objsel::POINTS_KIND { Shape::of(e) } else { None };
        Some((tag, shape))
    };
    let mut out = HashMap::new();
    let mut offset = 0u64;
    let (mut limit, mut biggest) = (draw::next_page_limit(0, 0), 0usize);
    loop {
        let query = serde_json::json!({ "xdata_app": draw::XDATA_APP, "offset": offset, "limit": limit });
        let Ok(page) = host.query_entities(&query.to_string()) else { break };
        biggest = objsel::biggest_entity(&page.entities, biggest);
        limit = draw::next_page_limit(biggest, limit);
        for e in &page.entities {
            if let Some(p) = piece(e) {
                out.insert(u64::from(e.common().handle), p);
            }
        }
        match page.next_offset {
            Some(next) if next > offset && !page.entities.is_empty() => offset = next,
            _ => return out,
        }
    }
    // The slow way (a mock, an older host).
    let mut handles = Vec::new();
    host.document_reader().for_each_entity(&mut |e| handles.push(e.handle));
    for h in handles {
        let Some(tag) = Tag::read(host, h) else { continue };
        let shape = if tag.kind == objsel::POINTS_KIND {
            host.entities_batch(&[h]).ok().and_then(|mut v| v.pop().flatten()).as_ref().and_then(Shape::of)
        } else {
            None
        };
        out.insert(u64::from(h), (tag, shape));
    }
    out
}

/// How many selected entities are read to see what the selection is: all
/// of a selection up to this size, and this many spread evenly over a
/// larger one (a drawn surface is tens of thousands of lines, and each read
/// is a host request).
const SELECTION_SAMPLE: usize = 512;

/// The handles of `selection` that are read: see [`SELECTION_SAMPLE`]. The
/// first and the last are always among them.
fn sampled(selection: &[Handle]) -> Vec<Handle> {
    let n = selection.len();
    if n <= SELECTION_SAMPLE {
        return selection.to_vec();
    }
    (0..SELECTION_SAMPLE).map(|k| selection[k * (n - 1) / (SELECTION_SAMPLE - 1)]).collect()
}

/// The one Civil object the current selection is, if it is exactly that:
/// every entity read from it (see [`sampled`]) is a piece of the same
/// object. A mixed selection, or one with a plain entity, is none.
fn selected_object(host: &dyn HostApi, p: &Project) -> Option<(Handle, CivilObject)> {
    let selection = host.selection();
    let first = *selection.first()?;
    let mut found: Option<CivilObject> = None;
    let mut key: Option<ObjectKey> = None;
    for h in sampled(&selection) {
        let tag = Tag::read(host, h)?;
        match ObjectKey::of(&tag) {
            Some(k) => {
                if key.as_ref().is_some_and(|seen| *seen != k) || (key.is_none() && found.is_some()) {
                    return None;
                }
                if key.is_none() {
                    found = Some(object_of(p, &tag, None).ok()?);
                    key = Some(k);
                }
            }
            None => {
                // A point: every piece must be the same point's.
                let obj = object_at(host, p, h).ok()?;
                if key.is_some() || found.as_ref().is_some_and(|seen| *seen != obj) {
                    return None;
                }
                found = Some(obj);
            }
        }
    }
    found.map(|obj| (first, obj))
}

/// The `RD_` command that takes over the host's `MOVE`, `ERASE` or `OFFSET`
/// while whole-object selection is on: only when the command has no
/// arguments and the selection is exactly one Civil object (for `OFFSET`,
/// one that can be offset). Anything else stays the host's.
pub fn object_verb(host: &mut dyn HostApi, verb: &str) -> Option<&'static str> {
    let op = match verb.trim_start_matches(['_', '.']) {
        "MOVE" => Op::Move,
        "ERASE" => Op::Erase,
        "OFFSET" => Op::Offset,
        _ => return None,
    };
    let p = project::current(host).ok()?;
    let (_, obj) = selected_object(host, &p)?;
    if op == Op::Offset && !matches!(obj, CivilObject::Alignment(_) | CivilObject::Profile { .. }) {
        return None;
    }
    Some(op.command())
}

/// The bare command: the selected object if the selection is one, else a
/// pick; then the points and the question.
fn start(host: &mut dyn HostApi, op: Op) -> Result<(), String> {
    let p = project::current(host)?;
    let tool = match selected_object(host, &p) {
        Some((handle, obj)) => {
            let mut tool = ObjectTool::new(op, p, HashMap::new());
            tool.take(handle, obj, None)?;
            tool
        }
        None => ObjectTool::new(op, p, catalog(host)),
    };
    host.start_interactive(crate::commands::polished(Box::new(tool)));
    Ok(())
}

/// Whether the rest of a typed line says `YES`, and the rest without it.
fn split_yes(rest: &str) -> (bool, String) {
    let words: Vec<&str> = rest.split_whitespace().collect();
    let yes = words.iter().any(|w| w.eq_ignore_ascii_case("YES"));
    (yes, words.into_iter().filter(|w| !w.eq_ignore_ascii_case("YES")).collect::<Vec<_>>().join(" "))
}

/// Refuse a typed line that would need the question and does not say `YES`.
fn confirmed(p: &Project, op: Op, obj: &CivilObject, yes: bool) -> Result<(), String> {
    match question(p, op, obj)? {
        Some(q) if !yes => Err(format!("{q} Add YES to the line to confirm.")),
        _ => Ok(()),
    }
}

// --- RD_MOVE ---

const MOVE_USAGE: &str = "Usage: RD_MOVE (pick the object, the base point and the destination), or RD_MOVE #<handle> FROM=<x>:<y> TO=<x>:<y> [YES].";

/// `RD_MOVE [#<handle> FROM=<x>:<y> TO=<x>:<y> [YES]]`: move a Civil object
/// in the project and redraw it. A profile, section or superelevation view
/// moves its corner; a point its coordinates; an alignment all its
/// geometry, with its offsets, labels, views and sample lines redrawn. A
/// point and an alignment ask first.
pub fn object_move(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            return start(host, Op::Move);
        }
        let (opts, hex, rest) = split_args(args);
        let (yes, rest) = split_yes(&rest);
        let (mut from, mut to) = (None, None);
        for (k, v) in &opts {
            match k.as_str() {
                "FROM" => from = Some(colon_point(k, v)?),
                "TO" => to = Some(colon_point(k, v)?),
                _ => return Err(format!("Unknown option '{k}' (FROM, TO). {MOVE_USAGE}")),
            }
        }
        let (Some(hex), Some(from), Some(to), true) = (hex, from, to, rest.is_empty()) else { return Err(MOVE_USAGE.into()) };
        let p = project::current(host)?;
        let obj = object_at(host, &p, handle_of(&hex)?)?;
        confirmed(&p, Op::Move, &obj, yes)?;
        let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
        if dx == 0.0 && dy == 0.0 {
            return Err("The base point and the destination are the same: nothing moved.".into());
        }
        host.begin_undo_group(&undo_cmd("RD_MOVE"));
        let done = move_object(host, &p, &obj, dx, dy);
        host.end_undo_group();
        done?;
        host.bump_geometry();
        host.set_dirty();
        Ok(())
    });
}

fn move_object(host: &mut dyn HostApi, p: &Project, obj: &CivilObject, dx: f64, dy: f64) -> Result<(), String> {
    let by = format!("by {dx:+.3}, {dy:+.3}");
    match obj {
        CivilObject::ProfileView(name) | CivilObject::Profile { view: name, .. } => {
            let mut views = stored_profile_views(p);
            let v = views.iter_mut().find(|v| v.name.eq_ignore_ascii_case(name)).ok_or_else(|| format!("No profile view named '{name}'"))?;
            v.origin = [v.origin[0] + dx, v.origin[1] + dy];
            let v = v.clone();
            if !v.drawable() {
                return Err(format!("Profile view '{name}' can't be drawn as it is stored; nothing moved."));
            }
            p.save_profile_views(&views)?;
            host.push_undo(&undo_cmd("RD_MOVE"));
            super::profile::draw_profile_view(host, p, &v)?;
            host.push_info(&format!("Civil-OCS: moved profile view '{}' {by}; its corner is now {:.3}, {:.3}.", v.name, v.origin[0], v.origin[1]));
        }
        CivilObject::SectionViews { alignment, group } => {
            let mut views = stored_section_views(p);
            let v = views
                .iter_mut()
                .find(|v| v.alignment.eq_ignore_ascii_case(alignment) && v.group.eq_ignore_ascii_case(group))
                .ok_or_else(|| format!("'{alignment}/{group}' has no section views"))?;
            v.origin = [v.origin[0] + dx, v.origin[1] + dy];
            let origin = v.origin;
            let a = load(host, alignment)?;
            let g = p.sample_groups(alignment).into_iter().find(|g| g.name.eq_ignore_ascii_case(group)).ok_or_else(|| format!("No sample line group '{group}' on '{alignment}'"))?;
            // Through the version history: the views' place is project
            // data, so the drawing's undo alone would not take it back.
            let core = p.core();
            civil_engine::history::apply_files(&core, &[p.dir.join("sectionviews.json")], &format!("Move section views of {alignment}/{group}"), || p.save_section_views(&views))?;
            host.push_undo(&undo_cmd("RD_MOVE"));
            draw_group(host, p, &a, &g)?;
            host.push_info(&say_the_buttons(&format!(
                "Civil-OCS: moved the section views of '{alignment}/{group}' {by}; their corner is now {:.3}, {:.3}. Saved (RD_RESTORE LAST takes it back).",
                origin[0], origin[1]
            )));
        }
        CivilObject::SuperView(alignment) => {
            let mut place = p
                .super_views()
                .into_iter()
                .find(|v| v.alignment.eq_ignore_ascii_case(alignment))
                .ok_or_else(|| format!("The superelevation view of '{alignment}' was drawn before its place was saved; run RD_SUPERVIEW again."))?;
            place.origin = [place.origin[0] + dx, place.origin[1] + dy];
            p.save_super_view(&place)?;
            host.push_undo(&undo_cmd("RD_MOVE"));
            let (_, skipped) = redraw_drawn_super_views(host, p);
            if let Some(why) = skipped.iter().find(|s| s.to_lowercase().contains(&format!("'{}'", alignment.to_lowercase()))) {
                return Err(format!("The view's new place is saved, but it was not redrawn: {why}."));
            }
            host.push_info(&format!("Civil-OCS: moved the superelevation view of '{alignment}' {by}; its corner is now {:.3}, {:.3}.", place.origin[0], place.origin[1]));
        }
        CivilObject::Point(n) => super::points::run_point_move(host, p, &format!("{n} DN={dy} DE={dx}"))?,
        CivilObject::Alignment(name) => move_alignment(host, p, name, dx, dy)?,
        // `question` refused the rest before this.
        other => return Err(format!("RD_MOVE can't move the {}.", other.describe())),
    }
    Ok(())
}

/// Translate an alignment: through the version history, as the other
/// alignment edits are (existing-ground profiles are re-sampled, corridors
/// marked), then its drawing, its offsets and their dependents, and the
/// profile views drawn here.
fn move_alignment(host: &mut dyn HostApi, p: &Project, name: &str, dx: f64, dy: f64) -> Result<(), String> {
    let data = p.alignment(name)?;
    let name = data.name.clone().unwrap_or_else(|| name.to_owned());
    let new = build::translate(&data, Point::new(dy, dx));
    let b = Alignment::new(&new).map_err(|e| e.to_string())?;
    // Station/offset labels are stored as plan points: they go with it.
    let labels: Vec<[f64; 2]> = p.staoff_labels(&name).into_iter().map(|l| [l[0] + dy, l[1] + dx]).collect();
    let recorded = civil_engine::history::apply_drawn(&p.core(), &name, &new, "Move alignment")?;
    if !labels.is_empty() {
        p.save_staoff_labels(&name, &labels)?;
    }
    report_resampled(host, &recorded.applied);
    warn_design_profiles_kept(host, &recorded.applied.review, "moving the alignment does not change its elevations");
    // A table left from before would put it back on the next Redraw.
    let table = p.pi_table_path(&name);
    if table.exists() {
        match build::to_pi_table_with_stations(&b) {
            Ok(pis) => pitable::write(&table, &pis)?,
            Err(_) => civil_engine::history::remove_file(&table).map_err(|e| format!("Cannot remove {}: {e}", table.display()))?,
        }
    }
    host.push_undo(&undo_cmd("RD_MOVE"));
    draw_alignment(host, &new)?;
    update_offsets(host, p, &name);
    super::profile::redraw_drawn_views(host, p, &recorded.save.alignments);
    host.push_info(&format!("Civil-OCS: moved alignment '{name}' by {dx:+.3}, {dy:+.3}; it starts at {:.3}, {:.3}.", b.start.e, b.start.n));
    Ok(())
}

// --- RD_ERASE ---

const ERASE_USAGE: &str = "Usage: RD_ERASE (pick the object, then Enter to confirm), or RD_ERASE #<handle> YES.";

/// `RD_ERASE [#<handle> YES]`: delete a Civil object and its data from the
/// project, and its entities from the drawing. It always asks first, naming
/// what goes with the object. Deleted files are kept in the project's
/// `deleted` folders, as the object's own delete command keeps them.
pub fn object_erase(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            return start(host, Op::Erase);
        }
        let (opts, hex, rest) = split_args(args);
        let (yes, rest) = split_yes(&rest);
        let (Some(hex), true, true) = (hex, opts.is_empty(), rest.is_empty()) else { return Err(ERASE_USAGE.into()) };
        let p = project::current(host)?;
        let obj = object_at(host, &p, handle_of(&hex)?)?;
        confirmed(&p, Op::Erase, &obj, yes)?;
        host.begin_undo_group(&undo_cmd("RD_ERASE"));
        let done = erase_object(host, &p, &obj);
        host.end_undo_group();
        host.bump_geometry();
        host.set_dirty();
        done
    });
}

/// Move a sample line group's file to `samplelines/<alignment>/deleted/`.
fn bin_sample_group(p: &Project, alignment: &str, group: &str) -> Result<std::path::PathBuf, String> {
    let core = p.core();
    let path = core.sample_group_path(alignment, group);
    let bin = core.sample_dir(alignment).join("deleted");
    std::fs::create_dir_all(&bin).map_err(|e| format!("Cannot create {}: {e}", bin.display()))?;
    if path.exists() {
        let to = bin.join(path.file_name().unwrap_or_default());
        civil_engine::history::rename(&path, &to).map_err(|e| format!("Cannot move {}: {e}", path.display()))?;
    }
    Ok(bin)
}

/// Remove the section view layouts `gone` picks from the project and their
/// entities from the drawing.
fn drop_section_views(host: &mut dyn HostApi, p: &Project, gone: impl Fn(&crate::sview::SectionViews) -> bool) -> Result<usize, String> {
    let views = stored_section_views(p);
    let (out, keep): (Vec<_>, Vec<_>) = views.into_iter().partition(|v| gone(v));
    if out.is_empty() {
        return Ok(0);
    }
    p.save_section_views(&keep)?;
    for v in &out {
        draw::erase_tagged(host, &crate::sview::SECTION_LAYERS, &Tag::section_views(&v.alignment, &v.group));
    }
    Ok(out.len())
}

/// Remove the profile views `gone` picks from the project and the drawing.
fn drop_profile_views(host: &mut dyn HostApi, p: &Project, gone: impl Fn(&crate::pview::ProfileView) -> bool) -> Result<usize, String> {
    let views = stored_profile_views(p);
    let (out, keep): (Vec<_>, Vec<_>) = views.into_iter().partition(|v| gone(v));
    if out.is_empty() {
        return Ok(0);
    }
    p.save_profile_views(&keep)?;
    for v in &out {
        super::profile::erase_profile_view(host, &v.name);
    }
    Ok(out.len())
}

fn erase_object(host: &mut dyn HostApi, p: &Project, obj: &CivilObject) -> Result<(), String> {
    host.push_undo(&undo_cmd("RD_ERASE"));
    match obj {
        CivilObject::Alignment(name) => erase_alignment(host, p, name)?,
        CivilObject::ProfileView(name) => {
            drop_profile_views(host, p, |v| v.name.eq_ignore_ascii_case(name))?;
            host.push_info(&format!("Civil-OCS: deleted profile view '{name}'."));
        }
        CivilObject::Profile { alignment, profile, .. } => {
            // The delete commands print their own refusal; the project says
            // whether it went.
            super::prof_delete(host, &format!("{profile} ALIGN={}", alignment.replace(' ', "_")));
            if p.profiles(alignment).iter().any(|q| q.name.eq_ignore_ascii_case(profile)) {
                return Err(format!("Profile '{profile}' was not deleted (see the message above)."));
            }
            // In this command's undo step, rather than the watcher's later one.
            super::profile::redraw_drawn_views(host, p, std::slice::from_ref(alignment));
        }
        CivilObject::SampleLines { alignment, group } => {
            let bin = bin_sample_group(p, alignment, group)?;
            drop_section_views(host, p, |v| v.alignment.eq_ignore_ascii_case(alignment) && v.group.eq_ignore_ascii_case(group))?;
            // Views drawn for a layout the project no longer holds go too.
            draw::erase_tagged(host, &crate::sview::SECTION_LAYERS, &Tag::section_views(alignment, group));
            draw::erase_tagged(host, &crate::sview::SECTION_LAYERS, &Tag::sample_lines(alignment, group));
            host.push_info(&format!("Civil-OCS: deleted sample line group '{group}' of '{alignment}' (kept in {}).", bin.display()));
        }
        CivilObject::SectionViews { alignment, group } => {
            drop_section_views(host, p, |v| v.alignment.eq_ignore_ascii_case(alignment) && v.group.eq_ignore_ascii_case(group))?;
            draw::erase_tagged(host, &crate::sview::SECTION_LAYERS, &Tag::section_views(alignment, group));
            host.push_info(&format!("Civil-OCS: deleted the section views of '{alignment}/{group}'."));
        }
        CivilObject::SuperView(alignment) => {
            draw::erase_tagged(host, &crate::superview::SUPER_VIEW_LAYERS, &Tag::super_view(alignment));
            host.push_info(&format!("Civil-OCS: deleted the superelevation view of '{alignment}'."));
        }
        CivilObject::Point(n) => super::points::run_point_del(host, p, &n.to_string())?,
        CivilObject::Surface(name) => {
            super::surf_delete(host, name);
            if p.surface_stored(name).is_ok() {
                return Err(format!("Surface '{name}' was not deleted (see the message above)."));
            }
            // In this command's undo step; the history watcher finds nothing left.
            draw::erase_tagged(host, &draw::SURFACE_LAYERS, &Tag::surface(name));
        }
        CivilObject::Corridor(name) => {
            super::corr_delete(host, name);
            if p.corridors().iter().any(|c| c.name.eq_ignore_ascii_case(name)) {
                return Err(format!("Corridor '{name}' was not deleted (see the message above)."));
            }
            // In this command's undo step; the history watcher finds nothing left.
            draw::erase_tagged(host, &crate::sview::CORRIDOR_LAYERS, &Tag::corridor(name));
        }
        CivilObject::Other(_) => return Err(format!("RD_ERASE can't delete the {}.", obj.describe())),
    }
    Ok(())
}

/// An alignment and what can't be without it: its profiles (kept in
/// `profile/<alignment>/deleted/`), its profile views and section views
/// (layouts removed, drawings erased), its sample line groups (kept in
/// `samplelines/<alignment>/deleted/`), then the alignment as
/// `RD_ALIGNDELETE` deletes it (files kept in `align/deleted/`, offsets
/// that followed it keep their shape, its superelevation view and tables
/// erased). A corridor on it was refused before this.
fn erase_alignment(host: &mut dyn HostApi, p: &Project, name: &str) -> Result<(), String> {
    let core = p.core();
    for profile in p.profiles(name) {
        civil_engine::history::apply_profile_delete(&core, name, &profile.name, "RD_ERASE")
            .map_err(|e| format!("Profile '{}' could not be deleted, so '{name}' was kept: {e}", profile.name))?;
        host.push_output(&format!("  Deleted profile '{}'.", profile.name));
    }
    let views = drop_profile_views(host, p, |v| v.alignment.eq_ignore_ascii_case(name))?;
    let section_views = drop_section_views(host, p, |v| v.alignment.eq_ignore_ascii_case(name))?;
    let groups = p.sample_groups(name);
    for g in &groups {
        bin_sample_group(p, name, &g.name)?;
        draw::erase_tagged(host, &crate::sview::SECTION_LAYERS, &Tag::section_views(name, &g.name));
        draw::erase_tagged(host, &crate::sview::SECTION_LAYERS, &Tag::sample_lines(name, &g.name));
    }
    if views + section_views + groups.len() > 0 {
        host.push_output(&format!("  Deleted {}, {} and {}.", plural(views, "profile view"), plural(groups.len(), "sample line group"), plural(section_views, "section view layout")));
    }
    super::align_delete(host, name);
    if p.alignment_stored(name).is_ok() {
        return Err(format!("Alignment '{name}' was not deleted (see the message above); what was listed before it is already gone."));
    }
    Ok(())
}

// --- RD_OFFSET ---

const OFFSET_USAGE: &str = "Usage: RD_OFFSET (pick an alignment or a profile line, then a point the new one goes through), RD_OFFSET <offset> [#<handle>] for an alignment (5 or R5 right, L5 left), or RD_OFFSET DZ=<m> [#<handle>] for a profile.";

/// `RD_OFFSET [<offset>] [DZ=<m>] [#<handle>] [FROM=<x>:<y>] [AT=<x>:<y>]`:
/// a new alignment beside the picked one (`offset` metres to the right, `L`
/// or a negative number for the left, or through `AT`), or a new profile
/// `DZ` above the picked profile line (or through `AT`, measured from
/// `FROM` on the line with the view's vertical exaggeration). The new
/// object follows its parent and takes a default name: `<parent> - OFF n`
/// for an alignment, `<alignment> - FG n` for a profile.
pub fn object_offset(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            return start(host, Op::Offset);
        }
        let (opts, hex, rest) = split_args(args);
        let (mut from, mut at, mut dz) = (None, None, None);
        for (k, v) in &opts {
            match k.as_str() {
                "FROM" => from = Some(colon_point(k, v)?),
                "AT" => at = Some(colon_point(k, v)?),
                "DZ" => dz = Some(v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("DZ={v}: needs a number"))?),
                _ => return Err(format!("Unknown option '{k}' (FROM, AT, DZ). {OFFSET_USAGE}")),
            }
        }
        let dist = match rest.as_str() {
            "" => None,
            tok => Some(parse_side_offset(tok).filter(|d| *d != 0.0).ok_or(OFFSET_USAGE)?),
        };
        let Some(hex) = hex else {
            // The offset is given: pick what it is an offset of. No prompt
            // follows the pick, so the re-dispatched line runs as typed.
            if dist.is_none() && dz.is_none() {
                return Err(OFFSET_USAGE.into());
            }
            project::current(host)?;
            host.start_interactive(crate::commands::polished(Box::new(PickObject { command: "RD_OFFSET", args: args.trim().to_owned(), prompt: "Select an alignment or a profile line:" })));
            return Ok(());
        };
        let p = project::current(host)?;
        let obj = object_at(host, &p, handle_of(&hex)?)?;
        question(&p, Op::Offset, &obj)?;
        match &obj {
            CivilObject::Alignment(name) => {
                if dz.is_some() {
                    return Err("DZ= is for a profile; give an alignment's offset as a distance (RD_OFFSET 5).".into());
                }
                let d = match (dist, at) {
                    (Some(d), _) => d,
                    (None, Some(at)) => {
                        let a = Alignment::new(&named_alignment(&p, name)?).map_err(|e| e.to_string())?;
                        offset_through(&a, Point::new(at[1], at[0])).ok_or_else(|| format!("That point is not beside '{name}' (or is on it)."))?
                    }
                    (None, None) => return Err(OFFSET_USAGE.into()),
                };
                offset_alignment(host, &p, name, d)
            }
            CivilObject::Profile { view, alignment, profile } => {
                if dist.is_some() {
                    return Err("A profile's offset is vertical: give DZ=<m> (RD_OFFSET DZ=0.5).".into());
                }
                let dz = match (dz, from, at) {
                    (Some(dz), _, _) => dz,
                    (None, Some(from), Some(at)) => {
                        let v = stored_profile_views(&p).into_iter().find(|v| v.name.eq_ignore_ascii_case(view)).ok_or_else(|| format!("No profile view named '{view}'"))?;
                        if !(v.vexag.is_finite() && v.vexag > 0.0) {
                            return Err(format!("Profile view '{view}' has no usable vertical exaggeration; give DZ=<m>."));
                        }
                        // To the millimetre, like the other distances we print.
                        ((at[1] - from[1]) / v.vexag * 1000.0).round() / 1000.0
                    }
                    _ => return Err(OFFSET_USAGE.into()),
                };
                if dz == 0.0 {
                    return Err("The offset is zero: the new profile would lie on the old one.".into());
                }
                let used: Vec<String> = p.profiles(alignment).into_iter().map(|q| q.name).collect();
                let new = civil_engine::names::default_name(alignment, civil_engine::names::DESIGN_PROFILE, &used);
                super::prof_offset(host, &format!("{profile} NAME={} ALIGN={} DZ={dz}", new.replace(' ', "_"), alignment.replace(' ', "_")));
                Ok(())
            }
            // `question` refused the rest.
            other => Err(format!("RD_OFFSET can't offset the {}.", other.describe())),
        }
    });
}

/// A new offset alignment `d` metres right of `parent` (negative: left),
/// following it like `RD_ALIGNOFFSET`'s, named `<parent> - OFF n`.
fn offset_alignment(host: &mut dyn HostApi, p: &Project, parent: &str, d: f64) -> Result<(), String> {
    let data = named_alignment(p, parent)?;
    let parent = data.name.clone().unwrap_or_else(|| parent.to_owned());
    let a = Alignment::new(&data).map_err(|e| e.to_string())?;
    let used: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
    let new_name = civil_engine::names::default_name(&parent, civil_engine::names::OFFSET_ALIGNMENT, &used);
    let link = OffsetOf { parent: parent.clone(), offset: d, start: None, end: None, widenings: Default::default() };
    let geom = build::offset_of(&a, &link).map_err(|e| format!("'{parent}': {e}"))?;
    let new = AlignmentData {
        name: Some(new_name.clone()),
        desc: Some(format!("Offset {d} m from {parent}")),
        sta_start: Some(a.sta_start),
        coord_geom: geom,
        offset_of: Some(link),
        ..Default::default()
    };
    let b = Alignment::new(&new).map_err(|e| e.to_string())?;
    p.save_alignment(&new)?;
    host.push_undo(&undo_cmd("RD_OFFSET"));
    draw_alignment(host, &new)?;
    host.bump_geometry();
    host.set_dirty();
    host.push_info(&format!(
        "Civil-OCS: created '{new_name}', {:.3} m {} of '{parent}' ({:.3} m long). It follows '{parent}'.",
        d.abs(),
        if d > 0.0 { "right" } else { "left" },
        b.length
    ));
    Ok(())
}

/// The command that edits `obj`, and its arguments; `Err` says where its
/// tools are when it has no one editor. `picked`: the object came from a
/// pick, after which OCS can't open a plugin dialog, so an object whose
/// editor is a dialog opens its window instead.
pub(crate) fn editor_of(p: &Project, obj: &CivilObject, picked: bool) -> Result<(&'static str, String), String> {
    Ok(match obj {
        CivilObject::Alignment(n) => ("RD_ALIGNWINDOW", n.clone()),
        CivilObject::Profile { alignment, .. } => ("RD_PROFWINDOW", alignment.clone()),
        CivilObject::ProfileView(v) => {
            let view = stored_profile_views(p).into_iter().find(|q| q.name.eq_ignore_ascii_case(v)).ok_or_else(|| format!("Profile view '{v}' is not in project '{}'.", p.name))?;
            ("RD_PROFWINDOW", view.alignment)
        }
        // The Sections window shows the group's sections; a window may
        // follow a pick.
        CivilObject::SectionViews { alignment, .. } => ("RD_SECTIONWINDOW", alignment.clone()),
        CivilObject::SampleLines { alignment, .. } if picked => ("RD_SECTIONWINDOW", alignment.clone()),
        CivilObject::SampleLines { alignment, group } => ("RD_SLEDIT", format!("{alignment}/{group}")),
        CivilObject::SuperView(a) if picked => ("RD_SUPERWINDOW", a.clone()),
        CivilObject::SuperView(a) => ("RD_SUPEREDIT", a.clone()),
        CivilObject::Corridor(n) => ("RD_CORREDIT", n.clone()),
        CivilObject::Surface(n) => {
            return Err(format!(
                "Surface '{n}' has no one editor. Its tools are on {}: RD_SURFSTYLE (how it looks), RD_SURFEDITS (its edits), RD_SURFBREAK and RD_SURFBOUNDARY (its data).",
                ribbon_group_path("RD_SURFSTYLE")
            ))
        }
        CivilObject::Point(n) => return Err(format!("Point {n}: run RD_POINTEDIT ({}) and give it the point number {n}.", ribbon_path("RD_POINTEDIT"))),
        CivilObject::Other(t) => return Err(format!("{} '{}' is drawn from other objects and has nothing to edit; run its command again to redraw it.", t.kind, t.name)),
    })
}

/// `RD_EDIT [#<handle>]`: open the editor of a Civil object, whatever it
/// is: the selected one, else the one picked. The same verb for every
/// object, beside `RD_MOVE`, `RD_ERASE` and `RD_OFFSET`; Civil Properties'
/// **Edit…** button runs it on the selection.
pub fn object_edit(host: &mut dyn HostApi, args: &str) {
    let mut run: Option<(&'static str, String)> = None;
    report(host, |host| {
        let p = project::current(host)?;
        let (opts, hex, rest) = split_args(args);
        if !opts.is_empty() || !rest.is_empty() {
            return Err("RD_EDIT takes no options: select a Civil object and run it, or run it and pick one.".into());
        }
        let (obj, picked) = match hex {
            Some(hex) => (object_at(host, &p, handle_of(&hex)?)?, true),
            None => match selected_object(host, &p) {
                Some((_, obj)) => (obj, false),
                None => {
                    host.start_interactive(crate::commands::polished(Box::new(PickObject { command: "RD_EDIT", args: String::new(), prompt: "Select the Civil object to edit:" })));
                    return Ok(());
                }
            },
        };
        run = Some(editor_of(&p, &obj, picked)?);
        Ok(())
    });
    match run {
        Some(("RD_ALIGNWINDOW", a)) => super::align_window(host, &a),
        Some(("RD_PROFWINDOW", a)) => super::prof_window(host, &a),
        Some(("RD_SECTIONWINDOW", a)) => super::section_window(host, &a),
        Some(("RD_SUPERWINDOW", a)) => super::super_window(host, &a),
        Some(("RD_SUPEREDIT", a)) => super::super_edit(host, &a),
        Some(("RD_SLEDIT", a)) => super::sample_line_edit(host, &a),
        Some(("RD_CORREDIT", a)) => super::corr_edit(host, &a),
        Some((other, _)) => host.push_error(&format!("Civil-OCS: RD_EDIT has no way to run {other}.")),
        None => {}
    }
}

#[cfg(test)]
#[path = "object_tools_tests.rs"]
mod tests;
