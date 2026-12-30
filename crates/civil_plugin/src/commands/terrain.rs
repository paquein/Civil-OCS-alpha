//! `RD_TERRAIN`: online terrain (a DEM) for an area, read as Cloud
//! Optimized GeoTIFF windows, resampled onto a grid in the project's
//! coordinate system and saved as a grid surface (what `RD_SURFGRID`
//! makes) or added as DEM points to a points surface (what `RD_SURFDEM`
//! does). Sources: NRCan CanElevation HRDEM/MRDEM through its STAC API,
//! Copernicus GLO-30 on AWS open data, or a GeoTIFF/COG of your own. A
//! sidecar under `<project>/terrain/` records source, terms, date,
//! extent, cell and vertical datum. No vertical datum conversion is done:
//! the message says which datum the heights are in.

use super::imagery::{parse_box, project_crs, project_extent, Area};
use super::*;
use crate::terrain::{self as trn, Kind, LayerRecord, Sidecar, SourceDef, SOURCES, STAC_API, STAC_ASSET};
use civil_engine::surface::DEM_MAX_POINTS;
use civil_engine::surface::{Definition, DrawingObjects, GridData, ObjectKind, SurfaceData};
use civil_geo::crs::{transform_bbox, Crs};
use civil_geo::geotiff::GeoTiff;
use civil_geo::resample::TargetGrid;
use civil_geo::terrain::{self as geo, DemFetch, DemLayer, HttpDem, TiffLayer};
use civil_geo::BBox;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use std::time::{Duration, Instant};

/// The most grid nodes a terrain surface may have (each is a vertex,
/// each cell two triangles). The default `CELL=` is raised to stay under
/// it; a typed `CELL=` over it is refused with the one that fits.
pub const MAX_NODES: usize = 1_000_000;

const DEFAULT_TIMEOUT: u64 = 300;

#[derive(Debug, Clone, PartialEq)]
enum Action {
    Fetch,
    List,
    Sources,
    Dialog,
}

/// Where the elevations come from.
#[derive(Debug, Clone, PartialEq)]
enum Pick {
    /// Best for the area: HRDEM then MRDEM in Canada, Copernicus elsewhere.
    Auto,
    /// One built-in source by id.
    Source(String),
    /// A local GeoTIFF.
    File(String),
    /// A COG by URL.
    Url(String),
}

/// The typed `RD_TERRAIN` arguments.
#[derive(Debug, Clone, PartialEq)]
struct TerrainArgs {
    action: Action,
    pick: Pick,
    /// `SRCEPSG=`: the CRS of a custom file/URL, when its GeoKeys name none.
    src_epsg: Option<u32>,
    area: Area,
    cell: Option<f64>,
    name: Option<String>,
    /// `POINTS=<surface>`: add as DEM points to this points surface.
    points: Option<String>,
    timeout: u64,
    cache: bool,
}

fn terrain_args(args: &str) -> Result<TerrainArgs, String> {
    let (opts, hex, rest) = split_args(args);
    if hex.is_some() {
        return Err("RD_TERRAIN takes no picked entity".into());
    }
    let mut a = TerrainArgs {
        action: if args.trim().is_empty() { Action::Dialog } else { Action::Fetch },
        pick: Pick::Auto,
        src_epsg: None,
        area: Area::Project { margin: None },
        cell: None,
        name: None,
        points: None,
        timeout: DEFAULT_TIMEOUT,
        cache: true,
    };
    let (mut margin, mut boxed) = (None, None);
    let mut picks = 0;
    for (k, v) in &opts {
        match k.as_str() {
            "SOURCE" => {
                if v.eq_ignore_ascii_case("auto") {
                    a.pick = Pick::Auto;
                } else {
                    trn::find_source(v).ok_or_else(|| format!("SOURCE={v}: not a source. Known: auto, {}", SOURCES.iter().map(|s| s.id).collect::<Vec<_>>().join(", ")))?;
                    a.pick = Pick::Source(v.to_ascii_lowercase());
                }
                picks += 1;
            }
            "FILE" => {
                if v.is_empty() {
                    return Err("FILE=: give the GeoTIFF's path".into());
                }
                // `_` is typed for a space, but a real file with `_` in its path
                // (`C:\Users\jo_doe\...`, `/home/jo_doe/...`) is taken as it is.
                a.pick = Pick::File(if std::path::Path::new(v).is_file() { v.to_owned() } else { v.replace('_', " ") });
                picks += 1;
            }
            "URL" => {
                if !(v.starts_with("http://") || v.starts_with("https://") || (cfg!(test) && v.starts_with("mem://"))) {
                    return Err(format!("URL={v}: must start with http:// or https://"));
                }
                a.pick = Pick::Url(v.clone());
                picks += 1;
            }
            "SRCEPSG" => {
                let e: u32 = v.parse().map_err(|_| format!("SRCEPSG={v}: an EPSG code, a whole number"))?;
                Crs::from_epsg(e).map_err(|e| format!("SRCEPSG={v}: {e}"))?;
                a.src_epsg = Some(e);
            }
            "CELL" => {
                let c: f64 = v.parse().map_err(|_| format!("CELL={v}: metres, a number"))?;
                if !(c > 0.0) || !c.is_finite() {
                    return Err(format!("CELL={v}: metres, above 0"));
                }
                a.cell = Some(c);
            }
            "MARGIN" => {
                let m: f64 = v.parse().map_err(|_| format!("MARGIN={v}: metres, a number"))?;
                if !(m >= 0.0) || !m.is_finite() {
                    return Err(format!("MARGIN={v}: metres, 0 or more"));
                }
                margin = Some(m);
            }
            "BOX" => boxed = Some(parse_box(v)?),
            "NAME" => {
                if v.is_empty() {
                    return Err("NAME=: give a name".into());
                }
                a.name = Some(v.replace('_', " "));
            }
            "POINTS" => {
                if v.is_empty() {
                    return Err("POINTS=: name the points surface to add to".into());
                }
                a.points = Some(v.replace('_', " "));
            }
            "TIMEOUT" => {
                let t: u64 = v.parse().map_err(|_| format!("TIMEOUT={v}: seconds, a whole number"))?;
                if t == 0 {
                    return Err("TIMEOUT=0: at least 1 second".into());
                }
                a.timeout = t;
            }
            "CACHE" => {
                a.cache = match v.to_ascii_lowercase().as_str() {
                    "on" | "yes" | "1" => true,
                    "off" | "no" | "0" => false,
                    _ => return Err(format!("CACHE={v}: on or off")),
                }
            }
            _ => return Err(format!("Unknown option '{k}' (SOURCE, FILE, URL, SRCEPSG, BOX, MARGIN, CELL, NAME, POINTS, TIMEOUT, CACHE)")),
        }
    }
    let words: Vec<&str> = rest.split_whitespace().collect();
    let mut pick = false;
    match words.split_first() {
        None => {}
        Some((w, tail)) if w.eq_ignore_ascii_case("LIST") && tail.is_empty() => a.action = Action::List,
        Some((w, tail)) if w.eq_ignore_ascii_case("SOURCES") && tail.is_empty() => a.action = Action::Sources,
        Some((w, tail)) if w.eq_ignore_ascii_case("PICK") && tail.is_empty() => pick = true,
        Some(_) => return Err(format!("'{rest}': not an option. RD_TERRAIN [SOURCE=auto|hrdem|mrdem|copernicus | FILE=<geotiff> | URL=<cog>] [SRCEPSG=<code>] [BOX=e1,n1,e2,n2|PICK|MARGIN=<m>] [CELL=<m>] [NAME=<name>] [POINTS=<surface>], or LIST, SOURCES")),
    }
    if matches!(a.action, Action::List | Action::Sources) && !opts.is_empty() {
        return Err(format!("{} takes no options", words[0].to_ascii_uppercase()));
    }
    if picks > 1 {
        return Err("SOURCE=, FILE= and URL=: give one".into());
    }
    if a.src_epsg.is_some() && !matches!(a.pick, Pick::File(_) | Pick::Url(_)) {
        return Err("SRCEPSG= goes with FILE= or URL= (the built-in sources know their system)".into());
    }
    if boxed.is_some() && pick {
        return Err("BOX= and PICK: give one".into());
    }
    if (boxed.is_some() || pick) && margin.is_some() {
        return Err("MARGIN= goes with the project extent, not BOX= or PICK".into());
    }
    if let Some(n) = &a.name {
        if n.contains(['/', '\\']) {
            return Err(format!("NAME={n}: no slashes"));
        }
    }
    a.area = match (boxed, pick) {
        (Some(b), _) => Area::Box(b),
        (None, true) => Area::Pick,
        (None, false) => Area::Project { margin },
    };
    Ok(a)
}

