//! `RD_SURFADDOBJ`: drawing objects as surface data (Civil 3D's Add
//! Drawing Objects).

use super::*;
use civil_engine::surface::{text_elevation, Definition, DrawingObjects, ObjectKind};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::codec::entities::{Text, TextHorizontalAlignment, TextVerticalAlignment};
use ocs_plugin_api::host::codec::types::Vector3;

const KINDS: [ObjectKind; 5] = [ObjectKind::Points, ObjectKind::Blocks, ObjectKind::Text, ObjectKind::Faces, ObjectKind::Meshes];

/// Why an object adds no point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Skip {
    /// Not one of the kinds asked for.
    Kind,
    /// A text that doesn't read as an elevation.
    NotNumber,
}

/// The surface point an object gives, as (kind, [northing, easting, z]):
/// a point entity at its location, a block reference at its insertion
/// point, a text or multiline text at its insertion point and the
/// elevation its value reads. `kinds` are the kinds asked for.
pub(super) fn object_point(e: &EntityType, kinds: &[ObjectKind]) -> Result<(ObjectKind, [f64; 3]), Skip> {
    let (kind, at, z) = match e {
        EntityType::Point(p) => (ObjectKind::Points, p.location, Some(p.location.z)),
        EntityType::Insert(i) => (ObjectKind::Blocks, i.insert_point, Some(i.insert_point.z)),
        EntityType::Text(t) => (ObjectKind::Text, text_point(t), text_elevation(&t.value)),
        EntityType::MText(t) => (ObjectKind::Text, t.insertion_point, text_elevation(&t.value)),
        _ => return Err(Skip::Kind),
    };
    if !kinds.contains(&kind) {
        return Err(Skip::Kind);
    }
    let z = z.filter(|z| z.is_finite()).ok_or(Skip::NotNumber)?;
    if !(at.x.is_finite() && at.y.is_finite()) {
        return Err(Skip::NotNumber);
    }
    Ok((kind, [at.y, at.x, z]))
}

/// One face's corners, [northing, easting, z], in order round it.
pub(super) type Ring = Vec<[f64; 3]>;

/// The faces an object gives, as (kind, rings of [northing, easting, z]
/// corners): a 3D face's four corners (the fourth repeats the third for a
/// triangle), a polyface mesh's faces, a polygon mesh's grid quads (closed
/// meshes wrap round). `kinds` are the kinds asked for.
pub(super) fn object_faces(e: &EntityType, kinds: &[ObjectKind]) -> Result<(ObjectKind, Vec<Ring>), Skip> {
    let ne = |v: &Vector3| [v.y, v.x, v.z];
    let (kind, faces) = match e {
        EntityType::Face3D(f) => (ObjectKind::Faces, vec![[f.first_corner, f.second_corner, f.third_corner, f.fourth_corner].iter().map(ne).collect()]),
        EntityType::PolyfaceMesh(m) => (ObjectKind::Meshes, m.faces.iter().map(|f| m.face_vertices(f).iter().map(ne).collect()).collect()),
        EntityType::PolygonMesh(m) => {
            let (rows, cols) = (m.m_vertex_count.max(0) as usize, m.n_vertex_count.max(0) as usize);
            let at = |i: usize, j: usize| m.vertices.get((i % rows) * cols + j % cols).map(|v| ne(&v.location));
            let (last_i, last_j) = (if m.is_closed_m() { rows } else { rows.saturating_sub(1) }, if m.is_closed_n() { cols } else { cols.saturating_sub(1) });
            let mut faces = Vec::new();
            if rows >= 2 && cols >= 2 && m.vertices.len() >= rows * cols {
                for i in 0..last_i {
                    for j in 0..last_j {
                        faces.extend([at(i, j), at(i, j + 1), at(i + 1, j + 1), at(i + 1, j)].into_iter().collect::<Option<Vec<_>>>());
                    }
                }
            }
            (ObjectKind::Meshes, faces)
        }
        _ => return Err(Skip::Kind),
    };
    if !kinds.contains(&kind) {
        return Err(Skip::Kind);
    }
    if faces.iter().flatten().any(|c| !c.iter().all(|x| x.is_finite())) {
        return Err(Skip::NotNumber);
    }
    Ok((kind, faces))
}

/// Where a text stands: its insertion point when left/baseline justified,
/// otherwise its alignment point (the justification point; the insertion
/// point is then off by up to the text's width).
fn text_point(t: &Text) -> Vector3 {
    let plain = t.horizontal_alignment == TextHorizontalAlignment::Left && t.vertical_alignment == TextVerticalAlignment::Baseline;
    if plain { t.insertion_point } else { t.alignment_point.unwrap_or(t.insertion_point) }
}

/// `on`/`off` (yes/no, 1/0, true/false) for option `k`.
pub(super) fn parse_on_off(k: &str, v: &str) -> Result<bool, String> {
    match v.to_ascii_lowercase().as_str() {
        "on" | "yes" | "1" | "true" => Ok(true),
        "off" | "no" | "0" | "false" => Ok(false),
        _ => Err(format!("{k}={v}: use on or off")),
    }
}

/// The surface named by the longest run of `words` (any case), as its
/// project name and the words left around it; `None` when no run names one.
pub(super) fn surface_words<'a>(words: &[&'a str], names: &[String]) -> Option<(String, Vec<&'a str>)> {
    for len in (1..=words.len()).rev() {
        for i in 0..=words.len() - len {
            let run = words[i..i + len].join(" ");
            if let Some(n) = names.iter().find(|n| n.eq_ignore_ascii_case(&run)) {
                let rest = words[..i].iter().chain(&words[i + len..]).copied().collect();
                return Some((n.clone(), rest));
            }
        }
    }
    None
}

/// The kind named by a word: POINTS, BLOCKS, TEXT, FACES or MESHES
/// (singular too).
pub(super) fn kind_word(w: &str) -> Option<ObjectKind> {
    match w.to_ascii_uppercase().as_str() {
        "POINTS" | "POINT" => Some(ObjectKind::Points),
        "BLOCKS" | "BLOCK" => Some(ObjectKind::Blocks),
        "TEXT" | "TEXTS" | "MTEXT" => Some(ObjectKind::Text),
        "FACES" | "FACE" | "3DFACE" | "3DFACES" => Some(ObjectKind::Faces),
        "MESHES" | "MESH" => Some(ObjectKind::Meshes),
        _ => None,
    }
}

/// One object set as the typed LIST and [`SurfAddObjDialog`] show it,
/// numbered from 1.
fn object_set_line(k: usize, o: &DrawingObjects) -> String {
    let edges = if o.edges.is_empty() { String::new() } else { format!(", {} kept", plural(o.edges.len(), "edge")) };
    let from = o.source.as_ref().map_or(String::new(), |f| format!(" ({f})"));
    format!("{}: {}{from}, {}{edges}", k + 1, o.kind, plural(o.points.len(), "point"))
}

/// `args` as `RD_SURFADDOBJ` reads them: the surface (its name among
/// `names`, or `#<handle>` for a picked one), the kinds, LIST, and the
/// options. Shared with [`SurfAddObjDialog`], so its line reads back as the
/// typed form does.
#[derive(Debug, PartialEq)]
struct SurfAddObjArgs {
    /// The surface's name, when the words name one.
    name: Option<String>,
    hex: Option<String>,
    /// The kinds asked for; empty means all five.
    kinds: Vec<ObjectKind>,
    list: bool,
    /// Words that aren't a kind or LIST when no surface name matched: the
    /// typed form tries them as the surface's name.
    unnamed: String,
    layer: Option<String>,
    handles: Option<String>,
    del: Option<String>,
    keep_edges: bool,
}

