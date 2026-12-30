// SPDX-License-Identifier: GPL-3.0-or-later
//! Civil 3D `.pkt` subassembly import (composer phase 1b).
//!
//! The plan is `docs/composer-plan.md`, section 'PKT import' (#1458, #1469);
//! the shape of the module follows leader #1528, #1530 (the `.atc` XML may
//! hold the defaults) and #1535 (a point may use an offset and an elevation
//! target together).
//!
//! A `.pkt` is a ZIP. Only its `.xaml` workflow and its `.atc` tool
//! definition are read, into memory: the compiled `.dll` is never
//! decompressed to the workspace, written, loaded or run, and no XML
//! reference is resolved. Formulas between square brackets are worked out by
//! our own small arithmetic reader ([`expr`]): numbers, named parameters and
//! plain math only.
//!
//! **What is imported.** Points (Civil 3D's `CreatePoint` and
//! `CreateAuxPoint`, with `DeltaXAndDeltaY`, `SlopeAndDeltaX`,
//! `SlopeAndDeltaY`, `SlopeToSurface`, `DeltaXOnSurface` and
//! `InterpolatePoint` positioning), links (`CreateLink`, the auto links a
//! point creates, and `CreateCurve`'s `Arc3Points` as straight segments),
//! points at link intersections, points at a curve's intermediate segments,
//! shapes and codes. A `CreateAuxPoint` becomes an auxiliary point (and
//! a link to or from one an auxiliary link): placed and readable by later
//! points, never output to the corridor. Values: a plain parameter reference (`[X1]`,
//! `[-AX]`) stays a named number, so editing it in the window moves the
//! point. A formula the composer's value expressions can hold
//! (`[P4.Y - 0.13]`, `[Width/2]`, `Math.Abs`, `P1.DistanceTo("P2")`; see
//! [`formula`]) is kept as one and follows its parameters and points; any
//! other formula becomes a number, or a default, and is listed per file
//! with its text.
//!
//! **Defaults.** Civil 3D keeps a tool's parameter defaults in the `.atc`,
//! not the workflow. A slope parameter is stored in the composer's unit
//! (percent): Civil 3D's grade ratio `0.02` becomes `-2`, because a PKT
//! slope is applied as `dy = -dx × grade` (checked against the sample
//! files' crowned roads and shoulders). A parameter with no readable
//! default gets `0` and is listed.
//!
//! **Cut/fill decisions.** A decision whose two branches each create one
//! `SlopeToSurface` point from the same start and surface, asking whether
//! that start is above the ground under it, is the corridor's own
//! cut-or-fill question. Its two points become one `SlopeToSurface { cut,
//! fill }` point, named after the true branch (the corpus's fill branch).
//! The ground aux point it asked through is imported like any other
//! `CreateAuxPoint`: an auxiliary point, placed and readable but never
//! output (it was dropped before auxiliary points existed, RP5 part 2a,
//! #2218).
//!
//! **Other decisions** become placement conditions in the subassembly's
//! `logic` block (file version 3), so the corridor runs them at every
//! section (RP5, night job 5; `ConditionPlan`). The flowchart is followed
//! from its start (`xaml::Workflow::guards`): a point made on one branch
//! gets the decision's condition, the False branch `not (...)`, nested
//! decisions joined by `and`, a jump to a shared step by `or`. What starts
//! from such a point, and its links and shapes, follow by the corridor's
//! cascade. A decision whose condition a placement condition cannot hold (a
//! surface distance, a point's `.X`), one on or after a loop or a switch,
//! and one whose branch makes a link, shape or curve that no conditional
//! point carries, keeps the fallback: both branches imported, with a note
//! saying why. A file with no such decision is version 2 with no block.
//!
//! **What is never dropped silently.** The report lists, with names: the
//! formulas run to a number, the points placed at a default, cut/fill pairs
//! merged and the ground aux points they asked through, decisions run as
//! conditions with the points they decide, decisions not run (both branches
//! are imported) with the reason, activities and positionings not understood, targets and
//! codes not carried, curve segments, side notes and codes the shared
//! P-code library does not know. A file with any of these still imports as
//! much as it can; it is only refused when it is not a readable PKT at all.
//!
//! **Sides.** The composer authors a piece outward-positive and mirrors
//! `Left` pieces when placed (see [`crate::subassembly`]). A PKT authored
//! for the left side draws leftward, so a `Left` import is mirrored into the
//! composer's frame; the corridor mirrors it back. A `None` side (a full
//! section, both halves in one piece) is imported as `Right`, as drawn.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::corridor::{Side, ORIGIN};
use crate::subassembly::{
    IntersectLine, LinkTemplate, Mark, PCodeLibrary, ParamType, ParamValue, Parameter, ParameterValue, PointTemplate, RuleTemplate, ShapeTemplate, Subassembly,
    TargetDef, TargetKind, VERSION,
};
use crate::Result;

pub(crate) mod expr;
pub(crate) mod formula;
mod xaml;
// The superelevation table check reads its 50 standard tables from a ZIP too.
pub(crate) mod zip;

use formula::Names;
use xaml::{Activity, Atc, Decision, Guard, Kind, Workflow};

/// Straight segments a PKT curve gets when it does not say.
const DEFAULT_CURVE_SEGMENTS: u32 = 8;

/// The most segments one imported curve may ask for (the importer's own
/// sanity limit; the file format's limit is `subassembly::MAX_CURVE_SEGMENTS`).
const MAX_CURVE_SEGMENTS: u32 = 1000;

/// The members every workflow carries besides the user's parameters.
const STANDARD_MEMBERS: [&str; 4] = ["Geometry", "SubassemblyErrorCenter", "SubassemblyRunMode", "Side"];

/// One imported PKT: the library subassembly and what the import did.
#[derive(Debug, Clone)]
pub struct PktImport {
    pub subassembly: Subassembly,
    pub report: ImportReport,
}

/// What an import converted, and what it could not, per file.
///
/// `points`, `links` and `shapes` are the counts in the imported
/// subassembly. `parameters` and `targets` are the file's named numbers and
/// generic target slots. `notes` holds one line for everything that was
/// converted in a limited way or not carried at all; nothing is dropped
/// silently (composer plan, PKT import).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportReport {
    /// The PKT file's name (or the caller's label for in-memory bytes).
    pub source: String,
    /// The subassembly's name (the file's stem unless the caller named it).
    pub name: String,
    /// The side the subassembly was imported on.
    pub side: Side,
    /// The side the PKT itself declares: `Right`, `Left` or `None`.
    pub source_side: String,
    pub points: usize,
    pub links: usize,
    pub shapes: usize,
    pub parameters: Vec<Parameter>,
    pub targets: Vec<TargetDef>,
    pub notes: Vec<String>,
    /// The P-codes the imported points use that the shared library does not
    /// hold, each once and in the order first used: the window lists them
    /// for mapping or adding to `codes.json` (composer plan, question 4).
    #[serde(default)]
    pub unknown_point_codes: Vec<String>,
    /// The link codes the imported links use that the shared library does
    /// not hold, each once and in the order first used.
    #[serde(default)]
    pub unknown_link_codes: Vec<String>,
}

/// Import one `.pkt` file. The subassembly is named after the file's stem.
/// Codes the shared P-code library does not know are listed in the report,
/// for the user to map or add (composer plan, question 4).
pub fn import_pkt(path: &Path, codes: &PCodeLibrary) -> Result<PktImport> {
    let bytes = std::fs::read(path).map_err(|e| crate::Error(format!("Cannot read {}: {e}", path.display())))?;
    let source = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let name = path
        .file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "Subassembly".to_owned());
    import_pkt_bytes(&source, &name, &bytes, codes)
}

/// Import a `.pkt` whose bytes are already in memory, as `name`.
pub fn import_pkt_bytes(source: &str, name: &str, bytes: &[u8], codes: &PCodeLibrary) -> Result<PktImport> {
    // Formulas are kept as expressions; should the piece not stand with
    // them, the file is imported with every formula worked out instead.
    let kept = import_bytes(source, name, bytes, codes, true);
    let why = match &kept {
        Ok(found) => match found.subassembly.bones() {
            Ok(_) => return kept,
            Err(e) => e.0,
        },
        Err(e) => e.0.clone(),
    };
    match import_bytes(source, name, bytes, codes, false) {
        Ok(mut plain) if kept.is_err() || plain.subassembly.bones().is_ok() => {
            plain.report.notes.push(format!(
                "The file's formulas could not be kept as expressions ({why}); each was worked out to a number instead."
            ));
            Ok(plain)
        }
        plain => kept.or(plain),
    }
}

/// [`import_pkt_bytes`], keeping formulas as expressions (`keep`) or
/// working each out to a number.
fn import_bytes(source: &str, name: &str, bytes: &[u8], codes: &PCodeLibrary, keep: bool) -> Result<PktImport> {
    let zip = zip::Zip::new(bytes)?;
    let xaml_name = zip.one_ending(".xaml")?;
    let xaml_text = read_entry(&zip, xaml_name)?;
    let workflow = xaml::parse_workflow(&xaml_text)?;

    let mut notes = Vec::new();
    let atc = match zip.one_ending(".atc") {
        Ok(atc_name) => match read_entry(&zip, atc_name).and_then(|t| xaml::parse_atc(&t)) {
            Ok(atc) => Some(atc),
            Err(e) => {
                notes.push(format!("The .atc defaults could not be read ({e}); every parameter is 0 unless the workflow gives it."));
                None
            }
        },
        Err(e) => {
            notes.push(format!("The PKT has no .atc defaults ({e}); every parameter is 0 unless the workflow gives it."));
            None
        }
    };
    let mut params = read_parameters(&workflow, atc.as_ref(), &mut notes);
    params.keep = keep;

    let (side, source_side) = read_side(&workflow, &mut notes);
    let merges = find_pairs(&workflow, &params);
    let mut builder = Builder::new(&params, &mut notes);
    builder.bind(&workflow.activities, &workflow.decisions, &merges);
    builder.resolve();
    let (points, links, shapes) = builder.finish(side);
    let conditions = std::mem::take(&mut builder.conditions);
    let point_of = std::mem::take(&mut builder.point_of);

    let mut subassembly = Subassembly {
        version: VERSION,
        name: name.to_owned(),
        side,
        parameters: params.stored.clone(),
        targets: params.targets.clone(),
        geometry: Vec::new(),
        points,
        links,
        shapes,
        logic: None,
    };
    subassembly.validate().map_err(|e| {
        crate::Error(format!("{source}: the PKT imported but its subassembly is not valid: {e}"))
    })?;
    // The decisions that are not a cut/fill pair become placement
    // conditions on the points of their branches, where they can.
    let mut plan = ConditionPlan::new(&workflow, &merges, conditions);
    let entries = loop {
        let entries = plan.entries(&workflow, &point_of);
        let mut placed = subassembly.clone();
        let refused = entries.iter().find_map(|entry| {
            placed.set_condition(&entry.point, Some(&entry.condition)).err().map(|e| (entry, e.0))
        });
        match refused {
            Some((entry, why)) => plan.give_up(&entry.guard, &format!("the composer refuses the condition of point '{}' ({why})", entry.point)),
            None if placed.validate().is_ok() => {
                subassembly = placed;
                break entries;
            }
            None => plan.give_up_all("the piece does not stand with its conditions"),
        }
    };

    for (i, decision) in workflow.decisions.iter().enumerate() {
        let Some(merge) = merges.iter().find(|m| m.decision == i) else {
            notes.push(match (&plan.unmapped[i], &plan.texts[i]) {
                (None, Some(text)) => {
                    let decided: Vec<String> =
                        entries.iter().filter(|e| e.guard.iter().flatten().any(|(d, _)| *d == i)).map(|e| format!("'{}'", e.point)).collect();
                    let decided = if decided.is_empty() { "no point of its own".to_owned() } else { decided.join(", ") };
                    format!(
                        "Decision '{}' is run at every section as the placement condition '{text}': it decides {decided} (and what starts from them).",
                        decision.condition
                    )
                }
                (why, _) => format!(
                    "Decision '{}' was not run; the points on both branches were imported. Why: {}.",
                    decision.condition,
                    why.as_deref().unwrap_or("its condition could not be read")
                ),
            });
            continue;
        };
        let keep = &workflow.activities[merge.keep];
        let drop = &workflow.activities[merge.drop];
        let (fill, cut) = if merge.keep_is_fill { (keep, drop) } else { (drop, keep) };
        notes.push(format!(
            "Decision '{}': its cut point '{}' and fill point '{}' were imported as one SlopeToSurface point '{}'; '{}' was left out.",
            decision.condition, cut.name, fill.name, keep.name, drop.name
        ));
        if let Some(aux) = merge.aux {
            notes.push(format!(
                "Decision '{}': its aux point '{}' only asked the ground question; it was imported as an auxiliary point (never output).",
                decision.condition, workflow.activities[aux].name
            ));
        }
    }
    let (unknown_point_codes, unknown_link_codes) = list_unknown_codes(&subassembly.points, &subassembly.links, codes, &mut notes);

    let report = ImportReport {
        source: source.to_owned(),
        name: name.to_owned(),
        side,
        source_side,
        points: subassembly.points.len(),
        links: subassembly.links.len(),
        shapes: subassembly.shapes.len(),
        parameters: params.stored,
        targets: params.targets,
        notes,
        unknown_point_codes,
        unknown_link_codes,
    };
    Ok(PktImport { subassembly, report })
}

/// Read one XML entry as UTF-8 text, stripping a BOM.
fn read_entry(zip: &zip::Zip<'_>, name: &str) -> Result<String> {
    let bytes = zip.read(name)?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| crate::Error(format!("the PKT entry '{name}' is not UTF-8 text")))?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(text).to_owned())
}

/// The side the workflow declares, and the composer's side it is imported
/// on. A `None` side is a full section: both halves in one piece, imported
/// as drawn on the right.
fn read_side(workflow: &Workflow, notes: &mut Vec<String>) -> (Side, String) {
    match workflow.side.as_deref() {
        Some("Left") => (Side::Left, "Left".to_owned()),
        Some("None") => {
            notes.push(
                "The PKT's side is None (a full section, both halves in one piece); it was imported as Right, as drawn."
                    .to_owned(),
            );
            (Side::Right, "None".to_owned())
        }
        Some("Right") => (Side::Right, "Right".to_owned()),
        other => {
            let seen = other.map(str::to_owned).unwrap_or_else(|| "missing".to_owned());
            notes.push(format!("The PKT's side is '{seen}', which was not understood; it was imported as Right."));
            (Side::Right, seen)
        }
    }
}

// --- parameters and targets ----------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ParamKind {
    Length,
    Grade,
    Slope,
    Text,
    Offset,
    Elevation,
    Surface,
    Enum,
    Integer,
    Bool,
    Other,
}

impl ParamKind {
    fn of(ty: &str) -> Self {
        match ty {
            "InArgument(x:Double)" => Self::Length,
            "InArgument(asw:Grade)" => Self::Grade,
            "InArgument(asw:Slope)" => Self::Slope,
            "InArgument(x:String)" => Self::Text,
            "InArgument(asw:OffsetTarget)" => Self::Offset,
            "InArgument(asw:ElevationTarget)" => Self::Elevation,
            "InArgument(asw:SurfaceTarget)" => Self::Surface,
            "InArgument(asw:EnumType)" => Self::Enum,
            "InArgument(x:Int16)" | "InArgument(x:Int32)" | "InArgument(x:Int64)" => Self::Integer,
            "InArgument(x:Boolean)" => Self::Bool,
            _ => Self::Other,
        }
    }
}

/// The file's named numbers and target slots.
#[derive(Clone, Default)]
struct Params {
    /// The file's named numbers in the composer's units: metres, and
    /// percent for slopes (Civil 3D's grade ratio times -100).
    stored: Vec<Parameter>,
    /// The values as the `.atc` writes them (grades for slopes), for
    /// working out formulas.
    raw: HashMap<String, f64>,
    /// Named numbers by lower-case name.
    values: HashMap<String, f64>,
    kinds: HashMap<String, ParamKind>,
    /// String parameters' defaults, for codes such as `[BOW_CODE]`.
    text: HashMap<String, String>,
    /// Lower-case name → the spelling in the workflow.
    spelling: HashMap<String, String>,
    targets: Vec<TargetDef>,
    /// Whether a formula the composer can hold stays an expression.
    keep: bool,
}

impl Params {
    fn kind(&self, name: &str) -> Option<ParamKind> {
        self.kinds.get(&name.to_lowercase()).copied()
    }

    fn canonical(&self, name: &str) -> Option<String> {
        self.spelling.get(&name.to_lowercase()).cloned()
    }

    fn raw_value(&self, name: &str) -> Option<f64> {
        self.raw.get(&name.to_lowercase()).copied()
    }

    fn stored_value(&self, name: &str) -> Option<f64> {
        self.values.get(&name.to_lowercase()).copied()
    }

    /// The arithmetic reader's lookup: names ignore case.
    fn lookup(&self, name: &str) -> Option<f64> {
        self.raw_value(name)
    }
}

/// Read the workflow's members, with their defaults from the `.atc`.
fn read_parameters(workflow: &Workflow, atc: Option<&Atc>, notes: &mut Vec<String>) -> Params {
    let mut params = Params::default();
    for member in &workflow.members {
        let name = member.name.trim();
        if name.is_empty() || STANDARD_MEMBERS.iter().any(|m| m.eq_ignore_ascii_case(name)) {
            continue;
        }
        let kind = ParamKind::of(&member.ty);
        params.kinds.insert(name.to_lowercase(), kind);
        params.spelling.insert(name.to_lowercase(), name.to_owned());
        let default = atc.and_then(|a| a.param(name)).map(|p| p.value.clone());
        match kind {
            ParamKind::Length | ParamKind::Grade | ParamKind::Slope => {
                let value = default
                    .as_ref()
                    .and_then(|text| text.trim().parse::<f64>().ok())
                    .filter(|v| v.is_finite());
                let value = match value {
                    Some(v) => v,
                    None => {
                        notes.push(format!(
                            "Parameter '{name}' has no readable default in the .atc; 0 was used."
                        ));
                        0.0
                    }
                };
                let stored = match kind {
                    ParamKind::Grade | ParamKind::Slope => {
                        // Civil 3D's grade ratio becomes the composer's percent:
                        // a PKT slope is applied as dy = -dx * grade, and the
                        // corridor's slope runs as dy = dx * slope / 100.
                        notes.push(format!(
                            "Parameter '{name}' is a slope: Civil 3D's {value} becomes {} in the composer's percent unit.",
                            -value * 100.0
                        ));
                        -value * 100.0
                    }
                    _ => value,
                };
                params.raw.insert(name.to_lowercase(), value);
                params.values.insert(name.to_lowercase(), stored);
                params.stored.push(Parameter::new(name.to_owned(), ParameterValue::Number(stored)));
            }
            ParamKind::Text => {
                let text = default.unwrap_or_default();
                if text.trim().is_empty() {
                    notes.push(format!("String parameter '{name}' has no default in the .atc; it was left empty."));
                }
                params.stored.push(Parameter::typed(name, ParamType::Text, text.as_str(), Vec::new()));
                params.text.insert(name.to_lowercase(), text);
            }
            ParamKind::Integer | ParamKind::Bool => {
                let text = atc.and_then(|a| a.param(name)).map(|p| p.value.trim().to_owned()).unwrap_or_default();
                let (stored, number) = if kind == ParamKind::Bool {
                    let b = match crate::subassembly::yes_no_word(&text).or(match text.as_str() {
                        "1" => Some(true),
                        "0" => Some(false),
                        _ => None,
                    }) {
                        Some(b) => b,
                        None => {
                            notes.push(format!("Yes/No parameter '{name}' has no readable default in the .atc; No was used."));
                            false
                        }
                    };
                    (Parameter::typed(name, ParamType::YesNo, b, Vec::new()), f64::from(u8::from(b)))
                } else {
                    let v = match text.parse::<f64>().ok().filter(|v| v.is_finite()) {
                        Some(v) => v.round(),
                        None => {
                            notes.push(format!("Integer parameter '{name}' has no readable default in the .atc; 0 was used."));
                            0.0
                        }
                    };
                    (Parameter::typed(name, ParamType::Integer, v, Vec::new()), v)
                };
                params.raw.insert(name.to_lowercase(), number);
                params.values.insert(name.to_lowercase(), number);
                params.stored.push(stored);
            }
            ParamKind::Offset | ParamKind::Elevation | ParamKind::Surface => {
                let target_kind = match kind {
                    ParamKind::Offset => TargetKind::Offset,
                    ParamKind::Elevation => TargetKind::Elevation,
                    _ => TargetKind::Surface,
                };
                params.targets.push(TargetDef { name: name.to_owned(), kind: target_kind });
            }
            ParamKind::Enum => match atc.and_then(|a| a.param(name)).filter(|p| !p.choices.is_empty()) {
                Some(p) => {
                    let names: Vec<String> = p.choices.iter().map(|(shown, _)| shown.clone()).collect();
                    let picked = p.choices.iter().find(|(_, n)| n.trim() == p.value.trim()).map(|(shown, _)| shown.clone());
                    let picked = picked.unwrap_or_else(|| {
                        notes.push(format!("Enumeration '{name}': its default '{}' is none of its values; {} was used.", p.value, names[0]));
                        names[0].clone()
                    });
                    let side = names.iter().all(|n| crate::subassembly::SideValue::parse(n).is_some());
                    let stored = if side {
                        Parameter::typed(name, ParamType::Side, picked.as_str(), Vec::new())
                    } else {
                        Parameter::typed(name, ParamType::Choice, picked.as_str(), names)
                    };
                    if let Some(problem) = stored.type_problem() {
                        notes.push(format!("Enumeration '{name}' was not carried: {problem}."));
                    } else {
                        params.stored.push(stored);
                    }
                }
                None => notes.push(format!("Enumeration '{name}' lists no values in the .atc; it was not carried.")),
            },
            ParamKind::Other => {
                notes.push(format!(
                    "Member '{name}' has the type '{}', which the importer does not understand; it was not carried.",
                    member.ty
                ));
            }
        }
    }
    params
}

// --- argument reading -----------------------------------------------------

/// One value as the XAML writes it.
#[derive(Debug, Clone, PartialEq)]
enum Val {
    /// An empty argument (or `{x:Null}`): no value.
    Empty,
    /// A literal number.
    Number(f64),
    /// A formula between brackets that the arithmetic reader worked out.
    Formula(f64),
    /// A plain parameter reference, in the workflow's spelling; a leading
    /// `-` is kept (`-AX`).
    Name(String),
    /// A formula kept as an expression, in the composer's syntax and the
    /// workflow's frame ([`formula::translate`]).
    Expr(String),
    Bool(bool),
    /// Text the importer could not read, with why.
    Bad(String),
}

