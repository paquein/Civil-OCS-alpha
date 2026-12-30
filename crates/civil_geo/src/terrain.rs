// SPDX-License-Identifier: GPL-3.0-or-later
//! Online terrain: where elevation COGs for an area are found (a STAC
//! search, or Copernicus GLO-30's tile names), and several of them merged
//! onto one grid in project coordinates, the first layer with data at a
//! node winning. The bytes come through [`DemFetch`] so tests stay
//! offline ([`MemoryDem`]).

use crate::crs::{transform_bbox, Crs};
use crate::geotiff::GeoTiff;
use crate::resample::{grid_from_geotiff, TargetGrid};
use crate::source::TiffSource;
use crate::{BBox, GeoError, Result};
use std::collections::HashMap;
use std::time::Duration;

/// One elevation COG a STAC search returned.
#[derive(Debug, Clone, PartialEq)]
pub struct StacAsset {
    pub id: String,
    pub collection: String,
    /// The asset's `href`.
    pub url: String,
    /// The item's bbox, lon/lat.
    pub bbox: Option<BBox>,
    /// `proj:epsg` (or `proj:code` `EPSG:n`) of the item.
    pub epsg: Option<u32>,
    pub datetime: Option<String>,
}

/// `GET <api>/search?collections=…&bbox=…&limit=…` (STAC API item search;
/// `bbox` is lon/lat).
pub fn stac_search_url(api_root: &str, collections: &[&str], bbox: &BBox, limit: usize) -> String {
    let root = api_root.trim_end_matches('/');
    format!(
        "{root}/search?collections={}&bbox={:.6},{:.6},{:.6},{:.6}&limit={limit}",
        collections.join(","),
        bbox.min_x,
        bbox.min_y,
        bbox.max_x,
        bbox.max_y
    )
}

/// The items of a STAC search response that carry asset `asset_key`
/// (for CanElevation: `dtm`, the bare-earth model; `dsm` has the trees
/// and buildings), in the response's order.
pub fn parse_stac_search(json: &str, asset_key: &str) -> Result<Vec<StacAsset>> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| GeoError::Invalid(format!("STAC response is not JSON: {e}")))?;
    let Some(features) = v.get("features").and_then(|f| f.as_array()) else {
        return Err(GeoError::Invalid("STAC response has no 'features'".into()));
    };
    let mut out = Vec::new();
    for f in features {
        let Some(href) = f.pointer(&format!("/assets/{asset_key}/href")).and_then(|h| h.as_str()) else { continue };
        let props = f.get("properties");
        let epsg = props
            .and_then(|p| p.get("proj:epsg"))
            .and_then(|e| e.as_u64())
            .map(|e| e as u32)
            .or_else(|| props.and_then(|p| p.get("proj:code")).and_then(|c| c.as_str()).and_then(|c| c.strip_prefix("EPSG:")).and_then(|c| c.parse().ok()));
        let bbox = f.get("bbox").and_then(|b| b.as_array()).and_then(|b| {
            let n: Vec<f64> = b.iter().filter_map(|x| x.as_f64()).collect();
            (n.len() >= 4).then(|| BBox::new(n[0], n[1], n[n.len() - 2], n[n.len() - 1]))
        });
        out.push(StacAsset {
            id: f.get("id").and_then(|i| i.as_str()).unwrap_or("?").to_string(),
            collection: f.get("collection").and_then(|c| c.as_str()).unwrap_or("").to_string(),
            url: href.to_string(),
            bbox,
            epsg,
            datetime: props.and_then(|p| p.get("datetime")).and_then(|d| d.as_str()).map(str::to_string),
        });
    }
    Ok(out)
}

/// The Copernicus GLO-30 COGs on AWS open data.
pub const COPERNICUS_BASE: &str = "https://copernicus-dem-30m.s3.amazonaws.com";

/// One 1° × 1° Copernicus GLO-30 tile.
#[derive(Debug, Clone, PartialEq)]
pub struct CopernicusTile {
    /// `Copernicus_DSM_COG_10_N53_00_W114_00_DEM`.
    pub name: String,
    pub url: String,
    /// The degree cell, lon/lat.
    pub bbox: BBox,
}

