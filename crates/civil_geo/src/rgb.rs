// SPDX-License-Identifier: GPL-3.0-or-later
//! An 8-bit RGB image in memory, decoded from and encoded to PNG or JPEG
//! through the `image` crate. Pixel `(col, row)` is at
//! `data[(row * width + col) * 3..][..3]`, row 0 at the top.

use crate::{GeoError, Result};
use std::io::Cursor;

#[derive(Debug, Clone, PartialEq)]
pub struct RgbImage {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

/// How a source pixel is taken for an output pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resampling {
    Nearest,
    Bilinear,
}

impl Resampling {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "nearest" | "near" | "nn" => Some(Resampling::Nearest),
            "bilinear" | "linear" | "bil" => Some(Resampling::Bilinear),
            _ => None,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Resampling::Nearest => "nearest",
            Resampling::Bilinear => "bilinear",
        }
    }
}

impl RgbImage {
    /// A black image.
    pub fn new(width: usize, height: usize) -> Self {
        RgbImage { width, height, data: vec![0; width * height * 3] }
    }

    /// Filled with one colour.
    pub fn filled(width: usize, height: usize, rgb: [u8; 3]) -> Self {
        let mut img = Self::new(width, height);
        for px in img.data.chunks_exact_mut(3) {
            px.copy_from_slice(&rgb);
        }
        img
    }

