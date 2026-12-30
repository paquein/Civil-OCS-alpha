// SPDX-License-Identifier: GPL-3.0-or-later
//! The starter library (plan question 6, #1493; workflow review F1).
//!
//! What a first install's library folder is seeded with, and what every
//! project can take from the library even when the user's folder was made
//! before a starter existed: subassemblies Lane, Curb, Shoulder and
//! Daylight, the assemblies Sample (lane and curb) and Basic Road (lane,
//! shoulder and daylight, the one that ties into the ground), and the
//! starter `codes.json`.
//!
//! The composer writes these as ordinary files the user can open, edit and
//! delete (`civil_editor`'s `composer_starter`). The Corridor dialog lists
//! the library's assemblies and these starters, and copies the one picked
//! into the project ([`crate::project::Project::copy_library_assembly`]).

use std::path::{Path, PathBuf};

use crate::corridor::Side;
use crate::subassembly::{
    AssemblyFile, Entity, LinkTemplate, Mark, ParamValue, Parameter, ParameterValue, PCodeLibrary, Piece, PointTemplate,
    RuleTemplate, ShapeTemplate, Subassembly, TargetDef, TargetKind, ASSEMBLY_VERSION, VERSION,
};

/// The library folder's subfolder for assemblies.
pub const ASSEMBLIES: &str = "assemblies";

/// The starter that ties a first corridor into the ground.
pub const BASIC_ROAD: &str = "Basic Road";

/// `~/.config/OpenCADStudio/civil-library/`, the library the composer opens
/// unless `--library` names another. `$XDG_CONFIG_HOME` wins over `$HOME`,
/// as it does for Open CAD Studio's own settings.
pub fn default_library_folder() -> PathBuf {
    library_folder(std::env::var_os("XDG_CONFIG_HOME").as_deref(), std::env::var_os("HOME").as_deref())
}

/// [`default_library_folder`] from the two variables.
pub fn library_folder(config_home: Option<&std::ffi::OsStr>, home: Option<&std::ffi::OsStr>) -> PathBuf {
    let base = config_home
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::paths::config_fallback(home));
    base.join("OpenCADStudio").join("civil-library")
}

/// The starter subassemblies, in library order.
pub fn subassemblies() -> Vec<Subassembly> {
    vec![lane(), curb(), shoulder(), daylight()]
}

/// The starter assemblies: Basic Road first, as it is the one that ties a
/// corridor into the ground.
pub fn assemblies() -> Vec<AssemblyFile> {
    vec![basic_road(), sample()]
}

/// The starter assembly called `name` (case ignored) and the starter
/// subassemblies it uses.
pub fn assembly(name: &str) -> Option<(AssemblyFile, Vec<Subassembly>)> {
    let file = assemblies().into_iter().find(|a| a.name.eq_ignore_ascii_case(name.trim()))?;
    let subs = subassemblies().into_iter().filter(|s| file.pieces.iter().any(|p| p.subassembly == s.name)).collect();
    Some((file, subs))
}

/// The starter files, by path under the library folder, as pretty JSON in
/// the composer's own layout. Every starter is validated first: an invalid
/// one would show in the window as an error, not as a start.
pub fn files() -> Result<Vec<(String, String)>, String> {
    let codes = PCodeLibrary::default();
    let mut out = Vec::new();
    for sub in subassemblies() {
        sub.validate().map_err(|e| format!("The starter {} is not valid: {e}", sub.name))?;
        out.push((format!("{}.json", sub.name), pretty(&sub)));
    }
    let subs = subassemblies();
    for file in assemblies() {
        file.validate().map_err(|e| format!("The starter assembly {} is not valid: {e}", file.name))?;
        file.resolve_with(&subs, &codes).map_err(|e| format!("The starter assembly {} does not resolve: {e}", file.name))?;
        out.push((format!("{ASSEMBLIES}/{}.json", file.name), pretty(&file)));
    }
    codes.validate().map_err(|e| format!("The starter codes.json is not valid: {e}"))?;
    out.push((PCodeLibrary::FILE_NAME.to_owned(), pretty(&codes)));
    Ok(out)
}

/// Pretty JSON, in the layout the composer's own Save writes.
fn pretty<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string_pretty(value).expect("a starter is serializable")
}

