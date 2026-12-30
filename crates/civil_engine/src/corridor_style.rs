// SPDX-License-Identifier: GPL-3.0-or-later
//! Corridor styles (`<project>/corridor-styles.json`), after Civil 3D's Code
//! Set Style: how each point code's feature line is drawn (colour, layer,
//! linetype, shown or not), and which extras a corridor draws (region
//! boundaries, region labels, frequency lines).
//!
//! The code set is the project's: one style per code, for every corridor.
//! The display switches have a project value and, per corridor, its own
//! overrides. The file holds only what the user changed; everything else
//! follows the built-in defaults ([`default_code`]), so a project without
//! the file draws with them.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The file's name in the project folder.
pub const FILE_NAME: &str = "corridor-styles.json";
/// By-layer colour (AutoCAD colour index 256).
pub const COLOR_BYLAYER: i16 = 256;

/// The linetypes a code can be drawn with: the host's catalog names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Linetype {
    #[default]
    Continuous,
    Dashed,
    Hidden,
    Center,
    Dashdot,
    Dot,
    Phantom,
}

impl Linetype {
    pub const ALL: [Linetype; 7] = [Self::Continuous, Self::Dashed, Self::Hidden, Self::Center, Self::Dashdot, Self::Dot, Self::Phantom];

    /// The name options and lists show.
    pub fn name(self) -> &'static str {
        match self {
            Self::Continuous => "continuous",
            Self::Dashed => "dashed",
            Self::Hidden => "hidden",
            Self::Center => "center",
            Self::Dashdot => "dashdot",
            Self::Dot => "dot",
            Self::Phantom => "phantom",
        }
    }

    /// The drawing's linetype name; `None` for continuous (by layer).
    pub fn table_name(self) -> Option<&'static str> {
        match self {
            Self::Continuous => None,
            Self::Dashed => Some("DASHED"),
            Self::Hidden => Some("HIDDEN"),
            Self::Center => Some("CENTER"),
            Self::Dashdot => Some("DASHDOT"),
            Self::Dot => Some("DOT"),
            Self::Phantom => Some("PHANTOM"),
        }
    }

    /// The catalog's pattern (signed lengths: dash, gap, 0 = dot), used to
    /// make the linetype in a drawing that has none of that name.
    pub fn pattern(self) -> &'static [f64] {
        match self {
            Self::Continuous => &[],
            Self::Dashed => &[12.7, -6.35],
            Self::Hidden => &[6.35, -3.175],
            Self::Center => &[31.75, -6.35, 6.35, -6.35],
            Self::Dashdot => &[12.7, -6.35, 0.0, -6.35],
            Self::Dot => &[0.0, -6.35],
            Self::Phantom => &[31.75, -6.35, 6.35, -6.35, 6.35, -6.35],
        }
    }

    /// A typed name, in any case; `centre` and `dash-dot` are understood.
    pub fn parse(text: &str) -> Option<Self> {
        let t: String = text.trim().to_ascii_lowercase().chars().filter(|c| !matches!(c, ' ' | '_' | '-')).collect();
        match t.as_str() {
            "solid" | "bylayer" => Some(Self::Continuous),
            "centre" => Some(Self::Center),
            _ => Self::ALL.into_iter().find(|l| l.name() == t),
        }
    }
}

/// What the user set for one code; an unset field follows the default.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeStyle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<i16>,
    /// The code's own layer; unset is the corridor feature line layer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linetype: Option<Linetype>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
}

impl CodeStyle {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// A code's style with every field decided.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedCode {
    /// Colour index, 1 to 255, or [`COLOR_BYLAYER`].
    pub color: i16,
    /// The code's own layer; `None` is the corridor feature line layer.
    pub layer: Option<String>,
    pub linetype: Linetype,
    pub visible: bool,
}

/// The extras a corridor draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Display {
    /// A line across the corridor at each region's start and end.
    #[serde(default = "yes")]
    pub regions: bool,
    /// The region's assembly and stations, at its start.
    #[serde(default = "yes")]
    pub region_labels: bool,
    /// The line across each station (Civil 3D's frequency lines).
    #[serde(default = "yes")]
    pub sections: bool,
}

