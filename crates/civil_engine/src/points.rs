// SPDX-License-Identifier: LGPL-2.1-or-later
//! Survey (COGO) points and point groups, and point files in Civil 3D's
//! formats (PNEZD and the like). Road calls these GeoPoints and clusters;
//! its importer maps columns by hand, which the format letters do here.

use serde::{Deserialize, Serialize};

use crate::names::{find_named, find_stored};
use crate::{err, Point, Result};

/// A point: unique number, optional name, coordinates and description.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CogoPoint {
    pub number: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub northing: f64,
    pub easting: f64,
    /// `None` when the file has no elevation for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevation: Option<f64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub desc: String,
    /// The layer the point is drawn on, when it was given at import
    /// (`RD_POINTIMPORT LAYER=`). A description key's layer wins over it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
}

impl CogoPoint {
    pub fn point(&self) -> Point {
        Point::new(self.northing, self.easting)
    }
}

/// A point group (Civil 3D point group, Road cluster): a fixed list of
/// numbers (Civil 3D's "include numbers") plus optional include and
/// exclude rules. Members are worked out whenever they're read
/// ([`PointStore::members`]), so a group follows point changes:
/// (fixed numbers ∪ include matches) − exclude matches.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PointGroup {
    pub name: String,
    pub points: Vec<u32>,
    #[serde(default, skip_serializing_if = "Rule::is_empty")]
    pub include: Rule,
    #[serde(default, skip_serializing_if = "Rule::is_empty")]
    pub exclude: Rule,
    /// How the group's points are drawn (Civil 3D's point group point and
    /// label styles, simplified). `None`: as without groups.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<PointStyle>,
}

/// The built-in point group every project has ([`PointStore::ensure_all_points`]):
/// it holds every point and is last, so any other styled group wins over
/// its own (a draw-off group too: its points stay hidden). It can't be
/// deleted or have its rule changed; only its style ([`PointStyle`]) is
/// edited, like a group's.
pub const ALL_POINTS_GROUP: &str = "All Points";

impl PointGroup {
    /// Whether this is the built-in [`ALL_POINTS_GROUP`], in any case.
    pub fn is_all_points(&self) -> bool {
        self.name.eq_ignore_ascii_case(ALL_POINTS_GROUP)
    }
}

/// Text height of point labels when a style sets none, in metres: smaller
/// than the alignment label set's text height, which point labels used
/// before they had a size of their own.
pub const DEFAULT_LABEL_SIZE: f64 = 0.5;

/// A point group's style. A point in several groups takes the first group
/// (in file order) whose style draws, but the built-in [`ALL_POINTS_GROUP`]
/// styles only points that no other styled group has, so another group's
/// draw-off rule still hides them. A description key still sets the
/// marker, its size and the layer over it (Civil 3D's default).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PointStyle {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marker: Option<Marker>,
    /// Marker size (else the alignment label set's text height).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f64>,
    /// Label text height (else [`DEFAULT_LABEL_SIZE`]). Kept apart from
    /// `size`, which is the marker's: files saved before it existed load
    /// without one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label_size: Option<f64>,
    pub labels: Labels,
    /// Where the label rows go around the marker.
    #[serde(skip_serializing_if = "LabelPos::is_default")]
    pub label_pos: LabelPos,
    /// `false`: the group's points aren't drawn, unless another styled
    /// group of theirs draws them.
    pub draw: bool,
    /// The colour of the marker and the labels (U3). `None`: the layer's
    /// (by layer), as before the style had one: files saved without it
    /// load so.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<PointColor>,
}

impl Default for PointStyle {
    fn default() -> Self {
        Self { marker: None, size: None, label_size: None, labels: Labels::default(), label_pos: LabelPos::default(), draw: true, color: None }
    }
}

/// A point group style's own colour: an AutoCAD colour index (1 to 255) or
/// a true colour. By layer is no colour at all (`None` in the style).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PointColor {
    Aci(u8),
    Rgb(u8, u8, u8),
}

impl PointColor {
    /// A typed colour: an index `1`..`255`, `r,g,b` (each 0 to 255), or
    /// `BYLAYER` (also `256`) for the layer's, which is `Ok(None)`.
    pub fn parse(s: &str) -> Result<Option<Self>> {
        let t = s.trim();
        let plain: String = t.to_ascii_lowercase().chars().filter(|c| !matches!(c, ' ' | '_')).collect();
        if plain == "bylayer" || plain == "256" {
            return Ok(None);
        }
        let bad = || err(format!("'{t}' is not a colour: a colour index 1 to 255, r,g,b (each 0 to 255), or BYLAYER"));
        let parts: Vec<&str> = t.split(',').map(str::trim).collect();
        match parts.as_slice() {
            [n] => match n.parse::<u8>() {
                Ok(n) if n >= 1 => Ok(Some(Self::Aci(n))),
                _ => bad(),
            },
            [r, g, b] => match (r.parse::<u8>(), g.parse::<u8>(), b.parse::<u8>()) {
                (Ok(r), Ok(g), Ok(b)) => Ok(Some(Self::Rgb(r, g, b))),
                _ => bad(),
            },
            _ => bad(),
        }
    }
}

/// As [`PointColor::parse`] reads it back: `3`, or `255,128,0`.
impl std::fmt::Display for PointColor {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Aci(n) => write!(f, "{n}"),
            Self::Rgb(r, g, b) => write!(f, "{r},{g},{b}"),
        }
    }
}

/// Where a point's label rows go: up-right of the marker (NE, the default),
/// up-left, down-right or down-left. West positions right-align the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LabelPos {
    #[default]
    NE,
    NW,
    SE,
    SW,
}

impl LabelPos {
    pub fn is_default(&self) -> bool {
        *self == Self::NE
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_uppercase().as_str() {
            "NE" => Some(Self::NE),
            "NW" => Some(Self::NW),
            "SE" => Some(Self::SE),
            "SW" => Some(Self::SW),
            _ => None,
        }
    }

    /// Text to the left of the marker, right-aligned.
    pub fn west(&self) -> bool {
        matches!(self, Self::NW | Self::SW)
    }

    /// Rows below the marker.
    pub fn south(&self) -> bool {
        matches!(self, Self::SE | Self::SW)
    }
}

/// Which label rows a point shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Labels {
    pub number: bool,
    pub elevation: bool,
    pub desc: bool,
}

impl Default for Labels {
    fn default() -> Self {
        Self { number: true, elevation: true, desc: true }
    }
}

impl Labels {
    pub const NONE: Self = Self { number: false, elevation: false, desc: false };

    /// `num,elev,desc` (any of them, any order) or `none`.
    pub fn parse(s: &str) -> Result<Self> {
        if s.eq_ignore_ascii_case("none") {
            return Ok(Self::NONE);
        }
        let mut l = Self::NONE;
        for w in s.split(',').map(str::trim).filter(|w| !w.is_empty()) {
            match w.to_ascii_lowercase().as_str() {
                "num" | "number" => l.number = true,
                "elev" | "elevation" => l.elevation = true,
                "desc" | "description" => l.desc = true,
                _ => return err(format!("'{w}' is not a label: num, elev, desc, or none")),
            }
        }
        if l == Self::NONE {
            return err("give num, elev, desc or none");
        }
        Ok(l)
    }
}