/// Read one argument value.
fn read_val(text: &str, params: &Params, names: &Names<'_>) -> Val {
    let text = text.trim();
    if text.is_empty() || text.eq_ignore_ascii_case("{x:Null}") {
        return Val::Empty;
    }
    if text.eq_ignore_ascii_case("true") {
        return Val::Bool(true);
    }
    if text.eq_ignore_ascii_case("false") {
        return Val::Bool(false);
    }
    if let Some(inner) = text.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
        let inner = inner.trim();
        if let Some(name) = plain_name(inner, params) {
            return Val::Name(name);
        }
        let mut unsupported = None;
        if params.keep {
            match formula::translate(inner, params, names) {
                // A formula of numbers alone is a number.
                Ok(kept) if expr::condition_names(&kept).is_empty() => {}
                Ok(kept) if formula::points_read(&kept).is_empty() && formula::value(&kept, params, &HashMap::new()).is_none() => {
                    unsupported = Some("it does not work out with the default values".to_owned());
                }
                Ok(kept) => return Val::Expr(kept),
                Err(why) => unsupported = Some(why),
            }
        }
        // The importer's lookup never follows another expression, so no
        // depth is spent before this one.
        return match expr::evaluate(inner, 0, &|name, _depth| params.lookup(name)) {
            Ok(v) => Val::Formula(v),
            Err(e) => Val::Bad(match unsupported {
                Some(why) => format!("the composer cannot hold the expression '{inner}': {why}"),
                None => e.to_string(),
            }),
        };
    }
    match text.parse::<f64>() {
        Ok(v) if v.is_finite() => Val::Number(v),
        _ => Val::Bad(format!("'{text}' is not a number")),
    }
}

/// `inner` as a plain parameter reference, in the workflow's spelling, if it
/// is one of the workflow's named numbers (`X1`, `-AX`). A target or string
/// parameter is not a number and does not count.
fn plain_name(inner: &str, params: &Params) -> Option<String> {
    let (sign, rest) = match inner.strip_prefix('-') {
        Some(rest) => ("-", rest.trim()),
        None => ("", inner.strip_prefix('+').unwrap_or(inner).trim()),
    };
    if rest.is_empty() || !rest.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') {
        return None;
    }
    if !rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let canonical = params.canonical(rest)?;
    if !matches!(params.kind(&canonical), Some(ParamKind::Length | ParamKind::Grade | ParamKind::Slope | ParamKind::Integer | ParamKind::Bool)) {
        return None;
    }
    Some(format!("{sign}{canonical}"))
}

/// Civil 3D's `.Offset` and `.Elevation` are measured from the baseline;
/// the composer's are measured from the piece's origin, like `.X` and `.Y`.
fn note_absolute(act: &Activity, text: &str, kept: &str, notes: &mut Vec<String>) {
    if kept.contains(".Offset") || kept.contains(".Elevation") {
        notes.push(format!(
            "{} {}: the expression '{text}' reads an Offset or Elevation, which the composer measures from the piece's origin (as .X and .Y); check it.",
            act.kind.label(),
            act.name
        ));
    }
}

/// A length argument: metres, named or literal.
fn length_arg(act: &Activity, key: &str, params: &Params, names: &Names<'_>, notes: &mut Vec<String>) -> ParamValue {
    let Some(text) = argument(act, key) else {
        return ParamValue::Number(0.0);
    };
    match read_val(text, params, names) {
        Val::Number(v) => ParamValue::Number(v),
        Val::Expr(kept) => {
            note_absolute(act, text, &kept, notes);
            ParamValue::Name(kept)
        }
        Val::Formula(v) => {
            notes.push(format!(
                "{} {}: the formula '{text}' was worked out to {v}; it is a fixed number in the subassembly.",
                act.kind.label(),
                act.name
            ));
            ParamValue::Number(v)
        }
        Val::Name(name) => ParamValue::Name(name),
        Val::Empty => {
            notes.push(format!("{} {}: its value '{key}' is empty; 0 was used.", act.kind.label(), act.name));
            ParamValue::Number(0.0)
        }
        Val::Bool(v) => {
            notes.push(format!("{} {}: its value '{key}' is a yes/no ('{v}'); 0 was used.", act.kind.label(), act.name));
            ParamValue::Number(0.0)
        }
        Val::Bad(why) => {
            notes.push(format!(
                "{} {}: its value '{key}' could not be read ({why}); 0 was used and the point placed at a default.",
                act.kind.label(),
                act.name
            ));
            ParamValue::Number(0.0)
        }
    }
}

/// A slope argument, in the composer's percent. A named grade or slope
/// parameter is kept as a name: its stored value is already a percent. A
/// literal or formula is a Civil 3D grade and becomes `-grade × 100`.
fn slope_arg(act: &Activity, key: &str, params: &Params, names: &Names<'_>, notes: &mut Vec<String>) -> ParamValue {
    let Some(text) = argument(act, key) else {
        return ParamValue::Number(0.0);
    };
    match read_val(text, params, names) {
        Val::Expr(kept) => {
            note_absolute(act, text, &kept, notes);
            ParamValue::Name(formula::percent(&kept))
        }
        Val::Name(name) => {
            let bare = name.trim_start_matches('-');
            let kind = params.kind(bare);
            if matches!(kind, Some(ParamKind::Grade | ParamKind::Slope)) {
                ParamValue::Name(name)
            } else {
                // A plain double used as a slope: work it out now, so the
                // grade-to-percent change is right; it is no longer editable.
                match params.raw_value(bare) {
                    // Kept as an expression, the grade-to-percent change
                    // is written out: `-X*100`.
                    Some(v) if v.is_finite() && params.keep => ParamValue::Name(formula::percent(&name)),
                    Some(v) if v.is_finite() => {
                        let percent = -(if name.starts_with('-') { -v } else { v }) * 100.0;
                        notes.push(format!(
                            "{} {}: '{text}' is a plain number, not a grade; it became the fixed slope {percent}%.",
                            act.kind.label(),
                            act.name
                        ));
                        ParamValue::Number(percent)
                    }
                    _ => ParamValue::Number(0.0),
                }
            }
        }
        Val::Number(v) => ParamValue::Number(-v * 100.0),
        Val::Formula(v) => {
            notes.push(format!(
                "{} {}: the formula '{text}' was worked out to a slope of {}%.",
                act.kind.label(),
                act.name,
                -v * 100.0
            ));
            ParamValue::Number(-v * 100.0)
        }
        Val::Empty => {
            notes.push(format!("{} {}: its slope '{key}' is empty; 0 was used.", act.kind.label(), act.name));
            ParamValue::Number(0.0)
        }
        Val::Bool(v) => {
            notes.push(format!("{} {}: its slope '{key}' is a yes/no ('{v}'); 0 was used.", act.kind.label(), act.name));
            ParamValue::Number(0.0)
        }
        Val::Bad(why) => {
            notes.push(format!(
                "{} {}: its slope '{key}' could not be read ({why}); the point was placed at a default.",
                act.kind.label(),
                act.name
            ));
            ParamValue::Number(0.0)
        }
    }
}

/// A yes/no argument; missing counts as false.
fn bool_arg(act: &Activity, key: &str, params: &Params, notes: &mut Vec<String>) -> bool {
    let Some(text) = argument(act, key) else { return false };
    match read_val(text, params, &Names::NONE) {
        Val::Bool(v) => v,
        Val::Empty => false,
        other => {
            notes.push(format!(
                "{} {}: its yes/no '{key}' ('{text}') was not understood ({other:?}); it was taken as no.",
                act.kind.label(),
                act.name
            ));
            false
        }
    }
}

/// The target slot an argument names, checked against the declared slots of
/// `wanted` kind. Anything else is listed and left out.
fn target_arg(
    act: &Activity,
    key: &str,
    wanted: TargetKind,
    params: &Params,
    notes: &mut Vec<String>,
) -> Option<String> {
    let text = argument(act, key)?.trim();
    if text.is_empty() || text.eq_ignore_ascii_case("{x:Null}") {
        return None;
    }
    let Some(inner) = text.strip_prefix('[').and_then(|t| t.strip_suffix(']')) else {
        notes.push(format!(
            "{} {}: its target '{key}' ('{text}') is not a plain parameter; it was not carried.",
            act.kind.label(),
            act.name
        ));
        return None;
    };
    let bare = inner.trim().trim_start_matches(['-', '+']).trim();
    let Some(canonical) = params.canonical(bare) else {
        notes.push(format!(
            "{} {}: its target '{key}' names '{bare}', which is not a parameter; it was not carried.",
            act.kind.label(),
            act.name
        ));
        return None;
    };
    let declared = params.targets.iter().find(|t| t.name == canonical).map(|t| t.kind);
    match declared {
        Some(kind) if kind == wanted => Some(canonical),
        Some(kind) => {
            notes.push(format!(
                "{} {}: '{canonical}' is declared with target kind '{}', not '{}'; it was not carried.",
                act.kind.label(),
                act.name,
                target_name(kind),
                target_name(wanted)
            ));
            None
        }
        None => {
            notes.push(format!(
                "{} {}: '{canonical}' is not a declared target; it was not carried.",
                act.kind.label(),
                act.name
            ));
            None
        }
    }
}

fn target_name(kind: TargetKind) -> &'static str {
    match kind {
        TargetKind::Offset => "width",
        TargetKind::Elevation => "elevation",
        TargetKind::Surface => "surface",
    }
}

/// The activity's argument with `key`, by exact key (the workflow's keys
/// differ per positioning: `DeltaX1`, `Slope2`, `Slope5`...).
fn argument<'a>(act: &'a Activity, key: &str) -> Option<&'a str> {
    act.args.iter().find(|a| a.key == key).map(|a| a.text.as_str())
}

/// An activity attribute, treating `{x:Null}` and blanks as absent.
fn attr<'a>(act: &'a Activity, key: &str) -> Option<&'a str> {
    act.attrs.get(key).map(String::as_str).map(str::trim).filter(|t| !t.is_empty() && !t.eq_ignore_ascii_case("{x:Null}"))
}

fn attr_is_true(act: &Activity, key: &str) -> bool {
    attr(act, key).is_some_and(|v| v.eq_ignore_ascii_case("true"))
}

// --- codes ----------------------------------------------------------------

/// The codes of a list (`PointCodes`, `AutoLinkCodes`, `LinkCodes`,
/// `ShapeCodes`), with `[BOW_CODE]`-style string references resolved from
/// the `.atc` default. Unreadable entries are listed and left out.
fn codes(act: &Activity, property: &str, params: &Params, notes: &mut Vec<String>) -> Vec<String> {
    let Some(items) = act.lists.get(property) else { return Vec::new() };
    let mut out = Vec::new();
    for item in items {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        if let Some(inner) = item.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
            let bare = inner.trim();
            let canonical = params.canonical(bare);
            match canonical.and_then(|name| params.text.get(&name.to_lowercase()).map(|t| (name, t.clone()))) {
                Some((name, text)) if !text.trim().is_empty() => {
                    notes.push(format!(
                        "{} {}: the code '{item}' is the string parameter '{name}', whose default '{text}' was used.",
                        act.kind.label(),
                        act.name
                    ));
                    out.push(text);
                }
                Some((name, _)) => notes.push(format!(
                    "{} {}: the code '{item}' is the string parameter '{name}', which has no default; it was left out.",
                    act.kind.label(),
                    act.name
                )),
                None => notes.push(format!(
                    "{} {}: the code '{item}' is an expression this build cannot read; it was left out.",
                    act.kind.label(),
                    act.name
                )),
            }
        } else {
            out.push(item.to_owned());
        }
    }
    out
}

/// The one code a point or shape carries: the first, with the rest listed.
fn one_code(act: &Activity, property: &str, what: &str, params: &Params, notes: &mut Vec<String>) -> Option<String> {
    let mut codes = codes(act, property, params, notes);
    if codes.len() > 1 {
        let kept = codes[0].clone();
        let others = codes[1..].join(", ");
        notes.push(format!(
            "{} {}: its codes have more than one entry; '{kept}' was carried and the rest ({others}) were not (the composer names one code per {what}).",
            act.kind.label(),
            act.name,
        ));
        codes.truncate(1);
    }
    codes.into_iter().next()
}

/// Every code a point or link carries, in the file's order, each once
/// (ignoring case): the composer keeps them all (a point makes a feature
/// line per code, a link is in each code's surface).
fn all_codes(act: &Activity, property: &str, params: &Params, notes: &mut Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for code in codes(act, property, params, notes) {
        if !out.iter().any(|c| c.trim().eq_ignore_ascii_case(code.trim())) {
            out.push(code.trim().to_owned());
        }
    }
    out
}

/// Note each point's and link's code that `codes` does not hold, and return
/// the unknown ones for the window to offer mapping or adding (question 4).
/// A code used several times is listed once in its list, while every use is
/// noted.
fn list_unknown_codes(
    points: &[PointTemplate],
    links: &[LinkTemplate],
    codes: &PCodeLibrary,
    notes: &mut Vec<String>,
) -> (Vec<String>, Vec<String>) {
    let mut unknown_points: Vec<String> = Vec::new();
    for p in points {
        for code in p.codes.iter().map(|c| c.trim()).filter(|c| !c.is_empty()) {
            if codes.find_point(code).is_none() {
                if !unknown_points.iter().any(|seen| seen.eq_ignore_ascii_case(code)) {
                    unknown_points.push(code.to_owned());
                }
                notes.push(format!(
                    "Point '{}': the P-code '{code}' is not in the shared library; map it or add it.",
                    p.name
                ));
            }
        }
    }
    let mut unknown_links: Vec<String> = Vec::new();
    for (i, l) in links.iter().enumerate() {
        for code in l.codes.iter().map(|c| c.trim()).filter(|c| !c.is_empty()) {
            if codes.find_link(code).is_none() {
                if !unknown_links.iter().any(|seen| seen.eq_ignore_ascii_case(code)) {
                    unknown_links.push(code.to_owned());
                }
                notes.push(format!(
                    "Link {}: the link code '{code}' is not in the shared library; map it or add it.",
                    i + 1
                ));
            }
        }
    }
    (unknown_points, unknown_links)
}

// --- positioning ----------------------------------------------------------

/// What one point's activity says, before names and positions.
struct PointRule {
    rule: RuleTemplate,
    target: Option<String>,
    elevation_target: Option<String>,
    reverse: bool,
    why: Option<String>,
}

/// The rule a `CreatePoint`/`CreateAuxPoint` activity gives, in the
/// workflow's own frame (the caller mirrors it for a `Left` piece).
fn point_rule(act: &Activity, params: &Params, names: &Names<'_>, notes: &mut Vec<String>) -> PointRule {
    let positioning = attr(act, "Positioning").unwrap_or("");
    let mut made = PointRule {
        rule: RuleTemplate::DeltaXY { dx: ParamValue::Number(0.0), dy: ParamValue::Number(0.0) },
        target: None,
        elevation_target: None,
        reverse: false,
        why: None,
    };
    match positioning {
        "DeltaXAndDeltaY" => {
            let dx = length_arg(act, "DeltaX1", params, names, notes);
            let dy = length_arg(act, "DeltaY1", params, names, notes);
            made.rule = RuleTemplate::DeltaXY { dx, dy };
        }
        "SlopeAndDeltaX" => {
            let dx = length_arg(act, "DeltaX2", params, names, notes);
            let slope = slope_arg(act, "Slope2", params, names, notes);
            made.rule = RuleTemplate::DeltaXSlope { dx, slope };
            made.target = target_arg(act, "OffsetTarget2", TargetKind::Offset, params, notes);
            made.elevation_target = target_arg(act, "ElevationTarget2", TargetKind::Elevation, params, notes);
            if let Some(v) = argument(act, "Superelevation2").filter(|v| !v.trim().is_empty()) {
                notes.push(format!(
                    "{} {}: its superelevation argument ('{v}') is not carried; decide superelevation in the window.",
                    act.kind.label(),
                    act.name
                ));
            }
        }
        "SlopeAndDeltaY" => {
            let dy = length_arg(act, "DeltaY5", params, names, notes);
            let slope = slope_arg(act, "Slope5", params, names, notes);
            let reverse = bool_arg(act, "ReverseSlopeDirection5", params, notes);
            made.rule = RuleTemplate::DeltaYSlope { dy, slope: if reverse { negate(slope) } else { slope } };
            made.elevation_target = target_arg(act, "ElevationTarget5", TargetKind::Elevation, params, notes);
            if let Some(slot) = target_arg(act, "OffsetTarget5", TargetKind::Offset, params, notes) {
                notes.push(format!(
                    "{} {}: its width target '{slot}' is not carried; a Delta-Y rule has no width for a target to set.",
                    act.kind.label(),
                    act.name
                ));
            }
            if let Some(v) = argument(act, "Superelevation5").filter(|v| !v.trim().is_empty()) {
                notes.push(format!(
                    "{} {}: its superelevation argument ('{v}') is not carried; decide superelevation in the window.",
                    act.kind.label(),
                    act.name
                ));
            }
        }
        "SlopeToSurface" => {
            let slope = slope_arg(act, "Slope3", params, names, notes);
            made.rule = RuleTemplate::SlopeToSurface { cut: slope.clone(), fill: slope };
            made.reverse = bool_arg(act, "ReverseSlopeDirection3", params, notes);
            made.target = target_arg(act, "SurfaceTarget3", TargetKind::Surface, params, notes);
            match &made.target {
                Some(slot) => notes.push(format!(
                    "{} {}: it needs the surface target '{slot}' to be placed; the corridor window binds one.",
                    act.kind.label(),
                    act.name
                )),
                None => notes.push(format!(
                    "{} {}: a daylight with no surface target cannot be placed until the window gives it one.",
                    act.kind.label(),
                    act.name
                )),
            }
        }
        "DeltaXOnSurface" => {
            let dx = length_arg(act, "DeltaX4", params, names, notes);
            made.rule = RuleTemplate::DeltaXOnSurface { dx };
            made.target = target_arg(act, "SurfaceTarget4", TargetKind::Surface, params, notes);
            match &made.target {
                Some(slot) => notes.push(format!(
                    "{} {}: it needs the surface target '{slot}' to be placed; the corridor window binds one.",
                    act.kind.label(),
                    act.name
                )),
                None => notes.push(format!(
                    "{} {}: it needs a surface target to be placed; the window gives it one.",
                    act.kind.label(),
                    act.name
                )),
            }
            if let Some(slot) = target_arg(act, "OffsetTarget4", TargetKind::Offset, params, notes) {
                notes.push(format!(
                    "{} {}: it also has a width target '{slot}', which is not carried; its surface target is the one the rule uses.",
                    act.kind.label(),
                    act.name
                ));
            }
        }
        "" => {
            made.why = Some("it has no positioning".to_owned());
        }
        other => {
            made.why = Some(format!("its positioning '{other}' is not supported"));
        }
    }
    // A Delta-Y rule needs a slope that is not zero; a zero it cannot be
    // placed with, so the point goes to the default instead.
    if matches!(made.rule, RuleTemplate::DeltaYSlope { .. }) && !delta_y_slope_ok(&made.rule, params) {
        made.why = Some("its slope is 0, which a Delta-Y rule cannot use".to_owned());
    }
    if let Some(why) = &made.why {
        notes.push(format!(
            "{} {}: {why}; it was placed on its start point (the default).{}",
            act.kind.label(),
            act.name,
            match &made.target {
                Some(t) => format!(" Its target '{t}' remains."),
                None => String::new(),
            }
        ));
        made.rule = RuleTemplate::DeltaXY { dx: ParamValue::Number(0.0), dy: ParamValue::Number(0.0) };
        // A default position keeps the declared targets usable only if the
        // rule can take them; a DeltaXY rule takes an offset, not a surface.
        if let Some(slot) = &made.target {
            if params.targets.iter().any(|t| &t.name == slot && t.kind == TargetKind::Surface) {
                made.target = None;
            }
        }
    }
    made
}

/// Whether a Delta-Y rule's slope is a non-zero finite number. A named
/// slope is checked against its stored value.
fn delta_y_slope_ok(rule: &RuleTemplate, params: &Params) -> bool {
    let RuleTemplate::DeltaYSlope { slope, .. } = rule else { return true };
    match slope {
        ParamValue::Number(v) => v.is_finite() && v.abs() > 1e-12,
        // An expression that reads points is checked once they are placed
        // (`Builder::settle`).
        ParamValue::Name(name) => match formula::value(name, params, &HashMap::new()) {
            Some(v) => v.is_finite() && v.abs() > 1e-12,
            None => !formula::points_read(name).is_empty(),
        },
    }
}

/// The value with its sign changed; an expression's text is negated
/// (`P4.Y - 0.13` → `-(P4.Y - 0.13)`).
fn negate(value: ParamValue) -> ParamValue {
    match value {
        ParamValue::Number(v) => ParamValue::Number(-v),
        ParamValue::Name(name) => ParamValue::Name(formula::negate(&name)),
    }
}

/// The rule as the composer keeps it: a `Left` piece is authored
/// outward-positive, mirrored when placed. A PKT drawn for the left side is
/// authored leftward, so x and the slope's direction are mirrored here; the
/// corridor's side mirror puts the final geometry back as drawn.
///
/// An expression's point readings are mirrored with it: the workflow's
/// `P4.X` is negative on the left, the composer's is outward-positive, so
/// each becomes `-P4.X`.
fn mirrored(rule: &RuleTemplate) -> RuleTemplate {
    let flip = |value: ParamValue| match value {
        ParamValue::Name(text) => ParamValue::Name(formula::mirror(&text)),
        number => number,
    };
    match rule.clone() {
        RuleTemplate::DeltaXY { dx, dy } => RuleTemplate::DeltaXY { dx: negate(flip(dx)), dy: flip(dy) },
        RuleTemplate::DeltaXSlope { dx, slope } => RuleTemplate::DeltaXSlope { dx: negate(flip(dx)), slope: negate(flip(slope)) },
        RuleTemplate::DeltaYSlope { dy, slope } => RuleTemplate::DeltaYSlope { dy: flip(dy), slope: negate(flip(slope)) },
        RuleTemplate::DeltaXOnSurface { dx } => RuleTemplate::DeltaXOnSurface { dx: negate(flip(dx)) },
        RuleTemplate::SlopeToSurface { cut, fill } => RuleTemplate::SlopeToSurface { cut: flip(cut), fill: flip(fill) },
        // A line's slope runs the other way; its points are mirrored with
        // the piece.
        RuleTemplate::Intersection { a, b } => {
            let line = |l: IntersectLine| match l {
                IntersectLine::Slope { point, slope } => IntersectLine::Slope { point, slope: negate(flip(slope)) },
                IntersectLine::Angle { point, angle } => IntersectLine::Angle {
                    point,
                    angle: match flip(angle) {
                        ParamValue::Number(a) => ParamValue::Number(180.0 - a),
                        ParamValue::Name(text) => ParamValue::Name(format!("180-({text})")),
                    },
                },
                points => points,
            };
            RuleTemplate::Intersection { a: line(a), b: line(b) }
        }
        other => other,
    }
}