fn yes() -> bool {
    true
}

impl Default for Display {
    fn default() -> Self {
        Self { regions: true, region_labels: true, sections: true }
    }
}

/// One corridor's own display switches; an unset one follows the project's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayOverrides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regions: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_labels: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sections: Option<bool>,
}

impl DisplayOverrides {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn apply(&self, base: Display) -> Display {
        Display {
            regions: self.regions.unwrap_or(base.regions),
            region_labels: self.region_labels.unwrap_or(base.region_labels),
            sections: self.sections.unwrap_or(base.sections),
        }
    }
}

fn is_default_display(d: &Display) -> bool {
    *d == Display::default()
}

fn one() -> u32 {
    1
}

/// The project's corridor styles. `Default` is what a project with no file
/// draws with: the built-in palette, region boundaries and labels on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CorridorStyles {
    #[serde(default = "one")]
    pub version: u32,
    /// Per code (upper case): what the user set.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub codes: BTreeMap<String, CodeStyle>,
    /// The project's display switches.
    #[serde(default, skip_serializing_if = "is_default_display")]
    pub display: Display,
    /// Per corridor (lower case name): its own switches.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub corridors: BTreeMap<String, DisplayOverrides>,
    /// Every own layer a code has ever been given, so a drawing made with
    /// an earlier style is still found (and erased) after the layer is
    /// changed or the style reset.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<String>,
    /// Per corridor (lower case name): which shapes its plan hatch shows;
    /// a corridor not listed shows [`HatchShow::Top`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hatch: BTreeMap<String, HatchShow>,
    /// Per corridor (lower case name): the upper-left corner (northing,
    /// easting) of its plan hatch legend (`RD_CORRHATCHLEGEND`, F3.5); a
    /// corridor not listed has none.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub legend: BTreeMap<String, [f64; 2]>,
}

impl Default for CorridorStyles {
    fn default() -> Self {
        Self { version: 1, codes: BTreeMap::new(), display: Display::default(), corridors: BTreeMap::new(), layers: Vec::new(), hatch: BTreeMap::new(), legend: BTreeMap::new() }
    }
}

/// Which of a corridor's shapes are hatched in plan (F3, user 2026-11-19:
/// "I can't have them all, but I want to select").
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HatchShow {
    /// Shapes that reach the finished top (pavement, curb, sidewalk).
    #[default]
    Top,
    All,
    None,
    /// These shape codes (upper case, as [`code_key`] keys them).
    Custom(Vec<String>),
}

impl HatchShow {
    /// Shown: a shape with `code` that does (`top`) or doesn't reach the top.
    pub fn shows(&self, code: &str, top: bool) -> bool {
        match self {
            Self::Top => top,
            Self::All => true,
            Self::None => false,
            Self::Custom(codes) => {
                let k = code_key(code);
                codes.iter().any(|c| *c == k)
            }
        }
    }

    /// Typed form: `TOP`, `ALL`, `NONE` or `<code>,<code>…`.
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim();
        Some(match t.to_ascii_uppercase().as_str() {
            "" => return None,
            "TOP" => Self::Top,
            "ALL" => Self::All,
            "NONE" | "OFF" => Self::None,
            _ => {
                let mut codes: Vec<String> = Vec::new();
                for c in t.split(',').map(code_key).filter(|c| !c.is_empty()) {
                    if !codes.contains(&c) {
                        codes.push(c);
                    }
                }
                if codes.is_empty() {
                    return None;
                }
                Self::Custom(codes)
            }
        })
    }

    /// The typed form back, which [`Self::parse`] reads as this choice: one
    /// shape code spelled like a preset (`TOP`) gets a trailing comma, so
    /// it stays a code.
    pub fn typed(&self) -> String {
        match self {
            Self::Top => "TOP".into(),
            Self::All => "ALL".into(),
            Self::None => "NONE".into(),
            Self::Custom(c) => match c.as_slice() {
                [one] if matches!(one.as_str(), "TOP" | "ALL" | "NONE" | "OFF") => format!("{one},"),
                _ => c.join(","),
            },
        }
    }
}

