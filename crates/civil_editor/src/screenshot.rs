// SPDX-License-Identifier: GPL-3.0-only
//! `--screenshot <path>`: ask egui for the window's own framebuffer, write
//! it as a PPM and let the window close. Only the window is captured; this
//! never reads the desktop.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{self, ColorImage};

/// How many frames to draw before asking for the image, so the first frame's
/// layout (and any open-time notice) is settled.
const FIRST_FRAME: u32 = 3;
/// The compositor applies the requested window size over the first frames;
/// wait until the viewport is this wide so the image is not a squeezed early
/// frame. A window that never grows (a small screen, or a tiling layout that
/// keeps a narrow slot) is still captured after [`MAX_WAIT`].
const SETTLE_WIDTH: f32 = 1000.0;
const MAX_WAIT: Duration = Duration::from_secs(3);

/// A pending window screenshot.
#[derive(Debug)]
pub struct Task {
    path: PathBuf,
    frames: u32,
    started: Instant,
    requested: bool,
}

impl Task {
    pub fn new(path: PathBuf) -> Self {
        Self { path, frames: 0, started: Instant::now(), requested: false }
    }

    /// Run once per frame. True once the image was written (or the write
    /// failed, with the reason printed) and the window should close.
    pub fn tick(&mut self, ctx: &egui::Context) -> bool {
        let image = ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = image {
            if let Err(error) = write_ppm(&self.path, &image) {
                eprintln!("civil-editor: the screenshot could not be written to {}: {error}", self.path.display());
            }
            return true;
        }
        self.frames += 1;
        let settled = ctx.viewport_rect().width() >= SETTLE_WIDTH || self.started.elapsed() >= MAX_WAIT;
        if self.frames >= FIRST_FRAME && settled && !self.requested {
            self.requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        // The window otherwise repaints on input only; keep animating until
        // the screenshot reply arrives.
        ctx.request_repaint();
        false
    }
}

/// Write `image` as a binary PPM (P6, 8 bits per channel), row by row from
/// the top, as egui delivers it.
pub fn write_ppm(path: &Path, image: &ColorImage) -> std::io::Result<()> {
    let [width, height] = image.size;
    let mut out = Vec::with_capacity(32 + width * height * 3);
    write!(out, "P6\n{width} {height}\n255\n")?;
    for pixel in &image.pixels {
        out.extend_from_slice(&[pixel.r(), pixel.g(), pixel.b()]);
    }
    std::fs::write(path, out)
}

/// Write `image` as an 8-bit RGB PNG, for a client that shows it.
pub fn write_png(path: &Path, image: &ColorImage) -> std::io::Result<()> {
    let [width, height] = image.size;
    let mut rgb = Vec::with_capacity(width * height * 3);
    for pixel in &image.pixels {
        rgb.extend_from_slice(&[pixel.r(), pixel.g(), pixel.b()]);
    }
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut encoder = png::Encoder::new(file, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
    writer.write_image_data(&rgb).map_err(std::io::Error::other)?;
    writer.finish().map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Color32;

    #[test]
    fn writes_a_binary_ppm_of_the_pixels() {
        let dir = civil_engine::test_support::TempDir::new("editor-shot");
        let path = dir.join("shot.ppm");
        let image = ColorImage::new(
            [2, 1],
            vec![Color32::from_rgb(1, 2, 3), Color32::from_rgb(250, 251, 252)],
        );
        write_ppm(&path, &image).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..11], b"P6\n2 1\n255\n");
        assert_eq!(&bytes[11..], &[1, 2, 3, 250, 251, 252]);
    }
}
