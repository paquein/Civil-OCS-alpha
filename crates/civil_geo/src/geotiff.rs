// SPDX-License-Identifier: GPL-3.0-or-later
//! Single-band elevation GeoTIFFs: the georeference from the GeoTIFF
//! tags, the GDAL NODATA value, the overview levels of a Cloud Optimized
//! GeoTIFF, and reading just the tiles that cover a window.
//!
//! The `tiff` crate parses the file structure (classic and BigTIFF, both
//! byte orders, the IFD chain and tags). Chunk decoding is done here from
//! the raw strip/tile bytes: none, Deflate (8 and 32946), LZW (5) and
//! PackBits (32773), with predictors 2 (horizontal) and 3 (floating
//! point), so that only the chunks a window needs are read and a stream
//! that ends with its end code after the last sample (LZW edge tiles)
//! decodes cleanly. Overviews are expected as GDAL and COG writers store
//! them: following IFDs flagged `NewSubfileType` reduced-image (bit 0),
//! same extent as the full image. Mask IFDs (bit 2) are skipped;
//! overviews in a `SubIFDs` tree are not read.
//!
//! The CRS is the EPSG code of `ProjectedCSTypeGeoKey` or
//! `GeographicTypeGeoKey`. A user-defined CRS (32767) gives `None`; the
//! caller then has to say which system the file is in.

use crate::raster::{GeoTransform, Raster};
use crate::source::{CachedReader, RangeSource, TiffSource};
use crate::{BBox, GeoError, Result};
use std::fs::File;
use std::io::{BufReader, Cursor, Read, SeekFrom};
use std::path::Path;
use tiff::decoder::{ChunkType, Decoder, Limits};
use tiff::tags::{ByteOrder, Tag};
use tiff::ColorType;

/// The most bytes one compressed chunk may claim.
const MAX_CHUNK_BYTES: u64 = 1 << 30;

/// GeoKey ids this reader looks at (GeoTIFF 1.1, section 6.2).
const GT_MODEL_TYPE: u16 = 1024;
const GT_RASTER_TYPE: u16 = 1025;
const GT_CITATION: u16 = 1026;
const GEOGRAPHIC_TYPE: u16 = 2048;
const PROJECTED_CS_TYPE: u16 = 3072;
const USER_DEFINED: u16 = 32767;

/// What the first IFD says about the whole file.
#[derive(Debug, Clone, PartialEq)]
pub struct GeoInfo {
    pub width: usize,
    pub height: usize,
    /// Pixel-is-area transform of the full-resolution image (a
    /// pixel-is-point file is shifted half a pixel so this holds).
    pub transform: GeoTransform,
    /// `ProjectedCSTypeGeoKey` or `GeographicTypeGeoKey`; `None` when the
    /// file has no GeoKeys or a user-defined CRS.
    pub epsg: Option<u32>,
    /// `GTModelTypeGeoKey` is geographic (lon/lat in degrees).
    pub geographic: bool,
    pub pixel_is_point: bool,
    /// `GDAL_NODATA`.
    pub nodata: Option<f64>,
    pub sample: SampleKind,
    /// `GTCitationGeoKey`, when present.
    pub citation: Option<String>,
}

impl GeoInfo {
    pub fn bbox(&self) -> BBox {
        self.transform.bbox(self.width, self.height)
    }

    /// The file's CRS from its EPSG code, or an error naming what is
    /// missing.
    pub fn crs(&self) -> Result<crate::crs::Crs> {
        match self.epsg {
            Some(e) => crate::crs::Crs::from_epsg(e),
            None => Err(GeoError::Unsupported("the GeoTIFF names no EPSG code; give its coordinate system".into())),
        }
    }
}

/// The sample type of the band.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleKind {
    U8,
    I8,
    U16,
    I16,
    U32,
    I32,
    F32,
    F64,
}

/// One resolution level: the full image or an overview.
#[derive(Debug, Clone, PartialEq)]
pub struct Level {
    /// Index of its IFD in the file.
    pub ifd: usize,
    pub width: usize,
    pub height: usize,
    pub transform: GeoTransform,
    pub tiled: bool,
    /// Tile size, or (width, rows per strip) for strips.
    pub chunk_w: usize,
    pub chunk_h: usize,
    /// TIFF `Compression` (1 none, 5 LZW, 8/32946 Deflate, 32773 PackBits).
    pub compression: u16,
    /// TIFF `Predictor` (1 none, 2 horizontal, 3 floating point).
    pub predictor: u16,
    pub big_endian: bool,
    offsets: Vec<u64>,
    counts: Vec<u64>,
}

impl Level {
    /// Pixel width and height in the file's units (meters or degrees).
    pub fn pixel_size(&self) -> (f64, f64) {
        self.transform.pixel_size()
    }

    pub fn bbox(&self) -> BBox {
        self.transform.bbox(self.width, self.height)
    }

    fn chunks_across(&self) -> usize {
        self.width.div_ceil(self.chunk_w)
    }

    /// The pixel window `(col0, row0, col1, row1)` (end-exclusive) that
    /// covers `bbox`, clamped to the image; `None` when they do not meet.
    pub fn pixel_window(&self, bbox: &BBox) -> Option<(usize, usize, usize, usize)> {
        let t = &self.transform;
        let corners = [
            t.world_to_pixel(bbox.min_x, bbox.min_y),
            t.world_to_pixel(bbox.max_x, bbox.min_y),
            t.world_to_pixel(bbox.min_x, bbox.max_y),
            t.world_to_pixel(bbox.max_x, bbox.max_y),
        ];
        let p = BBox::of_points(&corners)?;
        let c0 = p.min_x.floor().max(0.0) as usize;
        let r0 = p.min_y.floor().max(0.0) as usize;
        let c1 = (p.max_x.ceil().max(0.0) as usize).min(self.width);
        let r1 = (p.max_y.ceil().max(0.0) as usize).min(self.height);
        (c0 < c1 && r0 < r1).then_some((c0, r0, c1, r1))
    }
}

