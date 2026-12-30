// SPDX-License-Identifier: GPL-3.0-or-later
//! XYZ ("slippy map") tile arithmetic in Web Mercator (EPSG:3857), for
//! online imagery: which tiles cover a box at a zoom, where a tile sits,
//! and which zoom gives a wanted ground resolution.

use crate::BBox;

/// Half the width of the Web Mercator world in meters.
pub const WEB_MERCATOR_EXTENT: f64 = 20_037_508.342_789_244;
/// Pixels per tile edge of the usual tile sets.
pub const TILE_PIXELS: u32 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileId {
    pub z: u8,
    pub x: u32,
    pub y: u32,
}

impl TileId {
    /// The tile's box in EPSG:3857 (y grows south in tile space, north in
    /// meters).
    pub fn bbox(&self) -> BBox {
        let n = (1u64 << self.z) as f64;
        let size = 2.0 * WEB_MERCATOR_EXTENT / n;
        let min_x = -WEB_MERCATOR_EXTENT + self.x as f64 * size;
        let max_y = WEB_MERCATOR_EXTENT - self.y as f64 * size;
        BBox::new(min_x, max_y - size, min_x + size, max_y)
    }

    /// The TMS row (counted from the south) of this XYZ tile, for `{-y}`.
    pub fn tms_y(&self) -> u32 {
        (1u32 << self.z) - 1 - self.y
    }

    /// `template` with `{z}`, `{x}`, `{y}` and `{-y}` filled in.
    pub fn url(&self, template: &str) -> String {
        template
            .replace("{z}", &self.z.to_string())
            .replace("{x}", &self.x.to_string())
            .replace("{-y}", &self.tms_y().to_string())
            .replace("{y}", &self.y.to_string())
    }
}

/// Meters per pixel of a `TILE_PIXELS` tile at zoom `z` (at the equator).
pub fn resolution(z: u8) -> f64 {
    2.0 * WEB_MERCATOR_EXTENT / (TILE_PIXELS as f64 * (1u64 << z) as f64)
}

/// The smallest zoom (0..=max) whose pixels, scaled by `scale` (the
/// Mercator stretch `1/cos(lat)` at the site), are no larger than
/// `meters_per_pixel`. Returns `max` when none is.
pub fn zoom_for_resolution(meters_per_pixel: f64, scale: f64, max: u8) -> u8 {
    for z in 0..=max {
        if resolution(z) / scale.max(1e-9) <= meters_per_pixel {
            return z;
        }
    }
    max
}

/// Web Mercator's stretch factor at `lat` degrees: ground meters per
/// projected meter is `cos(lat)`, so a tile pixel of `resolution(z)`
/// projected meters is `resolution(z) * cos(lat)` on the ground.
pub fn mercator_scale(lat_deg: f64) -> f64 {
    1.0 / lat_deg.to_radians().cos()
}

/// The tile holding EPSG:3857 point `(x, y)` at zoom `z`.
pub fn tile_at(x: f64, y: f64, z: u8) -> TileId {
    let n = (1u64 << z) as f64;
    let fx = ((x + WEB_MERCATOR_EXTENT) / (2.0 * WEB_MERCATOR_EXTENT) * n).floor();
    let fy = ((WEB_MERCATOR_EXTENT - y) / (2.0 * WEB_MERCATOR_EXTENT) * n).floor();
    let max = (n - 1.0).max(0.0);
    TileId { z, x: fx.clamp(0.0, max) as u32, y: fy.clamp(0.0, max) as u32 }
}

