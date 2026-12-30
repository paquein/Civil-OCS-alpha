//! Online aerial imagery (`RD_IMAGERY`): the source table, the per-machine
//! API keys and tile cache, and the sidecar that describes each picture
//! saved under `<project>/imagery/`. The fetching and resampling live in
//! `civil_geo::imagery`; the command is `commands::imagery`.
//!
//! Sources are data, not code: a built-in source is a URL template with
//! `{z}/{x}/{y}` (or `{-y}` for TMS, or `{bbox}`/`{width}`/`{height}` for a
//! WMS GetMap in EPSG:3857) and `{key}` where a token goes, plus its
//! attribution and terms. Everything a picture needs to be redrawn is in
//! its sidecar; keys never leave this machine's config folder.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One imagery source the command knows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SourceDef {
    /// What `SOURCE=` takes (case-insensitive).
    pub id: &'static str,
    pub label: &'static str,
    /// Tile URL template; see the module docs for the placeholders.
    pub template: &'static str,
    /// Pixels per tile edge the template serves.
    pub tile_px: u32,
    /// The deepest zoom worth asking for.
    pub max_zoom: u8,
    /// Printed, stored in the sidecar and written on the picture's corner.
    pub attribution: &'static str,
    /// Licence or terms, for the sidecar and HELP.
    pub licence: &'static str,
    /// The key name in `imagery-keys.json` when the template has `{key}`.
    pub key: Option<&'static str>,
    /// Lon/lat box `[min_lon, min_lat, max_lon, max_lat]` the source
    /// covers; `None` for the whole world.
    pub coverage: Option<[f64; 4]>,
    /// How long fetched tiles may stay in the cache (the source's terms).
    pub cache_days: u32,
    /// Roughly the sharpest ground pixel the source has, metres: the
    /// default `RES=` and the order of "sharpest first".
    pub native_res: f64,
}

/// Built-in sources, sharpest first within each class. Checked live on
/// 2026-11-10 (one GetCapabilities or tile each): EOX, Ontario and BC
/// answered. Saskatchewan's `gis.saskatchewan.ca` has orthophoto index
/// layers but no public orthophoto tile or WMS service, so none is here.
pub const SOURCES: &[SourceDef] = &[
    SourceDef {
        id: "esri",
        label: "Esri World Imagery (API key)",
        template: "https://ibasemaps-api.arcgis.com/arcgis/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}?token={key}",
        tile_px: 256,
        max_zoom: 19,
        attribution: "Esri, Maxar, Earthstar Geographics, and the GIS User Community",
        licence: "ArcGIS Location Platform terms: basemap tiles may be cached for at most 24 hours; the picture made from them is for this project's own use",
        key: Some("esri"),
        coverage: None,
        cache_days: 1,
        native_res: 0.3,
    },
    SourceDef {
        id: "mapbox",
        label: "Mapbox Satellite (access token)",
        template: "https://api.mapbox.com/v4/mapbox.satellite/{z}/{x}/{y}@2x.jpg90?access_token={key}",
        tile_px: 512,
        max_zoom: 19,
        attribution: "© Mapbox © Maxar",
        licence: "Mapbox Terms of Service: tiles may be cached for at most 30 days; the picture made from them is for this project's own use",
        key: Some("mapbox"),
        coverage: None,
        cache_days: 30,
        native_res: 0.3,
    },
    SourceDef {
        id: "bc",
        label: "British Columbia Imagery WMS (1 m)",
        template: "https://openmaps.gov.bc.ca/imagex/ecw_wms.dll/?SERVICE=WMS&VERSION=1.1.1&REQUEST=GetMap&LAYERS=bc_bc_bc_xc1m_bcalb_1995_2004&STYLES=&SRS=EPSG:3857&BBOX={bbox}&WIDTH={width}&HEIGHT={height}&FORMAT=image/jpeg",
        tile_px: 256,
        max_zoom: 18,
        attribution: "Province of British Columbia, GeoBC: British Columbia Imagery WMS (1 m orthophoto mosaic, 1995–2004)",
        licence: "Province of British Columbia WMS: no fees; may not be cascaded through another WMS (verify the BC Data Catalogue terms for the layer)",
        key: None,
        coverage: Some([-139.1, 48.2, -114.0, 60.1]),
        cache_days: 30,
        native_res: 1.0,
    },
    SourceDef {
        id: "ontario",
        label: "Ontario Imagery Web Map Service (LIO)",
        template: "https://ws.lioservices.lrc.gov.on.ca/arcgis1071a/rest/services/LIO_Imagery/Ontario_Imagery_Web_Map_Service/MapServer/tile/{z}/{y}/{x}",
        tile_px: 256,
        max_zoom: 19,
        attribution: "Ontario Ministry of Natural Resources, Land Information Ontario: Ontario Imagery Web Map Service",
        licence: "Open Government Licence – Ontario (as published on Ontario GeoHub; verify for the area used)",
        key: None,
        coverage: Some([-95.2, 41.6, -74.3, 56.9]),
        cache_days: 30,
        native_res: 0.3,
    },
    SourceDef {
        id: "s2",
        label: "Sentinel-2 cloudless 2016 by EOX (10 m, CC BY 4.0)",
        template: "https://tiles.maps.eox.at/wmts/1.0.0/s2cloudless_3857/default/g/{z}/{y}/{x}.jpg",
        tile_px: 256,
        max_zoom: 14,
        attribution: "Sentinel-2 cloudless – https://s2maps.eu by EOX IT Services GmbH (Contains modified Copernicus Sentinel data 2016)",
        licence: "CC BY 4.0 (the 2017 and later EOX layers are CC BY-NC-SA 4.0, so they are not built in)",
        key: None,
        coverage: None,
        cache_days: 30,
        native_res: 10.0,
    },
];

