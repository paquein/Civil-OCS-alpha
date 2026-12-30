// SPDX-License-Identifier: GPL-3.0-or-later
//! Online terrain sources for `RD_TERRAIN`: which services, their
//! attribution, terms and vertical datum, the per-machine STAC cache and
//! the project's sidecar (`<project>/terrain/<name>.json`) that says
//! where a terrain surface came from.

use civil_geo::BBox;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// NRCan's CanElevation STAC API (HRDEM and MRDEM COGs).
pub const STAC_API: &str = "https://datacube.services.geo.ca/stac/api/";

/// The asset of a CanElevation item that is the bare-earth model.
pub const STAC_ASSET: &str = "dtm";

/// How a source's COGs are found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// A STAC search over these collections, in order of preference: a
    /// node takes the first collection with data there.
    Stac(&'static [&'static str]),
    /// Copernicus GLO-30 tiles by name.
    Copernicus,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SourceDef {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    /// The finest cell the source has, metres (the default `CELL=`).
    pub native_cell: f64,
    /// Said in the surface description, the sidecar and the message.
    pub vertical_datum: &'static str,
    pub attribution: &'static str,
    pub licence: &'static str,
    /// Lon/lat box the source covers; `None`: worldwide.
    pub coverage: Option<BBox>,
    /// What the data is good for.
    pub grade: &'static str,
}

/// Canada, roughly (CanElevation items are searched inside it).
pub const CANADA: BBox = BBox { min_x: -141.1, min_y: 41.6, max_x: -52.5, max_y: 83.2 };

pub const OGL_CANADA: &str = "Open Government Licence – Canada (open.canada.ca/en/open-government-licence-canada): free to use, with attribution";
pub const NRCAN_ATTRIBUTION: &str = "Contains information licensed under the Open Government Licence – Canada: Natural Resources Canada, CanElevation";
pub const CGVD2013: &str = "CGVD2013 orthometric heights (CGG2013a geoid)";

pub const SOURCES: &[SourceDef] = &[
    SourceDef {
        id: "hrdem",
        label: "HRDEM 1–2 m lidar (NRCan CanElevation)",
        // Lidar projects first: their COG headers open in a second, a
        // province-wide mosaic's takes twenty; the mosaics fill the rest.
        kind: Kind::Stac(&["hrdem-lidar", "hrdem-mosaic-1m", "hrdem-mosaic-2m"]),
        native_cell: 1.0,
        vertical_datum: CGVD2013,
        attribution: NRCAN_ATTRIBUTION,
        licence: OGL_CANADA,
        coverage: Some(CANADA),
        grade: "design grade where it covers (lidar bare earth, 1 m or 2 m)",
    },
    SourceDef {
        id: "mrdem",
        label: "MRDEM 30 m (NRCan CanElevation)",
        kind: Kind::Stac(&["mrdem-30"]),
        native_cell: 30.0,
        vertical_datum: CGVD2013,
        attribution: NRCAN_ATTRIBUTION,
        licence: OGL_CANADA,
        coverage: Some(CANADA),
        grade: "route studies and concept design, not final design (30 m)",
    },
    SourceDef {
        id: "copernicus",
        label: "Copernicus GLO-30 DEM (30 m, worldwide)",
        kind: Kind::Copernicus,
        native_cell: 30.0,
        vertical_datum: "EGM2008 geoid heights (orthometric)",
        attribution: "produced using Copernicus WorldDEM-30 © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018 provided under COPERNICUS by the European Union and ESA; all rights reserved",
        licence: "Copernicus DEM licence (free use with the attribution above; verify the current wording at spacedata.copernicus.eu)",
        coverage: None,
        grade: "route studies and concept design, not final design (30 m, a surface model: trees and buildings are in it)",
    },
];

pub fn find_source(id: &str) -> Option<&'static SourceDef> {
    SOURCES.iter().find(|s| s.id.eq_ignore_ascii_case(id))
}

impl SourceDef {
    pub fn covers(&self, lon: f64, lat: f64) -> bool {
        self.coverage.is_none_or(|b| b.contains(lon, lat))
    }
}

/// The sources tried in order without `SOURCE=`: HRDEM, then MRDEM, then
/// Copernicus for whatever is still empty in and around Canada (the box is
/// rough, so a US border area still gets data); Copernicus alone elsewhere.
pub fn choose_default(lon: f64, lat: f64) -> Vec<&'static SourceDef> {
    if CANADA.contains(lon, lat) {
        vec![find_source("hrdem").expect("hrdem"), find_source("mrdem").expect("mrdem"), find_source("copernicus").expect("copernicus")]
    } else {
        vec![find_source("copernicus").expect("copernicus")]
    }
}

/// Where STAC searches are cached:
/// `$XDG_CACHE_HOME/OpenCADStudio/plugins/<id>/terrain/stac/`.
pub fn stac_cache_dir() -> PathBuf {
    let base = civil_engine::paths::cache_base();
    base.join("OpenCADStudio").join("plugins").join("io.github.paquein.civil").join("terrain").join("stac")
}

/// How long a cached STAC search is trusted.
pub const STAC_CACHE_TTL: Duration = Duration::from_secs(7 * 86_400);

/// The cached file for `url`, if it exists and is younger than the TTL.
pub fn stac_cached(url: &str) -> Option<String> {
    let path = stac_cache_path(url);
    let meta = std::fs::metadata(&path).ok()?;
    let age = meta.modified().ok()?.elapsed().ok()?;
    if age > STAC_CACHE_TTL {
        return None;
    }
    std::fs::read_to_string(&path).ok()
}

pub fn stac_store(url: &str, text: &str) {
    let path = stac_cache_path(url);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = civil_engine::history::write(path, text);
}