fn surf_add_obj_args(args: &str, names: &[String]) -> Result<SurfAddObjArgs, String> {
    let (opts, hex, rest) = split_args(args);
    let (mut layer, mut handles, mut del, mut keep_edges) = (None, None, None, false);
    for (k, v) in &opts {
        match k.as_str() {
            "LAYER" => layer = Some(v.clone()),
            "HANDLES" | "HANDLE" => handles = Some(v.clone()),
            "DEL" => del = Some(v.clone()),
            "EDGES" => keep_edges = parse_on_off("EDGES", v)?,
            _ => return Err(format!("Unknown option '{k}' (LAYER, HANDLES, DEL, EDGES; POINTS, BLOCKS, TEXT, FACES or MESHES; or LIST)")),
        }
    }
    // The dialog refuses both; the typed line must too, rather than let
    // HANDLES win and ignore LAYER.
    if layer.is_some() && handles.is_some() {
        return Err("give LAYER or HANDLES, not both".into());
    }
    let words: Vec<&str> = rest.split_whitespace().collect();
    // A `#hex` pick names the surface; every word is then a kind or LIST.
    let (name, others) = match &hex {
        Some(_) => (None, words),
        None => match surface_words(&words, names) {
            Some((n, others)) => (Some(n), others),
            None => (None, words),
        },
    };
    let (mut kinds, mut list) = (Vec::new(), false);
    let mut unnamed = Vec::new();
    for w in others {
        if let Some(k) = kind_word(w) {
            if !kinds.contains(&k) {
                kinds.push(k);
            }
        } else if w.eq_ignore_ascii_case("LIST") {
            list = true;
        } else if name.is_some() || hex.is_some() {
            let surface = name.as_deref().map_or(String::new(), |n| format!(" (surface '{n}')"));
            return Err(format!("'{w}' isn't POINTS, BLOCKS, TEXT, FACES, MESHES or LIST{surface}."));
        } else {
            unnamed.push(w);
        }
    }
    Ok(SurfAddObjArgs { name, hex, kinds, list, unnamed: unnamed.join(" "), layer, handles, del, keep_edges })
}

/// `RD_SURFADDOBJ [surface] [POINTS|BLOCKS|TEXT|FACES|MESHES]
/// [LAYER=<layer>] [HANDLES=<h1>,<h2>,…] [EDGES=on|off]`: add drawing objects to a surface as data (Civil
/// 3D's Add Drawing Objects). Point entities and block references add a
/// point at their location and z; text and multiline text add a point at
/// their insertion point at the elevation they read (others are skipped and
/// counted). 3D faces and polyface/polygon meshes add their vertices, and
/// with EDGES=on (Civil 3D's "Maintain edges from objects") their edges as
/// TIN constraints. With no kind, all five are taken. LAYER takes every object
/// of the kind on that layer, HANDLES the given ones; with neither the
/// objects are picked. The points are stored with the surface definition,
/// so a rebuild needs no drawing. Only surfaces made from points.
/// `RD_SURFADDOBJ [surface] LIST` lists the sets added; `DEL=<n>|*` removes
/// them. After the picks it re-dispatches with `HANDLES=`. Bare, with a
/// project open, [`SurfAddObjDialog`] asks for the surface, the action and
/// the options; with no surfaces it says so.
pub fn surf_add_obj(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match SurfAddObjDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
            };
        }
        let p = project::current(host)?;
        let names: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        let SurfAddObjArgs { name: named, hex, kinds, list, unnamed, layer, handles, del, keep_edges } = surf_add_obj_args(args, &names)?;
        // The surface first (a `#hex` pick, or the longest run of words that
        // names one, so 'Site Points' keeps its kind word); the other words
        // are kinds and LIST, read above.
        let name = if let Some(h) = &hex {
            p.surface_stored(&picked_surface(host, h)?)?.name
        } else if let Some(n) = named {
            n
        } else if !unnamed.is_empty() {
            return Err(p.surface(&unnamed).err().unwrap_or_else(|| "No such surface.".into()));
        } else {
            match names.len() {
                0 => return Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
                1 => names[0].clone(),
                _ => {
                    host.start_interactive(crate::commands::polished(Box::new(PickSurface { command: "RD_SURFADDOBJ", args: args.trim().to_owned() })));
                    return Ok(());
                }
            }
        };
        let kinds = if kinds.is_empty() { KINDS.to_vec() } else { kinds };
        let s = p.surface(&name)?;
        let Definition::Points { groups, breaklines, contours, objects, max_length, max_angle } = s.definition.clone() else {
            return Err(format!("Surface '{}' isn't made from points; drawing objects can only be added to those for now.", s.name));
        };
        if list {
            if objects.is_empty() {
                host.push_info(&format!("Civil-OCS: surface '{}' has no drawing objects.", s.name));
            }
            for (k, o) in objects.iter().enumerate() {
                host.push_output(&format!("  {}", object_set_line(k, o)));
            }
            return Ok(());
        }
        let mut objects = objects;
        let what = if let Some(del) = del {
            if del == "*" {
                let n = objects.len();
                objects.clear();
                format!("removed {n_set} of drawing objects", n_set = plural(n, "set"))
            } else {
                let k: usize = del.parse().ok().filter(|k| (1..=objects.len()).contains(k)).ok_or_else(|| format!("DEL={del}: use 1 to {} or *", objects.len()))?;
                objects.remove(k - 1);
                format!("removed set {k}")
            }
        } else {
            let kind_text = kinds.iter().map(|k| k.to_string()).collect::<Vec<_>>().join(", ");
            let ents: Vec<EntityType> = if let Some(hex) = handles {
                let mut hs: Vec<Handle> = Vec::new();
                for h in hex.split(',').filter(|h| !h.trim().is_empty()) {
                    let h = Handle::from(u64::from_str_radix(h.trim().trim_start_matches('#'), 16).map_err(|_| format!("bad handle '{h}'"))?);
                    if !hs.contains(&h) {
                        hs.push(h);
                    }
                }
                let mut out = Vec::new();
                for (h, e) in hs.iter().zip(host.entities_batch(&hs)?) {
                    out.push(e.ok_or_else(|| format!("Object {:X} is gone.", u64::from(*h)))?);
                }
                out
            } else if let Some(layer) = &layer {
                let mut hs = Vec::new();
                host.document_reader().for_each_entity(&mut |e| {
                    use ocs_plugin_api::host::ReaderEntityKind as K;
                    // Meshes may read as polylines; fetch those only when asked for.
                    let skip = matches!(e.kind, K::Line | K::Circle | K::Arc) || (e.kind == K::Polyline && !kinds.contains(&ObjectKind::Meshes));
                    if e.layer_name.eq_ignore_ascii_case(layer) && !skip {
                        hs.push(e.handle);
                    }
                });
                host.entities_batch(&hs)?.into_iter().flatten().collect()
            } else {
                host.start_interactive(crate::commands::polished(Box::new(PickObjects { name: s.name.clone(), kinds: kinds.clone(), keep_edges, picked: Vec::new() })));
                return Ok(());
            };
            let (mut by_kind, mut not_number, mut other) = (Vec::<DrawingObjects>::new(), 0, 0);
            let mut faces: Vec<(ObjectKind, Vec<Ring>)> = Vec::new();
            for e in &ents {
                match object_point(e, &kinds) {
                    Ok((kind, pt)) => match by_kind.iter_mut().find(|o| o.kind == kind) {
                        Some(o) => o.points.push(pt),
                        None => by_kind.push(DrawingObjects { kind, points: vec![pt], edges: Vec::new(), source: None }),
                    },
                    Err(Skip::NotNumber) => not_number += 1,
                    Err(Skip::Kind) => match object_faces(e, &kinds) {
                        Ok((kind, f)) => match faces.iter_mut().find(|(k, _)| *k == kind) {
                            Some((_, all)) => all.extend(f),
                            None => faces.push((kind, f)),
                        },
                        Err(Skip::NotNumber) => other += 1,
                        Err(Skip::Kind) => other += 1,
                    },
                }
            }
            by_kind.extend(faces.iter().map(|(kind, f)| DrawingObjects::from_faces(*kind, f, keep_edges)).filter(|o| !o.points.is_empty()));
            by_kind.sort_by_key(|o| KINDS.iter().position(|k| *k == o.kind));
            let n: usize = by_kind.iter().map(|o| o.points.len()).sum();
            if n == 0 {
                let on = layer.as_ref().map_or(String::new(), |l| format!(" on layer '{l}'"));
                let why = if not_number > 0 { format!(" ({} {} no usable number: text that doesn't read as an elevation, or a coordinate that isn't finite)", plural(not_number, "object"), one_or(not_number, "has", "have")) } else { String::new() };
                return Err(format!("No {kind_text}{on} to add{why}."));
            }
            let mut what = format!(
                "added {}",
                by_kind
                    .iter()
                    .map(|o| {
                        let edges = if o.edges.is_empty() { String::new() } else { format!(" with {} kept", plural(o.edges.len(), "edge")) };
                        format!("{} {} {}{edges}", o.points.len(), o.kind, one_or(o.points.len(), "point", "points"))
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            if not_number > 0 {
                what += &format!("; skipped {not_number_object} with no usable number (text that doesn't read as an elevation, or a non-finite coordinate)", not_number_object = plural(not_number, "object"));
            }
            if other > 0 && layer.is_none() {
                what += &format!("; skipped {} that {} {kind_text}", plural(other, "object"), one_or(other, "isn't", "aren't"));
            }
            objects.extend(by_kind);
            what
        };
        let def = Definition::Points { groups, breaklines, contours, objects, max_length, max_angle };
        let with = civil_engine::surface::SurfaceData { definition: def, ..s.clone() };
        let n = rebuild_surface(host, &p, &with, s.boundaries.clone(), s.edits.clone()).map_err(|e| if keep_edges && e.contains("crosses another one") { format!("{e}. Kept face and mesh edges may not cross each other or a breakline; add them with EDGES=off.") } else { e })?;
        p.save_surface(&n)?;
        host.push_undo(&undo_cmd("RD_SURFADDOBJ"));
        draw_surface(host, &p, &n);
        refresh_surface_profiles(host, &p, &n);
        host.bump_geometry();
        host.set_dirty();
        let count = match &n.definition {
            Definition::Points { objects, .. } => objects.iter().map(|o| o.points.len()).sum(),
            _ => 0,
        };
        host.push_info(&format!("Civil-OCS: surface '{}': {what}; {count_drawing_object_point} in all, {} triangles.", n.name, n.tin.triangles.len(), count_drawing_object_point = plural(count, "drawing-object point")));
        Ok(())
    });
}

