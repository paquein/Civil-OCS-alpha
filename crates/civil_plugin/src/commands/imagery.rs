//! `RD_IMAGERY`: online aerial imagery fetched as tiles, mosaicked,
//! resampled into the project's coordinate system and saved under
//! `<project>/imagery/` as a PNG or JPEG with a world file and a JSON
//! sidecar, then inserted in the drawing as a raster image on
//! `C-IMAGERY` (Civil 3D's map data). `RD_IMAGERYKEY` stores the API keys
//! of the keyed sources on this machine.
//!
//! The drawing holds only the image entity and its attribution text, both
//! tagged `IMAGERY <name>`; `RD_IMAGERY DRAW` puts them back from the
//! project folder.

use super::*;
use crate::imagery::{self as img, Keys, Sidecar, SourceDef, SOURCES};
use civil_geo::crs::Crs;
use civil_geo::imagery::{self as geo, DiskCache, Fetch, HttpFetch, Limits, TileRequest};
use civil_geo::rgb::Resampling;
#[cfg(test)]
use civil_geo::worldfile::WorldFile;
use civil_geo::BBox;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::codec::entities::{RasterImage, Text};
use ocs_plugin_api::host::codec::types::Vector3;
use ocs_plugin_api::host::CommandRequest;
use std::time::{Duration, Instant};

#[path = "imagery_adjust.rs"]
mod adjust;
pub use adjust::imagery_adjust;

/// Where the picture goes.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Area {
    /// The project's points, alignments and surfaces, grown by `margin`
    /// metres (`None`: a tenth of the larger side, at least 50 m).
    Project { margin: Option<f64> },
    /// `BOX=e1,n1,e2,n2`.
    Box(BBox),
    /// Two corners picked in the drawing.
    Pick,
}

#[derive(Debug, Clone, PartialEq)]
enum Action {
    Fetch,
    List,
    Sources,
    Draw(Option<String>),
    Del(String),
    Dialog,
}

/// The typed `RD_IMAGERY` arguments.
#[derive(Debug, Clone, PartialEq)]
struct ImageryArgs {
    action: Action,
    source: Option<String>,
    url: Option<String>,
    area: Area,
    res: Option<f64>,
    name: Option<String>,
    jpeg: bool,
    resampling: Resampling,
    timeout: u64,
    cache: bool,
}

const DEFAULT_TIMEOUT: u64 = 180;
/// Parallel tile requests: polite to public servers, fast enough.
const PARALLEL: usize = 6;
/// A picture is never smaller than this many pixels per side.
const MIN_SIDE: f64 = 16.0;

