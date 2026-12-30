// SPDX-License-Identifier: GPL-3.0-or-later
//! A raster in its own CRS, resampled onto a regular grid in project
//! coordinates: what a grid surface (`civil_engine::surface::GridData`)
//! takes. Node order and origin follow `GridData`: `z[r * ncols + c]`,
//! row 0 north, `(x0, y0)` the south-west node.

use crate::crs::{transform_bbox, transform_many, Crs};
use crate::geotiff::GeoTiff;
use crate::raster::Raster;
use crate::source::TiffSource;
use crate::{BBox, GeoError, Result};

/// A regular grid of nodes in project coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetGrid {
    /// Easting and northing of the south-west node.
    pub x0: f64,
    pub y0: f64,
    /// Node spacing east and north.
    pub dx: f64,
    pub dy: f64,
    pub ncols: usize,
    pub nrows: usize,
}

impl TargetGrid {
    /// The grid of `cell`-spaced nodes, on multiples of `cell`, that
    /// covers `bbox` (project coordinates). At least 2 × 2 nodes.
    pub fn covering(bbox: &BBox, cell: f64) -> Result<TargetGrid> {
        if cell <= 0.0 || !cell.is_finite() {
            return Err(GeoError::Invalid(format!("cell size must be positive, not {cell}")));
        }
        let x0 = (bbox.min_x / cell).floor() * cell;
        let y0 = (bbox.min_y / cell).floor() * cell;
        let x1 = (bbox.max_x / cell).ceil() * cell;
        let y1 = (bbox.max_y / cell).ceil() * cell;
        let ncols = (((x1 - x0) / cell).round() as usize + 1).max(2);
        let nrows = (((y1 - y0) / cell).round() as usize + 1).max(2);
        Ok(TargetGrid { x0, y0, dx: cell, dy: cell, ncols, nrows })
    }