/// The source `id` names, ignoring case.
pub fn find_source(id: &str) -> Option<&'static SourceDef> {
    let id = id.trim();
    SOURCES.iter().find(|s| s.id.eq_ignore_ascii_case(id))
}

impl SourceDef {
    pub fn covers(&self, lon: f64, lat: f64) -> bool {
        match self.coverage {
            None => true,
            Some([x0, y0, x1, y1]) => lon >= x0 && lon <= x1 && lat >= y0 && lat <= y1,
        }
    }
}

/// The source used when none is named: a keyed one with its key set
/// (sharpest first), else a provincial one covering the point, else
/// Sentinel-2.
pub fn choose_default(lon: f64, lat: f64, keys: &Keys) -> &'static SourceDef {
    let usable = |s: &&SourceDef| s.covers(lon, lat) && s.key.is_none_or(|k| keys.get(k).is_some());
    let mut candidates: Vec<&SourceDef> = SOURCES.iter().filter(usable).collect();
    candidates.sort_by(|a, b| a.native_res.partial_cmp(&b.native_res).unwrap_or(std::cmp::Ordering::Equal));
    candidates.first().copied().unwrap_or(&SOURCES[SOURCES.len() - 1])
}

/// API keys, per machine: `<plugin config>/imagery-keys.json`, never in a
/// project or a drawing. Values are never printed.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Keys(pub BTreeMap<String, String>);

impl Keys {
    pub fn path() -> PathBuf {
        crate::project::install_dir().join("imagery-keys.json")
    }

    pub fn load() -> Self {
        civil_engine::damaged::read_or_default(&Self::path())
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path();
        // A test that answers a dialog outside a config of its own (the
        // dialog sweeps do) must never write a key to this computer's.
        #[cfg(test)]
        if !path.starts_with(std::env::temp_dir()) {
            return Ok(());
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        civil_engine::history::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(&name.to_ascii_lowercase()).map(String::as_str).filter(|v| !v.is_empty())
    }

    pub fn set(&mut self, name: &str, value: &str) {
        self.0.insert(name.to_ascii_lowercase(), value.trim().to_owned());
    }

    pub fn clear(&mut self, name: &str) -> bool {
        self.0.remove(&name.to_ascii_lowercase()).is_some()
    }

    /// The names with a key, for messages (never the values).
    pub fn names(&self) -> Vec<String> {
        self.0.iter().filter(|(_, v)| !v.is_empty()).map(|(k, _)| k.clone()).collect()
    }
}

/// Where tiles are cached: `$XDG_CACHE_HOME/OpenCADStudio/plugins/<id>/imagery/<source>/`.
pub fn cache_dir(source_id: &str) -> PathBuf {
    let base = civil_engine::paths::cache_base();
    base.join("OpenCADStudio").join("plugins").join("io.github.paquein.civil").join("imagery").join(safe_name(source_id))
}

/// `s` as a file name: letters, digits, `-` and `_`; anything else `_`.
pub fn safe_name(s: &str) -> String {
    let mut out: String = s.trim().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    if out.is_empty() {
        out.push_str("image");
    }
    out
}

/// A picture's record, `<project>/imagery/<name>.json`, next to the image
/// and its world file. Enough to redraw it and to say where it came from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sidecar {
    pub name: String,
    /// The image file name (in the same folder).
    pub image: String,
    /// The source id, or `custom`.
    pub source: String,
    pub source_label: String,
    /// The template with `{key}` left as is: no token is stored.
    pub url_template: String,
    pub attribution: String,
    #[serde(default)]
    pub licence: String,
    /// `YYYY-MM-DD HH:MM:SS UTC`.
    pub fetched: String,
    pub epsg: u32,
    /// `[min_x, min_y, max_x, max_y]` in the project CRS (x east, y north).
    pub extent: [f64; 4],
    /// Metres per pixel.
    pub res: f64,
    pub width: usize,
    pub height: usize,
    pub zoom: u8,
    pub tiles: usize,
    pub resampling: String,
    /// The user's correction of where the picture sits
    /// (`RD_IMAGERYADJUST`), on top of the georeference it was fetched
    /// with; `None`: as fetched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adjust: Option<Adjust>,
}

