// SPDX-License-Identifier: GPL-3.0-or-later
//! Grips on sample lines and section views (ux-interaction break 2, the D3
//! leftovers): what you can see of a sample line group, you can grab.
//!
//! Only on the **selected** group, as the corridor edge grips are (a group
//! may have hundreds of lines):
//!
//! - a **square** at each end of each sample line (where the line stops),
//!   held to the line: dragging it sets the group's left or right swath
//!   width. The width is the group's, so every line follows, and the
//!   preview shows them all. Settling runs `RD_SAMPLELINES NAME=… LEFT=`
//!   (or `RIGHT=`).
//! - a **triangle** on the alignment at each line that was added by hand
//!   (`ADD=`, "Stations added by hand"), sliding along the alignment with
//!   the station tick and label: dragging it moves that line's station
//!   (`RD_SAMPLELINES NAME=… DEL=<old> ADD=<new>`). A line the increments
//!   place has no station of its own to move, so it has no triangle.
//! - a **square** at the lower-left corner of the group's section views:
//!   dragging it moves the views (`RD_MOVE #<handle> FROM= TO=`), with the
//!   first view's bottom edge as the preview, as when they are placed.
//!
//! Declared in the one batch of [`super::grip_pis`] and built like the
//! profile view grips ([`super::profile_grips`]): the declaration keeps a
//! fingerprint, a drag whose fingerprint no longer matches is refused with
//! the one stale-grip sentence, and the settle runs the typed command, so a
//! grip can do nothing the command line cannot. Those commands save through
//! the version history (`RD_RESTORE LAST` takes a drag back) and redraw in
//! one undo step.

use std::collections::HashMap;

use civil_engine::section::{line_at, SampleLine, SampleLines};
use ocs_plugin_api::host::{PluginGrip, PluginGripShape, PluginRequestSender};

use super::*;
use crate::station_pick::{frame as frame_wires, refused, stroke_text, StationPick, TICK};
use crate::sview::SectionViews;

/// Never more sample line and section view grips than this in one batch
/// (the host caps a plugin at 4096 grips in all). A longer group keeps its
/// first, last and hand-added lines and every n-th one between.
pub(super) const MAX_SECTION_GRIPS: usize = 600;
/// Widths and stations settle on the centimetre.
const STEP: f64 = 0.01;

/// `x` on the centimetre, as the nearest number to it that is written with
/// two decimals: 1.13, where `113.0 * 0.01` is 1.1300000000000001 and
/// would be stored, typed and shown so. Never `-0`.
fn cm(x: f64) -> f64 {
    (x * 100.0).round() / 100.0 + 0.0
}

/// The group's name as `RD_SAMPLELINES NAME=` carries it (`_` for a
/// space), or why a grip can't change it: the command finds a group from
/// the token as typed names are found, and that must be this group, not a
/// twin whose name differs by `_` and a space, nor a new one.
fn name_token(p: &Project, g: &SampleLines) -> Result<String, String> {
    let token = g.name.replace(' ', "_");
    let groups = p.sample_groups(&g.alignment);
    let names: Vec<&str> = groups.iter().map(|x| x.name.as_str()).collect();
    let found = civil_engine::names::find_named(&names, &token).map(|i| names[i]);
    let (opts, hex, rest) = split_args(&format!("NAME={token}"));
    let rides = hex.is_none() && rest.is_empty() && opts.len() == 1 && opts[0].1 == token;
    match found {
        Some(n) if n == g.name && rides => Ok(token),
        Some(n) if n != g.name => Err(format!("sample line group '{}' can't be changed by its grips: the typed line would mean group '{n}'. Use the Sample Lines dialog, or rename one of them", g.name)),
        _ => Err(format!("sample line group '{}' can't be changed by its grips: a typed line can't carry its name. Use the Sample Lines dialog", g.name)),
    }
}

/// Which grip of a sample line group.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum SectKind {
    /// The left end of line `i` of the group: the left swath width.
    Left(usize),
    /// The right end of line `i`: the right swath width.
    Right(usize),
    /// Hand-added station `k` (an index into the group's `extra`).
    Station(usize),
    /// The lower-left corner of the group's section views.
    Views,
}