    /// Decode PNG or JPEG bytes (the format is sniffed). Grey and alpha
    /// images are converted to RGB; alpha is dropped (composited on black).
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let img = image::load_from_memory(bytes).map_err(|e| GeoError::Invalid(format!("image decode: {e}")))?;
        let rgb = img.to_rgb8();
        let (w, h) = (rgb.width() as usize, rgb.height() as usize);
        if w == 0 || h == 0 {
            return Err(GeoError::Invalid("image decode: empty image".into()));
        }
        Ok(RgbImage { width: w, height: h, data: rgb.into_raw() })
    }

    pub fn encode_png(&self) -> Result<Vec<u8>> {
        let mut out = Cursor::new(Vec::new());
        let view = image::ImageBuffer::<image::Rgb<u8>, &[u8]>::from_raw(self.width as u32, self.height as u32, &self.data[..])
            .ok_or_else(|| GeoError::Invalid("image encode: size does not match the data".into()))?;
        view.write_to(&mut out, image::ImageFormat::Png).map_err(|e| GeoError::Invalid(format!("PNG encode: {e}")))?;
        Ok(out.into_inner())
    }

    /// `quality` 1..=100.
    pub fn encode_jpeg(&self, quality: u8) -> Result<Vec<u8>> {
        if self.data.len() != self.width * self.height * 3 {
            return Err(GeoError::Invalid("image encode: size does not match the data".into()));
        }
        let mut out = Cursor::new(Vec::new());
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100));
        image::ImageEncoder::write_image(enc, &self.data, self.width as u32, self.height as u32, image::ExtendedColorType::Rgb8)
            .map_err(|e| GeoError::Invalid(format!("JPEG encode: {e}")))?;
        Ok(out.into_inner())
    }

    #[inline]
    pub fn get(&self, col: usize, row: usize) -> [u8; 3] {
        let i = (row * self.width + col) * 3;
        [self.data[i], self.data[i + 1], self.data[i + 2]]
    }

    #[inline]
    pub fn set(&mut self, col: usize, row: usize, rgb: [u8; 3]) {
        let i = (row * self.width + col) * 3;
        self.data[i..i + 3].copy_from_slice(&rgb);
    }

    /// Copy `src` into this image with its top-left at `(col, row)`; the
    /// part falling outside is clipped.
    pub fn blit(&mut self, src: &RgbImage, col: i64, row: i64) {
        for r in 0..src.height as i64 {
            let dr = row + r;
            if dr < 0 || dr >= self.height as i64 {
                continue;
            }
            let c0 = col.max(0);
            let c1 = (col + src.width as i64).min(self.width as i64);
            if c1 <= c0 {
                continue;
            }
            let sc0 = (c0 - col) as usize;
            let n = (c1 - c0) as usize;
            let si = (r as usize * src.width + sc0) * 3;
            let di = (dr as usize * self.width + c0 as usize) * 3;
            self.data[di..di + n * 3].copy_from_slice(&src.data[si..si + n * 3]);
        }
    }

    /// The pixel whose centre is nearest the fractional pixel position
    /// `(col, row)` (centres at +0.5); `None` outside the image.
    pub fn sample_nearest(&self, col: f64, row: f64) -> Option<[u8; 3]> {
        if !(col >= 0.0 && col < self.width as f64 && row >= 0.0 && row < self.height as f64) {
            return None;
        }
        Some(self.get(col as usize, row as usize))
    }

    /// Bilinear between the four nearest pixel centres; the outer half
    /// pixel clamps to the edge pixels. `None` outside the image.
    pub fn sample_bilinear(&self, col: f64, row: f64) -> Option<[u8; 3]> {
        if !(col >= 0.0 && col <= self.width as f64 && row >= 0.0 && row <= self.height as f64) {
            return None;
        }
        let maxc = (self.width - 1) as f64;
        let maxr = (self.height - 1) as f64;
        let u = (col - 0.5).clamp(0.0, maxc);
        let v = (row - 0.5).clamp(0.0, maxr);
        let (c0, r0) = (u.floor(), v.floor());
        let (fx, fy) = (u - c0, v - r0);
        let (c0, r0) = (c0 as usize, r0 as usize);
        let c1 = (c0 + 1).min(self.width - 1);
        let r1 = (r0 + 1).min(self.height - 1);
        let p = [self.get(c0, r0), self.get(c1, r0), self.get(c0, r1), self.get(c1, r1)];
        let w = [(1.0 - fx) * (1.0 - fy), fx * (1.0 - fy), (1.0 - fx) * fy, fx * fy];
        let mut out = [0u8; 3];
        for (k, o) in out.iter_mut().enumerate() {
            let v: f64 = (0..4).map(|i| w[i] * p[i][k] as f64).sum();
            *o = (v + 0.5).clamp(0.0, 255.0) as u8;
        }
        Some(out)
    }

    pub fn sample(&self, col: f64, row: f64, how: Resampling) -> Option<[u8; 3]> {
        match how {
            Resampling::Nearest => self.sample_nearest(col, row),
            Resampling::Bilinear => self.sample_bilinear(col, row),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_and_jpeg_round_trip() {
        let mut img = RgbImage::new(3, 2);
        img.set(0, 0, [255, 0, 0]);
        img.set(2, 1, [0, 0, 255]);
        let png = img.encode_png().unwrap();
        assert_eq!(RgbImage::decode(&png).unwrap(), img);
        let jpg = img.encode_jpeg(95).unwrap();
        let back = RgbImage::decode(&jpg).unwrap();
        assert_eq!((back.width, back.height), (3, 2));
        assert!(RgbImage::decode(b"not an image").is_err());
    }

    #[test]
    fn blit_clips_and_sampling_matches_raster_rules() {
        let mut big = RgbImage::filled(4, 4, [9, 9, 9]);
        let small = RgbImage::filled(2, 2, [1, 2, 3]);
        big.blit(&small, 3, -1);
        assert_eq!(big.get(3, 0), [1, 2, 3]);
        assert_eq!(big.get(2, 0), [9, 9, 9]);
        assert_eq!(big.get(3, 1), [9, 9, 9]);
        let mut g = RgbImage::new(2, 1);
        g.set(0, 0, [0, 0, 0]);
        g.set(1, 0, [100, 200, 50]);
        assert_eq!(g.sample_nearest(1.2, 0.5), Some([100, 200, 50]));
        assert_eq!(g.sample_nearest(2.0, 0.5), None);
        assert_eq!(g.sample_bilinear(1.0, 0.5), Some([50, 100, 25]));
        assert_eq!(g.sample_bilinear(0.0, 0.0), Some([0, 0, 0]));
        assert_eq!(g.sample_bilinear(-0.1, 0.0), None);
        assert_eq!(Resampling::parse("Bilinear"), Some(Resampling::Bilinear));
        assert_eq!(Resampling::parse("cubic"), None);
    }
}