fn imagery_args(args: &str) -> Result<ImageryArgs, String> {
    let (opts, hex, rest) = split_args(args);
    if hex.is_some() {
        return Err("RD_IMAGERY takes no picked entity".into());
    }
    let mut a = ImageryArgs {
        action: if args.trim().is_empty() { Action::Dialog } else { Action::Fetch },
        source: None,
        url: None,
        area: Area::Project { margin: None },
        res: None,
        name: None,
        jpeg: false,
        resampling: Resampling::Bilinear,
        timeout: DEFAULT_TIMEOUT,
        cache: true,
    };
    let mut margin = None;
    let mut boxed = None;
    for (k, v) in &opts {
        match k.as_str() {
            "SOURCE" => a.source = Some(v.clone()),
            "URL" => a.url = Some(v.clone()),
            "RES" => {
                let r: f64 = v.parse().map_err(|_| format!("RES={v}: metres per pixel, a number"))?;
                if !(r > 0.0) || !r.is_finite() {
                    return Err(format!("RES={v}: metres per pixel must be above 0"));
                }
                a.res = Some(r);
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
                a.name = Some(v.clone());
            }
            "FORMAT" => {
                a.jpeg = match v.to_ascii_lowercase().as_str() {
                    "png" => false,
                    "jpg" | "jpeg" => true,
                    _ => return Err(format!("FORMAT={v}: png or jpg")),
                }
            }
            "RESAMPLE" => a.resampling = Resampling::parse(v).ok_or_else(|| format!("RESAMPLE={v}: nearest or bilinear"))?,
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
            "DEL" => {
                if v.is_empty() {
                    return Err("DEL=: name the picture to delete (RD_IMAGERY LIST shows them)".into());
                }
                a.action = Action::Del(v.clone());
            }
            _ => return Err(format!("Unknown option '{k}' (SOURCE, URL, BOX, MARGIN, RES, NAME, FORMAT, RESAMPLE, TIMEOUT, CACHE, DEL)")),
        }
    }
    let words: Vec<&str> = rest.split_whitespace().collect();
    let mut pick = false;
    match words.split_first() {
        None => {}
        Some((w, tail)) if w.eq_ignore_ascii_case("LIST") && tail.is_empty() => a.action = Action::List,
        Some((w, tail)) if w.eq_ignore_ascii_case("SOURCES") && tail.is_empty() => a.action = Action::Sources,
        Some((w, tail)) if w.eq_ignore_ascii_case("DRAW") => a.action = Action::Draw((!tail.is_empty()).then(|| tail.join(" "))),
        Some((w, tail)) if w.eq_ignore_ascii_case("PICK") && tail.is_empty() => pick = true,
        Some(_) => return Err(format!("'{rest}': not an option. RD_IMAGERY [SOURCE=<id>|URL=<template>] [BOX=e1,n1,e2,n2|PICK|MARGIN=<m>] [RES=<m/px>] [NAME=<name>] [FORMAT=png|jpg], or LIST, SOURCES, DRAW [name], DEL=<name>")),
    }
    if matches!(a.action, Action::Del(_)) && (!words.is_empty() || opts.len() > 1) {
        return Err("DEL= takes nothing else".into());
    }
    if matches!(a.action, Action::List | Action::Sources | Action::Draw(_)) && !opts.is_empty() {
        return Err(format!("{} takes no options", words[0].to_ascii_uppercase()));
    }
    if boxed.is_some() && pick {
        return Err("BOX= and PICK: give one".into());
    }
    if (boxed.is_some() || pick) && margin.is_some() {
        return Err("MARGIN= goes with the project extent, not BOX= or PICK".into());
    }
    if a.source.is_some() && a.url.is_some() {
        return Err("SOURCE= and URL=: give one".into());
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

/// `e1,n1,e2,n2` (x east, y north), any corner order.
pub(super) fn parse_box(v: &str) -> Result<BBox, String> {
    let bad = || format!("BOX={v}: write BOX=e1,n1,e2,n2 (easting,northing of two corners)");
    let nums: Vec<f64> = v.split(',').map(|s| s.trim().parse::<f64>()).collect::<Result<_, _>>().map_err(|_| bad())?;
    if nums.len() != 4 || nums.iter().any(|x| !x.is_finite()) {
        return Err(bad());
    }
    let b = BBox::new(nums[0], nums[1], nums[2], nums[3]);
    if !(b.width() > 0.0 && b.height() > 0.0) {
        return Err(format!("BOX={v}: the corners must differ in both x and y"));
    }
    Ok(b)
}

/// The project's EPSG system as a CRS, or why there is none.
pub(super) fn project_crs(p: &Project) -> Result<(u32, Crs), String> {
    let cs = p.coord_system().ok_or("the project has no coordinate system. Set one first: RD_COORDSYS EPSG=<code> (for example 2956 for NAD83(CSRS) UTM 12N)")?;
    let code = cs.epsg_code.as_deref().ok_or("the project's coordinate system has no EPSG code. Set one: RD_COORDSYS EPSG=<code>")?;
    let epsg: u32 = code.trim().parse().map_err(|_| format!("the project's EPSG code '{code}' is not a number. Set one: RD_COORDSYS EPSG=<code>"))?;
    let crs = Crs::from_epsg(epsg).map_err(|e| format!("{e}: set a known code with RD_COORDSYS EPSG=<code>"))?;
    Ok((epsg, crs))
}

/// The box (x east, y north) around everything in the project.
pub(super) fn project_extent(p: &Project) -> Result<BBox, String> {
    let mut pts: Vec<(f64, f64)> = Vec::new();
    if let Ok(store) = p.points() {
        pts.extend(store.points.iter().map(|c| (c.easting, c.northing)));
    }
    for data in p.alignments() {
        let Ok(a) = Alignment::new(&data) else { continue };
        let len = a.length;
        if !(len > 0.0) {
            continue;
        }
        let n = (len / 10.0).ceil().clamp(2.0, 400.0) as usize;
        for i in 0..=n {
            if let Ok(pt) = a.point_at_internal(len * i as f64 / n as f64) {
                pts.push((pt.e, pt.n));
            }
        }
    }
    for s in p.surfaces() {
        pts.extend(s.tin.vertices.iter().map(|v| (v[1], v[0])));
    }
    BBox::of_points(&pts).ok_or_else(|| "the project has no points, alignments or surfaces to frame; give BOX=e1,n1,e2,n2 or PICK".to_string())
}

/// The area of `a` in the project CRS (`Pick` is handled before this).
fn area_of(p: &Project, a: &ImageryArgs) -> Result<BBox, String> {
    match &a.area {
        Area::Box(b) => Ok(*b),
        Area::Pick => Err("PICK is answered in the drawing".into()),
        Area::Project { margin } => {
            let b = project_extent(p)?;
            let m = margin.unwrap_or_else(|| (b.width().max(b.height()) * 0.1).max(50.0));
            Ok(b.buffered(m))
        }
    }
}

/// A source given as a URL: its own template, with any `token=` style
/// query value masked so it is never saved.
fn custom_source(url: &str) -> Result<(SourceDef, String), String> {
    if !geo::template_is_tiled(url) {
        return Err(format!("URL={url}: a tile template needs {{z}}, {{x}} and {{y}} (or {{-y}}), or a WMS GetMap with BBOX={{bbox}}&WIDTH={{width}}&HEIGHT={{height}}"));
    }
    if !(url.starts_with("http://") || url.starts_with("https://") || (cfg!(test) && url.starts_with("mem://"))) {
        return Err(format!("URL={url}: must start with http:// or https://"));
    }
    let masked = mask_query_secrets(url);
    let def = SourceDef {
        id: "custom",
        label: "custom URL",
        template: "",
        tile_px: 256,
        max_zoom: 19,
        attribution: "custom source: check and credit its owner",
        licence: "custom source: its own terms apply",
        key: if geo::needs_key(&masked) { Some("custom") } else { None },
        coverage: None,
        cache_days: 30,
        native_res: 0.5,
    };
    Ok((def, masked))
}

/// Query parameters named like a secret (`token`, `access_token`, `key`,
/// `apikey`, `api_key`) get `{key}` as their value.
fn mask_query_secrets(url: &str) -> String {
    let Some((base, query)) = url.split_once('?') else { return url.to_string() };
    let masked: Vec<String> = query
        .split('&')
        .map(|kv| match kv.split_once('=') {
            Some((k, v)) if ["token", "access_token", "key", "apikey", "api_key", "access-token", "api-key"].contains(&k.to_ascii_lowercase().as_str()) && v != "{key}" => format!("{k}={{key}}"),
            _ => kv.to_string(),
        })
        .collect();
    format!("{base}?{}", masked.join("&"))
}

/// The key a template's `{key}` takes: the stored one for the source, or
/// (custom URL) the value the user typed, if any.
fn key_for(def: &SourceDef, typed_url: Option<&str>, masked: &str, keys: &Keys) -> Result<Option<String>, String> {
    let Some(name) = def.key else { return Ok(None) };
    if let Some(v) = keys.get(name) {
        return Ok(Some(v.to_string()));
    }
    if let Some(url) = typed_url {
        // The typed URL carried the secret itself: take it from there.
        if let Some(secret) = secret_from(url, masked) {
            return Ok(Some(secret));
        }
    }
    Err(format!("SOURCE={} needs a key: RD_IMAGERYKEY {name} <key> stores it on this machine (not in the project).", def.id))
}

/// The value `mask_query_secrets` replaced, when `masked` came from `url`.
fn secret_from(url: &str, masked: &str) -> Option<String> {
    let (_, q) = url.split_once('?')?;
    let (_, mq) = masked.split_once('?')?;
    for (kv, mkv) in q.split('&').zip(mq.split('&')) {
        if mkv.ends_with("={key}") && kv != mkv {
            return kv.split_once('=').map(|(_, v)| v.to_string());
        }
    }
    None
}

/// `RD_IMAGERY`: see the module docs and `docs/HELP.md`.
pub fn imagery(host: &mut dyn HostApi, args: &str) {
    let fetch = HttpFetch::new(Duration::from_secs(30));
    imagery_with(host, args, &fetch);
}

/// [`imagery`] with the tile source given, so tests stay offline.
fn imagery_with(host: &mut dyn HostApi, args: &str, fetch: &dyn Fetch) {
    report(host, |host| {
        let a = imagery_args(args)?;
        let p = project::current(host)?;
        match &a.action {
            Action::Dialog => {
                host.start_interactive(crate::commands::polished(Box::new(ImageryDialog::new(&p).checked(&p))));
                Ok(())
            }
            Action::List => list(host, &p),
            Action::Sources => sources(host),
            Action::Draw(name) => draw(host, &p, name.as_deref()),
            Action::Del(name) => delete(host, &p, name),
            Action::Fetch if a.area == Area::Pick => {
                // The picks belong to this command, never to a dispatched line.
                host.start_interactive(crate::commands::polished(Box::new(PickBox { line: line_without_pick(args), first: None })));
                Ok(())
            }
            Action::Fetch => {
                let area = area_of(&p, &a)?;
                fetch_picture(host, &p, &a, area, fetch)
            }
        }
    });
}

/// `args` with the `PICK` word removed, for the line the picks dispatch.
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
            None => "RD_IMAGERY  First corner of the imagery area:".into(),
            Some(_) => "RD_IMAGERY  Opposite corner (if it locks to a line, turn Ortho off with F8):".into(),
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
    format!("RD_IMAGERY {line}{sep}BOX={:.3},{:.3},{:.3},{:.3}", a[0], a[1], b[0], b[1])
}

/// Fetch, resample, save and insert one picture.
/// How many zooms out a fetch goes when a zoom has no tile at all.
const ZOOM_STEPS: u8 = 4;

/// A picture this many times coarser than its source's native pixel is
/// refused without a typed `RES=`, and warned about with one.
const COARSE_FACTOR: f64 = 10.0;

/// Metres as km, for a message: `1180`, `6.4`, `0.25`.
fn km(m: f64) -> String {
    let k = m / 1000.0;
    if k >= 10.0 {
        format!("{k:.0}")
    } else if k >= 1.0 {
        format!("{k:.1}")
    } else {
        format!("{k:.2}")
    }
}

/// What to say about a typed `RES=` far coarser than the source.
fn coarse_note(res: f64, def: &SourceDef) -> Option<String> {
    (res > def.native_res * COARSE_FACTOR).then(|| format!("RES={res} is more than {COARSE_FACTOR:.0} times {}'s {} m pixel: the picture will be coarse.", def.label, def.native_res))
}

fn fetch_picture(host: &mut dyn HostApi, p: &Project, a: &ImageryArgs, area: BBox, fetch: &dyn Fetch) -> Result<(), String> {
    let (epsg, crs) = project_crs(p)?;
    let keys = Keys::load();
    let (cx, cy) = area.center();
    // A centre outside the project system's own area: the system is probably the wrong one.
    let outside = coord_pick::area_warning(epsg, cx, cy, "The area's centre", coord_pick::near_hint());
    let (lon, lat) = crs.to_lonlat(cx, cy).map_err(|e| format!("the area's centre cannot be converted to lon/lat: {e}{}", outside.as_ref().map_or_else(String::new, |w| format!(". {w}"))))?;
    let (def, template): (SourceDef, String) = match (&a.url, &a.source) {
        (Some(url), _) => custom_source(url)?,
        (None, Some(id)) => {
            let d = img::find_source(id).ok_or_else(|| format!("SOURCE={id}: not a source. Known: {}", SOURCES.iter().map(|s| s.id).collect::<Vec<_>>().join(", ")))?;
            if !d.covers(lon, lat) {
                return Err(format!("SOURCE={id} ({}) does not cover the area (lon {lon:.3}, lat {lat:.3})", d.label));
            }
            (*d, d.template.to_string())
        }
        (None, None) => {
            let d = img::choose_default(lon, lat, &keys);
            (*d, d.template.to_string())
        }
    };
    let key = key_for(&def, a.url.as_deref(), &template, &keys)?;
    let limits = Limits { max_zoom: def.max_zoom, ..Default::default() };
    // Without RES=, the source's native pixel, raised until the picture fits.
    let (wide, high) = (area.width() * crs.to_meter(), area.height() * crs.to_meter());
    let res = match a.res {
        Some(r) => {
            if let Some(w) = coarse_note(r, &def) {
                host.push_output(&format!("  WARNING: {w}"));
            }
            r
        }
        None => {
            let fit = geo::round_up_2sig((wide * high / limits.max_pixels as f64).sqrt() * 1.001);
            let res = def.native_res.max(fit);
            // Far coarser than the source: the area is not a site, it is a mistake.
            if res > def.native_res * COARSE_FACTOR {
                return Err(format!(
                    "the area is {} × {} km: the picture would be {res} m/px, more than {COARSE_FACTOR:.0} times {}'s {} m pixel. Give a smaller area with PICK, BOX=e1,n1,e2,n2 or MARGIN=<m>, or type RES={res} to fetch it anyway.{}",
                    km(wide),
                    km(high),
                    def.label,
                    def.native_res,
                    outside.as_ref().map_or_else(String::new, |w| format!(" {w}"))
                ));
            }
            res
        }
    };
    if let Some(w) = &outside {
        host.push_output(&format!("  WARNING: {w}"));
    }
    if wide / res < MIN_SIDE || high / res < MIN_SIDE {
        return Err(format!("RES={res} over this area gives fewer than {MIN_SIDE} pixels on a side; use a smaller RES or a larger area"));
    }
    let mut plan = geo::plan(&area, &crs, res, &limits).map_err(|e| e.to_string())?;
    let first_zoom = plan.zoom;
    let name = a.name.clone().unwrap_or_else(|| def.id.to_string());
    let safe = img::safe_name(&name);
    let requests = |plan: &geo::ImagePlan| -> Vec<(civil_geo::tiles::TileId, TileRequest)> { plan.tiles.iter().map(|t| (*t, geo::tile_request(&template, t, def.tile_px, key.as_deref()))).collect() };
    let mut reqs = requests(&plan);
    let cache = a.cache.then(|| DiskCache::new(img::cache_dir(def.id), Duration::from_secs(u64::from(def.cache_days) * 86_400)));
    if let Some(c) = &cache {
        c.sweep();
    }
    host.push_info(&format!(
        "Civil-OCS: {}: {} tiles at zoom {} for {} × {} px at {res} m/px ({:.0} × {:.0} m)…",
        def.label,
        reqs.len(),
        plan.zoom,
        plan.width,
        plan.height,
        area.width() * crs.to_meter(),
        area.height() * crs.to_meter()
    ));
    let started = Instant::now();
    let deadline = started + Duration::from_secs(a.timeout);
    let mut last_told = 0usize;
    let (tiles, rep) = loop {
        let got = geo::fetch_tiles(fetch, &reqs, cache.as_ref(), PARALLEL, Some(deadline), &mut |done, total| {
            // A line every fifth of the way, not every tile.
            if total >= 10 && done * 5 / total > last_told * 5 / total && done < total {
                last_told = done;
                host.push_info(&format!("Civil-OCS: {done} of {total} tiles…"));
            }
        })
        .map_err(|e| format!("fetching tiles from {}: {e}", def.label))?;
        // Not one tile at this zoom (a source's deepest zoom is not everywhere):
        // the next zoom out, a few times. Some tiles present is coverage's edge, kept as it is.
        let none = got.0.iter().all(|(_, image)| image.is_none());
        if !none || plan.zoom == 0 || first_zoom - plan.zoom >= ZOOM_STEPS {
            break got;
        }
        let lower = Limits { max_zoom: plan.zoom - 1, ..limits };
        plan = geo::plan(&area, &crs, res, &lower).map_err(|e| e.to_string())?;
        reqs = requests(&plan);
        last_told = 0;
    };
    if plan.zoom < first_zoom && tiles.iter().any(|(_, image)| image.is_some()) {
        host.push_info(&format!(
            "Civil-OCS: {} has no zoom {first_zoom} here; used zoom {} (about {} m per pixel){}.",
            def.label,
            plan.zoom,
            geo::round_up_2sig(plan.source_res * 0.999),
            if plan.source_res > res * 1.5 { format!(", coarser than the {res} m/px of the picture") } else { String::new() }
        ));
    }
    let (mosaic, merc_t) = geo::mosaic(&tiles, plan.range, [0, 0, 0]).map_err(|e| e.to_string())?;
    let picture = geo::reproject(&mosaic, &merc_t, &Crs::web_mercator(), &crs, &plan.out, plan.width, plan.height, a.resampling, [0, 0, 0]).map_err(|e| e.to_string())?;
    let dir = Sidecar::dir(&p.dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let (image_path, _, _) = geo::image_paths(&dir, &safe, a.jpeg);
    // A format change leaves the other file behind: remove it.
    let (other, _, _) = geo::image_paths(&dir, &safe, !a.jpeg);
    if other.exists() {
        let _ = civil_engine::history::remove_file(civil_geo::worldfile::world_file_path(&other));
        let _ = civil_engine::history::remove_file(&other);
    }
    let bytes = if a.jpeg { picture.encode_jpeg(90) } else { picture.encode_png() }.map_err(|e| e.to_string())?;
    civil_engine::history::write(&image_path, bytes).map_err(|e| format!("{}: {e}", image_path.display()))?;
    // A picture fetched again keeps the position correction it had.
    let adjust = Sidecar::load(&p.dir, &name).ok().and_then(|old| old.adjust);
    let stamp = super::project_io::utc_stamp();
    let ext = plan.out.bbox(plan.width, plan.height);
    let sidecar = Sidecar {
        name: name.clone(),
        image: image_path.file_name().and_then(|f| f.to_str()).unwrap_or_default().to_string(),
        source: def.id.to_string(),
        source_label: def.label.to_string(),
        url_template: template.clone(),
        attribution: def.attribution.to_string(),
        licence: def.licence.to_string(),
        fetched: format!("{} {} UTC", stamp.date, stamp.time),
        epsg,
        extent: [ext.min_x, ext.min_y, ext.max_x, ext.max_y],
        res,
        width: plan.width,
        height: plan.height,
        zoom: plan.zoom,
        tiles: reqs.len(),
        resampling: a.resampling.name().to_string(),
        adjust,
    };
    sidecar.save(&p.dir)?;
    sidecar.write_world(&p.dir)?;
    let (replaced, sent_back) = insert_picture(host, p, &sidecar, "RD_IMAGERY")?;
    let secs = started.elapsed().as_secs_f64();
    host.push_info(&format!(
        "Civil-OCS: imagery '{name}' saved as imagery/{} ({} × {} px, {res} m/px, zoom {}, {} fetched, {} cached{}) and inserted on {}{}{} in {secs:.1} s.",
        sidecar.image,
        plan.width,
        plan.height,
        plan.zoom,
        rep.fetched,
        rep.cached,
        if rep.empty > 0 { format!(", {} outside the source's coverage", rep.empty) } else { String::new() },
        draw::LAYER_IMAGERY,
        if replaced { ", replacing the one drawn before" } else { "" },
        if sent_back { "" } else { " (not sent to the back: use DRAWORDER if it hides the drawing)" },
    ));
    host.push_info(&format!("Civil-OCS: attribution: {}. Terms: {}.", def.attribution, def.licence));
    Ok(())
}

/// The picture's drawing entities: the raster image at its georeferenced
/// place and the attribution text at its south-west corner, both on
/// `C-IMAGERY`.
fn picture_entities(p: &Project, s: &Sidecar) -> Result<Vec<EntityType>, String> {
    let path = s.image_path(&p.dir);
    if !path.is_file() {
        return Err(format!("imagery '{}': {} is missing; run RD_IMAGERY again to fetch it", s.name, path.display()));
    }
    let [x0, y0, x1, y1] = s.extent;
    if !(x1 > x0 && y1 > y0) || s.width == 0 || s.height == 0 {
        return Err(format!("imagery '{}': its record has no size", s.name));
    }
    // Placed by its corrected georeference (RD_IMAGERYADJUST): the lower
    // left corner, and one pixel's step along a row and up a column.
    let a = s.adjust.unwrap_or(img::Adjust::none(s.centre()));
    let (px, py) = ((x1 - x0) / s.width as f64, (y1 - y0) / s.height as f64);
    let [ix, iy] = a.apply([x0, y0]);
    let mut ri = RasterImage::new(&path.to_string_lossy(), Vector3::new(ix, iy, 0.0), s.width as f64, s.height as f64);
    let (u, v) = (a.turn([px, 0.0]), a.turn([0.0, py]));
    ri.u_vector = Vector3::new(u[0], u[1], 0.0);
    ri.v_vector = Vector3::new(v[0], v[1], 0.0);
    ri.common.layer = draw::LAYER_IMAGERY.into();
    let h = p.text_height();
    let [tx, ty] = a.apply([x0 + h * 0.5, y0 + h * 0.5]);
    let mut t = Text::with_value(s.attribution.clone(), Vector3::new(tx, ty, 0.0)).with_height(h).with_rotation(a.rotation.to_radians());
    t.common.layer = draw::LAYER_IMAGERY.into();
    Ok(vec![EntityType::RasterImage(ri), EntityType::Text(t)])
}

/// Draw `s` in one undo step, replacing what an earlier run drew for the
/// same name; returns whether something was replaced and whether the
/// host sent the image to the back.
fn insert_picture(host: &mut dyn HostApi, p: &Project, s: &Sidecar, label: &str) -> Result<(bool, bool), String> {
    let entities = picture_entities(p, s)?;
    let tag = Tag::imagery(&s.name);
    host.begin_undo_group(&undo_cmd(label));
    draw::ensure_layers(host);
    let erased = draw::erase_tagged(host, &[draw::LAYER_IMAGERY], &tag);
    let n = draw::add_tagged(host, entities, &tag);
    host.bump_geometry();
    host.set_dirty();
    host.end_undo_group();
    if n == 0 {
        return Err(format!("imagery '{}': the host refused the image entity", s.name));
    }
    let sent_back = send_to_back(host, &tag);
    Ok((erased > 0, sent_back))
}

/// Ask the host to draw the tagged image under everything else. Best
/// effort: a host without the command, or one that leaves it waiting,
/// just answers no.
fn send_to_back(host: &mut dyn HostApi, tag: &Tag) -> bool {
    // The image and its text together: their order between them stays.
    let handles: Vec<Handle> = draw::tagged_handles(host, &[draw::LAYER_IMAGERY], tag);
    if handles.is_empty() || host.set_selection(&handles).is_err() {
        return false;
    }
    let ok = match host.run_command(CommandRequest::RunQuiet { line: "DRAWORDER BACK".into() }) {
        Ok(o) if o.status == "completed" => true,
        Ok(_) => {
            let _ = host.run_command(CommandRequest::Cancel);
            false
        }
        Err(_) => false,
    };
    let _ = host.set_selection(&[]);
    ok
}

fn list(host: &mut dyn HostApi, p: &Project) -> Result<(), String> {
    let all = Sidecar::list(&p.dir);
    if all.is_empty() {
        host.push_info(&say_the_buttons("Civil-OCS: no imagery in this project. RD_IMAGERY fetches some."));
        return Ok(());
    }
    host.push_info(&format!("Civil-OCS: {} in {}:", plural(all.len(), "picture"), Sidecar::dir(&p.dir).display()));
    for s in &all {
        host.push_info(&format!(
            "  {}: {} ({} × {} px, {} m/px, EPSG:{}, E {:.1}–{:.1} N {:.1}–{:.1}, fetched {}) — {}",
            s.name, s.source_label, s.width, s.height, s.res, s.epsg, s.extent[0], s.extent[2], s.extent[1], s.extent[3], s.fetched, s.attribution
        ));
        if let Some(a) = &s.adjust {
            host.push_info(&name_the_buttons(&format!("    position corrected: {} (RD_IMAGERYADJUST)", a.describe())));
        }
    }
    Ok(())
}

fn sources(host: &mut dyn HostApi) -> Result<(), String> {
    let keys = Keys::load();
    host.push_info("Civil-OCS: imagery sources (SOURCE=<id>):");
    for s in SOURCES {
        let key = match s.key {
            Some(k) if keys.get(k).is_some() => " [key set]".to_string(),
            Some(k) => format!(" [needs RD_IMAGERYKEY {k} <key>]"),
            None => String::new(),
        };
        host.push_info(&format!("  {}: {}{key} — {}. {}.", s.id, s.label, s.attribution, s.licence));
    }
    host.push_info("  URL=<template>: any XYZ/TMS ({z}/{x}/{y} or {-y}) or WMS GetMap (BBOX={bbox}&WIDTH={width}&HEIGHT={height}, EPSG:3857) you have the right to use.");
    Ok(())
}

fn draw(host: &mut dyn HostApi, p: &Project, name: Option<&str>) -> Result<(), String> {
    let all = Sidecar::list(&p.dir);
    let chosen: Vec<&Sidecar> = match name {
        Some(n) => {
            let found = all.iter().find(|s| s.name.eq_ignore_ascii_case(n) || img::safe_name(&s.name).eq_ignore_ascii_case(&img::safe_name(n)));
            vec![found.ok_or_else(|| format!("no imagery '{n}' in the project (RD_IMAGERY LIST shows them)"))?]
        }
        None => all.iter().collect(),
    };
    if chosen.is_empty() {
        return Err("no imagery in this project. RD_IMAGERY fetches some.".into());
    }
    let mut drawn = Vec::new();
    for s in chosen {
        let (_, back) = insert_picture(host, p, s, "RD_IMAGERY DRAW")?;
        drawn.push(if back { s.name.clone() } else { format!("{} (not sent to the back)", s.name) });
    }
    host.push_info(&format!("Civil-OCS: imagery drawn on {}: {}.", draw::LAYER_IMAGERY, drawn.join(", ")));
    Ok(())
}

fn delete(host: &mut dyn HostApi, p: &Project, name: &str) -> Result<(), String> {
    let s = Sidecar::list(&p.dir)
        .into_iter()
        .find(|s| s.name.eq_ignore_ascii_case(name) || img::safe_name(&s.name).eq_ignore_ascii_case(&img::safe_name(name)))
        .ok_or_else(|| format!("no imagery '{name}' in the project (RD_IMAGERY LIST shows them)"))?;
    host.push_undo(&undo_cmd("RD_IMAGERY DEL"));
    let erased = draw::erase_tagged(host, &[draw::LAYER_IMAGERY], &Tag::imagery(&s.name));
    host.bump_geometry();
    host.set_dirty();
    let files = Sidecar::delete(&p.dir, &s.name)?;
    host.push_info(&format!("Civil-OCS: imagery '{}' deleted: {} removed from imagery/, {} erased from the drawing.", s.name, plural(files, "file"), plural(erased, "entity")));
    Ok(())
}

/// `RD_IMAGERYKEY <source> <key>` stores a key on this machine,
/// `RD_IMAGERYKEY <source> CLEAR` removes it, `RD_IMAGERYKEY [LIST]`
/// says which sources have one. Keys are never printed.
pub fn imagery_key(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let words: Vec<&str> = args.split_whitespace().collect();
        let keyed: Vec<&str> = SOURCES.iter().filter_map(|s| s.key).chain(["custom"]).collect();
        let mut keys = Keys::load();
        match words.as_slice() {
            [] | [_] if words.first().is_none_or(|w| w.eq_ignore_ascii_case("LIST")) => {
                let names = keys.names();
                host.push_info(&say_the_buttons(&format!(
                    "Civil-OCS: imagery keys in {} for: {}. Sources that take one: {}. Set one with RD_IMAGERYKEY <source> <key>.",
                    Keys::path().display(),
                    if names.is_empty() { "none".to_string() } else { names.join(", ") },
                    keyed.join(", ")
                )));
                Ok(())
            }
            [source, value] => {
                let name = source.to_ascii_lowercase();
                if !keyed.contains(&name.as_str()) {
                    return Err(format!("'{source}': not a keyed source ({})", keyed.join(", ")));
                }
                if value.eq_ignore_ascii_case("CLEAR") {
                    let had = keys.clear(&name);
                    keys.save()?;
                    host.push_info(&format!("Civil-OCS: key for {name} {}.", if had { "removed" } else { "was not set" }));
                } else {
                    keys.set(&name, value);
                    keys.save()?;
                    host.push_info(&format!("Civil-OCS: key for {name} saved in {} (this machine only; never written to the project or the drawing).", Keys::path().display()));
                }
                Ok(())
            }
            _ => Err("RD_IMAGERYKEY <source> <key>, RD_IMAGERYKEY <source> CLEAR, or RD_IMAGERYKEY LIST".into()),
        }
    });
}