// --- cut/fill pairs -------------------------------------------------------

/// One decision's cut-or-fill choice, imported as a single
/// `SlopeToSurface` point instead of two (RP5 part 2a, #2218).
///
/// The 18 such decisions in the sample corpus each ask whether the
/// daylight's start is above the ground under it, and create one
/// `SlopeToSurface` point in each branch: the fill one and the cut one.
/// `SlopeToSurface { cut, fill }` answers the same question at placement,
/// so the importer keeps one point carrying both slopes.
struct PairMerge {
    /// The decision's index in [`Workflow::decisions`].
    decision: usize,
    /// The point imported (the true branch's, which is first in document
    /// order and keeps its name).
    keep: usize,
    /// The other branch's point, left out.
    drop: usize,
    /// A ground aux point that only asked the decision's question: imported
    /// as an auxiliary point, and listed in the report.
    aux: Option<usize>,
    /// Whether the true branch's point carries the fill slope. Every
    /// decision in the corpus asks "is the start above the ground?": its
    /// true branch is then the fill daylight.
    keep_is_fill: bool,
}

/// Find the decisions that choose a cut or a fill daylight point.
fn find_pairs(workflow: &Workflow, params: &Params) -> Vec<PairMerge> {
    workflow
        .decisions
        .iter()
        .enumerate()
        .filter_map(|(decision, d)| mergeable(workflow, decision, d, params))
        .collect()
}

/// The pair a decision chooses between, if it has the cut/fill shape.
///
/// The shape is: one `SlopeToSurface` point in each branch, both from the
/// same start and surface target, with the same reverse flag; and a
/// condition asking whether that start is above the ground under it, either
/// against an aux point created from the start on the same surface or
/// through the start's `DISTANCETOSURFACE`. Anything else keeps today's
/// "both branches imported" behaviour.
fn mergeable(workflow: &Workflow, decision: usize, d: &Decision, params: &Params) -> Option<PairMerge> {
    let [keep] = d.yes.as_slice() else { return None };
    let [drop] = d.no.as_slice() else { return None };
    let (keep, drop) = (*keep, *drop);
    let (a, b) = (&workflow.activities[keep], &workflow.activities[drop]);
    if a.kind != Kind::CreatePoint || b.kind != Kind::CreatePoint {
        return None;
    }
    if !positioning(a, "SlopeToSurface") || !positioning(b, "SlopeToSurface") {
        return None;
    }
    let start = attr(a, "FromPoint")?;
    let start_b = attr(b, "FromPoint")?;
    if start.trim().is_empty() || !start.trim().eq_ignore_ascii_case(start_b.trim()) {
        return None;
    }
    let surface = surface_target(a, "SurfaceTarget3")?;
    if surface_target(b, "SurfaceTarget3").as_deref() != Some(surface.as_str()) {
        return None;
    }
    if bool_text(a, "ReverseSlopeDirection3") != bool_text(b, "ReverseSlopeDirection3") {
        return None;
    }
    // The kept name must not also belong to the dropped point: two branches
    // reusing one number are alternatives of something else.
    if a.name.trim().eq_ignore_ascii_case(b.name.trim()) {
        return None;
    }
    let (keep_is_fill, aux) = ground_question(&d.condition, start.trim(), &surface, workflow, params)?;
    // Nothing may read the point being left out, nor the link its auto link
    // would have made.
    if is_read(workflow, decision, &b.name, &[drop]) {
        return None;
    }
    if auto_link_name(b).is_some_and(|link| is_read(workflow, decision, &link, &[drop])) {
        return None;
    }
    // The aux point is listed only when nothing else reads it (a later
    // point starting from it, as RPD005 does with AP1, needs no note).
    let aux = aux.filter(|&i| {
        !is_read(workflow, decision, &workflow.activities[i].name, &[i])
            && auto_link_name(&workflow.activities[i])
                .is_none_or(|link| !is_read(workflow, decision, &link, &[i]))
    });
    Some(PairMerge { decision, keep, drop, aux, keep_is_fill })
}

/// Whether the activity's positioning is `what`.
fn positioning(act: &Activity, what: &str) -> bool {
    attr(act, "Positioning").is_some_and(|p| p.trim() == what)
}

/// The surface target argument as written inside its brackets, lower-case.
fn surface_target(act: &Activity, key: &str) -> Option<String> {
    let text = argument(act, key)?.trim();
    let inner = text.strip_prefix('[').and_then(|t| t.strip_suffix(']')).unwrap_or(text).trim();
    (!inner.is_empty() && !inner.eq_ignore_ascii_case("{x:Null}")).then(|| inner.to_lowercase())
}

/// A yes/no argument as written; a missing one is false.
fn bool_text(act: &Activity, key: &str) -> bool {
    argument(act, key).is_some_and(|t| t.trim().eq_ignore_ascii_case("true"))
}

/// The link a point's `AutoLink` makes, when it names one.
fn auto_link_name(act: &Activity) -> Option<String> {
    if !attr_is_true(act, "AutoLink") {
        return None;
    }
    attr(act, "AutoLinkGeometryName").map(|n| n.trim().to_owned()).filter(|n| !n.is_empty())
}

/// What a decision's condition says about the daylight's start and the
/// ground under it: `Some((true, aux))` when the condition holds with the
/// start above the ground (so its true branch is the fill), `Some((false,
/// aux))` when it holds with the start below. `aux` is the ground point the
/// question was asked through, when it was asked through one.
fn ground_question(
    condition: &str,
    start: &str,
    surface: &str,
    workflow: &Workflow,
    params: &Params,
) -> Option<(bool, Option<usize>)> {
    let inner = condition.trim().strip_prefix('[')?.strip_suffix(']')?.trim();
    let (lhs, op, rhs) = split_comparison(inner)?;
    if let (Some(p), Some(q)) = (point_y(lhs), point_y(rhs)) {
        let (aux, above) = if p.eq_ignore_ascii_case(start) && !q.eq_ignore_ascii_case(start) {
            (q, op == '>')
        } else if q.eq_ignore_ascii_case(start) && !p.eq_ignore_ascii_case(start) {
            (p, op == '<')
        } else {
            return None;
        };
        let aux = aux_index(aux, start, surface, workflow, params)?;
        return Some((above, Some(aux)));
    }
    if let (Some((point, cond_surface)), Ok(0.0)) = (distance(lhs), rhs.trim().parse::<f64>()) {
        if point.eq_ignore_ascii_case(start) && cond_surface.eq_ignore_ascii_case(surface) {
            return Some((op == '>', None));
        }
    }
    None
}

/// The two sides of one `<` or `>` comparison. `<=`, `>=` and a second
/// comparison are not handled and give `None`.
fn split_comparison(text: &str) -> Option<(&str, char, &str)> {
    let mut found = None;
    for (i, c) in text.char_indices() {
        if c != '<' && c != '>' {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some((i, c));
    }
    let (i, op) = found?;
    let lhs = text[..i].trim();
    let rhs = text[i + 1..].trim();
    if lhs.is_empty() || rhs.is_empty() || rhs.starts_with('=') {
        return None;
    }
    Some((lhs, op, rhs))
}

/// A point name before `.Y`, compared ignoring case later.
fn point_y(text: &str) -> Option<&str> {
    let (name, suffix) = text.trim().rsplit_once('.')?;
    (!name.trim().is_empty() && suffix.eq_ignore_ascii_case("y")).then(|| name.trim())
}

/// `NAME.DISTANCETOSURFACE(SURFACE)`: the point and the surface.
fn distance(text: &str) -> Option<(&str, &str)> {
    let text = text.trim();
    let at = text.to_ascii_lowercase().find(".distancetosurface(")?;
    let name = text[..at].trim();
    let rest = text[at + ".distancetosurface(".len()..].strip_suffix(')')?.trim();
    (!name.is_empty() && !rest.is_empty()).then_some((name, rest))
}

/// The aux point a condition asked about: one created from the same start,
/// offset 0 along the same surface, so it sits on the ground under the start.
fn aux_index(name: &str, start: &str, surface: &str, workflow: &Workflow, params: &Params) -> Option<usize> {
    let mut found = None;
    for (i, act) in workflow.activities.iter().enumerate() {
        if act.kind != Kind::CreateAuxPoint || !act.name.trim().eq_ignore_ascii_case(name.trim()) {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some(i);
    }
    let i = found?;
    let act = &workflow.activities[i];
    if !positioning(act, "DeltaXOnSurface") {
        return None;
    }
    let from = attr(act, "FromPoint")?;
    if !from.trim().eq_ignore_ascii_case(start.trim()) || !zero_length(act, "DeltaX4", params) {
        return None;
    }
    if surface_target(act, "SurfaceTarget4").as_deref() != Some(surface) {
        return None;
    }
    Some(i)
}

/// Whether a length argument works out to 0 (a missing one counts as 0).
fn zero_length(act: &Activity, key: &str, params: &Params) -> bool {
    let Some(text) = argument(act, key) else { return true };
    match read_val(text, params, &Names::NONE) {
        Val::Number(v) | Val::Formula(v) => v.abs() <= 1e-12,
        Val::Expr(kept) => formula::value(&kept, params, &HashMap::new()).is_some_and(|v| v.abs() <= 1e-12),
        Val::Name(name) => {
            let (sign, bare) = match name.strip_prefix('-') {
                Some(rest) => (-1.0, rest),
                None => (1.0, name.as_str()),
            };
            params.stored_value(bare).is_some_and(|v| (sign * v).abs() <= 1e-12)
        }
        Val::Empty => true,
        Val::Bool(_) | Val::Bad(_) => false,
    }
}

/// Whether any activity but `except` (and `owner` itself) or any other
/// decision's condition names `name`. Tokens are whole names, so `P1` does
/// not match `P10`.
fn is_read(workflow: &Workflow, decision: usize, name: &str, except: &[usize]) -> bool {
    workflow
        .activities
        .iter()
        .enumerate()
        .any(|(i, act)| !except.contains(&i) && activity_mentions(act, name))
        || workflow
        .decisions
        .iter()
        .enumerate()
        .any(|(j, d)| j != decision && mentions(&d.condition, name))
}

/// Whether an activity names `name` anywhere in its attributes, arguments or
/// list properties.
fn activity_mentions(act: &Activity, name: &str) -> bool {
    act.attrs.values().any(|v| mentions(v, name))
        || act.args.iter().any(|a| mentions(&a.text, name))
        || act.lists.values().flatten().any(|v| mentions(v, name))
}

fn mentions(text: &str, name: &str) -> bool {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .any(|token| token.eq_ignore_ascii_case(name))
}

// --- decisions as placement conditions -----------------------------------

/// One entry planned for the subassembly's `logic` block.
struct PlannedCondition {
    point: String,
    condition: String,
    /// The decisions the condition was written from.
    guard: Guard,
}

/// Which decisions become placement conditions (RP5, night job 5).
///
/// A decision that is not a cut/fill pair is run at every section when its
/// condition reads as a placement condition ([`formula::translate_condition`]),
/// the flowchart around it can be followed, and everything its branches
/// make hangs off a point the condition can sit on: a point placed only on
/// one branch gets the decision as its condition, and the corridor's
/// cascade leaves out what starts from it, its links and its shapes. Any
/// other decision keeps the fallback: both branches imported, with a note
/// saying why.
struct ConditionPlan {
    /// Each decision's placement condition, where it reads as one.
    texts: Vec<Option<String>>,
    /// Why a decision is not run; `None` for one that is, and for a pair.
    unmapped: Vec<Option<String>>,
    /// The cut/fill pairs: one `SlopeToSurface` point, no condition.
    pairs: HashSet<usize>,
    /// The activities a pair left out.
    dropped: HashSet<usize>,
}

fn is_point(act: &Activity) -> bool {
    matches!(act.kind, Kind::CreatePoint | Kind::CreateAuxPoint | Kind::LinkIntersection)
}

/// Whether `a` holding means `b` holds: each alternative of `a` has all of
/// some alternative of `b`.
fn implies(a: &Guard, b: &Guard) -> bool {
    a.iter().all(|x| b.iter().any(|y| y.iter().all(|l| x.contains(l))))
}

impl ConditionPlan {
    fn new(workflow: &Workflow, merges: &[PairMerge], conditions: Vec<std::result::Result<String, String>>) -> Self {
        let pairs: HashSet<usize> = merges.iter().map(|m| m.decision).collect();
        let mut texts = Vec::new();
        let mut unmapped = Vec::new();
        for (i, decision) in workflow.decisions.iter().enumerate() {
            let read = conditions.get(i).cloned().unwrap_or_else(|| Err("its condition could not be read".to_owned()));
            let (text, why) = match read {
                _ if pairs.contains(&i) => (None, None),
                _ if !decision.followed => (None, Some("the workflow loops, switches or jumps around it in a way the importer cannot follow".to_owned())),
                Ok(text) => (Some(text), None),
                Err(why) => (None, Some(why)),
            };
            texts.push(text);
            unmapped.push(why);
        }
        Self { texts, unmapped, pairs, dropped: merges.iter().map(|m| m.drop).collect() }
    }

    fn run(&self, decision: usize) -> bool {
        !self.pairs.contains(&decision) && self.unmapped[decision].is_none() && self.texts[decision].is_some()
    }

    /// When activity `i` is made, by the decisions that are run only.
    fn guard_of(&self, workflow: &Workflow, i: usize) -> Guard {
        match workflow.guards.get(i).and_then(|g| g.as_ref()) {
            None => xaml::always(),
            Some(guard) => xaml::simplify(guard.iter().map(|alt| alt.iter().copied().filter(|(d, _)| self.run(*d)).collect()).collect()),
        }
    }

    /// Stop running the decisions `guard` names.
    fn give_up(&mut self, guard: &Guard, why: &str) {
        for (d, _) in guard.iter().flatten() {
            self.unmapped[*d].get_or_insert_with(|| why.to_owned());
        }
    }

    fn give_up_all(&mut self, why: &str) {
        for d in 0..self.unmapped.len() {
            if self.run(d) {
                self.unmapped[d] = Some(why.to_owned());
            }
        }
    }

    /// The point activity `name` means at activity `at`: the latest one
    /// before it, else (a forward reference) the first after.
    fn point_named(&self, workflow: &Workflow, name: &str, at: usize) -> Option<usize> {
        let name = name.trim();
        let is = |(j, act): &(usize, &Activity)| is_point(act) && !self.dropped.contains(j) && act.name.trim().eq_ignore_ascii_case(name);
        let acts = &workflow.activities;
        acts[..at.min(acts.len())].iter().enumerate().rev().find(is).or_else(|| acts.iter().enumerate().skip(at).find(is)).map(|(j, _)| j)
    }

    /// Whether point activity `point`, or a point it starts from, is made
    /// only where `guard` holds: then what needs the point is left out with
    /// it wherever `guard` fails.
    fn hangs_off(&self, workflow: &Workflow, point: usize, guard: &Guard) -> bool {
        let mut at = Some(point);
        for _ in 0..=workflow.activities.len() {
            let Some(i) = at else { return false };
            if implies(&self.guard_of(workflow, i), guard) {
                return true;
            }
            at = attr(&workflow.activities[i], "FromPoint").and_then(|from| self.point_named(workflow, from, i));
        }
        false
    }

    /// The point activities at the ends of the link called `name` at
    /// activity `at`.
    fn link_ends(&self, workflow: &Workflow, name: &str, at: usize) -> Vec<usize> {
        let name = name.trim();
        let found = workflow.activities[..at].iter().enumerate().rev().find(|(j, act)| {
            !self.dropped.contains(j)
                && match act.kind {
                    Kind::CreateLink | Kind::CreateCurve => act.name.trim().eq_ignore_ascii_case(name),
                    _ => is_point(act) && attr(act, "AutoLinkGeometryName").is_some_and(|n| n.trim().eq_ignore_ascii_case(name)),
                }
        });
        match found {
            Some((j, act)) if is_point(act) => vec![j],
            Some((j, act)) => ["StartPoint", "EndPoint"]
                .iter()
                .filter_map(|key| attr(act, key).and_then(|p| self.point_named(workflow, p, j)))
                .collect(),
            None => Vec::new(),
        }
    }

    /// A step on a branch that no condition on a point can leave out, with
    /// the decisions that lead to it.
    fn loose_step(&self, workflow: &Workflow) -> Option<(Guard, String)> {
        for (i, act) in workflow.activities.iter().enumerate() {
            if self.dropped.contains(&i) {
                continue;
            }
            let guard = self.guard_of(workflow, i);
            if guard == xaml::always() {
                continue;
            }
            let (ends, what) = match &act.kind {
                Kind::CreateCurve => return Some((guard, format!("curve '{}' is drawn on one branch only", act.name))),
                Kind::CreateLink => (
                    ["StartPoint", "EndPoint"].iter().filter_map(|key| attr(act, key).and_then(|p| self.point_named(workflow, p, i))).collect::<Vec<_>>(),
                    format!("link '{}'", act.name),
                ),
                Kind::CreateShape => {
                    let mut names: Vec<String> = act.lists.get("ComponentNames").cloned().unwrap_or_default();
                    if names.is_empty() {
                        names = attr(act, "Links").unwrap_or("").split(',').map(str::to_owned).collect();
                    }
                    (names.iter().flat_map(|n| self.link_ends(workflow, n, i)).collect(), format!("shape '{}'", act.name))
                }
                _ => continue,
            };
            if !ends.iter().any(|&p| self.hangs_off(workflow, p, &guard)) {
                return Some((guard, format!("{what} is made on one branch only, between points that are placed either way")));
            }
        }
        None
    }

    /// `guard` in words: its alternatives joined by `or`, each one's
    /// decisions by `and`, a decision's `False` way as `not (...)`.
    ///
    /// An alternative that reads nothing of the section (the side, the
    /// parameters) is written before one that reads a point or a target. A
    /// reading that cannot be had (a target not bound) fails the whole
    /// condition where it is worked out, but an `or` whose first side holds
    /// leaves the second unworked. R7's `[LOG_OFF.OFFSET<0]`, else
    /// `[side=left]`, places its extra on every left copy in Civil 3D,
    /// bound target or not; written `LOG_OFF.OFFSET < 0 or side == left`, a
    /// left copy with no target bound lost it (night hunt 6).
    fn text(&self, guard: &Guard) -> String {
        // A dotted reading: `P1.Y`, `Edge.OFFSET` (not a number's `0.5`).
        let reads_section = |d: usize| {
            self.texts[d].as_deref().unwrap_or("").split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.')).any(|word| {
                word.contains('.') && word.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            })
        };
        let mut ordered: Vec<&Vec<(usize, bool)>> = guard.iter().collect();
        // Stable: the workflow's order stays within each kind.
        ordered.sort_by_key(|alt| alt.iter().any(|(d, _)| reads_section(*d)));
        let alternatives: Vec<String> = ordered
            .into_iter()
            .map(|alt| {
                let parts: Vec<String> = alt
                    .iter()
                    .map(|(d, way)| {
                        let text = self.texts[*d].as_deref().unwrap_or("0");
                        let joined = text.contains(" or ") || text.contains(" and ");
                        match (way, joined && alt.len() > 1) {
                            (false, _) => format!("not ({text})"),
                            (true, true) => format!("({text})"),
                            (true, false) => text.to_owned(),
                        }
                    })
                    .collect();
                if parts.len() > 1 && guard.len() > 1 { format!("({})", parts.join(" and ")) } else { parts.join(" and ") }
            })
            .collect();
        alternatives.join(" or ")
    }

    /// The conditions to write, in the workflow's order. A point started
    /// from a point with the same decisions behind it needs none of its
    /// own: it is left out with its start.
    fn entries(&mut self, workflow: &Workflow, point_of: &HashMap<usize, String>) -> Vec<PlannedCondition> {
        while let Some((guard, why)) = self.loose_step(workflow) {
            self.give_up(&guard, &why);
        }
        let mut made: Vec<(&usize, &String)> = point_of.iter().collect();
        made.sort();
        let mut out = Vec::new();
        for (&i, point) in made {
            let mut guard = self.guard_of(workflow, i);
            let start = attr(&workflow.activities[i], "FromPoint").and_then(|from| self.point_named(workflow, from, i));
            if let Some([behind]) = start.map(|s| self.guard_of(workflow, s)).as_deref() {
                if guard.iter().all(|alt| behind.iter().all(|l| alt.contains(l))) {
                    for alt in &mut guard {
                        alt.retain(|l| !behind.contains(l));
                    }
                    guard = xaml::simplify(guard);
                }
            }
            if guard == xaml::always() || guard.is_empty() {
                continue;
            }
            out.push(PlannedCondition { point: point.clone(), condition: self.text(&guard), guard });
        }
        out
    }
}

// --- the builder ----------------------------------------------------------

/// One explicit or implied link, before its segments are known.
enum LinkSpec {
    Straight { name: String, from: String, to: String, code: Vec<String> },
    /// Its points and segment count live in the [`Step::Curve`] that works
    /// its segments out.
    Curve { name: String, code: Vec<String> },
}

impl LinkSpec {
    fn name(&self) -> &str {
        match self {
            Self::Straight { name, .. } | Self::Curve { name, .. } => name,
        }
    }

    fn code(&self) -> Vec<String> {
        match self {
            Self::Straight { code, .. } | Self::Curve { code, .. } => code.clone(),
        }
    }
}

/// A point's pieces before the final file is written.
struct PointSpec {
    name: String,
    from: Option<String>,
    /// In the workflow's own frame; mirrored at the end for a left PKT.
    rule: RuleTemplate,
    code: Vec<String>,
    target: Option<String>,
    elevation_target: Option<String>,
    reverse: bool,
}

enum Step {
    Point(PointSpec),
    Interpolate { spec: PointSpec, dest: String, t: f64 },
    Intersection { spec: PointSpec, source: IntersectionSource },
    Curve { link: usize, start: String, end: String, arc: String, segments: u32 },
}