/// The assemblies in library folder `library`, by file name, sorted.
pub fn library_assembly_names(library: &Path) -> Vec<String> {
    let mut out: Vec<String> = crate::names::sorted_paths(&library.join(ASSEMBLIES))
        .into_iter()
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("json")))
        .filter_map(|p| Some(p.file_stem()?.to_str()?.to_owned()))
        .collect();
    out.sort_by_key(|n| n.to_lowercase());
    out
}

/// The assemblies the library offers a project: those in the folder
/// `library`, then the starters it has no file for (a folder made before
/// a starter existed still offers it). Sorted within each part.
pub fn library_choices(library: &Path) -> Vec<String> {
    let mut out = library_assembly_names(library);
    for a in assemblies() {
        if !out.iter().any(|n| n.eq_ignore_ascii_case(&a.name)) {
            out.push(a.name);
        }
    }
    out
}

/// Whether library assembly `name` (in the folder, else a starter) finds
/// the ground; `None` when it can't be read.
pub fn library_assembly_finds_ground(library: &Path, name: &str) -> Option<bool> {
    let name = name.trim();
    if let Some(found) = library_assembly_names(library).into_iter().find(|n| n.eq_ignore_ascii_case(name)) {
        let file = AssemblyFile::load(&library.join(ASSEMBLIES).join(format!("{found}.json"))).ok()?;
        let mut any = false;
        for piece in &file.pieces {
            let sub = Subassembly::load(&library.join(format!("{}.json", piece.subassembly))).ok()?;
            any |= finds_ground(&sub);
        }
        return Some(any);
    }
    let (_, subs) = assembly(name)?;
    Some(subs.iter().any(finds_ground))
}

/// Whether a subassembly finds the ground: one of its points is a daylight
/// or an "on surface" point.
pub fn finds_ground(sub: &Subassembly) -> bool {
    sub.points.iter().any(|p| {
        matches!(p.rule, RuleTemplate::SlopeToSurface { .. } | RuleTemplate::DeltaXOnSurface { .. } | RuleTemplate::SideSlope { .. })
    })
}

fn number(value: f64) -> ParamValue {
    ParamValue::Number(value)
}

fn name(value: &str) -> ParamValue {
    ParamValue::Name(value.to_owned())
}

fn parameter(name: &str, value: f64) -> Parameter {
    Parameter::new(name.to_owned(), ParameterValue::Number(value))
}

fn point(name: &str, code: Option<&str>, from: Option<&str>, rule: RuleTemplate) -> PointTemplate {
    PointTemplate { rme: Vec::new(),
        name: name.to_owned(),
        codes: code.map(str::to_owned).into_iter().collect(),
        line_by_name: false,
        from: from.map(str::to_owned),
        rule,
        reverse: false,
        superelevation: false,
        shoulder: false,
        target: None,
        elevation_target: None,
        mark: Mark::Always,
        auxiliary: false,
    }
}

/// A point whose corridor line is named by the point itself instead of a
/// shared P-code. Two points of one side can't both be `EOP_R`, so only the
/// lane's true edge code is `EOP`; every other line gets its own
/// descriptive name (`PavementBottom_R`, `CurbTopFront_R`), and no code is
/// needed.
fn named_point(name: &str, from: Option<&str>, rule: RuleTemplate) -> PointTemplate {
    PointTemplate { line_by_name: true, ..point(name, None, from, rule) }
}

fn link(from: &str, to: &str, code: &str) -> LinkTemplate {
    LinkTemplate { rme: Vec::new(), from: from.to_owned(), to: to.to_owned(), codes: vec![code.to_owned()], mark: Mark::Always, auxiliary: false }
}

/// A 3.5 m lane falling at 2 %, with its pavement bottom 0.07 m below the
/// top edge. Only the edge takes the `EOP` code; the pavement bottom is a
/// line by its own name, so a corridor gets `PavementBottom_R`, not a
/// second `EOP_R`.
pub fn lane() -> Subassembly {
    Subassembly {
        version: VERSION,
        name: "Lane".to_owned(),
        side: Side::Right,
        parameters: vec![parameter("Width", 3.5)],
        targets: Vec::new(),
        geometry: vec![Entity::Polyline { vertices: vec![[0.0, 0.0], [3.5, -0.07], [3.5, -0.14]], closed: false }],
        points: vec![
            point("P1", Some("EOP"), None, RuleTemplate::WidthSlope { width: name("Width"), slope: number(-2.0) }),
            named_point("PavementBottom", Some("P1"), RuleTemplate::Depth { depth: number(0.07) }),
        ],
        links: vec![link("Origin", "P1", "TOP"), link("P1", "PavementBottom", "DATUM")],
        shapes: vec![ShapeTemplate { rme: Vec::new(),
            name: "Pavement".to_owned(),
            code: Some("Pavement".to_owned()),
            points: vec!["Origin".to_owned(), "P1".to_owned(), "PavementBottom".to_owned()],
            look: None,
        }],
        logic: None,
    }
}

