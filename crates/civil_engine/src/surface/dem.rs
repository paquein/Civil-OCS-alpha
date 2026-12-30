// SPDX-License-Identifier: GPL-3.0-or-later
// Part of the TIN surface module; see mod.rs. Road has no DEM input, so
// this follows Civil 3D's Add DEM File for the ESRI ASCII grid format.

use super::*;

/// The most points one DEM file may add; more and a STEP is asked for.
pub const DEM_MAX_POINTS: usize = 200_000;

/// A lower-left coordinate, and whether it is a cell center (not a corner).
type Origin = (f64, bool);

/// Where an ESRI ASCII grid sits: its size, its lower-left cell's center
/// (whether the file gives the corner or the center) and its cell sizes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AsciiGridHeader {
    pub ncols: usize,
    pub nrows: usize,
    /// Easting of the lower-left (south-west) cell's center.
    pub x0: f64,
    /// Northing of the lower-left cell's center.
    pub y0: f64,
    /// Cell width (easting) and height (northing); both are `cellsize`
    /// unless the file gives `dx` and `dy`.
    pub dx: f64,
    pub dy: f64,
    pub nodata: Option<f64>,
}

/// An ESRI ASCII grid read as surface points.
#[derive(Debug, Clone, PartialEq)]
pub struct AsciiGridPoints {
    pub header: AsciiGridHeader,
    /// [northing, easting, z] of every kept cell center with data, from the
    /// north row down, west to east.
    pub points: Vec<[f64; 3]>,
    /// Kept cells holding NODATA_value.
    pub no_data: usize,
}

/// Read an ESRI ASCII grid (`.asc`): the header (`ncols`, `nrows`,
/// `xllcorner` or `xllcenter`, `yllcorner` or `yllcenter`, `cellsize` or
/// `dx` and `dy`, optional `NODATA_value`; keys in any case and order),
/// then `nrows` rows of `ncols` values, the first row north, which may
/// wrap over lines. Each cell gives a point at its center (x = easting, y =
/// northing). `step` keeps every nth row and column, starting with the
/// north-west cell. More than [`DEM_MAX_POINTS`] points is an error that
/// names the smallest step that fits.
pub fn parse_ascii_grid(text: &str, step: usize) -> Result<AsciiGridPoints> {
    if step == 0 {
        return err("STEP must be 1 or more");
    }
    let mut points = Vec::new();
    // Which cells hold data, so too many points can name the step that fits.
    // Grown as values are read: a header that claims a huge grid must not
    // allocate it before the file turns out short.
    let mut has_data = Vec::new();
    let mut no_data = 0;
    let header = scan_ascii_grid(text, |h, r, c, z| {
        let kept = r % step == 0 && c % step == 0;
        has_data.push(z.is_some());
        match z {
            None => no_data += kept as usize,
            Some(z) if kept => points.push([h.y0 + (h.nrows - 1 - r) as f64 * h.dy, h.x0 + c as f64 * h.dx, z]),
            Some(_) => {}
        }
    })?;
    let (ncols, nrows) = (header.ncols, header.nrows);
    if points.len() > DEM_MAX_POINTS {
        let fits = (step + 1..)
            .find(|s| {
                let mut k = 0;
                for r in (0..nrows).step_by(*s) {
                    k += (0..ncols).step_by(*s).filter(|c| has_data[r * ncols + c]).count();
                }
                k <= DEM_MAX_POINTS
            })
            .unwrap_or(step + 1);
        return err(format!("{} points at STEP={step}, over the limit of {DEM_MAX_POINTS}; use STEP={fits} or more", points.len()));
    }
    Ok(AsciiGridPoints { header, points, no_data })
}