/// The actions [`SurfAddObjDialog`] offers: the typed line's shape and the
/// label.
const ADDOBJ_ACTIONS: [(&str, &str); 3] = [("ADD", "Add drawing objects"), ("LIST", "List the object sets"), ("DEL", "Delete an object set")];

/// The kinds in dialog order: the typed word (empty: all five) and the label.
const ADDOBJ_KINDS: [(&str, &str); 6] = [
    ("", "All kinds"),
    ("POINTS", "Points"),
    ("BLOCKS", "Blocks"),
    ("TEXT", "Text"),
    ("FACES", "3D faces"),
    ("MESHES", "Meshes"),
];

/// A surface as [`SurfAddObjDialog`] lists it: its drawing-object sets, or
/// `None` when it isn't made from points.
#[derive(Debug, Clone, PartialEq)]
struct AddObjSurface {
    name: String,
    objects: Option<Vec<DrawingObjects>>,
}

impl AddObjSurface {
    fn label(&self) -> String {
        match &self.objects {
            None => format!("{} (not made from points)", self.name),
            Some(o) => format!("{} ({}, {})", self.name, plural(o.len(), "set"), plural(o.iter().map(|o| o.points.len()).sum::<usize>(), "point")),
        }
    }
}

/// Where [`SurfAddObjDialog`] is: showing the dialog, picking objects after
/// an OK that adds, or dispatched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AddObjStage {
    Form,
    Pick,
    Done,
}

/// What OK does with the values: dispatch the typed line now, or keep it
/// (without HANDLES) for the dispatch after the objects are picked.
enum AddObjOk {
    Dispatch(String),
    Pick(String),
}

/// The bare `RD_SURFADDOBJ` dialog: the surface (its object sets listed), the
/// action, the kind, LAYER, HANDLES, EDGES and the set number for a delete.
/// OK reads its line back through [`surf_add_obj_args`]. Adding with neither
/// LAYER nor HANDLES takes the objects here and dispatches once with
/// `HANDLES=`, not by a Dispatch into `start_interactive` (whose Enter the
/// host would cancel); Enter at the pick cancels. A refusal reopens the
/// dialog with the message and the values as given. Cancel changes nothing.
struct SurfAddObjDialog {
    surfaces: Vec<AddObjSurface>,
    /// For the full check on OK (`None` in tests: the listed sets).
    project: Option<Project>,
    /// `surfaces[surface]`.
    surface: usize,
    /// `ADDOBJ_ACTIONS[action]`.
    action: usize,
    /// `ADDOBJ_KINDS[kind]`.
    kind: usize,
    layer: String,
    handles: String,
    keep_edges: bool,
    /// The set number for a delete, or `*`.
    number: String,
    error: Option<String>,
    stage: AddObjStage,
    /// The typed arguments after OK (the kinds and options, without the
    /// surface name), for the pick's dispatch.
    rest: String,
    /// The objects picked after OK.
    picked: Vec<Handle>,
}

impl SurfAddObjDialog {
    fn new(surfaces: Vec<AddObjSurface>) -> Self {
        Self {
            surfaces,
            project: None,
            surface: 0,
            action: 0,
            kind: 0,
            layer: String::new(),
            handles: String::new(),
            keep_edges: false,
            number: String::new(),
            error: None,
            stage: AddObjStage::Form,
            rest: String::new(),
            picked: Vec::new(),
        }
    }

    /// `None` when the project has no surfaces.
    fn from_project(p: &Project) -> Option<Self> {
        let surfaces: Vec<AddObjSurface> = p
            .surfaces()
            .into_iter()
            .map(|s| AddObjSurface {
                objects: match &s.definition {
                    Definition::Points { objects, .. } => Some(objects.clone()),
                    _ => None,
                },
                name: s.name,
            })
            .collect();
        if surfaces.is_empty() {
            return None;
        }
        let mut d = Self::new(surfaces);
        d.project = Some(Project { name: p.name.clone(), dir: p.dir.clone() });
        Some(d)
    }