    pub fn len(&self) -> usize {
        self.ncols * self.nrows
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Node `(row, col)`, row 0 north.
    pub fn node(&self, row: usize, col: usize) -> (f64, f64) {
        (self.x0 + col as f64 * self.dx, self.y0 + (self.nrows - 1 - row) as f64 * self.dy)
    }

    /// Every node in `z` order.
    pub fn nodes(&self) -> Vec<(f64, f64)> {
        let mut v = Vec::with_capacity(self.len());
        for r in 0..self.nrows {
            for c in 0..self.ncols {
                v.push(self.node(r, c));
            }
        }
        v
    }

    pub fn bbox(&self) -> BBox {
        BBox::new(self.x0, self.y0, self.x0 + (self.ncols - 1) as f64 * self.dx, self.y0 + (self.nrows - 1) as f64 * self.dy)
    }
}

/// The box in `source` coordinates that covers the grid's nodes, grown by
/// `margin` source pixels of size `source_pixel` (so bilinear sampling at
/// the edge has neighbours). Use the result as the window to read.
pub fn source_bbox(grid: &TargetGrid, grid_crs: &Crs, source: &Crs, source_pixel: f64, margin: f64) -> Result<BBox> {
    if grid_crs.same_as(source) {
        return Ok(grid.bbox().buffered(margin * source_pixel));
    }
    Ok(transform_bbox(grid_crs, source, &grid.bbox(), 16)?.buffered(margin * source_pixel))
}

/// The grid's node spacing measured in `source` units at the grid's
/// center: the pixel size a source raster needs to resolve the grid
/// (pass it as `max_pixel_size` to [`GeoTiff::read_window`]).
pub fn source_cell_size(grid: &TargetGrid, grid_crs: &Crs, source: &Crs) -> Result<f64> {
    if grid_crs.same_as(source) {
        return Ok(grid.dx.min(grid.dy));
    }
    let (cx, cy) = grid.bbox().center();
    let mut pts = [(cx, cy), (cx + grid.dx, cy), (cx, cy + grid.dy)];
    transform_many(grid_crs, source, &mut pts)?;
    let d = |a: (f64, f64), b: (f64, f64)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
    let (ex, ey) = (d(pts[0], pts[1]), d(pts[0], pts[2]));
    if !(ex.is_finite() && ey.is_finite() && ex > 0.0 && ey > 0.0) {
        return Err(GeoError::Proj(format!("the grid center ({cx}, {cy}) cannot be converted to the source system")));
    }
    Ok(ex.min(ey))
}

/// Elevations at the grid's nodes from `raster` (in `raster_crs`),
/// bilinear and NODATA aware. `None` where the raster has no data or the
/// node falls outside it. Output order is `GridData`'s.
pub fn resample_to_grid(raster: &Raster, raster_crs: &Crs, grid: &TargetGrid, grid_crs: &Crs) -> Result<Vec<Option<f64>>> {
    let mut pts = grid.nodes();
    if !grid_crs.same_as(raster_crs) {
        transform_many(grid_crs, raster_crs, &mut pts)?;
    }
    Ok(pts.iter().map(|&(x, y)| if x.is_finite() && y.is_finite() { raster.sample_bilinear(x, y) } else { None }).collect())
}

/// Elevations at the grid's nodes straight from a GeoTIFF: reads the
/// window that covers the grid at the coarsest level that still resolves
/// its spacing, then resamples. `source_crs` overrides the file's CRS
/// (needed when the file names none).
pub fn grid_from_geotiff<R: TiffSource>(tiff: &mut GeoTiff<R>, grid: &TargetGrid, grid_crs: &Crs, source_crs: Option<&Crs>) -> Result<Vec<Option<f64>>> {
    let src = match source_crs {
        Some(c) => c.clone(),
        None => tiff.info().crs()?,
    };
    let cell = source_cell_size(grid, grid_crs, &src)?;
    let level = tiff.choose_level(Some(cell));
    let (px, py) = tiff.levels()[level].pixel_size();
    let window = source_bbox(grid, grid_crs, &src, px.max(py), 2.0)?;
    let raster = tiff.read_window(&window, Some(cell))?;
    resample_to_grid(&raster, &src, grid, grid_crs)
}

/// Fill `None` entries of `into` from `from` (another source covering
/// the same grid). Returns how many were filled.
pub fn fill_missing(into: &mut [Option<f64>], from: &[Option<f64>]) -> usize {
    let mut n = 0;
    for (a, b) in into.iter_mut().zip(from) {
        if a.is_none() && b.is_some() {
            *a = *b;
            n += 1;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::GeoTransform;
    use crate::test_tiff::{Sample, Spec};

    #[test]
    fn covering_grid_snaps_and_orders_nodes() {
        let g = TargetGrid::covering(&BBox::new(101.0, 202.0, 118.0, 215.0), 5.0).unwrap();
        assert_eq!(g, TargetGrid { x0: 100.0, y0: 200.0, dx: 5.0, dy: 5.0, ncols: 5, nrows: 4 });
        assert_eq!(g.node(0, 0), (100.0, 215.0));
        assert_eq!(g.node(3, 4), (120.0, 200.0));
        assert_eq!(g.nodes().len(), 20);
        assert_eq!(g.bbox(), BBox::new(100.0, 200.0, 120.0, 215.0));
        assert!(TargetGrid::covering(&BBox::new(0.0, 0.0, 1.0, 1.0), 0.0).is_err());
        let tiny = TargetGrid::covering(&BBox::new(0.0, 0.0, 0.0, 0.0), 1.0).unwrap();
        assert_eq!((tiny.ncols, tiny.nrows), (2, 2));
    }

    /// A plane z = 0.01 x + 0.02 y in UTM 11N, rasterised there, is read
    /// back at the nodes to the mm through bilinear sampling.
    #[test]
    fn same_crs_plane_is_exact() {
        let crs = Crs::from_epsg(2955).unwrap();
        let t = GeoTransform::north_up(500000.0, 5900000.0, 10.0, 10.0);
        let mut r = Raster::new(20, 20, t, Some(2955));
        for row in 0..20 {
            for col in 0..20 {
                let (x, y) = t.pixel_to_world(col as f64 + 0.5, row as f64 + 0.5);
                r.set(col, row, 0.01 * (x - 500000.0) + 0.02 * (y - 5900000.0));
            }
        }
        let g = TargetGrid { x0: 500012.0, y0: 5899850.0, dx: 7.0, dy: 7.0, ncols: 10, nrows: 10 };
        let z = resample_to_grid(&r, &crs, &g, &crs).unwrap();
        assert_eq!(z.len(), 100);
        for row in 0..10 {
            for col in 0..10 {
                let (x, y) = g.node(row, col);
                let want = 0.01 * (x - 500000.0) + 0.02 * (y - 5900000.0);
                let got = z[row * 10 + col].unwrap();
                assert!((got - want).abs() < 1e-9, "({row},{col}) {got} vs {want}");
            }
        }
    }

    /// A geographic raster (EPSG:4326) with z = latitude in metres,
    /// resampled onto a UTM grid: the lat of each node to a few mm.
    #[test]
    fn geographic_raster_onto_utm_grid() {
        let wgs = Crs::wgs84();
        let utm = Crs::from_epsg(2955).unwrap();
        // 1/3600 degree pixels (about 30 m) around 53.5N 113.5W.
        let t = GeoTransform::north_up(-113.6, 53.6, 1.0 / 3600.0, 1.0 / 3600.0);
        let (w, h) = (720, 720);
        let mut r = Raster::new(w, h, t, Some(4326));
        for row in 0..h {
            for col in 0..w {
                let (_, lat) = t.pixel_to_world(col as f64 + 0.5, row as f64 + 0.5);
                r.set(col, row, lat * 1000.0);
            }
        }
        let (ex, ny) = utm.from_lonlat(-113.5, 53.5).unwrap();
        let g = TargetGrid::covering(&BBox::new(ex - 500.0, ny - 500.0, ex + 500.0, ny + 500.0), 50.0).unwrap();
        assert!(source_cell_size(&g, &utm, &wgs).unwrap() > 0.0003);
        let sb = source_bbox(&g, &utm, &wgs, 1.0 / 3600.0, 2.0).unwrap();
        assert!(sb.contains(-113.5, 53.5) && sb.width() < 0.05);
        let z = resample_to_grid(&r, &wgs, &g, &utm).unwrap();
        for row in 0..g.nrows {
            for col in 0..g.ncols {
                let (x, y) = g.node(row, col);
                let (_, lat) = utm.to_lonlat(x, y).unwrap();
                let got = z[row * g.ncols + col].unwrap();
                // Latitude is nearly linear over a pixel; bilinear in lon/lat is exact to ~1e-8 deg.
                assert!((got - lat * 1000.0).abs() < 1e-3, "({row},{col}) {got} vs {}", lat * 1000.0);
            }
        }
    }

    #[test]
    fn outside_and_nodata_are_none_and_fill_missing() {
        let crs = Crs::from_epsg(2955).unwrap();
        let mut r = Raster::new(2, 2, GeoTransform::north_up(100.0, 200.0, 10.0, 10.0), None);
        r.data = vec![1.0, f64::NAN, 3.0, 4.0];
        let g = TargetGrid { x0: 95.0, y0: 180.0, dx: 10.0, dy: 10.0, ncols: 3, nrows: 3 };
        let z = resample_to_grid(&r, &crs, &g, &crs).unwrap();
        // Row 0 (y 200): x 95 outside, 105 → top-left, 115 → nodata-only corner... top-right pixel is NaN.
        assert_eq!(z[0], None);
        assert_eq!(z[1], Some(1.0));
        assert_eq!(z[2], None);
        let mut other = vec![Some(9.0); 9];
        other[1] = None;
        let mut z2 = z.clone();
        let n = fill_missing(&mut z2, &other);
        assert_eq!(z2[0], Some(9.0));
        assert_eq!(z2[1], Some(1.0));
        assert_eq!(n, z.iter().filter(|v| v.is_none()).count());
    }

    #[test]
    fn grid_from_geotiff_picks_an_overview_and_resamples() {
        // 64×48 at 10 m with 2× and 4× overviews, z = col*1.5 + row*100.
        let (w, h) = (64, 48);
        let data: Vec<f64> = (0..w * h).map(|i| (i % w) as f64 * 1.5 + (i / w) as f64 * 100.0).collect();
        let spec = Spec { width: w, height: h, data, sample: Sample::F32, tile: Some((16, 16)), overviews: vec![2, 4], ..Spec::default() };
        let mut t = GeoTiff::from_bytes(spec.build()).unwrap();
        let utm = Crs::from_epsg(2955).unwrap();
        // 25 m nodes: the 20 m overview resolves them; the full image is not needed.
        let g = TargetGrid { x0: 500100.0, y0: 5899700.0, dx: 25.0, dy: 25.0, ncols: 9, nrows: 9 };
        let z = grid_from_geotiff(&mut t, &g, &utm, None).unwrap();
        assert_eq!(z.len(), 81);
        // The ramp is linear, so any level's bilinear value is the plane at the node.
        for row in 0..9 {
            for col in 0..9 {
                let (x, y) = g.node(row, col);
                let want = (x - 500000.0 - 5.0) / 10.0 * 1.5 + (5900000.0 - y - 5.0) / 10.0 * 100.0;
                let got = z[row * 9 + col].unwrap();
                assert!((got - want).abs() < 1e-3, "({row},{col}) {got} vs {want}");
            }
        }
        // A grid in another CRS, through the file's own EPSG.
        let wm = Crs::web_mercator();
        let (cx, cy) = crate::crs::transform(&utm, &wm, 500300.0, 5899800.0).unwrap();
        let g2 = TargetGrid::covering(&BBox::new(cx - 50.0, cy - 50.0, cx + 50.0, cy + 50.0), 20.0).unwrap();
        let z2 = grid_from_geotiff(&mut t, &g2, &wm, None).unwrap();
        assert!(z2.iter().all(|v| v.is_some()));
        // No EPSG in the file: the caller must give one.
        let mut spec = Spec { width: 4, height: 3, data: vec![1.0; 12], ..Spec::default() };
        spec.epsg = 32767;
        let mut t = GeoTiff::from_bytes(spec.build()).unwrap();
        let g3 = TargetGrid { x0: 500000.0, y0: 5899970.0, dx: 10.0, dy: 10.0, ncols: 2, nrows: 2 };
        assert!(grid_from_geotiff(&mut t, &g3, &utm, None).is_err());
        let z3 = grid_from_geotiff(&mut t, &g3, &utm, Some(&utm)).unwrap();
        assert_eq!(z3, vec![Some(1.0); 4]);
    }
}
