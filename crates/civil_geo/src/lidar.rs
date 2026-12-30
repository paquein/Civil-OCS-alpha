// SPDX-License-Identifier: GPL-3.0-or-later
//! LAS / LAZ point clouds (a drone or lidar survey) thinned to surface
//! points, for `RD_LASIMPORT`.
//!
//! A cloud can hold hundreds of millions of points in several gigabytes,
//! so it is never held in memory: the file is read a chunk of records at
//! a time (`las` crate; LAZ chunks through its pure-Rust `laz` port) and
//! every point goes straight into a grid of cells that keeps one point
//! per cell. Memory is the grid (16 bytes a cell, see [`MAX_CELLS`]) plus
//! one chunk, whatever the file's size.
//!
//! Which point a cell keeps ([`Keep`]):
//!
//! - **Classified ground** (class 2, or the classes asked for): the point
//!   nearest the cell's centre. The classifier already took out
//!   vegetation and buildings, so any point of the cell is ground; the one
//!   nearest the centre has no bias in z (the lowest one would sit about
//!   two standard deviations of the sensor noise under the ground, 5–10 cm
//!   for photogrammetry) and gives evenly spaced points, so well-shaped
//!   triangles. A median would need every point of the cell kept.
//! - **Unclassified cloud asked for ground**: the lowest point of the
//!   cell, the simplest ground filter there is (what is above the ground
//!   is higher than it). It is biased low by the noise and keeps whatever
//!   covers a whole cell (a roof, dense canopy), so the cell should be
//!   larger than the gaps in the cover; classes 7 and 18 (noise) and
//!   withheld points are left out, since a single low outlier would win
//!   its cell.

use crate::crs::Crs;
use crate::{BBox, GeoError, Result};
use std::path::Path;

/// The most cells a thinning grid may have: 16 bytes each, so 256 MB
/// (twice that while `CLASS=ground` has not met a ground point yet, see
/// [`thin_las`]).
pub const MAX_CELLS: usize = 16_000_000;

/// Records read at a time (about 30–70 MB of raw records).
pub const DEFAULT_CHUNK: usize = 1_000_000;

/// ASPRS class numbers this module names.
pub const CLASS_GROUND: u8 = 2;
pub const CLASS_LOW_NOISE: u8 = 7;
pub const CLASS_HIGH_NOISE: u8 = 18;

impl From<las::Error> for GeoError {
    fn from(e: las::Error) -> Self {
        match e {
            las::Error::Io(e) => GeoError::Io(e),
            other => GeoError::Las(other.to_string()),
        }
    }
}

/// Where a file's coordinate system was found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CrsFrom {
    /// No projection record in the file.
    Nothing,
    /// GeoTIFF keys (LAS 1.0–1.3, and 1.4 with point formats 0–5).
    GeoKeys,
    /// A WKT record (LAS 1.4).
    Wkt,
}

/// The coordinate system a LAS header names, as far as it can be read.
#[derive(Debug, Clone, PartialEq)]
pub struct LasCrs {
    pub from: CrsFrom,
    /// The horizontal system's EPSG code (the projected one when there is
    /// one, else the geographic one). `None`: no record, a user-defined
    /// system, or WKT without an EPSG authority.
    pub epsg: Option<u32>,
    pub vertical_epsg: Option<u32>,
    /// The system's name (WKT) or citation (GeoTIFF keys).
    pub name: Option<String>,
}

impl LasCrs {
    /// The system as a [`Crs`], when the code is one this build knows.
    pub fn crs(&self) -> Option<Crs> {
        self.epsg.and_then(|e| Crs::from_epsg(e).ok())
    }

    /// "EPSG:26913 (NAD83 / UTM zone 13N), from the WKT record".
    pub fn describe(&self) -> String {
        let from = match self.from {
            CrsFrom::Nothing => return "none in the file".into(),
            CrsFrom::GeoKeys => "GeoTIFF keys",
            CrsFrom::Wkt => "WKT record",
        };
        let vert = self.vertical_epsg.map(|v| format!(", vertical EPSG:{v}")).unwrap_or_default();
        match (&self.epsg, &self.name) {
            (Some(e), Some(n)) => format!("EPSG:{e} ({n}){vert}, from the {from}"),
            (Some(e), None) => format!("EPSG:{e}{vert}, from the {from}"),
            (None, Some(n)) => format!("'{n}' with no EPSG code{vert}, from the {from}"),
            (None, None) => format!("a {from} with no EPSG code{vert}"),
        }
    }
}

/// What a LAS/LAZ header says, without reading a point.
#[derive(Debug, Clone, PartialEq)]
pub struct LasInfo {
    /// (major, minor): 1.0 to 1.4.
    pub version: (u8, u8),
    /// Point data record format, 0 to 10.
    pub point_format: u8,
    /// LAZ (LASzip) compressed.
    pub compressed: bool,
    pub points: u64,
    /// Bytes per point record (uncompressed).
    pub record_len: u16,
    /// `[x, y, z]` minima and maxima as the header gives them.
    pub min: [f64; 3],
    pub max: [f64; 3],
    pub scale: [f64; 3],
    pub offset: [f64; 3],
    pub crs: LasCrs,
    pub system: String,
    pub software: String,
    /// File creation date, `YYYY-MM-DD`.
    pub date: Option<String>,
}

impl LasInfo {
    fn from_header(h: &las::Header) -> Self {
        let (b, t, f) = (h.bounds(), h.transforms(), h.point_format());
        let mut plain = *f;
        plain.is_compressed = false;
        // `to_u8` refuses a format with odd attribute sets; such a file
        // would not have opened, so 0 is never shown.
        let point_format = plain.to_u8().unwrap_or(0);
        Self {
            version: (h.version().major, h.version().minor),
            point_format,
            compressed: f.is_compressed,
            points: h.number_of_points(),
            record_len: f.len(),
            min: [b.min.x, b.min.y, b.min.z],
            max: [b.max.x, b.max.y, b.max.z],
            scale: [t.x.scale, t.y.scale, t.z.scale],
            offset: [t.x.offset, t.y.offset, t.z.offset],
            crs: header_crs(h),
            system: h.system_identifier().trim().to_string(),
            software: h.generating_software().trim().to_string(),
            date: h.date().map(|d| d.to_string()),
        }
    }

    /// The header's plan extent.
    pub fn bbox(&self) -> BBox {
        BBox::new(self.min[0], self.min[1], self.max[0], self.max[1])
    }
}

