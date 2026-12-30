// SPDX-License-Identifier: GPL-3.0-or-later
//! Online aerial imagery as one georeferenced picture in the project's
//! CRS: plan which Web Mercator tiles cover an area at a wanted ground
//! resolution, fetch them (XYZ/TMS templates or WMS GetMap per tile,
//! through a disk cache), mosaic them, and resample the mosaic onto a
//! north-up grid in the project CRS, pixel by pixel, so the result is
//! axis-aligned in the drawing (what Civil 3D does with its map data).
//!
//! Nothing here touches the network in tests: [`Fetch`] is a trait and
//! [`MemoryFetch`] serves synthetic tiles.

use crate::crs::{transform_bbox, transform_many, Crs};
use crate::raster::GeoTransform;
use crate::rgb::{Resampling, RgbImage};
use crate::tiles::{self, TileId};
use crate::{BBox, GeoError, Result};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

/// Where tile bytes come from. `Ok(None)` means the server has no tile
/// there (HTTP 404 or 204: outside the source's coverage), which is not an
/// error; the mosaic leaves that tile black.
pub trait Fetch: Sync {
    fn fetch(&self, url: &str) -> io::Result<Option<Vec<u8>>>;
}

/// Plain HTTP GET with `ureq` (rustls), one agent for every tile.
pub struct HttpFetch {
    agent: ureq::Agent,
    /// The most bytes one tile may be.
    pub max_bytes: u64,
}

impl HttpFetch {
    pub fn new(timeout: Duration) -> Self {
        HttpFetch { agent: crate::http::HttpSource::agent(timeout), max_bytes: 32 * 1024 * 1024 }
    }
}

impl Fetch for HttpFetch {
    fn fetch(&self, url: &str) -> io::Result<Option<Vec<u8>>> {
        let mut resp = self.agent.get(url).call().map_err(|e| io::Error::other(e.to_string()))?;
        match resp.status().as_u16() {
            200 => {
                let bytes = resp.body_mut().with_config().limit(self.max_bytes).read_to_vec().map_err(|e| io::Error::other(e.to_string()))?;
                Ok(Some(bytes))
            }
            404 | 204 => Ok(None),
            s => Err(io::Error::other(format!("HTTP {s}"))),
        }
    }
}

/// Tiles by URL, for tests. A URL not in the map is "no tile" when
/// `missing_is_empty`, else an error.
#[derive(Default)]
pub struct MemoryFetch {
    pub tiles: HashMap<String, Vec<u8>>,
    pub missing_is_empty: bool,
    /// How many requests were made (a cache test counts them).
    pub requests: std::sync::atomic::AtomicUsize,
}

impl Fetch for MemoryFetch {
    fn fetch(&self, url: &str) -> io::Result<Option<Vec<u8>>> {
        self.requests.fetch_add(1, Ordering::Relaxed);
        match self.tiles.get(url) {
            Some(b) => Ok(Some(b.clone())),
            None if self.missing_is_empty => Ok(None),
            None => Err(io::Error::other(format!("no such tile: {url}"))),
        }
    }
}

/// One tile's URL, its key-free form for messages and the cache, and the
/// cache file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileRequest {
    pub url: String,
    /// `url` with the key shown as `***`: safe to print.
    pub display: String,
    /// A file name derived from `display` (never from the key).
    pub cache_name: String,
    /// The key as substituted, so an error message can hide it.
    pub secret: Option<String>,
}

/// `template` with `{z}`, `{x}`, `{y}`, `{-y}` (XYZ/TMS), `{bbox}`
/// (the tile's EPSG:3857 box as `minx,miny,maxx,maxy`, for a WMS GetMap),
/// `{width}`/`{height}` (`tile_px`) and `{key}` filled in.
pub fn tile_request(template: &str, tile: &TileId, tile_px: u32, key: Option<&str>) -> TileRequest {
    let b = tile.bbox();
    let base = tile
        .url(template)
        .replace("{bbox}", &format!("{:.6},{:.6},{:.6},{:.6}", b.min_x, b.min_y, b.max_x, b.max_y))
        .replace("{width}", &tile_px.to_string())
        .replace("{height}", &tile_px.to_string());
    let display = base.replace("{key}", "***");
    let url = base.replace("{key}", key.unwrap_or(""));
    let cache_name = format!("{}_{}_{}_{}.bin", hash64(display.as_bytes()), tile.z, tile.x, tile.y);
    TileRequest { url, display, cache_name, secret: key.filter(|k| !k.is_empty()).map(str::to_owned) }
}