/// An open GeoTIFF.
pub struct GeoTiff<R: TiffSource> {
    dec: Decoder<R>,
    info: GeoInfo,
    levels: Vec<Level>,
}

impl<R: TiffSource> std::fmt::Debug for GeoTiff<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeoTiff").field("info", &self.info).field("levels", &self.levels.len()).finish()
    }
}

impl GeoTiff<BufReader<File>> {
    pub fn open_path(path: &Path) -> Result<Self> {
        let f = File::open(path).map_err(|e| GeoError::Io(std::io::Error::new(e.kind(), format!("{}: {e}", path.display()))))?;
        GeoTiff::open(BufReader::new(f))
    }
}

impl GeoTiff<Cursor<Vec<u8>>> {
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self> {
        GeoTiff::open(Cursor::new(bytes))
    }
}

impl<S: RangeSource> GeoTiff<CachedReader<S>> {
    /// A Cloud Optimized GeoTIFF read by ranges: the header now, tiles
    /// as windows ask for them.
    pub fn open_source(src: S) -> Result<Self> {
        GeoTiff::open(CachedReader::new(src))
    }
}

impl GeoTiff<CachedReader<crate::http::HttpSource>> {
    pub fn open_url(url: &str) -> Result<Self> {
        GeoTiff::open_source(crate::http::HttpSource::new(url))
    }
}

impl<R: TiffSource> GeoTiff<R> {
    /// Read the header and every IFD's tags (not the pixels).
    pub fn open(reader: R) -> Result<Self> {
        let mut limits = Limits::default();
        limits.ifd_value_size = 64 * 1024 * 1024;
        let mut dec = Decoder::new(reader)?.with_limits(limits);
        let mut levels = Vec::new();
        let mut info: Option<GeoInfo> = None;
        let mut ifd = 0usize;
        loop {
            let subfile = dec.find_tag_unsigned::<u32>(Tag::NewSubfileType)?.unwrap_or(0);
            let is_mask = subfile & 4 != 0;
            let is_reduced = subfile & 1 != 0;
            if ifd == 0 {
                let (i, l) = read_first(&mut dec)?;
                info = Some(i);
                levels.push(l);
            } else if !is_mask && is_reduced {
                let base = &levels[0];
                let inf = info.as_ref().expect("first IFD read");
                if let Some(l) = read_overview(&mut dec, ifd, base, inf)? {
                    levels.push(l);
                }
            }
            if !dec.more_images() {
                break;
            }
            dec.next_image()?;
            ifd += 1;
        }
        dec.seek_to_image(0)?;
        // Coarsest last, so choosing a level is a scan.
        levels.sort_by(|a, b| a.pixel_size().0.partial_cmp(&b.pixel_size().0).unwrap_or(std::cmp::Ordering::Equal));
        Ok(GeoTiff { dec, info: info.expect("first IFD read"), levels })
    }

    pub fn info(&self) -> &GeoInfo {
        &self.info
    }

    /// Resolution levels, finest first (index 0 is the full image).
    pub fn levels(&self) -> &[Level] {
        &self.levels
    }

    pub fn reader(&mut self) -> &mut R {
        self.dec.inner()
    }

    /// The coarsest level whose pixels are no larger than
    /// `max_pixel_size` (file units); the full image when none is, or
    /// when no size is given.
    pub fn choose_level(&self, max_pixel_size: Option<f64>) -> usize {
        let Some(max) = max_pixel_size else { return 0 };
        let mut best = 0;
        for (i, l) in self.levels.iter().enumerate() {
            let (px, py) = l.pixel_size();
            if px.max(py) <= max * (1.0 + 1e-9) {
                best = i;
            }
        }
        best
    }

    /// The pixels covering `bbox` (file coordinates) at the coarsest
    /// level that still resolves `max_pixel_size`, as a raster with its
    /// own transform. Only the tiles the window touches are read (and
    /// fetched, for a range source). An error when the box misses the
    /// image.
    pub fn read_window(&mut self, bbox: &BBox, max_pixel_size: Option<f64>) -> Result<Raster> {
        let li = self.choose_level(max_pixel_size);
        let (c0, r0, c1, r1) = self.levels[li]
            .pixel_window(bbox)
            .ok_or_else(|| GeoError::Invalid(format!("the box {bbox:?} is outside the raster {:?}", self.info.bbox())))?;
        self.read_pixels(li, c0, r0, c1, r1)
    }

    /// The whole full-resolution image.
    pub fn read_all(&mut self) -> Result<Raster> {
        let (w, h) = (self.levels[0].width, self.levels[0].height);
        self.read_pixels(0, 0, 0, w, h)
    }