fn stac_cache_path(url: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    stac_cache_dir().join(format!("{:016x}.json", h.finish()))
}

/// `s` as a file name: letters, digits, `-` and `_`; anything else `_`.
pub fn safe_name(s: &str) -> String {
    crate::imagery::safe_name(s)
}

/// One layer that went into a terrain surface.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerRecord {
    pub label: String,
    pub url: String,
    /// Nodes this layer supplied.
    pub nodes: usize,
}

/// A terrain surface's record, `<project>/terrain/<name>.json`: where the
/// elevations came from, under which terms, and in which vertical datum.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sidecar {
    pub name: String,
    /// The surface the data went into (the new grid surface, or the
    /// points surface for `POINTS=`).
    pub surface: String,
    /// `hrdem`, `mrdem`, `copernicus`, `custom`, or `hrdem+mrdem`.
    pub source: String,
    pub source_label: String,
    pub layers: Vec<LayerRecord>,
    pub attribution: String,
    pub licence: String,
    pub vertical_datum: String,
    /// `YYYY-MM-DD HH:MM:SS UTC`.
    pub fetched: String,
    pub epsg: u32,
    /// `[min_x, min_y, max_x, max_y]` of the grid in the project CRS.
    pub extent: [f64; 4],
    pub cell: f64,
    pub ncols: usize,
    pub nrows: usize,
    pub nodes_with_data: usize,
    pub nodes_missing: usize,
    /// `true`: added as DEM points to `surface` instead of a grid surface.
    #[serde(default)]
    pub as_points: bool,
}

impl Sidecar {
    pub fn dir(project_dir: &Path) -> PathBuf {
        project_dir.join("terrain")
    }

    pub fn path(project_dir: &Path, name: &str) -> PathBuf {
        Self::dir(project_dir).join(format!("{}.json", safe_name(name)))
    }

    pub fn save(&self, project_dir: &Path) -> Result<PathBuf, String> {
        let dir = Self::dir(project_dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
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

    /// Every terrain record in the project, by name.
    pub fn list(project_dir: &Path) -> Vec<Sidecar> {
        let Ok(rd) = std::fs::read_dir(Self::dir(project_dir)) else { return Vec::new() };
        let mut v: Vec<Sidecar> = rd
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| e.path().file_stem().map(|s| s.to_string_lossy().into_owned()))
            .filter_map(|stem| Self::load(project_dir, &stem).ok())
            .collect();
        v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_sources_by_place() {
        let ids = |v: Vec<&SourceDef>| v.iter().map(|s| s.id).collect::<Vec<_>>();
        assert_eq!(ids(choose_default(-113.5, 53.5)), ["hrdem", "mrdem", "copernicus"], "Edmonton");
        assert_eq!(ids(choose_default(-89.2, 13.7)), ["copernicus"], "San Salvador");
        assert_eq!(ids(choose_default(-104.9, 39.7)), ["copernicus"], "Denver is outside the Canada box");
        assert!(find_source("HRDEM").unwrap().covers(-113.5, 53.5));
        assert!(!find_source("mrdem").unwrap().covers(-89.2, 13.7));
        assert!(find_source("copernicus").unwrap().covers(-89.2, 13.7));
        assert!(find_source("srtm").is_none());
        for s in SOURCES {
            assert!(!s.attribution.is_empty() && !s.licence.is_empty() && !s.vertical_datum.is_empty() && s.native_cell > 0.0);
        }
    }

    #[test]
    fn sidecar_round_trip_and_list() {
        let dir = civil_engine::test_support::TempDir::new("terrain-sidecar");
        let s = Sidecar {
            name: "Terrain HRDEM".into(),
            surface: "Terrain HRDEM".into(),
            source: "hrdem+mrdem".into(),
            source_label: "HRDEM, MRDEM".into(),
            layers: vec![LayerRecord { label: "hrdem-lidar AB-Edmonton-1m".into(), url: "https://x/dtm.tif".into(), nodes: 100 }],
            attribution: NRCAN_ATTRIBUTION.into(),
            licence: OGL_CANADA.into(),
            vertical_datum: CGVD2013.into(),
            fetched: "2026-11-10 12:00:00 UTC".into(),
            epsg: 2956,
            extent: [1.0, 2.0, 3.0, 4.0],
            cell: 2.0,
            ncols: 10,
            nrows: 12,
            nodes_with_data: 100,
            nodes_missing: 20,
            as_points: false,
        };
        let path = s.save(dir.path()).unwrap();
        assert_eq!(path, dir.path().join("terrain/Terrain_HRDEM.json"));
        assert_eq!(Sidecar::load(dir.path(), "Terrain HRDEM").unwrap(), s);
        assert_eq!(Sidecar::list(dir.path()).len(), 1);
        assert!(Sidecar::load(dir.path(), "nope").is_err());
    }

    #[test]
    fn stac_cache_round_trip() {
        let dir = civil_engine::test_support::TempDir::new("terrain-stac-cache");
        let _guard = crate::project::tests::CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let old = std::env::var_os("XDG_CACHE_HOME");
        std::env::set_var("XDG_CACHE_HOME", dir.path());
        assert_eq!(stac_cached("https://x/search?a"), None);
        stac_store("https://x/search?a", "{\"features\":[]}");
        assert_eq!(stac_cached("https://x/search?a").as_deref(), Some("{\"features\":[]}"));
        assert_eq!(stac_cached("https://x/search?b"), None);
        match old {
            Some(v) => std::env::set_var("XDG_CACHE_HOME", v),
            None => std::env::remove_var("XDG_CACHE_HOME"),
        }
    }
}