impl std::fmt::Display for Labels {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let parts: Vec<&str> = [(self.number, "num"), (self.elevation, "elev"), (self.desc, "desc")].into_iter().filter(|p| p.0).map(|p| p.1).collect();
        f.write_str(&if parts.is_empty() { "none".to_string() } else { parts.join(",") })
    }
}

impl std::fmt::Display for PointStyle {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        if !self.draw {
            return f.write_str("not drawn");
        }
        let marker = self.marker.map_or("default".to_string(), |m| format!("{m:?}"));
        let size = self.size.map_or("alignment label set's text height".to_string(), |z| format!("{z}"));
        let label_size = self.label_size.map_or(DEFAULT_LABEL_SIZE.to_string(), |z| format!("{z}"));
        let color = self.color.map_or(String::new(), |c| format!(", colour {c}"));
        write!(f, "marker {marker}, size {size}, label size {label_size}, labels {} at {:?}{color}", self.labels, self.label_pos)
    }
}

/// How a point is drawn, from its groups' styles ([`PointStore::point_styles`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StyleUse<'a> {
    /// Only in groups whose style doesn't draw.
    Hidden,
    Style(&'a PointStyle),
}

/// Which points a group's include (or exclude) tab takes. A point matches
/// when it meets any of the criteria given, as on Civil 3D's Include tab.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    /// Point numbers, as a range (`10-20,25`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub numbers: Option<String>,
    /// Raw description patterns: `*` any run, `?` one character, any case.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub desc: Vec<String>,
    /// Elevations from..to (inclusive; `None` is open). Points without an
    /// elevation never match.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elev: Option<(Option<f64>, Option<f64>)>,
    /// Members of these other groups.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
    /// Every point.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub all: bool,
}

impl Rule {
    pub fn is_empty(&self) -> bool {
        self == &Rule::default()
    }
}

impl std::fmt::Display for Rule {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let mut parts = Vec::new();
        if self.all {
            parts.push("all points".to_string());
        }
        if let Some(n) = &self.numbers {
            parts.push(format!("numbers {n}"));
        }
        if !self.desc.is_empty() {
            parts.push(format!("descriptions {}", self.desc.join(", ")));
        }
        if let Some((lo, hi)) = self.elev {
            let v = |x: Option<f64>| x.map(|x| format!("{x}")).unwrap_or_default();
            parts.push(format!("elevations {}:{}", v(lo), v(hi)));
        }
        if !self.groups.is_empty() {
            parts.push(format!("groups {}", self.groups.join(", ")));
        }
        f.write_str(&if parts.is_empty() { "nothing".to_string() } else { parts.join(" or ") })
    }
}

/// Whole-text wildcard match: `*` any run (also empty), `?` one character,
/// ignoring case (Civil 3D's raw description matching).
pub fn wildcard(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut i, mut j, mut star, mut mark) = (0, 0, None, 0);
    while j < t.len() {
        if i < p.len() && (p[i] == '?' || p[i] == t[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some(i);
            mark = j;
            i += 1;
        } else if let Some(s) = star {
            i = s + 1;
            mark += 1;
            j = mark;
        } else {
            return false;
        }
    }
    p[i..].iter().all(|&c| c == '*')
}

/// How a point's marker is drawn (Civil 3D's point style marker, simplified).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Marker {
    #[default]
    X,
    Plus,
    Circle,
    Dot,
}

impl Marker {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_uppercase().as_str() {
            "X" => Self::X,
            "PLUS" | "+" => Self::Plus,
            "CIRCLE" => Self::Circle,
            "DOT" => Self::Dot,
            _ => return None,
        })
    }
}

/// A description key (Civil 3D's Description Key Set row). `code` is a
/// wildcard pattern (`*`, `?`, any case) matched against the first word of
/// a point's raw description, as Civil 3D does by default: `EP*` matches
/// `EP 12`, `EP-left` and `ep right`. The first matching key in the set
/// wins.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DescKey {
    pub code: String,
    /// Layer of the marker and label (else `C-POINTS` / `C-POINTS-LBL`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    /// Full description format: `$*` the whole raw description, `$0` its
    /// first word, `$1` the second, … (else the raw description).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marker: Option<Marker>,
    /// Marker size (else the alignment label set's text height).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<f64>,
    /// New matching points also join this point group's fixed list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

impl DescKey {
    pub fn matches(&self, raw: &str) -> bool {
        wildcard(&self.code, raw.split_whitespace().next().unwrap_or(""))
    }
}

/// The first key matching a raw description.
pub fn match_key<'a>(keys: &'a [DescKey], raw: &str) -> Option<&'a DescKey> {
    keys.iter().find(|k| k.matches(raw))
}

/// A full description from its format: `$*` is the whole raw description,
/// `$<n>` its word n (from 0); a word it doesn't have is empty. The result
/// is trimmed.
pub fn full_description(format: &str, raw: &str) -> String {
    let words: Vec<&str> = raw.split_whitespace().collect();
    let mut out = String::new();
    let mut it = format.chars().peekable();
    while let Some(c) = it.next() {
        if c != '$' {
            out.push(c);
            continue;
        }
        match it.peek() {
            Some('*') => {
                it.next();
                out += raw.trim();
            }
            Some(d) if d.is_ascii_digit() => {
                let mut n = 0usize;
                while let Some(d) = it.peek().and_then(|d| d.to_digit(10)) {
                    n = n * 10 + d as usize;
                    it.next();
                }
                out += words.get(n).copied().unwrap_or("");
            }
            _ => out.push('$'),
        }
    }
    out.trim().to_owned()
}

/// A point's description as shown: its key's full description, else the raw one.
pub fn shown_description(keys: &[DescKey], raw: &str) -> String {
    match match_key(keys, raw).and_then(|k| k.full.as_deref()) {
        Some(f) => full_description(f, raw),
        None => raw.to_owned(),
    }
}

/// All the points of a project.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PointStore {
    pub points: Vec<CogoPoint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<PointGroup>,
    /// Numbers of the locked points, sorted: a locked point is never moved,
    /// edited, deleted, renumbered or overwritten. Stored as numbers rather
    /// than on each point so a `points.json` written before locks existed
    /// loads with none (the field is absent).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locked: Vec<u32>,
    /// Where new points start numbering (`RD_POINTNEXT`). `None`: after the
    /// highest number, as before it existed. Used numbers are always
    /// skipped, so a start below one in use moves on past it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_number: Option<u32>,
}

impl PointStore {
    pub fn get(&self, number: u32) -> Option<&CogoPoint> {
        self.points.iter().find(|p| p.number == number)
    }

    /// Whether point `number` is locked.
    pub fn is_locked(&self, number: u32) -> bool {
        self.locked.binary_search(&number).is_ok()
    }

    /// Lock or unlock the points numbered `numbers` that exist; returns how
    /// many changed (were not already so). The list stays sorted.
    pub fn set_locked(&mut self, numbers: &[u32], on: bool) -> usize {
        let mut changed = 0;
        for &n in numbers {
            if self.get(n).is_none() {
                continue;
            }
            match (on, self.locked.binary_search(&n)) {
                (true, Err(i)) => {
                    self.locked.insert(i, n);
                    changed += 1;
                }
                (false, Ok(i)) => {
                    self.locked.remove(i);
                    changed += 1;
                }
                _ => {}
            }
        }
        changed
    }

