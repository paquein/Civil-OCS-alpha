//! `RD_LASIMPORT`: a LAS/LAZ point cloud (a drone or lidar survey) as a
//! TIN surface. The file is read a chunk at a time and thinned to one
//! point per grid cell as it goes (`civil_geo::lidar`), so a cloud of
//! hundreds of millions of points never sits in memory; the thinned
//! points are stored with the surface as one DEM set, exactly what
//! `RD_SURFDEM` stores, so a rebuild needs no file. `INFO` only reads the
//! header and samples the classes.

use super::imagery::{parse_box, project_crs};
use super::*;
use civil_engine::surface::{Definition, DrawingObjects, ObjectKind, SurfaceData, DEFAULT_MAX_ANGLE, DEFAULT_MAX_LENGTH, DEM_MAX_POINTS};
use civil_geo::crs::{transform_bbox, transform_many, Crs};
use civil_geo::imagery::round_up_2sig;
use civil_geo::lidar::{self, thousands, ClassFilter, CrsFrom, Keep, LasInfo, ThinOptions, Thinned};
use civil_geo::BBox;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use std::path::Path;
use std::time::Instant;

/// The most points a point cloud surface may have: the limit of every
/// DEM point set in a points surface (`RD_SURFDEM`, `RD_TERRAIN POINTS=`),
/// which is what the triangulation, the surface file and the drawing are
/// known to carry. The default `CELL=` is raised to stay under it; a typed
/// `CELL=` over it is refused with the one that fits.
pub const LAS_MAX_POINTS: usize = DEM_MAX_POINTS;

/// The default `CELL=`, metres.
pub const LAS_DEFAULT_CELL: f64 = 0.5;

/// How many points `INFO` looks at for the classes (all of a smaller file).
const INFO_SAMPLE: u64 = 2_000_000;

const USAGE: &str = "RD_LASIMPORT FILE=<path.las|.laz> [NAME=<surface>] [CELL=<m>] [CLASS=ground|all|<n,n…>] [BOX=e1,n1,e2,n2|PICK] [SRCEPSG=<code>] [ZSCALE=<factor>] [MAXLEN=<m>], or RD_LASIMPORT FILE=<path> INFO";

#[derive(Debug, Clone, PartialEq)]
enum LasArea {
    /// The whole file.
    All,
    /// `BOX=e1,n1,e2,n2`, project coordinates.
    Box(BBox),
    /// Two corners picked in the drawing.
    Pick,
}

/// The typed `RD_LASIMPORT` arguments.
#[derive(Debug, Clone, PartialEq)]
struct LasArgs {
    file: Option<String>,
    name: Option<String>,
    cell: Option<f64>,
    classes: ClassFilter,
    area: LasArea,
    src_epsg: Option<u32>,
    zscale: f64,
    max_length: f64,
    info: bool,
}

const KEYS: [&str; 8] = ["FILE", "NAME", "CELL", "CLASS", "BOX", "SRCEPSG", "ZSCALE", "MAXLEN"];

/// `KEY=value` with one of this command's keys.
fn option_of(tok: &str) -> Option<(&'static str, &str)> {
    let (k, v) = tok.split_once('=')?;
    KEYS.iter().find(|key| key.eq_ignore_ascii_case(k)).map(|key| (*key, v))
}

/// Read the arguments. The path may hold spaces: `FILE=` takes the words
/// up to the next option (or the line's end), and a path may also be
/// given bare (a file button sends it alone). `INFO` and `PICK` are words
/// of their own; inside a path that goes on after them they are part of
/// the path.
fn las_args(args: &str) -> Result<LasArgs, String> {
    las_args_at(args).map(|(a, _)| a)
}

/// [`las_args`], and where the word `PICK` stands in `args` (its bytes).
fn las_args_at(args: &str) -> Result<(LasArgs, Option<(usize, usize)>), String> {
    let mut a = LasArgs { file: None, name: None, cell: None, classes: ClassFilter::Ground, area: LasArea::All, src_epsg: None, zscale: 1.0, max_length: DEFAULT_MAX_LENGTH, info: false };
    // Tokens with their byte spans, so a path keeps its spacing.
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut start = None;
    for (i, c) in args.char_indices().chain(std::iter::once((args.len(), ' '))) {
        match (c.is_whitespace(), start) {
            (true, Some(s)) => {
                spans.push((s, i));
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    let tok = |i: usize| &args[spans[i].0..spans[i].1];
    let is_word = |i: usize| i < spans.len() && option_of(tok(i)).is_none();
    // The path's byte span while its words go on.
    let mut path: Option<(usize, usize)> = None;
    let mut open = false;
    let (mut boxed, mut pick) = (None, None);
    for i in 0..spans.len() {
        let t = tok(i);
        if let Some((k, v)) = option_of(t) {
            open = false;
            match k {
                "FILE" => {
                    if path.is_some() {
                        return Err("the file is given twice".into());
                    }
                    let s = spans[i].1 - v.len();
                    path = Some((s, spans[i].1));
                    open = true;
                }
                "NAME" => {
                    if v.is_empty() {
                        return Err("NAME=: give a name".into());
                    }
                    if v.contains(['/', '\\']) {
                        return Err(format!("NAME={v}: no slashes"));
                    }
                    a.name = Some(v.replace('_', " "));
                }
                "CELL" => {
                    let c: f64 = v.parse().map_err(|_| format!("CELL={v}: metres, a number"))?;
                    if !(c > 0.0) || !c.is_finite() {
                        return Err(format!("CELL={v}: metres, above 0"));
                    }
                    a.cell = Some(c);
                }
                "CLASS" => {
                    a.classes = if v.eq_ignore_ascii_case("ground") {
                        ClassFilter::Ground
                    } else if v.eq_ignore_ascii_case("all") {
                        ClassFilter::All
                    } else {
                        let list: Result<Vec<u8>, _> = v.split(',').map(|n| n.trim().parse::<u8>()).collect();
                        match list {
                            Ok(l) if !l.is_empty() => ClassFilter::List(l),
                            _ => return Err(format!("CLASS={v}: ground, all, or class numbers 0 to 255 with commas (CLASS=2,8)")),
                        }
                    };
                }
                "BOX" => boxed = Some(parse_box(v)?),
                "SRCEPSG" => {
                    let e: u32 = v.parse().map_err(|_| format!("SRCEPSG={v}: an EPSG code, a whole number"))?;
                    Crs::from_epsg(e).map_err(|e| format!("SRCEPSG={v}: {e}"))?;
                    a.src_epsg = Some(e);
                }
                "ZSCALE" => {
                    let z: f64 = v.parse().map_err(|_| format!("ZSCALE={v}: a number (0.3048 for elevations in feet)"))?;
                    if !(z > 0.0) || !z.is_finite() {
                        return Err(format!("ZSCALE={v}: above 0"));
                    }
                    a.zscale = z;
                }
                "MAXLEN" => {
                    let m: f64 = v.parse().map_err(|_| format!("MAXLEN={v}: metres, a number"))?;
                    if !(m > 0.0) || !m.is_finite() {
                        return Err(format!("MAXLEN={v}: metres, above 0"));
                    }
                    a.max_length = m;
                }
                _ => unreachable!(),
            }
            continue;
        }
        let keyword = t.eq_ignore_ascii_case("INFO") || t.eq_ignore_ascii_case("PICK");
        // A keyword, unless a path is being read and goes on after it.
        if keyword && !(open && is_word(i + 1)) {
            open = false;
            if t.eq_ignore_ascii_case("INFO") {
                a.info = true;
            } else {
                pick = Some(spans[i]);
            }
            continue;
        }
        match &mut path {
            Some((_, end)) if open => *end = spans[i].1,
            Some(_) => return Err(format!("'{t}': not an option. {USAGE}")),
            None => {
                path = Some(spans[i]);
                open = true;
            }
        }
    }
    if let Some((s, e)) = path {
        let p = args[s..e].trim();
        if p.is_empty() {
            return Err("FILE=: give the LAS or LAZ file's path".into());
        }
        a.file = Some(p.to_string());
    }
    if boxed.is_some() && pick.is_some() {
        return Err("BOX= and PICK: give one".into());
    }
    a.area = match (boxed, pick) {
        (Some(b), _) => LasArea::Box(b),
        (None, Some(_)) => LasArea::Pick,
        (None, None) => LasArea::All,
    };
    Ok((a, pick))
}

/// `RD_LASIMPORT`: see the module docs and `docs/HELP.md`.
pub fn las_import(host: &mut dyn HostApi, args: &str) {
    las_import_with(host, args, LAS_MAX_POINTS);
}

/// [`las_import`] with the surface's point limit given, so its tests
/// need no 200,000-point triangulation.
fn las_import_with(host: &mut dyn HostApi, args: &str, limit: usize) {
    // Bare (the ribbon button): the dialog, with its file picker.
    if args.trim().is_empty() {
        // Opens with a suggested, free name (user, 2026-11-25).
        let taken = project::current(host).map(|p| p.surfaces().into_iter().map(|s| s.name).collect()).unwrap_or_default();
        host.start_interactive(crate::commands::polished(Box::new(LasDialog::opened(taken))));
        return;
    }
    report(host, |host| {
        let a = las_args(args)?;
        let Some(file) = a.file.clone() else {
            return Err(format!("RD_LASIMPORT needs a file: run it with no arguments for the dialog, or type {USAGE}."));
        };
        let path = Path::new(&file);
        if !path.is_file() {
            return Err(format!("FILE={file}: no such file"));
        }
        if a.info {
            return info(host, path);
        }
        if a.area == LasArea::Pick {
            // The picks belong to this command, never to a dispatched line.
            host.start_interactive(crate::commands::polished(Box::new(PickBox { line: line_without_pick(args), first: None })));
            return Ok(());
        }
        let p = project::current(host)?;
        import(host, &p, &a, path, limit)
    });
}

/// The line without its `PICK` word (the one the parser read as such: a
/// path may hold the word too), a path's spacing untouched.
fn line_without_pick(args: &str) -> String {
    match las_args_at(args) {
        Ok((_, Some((s, e)))) => format!("{} {}", args[..s].trim_end(), args[e..].trim_start()).trim().to_string(),
        _ => args.trim().to_string(),
    }
}

/// Two corners picked in the drawing, then the typed `BOX=` form.
struct PickBox {
    line: String,
    first: Option<[f64; 2]>,
}

impl InteractiveCommand for PickBox {
    fn prompt(&self) -> String {
        match self.first {
            None => "RD_LASIMPORT  First corner of the area to import:".into(),
            Some(_) => "RD_LASIMPORT  Opposite corner (if it locks to a line, turn Ortho off with F8):".into(),
        }
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        self.first.map(|a| super::common::corner_box_preview(a, pt)).unwrap_or_default()
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.first {
            None => {
                self.first = Some([pt[0], pt[1]]);
                CommandStep::NeedPoint
            }
            Some(a) => CommandStep::Dispatch(box_line(&self.line, a, [pt[0], pt[1]])),
        }
    }
    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Done
    }
}

/// `BOX=` goes first: the path may be the line's last words.
fn box_line(line: &str, a: [f64; 2], b: [f64; 2]) -> String {
    format!("RD_LASIMPORT BOX={:.3},{:.3},{:.3},{:.3} {line}", a[0], a[1], b[0], b[1]).trim_end().to_string()
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |f| f.to_string_lossy().into_owned())
}

fn size_text(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.2} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else {
        format!("{:.0} kB", (b / 1e3).max(1.0))
    }
}