/// `RD_TERRAIN`: see the module docs and `docs/HELP.md`.
pub fn terrain(host: &mut dyn HostApi, args: &str) {
    let a = terrain_args(args).unwrap_or_else(|_| TerrainArgs { timeout: DEFAULT_TIMEOUT, ..dummy() });
    let fetch = HttpDem::new(Duration::from_secs(a.timeout.min(120)));
    terrain_with(host, args, &fetch);
}

fn dummy() -> TerrainArgs {
    TerrainArgs { action: Action::Fetch, pick: Pick::Auto, src_epsg: None, area: Area::Project { margin: None }, cell: None, name: None, points: None, timeout: DEFAULT_TIMEOUT, cache: true }
}

/// [`terrain`] with the data source given, so tests stay offline.
fn terrain_with(host: &mut dyn HostApi, args: &str, fetch: &dyn DemFetch) {
    report(host, |host| {
        let a = terrain_args(args)?;
        let p = project::current(host)?;
        match &a.action {
            Action::Dialog => {
                host.start_interactive(crate::commands::polished(Box::new(TerrainDialog::new(&p).checked(&p))));
                Ok(())
            }
            Action::List => list(host, &p),
            Action::Sources => sources(host),
            Action::Fetch if a.area == Area::Pick => {
                // The picks belong to this command, never to a dispatched line.
                host.start_interactive(crate::commands::polished(Box::new(PickBox { line: line_without_pick(args), first: None })));
                Ok(())
            }
            Action::Fetch => {
                // The coordinate system first: without one nothing else matters.
                project_crs(&p)?;
                let area = match &a.area {
                    Area::Box(b) => *b,
                    Area::Pick => unreachable!(),
                    Area::Project { margin } => {
                        let b = project_extent(&p)?;
                        let m = margin.unwrap_or_else(|| (b.width().max(b.height()) * 0.1).max(50.0));
                        b.buffered(m)
                    }
                };
                fetch_terrain(host, &p, &a, area, fetch)
            }
        }
    });
}

fn line_without_pick(args: &str) -> String {
    args.split_whitespace().filter(|w| !w.eq_ignore_ascii_case("PICK")).collect::<Vec<_>>().join(" ")
}

/// Two corners picked in the drawing, then the typed `BOX=` form.
struct PickBox {
    line: String,
    first: Option<[f64; 2]>,
}