/// A picture's position correction: turned by `rotation` degrees
/// (counter-clockwise) and scaled by `scale` about `pivot`, then moved
/// `east`, `north`. A similarity, so the picture keeps its shape.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Adjust {
    pub east: f64,
    pub north: f64,
    pub rotation: f64,
    pub scale: f64,
    pub pivot: [f64; 2],
}

/// The correction's sanity limits: a scale this far from 1, or a picture
/// point pair this close, is a mis-click, not a georeference error.
pub const ADJUST_SCALE_RANGE: (f64, f64) = (0.5, 2.0);
pub const ADJUST_MIN_SPAN: f64 = 1.0;

impl Adjust {
    /// No change, about `pivot`.
    pub fn none(pivot: [f64; 2]) -> Self {
        Adjust { east: 0.0, north: 0.0, rotation: 0.0, scale: 1.0, pivot }
    }

    /// The complex factor `scale·e^{i·rotation}`.
    fn factor(&self) -> [f64; 2] {
        let t = self.rotation.to_radians();
        [self.scale * t.cos(), self.scale * t.sin()]
    }

    /// Where the fetched picture's point `p` lands.
    pub fn apply(&self, p: [f64; 2]) -> [f64; 2] {
        let [ar, ai] = self.factor();
        let (u, v) = (p[0] - self.pivot[0], p[1] - self.pivot[1]);
        [self.pivot[0] + self.east + ar * u - ai * v, self.pivot[1] + self.north + ai * u + ar * v]
    }

    /// A vector of the fetched picture, turned and scaled.
    pub fn turn(&self, d: [f64; 2]) -> [f64; 2] {
        let [ar, ai] = self.factor();
        [ar * d[0] - ai * d[1], ai * d[0] + ar * d[1]]
    }

    /// This correction followed by `z ↦ a·z + b` (a correction measured on
    /// the picture as it is drawn now), about the same pivot.
    fn then(&self, a: [f64; 2], b: [f64; 2]) -> Self {
        let mul = |x: [f64; 2], y: [f64; 2]| [x[0] * y[0] - x[1] * y[1], x[0] * y[1] + x[1] * y[0]];
        let total = mul(a, self.factor());
        let c = self.pivot;
        // z' = c + t + A·(z − c) with A = a·A1 and t = a·(c + t1) + b − c.
        let ct = [c[0] + self.east, c[1] + self.north];
        let at = mul(a, ct);
        Adjust {
            east: at[0] + b[0] - c[0],
            north: at[1] + b[1] - c[1],
            rotation: total[1].atan2(total[0]).to_degrees(),
            scale: (total[0] * total[0] + total[1] * total[1]).sqrt(),
            pivot: c,
        }
    }