    /// Pixels `col0..col1` × `row0..row1` of level `level`.
    pub fn read_pixels(&mut self, level: usize, col0: usize, row0: usize, col1: usize, row1: usize) -> Result<Raster> {
        let lvl = self.levels.get(level).ok_or_else(|| GeoError::Invalid(format!("no level {level}")))?.clone();
        if col0 >= col1 || row0 >= row1 || col1 > lvl.width || row1 > lvl.height {
            return Err(GeoError::Invalid(format!("pixel window {col0}..{col1} × {row0}..{row1} is not inside {}×{}", lvl.width, lvl.height)));
        }
        let (cw, ch) = (lvl.chunk_w, lvl.chunk_h);
        let across = lvl.chunks_across();
        let (cx0, cx1) = (col0 / cw, (col1 - 1) / cw);
        let (cy0, cy1) = (row0 / ch, (row1 - 1) / ch);
        let mut ranges = Vec::new();
        for cy in cy0..=cy1 {
            for cx in cx0..=cx1 {
                let idx = cy * across + cx;
                match (lvl.offsets.get(idx), lvl.counts.get(idx)) {
                    (Some(&o), Some(&n)) => ranges.push((o, n)),
                    _ => return Err(GeoError::Tiff(format!("chunk {idx} has no offset (the file has {} chunks)", lvl.offsets.len()))),
                }
            }
        }
        let reader = self.dec.inner();
        reader.prefetch(&ranges)?;
        let mut out = Raster::new(col1 - col0, row1 - row0, lvl.transform.window(col0, row0), self.info.epsg);
        out.nodata = self.info.nodata;
        let (kind, nodata) = (self.info.sample, self.info.nodata);
        let mut k = 0;
        for cy in cy0..=cy1 {
            for cx in cx0..=cx1 {
                let (off, cnt) = ranges[k];
                k += 1;
                // Tiles are padded to full size; the last strip is short.
                let (w, h) = if lvl.tiled { (cw, ch) } else { (cw, ch.min(lvl.height - cy * ch)) };
                if cnt > MAX_CHUNK_BYTES {
                    return Err(GeoError::Tiff(format!("chunk of {cnt} bytes at {off} is too big")));
                }
                let mut raw = vec![0u8; cnt as usize];
                reader.seek(SeekFrom::Start(off))?;
                reader.read_exact(&mut raw).map_err(|e| GeoError::Io(std::io::Error::new(e.kind(), format!("chunk at {off} ({cnt} bytes): {e}"))))?;
                let vals = decode_chunk(&raw, &lvl, w, h, kind, nodata)?;
                let (px0, py0) = (cx * cw, cy * ch);
                let r_lo = row0.max(py0);
                let r_hi = row1.min(py0 + h);
                let c_lo = col0.max(px0);
                let c_hi = col1.min(px0 + w);
                for r in r_lo..r_hi {
                    let src = (r - py0) * w + (c_lo - px0);
                    let dst = (r - row0) * out.width + (c_lo - col0);
                    out.data[dst..dst + (c_hi - c_lo)].copy_from_slice(&vals[src..src + (c_hi - c_lo)]);
                }
            }
        }
        Ok(out)
    }
}

/// The first IFD: georeference, CRS, NODATA, sample type and layout.
fn read_first<R: TiffSource>(dec: &mut Decoder<R>) -> Result<(GeoInfo, Level)> {
    let (w, h) = dec.dimensions()?;
    let (width, height) = (w as usize, h as usize);
    let sample = sample_kind(dec)?;
    let keys = geo_keys(dec)?;
    let geographic = keys.iter().any(|&(k, v)| k == GT_MODEL_TYPE && v == 2);
    let pixel_is_point = keys.iter().any(|&(k, v)| k == GT_RASTER_TYPE && v == 2);
    let epsg = keys
        .iter()
        .find(|&&(k, v)| k == PROJECTED_CS_TYPE && v != USER_DEFINED && v != 0)
        .or_else(|| keys.iter().find(|&&(k, v)| k == GEOGRAPHIC_TYPE && v != USER_DEFINED && v != 0))
        .map(|&(_, v)| v as u32);
    let citation = geo_ascii(dec, &keys, GT_CITATION)?;
    let nodata = match dec.find_tag(Tag::GdalNodata)? {
        Some(v) => {
            let s = v.into_string()?;
            let s = s.trim_matches(char::from(0)).trim();
            Some(s.parse::<f64>().map_err(|_| GeoError::Tiff(format!("GDAL_NODATA {s:?} is not a number")))?)
        }
        None => None,
    };
    let mut transform = georef(dec)?.ok_or_else(|| GeoError::Unsupported("no georeference (ModelTiepoint+ModelPixelScale or ModelTransformation)".into()))?;
    if pixel_is_point {
        // The tiepoint names a pixel center; move the origin to its corner.
        let (x, y) = transform.pixel_to_world(-0.5, -0.5);
        transform.x0 = x;
        transform.y0 = y;
    }
    let info = GeoInfo { width, height, transform, epsg, geographic, pixel_is_point, nodata, sample, citation };
    let level = chunk_layout(dec, 0, width, height, transform)?;
    Ok((info, level))
}

/// An overview IFD: its own georeference when it has one, else the full
/// image's extent at its size. `None` for one that is not a single band
/// of the same kind.
fn read_overview<R: TiffSource>(dec: &mut Decoder<R>, ifd: usize, base: &Level, info: &GeoInfo) -> Result<Option<Level>> {
    let (w, h) = dec.dimensions()?;
    let (width, height) = (w as usize, h as usize);
    if width == 0 || height == 0 || sample_kind(dec).ok() != Some(info.sample) {
        return Ok(None);
    }
    let transform = match georef(dec)? {
        Some(t) => t,
        None => base.transform.scaled(base.width as f64 / width as f64, base.height as f64 / height as f64),
    };
    Ok(Some(chunk_layout(dec, ifd, width, height, transform)?))
}