impl InteractiveCommand for PickBox {
    fn prompt(&self) -> String {
        match self.first {
            None => "RD_TERRAIN  First corner of the terrain area:".into(),
            Some(_) => "RD_TERRAIN  Opposite corner (if it locks to a line, turn Ortho off with F8):".into(),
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

fn box_line(line: &str, a: [f64; 2], b: [f64; 2]) -> String {
    let sep = if line.is_empty() { "" } else { " " };
    format!("RD_TERRAIN {line}{sep}BOX={:.3},{:.3},{:.3},{:.3}", a[0], a[1], b[0], b[1])
}

/// One COG to read, in order of preference.
struct LayerPlan {
    label: String,
    url: String,
    crs: Option<Crs>,
    /// The built-in source it belongs to (`None`: custom).
    source: Option<&'static SourceDef>,
}

/// The layers for the built-in sources `defs`, in order, over `lonlat`.
fn plan_sources(defs: &[&'static SourceDef], lonlat: &BBox, fetch: &dyn DemFetch, cache: bool, notes: &mut Vec<String>) -> Result<Vec<LayerPlan>, String> {
    let mut out = Vec::new();
    for def in defs {
        match def.kind {
            Kind::Stac(collections) => {
                let url = geo::stac_search_url(STAC_API, collections, lonlat, 200);
                let text = match cache.then(|| trn::stac_cached(&url)).flatten() {
                    Some(t) => t,
                    None => {
                        let t = fetch.get_text(&url).map_err(|e| format!("searching NRCan CanElevation for {}: {e}", def.label))?;
                        if cache {
                            trn::stac_store(&url, &t);
                        }
                        t
                    }
                };
                let mut items = geo::parse_stac_search(&text, STAC_ASSET).map_err(|e| format!("NRCan CanElevation search: {e}"))?;
                // The STAC bbox is the item's whole extent: keep the ones that meet the area.
                items.retain(|i| i.bbox.is_none_or(|b| b.intersection(lonlat).is_some()));
                let mut n = 0;
                for c in collections {
                    let mut mine: Vec<_> = items.iter().filter(|i| i.collection == *c).collect();
                    // Newest first within a collection (the latest lidar wins).
                    mine.sort_by(|a, b| b.datetime.cmp(&a.datetime));
                    for i in mine {
                        out.push(LayerPlan { label: format!("{} {}", i.collection, i.id), url: i.url.clone(), crs: i.epsg.and_then(|e| Crs::from_epsg(e).ok()), source: Some(def) });
                        n += 1;
                    }
                }
                if n == 0 {
                    notes.push(format!("{}: nothing catalogued over the area", def.label));
                }
            }
            Kind::Copernicus => {
                for t in geo::copernicus_tiles(lonlat) {
                    out.push(LayerPlan { label: t.name.clone(), url: t.url, crs: Some(Crs::wgs84()), source: Some(def) });
                }
            }
        }
    }
    Ok(out)
}

/// The grid cell: `CELL=`, else the finest native cell of the planned
/// layers raised until the grid fits [`MAX_NODES`].
fn choose_cell(typed: Option<f64>, native: f64, area: &BBox, unit: f64) -> Result<f64, String> {
    let fits = |cell: f64| -> bool { TargetGrid::covering(area, cell / unit).map(|g| g.len() <= MAX_NODES).unwrap_or(false) };
    let smallest_fit = || {
        let mut c = civil_geo::imagery::round_up_2sig((area.width() * unit * area.height() * unit / MAX_NODES as f64).sqrt() * 1.001);
        while !fits(c) {
            c = civil_geo::imagery::round_up_2sig(c * 1.05);
        }
        c
    };
    match typed {
        Some(c) => {
            if !fits(c) {
                return Err(format!(
                    "CELL={c} over this area ({:.0} × {:.0} m) is more than {MAX_NODES} grid nodes; use CELL={} or more",
                    area.width() * unit,
                    area.height() * unit,
                    smallest_fit().max(c)
                ));
            }
            Ok(c)
        }
        None => Ok(if fits(native) { native } else { smallest_fit() }),
    }
}

/// Fetch, merge, save and draw one terrain surface (or DEM point set).
fn fetch_terrain(host: &mut dyn HostApi, p: &Project, a: &TerrainArgs, area: BBox, fetch: &dyn DemFetch) -> Result<(), String> {
    let (epsg, crs) = project_crs(p)?;
    let unit = crs.to_meter();
    let lonlat = transform_bbox(&crs, &Crs::wgs84(), &area, 16).map_err(|e| format!("the area cannot be converted to lon/lat: {e}"))?;
    let (lon, lat) = lonlat.center();
    // Which points surface takes the data, before any fetching.
    let target = match &a.points {
        Some(n) => {
            let s = p.surface(n)?;
            if !matches!(s.definition, Definition::Points { .. }) {
                return Err(format!("Surface '{}' isn't made from points; POINTS= adds DEM points to those only. Leave POINTS= out for a new grid surface.", s.name));
            }
            Some(s)
        }
        None => None,
    };
    let mut notes = Vec::new();
    let started = Instant::now();
    let deadline = started + Duration::from_secs(a.timeout);
    let custom_crs = a.src_epsg.map(|e| Crs::from_epsg(e).map_err(|e| e.to_string())).transpose()?;
    let (plans, defs): (Vec<LayerPlan>, Vec<&'static SourceDef>) = match &a.pick {
        Pick::Auto => {
            let defs = trn::choose_default(lon, lat);
            (plan_sources(&defs, &lonlat, fetch, a.cache, &mut notes)?, defs)
        }
        Pick::Source(id) => {
            let def = trn::find_source(id).ok_or_else(|| format!("SOURCE={id}: not a source"))?;
            if !def.covers(lon, lat) {
                return Err(format!("SOURCE={id} ({}) does not cover the area (lon {lon:.3}, lat {lat:.3}); SOURCE=copernicus is worldwide", def.label));
            }
            (plan_sources(&[def], &lonlat, fetch, a.cache, &mut notes)?, vec![def])
        }
        Pick::File(path) => {
            let label = std::path::Path::new(path).file_name().map_or(path.clone(), |f| f.to_string_lossy().into_owned());
            (vec![LayerPlan { label, url: path.clone(), crs: custom_crs.clone(), source: None }], Vec::new())
        }
        Pick::Url(url) => (vec![LayerPlan { label: url.rsplit('/').next().unwrap_or(url).to_string(), url: url.clone(), crs: custom_crs.clone(), source: None }], Vec::new()),
    };
    if plans.is_empty() {
        return Err(format!("no terrain catalogued over the area (lon {lon:.3}, lat {lat:.3}): {}", notes.join("; ")));
    }
    // A file of your own is opened now: its pixel is the default cell. The
    // online ones are opened as the merge needs them (a province-wide
    // mosaic's header is tens of megabytes, so a fill-in nobody needs is
    // never fetched).
    let mut custom_layer: Option<Box<dyn DemLayer>> = match &a.pick {
        Pick::File(path) => {
            let p = std::path::Path::new(path);
            if !p.is_file() {
                return Err(format!("FILE={path}: no such file"));
            }
            let tiff = GeoTiff::open_path(p).map_err(|e| format!("{}: {e}", plans[0].label))?;
            Some(Box::new(TiffLayer { tiff, crs: custom_crs.clone(), label: plans[0].label.clone() }))
        }
        Pick::Url(url) => Some(fetch.open_tiff(url, &plans[0].label, custom_crs.clone()).map_err(|e| format!("{}: {e}", plans[0].label))?.ok_or_else(|| format!("URL={url}: the server has no such file (HTTP 404)"))?),
        _ => None,
    };
    // The cell: the finest native cell among the sources, or the file's pixel in metres.
    let native = match defs.iter().map(|d| d.native_cell).fold(f64::INFINITY, f64::min) {
        n if n.is_finite() => n,
        _ => {
            let px = custom_layer.as_ref().map_or(1.0, |l| l.pixel_size());
            // A geographic file: degrees to metres at the area's latitude.
            let m = if px < 0.01 { px * 111_320.0 * lat.to_radians().cos().max(0.1) } else { px * custom_crs.as_ref().map_or(1.0, |c| c.to_meter()) };
            civil_geo::imagery::round_up_2sig(m.max(0.1))
        }
    };
    let cell = choose_cell(a.cell, native, &area, unit)?;
    let grid = TargetGrid::covering(&area, cell / unit).map_err(|e| e.to_string())?;
    let labels: Vec<String> = if defs.is_empty() { plans.iter().map(|r| r.label.clone()).collect() } else { defs.iter().map(|d| d.label.to_string()).collect() };
    host.push_info(&format!(
        "Civil-OCS: terrain from {}: {} for {:.0} × {:.0} m at {cell} m ({} × {} nodes)…",
        labels.join(", "),
        plural(plans.len(), "catalogued file"),
        area.width() * unit,
        area.height() * unit,
        grid.ncols,
        grid.nrows
    ));
    let merged = geo::merge_lazy(
        &grid,
        &crs,
        &plans,
        |plan| match custom_layer.take() {
            Some(l) => Ok(Some(l)),
            None => fetch.open_tiff(&plan.url, &plan.label, plan.crs.clone()),
        },
        |done, total| {
            if total >= 3 && done < total {
                host.push_info(&format!("Civil-OCS: {done} of {total} files…"));
            }
            Instant::now() <= deadline
        },
    )
    .map_err(|e| format!("reading terrain: {e}"))?;
    if merged.stopped {
        return Err(format!("timed out after {} s with {} of {} files read; raise TIMEOUT=, shrink the area or use a larger CELL=", a.timeout, plans.len() - merged.skipped.len(), plans.len()));
    }
    let absent = merged.absent.len();
    if absent == plans.len() {
        return Err(format!(
            "none of the {} exists on the server (the area may be open sea){}",
            plural(plans.len(), "source file"),
            if notes.is_empty() { String::new() } else { format!("; {}", notes.join("; ")) }
        ));
    }
    // The files that gave nodes, in order, and the source each belongs to.
    let mut records: Vec<LayerRecord> = Vec::new();
    let mut owners: Vec<Option<&'static SourceDef>> = Vec::new();
    for (plan, n) in plans.iter().zip(&merged.nodes) {
        if *n > 0 {
            records.push(LayerRecord { label: plan.label.clone(), url: plan.url.clone(), nodes: *n });
            owners.push(plan.source);
        }
    }
    let with_data = grid.len() - merged.missing;
    if with_data == 0 {
        return Err(format!(
            "no elevation data over the area from {}: every node is NODATA{}{}",
            labels.join(", "),
            if absent > 0 { format!(" ({} not on the server)", plural(absent, "file")) } else { String::new() },
            if notes.is_empty() { String::new() } else { format!("; {}", notes.join("; ")) }
        ));
    }
    // The source that supplied most nodes names the surface.
    let main: Option<&'static SourceDef> = {
        let mut best: Option<(&'static SourceDef, usize)> = None;
        for d in &defs {
            let n: usize = owners.iter().zip(&records).filter(|(o, _)| o.is_some_and(|o| std::ptr::eq(o, *d))).map(|(_, r)| r.nodes).sum();
            if n > 0 && best.is_none_or(|(_, bn)| n > bn) {
                best = Some((d, n));
            }
        }
        best.map(|(d, _)| d)
    };
    let used: Vec<&'static SourceDef> = defs.iter().copied().filter(|d| owners.iter().any(|o| o.is_some_and(|o| std::ptr::eq(o, *d)))).collect();
    let (source_id, source_label, attribution, licence, vertical_datum, grade) = match main {
        Some(_) => (
            used.iter().map(|d| d.id).collect::<Vec<_>>().join("+"),
            used.iter().map(|d| d.label).collect::<Vec<_>>().join(", "),
            used.iter().map(|d| d.attribution).collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(" / "),
            used.iter().map(|d| d.licence).collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(" / "),
            used.iter().map(|d| d.vertical_datum).collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(" / "),
            used.iter().map(|d| d.grade).collect::<Vec<_>>().join("; "),
        ),
        None => (
            "custom".to_string(),
            records[0].label.clone(),
            "custom source: check and credit its owner".to_string(),
            "custom source: its own terms apply".to_string(),
            "as in the file (not stated: check its metadata)".to_string(),
            "as good as the file".to_string(),
        ),
    };
    let name = a.name.clone().unwrap_or_else(|| format!("Terrain {}", main.map_or("custom".to_string(), |d| d.id.to_ascii_uppercase())));
    let stamp = super::project_io::utc_stamp();
    let fetched = format!("{} {} UTC", stamp.date, stamp.time);
    let ext = grid.bbox();
    let mut sidecar = Sidecar {
        name: name.clone(),
        surface: name.clone(),
        source: source_id,
        source_label: source_label.clone(),
        layers: records,
        attribution: attribution.clone(),
        licence: licence.clone(),
        vertical_datum: vertical_datum.clone(),
        fetched: fetched.clone(),
        epsg,
        extent: [ext.min_x, ext.min_y, ext.max_x, ext.max_y],
        cell,
        ncols: grid.ncols,
        nrows: grid.nrows,
        nodes_with_data: with_data,
        nodes_missing: merged.missing,
        as_points: target.is_some(),
    };
    let per_layer: Vec<String> = sidecar.layers.iter().map(|r| format!("{} {}", r.label, r.nodes)).collect();
    let secs = started.elapsed().as_secs_f64();
    match target {
        None => {
            if let Some(old) = p.surfaces().into_iter().find(|s| s.name.eq_ignore_ascii_case(&name)) {
                return Err(format!("Surface '{}' already exists; give another name: RD_TERRAIN NAME=<name> …", old.name));
            }
            let g = GridData { ncols: grid.ncols, nrows: grid.nrows, x0: grid.x0, y0: grid.y0, dx: grid.dx, dy: grid.dy, step: 1, z: merged.z };
            let (mut s, _, _) = SurfaceData::build(&name, Definition::Grid { grid: g }, &Default::default()).map_err(|e| format!("building the grid surface: {e}"))?;
            s.desc = Some(format!("Terrain from {source_label}, {cell} m grid, heights in {vertical_datum}, fetched {fetched}"));
            p.save_surface(&s)?;
            sidecar.save(&p.dir)?;
            host.push_undo(&undo_cmd("RD_TERRAIN"));
            draw_surface(host, p, &s);
            host.bump_geometry();
            host.set_dirty();
            let (lo, hi) = s.tin.z_range();
            host.push_info(&format!(
                "Civil-OCS: grid surface '{name}' from {source_label}: {} × {} nodes at {cell} m, {with_data} with data{}; {} triangles, elevation {lo:.2} to {hi:.2}; layers: {}; saved terrain/{}.json in {secs:.1} s.",
                grid.ncols,
                grid.nrows,
                if merged.missing > 0 { format!(" ({} without: holes)", merged.missing) } else { String::new() },
                s.tin.triangles.len(),
                per_layer.join(", "),
                trn::safe_name(&name)
            ));
        }
        Some(s) => {
            if with_data > DEM_MAX_POINTS {
                let fit = civil_geo::imagery::round_up_2sig(cell * (with_data as f64 / DEM_MAX_POINTS as f64).sqrt() * 1.01);
                return Err(format!("{with_data} DEM points at CELL={cell}, over the limit of {DEM_MAX_POINTS} for a points surface; use CELL={fit} or more, or leave POINTS= out for a grid surface"));
            }
            let Definition::Points { groups, breaklines, contours, mut objects, max_length, max_angle } = s.definition.clone() else { unreachable!() };
            let mut pts = Vec::with_capacity(with_data);
            for r in 0..grid.nrows {
                for c in 0..grid.ncols {
                    if let Some(z) = merged.z[r * grid.ncols + c] {
                        let (x, y) = grid.node(r, c);
                        pts.push([y, x, z]);
                    }
                }
            }
            objects.push(DrawingObjects { kind: ObjectKind::Dem, points: pts, edges: Vec::new(), source: Some(format!("RD_TERRAIN {source_label}, {cell} m, {vertical_datum}, {fetched}")) });
            let def = Definition::Points { groups, breaklines, contours, objects, max_length, max_angle };
            let with = SurfaceData { definition: def, ..s.clone() };
            let n = rebuild_surface(host, p, &with, s.boundaries.clone(), s.edits.clone())?;
            p.save_surface(&n)?;
            sidecar.surface = n.name.clone();
            sidecar.save(&p.dir)?;
            host.push_undo(&undo_cmd("RD_TERRAIN"));
            draw_surface(host, p, &n);
            refresh_surface_profiles(host, p, &n);
            host.bump_geometry();
            host.set_dirty();
            host.push_info(&format!(
                "Civil-OCS: surface '{}': added {} from {source_label} ({} × {} nodes at {cell} m{}); {} triangles; layers: {}; saved terrain/{}.json in {secs:.1} s.",
                n.name, plural(with_data, "DEM point"),
                grid.ncols,
                grid.nrows,
                if merged.missing > 0 { format!(", {} without data", merged.missing) } else { String::new() },
                n.tin.triangles.len(),
                per_layer.join(", "),
                trn::safe_name(&name)
            ));
        }
    }
    for n in &notes {
        host.push_info(&format!("Civil-OCS: note: {n}."));
    }
    host.push_info(&format!(
        "Civil-OCS: heights are {vertical_datum}. No vertical datum conversion is done: survey data in another vertical datum (CGVD28, ellipsoidal GNSS heights, a local benchmark) can be off by metres against this surface. Accuracy: {grade}."
    ));
    host.push_info(&format!("Civil-OCS: attribution: {attribution}. Terms: {licence}."));
    Ok(())
}

fn list(host: &mut dyn HostApi, p: &Project) -> Result<(), String> {
    let all = Sidecar::list(&p.dir);
    if all.is_empty() {
        host.push_info(&say_the_buttons(&format!("Civil-OCS: project '{}' has no terrain surfaces yet. RD_TERRAIN fetches one.", p.name)));
        return Ok(());
    }
    host.push_output(&format!("Civil-OCS: {} in project '{}':", plural(all.len(), "terrain record"), p.name));
    for s in &all {
        host.push_output(&format!(
            "  {}: {}{} from {}, {} × {} nodes at {} m, {} with data, heights {}, fetched {}, EPSG:{}, extent {:.1},{:.1} to {:.1},{:.1}",
            s.name,
            if s.as_points { "DEM points in surface " } else { "grid surface " },
            s.surface,
            s.source_label,
            s.ncols,
            s.nrows,
            s.cell,
            s.nodes_with_data,
            s.vertical_datum,
            s.fetched,
            s.epsg,
            s.extent[0],
            s.extent[1],
            s.extent[2],
            s.extent[3]
        ));
    }
    Ok(())
}

fn sources(host: &mut dyn HostApi) -> Result<(), String> {
    host.push_output(&say_the_buttons("Civil-OCS: terrain sources (RD_TERRAIN SOURCE=<id>; without SOURCE=, HRDEM then MRDEM in Canada, Copernicus elsewhere):"));
    for s in SOURCES {
        host.push_output(&format!("  {}: {}; {} m; heights {}; {}", s.id, s.label, s.native_cell, s.vertical_datum, s.grade));
        host.push_output(&format!("      attribution: {}. Terms: {}.", s.attribution, s.licence));
    }
    host.push_output("  FILE=<path> or URL=<cog>: your own GeoTIFF (its GeoKeys give the system, or SRCEPSG=<code>); its own terms and vertical datum apply.");
    Ok(())
}

/// The bare `RD_TERRAIN` dialog. OK builds the typed line and dispatches
/// it; "pick two corners" asks for them here first, so a dispatched line
/// never starts a pick.
struct TerrainDialog {
    /// 0 automatic, 1..=SOURCES built-in, SOURCES+1 custom file/URL.
    source: usize,
    custom: String,
    src_epsg: String,
    /// 0 project extent, 1 pick, 2 box.
    area: usize,
    boxed: String,
    margin: String,
    cell: String,
    name: String,
    /// 0 new grid surface, else `points_surfaces[target - 1]`.
    target: usize,
    points_surfaces: Vec<String>,
    /// Every surface's name: the suggested name is none of them.
    taken: Vec<String>,
    error: Option<String>,
    picking: Option<(String, Option<[f64; 2]>)>,
    closed: bool,
    /// The project has no coordinate system: Fetch is refused here.
    no_crs: bool,
}

impl TerrainDialog {
    /// The dialog as the button opens it: it knows whether the project
    /// can place a terrain at all.
    fn checked(mut self, p: &Project) -> Self {
        self.no_crs = p.coord_system().is_none();
        self
    }

    /// The name the dialog suggests (user, 2026-11-25: a real, free name):
    /// `Terrain <SOURCE>` for a chosen source, `Terrain` for Automatic (its
    /// source is known only when fetched), `Terrain custom` for a file or URL.
    fn suggestion(&self) -> String {
        let base = match self.source {
            0 => "Terrain".to_string(),
            s if s <= SOURCES.len() => format!("Terrain {}", SOURCES[s - 1].id.to_ascii_uppercase()),
            _ => "Terrain custom".to_string(),
        };
        unique_name(&base, &self.taken)
    }

    fn new(p: &Project) -> Self {
        let surfaces = p.surfaces();
        let points_surfaces = surfaces.iter().filter(|s| matches!(s.definition, Definition::Points { .. })).map(|s| s.name.clone()).collect();
        let taken = surfaces.into_iter().map(|s| s.name).collect();
        let mut d = Self {
            source: 0,
            custom: String::new(),
            src_epsg: String::new(),
            area: 0,
            boxed: String::new(),
            margin: String::new(),
            cell: String::new(),
            name: String::new(),
            target: 0,
            points_surfaces,
            taken,
            error: None,
            picking: None,
            closed: false,
            no_crs: false,
        };
        d.name = d.suggestion();
        d
    }

    fn source_options() -> Vec<String> {
        let mut v = vec!["Automatic: HRDEM then MRDEM in Canada, Copernicus GLO-30 elsewhere".to_string()];
        v.extend(SOURCES.iter().map(|s| s.label.to_string()));
        v.push("Custom GeoTIFF file or COG URL (below)".into());
        v
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Online Terrain").width(580.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not fetched: {e}"), align_h: None });
        }
        let options = Self::source_options();
        let mut targets = vec!["New grid surface".to_string()];
        targets.extend(self.points_surfaces.iter().map(|n| format!("Add as DEM points to '{n}'")));
        d.with_control(DialogControl::InfoText {
            text: name_the_buttons("Fetches a digital elevation model for the area from an online source, reads only the window needed, resamples it onto a grid in the project's coordinate system (RD_COORDSYS) and makes a grid surface from it (or adds DEM points to a points surface). The source's vertical datum is stated and not converted. HRDEM lidar (1–2 m) is design grade where it covers; MRDEM and Copernicus (30 m) are for route studies and concept design."
                ),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "source".into(), label: "Source:".into(), options: options.clone(), default_index: self.source.min(options.len() - 1) })
        .with_control(DialogControl::Text { id: "custom".into(), label: "Custom GeoTIFF path or COG URL:".into(), default: self.custom.clone() })
        .with_control(DialogControl::Text { id: "srcepsg".into(), label: "Its EPSG code (blank: from the file):".into(), default: self.src_epsg.clone() })
        .with_control(DialogControl::Choice {
            id: "area".into(),
            label: "Area:".into(),
            options: vec!["Project extent (points, alignments, surfaces) plus a margin".into(), "Pick two corners in the drawing".into(), "Box below".into()],
            default_index: self.area,
        })
        .with_control(DialogControl::Text { id: "margin".into(), label: "Margin around the project (m, blank: 10 %):".into(), default: self.margin.clone() })
        .with_control(DialogControl::Text { id: "box".into(), label: "Box e1,n1,e2,n2:".into(), default: self.boxed.clone() })
        .with_control(DialogControl::Text { id: "cell".into(), label: format!("Grid cell (m, blank: the source's, raised to fit {MAX_NODES} nodes):"), default: self.cell.clone() })
        .with_control(DialogControl::Text { id: "name".into(), label: "Surface name:".into(), default: self.name.clone() })
        .with_control(DialogControl::Choice { id: "target".into(), label: "Make:".into(), options: targets.clone(), default_index: self.target.min(targets.len() - 1) })
        .submit_label("Fetch")
    }

