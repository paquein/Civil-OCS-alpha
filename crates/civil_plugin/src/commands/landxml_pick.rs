// SPDX-License-Identifier: GPL-3.0-or-later
//! Choosing what `RD_LANDXMLIMPORT` takes from a file (Civil 3D's Import
//! LandXML tree): the typed `ONLY=` / `KINDS=` options, the list of what a
//! file holds, the filter that keeps the chosen part, and the picker
//! dialog the ribbon button opens (`RD_LANDXMLIMPORT PICK <file>`).

use super::profile::tick_rows;
use super::*;
use crate::project::Project;
use civil_landxml::LandXml;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use std::collections::HashMap;

/// The kinds `KINDS=` names.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Kinds {
    pub alignments: bool,
    pub profiles: bool,
    pub surfaces: bool,
    pub points: bool,
}

impl Kinds {
    const ALL: Kinds = Kinds { alignments: true, profiles: true, surfaces: true, points: true };

    fn parse(list: &str) -> Result<Kinds, String> {
        let mut k = Kinds { alignments: false, profiles: false, surfaces: false, points: false };
        for word in list.split(',').filter(|w| !w.is_empty()) {
            match word.to_ascii_uppercase().as_str() {
                "ALIGNMENTS" | "ALIGNMENT" => k.alignments = true,
                "PROFILES" | "PROFILE" => k.profiles = true,
                "SURFACES" | "SURFACE" => k.surfaces = true,
                "POINTS" | "POINT" => k.points = true,
                _ => return Err(format!("KINDS={list}: '{word}' is not a kind (alignments, profiles, surfaces, points).")),
            }
        }
        if k == (Kinds { alignments: false, profiles: false, surfaces: false, points: false }) {
            return Err("KINDS= needs at least one of alignments, profiles, surfaces, points.".into());
        }
        Ok(k)
    }
}

/// `RD_LANDXMLIMPORT [PICK] <file> [ONLY=…] [KINDS=…]`, read.
#[derive(Debug, PartialEq)]
pub(super) struct ImportArgs {
    /// The ribbon button's form: show the picker (never with an option).
    pub pick: bool,
    pub file: String,
    /// `ONLY=` entries, as typed (still encoded).
    pub only: Option<Vec<String>>,
    pub kinds: Option<Kinds>,
}

/// The path may hold spaces, so the options are read from the end of the
/// line: every trailing word that starts `ONLY=` or `KINDS=`.
pub(super) fn parse_args(args: &str) -> Result<ImportArgs, String> {
    let mut rest = args.trim();
    let (mut only, mut kinds) = (None, None);
    while let Some((head, last)) = rest.rsplit_once(char::is_whitespace) {
        let up = last.to_ascii_uppercase();
        if up.starts_with("ONLY=") {
            if only.is_some() {
                return Err("ONLY= given twice".into());
            }
            let names: Vec<String> = last[5..].split(',').filter(|n| !n.is_empty()).map(str::to_owned).collect();
            if names.is_empty() {
                return Err("ONLY= needs at least one name.".into());
            }
            only = Some(names);
        } else if up.starts_with("KINDS=") {
            if kinds.is_some() {
                return Err("KINDS= given twice".into());
            }
            kinds = Some(Kinds::parse(&last[6..])?);
        } else {
            break;
        }
        rest = head.trim_end();
    }
    let mut pick = false;
    if let Some((first, file)) = rest.split_once(char::is_whitespace) {
        if first.eq_ignore_ascii_case("PICK") && !file.trim().is_empty() {
            pick = only.is_none() && kinds.is_none();
            rest = file.trim();
        }
    }
    Ok(ImportArgs { pick, file: rest.to_owned(), only, kinds })
}

/// What one tick stands for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum ItemKind {
    Alignment,
    Surface,
    /// A named point group.
    Group,
    /// The points in no group (every point of a file without groups).
    Loose,
}

impl ItemKind {
    /// The three headings of the dialog.
    fn class(self) -> usize {
        match self {
            ItemKind::Alignment => 0,
            ItemKind::Surface => 1,
            ItemKind::Group | ItemKind::Loose => 2,
        }
    }
    fn prefix(self) -> &'static str {
        match self {
            ItemKind::Alignment => "A",
            ItemKind::Surface => "S",
            ItemKind::Group => "G",
            ItemKind::Loose => "P",
        }
    }
    fn from_prefix(p: &str) -> Option<ItemKind> {
        Some(match p.to_ascii_uppercase().as_str() {
            "A" | "ALIGNMENT" => ItemKind::Alignment,
            "S" | "SURFACE" => ItemKind::Surface,
            "G" | "GROUP" => ItemKind::Group,
            "P" | "POINTS" => ItemKind::Loose,
            _ => return None,
        })
    }
}

const CLASSES: [&str; 3] = ["Alignments", "Surfaces", "Points"];

/// One importable thing of a file.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Item {
    pub kind: ItemKind,
    /// As the file names it (`*` for [`ItemKind::Loose`]).
    pub name: String,
    /// Counts, for the list.
    pub detail: String,
    /// The project has one of this name already.
    pub exists: bool,
}