    /// Every surface's object sets, numbered as the typed LIST numbers them,
    /// each under its name. The host has no on-change hook, so this can't
    /// follow the chosen surface; listing them all keeps the numbers honest.
    fn objects_text(&self) -> String {
        let mut parts = Vec::new();
        for s in &self.surfaces {
            match &s.objects {
                None => parts.push(format!("'{}': not made from points (only those take drawing objects).", s.name)),
                Some(o) if o.is_empty() => parts.push(format!("'{}': no drawing objects.", s.name)),
                Some(o) => {
                    let mut t = format!("'{}' object sets ({}):", s.name, o.len());
                    for (k, o) in o.iter().enumerate() {
                        t.push_str(&format!("\n  {}", object_set_line(k, o)));
                    }
                    parts.push(t);
                }
            }
        }
        parts.join("\n")
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Add Data: Drawing Objects").width(520.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Adds drawing objects to a surface as data, saved with the project so a rebuild needs no drawing. With neither a layer nor handles, Apply then asks you to pick the objects in the drawing.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice {
            id: "surface".into(),
            label: "Surface:".into(),
            options: self.surfaces.iter().map(AddObjSurface::label).collect(),
            default_index: self.surface,
        })
        .with_control(DialogControl::InfoText { text: self.objects_text(), align_h: None })
        .with_control(DialogControl::Choice {
            id: "action".into(),
            label: "Action:".into(),
            options: ADDOBJ_ACTIONS.iter().map(|(_, l)| l.to_string()).collect(),
            default_index: self.action,
        })
        .with_control(DialogControl::Choice {
            id: "kind".into(),
            label: "Objects:".into(),
            options: ADDOBJ_KINDS.iter().map(|(_, l)| l.to_string()).collect(),
            default_index: self.kind,
        })
        .with_control(DialogControl::Text { id: "layer".into(), label: "Layer (add; optional):".into(), default: self.layer.clone() })
        .with_control(DialogControl::Text { id: "handles".into(), label: "Handles (add; optional):".into(), default: self.handles.clone() })
        .with_control(DialogControl::Checkbox { id: "edges".into(), label: "Maintain edges from objects (3D faces and meshes)".into(), default: self.keep_edges })
        .with_control(DialogControl::Text { id: "number".into(), label: "Set number (delete; * for all):".into(), default: self.number.clone() })
        .submit_label("Apply")
    }

    /// Keep the submitted values, then what OK does with them, or why the
    /// typed form would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<AddObjOk, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("DEL", "Set number"), ("LAYER", "Layer"), ("HANDLES", "Handles")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<AddObjOk, String> {
        let choice = |id: &str, n: usize, was: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => *index,
            _ => was,
        };
        self.surface = choice("surface", self.surfaces.len(), self.surface);
        self.action = choice("action", ADDOBJ_ACTIONS.len(), self.action);
        self.kind = choice("kind", ADDOBJ_KINDS.len(), self.kind);
        if let Some(DialogValue::Text(t)) = values.get("layer") {
            self.layer = t.trim().to_owned();
        }
        if let Some(DialogValue::Text(t)) = values.get("handles") {
            self.handles = t.trim().to_owned();
        }
        if let Some(DialogValue::Bool(b)) = values.get("edges") {
            self.keep_edges = *b;
        }
        if let Some(DialogValue::Text(t)) = values.get("number") {
            self.number = t.trim().to_owned();
        }
        let name = self.surfaces[self.surface].name.clone();
        // The typed line carries the surface as words.
        let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() || words != name || name.contains(['=', '#']) {
            return Err(format!("'{name}': the typed line can't carry this surface's name (single spaces, no = or #)"));
        }
        // The surface as it is now (or as listed, in the tests): it must be
        // made from points, and a delete needs its set count.
        let objects = match &self.project {
            Some(p) => match p.surface_stored(&name)?.definition {
                Definition::Points { objects, .. } => Some(objects),
                _ => None,
            },
            None => self.surfaces[self.surface].objects.clone(),
        };
        let Some(objects) = objects else {
            return Err(format!("Surface '{name}' isn't made from points; drawing objects can only be added to those for now."));
        };
        let action = ADDOBJ_ACTIONS[self.action].0;
        // What the typed line should read back as.
        let (mut want_list, mut want_del) = (false, None);
        let (mut want_kinds, mut want_layer, mut want_handles, mut want_edges) = (Vec::new(), None, None, false);
        let del = if action == "DEL" {
            let del = if self.number == "*" {
                "*".to_owned()
            } else {
                let k: usize = self.number.parse().ok().filter(|k| (1..=objects.len()).contains(k)).ok_or_else(|| {
                    if self.number.is_empty() {
                        format!("give the set number to delete (1 to {}; * for all)", objects.len())
                    } else {
                        format!("'{}': give a set number from 1 to {} (or * for all)", self.number, objects.len())
                    }
                })?;
                k.to_string()
            };
            Some(del)
        } else {
            None
        };
        let line = match action {
            "LIST" => {
                want_list = true;
                format!("RD_SURFADDOBJ {name} LIST")
            }
            "DEL" => {
                want_del = del.clone();
                format!("RD_SURFADDOBJ {name} DEL={}", del.as_deref().unwrap_or(""))
            }
            _ => {
                if !self.layer.is_empty() && !self.handles.is_empty() {
                    return Err("give LAYER or HANDLES, not both".into());
                }
                if self.layer.chars().any(char::is_whitespace) {
                    return Err(format!("layer '{}': the typed line can't carry a layer name with spaces", self.layer));
                }
                // Handles as typed may hold spaces after the commas (2A, 2B);
                // the typed line takes them comma-separated.
                let handles: Vec<&str> = self.handles.split(',').map(str::trim).filter(|h| !h.is_empty()).collect();
                if !self.handles.is_empty() && handles.is_empty() {
                    return Err(format!("'{}': give at least one object handle", self.handles));
                }
                for h in &handles {
                    if u64::from_str_radix(h.trim_start_matches('#'), 16).is_err() {
                        return Err(format!("bad handle '{h}'"));
                    }
                }
                let handles = handles.join(",");
                let kind = ADDOBJ_KINDS[self.kind].0;
                if !kind.is_empty() {
                    want_kinds = vec![kind_word(kind).expect("a kind word")];
                }
                want_layer = (!self.layer.is_empty()).then(|| self.layer.clone());
                want_handles = (!handles.is_empty()).then(|| handles.clone());
                want_edges = self.keep_edges;
                let opts: Vec<String> = [want_layer.as_ref().map(|l| format!("LAYER={l}")), want_handles.as_ref().map(|h| format!("HANDLES={h}")), self.keep_edges.then(|| "EDGES=on".to_owned())]
                    .into_iter()
                    .flatten()
                    .collect();
                self.rest = std::iter::once(kind).chain(opts.iter().map(String::as_str)).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
                format!("RD_SURFADDOBJ {} {name}", self.rest).trim_end().to_owned()
            }
        };
        // The typed parser must read back the surface, action and values the
        // dialog showed, not just any line: a word it takes for an option or
        // another surface, or whitespace it collapses, can't be carried.
        let names: Vec<String> = self.surfaces.iter().map(|s| s.name.clone()).collect();
        let read = match surf_add_obj_args(line.strip_prefix("RD_SURFADDOBJ ").unwrap(), &names) {
            Ok(read) => read,
            Err(_) => {
                return Err(format!("'{name}': the typed line can't carry this surface's name with the chosen action (it reads back as another surface, action or option)"));
            }
        };
        if read.name.as_deref() != Some(name.as_str()) || read.hex.is_some() || !read.unnamed.is_empty() {
            return Err(format!("'{name}': the typed line can't carry this surface's name with the chosen action (it reads back as another surface or option)"));
        }
        if read.layer != want_layer {
            return Err(format!("layer '{}': the typed line can't carry this layer name", self.layer));
        }
        if read.handles != want_handles {
            return Err(format!("handles '{}': the typed line can't carry these handles", self.handles));
        }
        if read.list != want_list || read.del != want_del || read.kinds != want_kinds || read.keep_edges != want_edges {
            return Err(format!("'{name}': the typed line can't carry the chosen action or options"));
        }
        if action == "ADD" && want_layer.is_none() && want_handles.is_none() {
            Ok(AddObjOk::Pick(self.rest.clone()))
        } else {
            Ok(AddObjOk::Dispatch(line))
        }
    }
}