    /// Keep the values, then the line to dispatch (or, for a pick, the
    /// line without its BOX=), or why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let suggested = self.suggestion();
        for (id, field) in [("source", &mut self.source), ("area", &mut self.area), ("target", &mut self.target)] {
            if let Some(DialogValue::Choice { index, .. }) = values.get(id) {
                *field = *index;
            }
        }
        for (id, field) in [("custom", &mut self.custom), ("srcepsg", &mut self.src_epsg), ("margin", &mut self.margin), ("box", &mut self.boxed), ("cell", &mut self.cell), ("name", &mut self.name)] {
            match values.get(id) {
                Some(DialogValue::Text(t)) => *field = t.trim().to_owned(),
                Some(DialogValue::Number(x)) => *field = x.to_string(),
                _ => {}
            }
        }
        // The suggested name left as it was follows the source chosen.
        if self.name == suggested {
            self.name = self.suggestion();
        }
        let mut words: Vec<String> = Vec::new();
        if self.source == SOURCES.len() + 1 {
            if self.custom.is_empty() {
                return Err("Custom source: give the GeoTIFF path or COG URL".into());
            }
            if self.custom.contains(char::is_whitespace) {
                return Err("Custom source: no spaces in the path or URL (the typed line can't carry them; write _ for a space in a path)".into());
            }
            words.push(if self.custom.starts_with("http://") || self.custom.starts_with("https://") { format!("URL={}", self.custom) } else { format!("FILE={}", self.custom) });
            if !self.src_epsg.is_empty() {
                words.push(format!("SRCEPSG={}", self.src_epsg));
            }
        } else if self.source >= 1 {
            words.push(format!("SOURCE={}", SOURCES[self.source - 1].id));
        } else {
            // Always explicit: a bare RD_TERRAIN would open this dialog again.
            words.push("SOURCE=auto".into());
        }
        match self.area {
            2 => {
                if self.boxed.is_empty() {
                    return Err("Box: give e1,n1,e2,n2".into());
                }
                words.push(format!("BOX={}", self.boxed.replace(' ', "")));
            }
            0 if !self.margin.is_empty() => words.push(format!("MARGIN={}", self.margin)),
            _ => {}
        }
        if !self.cell.is_empty() {
            words.push(format!("CELL={}", self.cell));
        }
        // Adding DEM points to a points surface makes no new surface: no name.
        if !self.name.is_empty() && self.target == 0 {
            if self.name.contains(['=', '#']) {
                return Err(format!("Name '{}': no = or #", self.name));
            }
            words.push(format!("NAME={}", self.name.replace(' ', "_")));
        }
        if self.target >= 1 {
            let Some(n) = self.points_surfaces.get(self.target - 1) else { return Err("the points surface is gone".into()) };
            words.push(format!("POINTS={}", n.replace(' ', "_")));
        }
        let tail = words.join(" ");
        // The typed parser's own check on what OK would dispatch.
        let probe = if self.area == 1 { format!("{tail} BOX=0,0,1,1") } else { tail.clone() };
        terrain_args(probe.trim())?;
        if self.area == 1 {
            return Ok(tail);
        }
        Ok(format!("RD_TERRAIN {tail}").trim_end().to_string())
    }
}