/// A 0.15 m curb: up from the attachment point, 0.15 m across its top, then
/// back down to the ground. Every point is a line by its own name: the
/// curb's three lines are distinct features, not more `EOP` edges.
pub fn curb() -> Subassembly {
    Subassembly {
        version: VERSION,
        name: "Curb".to_owned(),
        side: Side::Right,
        parameters: vec![parameter("Height", 0.15), parameter("TopWidth", 0.15)],
        targets: Vec::new(),
        geometry: vec![Entity::Polyline {
            vertices: vec![[0.0, 0.0], [0.0, 0.15], [0.15, 0.15], [0.15, 0.0]],
            closed: false,
        }],
        points: vec![
            named_point("CurbTopFront", None, RuleTemplate::Depth { depth: name("-Height") }),
            named_point("CurbTopBack", Some("CurbTopFront"), RuleTemplate::WidthSlope { width: name("TopWidth"), slope: number(0.0) }),
            named_point("CurbBackBottom", Some("CurbTopBack"), RuleTemplate::Depth { depth: name("Height") }),
        ],
        links: vec![
            link("Origin", "CurbTopFront", "TOP"),
            link("CurbTopFront", "CurbTopBack", "TOP"),
            link("CurbTopBack", "CurbBackBottom", "TOP"),
        ],
        shapes: vec![ShapeTemplate { rme: Vec::new(),
            name: "Curb".to_owned(),
            code: Some("Curb".to_owned()),
            points: vec![
                "Origin".to_owned(),
                "CurbTopFront".to_owned(),
                "CurbTopBack".to_owned(),
                "CurbBackBottom".to_owned(),
            ],
            look: None,
        }],
        logic: None,
    }
}

/// Civil 3D's BasicShoulder: `Width` m outwards at `Slope` % (1.5 m at
/// -4 %). Its edge is a shoulder point, so where the corridor has
/// superelevation it rolls over as a Civil 3D shoulder does.
pub fn shoulder() -> Subassembly {
    Subassembly {
        version: VERSION,
        name: "Shoulder".to_owned(),
        side: Side::Right,
        parameters: vec![parameter("Width", 1.5), parameter("Slope", -4.0)],
        targets: Vec::new(),
        geometry: vec![Entity::Polyline { vertices: vec![[0.0, 0.0], [1.5, -0.06]], closed: false }],
        points: vec![PointTemplate {
            shoulder: true,
            ..named_point("ShoulderEdge", None, RuleTemplate::WidthSlope { width: name("Width"), slope: name("Slope") })
        }],
        links: vec![link("Origin", "ShoulderEdge", "TOP")],
        shapes: Vec::new(),
        logic: None,
    }
}

/// Civil 3D's BasicSideSlopeCutDitch / DaylightBasic: from its attachment
/// point (the hinge), down to the ground at `FillSlope`:1 in fill, or up at
/// `CutSlope`:1 in cut, after a ditch `DitchDepth` m deep with a
/// `ForeslopeSlope`:1 foreslope and a `DitchWidth` m bottom (no ditch at a
/// depth of 0, the default). A slope that has not met the ground within
/// `MaxWidth` m stops there. It finds the ground on its `Surface` target,
/// which is the corridor's daylight surface unless the corridor maps it to
/// another.
pub fn daylight() -> Subassembly {
    Subassembly {
        version: VERSION,
        name: "Daylight".to_owned(),
        side: Side::Right,
        parameters: vec![
            parameter("CutSlope", 2.0),
            parameter("FillSlope", 3.0),
            parameter("MaxWidth", 50.0),
            parameter("DitchWidth", 0.0),
            parameter("DitchDepth", 0.0),
            parameter("ForeslopeSlope", 4.0),
        ],
        targets: vec![TargetDef { name: "Surface".to_owned(), kind: TargetKind::Surface }],
        // A sketch of the fill slope; the corridor places it on the ground.
        geometry: vec![Entity::Polyline { vertices: vec![[0.0, 0.0], [3.0, -1.0]], closed: false }],
        points: vec![PointTemplate {
            target: Some("Surface".to_owned()),
            ..named_point(
                "Daylight",
                None,
                RuleTemplate::SideSlope {
                    cut: name("CutSlope"),
                    fill: name("FillSlope"),
                    max_width: name("MaxWidth"),
                    ditch_width: name("DitchWidth"),
                    ditch_depth: name("DitchDepth"),
                    foreslope: name("ForeslopeSlope"),
                },
            )
        }],
        links: vec![link("Origin", "Daylight", "TOP")],
        shapes: Vec::new(),
        logic: None,
    }
}

