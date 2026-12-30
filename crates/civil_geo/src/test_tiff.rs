// SPDX-License-Identifier: GPL-3.0-or-later
//! A tiny GeoTIFF writer for tests: strips or tiles, Deflate/LZW/
//! PackBits, predictors 2 and 3, either byte order, GeoKeys, GDAL_NODATA,
//! overviews, BigTIFF. Written from the TIFF 6 / BigTIFF / GeoTIFF 1.1
//! specs and libtiff's predictor description, independently of the
//! reader, so the tests check the two against each other.

use std::io::Write;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sample {
    U8,
    U16,
    I16,
    I32,
    F32,
    F64,
}

impl Sample {
    fn bytes(self) -> usize {
        match self {
            Sample::U8 => 1,
            Sample::U16 | Sample::I16 => 2,
            Sample::I32 | Sample::F32 => 4,
            Sample::F64 => 8,
        }
    }

    /// TIFF SampleFormat: 1 unsigned, 2 signed, 3 float.
    fn format(self) -> u16 {
        match self {
            Sample::U8 | Sample::U16 => 1,
            Sample::I16 | Sample::I32 => 2,
            Sample::F32 | Sample::F64 => 3,
        }
    }

    fn encode(self, v: f64, be: bool, out: &mut Vec<u8>) {
        macro_rules! put {
            ($x:expr) => {{
                let x = $x;
                if be {
                    out.extend_from_slice(&x.to_be_bytes())
                } else {
                    out.extend_from_slice(&x.to_le_bytes())
                }
            }};
        }
        match self {
            Sample::U8 => out.push(v as u8),
            Sample::U16 => put!(v as u16),
            Sample::I16 => put!(v as i16),
            Sample::I32 => put!(v as i32),
            Sample::F32 => put!(v as f32),
            Sample::F64 => put!(v),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    None,
    Deflate,
    Lzw,
    PackBits,
    /// Any code, with the data left uncompressed (to test refusal).
    Raw(u16),
}

impl Compression {
    fn code(self) -> u16 {
        match self {
            Compression::None => 1,
            Compression::Lzw => 5,
            Compression::Deflate => 8,
            Compression::PackBits => 32773,
            Compression::Raw(c) => c,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Spec {
    pub width: usize,
    pub height: usize,
    /// Row-major, row 0 north.
    pub data: Vec<f64>,
    pub sample: Sample,
    pub samples_per_pixel: usize,
    pub compression: Compression,
    /// 1 none, 2 horizontal differencing, 3 floating point.
    pub predictor: u16,
    pub tile: Option<(usize, usize)>,
    pub rows_per_strip: usize,
    pub nodata: Option<String>,
    pub epsg: u16,
    pub geographic: bool,
    pub pixel_is_point: bool,
    /// Top-left corner (or first pixel center when `pixel_is_point`).
    pub origin: (f64, f64),
    pub pixel: (f64, f64),
    /// Georeference with ModelTransformation instead of tiepoint + scale.
    pub model_transformation: bool,
    pub no_georef: bool,
    /// Overview reduction factors, e.g. `[2, 4]`.
    pub overviews: Vec<usize>,
    pub bigtiff: bool,
    /// "MM" byte order.
    pub big_endian: bool,
}

impl Default for Spec {
    fn default() -> Self {
        Spec {
            width: 4,
            height: 3,
            data: vec![0.0; 12],
            sample: Sample::F32,
            samples_per_pixel: 1,
            compression: Compression::None,
            predictor: 1,
            tile: None,
            rows_per_strip: 3,
            nodata: None,
            epsg: 2955,
            geographic: false,
            pixel_is_point: false,
            origin: (500000.0, 5900000.0),
            pixel: (10.0, 10.0),
            model_transformation: false,
            no_georef: false,
            overviews: Vec::new(),
            bigtiff: false,
            big_endian: false,
        }
    }
}

const SHORT: u16 = 3;
const LONG: u16 = 4;
const ASCII: u16 = 2;
const DOUBLE: u16 = 12;
const LONG8: u16 = 16;

struct Entry {
    tag: u16,
    typ: u16,
    count: u64,
    bytes: Vec<u8>,
}

/// Byte-order aware integer/double packing.
#[derive(Clone, Copy)]
struct Order(bool);

impl Order {
    fn u16(self, v: u16) -> Vec<u8> {
        if self.0 { v.to_be_bytes().to_vec() } else { v.to_le_bytes().to_vec() }
    }
    fn u32(self, v: u32) -> Vec<u8> {
        if self.0 { v.to_be_bytes().to_vec() } else { v.to_le_bytes().to_vec() }
    }
    fn u64(self, v: u64) -> Vec<u8> {
        if self.0 { v.to_be_bytes().to_vec() } else { v.to_le_bytes().to_vec() }
    }
    fn f64(self, v: f64) -> Vec<u8> {
        if self.0 { v.to_be_bytes().to_vec() } else { v.to_le_bytes().to_vec() }
    }
    fn shorts(self, v: &[u16]) -> Vec<u8> {
        v.iter().flat_map(|&x| self.u16(x)).collect()
    }
    fn doubles(self, v: &[f64]) -> Vec<u8> {
        v.iter().flat_map(|&x| self.f64(x)).collect()
    }
}

impl Spec {
    pub fn build(&self) -> Vec<u8> {
        let o = Order(self.big_endian);
        let mut out = Vec::new();
        out.extend_from_slice(if self.big_endian { b"MM" } else { b"II" });
        if self.bigtiff {
            out.extend(o.u16(43));
            out.extend(o.u16(8));
            out.extend(o.u16(0));
            out.extend(o.u64(0));
        } else {
            out.extend(o.u16(42));
            out.extend(o.u32(0));
        }
        let mut next_ptr_at = if self.bigtiff { 8 } else { 4 };
        let mut images = vec![(self.width, self.height, self.data.clone(), 0usize)];
        for &f in &self.overviews {
            images.push(reduce(self.width, self.height, &self.data, f));
        }
        for (i, (w, h, data, _)) in images.iter().enumerate() {
            let (ifd_at, next_at) = self.write_image(&mut out, *w, *h, data, i > 0);
            let v = if self.bigtiff { o.u64(ifd_at as u64) } else { o.u32(ifd_at as u32) };
            out[next_ptr_at..next_ptr_at + v.len()].copy_from_slice(&v);
            next_ptr_at = next_at;
        }
        out
    }

    /// Chunk data then the IFD; returns the IFD's offset and that of its
    /// "next IFD" field.
    fn write_image(&self, out: &mut Vec<u8>, w: usize, h: usize, data: &[f64], overview: bool) -> (usize, usize) {
        let o = Order(self.big_endian);
        let spp = self.samples_per_pixel;
        let bps = self.sample.bytes();
        // Chunks.
        let (cw, ch, tiled) = match self.tile {
            Some((tw, th)) => (tw, th, true),
            None => (w, self.rows_per_strip.min(h).max(1), false),
        };
        let across = if tiled { w.div_ceil(cw) } else { 1 };
        let down = h.div_ceil(ch);
        let mut offsets = Vec::new();
        let mut counts = Vec::new();
        for cy in 0..down {
            for cx in 0..across {
                let rows = if tiled { ch } else { ch.min(h - cy * ch) };
                let mut raw = Vec::with_capacity(cw * rows * spp * bps);
                for j in 0..rows {
                    let y = cy * ch + j;
                    let mut row = Vec::with_capacity(cw * spp * bps);
                    for i in 0..cw {
                        let x = cx * cw + i;
                        let v = if x < w && y < h { data[y * w + x] } else { 0.0 };
                        for _ in 0..spp {
                            self.sample.encode(v, self.big_endian, &mut row);
                        }
                    }
                    apply_predictor(self.predictor, &mut row, bps * spp, bps, spp, self.sample, self.big_endian);
                    raw.extend_from_slice(&row);
                }
                let enc = match self.compression {
                    Compression::None | Compression::Raw(_) => raw,
                    Compression::Deflate => {
                        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
                        e.write_all(&raw).unwrap();
                        e.finish().unwrap()
                    }
                    Compression::Lzw => weezl::encode::Encoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8).encode(&raw).unwrap(),
                    Compression::PackBits => pack_bits(&raw),
                };
                offsets.push(out.len() as u64);
                counts.push(enc.len() as u64);
                out.extend_from_slice(&enc);
            }
        }
        if out.len() % 2 == 1 {
            out.push(0);
        }
        // Entries.
        let big = self.bigtiff;
        let off_type = if big { LONG8 } else { LONG };
        let offs = |v: &[u64]| -> Vec<u8> { v.iter().flat_map(|&x| if big { o.u64(x) } else { o.u32(x as u32) }).collect() };
        let long = |v: u32| Entry { tag: 0, typ: LONG, count: 1, bytes: o.u32(v) };
        let short = |v: u16| Entry { tag: 0, typ: SHORT, count: 1, bytes: o.u16(v) };
        let mut e: Vec<Entry> = Vec::new();
        let mut push = |tag: u16, mut en: Entry| {
            en.tag = tag;
            e.push(en);
        };
        if overview {
            push(254, long(1));
        }
        push(256, long(w as u32));
        push(257, long(h as u32));
        push(258, Entry { tag: 0, typ: SHORT, count: spp as u64, bytes: o.shorts(&vec![(bps * 8) as u16; spp]) });
        push(259, short(self.compression.code()));
        push(262, short(if spp == 3 { 2 } else { 1 }));
        if !tiled {
            push(273, Entry { tag: 0, typ: off_type, count: offsets.len() as u64, bytes: offs(&offsets) });
        }
        push(277, short(spp as u16));
        if !tiled {
            push(278, long(ch as u32));
            push(279, Entry { tag: 0, typ: off_type, count: counts.len() as u64, bytes: offs(&counts) });
        }
        push(284, short(1));
        if self.predictor != 1 {
            push(317, short(self.predictor));
        }
        if tiled {
            push(322, long(cw as u32));
            push(323, long(ch as u32));
            push(324, Entry { tag: 0, typ: off_type, count: offsets.len() as u64, bytes: offs(&offsets) });
            push(325, Entry { tag: 0, typ: off_type, count: counts.len() as u64, bytes: offs(&counts) });
        }
        push(339, Entry { tag: 0, typ: SHORT, count: spp as u64, bytes: o.shorts(&vec![self.sample.format(); spp]) });
        if !overview {
            if !self.no_georef {
                let (ox, oy) = self.origin;
                let (px, py) = self.pixel;
                if self.model_transformation {
                    let m = [px, 0.0, 0.0, ox, 0.0, -py, 0.0, oy, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0];
                    push(34264, Entry { tag: 0, typ: DOUBLE, count: 16, bytes: o.doubles(&m) });
                } else {
                    push(33550, Entry { tag: 0, typ: DOUBLE, count: 3, bytes: o.doubles(&[px, py, 0.0]) });
                    push(33922, Entry { tag: 0, typ: DOUBLE, count: 6, bytes: o.doubles(&[0.0, 0.0, 0.0, ox, oy, 0.0]) });
                }
            }
            let citation = b"Civil-OCS test|".to_vec();
            let mut keys: Vec<u16> = vec![1, 1, 0, 0];
            let mut n = 0;
            let mut key = |k: [u16; 4]| {
                keys.extend_from_slice(&k);
                n += 1;
            };
            key([1024, 0, 1, if self.geographic { 2 } else { 1 }]);
            key([1025, 0, 1, if self.pixel_is_point { 2 } else { 1 }]);
            key([1026, 34737, citation.len() as u16, 0]);
            if self.geographic {
                key([2048, 0, 1, self.epsg]);
            } else {
                key([3072, 0, 1, self.epsg]);
            }
            keys[3] = n;
            push(34735, Entry { tag: 0, typ: SHORT, count: keys.len() as u64, bytes: o.shorts(&keys) });
            let mut c = citation;
            c.push(0);
            push(34737, Entry { tag: 0, typ: ASCII, count: c.len() as u64, bytes: c });
            if let Some(nd) = &self.nodata {
                let mut b = nd.as_bytes().to_vec();
                b.push(0);
                push(42113, Entry { tag: 0, typ: ASCII, count: b.len() as u64, bytes: b });
            }
        }
        e.sort_by_key(|x| x.tag);
        // IFD.
        let ifd_at = out.len();
        let inline = if big { 8 } else { 4 };
        let entry_size = if big { 20 } else { 12 };
        let count_size = if big { 8 } else { 2 };
        let data_at = ifd_at + count_size + entry_size * e.len() + inline;
        if big {
            out.extend(o.u64(e.len() as u64));
        } else {
            out.extend(o.u16(e.len() as u16));
        }
        let mut extra = Vec::new();
        for en in &e {
            out.extend(o.u16(en.tag));
            out.extend(o.u16(en.typ));
            if big {
                out.extend(o.u64(en.count));
            } else {
                out.extend(o.u32(en.count as u32));
            }
            if en.bytes.len() <= inline {
                // Inline values are left-justified in the field.
                let mut v = en.bytes.clone();
                v.resize(inline, 0);
                out.extend_from_slice(&v);
            } else {
                let at = data_at + extra.len();
                out.extend(if big { o.u64(at as u64) } else { o.u32(at as u32) });
                extra.extend_from_slice(&en.bytes);
                if extra.len() % 2 == 1 {
                    extra.push(0);
                }
            }
        }
        // Next IFD pointer (patched by the caller when another follows).
        let next_at = out.len();
        out.extend_from_slice(&vec![0u8; inline]);
        debug_assert_eq!(out.len(), data_at);
        out.extend_from_slice(&extra);
        (ifd_at, next_at)
    }
}

/// Block-mean reduction by `f` (partial blocks at the edges average what
/// they have).
fn reduce(w: usize, h: usize, data: &[f64], f: usize) -> (usize, usize, Vec<f64>, usize) {
    let (rw, rh) = (w.div_ceil(f), h.div_ceil(f));
    let mut out = Vec::with_capacity(rw * rh);
    for r in 0..rh {
        for c in 0..rw {
            let mut sum = 0.0;
            let mut n = 0;
            for y in r * f..((r + 1) * f).min(h) {
                for x in c * f..((c + 1) * f).min(w) {
                    let v = data[y * w + x];
                    if v.is_finite() {
                        sum += v;
                        n += 1;
                    }
                }
            }
            out.push(if n > 0 { sum / n as f64 } else { f64::NAN });
        }
    }
    (rw, rh, out, f)
}

/// PackBits with literal runs only (valid, if not compact), plus one
/// repeat run when a row starts with 3+ equal bytes so that path is hit.
fn pack_bits(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let b = raw[i];
        let mut run = 1;
        while i + run < raw.len() && raw[i + run] == b && run < 128 {
            run += 1;
        }
        if run >= 3 {
            out.push((257 - run as i32) as u8);
            out.push(b);
            i += run;
            continue;
        }
        let n = (raw.len() - i).min(128);
        out.push((n - 1) as u8);
        out.extend_from_slice(&raw[i..i + n]);
        i += n;
    }
    out
}

/// Predictor 2 (horizontal differencing on the integer samples) or 3
/// (floating point: big-endian byte planes, then byte differencing),
/// on one row of `stride`-byte pixels.
fn apply_predictor(pred: u16, row: &mut [u8], stride: usize, bps: usize, spp: usize, sample: Sample, be: bool) {
    match pred {
        2 => {
            let n = row.len() / stride;
            for i in (1..n).rev() {
                for s in 0..spp {
                    let a = i * stride + s * bps;
                    let b = (i - 1) * stride + s * bps;
                    macro_rules! diff {
                        ($t:ty) => {{
                            let w = std::mem::size_of::<$t>();
                            let x: [u8; std::mem::size_of::<$t>()] = row[a..a + w].try_into().unwrap();
                            let y: [u8; std::mem::size_of::<$t>()] = row[b..b + w].try_into().unwrap();
                            let (x, y) = if be { (<$t>::from_be_bytes(x), <$t>::from_be_bytes(y)) } else { (<$t>::from_le_bytes(x), <$t>::from_le_bytes(y)) };
                            let d = x.wrapping_sub(y);
                            row[a..a + w].copy_from_slice(&if be { d.to_be_bytes() } else { d.to_le_bytes() });
                        }};
                    }
                    match sample {
                        Sample::U8 => row[a] = row[a].wrapping_sub(row[b]),
                        Sample::U16 | Sample::I16 => diff!(u16),
                        Sample::I32 => diff!(u32),
                        Sample::F32 | Sample::F64 => panic!("predictor 2 on floats"),
                    }
                }
            }
        }
        3 => {
            let wc = row.len() / bps;
            let mut planes = vec![0u8; row.len()];
            for i in 0..wc {
                let s = &row[i * bps..(i + 1) * bps];
                for p in 0..bps {
                    // Plane 0 holds the most significant byte, whatever the file order.
                    planes[p * wc + i] = if be { s[p] } else { s[bps - 1 - p] };
                }
            }
            for i in (1..planes.len()).rev() {
                planes[i] = planes[i].wrapping_sub(planes[i - 1]);
            }
            row.copy_from_slice(&planes);
        }
        _ => {}
    }
}