/// A shape waiting for its links' segments.
struct ShapeSpec {
    name: String,
    code: Option<String>,
    links: Vec<usize>,
}

enum IntersectionSource {
    /// A line through each point, at that slope (Civil 3D's grade).
    TwoPointsSlope { first: String, slope1: ParamValue, reverse1: bool, second: String, slope2: ParamValue, reverse2: bool },
    /// A link's line, and a slope through a point.
    LinkPointSlope { link: usize, point: String, slope: ParamValue, reverse: bool },
}

struct Builder<'a> {
    params: &'a Params,
    notes: &'a mut Vec<String>,
    steps: Vec<Step>,
    links: Vec<LinkSpec>,
    /// Link name (lower-case) → the link it most recently stands for; a
    /// second branch may use the same names.
    latest_link: HashMap<String, usize>,
    /// Point name (lower-case) → the point it most recently stands for.
    latest_point: HashMap<String, String>,
    /// The first point with each name, for a reference before its point.
    first_point: HashMap<String, String>,
    used_points: HashSet<String>,
    /// Authored positions once resolved, by point name.
    positions: HashMap<String, [f64; 2]>,
    /// Segments of each link once resolved.
    segments: Vec<Vec<[String; 2]>>,
    points: Vec<PointSpec>,
    shape_specs: Vec<ShapeSpec>,
    /// The names of the points a `CreateAuxPoint` made: imported as
    /// auxiliary points, never output to the corridor.
    aux_points: HashSet<String>,
    /// The activity being bound, and the file point each point activity
    /// became (a second `P2` is `P2_2`).
    current: usize,
    point_of: HashMap<usize, String>,
    /// Each decision's condition as a placement condition, read where the
    /// decision stands in the document (so `P4` means the `P4` of its own
    /// chain), or why it cannot be one.
    conditions: Vec<std::result::Result<String, String>>,
}

impl<'a> Builder<'a> {
    fn new(params: &'a Params, notes: &'a mut Vec<String>) -> Self {
        Self {
            params,
            notes,
            steps: Vec::new(),
            links: Vec::new(),
            latest_link: HashMap::new(),
            latest_point: HashMap::new(),
            first_point: HashMap::new(),
            used_points: HashSet::from([ORIGIN.to_lowercase()]),
            positions: HashMap::from([(ORIGIN.to_owned(), [0.0, 0.0])]),
            segments: Vec::new(),
            points: Vec::new(),
            shape_specs: Vec::new(),
            aux_points: HashSet::new(),
            current: 0,
            point_of: HashMap::new(),
            conditions: Vec::new(),
        }
    }

    /// Read the conditions of the decisions that stand before activity
    /// `before` and have not been read yet (they come in document order).
    fn read_conditions(&mut self, decisions: &[Decision], before: usize) {
        while let Some(decision) = decisions.get(self.conditions.len()).filter(|d| d.at <= before) {
            let text = decision.condition.trim();
            let inner = text.strip_prefix('[').and_then(|t| t.strip_suffix(']')).unwrap_or(text);
            let names = Names { latest: Some(&self.latest_point), own: "" };
            self.conditions.push(formula::translate_condition(inner.trim(), self.params, &names));
        }
    }

    /// Name a point uniquely, keeping the workflow's name where it can and
    /// numbering a second use (`P5_2`) — a decision's branches often reuse
    /// one number for alternatives.
    fn point_name(&mut self, wanted: &str) -> String {
        let base = wanted.trim();
        let base = if base.is_empty() { "P".to_owned() } else { base.to_owned() };
        let mut name = base.clone();
        let mut n = 1;
        while self.used_points.contains(&name.to_lowercase()) {
            n += 1;
            name = format!("{base}_{n}");
        }
        self.used_points.insert(name.to_lowercase());
        name
    }

    /// Bind a point reference as written in the workflow to the name of the
    /// point it means at this place in document order: the latest point of
    /// that name, else (a forward reference) the first one.
    fn point_ref(&self, raw: &str) -> Option<String> {
        let raw = raw.trim();
        if raw.is_empty() || raw.eq_ignore_ascii_case("{x:Null}") {
            return None;
        }
        let key = raw.to_lowercase();
        self.latest_point.get(&key).cloned().or_else(|| self.first_point.get(&key).cloned())
    }

    fn add_link(&mut self, name: &str, spec: LinkSpec) -> usize {
        let id = self.links.len();
        self.links.push(spec);
        if !name.trim().is_empty() {
            self.latest_link.insert(name.trim().to_lowercase(), id);
        }
        id
    }

    /// Walk the activities in document order, naming points and binding
    /// references. Decisions' branches are embedded in the document, so
    /// both are walked; a cut/fill pair's other point is skipped, and the
    /// kept branch's point takes both slopes. The ground aux point the pair
    /// asked through stays, an auxiliary point like any other.
    fn bind(&mut self, activities: &[Activity], decisions: &[Decision], merges: &[PairMerge]) {
        let mut skipped = HashSet::new();
        let mut merged: HashMap<usize, &PairMerge> = HashMap::new();
        for merge in merges {
            merged.insert(merge.keep, merge);
            skipped.insert(merge.drop);
        }
        // A reference may come before its point (an interpolation names a
        // later point, say). Seed each point name with its first
        // definition, which keeps the workflow's name.
        for (i, act) in activities.iter().enumerate() {
            if skipped.contains(&i) {
                continue;
            }
            if matches!(&act.kind, Kind::CreatePoint | Kind::CreateAuxPoint | Kind::LinkIntersection) {
                let raw = act.name.trim();
                if !raw.is_empty() {
                    self.first_point.entry(raw.to_lowercase()).or_insert_with(|| raw.to_owned());
                }
            }
        }
        for (i, act) in activities.iter().enumerate() {
            self.read_conditions(decisions, i);
            self.current = i;
            if skipped.contains(&i) {
                continue;
            }
            if let Some(merge) = merged.get(&i) {
                self.bind_point(act, Some((&activities[merge.drop], merge.keep_is_fill)));
                continue;
            }
            match &act.kind {
                Kind::CreatePoint | Kind::CreateAuxPoint => self.bind_point(act, None),
                Kind::CreateLink => self.bind_link(act),
                Kind::CreateCurve => self.bind_curve(act),
                Kind::LinkIntersection => self.bind_intersection(act),
                Kind::CreateShape => self.bind_shape(act),
                Kind::Other(label) => self.notes.push(format!(
                    "Activity '{label}' ('{}') is not understood; it was not imported.",
                    act.display
                )),
            }
        }
        self.read_conditions(decisions, usize::MAX);
    }

    /// Bind one point. `merged` is the other branch's point of a cut/fill
    /// pair and whether this one is the fill: its slope is then taken too,
    /// and the point becomes one `SlopeToSurface`.
    fn bind_point(&mut self, act: &Activity, merged: Option<(&Activity, bool)>) {
        let name = self.point_name(&act.name);
        self.point_of.insert(self.current, name.clone());
        if act.kind == Kind::CreateAuxPoint {
            self.aux_points.insert(name.clone());
        }
        let key = act.name.trim().to_lowercase();
        self.latest_point.insert(key.clone(), name.clone());
        self.first_point.entry(key).or_insert_with(|| name.clone());
        let from = attr(act, "FromPoint").and_then(|raw| self.point_ref(raw));
        if let Some(raw) = attr(act, "FromPoint") {
            if self.point_ref(raw).is_none() {
                self.notes.push(format!(
                    "{} {}: it starts from '{raw}', which is not in the file; it was placed from the origin.",
                    act.kind.label(),
                    name
                ));
            }
        }
        let code = all_codes(act, "PointCodes", self.params, self.notes);
        if attr_is_true(act, "ApplyAOR") {
            self.notes.push(format!("{} {}: ApplyAOR is not carried.", act.kind.label(), name));
        }
        // InterpolatePoint takes its position from another point, not from a
        // rule; it is worked out once both points are placed.
        if attr(act, "Positioning") == Some("InterpolatePoint") {
            let dest = argument(act, "DestPoint").and_then(|raw| self.point_ref(raw));
            let t = self.interpolate_param(act, &name);
            let spec = PointSpec {
                name: name.clone(),
                from: from.clone(),
                rule: RuleTemplate::DeltaXY { dx: ParamValue::Number(0.0), dy: ParamValue::Number(0.0) },
                code,
                target: None,
                elevation_target: None,
                reverse: false,
            };
            match dest {
                Some(dest) => {
                    self.notes.push(format!(
                        "{} {name}: it is interpolated between two points; its position is fixed by the current values and does not follow them when they change.",
                        act.kind.label()
                    ));
                    self.add_auto_link(act, &name, &from);
                    self.steps.push(Step::Interpolate { spec, dest, t });
                }
                None => {
                    self.notes.push(format!(
                        "{} {}: its interpolation point DestPoint is not in the file; it was placed at the origin's default position.",
                        act.kind.label(),
                        name
                    ));
                    self.add_auto_link(act, &name, &from);
                    self.steps.push(Step::Point(spec));
                }
            }
            return;
        }
        let names = Names { latest: Some(&self.latest_point), own: &name };
        let made = point_rule(act, self.params, &names, self.notes);
        let rule = match merged {
            Some((other, keep_is_fill)) => {
                // Both slopes are kept as the file writes them: the kept
                // branch's and the other branch's. The corridor's
                // SlopeToSurface asks the same ground question the decision
                // did and signs the slopes itself.
                let kept = match &made.rule {
                    RuleTemplate::SlopeToSurface { cut, .. } => cut.clone(),
                    _ => ParamValue::Number(0.0),
                };
                let theirs = slope_arg(other, "Slope3", self.params, &names, self.notes);
                let (cut, fill) = if keep_is_fill { (theirs, kept) } else { (kept, theirs) };
                RuleTemplate::SlopeToSurface { cut, fill }
            }
            None => made.rule,
        };
        let spec = PointSpec {
            name: name.clone(),
            from: from.clone(),
            rule,
            code,
            target: made.target,
            elevation_target: made.elevation_target,
            reverse: made.reverse,
        };
        self.add_auto_link(act, &name, &from);
        self.steps.push(Step::Point(spec));
    }

    /// The share of the way along an interpolation point's start-to-dest
    /// line, worked out now (it must be a number to place the point).
    fn interpolate_param(&mut self, act: &Activity, name: &str) -> f64 {
        let Some(text) = argument(act, "InterpolateParam") else {
            self.notes.push(format!("{} {name}: it has no interpolation value; 0.5 was used.", act.kind.label()));
            return 0.5;
        };
        let (t, formula) = match read_val(text, self.params, &Names::NONE) {
            Val::Number(v) => (v, false),
            Val::Expr(kept) => (formula::value(&kept, self.params, &HashMap::new()).unwrap_or(0.5), true),
            Val::Formula(v) => (v, true),
            Val::Name(value) => {
                let (sign, bare) = match value.strip_prefix('-') {
                    Some(rest) => (-1.0, rest),
                    None => (1.0, value.as_str()),
                };
                (self.params.raw_value(bare).map_or(0.5, |v| sign * v), false)
            }
            _ => (0.5, false),
        };
        if !t.is_finite() {
            self.notes.push(format!("{} {name}: its interpolation value '{text}' is not a number; 0.5 was used.", act.kind.label()));
            return 0.5;
        }
        if formula {
            self.notes.push(format!("{} {name}: the formula '{text}' was worked out to {t}.", act.kind.label()));
        }
        t
    }

    /// The link a point's AutoLink asks for.
    fn add_auto_link(&mut self, act: &Activity, name: &str, from: &Option<String>) {
        if !attr_is_true(act, "AutoLink") {
            return;
        }
        match attr(act, "AutoLinkGeometryName").filter(|n| !n.is_empty()) {
            Some(link_name) => {
                let code = all_codes(act, "AutoLinkCodes", self.params, self.notes);
                let to = name.to_owned();
                let from = from.clone().unwrap_or_else(|| ORIGIN.to_owned());
                self.add_link(link_name, LinkSpec::Straight { name: link_name.to_owned(), from, to, code });
            }
            None => self.notes.push(format!(
                "{} {}: it asks for an auto link but names none; no link was made.",
                act.kind.label(),
                name
            )),
        }
    }

    fn bind_link(&mut self, act: &Activity) {
        if attr(act, "IsEnabled").is_some_and(|v| v.eq_ignore_ascii_case("false")) {
            self.notes.push(format!("Link '{}': it is disabled in the workflow; it was left out.", act.name));
            return;
        }
        let start = attr(act, "StartPoint").and_then(|raw| self.point_ref(raw));
        let end = attr(act, "EndPoint").and_then(|raw| self.point_ref(raw));
        let (Some(from), Some(to)) = (start, end) else {
            self.notes.push(format!(
                "Link '{}': its points are not in the file; the link was left out.",
                act.name
            ));
            return;
        };
        let code = all_codes(act, "LinkCodes", self.params, self.notes);
        self.add_link(&act.name, LinkSpec::Straight { name: act.name.clone(), from, to, code });
    }

    fn bind_curve(&mut self, act: &Activity) {
        let creation = attr(act, "CreationType").unwrap_or("");
        if creation != "Arc3Points" {
            self.notes.push(format!(
                "Link '{}': its curve type '{creation}' is not supported; it was left out.",
                act.name
            ));
            return;
        }
        let start = attr(act, "StartPoint").and_then(|raw| self.point_ref(raw));
        let end = attr(act, "EndPoint").and_then(|raw| self.point_ref(raw));
        let arc = argument(act, "ArcPoint2").and_then(|raw| self.point_ref(raw));
        let (Some(start), Some(end), Some(arc)) = (start, end, arc) else {
            self.notes.push(format!(
                "Link '{}': its curve points are not in the file; the curve was left out.",
                act.name
            ));
            return;
        };
        let segments = match attr(act, "NoIncrements").map(str::parse::<f64>) {
            Some(Ok(v)) if v.is_finite() && v >= 1.0 => (v.round() as u32).min(MAX_CURVE_SEGMENTS),
            Some(_) => {
                self.notes.push(format!(
                    "Link '{}': its segment count is not a positive number; {DEFAULT_CURVE_SEGMENTS} was used.",
                    act.name
                ));
                DEFAULT_CURVE_SEGMENTS
            }
            None => DEFAULT_CURVE_SEGMENTS,
        };
        let code = all_codes(act, "LinkCodes", self.params, self.notes);
        let link = self.add_link(&act.name, LinkSpec::Curve { name: act.name.clone(), code });
        self.steps.push(Step::Curve { link, start, end, arc, segments });
    }

    fn bind_intersection(&mut self, act: &Activity) {
        let name = self.point_name(&act.name);
        self.point_of.insert(self.current, name.clone());
        let key = act.name.trim().to_lowercase();
        self.latest_point.insert(key.clone(), name.clone());
        self.first_point.entry(key).or_insert_with(|| name.clone());
        let code = all_codes(act, "PointCodes", self.params, self.notes);
        let names = Names { latest: Some(&self.latest_point), own: &name };
        let creation = attr(act, "CreationType").unwrap_or("");
        let source = match creation {
            "IntersectionTwoPointsSlope" => {
                let first = argument(act, "IntersectionTwoPointsSlope_Point1").and_then(|raw| self.point_ref(raw));
                let second = argument(act, "IntersectionTwoPointsSlope_Point2").and_then(|raw| self.point_ref(raw));
                match (first, second) {
                    (Some(first), Some(second)) => Some(IntersectionSource::TwoPointsSlope {
                        first,
                        slope1: slope_arg(act, "IntersectionTwoPointsSlope_Slope1", self.params, &names, self.notes),
                        reverse1: bool_arg(act, "IntersectionTwoPointsSlope_ReverseSlope1", self.params, self.notes),
                        second,
                        slope2: slope_arg(act, "IntersectionTwoPointsSlope_Slope2", self.params, &names, self.notes),
                        reverse2: bool_arg(act, "IntersectionTwoPointsSlope_ReverseSlope2", self.params, self.notes),
                    }),
                    _ => None,
                }
            }
            "IntersectionLinkPointSlope" => {
                let link = argument(act, "IntersectionLinkPointSlope_FirstLink")
                    .and_then(|raw| self.latest_link.get(&raw.trim().to_lowercase()).copied());
                let point =
                    argument(act, "IntersectionLinkPointSlope_Point").and_then(|raw| self.point_ref(raw));
                match (link, point) {
                    (Some(link), Some(point)) => Some(IntersectionSource::LinkPointSlope {
                        link,
                        point,
                        slope: slope_arg(act, "Slope2", self.params, &names, self.notes),
                        reverse: bool_arg(act, "IntersectionLinkPointSlope_ReverseSlope", self.params, self.notes),
                    }),
                    _ => None,
                }
            }
            _ => None,
        };
        let Some(source) = source else {
            self.notes.push(format!(
                "LinkIntersection {}: its type '{creation}' or its points are not understood; it was placed at a default.",
                name
            ));
            let spec = PointSpec {
                name,
                from: None,
                rule: RuleTemplate::DeltaXY { dx: ParamValue::Number(0.0), dy: ParamValue::Number(0.0) },
                code,
                target: None,
                elevation_target: None,
                reverse: false,
            };
            self.steps.push(Step::Point(spec));
            return;
        };
        if !self.params.keep {
            self.notes.push(format!(
                "LinkIntersection {name}: it is worked out where two lines meet; its position is fixed by the current values and does not follow the points when they change."
            ));
        }
        let spec = PointSpec {
            name,
            from: None,
            rule: RuleTemplate::DeltaXY { dx: ParamValue::Number(0.0), dy: ParamValue::Number(0.0) },
            code,
            target: None,
            elevation_target: None,
            reverse: false,
        };
        self.steps.push(Step::Intersection { spec, source });
    }