/// The bare `RD_IMAGERY` dialog: source, area, resolution, name and
/// format. OK dispatches the typed form; "pick two corners" takes the
/// corners in this same command, so no dispatched line starts a pick.
struct ImageryDialog {
    /// Source labels, `SOURCES` order then "Custom URL…".
    source: usize,
    url: String,
    /// 0 project extent, 1 pick, 2 box.
    area: usize,
    boxed: String,
    margin: String,
    res: String,
    name: String,
    /// Every image's name: the suggested name is none of them.
    taken: Vec<String>,
    jpeg: bool,
    bilinear: bool,
    error: Option<String>,
    /// After "pick": the line without BOX=, then the first corner.
    picking: Option<(String, Option<[f64; 2]>)>,
    closed: bool,
    /// The project has no coordinate system: Fetch is refused here.
    no_crs: bool,
    /// The key as typed in this dialog, shown again only when this same
    /// dialog comes back with a refusal. A stored key is never shown.
    key: String,
}

/// Hunt 4 (E): a fetch needs the project's coordinate system. The dialog
/// says so itself; the line it sent was refused on the command line, after
/// the dialog had closed.
pub(super) fn no_crs_refusal() -> String {
    name_the_buttons("The project has no coordinate system, and the picture or terrain could not be placed. Set one first (RD_COORDSYS), then fetch")
}

