// SPDX-License-Identifier: GPL-3.0-or-later
//! ESRI world files (`.pgw`, `.jgw`, `.tfw`, `.wld`): six lines that place
//! a raster in a CRS. Line order is `dx`, `ry`, `rx`, `dy`, then the world
//! coordinates of the **centre** of the top-left pixel, which is half a
//! pixel inside the corner [`GeoTransform`] uses (GDAL style).

use crate::raster::GeoTransform;
use crate::{GeoError, Result};
use std::path::Path;

/// The six world-file values, as the file holds them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldFile {
    /// Pixel width in world units (line 1, `A`).
    pub dx: f64,
    /// Row rotation (line 2, `D`).
    pub ry: f64,
    /// Column rotation (line 3, `B`).
    pub rx: f64,
    /// Pixel height, negative for a north-up image (line 4, `E`).
    pub dy: f64,
    /// World x of the centre of the top-left pixel (line 5, `C`).
    pub x_center: f64,
    /// World y of the centre of the top-left pixel (line 6, `F`).
    pub y_center: f64,
}

impl WorldFile {
    /// From a corner-based transform: the first pixel's centre is half a
    /// pixel along both axes from its top-left corner.
    pub fn from_transform(t: &GeoTransform) -> Self {
        let (xc, yc) = t.pixel_to_world(0.5, 0.5);
        WorldFile { dx: t.dx, ry: t.ry, rx: t.rx, dy: t.dy, x_center: xc, y_center: yc }
    }

    /// The corner-based transform this world file describes.
    pub fn to_transform(&self) -> GeoTransform {
        let x0 = self.x_center - 0.5 * self.dx - 0.5 * self.rx;
        let y0 = self.y_center - 0.5 * self.ry - 0.5 * self.dy;
        GeoTransform { x0, y0, dx: self.dx, dy: self.dy, rx: self.rx, ry: self.ry }
    }

    /// The six lines, enough digits for a round trip.
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        for v in [self.dx, self.ry, self.rx, self.dy, self.x_center, self.y_center] {
            s.push_str(&format!("{v:.10}\n"));
        }
        s
    }

    /// Six numbers, one per line (blank lines ignored).
    pub fn parse(text: &str) -> Result<Self> {
        let mut v = Vec::with_capacity(6);
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let x: f64 = line.parse().map_err(|_| GeoError::Invalid(format!("world file: '{line}' is not a number")))?;
            if !x.is_finite() {
                return Err(GeoError::Invalid(format!("world file: '{line}' is not finite")));
            }
            v.push(x);
        }
        if v.len() != 6 {
            return Err(GeoError::Invalid(format!("world file: 6 lines expected, {} found", v.len())));
        }
        if v[0] == 0.0 || v[3] == 0.0 {
            return Err(GeoError::Invalid("world file: a pixel size is 0".into()));
        }
        Ok(WorldFile { dx: v[0], ry: v[1], rx: v[2], dy: v[3], x_center: v[4], y_center: v[5] })
    }

    pub fn read(path: &Path) -> Result<Self> {
        Self::parse(&std::fs::read_to_string(path)?)
    }

    pub fn write(&self, path: &Path) -> Result<()> {
        Ok(std::fs::write(path, self.to_text())?)
    }
}

/// The world file's path for an image: `.png` → `.pgw`, `.jpg`/`.jpeg` →
/// `.jgw`, `.tif`/`.tiff` → `.tfw`, anything else → `.wld`.
pub fn world_file_path(image: &Path) -> std::path::PathBuf {
    let ext = image.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default();
    let wext = match ext.as_str() {
        "png" => "pgw",
        "jpg" | "jpeg" => "jgw",
        "tif" | "tiff" => "tfw",
        "gif" => "gfw",
        "bmp" => "bpw",
        _ => "wld",
    };
    image.with_extension(wext)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_through_text_and_transform() {
        let t = GeoTransform::north_up(500_000.0, 5_900_000.0, 0.5, 0.5);
        let w = WorldFile::from_transform(&t);
        assert_eq!((w.x_center, w.y_center), (500_000.25, 5_899_999.75));
        assert_eq!(w.dy, -0.5);
        let back = WorldFile::parse(&w.to_text()).unwrap();
        assert_eq!(back, w);
        assert_eq!(back.to_transform(), t);
        // A rotated transform also comes back.
        let r = GeoTransform { x0: 10.0, y0: 20.0, dx: 2.0, dy: -3.0, rx: 0.5, ry: -0.25 };
        let rw = WorldFile::from_transform(&r);
        let rt = WorldFile::parse(&rw.to_text()).unwrap().to_transform();
        for (a, b) in [(rt.x0, r.x0), (rt.y0, r.y0), (rt.dx, r.dx), (rt.dy, r.dy), (rt.rx, r.rx), (rt.ry, r.ry)] {
            assert!((a - b).abs() < 1e-9, "{a} vs {b}");
        }
    }

    #[test]
    fn parse_refuses_bad_files() {
        assert!(WorldFile::parse("1\n0\n0\n-1\n5\n").is_err());
        assert!(WorldFile::parse("1\n0\n0\n-1\n5\nx\n").is_err());
        assert!(WorldFile::parse("0\n0\n0\n-1\n5\n6\n").is_err());
        let w = WorldFile::parse(" 0.5 \n0\n\n0\n-0.5\n100.25\n200.75\n").unwrap();
        assert_eq!(w.to_transform(), GeoTransform::north_up(100.0, 201.0, 0.5, 0.5));
    }

    #[test]
    fn extensions() {
        assert_eq!(world_file_path(Path::new("a/b.png")), Path::new("a/b.pgw"));
        assert_eq!(world_file_path(Path::new("a/b.JPG")), Path::new("a/b.jgw"));
        assert_eq!(world_file_path(Path::new("a/b.tif")), Path::new("a/b.tfw"));
        assert_eq!(world_file_path(Path::new("a/b.webp")), Path::new("a/b.wld"));
    }
}