impl InteractiveCommand for SurfAddObjDialog {
    fn prompt(&self) -> String {
        match self.stage {
            AddObjStage::Form => match &self.error {
                Some(e) => format!("RD_SURFADDOBJ  {e}. Fix the values:"),
                None => "RD_SURFADDOBJ  Drawing objects:".into(),
            },
            AddObjStage::Pick => {
                let kinds = if ADDOBJ_KINDS[self.kind].0.is_empty() { "points, blocks, text, faces, meshes" } else { ADDOBJ_KINDS[self.kind].1 };
                format!(
                    "RD_SURFADDOBJ  {}: select {} ({} picked), Enter to add them:",
                    self.surfaces[self.surface].name,
                    kinds.to_lowercase(),
                    self.picked.len()
                )
            }
            AddObjStage::Done => String::new(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// Enter keeps the dialog while it is open. After an add's OK it adds the
    /// picked objects (none: cancels), and it just ends after the dispatch.
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            AddObjStage::Form => CommandStep::NeedPoint,
            AddObjStage::Done => CommandStep::Done,
            AddObjStage::Pick if self.picked.is_empty() => CommandStep::Cancel,
            AddObjStage::Pick => {
                self.stage = AddObjStage::Done;
                let list: Vec<String> = self.picked.iter().map(|h| format!("{:X}", u64::from(*h))).collect();
                let rest = if self.rest.is_empty() { String::new() } else { format!("{} ", self.rest) };
                CommandStep::Dispatch(format!("RD_SURFADDOBJ {rest}HANDLES={} {}", list.join(","), self.surfaces[self.surface].name))
            }
        }
    }
    fn is_selection_gathering(&self) -> bool {
        self.stage == AddObjStage::Pick
    }
    fn accepts_drag_selection(&self) -> bool {
        self.stage == AddObjStage::Pick
    }
    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        if self.stage == AddObjStage::Pick {
            self.picked = handles;
        }
        CommandStep::NeedPoint
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == AddObjStage::Form).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = AddObjStage::Done;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(AddObjOk::Pick(rest)) => {
                // Keep the line and take the pick here: a Dispatch may not
                // lead into start_interactive, or the host's Enter cancels it.
                self.rest = rest;
                self.error = None;
                self.picked.clear();
                self.stage = AddObjStage::Pick;
                CommandStep::NeedPoint
            }
            Ok(AddObjOk::Dispatch(line)) => {
                self.stage = AddObjStage::Done;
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

/// Select points, blocks or text (picks or a window), Enter to add them.
pub(super) struct PickObjects {
    name: String,
    kinds: Vec<ObjectKind>,
    /// EDGES=on: sent back with the picks.
    keep_edges: bool,
    picked: Vec<Handle>,
}

impl PickObjects {
    fn kind_words(&self) -> String {
        self.kinds.iter().map(|k| k.to_string().to_uppercase()).collect::<Vec<_>>().join(" ")
    }
}

impl InteractiveCommand for PickObjects {
    fn prompt(&self) -> String {
        format!("RD_SURFADDOBJ  {}: select {} ({} picked), Enter to add them:", self.name, self.kind_words().to_lowercase().replace(' ', ", "), self.picked.len())
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    fn is_selection_gathering(&self) -> bool {
        true
    }
    fn accepts_drag_selection(&self) -> bool {
        true
    }
    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        self.picked = handles;
        CommandStep::NeedPoint
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.picked.is_empty() {
            return CommandStep::Cancel;
        }
        let list: Vec<String> = self.picked.iter().map(|h| format!("{:X}", u64::from(*h))).collect();
        let edges = if self.keep_edges { " EDGES=on" } else { "" };
        CommandStep::Dispatch(format!("RD_SURFADDOBJ {} HANDLES={}{edges} {}", self.kind_words(), list.join(","), self.name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocs_plugin_api::host::codec::entities::{Insert, Line, MText, Point as DxfPoint};

    #[test]
    fn objects_give_points_by_kind() {
        let mut pt = DxfPoint::new();
        pt.location = Vector3::new(10.0, 20.0, 101.5);
        let mut ins = Insert::new("TREE", Vector3::new(30.0, 40.0, 99.0));
        ins.rotation = 1.0;
        let txt = Text::with_value("102.25".to_string(), Vector3::new(50.0, 60.0, 0.0));
        let mut mt = MText::new();
        mt.value = r"{\H2.5;103.5}".into();
        mt.insertion_point = Vector3::new(70.0, 80.0, 5.0);
        let bad = Text::with_value("EL ?".to_string(), Vector3::new(1.0, 2.0, 0.0));
        let line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(1.0, 1.0, 1.0));
        let all = KINDS;
        // [northing, easting, z]: northing is the drawing's y.
        assert_eq!(object_point(&EntityType::Point(pt.clone()), &all), Ok((ObjectKind::Points, [20.0, 10.0, 101.5])));
        assert_eq!(object_point(&EntityType::Insert(ins.clone()), &all), Ok((ObjectKind::Blocks, [40.0, 30.0, 99.0])));
        assert_eq!(object_point(&EntityType::Text(txt.clone()), &all), Ok((ObjectKind::Text, [60.0, 50.0, 102.25])));
        // The text's value, not its insertion z.
        assert_eq!(object_point(&EntityType::MText(Box::new(mt)), &all), Ok((ObjectKind::Text, [80.0, 70.0, 103.5])));
        assert_eq!(object_point(&EntityType::Text(bad), &all), Err(Skip::NotNumber));
        assert_eq!(object_point(&EntityType::Line(line), &all), Err(Skip::Kind));
        // Only the kinds asked for.
        assert_eq!(object_point(&EntityType::Point(pt), &[ObjectKind::Text]), Err(Skip::Kind));
        assert_eq!(object_point(&EntityType::Insert(ins), &[ObjectKind::Points, ObjectKind::Text]), Err(Skip::Kind));
        assert_eq!(object_point(&EntityType::Text(txt), &[ObjectKind::Blocks]), Err(Skip::Kind));
    }

    #[test]
    fn kind_words_parse() {
        for (w, k) in [("POINTS", ObjectKind::Points), ("point", ObjectKind::Points), ("Blocks", ObjectKind::Blocks), ("BLOCK", ObjectKind::Blocks), ("text", ObjectKind::Text), ("MTEXT", ObjectKind::Text)] {
            assert_eq!(kind_word(w), Some(k), "{w}");
        }
        for w in ["EG", "LIST", "", "solids"] {
            assert_eq!(kind_word(w), None, "{w}");
        }
    }

    #[test]
    fn picks_dispatch_with_handles() {
        let mut c = PickObjects { name: "EG 2".into(), kinds: vec![ObjectKind::Points, ObjectKind::Text], keep_edges: false, picked: Vec::new() };
        assert!(matches!(c.on_enter(), CommandStep::Cancel));
        c.on_selection_complete(vec![Handle::from(0x3Cu64), Handle::from(0x4Du64)]);
        assert!(c.prompt().contains("points, text (2 picked)"), "{}", c.prompt());
        let CommandStep::Dispatch(cmd) = c.on_enter() else { panic!("dispatch") };
        assert_eq!(cmd, "RD_SURFADDOBJ POINTS TEXT HANDLES=3C,4D EG 2");
    }

    #[test]
    fn surface_name_keeps_its_kind_words() {
        let names: Vec<String> = ["EG", "Site Points", "Text", "Site"].map(String::from).to_vec();
        let w = |t: &'static str| t.split_whitespace().collect::<Vec<_>>();
        // The longest run wins: 'Site Points', not 'Site' plus POINTS.
        assert_eq!(surface_words(&w("Site Points"), &names), Some(("Site Points".into(), vec![])));
        assert_eq!(surface_words(&w("BLOCKS site points TEXT"), &names), Some(("Site Points".into(), vec!["BLOCKS", "TEXT"])));
        assert_eq!(surface_words(&w("Text"), &names), Some(("Text".into(), vec![])));
        // The picks' re-dispatch: kinds first, the name last.
        assert_eq!(surface_words(&w("POINTS TEXT Site Points"), &names), Some(("Site Points".into(), vec!["POINTS", "TEXT"])));
        let (n, rest) = surface_words(&w("TEXT Text"), &names).unwrap();
        assert_eq!((n.as_str(), rest.len()), ("Text", 1));
        assert_eq!(kind_word(rest[0]), Some(ObjectKind::Text));
        assert_eq!(surface_words(&w("POINTS LIST"), &names), None);
        assert_eq!(surface_words(&w("Nowhere"), &names), None);
    }

    #[test]
    fn justified_text_stands_at_its_alignment_point() {
        let mut t = Text::with_value("101.5".to_string(), Vector3::new(10.0, 20.0, 0.0));
        t.alignment_point = Some(Vector3::new(14.0, 21.0, 0.0));
        // Left/baseline: the insertion point (the alignment point is ignored).
        assert_eq!(object_point(&EntityType::Text(t.clone()), &KINDS), Ok((ObjectKind::Text, [20.0, 10.0, 101.5])));
        for (h, v) in [
            (TextHorizontalAlignment::Center, TextVerticalAlignment::Baseline),
            (TextHorizontalAlignment::Right, TextVerticalAlignment::Baseline),
            (TextHorizontalAlignment::Middle, TextVerticalAlignment::Baseline),
            (TextHorizontalAlignment::Left, TextVerticalAlignment::Middle),
            (TextHorizontalAlignment::Left, TextVerticalAlignment::Top),
        ] {
            let mut j = t.clone();
            (j.horizontal_alignment, j.vertical_alignment) = (h, v);
            assert_eq!(object_point(&EntityType::Text(j.clone()), &KINDS), Ok((ObjectKind::Text, [21.0, 14.0, 101.5])), "{h:?} {v:?}");
            // No alignment point stored: the insertion point.
            j.alignment_point = None;
            assert_eq!(object_point(&EntityType::Text(j), &KINDS), Ok((ObjectKind::Text, [20.0, 10.0, 101.5])));
        }
    }

    #[test]
    fn several_surfaces_pick_one_then_rerun() {
        // With no name and several surfaces the command starts this pick.
        let mut c = PickSurface { command: "RD_SURFADDOBJ", args: "POINTS LAYER=SPOTS".into() };
        assert!(c.needs_object_pick());
        let CommandStep::Dispatch(cmd) = c.on_object_pick(Handle::from(0x2Au64), [0.0; 3]) else { panic!("dispatch") };
        assert_eq!(cmd, "RD_SURFADDOBJ POINTS LAYER=SPOTS #2A");
        // The re-run reads the pick as the surface, the rest unchanged.
        let (opts, hex, rest) = split_args(cmd.trim_start_matches("RD_SURFADDOBJ"));
        assert_eq!((opts, hex.as_deref(), rest.as_str()), (vec![("LAYER".to_string(), "SPOTS".to_string())], Some("2A"), "POINTS"));
    }

    #[test]
    fn faces_and_meshes_give_their_rings() {
        use ocs_plugin_api::host::codec::entities::{Face3D, PolyfaceMesh, PolygonMeshEntity, PolygonMeshFlags, PolygonMeshVertex};
        let v = |x: f64, y: f64, z: f64| Vector3::new(x, y, z);
        // A 3D face drawn as a triangle: the fourth corner repeats the third.
        let f = Face3D::triangle(v(0.0, 0.0, 1.0), v(10.0, 0.0, 2.0), v(0.0, 10.0, 3.0));
        let (k, rings) = object_faces(&EntityType::Face3D(f.clone()), &KINDS).unwrap();
        assert_eq!(k, ObjectKind::Faces);
        assert_eq!(rings, vec![vec![[0.0, 0.0, 1.0], [0.0, 10.0, 2.0], [10.0, 0.0, 3.0], [10.0, 0.0, 3.0]]]);
        let o = DrawingObjects::from_faces(k, &rings, true);
        assert_eq!((o.points.len(), o.edges.len()), (3, 3));
        // A polyface mesh: two triangles on four vertices (1-based indices).
        let mut pm = PolyfaceMesh::new();
        for (x, y) in [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)] {
            pm.add_vertex_xyz(x, y, x + y);
        }
        pm.add_triangle(1, 2, 3);
        pm.add_triangle(1, 3, 4);
        let (k, rings) = object_faces(&EntityType::PolyfaceMesh(pm), &KINDS).unwrap();
        assert_eq!((k, rings.len()), (ObjectKind::Meshes, 2));
        assert_eq!(rings[1], vec![[0.0, 0.0, 0.0], [10.0, 10.0, 20.0], [10.0, 0.0, 10.0]]);
        let o = DrawingObjects::from_faces(k, &rings, true);
        // 4 vertices; 5 sides, the diagonal shared.
        assert_eq!((o.points.len(), o.edges.len()), (4, 5));
        // A 2 x 3 polygon mesh: 2 quads; closed in N, a third wraps round.
        let mut gm = PolygonMeshEntity::new();
        (gm.m_vertex_count, gm.n_vertex_count) = (2, 3);
        for i in 0..2 {
            for j in 0..3 {
                gm.vertices.push(PolygonMeshVertex::at(v(j as f64, i as f64, 5.0)));
            }
        }
        let (k, rings) = object_faces(&EntityType::PolygonMesh(gm.clone()), &KINDS).unwrap();
        assert_eq!((k, rings.len()), (ObjectKind::Meshes, 2));
        assert_eq!(rings[0], vec![[0.0, 0.0, 5.0], [0.0, 1.0, 5.0], [1.0, 1.0, 5.0], [1.0, 0.0, 5.0]]);
        gm.flags |= PolygonMeshFlags::CLOSED_N;
        assert_eq!(object_faces(&EntityType::PolygonMesh(gm.clone()), &KINDS).unwrap().1.len(), 3);
        // Too few vertices for its size: no faces, not a panic.
        gm.vertices.truncate(4);
        assert!(object_faces(&EntityType::PolygonMesh(gm), &KINDS).unwrap().1.is_empty());
        // Only the kinds asked for; points are not faces.
        assert_eq!(object_faces(&EntityType::Face3D(f.clone()), &[ObjectKind::Meshes]), Err(Skip::Kind));
        assert_eq!(object_point(&EntityType::Face3D(f), &KINDS), Err(Skip::Kind));
        for (w, k) in [("FACES", ObjectKind::Faces), ("3dface", ObjectKind::Faces), ("mesh", ObjectKind::Meshes)] {
            assert_eq!(kind_word(w), Some(k), "{w}");
        }
    }

    #[test]
    fn picks_keep_edges_on() {
        let mut c = PickObjects { name: "EG".into(), kinds: vec![ObjectKind::Faces], keep_edges: true, picked: Vec::new() };
        c.on_selection_complete(vec![Handle::from(0x1Fu64)]);
        let CommandStep::Dispatch(cmd) = c.on_enter() else { panic!("dispatch") };
        assert_eq!(cmd, "RD_SURFADDOBJ FACES HANDLES=1F EDGES=on EG");
        assert_eq!(parse_on_off("EDGES", "OFF"), Ok(false));
        assert!(parse_on_off("EDGES", "maybe").is_err());
    }

    fn objects(kind: ObjectKind, n: usize) -> DrawingObjects {
        DrawingObjects { kind, points: (0..n).map(|k| [k as f64, k as f64, k as f64]).collect(), edges: Vec::new(), source: None }
    }

    fn point_surface(name: &str, objects: Vec<DrawingObjects>) -> civil_engine::surface::SurfaceData {
        use civil_engine::surface::{Definition, SurfaceData, Tin};
        SurfaceData {
            name: name.into(),
            desc: None,
            definition: Definition::Points { groups: Vec::new(), breaklines: Vec::new(), contours: Vec::new(), objects, max_length: 500.0, max_angle: 180.0 },
            style: Default::default(),
            edits: vec![],
            boundaries: vec![],
            base: None,
            tin: Tin { vertices: vec![], triangles: vec![] },
        }
    }

    fn tin_surface(name: &str) -> civil_engine::surface::SurfaceData {
        use civil_engine::surface::{Definition, SurfaceData, Tin};
        SurfaceData {
            name: name.into(),
            desc: None,
            definition: Definition::Tin,
            style: Default::default(),
            edits: vec![],
            boundaries: vec![],
            base: None,
            tin: Tin { vertices: vec![], triangles: vec![] },
        }
    }

    fn addobj_surface(name: &str, objects: Option<Vec<DrawingObjects>>) -> AddObjSurface {
        AddObjSurface { name: name.into(), objects }
    }

    /// EG (points and faces), a TIN that takes none, and one with no sets.
    fn addobj_dialog() -> SurfAddObjDialog {
        SurfAddObjDialog::new(vec![
            addobj_surface("EG", Some(vec![objects(ObjectKind::Points, 2), objects(ObjectKind::Faces, 3)])),
            addobj_surface("Tin", None),
            addobj_surface("Bare", Some(vec![])),
        ])
    }

    #[allow(clippy::too_many_arguments)]
    fn addobj_submit(d: &mut SurfAddObjDialog, surface: usize, action: usize, kind: usize, layer: &str, handles: &str, edges: bool, number: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("surface".to_string(), DialogValue::Choice { index: surface, text: String::new() }),
            ("action".to_string(), DialogValue::Choice { index: action, text: ADDOBJ_ACTIONS[action].1.into() }),
            ("kind".to_string(), DialogValue::Choice { index: kind, text: ADDOBJ_KINDS[kind].1.into() }),
            ("layer".to_string(), DialogValue::Text(layer.into())),
            ("handles".to_string(), DialogValue::Text(handles.into())),
            ("edges".to_string(), DialogValue::Bool(edges)),
            ("number".to_string(), DialogValue::Text(number.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    #[allow(clippy::too_many_arguments)]
    fn addobj_line(d: &mut SurfAddObjDialog, surface: usize, action: usize, kind: usize, layer: &str, handles: &str, edges: bool, number: &str) -> String {
        match addobj_submit(d, surface, action, kind, layer, handles, edges, number) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}: {:?}", d.error),
        }
    }

    /// OK must not dispatch an add with no LAYER or HANDLES: a Dispatch may
    /// not lead into the pick, or the host's Enter would cancel it. It opens
    /// the pick, then one dispatch.
    fn addobj_pick(d: &mut SurfAddObjDialog, surface: usize, kind: usize, edges: bool, picked: &[u64]) -> String {
        let step = addobj_submit(d, surface, 0, kind, "", "", edges, "");
        assert!(matches!(step, CommandStep::NeedPoint), "OK must not dispatch before the pick: {step:?}");
        assert!(d.modal_dialog().is_none(), "the dialog closes at OK");
        assert!(d.is_selection_gathering() && d.accepts_drag_selection(), "the pick follows OK");
        let handles: Vec<Handle> = picked.iter().map(|h| Handle::from(*h)).collect();
        let _ = d.on_selection_complete(handles);
        match d.on_enter() {
            CommandStep::Dispatch(l) => {
                assert!(matches!(d.on_enter(), CommandStep::Done), "one dispatch only");
                l
            }
            other => panic!("expected a dispatch after the pick, got {other:?}"),
        }
    }

    fn info(def: &DialogDef) -> Vec<String> {
        def.rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::InfoText { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    fn choice_shown(def: &DialogDef, id: &str) -> (Vec<String>, usize) {
        match def.rows.iter().flat_map(|r| r.controls.iter()).find(|c| c.id() == Some(id)) {
            Some(DialogControl::Choice { options, default_index, .. }) => (options.clone(), *default_index),
            other => panic!("no choice {id}: {other:?}"),
        }
    }

    fn text_shown(def: &DialogDef, id: &str) -> String {
        match def.rows.iter().flat_map(|r| r.controls.iter()).find(|c| c.id() == Some(id)) {
            Some(DialogControl::Text { default, .. }) => default.clone(),
            other => panic!("no text {id}: {other:?}"),
        }
    }

    fn checkbox_shown(def: &DialogDef, id: &str) -> bool {
        match def.rows.iter().flat_map(|r| r.controls.iter()).find(|c| c.id() == Some(id)) {
            Some(DialogControl::Checkbox { default, .. }) => *default,
            other => panic!("no checkbox {id}: {other:?}"),
        }
    }

    /// The surfaces with their sets, the action, the kind, the fields and
    /// every surface's numbered sets; a project's stored surfaces are listed.
    #[test]
    fn surf_add_obj_dialog_fill() {
        let d = addobj_dialog();
        assert_eq!((d.surface, d.action, d.kind), (0, 0, 0));
        assert_eq!((d.layer.as_str(), d.handles.as_str(), d.keep_edges, d.number.as_str()), ("", "", false, ""));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Add Data: Drawing Objects", "Apply"));
        assert_eq!(
            choice_shown(&def, "surface"),
            (vec!["EG (2 sets, 5 points)".to_string(), "Tin (not made from points)".into(), "Bare (0 sets, 0 points)".into()], 0)
        );
        assert_eq!(choice_shown(&def, "action").0, ["Add drawing objects", "List the object sets", "Delete an object set"]);
        assert_eq!(choice_shown(&def, "kind").0, ["All kinds", "Points", "Blocks", "Text", "3D faces", "Meshes"]);
        assert_eq!(text_shown(&def, "layer"), "");
        assert_eq!(text_shown(&def, "handles"), "");
        assert!(!checkbox_shown(&def, "edges"));
        assert_eq!(text_shown(&def, "number"), "");
        let all = info(&def).join("|");
        assert!(all.contains("'EG' object sets (2):\n  1: points, 2 points\n  2: faces, 3 points"), "{all}");
        assert!(all.contains("'Tin': not made from points"), "{all}");
        assert!(all.contains("'Bare': no drawing objects."), "{all}");
        assert!(all.contains("saved with the project"), "{all}");

        // No surfaces: no dialog. A project's stored surfaces are listed
        // with their sets; a surface not made from points says so.
        let p = crate::project::tests::temp_project("surfaddobjfill");
        assert!(SurfAddObjDialog::from_project(&p).is_none());
        p.save_surface(&point_surface("EG", vec![objects(ObjectKind::Text, 4)])).unwrap();
        p.save_surface(&tin_surface("Tin")).unwrap();
        let d = SurfAddObjDialog::from_project(&p).unwrap();
        assert_eq!(choice_shown(&d.modal_dialog().unwrap(), "surface").0, ["EG (1 set, 4 points)", "Tin (not made from points)"]);
    }

    /// Add by layer or handles, list and delete dispatch the typed line at
    /// OK; the new shared parser reads back exactly the surface, action and
    /// values shown.
    #[test]
    fn surf_add_obj_dialog_lines() {
        let names = |d: &SurfAddObjDialog| d.surfaces.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        let cases = [
            // (surface, action, kind, layer, handles, edges, number, line)
            (0, 0, 1, "SPOTS", "", false, "", "RD_SURFADDOBJ POINTS LAYER=SPOTS EG"),
            (0, 0, 0, "", "2A,2B", false, "", "RD_SURFADDOBJ HANDLES=2A,2B EG"),
            (0, 0, 4, "SPOTS", "", true, "", "RD_SURFADDOBJ FACES LAYER=SPOTS EDGES=on EG"),
            (0, 0, 2, "", "#3C", false, "", "RD_SURFADDOBJ BLOCKS HANDLES=#3C EG"),
            (0, 1, 0, "", "", false, "", "RD_SURFADDOBJ EG LIST"),
            (0, 2, 0, "", "", false, "2", "RD_SURFADDOBJ EG DEL=2"),
            (0, 2, 0, "", "", false, "*", "RD_SURFADDOBJ EG DEL=*"),
        ];
        for (surface, action, kind, layer, handles, edges, number, want) in cases {
            let mut d = addobj_dialog();
            assert_eq!(addobj_line(&mut d, surface, action, kind, layer, handles, edges, number), want);
            assert!(d.modal_dialog().is_none(), "closed after OK");
            assert!(matches!(d.on_enter(), CommandStep::Done));
            let a = surf_add_obj_args(want.strip_prefix("RD_SURFADDOBJ ").unwrap(), &names(&d)).unwrap();
            assert_eq!(a.name.as_deref(), Some("EG"), "{want}");
            assert_eq!(a.hex, None, "{want}");
            assert_eq!(a.list, action == 1, "{want}");
            assert_eq!(a.del.as_deref(), (action == 2).then_some(number).filter(|n| !n.is_empty()), "{want}");
            let kword = ADDOBJ_KINDS[kind].0;
            let want_kinds: Vec<ObjectKind> = if kword.is_empty() { Vec::new() } else { vec![kind_word(kword).unwrap()] };
            assert_eq!(a.kinds, want_kinds, "{want}");
            assert_eq!(a.layer.as_deref(), (!layer.is_empty()).then_some(layer), "{want}");
            assert_eq!(a.handles.as_deref(), (!handles.is_empty()).then_some(handles), "{want}");
            assert_eq!(a.keep_edges, edges, "{want}");
        }
        // A surface name with spaces rides as words.
        let mut d = SurfAddObjDialog::new(vec![addobj_surface("Finished Grade", Some(vec![objects(ObjectKind::Text, 1)]))]);
        let line = addobj_line(&mut d, 0, 0, 3, "SPOTS", "", false, "");
        assert_eq!(line, "RD_SURFADDOBJ TEXT LAYER=SPOTS Finished Grade");
        assert_eq!(surf_add_obj_args(line.strip_prefix("RD_SURFADDOBJ ").unwrap(), &["Finished Grade".to_string()]).unwrap().name.as_deref(), Some("Finished Grade"));

        // Handles as people type them: spaces after the commas, blank items
        // dropped. The field keeps the text; the line is normalised.
        for (handles, want) in [
            ("2A, 2B", "RD_SURFADDOBJ HANDLES=2A,2B EG"),
            ("2A, ,2B", "RD_SURFADDOBJ HANDLES=2A,2B EG"),
            ("#3C , 4D", "RD_SURFADDOBJ HANDLES=#3C,4D EG"),
        ] {
            let mut d = addobj_dialog();
            assert_eq!(addobj_line(&mut d, 0, 0, 0, "", handles, false, ""), want);
            assert_eq!(d.handles, handles);
        }
        // A layer holding = or # still rides as one LAYER= value.
        for layer in ["A=B", "#x"] {
            let mut d = addobj_dialog();
            let line = addobj_line(&mut d, 0, 0, 1, layer, "", false, "");
            assert_eq!(line, format!("RD_SURFADDOBJ POINTS LAYER={layer} EG"));
            let a = surf_add_obj_args(line.strip_prefix("RD_SURFADDOBJ ").unwrap(), &["EG".to_string()]).unwrap();
            assert_eq!((a.name.as_deref(), a.layer.as_deref()), (Some("EG"), Some(layer)), "{line}");
        }

        // The typed form is unchanged: case, repeated and combined options,
        // several kinds, a picked surface, and the unnamed words.
        let names = ["EG", "Site Points", "Text"].map(String::from).to_vec();
        let a = surf_add_obj_args("eg points text edges=OFF layer=spots", &names).unwrap();
        assert_eq!((a.name.as_deref(), a.kinds.clone(), a.keep_edges), (Some("EG"), vec![ObjectKind::Points, ObjectKind::Text], false));
        assert_eq!((a.layer.as_deref(), a.handles, a.del, a.list), (Some("spots"), None, None, false));
        assert_eq!(surf_add_obj_args("POINTS Site Points", &names).unwrap().name.as_deref(), Some("Site Points"));
        assert_eq!(surf_add_obj_args("POINTS Site Points", &names).unwrap().kinds, vec![ObjectKind::Points]);
        assert_eq!(surf_add_obj_args("Text", &names).unwrap().name.as_deref(), Some("Text"));
        let a = surf_add_obj_args("#2A POINTS", &names).unwrap();
        assert_eq!((a.name, a.hex.as_deref(), a.kinds), (None, Some("2A"), vec![ObjectKind::Points]));
        let a = surf_add_obj_args("Nowhere", &names).unwrap();
        assert_eq!((a.name, a.unnamed.as_str(), a.kinds), (None, "Nowhere", Vec::new()));
        let a = surf_add_obj_args("POINTS", &names).unwrap();
        assert_eq!((a.name, a.unnamed.as_str(), a.kinds), (None, "", vec![ObjectKind::Points]));
        assert_eq!(
            surf_add_obj_args("EG STEP=5", &names).unwrap_err(),
            "Unknown option 'STEP' (LAYER, HANDLES, DEL, EDGES; POINTS, BLOCKS, TEXT, FACES or MESHES; or LIST)"
        );
        assert_eq!(surf_add_obj_args("EG EDGES=maybe", &names).unwrap_err(), "EDGES=maybe: use on or off");
        assert!(surf_add_obj_args("#2A EG", &names).unwrap_err().contains("'EG' isn't POINTS, BLOCKS, TEXT, FACES, MESHES or LIST"));
        assert!(surf_add_obj_args("EG WALLS", &names).unwrap_err().contains("'WALLS' isn't POINTS"));
    }

    /// With neither LAYER nor HANDLES the dialog picks the objects itself and
    /// dispatches the typed line once with HANDLES=; Enter with nothing
    /// picked cancels.
    #[test]
    fn surf_add_obj_dialog_pick() {
        let mut d = addobj_dialog();
        assert_eq!(addobj_pick(&mut d, 0, 1, false, &[0x3C, 0x4D]), "RD_SURFADDOBJ POINTS HANDLES=3C,4D EG");
        // The prompt says what to pick.
        let mut d = addobj_dialog();
        assert!(matches!(addobj_submit(&mut d, 0, 0, 0, "", "", true, ""), CommandStep::NeedPoint));
        assert_eq!(d.prompt(), "RD_SURFADDOBJ  EG: select points, blocks, text, faces, meshes (0 picked), Enter to add them:");
        let _ = d.on_selection_complete(vec![Handle::from(0x1Fu64)]);
        assert_eq!(d.prompt(), "RD_SURFADDOBJ  EG: select points, blocks, text, faces, meshes (1 picked), Enter to add them:");
        match d.on_enter() {
            CommandStep::Dispatch(l) => assert_eq!(l, "RD_SURFADDOBJ EDGES=on HANDLES=1F EG"),
            other => panic!("expected a dispatch, got {other:?}"),
        }
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // Enter with nothing picked cancels.
        let mut d = addobj_dialog();
        assert!(matches!(addobj_submit(&mut d, 0, 0, 1, "", "", false, ""), CommandStep::NeedPoint));
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        assert!(d.modal_dialog().is_none());
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn surf_add_obj_dialog_bad_and_cancel() {
        // A delete needs a number in range, or *.
        let mut d = addobj_dialog();
        for (number, want) in [("", "give the set number"), ("x", "from 1 to 2"), ("0", "from 1 to 2"), ("3", "from 1 to 2")] {
            assert!(matches!(addobj_submit(&mut d, 0, 2, 0, "", "", false, number), CommandStep::NeedPoint), "{number:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{number:?}: {:?}", d.error);
            assert_eq!(d.number, number.trim());
            let def = d.modal_dialog().unwrap();
            assert!(info(&def).iter().any(|t| t.starts_with("Not applied:")));
            assert_eq!(text_shown(&def, "number"), number.trim());
        }
        // A surface with no sets can still delete all.
        let mut d = addobj_dialog();
        assert!(matches!(addobj_submit(&mut d, 2, 2, 0, "", "", false, "1"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("from 1 to 0"), "{:?}", d.error);
        assert_eq!(addobj_line(&mut d, 2, 2, 0, "", "", false, "*"), "RD_SURFADDOBJ Bare DEL=*");

        // Only surfaces made from points take drawing objects.
        for action in 0..3 {
            let mut d = addobj_dialog();
            assert!(matches!(addobj_submit(&mut d, 1, action, 0, "", "", false, "1"), CommandStep::NeedPoint), "{action}");
            assert!(d.error.as_deref().unwrap().contains("isn't made from points"), "{action}: {:?}", d.error);
        }

        // LAYER and HANDLES together, a layer with spaces, a bad handle.
        let mut d = addobj_dialog();
        for (layer, handles, want) in [
            ("SPOTS", "2A", "not both"),
            ("My Layer", "", "can't carry a layer name with spaces"),
            ("", "XYZ", "bad handle 'XYZ'"),
            ("", "2A 2B", "bad handle '2A 2B'"),
        ] {
            assert!(matches!(addobj_submit(&mut d, 0, 0, 1, layer, handles, false, ""), CommandStep::NeedPoint), "{layer:?} {handles:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{layer:?} {handles:?}: {:?}", d.error);
            assert_eq!((d.layer.as_str(), d.handles.as_str()), (layer, handles));
        }
        // A handle list with no handle in it is refused, not dispatched with
        // the dialog gone; the field keeps what was typed.
        for handles in [",", " , "] {
            let mut d = addobj_dialog();
            assert!(matches!(addobj_submit(&mut d, 0, 0, 0, "", handles, false, ""), CommandStep::NeedPoint), "{handles:?}");
            assert!(d.error.as_deref().unwrap().contains("give at least one object handle"), "{handles:?}: {:?}", d.error);
            assert_eq!(text_shown(&d.modal_dialog().unwrap(), "handles"), handles.trim());
        }

        // A surface name the typed line can't carry: whitespace it collapses,
        // or a word it reads as an option or a pick.
        for name in ["A  B", "A\tB", "A=B", "#2A"] {
            let mut d = SurfAddObjDialog::new(vec![addobj_surface(name, Some(vec![objects(ObjectKind::Points, 1)]))]);
            assert!(matches!(addobj_submit(&mut d, 0, 1, 0, "", "", false, ""), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
            assert_eq!(d.surfaces[0].name, name);
        }
        // Another surface named like a kind wins the words: the line would
        // read 'Points' as the surface, not 'Site'.
        let mut d = SurfAddObjDialog::new(vec![
            addobj_surface("Points", Some(vec![objects(ObjectKind::Points, 1)])),
            addobj_surface("Site", Some(vec![objects(ObjectKind::Points, 1)])),
        ]);
        assert!(matches!(addobj_submit(&mut d, 1, 0, 1, "", "2A", false, ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("can't carry"), "{:?}", d.error);

        // The set count is read from the project when OK is pressed, and a
        // surface that stopped being made from points is refused.
        let p = crate::project::tests::temp_project("surfaddobjnames");
        p.save_surface(&point_surface("EG", vec![objects(ObjectKind::Points, 1)])).unwrap();
        let mut d = SurfAddObjDialog::from_project(&p).unwrap();
        p.save_surface(&point_surface("EG", vec![objects(ObjectKind::Points, 1), objects(ObjectKind::Faces, 2)])).unwrap();
        assert!(matches!(addobj_submit(&mut d, 0, 2, 0, "", "", false, "3"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("from 1 to 2"), "{:?}", d.error);
        assert_eq!(addobj_line(&mut d, 0, 2, 0, "", "", false, "2"), "RD_SURFADDOBJ EG DEL=2");
        p.save_surface(&tin_surface("EG")).unwrap();
        assert!(matches!(addobj_submit(&mut d, 0, 0, 0, "", "2A", false, ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("isn't made from points"), "{:?}", d.error);

        // Cancel: nothing dispatched.
        let mut d = addobj_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// Bad typed arguments to `RD_SURFADDOBJ`, and its word readers: refused
    /// or ignored with a message, never a panic.
    #[test]
    fn bad_surface_object_arguments_are_refused() {
        let names = ["Main St".to_string(), "EG".to_string()];
        assert!(surf_add_obj_args("X=1", &names).is_err());
        assert!(surf_add_obj_args("EDGES=maybe", &names).is_err());
        assert!(surf_add_obj_args("EG POINTS HANDLES=nothex", &names).is_ok());
        // LAYER and HANDLES together: the dialog refuses both, the typed
        // line must too instead of letting HANDLES quietly win.
        let both = surf_add_obj_args("EG POINTS LAYER=spots HANDLES=2A", &names).unwrap_err();
        assert!(both.contains("LAYER or HANDLES, not both"), "{both}");
        assert_eq!(surface_words(&["main", "st"], &names).unwrap().0, "Main St");
        for a in ["", " ", "=", "==", "#", "#zz", "\u{feff}", "é=1", "A=B=C", "--", "\u{0}"] {
            let _ = surf_add_obj_args(a, &names);
            assert!(parse_on_off("X", a).is_err(), "parse_on_off({a:?})");
            let _ = kind_word(a);
            let _ = surface_words(&[a], &names);
        }
    }
}