impl Item {
    /// Its `ONLY=` entry.
    pub fn token(&self) -> String {
        format!("{}:{}", self.kind.prefix(), encode(&self.name))
    }
    fn label(&self) -> String {
        let name = match self.kind {
            ItemKind::Loose => "Points in no group",
            _ => self.name.as_str(),
        };
        let note = match (self.exists, self.kind) {
            (false, _) | (_, ItemKind::Loose) => "",
            (true, ItemKind::Group) => ", adds to the existing group",
            (true, _) => ", will replace",
        };
        format!("{name} ({}{note})", self.detail)
    }
}

/// A name as one `ONLY=` word: `_` for spaces, `%2C` `%3A` `%25` for a
/// comma, colon and percent, which the list and the kind prefix split on.
pub(super) fn encode(name: &str) -> String {
    let mut out = String::new();
    for c in name.split_whitespace().collect::<Vec<_>>().join("_").chars() {
        match c {
            '%' => out += "%25",
            ',' => out += "%2C",
            ':' => out += "%3A",
            c => out.push(c),
        }
    }
    out
}

/// `%XX` (ASCII) back to its character; anything else stays.
pub(super) fn decode(word: &str) -> String {
    let b = word.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%' && i + 3 <= b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit()).then(|| u8::from_str_radix(&word[i + 1..i + 3], 16).ok()).flatten();
        match hex {
            Some(v) if v.is_ascii() => {
                out.push(v as char);
                i += 3;
            }
            _ => {
                let c = word[i..].chars().next().unwrap();
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    out
}

/// Names compare without case, a space and `_` alike (the typed lists
/// write `_` for a space, as the other commands do).
pub(super) fn norm(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join("_").to_lowercase()
}

/// A point's name in the file's groups.
fn point_ref(q: &civil_engine::points::CogoPoint) -> String {
    q.name.clone().unwrap_or_else(|| q.number.to_string())
}

/// What a file holds, in the dialog's order: alignments, surfaces, point
/// groups, then the points in no group. A name repeated in the file is
/// listed once (the import keeps the first). `p` marks the names the
/// project already has.
pub(super) fn items(x: &LandXml, p: Option<&Project>) -> Vec<Item> {
    let has = |names: &[String], n: &str| names.iter().any(|m| m.eq_ignore_ascii_case(n));
    let (mut p_aligns, mut p_surfs, mut p_groups) = (Vec::new(), Vec::new(), Vec::new());
    if let Some(p) = p {
        p_aligns = p.alignments().into_iter().filter_map(|a| a.name).collect();
        p_surfs = p.surfaces().into_iter().map(|s| s.name).collect();
        p_groups = p.points().map(|s| s.groups.into_iter().map(|g| g.name).collect()).unwrap_or_default();
    }
    let mut out: Vec<Item> = Vec::new();
    let listed = |out: &[Item], kind: ItemKind, n: &str| out.iter().any(|i| i.kind == kind && i.name.eq_ignore_ascii_case(n));
    for (ai, a) in x.alignments.iter().enumerate() {
        let name = a.name.clone().unwrap_or_else(|| "Alignment".into());
        if listed(&out, ItemKind::Alignment, &name) {
            continue;
        }
        let profiles = x.profile_owner.iter().filter(|o| **o == ai).count();
        let detail = match profiles {
            0 => "no profile".to_string(),
            1 => "1 profile".to_string(),
            n => format!("{n} profiles"),
        };
        out.push(Item { kind: ItemKind::Alignment, exists: has(&p_aligns, &name), name, detail });
    }
    for s in &x.surfaces {
        if listed(&out, ItemKind::Surface, &s.name) {
            continue;
        }
        let detail = format!("{} points, {} triangles", s.tin.vertices.len(), s.tin.triangles.len());
        out.push(Item { kind: ItemKind::Surface, exists: has(&p_surfs, &s.name), name: s.name.clone(), detail });
    }
    let mut grouped: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for (g, refs) in &x.point_groups {
        grouped.extend(refs.iter().map(String::as_str));
        if listed(&out, ItemKind::Group, g) {
            continue;
        }
        out.push(Item { kind: ItemKind::Group, exists: has(&p_groups, g), name: g.clone(), detail: format!("group, {} points", refs.len()) });
    }
    let loose = x.points.iter().filter(|q| !grouped.contains(point_ref(q).as_str())).count();
    if loose > 0 {
        out.push(Item { kind: ItemKind::Loose, exists: false, name: "*".into(), detail: format!("{loose} points") });
    }
    out
}

/// Which of `items` the `ONLY=` entries name. An entry is `<name>` (any
/// kind) or `A:` `S:` `G:<name>`, or `P:*` for the points in no group.
/// An entry that names nothing in the file is refused.
fn chosen(items: &[Item], only: &[String]) -> Result<Vec<bool>, String> {
    let mut on = vec![false; items.len()];
    for entry in only {
        let (kind, word) = match entry.split_once(':') {
            Some((p, w)) => match ItemKind::from_prefix(p) {
                Some(k) => (Some(k), w),
                None => (None, entry.as_str()),
            },
            None => (None, entry.as_str()),
        };
        let want = norm(&decode(word));
        let mut hit = false;
        for (i, it) in items.iter().enumerate() {
            if kind.is_some_and(|k| k != it.kind) || (kind.is_none() && it.kind == ItemKind::Loose) || norm(&it.name) != want {
                continue;
            }
            on[i] = true;
            hit = true;
        }
        if !hit {
            return Err(format!("ONLY=: '{entry}' is not in the file. It holds: {}.", items.iter().map(Item::token).collect::<Vec<_>>().join(", ")));
        }
    }
    Ok(on)
}

/// What a choice left out, for the summary.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Skipped {
    pub alignments: usize,
    pub profiles: usize,
    pub surfaces: usize,
    pub points: usize,
    /// Profiles that could not follow their alignment.
    pub notes: Vec<String>,
}

impl Skipped {
    /// "; left out by choice: …", or nothing.
    pub fn text(&self) -> String {
        let parts: Vec<String> = [(self.alignments, "alignment"), (self.profiles, "profile"), (self.surfaces, "surface"), (self.points, "point")]
            .into_iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, what)| plural(n, what))
            .collect();
        if parts.is_empty() { String::new() } else { format!(" Left out by choice: {}.", parts.join(", ")) }
    }
}