/// Read an ESRI ASCII grid's header (see [`parse_ascii_grid`]), then call
/// `visit` with the header, row (0 = north), column (0 = west) and value
/// of every cell in file order; NODATA, NaN and infinite cells are `None`.
/// Fails on a bad header or value, or too many or too few values.
pub(super) fn scan_ascii_grid(text: &str, mut visit: impl FnMut(&AsciiGridHeader, usize, usize, Option<f64>)) -> Result<AsciiGridHeader> {
    // Notepad and some exporters start the file with a byte order mark.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut tokens = text.split_whitespace().peekable();
    let (mut ncols, mut nrows, mut cs, mut dx, mut dy, mut nodata) = (None, None, None, None, None, None);
    // The lower-left x and y, and whether each is a cell center.
    let (mut x, mut y): (Option<Origin>, Option<Origin>) = (None, None);
    // Header lines are a key that starts with a letter, then a number. A
    // first value of `nan` or `inf` starts with a letter too, but is data.
    while let Some(key) = tokens.next_if(|t| t.starts_with(|c: char| c.is_ascii_alphabetic()) && t.parse::<f64>().is_err()) {
        let k = key.to_ascii_lowercase();
        let value = tokens.next().ok_or_else(|| crate::Error(format!("header '{key}' has no value")))?;
        let num = || value.parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(|| crate::Error(format!("header '{key}': '{value}' isn't a number")));
        let count = || value.parse::<usize>().ok().filter(|n| *n > 0).ok_or_else(|| crate::Error(format!("header '{key}': '{value}' isn't a whole number above 0")));
        let slot = match k.as_str() {
            "ncols" => {
                ncols = Some(count()?);
                continue;
            }
            "nrows" => {
                nrows = Some(count()?);
                continue;
            }
            "xllcorner" | "xllcenter" => &mut x,
            "yllcorner" | "yllcenter" => &mut y,
            "cellsize" | "dx" | "dy" => {
                let v = num()?;
                if v <= 0.0 {
                    return err(format!("header '{key}' must be above 0"));
                }
                *match k.as_str() {
                    "cellsize" => &mut cs,
                    "dx" => &mut dx,
                    _ => &mut dy,
                } = Some(v);
                continue;
            }
            "nodata_value" => {
                // GDAL writes `NODATA_value nan`; NaN and infinite cells are
                // NODATA anyway, so keep only a finite marker.
                let v = value.parse::<f64>().map_err(|_| crate::Error(format!("header '{key}': '{value}' isn't a number")))?;
                nodata = v.is_finite().then_some(v);
                continue;
            }
            _ => return err(format!("unknown header '{key}' (ncols, nrows, xllcorner/xllcenter, yllcorner/yllcenter, cellsize, NODATA_value)")),
        };
        if slot.is_some() {
            return err(format!("header '{key}' given twice (x and y each take a corner or a center)"));
        }
        *slot = Some((num()?, k.ends_with("center")));
    }
    let missing = |what: &str| crate::Error(format!("header has no {what}; is this an ESRI ASCII grid (.asc)?"));
    let ncols = ncols.ok_or_else(|| missing("ncols"))?;
    let nrows = nrows.ok_or_else(|| missing("nrows"))?;
    let (x, x_center) = x.ok_or_else(|| missing("xllcorner or xllcenter"))?;
    let (y, y_center) = y.ok_or_else(|| missing("yllcorner or yllcenter"))?;
    let (dx, dy) = match (cs, dx, dy) {
        (Some(c), None, None) => (c, c),
        (None, Some(dx), Some(dy)) => (dx, dy),
        (None, None, None) => return Err(missing("cellsize")),
        _ => return err("header takes cellsize, or dx and dy"),
    };
    let header = AsciiGridHeader {
        ncols,
        nrows,
        x0: if x_center { x } else { x + dx / 2.0 },
        y0: if y_center { y } else { y + dy / 2.0 },
        dx,
        dy,
        nodata,
    };
    let cells = ncols.checked_mul(nrows).ok_or_else(|| crate::Error("grid is too large".into()))?;
    let mut n = 0;
    for t in tokens {
        if n == cells {
            return err(format!("more than ncols × nrows = {cells} values"));
        }
        let (r, c) = (n / ncols, n % ncols);
        let z: f64 = t.parse().ok().ok_or_else(|| crate::Error(format!("row {}, column {}: '{t}' isn't a number", r + 1, c + 1)))?;
        // NaN and infinite cells count as NODATA.
        visit(&header, r, c, (nodata != Some(z) && z.is_finite()).then_some(z));
        n += 1;
    }
    if n < cells {
        return err(format!("{n} values, but ncols × nrows = {ncols} × {nrows} = {cells}; the file is short"));
    }
    Ok(header)
}