    /// The number new points would start from: `next_number` when set, else
    /// one past the highest.
    pub fn next_start(&self) -> u32 {
        self.next_number.unwrap_or_else(|| self.points.iter().map(|p| p.number).max().map_or(1, |m| m + 1)).max(1)
    }

    /// Make sure the built-in [`ALL_POINTS_GROUP`] group exists, holds every
    /// point and is last, so its style is the fallback: any other group's
    /// style wins. An old group of that name is adopted (its style kept, its
    /// rule made "every point"), so a project saved before the built-in
    /// existed loads with one. Returns true if the group was made. Called
    /// when points are loaded and whenever points are added.
    pub fn ensure_all_points(&mut self) -> bool {
        match self.groups.iter().position(PointGroup::is_all_points) {
            Some(i) => {
                let mut g = self.groups.remove(i);
                // One name, one group: drop another spelling of the built-in.
                self.groups.retain(|x| !x.is_all_points());
                g.name = ALL_POINTS_GROUP.to_owned();
                g.points.clear();
                g.include = Rule { all: true, ..Default::default() };
                g.exclude = Rule::default();
                self.groups.push(g);
                false
            }
            None => {
                self.groups.push(PointGroup { name: ALL_POINTS_GROUP.to_owned(), include: Rule { all: true, ..Default::default() }, ..Default::default() });
                true
            }
        }
    }

    /// Add a group before the built-in [`ALL_POINTS_GROUP`], which stays
    /// last (lowest priority). Returns the new group's index.
    pub fn push_group(&mut self, group: PointGroup) -> usize {
        let at = self.groups.iter().position(PointGroup::is_all_points).unwrap_or(self.groups.len());
        self.groups.insert(at, group);
        at
    }

    /// Delete a point group; its points are kept. The built-in
    /// [`ALL_POINTS_GROUP`] can't be deleted, nor a group another group's
    /// rule refers to. `name` is a stored name ([`find_stored`]'s reading).
    pub fn delete_group(&mut self, name: &str) -> Result<PointGroup> {
        let Some(i) = self.stored_group_index(name) else { return err(format!("No point group named '{name}'")) };
        if self.groups[i].is_all_points() {
            return err(format!("The built-in '{ALL_POINTS_GROUP}' group holds every point and can't be deleted."));
        }
        let stored = self.groups[i].name.clone();
        if let Some(user) = self.groups.iter().find(|u| {
            !u.name.eq_ignore_ascii_case(&stored) && [&u.include.groups, &u.exclude.groups].iter().any(|l| l.iter().any(|x| x.eq_ignore_ascii_case(&stored)))
        }) {
            return err(format!("Group '{}' refers to '{stored}'; change its rule first.", user.name));
        }
        Ok(self.groups.remove(i))
    }

    /// Rename the group stored as `old` to `new` (hunt of 2026-11-30: a
    /// point group could be made, changed and deleted, never renamed). The
    /// other groups' rules that take it or leave it out follow. Refused for
    /// the built-in group, a blank name and a name another group has (in
    /// any case); the same name in another case is a rename. Returns the
    /// name it had.
    pub fn rename_group(&mut self, old: &str, new: &str) -> Result<String> {
        let Some(i) = self.stored_group_index(old) else { return err(format!("No point group named '{old}'")) };
        if self.groups[i].is_all_points() {
            return err(format!("The built-in '{ALL_POINTS_GROUP}' group can't be renamed."));
        }
        let new = new.split_whitespace().collect::<Vec<_>>().join(" ");
        if new.is_empty() {
            return err("Give the group's new name.");
        }
        if self.groups.iter().enumerate().any(|(n, g)| n != i && g.name.eq_ignore_ascii_case(&new)) {
            return err(format!("There is already a point group named '{new}'."));
        }
        let stored = std::mem::replace(&mut self.groups[i].name, new.clone());
        for g in &mut self.groups {
            for list in [&mut g.include.groups, &mut g.exclude.groups] {
                for name in list.iter_mut().filter(|n| n.eq_ignore_ascii_case(&stored)) {
                    name.clone_from(&new);
                }
            }
        }
        Ok(stored)
    }

    /// The index of the group `name` means among the store's groups, with
    /// [`find_named`]'s reading of a typed name.
    pub fn group_index(&self, name: &str) -> Option<usize> {
        let names: Vec<&str> = self.groups.iter().map(|g| g.name.as_str()).collect();
        find_named(&names, name)
    }

    pub fn group(&self, name: &str) -> Option<&PointGroup> {
        self.group_index(name).map(|i| &self.groups[i])
    }

    /// The index of the group a stored name means ([`find_stored`]): exact,
    /// then ignoring case; `_` is not read as a space.
    pub fn stored_group_index(&self, name: &str) -> Option<usize> {
        let names: Vec<&str> = self.groups.iter().map(|g| g.name.as_str()).collect();
        find_stored(&names, name)
    }

    pub fn stored_group(&self, name: &str) -> Option<&PointGroup> {
        self.stored_group_index(name).map(|i| &self.groups[i])
    }

    /// Points of a group (its members now), or all of them for `None` or `"*"`.
    pub fn select(&self, group: Option<&str>) -> Result<Vec<&CogoPoint>> {
        match group {
            None | Some("*") => Ok(self.points.iter().collect()),
            Some(g) => Ok(self.members(g)?.iter().filter_map(|n| self.get(*n)).collect()),
        }
    }

    /// Points of a group as a stored name means it ([`select`] with
    /// [`find_stored`]'s reading).
    pub fn select_stored(&self, group: Option<&str>) -> Result<Vec<&CogoPoint>> {
        match group {
            None | Some("*") => Ok(self.points.iter().collect()),
            Some(g) => Ok(self.members_stored(g)?.iter().filter_map(|n| self.get(*n)).collect()),
        }
    }

    /// The numbers of a group's members, sorted: its fixed numbers that
    /// are points, plus the points its include rule matches, less those its
    /// exclude rule matches. The one place group membership is worked out.
    /// Fails for an unknown group, a bad range or groups that refer to each
    /// other in a loop. `name` may be typed ([`find_named`]'s reading).
    pub fn members(&self, name: &str) -> Result<Vec<u32>> {
        match self.group(name) {
            Some(g) => {
                let stored = g.name.clone();
                self.members_stored(&stored)
            }
            None => err(format!("No point group named '{name}'")),
        }
    }

    /// [`members`] for a stored name ([`find_stored`]'s reading): exact,
    /// then ignoring case, so a rule that names a group doesn't take a
    /// later group whose name only differs by `_`.
    pub fn members_stored(&self, name: &str) -> Result<Vec<u32>> {
        self.members_in(name, &mut Vec::new())
    }