impl InteractiveCommand for TerrainDialog {
    /// Hunt (pattern 1): the suggested name follows the source chosen in the open
    /// dialog. The line was right on OK, but the field went on showing the
    /// first suggestion. A name the user typed stays.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || !(super::dialog_rules::is_list_change(&event, &["source"])) {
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
            Some((_, None)) => "RD_TERRAIN  First corner of the terrain area:".into(),
            Some((_, Some(_))) => "RD_TERRAIN  Opposite corner (if it locks to a line, turn Ortho off with F8):".into(),
            None => match &self.error {
                Some(e) => format!("RD_TERRAIN  {e}. Fix the values:"),
                None => "RD_TERRAIN  Online terrain:".into(),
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
        let no_crs = self.no_crs;
        match self.take(&values).and_then(|line| if no_crs { Err(super::imagery::no_crs_refusal()) } else { Ok(line) }) {
            Ok(tail) if self.area == 1 => {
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
    use civil_engine::points::{CogoPoint, PointStore};
    use civil_geo::terrain::MemoryDem;
    use std::collections::HashMap;

    fn args(s: &str) -> TerrainArgs {
        terrain_args(s).unwrap()
    }

    #[test]
    fn typed_arguments() {
        assert_eq!(args("").action, Action::Dialog);
        let a = args("SOURCE=hrdem CELL=2.5 NAME=Site_EG POINTS=EG TIMEOUT=30 CACHE=off MARGIN=20");
        assert_eq!(a.action, Action::Fetch);
        assert_eq!(a.pick, Pick::Source("hrdem".into()));
        assert_eq!(a.cell, Some(2.5));
        assert_eq!(a.name.as_deref(), Some("Site EG"));
        assert_eq!(a.points.as_deref(), Some("EG"));
        assert!(a.timeout == 30 && !a.cache);
        assert_eq!(a.area, Area::Project { margin: Some(20.0) });
        assert_eq!(args("SOURCE=Auto").pick, Pick::Auto);
        assert_eq!(args("BOX=10,20,5,2").area, Area::Box(BBox::new(5.0, 2.0, 10.0, 20.0)));
        assert_eq!(args("PICK").area, Area::Pick);
        assert_eq!(args("LIST").action, Action::List);
        assert_eq!(args("sources").action, Action::Sources);
        assert_eq!(args("FILE=/tmp/a_b.tif SRCEPSG=2956").pick, Pick::File("/tmp/a b.tif".into()));
        assert_eq!(args("URL=https://h/x.tif").pick, Pick::Url("https://h/x.tif".into()));
        assert_eq!(args("URL=https://h/x.tif SRCEPSG=4326").src_epsg, Some(4326));
        for bad in [
            "CELL=0",
            "CELL=x",
            "BOX=1,2,3",
            "BOX=1,2,1,5",
            "PICK BOX=1,2,3,4",
            "MARGIN=5 PICK",
            "SOURCE=hrdem URL=https://h/x.tif",
            "SOURCE=srtm",
            "SRCEPSG=2956",
            "SRCEPSG=999999 FILE=a.tif",
            "URL=ftp://h/x.tif",
            "TIMEOUT=0",
            "CACHE=maybe",
            "LIST CELL=1",
            "junk",
            "NAME=a/b",
            "POINTS=",
            "#1A",
            "WHAT=1",
        ] {
            assert!(terrain_args(bad).is_err(), "{bad} should be refused");
        }
        assert_eq!(line_without_pick("SOURCE=mrdem PICK CELL=10"), "SOURCE=mrdem CELL=10");
        assert_eq!(box_line("CELL=5", [1.0, 2.0], [3.0, 4.5]), "RD_TERRAIN CELL=5 BOX=1.000,2.000,3.000,4.500");
        assert_eq!(box_line("", [1.0, 2.0], [3.0, 4.5]), "RD_TERRAIN BOX=1.000,2.000,3.000,4.500");
    }

    #[test]
    fn cell_is_raised_to_fit_and_a_typed_one_over_the_limit_is_refused() {
        // 1 × 1 km at 1 m: 1002 × 1002 nodes, just over the limit, so 1.1 m.
        let area = BBox::new(0.0, 0.0, 1000.0, 1000.0);
        assert_eq!(choose_cell(None, 1.0, &area, 1.0).unwrap(), 1.1);
        assert_eq!(choose_cell(None, 2.0, &area, 1.0).unwrap(), 2.0);
        assert_eq!(choose_cell(None, 30.0, &BBox::new(0.0, 0.0, 500.0, 300.0), 1.0).unwrap(), 30.0);
        let e = choose_cell(Some(1.0), 1.0, &area, 1.0).unwrap_err();
        assert!(e.contains("use CELL=1.1 or more"), "{e}");
        assert_eq!(choose_cell(Some(5.0), 1.0, &area, 1.0).unwrap(), 5.0);
        // 10 × 10 km at 30 m fits (335 × 335).
        assert_eq!(choose_cell(None, 30.0, &BBox::new(0.0, 0.0, 10_000.0, 10_000.0), 1.0).unwrap(), 30.0);
        // 100 × 100 km at 30 m does not: raised to about 100 m.
        let c = choose_cell(None, 30.0, &BBox::new(0.0, 0.0, 100_000.0, 100_000.0), 1.0).unwrap();
        assert!((100.0..=110.0).contains(&c), "{c}");
    }

    /// A project near Edmonton in NAD83(CSRS) UTM 12N with a few points.
    fn edmonton_project(tag: &str, with_crs: bool) -> Project {
        let p = crate::project::tests::temp_project(tag);
        if with_crs {
            p.save_coord_system(Some(&CoordSystem { epsg_code: Some("2956".into()), ..Default::default() })).unwrap();
        }
        let mut store = PointStore::default();
        for (i, (n, e)) in [(5_932_000.0, 332_000.0), (5_932_300.0, 332_400.0), (5_932_150.0, 332_350.0)].iter().enumerate() {
            store.points.push(CogoPoint { number: i as u32 + 1, name: None, northing: *n, easting: *e, elevation: Some(650.0 + i as f64), desc: String::new(), layer: None });
        }
        p.save_points(&store).unwrap();
        p
    }

    /// A geographic (EPSG:4326) GeoTIFF over `bbox` with `pixel` degree
    /// pixels and z from `f(lon, lat)` (`None`: NODATA).
    fn geographic_tiff(bbox: &BBox, pixel: f64, f: impl Fn(f64, f64) -> Option<f64>) -> Vec<u8> {
        use civil_geo::test_tiff::{Sample, Spec};
        let w = (bbox.width() / pixel).round() as usize;
        let h = (bbox.height() / pixel).round() as usize;
        let mut data = Vec::with_capacity(w * h);
        for row in 0..h {
            for col in 0..w {
                let lon = bbox.min_x + (col as f64 + 0.5) * pixel;
                let lat = bbox.max_y - (row as f64 + 0.5) * pixel;
                data.push(f(lon, lat).unwrap_or(-32767.0));
            }
        }
        Spec { width: w, height: h, data, sample: Sample::F32, tile: Some((64, 64)), nodata: Some("-32767".into()), epsg: 4326, geographic: true, origin: (bbox.min_x, bbox.max_y), pixel: (pixel, pixel), ..Spec::default() }.build()
    }

    /// The lon/lat box of the Edmonton test area (UTM 12N 331950..332450 E,
    /// 5931950..5932350 N) and the STAC response for it: one "lidar" item
    /// and the MRDEM one.
    fn stac_fixture(lidar_url: &str, mrdem_url: &str) -> String {
        format!(
            r#"{{"type":"FeatureCollection","features":[
            {{"id":"AB-Edmonton-1m","collection":"hrdem-lidar","bbox":[-113.84,53.33,-112.87,53.94],"properties":{{"datetime":"2018-05-12T12:00:00Z","proj:epsg":4326}},"assets":{{"dsm":{{"href":"mem://dsm.tif"}},"dtm":{{"href":"{lidar_url}"}}}}}},
            {{"id":"mrdem","collection":"mrdem-30","bbox":[-178.6,33.6,-8.5,85.1],"properties":{{"datetime":"2026-06-22T12:00:00Z","proj:epsg":4326}},"assets":{{"dtm":{{"href":"{mrdem_url}"}}}}}}
            ],"links":[]}}"#
        )
    }