/// The id of the dialog's key field.
const KEY_FIELD: &str = "key";

impl ImageryDialog {
    /// The key typed for the chosen source: checked against the source
    /// (one that takes a key, and has one set or typed), then stored on
    /// this computer as `RD_IMAGERYKEY` stores it. Called once every other
    /// value has been accepted, so a refused dialog stores nothing.
    fn store_key(&self, values: &std::collections::HashMap<String, DialogValue>) -> Result<(), String> {
        let typed = match values.get(KEY_FIELD) {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            _ => String::new(),
        };
        if typed.contains(char::is_whitespace) {
            return Err("Key of the source: a key has no spaces".into());
        }
        let mut keys = Keys::load();
        // A custom URL's `{key}` is kept under `custom`.
        let name = if self.source == SOURCES.len() + 1 {
            if typed.is_empty() {
                return Ok(());
            }
            "custom"
        } else {
            let source = self.source.checked_sub(1).and_then(|i| SOURCES.get(i));
            let Some((def, name)) = source.and_then(|s| s.key.map(|k| (s, k))) else {
                return match typed.is_empty() {
                    true => Ok(()),
                    false => Err("Key of the source: the chosen source takes no key; clear the field, or choose the source the key is for".into()),
                };
            };
            if typed.is_empty() {
                return match keys.get(name) {
                    Some(_) => Ok(()),
                    None => Err(format!("'{}' needs a key: type it in 'Key of the source'", def.label)),
                };
            }
            name
        };
        keys.set(name, &typed);
        keys.save()
    }