    fn members_in(&self, name: &str, path: &mut Vec<String>) -> Result<Vec<u32>> {
        let Some(g) = self.stored_group(name) else { return err(format!("No point group named '{name}'")) };
        if path.iter().any(|p| p.eq_ignore_ascii_case(&g.name)) {
            path.push(g.name.clone());
            return err(format!("Point groups refer to each other in a loop: {}", path.join(" → ")));
        }
        path.push(g.name.clone());
        let inc = self.rule_matches(&g.include, path)?;
        let exc = self.rule_matches(&g.exclude, path)?;
        path.pop();
        let mut out: std::collections::BTreeSet<u32> = g.points.iter().copied().filter(|n| self.get(*n).is_some()).collect();
        out.extend(inc);
        for n in exc {
            out.remove(&n);
        }
        Ok(out.into_iter().collect())
    }

    /// Numbers of the points a rule matches.
    fn rule_matches(&self, r: &Rule, path: &mut Vec<String>) -> Result<std::collections::BTreeSet<u32>> {
        let mut out = std::collections::BTreeSet::new();
        if r.is_empty() {
            return Ok(out);
        }
        let numbers = r.numbers.as_deref().map(parse_range).transpose()?;
        for g in &r.groups {
            out.extend(self.members_in(g, path)?);
        }
        for p in &self.points {
            let hit = r.all
                || numbers.as_ref().is_some_and(|ns| ns.binary_search(&p.number).is_ok())
                || r.desc.iter().any(|pat| wildcard(pat, &p.desc))
                || r.elev.is_some_and(|(lo, hi)| p.elevation.is_some_and(|z| lo.is_none_or(|lo| z >= lo) && hi.is_none_or(|hi| z <= hi)));
            if hit {
                out.insert(p.number);
            }
        }
        Ok(out)
    }

    /// Each styled point's style: the first group in file order whose style
    /// draws it; [`StyleUse::Hidden`] when all its styled groups have
    /// `draw` off. The built-in [`ALL_POINTS_GROUP`] comes last and only
    /// fills points no other styled group has, so another group's draw-off
    /// wins over its draw-on. Points in no styled group aren't in the map
    /// (drawn as without groups). Fails as [`Self::members`] for a styled
    /// group.
    pub fn point_styles(&self) -> Result<std::collections::HashMap<u32, StyleUse<'_>>> {
        use std::collections::hash_map::Entry;
        let mut out = std::collections::HashMap::new();
        // Groups other than the built-in first: their rules decide even
        // when All Points is later styled to draw.
        for g in self.groups.iter().filter(|g| !g.is_all_points()) {
            let Some(s) = &g.style else { continue };
            for n in self.members(&g.name)? {
                match out.entry(n) {
                    Entry::Vacant(e) => {
                        e.insert(if s.draw { StyleUse::Style(s) } else { StyleUse::Hidden });
                    }
                    Entry::Occupied(mut e) if s.draw && *e.get() == StyleUse::Hidden => {
                        e.insert(StyleUse::Style(s));
                    }
                    Entry::Occupied(_) => {}
                }
            }
        }
        for g in self.groups.iter().filter(|g| g.is_all_points()) {
            let Some(s) = &g.style else { continue };
            for n in self.members(&g.name)? {
                if let Entry::Vacant(e) = out.entry(n) {
                    e.insert(if s.draw { StyleUse::Style(s) } else { StyleUse::Hidden });
                }
            }
        }
        Ok(out)
    }

    /// Whether there are points and every one is [`StyleUse::Hidden`], so
    /// nothing of them can be drawn. False if a styled group fails to resolve.
    pub fn all_hidden(&self) -> bool {
        let Ok(st) = self.point_styles() else { return false };
        !self.points.is_empty() && self.points.iter().all(|p| st.get(&p.number) == Some(&StyleUse::Hidden))
    }

    /// Check every group resolves (no unknown groups, bad ranges or loops).
    pub fn check_groups(&self) -> Result<()> {
        for g in &self.groups {
            self.members(&g.name)?;
        }
        Ok(())
    }

    /// Add points; a number already used is changed to the next free one
    /// (Civil 3D's "sequence" resolution), starting from `next_number` when
    /// set. Returns the numbers given and how many were renumbered. With
    /// `group`, they also join that group. The built-in
    /// [`ALL_POINTS_GROUP`] is made if missing and holds them by its rule.
    pub fn add(&mut self, new: Vec<CogoPoint>, group: Option<&str>) -> (Vec<u32>, usize) {
        self.ensure_all_points();
        let mut used: std::collections::BTreeSet<u32> = self.points.iter().map(|p| p.number).collect();
        let next_free = |used: &std::collections::BTreeSet<u32>, from: u32| free_from(used, from).next().unwrap_or(from);
        let start = self.next_number;
        let (mut numbers, mut renumbered) = (Vec::new(), 0);
        for mut p in new {
            if p.number == 0 || used.contains(&p.number) {
                let from = start.map_or_else(|| used.iter().next_back().map_or(1, |m| m.saturating_add(1)), |n| n.max(1));
                if p.number != 0 {
                    renumbered += 1;
                }
                p.number = next_free(&used, from.max(1));
            }
            used.insert(p.number);
            numbers.push(p.number);
            self.points.push(p);
        }
        self.points.sort_by_key(|p| p.number);
        if let Some(g) = group {
            // A name is the same group only in the same spelling (any
            // case): A_B may sit beside A B.
            match self.stored_group_index(g) {
                Some(i) if self.groups[i].is_all_points() => {}
                Some(i) => self.groups[i].points.extend(&numbers),
                None => {
                    self.push_group(PointGroup { name: g.to_owned(), points: numbers.clone(), ..Default::default() });
                }
            }
        }
        (numbers, renumbered)
    }
}

impl PointStore {
    /// Put the points `numbers` into the point groups of their keys
    /// (Civil 3D's description key "add to point group"); a group that
    /// doesn't exist is made. Returns (group, points added), by group.
    pub fn assign_key_groups(&mut self, keys: &[DescKey], numbers: &[u32]) -> Vec<(String, usize)> {
        let mut added: Vec<(String, usize)> = Vec::new();
        for &n in numbers {
            let Some(p) = self.get(n) else { continue };
            let Some(g) = match_key(keys, &p.desc).and_then(|k| k.group.clone()) else { continue };
            let grp = match self.stored_group_index(&g) {
                // The built-in already holds every point.
                Some(i) if self.groups[i].is_all_points() => continue,
                Some(i) => &mut self.groups[i],
                None => {
                    let i = self.push_group(PointGroup { name: g.clone(), ..Default::default() });
                    &mut self.groups[i]
                }
            };
            if grp.points.contains(&n) {
                continue;
            }
            grp.points.push(n);
            let name = grp.name.clone();
            match added.iter_mut().find(|(x, _)| *x == name) {
                Some((_, c)) => *c += 1,
                None => added.push((name, 1)),
            }
        }
        added
    }
}

/// A change of points' coordinates (Civil 3D's Transform Points and Edit
/// Elevations): a move, a rotation in plan or a scale in plan about a base
/// point (northing, easting).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Transform {
    Move { dn: f64, de: f64, dz: f64 },
    /// Counter-clockwise in plan (from east towards north), radians.
    Rotate { angle: f64, about: (f64, f64) },
    /// Northing and easting only; elevations stay.
    Scale { factor: f64, about: (f64, f64) },
}