    /// This correction followed by the one that moves each drawn point
    /// `from[i]` onto `to[i]`: one pair moves, two pairs move, turn and
    /// scale. Refuses pairs too close together or a scale out of
    /// [`ADJUST_SCALE_RANGE`].
    pub fn fit(&self, from: &[[f64; 2]], to: &[[f64; 2]]) -> Result<Self, String> {
        let (a, b) = match (from, to) {
            ([p], [q]) => ([1.0, 0.0], [q[0] - p[0], q[1] - p[1]]),
            ([p1, p2], [q1, q2]) => {
                let dp = [p2[0] - p1[0], p2[1] - p1[1]];
                let dq = [q2[0] - q1[0], q2[1] - q1[1]];
                let n = dp[0] * dp[0] + dp[1] * dp[1];
                if n.sqrt() < ADJUST_MIN_SPAN || (dq[0] * dq[0] + dq[1] * dq[1]).sqrt() < ADJUST_MIN_SPAN {
                    return Err(format!("the two points of a pair set are less than {ADJUST_MIN_SPAN} m apart: pick points far apart, near opposite corners"));
                }
                // a = dq / dp (complex).
                let a = [(dq[0] * dp[0] + dq[1] * dp[1]) / n, (dq[1] * dp[0] - dq[0] * dp[1]) / n];
                let b = [q1[0] - (a[0] * p1[0] - a[1] * p1[1]), q1[1] - (a[0] * p1[1] + a[1] * p1[0])];
                (a, b)
            }
            _ => return Err("give one or two point pairs".into()),
        };
        let out = self.then(a, b);
        out.check()?;
        Ok(out)
    }

    /// Refuse a scale out of range or a value that is not a number.
    pub fn check(&self) -> Result<(), String> {
        if ![self.east, self.north, self.rotation, self.scale].iter().all(|x| x.is_finite()) {
            return Err("the correction is not a number".into());
        }
        let (lo, hi) = ADJUST_SCALE_RANGE;
        if !(lo..=hi).contains(&self.scale) {
            return Err(format!("scale {:.4} is out of {lo}–{hi}: check the points picked (a picture point, then the true point)", self.scale));
        }
        Ok(())
    }

    pub fn is_none(&self) -> bool {
        self.east == 0.0 && self.north == 0.0 && self.rotation == 0.0 && self.scale == 1.0
    }

    /// `moved 1.230 m E, 0.450 m N, turned 0.0200°, scale 1.000300`.
    pub fn describe(&self) -> String {
        format!("moved {:.3} m E, {:.3} m N, turned {:.4}°, scale {:.6}", self.east, self.north, self.rotation, self.scale)
    }
}

impl Sidecar {
    /// The picture's own corner-based transform as fetched (north-up).
    pub fn fetched_transform(&self) -> civil_geo::raster::GeoTransform {
        let [x0, y0, x1, y1] = self.extent;
        let (w, h) = (self.width.max(1) as f64, self.height.max(1) as f64);
        civil_geo::raster::GeoTransform::north_up(x0, y1, (x1 - x0) / w, (y1 - y0) / h)
    }

    /// The transform with the correction applied: what the world file holds.
    pub fn placed_transform(&self) -> civil_geo::raster::GeoTransform {
        let t = self.fetched_transform();
        let Some(a) = self.adjust.filter(|a| !a.is_none()) else { return t };
        let [x0, y0] = a.apply([t.x0, t.y0]);
        let col = a.turn([t.dx, 0.0]);
        let row = a.turn([0.0, t.dy]);
        civil_geo::raster::GeoTransform { x0, y0, dx: col[0], ry: col[1], rx: row[0], dy: row[1] }
    }

    /// Write the world file beside the image from [`Self::placed_transform`].
    pub fn write_world(&self, project_dir: &Path) -> Result<(), String> {
        let world = civil_geo::worldfile::world_file_path(&self.image_path(project_dir));
        civil_geo::worldfile::WorldFile::from_transform(&self.placed_transform()).write(&world).map_err(|e| format!("{}: {e}", world.display()))
    }

    /// The centre of the picture as fetched: a new correction's pivot.
    pub fn centre(&self) -> [f64; 2] {
        let [x0, y0, x1, y1] = self.extent;
        [(x0 + x1) / 2.0, (y0 + y1) / 2.0]
    }
}

impl Sidecar {
    pub fn dir(project_dir: &Path) -> PathBuf {
        project_dir.join("imagery")
    }

    pub fn path(project_dir: &Path, name: &str) -> PathBuf {
        Self::dir(project_dir).join(format!("{}.json", safe_name(name)))
    }

    pub fn image_path(&self, project_dir: &Path) -> PathBuf {
        Self::dir(project_dir).join(&self.image)
    }

    pub fn save(&self, project_dir: &Path) -> Result<PathBuf, String> {
        let path = Self::path(project_dir, &self.name);
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        civil_engine::history::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(path)
    }