fn sample_kind<R: TiffSource>(dec: &mut Decoder<R>) -> Result<SampleKind> {
    let bits = match dec.colortype()? {
        ColorType::Gray(b) => b,
        other => return Err(GeoError::Unsupported(format!("{other:?} pixels; a single elevation band is expected"))),
    };
    // SampleFormat: 1 unsigned, 2 signed, 3 float (default 1).
    let fmt = dec.find_tag_unsigned::<u16>(Tag::SampleFormat)?.unwrap_or(1);
    Ok(match (fmt, bits) {
        (1, 8) => SampleKind::U8,
        (2, 8) => SampleKind::I8,
        (1, 16) => SampleKind::U16,
        (2, 16) => SampleKind::I16,
        (1, 32) => SampleKind::U32,
        (2, 32) => SampleKind::I32,
        (3, 32) => SampleKind::F32,
        (3, 64) => SampleKind::F64,
        _ => return Err(GeoError::Unsupported(format!("sample format {fmt} with {bits} bits"))),
    })
}

/// The current IFD's chunk layout and coding as a [`Level`].
fn chunk_layout<R: TiffSource>(dec: &mut Decoder<R>, ifd: usize, width: usize, height: usize, transform: GeoTransform) -> Result<Level> {
    let tiled = matches!(dec.get_chunk_type(), ChunkType::Tile);
    let (cw, ch) = dec.chunk_dimensions();
    // Strips of an image shorter than RowsPerStrip hold the image's height.
    let (cw, ch) = if tiled { ((cw as usize).max(1), (ch as usize).max(1)) } else { (width.max(1), (ch as usize).max(1).min(height.max(1))) };
    let (ot, ct) = if tiled { (Tag::TileOffsets, Tag::TileByteCounts) } else { (Tag::StripOffsets, Tag::StripByteCounts) };
    let offsets = dec.find_tag_unsigned_vec::<u64>(ot)?.unwrap_or_default();
    let counts = dec.find_tag_unsigned_vec::<u64>(ct)?.unwrap_or_default();
    let compression = dec.find_tag_unsigned::<u16>(Tag::Compression)?.unwrap_or(1);
    let predictor = dec.find_tag_unsigned::<u16>(Tag::Predictor)?.unwrap_or(1);
    if dec.find_tag_unsigned::<u16>(Tag::PlanarConfiguration)?.unwrap_or(1) != 1 {
        return Err(GeoError::Unsupported("planar (separate-plane) layout".into()));
    }
    match compression {
        1 | 5 | 8 | 32946 | 32773 => {}
        c => return Err(GeoError::Unsupported(format!("compression {c} ({})", compression_name(c)))),
    }
    let big_endian = matches!(dec.byte_order(), ByteOrder::BigEndian);
    Ok(Level { ifd, width, height, transform, tiled, chunk_w: cw, chunk_h: ch, compression, predictor, big_endian, offsets, counts })
}

fn compression_name(c: u16) -> &'static str {
    match c {
        2..=4 => "CCITT fax",
        6 | 7 => "JPEG",
        34712 => "JPEG 2000",
        50000 => "ZSTD",
        50001 => "WebP",
        50002 => "LERC",
        34925 => "LZMA",
        _ => "unknown",
    }
}

/// One strip or tile: decompress, undo the predictor and convert
/// `cols` × `rows` samples to f64 with NODATA as NaN.
fn decode_chunk(raw: &[u8], lvl: &Level, cols: usize, rows: usize, kind: SampleKind, nodata: Option<f64>) -> Result<Vec<f64>> {
    let bps = kind.bytes();
    let expected = cols * rows * bps;
    let mut bytes = match lvl.compression {
        1 => raw.to_vec(),
        8 | 32946 => {
            let mut out = Vec::with_capacity(expected);
            flate2::read::ZlibDecoder::new(raw).take(expected as u64).read_to_end(&mut out).map_err(|e| GeoError::Tiff(format!("Deflate chunk: {e}")))?;
            out
        }
        5 => {
            let mut out = Vec::with_capacity(expected);
            let mut dec = weezl::decode::Decoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8);
            let mut pos = 0;
            while out.len() < expected {
                let before = out.len();
                let r = dec.into_vec(&mut out).decode(&raw[pos..]);
                pos += r.consumed_in;
                match r.status {
                    Ok(weezl::LzwStatus::Done) => break,
                    Ok(_) if out.len() > before || r.consumed_in > 0 => {}
                    Ok(_) => break,
                    Err(e) => return Err(GeoError::Tiff(format!("LZW chunk: {e}"))),
                }
            }
            out
        }
        32773 => unpack_bits(raw, expected),
        c => return Err(GeoError::Unsupported(format!("compression {c}"))),
    };
    if bytes.len() < expected {
        return Err(GeoError::Tiff(format!("chunk holds {} bytes, {expected} expected ({cols}×{rows}×{bps})", bytes.len())));
    }
    bytes.truncate(expected);
    let row_bytes = cols * bps;
    let mut vals = Vec::with_capacity(cols * rows);
    let big_endian = match lvl.predictor {
        3 => true,
        _ => lvl.big_endian,
    };
    for row in bytes.chunks_mut(row_bytes) {
        match lvl.predictor {
            2 => unpredict_horizontal(row, bps, lvl.big_endian),
            3 => unpredict_float(row, bps),
            _ => {}
        }
        for s in row.chunks(bps) {
            vals.push(sample_value(s, kind, big_endian));
        }
    }
    if let Some(nd) = nodata {
        if nd.is_nan() {
            // NaN samples already read as NaN.
        } else if kind == SampleKind::F32 {
            // GDAL writes Float32's NODATA with f64 digits; compare at f32.
            let nd32 = nd as f32;
            for v in &mut vals {
                if *v as f32 == nd32 {
                    *v = f64::NAN;
                }
            }
        } else {
            for v in &mut vals {
                if *v == nd {
                    *v = f64::NAN;
                }
            }
        }
    }
    Ok(vals)
}