/// The tile whose south-west corner is (`lat`, `lon`) in whole degrees:
/// `Copernicus_DSM_COG_10_<N|S>ll_00_<E|W>lll_00_DEM`.
pub fn copernicus_tile_name(lat: i32, lon: i32) -> String {
    let ns = if lat < 0 { 'S' } else { 'N' };
    let ew = if lon < 0 { 'W' } else { 'E' };
    format!("Copernicus_DSM_COG_10_{ns}{:02}_00_{ew}{:03}_00_DEM", lat.abs(), lon.abs())
}

/// The tiles covering `bbox` (lon/lat), west to east then south to north.
/// Tiles over open sea do not exist on the server (404): a fetch treats
/// that as "no data", not an error.
pub fn copernicus_tiles(bbox: &BBox) -> Vec<CopernicusTile> {
    let lat0 = bbox.min_y.floor().clamp(-90.0, 89.0) as i32;
    let lat1 = bbox.max_y.ceil().clamp(-89.0, 90.0) as i32;
    let lon0 = bbox.min_x.floor().clamp(-180.0, 179.0) as i32;
    let lon1 = bbox.max_x.ceil().clamp(-179.0, 180.0) as i32;
    let mut out = Vec::new();
    for lat in lat0..lat1.max(lat0 + 1) {
        for lon in lon0..lon1.max(lon0 + 1) {
            let name = copernicus_tile_name(lat, lon);
            out.push(CopernicusTile {
                url: format!("{COPERNICUS_BASE}/{name}/{name}.tif"),
                name,
                bbox: BBox::new(lon as f64, lat as f64, lon as f64 + 1.0, lat as f64 + 1.0),
            });
        }
    }
    out
}

/// An elevation layer that can be sampled onto a grid.
pub trait DemLayer {
    fn label(&self) -> String;
    /// The layer's pixel size in its own units, finest level.
    fn pixel_size(&self) -> f64;
    /// Elevations at the grid's nodes; `None` outside the layer or at
    /// NODATA. A layer that does not meet the grid gives all `None`.
    fn sample(&mut self, grid: &TargetGrid, grid_crs: &Crs) -> Result<Vec<Option<f64>>>;
}

/// A GeoTIFF as a layer; `crs` overrides the file's own.
pub struct TiffLayer<R: TiffSource> {
    pub tiff: GeoTiff<R>,
    pub crs: Option<Crs>,
    pub label: String,
}

impl<R: TiffSource> TiffLayer<R> {
    /// The CRS used for the file: the given one, else the file's.
    pub fn crs(&self) -> Result<Crs> {
        match &self.crs {
            Some(c) => Ok(c.clone()),
            None => self.tiff.info().crs(),
        }
    }
}

impl<R: TiffSource> DemLayer for TiffLayer<R> {
    fn label(&self) -> String {
        self.label.clone()
    }

    fn pixel_size(&self) -> f64 {
        let (px, py) = self.tiff.levels()[0].pixel_size();
        px.min(py)
    }

    fn sample(&mut self, grid: &TargetGrid, grid_crs: &Crs) -> Result<Vec<Option<f64>>> {
        let src = self.crs()?;
        let want = if grid_crs.same_as(&src) { grid.bbox() } else { transform_bbox(grid_crs, &src, &grid.bbox(), 16)? };
        if want.intersection(&self.tiff.info().bbox()).is_none() {
            return Ok(vec![None; grid.len()]);
        }
        match grid_from_geotiff(&mut self.tiff, grid, grid_crs, Some(&src)) {
            Ok(z) => Ok(z),
            // The window missed the raster after all (an edge touch).
            Err(GeoError::Invalid(m)) if m.contains("outside the raster") => Ok(vec![None; grid.len()]),
            Err(e) => Err(e),
        }
    }
}