/// Whether a template needs a key (`{key}` in it).
pub fn needs_key(template: &str) -> bool {
    template.contains("{key}")
}

/// Whether a template can address a tile at all.
pub fn template_is_tiled(template: &str) -> bool {
    (template.contains("{z}") && template.contains("{x}") && (template.contains("{y}") || template.contains("{-y}"))) || template.contains("{bbox}")
}

/// FNV-1a, as hex: a stable name for a cache file.
pub fn hash64(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Tile bytes kept on disk for `ttl` (a source's terms set it); a file
/// older than that is fetched again.
pub struct DiskCache {
    pub dir: PathBuf,
    pub ttl: Duration,
}

impl DiskCache {
    pub fn new(dir: impl Into<PathBuf>, ttl: Duration) -> Self {
        DiskCache { dir: dir.into(), ttl }
    }

    pub fn get(&self, name: &str) -> Option<Vec<u8>> {
        let path = self.dir.join(name);
        let meta = std::fs::metadata(&path).ok()?;
        let age = SystemTime::now().duration_since(meta.modified().ok()?).unwrap_or(Duration::ZERO);
        if age > self.ttl || meta.len() == 0 {
            return None;
        }
        std::fs::read(&path).ok()
    }

    pub fn put(&self, name: &str, bytes: &[u8]) {
        if std::fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        let path = self.dir.join(name);
        let tmp = self.dir.join(format!("{name}.part{}", std::process::id()));
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    /// Delete cached tiles older than `ttl`; returns how many.
    pub fn sweep(&self) -> usize {
        let Ok(rd) = std::fs::read_dir(&self.dir) else { return 0 };
        let mut n = 0;
        for e in rd.flatten() {
            let Ok(meta) = e.metadata() else { continue };
            let age = meta.modified().ok().and_then(|m| SystemTime::now().duration_since(m).ok()).unwrap_or(Duration::ZERO);
            if age > self.ttl && std::fs::remove_file(e.path()).is_ok() {
                n += 1;
            }
        }
        n
    }
}

/// Caps on one request.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub max_pixels: usize,
    pub max_tiles: usize,
    pub max_zoom: u8,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_pixels: 25_000_000, max_tiles: 600, max_zoom: 19 }
    }
}

/// What one picture needs: the output grid in the project CRS and the
/// tiles that cover it.
#[derive(Debug, Clone, PartialEq)]
pub struct ImagePlan {
    pub zoom: u8,
    pub tiles: Vec<TileId>,
    /// Inclusive tile range `(x0, y0, x1, y1)`.
    pub range: (u32, u32, u32, u32),
    /// The area in EPSG:3857, grown by two tile pixels.
    pub merc_bbox: BBox,
    /// The output grid (north-up, square pixels of `res`).
    pub out: GeoTransform,
    pub width: usize,
    pub height: usize,
    pub res: f64,
    /// Latitude of the area's centre, degrees.
    pub lat: f64,
    /// The source's pixel size on the ground at the site, metres.
    pub source_res: f64,
}

/// `res` rounded up to two significant digits, for a suggestion.
pub fn round_up_2sig(res: f64) -> f64 {
    if !(res > 0.0) || !res.is_finite() {
        return res;
    }
    let p = 10f64.powi(res.log10().floor() as i32 - 1);
    (res / p).ceil() * p
}