/// The part of `x` that `only` and `kinds` choose. Profiles follow their
/// alignment; with `KINDS=profiles` and no alignments they go to the
/// project's alignment of the same name (`project_aligns`), if it has one.
pub(super) fn filter(mut x: LandXml, only: Option<&[String]>, kinds: Option<Kinds>, project_aligns: &[String]) -> Result<(LandXml, Skipped), String> {
    let kinds = kinds.unwrap_or(Kinds::ALL);
    let list = items(&x, None);
    let on = match only {
        Some(only) => chosen(&list, only)?,
        None => vec![true; list.len()],
    };
    let picked = |kind: ItemKind, name: &str| list.iter().zip(&on).any(|(it, on)| *on && it.kind == kind && it.name.eq_ignore_ascii_case(name));
    let mut skipped = Skipped::default();

    // Alignments, and the profiles that follow them.
    let named: Vec<bool> = x.alignments.iter().map(|a| picked(ItemKind::Alignment, a.name.as_deref().unwrap_or("Alignment"))).collect();
    let mut new_index = vec![None; x.alignments.len()];
    let mut alignments = Vec::new();
    for (ai, a) in std::mem::take(&mut x.alignments).into_iter().enumerate() {
        if kinds.alignments && named[ai] {
            new_index[ai] = Some(alignments.len());
            alignments.push(a);
        }
    }
    skipped.alignments = list.iter().zip(&on).filter(|(it, on)| it.kind == ItemKind::Alignment && !(kinds.alignments && **on)).count();
    let (mut profiles, mut owners) = (Vec::new(), Vec::new());
    for (pi, prof) in std::mem::take(&mut x.profiles).into_iter().enumerate() {
        let owner = x.profile_owner.get(pi).copied();
        let keep = kinds.profiles
            && match owner {
                Some(o) if kinds.alignments => new_index.get(o).copied().flatten().is_some(),
                Some(o) => {
                    let wanted = named.get(o).copied().unwrap_or(false);
                    if wanted && !project_aligns.iter().any(|n| n.eq_ignore_ascii_case(&prof.alignment)) {
                        skipped.notes.push(format!("  profile {} / {}: skipped: the project has no alignment '{}'", prof.alignment, prof.name, prof.alignment));
                        false
                    } else {
                        wanted
                    }
                }
                None => only.is_none(),
            };
        if keep {
            if kinds.alignments {
                owners.push(owner.and_then(|o| new_index.get(o).copied().flatten()).unwrap_or(usize::MAX));
            }
            profiles.push(prof);
        } else {
            skipped.profiles += 1;
        }
    }
    x.alignments = alignments;
    x.profiles = profiles;
    // No owners when the alignments stay out: the profiles attach by name.
    x.profile_owner = owners;

    let before = x.surfaces.len();
    x.surfaces.retain(|s| kinds.surfaces && picked(ItemKind::Surface, &s.name));
    skipped.surfaces = before - x.surfaces.len();

    let before = x.points.len();
    if !kinds.points {
        x.points.clear();
        x.point_groups.clear();
    } else if !list.iter().zip(&on).all(|(it, on)| it.kind.class() != 2 || *on) {
        let loose = picked(ItemKind::Loose, "*");
        // Per point name: is it in a ticked group. Absent: in no group.
        let mut in_group: HashMap<String, bool> = HashMap::new();
        for (g, refs) in &x.point_groups {
            let ticked = picked(ItemKind::Group, g);
            for r in refs {
                *in_group.entry(r.clone()).or_insert(false) |= ticked;
            }
        }
        x.points.retain(|q| in_group.get(&point_ref(q)).copied().unwrap_or(loose));
        x.point_groups.retain(|(g, _)| picked(ItemKind::Group, g));
    }
    skipped.points = before - x.points.len();
    Ok((x, skipped))
}

/// The picker the Import LandXML button opens: a tick per alignment,
/// surface and point group of the file, all on, and one for the profiles.
/// OK dispatches the typed form with `ONLY=` / `KINDS=`, which opens no
/// dialog and asks for no pick.
///
/// **Tick All** and **Untick All** are buttons above the list, with a
/// filter for a long one ([`super::ticklist`]).
pub(super) struct ImportDialog {
    file: String,
    items: Vec<Item>,
    on: Vec<bool>,
    /// Profiles in the file, and whether they come with their alignments.
    profiles: usize,
    with_profiles: bool,
    error: Option<String>,
    closed: bool,
}