impl SampleKind {
    pub fn bytes(self) -> usize {
        match self {
            SampleKind::U8 | SampleKind::I8 => 1,
            SampleKind::U16 | SampleKind::I16 => 2,
            SampleKind::U32 | SampleKind::I32 | SampleKind::F32 => 4,
            SampleKind::F64 => 8,
        }
    }
}

fn sample_value(b: &[u8], kind: SampleKind, be: bool) -> f64 {
    macro_rules! num {
        ($t:ty) => {{
            let a: [u8; std::mem::size_of::<$t>()] = b.try_into().expect("sample width");
            (if be { <$t>::from_be_bytes(a) } else { <$t>::from_le_bytes(a) }) as f64
        }};
    }
    match kind {
        SampleKind::U8 => b[0] as f64,
        SampleKind::I8 => b[0] as i8 as f64,
        SampleKind::U16 => num!(u16),
        SampleKind::I16 => num!(i16),
        SampleKind::U32 => num!(u32),
        SampleKind::I32 => num!(i32),
        SampleKind::F32 => num!(f32),
        SampleKind::F64 => num!(f64),
    }
}

/// Predictor 2: each sample is stored as the difference from the one to
/// its left, wrapping in the sample's width.
fn unpredict_horizontal(row: &mut [u8], bps: usize, be: bool) {
    macro_rules! acc {
        ($t:ty) => {{
            let n = row.len() / bps;
            let mut prev: $t = 0;
            for i in 0..n {
                let a: [u8; std::mem::size_of::<$t>()] = row[i * bps..(i + 1) * bps].try_into().unwrap();
                let v = if be { <$t>::from_be_bytes(a) } else { <$t>::from_le_bytes(a) };
                let s = prev.wrapping_add(v);
                row[i * bps..(i + 1) * bps].copy_from_slice(&if be { s.to_be_bytes() } else { s.to_le_bytes() });
                prev = s;
            }
        }};
    }
    match bps {
        1 => acc!(u8),
        2 => acc!(u16),
        4 => acc!(u32),
        8 => acc!(u64),
        _ => {}
    }
}

/// Predictor 3 (libtiff's floating point predictor): the row's bytes are
/// differenced, and shuffled into planes with the most significant byte
/// of every sample first. Undo both; the result is big-endian samples.
fn unpredict_float(row: &mut [u8], bps: usize) {
    for i in 1..row.len() {
        row[i] = row[i].wrapping_add(row[i - 1]);
    }
    let n = row.len() / bps;
    let planes = row.to_vec();
    for i in 0..n {
        for p in 0..bps {
            row[i * bps + p] = planes[p * n + i];
        }
    }
}

/// Apple PackBits: a count byte `n` then `n + 1` literal bytes (0..=127),
/// or `257 - n` copies of the next byte (129..=255); 128 is a no-op.
fn unpack_bits(raw: &[u8], expected: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(expected);
    let mut i = 0;
    while i < raw.len() && out.len() < expected {
        let n = raw[i] as i8;
        i += 1;
        if n >= 0 {
            let len = n as usize + 1;
            let end = (i + len).min(raw.len());
            out.extend_from_slice(&raw[i..end]);
            i = end;
        } else if n != -128 && i < raw.len() {
            let b = raw[i];
            i += 1;
            out.extend(std::iter::repeat_n(b, (1 - n as isize) as usize));
        }
    }
    out
}

/// `(key id, short value)` pairs of the GeoKey directory. Keys stored in
/// the double or ASCII params tags keep their offset as the value.
fn geo_keys<R: TiffSource>(dec: &mut Decoder<R>) -> Result<Vec<(u16, u16)>> {
    let Some(v) = dec.find_tag(Tag::GeoKeyDirectoryTag)? else { return Ok(Vec::new()) };
    let d = v.into_u16_vec()?;
    if d.len() < 4 {
        return Ok(Vec::new());
    }
    let n = d[3] as usize;
    let mut keys = Vec::with_capacity(n);
    for i in 0..n {
        let at = 4 + 4 * i;
        if at + 3 >= d.len() {
            break;
        }
        // (id, TIFFTagLocation, count, value): with location 0 the value
        // is the SHORT itself; otherwise it is an offset into that tag
        // (GeoAsciiParams/GeoDoubleParams), kept as is for `geo_ascii`.
        keys.push((d[at], d[at + 3]));
    }
    Ok(keys)
}