    fn bind_shape(&mut self, act: &Activity) {
        let name = if act.name.trim().is_empty() { act.display.clone() } else { act.name.clone() };
        let code = one_code(act, "ShapeCodes", "shape", self.params, self.notes);
        // ComponentNames lists the links in the order they form the shape;
        // the Links attribute is the same list as one comma string.
        let mut names: Vec<String> = act.lists.get("ComponentNames").cloned().unwrap_or_default();
        if names.is_empty() {
            if let Some(links) = attr(act, "Links") {
                names = links.split(',').map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()).collect();
            }
        }
        let mut ids = Vec::new();
        for link_name in &names {
            match self.latest_link.get(&link_name.to_lowercase()) {
                Some(&id) => ids.push(id),
                None => self.notes.push(format!(
                    "Shape '{name}': its link '{link_name}' is not in the file; that side of the shape was left out."
                )),
            }
        }
        // Two links are enough here: two curves between the same points make
        // a closed shape once their segments are expanded.
        if ids.len() < 2 {
            self.notes.push(format!(
                "Shape '{name}': it has fewer than two links the importer can find; the shape was left out."
            ));
            return;
        }
        self.shape_specs.push(ShapeSpec { name, code, links: ids });
    }

    /// Work out every computed position (points at intersections and on
    /// curves, interpolated points) until no step can progress.
    fn resolve(&mut self) {
        self.segments = vec![Vec::new(); self.links.len()];
        // A straight link's ends are names already; its segment is known.
        for (k, link) in self.links.iter().enumerate() {
            if let LinkSpec::Straight { from, to, .. } = link {
                self.segments[k] = vec![[from.clone(), to.clone()]];
            }
        }
        let mut pending = std::mem::take(&mut self.steps);
        loop {
            let before = pending.len();
            let mut next = Vec::new();
            for step in pending.drain(..) {
                match step {
                    // A point whose expression reads one not placed yet
                    // (an intersection, say) waits for it.
                    Step::Point(spec) if reads(&spec.rule).iter().any(|p| !self.positions.contains_key(p)) => next.push(Step::Point(spec)),
                    Step::Point(spec) => self.resolve_point(spec),
                    Step::Interpolate { spec, dest, t } => {
                        let start = spec.from.clone().unwrap_or_else(|| ORIGIN.to_owned());
                        match (self.positions.get(&start).copied(), self.positions.get(&dest).copied()) {
                            (Some(a), Some(b)) => {
                                let at = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
                                self.positions.insert(spec.name.clone(), at);
                                self.push_computed(spec, &start, at);
                            }
                            _ => next.push(Step::Interpolate { spec, dest, t }),
                        }
                    }
                    Step::Intersection { spec, source } => match self.intersection(&source) {
                        Some(at) => {
                            self.positions.insert(spec.name.clone(), at);
                            // Kept as an Intersection, it follows its points
                            // and slopes; worked out, it is a fixed offset.
                            match self.params.keep.then(|| self.intersection_rule(&source)).flatten() {
                                Some((from, rule)) => {
                                    let mut spec = spec;
                                    spec.from = (from != ORIGIN).then_some(from);
                                    spec.rule = rule;
                                    self.points.push(spec);
                                }
                                None => self.push_computed(spec, ORIGIN, at),
                            }
                        }
                        None => next.push(Step::Intersection { spec, source }),
                    },
                    Step::Curve { link, start, end, arc, segments } => {
                        match (
                            self.positions.get(&start).copied(),
                            self.positions.get(&end).copied(),
                            self.positions.get(&arc).copied(),
                        ) {
                            // `a` is the start, `b` the end, `c` the point
                            // the arc passes through.
                            (Some(a), Some(b), Some(c)) => self.push_curve(link, &start, &end, [a, c, b], segments),
                            _ => next.push(Step::Curve { link, start, end, arc, segments }),
                        }
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            if next.len() == before {
                // No progress: place what is left at its default and say so.
                for step in next.drain(..) {
                    match step {
                        Step::Interpolate { spec, .. } => {
                            self.notes.push(format!(
                                "{}: its points have no position; it was placed at the origin's default position.",
                                spec.name
                            ));
                            self.push_computed(spec, ORIGIN, [0.0, 0.0]);
                        }
                        Step::Intersection { spec, .. } => {
                            self.notes.push(format!(
                                "{}: its lines do not meet in a position this build can find; it was placed at the origin's default position.",
                                spec.name
                            ));
                            self.push_computed(spec, ORIGIN, [0.0, 0.0]);
                        }
                        Step::Curve { link, .. } => {
                            self.notes.push(format!(
                                "Link '{}': its curve's points have no position; the curve was left out.",
                                self.links.get(link).map(LinkSpec::name).unwrap_or("?")
                            ));
                        }
                        Step::Point(spec) => self.resolve_point(spec),
                    }
                }
                break;
            }
            pending = next;
        }
    }

    /// A rule point: its own position is worked out from its start when the
    /// rule does not need the ground.
    fn resolve_point(&mut self, mut spec: PointSpec) {
        self.settle(&mut spec);
        let start = spec.from.as_deref().unwrap_or(ORIGIN);
        if let (Some(&a), Some(d)) = (self.positions.get(start), displacement(&spec.rule, self.params, &self.positions)) {
            self.positions.insert(spec.name.clone(), [a[0] + d[0], a[1] + d[1]]);
        }
        self.points.push(spec);
    }

    /// Check a point's kept expressions against the points placed so far:
    /// one that does not work out with the default values becomes 0, and a
    /// Delta-Y slope that works out to 0 puts the point at its default, as
    /// the same formula worked out to a number would. An expression that
    /// reads a point with no place here (it needs the ground) is left to
    /// the corridor.
    fn settle(&mut self, spec: &mut PointSpec) {
        let mut values: Vec<ParamValue> = spec.rule.values().into_iter().cloned().collect();
        let mut changed = false;
        let mut zero_slope = false;
        for (i, value) in values.iter_mut().enumerate() {
            let ParamValue::Name(text) = &*value else { continue };
            let read = formula::points_read(text);
            if read.is_empty() || read.iter().any(|p| !self.positions.contains_key(*p)) {
                continue;
            }
            match formula::value(text, self.params, &self.positions) {
                Some(v) if i == 1 && matches!(spec.rule, RuleTemplate::DeltaYSlope { .. }) && v.abs() <= 1e-12 => zero_slope = true,
                Some(_) => {}
                None => {
                    self.notes.push(format!(
                        "Point {}: its expression '{text}' does not work out with the default values; 0 was used.",
                        spec.name
                    ));
                    *value = ParamValue::Number(0.0);
                    changed = true;
                }
            }
        }
        if zero_slope {
            self.notes.push(format!(
                "Point {}: its slope is 0, which a Delta-Y rule cannot use; it was placed on its start point (the default).",
                spec.name
            ));
            spec.rule = RuleTemplate::DeltaXY { dx: ParamValue::Number(0.0), dy: ParamValue::Number(0.0) };
        } else if changed {
            if let Some(rule) = spec.rule.with_values(values) {
                spec.rule = rule;
            }
        }
    }

    /// Add a computed point, placed from `start` by its literal offset.
    fn push_computed(&mut self, mut spec: PointSpec, start: &str, at: [f64; 2]) {
        let base = self.positions.get(start).copied().unwrap_or([0.0, 0.0]);
        spec.from = if start == ORIGIN { None } else { Some(start.to_owned()) };
        spec.rule = RuleTemplate::DeltaXY {
            dx: ParamValue::Number(at[0] - base[0]),
            dy: ParamValue::Number(at[1] - base[1]),
        };
        self.points.push(spec);
    }

    /// Split a three-point arc into straight segments and add the points
    /// between them.
    fn push_curve(&mut self, link: usize, start: &str, end: &str, ends: [[f64; 2]; 3], segments: u32) {
        let name = self.links.get(link).map(LinkSpec::name).unwrap_or("?").to_owned();
        let [from, through, to] = ends;
        let points = arc_points(from, through, to, segments);
        let mut previous = start.to_owned();
        let mut chain = Vec::new();
        for (i, xy) in points.iter().enumerate().skip(1) {
            let last = i + 1 == points.len();
            let point_name = if last {
                end.to_owned()
            } else {
                let generated = self.point_name(&format!("{name}_{i}"));
                let base = self.positions.get(&previous).copied().unwrap_or(*xy);
                let spec = PointSpec {
                    name: generated.clone(),
                    from: if previous == ORIGIN { None } else { Some(previous.clone()) },
                    rule: RuleTemplate::DeltaXY {
                        dx: ParamValue::Number(xy[0] - base[0]),
                        dy: ParamValue::Number(xy[1] - base[1]),
                    },
                    code: Vec::new(),
                    target: None,
                    elevation_target: None,
                    reverse: false,
                };
                self.positions.insert(generated.clone(), *xy);
                self.points.push(spec);
                generated
            };
            chain.push([previous.clone(), point_name.clone()]);
            previous = point_name;
        }
        self.notes.push(format!(
            "Link '{name}': the curve was imported as {} straight segments.",
            chain.len()
        ));
        self.segments[link] = chain;
    }

    /// The step's lines as an Intersection rule, in the workflow's frame,
    /// with the point the first line goes through (the rule's start).
    /// `None` when a link's line has no segments.
    fn intersection_rule(&self, source: &IntersectionSource) -> Option<(String, RuleTemplate)> {
        let slope = |point: &str, slope: &ParamValue, reverse: bool| IntersectLine::Slope {
            point: point.to_owned(),
            slope: if reverse { negate(slope.clone()) } else { slope.clone() },
        };
        match source {
            IntersectionSource::TwoPointsSlope { first, slope1, reverse1, second, slope2, reverse2 } => Some((
                first.clone(),
                RuleTemplate::Intersection { a: slope(first, slope1, *reverse1), b: slope(second, slope2, *reverse2) },
            )),
            IntersectionSource::LinkPointSlope { link, point, slope: s, reverse } => {
                let segments = self.segments.get(*link)?;
                let (p, q) = (segments.first()?[0].clone(), segments.last()?[1].clone());
                Some((p.clone(), RuleTemplate::Intersection { a: IntersectLine::Points { from: p, to: q }, b: slope(point, s, *reverse) }))
            }
        }
    }

    /// The intersection of the step's lines, in the workflow's frame.
    fn intersection(&self, source: &IntersectionSource) -> Option<[f64; 2]> {
        match source {
            IntersectionSource::TwoPointsSlope { first, slope1, reverse1, second, slope2, reverse2 } => {
                let a = *self.positions.get(first)?;
                let b = *self.positions.get(second)?;
                let m1 = line_grade(slope1, *reverse1, self.params, &self.positions)?;
                let m2 = line_grade(slope2, *reverse2, self.params, &self.positions)?;
                intersect(a, m1, b, m2)
            }
            IntersectionSource::LinkPointSlope { link, point, slope, reverse } => {
                let segments = self.segments.get(*link)?;
                let (p, q) = match segments.as_slice() {
                    [[p, q]] => (p.as_str(), q.as_str()),
                    [] => return None,
                    // A curve's line runs from its first end to its last.
                    _ => (segments.first()?[0].as_str(), segments.last()?[1].as_str()),
                };
                let a = *self.positions.get(p)?;
                let b = *self.positions.get(q)?;
                let at = *self.positions.get(point)?;
                let m = line_grade(slope, *reverse, self.params, &self.positions)?;
                if (b[0] - a[0]).abs() <= 1e-12 {
                    return Some([a[0], at[1] + m * (a[0] - at[0])]);
                }
                intersect(a, (b[1] - a[1]) / (b[0] - a[0]), at, m)
            }
        }
    }

    /// Build the file's points, links and shapes.
    fn finish(&mut self, side: Side) -> (Vec<PointTemplate>, Vec<LinkTemplate>, Vec<ShapeTemplate>) {
        let mirror = side == Side::Left;
        let mut points = Vec::new();
        // Resolution order is not a dependency order: a computed point's
        // start is a name. Order the file so every start comes before its
        // point.
        let mut specs = std::mem::take(&mut self.points);
        let mut placed: HashSet<String> = HashSet::from([ORIGIN.to_owned()]);
        loop {
            let before = specs.len();
            let mut next = Vec::new();
            for spec in specs.drain(..) {
                // An expression reads only points earlier in the file.
                if spec.from.as_deref().is_none_or(|f| placed.contains(f)) && reads(&spec.rule).iter().all(|p| placed.contains(p)) {
                    placed.insert(spec.name.clone());
                    points.push(point_template(spec, mirror));
                } else {
                    next.push(spec);
                }
            }
            if next.is_empty() {
                break;
            }
            if next.len() == before {
                for mut spec in next {
                    if reads(&spec.rule).iter().any(|p| !placed.contains(p)) {
                        self.notes.push(format!(
                            "Point '{}': its expression reads a point that comes after it; it was worked out to a number.",
                            spec.name
                        ));
                        let values = spec
                            .rule
                            .values()
                            .into_iter()
                            .map(|v| match v {
                                ParamValue::Name(text) if !formula::points_read(text).is_empty() => {
                                    ParamValue::Number(formula::value(text, self.params, &self.positions).unwrap_or(0.0))
                                }
                                other => other.clone(),
                            })
                            .collect();
                        if let Some(rule) = spec.rule.with_values(values) {
                            spec.rule = rule;
                        }
                        if spec.from.as_deref().is_none_or(|f| placed.contains(f)) {
                            placed.insert(spec.name.clone());
                            points.push(point_template(spec, mirror));
                            continue;
                        }
                    }
                    self.notes.push(format!(
                        "Point '{}': its start is not in the file; it was placed from the origin.",
                        spec.name
                    ));
                    spec.from = None;
                    placed.insert(spec.name.clone());
                    points.push(point_template(spec, mirror));
                }
                break;
            }
            specs = next;
        }

        for p in &mut points {
            p.auxiliary = self.aux_points.contains(&p.name);
        }
        // A link with an auxiliary point at an end is an auxiliary link
        // (Civil 3D's AutoLink of an aux point makes one).
        let mut links = Vec::new();
        for (k, link) in self.links.iter().enumerate() {
            for [from, to] in &self.segments[k] {
                let auxiliary = self.aux_points.contains(from) || self.aux_points.contains(to);
                links.push(LinkTemplate { rme: Vec::new(), from: from.clone(), to: to.clone(), codes: link.code(), mark: Mark::Always, auxiliary });
            }
        }

        let mut shapes = Vec::new();
        for spec in std::mem::take(&mut self.shape_specs) {
            let mut segments: Vec<[String; 2]> = Vec::new();
            let mut complete = true;
            for id in spec.links {
                let segs = &self.segments[id];
                if segs.is_empty() {
                    complete = false;
                    break;
                }
                segments.extend(segs.iter().cloned());
            }
            if !complete {
                self.notes.push(format!("Shape '{}': one of its links could not be placed; the shape was left out.", spec.name));
                continue;
            }
            match chain(&segments) {
                Some(vertices) if vertices.iter().any(|v| self.aux_points.contains(v)) => self.notes.push(format!(
                    "Shape '{}': it goes through an auxiliary point, which is never output; the shape was left out.",
                    spec.name
                )),
                Some(vertices) if vertices.len() >= 3 => {
                    shapes.push(ShapeTemplate { rme: Vec::new(), name: spec.name, code: spec.code, points: vertices, look: None });
                }
                Some(_) => self.notes.push(format!("Shape '{}': fewer than three points; it was left out.", spec.name)),
                None => self.notes.push(format!("Shape '{}': its links do not form one closed chain; it was left out.", spec.name)),
            }
        }
        (points, links, shapes)
    }
}

/// The file's point from its spec, mirrored into the composer's frame for a
/// left piece.
fn point_template(spec: PointSpec, mirror: bool) -> PointTemplate {
    PointTemplate { rme: Vec::new(),
        name: spec.name,
        codes: spec.code,
        line_by_name: false,
        from: spec.from,
        rule: if mirror { mirrored(&spec.rule) } else { spec.rule },
        reverse: spec.reverse,
        superelevation: false,
        shoulder: false,
        target: spec.target,
        elevation_target: spec.elevation_target,
        mark: Mark::Always,
        auxiliary: false,
    }
}

/// The grade a line through a point runs at, from a slope argument: the
/// composer's percent becomes Civil 3D's grade, and `reverse` flips the
/// line's direction.
fn line_grade(slope: &ParamValue, reverse: bool, params: &Params, positions: &HashMap<String, [f64; 2]>) -> Option<f64> {
    let percent = match slope {
        ParamValue::Number(v) => *v,
        ParamValue::Name(text) => formula::value(text, params, positions)?,
    };
    // A Civil 3D grade g runs dy = -g × dx; the stored percent is -100g,
    // so the line's ordinary slope dy/dx is percent / 100.
    let m = percent / 100.0;
    Some(if reverse { -m } else { m })
}

/// Where a line through `a` with slope `m1` meets a line through `b` with
/// slope `m2`; `None` when they are parallel.
fn intersect(a: [f64; 2], m1: f64, b: [f64; 2], m2: f64) -> Option<[f64; 2]> {
    let d = m1 - m2;
    if d.abs() <= 1e-12 {
        return None;
    }
    let x = (b[1] - a[1] + m1 * a[0] - m2 * b[0]) / d;
    Some([x, a[1] + m1 * (x - a[0])])
}

/// The points a rule's kept expressions read (`P4` of `P4.Y - 0.13`), and
/// the points an Intersection's lines go through.
fn reads(rule: &RuleTemplate) -> Vec<String> {
    let mut found: Vec<String> = rule.points_read().into_iter().filter(|p| *p != ORIGIN).map(str::to_owned).collect();
    for value in rule.values() {
        if let ParamValue::Name(text) = value {
            found.extend(formula::points_read(text).into_iter().map(str::to_owned));
        }
    }
    found
}

/// The displacement a rule gives, with the stored parameter values
/// (`None` for the rules that need the ground).
fn displacement(rule: &RuleTemplate, params: &Params, positions: &HashMap<String, [f64; 2]>) -> Option<[f64; 2]> {
    let value = |v: &ParamValue| -> Option<f64> {
        match v {
            ParamValue::Number(n) => Some(*n),
            ParamValue::Name(text) => formula::value(text, params, positions),
        }
    };
    match rule {
        RuleTemplate::DeltaXY { dx, dy } => Some([value(dx)?, value(dy)?]),
        RuleTemplate::DeltaXSlope { dx, slope } => {
            let dx = value(dx)?;
            Some([dx, dx * value(slope)? / 100.0])
        }
        RuleTemplate::DeltaYSlope { dy, slope } => {
            let dy = value(dy)?;
            let slope = value(slope)?;
            if slope.abs() <= 1e-12 {
                return None;
            }
            Some([dy * 100.0 / slope, dy])
        }
        RuleTemplate::DeltaXOnSurface { .. } | RuleTemplate::SlopeToSurface { .. } => None,
        _ => None,
    }
}

/// The points along a three-point arc, `segments + 1` of them, from `a`
/// through `c` to `b`. A straight run (or three points that do not make a
/// circle) gives just the two ends.
fn arc_points(a: [f64; 2], through: [f64; 2], b: [f64; 2], segments: u32) -> Vec<[f64; 2]> {
    if segments < 2 {
        return vec![a, b];
    }
    let Some((centre, radius, start, sweep, arc)) = arc(a, through, b) else {
        return vec![a, b];
    };
    let mut out = Vec::with_capacity(segments as usize + 1);
    out.push(a);
    for i in 1..segments as usize {
        let angle = start + sweep * i as f64 / segments as f64;
        out.push([centre[0] + radius * angle.cos(), centre[1] + radius * angle.sin()]);
    }
    out.push(b);
    let _ = arc;
    out
}

/// A circle through three points: centre, radius, start angle, the sweep
/// from start to end passing through `through`, and `through`'s angle.
fn arc(a: [f64; 2], through: [f64; 2], b: [f64; 2]) -> Option<([f64; 2], f64, f64, f64, f64)> {
    let (ax, ay) = (a[0], a[1]);
    let (bx, by) = (b[0], b[1]);
    let (cx, cy) = (through[0], through[1]);
    let d = 2.0 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by));
    if d.abs() <= 1e-12 {
        return None;
    }
    let ux = ((ax * ax + ay * ay) * (by - cy)
        + (bx * bx + by * by) * (cy - ay)
        + (cx * cx + cy * cy) * (ay - by))
        / d;
    let uy = ((ax * ax + ay * ay) * (cx - bx)
        + (bx * bx + by * by) * (ax - cx)
        + (cx * cx + cy * cy) * (bx - ax))
        / d;
    let centre = [ux, uy];
    let radius = ((ax - ux).hypot(ay - uy) + (bx - ux).hypot(by - uy) + (cx - ux).hypot(cy - uy)) / 3.0;
    if radius <= 1e-12 {
        return None;
    }
    let start = (ay - uy).atan2(ax - ux);
    let end = (by - uy).atan2(bx - ux);
    let mid = (cy - uy).atan2(cx - ux);
    let tau = std::f64::consts::TAU;
    let mut sweep = (end - start).rem_euclid(tau);
    let to_mid = (mid - start).rem_euclid(tau);
    if to_mid > sweep {
        sweep -= tau;
    }
    Some((centre, radius, start, sweep, mid))
}

/// The vertex chain of a shape's segments, or `None` when they do not form
/// one chain. The links a shape names need not be listed in walking order
/// (Civil 3D writes them as a set), so the next link is whichever unused one
/// touches the current point.
fn chain(segments: &[[String; 2]]) -> Option<Vec<String>> {
    let mut remaining: Vec<&[String; 2]> = segments.iter().collect();
    let mut out = vec![remaining[0][0].clone()];
    let mut current = out[0].clone();
    while let Some(pos) = remaining.iter().position(|s| s[0] == current || s[1] == current) {
        let segment = remaining.remove(pos);
        current = if segment[0] == current { segment[1].clone() } else { segment[0].clone() };
        out.push(current.clone());
    }
    if !remaining.is_empty() {
        return None;
    }
    if out.len() >= 2 && out.first() == out.last() {
        out.pop();
    }
    Some(out)
}