fn header_line(file: &str, i: &LasInfo, bytes: u64) -> String {
    format!(
        "{file}: LAS {}.{}, point format {}{}, {} points, {}",
        i.version.0,
        i.version.1,
        i.point_format,
        if i.compressed { ", LAZ compressed" } else { "" },
        thousands(i.points),
        size_text(bytes)
    )
}

/// The project's coordinate system when it has one with an EPSG code;
/// `None` when it has none at all (a code that cannot be used is an error).
fn project_crs_opt(p: &Project) -> Result<Option<(u32, Crs)>, String> {
    match p.coord_system().and_then(|c| c.epsg_code).filter(|c| !c.trim().is_empty()) {
        None => Ok(None),
        Some(_) => project_crs(p).map(Some),
    }
}

/// `RD_LASIMPORT FILE=<path> INFO`: the header, the classes and what an
/// import would do, without building anything.
fn info(host: &mut dyn HostApi, path: &Path) -> Result<(), String> {
    let file = file_name(path);
    let i = lidar::las_info(path).map_err(|e| format!("{file}: {e}"))?;
    let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    host.push_output(&format!("Civil-OCS: {}.", header_line(&file, &i, bytes)));
    let (w, h) = (i.max[0] - i.min[0], i.max[1] - i.min[1]);
    host.push_output(&format!(
        "  Extent: x {:.3} to {:.3} ({w:.1}), y {:.3} to {:.3} ({h:.1}), z {:.3} to {:.3}.",
        i.min[0], i.max[0], i.min[1], i.max[1], i.min[2], i.max[2]
    ));
    host.push_output(&format!("  Scale {}, {}, {}; offset {}, {}, {}; {} bytes a point.", i.scale[0], i.scale[1], i.scale[2], i.offset[0], i.offset[1], i.offset[2], i.record_len));
    host.push_output(&format!("  Coordinate system: {}.", i.crs.describe()));
    if !i.software.is_empty() || !i.system.is_empty() || i.date.is_some() {
        let mut parts = Vec::new();
        if !i.software.is_empty() {
            parts.push(format!("written by {}", i.software));
        }
        if !i.system.is_empty() {
            parts.push(format!("system {}", i.system));
        }
        if let Some(d) = &i.date {
            parts.push(format!("dated {d}"));
        }
        host.push_output(&format!("  {}.", parts.join(", ")));
    }
    if i.points > 0 {
        let (counts, seen) = lidar::sample_classes(path, INFO_SAMPLE).map_err(|e| format!("{file}: reading points: {e}"))?;
        let what = if seen >= i.points { "all points".to_string() } else { format!("a sample of {} points spread over the file", thousands(seen)) };
        host.push_output(&format!("  Classes ({what}): {}.", counts.describe()));
        if counts.withheld > 0 {
            host.push_output(&format!("  {} of those are flagged withheld (never imported).", thousands(counts.withheld)));
        }
        host.push_output(&if counts.of(lidar::CLASS_GROUND) > 0 {
            "  It has ground points (class 2): the default CLASS=ground imports those.".to_string()
        } else if seen >= i.points {
            "  No ground class (2): the default CLASS=ground keeps the lowest point of each cell as a simple ground filter.".to_string()
        } else {
            "  No ground class (2) in the sample: if the whole file has none, the default CLASS=ground keeps the lowest point of each cell as a simple ground filter.".to_string()
        });
    }
    // What an import would do, as far as the header tells.
    if let Ok(p) = project::current(host) {
        let unit = match (project_crs_opt(&p), i.crs.crs()) {
            (Ok(Some((epsg, crs))), Some(src)) if !src.same_as(&crs) => {
                host.push_output(&format!("  An import converts from EPSG:{} to the project's EPSG:{epsg}.", i.crs.epsg.unwrap_or(0)));
                if src.is_geographic() {
                    let (cx, cy) = i.bbox().center();
                    let (mx, my) = src.meters_per_unit_at(cx, cy);
                    (mx * my).sqrt()
                } else {
                    src.to_meter()
                }
            }
            (Ok(Some((epsg, crs))), Some(_)) => {
                host.push_output(&format!("  The file is in the project's system (EPSG:{epsg}): no conversion."));
                crs.to_meter()
            }
            (Ok(Some((epsg, crs))), None) => {
                host.push_output(&format!("  An import takes the coordinates as project coordinates (EPSG:{epsg}); SRCEPSG=<code> converts from another system."));
                crs.to_meter()
            }
            _ => {
                host.push_output(&name_the_buttons("  The project has no coordinate system (RD_COORDSYS): an import takes the coordinates as they are."));
                1.0
            }
        };
        let area = w * h * unit * unit;
        if area > 0.0 && i.points > 0 {
            let fit = round_up_2sig((area / LAS_MAX_POINTS as f64).sqrt()).max(LAS_DEFAULT_CELL);
            host.push_output(&format!(
                "  About {:.1} points per m² over the extent ({:.0} × {:.0} m). A surface takes up to {} points: the whole extent at CELL={fit} or so (less where the cloud has gaps); BOX= or PICK imports part of it finer.",
                i.points as f64 / area,
                w * unit,
                h * unit,
                thousands(LAS_MAX_POINTS as u64)
            ));
        }
    }
    Ok(())
}

/// Where the file's coordinates are, against the project's.
struct Systems {
    /// (file's system, project's system): convert between them.
    convert: Option<(Crs, Crs)>,
    /// Metres per horizontal unit of the file's coordinates at its middle.
    unit: f64,
    /// What to tell the user about it.
    notes: Vec<String>,
}