/// What a declared grip means.
#[derive(Clone, Debug)]
pub(super) struct SectDeclared {
    pub alignment: String,
    pub group: String,
    pub kind: SectKind,
    /// A drawn entity of the group (a sample line) or of its views.
    pub anchor: Handle,
    /// The group (and, for the corner, the views) when it was declared.
    pub fingerprint: u64,
}

impl SectDeclared {
    /// `alignment/group`, as the drawing's tags name it.
    pub fn tag_name(&self) -> String {
        format!("{}/{}", self.alignment, self.group)
    }
}

/// A drag in progress.
pub(super) struct SectDrag {
    pub declared: SectDeclared,
    a: Alignment,
    g: SampleLines,
    /// The group's name as `NAME=` carries it (empty for the views' corner,
    /// which is moved by handle).
    name: String,
    /// The group's stations, in order (the lines' order).
    stations: Vec<f64>,
    /// The views' corner (a corner drag).
    origin: [f64; 2],
    text_height: f64,
    /// A refusal was told once, not on every coalesced move.
    noted: bool,
}

/// The typed command a settled drag runs.
#[derive(Debug, PartialEq)]
pub(super) enum Settle {
    /// `RD_SAMPLELINES`'s arguments.
    SampleLines(String),
    /// `RD_MOVE`'s arguments.
    Move(String),
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The group as stored and where its first and last lines lie (a moved
/// alignment moves them), and the views' record for the corner grip.
fn fingerprint(g: &SampleLines, lines: &[SampleLine], views: Option<&SectionViews>) -> u64 {
    fnv(format!("{g:?}\0{:?}\0{:?}\0{views:?}", lines.first(), lines.last()).as_bytes())
}

fn grip_id(alignment: &str, group: &str, kind: SectKind) -> u64 {
    fnv(format!("SECTION\0{}\0{}\0{kind:?}", alignment.to_lowercase(), group.to_lowercase()).as_bytes())
}

/// Drawing `[x, y, 0]` of a plan point (n, e).
fn xy(p: Point) -> [f64; 3] {
    [p.e, p.n, 0.0]
}

/// The unit drawing direction from `from` to `to`; `None` when they meet.
fn unit(from: Point, to: Point) -> Option<[f64; 3]> {
    let (dx, dy) = (to.e - from.e, to.n - from.n);
    let d = dx.hypot(dy);
    (d > 1e-9).then(|| [dx / d, dy / d, 0.0])
}

/// The hand-added station line `l` stands at, as an index into `extra`.
fn extra_index(g: &SampleLines, l: &SampleLine) -> Option<usize> {
    g.extra.iter().position(|s| (s - l.station).abs() < 1e-6)
}

/// The selected sample line groups and section view groups among the
/// tagged entities of a selection: the name as tagged (`alignment/group`)
/// and one selected entity each, in name order.
pub(super) fn chosen(tagged: impl Iterator<Item = (Handle, Tag)>) -> (Vec<(String, Handle)>, Vec<(String, Handle)>) {
    let (mut lines, mut views): (HashMap<String, (String, Handle)>, HashMap<String, (String, Handle)>) = Default::default();
    for (h, tag) in tagged {
        let into = match tag.kind.as_str() {
            "SAMP" => &mut lines,
            "SVIEW" => &mut views,
            _ => continue,
        };
        into.entry(tag.name.to_lowercase()).or_insert((tag.name, h));
    }
    let sorted = |m: HashMap<String, (String, Handle)>| {
        let mut v: Vec<(String, (String, Handle))> = m.into_iter().collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v.into_iter().map(|(_, a)| a).collect::<Vec<_>>()
    };
    (sorted(lines), sorted(views))
}

/// What a selection selects of this module's, for the "did the selection
/// change the grips" check: one key per group, sorted.
pub(super) fn selection_keys(tags: &[Tag]) -> Vec<String> {
    let mut keys: Vec<String> = tags.iter().filter(|t| t.kind == "SAMP" || t.kind == "SVIEW").map(|t| format!("{}\0{}", t.kind, t.name.to_lowercase())).collect();
    keys.sort();
    keys.dedup();
    keys
}

/// The group a tag names, with its alignment built.
fn group_of(p: &Project, tag_name: &str) -> Option<(Alignment, SampleLines)> {
    let (alignment, group) = super::object_tools::tagged_group(p, tag_name)?;
    let a = Alignment::new(&p.alignment(&alignment).ok()?).ok()?;
    let g = p.sample_groups(&alignment).into_iter().find(|g| g.name.eq_ignore_ascii_case(&group))?;
    Some((a, g))
}

fn views_of(p: &Project, g: &SampleLines) -> Option<SectionViews> {
    p.section_views().into_iter().find(|v| v.alignment.eq_ignore_ascii_case(&g.alignment) && v.group.eq_ignore_ascii_case(&g.name))
}

/// The grips of the selected groups: `lines` the sample line groups and
/// `views` the section view groups (name as tagged, one drawn entity), at
/// most `budget` grips.
pub(super) fn grips_for(p: &Project, lines: Vec<(String, Handle)>, views: Vec<(String, Handle)>, budget: usize) -> (Vec<PluginGrip>, HashMap<u64, SectDeclared>) {
    let budget = budget.min(MAX_SECTION_GRIPS);
    let mut grips = Vec::new();
    let mut declared = HashMap::new();
    let mut add = |grips: &mut Vec<PluginGrip>, g: &SampleLines, kind: SectKind, anchor: Handle, point: [f64; 3], axis: Option<[f64; 3]>, fp: u64| {
        let id = grip_id(&g.alignment, &g.name, kind);
        let shape = if matches!(kind, SectKind::Station(_)) { PluginGripShape::Triangle } else { PluginGripShape::Square };
        grips.push(PluginGrip { grip_id: id, anchor: Some(anchor), point, axis, shape, xy_plane: false });
        declared.insert(id, SectDeclared { alignment: g.alignment.clone(), group: g.name.clone(), kind, anchor, fingerprint: fp });
    };
    // The corners first: one each, never thinned out.
    for (name, anchor) in views {
        if grips.len() >= budget {
            break;
        }
        let Some((a, g)) = group_of(p, &name) else { continue };
        let Some(v) = views_of(p, &g) else { continue };
        let Ok(ls) = g.lines(&a) else { continue };
        add(&mut grips, &g, SectKind::Views, anchor, [v.origin[0], v.origin[1], 0.0], None, fingerprint(&g, &ls, Some(&v)));
    }
    let groups = lines.len().max(1);
    for (name, anchor) in lines {
        let Some((a, g)) = group_of(p, &name) else { continue };
        let Ok(ls) = g.lines(&a) else { continue };
        let fp = fingerprint(&g, &ls, None);
        // Each group's share of what is left: its hand-added lines whole,
        // the others every `step`-th (first and last always).
        let share = budget.saturating_sub(grips.len()) / groups;
        let fixed = 3 * g.extra.len();
        let step = (2 * ls.len()).div_ceil(share.saturating_sub(fixed).max(2)).max(1);
        for (i, l) in ls.iter().enumerate() {
            let extra = extra_index(&g, l);
            if extra.is_none() && i % step != 0 && i + 1 != ls.len() {
                continue;
            }
            if grips.len() + 3 > budget {
                break;
            }
            // Held to the line: the axis runs out from the alignment (a
            // zero width has no direction of its own; the other side's,
            // turned round).
            let out_left = unit(l.center, l.left).or_else(|| unit(l.right, l.center));
            let out_right = unit(l.center, l.right).or_else(|| unit(l.left, l.center));
            add(&mut grips, &g, SectKind::Left(i), anchor, xy(l.left), out_left, fp);
            add(&mut grips, &g, SectKind::Right(i), anchor, xy(l.right), out_right, fp);
            if let Some(k) = extra {
                add(&mut grips, &g, SectKind::Station(k), anchor, xy(l.center), None, fp);
            }
        }
    }
    (grips, declared)
}

/// Check the declaration against the drawing and the project and start the
/// drag; a grip that no longer matches is refused with the one sentence.
pub(super) fn begin(host: &mut dyn HostApi, decl: &SectDeclared) -> Result<SectDrag, String> {
    let views = decl.kind == SectKind::Views;
    let what = if views { format!("the section views of '{}'", decl.tag_name()) } else { format!("sample line group '{}'", decl.group) };
    let stale = || super::grip_pis::stale_grip(&what);
    let kind = if views { "SVIEW" } else { "SAMP" };
    match Tag::read(host, decl.anchor) {
        Some(tag) if tag.kind == kind && tag.name.eq_ignore_ascii_case(&decl.tag_name()) => {}
        _ => return Err(stale()),
    }
    let p = project::current(host).map_err(|e| format!("the grip cannot read the project: {e}"))?;
    let (a, g) = group_of(&p, &decl.tag_name()).ok_or_else(stale)?;
    let lines = g.lines(&a).map_err(|_| stale())?;
    let v = views_of(&p, &g);
    if views && v.is_none() {
        return Err(stale());
    }
    if fingerprint(&g, &lines, v.as_ref().filter(|_| views)) != decl.fingerprint {
        return Err(stale());
    }
    let origin = v.map(|v| v.origin).unwrap_or_default();
    let text_height = p.label_set_for(&g.alignment).text_height;
    let name = if views { String::new() } else { name_token(&p, &g)? };
    Ok(SectDrag { declared: decl.clone(), a, name, stations: lines.iter().map(|l| l.station).collect(), g, origin, text_height, noted: false })
}

/// What a drop makes of the group.
enum Edit {
    /// A new left or right width.
    Width { left: f64, right: f64 },
    /// Hand-added station `from` moved to `to` (and what `to` snapped to).
    Station { from: f64, to: f64, snap: civil_engine::corridor_region_edit::Snap },
}

impl SectDrag {
    /// The edit a drop at `pt` makes, or why the drop is refused.
    fn edit(&self, pt: [f64; 3]) -> Result<Edit, String> {
        match self.declared.kind {
            SectKind::Left(i) | SectKind::Right(i) => {
                let left = matches!(self.declared.kind, SectKind::Left(_));
                let s = *self.stations.get(i).ok_or("the group has no such line any more")?;
                let (c, v) = self.a.orthogonal_at_station(s, civil_engine::alignment::Side::Left).map_err(|e| e.to_string())?;
                // How far left of the alignment the cursor is, along the line.
                let d = (pt[1] - c.n) * v.n + (pt[0] - c.e) * v.e;
                let w = cm(if left { d } else { -d });
                let (side, other) = if left { ("left", self.g.right) } else { ("right", self.g.left) };
                if w < 0.0 {
                    return Err(format!("the {side} end stays on the {side} of the alignment"));
                }
                if w + other <= 0.0 {
                    return Err("a sample line needs some width".into());
                }
                Ok(if left { Edit::Width { left: w, right: self.g.right } } else { Edit::Width { left: self.g.left, right: w } })
            }
            SectKind::Station(k) => {
                let from = *self.g.extra.get(k).ok_or("the group has no such hand-added line any more")?;
                let (to, snap) = self.pick().station_at(pt).ok_or("that point is off the alignment")?;
                let to = cm(to);
                if self.stations.iter().any(|s| (s - to).abs() < STEP / 2.0 && (s - from).abs() > 1e-6) {
                    return Err(format!("the group already has a line at {}", draw::format_station(to, 2)));
                }
                Ok(Edit::Station { from, to, snap })
            }
            SectKind::Views => Err("a corner drag moves the views".into()),
        }
    }

    fn pick(&self) -> StationPick {
        StationPick { alignment: self.a.clone(), left: self.g.left, right: self.g.right, boundaries: Vec::new(), text_height: self.text_height }
    }

    /// Every line of the group at swath widths `left` and `right`.
    fn line_wires(&self, left: f64, right: f64) -> Vec<PreviewWire> {
        self.stations
            .iter()
            .filter_map(|s| line_at(&self.a, *s, left, right).ok())
            .map(|l| PreviewWire::Polyline { points: vec![xy(l.left), xy(l.right)], color: Some(TICK) })
            .collect()
    }

    /// The preview at the cursor, and a refusal to tell (once).
    pub(super) fn moving(&mut self, pt: [f64; 3]) -> (Vec<PreviewWire>, Option<String>) {
        if self.declared.kind == SectKind::Views {
            // As the views are placed: the first view's bottom edge.
            return (frame_wires(pt, Some(self.g.left + self.g.right), None, false), None);
        }
        let h = self.text_height;
        match self.edit(pt) {
            Ok(Edit::Width { left, right }) => {
                let mut wires = self.line_wires(left, right);
                let value = if matches!(self.declared.kind, SectKind::Left(_)) { format!("L {left:.2}") } else { format!("R {right:.2}") };
                wires.extend(stroke_text(&value, [pt[0] + h, pt[1] + h], h, TICK));
                (wires, None)
            }
            Ok(Edit::Station { to, snap, .. }) => (self.pick().wires_at(to, &snap), None),
            // Red: letting go here changes nothing. The group is shown as
            // it stays.
            Err(e) => {
                let wires = refused(self.line_wires(self.g.left, self.g.right));
                let note = (!self.noted).then_some(e);
                self.noted = true;
                (wires, note)
            }
        }
    }

    /// The typed command a settle at `pt` runs; `Ok(None)` when nothing
    /// moved.
    pub(super) fn settle(&self, pt: [f64; 3]) -> Result<Option<Settle>, String> {
        if self.declared.kind == SectKind::Views {
            let o = self.origin;
            if (pt[0] - o[0]).hypot(pt[1] - o[1]) < 1e-6 {
                return Ok(None);
            }
            let handle = format!("#{:X}", u64::from(self.declared.anchor));
            return Ok(Some(Settle::Move(format!("{handle} FROM={}:{} TO={}:{} YES", o[0], o[1], pt[0], pt[1]))));
        }
        // NAME= reads `_` as a space (as `RD_SLEDIT`'s line does; checked
        // when the drag began); the alignment is the rest of the line.
        let name = &self.name;
        let align = self.a.name.clone().unwrap_or_else(|| self.g.alignment.clone());
        if let Some(e) = rest_name_refusal("alignment", &align) {
            return Err(e);
        }
        let change = match self.edit(pt)? {
            Edit::Width { left, right } => {
                if (left - self.g.left).abs() < STEP / 2.0 && (right - self.g.right).abs() < STEP / 2.0 {
                    return Ok(None);
                }
                if matches!(self.declared.kind, SectKind::Left(_)) { format!("LEFT={left}") } else { format!("RIGHT={right}") }
            }
            Edit::Station { from, to, .. } => {
                if (from - to).abs() < STEP / 2.0 {
                    return Ok(None);
                }
                format!("DEL={from} ADD={to}")
            }
        };
        Ok(Some(Settle::SampleLines(format!("NAME={name} {change} {align}"))))
    }
}

/// Select the group's sample lines (or its views, `views`) again after the
/// redraw that settled a drag: the redraw replaced the selected entities,
/// and with them went the selection that shows these grips.
pub(super) fn reselect(host: &mut dyn HostApi, decl: &SectDeclared) {
    let kind = if decl.kind == SectKind::Views { "SVIEW" } else { "SAMP" };
    let name = decl.tag_name();
    let mine = |host: &dyn HostApi, h: Handle| Tag::read(host, h).is_some_and(|t| t.kind == kind && t.name.eq_ignore_ascii_case(&name));
    if host.selection().into_iter().take(super::edge_grips::MAX_SELECTION).any(|h| mine(host, h)) {
        return;
    }
    let tag = Tag { kind: kind.into(), name, owner: None };
    let handles = draw::tagged_handles(host, &crate::sview::SECTION_LAYERS, &tag);
    if !handles.is_empty() {
        let _ = host.set_selection(&handles);
    }
}

/// What of a selected group the drawing shows otherwise than the project
/// has it (user-choices B5): after Ctrl+Z on a grip drag the drawing goes
/// back and the project keeps the dragged width, so the grips sit off the
/// drawn lines.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct OutOfStep {
    pub alignment: String,
    pub group: String,
    /// The plan sample lines are drawn, and not where the project has them.
    pub plan: bool,
    /// The section views are drawn, and not where (or as wide as) the
    /// project has them.
    pub views: bool,
    /// The selection was on the views (the corner grip), not the lines.
    by_views: bool,
    /// The project's state the drawing is compared with: a redraw that did
    /// not bring the two together is not tried again for the same state.
    pub key: String,
}

/// Two drawing coordinates that are the same place.
fn same(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4
}

/// The tag of a drawn entity.
fn tag_of(e: &EntityType) -> Option<Tag> {
    e.common().extended_data.get_record(draw::XDATA_APP).and_then(Tag::from_record)
}

/// The groups with declared grips whose drawing disagrees with the
/// project. Two reads (the sample line layer and the views' grid layer);
/// a group that is not drawn is not out of step, and nothing is compared
/// but what a grip drag changes: where the drawn lines stand, and the
/// first view's bottom edge (the views' corner and the swath's width).
pub(super) fn out_of_step(sender: &dyn PluginRequestSender, p: &Project, declared: &HashMap<u64, SectDeclared>) -> Result<Vec<OutOfStep>, String> {
    let mut groups: Vec<(String, bool)> = Vec::new();
    for d in declared.values() {
        let by_views = d.kind == SectKind::Views;
        match groups.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(&d.tag_name())) {
            Some((_, v)) => *v &= by_views,
            None => groups.push((d.tag_name(), by_views)),
        }
    }
    if groups.is_empty() {
        return Ok(Vec::new());
    }
    groups.sort();
    let plan = crate::history_watch::query_civil(sender, crate::sview::LAYER_SECT_SAMP)?;
    let grid = crate::history_watch::query_civil(sender, crate::sview::LAYER_SECT_GRID)?;
    let is = |e: &EntityType, kind: &str, name: &str| tag_of(e).is_some_and(|t| t.kind == kind && t.name.eq_ignore_ascii_case(name));
    let mut out = Vec::new();
    for (name, by_views) in groups {
        let Some((a, g)) = group_of(p, &name) else { continue };
        let Ok(lines) = g.lines(&a) else { continue };
        let drawn: Vec<Vec<(f64, f64)>> = plan
            .iter()
            .filter(|e| is(e, "SAMP", &name))
            .filter_map(|e| match e {
                EntityType::LwPolyline(pl) => Some(pl.vertices.iter().map(|v| (v.location.x, v.location.y)).collect()),
                _ => None,
            })
            .collect();
        let at = |l: &SampleLine| [(l.left.e, l.left.n), (l.center.e, l.center.n), (l.right.e, l.right.n)];
        // A drawn line the project has no line for. A line that is missing
        // from the drawing (erased by hand) is the user's and stays so.
        let plan_off = drawn.iter().any(|d| !lines.iter().any(|l| d.len() == 3 && d.iter().zip(at(l)).all(|(a, b)| same(*a, b))));
        let v = views_of(p, &g);
        let views_off = v.as_ref().is_some_and(|v| {
            let (o, end) = ((v.origin[0], v.origin[1]), (v.origin[0] + g.left + g.right, v.origin[1]));
            let edges: Vec<((f64, f64), (f64, f64))> = grid
                .iter()
                .filter(|e| is(e, "SVIEW", &name))
                .filter_map(|e| match e {
                    EntityType::Line(l) => Some(((l.start.x, l.start.y), (l.end.x, l.end.y))),
                    _ => None,
                })
                .collect();
            !edges.is_empty() && !edges.iter().any(|&(s, e)| same(s, o) && same(e, end) || same(s, end) && same(e, o))
        });
        if plan_off || views_off {
            let key = format!("{}\0{:x}\0{plan_off}{views_off}", name.to_lowercase(), fingerprint(&g, &lines, v.as_ref()));
            out.push(OutOfStep { alignment: g.alignment.clone(), group: g.name.clone(), plan: plan_off, views: views_off, by_views, key });
        }
    }
    Ok(out)
}