impl ImportDialog {
    pub(super) fn new(file: &str, x: &LandXml, p: &Project) -> Self {
        let items = items(x, Some(p));
        Self { file: file.to_owned(), on: vec![true; items.len()], items, profiles: x.profiles.len(), with_profiles: true, error: None, closed: false }
    }

    /// A file with one thing to import needs no picker.
    pub(super) fn worth_showing(&self) -> bool {
        self.items.len() > 1
    }

    /// Every item is listed at once, one per line (user, 2026-11-25).
    fn listed(&self) -> std::ops::Range<usize> {
        0..self.items.len()
    }

    /// The list's ticks: control id and label.
    fn rows(&self) -> Vec<(String, String)> {
        self.items.iter().enumerate().map(|(i, it)| (format!("I{i}"), it.label())).collect()
    }

    /// Ticked and all, under one heading.
    fn class_count(&self, class: usize) -> (usize, usize) {
        let of = self.items.iter().zip(&self.on).filter(|(it, _)| it.kind.class() == class);
        (of.clone().filter(|(_, on)| **on).count(), of.count())
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Import LandXML").width(760.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not imported: {e}"), align_h: None });
        }
        let file = std::path::Path::new(&self.file).file_name().map_or(self.file.clone(), |f| f.to_string_lossy().into_owned());
        d = d.with_control(DialogControl::InfoText { text: format!("Tick what to import from {file}. 'will replace': the project has one of that name."), align_h: None }).with_row(super::ticklist::buttons());
        if let Some(filter) = super::ticklist::filter(self.items.len()) {
            d = d.with_control(filter);
        }
        if let Some(status) = super::ticklist::status(&self.on) {
            d = d.with_control(status);
        }
        let mut class = usize::MAX;
        let mut ticks: Vec<(String, String, bool)> = Vec::new();
        let flush = |mut d: DialogDef, ticks: &mut Vec<(String, String, bool)>| {
            for row in tick_rows(std::mem::take(ticks)) {
                d = d.with_control(row);
            }
            d
        };
        for i in self.listed() {
            let it = &self.items[i];
            if it.kind.class() != class {
                d = flush(d, &mut ticks);
                class = it.kind.class();
                d = d.with_control(DialogControl::InfoText { text: format!("{}:", CLASSES[class]), align_h: None });
            }
            ticks.push((format!("I{i}"), it.label(), self.on[i]));
        }
        d = flush(d, &mut ticks);
        if self.profiles > 0 {
            d = d.with_control(DialogControl::Checkbox {
                id: "PROFILES".into(),
                label: format!("Import the profiles of the ticked alignments ({} in the file)", self.profiles),
                default: self.with_profiles,
            });
        }
        d.submit_label("Import")
    }

    /// The typed line for the ticks as they stand.
    fn line(&self) -> Result<String, String> {
        if !self.on.contains(&true) {
            return Err("tick at least one item".into());
        }
        let any = |c: usize| self.class_count(c).0 > 0;
        let profiles = self.profiles > 0 && self.with_profiles && any(0);
        let mut line = format!("RD_LANDXMLIMPORT {}", self.file);
        if !self.on.contains(&false) && (profiles || self.profiles == 0) {
            return Ok(line);
        }
        // A heading ticked in part: name the ticked items. Else the kinds say it all.
        if (0..3).any(|c| matches!(self.class_count(c), (on, of) if on > 0 && on < of)) {
            let names: Vec<String> = self.items.iter().zip(&self.on).filter(|(_, on)| **on).map(|(it, _)| it.token()).collect();
            line += &format!(" ONLY={}", names.join(","));
        }
        let kinds: Vec<&str> = [(any(0), "alignments"), (profiles, "profiles"), (any(1), "surfaces"), (any(2), "points")].into_iter().filter(|(on, _)| *on).map(|(_, k)| k).collect();
        line += &format!(" KINDS={}", kinds.join(","));
        Ok(line)
    }

    /// Keep the submitted ticks, then the line that imports them.
    fn take(&mut self, values: &HashMap<String, DialogValue>) -> Result<Option<String>, String> {
        for i in 0..self.items.len() {
            if let Some(DialogValue::Bool(x)) = values.get(&format!("I{i}")) {
                self.on[i] = *x;
            }
        }
        if let Some(DialogValue::Bool(x)) = values.get("PROFILES") {
            self.with_profiles = *x;
        }
        self.line().map(Some)
    }
}

impl InteractiveCommand for ImportDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_LANDXMLIMPORT  {e}. Fix the ticks:"),
            None => "RD_LANDXMLIMPORT  Choose what to import:".into(),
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
    /// Tick All, Untick All and the filter change the open list.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        super::ticklist::answer(&event, &self.rows(), &mut self.on)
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
                CommandStep::Dispatch(line)
            }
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

#[cfg(test)]
mod tests {
    use super::super::dialogs_hunt::defaults;
    use super::super::profiles_hunt::{assert_err, flat_surface, reloaded, with_config, TestHost};
    use super::*;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::data::AlignmentData;
    use civil_engine::alignment::Alignment;
    use civil_engine::profile::{ProfileData, Pvi, Source};
    use civil_engine::Point;