fn systems(p: &Project, a: &LasArgs, i: &LasInfo) -> Result<Systems, String> {
    let project = project_crs_opt(p)?;
    let mut notes = Vec::new();
    let unit_of = |c: &Crs| {
        if c.is_geographic() {
            let (cx, cy) = i.bbox().center();
            let (mx, my) = c.meters_per_unit_at(cx, cy);
            (mx * my).sqrt()
        } else {
            c.to_meter()
        }
    };
    let src: Option<(u32, Crs, &str)> = match a.src_epsg {
        Some(e) => Some((e, Crs::from_epsg(e).map_err(|e| e.to_string())?, "SRCEPSG=")),
        None => i.crs.epsg.and_then(|e| Crs::from_epsg(e).ok().map(|c| (e, c, "the file's header"))),
    };
    let feet_note = |c: &Crs, notes: &mut Vec<String>| {
        if !c.is_geographic() && (c.to_meter() - 1.0).abs() > 1e-9 && a.zscale == 1.0 {
            notes.push(format!("the file's horizontal unit is {} m; elevations are taken as they are. If they are in feet too, import again with ZSCALE={}", c.to_meter(), c.to_meter()));
        }
    };
    match (src, project) {
        (Some((se, sc, from)), Some((pe, pc))) => {
            if sc.same_as(&pc) {
                notes.push(format!("the file is in the project's system (EPSG:{pe}, from {from}): no conversion"));
                Ok(Systems { convert: None, unit: pc.to_meter(), notes })
            } else {
                if pc.is_geographic() {
                    return Err(format!("the project's system EPSG:{pe} is geographic (degrees); a surface needs a projected one. Set it with RD_COORDSYS EPSG=<code>"));
                }
                notes.push(format!("converted from EPSG:{se} ({from}) to the project's EPSG:{pe}; elevations are not converted between vertical datums"));
                feet_note(&sc, &mut notes);
                let unit = unit_of(&sc);
                Ok(Systems { convert: Some((sc, pc)), unit, notes })
            }
        }
        (Some((se, sc, from)), None) => {
            if a.src_epsg.is_some() {
                return Err("SRCEPSG= converts to the project's coordinate system, and the project has none. Set one first: RD_COORDSYS EPSG=<code>".into());
            }
            notes.push(name_the_buttons(&format!("the file is in EPSG:{se} ({from}) and the project has no coordinate system (RD_COORDSYS): coordinates taken as they are")));
            let unit = unit_of(&sc);
            if sc.is_geographic() {
                return Err(format!("the file is in EPSG:{se}, a geographic system (degrees), and the project has no coordinate system to convert to. Set one first: RD_COORDSYS EPSG=<code>"));
            }
            Ok(Systems { convert: None, unit, notes })
        }
        (None, project) => {
            let unit = project.as_ref().map_or(1.0, |(_, c)| c.to_meter());
            notes.push(match (i.crs.from, &i.crs.epsg) {
                (CrsFrom::Nothing, _) => "the file names no coordinate system: coordinates taken as project coordinates (SRCEPSG=<code> converts from another system)".to_string(),
                (_, Some(e)) => format!("the file's system EPSG:{e} is not one this build knows: coordinates taken as project coordinates (SRCEPSG=<code> converts from another system)"),
                (_, None) => format!("the file's coordinate system ({}) cannot be used: coordinates taken as project coordinates (SRCEPSG=<code> converts from another system)", i.crs.describe()),
            });
            Ok(Systems { convert: None, unit, notes })
        }
    }
}

/// A progress line at every fifth of the way passed since the last call
/// (20, 40, 60, 80 %; the result itself is the 100 % line). A file read
/// in one go gets none.
fn progress_lines(fifth: &mut u64, done: u64, total: u64, secs: f64, push: &mut dyn FnMut(String)) {
    if done >= total {
        *fifth = 5;
    }
    let mut last = None;
    while *fifth < 5 && done * 5 >= total * *fifth {
        last = Some(*fifth);
        *fifth += 1;
    }
    if let Some(f) = last {
        push(format!("Civil-OCS: {} % ({} of {} points, {secs:.0} s)…", f * 20, thousands(done), thousands(total)));
    }
}

/// Which classes went in, for the messages and the surface's description.
fn class_text(classes: &ClassFilter, t: &Thinned) -> String {
    match classes {
        ClassFilter::Ground if t.ground_fallback => "no ground class in the file, so the lowest point of each cell".to_string(),
        ClassFilter::Ground => "ground (class 2)".to_string(),
        ClassFilter::All => "all classes but noise".to_string(),
        ClassFilter::List(l) => format!("class{} {}", if l.len() == 1 { "" } else { "es" }, l.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(",")),
    }
}