/// Plan a picture of `area` (project CRS `crs`, metres) at `res` metres
/// per pixel. Refuses a geographic CRS, a bad resolution, and a picture
/// or tile count over `limits` with the smallest `RES` that would fit.
pub fn plan(area: &BBox, crs: &Crs, res: f64, limits: &Limits) -> Result<ImagePlan> {
    if crs.is_geographic() {
        return Err(GeoError::Invalid(format!(
            "the project coordinate system EPSG:{} is geographic (degrees); imagery needs a projected system (UTM, MTM, Lambert…)",
            crs.epsg().map(|c| c.to_string()).unwrap_or_else(|| "?".into())
        )));
    }
    if !(res > 0.0) || !res.is_finite() {
        return Err(GeoError::Invalid(format!("RES={res}: metres per pixel must be a positive number")));
    }
    if !(area.width() > 0.0 && area.height() > 0.0) {
        return Err(GeoError::Invalid("the area has no size: give two different corners".into()));
    }
    let unit = crs.to_meter();
    let width = (area.width() * unit / res).ceil().max(1.0) as usize;
    let height = (area.height() * unit / res).ceil().max(1.0) as usize;
    let pixels = width * height;
    if pixels > limits.max_pixels {
        let fit = round_up_2sig((area.width() * unit * area.height() * unit / limits.max_pixels as f64).sqrt() * 1.001);
        return Err(GeoError::Invalid(format!(
            "RES={res} over this area is {width} × {height} = {:.1} Mpx; the most is {:.1} Mpx. Use RES={fit} or more, or a smaller area.",
            pixels as f64 / 1e6,
            limits.max_pixels as f64 / 1e6
        )));
    }
    let res_units = res / unit;
    let out = GeoTransform::north_up(area.min_x, area.min_y + height as f64 * res_units, res_units, res_units);
    let merc = Crs::web_mercator();
    let (cx, cy) = area.center();
    let (_, lat) = crs.to_lonlat(cx, cy)?;
    if !lat.is_finite() || lat.abs() > 85.0 {
        return Err(GeoError::Invalid(format!("the area's centre is at latitude {lat:.2}°, outside Web Mercator tiles")));
    }
    let scale = tiles::mercator_scale(lat);
    let zoom = tiles::zoom_for_resolution(res, scale, limits.max_zoom);
    let source_res = tiles::resolution(zoom) / scale;
    let merc_bbox = transform_bbox(crs, &merc, area, 16)?.buffered(2.0 * tiles::resolution(zoom));
    let (tile_list, range) = tiles::tiles_covering(&merc_bbox, zoom);
    if tile_list.len() > limits.max_tiles {
        let fit = round_up_2sig(res * (tile_list.len() as f64 / limits.max_tiles as f64).sqrt() * 1.05);
        return Err(GeoError::Invalid(format!(
            "RES={res} needs {} tiles at zoom {zoom}; the most is {}. Use RES={fit} or more, or a smaller area.",
            tile_list.len(),
            limits.max_tiles
        )));
    }
    Ok(ImagePlan { zoom, tiles: tile_list, range, merc_bbox, out, width, height, res, lat, source_res })
}

/// What a fetch did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FetchReport {
    pub fetched: usize,
    pub cached: usize,
    /// Tiles the server has none of (outside coverage).
    pub empty: usize,
}