/// A GeoKey stored as text in `GeoAsciiParams`.
fn geo_ascii<R: TiffSource>(dec: &mut Decoder<R>, keys: &[(u16, u16)], key: u16) -> Result<Option<String>> {
    let Some(v) = dec.find_tag(Tag::GeoKeyDirectoryTag)? else { return Ok(None) };
    let d = v.into_u16_vec()?;
    let n = d.get(3).copied().unwrap_or(0) as usize;
    // 34737 is GeoAsciiParamsTag.
    let Some(i) = (0..n).find(|&i| d.get(4 + 4 * i) == Some(&key) && d.get(5 + 4 * i) == Some(&34737)) else {
        return Ok(None);
    };
    let _ = keys;
    let (count, off) = (d[6 + 4 * i] as usize, d[7 + 4 * i] as usize);
    let Some(a) = dec.find_tag(Tag::GeoAsciiParamsTag)? else { return Ok(None) };
    let s = a.into_string()?;
    let b = s.as_bytes();
    if off >= b.len() {
        return Ok(None);
    }
    let end = (off + count).min(b.len());
    let t = String::from_utf8_lossy(&b[off..end]).trim_end_matches(['|', '\0']).trim().to_string();
    Ok((!t.is_empty()).then_some(t))
}

/// The pixel-is-area affine from `ModelTransformation`, or from the first
/// `ModelTiepoint` with `ModelPixelScale`.
fn georef<R: TiffSource>(dec: &mut Decoder<R>) -> Result<Option<GeoTransform>> {
    if let Some(v) = dec.find_tag(Tag::ModelTransformationTag)? {
        let m = v.into_f64_vec()?;
        if m.len() >= 16 {
            return Ok(Some(GeoTransform { x0: m[3], y0: m[7], dx: m[0], rx: m[1], ry: m[4], dy: m[5] }));
        }
        return Err(GeoError::Tiff(format!("ModelTransformation has {} values, 16 expected", m.len())));
    }
    let (Some(tp), Some(sc)) = (dec.find_tag(Tag::ModelTiepointTag)?, dec.find_tag(Tag::ModelPixelScaleTag)?) else {
        return Ok(None);
    };
    let (tp, sc) = (tp.into_f64_vec()?, sc.into_f64_vec()?);
    if tp.len() < 6 || sc.len() < 2 {
        return Err(GeoError::Tiff("ModelTiepoint needs 6 values and ModelPixelScale 3".into()));
    }
    let (i, j, x, y) = (tp[0], tp[1], tp[3], tp[4]);
    let (sx, sy) = (sc[0], sc[1]);
    if sx == 0.0 || sy == 0.0 {
        return Err(GeoError::Tiff("ModelPixelScale is zero".into()));
    }
    Ok(Some(GeoTransform { x0: x - i * sx, y0: y + j * sy, dx: sx, dy: -sy, rx: 0.0, ry: 0.0 }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemorySource;
    use crate::test_tiff::*;

    fn ramp(w: usize, h: usize) -> Vec<f64> {
        (0..w * h).map(|i| (i % w) as f64 * 1.5 + (i / w) as f64 * 100.0).collect()
    }

    fn check_ramp(r: &Raster, w: usize, h: usize, tol: f64) {
        assert_eq!((r.width, r.height), (w, h));
        for row in 0..h {
            for col in 0..w {
                let want = col as f64 * 1.5 + row as f64 * 100.0;
                let got = r.get(col, row).unwrap_or(f64::NAN);
                assert!((got - want).abs() <= tol, "({col},{row}) got {got} want {want}");
            }
        }
    }

    fn basic(sample: Sample) -> Spec {
        Spec { width: 7, height: 5, data: ramp(7, 5), sample, ..Spec::default() }
    }

    #[test]
    fn strips_every_sample_type_and_georef() {
        for (sample, tol) in [(Sample::F32, 1e-5), (Sample::F64, 0.0), (Sample::I16, 0.5), (Sample::U16, 0.5), (Sample::I32, 0.5)] {
            let spec = basic(sample);
            let mut t = GeoTiff::from_bytes(spec.build()).unwrap();
            let info = t.info().clone();
            assert_eq!((info.width, info.height), (7, 5));
            assert_eq!(info.epsg, Some(2955));
            assert!(!info.geographic && !info.pixel_is_point);
            assert_eq!(info.citation.as_deref(), Some("Civil-OCS test"));
            assert_eq!(info.transform, GeoTransform::north_up(500000.0, 5900000.0, 10.0, 10.0));
            assert_eq!(info.bbox(), BBox::new(500000.0, 5900000.0 - 50.0, 500070.0, 5900000.0));
            assert_eq!(t.levels().len(), 1);
            assert!(!t.levels()[0].tiled);
            let r = t.read_all().unwrap();
            check_ramp(&r, 7, 5, tol);
            assert_eq!(r.epsg, Some(2955));
        }
    }

    #[test]
    fn tiles_compressions_and_predictors() {
        let w = 37;
        let h = 23;
        let cases = [
            (Compression::None, 1, Sample::F32),
            (Compression::Deflate, 1, Sample::F32),
            (Compression::Deflate, 2, Sample::I16),
            (Compression::Deflate, 2, Sample::U16),
            (Compression::Deflate, 3, Sample::F32),
            (Compression::Deflate, 3, Sample::F64),
            (Compression::Lzw, 1, Sample::F32),
            (Compression::Lzw, 2, Sample::I16),
            (Compression::Lzw, 3, Sample::F32),
        ];
        for (comp, pred, sample) in cases {
            for tile in [None, Some((16, 16))] {
                let spec = Spec { width: w, height: h, data: ramp(w, h), sample, compression: comp, predictor: pred, tile, rows_per_strip: 5, ..Spec::default() };
                let mut t = GeoTiff::from_bytes(spec.build()).unwrap_or_else(|e| panic!("{comp:?} pred {pred} {sample:?} tile {tile:?}: {e}"));
                assert_eq!(t.levels()[0].tiled, tile.is_some());
                let r = t.read_all().unwrap_or_else(|e| panic!("{comp:?} pred {pred} {sample:?} tile {tile:?}: {e}"));
                let tol = if sample == Sample::F32 { 1e-4 } else { 0.5 };
                check_ramp(&r, w, h, tol);
            }
        }
    }

    #[test]
    fn u8_i8_packbits_and_big_endian() {
        // Byte samples (a small ramp), PackBits, and an "MM" file with each predictor.
        let small: Vec<f64> = (0..35).map(|i| (i % 7) as f64 + (i / 7) as f64 * 10.0).collect();
        let check = |r: &Raster| {
            for (i, v) in small.iter().enumerate() {
                assert_eq!(r.get(i % 7, i / 7), Some(*v), "pixel {i}");
            }
        };
        let spec = Spec { width: 7, height: 5, data: small.clone(), sample: Sample::U8, compression: Compression::PackBits, ..Spec::default() };
        check(&GeoTiff::from_bytes(spec.build()).unwrap().read_all().unwrap());
        let spec = Spec { width: 7, height: 5, data: small.clone(), sample: Sample::U8, predictor: 2, compression: Compression::Deflate, tile: Some((4, 4)), ..Spec::default() };
        check(&GeoTiff::from_bytes(spec.build()).unwrap().read_all().unwrap());
        for (sample, pred, comp) in [(Sample::I16, 1, Compression::None), (Sample::I16, 2, Compression::Lzw), (Sample::F32, 3, Compression::Deflate), (Sample::F64, 1, Compression::PackBits), (Sample::I32, 2, Compression::Deflate)] {
            let spec = Spec { width: 7, height: 5, data: small.clone(), sample, predictor: pred, compression: comp, big_endian: true, tile: Some((4, 4)), ..Spec::default() };
            let mut t = GeoTiff::from_bytes(spec.build()).unwrap_or_else(|e| panic!("{sample:?} {pred} {comp:?}: {e}"));
            assert!(t.levels()[0].big_endian);
            assert_eq!(t.info().epsg, Some(2955));
            check(&t.read_all().unwrap_or_else(|e| panic!("{sample:?} {pred} {comp:?}: {e}")));
        }
    }

    #[test]
    fn unsupported_compression_is_named() {
        let spec = Spec { compression: Compression::Raw(7), ..basic(Sample::F32) };
        let e = GeoTiff::from_bytes(spec.build()).unwrap_err();
        assert!(e.to_string().contains("compression 7 (JPEG)"), "{e}");
    }

    #[test]
    fn nodata_becomes_nan() {
        let mut spec = basic(Sample::F32);
        spec.data[3] = -9999.0;
        spec.nodata = Some("-9999".into());
        let r = GeoTiff::from_bytes(spec.build()).unwrap().read_all().unwrap();
        assert_eq!(r.get(3, 0), None);
        assert_eq!(r.nodata, Some(-9999.0));
        assert_eq!(r.valid_count(), 34);
        // GDAL's Float32 lowest-value NODATA, written with f64 digits.
        let mut spec = basic(Sample::F32);
        spec.data[0] = -3.4028234663852886e+38;
        spec.nodata = Some("-3.4028234663852886e+38".into());
        let r = GeoTiff::from_bytes(spec.build()).unwrap().read_all().unwrap();
        assert_eq!(r.get(0, 0), None);
        assert_eq!(r.get(1, 0), Some(1.5));
        // Int16 NODATA.
        let mut spec = basic(Sample::I16);
        spec.data[8] = -32768.0;
        spec.nodata = Some("-32768".into());
        let r = GeoTiff::from_bytes(spec.build()).unwrap().read_all().unwrap();
        assert_eq!(r.get(1, 1), None);
        // "nan" NODATA.
        let mut spec = basic(Sample::F32);
        spec.data[8] = f64::NAN;
        spec.nodata = Some("nan".into());
        let r = GeoTiff::from_bytes(spec.build()).unwrap().read_all().unwrap();
        assert_eq!(r.get(1, 1), None);
        assert!(r.nodata.unwrap().is_nan());
    }

    #[test]
    fn pixel_is_point_and_geographic_and_model_transformation() {
        let mut spec = basic(Sample::F32);
        spec.pixel_is_point = true;
        spec.geographic = true;
        spec.epsg = 4326;
        spec.origin = (-114.0, 54.0);
        spec.pixel = (0.001, 0.0005);
        let t = GeoTiff::from_bytes(spec.build()).unwrap();
        let i = t.info();
        assert!(i.geographic && i.pixel_is_point);
        assert_eq!(i.epsg, Some(4326));
        // The tiepoint is the first pixel's center: the corner is half a pixel out.
        assert!((i.transform.x0 - (-114.0005)).abs() < 1e-12);
        assert!((i.transform.y0 - 54.00025).abs() < 1e-12);
        assert_eq!(i.transform.pixel_size(), (0.001, 0.0005));

        let mut spec = basic(Sample::F32);
        spec.model_transformation = true;
        let t = GeoTiff::from_bytes(spec.build()).unwrap();
        assert_eq!(t.info().transform, GeoTransform::north_up(500000.0, 5900000.0, 10.0, 10.0));
    }

    #[test]
    fn user_defined_crs_and_no_georef() {
        let mut spec = basic(Sample::F32);
        spec.epsg = 32767;
        let t = GeoTiff::from_bytes(spec.build()).unwrap();
        assert_eq!(t.info().epsg, None);
        assert!(t.info().crs().unwrap_err().to_string().contains("no EPSG code"));
        let mut spec = basic(Sample::F32);
        spec.no_georef = true;
        let e = GeoTiff::from_bytes(spec.build()).unwrap_err();
        assert!(e.to_string().contains("no georeference"), "{e}");
        assert!(GeoTiff::from_bytes(vec![1, 2, 3]).is_err());
    }

    #[test]
    fn rgb_is_refused() {
        let mut spec = basic(Sample::U8);
        spec.samples_per_pixel = 3;
        let e = GeoTiff::from_bytes(spec.build()).unwrap_err();
        assert!(e.to_string().contains("single elevation band"), "{e}");
    }

    #[test]
    fn window_reads_only_the_tiles_it_needs() {
        let (w, h) = (100, 80);
        let spec = Spec { width: w, height: h, data: ramp(w, h), sample: Sample::F32, tile: Some((16, 16)), compression: Compression::Deflate, ..Spec::default() };
        let bytes = spec.build();
        let total = bytes.len();
        // 1 KiB blocks, so a 14 KB file is not fetched whole with the header.
        let mut t = GeoTiff::open(CachedReader::with_block_size(MemorySource::new(bytes), 1024)).unwrap();
        let header_requests = t.reader().source().requests.len();
        assert!(header_requests >= 1);
        // Pixels 20..30 × 17..19: tiles (1,1) only.
        let b = BBox::new(500000.0 + 205.0, 5900000.0 - 185.0, 500000.0 + 295.0, 5900000.0 - 175.0);
        let r = t.read_window(&b, None).unwrap();
        assert_eq!((r.width, r.height), (10, 2));
        assert_eq!(r.transform, GeoTransform::north_up(500200.0, 5900000.0 - 170.0, 10.0, 10.0));
        for row in 0..2 {
            for col in 0..10 {
                let want = (col + 20) as f64 * 1.5 + (row + 17) as f64 * 100.0;
                assert!((r.get(col, row).unwrap() - want).abs() < 1e-4);
            }
        }
        let fetched = t.reader().source().bytes_fetched();
        assert!(fetched < total / 2, "fetched {fetched} of {total}");
        // A window across a tile seam.
        let b = BBox::new(500000.0 + 150.0, 5900000.0 - 170.0, 500000.0 + 170.0, 5900000.0 - 150.0);
        let r = t.read_window(&b, None).unwrap();
        assert_eq!((r.width, r.height), (2, 2));
        assert!((r.get(0, 0).unwrap() - (15.0 * 1.5 + 1500.0)).abs() < 1e-4);
        assert!((r.get(1, 1).unwrap() - (16.0 * 1.5 + 1600.0)).abs() < 1e-4);
        // Clamped at the edge; outside is an error.
        let r = t.read_window(&BBox::new(500990.0, 5899210.0, 501500.0, 5898000.0), None).unwrap();
        assert_eq!((r.width, r.height), (1, 1));
        assert!((r.get(0, 0).unwrap() - (99.0 * 1.5 + 7900.0)).abs() < 1e-3);
        assert!(t.read_window(&BBox::new(600000.0, 5899210.0, 601500.0, 5898000.0), None).is_err());
    }

    #[test]
    fn overviews_and_level_choice() {
        let (w, h) = (64, 48);
        let spec = Spec { width: w, height: h, data: ramp(w, h), sample: Sample::F32, tile: Some((16, 16)), overviews: vec![2, 4], ..Spec::default() };
        let mut t = GeoTiff::from_bytes(spec.build()).unwrap();
        assert_eq!(t.levels().len(), 3);
        assert_eq!(t.levels()[1].pixel_size(), (20.0, 20.0));
        assert_eq!(t.levels()[2].pixel_size(), (40.0, 40.0));
        assert_eq!(t.levels()[2].bbox(), t.info().bbox());
        assert_eq!(t.choose_level(None), 0);
        assert_eq!(t.choose_level(Some(5.0)), 0);
        assert_eq!(t.choose_level(Some(20.0)), 1);
        assert_eq!(t.choose_level(Some(39.0)), 1);
        assert_eq!(t.choose_level(Some(100.0)), 2);
        let full = t.info().bbox();
        let r = t.read_window(&full, Some(25.0)).unwrap();
        assert_eq!((r.width, r.height), (32, 24));
        assert_eq!(r.transform.pixel_size(), (20.0, 20.0));
        // The overview holds the mean of each 2×2 block of the ramp.
        let want = (0.0 + 1.5 + 100.0 + 101.5) / 4.0;
        assert!((r.get(0, 0).unwrap() - want).abs() < 1e-4);
        let r = t.read_window(&full, Some(40.0)).unwrap();
        assert_eq!((r.width, r.height), (16, 12));
    }

    #[test]
    fn big_tiff_reads() {
        let spec = Spec { bigtiff: true, ..basic(Sample::F32) };
        let mut t = GeoTiff::from_bytes(spec.build()).unwrap();
        check_ramp(&t.read_all().unwrap(), 7, 5, 1e-5);
    }

    #[test]
    fn open_path_works_and_names_missing_files() {
        let dir = std::env::temp_dir().join(format!("civil_geo_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("ramp.tif");
        std::fs::write(&p, basic(Sample::I16).build()).unwrap();
        let mut t = GeoTiff::open_path(&p).unwrap();
        check_ramp(&t.read_all().unwrap(), 7, 5, 0.5);
        let e = GeoTiff::open_path(&dir.join("missing.tif")).unwrap_err();
        assert!(e.to_string().contains("missing.tif"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