    pub fn load(project_dir: &Path, name: &str) -> Result<Self, String> {
        let path = Self::path(project_dir, name);
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Every picture in the project, by name.
    pub fn list(project_dir: &Path) -> Vec<Sidecar> {
        let Ok(rd) = std::fs::read_dir(Self::dir(project_dir)) else { return Vec::new() };
        let mut v: Vec<Sidecar> = rd
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .filter_map(|t| serde_json::from_str(&t).ok())
            .collect();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        v
    }

    /// Remove the picture's three files; returns how many were there.
    pub fn delete(project_dir: &Path, name: &str) -> Result<usize, String> {
        let s = Self::load(project_dir, name)?;
        let image = s.image_path(project_dir);
        let world = civil_geo::worldfile::world_file_path(&image);
        let mut n = 0;
        for p in [image, world, Self::path(project_dir, name)] {
            if p.exists() {
                civil_engine::history::remove_file(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                n += 1;
            }
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_are_well_formed() {
        for s in SOURCES {
            assert!(civil_geo::imagery::template_is_tiled(s.template), "{}: not a tile template", s.id);
            assert_eq!(civil_geo::imagery::needs_key(s.template), s.key.is_some(), "{}: key marker and key name disagree", s.id);
            assert!(!s.attribution.is_empty() && !s.licence.is_empty(), "{}", s.id);
            assert!(s.native_res > 0.0 && s.cache_days > 0, "{}", s.id);
        }
        assert_eq!(find_source("ESRI").map(|s| s.id), Some("esri"));
        assert!(find_source("nope").is_none());
    }

    #[test]
    fn default_source_prefers_a_key_then_the_province_then_sentinel() {
        let mut keys = Keys::default();
        // Edmonton: no province source, no key → Sentinel-2.
        assert_eq!(choose_default(-113.5, 53.5, &keys).id, "s2");
        // Vancouver → BC; Toronto → Ontario.
        assert_eq!(choose_default(-123.1, 49.3, &keys).id, "bc");
        assert_eq!(choose_default(-79.4, 43.7, &keys).id, "ontario");
        // San Salvador → Sentinel-2.
        assert_eq!(choose_default(-89.2, 13.7, &keys).id, "s2");
        // A Mapbox key wins over the province, an Esri key over both (same native_res: first in the table).
        keys.set("MAPBOX", "pk.x");
        assert_eq!(choose_default(-123.1, 49.3, &keys).id, "mapbox");
        keys.set("esri", "AAPK");
        assert_eq!(choose_default(-89.2, 13.7, &keys).id, "esri");
        assert_eq!(keys.names(), vec!["esri".to_string(), "mapbox".to_string()]);
        assert!(keys.clear("Esri") && !keys.clear("esri"));
    }

    #[test]
    fn keys_live_in_the_config_dir_with_owner_only_permissions() {
        let _guard = crate::project::tests::CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let config = civil_engine::test_support::TempDir::new("ocs-imagery-keys");
        let old = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", config.path());
        let mut k = Keys::load();
        assert!(k.names().is_empty());
        k.set("esri", " TOKEN123 ");
        k.save().unwrap();
        let path = Keys::path();
        assert!(path.starts_with(config.path()), "{}", path.display());
        assert_eq!(Keys::load().get("ESRI"), Some("TOKEN123"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        match old {
            Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn sidecar_round_trip_and_names() {
        let root = civil_engine::test_support::TempDir::new("ocs-imagery-sidecar");
        let dir = root.path().join("P");
        std::fs::create_dir_all(Sidecar::dir(&dir)).unwrap();
        let s = Sidecar {
            name: "Site A".into(),
            image: "Site_A.png".into(),
            source: "s2".into(),
            source_label: "x".into(),
            url_template: "https://h/{z}/{x}/{y}?k={key}".into(),
            attribution: "a".into(),
            licence: "l".into(),
            fetched: "2026-11-10 00:00:00 UTC".into(),
            epsg: 2956,
            extent: [1.0, 2.0, 3.0, 4.0],
            res: 0.5,
            width: 4,
            height: 4,
            zoom: 17,
            tiles: 9,
            resampling: "bilinear".into(),
            adjust: None,
        };
        let path = s.save(&dir).unwrap();
        assert_eq!(path, dir.join("imagery/Site_A.json"));
        assert_eq!(Sidecar::load(&dir, "Site A").unwrap(), s);
        assert_eq!(Sidecar::list(&dir).len(), 1);
        std::fs::write(s.image_path(&dir), b"x").unwrap();
        assert_eq!(Sidecar::delete(&dir, "Site A").unwrap(), 2);
        assert!(Sidecar::list(&dir).is_empty());
        assert_eq!(safe_name("a b/c"), "a_b_c");
        assert_eq!(safe_name("  "), "image");
        assert!(cache_dir("s2").ends_with("imagery/s2"));
    }
}