/// Plan centroid (mean northing, easting) of some points.
pub fn centroid<'a>(points: impl IntoIterator<Item = &'a CogoPoint>) -> Option<(f64, f64)> {
    let (mut n, mut e, mut k) = (0.0, 0.0, 0usize);
    for p in points {
        n += p.northing;
        e += p.easting;
        k += 1;
    }
    (k > 0).then(|| (n / k as f64, e / k as f64))
}

impl PointStore {
    /// Apply `t` to the unlocked points `numbers`; returns how many changed.
    /// A move's DZ leaves points without elevation alone (as RD_POINTEDIT
    /// DZ). Locked points are left as they are.
    pub fn transform(&mut self, numbers: &[u32], t: Transform) -> usize {
        let open: Vec<u32> = numbers.iter().copied().filter(|n| !self.is_locked(*n)).collect();
        let mut n = 0;
        for p in self.points.iter_mut().filter(|p| open.binary_search(&p.number).is_ok()) {
            match t {
                Transform::Move { dn, de, dz } => {
                    p.northing += dn;
                    p.easting += de;
                    if let Some(z) = p.elevation.as_mut() {
                        *z += dz;
                    }
                }
                Transform::Rotate { angle, about: (cn, ce) } => {
                    let (dn, de) = (p.northing - cn, p.easting - ce);
                    let (s, c) = angle.sin_cos();
                    // x = east, y = north: (x, y) → (x c − y s, x s + y c).
                    p.easting = ce + de * c - dn * s;
                    p.northing = cn + de * s + dn * c;
                }
                Transform::Scale { factor, about: (cn, ce) } => {
                    p.northing = cn + (p.northing - cn) * factor;
                    p.easting = ce + (p.easting - ce) * factor;
                }
            }
            n += 1;
        }
        n
    }
}

/// Point numbers from a range such as `12`, `10-20` or `10,12,15-18`,
/// sorted and without repeats. Numbers start at 1.
pub fn parse_range(text: &str) -> Result<Vec<u32>> {
    let mut out = std::collections::BTreeSet::new();
    let num = |t: &str| t.trim().parse::<u32>().ok().filter(|n| *n > 0).ok_or_else(|| crate::Error(format!("'{t}' is not a point number")));
    for part in text.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        match part.split_once('-') {
            Some((a, b)) => {
                let (a, b) = (num(a)?, num(b)?);
                if b < a {
                    return err(format!("Range {part} runs backwards"));
                }
                if b - a > 1_000_000 {
                    return err(format!("Range {part} is too long"));
                }
                out.extend(a..=b);
            }
            None => {
                out.insert(num(part)?);
            }
        }
    }
    if out.is_empty() {
        return err("No point numbers given");
    }
    Ok(out.into_iter().collect())
}

/// A change to points (Civil 3D's Point Editor and Edit Elevations).
/// `None` leaves a field as it is; `elevation: Some(None)` clears it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PointEdit {
    pub northing: Option<f64>,
    pub easting: Option<f64>,
    pub elevation: Option<Option<f64>>,
    pub desc: Option<String>,
    /// Added to every elevation (points without one are left so).
    pub dz: Option<f64>,
}

/// The numbers not in `used`, counting up from `from` and, past the largest
/// point number there is, on from 1 again (a point numbered `u32::MAX` must
/// not overflow the count).
fn free_from(used: &std::collections::BTreeSet<u32>, from: u32) -> impl Iterator<Item = u32> + '_ {
    let from = from.max(1);
    (from..=u32::MAX).chain(1..from).filter(move |n| !used.contains(n))
}

impl PointStore {
    /// `count` free numbers: from `from` counting up past used ones; when
    /// `from` is `None`, from the store's `next_number` if set, else after
    /// the highest used number (the same "sequence" rule as `add`).
    pub fn free_numbers(&self, from: Option<u32>, count: usize) -> Vec<u32> {
        let used: std::collections::BTreeSet<u32> = self.points.iter().map(|p| p.number).collect();
        let start = from.or(self.next_number).unwrap_or_else(|| used.iter().next_back().map_or(1, |m| m.saturating_add(1))).max(1);
        free_from(&used, start).take(count).collect()
    }

    /// Of `numbers`, those that are points here; an error if none are.
    pub fn existing(&self, numbers: &[u32]) -> Result<Vec<u32>> {
        let found: Vec<u32> = numbers.iter().copied().filter(|n| self.get(*n).is_some()).collect();
        if found.is_empty() {
            return err(format!("No points numbered {}", describe_numbers(numbers)));
        }
        Ok(found)
    }

    /// Apply `e` to the unlocked points numbered `numbers` (all must
    /// exist). A new northing or easting is for one point only; Z and DZ
    /// don't mix. Returns how many elevations DZ changed. Locked points are
    /// left as they are.
    pub fn edit(&mut self, numbers: &[u32], e: &PointEdit) -> Result<usize> {
        if (e.northing.is_some() || e.easting.is_some()) && numbers.len() != 1 {
            return err("N= and E= move one point; give a single number");
        }
        if e.elevation.is_some() && e.dz.is_some() {
            return err("Give Z= or DZ=, not both");
        }
        if let Some(n) = numbers.iter().find(|n| self.get(**n).is_none()) {
            return err(format!("No point numbered {n}"));
        }
        let open: Vec<u32> = numbers.iter().copied().filter(|n| !self.is_locked(*n)).collect();
        let mut shifted = 0;
        for p in self.points.iter_mut().filter(|p| open.contains(&p.number)) {
            if let Some(n) = e.northing {
                p.northing = n;
            }
            if let Some(v) = e.easting {
                p.easting = v;
            }
            if let Some(z) = e.elevation {
                p.elevation = z;
            }
            if let Some(d) = &e.desc {
                p.desc = d.clone();
            }
            if let (Some(dz), Some(z)) = (e.dz, p.elevation.as_mut()) {
                *z += dz;
                shifted += 1;
            }
        }
        Ok(shifted)
    }

    /// Remove the unlocked points numbered `numbers` (those that exist)
    /// from the store and from every group; returns them. Locked points
    /// stay, so their numbers stay in the list.
    pub fn delete(&mut self, numbers: &[u32]) -> Vec<CogoPoint> {
        let open: Vec<u32> = numbers.iter().copied().filter(|n| !self.is_locked(*n)).collect();
        let (gone, kept): (Vec<CogoPoint>, Vec<CogoPoint>) = std::mem::take(&mut self.points).into_iter().partition(|p| open.contains(&p.number));
        self.points = kept;
        for g in &mut self.groups {
            g.points.retain(|n| !open.contains(n));
        }
        let present: std::collections::BTreeSet<u32> = self.points.iter().map(|p| p.number).collect();
        self.locked.retain(|n| present.contains(n));
        gone
    }

