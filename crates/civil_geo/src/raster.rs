// SPDX-License-Identifier: GPL-3.0-or-later
//! An in-memory single-band grid with its georeference.

use crate::BBox;

/// Pixel (col, row) to world (x, y), GDAL style, with the pixel's
/// top-left corner at integer (col, row) and its center at +0.5:
///
/// `x = x0 + col·dx + row·rx`, `y = y0 + col·ry + row·dy`.
///
/// For a north-up raster `rx = ry = 0`, `dx > 0` and `dy < 0` (row 0 is
/// the north edge, `y0` the top).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeoTransform {
    pub x0: f64,
    pub y0: f64,
    pub dx: f64,
    pub dy: f64,
    pub rx: f64,
    pub ry: f64,
}

impl GeoTransform {
    /// A north-up raster whose top-left corner is `(x0, y_top)`, with
    /// pixel width `dx` and height `dy` (both positive).
    pub fn north_up(x0: f64, y_top: f64, dx: f64, dy: f64) -> Self {
        GeoTransform { x0, y0: y_top, dx, dy: -dy.abs(), rx: 0.0, ry: 0.0 }
    }

    pub fn is_north_up(&self) -> bool {
        self.rx == 0.0 && self.ry == 0.0 && self.dx > 0.0 && self.dy < 0.0
    }

    pub fn pixel_to_world(&self, col: f64, row: f64) -> (f64, f64) {
        (self.x0 + col * self.dx + row * self.rx, self.y0 + col * self.ry + row * self.dy)
    }

    /// Inverse of [`pixel_to_world`](Self::pixel_to_world); fractional.
    pub fn world_to_pixel(&self, x: f64, y: f64) -> (f64, f64) {
        let det = self.dx * self.dy - self.rx * self.ry;
        let (u, v) = (x - self.x0, y - self.y0);
        ((u * self.dy - v * self.rx) / det, (v * self.dx - u * self.ry) / det)
    }

    /// Pixel width and height in world units (positive).
    pub fn pixel_size(&self) -> (f64, f64) {
        ((self.dx * self.dx + self.ry * self.ry).sqrt(), (self.dy * self.dy + self.rx * self.rx).sqrt())
    }

    /// The box the four corners of a `width` × `height` raster span.
    pub fn bbox(&self, width: usize, height: usize) -> BBox {
        let (w, h) = (width as f64, height as f64);
        let c = [self.pixel_to_world(0.0, 0.0), self.pixel_to_world(w, 0.0), self.pixel_to_world(0.0, h), self.pixel_to_world(w, h)];
        BBox::of_points(&c).expect("finite corners")
    }

    /// The transform of a sub-window starting at pixel `(col, row)`.
    pub fn window(&self, col: usize, row: usize) -> Self {
        let (x0, y0) = self.pixel_to_world(col as f64, row as f64);
        GeoTransform { x0, y0, ..*self }
    }

    /// The transform of the same extent at `scale` times fewer pixels per
    /// axis (an overview level).
    pub fn scaled(&self, sx: f64, sy: f64) -> Self {
        GeoTransform { x0: self.x0, y0: self.y0, dx: self.dx * sx, rx: self.rx * sy, ry: self.ry * sx, dy: self.dy * sy }
    }
}

/// A single-band raster. `data[row * width + col]` is the value; NaN
/// means no data (the file's NODATA is mapped to NaN when read).
#[derive(Debug, Clone, PartialEq)]
pub struct Raster {
    pub width: usize,
    pub height: usize,
    pub transform: GeoTransform,
    /// The raster's CRS, when the file said (an EPSG code).
    pub epsg: Option<u32>,
    /// The file's NODATA value, for writing it back out; data holds NaN.
    pub nodata: Option<f64>,
    pub data: Vec<f64>,
}

impl Raster {
    /// A raster of NaN.
    pub fn new(width: usize, height: usize, transform: GeoTransform, epsg: Option<u32>) -> Self {
        Raster { width, height, transform, epsg, nodata: None, data: vec![f64::NAN; width * height] }
    }

    pub fn bbox(&self) -> BBox {
        self.transform.bbox(self.width, self.height)
    }

    /// The value at a pixel, `None` outside the raster or where there is
    /// no data.
    pub fn get(&self, col: usize, row: usize) -> Option<f64> {
        if col >= self.width || row >= self.height {
            return None;
        }
        let v = self.data[row * self.width + col];
        v.is_finite().then_some(v)
    }

    pub fn set(&mut self, col: usize, row: usize, v: f64) {
        self.data[row * self.width + col] = v;
    }

    pub fn valid_count(&self) -> usize {
        self.data.iter().filter(|v| v.is_finite()).count()
    }

    /// The smallest and largest value with data.
    pub fn min_max(&self) -> Option<(f64, f64)> {
        self.data.iter().filter(|v| v.is_finite()).fold(None, |m, &v| match m {
            None => Some((v, v)),
            Some((lo, hi)) => Some((lo.min(v), hi.max(v))),
        })
    }