/// Read, thin, convert, build, save and draw one point cloud surface.
fn import(host: &mut dyn HostApi, p: &Project, a: &LasArgs, path: &Path, limit: usize) -> Result<(), String> {
    let file = file_name(path);
    let name = a.name.clone().unwrap_or_else(|| path.file_stem().map_or_else(|| file.clone(), |f| f.to_string_lossy().into_owned()));
    // Before the long read: a name that is taken.
    if let Some(old) = p.surfaces().into_iter().find(|s| s.name.eq_ignore_ascii_case(&name)) {
        return Err(format!("Surface '{}' already exists; give another name: RD_LASIMPORT NAME=<name> FILE=…", old.name));
    }
    let started = Instant::now();
    let i = lidar::las_info(path).map_err(|e| format!("{file}: {e}"))?;
    if i.points == 0 {
        return Err(format!("{file}: the file has no points"));
    }
    let sys = systems(p, a, &i)?;
    if let Some(e) = a.src_epsg.or(i.crs.epsg) {
        p.note_crs_seen(e, &file);
    }
    let unit = sys.unit;
    // The box in the file's coordinates (a little wide when converting:
    // the exact cut is made in project coordinates afterwards).
    let boxed = match &a.area {
        LasArea::Box(b) => Some(*b),
        _ => None,
    };
    let clip = match (&boxed, &sys.convert) {
        (Some(b), Some((src, dst))) => Some(transform_bbox(dst, src, b, 16).map_err(|e| format!("the box cannot be converted to the file's system: {e}"))?),
        (Some(b), None) => Some(*b),
        (None, _) => None,
    };
    let area = match &clip {
        Some(c) => i.bbox().intersection(c).ok_or_else(|| {
            format!(
                "the box does not meet the file's extent (x {:.3} to {:.3}, y {:.3} to {:.3}{})",
                i.min[0],
                i.max[0],
                i.min[1],
                i.max[1],
                if sys.convert.is_some() { " in the file's system" } else { "" }
            )
        })?,
        None => i.bbox(),
    };
    // The thinning cell: typed, or the default raised until its grid fits
    // in memory. In the file's units for the reader.
    let fits = lidar::smallest_cell(&area.buffered(2.0 * i.scale[0].abs().max(i.scale[1].abs())), lidar::MAX_CELLS) * unit;
    let mut cell = match a.cell {
        Some(c) if c < fits => {
            return Err(format!(
                "CELL={c} over {:.0} × {:.0} m is more than {} cells; use CELL={} or more, or a smaller area (BOX= or PICK)",
                area.width() * unit,
                area.height() * unit,
                thousands(lidar::MAX_CELLS as u64),
                round_up_2sig(fits)
            ));
        }
        Some(c) => c,
        None => LAS_DEFAULT_CELL.max(round_up_2sig(fits)),
    };
    let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    host.push_info(&format!("Civil-OCS: reading {}; thinning to a {cell} m cell…", header_line(&file, &i, bytes)));
    let mut opts = ThinOptions::new(cell / unit, a.classes.clone());
    opts.clip = clip;
    let mut fifth = 1;
    let t = lidar::thin_las(path, &opts, |done, total| {
        progress_lines(&mut fifth, done, total, started.elapsed().as_secs_f64(), &mut |l| host.push_info(&l));
        true
    })
    .map_err(|e| format!("{file}: {e}"))?;
    let what = class_text(&a.classes, &t);
    if t.points.len() < 3 {
        let classes = t.classes.describe();
        return Err(match &a.classes {
            ClassFilter::List(_) => format!("{file}: {} of {what}{}; the file's classes: {classes}", plural(t.used, "point"), if boxed.is_some() { " in the box" } else { "" }),
            _ => format!("{file}: {}{}; a surface needs 3. The file's classes: {classes}", plural(t.used, "usable point"), if boxed.is_some() { " in the box" } else { "" }),
        });
    }
    // The point limit: a typed cell over it is refused with the one that
    // fits (found by thinning what is in memory again on the same grid, so it does fit);
    // the default cell is raised to it.
    let thinned = t.points.len();
    let (fit, mut pts) = lidar::fit_cell(t.points, &t.extent, cell / unit, t.keep, limit).map_err(|e| e.to_string())?;
    if pts.len() < thinned {
        let fit_m = round_up_2sig(fit * unit);
        if a.cell.is_some() {
            return Err(format!(
                "{} points at CELL={cell}, over the limit of {} for a surface; use CELL={fit_m} or more, or a smaller area (BOX= or PICK)",
                thousands(thinned as u64),
                thousands(limit as u64)
            ));
        }
        host.push_info(&format!(
            "Civil-OCS: {} points at a {cell} m cell is over the limit of {} for a surface: cell raised to {fit_m} m ({} points). BOX= or PICK imports a smaller area finer.",
            thousands(thinned as u64),
            thousands(limit as u64),
            thousands(pts.len() as u64)
        ));
        cell = fit_m;
    }
    // To project coordinates, and the exact cut to the box.
    if let Some((src, dst)) = &sys.convert {
        let mut xy: Vec<(f64, f64)> = pts.iter().map(|p| (p[0], p[1])).collect();
        transform_many(src, dst, &mut xy).map_err(|e| format!("converting the points: {e}"))?;
        for (p, (x, y)) in pts.iter_mut().zip(xy) {
            p[0] = x;
            p[1] = y;
        }
        pts.retain(|p| p[0].is_finite() && p[1].is_finite() && boxed.is_none_or(|b| b.contains(p[0], p[1])));
        if pts.len() < 3 {
            return Err(format!("{file}: {} left after the conversion to the project's system; check SRCEPSG= and the box", plural(pts.len(), "point")));
        }
    }
    // [northing, easting, z] as every surface stores its data.
    let points: Vec<[f64; 3]> = pts.iter().map(|p| [p[1], p[0], p[2] * a.zscale]).collect();
    drop(pts);
    let count = points.len();
    let keep = match t.keep {
        Keep::Lowest => "the lowest point of each cell",
        Keep::Centre => "the point nearest each cell's centre",
    };
    let stamp = super::project_io::utc_stamp();
    let source = format!("{file}: {what}, {keep}, {cell} m cell{}", if a.zscale != 1.0 { format!(", z × {}", a.zscale) } else { String::new() });
    let objects = vec![DrawingObjects { kind: ObjectKind::Dem, points, edges: Vec::new(), source: Some(source.clone()) }];
    let def = Definition::Points { groups: Vec::new(), breaklines: Vec::new(), contours: Vec::new(), objects, max_length: a.max_length, max_angle: DEFAULT_MAX_ANGLE };
    let (mut s, rep, _) = SurfaceData::build(&name, def, &Default::default()).map_err(|e| format!("building the surface: {e}"))?;
    s.desc = Some(format!("Point cloud {source}; {} of {} points used, imported {} {} UTC", thousands(count as u64), thousands(i.points), stamp.date, stamp.time));
    p.save_surface(&s)?;
    host.push_undo(&undo_cmd("RD_LASIMPORT"));
    draw_surface(host, p, &s);
    host.bump_geometry();
    host.set_dirty();
    let (lo, hi) = s.tin.z_range();
    host.push_info(&format!(
        "Civil-OCS: surface '{name}' from {file}: {} of {} points read ({what}{}), thinned to {} ({keep}, {cell} m cell); {} triangles, elevation {lo:.3} to {hi:.3}; {:.1} s.",
        thousands(t.used),
        thousands(t.read),
        if boxed.is_some() { ", inside the box" } else { "" },
        thousands(count as u64),
        thousands(s.tin.triangles.len() as u64),
        started.elapsed().as_secs_f64()
    ));
    super::surface::build_report(host, &rep, 0);
    if t.ground_fallback {
        host.push_info(&format!(
            "Civil-OCS: note: the file has no ground class (2), so the lowest point of each {cell} m cell was kept as a simple ground filter (classes: {}). Whatever covers a whole cell (a roof, dense trees) is still in: a larger CELL= removes more; CLASS=all keeps the point nearest each cell's centre.",
            t.classes.describe()
        ));
    }
    if boxed.is_none() && t.outside > 0 {
        host.push_info(&format!("Civil-OCS: note: {} {} outside the extent the file's header gives and {} left out.", thousands(t.outside), one_or(t.outside, "point lies", "points lie"), one_or(t.outside, "was", "were")));
    }
    for n in &sys.notes {
        host.push_info(&format!("Civil-OCS: note: {n}."));
    }
    Ok(())
}

/// The bare `RD_LASIMPORT` dialog. OK builds the typed line and
/// dispatches it; "pick two corners" asks for them here first, so a
/// dispatched line never starts a pick (and no dialog follows a pick).
#[derive(Default)]
struct LasDialog {
    file: String,
    /// 0 import, 1 header only.
    action: usize,
    name: String,
    cell: String,
    /// 0 ground, 1 all, 2 the list.
    classes: usize,
    class_list: String,
    /// 0 whole file, 1 pick, 2 box.
    area: usize,
    boxed: String,
    src_epsg: String,
    zscale: String,
    error: Option<String>,
    picking: Option<(String, Option<[f64; 2]>)>,
    closed: bool,
    /// Every surface's name: the suggested name is none of them.
    taken: Vec<String>,
}

impl LasDialog {
    /// The dialog as the button opens it, its name field filled in.
    fn opened(taken: Vec<String>) -> Self {
        let mut d = Self { taken, ..Self::default() };
        d.name = d.suggestion();
        d
    }

    /// The name the dialog suggests: the file's name once one is chosen
    /// (what a blank name gives), `Point Cloud` before; free in the project.
    fn suggestion(&self) -> String {
        let stem = std::path::Path::new(&self.file).file_stem().map(|f| f.to_string_lossy().into_owned()).filter(|f| !f.trim().is_empty());
        unique_name(stem.as_deref().unwrap_or("Point Cloud"), &self.taken)
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Point Cloud (LAS) Surface").width(580.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not imported: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: format!(
                "Reads a LAS or LAZ point cloud (a drone or lidar survey) a piece at a time, keeps one point per cell and builds a TIN surface from them (up to {} points; the cell is raised to fit). Header only shows the file's size, extent, classes and coordinate system without importing.",
                thousands(LAS_MAX_POINTS as u64)
            ),
            align_h: None,
        })
        .with_control(DialogControl::FilePicker { id: "file".into(), label: "File:".into(), default_path: self.file.clone(), filter_name: "LAS/LAZ point clouds".into(), extensions: vec!["las".into(), "laz".into()], save: false })
        .with_control(DialogControl::Choice { id: "action".into(), label: "Do:".into(), options: vec!["Import as a surface".into(), "Header only (INFO)".into()], default_index: self.action.min(1) })
        .with_control(DialogControl::Text { id: "name".into(), label: "Surface name:".into(), default: self.name.clone() })
        .with_control(DialogControl::Text { id: "cell".into(), label: format!("Cell (m, blank: {LAS_DEFAULT_CELL}, raised to fit):"), default: self.cell.clone() })
        .with_control(DialogControl::Choice {
            id: "classes".into(),
            label: "Points:".into(),
            options: vec!["Ground (class 2; the lowest point per cell when the file has none)".into(), "All classes but noise".into(), "The classes listed below".into()],
            default_index: self.classes.min(2),
        })
        .with_control(DialogControl::Text { id: "classlist".into(), label: "Classes (for example 2,8):".into(), default: self.class_list.clone() })
        .with_control(DialogControl::Choice { id: "area".into(), label: "Area:".into(), options: vec!["The whole file".into(), "Pick two corners in the drawing".into(), "Box below".into()], default_index: self.area.min(2) })
        .with_control(DialogControl::Text { id: "box".into(), label: "Box e1,n1,e2,n2 (project coordinates):".into(), default: self.boxed.clone() })
        .with_control(DialogControl::Text { id: "srcepsg".into(), label: "File's EPSG code (blank: from the file):".into(), default: self.src_epsg.clone() })
        .with_control(DialogControl::Text { id: "zscale".into(), label: "Elevation factor (blank: 1; feet: 0.3048):".into(), default: self.zscale.clone() })
        .submit_label("Import")
    }

    /// Keep the values, then the line to dispatch (for a pick, the line
    /// without its box), or why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let suggested = self.suggestion();
        if let Some(DialogValue::FilePath(p) | DialogValue::Text(p)) = values.get("file") {
            self.file = p.trim().to_owned();
        }
        for (id, field) in [("action", &mut self.action), ("classes", &mut self.classes), ("area", &mut self.area)] {
            if let Some(DialogValue::Choice { index, .. }) = values.get(id) {
                *field = *index;
            }
        }
        for (id, field) in [("name", &mut self.name), ("cell", &mut self.cell), ("classlist", &mut self.class_list), ("box", &mut self.boxed), ("srcepsg", &mut self.src_epsg), ("zscale", &mut self.zscale)] {
            match values.get(id) {
                Some(DialogValue::Text(t)) => *field = t.trim().to_owned(),
                Some(DialogValue::Number(x)) => *field = x.to_string(),
                _ => {}
            }
        }
        // The suggested name left as it was follows the file chosen.
        if self.name == suggested {
            self.name = self.suggestion();
        }
        if self.file.is_empty() {
            return Err("choose a LAS or LAZ file".into());
        }
        let mut words: Vec<String> = Vec::new();
        if self.action == 1 {
            words.push("INFO".into());
        } else {
            if !self.name.is_empty() {
                let token = carried_token(&self.name).ok_or_else(|| format!("Name '{}': single spaces between words; no = or #", self.name))?;
                words.push(format!("NAME={token}"));
            }
            if !self.cell.is_empty() {
                words.push(format!("CELL={}", self.cell));
            }
            match self.classes {
                1 => words.push("CLASS=all".into()),
                2 => {
                    if self.class_list.is_empty() {
                        return Err("Classes: list the class numbers, for example 2,8".into());
                    }
                    words.push(format!("CLASS={}", self.class_list.replace(' ', "")));
                }
                _ => {}
            }
            if self.area == 2 {
                if self.boxed.is_empty() {
                    return Err("Box: give e1,n1,e2,n2".into());
                }
                words.push(format!("BOX={}", self.boxed.replace(' ', "")));
            }
            if !self.src_epsg.is_empty() {
                words.push(format!("SRCEPSG={}", self.src_epsg));
            }
            if !self.zscale.is_empty() {
                words.push(format!("ZSCALE={}", self.zscale));
            }
        }
        // The file last: its path may hold spaces.
        words.push(format!("FILE={}", self.file));
        let tail = words.join(" ");
        // The typed parser's own check on what OK would dispatch, and that
        // the line carries this very file.
        las_args(&words[..words.len() - 1].join(" "))?;
        if las_args(&tail).ok().and_then(|r| r.file).as_deref() != Some(self.file.as_str()) {
            return Err(format!("the typed line can't carry the file '{}' (a word of its path reads as an option); rename it or choose another", self.file));
        }
        if !Path::new(&self.file).is_file() {
            return Err(format!("{}: no such file", self.file));
        }
        if self.action == 0 && self.area == 1 {
            return Ok(tail);
        }
        Ok(format!("RD_LASIMPORT {tail}"))
    }
}