/// Where STAC responses and COGs come from.
pub trait DemFetch {
    /// A small text resource (a STAC search).
    fn get_text(&self, url: &str) -> Result<String>;
    /// A COG opened for range reads; `None` when the server has no such
    /// file (404), which is how Copernicus says "sea". `crs` overrides
    /// the file's GeoKeys (what the catalogue says the file is in).
    fn open_tiff(&self, url: &str, label: &str, crs: Option<Crs>) -> Result<Option<Box<dyn DemLayer>>>;
}

/// The real thing: `ureq` over HTTPS.
pub struct HttpDem {
    pub timeout: Duration,
}

impl HttpDem {
    pub fn new(timeout: Duration) -> Self {
        HttpDem { timeout }
    }
}

impl DemFetch for HttpDem {
    fn get_text(&self, url: &str) -> Result<String> {
        let agent = crate::http::HttpSource::agent(self.timeout);
        let bytes = crate::http::HttpSource::get_all(&agent, url, 64 * 1024 * 1024)?;
        String::from_utf8(bytes).map_err(|e| GeoError::Http(format!("{url}: not UTF-8: {e}")))
    }

    fn open_tiff(&self, url: &str, label: &str, crs: Option<Crs>) -> Result<Option<Box<dyn DemLayer>>> {
        let agent = crate::http::HttpSource::agent(self.timeout);
        let head = agent.head(url).call().map_err(|e| GeoError::Http(format!("{url}: {e}")))?;
        match head.status().as_u16() {
            200 => {}
            404 | 403 => return Ok(None),
            s => return Err(GeoError::Http(format!("{url}: HTTP {s}"))),
        }
        let tiff = GeoTiff::open_source(crate::http::HttpSource::with_timeout(url, self.timeout))?;
        Ok(Some(Box::new(TiffLayer { tiff, crs, label: label.to_string() })))
    }
}

/// In-memory responses for tests: URL → text, URL → TIFF bytes. A URL in
/// neither map is a 404 for a TIFF and an error for text.
#[derive(Default)]
pub struct MemoryDem {
    pub texts: HashMap<String, String>,
    pub tiffs: HashMap<String, Vec<u8>>,
    /// Every URL opened, in order.
    pub opened: std::cell::RefCell<Vec<String>>,
}

impl DemFetch for MemoryDem {
    fn get_text(&self, url: &str) -> Result<String> {
        self.texts.get(url).cloned().ok_or_else(|| GeoError::Http(format!("{url}: HTTP 404")))
    }

    fn open_tiff(&self, url: &str, label: &str, crs: Option<Crs>) -> Result<Option<Box<dyn DemLayer>>> {
        self.opened.borrow_mut().push(url.to_string());
        let Some(bytes) = self.tiffs.get(url) else { return Ok(None) };
        let tiff = GeoTiff::from_bytes(bytes.clone())?;
        Ok(Some(Box::new(TiffLayer { tiff, crs, label: label.to_string() })))
    }
}

/// What [`merge_layers`] made.
#[derive(Debug, Clone, PartialEq)]
pub struct Merged {
    /// `GridData` order: `z[r * ncols + c]`, row 0 north.
    pub z: Vec<Option<f64>>,
    /// Each layer's label and how many nodes it supplied (the first
    /// layer with data at a node wins).
    pub per_layer: Vec<(String, usize)>,
    /// Nodes no layer covered.
    pub missing: usize,
}

/// Sample every layer in order onto `grid` and fill from each what the
/// earlier ones left empty. `progress(done, total)` after each layer; a
/// `false` from it stops with what is there so far (a deadline).
pub fn merge_layers(grid: &TargetGrid, grid_crs: &Crs, layers: &mut [Box<dyn DemLayer>], mut progress: impl FnMut(usize, usize) -> bool) -> Result<Merged> {
    let n = grid.len();
    let mut z: Vec<Option<f64>> = vec![None; n];
    let mut per_layer = Vec::with_capacity(layers.len());
    let total = layers.len();
    for (i, layer) in layers.iter_mut().enumerate() {
        let missing_before = z.iter().filter(|v| v.is_none()).count();
        let got = if missing_before == 0 {
            0
        } else {
            let s = layer.sample(grid, grid_crs)?;
            crate::resample::fill_missing(&mut z, &s)
        };
        per_layer.push((layer.label(), got));
        if !progress(i + 1, total) {
            break;
        }
    }
    let missing = z.iter().filter(|v| v.is_none()).count();
    Ok(Merged { z, per_layer, missing })
}