/// A code as the style keys it: trimmed, upper case, with `_` for each
/// space (the typed line carries `Sub Grade CL` as `Sub_Grade_CL`).
pub fn code_key(code: &str) -> String {
    code.split_whitespace().collect::<Vec<_>>().join("_").to_uppercase()
}

/// The built-in colour and linetype of a code: (colour, linetype). Codes it
/// does not know are by layer and continuous, as corridors were always drawn.
pub fn default_code(code: &str) -> (i16, Linetype) {
    let k: String = code_key(code).replace('-', "_");
    let k = k.as_str();
    let is = |names: &[&str]| names.contains(&k);
    let has = |parts: &[&str]| parts.iter().any(|p| k.contains(p));
    use Linetype::{Center, Continuous, Hidden};
    // Below the finished top: pavement bottoms, subgrade, datum.
    if is(&["PB", "ETWB", "DATUM", "SG", "SUBGRADE"]) || k.ends_with("_BOT") || has(&["SUB_GRADE", "SUBBASE", "SG_"]) {
        return (8, Hidden);
    }
    if is(&["CL", "CROWN", "PGL", "CENTERLINE", "CENTRELINE"]) || k.ends_with("_CL") {
        return (1, Center);
    }
    if has(&["DAYLIGHT"]) || is(&["DL", "CATCH", "TOE", "HINGE"]) {
        return (3, Continuous);
    }
    if has(&["DITCH"]) || is(&["BOD", "FOD"]) {
        return (140, Continuous);
    }
    if has(&["SIDEWALK", "WALK"]) || is(&["BOW", "BOW_TOP", "SW"]) {
        return (9, Continuous);
    }
    if has(&["FLOWLINE", "GUTTER", "GUT_"]) || is(&["LOG", "LOG_TOP", "FL", "LIP"]) {
        return (4, Continuous);
    }
    if has(&["CURB", "KERB"]) || is(&["BOC", "BOC_TOP", "FOC", "FOC_TOP", "TOC", "TC"]) {
        return (5, Continuous);
    }
    if has(&["SHOULDER", "SHLD"]) || is(&["EPS", "EOS", "ES", "EPS_GVL", "EPS_PAVE"]) {
        return (30, Continuous);
    }
    if is(&["ETW", "EOP", "EOTW", "EP", "LANE"]) {
        return (7, Continuous);
    }
    (COLOR_BYLAYER, Continuous)
}

/// The code of a corridor point name. An assembly names its points code
/// and side (`EOP_L`, `EOP_R`), numbered when the code is used again on a
/// side (`EOP_R2`, `CL2`). `known` are codes that exist (the project's code
/// library, the style's own): a name that is one of them is its own code,
/// whatever its ending.
pub fn code_of(point: &str, known: &[String]) -> String {
    let knows = |c: &str| known.iter().any(|k| k.eq_ignore_ascii_case(c));
    let name = point.trim();
    if knows(name) {
        return name.to_owned();
    }
    let digits = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let upper = digits.to_ascii_uppercase();
    if (upper.ends_with("_L") || upper.ends_with("_R")) && digits.len() > 2 {
        return digits[..digits.len() - 2].to_owned();
    }
    if digits.len() < name.len() && !digits.is_empty() && knows(digits) {
        return digits.to_owned();
    }
    name.to_owned()
}

impl CorridorStyles {
    /// The project's styles (`<dir>/corridor-styles.json`); none or a damaged
    /// file gives the defaults.
    pub fn load(dir: &std::path::Path) -> Self {
        crate::damaged::read_or_default(&dir.join(FILE_NAME))
    }

    /// Write them to `<dir>/corridor-styles.json`.
    pub fn save(&self, dir: &std::path::Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        crate::project::write_atomic(&dir.join(FILE_NAME), text)
    }
}