/// The tiles covering an EPSG:3857 box at zoom `z`, row by row from the
/// north-west, with the tile range `(x0, y0, x1, y1)` (inclusive).
pub fn tiles_covering(bbox: &BBox, z: u8) -> (Vec<TileId>, (u32, u32, u32, u32)) {
    let nw = tile_at(bbox.min_x, bbox.max_y, z);
    // A box edge exactly on a tile seam does not need the next tile.
    let eps = 1e-6;
    let se = tile_at(bbox.max_x - eps, bbox.min_y + eps, z);
    let (x0, y0, x1, y1) = (nw.x, nw.y, se.x.max(nw.x), se.y.max(nw.y));
    let mut v = Vec::with_capacity(((x1 - x0 + 1) * (y1 - y0 + 1)) as usize);
    for y in y0..=y1 {
        for x in x0..=x1 {
            v.push(TileId { z, x, y });
        }
    }
    (v, (x0, y0, x1, y1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crs::Crs;

    #[test]
    fn world_tile_and_quadrants() {
        let t = TileId { z: 0, x: 0, y: 0 };
        assert_eq!(t.bbox(), BBox::new(-WEB_MERCATOR_EXTENT, -WEB_MERCATOR_EXTENT, WEB_MERCATOR_EXTENT, WEB_MERCATOR_EXTENT));
        assert_eq!(tile_at(1.0, 1.0, 1), TileId { z: 1, x: 1, y: 0 });
        assert_eq!(tile_at(-1.0, -1.0, 1), TileId { z: 1, x: 0, y: 1 });
        assert_eq!(tile_at(1e9, -1e9, 1), TileId { z: 1, x: 1, y: 1 });
        assert_eq!(TileId { z: 1, x: 1, y: 0 }.tms_y(), 1);
        assert_eq!(TileId { z: 3, x: 5, y: 2 }.url("https://a.tile/{z}/{x}/{y}.png"), "https://a.tile/3/5/2.png");
        assert_eq!(TileId { z: 3, x: 5, y: 2 }.url("t/{z}/{x}/{-y}"), "t/3/5/5");
    }

    #[test]
    fn edmonton_tile_matches_the_mercator_formula() {
        // x = (lon+180)/360 * 2^z, y = (1 - ln(tan φ + sec φ)/π)/2 * 2^z.
        let (lon, lat) = (-113.5f64, 53.5f64);
        let (x, y) = Crs::web_mercator().from_lonlat(lon, lat).unwrap();
        let t = tile_at(x, y, 10);
        let n = 1024.0;
        let fx = ((lon + 180.0) / 360.0 * n).floor() as u32;
        let p = lat.to_radians();
        let fy = ((1.0 - (p.tan() + 1.0 / p.cos()).ln() / std::f64::consts::PI) / 2.0 * n).floor() as u32;
        assert_eq!(t, TileId { z: 10, x: fx, y: fy });
        assert_eq!((fx, fy), (189, 331));
        assert!(t.bbox().contains(x, y));
    }

    #[test]
    fn covering_and_resolution() {
        let b = TileId { z: 5, x: 7, y: 11 }.bbox();
        let (v, r) = tiles_covering(&b, 5);
        assert_eq!(v, vec![TileId { z: 5, x: 7, y: 11 }]);
        assert_eq!(r, (7, 11, 7, 11));
        let (v, r) = tiles_covering(&b.buffered(1.0), 5);
        assert_eq!(v.len(), 9);
        assert_eq!(r, (6, 10, 8, 12));
        assert_eq!(v[0], TileId { z: 5, x: 6, y: 10 });
        assert_eq!(v[8], TileId { z: 5, x: 8, y: 12 });
        assert!((resolution(0) - 156543.03392804097).abs() < 1e-6);
        assert!((resolution(18) - 0.5971642834779395).abs() < 1e-9);
        // 1 m/px at 53.5N: projected pixels are 1.68 m there; zoom 17 (1.19 m projected → 0.71 m ground).
        let s = mercator_scale(53.5);
        assert_eq!(zoom_for_resolution(1.0, s, 20), 17);
        assert_eq!(zoom_for_resolution(1e9, s, 20), 0);
        assert_eq!(zoom_for_resolution(0.0, s, 19), 19);
    }
}
