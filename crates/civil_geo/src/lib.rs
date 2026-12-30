// SPDX-License-Identifier: GPL-3.0-or-later
//! Headless geospatial helpers for Civil-OCS (no OCS dependencies):
//!
//! - [`crs`]: coordinate conversion between the project's EPSG system,
//!   geographic lon/lat, Web Mercator and any other EPSG code, through a
//!   pure-Rust port of PROJ.4.
//! - [`geotiff`]: single-band elevation GeoTIFFs, whole, by window, or
//!   tile by tile over HTTP range requests (Cloud Optimized GeoTIFFs).
//! - [`raster`]: an in-memory grid with its georeference and bilinear
//!   sampling.
//! - [`resample`]: a raster in its own CRS resampled onto a grid in
//!   project coordinates (what a grid surface takes).
//! - [`tiles`]: XYZ / Web Mercator tile arithmetic for online imagery.
//! - [`imagery`], [`rgb`] and [`worldfile`]: online imagery tiles fetched,
//!   mosaicked and resampled into the project CRS as an RGB picture with
//!   a world file.
//! - [`terrain`]: online elevation COGs found by a STAC search or
//!   Copernicus tile names, merged onto one grid.
//! - [`lidar`]: LAS/LAZ point clouds read in chunks and thinned to one
//!   point per grid cell (a drone survey as surface points).
//! - [`source`] and [`http`]: where the bytes come from (file, memory,
//!   HTTP range requests behind a trait so tests stay offline).

pub mod catalog;
pub mod crs;
pub mod geotiff;
pub mod http;
pub mod imagery;
pub mod lidar;
pub mod raster;
pub mod resample;
pub mod rgb;
pub mod source;
pub mod terrain;
pub mod tiles;
pub mod worldfile;

/// A tiny GeoTIFF writer for tests, also for other crates' tests with the
/// `test-support` feature.
#[cfg(any(test, feature = "test-support"))]
pub mod test_tiff;

/// A tiny LAS/LAZ writer for tests, likewise.
#[cfg(any(test, feature = "test-support"))]
pub mod test_las;

use std::fmt;

/// Everything this crate can fail with. Each message names what it is
/// about (the EPSG code, the tag, the URL) so a command can show it as is.
#[derive(Debug)]
pub enum GeoError {
    /// No definition for this EPSG code.
    UnknownEpsg(u32),
    /// A projection definition or a point the projection cannot handle.
    Proj(String),
    /// The TIFF is malformed or uses something unsupported.
    Tiff(String),
    /// A supported TIFF, but not as a single-band elevation grid.
    Unsupported(String),
    /// The LAS/LAZ point cloud is malformed or uses something unsupported.
    Las(String),
    /// Reading the bytes failed (file or HTTP).
    Io(std::io::Error),
    /// The HTTP server answered in a way a range read cannot use.
    Http(String),
    /// Bad arguments (an empty grid, a bbox outside the raster, ...).
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, GeoError>;

impl fmt::Display for GeoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GeoError::UnknownEpsg(c) => write!(f, "unknown coordinate system EPSG:{c}"),
            GeoError::Proj(m) => write!(f, "projection error: {m}"),
            GeoError::Tiff(m) => write!(f, "TIFF error: {m}"),
            GeoError::Las(m) => write!(f, "LAS error: {m}"),
            GeoError::Unsupported(m) => write!(f, "unsupported GeoTIFF: {m}"),
            GeoError::Io(e) => write!(f, "I/O error: {e}"),
            GeoError::Http(m) => write!(f, "HTTP error: {m}"),
            GeoError::Invalid(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for GeoError {}

impl From<std::io::Error> for GeoError {
    fn from(e: std::io::Error) -> Self {
        GeoError::Io(e)
    }
}

impl From<tiff::TiffError> for GeoError {
    fn from(e: tiff::TiffError) -> Self {
        match e {
            tiff::TiffError::IoError(e) => GeoError::Io(e),
            other => GeoError::Tiff(other.to_string()),
        }
    }
}

impl From<proj4rs::errors::Error> for GeoError {
    fn from(e: proj4rs::errors::Error) -> Self {
        GeoError::Proj(e.to_string())
    }
}

/// An axis-aligned box in some CRS: `min_x..=max_x`, `min_y..=max_y`
/// (easting/northing, or lon/lat in degrees for a geographic CRS).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BBox {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl BBox {
    pub fn new(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> Self {
        Self { min_x: min_x.min(max_x), min_y: min_y.min(max_y), max_x: min_x.max(max_x), max_y: min_y.max(max_y) }
    }

    /// The smallest box holding these points (NaN points are skipped).
    /// `None` when none is finite.
    pub fn of_points(pts: &[(f64, f64)]) -> Option<Self> {
        let mut b: Option<BBox> = None;
        for &(x, y) in pts {
            if !(x.is_finite() && y.is_finite()) {
                continue;
            }
            b = Some(match b {
                None => BBox { min_x: x, min_y: y, max_x: x, max_y: y },
                Some(b) => BBox { min_x: b.min_x.min(x), min_y: b.min_y.min(y), max_x: b.max_x.max(x), max_y: b.max_y.max(y) },
            });
        }
        b
    }

    pub fn width(&self) -> f64 {
        self.max_x - self.min_x
    }

    pub fn height(&self) -> f64 {
        self.max_y - self.min_y
    }

    pub fn center(&self) -> (f64, f64) {
        ((self.min_x + self.max_x) / 2.0, (self.min_y + self.max_y) / 2.0)
    }

    /// Grown by `m` on every side.
    pub fn buffered(&self, m: f64) -> Self {
        BBox { min_x: self.min_x - m, min_y: self.min_y - m, max_x: self.max_x + m, max_y: self.max_y + m }
    }

    pub fn intersection(&self, o: &BBox) -> Option<BBox> {
        let b = BBox {
            min_x: self.min_x.max(o.min_x),
            min_y: self.min_y.max(o.min_y),
            max_x: self.max_x.min(o.max_x),
            max_y: self.max_y.min(o.max_y),
        };
        (b.min_x <= b.max_x && b.min_y <= b.max_y).then_some(b)
    }

    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.min_x && x <= self.max_x && y >= self.min_y && y <= self.max_y
    }
}