    /// The dialog as the button opens it: it knows whether the project
    /// can place a picture at all.
    fn checked(mut self, p: &Project) -> Self {
        self.no_crs = p.coord_system().is_none();
        self
    }

    /// The name the dialog suggests (user, 2026-11-25: a real, free name):
    /// the source's id (`imagery` for Automatic, whose source is known only
    /// when fetched), with `_2`, `_3`… when an image has it (no spaces here).
    fn suggestion(&self) -> String {
        let base = match self.source {
            0 => "imagery",
            s if s <= SOURCES.len() => SOURCES[s - 1].id,
            _ => "custom",
        };
        let used = |n: &str| self.taken.iter().any(|t| t.eq_ignore_ascii_case(n));
        if !used(base) {
            return base.to_string();
        }
        (2..).map(|n| format!("{base}_{n}")).find(|n| !used(n)).unwrap_or_else(|| base.to_string())
    }

    fn new(p: &Project) -> Self {
        let mut d = Self {
            taken: Sidecar::list(&p.dir).into_iter().map(|s| s.name).collect(),
            source: SOURCES.len() + 1,
            url: String::new(),
            area: 0,
            boxed: String::new(),
            margin: String::new(),
            res: String::new(),
            name: String::new(),
            jpeg: false,
            bilinear: true,
            error: None,
            picking: None,
            closed: false,
            no_crs: false,
            key: String::new(),
        };
        d.name = d.suggestion();
        d
    }

    fn source_options() -> Vec<String> {
        let keys = Keys::load();
        let mut v = vec!["Automatic: sharpest source covering the area".to_string()];
        for s in SOURCES {
            // Hunt 4 (C): the key is typed in the dialog's own field; the
            // row named the command to type it with.
            let note = match s.key {
                Some(k) if keys.get(k).is_some() => " (key set)",
                Some(_) => " (needs a key: type it below)",
                None => "",
            };
            v.push(format!("{}{note}", s.label));
        }
        v.push("Custom URL template (below)".into());
        v
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Aerial Imagery").width(560.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not fetched: {e}"), align_h: None });
        }
        let options = Self::source_options();
        d.with_control(DialogControl::InfoText {
            text: name_the_buttons("Fetches online imagery for the area, resamples it into the project's coordinate system (RD_COORDSYS) and saves it under the project's imagery/ folder with a world file, then inserts it on C-IMAGERY. Each source's attribution and terms are printed; the picture is for this project's use."
                ),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "source".into(), label: "Source:".into(), options: options.clone(), default_index: self.source.min(options.len() - 1) })
        .with_control(DialogControl::Text { id: "url".into(), label: "Custom URL ({z}/{x}/{y} or {bbox}):".into(), default: self.url.clone() })
        // A stored key is never shown: only what was typed in this dialog.
        .with_control(DialogControl::Text { id: KEY_FIELD.into(), label: "Key of the source, when it needs one, or the {key} of a custom URL (kept on this computer, never in the project; blank: the one set):".into(), default: self.key.clone() })
        .with_control(DialogControl::Choice {
            id: "area".into(),
            label: "Area:".into(),
            options: vec!["Project extent (points, alignments, surfaces) plus a margin".into(), "Pick two corners in the drawing".into(), "Box below".into()],
            default_index: self.area,
        })
        .with_control(DialogControl::Text { id: "margin".into(), label: "Margin around the project (m, blank: 10 %):".into(), default: self.margin.clone() })
        .with_control(DialogControl::Text { id: "box".into(), label: "Box e1,n1,e2,n2:".into(), default: self.boxed.clone() })
        .with_control(DialogControl::Text { id: "res".into(), label: "Resolution (m per pixel, blank: the source's):".into(), default: self.res.clone() })
        .with_control(DialogControl::Text { id: "name".into(), label: "Name:".into(), default: self.name.clone() })
        .with_control(DialogControl::Checkbox { id: "jpeg".into(), label: "Save as JPEG (smaller) instead of PNG".into(), default: self.jpeg })
        .with_control(DialogControl::Checkbox { id: "bilinear".into(), label: "Bilinear resampling (off: nearest pixel)".into(), default: self.bilinear })
        .submit_label("Fetch")
    }

    /// Keep the values, then the line to dispatch (or, for a pick, the
    /// line without its BOX=), or why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let suggested = self.suggestion();
        if let Some(DialogValue::Choice { index, .. }) = values.get("source") {
            self.source = *index;
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("area") {
            self.area = *index;
        }
        for (id, field) in [("url", &mut self.url), ("margin", &mut self.margin), ("box", &mut self.boxed), ("res", &mut self.res), ("name", &mut self.name), (KEY_FIELD, &mut self.key)] {
            match values.get(id) {
                Some(DialogValue::Text(t)) => *field = t.trim().to_owned(),
                Some(DialogValue::Number(x)) => *field = x.to_string(),
                _ => {}
            }
        }
        if let Some(DialogValue::Bool(b)) = values.get("jpeg") {
            self.jpeg = *b;
        }
        if let Some(DialogValue::Bool(b)) = values.get("bilinear") {
            self.bilinear = *b;
        }
        // The suggested name left as it was follows the source chosen.
        if self.name == suggested {
            self.name = self.suggestion();
        }
        let mut words: Vec<String> = Vec::new();
        if self.source == SOURCES.len() + 1 {
            if self.url.is_empty() {
                return Err("Custom URL: give the template".into());
            }
            if self.url.contains(char::is_whitespace) {
                return Err("Custom URL: no spaces (the typed line can't carry them)".into());
            }
            words.push(format!("URL={}", self.url));
        } else if self.source >= 1 {
            words.push(format!("SOURCE={}", SOURCES[self.source - 1].id));
        }
        match self.area {
            2 => {
                if self.boxed.is_empty() {
                    return Err("Box: give e1,n1,e2,n2".into());
                }
                words.push(format!("BOX={}", self.boxed.replace(' ', "")));
            }
            _ => {
                if !self.margin.is_empty() && self.area == 0 {
                    words.push(format!("MARGIN={}", self.margin));
                }
            }
        }
        if !self.res.is_empty() {
            words.push(format!("RES={}", self.res));
        }
        if !self.name.is_empty() {
            if self.name.contains(char::is_whitespace) || self.name.contains(['=', '#']) {
                return Err(format!("Name '{}': no spaces, = or #", self.name));
            }
            words.push(format!("NAME={}", self.name));
        }
        if self.jpeg {
            words.push("FORMAT=jpg".into());
        }
        if !self.bilinear {
            words.push("RESAMPLE=nearest".into());
        }
        let tail = words.join(" ");
        // The typed parser's own check on what OK would dispatch.
        let probe = if self.area == 1 { format!("{tail} BOX=0,0,1,1") } else { tail.clone() };
        imagery_args(probe.trim())?;
        if self.area == 1 {
            return Ok(tail);
        }
        Ok(format!("RD_IMAGERY {tail}").trim_end().to_string())
    }
}