    /// Bilinear interpolation between the four pixel centers around
    /// world point `(x, y)`, weighting only those with data (the weights
    /// are renormalised, so a value next to a NODATA hole is still
    /// given). `None` outside the raster's extent or where all four lack
    /// data. Points within the outer half pixel use the edge pixels.
    pub fn sample_bilinear(&self, x: f64, y: f64) -> Option<f64> {
        let (col, row) = self.transform.world_to_pixel(x, y);
        if !(col >= 0.0 && col <= self.width as f64 && row >= 0.0 && row <= self.height as f64) {
            return None;
        }
        let (u, v) = (col - 0.5, row - 0.5);
        let maxc = (self.width - 1) as f64;
        let maxr = (self.height - 1) as f64;
        let (u, v) = (u.clamp(0.0, maxc), v.clamp(0.0, maxr));
        let (c0, r0) = (u.floor(), v.floor());
        let (fx, fy) = (u - c0, v - r0);
        let (c0, r0) = (c0 as usize, r0 as usize);
        let c1 = (c0 + 1).min(self.width - 1);
        let r1 = (r0 + 1).min(self.height - 1);
        let mut sum = 0.0;
        let mut wsum = 0.0;
        for (c, r, w) in [(c0, r0, (1.0 - fx) * (1.0 - fy)), (c1, r0, fx * (1.0 - fy)), (c0, r1, (1.0 - fx) * fy), (c1, r1, fx * fy)] {
            if w == 0.0 {
                continue;
            }
            if let Some(z) = self.get(c, r) {
                sum += w * z;
                wsum += w;
            }
        }
        (wsum > 0.0).then(|| sum / wsum)
    }

    /// The pixel whose center is nearest `(x, y)`; `None` outside the
    /// raster or without data.
    pub fn sample_nearest(&self, x: f64, y: f64) -> Option<f64> {
        let (col, row) = self.transform.world_to_pixel(x, y);
        if !(col >= 0.0 && col < self.width as f64 && row >= 0.0 && row < self.height as f64) {
            return None;
        }
        self.get(col as usize, row as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r2x2() -> Raster {
        // Top-left (100, 200), 10 m pixels: centers at x 105/115, y 195/185.
        let mut r = Raster::new(2, 2, GeoTransform::north_up(100.0, 200.0, 10.0, 10.0), Some(2955));
        r.data = vec![1.0, 2.0, 3.0, 4.0];
        r
    }

    #[test]
    fn transform_round_trip_and_bbox() {
        let t = GeoTransform { x0: 10.0, y0: 20.0, dx: 2.0, dy: -3.0, rx: 0.5, ry: -0.25 };
        let (x, y) = t.pixel_to_world(3.0, 4.0);
        let (c, r) = t.world_to_pixel(x, y);
        assert!((c - 3.0).abs() < 1e-12 && (r - 4.0).abs() < 1e-12);
        let n = GeoTransform::north_up(100.0, 200.0, 10.0, 10.0);
        assert!(n.is_north_up());
        assert_eq!(n.bbox(2, 2), BBox::new(100.0, 180.0, 120.0, 200.0));
        assert_eq!(n.window(1, 1), GeoTransform::north_up(110.0, 190.0, 10.0, 10.0));
        assert_eq!(n.scaled(2.0, 2.0).pixel_size(), (20.0, 20.0));
    }

    #[test]
    fn bilinear_center_edges_and_nodata() {
        let r = r2x2();
        assert_eq!(r.sample_bilinear(105.0, 195.0), Some(1.0));
        assert_eq!(r.sample_bilinear(115.0, 185.0), Some(4.0));
        assert_eq!(r.sample_bilinear(110.0, 190.0), Some(2.5));
        assert_eq!(r.sample_bilinear(110.0, 195.0), Some(1.5));
        // The outer half pixel clamps to the edge pixel; beyond the extent is None.
        assert_eq!(r.sample_bilinear(100.0, 200.0), Some(1.0));
        assert_eq!(r.sample_bilinear(99.9, 200.0), None);
        assert_eq!(r.sample_bilinear(120.0, 180.0), Some(4.0));
        assert_eq!(r.sample_nearest(104.0, 196.0), Some(1.0));
        assert_eq!(r.sample_nearest(120.0, 180.0), None);
        let mut h = r.clone();
        h.set(1, 1, f64::NAN);
        // The hole's weight goes to the others.
        let v = h.sample_bilinear(110.0, 190.0).unwrap();
        assert!((v - 2.0).abs() < 1e-12, "{v}");
        assert_eq!(h.sample_bilinear(115.0, 185.0), None);
        assert_eq!(h.valid_count(), 3);
        assert_eq!(h.min_max(), Some((1.0, 3.0)));
    }
}