    /// Add `offset` to the numbers of the unlocked points in `numbers`
    /// (Civil 3D's Renumber with an additive factor), in groups too. Locked
    /// points keep their numbers. Refused when a new number is below 1 or is
    /// used by a point that isn't being renumbered (a locked one is named as
    /// such). Returns how many points were renumbered.
    pub fn renumber(&mut self, numbers: &[u32], offset: i64) -> Result<usize> {
        let moving: Vec<u32> = self.existing(numbers)?.into_iter().filter(|n| !self.is_locked(*n)).collect();
        let target = |n: u32| (n as i64).checked_add(offset).and_then(|v| u32::try_from(v).ok()).filter(|t| *t > 0);
        if let Some(n) = moving.iter().find(|n| target(**n).is_none()) {
            return err(format!("Point {n} + {offset} is not a valid point number"));
        }
        let clashes: Vec<String> = moving
            .iter()
            .filter_map(|&n| {
                let t = target(n).unwrap();
                (self.get(t).is_some() && !moving.contains(&t)).then(|| format!("{n} → {t}{}", if self.is_locked(t) { " (locked)" } else { "" }))
            })
            .collect();
        if !clashes.is_empty() {
            let more = if clashes.len() > 5 { format!(" and {} more", clashes.len() - 5) } else { String::new() };
            return err(format!("New numbers already used by other points: {}{more}", clashes[..clashes.len().min(5)].join(", ")));
        }
        for p in self.points.iter_mut().filter(|p| moving.contains(&p.number)) {
            p.number = target(p.number).unwrap();
        }
        for g in &mut self.groups {
            for n in g.points.iter_mut().filter(|n| moving.contains(n)) {
                *n = target(*n).unwrap();
            }
        }
        self.points.sort_by_key(|p| p.number);
        Ok(moving.len())
    }
}

/// `1-3,7` style text for a sorted list of numbers.
pub fn describe_numbers(numbers: &[u32]) -> String {
    let mut parts = Vec::new();
    let mut i = 0;
    while i < numbers.len() {
        let mut j = i;
        while j + 1 < numbers.len() && numbers[j + 1] == numbers[j] + 1 {
            j += 1;
        }
        parts.push(if j > i { format!("{}-{}", numbers[i], numbers[j]) } else { numbers[i].to_string() });
        i = j + 1;
    }
    parts.join(",")
}

/// Column meaning, from a format's letters: P point number, N northing,
/// E easting, Z elevation, D description.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Col {
    P,
    N,
    E,
    Z,
    D,
}

/// A point file format such as `PNEZD` (Civil 3D's default), `PENZD`,
/// `NEZ`, `ENZ` or `PNEZ`.
#[derive(Debug, Clone, PartialEq)]
pub struct PointFormat(Vec<Col>);

impl PointFormat {
    pub fn parse(s: &str) -> Result<Self> {
        let mut cols = Vec::new();
        for c in s.chars() {
            let col = match c.to_ascii_uppercase() {
                'P' => Col::P,
                'N' | 'Y' => Col::N,
                'E' | 'X' => Col::E,
                'Z' => Col::Z,
                'D' => Col::D,
                _ => return err(format!("Point format '{s}': '{c}' is not one of P, N, E, Z, D")),
            };
            if cols.contains(&col) {
                return err(format!("Point format '{s}' repeats '{c}'"));
            }
            cols.push(col);
        }
        if !cols.contains(&Col::N) || !cols.contains(&Col::E) {
            return err(format!("Point format '{s}' needs N and E"));
        }
        Ok(Self(cols))
    }
}

/// Read a point file: comma, semicolon, tab or space separated (whichever
/// the first data line uses), `#` comments and blank lines skipped, and a
/// header line (whose coordinates aren't numbers) skipped. A description is
/// the rest of the line, so it may hold the separator. Points without a
/// number get 0 (numbered when added).
/// Points as a point file in `format`, comma separated, no header (Civil
/// 3D's Export Points). A point without elevation leaves Z empty;
/// descriptions with commas or quotes are quoted.
pub fn format_points<'a>(points: impl IntoIterator<Item = &'a CogoPoint>, format: &PointFormat) -> String {
    format_points_with(points, format, |p| p.desc.clone())
}

/// [`format_points`] with the D column from `desc` (e.g. full descriptions).
/// Coordinates carry six decimals (a micrometre), so reading the file back
/// gives the same points to well within 1e-6 (four decimals rounded them to
/// 0.1 mm, which did not).
pub fn format_points_with<'a>(points: impl IntoIterator<Item = &'a CogoPoint>, format: &PointFormat, desc: impl Fn(&CogoPoint) -> String) -> String {
    let mut out = String::new();
    for p in points {
        let d = desc(p);
        let fields: Vec<String> = format
            .0
            .iter()
            .map(|c| match c {
                Col::P => p.number.to_string(),
                Col::N => format!("{:.6}", p.northing),
                Col::E => format!("{:.6}", p.easting),
                Col::Z => p.elevation.map(|z| format!("{z:.6}")).unwrap_or_default(),
                Col::D if d.contains([',', '"']) => format!("\"{}\"", d.replace('"', "\"\"")),
                Col::D => d.clone(),
            })
            .collect();
        out += &fields.join(",");
        out.push('\n');
    }
    out
}

/// One field's text: surrounding quotes dropped, doubled quotes unescaped
/// (`"He said ""hi"""` → `He said "hi"`), as [`format_points`] writes them.
fn field_text(s: &str) -> String {
    let t = s.trim();
    match t.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
        Some(inner) => inner.replace("\"\"", "\""),
        None => t.to_owned(),
    }
}

/// The first `sep` outside quotes, so a quoted description may hold one.
/// A quote opens a field only at that field's start (the start of `s` or
/// just after a separator), so an inch mark inside a field (`TREE 12"`)
/// stays literal instead of swallowing the rest of the line.
fn find_sep(s: &str, sep: char) -> Option<usize> {
    let mut quoted = false;
    let mut field_start = true;
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if quoted {
            if c == '"' {
                if matches!(chars.peek(), Some((_, '"'))) {
                    chars.next(); // "" is an escaped quote: the field goes on.
                } else {
                    quoted = false;
                }
            }
        } else if c == sep {
            return Some(i);
        } else if c == '"' && field_start {
            quoted = true;
        }
        field_start = c == sep;
    }
    None
}

/// A point file line split into `cols` fields: comma, semicolon, tab or
/// space separated, whichever the line uses (outside quotes); the last
/// takes the rest when it is the description (so it may hold the separator).
fn split_fields(line: &str, cols: &[Col]) -> Vec<String> {
    split_fields_sep(line, cols).0
}

/// [`split_fields`] and the separator it used. A semicolon or tab that
/// splits the line into its columns wins over a comma: Excel writes those
/// in a decimal-comma locale (`1;1000,5;2000,25;10,1;EP`), and its commas
/// are then decimal commas. It must come before any comma, so a comma file
/// whose description holds semicolons stays a comma file.
fn split_fields_sep(line: &str, cols: &[Col]) -> (Vec<String>, char) {
    let enough = |c: char| {
        let Some(first) = find_sep(line, c) else { return false };
        if find_sep(line, ',').is_some_and(|comma| comma < first) {
            return false;
        }
        let (mut n, mut rest) = (1, line);
        while let Some(at) = find_sep(rest, c) {
            n += 1;
            rest = &rest[at + 1..];
        }
        n >= cols.len().saturating_sub(1).max(2)
    };
    let sep = [';', '\t']
        .into_iter()
        .find(|&c| enough(c))
        .or_else(|| [',', ';', '\t', ' '].into_iter().find(|&c| find_sep(line, c).is_some()))
        .unwrap_or(' ');
    (split_on(line, cols, sep), sep)
}