fn piece(subassembly: &str, attach: Option<&str>) -> Piece {
    Piece { subassembly: subassembly.to_owned(), side: Some(Side::Right), attach: attach.map(str::to_owned), values: Vec::new(), mirror: true }
}

/// A lane and a curb on each side of the centreline: the sample assembly
/// the starter library ships, to place in a corridor as it is or to copy.
/// It has no daylight, so it does not tie into the ground.
pub fn sample() -> AssemblyFile {
    AssemblyFile { version: ASSEMBLY_VERSION, name: "Sample".to_owned(), pieces: vec![piece("Lane", None), piece("Curb", Some("EOP_R"))] }
}

/// Civil 3D's first assembly: a 3.5 m lane at -2 %, a 1.5 m shoulder at
/// -4 % and a daylight at 2:1 in cut and 3:1 in fill, on each side.
pub fn basic_road() -> AssemblyFile {
    AssemblyFile {
        version: ASSEMBLY_VERSION,
        name: BASIC_ROAD.to_owned(),
        pieces: vec![piece("Lane", None), piece("Shoulder", Some("EOP_R")), piece("Daylight", Some("ShoulderEdge_R"))],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_starter_file_is_valid() {
        let files = files().unwrap();
        let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            ["Lane.json", "Curb.json", "Shoulder.json", "Daylight.json", "assemblies/Basic Road.json", "assemblies/Sample.json", "codes.json"]
        );
        assert!(finds_ground(&daylight()) && !finds_ground(&lane()) && !finds_ground(&shoulder()));
    }

    /// Basic Road with the Daylight's ditch turned on (piece values), in
    /// cut: the ditch corners are placed after the shoulder edge with the
    /// side in their names, and the top runs through them.
    #[test]
    fn basic_road_digs_its_ditch_in_cut() {
        let (mut file, subs) = assembly("basic road").unwrap();
        file.pieces[2].values = vec![parameter("DitchDepth", 0.5), parameter("DitchWidth", 1.0)];
        let a = file.resolve_with(&subs, &PCodeLibrary::default()).unwrap();
        let ground = |_x: f64| Some(1.0);
        let p = a.place(Some(&ground)).unwrap();
        let at = |n: &str| p.get(n).unwrap_or_else(|| panic!("{n} placed"));
        let (ex, ey) = at("ShoulderEdge_R");
        let close = |(x, y): (f64, f64), (wx, wy): (f64, f64)| assert!((x - wx).abs() < 1e-6 && (y - wy).abs() < 1e-6, "{x} {y} vs {wx} {wy}");
        close(at("Daylight_R_DitchIn"), (ex + 2.0, ey - 0.5));
        close(at("Daylight_R_DitchOut"), (ex + 3.0, ey - 0.5));
        // 2:1 up from the ditch's outer corner to the ground at 1 m.
        let rise = 1.0 - (ey - 0.5);
        close(at("Daylight_R"), (ex + 3.0 + 2.0 * rise, 1.0));
        close(at("Daylight_L_DitchIn"), (-ex - 2.0, ey - 0.5));
        let link = |a: &str, b: &str| p.links.iter().any(|&(i, j)| p.points[i].0 == a && p.points[j].0 == b);
        assert!(link("ShoulderEdge_R", "Daylight_R_DitchIn") && link("Daylight_R_DitchIn", "Daylight_R_DitchOut") && link("Daylight_R_DitchOut", "Daylight_R"));
        assert!(!link("ShoulderEdge_R", "Daylight_R"), "the top does not jump the ditch");
    }
}