/// Read a LAS/LAZ file's header (and its projection records).
pub fn las_info(path: &Path) -> Result<LasInfo> {
    let reader = las::Reader::from_path(path)?;
    Ok(LasInfo::from_header(reader.header()))
}

fn header_crs(h: &las::Header) -> LasCrs {
    if let Some(bytes) = h.get_wkt_crs_bytes() {
        let wkt = String::from_utf8_lossy(bytes);
        let wkt = wkt.trim_end_matches('\0').trim();
        if !wkt.is_empty() {
            let (epsg, vertical_epsg, name) = wkt_epsg(wkt);
            return LasCrs { from: CrsFrom::Wkt, epsg, vertical_epsg, name };
        }
    }
    if let Ok(Some(keys)) = h.get_geotiff_crs() {
        // 1024..=32766 are EPSG codes; 32767 is "user-defined".
        let code = |v: Option<u16>| v.filter(|c| (1024..=32766).contains(c)).map(u32::from);
        let epsg = code(keys.get_projected_crs_geo_key_value()).or_else(|| code(keys.get_geodetic_crs_geo_key_value()));
        let vertical_epsg = code(keys.get_vertical_crs_geo_key_value());
        // GTCitation (1026), then the projected (3073) and geodetic (2049) ones.
        let name = [1026u16, 3073, 2049].iter().find_map(|id| {
            keys.entries.iter().find(|k| k.id == *id).and_then(|k| match &k.data {
                las::crs::GeoTiffData::String(s) => Some(s.trim_end_matches(['|', '\0']).trim().to_string()).filter(|s| !s.is_empty()),
                _ => None,
            })
        });
        return LasCrs { from: CrsFrom::GeoKeys, epsg, vertical_epsg, name };
    }
    LasCrs { from: CrsFrom::Nothing, epsg: None, vertical_epsg: None, name: None }
}

/// The horizontal EPSG code, the vertical one and the horizontal name of
/// a WKT (1 or 2) coordinate system: the `AUTHORITY["EPSG","n"]` or
/// `ID["EPSG",n]` that belongs to the projected system itself (not to its
/// datum, unit or base geographic system), or the geographic one's when
/// nothing is projected.
pub fn wkt_epsg(wkt: &str) -> (Option<u32>, Option<u32>, Option<String>) {
    let node = |keys: &[&str]| keys.iter().find_map(|k| find_node(wkt, k));
    let horizontal = node(&["PROJCS", "PROJCRS", "PROJECTEDCRS"]).or_else(|| node(&["GEOGCS", "GEOGCRS", "GEODCRS", "GEOGRAPHICCRS", "GEODETICCRS"]));
    let vertical = node(&["VERT_CS", "VERTCS", "VERTCRS", "VERTICALCRS"]);
    (horizontal.and_then(node_epsg), vertical.and_then(node_epsg), horizontal.and_then(node_name))
}

/// The body of the first `KEY[...]` node (between its brackets), `KEY` a
/// whole word in any case.
fn find_node<'a>(wkt: &'a str, key: &str) -> Option<&'a str> {
    let upper = wkt.to_ascii_uppercase();
    let mut from = 0;
    while let Some(i) = upper[from..].find(key) {
        let at = from + i;
        let after = at + key.len();
        let whole = at == 0 || !upper.as_bytes()[at - 1].is_ascii_alphanumeric() && upper.as_bytes()[at - 1] != b'_';
        let rest = wkt[after..].trim_start();
        if whole && rest.starts_with('[') {
            let start = wkt.len() - rest.len() + 1;
            return Some(&wkt[start..start + node_end(&wkt[start..])]);
        }
        from = after;
    }
    None
}