/// Redraw what [`out_of_step`] found from the project, in one undo group,
/// select it again (the redraw replaced the selected entities) and say so
/// once per group, naming the way to take the project back too.
pub(super) fn follow_project(sender: &std::sync::Arc<dyn PluginRequestSender>, p: &Project, stale: &[OutOfStep]) -> Result<(), String> {
    use crate::history_watch::{remove_entities, request};
    use ocs_plugin_api::ipc::protocol::{PluginRequest, PluginResponse};
    if stale.is_empty() {
        return Ok(());
    }
    // What is drawn of the section layers now, by tag.
    let mut old: Vec<(Handle, Tag)> = Vec::new();
    for layer in crate::sview::SECTION_LAYERS {
        for e in crate::history_watch::query_civil(sender.as_ref(), layer)? {
            if let Some(tag) = tag_of(&e) {
                old.push((e.common().handle, tag));
            }
        }
    }
    let add = |entities: Vec<EntityType>, tag: &Tag| -> Result<Vec<Handle>, String> {
        let record = tag.record();
        let mut entities = entities;
        for entity in &mut entities {
            entity.common_mut().extended_data.upsert_record(record.clone());
            if let EntityType::Text(t) = entity {
                t.style = draw::TEXT_STYLE.into();
            }
        }
        match request(sender.as_ref(), PluginRequest::AddEntities(entities))? {
            PluginResponse::Handles(handles) => Ok(handles),
            other => Err(format!("unexpected answer adding entities: {other:?}")),
        }
    };
    request(sender.as_ref(), PluginRequest::BeginUndoGroup { label: "Civil-OCS: redraw sample lines from the project".into() })?;
    let mut select: Vec<Handle> = Vec::new();
    let mut told: Vec<String> = Vec::new();
    let mut run = || -> Result<(), String> {
        for s in stale {
            let name = format!("{}/{}", s.alignment, s.group);
            let handles = |kind: &str| -> Vec<Handle> { old.iter().filter(|(_, t)| t.kind == kind && t.name.eq_ignore_ascii_case(&name)).map(|(h, _)| *h).collect() };
            let Some((a, g)) = group_of(p, &name) else { continue };
            if s.plan {
                let lines = g.lines(&a).map_err(|e| e.to_string())?;
                let set = p.label_set_for(&g.alignment);
                remove_entities(sender, &handles("SAMP"))?;
                // The labels keep clear of the texts still in the drawing.
                let avoid = drawing_texts(sender.as_ref());
                let new = add(crate::sview::plan_entities(&lines, set.station_format, set.text_height, &avoid), &Tag::sample_lines(&g.alignment, &g.name))?;
                if !s.by_views {
                    select.extend(new);
                }
            }
            if s.views {
                let found = |hs: &[String]| -> Vec<EntityType> {
                    let handles: Vec<Handle> = hs.iter().filter_map(|h| u64::from_str_radix(h, 16).ok()).map(Handle::from).collect();
                    match request(sender.as_ref(), PluginRequest::GetEntitiesBatch { handles }) {
                        Ok(PluginResponse::GetEntitiesBatchResult(Ok(es))) => es.into_iter().flatten().collect(),
                        _ => Vec::new(),
                    }
                };
                if let Some(entities) = section_view_entities(p, &a, &g, &found)? {
                    remove_entities(sender, &handles("SVIEW"))?;
                    let new = add(entities, &Tag::section_views(&g.alignment, &g.name))?;
                    if s.by_views {
                        select.extend(new);
                    }
                }
            }
            told.push(say_the_buttons(&format!(
                "Civil-OCS: sample line group '{}' was redrawn from the project: the drawing had gone back (an Undo) and the project had not. RD_RESTORE LAST takes the project back too.",
                s.group
            )));
        }
        Ok(())
    };
    let done = run();
    let _ = request(sender.as_ref(), PluginRequest::EndUndoGroup);
    if !select.is_empty() {
        let _ = request(sender.as_ref(), PluginRequest::SetSelection { handles: select });
    }
    for line in told {
        let _ = request(sender.as_ref(), PluginRequest::PushInfo(line));
    }
    done
}

/// Every TEXT in the drawing, read through the sender a page at a time
/// (`plabel::document_texts` without a `HostApi`). A read that fails gives
/// what it has: a label is then thinned against less, never dropped.
fn drawing_texts(sender: &dyn PluginRequestSender) -> Vec<ocs_plugin_api::host::codec::entities::Text> {
    use ocs_plugin_api::ipc::protocol::{PluginRequest, PluginResponse};
    const PAGE: u64 = 2000;
    let mut out = Vec::new();
    let mut offset = 0u64;
    loop {
        let query = serde_json::json!({"type": "Text", "offset": offset, "limit": PAGE}).to_string();
        match sender.request(PluginRequest::QueryEntities { query }) {
            Ok(PluginResponse::EntityPage(Ok(page))) => {
                let empty = page.entities.is_empty();
                out.extend(page.entities.into_iter().filter_map(|e| match e {
                    EntityType::Text(t) => Some(t),
                    _ => None,
                }));
                match page.next_offset {
                    Some(next) if next > offset && !empty => offset = next,
                    _ => break,
                }
            }
            _ => break,
        }
    }
    out
}