impl InteractiveCommand for LasDialog {
    /// Hunt (pattern 1): the suggested name follows the file chosen in the open
    /// dialog. The line was right on OK, but the field went on showing the
    /// first suggestion. A name the user typed stays.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || !(event.control_id == "file" && matches!(event.action.as_str(), "pick" | "change")) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let shown = super::dialog_rules::shown_text(&event, "name");
        let _ = self.take(&super::dialog_rules::event_values(&event));
        self.error = None;
        let mut set = std::collections::HashMap::new();
        if shown.as_deref() != Some(self.name.as_str()) {
            set.insert("name".to_string(), DialogValue::Text(self.name.clone()));
        }
        super::dialog_rules::set_values(set)
    }
    fn prompt(&self) -> String {
        match &self.picking {
            Some((_, None)) => "RD_LASIMPORT  First corner of the area to import:".into(),
            Some((_, Some(_))) => "RD_LASIMPORT  Opposite corner (if it locks to a line, turn Ortho off with F8):".into(),
            None => match &self.error {
                Some(e) => format!("RD_LASIMPORT  {e}. Fix the values:"),
                None => "RD_LASIMPORT  Point cloud surface:".into(),
            },
        }
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        match &self.picking {
            Some((_, Some(a))) => super::common::corner_box_preview(*a, pt),
            _ => Vec::new(),
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.picking.take() {
            Some((line, None)) => {
                self.picking = Some((line, Some([pt[0], pt[1]])));
                CommandStep::NeedPoint
            }
            Some((line, Some(a))) => CommandStep::Dispatch(box_line(&line, a, [pt[0], pt[1]])),
            None => CommandStep::NeedPoint,
        }
    }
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
            Ok(tail) if self.action == 0 && self.area == 1 => {
                self.closed = true;
                self.error = None;
                self.picking = Some((tail, None));
                CommandStep::NeedPoint
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::profiles_hunt::{with_config, TestHost};
    use civil_engine::coords::CoordSystem;
    use civil_engine::test_support::TempDir;
    use civil_geo::test_las::{write, Pt, Spec};
    use std::collections::HashMap;

    fn args(s: &str) -> LasArgs {
        las_args(s).unwrap()
    }

    #[test]
    fn typed_arguments() {
        let a = args("FILE=/data/site.las");
        assert_eq!(a.file.as_deref(), Some("/data/site.las"));
        assert_eq!((a.cell, a.classes.clone(), a.area.clone(), a.zscale, a.info), (None, ClassFilter::Ground, LasArea::All, 1.0, false));
        assert_eq!(a.max_length, DEFAULT_MAX_LENGTH);
        // A path with spaces, options before and after, any case.
        let a = args("name=Drone_EG FILE=/home/me/Open Cad/my site/a b.laz cell=0.25 CLASS=2,8 SRCEPSG=26913 ZSCALE=0.3048 MAXLEN=20");
        assert_eq!(a.file.as_deref(), Some("/home/me/Open Cad/my site/a b.laz"));
        assert_eq!(a.name.as_deref(), Some("Drone EG"));
        assert_eq!((a.cell, a.src_epsg, a.zscale, a.max_length), (Some(0.25), Some(26913), 0.3048, 20.0));
        assert_eq!(a.classes, ClassFilter::List(vec![2, 8]));
        // A bare path (a file button sends it alone), with INFO or PICK.
        assert_eq!(args("/data/my site/a.las").file.as_deref(), Some("/data/my site/a.las"));
        let a = args("/data/my site/a.las INFO");
        assert!(a.info && a.file.as_deref() == Some("/data/my site/a.las"));
        let a = args("info FILE=/data/a.las");
        assert!(a.info && a.file.as_deref() == Some("/data/a.las"));
        let a = args("FILE=/data/a.las PICK CLASS=all");
        assert_eq!((a.area, a.classes, a.file.as_deref()), (LasArea::Pick, ClassFilter::All, Some("/data/a.las")));
        // The words inside a path that goes on are the path's.
        assert_eq!(args("FILE=/data/site info/pick me/a.las INFO").file.as_deref(), Some("/data/site info/pick me/a.las"));
        assert_eq!(args("BOX=10,20,5,2 FILE=a.las").area, LasArea::Box(BBox::new(5.0, 2.0, 10.0, 20.0)));
        assert_eq!(args("CLASS=Ground FILE=a.las").classes, ClassFilter::Ground);
        assert_eq!(args("CELL=2").file, None);
        for bad in [
            "FILE=a.las CELL=0",
            "FILE=a.las CELL=x",
            "FILE=a.las CLASS=",
            "FILE=a.las CLASS=ground,2",
            "FILE=a.las CLASS=300",
            "FILE=a.las BOX=1,2,3",
            "FILE=a.las BOX=1,2,3,4 PICK",
            "FILE=a.las SRCEPSG=x",
            "FILE=a.las SRCEPSG=999999",
            "FILE=a.las ZSCALE=0",
            "FILE=a.las MAXLEN=-1",
            "FILE=a.las NAME=",
            "FILE=a.las NAME=a/b",
            "FILE=a.las FILE=b.las",
            "FILE=a.las CELL=1 stray",
            "FILE= CELL=1",
        ] {
            assert!(las_args(bad).is_err(), "{bad}");
        }
        assert_eq!(line_without_pick("CELL=1 PICK FILE=/a b/c.las"), "CELL=1 FILE=/a b/c.las");
        assert_eq!(line_without_pick("FILE=/my pick list/c  d.las Pick CELL=1"), "FILE=/my pick list/c  d.las CELL=1");
        assert_eq!(line_without_pick("FILE=/a/pickup.las pick"), "FILE=/a/pickup.las");
        let line = box_line("CELL=1 FILE=/a b/c.las", [1.0, 2.0], [3.0, 4.5]);
        assert_eq!(line, "RD_LASIMPORT BOX=1.000,2.000,3.000,4.500 CELL=1 FILE=/a b/c.las");
        let a = args(line.strip_prefix("RD_LASIMPORT ").unwrap());
        assert_eq!((a.file.as_deref(), a.area), (Some("/a b/c.las"), LasArea::Box(BBox::new(1.0, 2.0, 3.0, 4.5))));
    }

    /// A 40 × 20 m plane z = 600 + 0.05 e + 0.1 n (e, n from the origin)
    /// every 0.25 m, ground but for "trees" 4 m up (class 5) on every
    /// second point over e 10..20, n 5..10, and a low noise point.
    fn cloud(origin: (f64, f64), classified: bool) -> Vec<Pt> {
        let mut v = Vec::new();
        for j in 0..=80 {
            for i in 0..=160 {
                let (e, n) = (i as f64 * 0.25, j as f64 * 0.25);
                let ground = 600.0 + 0.05 * e + 0.1 * n;
                let tree = (10.0..=20.0).contains(&e) && (5.0..=10.0).contains(&n) && (i + j) % 2 == 0;
                let class = match (classified, tree) {
                    (true, true) => 5,
                    (true, false) => 2,
                    (false, _) => 1,
                };
                v.push(Pt { x: origin.0 + e, y: origin.1 + n, z: if tree { ground + 4.0 } else { ground }, class, withheld: false });
            }
        }
        v.push(Pt { x: origin.0 + 3.3, y: origin.1 + 3.3, z: 100.0, class: 7, withheld: false });
        v
    }

    const ORIGIN: (f64, f64) = (332_000.0, 5_932_000.0);

    fn plane(origin: (f64, f64), n: f64, e: f64) -> f64 {
        600.0 + 0.05 * (e - origin.0) + 0.1 * (n - origin.1)
    }

    fn project(tag: &str, epsg: Option<&str>) -> Project {
        let p = crate::project::tests::temp_project(tag);
        if let Some(e) = epsg {
            p.save_coord_system(Some(&CoordSystem { epsg_code: Some(e.into()), ..Default::default() })).unwrap();
        }
        p
    }

    fn dem_points(s: &SurfaceData) -> &Vec<[f64; 3]> {
        let Definition::Points { groups, objects, .. } = &s.definition else { panic!("{:?}", s.definition) };
        assert!(groups.is_empty());
        assert_eq!(objects.len(), 1);
        assert_eq!(objects[0].kind, ObjectKind::Dem);
        &objects[0].points
    }

    #[test]
    fn classified_cloud_becomes_a_ground_surface() {
        let p = project("las-ground", Some("2956"));
        let dir = TempDir::new("las-ground-files");
        let file = dir.path().join("drone survey.laz");
        write(&file, &Spec { version: (1, 4), format: 6, offset: [ORIGIN.0, ORIGIN.1, 0.0], points: cloud(ORIGIN, true), ..Spec::default() });
        let mut host = TestHost::new();
        with_config(&p, || {
            las_import(&mut host, &format!("CELL=1 FILE={}", file.display()));
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            // The file's name, spaces and all.
            let s = p.surface("drone survey").unwrap();
            let pts = dem_points(&s);
            // 41 × 21 cells of 1 m, every one with ground.
            assert_eq!(pts.len(), 41 * 21);
            // [northing, easting, z] on the plane: no tree, no noise.
            assert!(pts.iter().all(|q| q[0] > 5_000_000.0 && q[1] < 400_000.0 && (q[2] - plane(ORIGIN, q[0], q[1])).abs() < 0.002), "{:?}", &pts[..3]);
            assert!(s.tin.triangles.len() > 1500);
            assert_eq!(s.tin.vertices.len(), pts.len());
            let desc = s.desc.as_deref().unwrap();
            assert!(desc.contains("drone survey.laz") && desc.contains("ground (class 2)") && desc.contains("1 m cell"), "{desc}");
            let info = host.infos.join("\n");
            assert!(info.contains("LAS 1.4, point format 6, LAZ compressed, 13,042 points"), "{info}");
            assert!(info.contains("thinned to 861"), "{info}");
            assert!(info.contains("the file names no coordinate system: coordinates taken as project coordinates"), "{info}");
            assert!(!info.contains("simple ground filter"), "{info}");
            assert!(host.doc.entities().count() > 0, "the surface is drawn");
            // It rebuilds from what the surface stores, without the file.
            std::fs::remove_file(&file).unwrap();
            let (again, _, _, _) = s.rebuilt(&p.points().unwrap_or_default()).unwrap();
            assert_eq!(again.tin.triangles.len(), s.tin.triangles.len());
            // The same name again is refused, before any reading.
            las_import(&mut host, &format!("CELL=1 FILE={}", file.display()));
            assert!(host.errors.last().unwrap().contains("no such file"), "{:?}", host.errors);
        });
    }

    #[test]
    fn unclassified_cloud_takes_the_lowest_point_and_says_so() {
        let p = project("las-fallback", None);
        let dir = TempDir::new("las-fallback-files");
        let file = dir.path().join("raw.las");
        write(&file, &Spec { offset: [ORIGIN.0, ORIGIN.1, 0.0], points: cloud(ORIGIN, false), ..Spec::default() });
        let mut host = TestHost::new();
        with_config(&p, || {
            las_import(&mut host, &format!("NAME=Raw_EG CELL=1 FILE={}", file.display()));
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            let s = p.surface("Raw EG").unwrap();
            let pts = dem_points(&s);
            assert_eq!(pts.len(), 41 * 21);
            // The lowest of each cell: ground under the trees, never the noise.
            assert!(pts.iter().all(|q| (q[2] - plane(ORIGIN, q[0], q[1])).abs() < 0.002));
            let info = host.infos.join("\n");
            assert!(info.contains("no ground class (2), so the lowest point of each 1 m cell was kept as a simple ground filter"), "{info}");
            assert!(info.contains("the file names no coordinate system"), "{info}");
            assert!(s.desc.as_deref().unwrap().contains("the lowest point of each cell"));
            // CLASS=all on the same file: the trees are in.
            las_import(&mut host, &format!("NAME=Raw_all CLASS=all CELL=0.25 FILE={}", file.display()));
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            let all = p.surface("Raw all").unwrap();
            assert!(dem_points(&all).iter().any(|q| (q[2] - plane(ORIGIN, q[0], q[1]) - 4.0).abs() < 0.002));
            assert!(dem_points(&all).iter().all(|q| q[2] > 500.0), "noise is never in");
            // The name is taken now.
            las_import(&mut host, &format!("NAME=raw_eg FILE={}", file.display()));
            assert!(host.errors.last().unwrap().contains("already exists"), "{:?}", host.errors);
            // A class nobody has.
            las_import(&mut host, &format!("NAME=Water CLASS=9 FILE={}", file.display()));
            let e = host.errors.last().unwrap();
            assert!(e.contains("0 points of class 9") && e.contains("1 unclassified"), "{e}");
        });
    }

    #[test]
    fn box_and_class_list_and_zscale() {
        let p = project("las-box", Some("2956"));
        let dir = TempDir::new("las-box-files");
        let file = dir.path().join("a.las");
        write(&file, &Spec { offset: [ORIGIN.0, ORIGIN.1, 0.0], epsg: Some(2956), points: cloud(ORIGIN, true), ..Spec::default() });
        let mut host = TestHost::new();
        with_config(&p, || {
            // The trees only, inside a box, elevations halved.
            las_import(&mut host, &format!("NAME=Trees CLASS=5 CELL=0.5 ZSCALE=0.5 BOX=332012,5932006,332018,5932009 FILE={}", file.display()));
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            let s = p.surface("Trees").unwrap();
            let pts = dem_points(&s);
            assert!(pts.len() > 20);
            // (To the micrometre: a kept point's place in its cell is an f32.)
            assert!(pts.iter().all(|q| (5_932_005.9999..=5_932_009.0001).contains(&q[0]) && (332_011.9999..=332_018.0001).contains(&q[1])), "inside the box");
            assert!(pts.iter().all(|q| (q[2] - (plane(ORIGIN, q[0], q[1]) + 4.0) * 0.5).abs() < 0.002), "z × 0.5");
            let info = host.infos.join("\n");
            assert!(info.contains("the file is in the project's system (EPSG:2956, from the file's header): no conversion"), "{info}");
            assert!(info.contains("class 5, inside the box"), "{info}");
            // A box off the file.
            las_import(&mut host, &format!("NAME=Off BOX=0,0,10,10 FILE={}", file.display()));
            assert!(host.errors.last().unwrap().contains("does not meet the file's extent"), "{:?}", host.errors);
            // PICK asks for the corners first, then runs the BOX= form.
            las_import(&mut host, &format!("NAME=Picked CELL=1 PICK FILE={}", file.display()));
            let mut cmd = host.started.pop().expect("the pick");
            assert!(cmd.prompt().contains("First corner"));
            assert!(matches!(cmd.on_point([332_005.0, 5_932_002.0, 0.0]), CommandStep::NeedPoint));
            let CommandStep::Dispatch(line) = cmd.on_point([332_015.0, 5_932_012.0, 0.0]) else { panic!() };
            assert_eq!(line, format!("RD_LASIMPORT BOX=332005.000,5932002.000,332015.000,5932012.000 NAME=Picked CELL=1 FILE={}", file.display()));
            las_import(&mut host, line.strip_prefix("RD_LASIMPORT ").unwrap());
            assert!(host.errors.len() == 1, "{:?}", host.errors);
            let picked = p.surface("Picked").unwrap();
            assert!(dem_points(&picked).iter().all(|q| (5_932_001.9999..=5_932_012.0001).contains(&q[0]) && (332_004.9999..=332_015.0001).contains(&q[1])));
        });
    }

    #[test]
    fn another_system_is_converted_to_the_projects() {
        // The project in UTM 12N (2956); the file in UTM 13N (2957), over
        // the same ground: where 12N's (332000, 5932000) is in 13N.
        let p = project("las-crs", Some("2956"));
        let (c12, c13) = (Crs::from_epsg(2956).unwrap(), Crs::from_epsg(2957).unwrap());
        let (x13, y13) = civil_geo::crs::transform(&c12, &c13, ORIGIN.0 + 20.0, ORIGIN.1 + 10.0).unwrap();
        let origin13 = ((x13 - 20.0).round(), (y13 - 10.0).round());
        let dir = TempDir::new("las-crs-files");
        let with_keys = dir.path().join("keys.las");
        write(&with_keys, &Spec { offset: [origin13.0, origin13.1, 0.0], epsg: Some(2957), points: cloud(origin13, true), ..Spec::default() });
        let bare = dir.path().join("bare.las");
        write(&bare, &Spec { offset: [origin13.0, origin13.1, 0.0], points: cloud(origin13, true), ..Spec::default() });
        let mut host = TestHost::new();
        with_config(&p, || {
            // The header's system, and SRCEPSG= on a file without one, give the same.
            las_import(&mut host, &format!("NAME=A CELL=1 FILE={}", with_keys.display()));
            las_import(&mut host, &format!("NAME=B CELL=1 SRCEPSG=2957 FILE={}", bare.display()));
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            let (a, b) = (p.surface("A").unwrap(), p.surface("B").unwrap());
            assert_eq!(dem_points(&a), dem_points(&b));
            let info = host.infos.join("\n");
            assert!(info.contains("converted from EPSG:2957 (the file's header) to the project's EPSG:2956"), "{info}");
            assert!(info.contains("converted from EPSG:2957 (SRCEPSG=) to the project's EPSG:2956"), "{info}");
            // Every point sits where its 13N position converts to, near the
            // 12N origin, with the z the plane has there.
            let pts = dem_points(&a);
            assert_eq!(pts.len(), 41 * 21);
            for q in pts.iter().step_by(37) {
                let (x, y) = civil_geo::crs::transform(&c12, &c13, q[1], q[0]).unwrap();
                assert!((q[2] - plane(origin13, y, x)).abs() < 0.003, "{q:?}");
                assert!((q[1] - ORIGIN.0 - 20.0).abs() < 25.0 && (q[0] - ORIGIN.1 - 10.0).abs() < 25.0, "{q:?}");
            }
            // A box is in project coordinates, cut exactly.
            las_import(&mut host, &format!("NAME=C CELL=1 BOX=332010,5932005,332020,5932012 FILE={}", with_keys.display()));
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            let c = p.surface("C").unwrap();
            assert!(dem_points(&c).len() > 40);
            assert!(dem_points(&c).iter().all(|q| (332_010.0..=332_020.0).contains(&q[1]) && (5_932_005.0..=5_932_012.0).contains(&q[0])));
            // Without SRCEPSG= the bare file is taken as project coordinates.
            host.infos.clear();
            las_import(&mut host, &format!("NAME=D CELL=1 FILE={}", bare.display()));
            assert!(host.infos.join("\n").contains("the file names no coordinate system"), "{:?}", host.infos);
            assert!(dem_points(&p.surface("D").unwrap()).iter().all(|q| (q[1] - origin13.0 - 20.0).abs() < 21.0));
        });
        // SRCEPSG= with no project system is refused.
        let q = project("las-crs-none", None);
        let mut host = TestHost::new();
        with_config(&q, || {
            las_import(&mut host, &format!("SRCEPSG=2957 FILE={}", bare.display()));
            assert!(host.errors.last().unwrap().contains("the project has none"), "{:?}", host.errors);
            // The header's system is only noted.
            las_import(&mut host, &format!("NAME=E CELL=1 FILE={}", with_keys.display()));
            assert!(host.infos.join("\n").contains("the file is in EPSG:2957 (the file's header) and the project has no coordinate system"), "{:?}", host.infos);
        });
    }

    #[test]
    fn point_limit_raises_the_default_cell_and_refuses_a_typed_one() {
        // 40 × 20 m of ground every 0.25 m: 81 × 41 = 3,321 cells with a
        // point at the default 0.5 m cell, against a limit of 2,000.
        let p = project("las-limit", None);
        let dir = TempDir::new("las-limit-files");
        let file = dir.path().join("big.laz");
        write(&file, &Spec { version: (1, 4), format: 6, offset: [ORIGIN.0, ORIGIN.1, 0.0], points: cloud(ORIGIN, true), ..Spec::default() });
        let mut host = TestHost::new();
        with_config(&p, || {
            las_import_with(&mut host, &format!("NAME=Typed CELL=0.5 FILE={}", file.display()), 2000);
            let e = host.errors.last().unwrap().clone();
            assert!(e.contains("3,321 points at CELL=0.5, over the limit of 2,000 for a surface; use CELL=0.66 or more"), "{e}");
            assert!(p.surface("Typed").is_err());
            // The cell it names does fit, and one just under it does not.
            las_import_with(&mut host, &format!("NAME=Typed CELL=0.66 FILE={}", file.display()), 2000);
            assert_eq!(host.errors.len(), 1, "{:?}", host.errors);
            let n = dem_points(&p.surface("Typed").unwrap()).len();
            assert!(n <= 2000 && n > 1800, "{n}");
            // No CELL=: raised, with a line saying so and a line every fifth.
            host.infos.clear();
            las_import_with(&mut host, &format!("NAME=Auto FILE={}", file.display()), 2000);
            assert_eq!(host.errors.len(), 1, "{:?}", host.errors);
            let info = host.infos.join("\n");
            assert!(info.contains("3,321 points at a 0.5 m cell is over the limit of 2,000 for a surface: cell raised to 0.66 m"), "{info}");
            let s = p.surface("Auto").unwrap();
            assert_eq!(dem_points(&s).len(), n);
            assert!(s.desc.as_deref().unwrap().contains("0.66 m cell"));
            // The real limit is the DEM point sets'.
            assert_eq!(LAS_MAX_POINTS, 200_000);
        });
    }

    #[test]
    fn progress_is_a_line_every_fifth() {
        let p = project("las-progress", None);
        let dir = TempDir::new("las-progress-files");
        let file = dir.path().join("a.las");
        write(&file, &Spec { offset: [ORIGIN.0, ORIGIN.1, 0.0], points: cloud(ORIGIN, true), ..Spec::default() });
        let i = lidar::las_info(&file).unwrap();
        let mut opts = ThinOptions::new(1.0, ClassFilter::Ground);
        opts.chunk = 1000;
        let mut lines = Vec::new();
        let mut fifth = 1;
        lidar::thin_las(&file, &opts, |done, total| {
            progress_lines(&mut fifth, done, total, 0.0, &mut |l| lines.push(l));
            true
        })
        .unwrap();
        assert_eq!(i.points, 13_042);
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(lines[0].starts_with("Civil-OCS: 20 % (3,000 of 13,042 points") && lines[3].starts_with("Civil-OCS: 80 % (11,000 of"), "{lines:?}");
        // One chunk for the whole file: no lines (the result follows at once).
        let (mut fifth, mut n) = (1, 0);
        progress_lines(&mut fifth, 13_042, 13_042, 0.0, &mut |_| n += 1);
        assert_eq!(n, 0);
        let _ = p;
    }

    #[test]
    fn info_prints_the_header_without_building() {
        let p = project("las-info", Some("2956"));
        let dir = TempDir::new("las-info-files");
        let file = dir.path().join("a b.laz");
        write(&file, &Spec { version: (1, 4), format: 7, offset: [ORIGIN.0, ORIGIN.1, 0.0], epsg: None, wkt: Some(r#"PROJCS["NAD83(CSRS) / UTM zone 13N",GEOGCS["NAD83(CSRS)",AUTHORITY["EPSG","4617"]],AUTHORITY["EPSG","2957"]]"#.into()), points: cloud(ORIGIN, true), ..Spec::default() });
        let mut host = TestHost::new();
        with_config(&p, || {
            las_import(&mut host, &format!("FILE={} INFO", file.display()));
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            let out = host.infos.join("\n");
            assert!(out.contains("a b.laz: LAS 1.4, point format 7, LAZ compressed, 13,042 points"), "{out}");
            assert!(out.contains("Extent: x 332000.000 to 332040.000 (40.0), y 5932000.000 to 5932020.000 (20.0), z 100.000 to"), "{out}");
            assert!(out.contains("Scale 0.001, 0.001, 0.001; offset 332000, 5932000, 0"), "{out}");
            assert!(out.contains("Coordinate system: EPSG:2957 (NAD83(CSRS) / UTM zone 13N), from the WKT record"), "{out}");
            assert!(out.contains("Classes (all points): 2 ground") && out.contains("5 high vegetation") && out.contains("7 low noise 1"), "{out}");
            assert!(out.contains("It has ground points (class 2)"), "{out}");
            assert!(out.contains("An import converts from EPSG:2957 to the project's EPSG:2956"), "{out}");
            assert!(out.contains("points per m²"), "{out}");
            assert!(p.surfaces().is_empty(), "nothing is built");
            assert_eq!(host.doc.entities().count(), 0);
        });
        // Errors: no file, not a LAS file, no file named.
        let mut host = TestHost::new();
        with_config(&p, || {
            las_import(&mut host, "FILE=/nonexistent/x.las INFO");
            assert!(host.errors.last().unwrap().contains("no such file"));
            let junk = dir.path().join("junk.las");
            std::fs::write(&junk, b"not a point cloud").unwrap();
            las_import(&mut host, &format!("FILE={}", junk.display()));
            assert!(host.errors.last().unwrap().contains("junk.las:"), "{:?}", host.errors);
            las_import(&mut host, "CELL=2");
            assert!(host.errors.last().unwrap().contains("needs a file"));
            assert_eq!(host.errors.len(), 3);
        });
    }

    /// A real file, by hand only: `LAS_REAL_FILE=<path> [LAS_REAL_ARGS="CELL=1"]
    /// cargo test --release -p civil_plugin real_file -- --ignored --nocapture`.
    /// Reads it (never writes next to it) into a temp project that is
    /// removed afterwards.
    #[test]
    #[ignore]
    fn real_file_by_hand() {
        let Ok(file) = std::env::var("LAS_REAL_FILE") else { return };
        let extra = std::env::var("LAS_REAL_ARGS").unwrap_or_default();
        let epsg = std::env::var("LAS_REAL_EPSG").ok();
        let p = project("las-real", epsg.as_deref());
        let mut host = TestHost::new();
        with_config(&p, || {
            las_import(&mut host, &format!("FILE={file} INFO"));
            let t = Instant::now();
            las_import(&mut host, &format!("NAME=Real {extra} FILE={file}"));
            println!("import: {:.2} s", t.elapsed().as_secs_f64());
            for l in host.infos.iter().chain(&host.errors) {
                println!("{l}");
            }
            println!("entities drawn: {}", host.doc.entities().count());
            let peak = std::fs::read_to_string("/proc/self/status").ok().and_then(|s| s.lines().find(|l| l.starts_with("VmHWM:")).map(str::to_string));
            println!("peak memory {peak:?}");
        });
    }

    fn submit(d: &mut LasDialog, values: &[(&str, DialogValue)]) -> CommandStep {
        let map: HashMap<String, DialogValue> = values.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
        d.on_dialog_response(DialogResponse::Submitted(map))
    }

    fn text(s: &str) -> DialogValue {
        DialogValue::Text(s.into())
    }

    fn choice(i: usize) -> DialogValue {
        DialogValue::Choice { index: i, text: String::new() }
    }

    #[test]
    fn dialog_builds_the_typed_line() {
        let dir = TempDir::new("las-dialog-files");
        let file = dir.path().join("my site.las");
        write(&file, &Spec { points: cloud(ORIGIN, true), ..Spec::default() });
        let path = file.display().to_string();
        // Bare opens the dialog with a LAS/LAZ picker.
        let mut host = TestHost::new();
        las_import(&mut host, "");
        let cmd = host.started.pop().expect("the dialog");
        let def = cmd.modal_dialog().expect("open");
        let shown = format!("{:?}", def.rows);
        assert!(shown.contains("FilePicker") && shown.contains("\"laz\""), "{shown}");
        // Defaults: just the file.
        // Opened from the button: a free suggested name that follows the file until typed over.
        let mut o = LasDialog::opened(vec!["Point Cloud".into(), "site".into()]);
        assert_eq!(o.name, "Point Cloud 2");
        let _ = o.take(&[("file".to_string(), DialogValue::FilePath("/data/site.laz".into())), ("name".to_string(), DialogValue::Text("Point Cloud 2".into()))].into_iter().collect());
        assert_eq!(o.name, "site 2");
        let mut d = LasDialog::default();
        let CommandStep::Dispatch(line) = submit(&mut d, &[("file", DialogValue::FilePath(path.clone()))]) else { panic!("{:?}", d.error) };
        assert_eq!(line, format!("RD_LASIMPORT FILE={path}"));
        assert!(d.modal_dialog().is_none(), "closed after OK");
        // Everything filled in.
        let mut d = LasDialog::default();
        let step = submit(
            &mut d,
            &[("file", DialogValue::FilePath(path.clone())), ("name", text("Drone EG")), ("cell", text("0.25")), ("classes", choice(2)), ("classlist", text("2, 8")), ("area", choice(2)), ("box", text("1, 2, 3, 4")), ("srcepsg", text("2957")), ("zscale", text("0.3048"))],
        );
        let CommandStep::Dispatch(line) = step else { panic!("{:?}", d.error) };
        assert_eq!(line, format!("RD_LASIMPORT NAME=Drone_EG CELL=0.25 CLASS=2,8 BOX=1,2,3,4 SRCEPSG=2957 ZSCALE=0.3048 FILE={path}"));
        let a = args(line.strip_prefix("RD_LASIMPORT ").unwrap());
        assert_eq!((a.file.as_deref(), a.name.as_deref()), (Some(path.as_str()), Some("Drone EG")));
        // Header only ignores the rest.
        let mut d = LasDialog::default();
        let CommandStep::Dispatch(line) = submit(&mut d, &[("file", DialogValue::FilePath(path.clone())), ("action", choice(1)), ("cell", text("junk")), ("area", choice(1))]) else { panic!("{:?}", d.error) };
        assert_eq!(line, format!("RD_LASIMPORT INFO FILE={path}"));
        // Pick: the corners are asked here, then the BOX= line goes.
        let mut d = LasDialog::default();
        assert!(matches!(submit(&mut d, &[("file", DialogValue::FilePath(path.clone())), ("area", choice(1)), ("cell", text("1"))]), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none() && d.prompt().contains("First corner"));
        assert!(matches!(d.on_point([1.0, 2.0, 0.0]), CommandStep::NeedPoint));
        let CommandStep::Dispatch(line) = d.on_point([3.0, 4.0, 0.0]) else { panic!() };
        assert_eq!(line, format!("RD_LASIMPORT BOX=1.000,2.000,3.000,4.000 CELL=1 FILE={path}"));
        // Refused values keep the dialog open with what was typed.
        let mut d = LasDialog::default();
        for (values, why) in [
            (vec![("cell", text("1"))], "choose a LAS or LAZ file"),
            (vec![("file", DialogValue::FilePath(path.clone())), ("cell", text("0"))], "CELL=0"),
            (vec![("file", DialogValue::FilePath(path.clone())), ("cell", text("")), ("classes", choice(2)), ("classlist", text(""))], "list the class numbers"),
            (vec![("file", DialogValue::FilePath(path.clone())), ("classes", choice(0)), ("area", choice(2)), ("box", text(""))], "Box: give"),
            (vec![("file", DialogValue::FilePath(path.clone())), ("area", choice(0)), ("name", text("a=b"))], "no = or #"),
            (vec![("file", DialogValue::FilePath(format!("{path}.gone"))), ("name", text(""))], "no such file"),
            (vec![("file", DialogValue::FilePath(format!("{}/x CELL=2 y.las", dir.path().display())))], "can't carry the file"),
        ] {
            assert!(matches!(submit(&mut d, &values), CommandStep::NeedPoint), "{why}");
            assert!(d.error.as_deref().unwrap().contains(why), "{why}: {:?}", d.error);
            assert!(d.modal_dialog().is_some());
        }
        // Cancel closes it.
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }
}