#[cfg(test)]
mod corridor_check;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::zip as build_zip;

    mod formulas;

    fn library() -> PCodeLibrary {
        PCodeLibrary::default()
    }

    /// A workflow around given members and steps. The steps sit side by side
    /// in one FlowStep: the importer reads the activity library in document
    /// order, and a test does not need the real nested FlowStep chain.
    fn workflow(side: &str, members: &str, steps: &str) -> String {
        format!(
            r#"<Activity xmlns="http://schemas.microsoft.com/netfx/2009/xaml/activities"
 xmlns:asa1="clr-namespace:Autodesk.SubassemblyComposer.ActivityLibrary;assembly=Subassembly.ActivityLibrary"
 xmlns:scg="clr-namespace:System.Collections.Generic;assembly=mscorlib"
 xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml"
 xmlns:this="clr-namespace:" this:Subassembly.Side="[new EnumType(0, &quot;{side}&quot;, &quot;Side&quot;)]">
 <x:Members>{members}</x:Members>
 <Flowchart><Flowchart.StartNode><FlowStep>{steps}</FlowStep></Flowchart.StartNode></Flowchart>
</Activity>"#
        )
    }

    fn member(name: &str, ty: &str) -> String {
        format!(r#"<x:Property Name="{name}" Type="{ty}" />"#)
    }

    fn atc(params: &[(&str, &str)]) -> String {
        let body: String = params
            .iter()
            .map(|(name, value)| format!(r#"<{name} DataType="double" TypeInfo="16">{value}</{name}>"#))
            .collect();
        format!(r#"<?xml version="1.0"?><Category><Params>{body}</Params></Category>"#)
    }

    fn pkt(side: &str, members: &str, steps: &str, params: &[(&str, &str)]) -> Vec<u8> {
        let xaml = workflow(side, members, steps);
        let atc = atc(params);
        build_zip(&[("tool.xaml", xaml.as_bytes(), true), ("tool.atc", atc.as_bytes(), true)])
    }

    fn number(key: &str, value: &str) -> String {
        format!(r#"<InArgument x:TypeArguments="x:Double" x:Key="{key}">{value}</InArgument>"#)
    }

    fn codes(property: &str, values: &[&str]) -> String {
        let items: String = values
            .iter()
            .map(|v| format!(r#"<InArgument x:TypeArguments="x:String">{v}</InArgument>"#))
            .collect();
        format!(r#"<asa1:{property}><scg:List>{items}</scg:List></asa1:{property}>"#)
    }

    /// A CreatePoint/CreateAuxPoint activity. `lists` holds the code-list
    /// properties, so an auto link's codes go beside the point's own.
    fn create_point(
        activity: &str,
        number_name: &str,
        from: Option<&str>,
        positioning: &str,
        args: &str,
        lists: &[(String, String)],
    ) -> String {
        let from = from.map(|f| format!(r#"FromPoint="{f}""#)).unwrap_or_default();
        let lists: String = lists.iter().map(|(_, v)| v.as_str()).collect();
        format!(
            r#"<asa1:{activity} PointNumber="{number_name}" DisplayName="{number_name}" Positioning="{positioning}" {from} AutoLink="False">
 <asa1:{activity}.Arguments>{args}</asa1:{activity}.Arguments>{lists}</asa1:{activity}>"#
        )
    }

    fn plain_point(name: &str, from: Option<&str>, dx: &str, dy: &str) -> String {
        create_point(
            "CreatePoint",
            name,
            from,
            "DeltaXAndDeltaY",
            &format!("{}{}", number("DeltaX1", dx), number("DeltaY1", dy)),
            &[],
        )
    }

    fn import(bytes: &[u8]) -> PktImport {
        import_pkt_bytes("hand.pkt", "Hand", bytes, &library()).expect("the hand-written PKT imports")
    }

    fn placed(import: &PktImport) -> Vec<(String, f64, f64)> {
        import.subassembly.resolve().expect("valid").place(None).expect("places").points
    }

    fn at(points: &[(String, f64, f64)], name: &str) -> (f64, f64) {
        let p = points.iter().find(|p| p.0 == name).unwrap_or_else(|| panic!("no point '{name}' in {points:?}"));
        (p.1, p.2)
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    /// Typed input parameters: an enumeration (its values from the `.atc`'s
    /// `<Enum>`, the default picked by number), a Left/Right enumeration as a
    /// Side, a Boolean, an Integer and a String, each with its type; the
    /// Integer and the Boolean read in formulas.
    #[test]
    fn typed_input_parameters_import_with_their_type_and_choices() {
        let members = [
            member("X1", "InArgument(x:Double)"),
            member("CurbType", "InArgument(asw:EnumType)"),
            member("Hand", "InArgument(asw:EnumType)"),
            member("UseCurb", "InArgument(x:Boolean)"),
            member("Lanes", "InArgument(x:Int32)"),
            member("Note", "InArgument(x:String)"),
            member("Empty", "InArgument(asw:EnumType)"),
        ]
        .concat();
        let steps = plain_point("P1", None, "[X1*Lanes+UseCurb]", "0");
        let atc = r#"<?xml version="1.0"?><Category><Params>
            <Side DataType="long" TypeInfo="16">0<Enum><Left DisplayName="Left">1</Left><Right DisplayName="Right">0</Right></Enum></Side>
            <X1 DataType="double" TypeInfo="16">1.5</X1>
            <CurbType DataType="long" TypeInfo="16" DisplayName="Curb type">1<Enum><Mountable DisplayName="Mountable">0</Mountable><Barrier DisplayName="Barrier">1</Barrier><Rolled>2</Rolled></Enum></CurbType>
            <Hand DataType="long" TypeInfo="16">0<Enum><Left DisplayName="Left">1</Left><Right DisplayName="Right">0</Right></Enum></Hand>
            <UseCurb DataType="bool" TypeInfo="16">True</UseCurb>
            <Lanes DataType="long" TypeInfo="16">2</Lanes>
            <Note DataType="string" TypeInfo="16">Rural</Note>
            <Empty DataType="long" TypeInfo="16">0</Empty>
        </Params></Category>"#;
        let xaml = workflow("Right", &members, &steps);
        let bytes = build_zip(&[("tool.xaml", xaml.as_bytes(), true), ("tool.atc", atc.as_bytes(), true)]);
        let import = import(&bytes);
        let s = &import.subassembly;
        let by = |name: &str| s.parameters.iter().find(|p| p.name == name).unwrap_or_else(|| panic!("{name} in {:?}", s.parameters)).clone();
        assert_eq!(by("CurbType"), Parameter::typed("CurbType", ParamType::Choice, "Barrier", vec!["Mountable".into(), "Barrier".into(), "Rolled".into()]));
        assert_eq!(by("Hand"), Parameter::typed("Hand", ParamType::Side, "Right", Vec::new()));
        assert_eq!(by("UseCurb"), Parameter::typed("UseCurb", ParamType::YesNo, true, Vec::new()));
        assert_eq!(by("Lanes"), Parameter::typed("Lanes", ParamType::Integer, 2.0, Vec::new()));
        assert_eq!(by("Note"), Parameter::typed("Note", ParamType::Text, "Rural", Vec::new()));
        assert!(s.parameters.iter().all(|p| p.name != "Empty" && p.name != "Side"), "{:?}", s.parameters);
        assert!(import.report.notes.iter().any(|n| n.contains("Enumeration 'Empty' lists no values")), "{:?}", import.report.notes);
        // 1.5 * 2 + 1, kept as an expression over the typed parameters.
        assert_eq!(at(&placed(&import), "P1_R").0, 4.0);
        // The file writes the types and reads back the same.
        let back: Subassembly = serde_json::from_str(&serde_json::to_string(s).unwrap()).unwrap();
        assert_eq!(&back, s);
    }

    #[test]
    fn a_workflow_imports_its_points_links_shape_codes_and_values() {
        let members = format!("{}{}", member("X1", "InArgument(x:Double)"), member("Y1", "InArgument(x:Double)"));
        let p1 = create_point("CreatePoint", "P1", None, "DeltaXAndDeltaY", &format!("{}{}", number("DeltaX1", "0"), number("DeltaY1", "0")), &[("PointCodes".into(), codes("CreatePoint.PointCodes", &["CL"]))]);
        let p2 = format!(
            r#"<asa1:CreatePoint PointNumber="P2" DisplayName="P2" Positioning="DeltaXAndDeltaY" FromPoint="P1" AutoLink="True" AutoLinkGeometryName="L1">
 <asa1:CreatePoint.Arguments>{}{}</asa1:CreatePoint.Arguments>{}{}</asa1:CreatePoint>"#,
            number("DeltaX1", "[X1]"),
            number("DeltaY1", "0"),
            codes("CreatePoint.PointCodes", &["EOP"]),
            codes("CreatePoint.AutoLinkCodes", &["TOP"])
        );
        let p3 = create_point("CreatePoint", "P3", Some("P2"), "DeltaXAndDeltaY", &format!("{}{}", number("DeltaX1", "0"), number("DeltaY1", "[-Y1]")), &[("PointCodes".into(), codes("CreatePoint.PointCodes", &["EOP"]))]);
        let l2 = format!(r#"<asa1:CreateLink LinkNumber="L2" StartPoint="P2" EndPoint="P3">{}</asa1:CreateLink>"#, codes("CreateLink.LinkCodes", &["DATUM"]));
        let l3 = r#"<asa1:CreateLink LinkNumber="L3" StartPoint="P3" EndPoint="P1"></asa1:CreateLink>"#;
        let shape = format!(
            r#"<asa1:CreateShape ShapeNumber="S1" Links="L1,L2,L3">{}{}</asa1:CreateShape>"#,
            codes("CreateShape.ShapeCodes", &["ACP"]),
            "<asa1:CreateShape.ComponentNames><scg:List><scg:String>L1</scg:String><scg:String>L2</scg:String><scg:String>L3</scg:String></scg:List></asa1:CreateShape.ComponentNames>"
        );
        let steps = format!("{p1}{p2}{p3}{l2}{l3}{shape}");
        let bytes = pkt("Right", &members, &steps, &[("X1", "1"), ("Y1", "0.1")]);
        let import = import(&bytes);
        let s = &import.subassembly;
        assert_eq!(s.name, "Hand");
        assert_eq!(s.side, Side::Right);
        assert_eq!(s.points.len(), 3);
        assert_eq!(s.links.len(), 3, "the auto link and the two explicit links");
        assert_eq!(s.shapes.len(), 1);
        assert_eq!(
            s.parameters,
            vec![
                Parameter::new("X1", ParameterValue::Number(1.0)),
                Parameter::new("Y1", ParameterValue::Number(0.1)),
            ]
        );
        assert_eq!(s.points[0].code(), Some("CL"));
        assert_eq!(s.points[1].rule, RuleTemplate::DeltaXY { dx: ParamValue::Name("X1".into()), dy: ParamValue::Number(0.0) });
        assert_eq!(s.points[2].rule, RuleTemplate::DeltaXY { dx: ParamValue::Number(0.0), dy: ParamValue::Name("-Y1".into()) });
        assert_eq!(s.links[0].code(), Some("TOP"));
        assert_eq!(s.links[1].code(), Some("DATUM"));
        let points = placed(&import);
        assert_eq!(at(&points, "CL"), (0.0, 0.0), "CL is a centreline code: no side suffix");
        assert_eq!(at(&points, "EOP_R"), (1.0, 0.0));
        assert_eq!(at(&points, "EOP_R2"), (1.0, -0.1));
    }

    #[test]
    fn unknown_codes_are_listed_once_per_kind_beside_a_note_for_each_use() {
        let empty = "";
        let p1 = create_point(
            "CreatePoint",
            "P1",
            None,
            "DeltaXAndDeltaY",
            &format!("{}{}", number("DeltaX1", "0"), number("DeltaY1", "0")),
            &[("PointCodes".into(), codes("CreatePoint.PointCodes", &["FOO"]))],
        );
        let p2 = create_point(
            "CreatePoint",
            "P2",
            Some("P1"),
            "DeltaXAndDeltaY",
            &format!("{}{}", number("DeltaX1", "1"), number("DeltaY1", "0")),
            &[("PointCodes".into(), codes("CreatePoint.PointCodes", &["FOO"]))],
        );
        let p3 = create_point(
            "CreatePoint",
            "P3",
            Some("P2"),
            "DeltaXAndDeltaY",
            &format!("{}{}", number("DeltaX1", "1"), number("DeltaY1", "0")),
            &[("PointCodes".into(), codes("CreatePoint.PointCodes", &["EOP"]))],
        );
        let l1 = format!(
            r#"<asa1:CreateLink LinkNumber="L1" StartPoint="P1" EndPoint="P2">{}</asa1:CreateLink>"#,
            codes("CreateLink.LinkCodes", &["BAR"])
        );
        let l2 = format!(
            r#"<asa1:CreateLink LinkNumber="L2" StartPoint="P2" EndPoint="P3">{}</asa1:CreateLink>"#,
            codes("CreateLink.LinkCodes", &["BAR"])
        );
        let l3 = r#"<asa1:CreateLink LinkNumber="L3" StartPoint="P3" EndPoint="P1"></asa1:CreateLink>"#;
        let steps = format!("{p1}{p2}{p3}{l1}{l2}{l3}");
        let bytes = pkt("Right", empty, &steps, &[]);
        let import = import(&bytes);
        assert_eq!(import.report.unknown_point_codes, ["FOO"], "one entry however many points use it");
        assert_eq!(import.report.unknown_link_codes, ["BAR"]);
        assert_eq!(import.report.notes.iter().filter(|note| note.contains("'FOO'")).count(), 2);
        assert_eq!(import.report.notes.iter().filter(|note| note.contains("'BAR'")).count(), 2);
        assert!(!import.report.notes.iter().any(|note| note.contains("'EOP'")), "a known code is not listed");
    }

    #[test]
    fn a_left_piece_is_mirrored_and_placed_as_drawn() {
        let members = format!("{}{}", member("X1", "InArgument(x:Double)"), member("Y1", "InArgument(x:Double)"));
        let steps = plain_point("P2", None, "[-X1]", "[Y1]");
        let bytes = pkt("Left", &members, &steps, &[("X1", "1"), ("Y1", "0.1")]);
        let import = import(&bytes);
        assert_eq!(import.subassembly.side, Side::Left);
        assert_eq!(import.report.source_side, "Left");
        // The file is authored outward-positive...
        assert_eq!(
            import.subassembly.points[0].rule,
            RuleTemplate::DeltaXY { dx: ParamValue::Name("X1".into()), dy: ParamValue::Name("Y1".into()) }
        );
        // ...and the corridor mirrors it back to the drawn, leftward point.
        let points = placed(&import);
        assert_eq!(at(&points, "P2_L"), (-1.0, 0.1));
    }

    #[test]
    fn formulas_become_numbers_and_unreadable_ones_go_to_a_default() {
        let members = member("W", "InArgument(x:Double)");
        let steps = format!(
            "{}{}{}",
            plain_point("P1", None, "0", "0"),
            plain_point("P2", Some("P1"), "[W/2]", "0"),
            plain_point("P3", Some("P2"), "[-(p1.y-p2.y)]", "0"),
        );
        let bytes = pkt("Right", &members, &steps, &[("W", "4")]);
        // Kept as expressions, both formulas stay (see `tests/formulas.rs`).
        let kept = import(&bytes);
        assert_eq!(kept.subassembly.points[1].rule, RuleTemplate::DeltaXY { dx: ParamValue::Name("W/2".into()), dy: ParamValue::Number(0.0) });
        assert_eq!(
            kept.subassembly.points[2].rule,
            RuleTemplate::DeltaXY { dx: ParamValue::Name("-(P1.Y-P2.Y)".into()), dy: ParamValue::Number(0.0) }
        );
        assert_eq!(at(&placed(&kept), "P3_R"), (2.0, 0.0));
        // Worked out, as a file that cannot keep them is.
        let import = import_bytes("hand.pkt", "Hand", &bytes, &library(), false).expect("imports");
        assert_eq!(import.subassembly.points[1].rule, RuleTemplate::DeltaXY { dx: ParamValue::Number(2.0), dy: ParamValue::Number(0.0) });
        assert!(
            import.report.notes.iter().any(|n| n.contains("[W/2]") && n.contains("worked out to 2")),
            "{:?}",
            import.report.notes
        );
        // The point reference cannot be read, so P3 sits on P2 and is flagged.
        assert_eq!(import.subassembly.points[2].rule, RuleTemplate::DeltaXY { dx: ParamValue::Number(0.0), dy: ParamValue::Number(0.0) });
        assert!(
            import.report.notes.iter().any(|n| n.contains("p1") && n.contains("could not be read")),
            "{:?}",
            import.report.notes
        );
        let points = placed(&import);
        assert_eq!(at(&points, "P3_R"), (2.0, 0.0));
    }

    #[test]
    fn a_slope_parameter_is_kept_named_in_the_composers_percent() {
        let members = format!("{}{}", member("DISTI", "InArgument(x:Double)"), member("PEND", "InArgument(asw:Grade)"));
        let steps = create_point(
            "CreatePoint",
            "P2",
            None,
            "SlopeAndDeltaX",
            &format!("{}{}", number("Slope2", "[-PEND]"), number("DeltaX2", "[DISTI]")),
            &[],
        );
        let bytes = pkt("Right", &members, &steps, &[("DISTI", "-3"), ("PEND", "0.02")]);
        let import = import(&bytes);
        assert_eq!(import.subassembly.parameters[1], Parameter::new("PEND", ParameterValue::Number(-2.0)));
        assert_eq!(
            import.subassembly.points[0].rule,
            RuleTemplate::DeltaXSlope { dx: ParamValue::Name("DISTI".into()), slope: ParamValue::Name("-PEND".into()) }
        );
        let points = placed(&import);
        assert!(close(at(&points, "P2_R").0, -3.0) && close(at(&points, "P2_R").1, -0.06), "{points:?}");
        assert!(
            import.report.notes.iter().any(|n| n.contains("'PEND' is a slope") && n.contains("-2")),
            "{:?}",
            import.report.notes
        );
    }

    fn surface_arg(key: &str, name: &str) -> String {
        format!(r#"<InArgument x:TypeArguments="asw:SurfaceTarget" x:Key="{key}">[{name}]</InArgument>"#)
    }

    /// A cut/fill decision's workflow: P1, the ground aux AP1, then a
    /// decision whose true branch is P2 (fill) and false is P3 (cut). The
    /// extra `tail` steps come after the decision.
    fn cut_fill_workflow(tail: &str) -> (String, String) {
        let members = format!(
            "{}{}{}",
            member("Cut", "InArgument(asw:Grade)"),
            member("Fill", "InArgument(asw:Grade)"),
            member("EG", "InArgument(asw:SurfaceTarget)")
        );
        let p1 = plain_point("P1", None, "0", "0");
        let aux = create_point(
            "CreateAuxPoint",
            "AP1",
            Some("P1"),
            "DeltaXOnSurface",
            &format!("{}{}", number("DeltaX4", "0"), surface_arg("SurfaceTarget4", "EG")),
            &[],
        );
        let branch = |name: &str, slope: &str, link: &str| {
            format!(
                r#"<asa1:CreatePoint PointNumber="{name}" DisplayName="{name}&amp;{link}" Positioning="SlopeToSurface" FromPoint="P1" AutoLink="True" AutoLinkGeometryName="{link}">
 <asa1:CreatePoint.Arguments>{}{}{}</asa1:CreatePoint.Arguments></asa1:CreatePoint>"#,
                number("Slope3", slope),
                number("ReverseSlopeDirection3", "False"),
                surface_arg("SurfaceTarget3", "EG")
            )
        };
        let decision = format!(
            r#"<FlowDecision Condition="[P1.Y&gt;AP1.Y]"><FlowDecision.True><FlowStep>{}</FlowStep></FlowDecision.True>
 <FlowDecision.False><FlowStep>{}</FlowStep></FlowDecision.False></FlowDecision>"#,
            branch("P2", "[-Fill]", "L1"),
            branch("P3", "[Cut]", "L2")
        );
        (members, format!("{p1}{aux}{decision}{tail}"))
    }

    #[test]
    fn a_cut_fill_pair_imports_as_one_slope_to_surface_point() {
        let (members, steps) = cut_fill_workflow("");
        let bytes = pkt("Right", &members, &steps, &[("Cut", "0.02"), ("Fill", "0.03")]);
        let import = import(&bytes);
        let names: Vec<&str> = import.subassembly.points.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["P1", "AP1", "P2"], "the cut point is gone; the ground aux stays");
        let aux: Vec<bool> = import.subassembly.points.iter().map(|p| p.auxiliary).collect();
        assert_eq!(aux, [false, true, false], "the ground aux is an auxiliary point");
        let ap1 = &import.subassembly.points[1];
        assert_eq!((ap1.from.as_deref(), ap1.target.as_deref()), (Some("P1"), Some("EG")));
        assert_eq!(ap1.rule, RuleTemplate::DeltaXOnSurface { dx: ParamValue::Number(0.0) });
        let merged = &import.subassembly.points[2];
        assert_eq!(merged.from.as_deref(), Some("P1"));
        assert_eq!(merged.target.as_deref(), Some("EG"));
        assert_eq!(
            merged.rule,
            RuleTemplate::SlopeToSurface { cut: ParamValue::Name("Cut".into()), fill: ParamValue::Name("-Fill".into()) },
            "the fill keeps the PKT label's sign; the cut comes from the other branch"
        );
        assert!(
            import.report.notes.iter().any(|n| {
                n.contains("Decision '[P1.Y>AP1.Y]'")
                    && n.contains("cut point 'P3'")
                    && n.contains("fill point 'P2'")
                    && n.contains("one SlopeToSurface point 'P2'")
            }),
            "{:?}",
            import.report.notes
        );
        assert!(
            import.report.notes.iter().any(|n| n.contains("aux point 'AP1'") && n.contains("imported as an auxiliary point")),
            "{:?}",
            import.report.notes
        );
        assert!(!import.report.notes.iter().any(|n| n.contains("was not run")), "{:?}", import.report.notes);
        // On ground, AP1 sits under P1 and is never output; P2 daylights as before.
        let ground = |_: f64| Some(-1.0);
        let asm = import.subassembly.resolve_with(&library()).unwrap();
        let points = asm.place(Some(&ground)).unwrap().points;
        let names: Vec<&str> = points.iter().map(|p| p.0.as_str()).collect();
        assert!(names.iter().all(|n| !n.starts_with("AP1")), "{names:?}");
        assert!(names.iter().any(|n| n.starts_with("P2")), "{names:?}");
    }

    #[test]
    fn create_aux_point_imports_as_an_auxiliary_point_with_auxiliary_links() {
        let p1 = plain_point("P1", None, "1", "0");
        let ap1 = create_point(
            "CreateAuxPoint",
            "AP1",
            Some("P1"),
            "DeltaXAndDeltaY",
            &format!("{}{}", number("DeltaX1", "2"), number("DeltaY1", "0.5")),
            &[],
        );
        let p2 = plain_point("P2", Some("AP1"), "1", "0");
        let l1 = r#"<asa1:CreateLink LinkNumber="L1" StartPoint="P1" EndPoint="AP1"></asa1:CreateLink>"#;
        let l2 = r#"<asa1:CreateLink LinkNumber="L2" StartPoint="AP1" EndPoint="P2"></asa1:CreateLink>"#;
        let l3 = r#"<asa1:CreateLink LinkNumber="L3" StartPoint="P1" EndPoint="P2"></asa1:CreateLink>"#;
        let bytes = pkt("Right", "", &format!("{p1}{ap1}{p2}{l1}{l2}{l3}"), &[]);
        let import = import(&bytes);
        let s = &import.subassembly;
        let aux: Vec<bool> = s.points.iter().map(|p| p.auxiliary).collect();
        assert_eq!(aux, [false, true, false]);
        let aux_links: Vec<bool> = s.links.iter().map(|l| l.auxiliary).collect();
        assert_eq!(aux_links, [true, true, false], "a link at AP1 is auxiliary");
        // Positions as before: the flag moves nothing.
        let bones = s.bones().unwrap();
        assert_eq!(bones.get("AP1"), Some((3.0, 0.5)));
        assert_eq!(bones.get("P2"), Some((4.0, 0.5)));
        // The corridor places P2 from AP1 but never outputs AP1.
        let points = placed(&import);
        assert!(points.iter().all(|p| !p.0.starts_with("AP1")), "{points:?}");
        assert_eq!(at(&points, "P2_R"), (4.0, 0.5));
    }

    #[test]
    fn an_aux_point_read_by_another_point_is_kept() {
        let (members, steps) = cut_fill_workflow(&plain_point("P4", Some("AP1"), "1", "0"));
        let bytes = pkt("Right", &members, &steps, &[("Cut", "0.02"), ("Fill", "0.03")]);
        let import = import(&bytes);
        let names: Vec<&str> = import.subassembly.points.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["P1", "AP1", "P2", "P4"], "P4 starts from AP1, so AP1 stays");
        assert!(
            !import.report.notes.iter().any(|n| n.contains("aux point 'AP1'")),
            "{:?}",
            import.report.notes
        );
        assert_eq!(
            import.subassembly.points[2].rule,
            RuleTemplate::SlopeToSurface { cut: ParamValue::Name("Cut".into()), fill: ParamValue::Name("-Fill".into()) }
        );
    }

    #[test]
    fn a_pair_whose_cut_point_is_read_keeps_both_branches() {
        let (members, steps) = cut_fill_workflow(&plain_point("P4", Some("P3"), "1", "0"));
        let bytes = pkt("Right", &members, &steps, &[("Cut", "0.02"), ("Fill", "0.03")]);
        let import = import(&bytes);
        let names: Vec<&str> = import.subassembly.points.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["P1", "AP1", "P2", "P3", "P4"], "P4 reads P3, so the decision is not merged");
        // Not one SlopeToSurface point, so the decision itself is run: each
        // branch's point is placed only where the decision goes its way.
        let logic = import.subassembly.logic().unwrap().expect("the decision is kept as conditions");
        let when: Vec<(&str, &str)> = logic.when.iter().map(|e| (e.point.as_str(), e.condition.as_str())).collect();
        assert_eq!(when, vec![("P2", "P1.Y > AP1.Y"), ("P3", "not (P1.Y > AP1.Y)")]);
        assert_eq!(import.subassembly.version, crate::subassembly::LOGIC_VERSION);
        assert!(import.report.notes.iter().any(|n| n.contains("is run at every section")), "{:?}", import.report.notes);
        assert!(!import.report.notes.iter().any(|n| n.contains("was not run")), "{:?}", import.report.notes);
    }

    // --- decisions as placement conditions (night job 5) -------------------

    fn decision(condition: &str, yes: &str, no: &str) -> String {
        format!(
            r#"<FlowDecision Condition="[{condition}]"><FlowDecision.True>{yes}</FlowDecision.True><FlowDecision.False>{no}</FlowDecision.False></FlowDecision>"#
        )
    }

    fn step(body: &str) -> String {
        format!("<FlowStep>{body}</FlowStep>")
    }

    fn link(name: &str, from: &str, to: &str) -> String {
        format!(r#"<asa1:CreateLink LinkNumber="{name}" DisplayName="{name}" StartPoint="{from}" EndPoint="{to}" />"#)
    }

    fn ground_aux(name: &str, from: Option<&str>) -> String {
        create_point(
            "CreateAuxPoint",
            name,
            from,
            "DeltaXOnSurface",
            &format!("{}{}", number("DeltaX4", "0"), surface_arg("SurfaceTarget4", "EG")),
            &[],
        )
    }

    fn conditions(import: &PktImport) -> Vec<(String, String)> {
        import.subassembly.logic().unwrap().map(|l| l.when.into_iter().map(|e| (e.point, e.condition)).collect()).unwrap_or_default()
    }

    fn owned(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect()
    }

    /// The points a section places (auxiliary ones are never output) and
    /// its links by point name.
    fn section(import: &PktImport, ground: Option<&dyn Fn(f64) -> Option<f64>>, targets: &HashMap<String, f64>) -> (Vec<String>, Vec<(String, String)>) {
        let placed = import.subassembly.resolve().expect("the piece resolves").place_targeted(ground, targets, &HashMap::new()).expect("the section places");
        // A placed point carries its side: `P2_R`. The file names are compared.
        let bare = |n: &str| n.strip_suffix("_R").unwrap_or(n).to_owned();
        let names: Vec<String> = placed.points.iter().map(|p| bare(&p.0)).filter(|n| n != ORIGIN).collect();
        let links = placed.links.iter().map(|(a, b)| (bare(&placed.points[*a].0), bare(&placed.points[*b].0))).collect();
        (names, links)
    }

    /// RPD005's shape: two ground aux points compared, and two alternative
    /// points with a link each. Import writes the conditions; the corridor
    /// then picks the branch section by section, from that section's ground.
    #[test]
    fn a_decision_is_imported_as_conditions_and_the_corridor_picks_the_branch_per_section() {
        let members = member("EG", "InArgument(asw:SurfaceTarget)");
        let steps = format!(
            "{}{}{}{}{}",
            plain_point("P1", None, "0", "0"),
            plain_point("P2", Some("P1"), "3", "0"),
            ground_aux("AP1", Some("P1")),
            ground_aux("AP2", Some("P2")),
            decision(
                "AP1.Y&lt;AP2.Y",
                &step(&format!("{}{}", plain_point("P3", Some("P2"), "1", "1"), link("L1", "P2", "P3"))),
                &step(&format!("{}{}", plain_point("P4", Some("P2"), "1", "-1"), link("L2", "P2", "P4"))),
            )
        );
        let import = import(&pkt("Right", &members, &steps, &[]));
        assert_eq!(conditions(&import), owned(&[("P3", "AP1.Y < AP2.Y"), ("P4", "not (AP1.Y < AP2.Y)")]));
        assert_eq!(import.subassembly.version, crate::subassembly::LOGIC_VERSION, "a file with conditions is version 3");
        assert!(
            import.report.notes.iter().any(|n| n.starts_with("Decision '[AP1.Y<AP2.Y]' is run at every section as the placement condition 'AP1.Y < AP2.Y': it decides 'P3', 'P4'")),
            "{:?}",
            import.report.notes
        );
        // The composer's bones still show every point: nothing is hidden there.
        let bones = import.subassembly.bones().unwrap();
        assert!(bones.points.iter().any(|p| p.0 == "P3") && bones.points.iter().any(|p| p.0 == "P4"), "{:?}", bones.points);
        // Station 1: the ground rises outwards, so AP1 is below AP2: the True branch.
        let rising = |x: f64| Some(0.1 * x);
        let (names, links) = section(&import, Some(&rising), &HashMap::new());
        assert_eq!(names, ["P1", "P2", "P3"], "aux points are never output; P4 is left out");
        assert_eq!(links, owned(&[("P2", "P3")]), "P4's link goes with it");
        // Station 2: the ground falls outwards: the False branch.
        let falling = |x: f64| Some(-0.1 * x);
        let (names, links) = section(&import, Some(&falling), &HashMap::new());
        assert_eq!(names, ["P1", "P2", "P4"]);
        assert_eq!(links, owned(&[("P2", "P4")]));
        // Level ground: `<` is false on equal heights, as in the workflow.
        let level = |_: f64| Some(-0.5);
        assert_eq!(section(&import, Some(&level), &HashMap::new()).0, ["P1", "P2", "P4"]);
        // No ground: the aux points cannot be placed, so neither answer is
        // known and neither branch is placed.
        assert_eq!(section(&import, None, &HashMap::new()).0, ["P1", "P2"]);
        // The file round-trips with its block.
        let text = serde_json::to_string(&import.subassembly).unwrap();
        assert!(text.contains(r#""version":3"#) && text.contains(r#""logic":{"version":1,"when":["#), "{text}");
        let back: Subassembly = serde_json::from_str(&text).unwrap();
        assert_eq!(back, import.subassembly);
    }

    /// The same piece in a corridor built over an alignment: every station
    /// gets the branch its own ground picks, in one build.
    #[test]
    fn a_built_corridor_picks_the_branch_at_each_station() {
        use crate::alignment::build::{from_pis, Pi};
        use crate::alignment::data::AlignmentData;
        use crate::alignment::Alignment;
        use crate::corridor::{build, CorridorData, Targets};
        use crate::profile::{ProfileData, Pvi, Source};
        use crate::section::SampleLine;
        use crate::Point;

        let members = member("EG", "InArgument(asw:SurfaceTarget)");
        let steps = format!(
            "{}{}{}{}{}",
            plain_point("P1", None, "0", "0"),
            plain_point("P2", Some("P1"), "3", "0"),
            ground_aux("AP1", Some("P1")),
            ground_aux("AP2", Some("P2")),
            decision(
                "AP1.Y&lt;AP2.Y",
                &step(&plain_point("P3", Some("P2"), "1", "1")),
                &step(&plain_point("P4", Some("P2"), "1", "-1")),
            )
        );
        let import = import(&pkt("Right", &members, &steps, &[]));
        let assembly = import.subassembly.resolve().unwrap();

        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)];
        let alignment =
            Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let profile = ProfileData {
            name: "FG".into(),
            alignment: "A".into(),
            desc: None,
            source: Source::Layout,
            pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 100.0)],
            gaps: vec![],
            offset_of: None,
            superimposed_of: None,
        }
        .profile()
        .unwrap();
        let data = CorridorData {
            name: "C".into(),
            alignment: "A".into(),
            profile: "FG".into(),
            assembly: assembly.name.clone(),
            surface: None,
            start: None,
            end: None,
            frequency: 25.0,
            targets: vec![],
            elevation_targets: vec![],
            regions: vec![],
            slots: Default::default(),
            curve_frequency: None,
        };
        // The ground rises to the right before station 50 and falls after it.
        let ground = |line: &SampleLine| {
            let slope = if line.station < 50.0 { 0.1 } else { -0.1 };
            vec![vec![(-50.0, 99.0 - 50.0 * slope), (50.0, 99.0 + 50.0 * slope)]]
        };
        let sections = build(&alignment, &profile, std::slice::from_ref(&assembly), &data, Some(&ground), &Targets::default()).unwrap();
        let picked: Vec<(f64, bool, bool)> =
            sections.iter().map(|s| (s.station, s.placed.get("P3_R").is_some(), s.placed.get("P4_R").is_some())).collect();
        assert_eq!(
            picked,
            [(0.0, true, false), (25.0, true, false), (50.0, false, true), (75.0, false, true), (100.0, false, true)],
            "one branch per section, by that section's ground"
        );
        // With no ground at all neither branch can be told, so neither is placed.
        let bare = build(&alignment, &profile, std::slice::from_ref(&assembly), &data, None, &Targets::default()).unwrap();
        assert!(bare.iter().all(|s| s.placed.get("P2_R").is_some() && s.placed.get("P3_R").is_none() && s.placed.get("P4_R").is_none()));
    }

    /// MultipleBench_Depth's shape: a depth guard with `Math.Abs` and a
    /// parameter, nested under a cut-or-fill question, the second chain
    /// reusing the first one's point names.
    #[test]
    fn nested_guards_join_with_and_and_read_their_own_chain() {
        let members = format!("{}{}", member("MaxCut", "InArgument(x:Double)"), member("EG", "InArgument(asw:SurfaceTarget)"));
        // One chain: a daylight (P5) when the guard holds, else a bench (P2,
        // P3) and a further point (P6) decided by the bench's own height.
        let chain = |guard: &str, dy: &str| {
            let bench = format!(
                "{}{}{}",
                plain_point("P2", Some("P1"), "2", dy),
                plain_point("P3", Some("P2"), "1", "0"),
                decision("Math.Abs(P3.Y)&lt;MaxCut", &step(&plain_point("P6", Some("P3"), "1", "0")), "")
            );
            decision(guard, &step(&plain_point("P5", Some("P1"), "1", "0")), &step(&bench))
        };
        let steps = format!(
            "{}{}{}",
            ground_aux("AP1", None),
            plain_point("P1", None, "0", "0"),
            decision("AP1.Y&gt;P1.Y", &chain("Math.ABS(AP1.Y)&lt;MaxCut+Math.ABS(P1.Y)", "1"), &chain("Math.Abs(AP1.Y)&lt;(MaxCut)", "-3"))
        );
        let import = import(&pkt("Right", &members, &steps, &[("MaxCut", "2")]));
        let cut = "abs(AP1.Y - Origin.Y) < MaxCut+abs(P1.Y - Origin.Y)";
        let fill = "abs(AP1.Y - Origin.Y) < (MaxCut)";
        assert_eq!(
            conditions(&import),
            owned(&[
                ("P5", &format!("AP1.Y > P1.Y and {cut}")),
                ("P2", &format!("AP1.Y > P1.Y and not ({cut})")),
                // P3 starts from P2 and needs no condition of its own; P6
                // only needs the decision its start has not already asked.
                ("P6", "abs(P3.Y - Origin.Y) < MaxCut"),
                ("P5_2", &format!("not (AP1.Y > P1.Y) and {fill}")),
                ("P2_2", &format!("not (AP1.Y > P1.Y) and not ({fill})")),
                // The second chain's guard reads its own chain's P3.
                ("P6_2", "abs(P3_2.Y - Origin.Y) < MaxCut"),
            ])
        );
        // Ground 1 m above the origin: a cut shallower than MaxCut.
        let shallow = |_: f64| Some(1.0);
        assert_eq!(section(&import, Some(&shallow), &HashMap::new()).0, ["P1", "P5"]);
        // Ground 3 m above: deeper than MaxCut, so the bench chain; the
        // bench is 1 m up, under MaxCut, so P6 too.
        let deep = |_: f64| Some(3.0);
        assert_eq!(section(&import, Some(&deep), &HashMap::new()).0, ["P1", "P2", "P3", "P6"]);
        // Ground below the origin: the fill chain's first choice.
        let fill_ground = |_: f64| Some(-1.0);
        assert_eq!(section(&import, Some(&fill_ground), &HashMap::new()).0, ["P1", "P5_2"]);
        // Deep fill: the fill bench, 3 m down, which is not under MaxCut:
        // its P6 is left out.
        let deep_fill = |_: f64| Some(-4.0);
        assert_eq!(section(&import, Some(&deep_fill), &HashMap::new()).0, ["P1", "P2_2", "P3_2"]);
    }

    /// R7's shape: an optional extra when an offset target is left of the
    /// baseline, and a second decision whose True branch jumps to the same
    /// step: "offset < 0 or the side is left".
    #[test]
    fn a_jump_to_a_step_joins_its_decisions_with_or() {
        let members = member("EDGE", "InArgument(asw:OffsetTarget)");
        let p2 = create_point(
            "CreatePoint",
            "P2",
            Some("P1"),
            "SlopeAndDeltaX",
            &format!(
                r#"{}{}<InArgument x:TypeArguments="asw:OffsetTarget" x:Key="OffsetTarget2">[EDGE]</InArgument>"#,
                number("Slope2", "0"),
                number("DeltaX2", "2")
            ),
            &[],
        );
        let extra = format!(
            r#"<FlowStep x:Name="__ReferenceID0">{}{}</FlowStep>"#,
            plain_point("P3", Some("P1"), "1", "-1"),
            link("L1", "P1", "P3")
        );
        let jump = r#"<FlowDecision Condition="[side=left]" True="{x:Reference __ReferenceID0}" />"#;
        let steps = format!("{}{p2}{}", plain_point("P1", None, "0", "0"), decision("EDGE.OFFSET&lt;0", &extra, jump));
        let import = import(&pkt("Right", &members, &steps, &[]));
        assert_eq!(import.subassembly.points[1].target.as_deref(), Some("EDGE"), "{:?}", import.report.notes);
        assert_eq!(conditions(&import), owned(&[("P3", "side == left or EDGE.OFFSET < 0")]));
        let notes = &import.report.notes;
        assert_eq!(notes.iter().filter(|n| n.contains("is run at every section")).count(), 2, "{notes:?}");
        // The target right of the baseline, on a right piece: no extra.
        let right = HashMap::from([("P2_R".to_owned(), 2.5)]);
        let (names, links) = section(&import, None, &right);
        assert_eq!(names, ["P1", "P2"]);
        assert!(links.is_empty(), "{links:?}");
        // The target left of the baseline: the extra and its link.
        let left = HashMap::from([("P2_R".to_owned(), -0.5)]);
        let (names, links) = section(&import, None, &left);
        assert_eq!(names, ["P1", "P2", "P3"]);
        assert_eq!(links, owned(&[("P1", "P3")]));
        // No target bound: the offset cannot be read, so the extra is left out.
        assert_eq!(section(&import, None, &HashMap::new()).0, ["P1", "P2"]);
        // The same piece on the left: the side alone places the extra.
        let mut mirrored = import.subassembly.clone();
        mirrored.side = Side::Left;
        let placed = mirrored.resolve().unwrap().place_targeted(None, &HashMap::from([("P2_L".to_owned(), -2.5)]), &HashMap::new()).unwrap();
        assert!(placed.get("P3_L").is_some(), "{:?}", placed.points);
        // Night hunt 6: on the left with a target right of the baseline, and
        // with no target bound at all, the side still places it (Civil 3D
        // reaches the step through `side=left` either way). The side is
        // written first, so the unread offset cannot fail the condition.
        for targets in [HashMap::from([("P2_L".to_owned(), 2.5)]), HashMap::new()] {
            let placed = mirrored.resolve().unwrap().place_targeted(None, &targets, &HashMap::new()).unwrap();
            assert!(placed.get("P3_L").is_some(), "{targets:?}: {:?}", placed.points);
        }
    }

    /// What cannot be a condition keeps the fallback, with its reason: a
    /// surface distance outside a cut/fill pair, a loop, and a link made on
    /// one branch between points placed either way.
    #[test]
    fn decisions_that_cannot_be_conditions_import_both_branches_with_the_reason() {
        let both = |import: &PktImport, condition: &str, why: &str| {
            assert!(conditions(import).is_empty(), "{:?}", conditions(import));
            assert_eq!(import.subassembly.version, VERSION, "no condition: the file stays version 2");
            let note = format!("Decision '[{condition}]' was not run; the points on both branches were imported. Why: ");
            let found = import.report.notes.iter().find(|n| n.starts_with(&note)).unwrap_or_else(|| panic!("{:?}", import.report.notes));
            assert!(found.contains(why), "{found}");
        };
        let branches = |condition: &str| {
            decision(condition, &step(&plain_point("P2", Some("P1"), "1", "1")), &step(&plain_point("P3", Some("P1"), "1", "-1")))
        };
        let members = member("EG", "InArgument(asw:SurfaceTarget)");
        // A surface distance.
        let steps = format!("{}{}", plain_point("P1", None, "0", "0"), branches("P1.DISTANCETOSURFACE(EG)&gt;0"));
        let import_a = import(&pkt("Right", &members, &steps, &[]));
        both(&import_a, "P1.DISTANCETOSURFACE(EG)>0", "distance to a surface");
        let names: Vec<&str> = import_a.subassembly.points.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["P1", "P2", "P3"]);
        // A point's X, a target with no offset to read, a name nobody declared.
        for (condition, shown, why) in [
            ("P1.X&gt;0", "P1.X>0", "'P1.X', which a condition cannot read"),
            ("EG.Elevation&gt;0", "EG.Elevation>0", "the target value 'EG.Elevation'"),
            ("Depth&gt;0", "Depth>0", "'Depth', which is not a parameter or a point"),
        ] {
            let steps = format!("{}{}", plain_point("P1", None, "0", "0"), branches(condition));
            both(&import(&pkt("Right", &members, &steps, &[])), shown, why);
        }
        // A loop: the False branch goes back to the step the decision follows.
        let steps = format!(
            r#"<FlowStep x:Name="__ReferenceID0">{}<FlowStep.Next>{}</FlowStep.Next></FlowStep>"#,
            plain_point("P1", None, "0", "0"),
            decision("P1.Y&gt;0", &step(&plain_point("P2", Some("P1"), "1", "1")), "<x:Reference>__ReferenceID0</x:Reference>")
        );
        both(&import(&pkt("Right", "", &steps, &[])), "P1.Y>0", "loops");
        // A link on one branch between two points that are always placed.
        let steps = format!(
            "{}{}{}",
            plain_point("P1", None, "0", "0"),
            plain_point("P2", Some("P1"), "1", "0"),
            decision("P2.Y&gt;P1.Y", &step(&link("L1", "P1", "P2")), "")
        );
        both(&import(&pkt("Right", "", &steps, &[])), "P2.Y>P1.Y", "link 'L1' is made on one branch only");
    }

    /// A file with no decision is what it was before conditions existed:
    /// version 2, no logic block, the same JSON keys.
    #[test]
    fn a_pkt_without_decisions_imports_as_before() {
        let steps = format!("{}{}", plain_point("P1", None, "0", "0"), plain_point("P2", Some("P1"), "3", "-0.06"));
        let import = import(&pkt("Right", "", &steps, &[]));
        assert_eq!(import.subassembly.version, VERSION);
        assert_eq!(import.subassembly.logic, None);
        assert!(!import.report.notes.iter().any(|n| n.contains("Decision")), "{:?}", import.report.notes);
        let (names, _) = section(&import, None, &HashMap::new());
        assert_eq!(names, ["P1", "P2"]);
    }

    /// The corpus's 18 cut/fill pairs: Side_Slope_Left is the smallest, and
    /// the totals are counted over every file in the archive.
    #[test]
    fn the_real_cut_fill_pairs_merge_and_ground_auxes_are_kept_as_auxiliary() {
        let Some(path) = archive() else { return };
        let bytes = std::fs::read(&path).expect("the archive reads");
        let zip = zip::Zip::new(&bytes).expect("the archive is a ZIP");
        let mut merged = 0;
        let mut ground_aux = 0;
        for name in zip.names().filter(|n| n.to_lowercase().ends_with(".pkt")).map(str::to_owned) {
            let pkt = zip.read(&name).unwrap_or_else(|e| panic!("{name}: {e}"));
            let import = import_pkt_bytes(&name, "Piece", &pkt, &library())
                .unwrap_or_else(|e| panic!("{name} was refused: {e}"));
            merged += import.report.notes.iter().filter(|n| n.contains("one SlopeToSurface point")).count();
            ground_aux += import.report.notes.iter().filter(|n| n.contains("only asked the ground question")).count();
            if name.ends_with("Side_Slope_Left.pkt") {
                let names: Vec<&str> = import.subassembly.points.iter().map(|p| p.name.as_str()).collect();
                assert_eq!(names, vec!["P1", "AP1", "P2"]);
                assert!(import.subassembly.points[1].auxiliary, "the ground aux is kept as an auxiliary point");
                assert_eq!(
                    import.subassembly.points[2].rule,
                    RuleTemplate::SlopeToSurface {
                        cut: ParamValue::Name("S_Slope".into()),
                        fill: ParamValue::Name("-S_Slope".into()),
                    },
                    "the fill keeps the file's `-s_SLOPE`, canonicalised as declared"
                );
            }
        }
        assert_eq!(merged, 18, "the corpus's 18 cut/fill pairs");
        assert_eq!(ground_aux, 17, "one ground aux per pair except CUTFILL's surface question");
    }

    #[test]
    fn decisions_import_both_branches_and_are_listed() {
        let branch = |name: &str| plain_point(name, None, "1", "0");
        let decision = format!(
            r#"<asa1:CreatePoint PointNumber="P1" DisplayName="P1" Positioning="DeltaXAndDeltaY"><asa1:CreatePoint.Arguments>{}{}</asa1:CreatePoint.Arguments>
 <FlowDecision Condition="[P1.Y&gt;0]"><FlowDecision.True><FlowStep>{}</FlowStep></FlowDecision.True>
 <FlowDecision.False><FlowStep>{}</FlowStep></FlowDecision.False></FlowDecision></asa1:CreatePoint>"#,
            number("DeltaX1", "0"),
            number("DeltaY1", "0"),
            branch("P2"),
            branch("P2")
        );
        let bytes = pkt("Right", "", &decision, &[]);
        let import = import(&bytes);
        let names: Vec<&str> = import.subassembly.points.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["P1", "P2", "P2_2"], "both branches' points are in the file");
        // The decision is listed, and run: each branch's point has it as its
        // condition (a height against a number is measured from the origin,
        // as Civil 3D's `.Y` is).
        assert!(
            import.report.notes.iter().any(|n| n.starts_with("Decision '[P1.Y>0]' is run at every section as the placement condition '(P1.Y - Origin.Y) > 0'")),
            "{:?}",
            import.report.notes
        );
        assert_eq!(conditions(&import), owned(&[("P2", "(P1.Y - Origin.Y) > 0"), ("P2_2", "not ((P1.Y - Origin.Y) > 0)")]));
    }

    #[test]
    fn a_curve_becomes_straight_segments_through_generated_points() {
        let curve = r#"<asa1:CreateCurve LinkNumber="C1" StartPoint="P1" EndPoint="P2" NoIncrements="4" CreationType="Arc3Points">
 <asa1:CreateCurve.Arguments><InArgument x:TypeArguments="x:String" x:Key="ArcPoint2">P3</InArgument></asa1:CreateCurve.Arguments>
 </asa1:CreateCurve>"#;
        let steps = format!("{}{}{}{}", plain_point("P1", None, "0", "0"), plain_point("P2", None, "2", "0"), plain_point("P3", None, "1", "1"), curve);
        let bytes = pkt("Right", "", &steps, &[]);
        let import = import(&bytes);
        assert_eq!(import.subassembly.points.len(), 6, "P1, P2, P3 and three points along the curve");
        assert_eq!(import.subassembly.links.len(), 4, "four straight segments");
        assert!(import.report.notes.iter().any(|n| n.contains("'C1'") && n.contains("4 straight segments")), "{:?}", import.report.notes);
        let points = placed(&import);
        // The arc through (0,0), (1,1), (2,0) is the circle at (1,0) with
        // radius 1; four segments put points at 135, 90 and 45 degrees.
        let mid = at(&points, "C1_2_R");
        assert!(close(mid.0, 1.0) && close(mid.1, 1.0), "{points:?}");
    }

    #[test]
    fn a_link_intersection_gets_a_computed_position() {
        let intersection = r#"<asa1:LinkIntersection PointNumber="P3" DisplayName="P3" CreationType="IntersectionTwoPointsSlope">
 <asa1:LinkIntersection.Arguments>
  <InArgument x:TypeArguments="x:String" x:Key="IntersectionTwoPointsSlope_Point1">P1</InArgument>
  <InArgument x:TypeArguments="x:Double" x:Key="IntersectionTwoPointsSlope_Slope1">0.1</InArgument>
  <InArgument x:TypeArguments="x:Boolean" x:Key="IntersectionTwoPointsSlope_ReverseSlope1">False</InArgument>
  <InArgument x:TypeArguments="x:String" x:Key="IntersectionTwoPointsSlope_Point2">P2</InArgument>
  <InArgument x:TypeArguments="x:Double" x:Key="IntersectionTwoPointsSlope_Slope2">0.1</InArgument>
  <InArgument x:TypeArguments="x:Boolean" x:Key="IntersectionTwoPointsSlope_ReverseSlope2">True</InArgument>
 </asa1:LinkIntersection.Arguments></asa1:LinkIntersection>"#;
        let steps = format!("{}{}{}", plain_point("P1", None, "0", "0"), plain_point("P2", None, "2", "0"), intersection);
        let bytes = pkt("Right", "", &steps, &[]);
        let import = import(&bytes);
        let points = placed(&import);
        let p = at(&points, "P3_R");
        // Line 1 falls 10% from P1; line 2 rises 10% from P2 (reversed).
        assert!(close(p.0, 1.0) && close(p.1, -0.1), "{points:?}");
        // It is kept as an Intersection, so it follows its points.
        let p3 = import.subassembly.points.iter().find(|p| p.name == "P3").unwrap();
        assert_eq!(
            p3.rule,
            RuleTemplate::Intersection {
                a: IntersectLine::Slope { point: "P1".into(), slope: ParamValue::Number(-10.0) },
                b: IntersectLine::Slope { point: "P2".into(), slope: ParamValue::Number(10.0) },
            }
        );
        assert_eq!(p3.from.as_deref(), Some("P1"));
        // Worked out to numbers (the old import), it is a fixed offset at
        // the same place.
        let fixed = import_bytes("hand.pkt", "Hand", &bytes, &library(), false).unwrap();
        let q3 = fixed.subassembly.points.iter().find(|p| p.name == "P3").unwrap();
        assert_eq!(q3.rule.kind(), crate::subassembly::RuleKind::DeltaXY);
        let q = at(&placed(&fixed), "P3_R");
        assert!(close(q.0, p.0) && close(q.1, p.1));
        // Drawn for the left: mirrored into the composer's frame, the
        // slopes turn, and the corridor puts it back where it was drawn.
        let left = import_pkt_bytes("hand.pkt", "Hand", &pkt("Left", "", &steps, &[]), &library()).unwrap();
        let l3 = left.subassembly.points.iter().find(|p| p.name == "P3").unwrap();
        let RuleTemplate::Intersection { a: IntersectLine::Slope { slope, .. }, .. } = &l3.rule else { panic!("{:?}", l3.rule) };
        assert_eq!(slope, &ParamValue::Number(10.0));
        let lp = at(&placed(&left), "P3_L");
        assert!(close(lp.0, 1.0) && close(lp.1, -0.1), "{lp:?}");
    }

    #[test]
    fn a_link_and_slope_intersection_is_kept_with_the_links_points() {
        let intersection = r#"<asa1:LinkIntersection PointNumber="P4" DisplayName="P4" CreationType="IntersectionLinkPointSlope">
 <asa1:LinkIntersection.Arguments>
  <InArgument x:TypeArguments="x:String" x:Key="IntersectionLinkPointSlope_FirstLink">L1</InArgument>
  <InArgument x:TypeArguments="x:String" x:Key="IntersectionLinkPointSlope_Point">P3</InArgument>
  <InArgument x:TypeArguments="x:Double" x:Key="Slope2">0</InArgument>
  <InArgument x:TypeArguments="x:Boolean" x:Key="IntersectionLinkPointSlope_ReverseSlope">False</InArgument>
 </asa1:LinkIntersection.Arguments></asa1:LinkIntersection>"#;
        let steps = format!(
            "{}{}{}{}{}",
            plain_point("P1", None, "0", "0"),
            plain_point("P2", None, "4", "-2"),
            r#"<asa1:CreateLink LinkNumber="L1" StartPoint="P1" EndPoint="P2"></asa1:CreateLink>"#,
            plain_point("P3", None, "0", "-1"),
            intersection
        );
        let import = import(&pkt("Right", "", &steps, &[]));
        let p4 = import.subassembly.points.iter().find(|p| p.name == "P4").unwrap();
        assert_eq!(
            p4.rule,
            RuleTemplate::Intersection {
                a: IntersectLine::Points { from: "P1".into(), to: "P2".into() },
                b: IntersectLine::Slope { point: "P3".into(), slope: ParamValue::Number(0.0) },
            }
        );
        let p = at(&placed(&import), "P4_R");
        assert!(close(p.0, 2.0) && close(p.1, -1.0), "{p:?}");
    }

    #[test]
    fn an_offset_and_an_elevation_target_are_carried_together() {
        let members = format!(
            "{}{}{}{}",
            member("DIST", "InArgument(x:Double)"),
            member("PEND", "InArgument(asw:Grade)"),
            member("EDGE", "InArgument(asw:OffsetTarget)"),
            member("ROAD", "InArgument(asw:ElevationTarget)")
        );
        let steps = create_point(
            "CreatePoint",
            "P2",
            None,
            "SlopeAndDeltaX",
            &format!(
                "{}{}<InArgument x:TypeArguments=\"asw:OffsetTarget\" x:Key=\"OffsetTarget2\">[EDGE]</InArgument><InArgument x:TypeArguments=\"asw:ElevationTarget\" x:Key=\"ElevationTarget2\">[ROAD]</InArgument>",
                number("Slope2", "[PEND]"),
                number("DeltaX2", "[DIST]")
            ),
            &[],
        );
        let bytes = pkt("Right", &members, &steps, &[("DIST", "3"), ("PEND", "0.02")]);
        let import = import(&bytes);
        let p = &import.subassembly.points[0];
        assert_eq!(p.target.as_deref(), Some("EDGE"));
        assert_eq!(p.elevation_target.as_deref(), Some("ROAD"));
        assert_eq!(import.subassembly.targets.len(), 2);
    }

    fn samples_dir() -> Option<std::path::PathBuf> {
        let home = std::env::var_os("HOME")?;
        let dir = std::path::PathBuf::from(home).join("Downloads/drawings");
        dir.is_dir().then_some(dir)
    }

    /// The real PKT archive (never committed): `CIVIL_PKT_ARCHIVE` when
    /// set (a copy, for a checkout that does not sit beside the example
    /// files), else the one beside the repository.
    fn archive() -> Option<std::path::PathBuf> {
        let path = std::env::var_os("CIVIL_PKT_ARCHIVE")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../Example Files/Subassemblies.zip"));
        path.is_file().then_some(path)
    }

    /// Night job 5: every one of the corpus's 30 decisions is either a
    /// cut/fill pair (one SlopeToSurface point) or run at each section as a
    /// placement condition; none is left on the both-branches fallback.
    #[test]
    fn the_real_decisions_all_map_to_a_pair_or_a_condition() {
        let Some(path) = archive() else { return };
        let bytes = std::fs::read(&path).expect("the archive reads");
        let zip = zip::Zip::new(&bytes).expect("the archive is a ZIP");
        let (mut pairs, mut conditions, mut fallback, mut with_logic) = (0, 0, 0, 0);
        let mut seen = String::new();
        for name in zip.names().filter(|n| n.to_lowercase().ends_with(".pkt")).map(str::to_owned) {
            let pkt = zip.read(&name).unwrap_or_else(|e| panic!("{name}: {e}"));
            let import = import_pkt_bytes(&name, "Piece", &pkt, &library()).unwrap_or_else(|e| panic!("{name} was refused: {e}"));
            let notes = &import.report.notes;
            pairs += notes.iter().filter(|n| n.contains("one SlopeToSurface point")).count();
            conditions += notes.iter().filter(|n| n.contains("is run at every section")).count();
            fallback += notes.iter().filter(|n| n.contains("was not run")).count();
            let logic = import.subassembly.logic().expect("the logic block reads");
            if let Some(logic) = &logic {
                with_logic += 1;
                assert_eq!(import.subassembly.version, crate::subassembly::LOGIC_VERSION, "{name}");
                seen.push_str(&format!("== {name}\n"));
                for entry in &logic.when {
                    seen.push_str(&format!("  {}: {}\n", entry.point, entry.condition));
                }
                for note in notes.iter().filter(|n| n.starts_with("Decision")) {
                    seen.push_str(&format!("  # {note}\n"));
                }
            } else {
                assert_eq!(import.subassembly.version, VERSION, "{name}: a file with no condition stays version 2");
            }
            import.subassembly.bones().unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        if let Some(out) = std::env::var_os("CIVIL_PKT_CONDITIONS_OUT") {
            std::fs::write(out, &seen).expect("the listing writes");
        }
        assert_eq!((pairs, conditions, fallback), (18, 12, 0), "{seen}");
        assert_eq!(with_logic, 3, "RPD005, MultipleBench_Depth and R7 LOG_OFFSET");
    }

    /// Night hunt 6: on the real files the conditions pick one chain per
    /// section. `MultipleBench_Depth` (MaxCut 4.5, MaxFill 3) over level
    /// ground at several heights: the daylight alone while the depth is
    /// within the limit, then one more bench (three points) per limit of
    /// depth, never the cut and the fill chain together, and never both
    /// ways of one decision. `RPD005` always has one pair of daylights.
    #[test]
    fn the_real_conditions_place_one_branch_per_section() {
        let Some(path) = archive() else { return };
        let bytes = std::fs::read(&path).expect("the archive reads");
        let zip = zip::Zip::new(&bytes).expect("the archive is a ZIP");
        let import_of = |stem: &str| {
            let file = format!("{stem}.pkt");
            let name = zip.names().find(|n| n.rsplit('/').next() == Some(file.as_str())).unwrap_or_else(|| panic!("{stem} is in the archive")).to_owned();
            import_pkt_bytes(&name, "Piece", &zip.read(&name).unwrap(), &library()).unwrap_or_else(|e| panic!("{name}: {e}"))
        };
        // The file's point names a section places over level ground `dz`
        // above the origin.
        let placed = |import: &PktImport, dz: f64| {
            let ground = move |_: f64| Some(dz);
            let (names, links) = section(import, Some(&ground), &HashMap::new());
            assert!(!links.is_empty(), "ground {dz}: no links");
            names
        };
        let bench = import_of("MultipleBench_Depth");
        // Each conditional point by the name a section gives it (its code),
        // with its condition.
        let conditions_placed = |import: &PktImport| -> Vec<(String, String)> {
            let assembly = import.subassembly.resolve().expect("the piece resolves");
            let points = assembly.components.iter().flat_map(|c| &c.points);
            points.filter_map(|p| Some((p.name.strip_suffix("_R").unwrap_or(&p.name).to_owned(), p.when.as_ref()?.text.clone()))).collect()
        };
        let when = conditions_placed(&bench);
        assert_eq!(when.len(), conditions(&bench).len());
        // Each decision's two ways, by the points that carry them: `X` and
        // `not (X)` as the last term of two conditions with the same start.
        let mut ways: Vec<(String, String)> = Vec::new();
        for (yes, text) in &when {
            let (head, last) = text.rsplit_once(" and ").map_or(("", text.as_str()), |(h, l)| (h, l));
            if last.starts_with("not (") {
                continue;
            }
            let other = if head.is_empty() { format!("not ({last})") } else { format!("{head} and not ({last})") };
            if let Some((no, _)) = when.iter().find(|(_, t)| *t == other) {
                ways.push((yes.clone(), no.clone()));
            }
        }
        assert_eq!(ways.len(), 8, "the eight bench guards: {ways:?}");
        let mut counts = Vec::new();
        for dz in [-13.0, -10.0, -7.0, -4.0, -1.0, 1.0, 4.0, 5.0, 8.0, 10.0, 14.0, 19.0] {
            let names = placed(&bench, dz);
            counts.push(names.len());
            for (yes, no) in &ways {
                assert!(!(names.contains(yes) && names.contains(no)), "ground {dz}: both {yes} and {no} are placed: {names:?}");
            }
            // A point made again on the fill side is `<name>_2`: the cut
            // chain and the fill chain never share a section.
            let fill = names.iter().filter(|n| n.ends_with("_2")).count();
            assert!(fill == 0 || dz < 0.0, "ground {dz}: fill points above the hinge: {names:?}");
        }
        // The hinge and one daylight within the limit; three points more
        // for each bench (fill: every 3 m; cut: every 4.5 m), up to four.
        assert_eq!(counts, [14, 11, 8, 5, 2, 2, 2, 5, 5, 8, 11, 14], "the points per section, deepest fill to deepest cut");
        let path_piece = import_of("RPD005_Multi_Path");
        let when_path = conditions_placed(&path_piece);
        for dz in [-8.0, -1.0, -0.3, 0.3, 1.0, 8.0] {
            let names = placed(&path_piece, dz);
            assert_eq!(names.len(), 10, "ground {dz}: {names:?}");
            // Its two points of the True way, or its two of the False way.
            let of = |text: &str| -> Vec<bool> { when_path.iter().filter(|(_, t)| t == text).map(|(n, _)| names.contains(n)).collect() };
            let (yes, no) = (of("AP1.Y < AP2.Y"), of("not (AP1.Y < AP2.Y)"));
            assert_eq!((yes.len(), no.len()), (2, 2), "{when_path:?}");
            assert!(yes[0] == yes[1] && no[0] == no[1] && yes[0] != no[0], "ground {dz}: one way of the decision, whole: {names:?}");
        }
    }

    fn file_import(path: &std::path::Path) -> PktImport {
        import_pkt(path, &library()).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    /// The user's five sample PKTs: the XAML's point, link and shape counts,
    /// its point names, and positions worked by hand from the XAML's
    /// formulas with the .atc defaults (in the XAML's own frame, after the
    /// corridor has mirrored a left piece back).
    #[test]
    fn the_five_samples_match_the_xaml_by_count_name_and_hand_worked_position() {
        let Some(dir) = samples_dir() else { return };
        struct Case {
            file: &'static str,
            points: usize,
            links: usize,
            shapes: usize,
            names: &'static [&'static str],
            positions: &'static [(&'static str, f64, f64)],
        }
        let cases = [
            Case {
                file: "ACERA.pkt",
                points: 4,
                links: 4,
                shapes: 1,
                names: &["P1", "P2", "P3", "P4"],
                // X1 = 1, Y1 = 0.1.
                positions: &[("P1_R", 0.0, 0.0), ("TOP_R", 1.0, 0.0), ("TOP_R2", 1.001, -0.1), ("DATUM_R", 0.001, -0.1)],
            },
            Case {
                file: "BADEN.pkt",
                points: 6,
                links: 6,
                shapes: 0,
                names: &["P1", "P2", "P3", "P4", "P5", "P6"],
                // AX = 0.5, AY = 0.05, ESPESOR = -0.2.
                positions: &[
                    ("TOP_L", 0.0, 0.0),
                    ("TOP_L2", 0.5, -0.05),
                    ("TOP_L3", 1.0, 0.0),
                    ("DATUM_L", 1.0, -0.2),
                    ("DATUM_L2", 0.5, -0.25),
                    ("DATUM_L3", 0.0, -0.2),
                ],
            },
            Case {
                file: "CALLE-MOD1.pkt",
                points: 6,
                links: 6,
                shapes: 1,
                names: &["P1", "P2", "P3", "P4", "P5", "P6"],
                // DISTI = -3, DISTD = 3, PENDIENTE = 0.02, ESPESOR = 0.12.
                positions: &[
                    ("CL", 0.0, 0.0),
                    ("TOP_R", -3.0, -0.06),
                    ("TOP_R2", 3.0, 0.06),
                    ("DATUM_R", -2.999, -0.18),
                    ("Datum_R2", 0.001, -0.12),
                    ("DATUM_R3", 2.999, -0.06),
                ],
            },
            Case {
                file: "CORDON CUNETA.pkt",
                points: 6,
                links: 6,
                shapes: 0,
                names: &["P1", "P2", "P3", "P4", "P5", "P6"],
                // AX = -0.4, AY = -0.04, AY1 = 0.2, AY2 = -0.421, ESPESOR = 0.2.
                positions: &[
                    ("P1_L", 0.0, 0.0),
                    ("TOP_L", 0.4, -0.04),
                    ("TOP_L2", 0.4, 0.16),
                    ("TOP_L3", 0.6, 0.16),
                    ("DATUM_L", 0.6, -0.261),
                    ("DATUM_L2", 0.0, -0.2),
                ],
            },
            Case {
                file: "CUNETA V.pkt",
                points: 8,
                links: 8,
                shapes: 0,
                names: &["P1", "P2", "P3", "P4", "P5", "P6", "P7", "P8"],
                // DIST1 = -0.5, DIST2 = -0.5, AY = -0.05, AY1 = 0.05,
                // AY2 = 0.2, AX1 = -0.2, ESPESOR = 0.2.
                positions: &[
                    ("TOP_L", 0.0, 0.0),
                    ("TOP_L2", -0.5, -0.05),
                    ("P3_L", -1.0, 0.0),
                    ("P4_L", -1.001, 0.2),
                    ("TOP_L3", -1.201, 0.2),
                    ("DATUM_L", -1.2009, -0.18),
                    ("DATUM_L2", -0.5, -0.25),
                    ("DATUM_L3", 0.0, -0.2),
                ],
            },
        ];
        for case in cases {
            let import = file_import(&dir.join(case.file));
            let s = &import.subassembly;
            assert_eq!(s.points.len(), case.points, "{} points", case.file);
            assert_eq!(s.links.len(), case.links, "{} links", case.file);
            assert_eq!(s.shapes.len(), case.shapes, "{} shapes", case.file);
            let names: Vec<&str> = s.points.iter().map(|p| p.name.as_str()).collect();
            assert_eq!(names, case.names, "{} point names", case.file);
            assert_eq!(import.report.points, case.points);
            assert!(!import.report.source.is_empty() && !import.report.name.is_empty());
            let points = placed(&import);
            for &(name, x, y) in case.positions {
                let got = at(&points, name);
                assert!(close(got.0, x) && close(got.1, y), "{}: point {name} is {got:?}, not ({x}, {y})", case.file);
            }
        }
    }

    /// Every PKT the user gave us imports: the 61 in `Example Files/` and
    /// the five in `~/Downloads/drawings/`, with a report each and no
    /// refusal. The files are never committed, so this skips when absent.
    #[test]
    fn all_sixty_six_real_pkt_files_import_with_no_refusal() {
        let mut seen = 0;
        let mut from_archive = 0;
        if let Some(path) = archive() {
            let bytes = std::fs::read(&path).expect("the archive reads");
            let zip = zip::Zip::new(&bytes).expect("the archive is a ZIP");
            let names: Vec<String> = zip.names().filter(|n| n.to_lowercase().ends_with(".pkt")).map(str::to_owned).collect();
            assert_eq!(names.len(), 61, "the archive holds 61 PKT files");
            for name in names {
                let pkt = zip.read(&name).unwrap_or_else(|e| panic!("{name}: {e}"));
                let stem = std::path::Path::new(&name)
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Subassembly".to_owned());
                let import = import_pkt_bytes(&name, &stem, &pkt, &library())
                    .unwrap_or_else(|e| panic!("{name} was refused: {e}"));
                assert!(!import.report.source.is_empty() && !import.report.name.is_empty(), "{name}: a report");
                assert!(import.report.points > 0, "{name}: no points imported");
                from_archive += 1;
                seen += 1;
            }
        }
        let mut from_samples = 0;
        if let Some(dir) = samples_dir() {
            let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
                .expect("the samples folder reads")
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pkt")))
                .collect();
            files.sort();
            for path in files {
                let import = file_import(&path);
                assert!(!import.report.name.is_empty());
                assert!(import.report.points > 0, "{}: no points", path.display());
                from_samples += 1;
                seen += 1;
            }
            assert_eq!(from_samples, 5, "the five sample PKTs");
        }
        assert_eq!(seen, from_archive + from_samples);
        if from_archive > 0 && from_samples > 0 {
            assert_eq!(seen, 66);
        }
    }

    /// The slope sign, checked on a real crowned road rather than worked
    /// from the same formula the importer uses: both lane edges must fall
    /// from the centreline by the same amount.
    #[test]
    fn a_crowned_road_imports_with_both_edges_below_the_centreline() {
        let Some(path) = archive() else { return };
        let bytes = std::fs::read(&path).expect("the archive reads");
        let zip = zip::Zip::new(&bytes).expect("the archive is a ZIP");
        let Some(name) = zip.names().find(|n| n.ends_with("Cemetery_road.pkt")) else {
            panic!("Cemetery_road.pkt is in the archive");
        };
        let pkt = zip.read(name).unwrap();
        let import = import_pkt_bytes(name, "Cemetery_road", &pkt, &library()).unwrap();
        let points = placed(&import);
        assert_eq!(at(&points, "CL"), (0.0, 0.0));
        // ASPHALT_WIDTH = 4 m, ASPHALT_SLOPE = 0.02: each edge is 2 m out
        // and 0.04 m down.
        for edge in ["EOP_R", "EOP_R2"] {
            let p = at(&points, edge);
            assert!(close(p.0.abs(), 2.0) && close(p.1, -0.04), "{edge} is {p:?}, not 2 m out and 0.04 m down");
        }
    }

    #[test]
    fn a_bad_file_is_refused_with_a_message() {
        let e = import_pkt_bytes("x.pkt", "X", b"not a zip", &library()).expect_err("not a ZIP");
        assert!(e.to_string().contains("ZIP"), "{e}");
        let no_xaml = build_zip(&[("tool.atc", atc(&[]).as_bytes(), true)]);
        assert!(import_pkt_bytes("x.pkt", "X", &no_xaml, &library()).is_err());
        let bad_xml = build_zip(&[("tool.xaml", b"<Activity>", true)]);
        let e = import_pkt_bytes("x.pkt", "X", &bad_xml, &library()).expect_err("bad XML");
        assert!(e.to_string().contains("XML"), "{e}");
    }
}