    fn align_data(name: &str, len: f64) -> AlignmentData {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(len, 0.0), None)];
        AlignmentData { name: Some(name.into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }
    }

    fn profile(alignment: &str, name: &str, z: f64) -> ProfileData {
        ProfileData { name: name.into(), alignment: alignment.into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, z), Pvi::new(50.0, z)], ..Default::default() }
    }

    /// A synthetic file: the named alignments (each 100 m), profiles,
    /// surfaces, and optionally five points: 1, 2 in "Kerb, left", 2, 3 in
    /// "TOPO", 4 and 5 in no group.
    fn xml(aligns: &[&str], profiles: &[(&str, &str)], surfaces: &[&str], points: bool) -> String {
        let als: Vec<Alignment> = aligns.iter().map(|n| Alignment::new(&align_data(n, 100.0)).unwrap()).collect();
        let profs: Vec<ProfileData> = profiles.iter().map(|(a, n)| profile(a, n, 5.0)).collect();
        let surfs: Vec<_> = surfaces.iter().map(|n| flat_surface(n, 1.0)).collect();
        let extras = civil_landxml::write::Extras { profiles: &profs, surfaces: &surfs, ..Default::default() };
        let stamp = civil_landxml::write::Stamp { date: "2026-01-01".into(), time: "00:00:00".into() };
        let mut doc = civil_landxml::write::write_all("X", &als, &extras, &stamp);
        if points {
            let mut cg = String::from("<CgPoints>\n");
            for n in 1..=5 {
                cg += &format!("<CgPoint name=\"{n}\">{n} {n} 1</CgPoint>\n");
            }
            cg += "<CgPoints name=\"Kerb, left\"><CgPoint pntRef=\"1\"/><CgPoint pntRef=\"2\"/></CgPoints>\n";
            cg += "<CgPoints name=\"TOPO\"><CgPoint pntRef=\"2\"/><CgPoint pntRef=\"3\"/></CgPoints>\n</CgPoints>\n";
            let at = doc.rfind("</LandXML>").unwrap();
            doc.insert_str(at, &cg);
        }
        doc
    }

    /// Roads "Road" (profiles FG, EG) and "Side St" (FG), surfaces EG and
    /// Pond, and the five points.
    fn full() -> String {
        xml(&["Road", "Side St"], &[("Road", "FG"), ("Road", "EG"), ("Side St", "FG")], &["EG", "Pond"], true)
    }

    /// A fresh project with `doc` beside it as a file whose path has a space.
    fn setup(tag: &str, doc: &str) -> (Project, String) {
        let p = crate::project::tests::temp_project(tag);
        let dir = p.dir.join("in files");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("my road.xml");
        std::fs::write(&file, doc).unwrap();
        (p, file.to_str().unwrap().to_owned())
    }

    fn run(p: &Project, args: &str) -> TestHost {
        let mut host = TestHost::new();
        with_config(p, || super::super::project_io::landxml_import(&mut host, args));
        host
    }

    fn names(p: &Project) -> (Vec<String>, Vec<String>, usize) {
        let p = reloaded(p);
        let mut a: Vec<String> = p.alignments().into_iter().filter_map(|a| a.name).collect();
        let mut s: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        a.sort();
        s.sort();
        (a, s, p.points().unwrap().points.len())
    }

    #[test]
    fn args_are_read_from_the_end_of_a_path_with_spaces() {
        let a = parse_args("/x/my road.xml ONLY=A:Road,S:EG kinds=alignments,Surfaces").unwrap();
        assert_eq!(a.file, "/x/my road.xml");
        assert_eq!(a.only, Some(vec!["A:Road".to_string(), "S:EG".to_string()]));
        assert_eq!(a.kinds, Some(Kinds { alignments: true, profiles: false, surfaces: true, points: false }));
        assert!(!a.pick);
        assert_eq!(parse_args("/x/my road.xml").unwrap(), ImportArgs { pick: false, file: "/x/my road.xml".into(), only: None, kinds: None });
        assert_eq!(parse_args("PICK /x/my road.xml").unwrap(), ImportArgs { pick: true, file: "/x/my road.xml".into(), only: None, kinds: None });
        // An option makes it the typed form: no dialog.
        assert!(!parse_args("PICK /x/a.xml KINDS=points").unwrap().pick);
        assert!(parse_args("/x/a.xml KINDS=roads").unwrap_err().contains("not a kind"));
        assert!(parse_args("/x/a.xml ONLY=").unwrap_err().contains("at least one name"));
        assert!(parse_args("/x/a.xml ONLY=a ONLY=b").unwrap_err().contains("twice"));
    }

    #[test]
    fn names_with_commas_colons_and_spaces_survive_the_typed_list() {
        for name in ["Main Rd, north: A", "50% done", "plain", "Çevre yolu, 2"] {
            let token = encode(name);
            assert!(!token.contains([' ', ',', ':']), "{token}");
            assert_eq!(norm(&decode(&token)), norm(name));
        }
        assert_eq!(decode("a%zzb%2"), "a%zzb%2", "a stray percent stays");
    }

    #[test]
    fn items_list_the_file_and_mark_what_the_project_has() {
        let (p, _) = setup("lxpick-items", &full());
        p.save_alignment(&align_data("road", 30.0)).unwrap();
        p.save_surface(&flat_surface("Pond", 9.0)).unwrap();
        let x = civil_landxml::parse(&full()).unwrap();
        let list = items(&x, Some(&p));
        let got: Vec<(ItemKind, &str, &str, bool)> = list.iter().map(|i| (i.kind, i.name.as_str(), i.detail.as_str(), i.exists)).collect();
        let tris = x.surfaces[0].tin.triangles.len();
        let surf = format!("4 points, {tris} triangles");
        assert_eq!(
            got,
            [
                (ItemKind::Alignment, "Road", "2 profiles", true),
                (ItemKind::Alignment, "Side St", "1 profile", false),
                (ItemKind::Surface, "EG", surf.as_str(), false),
                (ItemKind::Surface, "Pond", surf.as_str(), true),
                (ItemKind::Group, "Kerb, left", "group, 2 points", false),
                (ItemKind::Group, "TOPO", "group, 2 points", false),
                (ItemKind::Loose, "*", "2 points", false),
            ]
        );
        assert!(list[0].label().contains("will replace"), "{}", list[0].label());
        assert!(!list[1].label().contains("will replace"));
        assert_eq!(list[4].token(), "G:Kerb%2C_left");
    }

    #[test]
    fn the_bare_form_imports_everything_and_opens_no_dialog() {
        let (p, file) = setup("lxpick-bare", &full());
        let host = run(&p, &file);
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(host.interactive, 0);
        assert_eq!(host.undo, ["Import LandXML"]);
        assert_eq!(names(&p), (vec!["Road".to_string(), "Side St".to_string()], vec!["EG".to_string(), "Pond".to_string()], 5));
        assert_eq!(reloaded(&p).profiles("Road").len(), 2);
        assert!(!host.infos.last().unwrap().contains("Left out"), "{:?}", host.infos.last());
    }

    #[test]
    fn only_takes_the_named_items_and_profiles_follow_their_alignment() {
        let (p, file) = setup("lxpick-only", &full());
        let host = run(&p, &format!("{file} ONLY=side_st,S:pond"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(host.interactive, 0, "the typed form opens no dialog");
        assert_eq!(host.undo, ["Import LandXML"]);
        assert_eq!(names(&p), (vec!["Side St".to_string()], vec!["Pond".to_string()], 0));
        let q = reloaded(&p);
        assert_eq!(q.profiles("Side St").len(), 1);
        assert!(q.profiles("Road").is_empty(), "Road's profiles stay out with it");
        let last = host.infos.iter().rev().find(|l| l.starts_with("Civil-OCS:")).unwrap();
        assert!(last.contains("Left out by choice: 1 alignment, 2 profiles, 1 surface, 5 points."), "{last}");
    }

    #[test]
    fn a_kind_prefix_keeps_a_name_to_its_kind() {
        // "EG" is a surface and, here, an alignment too.
        let doc = xml(&["EG", "Road"], &[], &["EG"], false);
        let (p, file) = setup("lxpick-prefix", &doc);
        let host = run(&p, &format!("{file} ONLY=A:EG"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(names(&p), (vec!["EG".to_string()], vec![], 0));
        // Without a prefix the name takes both; KINDS narrows it again.
        let (p, file) = setup("lxpick-prefix2", &doc);
        run(&p, &format!("{file} ONLY=EG KINDS=surfaces"));
        assert_eq!(names(&p), (vec![], vec!["EG".to_string()], 0));
    }

    #[test]
    fn kinds_take_whole_kinds_and_profiles_can_stay_out() {
        let (p, file) = setup("lxpick-kinds", &full());
        let host = run(&p, &format!("{file} KINDS=alignments,points"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(names(&p), (vec!["Road".to_string(), "Side St".to_string()], vec![], 5));
        assert!(reloaded(&p).profiles("Road").is_empty(), "no profiles without KINDS=profiles");
        let last = host.infos.iter().rev().find(|l| l.starts_with("Civil-OCS:")).unwrap();
        assert!(last.contains("Left out by choice: 3 profiles, 2 surfaces."), "{last}");
    }

    #[test]
    fn profiles_alone_go_to_the_projects_alignment_of_that_name() {
        let (p, file) = setup("lxpick-profonly", &full());
        p.save_alignment(&align_data("Road", 100.0)).unwrap();
        let host = run(&p, &format!("{file} KINDS=profiles"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let q = reloaded(&p);
        assert_eq!(q.profiles("Road").len(), 2);
        assert!(q.profiles("Side St").is_empty());
        assert_eq!(q.alignments().len(), 1, "no alignment imported");
        assert!(host.infos.iter().any(|l| l.contains("Side St / FG: skipped: the project has no alignment")), "{:?}", host.infos);
    }

    #[test]
    fn point_groups_bring_their_points_only() {
        let (p, file) = setup("lxpick-groups", &full());
        let host = run(&p, &format!("{file} ONLY=G:Kerb%2C_left"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let store = reloaded(&p).points().unwrap();
        assert_eq!(store.points.len(), 2, "points 1 and 2");
        assert!(store.stored_group_index("Kerb, left").is_some());
        assert!(store.stored_group_index("TOPO").is_none());
        // The points in no group, alone.
        let (p, file) = setup("lxpick-loose", &full());
        run(&p, &format!("{file} ONLY=P:*"));
        let store = reloaded(&p).points().unwrap();
        assert_eq!(store.points.len(), 2, "points 4 and 5");
        assert!(store.stored_group_index("TOPO").is_none());
    }

    #[test]
    fn a_name_not_in_the_file_is_refused_and_nothing_is_written() {
        let (p, file) = setup("lxpick-unknown", &full());
        let host = run(&p, &format!("{file} ONLY=Road,Nowhere"));
        assert_err(&host, "'Nowhere' is not in the file");
        assert!(host.undo.is_empty());
        assert_eq!(names(&p), (vec![], vec![], 0));
        let host = run(&p, &format!("{file} ONLY=A:Road KINDS=surfaces"));
        assert_err(&host, "nothing of what ONLY= and KINDS= choose");
        assert_eq!(names(&p), (vec![], vec![], 0));
    }

    /// The dialog the button's `PICK` form started.
    fn picker(host: &mut TestHost) -> Box<dyn InteractiveCommand> {
        assert_eq!(host.interactive, 1, "{:?}", host.errors);
        host.started.pop().unwrap()
    }

    fn checkboxes(def: &DialogDef) -> Vec<(String, String, bool)> {
        fn walk(c: &DialogControl, out: &mut Vec<(String, String, bool)>) {
            match c {
                DialogControl::Checkbox { id, label, default } => out.push((id.clone(), label.clone(), *default)),
                DialogControl::Row { controls, .. } => controls.iter().for_each(|c| walk(c, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        def.rows.iter().flat_map(|r| &r.controls).for_each(|c| walk(c, &mut out));
        out
    }

    /// Press Tick All or Untick All (`button`) in the open list.
    fn press(d: &mut Box<dyn InteractiveCommand>, button: &str, values: HashMap<String, DialogValue>) -> HashMap<String, DialogValue> {
        match d.on_dialog_action(super::super::ticklist::event(button, None, values)) {
            ocs_plugin_api::dialog::DialogActionResponse::UpdateValues(set) => set,
            other => panic!("expected UpdateValues, got {other:?}"),
        }
    }

    #[test]
    fn the_button_lists_the_file_all_ticked_and_writes_nothing() {
        let (p, file) = setup("lxpick-dialog", &full());
        p.save_surface(&flat_surface("EG", 9.0)).unwrap();
        let mut host = run(&p, &format!("PICK {file}"));
        assert!(host.undo.is_empty());
        assert_eq!(names(&p), (vec![], vec!["EG".to_string()], 0), "listing the file writes nothing");
        let mut d = picker(&mut host);
        let def = d.modal_dialog().unwrap();
        let ticks = checkboxes(&def);
        assert_eq!(ticks.len(), 8, "7 items and the profiles tick: {ticks:?}");
        assert!(ticks.iter().all(|t| t.2), "all ticked");
        assert_eq!(super::super::ticklist::controls(&def), [super::super::ticklist::TICK_ALL, super::super::ticklist::UNTICK_ALL]);
        assert!(!def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::Choice { .. })), "no choice of what the button does");
        assert_eq!(def.submit_label, "Import");
        assert!(ticks.iter().any(|t| t.1.starts_with("EG (") && t.1.ends_with("will replace)")), "{ticks:?}");
        assert!(ticks.iter().any(|t| t.1 == "Road (2 profiles)"), "{ticks:?}");
        // OK as it stands: the bare line, which imports everything.
        let CommandStep::Dispatch(line) = d.on_dialog_response(DialogResponse::Submitted(defaults(&def))) else { panic!("OK must dispatch") };
        assert_eq!(line, format!("RD_LANDXMLIMPORT {file}"));
        assert!(d.modal_dialog().is_none(), "answered: no dialog again");
        // Cancel ends it.
        let mut d = picker(&mut run(&p, &format!("PICK {file}")));
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert_eq!(names(&p), (vec![], vec!["EG".to_string()], 0));
    }

    #[test]
    fn unticked_items_stay_out_of_the_dispatched_line_and_the_import() {
        let (p, file) = setup("lxpick-untick", &xml(&["Main Rd, north: A", "Side St"], &[("Side St", "FG")], &["EG"], true));
        let mut d = picker(&mut run(&p, &format!("PICK {file}")));
        let def = d.modal_dialog().unwrap();
        let mut values = defaults(&def);
        for (id, label, _) in checkboxes(&def) {
            if label.starts_with("Side St") || label.starts_with("TOPO") {
                values.insert(id, DialogValue::Bool(false));
            }
        }
        let CommandStep::Dispatch(line) = d.on_dialog_response(DialogResponse::Submitted(values)) else { panic!("OK must dispatch") };
        assert_eq!(line, format!("RD_LANDXMLIMPORT {file} ONLY=A:Main_Rd%2C_north%3A_A,S:EG,G:Kerb%2C_left,P:* KINDS=alignments,profiles,surfaces,points"));
        let host = run(&p, line.strip_prefix("RD_LANDXMLIMPORT ").unwrap());
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(host.interactive, 0, "the dispatched line opens no dialog and asks no pick");
        assert_eq!(names(&p), (vec!["Main Rd, north: A".to_string()], vec!["EG".to_string()], 4));
        assert!(reloaded(&p).profiles("Side St").is_empty());
    }

    #[test]
    fn all_none_and_the_profiles_tick() {
        let (p, file) = setup("lxpick-allnone", &full());
        let mut d = picker(&mut run(&p, &format!("PICK {file}")));
        let def = d.modal_dialog().unwrap();
        // The two surfaces unticked, and without the profiles: whole
        // kinds, no names.
        let mut values = defaults(&def);
        let surfaces: Vec<String> = checkboxes(&def).into_iter().filter(|t| t.1.starts_with("EG (") || t.1.starts_with("Pond (")).map(|t| t.0).collect();
        assert_eq!(surfaces.len(), 2, "{surfaces:?}");
        for id in surfaces {
            values.insert(id, DialogValue::Bool(false));
        }
        values.insert("PROFILES".into(), DialogValue::Bool(false));
        let CommandStep::Dispatch(line) = d.on_dialog_response(DialogResponse::Submitted(values)) else { panic!("OK must dispatch") };
        assert_eq!(line, format!("RD_LANDXMLIMPORT {file} KINDS=alignments,points"));
        // Nothing ticked: refused in the dialog.
        let mut d = picker(&mut run(&p, &format!("PICK {file}")));
        let def = d.modal_dialog().unwrap();
        let set = press(&mut d, super::super::ticklist::UNTICK_ALL, defaults(&def));
        assert_eq!(set.len(), 7, "the seven items, not the profiles tick: {set:?}");
        let mut values = defaults(&def);
        values.extend(set);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values)), CommandStep::NeedPoint));
        let def = d.modal_dialog().expect("the dialog again, with the reason");
        assert!(matches!(&def.rows[0].controls[0], DialogControl::InfoText { text, .. } if text.contains("tick at least one item")));
        assert_eq!(names(&p), (vec![], vec![], 0));
    }

    /// Every item is listed at once, one per line, with no page choice
    /// (user, 2026-11-25), and Tick All / Untick All are above the list.
    #[test]
    fn every_item_is_listed_at_once() {
        let roads: Vec<String> = (1..=40).map(|i| format!("Road {i:02}")).collect();
        let refs: Vec<&str> = roads.iter().map(String::as_str).collect();
        let (p, file) = setup("lxpick-all-listed", &xml(&refs, &[], &["EG"], false));
        let mut d = picker(&mut run(&p, &format!("PICK {file}")));
        let def = d.modal_dialog().unwrap();
        let items: Vec<_> = checkboxes(&def).into_iter().filter(|t| t.0.starts_with('I')).collect();
        assert_eq!(items.len(), 41, "all 41 items in one list");
        assert!(items.iter().any(|t| t.1.starts_with("EG (")), "the surface is in the same list");
        let controls: Vec<&DialogControl> = def.rows.iter().flat_map(|r| &r.controls).collect();
        assert!(!controls.iter().any(|c| matches!(c, DialogControl::Row { controls, .. } if controls.iter().any(|c| matches!(c, DialogControl::Checkbox { .. })))), "no row packs ticks");
        assert!(!controls.iter().any(|c| matches!(c, DialogControl::Choice { .. })), "no page choice");
        let all = controls.iter().position(|c| matches!(c, DialogControl::Button { id, .. } if id == super::super::ticklist::UNTICK_ALL)).expect("the Untick All button");
        let filter = controls.iter().position(|c| matches!(c, DialogControl::Text { id, .. } if id == super::super::ticklist::FILTER)).expect("a long list has the filter");
        let first = controls.iter().position(|c| matches!(c, DialogControl::Checkbox { id, .. } if id == "I0")).unwrap();
        assert!(all < filter && filter < first, "the buttons and the filter are above the list");
        // Untick the first road and the surface, and import.
        let mut values = defaults(&def);
        values.insert("I0".into(), DialogValue::Bool(false));
        values.insert("I40".into(), DialogValue::Bool(false));
        let CommandStep::Dispatch(line) = d.on_dialog_response(DialogResponse::Submitted(values)) else { panic!("OK must dispatch") };
        let want: Vec<String> = roads[1..].iter().map(|r| format!("A:{}", r.replace(' ', "_"))).collect();
        assert_eq!(line, format!("RD_LANDXMLIMPORT {file} ONLY={} KINDS=alignments", want.join(",")));
        let host = run(&p, line.strip_prefix("RD_LANDXMLIMPORT ").unwrap());
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let (a, s, _) = names(&p);
        assert_eq!((a.len(), s.len()), (39, 0));
        assert!(!a.contains(&"Road 01".to_string()));
        // Untick All: the open list has nothing ticked, nothing imported.
        let mut d = picker(&mut run(&p, &format!("PICK {file}")));
        let values = defaults(&d.modal_dialog().unwrap());
        assert_eq!(press(&mut d, super::super::ticklist::UNTICK_ALL, values).len(), 42, "41 ticks and the count line");
        assert!(checkboxes(&d.modal_dialog().unwrap()).iter().filter(|t| t.0.starts_with('I')).all(|t| !t.2), "every item unticked");
    }

    #[test]
    fn a_file_with_one_item_skips_the_picker() {
        let (p, file) = setup("lxpick-single", &xml(&["Road"], &[("Road", "FG")], &[], false));
        let host = run(&p, &format!("PICK {file}"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(host.interactive, 0);
        assert_eq!(names(&p).0, ["Road"]);
        assert_eq!(reloaded(&p).profiles("Road").len(), 1);
    }
}