/// Where the node whose body starts `body` closes (its length without
/// the closing bracket), quotes respected.
fn node_end(body: &str) -> usize {
    let (mut depth, mut quoted) = (0usize, false);
    for (i, c) in body.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '[' if !quoted => depth += 1,
            ']' if !quoted => {
                if depth == 0 {
                    return i;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    body.len()
}

/// The node's own name: its first quoted string.
fn node_name(body: &str) -> Option<String> {
    let rest = body.trim_start().strip_prefix('"')?;
    Some(rest[..rest.find('"')?].trim().to_string()).filter(|s| !s.is_empty())
}

/// The EPSG code among the node's direct children.
fn node_epsg(body: &str) -> Option<u32> {
    let (mut depth, mut quoted) = (0usize, false);
    for (i, c) in body.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '[' if !quoted => depth += 1,
            ']' if !quoted => depth = depth.saturating_sub(1),
            _ if depth == 0 && !quoted && (i == 0 || !body.as_bytes()[i - 1].is_ascii_alphanumeric()) => {
                let rest = &body[i..];
                let upper = rest.get(..10).unwrap_or(rest).to_ascii_uppercase();
                let inner = if upper.starts_with("AUTHORITY[") {
                    &rest[10..]
                } else if upper.starts_with("ID[") {
                    &rest[3..]
                } else {
                    continue;
                };
                let inner = &inner[..node_end(inner)];
                let mut parts = inner.split(',').map(|p| p.trim().trim_matches('"').trim());
                if parts.next().is_some_and(|a| a.eq_ignore_ascii_case("EPSG")) {
                    if let Some(code) = parts.next().and_then(|c| c.parse::<u32>().ok()) {
                        return Some(code);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Point counts by class.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassCounts {
    pub counts: Box<[u64; 256]>,
    /// Points flagged withheld (counted in their class too).
    pub withheld: u64,
}

impl Default for ClassCounts {
    fn default() -> Self {
        Self { counts: Box::new([0; 256]), withheld: 0 }
    }
}

impl ClassCounts {
    pub fn total(&self) -> u64 {
        self.counts.iter().sum()
    }

    pub fn of(&self, class: u8) -> u64 {
        self.counts[class as usize]
    }

    /// (class, count) of the classes present, by class.
    pub fn present(&self) -> Vec<(u8, u64)> {
        self.counts.iter().enumerate().filter(|(_, n)| **n > 0).map(|(c, n)| (c as u8, *n)).collect()
    }

    /// "1 unclassified 1,200; 2 ground 800".
    pub fn describe(&self) -> String {
        self.present().iter().map(|(c, n)| format!("{c} {} {}", class_name(*c), thousands(*n))).collect::<Vec<_>>().join("; ")
    }
}

/// The ASPRS standard name of a class (LAS 1.4 R15, formats 6–10; the
/// first ones are the same in formats 0–5).
pub fn class_name(c: u8) -> &'static str {
    match c {
        0 => "never classified",
        1 => "unclassified",
        2 => "ground",
        3 => "low vegetation",
        4 => "medium vegetation",
        5 => "high vegetation",
        6 => "building",
        7 => "low noise",
        8 => "model key point",
        9 => "water",
        10 => "rail",
        11 => "road surface",
        12 => "overlap",
        13 => "wire guard",
        14 => "wire conductor",
        15 => "transmission tower",
        16 => "wire connector",
        17 => "bridge deck",
        18 => "high noise",
        19 => "overhead structure",
        20 => "ignored ground",
        21 => "snow",
        22 => "temporal exclusion",
        23..=63 => "reserved",
        _ => "user",
    }
}

/// `1234567` as `1,234,567`.
pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Class and withheld flag of a raw point record. Formats 0–5 hold the
/// class in the low 5 bits of byte 15 with withheld in bit 7; formats
/// 6–10 hold the flags in byte 15 (withheld is bit 2) and the class in
/// byte 16.
#[inline]
fn record_class(rec: &[u8], extended: bool) -> (u8, bool) {
    if extended {
        (rec[16], rec[15] & 0x04 != 0)
    } else {
        (rec[15] & 0x1f, rec[15] & 0x80 != 0)
    }
}

/// The classes in a file, without holding it: every point when the file
/// has at most `max_points`, else `max_points` of them in 64 blocks
/// spread evenly over the file (a class that sits in one small part of a
/// huge file can be missed). Returns the counts and how many points were
/// looked at.
pub fn sample_classes(path: &Path, max_points: u64) -> Result<(ClassCounts, u64)> {
    let mut reader = las::Reader::from_path(path)?;
    let total = reader.header().number_of_points();
    let extended = reader.header().point_format().is_extended;
    let mut counts = ClassCounts::default();
    let mut pd = las::PointDataBuilder::new().for_header(reader.header()).build();
    let mut scan = |reader: &mut las::Reader, mut left: u64, counts: &mut ClassCounts| -> Result<u64> {
        let mut seen = 0;
        while left > 0 {
            let n = reader.fill_points(left.min(DEFAULT_CHUNK as u64), &mut pd)?;
            if n == 0 {
                break;
            }
            let len = pd.record_len();
            for rec in pd.raw_bytes().chunks_exact(len) {
                let (class, withheld) = record_class(rec, extended);
                counts.counts[class as usize] += 1;
                counts.withheld += withheld as u64;
            }
            seen += n;
            left -= n;
        }
        Ok(seen)
    };
    if total <= max_points.max(1) {
        let seen = scan(&mut reader, total, &mut counts)?;
        return Ok((counts, seen));
    }
    const BLOCKS: u64 = 64;
    let per = (max_points / BLOCKS).max(1);
    let mut seen = 0;
    for b in 0..BLOCKS {
        // Block b starts at b/BLOCKS of the file; the last one ends at its end.
        let start = (total - per) / (BLOCKS - 1) * b;
        reader.seek(start)?;
        seen += scan(&mut reader, per, &mut counts)?;
    }
    Ok((counts, seen))
}

/// Which point a cell keeps (see the module docs for why).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Keep {
    /// The lowest point of the cell.
    Lowest,
    /// The point nearest the cell's centre.
    Centre,
}

/// Which points go into the surface.
#[derive(Debug, Clone, PartialEq)]
pub enum ClassFilter {
    /// Class 2 when the file has any; otherwise every point that is not
    /// noise, with the lowest point per cell as the ground filter.
    Ground,
    /// Every class but noise (7 and 18).
    All,
    /// These classes, whatever they are.
    List(Vec<u8>),
}

/// How to thin a cloud.
#[derive(Debug, Clone, PartialEq)]
pub struct ThinOptions {
    /// The cell's side, in the file's horizontal units.
    pub cell: f64,
    pub classes: ClassFilter,
    /// Only points inside this box (the file's coordinates).
    pub clip: Option<BBox>,
    /// Records read at a time ([`DEFAULT_CHUNK`]); the result does not
    /// depend on it.
    pub chunk: usize,
    /// The most cells the grid may have ([`MAX_CELLS`]).
    pub max_cells: usize,
}

impl ThinOptions {
    pub fn new(cell: f64, classes: ClassFilter) -> Self {
        Self { cell, classes, clip: None, chunk: DEFAULT_CHUNK, max_cells: MAX_CELLS }
    }
}

/// One cell's point: its offset from the cell's south-west corner (f32:
/// under a micrometre for any sensible cell) and its z. Empty: z is NaN.
#[derive(Clone, Copy)]
struct Cell {
    dx: f32,
    dy: f32,
    z: f64,
}

const EMPTY: Cell = Cell { dx: 0.0, dy: 0.0, z: f64::NAN };

/// A grid of cells keeping one point each.
struct Grid {
    x0: f64,
    y0: f64,
    /// The extent's far edges: the last column and row reach past them.
    x1: f64,
    y1: f64,
    cell: f64,
    ncols: usize,
    nrows: usize,
    keep: Keep,
    cells: Vec<Cell>,
    count: usize,
}

/// Columns and rows of a grid of `cell` over `area`.
fn grid_size(area: &BBox, cell: f64) -> (f64, f64) {
    ((area.width() / cell).floor() + 1.0, (area.height() / cell).floor() + 1.0)
}

/// The smallest cell (two significant figures, rounded up) whose grid
/// over `area` has at most `max_cells` cells.
pub fn smallest_cell(area: &BBox, max_cells: usize) -> f64 {
    let fits = |c: f64| {
        let (nc, nr) = grid_size(area, c);
        nc * nr <= max_cells as f64
    };
    let mut c = crate::imagery::round_up_2sig((area.width() * area.height() / max_cells.max(1) as f64).sqrt().max(1e-9));
    while !fits(c) {
        c = crate::imagery::round_up_2sig(c * 1.05);
    }
    c
}

impl Grid {
    fn new(area: &BBox, cell: f64, keep: Keep, max_cells: usize) -> Result<Self> {
        if !(cell > 0.0) || !cell.is_finite() {
            return Err(GeoError::Invalid(format!("cell {cell}: must be above 0")));
        }
        if ![area.min_x, area.min_y, area.max_x, area.max_y].iter().all(|v| v.is_finite()) {
            return Err(GeoError::Invalid("the extent is not finite".into()));
        }
        let (nc, nr) = grid_size(area, cell);
        if nc * nr > max_cells as f64 {
            return Err(GeoError::Invalid(format!(
                "a {cell} cell over {:.0} × {:.0} is {:.0} cells, over the limit of {max_cells}; use {} or more",
                area.width(),
                area.height(),
                nc * nr,
                smallest_cell(area, max_cells)
            )));
        }
        let (ncols, nrows) = (nc as usize, nr as usize);
        Ok(Self { x0: area.min_x, y0: area.min_y, x1: area.max_x, y1: area.max_y, cell, ncols, nrows, keep, cells: vec![EMPTY; ncols * nrows], count: 0 })
    }

    /// Offer a point; `false` when it is outside the grid.
    #[inline]
    fn add(&mut self, x: f64, y: f64, z: f64) -> bool {
        let (fx, fy) = ((x - self.x0) / self.cell, (y - self.y0) / self.cell);
        if !(fx >= 0.0 && fy >= 0.0 && x <= self.x1 && y <= self.y1) {
            return false;
        }
        let (c, r) = (fx as usize, fy as usize);
        if c >= self.ncols || r >= self.nrows {
            return false;
        }
        let (dx, dy) = (((fx - c as f64) * self.cell) as f32, ((fy - r as f64) * self.cell) as f32);
        let slot = &mut self.cells[r * self.ncols + c];
        // A tie keeps the earlier point, so the file's order decides and
        // the chunk size cannot.
        let better = if slot.z.is_nan() {
            self.count += 1;
            true
        } else {
            match self.keep {
                Keep::Lowest => z < slot.z,
                Keep::Centre => {
                    let h = (self.cell / 2.0) as f32;
                    let d = |dx: f32, dy: f32| (dx - h) * (dx - h) + (dy - h) * (dy - h);
                    d(dx, dy) < d(slot.dx, slot.dy)
                }
            }
        };
        if better {
            *slot = Cell { dx, dy, z };
        }
        true
    }

    /// The kept points, `[x, y, z]`, south row first, west to east.
    fn points(&self) -> Vec<[f64; 3]> {
        let mut out = Vec::with_capacity(self.count);
        for r in 0..self.nrows {
            for c in 0..self.ncols {
                let s = self.cells[r * self.ncols + c];
                if !s.z.is_nan() {
                    out.push([self.x0 + c as f64 * self.cell + s.dx as f64, self.y0 + r as f64 * self.cell + s.dy as f64, s.z]);
                }
            }
        }
        out
    }
}

/// A thinned cloud.
#[derive(Debug, Clone, PartialEq)]
pub struct Thinned {
    /// One point per cell with data, `[x, y, z]` in the file's
    /// coordinates (scale and offset applied).
    pub points: Vec<[f64; 3]>,
    pub keep: Keep,
    /// `CLASS=ground` on a file with no class 2: the lowest point per
    /// cell of everything but noise was kept.
    pub ground_fallback: bool,
    /// Points read (all of them unless stopped).
    pub read: u64,
    /// Points that passed the class filter and the box, so were offered
    /// to a cell.
    pub used: u64,
    /// Points outside the clip box, or outside the header's extent.
    pub outside: u64,
    /// Every point read, by class.
    pub classes: ClassCounts,
    pub cell: f64,
    pub ncols: usize,
    pub nrows: usize,
    /// The grid's extent (the header's, cut to the clip box).
    pub extent: BBox,
    /// `progress` asked to stop: the points are what was read so far.
    pub stopped: bool,
}

/// Thin a LAS/LAZ file to one point per `opts.cell` cell. `progress` is
/// called after every chunk with (points read, points in the file) and
/// stops the read by returning `false`.
///
/// One pass. For [`ClassFilter::Ground`] two grids are filled until the
/// first class-2 point turns up (ground by nearest-centre, and the
/// lowest point of everything but noise in case there is no ground
/// class at all); the second is dropped the moment one does, which in a
/// classified file is within the first chunk.
pub fn thin_las(path: &Path, opts: &ThinOptions, mut progress: impl FnMut(u64, u64) -> bool) -> Result<Thinned> {
    let mut reader = las::Reader::from_path(path)?;
    let info = LasInfo::from_header(reader.header());
    let total = info.points;
    if total == 0 {
        return Err(GeoError::Invalid("the file has no points".into()));
    }
    // Two steps of the file's resolution of slack: header extents are
    // often rounded.
    let header = info.bbox().buffered(2.0 * info.scale[0].abs().max(info.scale[1].abs()));
    let extent = match &opts.clip {
        Some(c) => header.intersection(c).ok_or_else(|| {
            GeoError::Invalid(format!(
                "the box ({:.3},{:.3} to {:.3},{:.3}) does not meet the file's extent ({:.3},{:.3} to {:.3},{:.3})",
                c.min_x, c.min_y, c.max_x, c.max_y, info.min[0], info.min[1], info.max[0], info.max[1]
            ))
        })?,
        None => header,
    };
    let noise = |c: u8| c == CLASS_LOW_NOISE || c == CLASS_HIGH_NOISE;
    let mut wanted = [false; 256];
    let (mut main, mut fallback) = match &opts.classes {
        ClassFilter::Ground => {
            wanted[CLASS_GROUND as usize] = true;
            (Grid::new(&extent, opts.cell, Keep::Centre, opts.max_cells)?, Some(Grid::new(&extent, opts.cell, Keep::Lowest, opts.max_cells)?))
        }
        ClassFilter::All => {
            (0..=255u8).filter(|c| !noise(*c)).for_each(|c| wanted[c as usize] = true);
            (Grid::new(&extent, opts.cell, Keep::Centre, opts.max_cells)?, None)
        }
        ClassFilter::List(list) => {
            list.iter().for_each(|c| wanted[*c as usize] = true);
            (Grid::new(&extent, opts.cell, Keep::Centre, opts.max_cells)?, None)
        }
    };
    let extended = reader.header().point_format().is_extended;
    let (sx, sy, sz) = (info.scale[0], info.scale[1], info.scale[2]);
    let (ox, oy, oz) = (info.offset[0], info.offset[1], info.offset[2]);
    let chunk = opts.chunk.max(1) as u64;
    let mut pd = las::PointDataBuilder::new().for_header(reader.header()).build();
    let mut classes = ClassCounts::default();
    let (mut read, mut used, mut used_fallback, mut outside, mut stopped) = (0u64, 0u64, 0u64, 0u64, false);
    while read < total {
        let n = reader.fill_points(chunk.min(total - read), &mut pd)?;
        if n == 0 {
            break;
        }
        let len = pd.record_len();
        for rec in pd.raw_bytes().chunks_exact(len) {
            let (class, withheld) = record_class(rec, extended);
            classes.counts[class as usize] += 1;
            if withheld {
                classes.withheld += 1;
                continue;
            }
            let is_wanted = wanted[class as usize];
            let for_fallback = fallback.is_some() && !noise(class);
            if !is_wanted && !for_fallback {
                continue;
            }
            let x = i32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]) as f64 * sx + ox;
            let y = i32::from_le_bytes([rec[4], rec[5], rec[6], rec[7]]) as f64 * sy + oy;
            let z = i32::from_le_bytes([rec[8], rec[9], rec[10], rec[11]]) as f64 * sz + oz;
            if is_wanted {
                // The first ground point: the file is classified, so the
                // lowest-point grid is not needed.
                fallback = None;
                if main.add(x, y, z) {
                    used += 1;
                } else {
                    outside += 1;
                }
            } else if let Some(f) = &mut fallback {
                if f.add(x, y, z) {
                    used_fallback += 1;
                } else {
                    outside += 1;
                }
            }
        }
        read += n;
        if !progress(read, total) {
            stopped = true;
            break;
        }
    }
    // Still there: no wanted (ground) point in the whole file.
    let (grid, ground_fallback) = match fallback {
        Some(f) => (f, true),
        None => (main, false),
    };
    Ok(Thinned {
        points: grid.points(),
        keep: grid.keep,
        ground_fallback,
        read,
        used: if ground_fallback { used_fallback } else { used },
        outside,
        classes,
        cell: opts.cell,
        ncols: grid.ncols,
        nrows: grid.nrows,
        extent,
        stopped,
    })
}

/// Thin already thinned points again on a coarser `cell` by the same
/// rule, on the grid [`thin_las`] would use over `extent` (a
/// [`Thinned::extent`]), so the cells with a point, and their count, are
/// exactly those of thinning the whole cloud at `cell`. For
/// [`Keep::Lowest`] the points are the same too (the lowest point of a
/// cell is the lowest of its parts' lowest); for [`Keep::Centre`] each
/// cell keeps the nearest to its centre among the points kept before.
pub fn rethin(points: &[[f64; 3]], extent: &BBox, cell: f64, keep: Keep) -> Result<Vec<[f64; 3]>> {
    let mut grid = Grid::new(extent, cell, keep, usize::MAX)?;
    for p in points {
        grid.add(p[0], p[1], p[2]);
    }
    Ok(grid.points())
}

/// The smallest cell at or above `cell` (two significant figures) at
/// which `points` thin to at most `limit`, and the points at that cell.
/// With `points` already within the limit they come back as they are.
pub fn fit_cell(points: Vec<[f64; 3]>, extent: &BBox, cell: f64, keep: Keep, limit: usize) -> Result<(f64, Vec<[f64; 3]>)> {
    if points.len() <= limit {
        return Ok((cell, points));
    }
    let mut c = cell;
    let mut n = points.len();
    loop {
        // Points per cell go with the cell's area; 2 % over, then 3 % steps.
        c = crate::imagery::round_up_2sig(c * (n as f64 / limit.max(1) as f64).sqrt().max(1.0) * 1.02);
        let out = rethin(&points, extent, c, keep)?;
        if out.len() <= limit {
            return Ok((c, out));
        }
        n = out.len();
        c *= 1.03;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_las::{write, Pt, Spec};

    struct Dir(std::path::PathBuf);
    impl Dir {
        fn new(tag: &str) -> Self {
            let d = std::env::temp_dir().join(format!("civil-geo-lidar-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Dir(d)
        }
        fn file(&self, name: &str) -> std::path::PathBuf {
            self.0.join(name)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A 20 × 10 m plane z = 100 + 0.1 x + 0.2 y sampled every 0.25 m
    /// (81 × 41 points), around (500000, 5900000). Every point is ground
    /// but a "tree" 5 m above over x 8..12, y 4..6 (class 5) whose every
    /// second point is missing (so the ground shows through), one low
    /// noise point (class 7, 50 m under) and one withheld ground point
    /// 30 m under.
    fn plane(classified: bool) -> Vec<Pt> {
        let mut v = Vec::new();
        for j in 0..=40 {
            for i in 0..=80 {
                let (x, y) = (i as f64 * 0.25, j as f64 * 0.25);
                let ground = 100.0 + 0.1 * x + 0.2 * y;
                let tree = (8.0..=12.0).contains(&x) && (4.0..=6.0).contains(&y) && (i + j) % 2 == 0;
                let (z, class) = if tree { (ground + 5.0, 5) } else { (ground, 2) };
                v.push(Pt { x: 500_000.0 + x, y: 5_900_000.0 + y, z, class: if classified { class } else { 1 }, withheld: false });
            }
        }
        v.push(Pt { x: 500_003.1, y: 5_900_003.1, z: 50.0, class: 7, withheld: false });
        v.push(Pt { x: 500_005.1, y: 5_900_005.1, z: 70.0, class: if classified { 2 } else { 1 }, withheld: true });
        v
    }

    fn ground_z(p: &[f64; 3]) -> f64 {
        100.0 + 0.1 * (p[0] - 500_000.0) + 0.2 * (p[1] - 5_900_000.0)
    }

    fn all(_: u64, _: u64) -> bool {
        true
    }

    #[test]
    fn header_info_scale_offset_and_versions() {
        let dir = Dir::new("info");
        // Every version with a format it allows, and an odd scale/offset.
        for (version, format) in [((1, 0), 0), ((1, 1), 1), ((1, 2), 2), ((1, 2), 3), ((1, 3), 3), ((1, 4), 1), ((1, 4), 6), ((1, 4), 7), ((1, 4), 8)] {
            let path = dir.file(&format!("v{}{}f{format}.las", version.0, version.1));
            let spec = Spec { version, format, scale: [0.01, 0.002, 0.005], offset: [499_000.0, 5_899_000.0, -10.0], points: plane(true), ..Spec::default() };
            write(&path, &spec);
            let info = las_info(&path).unwrap();
            assert_eq!((info.version, info.point_format, info.compressed), (version, format, false));
            assert_eq!(info.points, 81 * 41 + 2);
            assert_eq!(info.scale, [0.01, 0.002, 0.005]);
            assert_eq!(info.offset, [499_000.0, 5_899_000.0, -10.0]);
            assert!((info.min[0] - 500_000.0).abs() < 1e-9 && (info.max[0] - 500_020.0).abs() < 1e-9, "{info:?}");
            assert!((info.min[1] - 5_900_000.0).abs() < 1e-9 && (info.max[1] - 5_900_010.0).abs() < 1e-9, "{info:?}");
            assert_eq!(info.crs.from, CrsFrom::Nothing);
            // Scale and offset are applied: the thinned points lie on the plane
            // to the file's resolution.
            let t = thin_las(&path, &ThinOptions::new(1.0, ClassFilter::Ground), all).unwrap();
            assert!(!t.ground_fallback);
            assert_eq!(t.read, 81 * 41 + 2);
            assert!(t.points.iter().all(|p| (p[2] - ground_z(p)).abs() < 0.008), "format {format}");
            assert!(t.points.iter().all(|p| (500_000.0..=500_020.0).contains(&p[0]) && (5_900_000.0..=5_900_010.0).contains(&p[1])));
        }
    }

    #[test]
    fn class_filter_keeps_ground_and_drops_noise_and_withheld() {
        let dir = Dir::new("class");
        let path = dir.file("a.las");
        write(&path, &Spec { points: plane(true), ..Spec::default() });
        let ground = thin_las(&path, &ThinOptions::new(0.5, ClassFilter::Ground), all).unwrap();
        assert!(!ground.ground_fallback);
        assert_eq!(ground.keep, Keep::Centre);
        // 81 × 41 minus the tree's points: x 8..12 is 17 columns, y 4..6 is 9 rows, every second one.
        let trees = (0..=40).flat_map(|j| (0..=80).map(move |i| (i, j))).filter(|(i, j)| (32..=48).contains(i) && (16..=24).contains(j) && (i + j) % 2 == 0).count() as u64;
        assert_eq!(ground.classes.of(5), trees);
        assert_eq!(ground.classes.of(2), 81 * 41 - trees + 1, "the withheld point is class 2 too");
        assert_eq!(ground.classes.of(7), 1);
        assert_eq!(ground.classes.withheld, 1);
        assert_eq!(ground.used, 81 * 41 - trees);
        assert!(ground.points.iter().all(|p| (p[2] - ground_z(p)).abs() < 0.002), "only ground, no tree, noise or withheld point");
        // All: the tree is in, the noise and the withheld point are not.
        let everything = thin_las(&path, &ThinOptions::new(0.5, ClassFilter::All), all).unwrap();
        assert_eq!(everything.used, 81 * 41);
        assert!(everything.points.iter().all(|p| p[2] > 99.0));
        assert!(everything.points.iter().any(|p| (p[2] - ground_z(p) - 5.0).abs() < 0.002));
        // A list: only the tree; and noise when it is asked for by number.
        let tree = thin_las(&path, &ThinOptions::new(0.5, ClassFilter::List(vec![5])), all).unwrap();
        assert_eq!(tree.used, trees);
        assert!(tree.points.iter().all(|p| (p[2] - ground_z(p) - 5.0).abs() < 0.002));
        let noise = thin_las(&path, &ThinOptions::new(0.5, ClassFilter::List(vec![7, 5])), all).unwrap();
        assert_eq!(noise.used, trees + 1);
        assert!(noise.points.iter().any(|p| p[2] == 50.0));
        // A class nobody has: nothing, and no fallback.
        let none = thin_las(&path, &ThinOptions::new(0.5, ClassFilter::List(vec![9])), all).unwrap();
        assert!(none.points.is_empty() && !none.ground_fallback);
        assert_eq!(ground.classes.describe(), format!("2 ground {}; 5 high vegetation {trees}; 7 low noise 1", thousands(81 * 41 - trees + 1)));
    }

    #[test]
    fn unclassified_cloud_falls_back_to_the_lowest_point_per_cell() {
        let dir = Dir::new("fallback");
        let path = dir.file("a.las");
        // Unclassified (class 1), the tree's points among the ground ones.
        let mut pts = plane(false);
        for p in pts.iter_mut() {
            if p.class == 1 && (p.z - (100.0 + 0.1 * (p.x - 500_000.0) + 0.2 * (p.y - 5_900_000.0)) - 5.0).abs() < 1e-6 {
                p.class = 0;
            }
        }
        write(&path, &Spec { points: pts, ..Spec::default() });
        let t = thin_las(&path, &ThinOptions::new(1.0, ClassFilter::Ground), all).unwrap();
        assert!(t.ground_fallback);
        assert_eq!(t.keep, Keep::Lowest);
        assert_eq!(t.classes.of(2), 0);
        assert_eq!(t.used, 81 * 41, "everything but the noise and the withheld point");
        // Every 1 m cell holds ground points next to the tree's, so the
        // lowest is on the ground; the noise (50) and withheld (70) are out.
        assert!(t.points.iter().all(|p| (p[2] - ground_z(p)).abs() < 0.002), "{:?}", t.points.iter().find(|p| (p[2] - ground_z(p)).abs() >= 0.002));
        // And the lowest of each cell: its south-west point on this plane.
        let sw = t.points.iter().find(|p| p[0] < 500_001.0 && p[1] < 5_900_001.0).unwrap();
        assert!((sw[0] - 500_000.0).abs() < 1e-6 && (sw[1] - 5_900_000.0).abs() < 1e-6 && (sw[2] - 100.0).abs() < 1e-9, "{sw:?}");
    }

    #[test]
    fn thinning_keeps_one_point_per_cell() {
        let dir = Dir::new("thin");
        let path = dir.file("a.las");
        write(&path, &Spec { points: plane(true), ..Spec::default() });
        // 20 m is 20 cells of 1 m and the column on the far edge.
        for (cell, cols, rows) in [(1.0, 21, 11), (2.0, 11, 6), (5.0, 5, 3), (0.25, 81, 41)] {
            let t = thin_las(&path, &ThinOptions::new(cell, ClassFilter::All), all).unwrap();
            assert_eq!(t.points.len(), cols * rows, "cell {cell}");
            // No two points share a cell.
            let mut seen = std::collections::HashSet::new();
            for p in &t.points {
                let key = (((p[0] - t.extent.min_x) / cell).floor() as i64, ((p[1] - t.extent.min_y) / cell).floor() as i64);
                assert!(seen.insert(key), "cell {cell}: two points in {key:?}");
            }
        }
        // Nearest the centre: with 1 m cells the centres are at .5, and so
        // are the points nearest them.
        let t = thin_las(&path, &ThinOptions::new(1.0, ClassFilter::List(vec![2])), all).unwrap();
        let inner: Vec<_> = t.points.iter().filter(|p| p[0] > 500_000.4 && p[0] < 500_007.6 && p[1] > 5_900_000.4 && p[1] < 5_900_003.6).collect();
        assert!(!inner.is_empty());
        let off = |v: f64| ((v - 0.5).round() - (v - 0.5)).abs();
        assert!(inner.iter().all(|p| off(p[0]) < 1e-5 && off(p[1]) < 1e-5), "{:?}", &inner[..3]);
        // Too fine a cell for the cell limit names the one that fits.
        let e = thin_las(&path, &ThinOptions { max_cells: 100, ..ThinOptions::new(1.0, ClassFilter::All) }, all).unwrap_err().to_string();
        assert!(e.contains("over the limit of 100") && e.contains("use 1.5 or more"), "{e}");
        assert!(thin_las(&path, &ThinOptions { max_cells: 100, ..ThinOptions::new(1.5, ClassFilter::All) }, all).is_ok());
    }

    #[test]
    fn box_clips_the_cloud() {
        let dir = Dir::new("box");
        let path = dir.file("a.las");
        write(&path, &Spec { points: plane(true), ..Spec::default() });
        let clip = BBox::new(500_004.9, 5_900_001.9, 500_010.1, 5_900_006.1);
        let t = thin_las(&path, &ThinOptions { clip: Some(clip), ..ThinOptions::new(0.25, ClassFilter::All) }, all).unwrap();
        // x 5..10 is 21 points, y 2..6 is 17.
        assert_eq!(t.points.len(), 21 * 17);
        assert_eq!(t.used, 21 * 17);
        assert_eq!(t.outside, 81 * 41 - 21 * 17);
        assert!(t.points.iter().all(|p| clip.contains(p[0], p[1])));
        assert!(t.extent.min_x >= clip.min_x && t.extent.max_y <= clip.max_y);
        // A box off the file is refused with both extents.
        let e = thin_las(&path, &ThinOptions { clip: Some(BBox::new(0.0, 0.0, 10.0, 10.0)), ..ThinOptions::new(1.0, ClassFilter::All) }, all).unwrap_err().to_string();
        assert!(e.contains("does not meet the file's extent"), "{e}");
    }

    #[test]
    fn laz_round_trip_matches_las() {
        let dir = Dir::new("laz");
        for format in [1u8, 3, 6, 7] {
            let (las, laz) = (dir.file(&format!("f{format}.las")), dir.file(&format!("f{format}.laz")));
            let spec = Spec { version: (1, 4), format, points: plane(true), ..Spec::default() };
            write(&las, &spec);
            write(&laz, &spec);
            let (a, b) = (las_info(&las).unwrap(), las_info(&laz).unwrap());
            assert!(!a.compressed && b.compressed);
            assert_eq!((a.points, a.point_format, a.min, a.max), (b.points, b.point_format, b.min, b.max));
            assert!(std::fs::metadata(&laz).unwrap().len() < std::fs::metadata(&las).unwrap().len() / 2, "format {format}: compressed");
            for classes in [ClassFilter::Ground, ClassFilter::All] {
                let o = ThinOptions { chunk: 700, ..ThinOptions::new(0.5, classes) };
                let (x, y) = (thin_las(&las, &o, all).unwrap(), thin_las(&laz, &o, all).unwrap());
                assert_eq!(x, y, "format {format}");
                assert!(x.points.len() > 500);
            }
            assert_eq!(sample_classes(&las, 1_000_000).unwrap(), sample_classes(&laz, 1_000_000).unwrap());
        }
    }

    #[test]
    fn chunk_size_does_not_change_the_result_and_progress_can_stop() {
        let dir = Dir::new("chunk");
        let path = dir.file("a.laz");
        write(&path, &Spec { points: plane(true), ..Spec::default() });
        let unclassified = dir.file("b.las");
        write(&unclassified, &Spec { points: plane(false), ..Spec::default() });
        for (file, classes) in [(&path, ClassFilter::Ground), (&path, ClassFilter::All), (&unclassified, ClassFilter::Ground)] {
            let whole = thin_las(file, &ThinOptions { chunk: 10_000_000, ..ThinOptions::new(0.5, classes.clone()) }, all).unwrap();
            for chunk in [1, 7, 100, 3323, 3324] {
                let mut calls = 0;
                let t = thin_las(file, &ThinOptions { chunk, ..ThinOptions::new(0.5, classes.clone()) }, |done, total| {
                    calls += 1;
                    assert!(done <= total && total == 81 * 41 + 2);
                    true
                })
                .unwrap();
                assert_eq!(t, whole, "chunk {chunk}");
                assert_eq!(calls, (81 * 41 + 2 + chunk - 1) / chunk);
            }
        }
        // Stopping after the first chunk gives what was read.
        let t = thin_las(&path, &ThinOptions { chunk: 500, ..ThinOptions::new(0.5, ClassFilter::All) }, |_, _| false).unwrap();
        assert!(t.stopped && t.read == 500);
    }

    #[test]
    fn rethin_and_fit_cell() {
        let dir = Dir::new("fit");
        let path = dir.file("a.las");
        write(&path, &Spec { points: plane(false), ..Spec::default() });
        // Lowest: thinning the thinned points again is thinning the cloud.
        let fine = thin_las(&path, &ThinOptions::new(0.5, ClassFilter::Ground), all).unwrap();
        assert_eq!(fine.keep, Keep::Lowest);
        let direct = thin_las(&path, &ThinOptions::new(2.0, ClassFilter::Ground), all).unwrap();
        let a = rethin(&fine.points, &direct.extent, 2.0, Keep::Lowest).unwrap();
        let b = &direct.points;
        assert_eq!(a.len(), b.len());
        assert!(a.iter().zip(b).all(|(p, q)| (p[0] - q[0]).abs() < 1e-5 && (p[1] - q[1]).abs() < 1e-5 && p[2] == q[2]));
        // Nearest the centre: the same cells have a point.
        let (fc, dc) = (thin_las(&path, &ThinOptions::new(0.5, ClassFilter::All), all).unwrap(), thin_las(&path, &ThinOptions::new(1.5, ClassFilter::All), all).unwrap());
        assert_eq!(rethin(&fc.points, &dc.extent, 1.5, Keep::Centre).unwrap().len(), dc.points.len());
        // Within the limit: untouched. Over: the cell grows until it fits.
        let n = fine.points.len();
        let (c, pts) = fit_cell(fine.points.clone(), &fine.extent, 0.5, Keep::Lowest, n).unwrap();
        assert_eq!((c, pts.len()), (0.5, n));
        let (c, pts) = fit_cell(fine.points.clone(), &fine.extent, 0.5, Keep::Lowest, 100).unwrap();
        assert!(pts.len() <= 100 && pts.len() > 50, "{} at {c}", pts.len());
        assert!(c > 1.4 && c < 2.0, "{c}");
        assert_eq!(thin_las(&path, &ThinOptions::new(c, ClassFilter::Ground), all).unwrap().points.len(), pts.len(), "the cell it finds gives that many from the file");
        assert!(rethin(&[], &fine.extent, 1.0, Keep::Centre).unwrap().is_empty());
    }

    #[test]
    fn crs_from_geokeys_and_wkt() {
        let dir = Dir::new("crs");
        let path = dir.file("keys.las");
        write(&path, &Spec { version: (1, 2), format: 1, epsg: Some(26913), points: plane(true), ..Spec::default() });
        let crs = las_info(&path).unwrap().crs;
        assert_eq!((crs.from, crs.epsg), (CrsFrom::GeoKeys, Some(26913)));
        assert!(crs.crs().is_some());
        assert_eq!(crs.describe(), "EPSG:26913, from the GeoTIFF keys");
        // Geographic keys.
        let path = dir.file("geo.las");
        write(&path, &Spec { version: (1, 2), format: 1, epsg: Some(4326), points: vec![Pt { x: -104.0, y: 50.0, z: 1.0, class: 2, withheld: false }], scale: [1e-7, 1e-7, 0.001], offset: [0.0; 3], ..Spec::default() });
        assert_eq!(las_info(&path).unwrap().crs.epsg, Some(4326));
        // WKT (1.4, format 6), compound with a vertical system.
        let wkt = r#"COMPD_CS["NAD83(CSRS) / UTM zone 13N + CGVD2013 height",PROJCS["NAD83(CSRS) / UTM zone 13N",GEOGCS["NAD83(CSRS)",DATUM["NAD83_Canadian_Spatial_Reference_System",SPHEROID["GRS 1980",6378137,298.257222101,AUTHORITY["EPSG","7019"]],AUTHORITY["EPSG","6140"]],PRIMEM["Greenwich",0,AUTHORITY["EPSG","8901"]],UNIT["degree",0.0174532925199433,AUTHORITY["EPSG","9122"]],AUTHORITY["EPSG","4617"]],PROJECTION["Transverse_Mercator"],PARAMETER["central_meridian",-105],UNIT["metre",1,AUTHORITY["EPSG","9001"]],AXIS["Easting",EAST],AXIS["Northing",NORTH],AUTHORITY["EPSG","2957"]],VERT_CS["CGVD2013 height",VERT_DATUM["Canadian Geodetic Vertical Datum of 2013",2005,AUTHORITY["EPSG","1127"]],UNIT["metre",1,AUTHORITY["EPSG","9001"]],AXIS["Gravity-related height",UP],AUTHORITY["EPSG","6647"]]]"#;
        let path = dir.file("wkt.laz");
        write(&path, &Spec { version: (1, 4), format: 6, wkt: Some(wkt.into()), points: plane(true), ..Spec::default() });
        let crs = las_info(&path).unwrap().crs;
        assert_eq!((crs.from, crs.epsg, crs.vertical_epsg), (CrsFrom::Wkt, Some(2957), Some(6647)));
        assert_eq!(crs.name.as_deref(), Some("NAD83(CSRS) / UTM zone 13N"));
        assert_eq!(crs.describe(), "EPSG:2957 (NAD83(CSRS) / UTM zone 13N), vertical EPSG:6647, from the WKT record");
        // WKT forms.
        assert_eq!(wkt_epsg(r#"GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563,AUTHORITY["EPSG","7030"]],AUTHORITY["EPSG","6326"]],AUTHORITY["EPSG","4326"]]"#), (Some(4326), None, Some("WGS 84".into())));
        assert_eq!(wkt_epsg(r#"PROJCRS["WGS 84 / UTM zone 16N",BASEGEOGCRS["WGS 84",DATUM["World Geodetic System 1984",ELLIPSOID["WGS 84",6378137,298.257223563]],ID["EPSG",4326]],CONVERSION["UTM zone 16N",METHOD["Transverse Mercator",ID["EPSG",9807]]],CS[Cartesian,2],ID["EPSG",32616]]"#).0, Some(32616));
        // No authority of its own: the datum's code is not the system's.
        let (e, _, n) = wkt_epsg(r#"PROJCS["Site grid",GEOGCS["NAD83",DATUM["D",SPHEROID["GRS 1980",6378137,298.257222101,AUTHORITY["EPSG","7019"]]],AUTHORITY["EPSG","4269"]],PROJECTION["Transverse_Mercator"],UNIT["metre",1,AUTHORITY["EPSG","9001"]]]"#);
        assert_eq!((e, n.as_deref()), (None, Some("Site grid")));
        assert_eq!(wkt_epsg("not wkt"), (None, None, None));
    }

    #[test]
    fn class_sampling_and_names() {
        let dir = Dir::new("sample");
        let path = dir.file("a.las");
        write(&path, &Spec { points: plane(true), ..Spec::default() });
        let (counts, seen) = sample_classes(&path, 1_000_000).unwrap();
        assert_eq!(seen, 81 * 41 + 2);
        assert_eq!(counts.total(), seen);
        assert_eq!(counts.present().iter().map(|(c, _)| *c).collect::<Vec<_>>(), [2, 5, 7]);
        assert_eq!(counts.withheld, 1);
        // Sampled: 64 blocks of 10 points over the file.
        let (counts, seen) = sample_classes(&path, 640).unwrap();
        assert_eq!((seen, counts.total()), (640, 640));
        assert!(counts.of(2) > 500);
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1_234_567), "1,234,567");
        assert_eq!(class_name(2), "ground");
        assert_eq!(smallest_cell(&BBox::new(0.0, 0.0, 1000.0, 1000.0), 1_000_000), 1.1);
    }

    #[test]
    fn bad_files_are_errors() {
        let dir = Dir::new("bad");
        assert!(las_info(&dir.file("nope.las")).is_err());
        let path = dir.file("junk.las");
        std::fs::write(&path, b"this is not a LAS file at all, not even close to one").unwrap();
        assert!(las_info(&path).is_err());
        assert!(thin_las(&path, &ThinOptions::new(1.0, ClassFilter::Ground), all).is_err());
        let empty = dir.file("empty.las");
        write(&empty, &Spec::default());
        assert!(thin_las(&empty, &ThinOptions::new(1.0, ClassFilter::Ground), all).unwrap_err().to_string().contains("no points"));
        let path = dir.file("a.las");
        write(&path, &Spec { points: plane(true), ..Spec::default() });
        assert!(thin_las(&path, &ThinOptions::new(0.0, ClassFilter::Ground), all).is_err());
    }
}