fn split_on(line: &str, cols: &[Col], sep: char) -> Vec<String> {
    // Split into as many fields as there are columns; the last takes the
    // rest when it is the description.
    let mut fields: Vec<String> = Vec::new();
    let mut rest = line;
    for k in 0..cols.len() {
        if k + 1 == cols.len() && cols[k] == Col::D {
            fields.push(field_text(rest));
            break;
        }
        let rest_trim = rest.trim_start_matches(' ');
        match find_sep(rest_trim, sep) {
            Some(at) => {
                fields.push(field_text(&rest_trim[..at]));
                rest = &rest_trim[at + 1..];
            }
            None => {
                fields.push(field_text(rest_trim));
                rest = "";
            }
        }
    }
    fields
}

/// The first `max_rows` data rows of a point file split into `format`'s
/// columns, for a dialog preview: (column letters, rows). Blank lines and
/// `#` comments are skipped; a header row stays, since it is in the file.
pub fn preview_rows(text: &str, format: &PointFormat, max_rows: usize) -> (Vec<String>, Vec<Vec<String>>) {
    let cols = &format.0;
    let headers = cols
        .iter()
        .map(|c| {
            match c {
                Col::P => "P",
                Col::N => "N",
                Col::E => "E",
                Col::Z => "Z",
                Col::D => "D",
            }
            .to_owned()
        })
        .collect();
    let rows = text
        .lines()
        .map(|l| l.trim().trim_start_matches('\u{feff}'))
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .take(max_rows)
        .map(|l| split_fields(l, cols))
        .collect();
    (headers, rows)
}

pub fn parse_points(text: &str, format: &PointFormat) -> Result<(Vec<CogoPoint>, Vec<String>)> {
    let cols = &format.0;
    let mut out = Vec::new();
    let mut warnings = Vec::new();
    let mut first_row = true;
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Only the first non-blank row may be a header; every later bad row
        // is reported.
        let may_be_header = std::mem::replace(&mut first_row, false);
        let (fields, sep) = split_fields_sep(line, cols);
        // Decimal commas only in a semicolon or tab file (see split_fields_sep).
        let decimal = |s: &str| if sep == ';' || sep == '\t' { s.replace(',', ".") } else { s.to_owned() };
        let field = |c: Col| cols.iter().position(|x| *x == c).and_then(|k| fields.get(k)).map(String::as_str).unwrap_or("");
        let num = |c: Col| decimal(field(c)).parse::<f64>().ok().filter(|v| v.is_finite());
        let (Some(n), Some(e)) = (num(Col::N), num(Col::E)) else {
            if may_be_header {
                warnings.push(format!("Line {}: no coordinates, taken as a header", i + 1));
            } else {
                warnings.push(format!("Line {}: no coordinates, skipped: '{line}'", i + 1));
            }
            continue;
        };
        let p = field(Col::P);
        let (number, name) = match p.parse::<u32>() {
            Ok(v) => (v, None),
            Err(_) if p.is_empty() => (0, None),
            Err(_) => (0, Some(p.to_owned())),
        };
        let elevation = match field(Col::Z) {
            "" => None,
            z => match decimal(z).parse::<f64>() {
                Ok(v) if v.is_finite() => Some(v),
                _ => {
                    warnings.push(format!("Line {}: elevation '{z}' is not a number", i + 1));
                    None
                }
            },
        };
        out.push(CogoPoint { number, name, northing: n, easting: e, elevation, desc: field(Col::D).to_owned(), layer: None });
    }
    if out.is_empty() {
        return err("No points found in the file");
    }
    Ok((out, warnings))
}

/// How points are spaced along a line (RD_POINTINTERP, RD_POINTSLOPE).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Spacing {
    /// This many points, evenly spaced between the ends (ends excluded).
    Count(usize),
    /// One at each multiple of this distance from the start.
    Every(f64),
}

/// Upper limit on the points one command makes along a line.
const MAX_ALONG: usize = 100_000;

/// Distances along a line of length `len` (both ends excluded): `n`
/// evenly spaced, or every multiple of `d` short of the end (a multiple
/// within 1 mm of the end is dropped, so the last gap is never ~0).
fn spacing_distances(len: f64, spacing: Spacing) -> Result<Vec<f64>> {
    match spacing {
        Spacing::Count(n) => {
            if n == 0 || n > MAX_ALONG {
                return err(format!("COUNT must be 1 to {MAX_ALONG}"));
            }
            Ok((1..=n).map(|i| len * i as f64 / (n + 1) as f64).collect())
        }
        Spacing::Every(d) => {
            if !(d.is_finite() && d > 0.0) {
                return err("EVERY needs a distance more than 0");
            }
            let count = ((len - 0.001) / d).floor().max(0.0);
            if count > MAX_ALONG as f64 {
                return err(format!("EVERY={d} would make more than {MAX_ALONG} points"));
            }
            Ok((1..=count as usize).map(|i| i as f64 * d).collect())
        }
    }
}

/// Points between `a` and `b` (Civil 3D's Create Points → Interpolate),
/// `offset` to the side (right of a→b +, left −). The elevation is linear
/// between theirs by distance along a→b, or `None` when either has none.
pub fn interpolate(a: &CogoPoint, b: &CogoPoint, spacing: Spacing, offset: f64) -> Result<Vec<(Point, Option<f64>)>> {
    let (dn, de) = (b.northing - a.northing, b.easting - a.easting);
    let len = dn.hypot(de);
    if len < 0.001 {
        return err(format!("Points {} and {} are at the same spot", a.number, b.number));
    }
    if !offset.is_finite() {
        return err("OFFSET needs a number");
    }
    let (un, ue) = (dn / len, de / len);
    // Right of the direction (n, e) is (−e, n) in (n, e) terms.
    let (rn, re) = (-ue, un);
    let z = |t: f64| match (a.elevation, b.elevation) {
        (Some(za), Some(zb)) => Some(za + (zb - za) * t),
        _ => None,
    };
    Ok(spacing_distances(len, spacing)?
        .into_iter()
        .map(|s| (Point::new(a.northing + un * s + rn * offset, a.easting + ue * s + re * offset), z(s / len)))
        .collect())
}

/// A slope as rise per run: `2` or `2%` is a 2 % grade, `3:1` is 3
/// horizontal to 1 vertical (H:V), up; a leading `-` makes either go down.
pub fn parse_slope(text: &str) -> Result<f64> {
    let t = text.trim();
    let (neg, body) = match t.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let num = |s: &str| s.trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0);
    let rise = match body.split_once(':') {
        Some((h, v)) => {
            let (h, v) = (num(h), num(v));
            match (h, v) {
                (Some(h), Some(v)) if h > 0.0 => v / h,
                _ => return err(format!("SLOPE={text}: H:V needs H more than 0, e.g. 3:1")),
            }
        }
        None => match num(body.strip_suffix('%').unwrap_or(body)) {
            Some(g) => g / 100.0,
            None => return err(format!("SLOPE={text}: give a grade in % (2, -2%) or H:V (3:1, -3:1)")),
        },
    };
    Ok(if neg { -rise } else { rise })
}

