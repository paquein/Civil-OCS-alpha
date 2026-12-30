// SPDX-License-Identifier: GPL-3.0-or-later
// Part of the TIN surface module; see mod.rs. Road has no grid surfaces,
// so this follows Civil 3D's grid surface (from a DEM): each cell is two
// triangles straight from the grid, without a Delaunay triangulation.

use super::*;

/// A regular grid of elevations (a DEM), stored in a surface's
/// definition. `z[r * ncols + c]` is row `r` (0 = north) and column `c`
/// (0 = west); `None` is a cell without data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GridData {
    pub ncols: usize,
    pub nrows: usize,
    /// Easting of the south-west node.
    pub x0: f64,
    /// Northing of the south-west node.
    pub y0: f64,
    /// Node spacing east and north (the file's cell size times `step`).
    pub dx: f64,
    pub dy: f64,
    /// Every how many of the file's rows and columns were kept.
    pub step: usize,
    pub z: Vec<Option<f64>>,
}

impl GridData {
    /// Read an ESRI ASCII grid (see [`parse_ascii_grid`]), keeping every
    /// `step`th row and column from the north-west cell. Cell centers
    /// become nodes. There is no point limit.
    pub fn from_ascii(text: &str, step: usize) -> Result<Self> {
        if step == 0 {
            return err("STEP must be 1 or more");
        }
        // Grown as values are read, like parse_ascii_grid's: a header that
        // claims a huge grid must not allocate it before the file turns out short.
        let mut z = Vec::new();
        let h = scan_ascii_grid(text, |_, r, c, v| {
            if r % step == 0 && c % step == 0 {
                z.push(v);
            }
        })?;
        let (ncols, nrows) = (h.ncols.div_ceil(step), h.nrows.div_ceil(step));
        // The southmost kept row.
        let south = (nrows - 1) * step;
        Ok(Self {
            ncols,
            nrows,
            x0: h.x0,
            y0: h.y0 + (h.nrows - 1 - south) as f64 * h.dy,
            dx: h.dx * step as f64,
            dy: h.dy * step as f64,
            step,
            z,
        })
    }