/// What [`merge_lazy`] made: like [`Merged`], with one entry per plan.
#[derive(Debug, Clone, PartialEq)]
pub struct MergedLazy {
    pub z: Vec<Option<f64>>,
    /// Per plan, in order: how many nodes it supplied (0 when it was
    /// absent, not needed, or past the stop).
    pub nodes: Vec<usize>,
    /// Plans the opener answered `None` for (the server has no file).
    pub absent: Vec<usize>,
    /// Plans never opened: nothing was missing any more, or the progress
    /// callback said stop.
    pub skipped: Vec<usize>,
    pub missing: usize,
    /// The progress callback stopped the merge.
    pub stopped: bool,
}

/// [`merge_layers`] with each plan opened only when the plans before it
/// left nodes empty: a Cloud Optimized GeoTIFF's header (its tile
/// tables) can be megabytes, so a fill-in layer nobody needs is never
/// fetched. `open` gives `None` for a file the server lacks.
/// `progress(done, total)` after each plan; `false` stops.
pub fn merge_lazy<P>(
    grid: &TargetGrid,
    grid_crs: &Crs,
    plans: &[P],
    mut open: impl FnMut(&P) -> Result<Option<Box<dyn DemLayer>>>,
    mut progress: impl FnMut(usize, usize) -> bool,
) -> Result<MergedLazy> {
    let n = grid.len();
    let mut out = MergedLazy { z: vec![None; n], nodes: vec![0; plans.len()], absent: Vec::new(), skipped: Vec::new(), missing: n, stopped: false };
    let total = plans.len();
    for (i, plan) in plans.iter().enumerate() {
        if out.stopped || out.missing == 0 {
            out.skipped.push(i);
            continue;
        }
        match open(plan)? {
            None => out.absent.push(i),
            Some(mut layer) => {
                let s = layer.sample(grid, grid_crs)?;
                out.nodes[i] = crate::resample::fill_missing(&mut out.z, &s);
                out.missing -= out.nodes[i];
            }
        }
        if !progress(i + 1, total) {
            out.stopped = true;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_tiff::{Sample, Spec};

    const STAC: &str = r#"{
      "type": "FeatureCollection",
      "features": [
        {"id": "3_4-mosaic-1m", "collection": "hrdem-mosaic-1m", "bbox": [-119.78, 51.14, -110.03, 56.88],
         "properties": {"datetime": "2025-10-16T12:00:00Z", "proj:epsg": 3979},
         "assets": {"dsm": {"href": "https://x/1m-dsm.tif"}, "dtm": {"href": "https://x/1m-dtm.tif"}, "extent": {"href": "https://x/e.geojson"}}},
        {"id": "no-dtm", "collection": "hrdem-lidar", "bbox": [0, 0, 1, 1],
         "properties": {"datetime": "2018-05-12T12:00:00Z"},
         "assets": {"dsm": {"href": "https://x/only-dsm.tif"}}},
        {"id": "mrdem", "collection": "mrdem-30", "bbox": [-178.63, 33.64, -8.50, 85.15],
         "properties": {"datetime": "2026-06-22T12:00:00Z", "proj:code": "EPSG:3979"},
         "assets": {"dtm": {"href": "https://x/mrdem-30-dtm.tif"}}}
      ],
      "links": []
    }"#;

    #[test]
    fn stac_search_url_and_parsing() {
        let url = stac_search_url("https://datacube.services.geo.ca/stac/api/", &["hrdem-lidar", "mrdem-30"], &BBox::new(-113.6, 53.5, -113.5, 53.6), 50);
        assert_eq!(url, "https://datacube.services.geo.ca/stac/api/search?collections=hrdem-lidar,mrdem-30&bbox=-113.600000,53.500000,-113.500000,53.600000&limit=50");
        let items = parse_stac_search(STAC, "dtm").unwrap();
        assert_eq!(items.len(), 2, "the item without a dtm asset is skipped");
        assert_eq!(items[0].url, "https://x/1m-dtm.tif");
        assert_eq!(items[0].epsg, Some(3979));
        assert_eq!(items[0].collection, "hrdem-mosaic-1m");
        assert_eq!(items[0].bbox, Some(BBox::new(-119.78, 51.14, -110.03, 56.88)));
        assert_eq!(items[1].id, "mrdem");
        assert_eq!(items[1].epsg, Some(3979), "proj:code is read too");
        assert_eq!(items[1].datetime.as_deref(), Some("2026-06-22T12:00:00Z"));
        assert_eq!(parse_stac_search(STAC, "dsm").unwrap().len(), 2);
        assert!(parse_stac_search("{\"type\":\"x\"}", "dtm").is_err());
        assert!(parse_stac_search("not json", "dtm").is_err());
        assert_eq!(parse_stac_search("{\"features\":[]}", "dtm").unwrap(), vec![]);
    }

    #[test]
    fn copernicus_tile_names_across_hemispheres() {
        assert_eq!(copernicus_tile_name(53, -114), "Copernicus_DSM_COG_10_N53_00_W114_00_DEM");
        assert_eq!(copernicus_tile_name(13, -90), "Copernicus_DSM_COG_10_N13_00_W090_00_DEM");
        assert_eq!(copernicus_tile_name(-34, 18), "Copernicus_DSM_COG_10_S34_00_E018_00_DEM");
        assert_eq!(copernicus_tile_name(0, 0), "Copernicus_DSM_COG_10_N00_00_E000_00_DEM");
        assert_eq!(copernicus_tile_name(-1, -1), "Copernicus_DSM_COG_10_S01_00_W001_00_DEM");
        // Edmonton, inside one tile.
        let t = copernicus_tiles(&BBox::new(-113.6, 53.5, -113.4, 53.6));
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].name, "Copernicus_DSM_COG_10_N53_00_W114_00_DEM");
        assert_eq!(t[0].url, "https://copernicus-dem-30m.s3.amazonaws.com/Copernicus_DSM_COG_10_N53_00_W114_00_DEM/Copernicus_DSM_COG_10_N53_00_W114_00_DEM.tif");
        assert_eq!(t[0].bbox, BBox::new(-114.0, 53.0, -113.0, 54.0));
        // San Salvador, across a degree line in longitude.
        let t = copernicus_tiles(&BBox::new(-89.3, 13.6, -88.9, 13.8));
        assert_eq!(t.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Copernicus_DSM_COG_10_N13_00_W090_00_DEM", "Copernicus_DSM_COG_10_N13_00_W089_00_DEM"]);
        // Across the equator and the prime meridian: four tiles, S/W first.
        let t = copernicus_tiles(&BBox::new(-0.5, -0.5, 0.5, 0.5));
        assert_eq!(
            t.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            ["Copernicus_DSM_COG_10_S01_00_W001_00_DEM", "Copernicus_DSM_COG_10_S01_00_E000_00_DEM", "Copernicus_DSM_COG_10_N00_00_W001_00_DEM", "Copernicus_DSM_COG_10_N00_00_E000_00_DEM"]
        );
        // A box on a tile edge still gives the tile.
        assert_eq!(copernicus_tiles(&BBox::new(-114.0, 53.0, -114.0, 53.0)).len(), 1);
        // Cape Town (south, east).
        let t = copernicus_tiles(&BBox::new(18.4, -34.0, 18.6, -33.9));
        assert_eq!(t.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Copernicus_DSM_COG_10_S34_00_E018_00_DEM"]);
    }

    /// A 1/3600° geographic raster with z = lat × 1000 (metres), full
    /// of NODATA in its west half, and a coarser second raster with z =
    /// lat × 1000 + 0.5. Merged onto a UTM 11N grid: the east half from
    /// the first, the west from the second, nothing missing.
    fn geographic_spec(x0: f64, y1: f64, w: usize, h: usize, pixel: f64, z: impl Fn(f64, f64) -> Option<f64>) -> Spec {
        let mut data = Vec::with_capacity(w * h);
        for row in 0..h {
            for col in 0..w {
                let lon = x0 + (col as f64 + 0.5) * pixel;
                let lat = y1 - (row as f64 + 0.5) * pixel;
                data.push(z(lon, lat).unwrap_or(-9999.0));
            }
        }
        Spec { width: w, height: h, data, sample: Sample::F32, tile: Some((64, 64)), nodata: Some("-9999".into()), epsg: 4326, geographic: true, origin: (x0, y1), pixel: (pixel, pixel), ..Spec::default() }
    }

    #[test]
    fn merges_two_geographic_layers_onto_a_utm_grid() {
        let utm = Crs::from_epsg(2955).unwrap();
        let px = 1.0 / 3600.0;
        let fine = geographic_spec(-113.6, 53.6, 720, 360, px, |lon, lat| (lon > -113.5).then_some(lat * 1000.0));
        let coarse = geographic_spec(-114.0, 54.0, 1200, 1200, 3.0 * px, |_, lat| Some(lat * 1000.0 + 0.5));
        let mut fetch = MemoryDem::default();
        fetch.tiffs.insert("mem://fine.tif".into(), fine.build());
        fetch.tiffs.insert("mem://coarse.tif".into(), coarse.build());
        assert!(fetch.open_tiff("mem://sea.tif", "sea", None).unwrap().is_none(), "a missing tile is None, not an error");
        let mut layers: Vec<Box<dyn DemLayer>> = vec![fetch.open_tiff("mem://fine.tif", "fine", None).unwrap().unwrap(), fetch.open_tiff("mem://coarse.tif", "coarse", None).unwrap().unwrap()];
        assert_eq!(*fetch.opened.borrow(), ["mem://sea.tif", "mem://fine.tif", "mem://coarse.tif"]);
        assert!((layers[0].pixel_size() - px).abs() < 1e-12);
        let (ex, ny) = utm.from_lonlat(-113.5, 53.55).unwrap();
        let grid = TargetGrid::covering(&BBox::new(ex - 400.0, ny - 300.0, ex + 400.0, ny + 300.0), 50.0).unwrap();
        let mut steps = Vec::new();
        let m = merge_layers(&grid, &utm, &mut layers, |d, t| {
            steps.push((d, t));
            true
        })
        .unwrap();
        assert_eq!(steps, [(1, 2), (2, 2)]);
        assert_eq!(m.missing, 0);
        assert_eq!(m.per_layer.len(), 2);
        assert!(m.per_layer[0].1 > 0 && m.per_layer[1].1 > 0, "{:?}", m.per_layer);
        assert_eq!(m.per_layer[0].1 + m.per_layer[1].1, grid.len());
        for row in 0..grid.nrows {
            for col in 0..grid.ncols {
                let (x, y) = grid.node(row, col);
                let (lon, lat) = utm.to_lonlat(x, y).unwrap();
                let got = m.z[row * grid.ncols + col].unwrap();
                // Away from the fine layer's edge, the fine value east of
                // -113.5 and the coarse (+0.5) value west of it.
                if lon > -113.5 + 2.0 * px {
                    assert!((got - lat * 1000.0).abs() < 2e-3, "({row},{col}) fine {got} vs {}", lat * 1000.0);
                } else if lon < -113.5 - 2.0 * px {
                    assert!((got - lat * 1000.0 - 0.5).abs() < 2e-3, "({row},{col}) coarse {got} vs {}", lat * 1000.0 + 0.5);
                }
            }
        }
        // A layer that doesn't meet the grid gives nothing and no error.
        let far = geographic_spec(10.0, 50.0, 10, 10, px, |_, _| Some(1.0));
        let mut only_far: Vec<Box<dyn DemLayer>> = vec![Box::new(TiffLayer { tiff: GeoTiff::from_bytes(far.build()).unwrap(), crs: None, label: "far".into() })];
        let m = merge_layers(&grid, &utm, &mut only_far, |_, _| true).unwrap();
        assert_eq!(m.missing, grid.len());
        assert_eq!(m.per_layer, vec![("far".to_string(), 0)]);
        // A stop from the progress callback keeps the first layer only.
        let m = merge_layers(&grid, &utm, &mut layers, |_, _| false).unwrap();
        assert_eq!(m.per_layer.len(), 1);
        assert!(m.missing > 0);

        // Lazy: the sea tile is absent, the coarse layer fills the fine one's
        // holes, and a third plan is never opened since nothing is missing.
        let plans = ["mem://sea.tif", "mem://fine.tif", "mem://coarse.tif", "mem://never.tif"];
        fetch.opened.borrow_mut().clear();
        let m = merge_lazy(&grid, &utm, &plans, |u| fetch.open_tiff(u, u, None), |_, _| true).unwrap();
        assert_eq!(m.absent, [0]);
        assert_eq!(m.skipped, [3]);
        assert_eq!(m.nodes[0], 0);
        assert!(m.nodes[1] > 0 && m.nodes[2] > 0 && m.nodes[1] + m.nodes[2] == grid.len(), "{:?}", m.nodes);
        assert_eq!(m.missing, 0);
        assert!(!m.stopped);
        assert_eq!(*fetch.opened.borrow(), ["mem://sea.tif", "mem://fine.tif", "mem://coarse.tif"], "never.tif is not opened");
        // Lazy with a stop after the first opened layer.
        let m = merge_lazy(&grid, &utm, &plans[1..], |u| fetch.open_tiff(u, u, None), |_, _| false).unwrap();
        assert!(m.stopped && m.missing > 0 && m.skipped == [1, 2], "{m:?}");
    }

    /// A file without GeoKeys takes the CRS from `crs_override`.
    #[test]
    fn crs_override_for_a_file_without_geokeys() {
        let utm = Crs::from_epsg(2955).unwrap();
        let mut spec = Spec { width: 8, height: 8, data: vec![7.0; 64], origin: (500000.0, 5900000.0), pixel: (10.0, 10.0), ..Spec::default() };
        spec.epsg = 32767;
        let mut fetch = MemoryDem::default();
        fetch.tiffs.insert("mem://raw.tif".into(), spec.build());
        let grid = TargetGrid { x0: 500010.0, y0: 5899930.0, dx: 10.0, dy: 10.0, ncols: 3, nrows: 3 };
        let mut layers = vec![fetch.open_tiff("mem://raw.tif", "raw", None).unwrap().unwrap()];
        assert!(merge_layers(&grid, &utm, &mut layers, |_, _| true).is_err(), "no CRS: refused");
        let mut layers = vec![fetch.open_tiff("mem://raw.tif", "raw", Some(utm.clone())).unwrap().unwrap()];
        let m = merge_layers(&grid, &utm, &mut layers, |_, _| true).unwrap();
        assert_eq!(m.z, vec![Some(7.0); 9]);
    }

    #[test]
    fn canada_atlas_lambert_is_known() {
        // CanElevation COGs are in EPSG:3979; the plugin converts through it.
        let lcc = Crs::from_epsg(3979).unwrap();
        let (x, y) = lcc.from_lonlat(-113.5, 53.55).unwrap();
        let (lon, lat) = lcc.to_lonlat(x, y).unwrap();
        assert!((lon + 113.5).abs() < 1e-9 && (lat - 53.55).abs() < 1e-9);
        // Edmonton is about 1.2 Mm west and 0.7 Mm north of the Lambert origin.
        assert!((-1_300_000.0..-1_100_000.0).contains(&x) && (650_000.0..750_000.0).contains(&y), "{x} {y}");
    }
}