impl InteractiveCommand for ImageryDialog {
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
            Some((_, None)) => "RD_IMAGERY  First corner of the imagery area:".into(),
            Some((_, Some(_))) => "RD_IMAGERY  Opposite corner (if it locks to a line, turn Ortho off with F8):".into(),
            None => match &self.error {
                Some(e) => format!("RD_IMAGERY  {e}. Fix the values:"),
                None => "RD_IMAGERY  Imagery:".into(),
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
        let taken = self.take(&values).and_then(|line| if no_crs { Err(no_crs_refusal()) } else { Ok(line) });
        match taken.and_then(|line| self.store_key(&values).map(|()| line)) {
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
    use civil_geo::imagery::MemoryFetch;
    use civil_geo::rgb::RgbImage;
    use std::collections::HashMap;

    fn args(s: &str) -> ImageryArgs {
        imagery_args(s).unwrap()
    }

    #[test]
    fn typed_arguments() {
        let a = args("");
        assert_eq!(a.action, Action::Dialog);
        let a = args("SOURCE=s2 RES=2.5 NAME=site FORMAT=jpg RESAMPLE=nearest TIMEOUT=30 CACHE=off MARGIN=20");
        assert_eq!(a.action, Action::Fetch);
        assert_eq!(a.source.as_deref(), Some("s2"));
        assert_eq!(a.res, Some(2.5));
        assert_eq!(a.name.as_deref(), Some("site"));
        assert!(a.jpeg && a.resampling == Resampling::Nearest && a.timeout == 30 && !a.cache);
        assert_eq!(a.area, Area::Project { margin: Some(20.0) });
        assert_eq!(args("BOX=10,20,5,2").area, Area::Box(BBox::new(5.0, 2.0, 10.0, 20.0)));
        assert_eq!(args("PICK").area, Area::Pick);
        assert_eq!(args("LIST").action, Action::List);
        assert_eq!(args("sources").action, Action::Sources);
        assert_eq!(args("DRAW").action, Action::Draw(None));
        assert_eq!(args("DRAW Site A").action, Action::Draw(Some("Site A".into())));
        assert_eq!(args("DEL=site").action, Action::Del("site".into()));
        assert_eq!(args("URL=https://h/{z}/{x}/{y}.png").url.as_deref(), Some("https://h/{z}/{x}/{y}.png"));
        for bad in ["RES=0", "RES=x", "BOX=1,2,3", "BOX=1,2,1,5", "PICK BOX=1,2,3,4", "MARGIN=5 PICK", "SOURCE=a URL=b", "FORMAT=gif", "TIMEOUT=0", "CACHE=maybe", "DEL=", "DEL=a RES=1", "LIST RES=1", "junk", "NAME=a/b", "#1A", "WHAT=1"] {
            assert!(imagery_args(bad).is_err(), "{bad} should be refused");
        }
        assert_eq!(line_without_pick("SOURCE=s2 PICK RES=1"), "SOURCE=s2 RES=1");
        assert_eq!(box_line("RES=1", [1.0, 2.0], [3.0, 4.5]), "RD_IMAGERY RES=1 BOX=1.000,2.000,3.000,4.500");
        assert_eq!(box_line("", [1.0, 2.0], [3.0, 4.5]), "RD_IMAGERY BOX=1.000,2.000,3.000,4.500");
    }

    #[test]
    fn secrets_in_a_custom_url_are_masked_and_recovered() {
        let url = "https://api.mapbox.com/v4/mapbox.satellite/{z}/{x}/{y}.jpg?access_token=pk.SECRET&x=1";
        let masked = mask_query_secrets(url);
        assert_eq!(masked, "https://api.mapbox.com/v4/mapbox.satellite/{z}/{x}/{y}.jpg?access_token={key}&x=1");
        assert_eq!(secret_from(url, &masked).as_deref(), Some("pk.SECRET"));
        assert_eq!(mask_query_secrets("https://h/{z}/{x}/{y}"), "https://h/{z}/{x}/{y}");
        let (def, m) = custom_source(url).unwrap();
        assert_eq!(def.key, Some("custom"));
        assert_eq!(m, masked);
        let keys = Keys::default();
        assert_eq!(key_for(&def, Some(url), &m, &keys).unwrap().as_deref(), Some("pk.SECRET"));
        let (plain, m2) = custom_source("https://h/{z}/{x}/{-y}").unwrap();
        assert_eq!(plain.key, None);
        assert_eq!(key_for(&plain, None, &m2, &keys).unwrap(), None);
        assert!(custom_source("https://h/{z}/{x}").is_err());
        assert!(custom_source("ftp://h/{z}/{x}/{y}").is_err());
        // A keyed built-in source without its key is refused with the command to run.
        let esri = img::find_source("esri").unwrap();
        let e = key_for(esri, None, esri.template, &keys).unwrap_err();
        assert!(e.contains("RD_IMAGERYKEY esri"), "{e}");
    }

    /// A project near Edmonton in NAD83(CSRS) UTM 12N with a few points.
    fn edmonton_project(tag: &str, with_crs: bool) -> Project {
        let p = crate::project::tests::temp_project(tag);
        if with_crs {
            p.save_coord_system(Some(&CoordSystem { epsg_code: Some("2956".into()), ..Default::default() })).unwrap();
        }
        let mut store = PointStore::default();
        for (i, (n, e)) in [(5_932_000.0, 332_000.0), (5_932_300.0, 332_400.0), (5_932_150.0, 332_200.0)].iter().enumerate() {
            store.points.push(CogoPoint { number: i as u32 + 1, name: None, northing: *n, easting: *e, elevation: None, desc: String::new(), layer: None });
        }
        p.save_points(&store).unwrap();
        p
    }

    /// Tiles for every request the plan makes, one colour per tile, under
    /// the `mem://` template.
    fn memory_tiles(p: &Project, area: &BBox, res: f64) -> MemoryFetch {
        let (_, crs) = project_crs(p).unwrap();
        let plan = geo::plan(area, &crs, res, &Limits::default()).unwrap();
        let mut m = MemoryFetch { missing_is_empty: true, ..Default::default() };
        for t in &plan.tiles {
            let r = geo::tile_request("mem://{z}/{x}/{y}", t, 256, None);
            let img = RgbImage::filled(256, 256, [(t.x % 250) as u8, (t.y % 250) as u8, 90]);
            m.tiles.insert(r.url, img.encode_png().unwrap());
        }
        m
    }

    fn imagery_entities(host: &TestHost) -> (usize, usize) {
        let mut images = 0;
        let mut texts = 0;
        for e in host.doc.entities() {
            if e.common().layer != draw::LAYER_IMAGERY {
                continue;
            }
            match e {
                EntityType::RasterImage(_) => images += 1,
                EntityType::Text(_) => texts += 1,
                _ => {}
            }
        }
        (images, texts)
    }

    #[test]
    fn fetches_saves_inserts_redraws_and_deletes_with_a_fake_source() {
        let p = edmonton_project("imagery-e2e", true);
        let area = BBox::new(331_950.0, 5_931_950.0, 332_450.0, 5_932_350.0);
        let fetch = memory_tiles(&p, &area, 5.0);
        let mut host = TestHost::new();
        with_config(&p, || {
            imagery_with(&mut host, "URL=mem://{z}/{x}/{y} BOX=331950,5931950,332450,5932350 RES=5 NAME=site CACHE=off", &fetch);
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            let dir = Sidecar::dir(&p.dir);
            assert!(dir.join("site.png").is_file() && dir.join("site.pgw").is_file() && dir.join("site.json").is_file());
            let s = Sidecar::load(&p.dir, "site").unwrap();
            assert_eq!((s.width, s.height, s.res, s.epsg), (100, 80, 5.0, 2956));
            assert_eq!(s.extent, [331_950.0, 5_931_950.0, 332_450.0, 5_932_350.0]);
            assert_eq!(s.source, "custom");
            let w = WorldFile::read(&dir.join("site.pgw")).unwrap();
            assert_eq!(w.to_transform(), civil_geo::raster::GeoTransform::north_up(331_950.0, 5_932_350.0, 5.0, 5.0));
            let png = RgbImage::decode(&std::fs::read(dir.join("site.png")).unwrap()).unwrap();
            assert_eq!((png.width, png.height), (100, 80));
            assert!(png.data.chunks_exact(3).all(|px| px[2] == 90), "every pixel comes from a tile");
            assert_eq!(imagery_entities(&host), (1, 1));
            let image = host.doc.entities().find_map(|e| if let EntityType::RasterImage(r) = e { Some(r.clone()) } else { None }).unwrap();
            assert_eq!((image.insertion_point.x, image.insertion_point.y), (331_950.0, 5_931_950.0));
            assert!((image.u_vector.x - 5.0).abs() < 1e-9 && (image.v_vector.y - 5.0).abs() < 1e-9, "{:?} {:?}", image.u_vector, image.v_vector);
            assert!(image.file_path.ends_with("imagery/site.png"));
            let last = host.infos.iter().rev().nth(1).unwrap();
            assert!(last.contains("'site' saved as imagery/site.png (100 × 80 px"), "{last}");
            // Again: replaced, not doubled; the message says so. A position
            // correction made meanwhile is kept, and in the world file.
            let mut corrected = Sidecar::load(&p.dir, "site").unwrap();
            corrected.adjust = Some(img::Adjust { east: 3.0, north: 0.0, rotation: 0.0, scale: 1.0, pivot: corrected.centre() });
            corrected.save(&p.dir).unwrap();
            imagery_with(&mut host, "URL=mem://{z}/{x}/{y} BOX=331950,5931950,332450,5932350 RES=5 NAME=site CACHE=off", &fetch);
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            assert_eq!(imagery_entities(&host), (1, 1));
            assert!(host.infos.iter().any(|m| m.contains("replacing the one drawn before")));
            assert_eq!(Sidecar::load(&p.dir, "site").unwrap().adjust.map(|a| a.east), Some(3.0));
            assert_eq!(WorldFile::read(&dir.join("site.pgw")).unwrap().to_transform(), civil_geo::raster::GeoTransform::north_up(331_953.0, 5_932_350.0, 5.0, 5.0));
            // LIST and DRAW.
            imagery_with(&mut host, "LIST", &fetch);
            assert!(host.infos.iter().any(|l| l.contains("site: custom URL (100 × 80 px")), "{:?}", host.infos);
            assert!(host.infos.last().unwrap().contains("position corrected: moved 3.000 m E"), "{:?}", host.infos.last());
            imagery_with(&mut host, "DRAW site", &fetch);
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            assert_eq!(imagery_entities(&host), (1, 1));
            assert!(imagery_with_err(&mut host, "DRAW nope", &fetch).contains("no imagery 'nope'"));
            // DEL removes the files and the entities.
            assert_eq!(imagery_with_err(&mut host, "DEL=site", &fetch), "");
            assert_eq!(imagery_entities(&host), (0, 0));
            assert!(!dir.join("site.png").exists() && !dir.join("site.json").exists());
            imagery_with(&mut host, "LIST", &fetch);
            assert!(host.infos.last().unwrap().contains("no imagery"));
        });
    }

    fn imagery_with_err(host: &mut TestHost, line: &str, fetch: &dyn Fetch) -> String {
        let before = host.errors.len();
        imagery_with(host, line, fetch);
        host.errors.get(before).cloned().unwrap_or_default()
    }

    #[test]
    fn project_extent_default_area_and_a_typed_secret_stay_out_of_the_project() {
        let p = edmonton_project("imagery-extent", true);
        let ext = project_extent(&p).unwrap();
        assert_eq!(ext, BBox::new(332_000.0, 5_932_000.0, 332_400.0, 5_932_300.0));
        let a = args("");
        let area = area_of(&p, &ImageryArgs { action: Action::Fetch, ..a }).unwrap();
        assert_eq!(area, ext.buffered(50.0), "a tenth of 400 m is under the 50 m floor");
        let fetch = memory_tiles(&p, &area, 5.0);
        let mut host = TestHost::new();
        with_config(&p, || {
            imagery_with(&mut host, "URL=mem://{z}/{x}/{y}?access_token=pk.SECRET RES=5 CACHE=off", &fetch);
            // The fake source has no tiles with the token: every tile is "outside coverage", so the mosaic is refused.
            let e = host.errors.last().cloned().unwrap_or_default();
            assert!(e.contains("outside the source's coverage") || e.contains("no tile"), "{e}");
        });
        let fetch2 = {
            let (_, crs) = project_crs(&p).unwrap();
            let plan = geo::plan(&area, &crs, 5.0, &Limits::default()).unwrap();
            let mut m = MemoryFetch { missing_is_empty: true, ..Default::default() };
            for t in &plan.tiles {
                let r = geo::tile_request("mem://{z}/{x}/{y}?access_token={key}", t, 256, Some("pk.SECRET"));
                m.tiles.insert(r.url, RgbImage::filled(256, 256, [1, 2, 3]).encode_png().unwrap());
            }
            m
        };
        let mut host = TestHost::new();
        with_config(&p, || {
            imagery_with(&mut host, "URL=mem://{z}/{x}/{y}?access_token=pk.SECRET RES=5 CACHE=off", &fetch2);
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            let s = Sidecar::load(&p.dir, "custom").unwrap();
            assert_eq!(s.url_template, "mem://{z}/{x}/{y}?access_token={key}");
            assert!(!std::fs::read_to_string(Sidecar::path(&p.dir, "custom")).unwrap().contains("SECRET"));
            for m in host.infos.iter().chain(host.errors.iter()) {
                assert!(!m.contains("SECRET"), "{m}");
            }
            assert_eq!((s.width, s.height), (100, 80));
        });
    }

    /// The real case: a project set to El Salvador Lambert holding Regina
    /// coordinates (and one stray point) asked for a 1000 km picture.
    #[test]
    fn a_huge_automatic_area_is_refused_and_a_wrong_system_warned_about() {
        let fetch = MemoryFetch { missing_is_empty: true, ..Default::default() };
        let p = crate::project::tests::temp_project("imagery-huge");
        p.save_coord_system(Some(&CoordSystem { epsg_code: Some("5460".into()), ..Default::default() })).unwrap();
        let mut store = PointStore::default();
        for (i, (n, e)) in [(5_589_000.0, 525_000.0), (5_589_400.0, 525_300.0), (273_896.0, 410_034.0)].iter().enumerate() {
            store.points.push(CogoPoint { number: i as u32 + 1, name: None, northing: *n, easting: *e, elevation: None, desc: String::new(), layer: None });
        }
        p.save_points(&store).unwrap();
        let mut host = TestHost::new();
        with_config(&p, || {
            let e = imagery_with_err(&mut host, "URL=mem://{z}/{x}/{y} CACHE=off", &fetch);
            assert!(e.contains("the area is 1178 × 6379 km") && e.contains("more than 10 times") && e.contains("PICK, BOX=e1,n1,e2,n2 or MARGIN=<m>"), "{e}");
            assert!(e.contains("The area's centre at E ") && e.contains("outside Ocotepeque 1935 / El Salvador Lambert (EPSG:5460)'s area"), "{e}");
            assert!(!Sidecar::dir(&p.dir).exists(), "nothing fetched");
            // A small box in the wrong system is fetched, with the warning.
            host.infos.clear();
            imagery_with(&mut host, "URL=mem://{z}/{x}/{y} BOX=524900,5588900,525100,5589100 RES=1 CACHE=off", &fetch);
            let w: Vec<&String> = host.infos.iter().filter(|m| m.contains("WARNING")).collect();
            assert!(w.len() == 1 && w[0].contains("The area's centre at E 525000, N 5589000 lands at lat ") && w[0].contains("outside"), "{:?}", host.infos);
        });
        // The right system, a sane area: no warning. A typed coarse RES= warns and goes on.
        let p = edmonton_project("imagery-coarse", true);
        let area = BBox::new(331_950.0, 5_931_950.0, 332_450.0, 5_932_350.0);
        let (fine, coarse) = (memory_tiles(&p, &area, 5.0), memory_tiles(&p, &area, 6.0));
        let mut host = TestHost::new();
        with_config(&p, || {
            imagery_with(&mut host, "URL=mem://{z}/{x}/{y} BOX=331950,5931950,332450,5932350 RES=5 CACHE=off", &fine);
            assert!(host.errors.is_empty() && !host.infos.iter().any(|m| m.contains("WARNING")), "{:?} {:?}", host.errors, host.infos);
            imagery_with(&mut host, "URL=mem://{z}/{x}/{y} BOX=331950,5931950,332450,5932350 RES=6 NAME=coarse CACHE=off", &coarse);
            assert!(host.infos.iter().any(|m| m.contains("WARNING: RES=6 is more than 10 times")), "{:?}", host.infos);
            assert!(Sidecar::load(&p.dir, "coarse").is_ok(), "{:?}", host.errors);
        });
        assert_eq!((km(1_180_000.0), km(6_380.0), km(250.0)), ("1180".to_string(), "6.4".to_string(), "0.25".to_string()));
    }

    /// The real case: Esri in El Salvador answers 404 for every zoom-19
    /// tile and has zoom 18. The fetch steps out and says so.
    #[test]
    fn a_zoom_with_no_tile_at_all_falls_back_to_the_next_one_out() {
        let p = edmonton_project("imagery-zoomout", true);
        let (_, crs) = project_crs(&p).unwrap();
        let area = BBox::new(331_950.0, 5_931_950.0, 332_450.0, 5_932_350.0);
        // Tiles only at the given zoom (and all of them there).
        let only_at = |zoom: u8, skip_first: bool| {
            let plan = geo::plan(&area, &crs, 0.3, &Limits { max_zoom: zoom, ..Default::default() }).unwrap();
            assert_eq!(plan.zoom, zoom);
            let mut m = MemoryFetch { missing_is_empty: true, ..Default::default() };
            for t in plan.tiles.iter().skip(usize::from(skip_first)) {
                let r = geo::tile_request("mem://{z}/{x}/{y}", t, 256, None);
                m.tiles.insert(r.url, RgbImage::filled(256, 256, [7, 8, 90]).encode_png().unwrap());
            }
            m
        };
        let line = "URL=mem://{z}/{x}/{y} BOX=331950,5931950,332450,5932350 RES=0.3 CACHE=off";
        let mut host = TestHost::new();
        with_config(&p, || {
            // Zoom 19 is what RES=0.3 asks for; the source has zoom 18 only.
            imagery_with(&mut host, &format!("{line} NAME=z18"), &only_at(18, false));
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            let told: Vec<&String> = host.infos.iter().filter(|m| m.contains("has no zoom")).collect();
            assert_eq!(told.len(), 1, "{:?}", host.infos);
            assert!(told[0].contains("custom URL has no zoom 19 here; used zoom 18 (about 0.") && told[0].contains("m per pixel)"), "{}", told[0]);
            let s = Sidecar::load(&p.dir, "z18").unwrap();
            assert_eq!((s.zoom, s.res), (18, 0.3), "the picture keeps its RES=");
            let png = RgbImage::decode(&std::fs::read(Sidecar::dir(&p.dir).join("z18.png")).unwrap()).unwrap();
            assert!(png.data.chunks_exact(3).all(|px| px[2] == 90), "every pixel comes from a zoom-18 tile");
            // Three zooms out is still found; the message names the first and the last.
            host.infos.clear();
            imagery_with(&mut host, &format!("{line} NAME=z16"), &only_at(16, false));
            assert!(host.errors.is_empty() && host.infos.iter().any(|m| m.contains("has no zoom 19 here; used zoom 16")), "{:?} {:?}", host.errors, host.infos);
            // Nothing within four zooms: the old refusal.
            let e = imagery_with_err(&mut host, &format!("{line} NAME=z14"), &only_at(14, false));
            assert!(e.contains("no tile has an image"), "{e}");
            assert!(Sidecar::load(&p.dir, "z14").is_err());
            // Zoom 19 present: no fallback, no message. Partly present: the same.
            host.errors.clear();
            for (name, skip) in [("all", false), ("part", true)] {
                host.infos.clear();
                imagery_with(&mut host, &format!("{line} NAME={name}"), &only_at(19, skip));
                assert!(host.errors.is_empty() && !host.infos.iter().any(|m| m.contains("has no zoom")), "{:?} {:?}", host.errors, host.infos);
                assert_eq!(Sidecar::load(&p.dir, name).unwrap().zoom, 19);
            }
        });
    }

    #[test]
    fn refusals_name_the_fix() {
        let fetch = MemoryFetch::default();
        // No coordinate system.
        let p = edmonton_project("imagery-nocrs", false);
        let mut host = TestHost::new();
        with_config(&p, || {
            let e = imagery_with_err(&mut host, "BOX=0,0,100,100 RES=1 CACHE=off", &fetch);
            assert!(e.contains("RD_COORDSYS"), "{e}");
        });
        let p = edmonton_project("imagery-caps", true);
        let mut host = TestHost::new();
        with_config(&p, || {
            let e = imagery_with_err(&mut host, "BOX=0,0,100000,100000 RES=1 CACHE=off", &fetch);
            assert!(e.contains("Mpx") && e.contains("Use RES="), "{e}");
            let e = imagery_with_err(&mut host, "BOX=0,0,10,10 RES=1 CACHE=off", &fetch);
            assert!(e.contains("fewer than"), "{e}");
            let e = imagery_with_err(&mut host, "SOURCE=nope BOX=0,0,100,100 CACHE=off", &fetch);
            assert!(e.contains("not a source") && e.contains("s2"), "{e}");
            let e = imagery_with_err(&mut host, "SOURCE=bc BOX=331950,5931950,332450,5932350 CACHE=off", &fetch);
            assert!(e.contains("does not cover"), "{e}");
            let e = imagery_with_err(&mut host, "SOURCE=esri BOX=331950,5931950,332450,5932350 CACHE=off", &fetch);
            assert!(e.contains("RD_IMAGERYKEY esri"), "{e}");
            // A failing tile is reported with its URL, never a key.
            let strict = MemoryFetch::default();
            let e = imagery_with_err(&mut host, "URL=mem://{z}/{x}/{y}?token=SECRET BOX=331950,5931950,332450,5932350 RES=5 CACHE=off", &strict);
            assert!(e.contains("fetching tiles") && e.contains("token=***") && !e.contains("SECRET"), "{e}");
            // Without a project folder of pictures, DRAW says so.
            let e = imagery_with_err(&mut host, "DRAW", &fetch);
            assert!(e.contains("no imagery"), "{e}");
        });
    }

    #[test]
    fn pick_takes_two_corners_in_the_same_command() {
        let p = edmonton_project("imagery-pick", true);
        let mut host = TestHost::new();
        let fetch = MemoryFetch::default();
        with_config(&p, || {
            imagery_with(&mut host, "SOURCE=s2 PICK RES=20", &fetch);
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            assert_eq!(host.interactive, 1);
        });
        let mut pick = PickBox { line: "SOURCE=s2 RES=20".into(), first: None };
        assert!(matches!(pick.on_point([1.0, 2.0, 0.0]), CommandStep::NeedPoint));
        assert!(pick.prompt().contains("Opposite"));
        match pick.on_point([3.0, 4.0, 0.0]) {
            CommandStep::Dispatch(l) => assert_eq!(l, "RD_IMAGERY SOURCE=s2 RES=20 BOX=1.000,2.000,3.000,4.000"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn dialog_builds_the_typed_line_and_never_dispatches_into_a_pick() {
        let p = edmonton_project("imagery-dialog", true);
        let mut d = ImageryDialog::new(&p);
        assert!(d.modal_dialog().is_some());
        let s2 = SOURCES.iter().position(|s| s.id == "s2").unwrap() + 1;
        let mut v: HashMap<String, DialogValue> = HashMap::new();
        v.insert("source".into(), DialogValue::Choice { index: s2, text: String::new() });
        v.insert("area".into(), DialogValue::Choice { index: 2, text: String::new() });
        v.insert("box".into(), DialogValue::Text("1, 2, 3, 4".into()));
        v.insert("res".into(), DialogValue::Text("10".into()));
        v.insert("name".into(), DialogValue::Text("Site".into()));
        v.insert("jpeg".into(), DialogValue::Bool(true));
        v.insert("bilinear".into(), DialogValue::Bool(false));
        match d.on_dialog_response(DialogResponse::Submitted(v.clone())) {
            CommandStep::Dispatch(l) => assert_eq!(l, "RD_IMAGERY SOURCE=s2 BOX=1,2,3,4 RES=10 NAME=Site FORMAT=jpg RESAMPLE=nearest"),
            other => panic!("{other:?}"),
        }
        assert!(d.modal_dialog().is_none(), "answered: the host must not get the dialog again");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // A bad box reopens with the message and keeps the values.
        let mut d = ImageryDialog::new(&p);
        v.insert("box".into(), DialogValue::Text("1,2".into()));
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v.clone())), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap_or_default().contains("BOX="));
        assert_eq!(d.res, "10");
        assert!(d.modal_dialog().is_some());
        // Automatic source, project extent with a margin: the bare form plus MARGIN=.
        let mut d = ImageryDialog::new(&p);
        let mut v: HashMap<String, DialogValue> = HashMap::new();
        v.insert("source".into(), DialogValue::Choice { index: 0, text: String::new() });
        v.insert("area".into(), DialogValue::Choice { index: 0, text: String::new() });
        v.insert("margin".into(), DialogValue::Text("25".into()));
        match d.on_dialog_response(DialogResponse::Submitted(v.clone())) {
            CommandStep::Dispatch(l) => assert_eq!(l, "RD_IMAGERY MARGIN=25 NAME=imagery", "the suggested name"),
            other => panic!("{other:?}"),
        }
        // Pick: the dialog closes, the same command takes both corners, then dispatches BOX=.
        let mut d = ImageryDialog::new(&p);
        v.insert("area".into(), DialogValue::Choice { index: 1, text: String::new() });
        v.insert("res".into(), DialogValue::Text("2".into()));
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v.clone())), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none());
        assert!(d.prompt().contains("First corner"));
        assert!(matches!(d.on_point([10.0, 20.0, 0.0]), CommandStep::NeedPoint));
        match d.on_point([30.0, 40.0, 0.0]) {
            CommandStep::Dispatch(l) => assert_eq!(l, "RD_IMAGERY RES=2 NAME=imagery BOX=10.000,20.000,30.000,40.000"),
            other => panic!("{other:?}"),
        }
        // Custom URL with a space, or none at all, is refused before dispatch.
        let mut d = ImageryDialog::new(&p);
        let mut v: HashMap<String, DialogValue> = HashMap::new();
        v.insert("source".into(), DialogValue::Choice { index: SOURCES.len() + 1, text: String::new() });
        v.insert("url".into(), DialogValue::Text("".into()));
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v.clone())), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap_or_default().contains("Custom URL"));
        // Cancel.
        let mut d = ImageryDialog::new(&p);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }

    #[test]
    fn keys_command_never_prints_the_key() {
        let p = edmonton_project("imagery-keycmd", true);
        let mut host = TestHost::new();
        with_config(&p, || {
            imagery_key(&mut host, "esri AAPK-SECRET-123");
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            assert!(Keys::load().get("esri") == Some("AAPK-SECRET-123"));
            imagery_key(&mut host, "LIST");
            imagery_key(&mut host, "");
            assert!(host.infos.last().unwrap().contains("for: esri"), "{:?}", host.infos.last());
            for m in &host.infos {
                assert!(!m.contains("SECRET"), "{m}");
            }
            imagery_key(&mut host, "esri CLEAR");
            assert!(Keys::load().get("esri").is_none());
            imagery_key(&mut host, "bing x");
            assert!(host.errors.last().unwrap().contains("not a keyed source"));
            imagery_key(&mut host, "a b c");
            assert!(host.errors.last().unwrap().contains("RD_IMAGERYKEY <source> <key>"));
            // The key file is under the config dir, not the project.
            assert!(!Keys::path().starts_with(&p.dir));
            imagery_with(&mut host, "SOURCES", &MemoryFetch::default());
            assert!(host.infos.iter().any(|m| m.contains("esri:") && m.contains("needs RD_IMAGERYKEY")));
        });
    }
}