    /// Civil 3D's grid volume surface: a node at the centre of each
    /// `dx` × `dy` cell of the area both TINs' extents cover (the same
    /// cells as [`grid_volume`]), its z the comparison's elevation minus
    /// the base's; `None` where either has none. Refuses more than 2e7
    /// nodes, as `grid_volume` does.
    pub fn volume(base: &Tin, comparison: &Tin, dx: f64, dy: f64) -> Result<Self> {
        if !(dx > 0.0 && dy > 0.0 && dx.is_finite() && dy.is_finite()) {
            return err("The grid spacing must be positive");
        }
        let bound = |t: &Tin| {
            t.vertices.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, v| [b[0].min(v[0]), b[1].min(v[1]), b[2].max(v[0]), b[3].max(v[1])])
        };
        let (a, b) = (bound(base), bound(comparison));
        let (n0, e0, n1, e1) = (a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3]));
        if n0 >= n1 || e0 >= e1 {
            return err("The surfaces don't overlap");
        }
        // Cell centres strictly inside the overlap, as grid_volume takes them.
        let count = |len: f64, d: f64| ((len / d - 0.5).ceil().max(0.0)) as usize;
        let (ncols, nrows) = (count(e1 - e0, dx), count(n1 - n0, dy));
        // No cell centre fits: the spacing is the problem, not missing
        // data (to_tin's "No triangles" would blame the data).
        if ncols == 0 || nrows == 0 {
            return err("The surfaces overlap by less than one grid cell; use a smaller spacing");
        }
        if ncols as f64 * nrows as f64 > 2.0e7 {
            return err(format!("{ncols} × {nrows} grid nodes; use a larger spacing"));
        }
        let (x0, y0) = (e0 + dx / 2.0, n0 + dy / 2.0);
        let (ib, ic) = (TinIndex::new(base), TinIndex::new(comparison));
        let mut z = Vec::with_capacity(ncols * nrows);
        for r in 0..nrows {
            let n = y0 + (nrows - 1 - r) as f64 * dy;
            for c in 0..ncols {
                let p = Point::new(n, x0 + c as f64 * dx);
                z.push(ic.elevation_at(p).and_then(|zc| Some(zc - ib.elevation_at(p)?)));
            }
        }
        Ok(Self { ncols, nrows, x0, y0, dx, dy, step: 1, z })
    }

    /// For a volume grid ([`GridData::volume`]): (cut, fill, area), each
    /// node standing for its `dx` × `dy` cell; cut where z < 0, fill
    /// where z > 0. The same as [`grid_volume`] on the same cells.
    pub fn cut_fill(&self) -> (f64, f64, f64) {
        let cell = self.dx * self.dy;
        self.z.iter().flatten().fold((0.0, 0.0, 0.0), |(cut, fill, area), &d| if d > 0.0 { (cut, fill + d * cell, area + cell) } else { (cut - d * cell, fill, area + cell) })
    }

    /// Nodes with data.
    pub fn data_count(&self) -> usize {
        self.z.iter().filter(|z| z.is_some()).count()
    }

    /// The node at row `r` (0 = north), column `c`: [northing, easting, z].
    fn node(&self, r: usize, c: usize) -> Option<[f64; 3]> {
        let z = (*self.z.get(r * self.ncols + c)?)?;
        Some([self.y0 + (self.nrows - 1 - r) as f64 * self.dy, self.x0 + c as f64 * self.dx, z])
    }

    /// The cell below and right of node (r, c) as its two triangles, split
    /// south-west to north-east and counter-clockwise in plan, as node
    /// (row, column) pairs: [SW, SE, NE] and [SW, NE, NW].
    fn cell_triangles(r: usize, c: usize) -> [[(usize, usize); 3]; 2] {
        let (sw, se, ne, nw) = ((r + 1, c), (r + 1, c + 1), (r, c + 1), (r, c));
        [[sw, se, ne], [sw, ne, nw]]
    }

    /// The TIN: every cell as two triangles, leaving out any triangle with
    /// a corner without data. Nodes no triangle uses are left out.
    pub fn to_tin(&self) -> Result<Tin> {
        // A damaged file can give a node count too large for usize: the
        // multiplication below would overflow (panic in debug, wrap in
        // release and let the loop index out of bounds).
        let cells = self
            .ncols
            .checked_mul(self.nrows)
            .ok_or_else(|| crate::Error(format!("grid is {} × {} nodes, too large", self.ncols, self.nrows)))?;
        if self.z.len() != cells {
            return err(format!("grid has {} values for {} × {} nodes", self.z.len(), self.ncols, self.nrows));
        }
        let mut index = vec![u32::MAX; self.z.len()];
        let mut vertices = Vec::new();
        let mut triangles = Vec::new();
        for r in 0..self.nrows.saturating_sub(1) {
            for c in 0..self.ncols.saturating_sub(1) {
                for t in Self::cell_triangles(r, c) {
                    if t.iter().any(|&(r, c)| self.z[r * self.ncols + c].is_none()) {
                        continue;
                    }
                    triangles.push(t.map(|(r, c)| {
                        let k = r * self.ncols + c;
                        if index[k] == u32::MAX {
                            index[k] = vertices.len() as u32;
                            vertices.push(self.node(r, c).expect("checked above"));
                        }
                        index[k]
                    }));
                }
            }
        }
        if triangles.is_empty() {
            return err("No triangles: no grid cell has data at all four corners");
        }
        Ok(Tin { vertices, triangles })
    }

    /// Elevation at a plan point, the same as the TIN's (`to_tin`) but
    /// found from the grid straight away; `None` outside it or in a gap.
    pub fn elevation_at(&self, p: Point) -> Option<f64> {
        if self.ncols < 2 || self.nrows < 2 {
            return None;
        }
        // Cells (by their north-west node) the point is in or on the edge
        // of, tried in to_tin's order so a point on a shared edge gets the
        // same triangle, and so the same value, as the TIN.
        const EPS: f64 = 1e-6;
        let range = |f: f64, n: usize| {
            let lo = (f - EPS).floor().max(0.0);
            let hi = (f + EPS).floor().min((n - 2) as f64);
            (lo <= hi).then_some(lo as usize..=hi as usize)
        };
        let fr = (self.y0 + (self.nrows - 1) as f64 * self.dy - p.n) / self.dy;
        let fc = (p.e - self.x0) / self.dx;
        if !(fr.is_finite() && fc.is_finite()) {
            return None;
        }
        let (rows, cols) = (range(fr, self.nrows)?, range(fc, self.ncols)?);
        for r in rows {
            for c in cols.clone() {
                for t in Self::cell_triangles(r, c) {
                    let [Some(a), Some(b), Some(k)] = t.map(|(r, c)| self.node(r, c)) else {
                        continue;
                    };
                    if let Some((u, v, w)) = barycentric(p, a, b, k) {
                        return Some(u * a[2] + v * b[2] + w * k[2]);
                    }
                }
            }
        }
        None
    }
}