    /// The STAC searches the command makes for `area` (UTM 12N), answered
    /// with the fixture.
    fn add_searches(m: &mut MemoryDem, area: &BBox) -> BBox {
        let crs = Crs::from_epsg(2956).unwrap();
        let lonlat = transform_bbox(&crs, &Crs::wgs84(), area, 16).unwrap();
        let hr = geo::stac_search_url(STAC_API, &["hrdem-lidar", "hrdem-mosaic-1m", "hrdem-mosaic-2m"], &lonlat, 200);
        let mr = geo::stac_search_url(STAC_API, &["mrdem-30"], &lonlat, 200);
        m.texts.insert(hr, stac_fixture("mem://lidar-dtm.tif", "mem://mrdem-dtm.tif"));
        m.texts.insert(mr, stac_fixture("mem://lidar-dtm.tif", "mem://mrdem-dtm.tif"));
        lonlat
    }

    /// The Edmonton test area and its lon/lat box.
    const AREA: BBox = BBox { min_x: 331_950.0, min_y: 5_931_950.0, max_x: 332_450.0, max_y: 5_932_350.0 };

    /// The fake CanElevation: HRDEM "lidar" with z = 600 + 100 × (lat − 53.5)
    /// over the east three quarters of the area and NODATA west of `edge`,
    /// MRDEM with z = that + 7 everywhere. Both in 4326 (the real ones are
    /// in 3979; the override path is the same). Returns the fetch, the
    /// area's lon/lat box and the edge.
    fn canada_fetch(_p: &Project) -> (MemoryDem, BBox, f64) {
        let mut m = MemoryDem::default();
        let lonlat = add_searches(&mut m, &AREA);
        let edge = lonlat.min_x + 0.25 * lonlat.width();
        let px = 1.0 / 3600.0;
        let cover = BBox::new(-113.7, 53.4, -113.3, 53.65);
        assert!(cover.intersection(&lonlat) == Some(lonlat), "{lonlat:?} inside {cover:?}");
        m.tiffs.insert("mem://lidar-dtm.tif".into(), geographic_tiff(&cover, px, |lon, lat| (lon > edge).then_some(600.0 + 100.0 * (lat - 53.5))));
        m.tiffs.insert("mem://mrdem-dtm.tif".into(), geographic_tiff(&cover, 3.0 * px, |_, lat| Some(607.0 + 100.0 * (lat - 53.5))));
        (m, lonlat, edge)
    }

    #[test]
    fn auto_in_canada_merges_hrdem_over_mrdem_into_a_grid_surface() {
        let p = edmonton_project("terrain-canada", true);
        let (fetch, _, edge) = canada_fetch(&p);
        let mut host = TestHost::new();
        with_config(&p, || {
            terrain_with(&mut host, "BOX=331950,5931950,332450,5932350 CELL=10 CACHE=off", &fetch);
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            let s = p.surface("Terrain HRDEM").unwrap();
            let Definition::Grid { grid } = &s.definition else { panic!("{:?}", s.definition) };
            assert_eq!((grid.dx, grid.dy, grid.step), (10.0, 10.0, 1));
            assert_eq!((grid.ncols, grid.nrows), (51, 41));
            assert_eq!(grid.data_count(), grid.z.len(), "MRDEM fills every HRDEM hole");
            assert!(s.desc.as_deref().unwrap().contains("CGVD2013"), "{:?}", s.desc);
            // Values: east nodes from HRDEM, west ones 7 m higher from MRDEM.
            let (_, crs) = project_crs(&p).unwrap();
            let z_at = |r: usize, c: usize| -> (f64, f64) {
                let x = grid.x0 + c as f64 * grid.dx;
                let y = grid.y0 + (grid.nrows - 1 - r) as f64 * grid.dy;
                let (lon, lat) = crs.to_lonlat(x, y).unwrap();
                (lon, grid.z[r * grid.ncols + c].unwrap() - (600.0 + 100.0 * (lat - 53.5)))
            };
            let (lon_e, d_e) = z_at(20, 50);
            let (lon_w, d_w) = z_at(20, 0);
            assert!(lon_e > edge && d_e.abs() < 0.05, "east {lon_e} {d_e}");
            assert!(lon_w < edge && (d_w - 7.0).abs() < 0.05, "west {lon_w} {d_w}");
            let sc = Sidecar::load(&p.dir, "Terrain HRDEM").unwrap();
            assert_eq!(sc.source, "hrdem+mrdem");
            assert_eq!(sc.epsg, 2956);
            assert_eq!((sc.cell, sc.ncols, sc.nrows), (10.0, 51, 41));
            assert_eq!(sc.nodes_missing, 0);
            assert_eq!(sc.layers.len(), 2);
            assert_eq!(sc.layers[0].label, "hrdem-lidar AB-Edmonton-1m");
            assert!(sc.layers[0].nodes > 0 && sc.layers[1].nodes > 0 && sc.layers[0].nodes + sc.layers[1].nodes == 51 * 41, "{:?}", sc.layers);
            assert!(sc.vertical_datum.contains("CGVD2013"));
            assert!(sc.attribution.contains("Natural Resources Canada"));
            assert!(!sc.as_points);
            assert_eq!(*fetch.opened.borrow(), ["mem://lidar-dtm.tif", "mem://mrdem-dtm.tif"], "the dtm assets, HRDEM first; Copernicus (the last fill) is never opened once nothing is missing");
            let info = host.infos.join("\n");
            assert!(info.contains("No vertical datum conversion"), "{info}");
            assert!(info.contains("CGVD2013"), "{info}");
            assert!(info.contains("Open Government Licence"), "{info}");
            assert!(host.doc.entities().count() > 0, "the surface is drawn");
            // The same name again is refused.
            terrain_with(&mut host, "BOX=331950,5931950,332450,5932350 CELL=10 CACHE=off", &fetch);
            assert!(host.errors.last().unwrap().contains("already exists"), "{:?}", host.errors);
            // LIST shows it.
            host.infos.clear();
            terrain_with(&mut host, "LIST", &fetch);
            assert!(host.infos.join("\n").contains("Terrain HRDEM: grid surface Terrain HRDEM from"), "{:?}", host.infos);
        });
    }