/// Fetch and decode every tile, `parallel` at a time, through `cache`
/// when given. `progress(done, total)` is called from this thread as
/// tiles arrive. Stops with an error at `deadline`, or when a tile fails
/// twice (its key-free URL in the message).
pub fn fetch_tiles(
    fetch: &dyn Fetch,
    reqs: &[(TileId, TileRequest)],
    cache: Option<&DiskCache>,
    parallel: usize,
    deadline: Option<Instant>,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<(Vec<(TileId, Option<RgbImage>)>, FetchReport)> {
    let total = reqs.len();
    let mut out: Vec<(TileId, Option<RgbImage>)> = reqs.iter().map(|(t, _)| (*t, None)).collect();
    let mut report = FetchReport::default();
    // Cached tiles first, on this thread: no network, no waiting.
    let mut todo: Vec<usize> = Vec::new();
    for (i, (_, r)) in reqs.iter().enumerate() {
        match cache.and_then(|c| c.get(&r.cache_name)) {
            Some(bytes) => match RgbImage::decode(&bytes) {
                Ok(img) => {
                    out[i].1 = Some(img);
                    report.cached += 1;
                }
                Err(_) => todo.push(i),
            },
            None => todo.push(i),
        }
    }
    progress(report.cached, total);
    if todo.is_empty() {
        return Ok((out, report));
    }
    let stop = AtomicBool::new(false);
    let (tx, rx) = mpsc::channel::<(usize, io::Result<Option<(Vec<u8>, RgbImage)>>)>();
    let parallel = parallel.clamp(1, 16).min(todo.len());
    let chunks: Vec<Vec<usize>> = (0..parallel).map(|k| todo.iter().copied().skip(k).step_by(parallel).collect()).collect();
    let result: Result<()> = std::thread::scope(|scope| {
        for chunk in &chunks {
            let tx = tx.clone();
            let stop = &stop;
            scope.spawn(move || {
                for &i in chunk {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let r = &reqs[i].1;
                    // One retry: tile servers drop the odd request.
                    let mut res = fetch.fetch(&r.url);
                    if res.is_err() && !stop.load(Ordering::Relaxed) {
                        res = fetch.fetch(&r.url);
                    }
                    let decoded = res.and_then(|b| match b {
                        None => Ok(None),
                        Some(bytes) => RgbImage::decode(&bytes).map(|img| Some((bytes, img))).map_err(|e| io::Error::other(e.to_string())),
                    });
                    if tx.send((i, decoded)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        let mut done = report.cached;
        let mut received = 0;
        while received < todo.len() {
            let wait = match deadline {
                Some(d) => d.saturating_duration_since(Instant::now()),
                None => Duration::from_secs(3600),
            };
            if wait.is_zero() {
                stop.store(true, Ordering::Relaxed);
                return Err(GeoError::Http(format!("timed out with {done} of {total} tiles")));
            }
            match rx.recv_timeout(wait.min(Duration::from_millis(500))) {
                Ok((i, Ok(Some((bytes, img))))) => {
                    if let Some(c) = cache {
                        c.put(&reqs[i].1.cache_name, &bytes);
                    }
                    out[i].1 = Some(img);
                    report.fetched += 1;
                }
                Ok((i, Ok(None))) => {
                    let _ = i;
                    report.empty += 1;
                }
                Ok((i, Err(e))) => {
                    stop.store(true, Ordering::Relaxed);
                    // A transport error may quote the URL: never with the key.
                    let r = &reqs[i].1;
                    let msg = match &r.secret {
                        Some(s) => e.to_string().replace(s.as_str(), "***"),
                        None => e.to_string(),
                    };
                    return Err(GeoError::Http(format!("{}: {msg}", r.display)));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            received += 1;
            done += 1;
            progress(done, total);
        }
        Ok(())
    });
    result?;
    Ok((out, report))
}

/// Lay the tiles of one zoom out in EPSG:3857; a missing tile stays
/// `fill`. Every tile must have the same pixel size.
pub fn mosaic(tiles: &[(TileId, Option<RgbImage>)], range: (u32, u32, u32, u32), fill: [u8; 3]) -> Result<(RgbImage, GeoTransform)> {
    let (x0, y0, x1, y1) = range;
    let first = tiles.iter().find_map(|(_, img)| img.as_ref()).ok_or_else(|| GeoError::Invalid("no tile has an image (all outside the source's coverage)".into()))?;
    let (tw, th) = (first.width, first.height);
    let z = tiles.first().map(|(t, _)| t.z).ok_or_else(|| GeoError::Invalid("no tiles".into()))?;
    let cols = (x1 - x0 + 1) as usize;
    let rows = (y1 - y0 + 1) as usize;
    let mut out = RgbImage::filled(cols * tw, rows * th, fill);
    let nw = TileId { z, x: x0, y: y0 }.bbox();
    let size = nw.width();
    let t = GeoTransform::north_up(nw.min_x, nw.max_y, size / tw as f64, size / th as f64);
    for (id, img) in tiles {
        let Some(img) = img else { continue };
        if id.z != z {
            return Err(GeoError::Invalid(format!("tile {id:?} is not at zoom {z}")));
        }
        if img.width != tw || img.height != th {
            return Err(GeoError::Invalid(format!("tile {id:?} is {}×{} px, others {tw}×{th}", img.width, img.height)));
        }
        if id.x < x0 || id.x > x1 || id.y < y0 || id.y > y1 {
            continue;
        }
        out.blit(img, ((id.x - x0) as usize * tw) as i64, ((id.y - y0) as usize * th) as i64);
    }
    Ok((out, t))
}

/// Resample `src` (georeferenced by `src_t` in `src_crs`) onto the
/// `width` × `height` grid `dst_t` in `dst_crs`: each output pixel's
/// centre is converted to the source CRS and sampled there. Pixels with
/// no source stay `fill`. Between CRSs the conversion runs every
/// `STEP` pixels along a row and is interpolated between, which is well
/// under a pixel of error for map projections.
pub fn reproject(
    src: &RgbImage,
    src_t: &GeoTransform,
    src_crs: &Crs,
    dst_crs: &Crs,
    dst_t: &GeoTransform,
    width: usize,
    height: usize,
    how: Resampling,
    fill: [u8; 3],
) -> Result<RgbImage> {
    const STEP: usize = 8;
    let mut out = RgbImage::filled(width, height, fill);
    let same = dst_crs.same_as(src_crs);
    let nsamp = width.div_ceil(STEP) + 1;
    let mut samples: Vec<(f64, f64)> = Vec::with_capacity(nsamp);
    for row in 0..height {
        let rowc = row as f64 + 0.5;
        if same {
            for col in 0..width {
                let (x, y) = dst_t.pixel_to_world(col as f64 + 0.5, rowc);
                let (sc, sr) = src_t.world_to_pixel(x, y);
                if let Some(px) = src.sample(sc, sr, how) {
                    out.set(col, row, px);
                }
            }
            continue;
        }
        samples.clear();
        for k in 0..nsamp {
            let col = (k * STEP).min(width) as f64;
            samples.push(dst_t.pixel_to_world(col + 0.5, rowc));
        }
        transform_many(dst_crs, src_crs, &mut samples)?;
        for col in 0..width {
            let k = col / STEP;
            let f = (col - k * STEP) as f64 / (((k + 1) * STEP).min(width) - k * STEP).max(1) as f64;
            let (ax, ay) = samples[k];
            let (bx, by) = samples[(k + 1).min(nsamp - 1)];
            if !(ax.is_finite() && ay.is_finite() && bx.is_finite() && by.is_finite()) {
                continue;
            }
            let (x, y) = (ax + (bx - ax) * f, ay + (by - ay) * f);
            let (sc, sr) = src_t.world_to_pixel(x, y);
            if let Some(px) = src.sample(sc, sr, how) {
                out.set(col, row, px);
            }
        }
    }
    Ok(out)
}

/// Path helpers for the picture's files: image, world file, sidecar.
pub fn image_paths(dir: &Path, name: &str, jpeg: bool) -> (PathBuf, PathBuf, PathBuf) {
    let image = dir.join(format!("{name}.{}", if jpeg { "jpg" } else { "png" }));
    let world = crate::worldfile::world_file_path(&image);
    let json = dir.join(format!("{name}.json"));
    (image, world, json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worldfile::WorldFile;

    /// A tile painted with one colour per (x, y), plus a 2-pixel black
    /// border, so a mosaic's seams can be checked.
    fn synthetic_tile(t: &TileId, px: usize) -> RgbImage {
        let rgb = tile_colour(t);
        let mut img = RgbImage::filled(px, px, rgb);
        for i in 0..px {
            for b in 0..2 {
                img.set(i, b, [0, 0, 0]);
                img.set(b, i, [0, 0, 0]);
            }
        }
        img
    }

    fn tile_colour(t: &TileId) -> [u8; 3] {
        [(t.x % 7 * 36) as u8 + 3, (t.y % 7 * 36) as u8 + 3, t.z.wrapping_mul(13)]
    }

    fn memory_source(template: &str, tiles: &[TileId], px: usize) -> MemoryFetch {
        let mut m = MemoryFetch::default();
        for t in tiles {
            let r = tile_request(template, t, px as u32, None);
            m.tiles.insert(r.url, synthetic_tile(t, px).encode_png().unwrap());
        }
        m
    }

    #[test]
    fn tile_requests_fill_every_placeholder_and_hide_the_key() {
        let t = TileId { z: 3, x: 5, y: 2 };
        let r = tile_request("https://h/{z}/{x}/{y}.png?token={key}", &t, 256, Some("SECRET"));
        assert_eq!(r.url, "https://h/3/5/2.png?token=SECRET");
        assert_eq!(r.display, "https://h/3/5/2.png?token=***");
        assert!(!r.cache_name.contains("SECRET"));
        assert!(r.cache_name.ends_with("_3_5_2.bin"));
        // The cache name does not depend on the key, so two keys share tiles.
        let r2 = tile_request("https://h/{z}/{x}/{y}.png?token={key}", &t, 256, Some("OTHER"));
        assert_eq!(r.cache_name, r2.cache_name);
        assert_eq!(r.secret.as_deref(), Some("SECRET"));
        assert_eq!(tile_request("a/{z}/{x}/{y}", &t, 256, None).secret, None);
        let w = tile_request("https://wms?BBOX={bbox}&WIDTH={width}&HEIGHT={height}", &TileId { z: 0, x: 0, y: 0 }, 256, None);
        assert_eq!(w.url, "https://wms?BBOX=-20037508.342789,-20037508.342789,20037508.342789,20037508.342789&WIDTH=256&HEIGHT=256");
        assert!(template_is_tiled("a/{z}/{x}/{-y}"));
        assert!(template_is_tiled("a?bbox={bbox}"));
        assert!(!template_is_tiled("a/{z}/{x}"));
        assert!(needs_key("a?k={key}") && !needs_key("a"));
    }

    #[test]
    fn plan_edmonton_utm_and_refusals() {
        let utm = Crs::from_epsg(2956).unwrap(); // NAD83(CSRS) UTM 12N
        let area = BBox::new(330_000.0, 5_930_000.0, 331_000.0, 5_930_500.0);
        let p = plan(&area, &utm, 1.0, &Limits::default()).unwrap();
        assert_eq!((p.width, p.height), (1000, 500));
        assert_eq!(p.out, GeoTransform::north_up(330_000.0, 5_930_500.0, 1.0, 1.0));
        assert_eq!(p.zoom, 17, "1 m/px at 53.5N is zoom 17");
        assert!((p.lat - 53.5).abs() < 0.3, "{}", p.lat);
        assert!(p.source_res < 1.0 && p.source_res > 0.5, "{}", p.source_res);
        assert!(p.tiles.len() >= 12 && p.tiles.len() <= 40, "{}", p.tiles.len());
        // Too many pixels: the message suggests a resolution that fits.
        let e = plan(&area, &utm, 0.05, &Limits::default()).unwrap_err().to_string();
        assert!(e.contains("Use RES=0.15") || e.contains("Use RES=0.14") || e.contains("Use RES=0.16"), "{e}");
        // Too many tiles.
        let e = plan(&area, &utm, 1.0, &Limits { max_tiles: 4, ..Default::default() }).unwrap_err().to_string();
        assert!(e.contains("tiles at zoom 17") && e.contains("Use RES="), "{e}");
        assert!(plan(&area, &utm, 0.0, &Limits::default()).is_err());
        assert!(plan(&area, &Crs::wgs84(), 1.0, &Limits::default()).unwrap_err().to_string().contains("geographic"));
        let flat = BBox::new(1.0, 2.0, 1.0, 5.0);
        assert!(plan(&flat, &utm, 1.0, &Limits::default()).is_err());
        assert_eq!(round_up_2sig(0.1234), 0.13);
        assert_eq!(round_up_2sig(12.34), 13.0);
    }

    #[test]
    fn mosaic_places_tiles_by_id_and_keeps_missing_ones_filled() {
        let ids = [TileId { z: 4, x: 3, y: 5 }, TileId { z: 4, x: 4, y: 5 }, TileId { z: 4, x: 3, y: 6 }];
        let tiles: Vec<(TileId, Option<RgbImage>)> = ids.iter().map(|t| (*t, Some(synthetic_tile(t, 16)))).chain([(TileId { z: 4, x: 4, y: 6 }, None)]).collect();
        let (img, t) = mosaic(&tiles, (3, 5, 4, 6), [7, 7, 7]).unwrap();
        assert_eq!((img.width, img.height), (32, 32));
        let nw = ids[0].bbox();
        assert_eq!((t.x0, t.y0), (nw.min_x, nw.max_y));
        assert!((t.dx - nw.width() / 16.0).abs() < 1e-9);
        assert_eq!(img.get(8, 8), tile_colour(&ids[0]));
        assert_eq!(img.get(24, 8), tile_colour(&ids[1]));
        assert_eq!(img.get(8, 24), tile_colour(&ids[2]));
        assert_eq!(img.get(24, 24), [7, 7, 7], "the missing tile keeps the fill");
        assert_eq!(img.get(16, 8), [0, 0, 0], "the second tile's border starts at its column");
        // The mosaic's georeference puts the second tile's west edge at its bbox.
        let (c, _) = t.world_to_pixel(ids[1].bbox().min_x, nw.max_y);
        assert!((c - 16.0).abs() < 1e-9);
    }

    #[test]
    fn fetch_decodes_through_the_cache_and_reports_empty_tiles() {
        let tpl = "mem://{z}/{x}/{y}";
        let ids = [TileId { z: 2, x: 1, y: 1 }, TileId { z: 2, x: 2, y: 1 }];
        let mut fetch = memory_source(tpl, &ids, 8);
        fetch.missing_is_empty = true;
        let missing = TileId { z: 2, x: 3, y: 1 };
        let reqs: Vec<(TileId, TileRequest)> = ids.iter().chain([&missing]).map(|t| (*t, tile_request(tpl, t, 8, None))).collect();
        let dir = std::env::temp_dir().join(format!("civil_geo_imagery_cache_{}", std::process::id()));
        let cache = DiskCache::new(&dir, Duration::from_secs(3600));
        let mut seen = Vec::new();
        let (tiles, rep) = fetch_tiles(&fetch, &reqs, Some(&cache), 2, None, &mut |d, t| seen.push((d, t))).unwrap();
        assert_eq!(rep, FetchReport { fetched: 2, cached: 0, empty: 1 });
        assert_eq!(seen.last(), Some(&(3, 3)));
        assert!(tiles[0].1.is_some() && tiles[1].1.is_some() && tiles[2].1.is_none());
        assert_eq!(tiles[0].1.as_ref().unwrap().get(4, 4), tile_colour(&ids[0]));
        // Second time: the two come from the cache, only the empty one is asked again.
        let before = fetch.requests.load(Ordering::Relaxed);
        let (_, rep) = fetch_tiles(&fetch, &reqs, Some(&cache), 2, None, &mut |_, _| {}).unwrap();
        assert_eq!(rep, FetchReport { fetched: 0, cached: 2, empty: 1 });
        assert_eq!(fetch.requests.load(Ordering::Relaxed) - before, 1);
        // An expired cache is fetched again.
        let stale = DiskCache::new(&dir, Duration::ZERO);
        let (_, rep) = fetch_tiles(&fetch, &reqs, Some(&stale), 2, None, &mut |_, _| {}).unwrap();
        assert_eq!(rep.fetched, 2);
        assert_eq!(stale.sweep(), 2);
        // A failing tile names its key-free URL.
        let strict = memory_source(tpl, &ids[..1], 8);
        let e = fetch_tiles(&strict, &reqs, None, 2, None, &mut |_, _| {}).unwrap_err().to_string();
        assert!(e.contains("mem://2/2/1") || e.contains("mem://2/3/1"), "{e}");
        // The transport's own message quoting the URL with the key is redacted too.
        let keyed: Vec<(TileId, TileRequest)> = [ids[1]].iter().map(|t| (*t, tile_request("mem://{z}/{x}/{y}?k={key}", t, 8, Some("HUSH")))).collect();
        let e = fetch_tiles(&strict, &keyed, None, 1, None, &mut |_, _| {}).unwrap_err().to_string();
        assert!(e.contains("k=***") && !e.contains("HUSH"), "{e}");
        // A deadline already past stops at once.
        let e = fetch_tiles(&fetch, &reqs, None, 1, Some(Instant::now()), &mut |_, _| {}).unwrap_err().to_string();
        assert!(e.contains("timed out"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reproject_same_crs_is_a_pixel_copy_and_utm_lands_on_the_right_tile() {
        let merc = Crs::web_mercator();
        let z = 12u8;
        // Tiles around Edmonton (53.5N, -113.5W): zoom 12 tile (756, 1324) and neighbours.
        let (ex, ey) = merc.from_lonlat(-113.5, 53.5).unwrap();
        let centre = tiles::tile_at(ex, ey, z);
        let mut ids = Vec::new();
        for dy in 0..2 {
            for dx in 0..2 {
                ids.push(TileId { z, x: centre.x + dx, y: centre.y + dy });
            }
        }
        let tiles: Vec<(TileId, Option<RgbImage>)> = ids.iter().map(|t| (*t, Some(synthetic_tile(t, 32)))).collect();
        let (m, mt) = mosaic(&tiles, (centre.x, centre.y, centre.x + 1, centre.y + 1), [0, 0, 0]).unwrap();
        // Same CRS, same grid: a copy.
        let copy = reproject(&m, &mt, &merc, &merc, &mt, m.width, m.height, Resampling::Nearest, [1, 1, 1]).unwrap();
        assert_eq!(copy, m);
        // Into UTM 12N: a 2 km box around a point inside the second tile.
        let utm = Crs::from_epsg(2956).unwrap();
        let t2 = ids[1].bbox();
        let (px, py) = ((t2.min_x + t2.max_x) / 2.0, (t2.min_y + t2.max_y) / 2.0);
        let (lon, lat) = merc.to_lonlat(px, py).unwrap();
        let (ux, uy) = utm.from_lonlat(lon, lat).unwrap();
        let area = BBox::new(ux - 1000.0, uy - 1000.0, ux + 1000.0, uy + 1000.0);
        let p = plan(&area, &utm, 20.0, &Limits { max_zoom: z, ..Default::default() }).unwrap();
        assert_eq!(p.zoom, z);
        let out = reproject(&m, &mt, &merc, &utm, &p.out, p.width, p.height, Resampling::Bilinear, [1, 1, 1]).unwrap();
        assert_eq!((out.width, out.height), (100, 100));
        assert_eq!(out.get(50, 50), tile_colour(&ids[1]), "the centre pixel comes from the second tile");
        // A pixel far to the south-west lies in the first tile of the second row or outside.
        let (c, r) = p.out.world_to_pixel(ux - 900.0, uy - 900.0);
        let px = out.get(c as usize, r as usize);
        assert!(px == tile_colour(&ids[1]) || px == tile_colour(&ids[3]) || px == [0, 0, 0] || px == [1, 1, 1], "{px:?}");
        // Every output pixel centre converts back into the mosaic (no fill left).
        assert!(!out.data.chunks_exact(3).any(|p| p == [1, 1, 1]), "a pixel found no source");
        // The world file written for the output round trips the plan's transform.
        let w = WorldFile::from_transform(&p.out);
        assert_eq!(WorldFile::parse(&w.to_text()).unwrap().to_transform(), p.out);
    }

    #[test]
    fn image_paths_follow_the_format() {
        let (i, w, j) = image_paths(Path::new("/p/imagery"), "site", false);
        assert_eq!(i, Path::new("/p/imagery/site.png"));
        assert_eq!(w, Path::new("/p/imagery/site.pgw"));
        assert_eq!(j, Path::new("/p/imagery/site.json"));
        assert_eq!(image_paths(Path::new("/p"), "s", true).1, Path::new("/p/s.jgw"));
    }
}