/// Points out from `start` at `azimuth` (radians, from north, clockwise)
/// for `dist`, z rising `slope` per metre from the start's elevation
/// (Civil 3D's Create Points → Slope). One point at the end, or with
/// `every` one at each multiple of it plus the end. Refused when the
/// start has no elevation.
pub fn slope_points(start: &CogoPoint, azimuth: f64, dist: f64, slope: f64, every: Option<f64>) -> Result<Vec<(Point, f64)>> {
    let Some(z0) = start.elevation else {
        return err(format!("Point {} has no elevation to slope from", start.number));
    };
    if !(dist.is_finite() && dist >= 0.001) {
        return err("The distance must be more than 0");
    }
    if !(azimuth.is_finite() && slope.is_finite()) {
        return err("The direction and slope need numbers");
    }
    let mut at = match every {
        Some(d) => spacing_distances(dist, Spacing::Every(d))?,
        None => Vec::new(),
    };
    at.push(dist);
    let (un, ue) = (azimuth.cos(), azimuth.sin());
    Ok(at.into_iter().map(|s| (Point::new(start.northing + un * s, start.easting + ue * s), z0 + slope * s)).collect())
}

/// One leg of a COGO intersection (Civil 3D's Create Points →
/// Intersections): a line through `base` at `azimuth` (radians from north,
/// clockwise), moved `offset` to its right (− left); or a circle about
/// `base` of `radius` + `offset`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum IntLeg {
    Dir { base: Point, azimuth: f64, offset: f64 },
    Dist { base: Point, radius: f64, offset: f64 },
}

impl IntLeg {
    pub fn base(&self) -> Point {
        match *self {
            IntLeg::Dir { base, .. } | IntLeg::Dist { base, .. } => base,
        }
    }
}

/// Which of two intersection solutions to keep.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum IntPick {
    /// Every solution.
    Both,
    /// The one nearest this point.
    Near(Point),
    /// The one left (right) of the line from the first leg's base to the
    /// second's.
    Left,
    Right,
}

/// Distances closer than this count as touching (tangent): 0.1 mm.
const INT_TOL: f64 = 1e-4;

/// Where two legs cross: 0, 1 or 2 points. Refused for parallel lines
/// (no single crossing), circles about the same centre, a circle whose
/// radius + offset isn't more than 0, and non-numbers.
pub fn intersect(a: &IntLeg, b: &IntLeg) -> Result<Vec<Point>> {
    enum Shape {
        Line(Point, (f64, f64)),
        Circle(Point, f64),
    }
    let shape = |leg: &IntLeg| -> Result<Shape> {
        match *leg {
            IntLeg::Dir { base, azimuth, offset } => {
                if !(base.n.is_finite() && base.e.is_finite() && azimuth.is_finite() && offset.is_finite()) {
                    return err("A direction leg needs numbers");
                }
                let (un, ue) = (azimuth.cos(), azimuth.sin());
                // Right of (un, ue) is (−ue, un).
                Ok(Shape::Line(Point::new(base.n - ue * offset, base.e + un * offset), (un, ue)))
            }
            IntLeg::Dist { base, radius, offset } => {
                if !(base.n.is_finite() && base.e.is_finite() && radius.is_finite() && offset.is_finite()) {
                    return err("A distance leg needs numbers");
                }
                let r = radius + offset;
                if r <= 0.0 {
                    return err(format!("A distance of {radius} with offset {offset} leaves no circle"));
                }
                Ok(Shape::Circle(base, r))
            }
        }
    };
    let line_circle = |p: Point, (un, ue): (f64, f64), c: Point, r: f64| {
        let t = (c.n - p.n) * un + (c.e - p.e) * ue;
        let foot = Point::new(p.n + un * t, p.e + ue * t);
        let h = (c.n - foot.n).hypot(c.e - foot.e);
        if h > r + INT_TOL {
            Vec::new()
        } else if h > r - INT_TOL {
            vec![foot]
        } else {
            let s = (r * r - h * h).sqrt();
            vec![Point::new(foot.n - un * s, foot.e - ue * s), Point::new(foot.n + un * s, foot.e + ue * s)]
        }
    };
    Ok(match (shape(a)?, shape(b)?) {
        (Shape::Line(p1, (an, ae)), Shape::Line(p2, (bn, be))) => {
            let cross = an * be - ae * bn;
            if cross.abs() < 1e-9 {
                return err("The two directions are parallel: they don't cross");
            }
            // p1 + t·a = p2 + s·b
            let (dn, de) = (p2.n - p1.n, p2.e - p1.e);
            let t = (dn * be - de * bn) / cross;
            vec![Point::new(p1.n + an * t, p1.e + ae * t)]
        }
        (Shape::Line(p, u), Shape::Circle(c, r)) | (Shape::Circle(c, r), Shape::Line(p, u)) => line_circle(p, u, c, r),
        (Shape::Circle(c1, r1), Shape::Circle(c2, r2)) => {
            let (dn, de) = (c2.n - c1.n, c2.e - c1.e);
            let d = dn.hypot(de);
            if d < 0.001 {
                return err("The two distances are from the same spot: circles about one centre");
            }
            if d > r1 + r2 + INT_TOL || d < (r1 - r2).abs() - INT_TOL {
                return Ok(Vec::new());
            }
            let (un, ue) = (dn / d, de / d);
            // Along c1→c2 to the chord, then across it.
            let x = (d * d + r1 * r1 - r2 * r2) / (2.0 * d);
            let h2 = r1 * r1 - x * x;
            let mid = Point::new(c1.n + un * x, c1.e + ue * x);
            if h2 < INT_TOL * INT_TOL {
                vec![mid]
            } else {
                let h = h2.sqrt();
                // Left of c1→c2 first, then right ((−ue, un) is right).
                vec![Point::new(mid.n + ue * h, mid.e - un * h), Point::new(mid.n - ue * h, mid.e + un * h)]
            }
        }
    })
}

/// Keep the solutions `pick` asks for. `from` → `to` is the line LEFT and
/// RIGHT are judged against (the legs' bases). Refused when LEFT/RIGHT
/// can't tell the solutions apart (all on one side, or one on the line).
pub fn pick_intersections(sols: Vec<Point>, pick: IntPick, from: Point, to: Point) -> Result<Vec<Point>> {
    if sols.len() < 2 {
        return Ok(sols);
    }
    let side = |p: &Point| {
        let (dn, de) = (to.n - from.n, to.e - from.e);
        let len = dn.hypot(de).max(1e-12);
        // + right of from→to.
        ((p.e - from.e) * dn - (p.n - from.n) * de) / len
    };
    match pick {
        IntPick::Both => Ok(sols),
        IntPick::Near(q) => {
            let d = |p: &Point| (p.n - q.n).hypot(p.e - q.e);
            Ok(sols.into_iter().min_by(|x, y| d(x).total_cmp(&d(y))).into_iter().collect())
        }
        IntPick::Left | IntPick::Right => {
            let want_right = pick == IntPick::Right;
            let keep: Vec<Point> = sols.iter().copied().filter(|p| if want_right { side(p) > INT_TOL } else { side(p) < -INT_TOL }).collect();
            if keep.len() != 1 {
                return err("LEFT/RIGHT can't tell these solutions apart (judged against the line between the two bases): use PICK=NEAR:<n>,<e>");
            }
            Ok(keep)
        }
    }
}