    #[test]
    fn source_mrdem_alone_and_points_mode() {
        let p = edmonton_project("terrain-points", true);
        let (fetch, _, _) = canada_fetch(&p);
        let mut host = TestHost::new();
        with_config(&p, || {
            // A points surface to add to.
            crate::commands::surf_create(&mut host, "EG");
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            terrain_with(&mut host, "SOURCE=mrdem BOX=331950,5931950,332450,5932350 CELL=50 POINTS=EG NAME=MR CACHE=off", &fetch);
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            let s = p.surface("EG").unwrap();
            let Definition::Points { objects, .. } = &s.definition else { panic!() };
            assert_eq!(objects.len(), 1);
            assert_eq!(objects[0].kind, ObjectKind::Dem);
            assert_eq!(objects[0].points.len(), 11 * 9);
            assert!(objects[0].source.as_deref().unwrap().contains("MRDEM"));
            // [northing, easting, z]: northing is the big one.
            assert!(objects[0].points.iter().all(|p| p[0] > 5_000_000.0 && p[1] < 400_000.0 && (600.0..620.0).contains(&p[2])), "{:?}", &objects[0].points[..3]);
            assert!(s.tin.triangles.len() > 100);
            let sc = Sidecar::load(&p.dir, "MR").unwrap();
            assert!(sc.as_points && sc.surface == "EG" && sc.source == "mrdem");
            assert_eq!(*fetch.opened.borrow(), ["mem://mrdem-dtm.tif"]);
            assert!(p.surfaces().iter().all(|s| s.name != "MR"), "no grid surface in POINTS mode");
            // A grid surface can't take DEM points.
            terrain_with(&mut host, "SOURCE=mrdem BOX=331950,5931950,332450,5932350 CELL=50 POINTS=EG NAME=MR2 CACHE=off", &fetch);
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            terrain_with(&mut host, "SOURCE=mrdem BOX=331950,5931950,332450,5932350 CELL=50 NAME=Grid1 CACHE=off", &fetch);
            terrain_with(&mut host, "SOURCE=mrdem BOX=331950,5931950,332450,5932350 CELL=50 POINTS=Grid1 CACHE=off", &fetch);
            assert!(host.errors.last().unwrap().contains("isn't made from points"), "{:?}", host.errors);
        });
    }

    #[test]
    fn refusals_no_crs_outside_coverage_no_data_and_bad_cell() {
        let p = edmonton_project("terrain-refuse", false);
        let (fetch, _, _) = canada_fetch(&p);
        let mut host = TestHost::new();
        with_config(&p, || {
            terrain_with(&mut host, "BOX=331950,5931950,332450,5932350 CACHE=off", &fetch);
            assert!(host.errors.last().unwrap().contains("no coordinate system"), "{:?}", host.errors);
            assert!(fetch.opened.borrow().is_empty());
        });
        let p = edmonton_project("terrain-refuse2", true);
        let (mut fetch, _, _) = canada_fetch(&p);
        add_searches(&mut fetch, &BBox::new(300_000.0, 5_900_000.0, 300_500.0, 5_900_400.0));
        add_searches(&mut fetch, &BBox::new(300_000.0, 5_900_000.0, 320_000.0, 5_920_000.0));
        with_config(&p, || {
            // Copernicus asked for in Canada is allowed; its tile is "sea" here (not in the fake server).
            terrain_with(&mut host, "SOURCE=copernicus BOX=331950,5931950,332450,5932350 CACHE=off", &fetch);
            assert!(host.errors.last().unwrap().contains("open sea"), "{:?}", host.errors);
            assert_eq!(fetch.opened.borrow().last().unwrap(), "https://copernicus-dem-30m.s3.amazonaws.com/Copernicus_DSM_COG_10_N53_00_W114_00_DEM/Copernicus_DSM_COG_10_N53_00_W114_00_DEM.tif");
            // A box far from the fake data: catalogued (the fixture's bbox is wide) but all NODATA.
            terrain_with(&mut host, "SOURCE=mrdem BOX=300000,5900000,300500,5900400 CELL=50 CACHE=off", &fetch);
            assert!(host.errors.last().unwrap().contains("no elevation data"), "{:?}", host.errors);
            // CELL too fine for the area.
            terrain_with(&mut host, "SOURCE=mrdem BOX=300000,5900000,320000,5920000 CELL=1 CACHE=off", &fetch);
            assert!(host.errors.last().unwrap().contains("use CELL=") && host.errors.last().unwrap().contains("or more"), "{:?}", host.errors);
            // POINTS= on a surface that doesn't exist.
            terrain_with(&mut host, "SOURCE=mrdem BOX=331950,5931950,332450,5932350 CELL=50 POINTS=Nope CACHE=off", &fetch);
            assert!(host.errors.last().is_some_and(|e| e.contains("Nope")), "{:?}", host.errors);
            // HRDEM outside Canada.
            p.save_coord_system(Some(&CoordSystem { epsg_code: Some("5460".into()), ..Default::default() })).unwrap();
            terrain_with(&mut host, "SOURCE=hrdem BOX=480000,290000,481000,291000 CACHE=off", &fetch);
            assert!(host.errors.last().unwrap().contains("does not cover"), "{:?}", host.errors);
        });
    }

    #[test]
    fn copernicus_outside_canada_and_custom_file_with_srcepsg() {
        // El Salvador, EPSG:5460 (SIRGAS-ES2007 / Lambert).
        let p = crate::project::tests::temp_project("terrain-copernicus");
        p.save_coord_system(Some(&CoordSystem { epsg_code: Some("5460".into()), ..Default::default() })).unwrap();
        let crs = Crs::from_epsg(5460).unwrap();
        let (cx, cy) = crs.from_lonlat(-89.2, 13.7).unwrap();
        let area = BBox::new(cx - 600.0, cy - 400.0, cx + 600.0, cy + 400.0);
        let mut fetch = MemoryDem::default();
        let name = "Copernicus_DSM_COG_10_N13_00_W090_00_DEM";
        fetch.tiffs.insert(format!("https://copernicus-dem-30m.s3.amazonaws.com/{name}/{name}.tif"), geographic_tiff(&BBox::new(-89.25, 13.65, -89.15, 13.75), 1.0 / 3600.0, |lon, lat| Some(900.0 + 1000.0 * (lat - 13.7) + 500.0 * (lon + 89.2))));
        let mut host = TestHost::new();
        with_config(&p, || {
            let line = format!("BOX={:.1},{:.1},{:.1},{:.1} CACHE=off", area.min_x, area.min_y, area.max_x, area.max_y);
            terrain_with(&mut host, &line, &fetch);
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            let s = p.surface("Terrain COPERNICUS").unwrap();
            let Definition::Grid { grid } = &s.definition else { panic!() };
            assert_eq!(grid.dx, 30.0, "Copernicus' native cell");
            assert_eq!(grid.data_count(), grid.z.len());
            let (lo, hi) = s.tin.z_range();
            assert!(lo > 850.0 && hi < 950.0, "{lo} {hi}");
            let sc = Sidecar::load(&p.dir, "Terrain COPERNICUS").unwrap();
            assert_eq!(sc.source, "copernicus");
            assert!(sc.vertical_datum.contains("EGM2008"));
            assert!(sc.attribution.contains("Copernicus WorldDEM-30"));
            assert_eq!(sc.layers[0].label, name);
            let info = host.infos.join("\n");
            assert!(info.contains("EGM2008") && info.contains("not final design"), "{info}");

            // A custom file without GeoKeys needs SRCEPSG=; in the project CRS, 20 m pixels.
            let dir = civil_engine::test_support::TempDir::new("terrain-custom");
            let path = dir.path().join("mine.tif");
            use civil_geo::test_tiff::Spec;
            let (w, h) = (80, 60);
            let data: Vec<f64> = (0..w * h).map(|i| 100.0 + (i % w) as f64).collect();
            let mut spec = Spec { width: w, height: h, data, tile: Some((16, 16)), origin: (area.min_x - 100.0, area.max_y + 100.0), pixel: (20.0, 20.0), ..Spec::default() };
            spec.epsg = 32767;
            std::fs::write(&path, spec.build()).unwrap();
            let file = path.to_string_lossy().replace(' ', "_");
            terrain_with(&mut host, &format!("FILE={file} BOX={:.1},{:.1},{:.1},{:.1} NAME=Mine", area.min_x, area.min_y, area.max_x, area.max_y), &fetch);
            assert!(host.errors.last().unwrap().contains("names no EPSG"), "{:?}", host.errors);
            terrain_with(&mut host, &format!("FILE={file} SRCEPSG=5460 BOX={:.1},{:.1},{:.1},{:.1} NAME=Mine", area.min_x, area.min_y, area.max_x, area.max_y), &fetch);
            assert!(host.errors.len() == 1, "{:?}", host.errors);
            let s = p.surface("Mine").unwrap();
            let Definition::Grid { grid } = &s.definition else { panic!() };
            assert_eq!(grid.dx, 20.0, "the file's pixel");
            assert!(s.desc.as_deref().unwrap().contains("as in the file"));
            let sc = Sidecar::load(&p.dir, "Mine").unwrap();
            assert_eq!(sc.source, "custom");
            assert_eq!(sc.layers[0].label, "mine.tif");
            // A missing file.
            terrain_with(&mut host, "FILE=/nowhere/none.tif SRCEPSG=5460 BOX=1,1,2,2 NAME=X", &fetch);
            assert!(host.errors.last().unwrap().contains("no such file"), "{:?}", host.errors);
        });
    }