impl CorridorStyles {
    /// What the user set for `code`, if anything.
    pub fn code(&self, code: &str) -> Option<&CodeStyle> {
        self.codes.get(&code_key(code))
    }

    /// The style `code` is drawn with: what the user set, on the default.
    pub fn resolve(&self, code: &str) -> ResolvedCode {
        let (color, linetype) = default_code(code);
        let set = self.code(code).cloned().unwrap_or_default();
        ResolvedCode {
            color: set.color.unwrap_or(color),
            layer: set.layer.filter(|l| !l.trim().is_empty()),
            linetype: set.linetype.unwrap_or(linetype),
            visible: set.visible.unwrap_or(true),
        }
    }

    /// Change `code`'s style; one left with nothing set is dropped. A new
    /// own layer is remembered in `layers`.
    pub fn set_code(&mut self, code: &str, edit: impl FnOnce(&mut CodeStyle)) {
        let key = code_key(code);
        let mut style = self.codes.remove(&key).unwrap_or_default();
        edit(&mut style);
        if let Some(layer) = style.layer.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
            if !self.layers.iter().any(|l| l.eq_ignore_ascii_case(layer)) {
                self.layers.push(layer.to_owned());
            }
        }
        if !style.is_empty() {
            self.codes.insert(key, style);
        }
    }

    /// One corridor's own switches.
    pub fn overrides(&self, corridor: &str) -> DisplayOverrides {
        self.corridors.get(&corridor.to_lowercase()).copied().unwrap_or_default()
    }

    /// Store a corridor's own switches; empty ones are dropped.
    pub fn set_overrides(&mut self, corridor: &str, o: DisplayOverrides) {
        let key = corridor.to_lowercase();
        if o.is_empty() {
            self.corridors.remove(&key);
        } else {
            self.corridors.insert(key, o);
        }
    }

    /// The switches `corridor` draws with.
    pub fn display_of(&self, corridor: &str) -> Display {
        self.overrides(corridor).apply(self.display)
    }

    /// A renamed corridor keeps its switches, its hatch choice and its
    /// legend.
    pub fn rename_corridor(&mut self, old: &str, new: &str) -> bool {
        let legend = match self.legend.remove(&old.to_lowercase()) {
            Some(at) => {
                self.legend.insert(new.to_lowercase(), at);
                true
            }
            None => false,
        };
        let hatch = match self.hatch.remove(&old.to_lowercase()) {
            Some(h) => {
                self.hatch.insert(new.to_lowercase(), h);
                true
            }
            None => legend,
        };
        match self.corridors.remove(&old.to_lowercase()) {
            Some(o) => {
                self.corridors.insert(new.to_lowercase(), o);
                true
            }
            None => hatch,
        }
    }

    /// Which shapes `corridor`'s plan hatch shows.
    pub fn hatch_of(&self, corridor: &str) -> HatchShow {
        self.hatch.get(&corridor.to_lowercase()).cloned().unwrap_or_default()
    }

    /// Where `corridor`'s plan hatch legend is: its upper-left corner
    /// (northing, easting), `None` when it has none.
    pub fn legend_of(&self, corridor: &str) -> Option<[f64; 2]> {
        self.legend.get(&corridor.to_lowercase()).copied()
    }

    /// Place `corridor`'s plan hatch legend, or remove it (`None`).
    pub fn set_legend(&mut self, corridor: &str, at: Option<[f64; 2]>) {
        let key = corridor.to_lowercase();
        match at {
            Some(at) => self.legend.insert(key, at),
            None => self.legend.remove(&key),
        };
    }

    /// Store `corridor`'s hatch choice; the default (top shapes) isn't kept.
    pub fn set_hatch(&mut self, corridor: &str, show: HatchShow) {
        let key = corridor.to_lowercase();
        if show == HatchShow::Top {
            self.hatch.remove(&key);
        } else {
            self.hatch.insert(key, show);
        }
    }

    /// Back to the built-in code styles and switches. Corridors' own
    /// switches and the remembered layers stay.
    pub fn reset(&mut self) {
        self.codes.clear();
        self.display = Display::default();
    }

    /// Every own layer a code has or had, without repeats.
    pub fn own_layers(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let current = self.codes.values().filter_map(|c| c.layer.as_deref());
        for l in self.layers.iter().map(String::as_str).chain(current).map(str::trim).filter(|l| !l.is_empty()) {
            if !out.iter().any(|o| o.eq_ignore_ascii_case(l)) {
                out.push(l.to_owned());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_or_old_file_is_the_defaults() {
        let empty: CorridorStyles = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, CorridorStyles::default());
        assert_eq!(empty.display, Display { regions: true, region_labels: true, sections: true });
        // Nothing set writes nothing but the version.
        assert_eq!(serde_json::to_string(&empty).unwrap(), r#"{"version":1}"#);
        // A file with only some fields keeps the rest at their defaults.
        let some: CorridorStyles =
            serde_json::from_str(r#"{"codes":{"ETW":{"color":6}},"display":{"regions":false},"corridors":{"main road":{"sections":false}}}"#).unwrap();
        assert_eq!(some.resolve("etw").color, 6);
        assert_eq!(some.resolve("etw").linetype, Linetype::Continuous);
        assert!(!some.display.regions && some.display.region_labels && some.display.sections);
        let d = some.display_of("Main Road");
        assert!(!d.regions && d.region_labels && !d.sections);
        assert_eq!(some.display_of("Other"), some.display);
        let again: CorridorStyles = serde_json::from_str(&serde_json::to_string(&some).unwrap()).unwrap();
        assert_eq!(again, some);
    }

    #[test]
    fn codes_resolve_to_the_palette_then_the_fallback() {
        let mut s = CorridorStyles::default();
        for (code, color, lt) in [
            ("ETW", 7, Linetype::Continuous),
            ("EOP", 7, Linetype::Continuous),
            ("CL", 1, Linetype::Center),
            ("Crown", 1, Linetype::Center),
            ("EPS", 30, Linetype::Continuous),
            ("LOG_TOP", 4, Linetype::Continuous),
            ("Flowline_Gutter", 4, Linetype::Continuous),
            ("BOC_TOP", 5, Linetype::Continuous),
            ("Back_Curb", 5, Linetype::Continuous),
            ("BOW_TOP", 9, Linetype::Continuous),
            ("Ditch_In", 140, Linetype::Continuous),
            ("DL", 3, Linetype::Continuous),
            ("Daylight_Cut", 3, Linetype::Continuous),
            ("ETWB", 8, Linetype::Hidden),
            ("GUT_BOT", 8, Linetype::Hidden),
            ("Sub Grade CL", 8, Linetype::Hidden),
            ("Whatever", COLOR_BYLAYER, Linetype::Continuous),
        ] {
            let r = s.resolve(code);
            assert_eq!((r.color, r.linetype), (color, lt), "{code}");
            assert!(r.visible && r.layer.is_none(), "{code}");
        }
        s.set_code("etw", |c| {
            c.color = Some(2);
            c.layer = Some("C-CORR-FEAT-ETW".into());
        });
        s.set_code("Whatever", |c| c.visible = Some(false));
        let r = s.resolve("ETW");
        assert_eq!((r.color, r.layer.as_deref(), r.linetype, r.visible), (2, Some("C-CORR-FEAT-ETW"), Linetype::Continuous, true));
        assert!(!s.resolve("WHATEVER").visible);
        // Setting everything back drops the entry; the layer is remembered.
        s.set_code("ETW", |c| *c = CodeStyle::default());
        assert!(s.code("ETW").is_none());
        assert_eq!(s.own_layers(), ["C-CORR-FEAT-ETW"]);
        s.reset();
        assert!(s.codes.is_empty());
        assert_eq!(s.own_layers(), ["C-CORR-FEAT-ETW"]);
    }

    #[test]
    fn a_point_name_gives_its_code() {
        let known = vec!["EOP".to_owned(), "CL".to_owned(), "LOG_TOP".to_owned(), "LANE1".to_owned(), "TURN_L".to_owned()];
        for (point, code) in [
            ("EOP_L", "EOP"),
            ("EOP_R", "EOP"),
            ("EOP_R2", "EOP"),
            ("CL", "CL"),
            ("CL2", "CL"),
            ("LOG_TOP_L", "LOG_TOP"),
            ("LOG_TOP", "LOG_TOP"),
            ("ETW_L", "ETW"),
            ("etwb_r", "etwb"),
            ("LANE1", "LANE1"),
            ("LANE1_R", "LANE1"),
            ("TURN_L", "TURN_L"),
            ("Free7", "Free7"),
            ("_L", "_L"),
        ] {
            assert_eq!(code_of(point, &known), code, "{point}");
        }
    }

    #[test]
    fn linetypes_parse_by_name() {
        for l in Linetype::ALL {
            assert_eq!(Linetype::parse(&l.name().to_uppercase()), Some(l));
            assert_eq!(l.table_name().is_none(), l == Linetype::Continuous);
            assert_eq!(l.pattern().is_empty(), l == Linetype::Continuous);
        }
        assert_eq!(Linetype::parse("Centre"), Some(Linetype::Center));
        assert_eq!(Linetype::parse("dash-dot"), Some(Linetype::Dashdot));
        assert_eq!(Linetype::parse("wavy"), None);
    }

    #[test]
    fn a_renamed_corridor_keeps_its_switches() {
        let mut s = CorridorStyles::default();
        s.set_overrides("Main Road", DisplayOverrides { regions: Some(false), ..Default::default() });
        assert!(s.rename_corridor("MAIN ROAD", "Ring"));
        assert!(!s.display_of("ring").regions);
        assert!(s.display_of("Main Road").regions);
        s.set_overrides("Ring", DisplayOverrides::default());
        assert!(s.corridors.is_empty());
    }

    #[test]
    fn hatch_choice_per_corridor() {
        let mut s = CorridorStyles::default();
        assert_eq!(s.hatch_of("Main"), HatchShow::Top);
        assert!(s.hatch_of("Main").shows("Pave1", true));
        assert!(!s.hatch_of("Main").shows("Base", false));
        s.set_hatch("Main", HatchShow::parse("pave1, sub grade").unwrap());
        assert_eq!(s.hatch_of("main"), HatchShow::Custom(vec!["PAVE1".into(), "SUB_GRADE".into()]));
        assert!(s.hatch_of("MAIN").shows("Sub Grade", false));
        assert!(!s.hatch_of("MAIN").shows("Curb", true));
        let json = serde_json::to_string(&s).unwrap();
        let back: CorridorStyles = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);
        assert!(s.rename_corridor("Main", "Ring"));
        assert_eq!(s.hatch_of("ring").typed(), "PAVE1,SUB_GRADE");
        s.set_hatch("Ring", HatchShow::Top);
        assert!(s.hatch.is_empty(), "the default isn't stored");
        assert_eq!(HatchShow::parse("off"), Some(HatchShow::None));
        assert_eq!(HatchShow::parse("All"), Some(HatchShow::All));
        assert_eq!(HatchShow::parse(" , "), None);
        assert!(HatchShow::All.shows("x", false) && !HatchShow::None.shows("x", true));
    }

    #[test]
    fn hatch_codes_are_listed_once_and_a_code_named_like_a_preset_stays_a_code() {
        assert_eq!(HatchShow::parse("Pave1,Base,pave1"), Some(HatchShow::Custom(vec!["PAVE1".into(), "BASE".into()])));
        for name in ["TOP", "ALL", "NONE", "OFF"] {
            let one = HatchShow::Custom(vec![name.into()]);
            assert_eq!(HatchShow::parse(&one.typed()), Some(one.clone()), "{name} alone");
            assert!(one.shows(name, false) && !one.shows("Pave1", true));
        }
        let two = HatchShow::Custom(vec!["TOP".into(), "BASE".into()]);
        assert_eq!(two.typed(), "TOP,BASE");
        assert_eq!(HatchShow::parse(&two.typed()), Some(two));
    }
}