    #[test]
    fn stac_search_is_cached_per_machine() {
        let p = edmonton_project("terrain-cache", true);
        let (fetch, lonlat, _) = canada_fetch(&p);
        let cache = civil_engine::test_support::TempDir::new("terrain-cache-home");
        let mut host = TestHost::new();
        with_config(&p, || {
            let old = std::env::var_os("XDG_CACHE_HOME");
            std::env::set_var("XDG_CACHE_HOME", cache.path());
            terrain_with(&mut host, "SOURCE=mrdem BOX=331950,5931950,332450,5932350 CELL=50 NAME=A", &fetch);
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            let url = geo::stac_search_url(STAC_API, &["mrdem-30"], &lonlat, 200);
            assert!(trn::stac_cached(&url).is_some(), "the search is cached");
            // The second run reads the cache: a fetch with no texts still works.
            let mut silent = MemoryDem::default();
            silent.tiffs = fetch.tiffs.clone();
            terrain_with(&mut host, "SOURCE=mrdem BOX=331950,5931950,432450,5932350 CELL=50 NAME=B", &silent);
            assert!(host.errors.last().is_some_and(|e| e.contains("searching NRCan")), "a different box is a different search: {:?}", host.errors);
            terrain_with(&mut host, "SOURCE=mrdem BOX=331950,5931950,332450,5932350 CELL=50 NAME=B", &silent);
            assert!(host.errors.len() == 1, "{:?}", host.errors);
            match old {
                Some(v) => std::env::set_var("XDG_CACHE_HOME", v),
                None => std::env::remove_var("XDG_CACHE_HOME"),
            }
        });
    }

    fn submit(d: &mut TerrainDialog, values: &[(&str, DialogValue)]) -> CommandStep {
        let map: HashMap<String, DialogValue> = values.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
        d.on_dialog_response(DialogResponse::Submitted(map))
    }

    fn choice(i: usize) -> DialogValue {
        DialogValue::Choice { index: i, text: String::new() }
    }

    #[test]
    fn dialog_builds_the_typed_line_and_picks_corners_itself() {
        let p = edmonton_project("terrain-dialog", true);
        let mut host = TestHost::new();
        with_config(&p, || {
            crate::commands::surf_create(&mut host, "EG");
            let mut d = TerrainDialog::new(&p);
            assert_eq!(d.points_surfaces, ["EG"]);
            assert!(d.modal_dialog().is_some());
            // Source hrdem, box, cell 2, a name with a space, new grid surface.
            let step = submit(&mut d, &[("source", choice(1)), ("area", choice(2)), ("box", DialogValue::Text("331950, 5931950, 332450, 5932350".into())), ("cell", DialogValue::Text("2".into())), ("name", DialogValue::Text("Site EG".into())), ("target", choice(0))]);
            let CommandStep::Dispatch(line) = step else { panic!("{step:?}") };
            assert_eq!(line, "RD_TERRAIN SOURCE=hrdem BOX=331950,5931950,332450,5932350 CELL=2 NAME=Site_EG");
            let a = terrain_args(line.strip_prefix("RD_TERRAIN ").unwrap()).unwrap();
            assert_eq!(a.name.as_deref(), Some("Site EG"));
            assert_eq!(a.pick, Pick::Source("hrdem".into()));
            assert!(d.modal_dialog().is_none(), "closed after OK");
            // Points target and a custom URL with its EPSG, project extent with a margin.
            let mut d = TerrainDialog::new(&p);
            let step = submit(&mut d, &[("source", choice(SOURCES.len() + 1)), ("custom", DialogValue::Text("https://h/dem.tif".into())), ("srcepsg", DialogValue::Text("4326".into())), ("area", choice(0)), ("margin", DialogValue::Text("25".into())), ("target", choice(1))]);
            let CommandStep::Dispatch(line) = step else { panic!("{step:?}") };
            assert_eq!(line, "RD_TERRAIN URL=https://h/dem.tif SRCEPSG=4326 MARGIN=25 POINTS=EG");
            // A local path becomes FILE=.
            let mut d = TerrainDialog::new(&p);
            let step = submit(&mut d, &[("source", choice(SOURCES.len() + 1)), ("custom", DialogValue::Text("/data/dem.tif".into())), ("area", choice(0))]);
            let CommandStep::Dispatch(line) = step else { panic!("{step:?}") };
            assert_eq!(line, "RD_TERRAIN FILE=/data/dem.tif NAME=Terrain_custom", "the suggested name follows the source");
            // Pick: the dialog closes, asks for two corners, then dispatches the BOX= form.
            let mut d = TerrainDialog::new(&p);
            let step = submit(&mut d, &[("source", choice(0)), ("area", choice(1)), ("cell", DialogValue::Text("5".into()))]);
            assert!(matches!(step, CommandStep::NeedPoint), "{step:?}");
            assert!(d.modal_dialog().is_none());
            assert!(d.prompt().contains("First corner"));
            assert!(matches!(d.on_point([100.0, 200.0, 0.0]), CommandStep::NeedPoint));
            assert!(d.prompt().contains("Opposite corner"));
            let step = d.on_point([300.0, 450.0, 0.0]);
            let CommandStep::Dispatch(line) = step else { panic!("{step:?}") };
            assert_eq!(line, "RD_TERRAIN SOURCE=auto CELL=5 NAME=Terrain BOX=100.000,200.000,300.000,450.000");
            // Every default left as is still gives a line that fetches, never a bare RD_TERRAIN.
            let mut d = TerrainDialog::new(&p);
            assert_eq!(d.name, "Terrain", "opens with a suggested name");
            let step = submit(&mut d, &[]);
            let CommandStep::Dispatch(line) = step else { panic!("{step:?}") };
            assert_eq!(line, "RD_TERRAIN SOURCE=auto NAME=Terrain");
            // The suggestion is free in the project and follows the source until typed over.
            crate::commands::surf_create(&mut host, "Terrain");
            let mut d = TerrainDialog::new(&p);
            assert_eq!(d.name, "Terrain 2");
            let step = submit(&mut d, &[("source", choice(1)), ("name", DialogValue::Text("Terrain 2".into())), ("area", choice(2)), ("box", DialogValue::Text("1,2,3,4".into()))]);
            let CommandStep::Dispatch(line) = step else { panic!("{step:?}") };
            assert!(line.ends_with("NAME=Terrain_HRDEM"), "{line}");
            // Bad values reopen the dialog with the error.
            let mut d = TerrainDialog::new(&p);
            let step = submit(&mut d, &[("source", choice(0)), ("area", choice(2)), ("box", DialogValue::Text("1,2,3".into()))]);
            assert!(matches!(step, CommandStep::NeedPoint), "{step:?}");
            assert!(d.error.is_some() && d.modal_dialog().is_some());
            assert!(d.prompt().contains("Fix the values"));
            let step = submit(&mut d, &[("source", choice(SOURCES.len() + 1)), ("custom", DialogValue::Text("".into())), ("area", choice(0))]);
            assert!(matches!(step, CommandStep::NeedPoint), "{step:?}");
            assert!(d.error.as_deref().unwrap().contains("Custom source"));
            let step = submit(&mut d, &[("source", choice(0)), ("area", choice(0)), ("cell", DialogValue::Text("0".into()))]);
            assert!(matches!(step, CommandStep::NeedPoint), "{step:?}");
            assert!(d.error.as_deref().unwrap().contains("CELL=0"));
            // Cancel changes nothing.
            let mut d = TerrainDialog::new(&p);
            assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
            assert!(d.modal_dialog().is_none());
            // Bare RD_TERRAIN opens the dialog; typed PICK starts the picks, not a dispatch.
            let fetch = MemoryDem::default();
            terrain_with(&mut host, "", &fetch);
            terrain_with(&mut host, "PICK CELL=5", &fetch);
            assert_eq!(host.interactive, 2, "{:?}", host.errors);
        });
    }
}
