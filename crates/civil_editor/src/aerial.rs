// SPDX-License-Identifier: GPL-3.0-only
//! The plan's aerial picture: one of the project's `RD_IMAGERY` pictures
//! (the view's image layer lists them) drawn under every other layer.
//!
//! The picture is decoded once, on its own thread, cut into tiles no wider
//! than the GPU's largest texture, and uploaded one tile a frame so the
//! window keeps answering. A picture over [`MAX_PIXELS`] is reduced by a
//! whole factor first. Each tile carries the world rectangle of the source
//! pixels it was made from, so tiling and reducing never move the picture:
//! it is placed from the world file's corner and pixel size alone.
//!
//! World coordinates are (northing, easting); the picture's columns run
//! east and its rows run south.

use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};

use civil_engine::view::{AlignmentView, ImagePlacement, Layer};
use civil_engine::{plan_images, Point};
use eframe::egui::{self, pos2, Color32, ColorImage, Painter, Rect, TextureFilter, TextureHandle, TextureOptions, TextureWrapMode};

use crate::camera::Camera;
use crate::control::{self, Kind, Named};

/// The widest tile, in pixels, when the GPU allows more.
pub const TILE_SIDE: usize = 2048;
/// The most pixels kept on the GPU (4 bytes each, plus a third for the
/// reduced copies); a larger picture is reduced by a whole factor.
pub const MAX_PIXELS: usize = 36_000_000;
/// The opacity the picture starts with.
pub const DEFAULT_OPACITY: f32 = 0.7;

/// One tile, in pixels of the (possibly reduced) picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileSpan {
    pub col: usize,
    pub row: usize,
    pub cols: usize,
    pub rows: usize,
}

/// How a `width` x `height` picture is cut up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TilePlan {
    /// Source pixels per kept pixel, each way; 1 keeps the picture as is.
    pub factor: usize,
    /// The kept picture's size: the source's divided by `factor`, rounded up.
    pub width: usize,
    pub height: usize,
    pub tiles: Vec<TileSpan>,
}

/// Cut a picture into tiles at most `side` pixels wide and high, reducing
/// it by the smallest whole factor that keeps it within `max_pixels`.
pub fn plan_tiles(width: usize, height: usize, side: usize, max_pixels: usize) -> TilePlan {
    let side = side.max(1);
    let mut factor = 1;
    while width.div_ceil(factor) * height.div_ceil(factor) > max_pixels.max(1) {
        factor += 1;
    }
    let (w, h) = (width.div_ceil(factor), height.div_ceil(factor));
    let mut tiles = Vec::new();
    for row in (0..h).step_by(side) {
        for col in (0..w).step_by(side) {
            tiles.push(TileSpan { col, row, cols: side.min(w - col), rows: side.min(h - row) });
        }
    }
    TilePlan { factor, width: w, height: h, tiles }
}

/// The world rectangle (south-west, north-east) a tile covers. `top_left`
/// is the outer corner of the picture's first pixel. A reduced picture's
/// last column or row may reach past the source by less than one kept
/// pixel: the kept pixel is that wide, whatever it averaged.
pub fn tile_world(top_left: Point, pixel_e: f64, pixel_n: f64, factor: usize, span: TileSpan) -> (Point, Point) {
    let (step_e, step_n) = (pixel_e * factor as f64, pixel_n * factor as f64);
    let west = top_left.e + span.col as f64 * step_e;
    let north = top_left.n - span.row as f64 * step_n;
    (
        Point::new(north - span.rows as f64 * step_n, west),
        Point::new(north, west + span.cols as f64 * step_e),
    )
}

/// One tile's pixels from the decoded picture (`rgb`, 3 bytes a pixel, rows
/// from the top), each kept pixel the mean of its `factor` x `factor` block
/// (clipped to the picture at its right and bottom edges).
pub fn cut_tile(rgb: &[u8], width: usize, height: usize, factor: usize, span: TileSpan) -> ColorImage {
    let mut out = Vec::with_capacity(span.cols * span.rows);
    if factor == 1 {
        for row in span.row..span.row + span.rows {
            let start = (row * width + span.col) * 3;
            out.extend(rgb[start..start + span.cols * 3].chunks_exact(3).map(|p| Color32::from_rgb(p[0], p[1], p[2])));
        }
    } else {
        for row in span.row..span.row + span.rows {
            let (y0, y1) = (row * factor, ((row + 1) * factor).min(height));
            for col in span.col..span.col + span.cols {
                let (x0, x1) = (col * factor, ((col + 1) * factor).min(width));
                let mut sum = [0_u32; 3];
                for y in y0..y1 {
                    for p in rgb[(y * width + x0) * 3..(y * width + x1) * 3].chunks_exact(3) {
                        sum[0] += p[0] as u32;
                        sum[1] += p[1] as u32;
                        sum[2] += p[2] as u32;
                    }
                }
                let n = (((y1 - y0) * (x1 - x0)) as u32).max(1);
                out.push(Color32::from_rgb(
                    ((sum[0] + n / 2) / n) as u8,
                    ((sum[1] + n / 2) / n) as u8,
                    ((sum[2] + n / 2) / n) as u8,
                ));
            }
        }
    }
    ColorImage::new([span.cols, span.rows], out)
}

/// A tile's corners (north-west, north-east, south-east, south-west: the
/// texture's corners in order) turned by `turn` radians counter-clockwise
/// about `pivot`, the picture's upper-left corner.
pub fn turned_corners(tile: (Point, Point), pivot: Point, turn: f64) -> [Point; 4] {
    let (sw, ne) = tile;
    let (sin, cos) = turn.sin_cos();
    let at = |n: f64, e: f64| {
        let (de, dn) = (e - pivot.e, n - pivot.n);
        Point::new(pivot.n + sin * de + cos * dn, pivot.e + cos * de - sin * dn)
    };
    [at(ne.n, sw.e), at(ne.n, ne.e), at(sw.n, ne.e), at(sw.n, sw.e)]
}

/// The part of a tile inside the view: its world rectangle and the matching
/// texture coordinates. Clipping here, in f64, keeps the screen rectangle
/// small however far the plan is zoomed in. `None` when the tile is out of
/// view.
pub fn visible_part(tile: (Point, Point), view: (Point, Point)) -> Option<((Point, Point), Rect)> {
    let ((sw, ne), (vsw, vne)) = (tile, view);
    let (south, north) = (sw.n.max(vsw.n), ne.n.min(vne.n));
    let (west, east) = (sw.e.max(vsw.e), ne.e.min(vne.e));
    if !(south < north && west < east) {
        return None;
    }
    let (w, h) = (ne.e - sw.e, ne.n - sw.n);
    // Texture rows run south from the tile's north edge.
    let uv = Rect::from_min_max(
        pos2(((west - sw.e) / w) as f32, ((ne.n - north) / h) as f32),
        pos2(((east - sw.e) / w) as f32, ((ne.n - south) / h) as f32),
    );
    Some(((Point::new(south, west), Point::new(north, east)), uv))
}

/// What the loading thread sends.
enum Msg {
    Tile { image: ColorImage, sw: Point, ne: Point },
    /// Every tile was sent; a note when the picture was reduced.
    Done(Option<String>),
    Failed(String),
}

/// Decode `placement`'s file and send its tiles. Each send wakes the window.
fn load(placement: &ImagePlacement, side: usize, tx: &SyncSender<Msg>, wake: &dyn Fn()) {
    let send = |msg: Msg| {
        let sent = tx.send(msg).is_ok();
        wake();
        sent
    };
    let decoded = image::ImageReader::open(&placement.path)
        .and_then(|reader| reader.with_guessed_format())
        .map_err(|e| e.to_string())
        .and_then(|reader| reader.decode().map_err(|e| e.to_string()));
    let rgb = match decoded {
        Ok(picture) => picture.into_rgb8(),
        Err(e) => {
            send(Msg::Failed(format!("{}: {e}", placement.path.display())));
            return;
        }
    };
    let (width, height) = (rgb.width() as usize, rgb.height() as usize);
    let plan = plan_tiles(width, height, side, MAX_PIXELS);
    let top_left = Point::new(placement.upper_right.n, placement.lower_left.e);
    for &span in &plan.tiles {
        let image = cut_tile(rgb.as_raw(), width, height, plan.factor, span);
        let (sw, ne) = tile_world(top_left, placement.pixel_e, placement.pixel_n, plan.factor, span);
        // The window dropped this load (another picture was chosen).
        if !send(Msg::Tile { image, sw, ne }) {
            return;
        }
    }
    let note = (plan.factor > 1).then(|| {
        format!(
            "{:.0} Mpx is too large to show whole: drawn at 1/{} of its resolution",
            (width * height) as f64 / 1e6,
            plan.factor
        )
    });
    send(Msg::Done(note));
}

struct Tile {
    texture: TextureHandle,
    sw: Point,
    ne: Point,
}

enum Status {
    Loading,
    Ready(Option<String>),
    Failed(String),
}

/// One picture, loading or loaded.
struct Loaded {
    /// The placement it was loaded for: a picture fetched again over
    /// another area is another placement, and loads again.
    placement: ImagePlacement,
    rx: Option<Receiver<Msg>>,
    tiles: Vec<Tile>,
    status: Status,
}

/// The aerial picture's state for one window: kept for the session.
pub struct Aerial {
    pub on: bool,
    /// 0 (invisible) to 1 (opaque).
    pub opacity: f32,
    /// The picture the user chose, by name; `None` takes the one that
    /// covers the alignment best.
    choice: Option<String>,
    loaded: Option<Loaded>,
}

impl Default for Aerial {
    fn default() -> Self {
        Self { on: false, opacity: DEFAULT_OPACITY, choice: None, loaded: None }
    }
}

/// The view's pictures.
pub fn images(view: &AlignmentView) -> &[ImagePlacement] {
    view.layers
        .iter()
        .find_map(|layer| match layer {
            Layer::Images { images } => Some(images.as_slice()),
            _ => None,
        })
        .unwrap_or(&[])
}

impl Aerial {
    /// Choose a picture by name (the dropdown).
    pub fn choose(&mut self, name: &str) {
        self.choice = Some(name.to_owned());
    }

    /// The picture to show: the chosen one while the project still has it,
    /// else the one covering `bounds` (the alignment) best.
    pub fn current<'a>(&self, images: &'a [ImagePlacement], bounds: Option<(Point, Point)>) -> Option<&'a ImagePlacement> {
        self.choice
            .as_deref()
            .and_then(|name| images.iter().find(|image| image.name.eq_ignore_ascii_case(name)))
            .or_else(|| plan_images::best_cover(images, bounds).map(|i| &images[i]))
    }

    /// Whether a picture is still being decoded or uploaded.
    pub fn busy(&self) -> bool {
        self.on && self.loaded.as_ref().is_some_and(|l| matches!(l.status, Status::Loading))
    }

    /// Start the shown picture's load when it is wanted and not there, and
    /// take what the loading thread has ready: one tile a frame, so a
    /// 2048-pixel upload never stacks up with others in one frame.
    pub fn update(&mut self, ctx: &egui::Context, view: &AlignmentView, bounds: Option<(Point, Point)>) {
        if !self.on {
            return;
        }
        let Some(wanted) = self.current(images(view), bounds).filter(|image| image.problem.is_none()) else {
            self.loaded = None;
            return;
        };
        if self.loaded.as_ref().is_none_or(|l| l.placement != *wanted) {
            let side = ctx.input(|i| i.max_texture_side).clamp(64, TILE_SIDE);
            // One tile waits in the channel: the thread never runs far
            // ahead of the uploads, so its tiles don't pile up in memory.
            let (tx, rx) = mpsc::sync_channel(1);
            let (placement, wake) = (wanted.clone(), ctx.clone());
            let spawned = std::thread::Builder::new()
                .name("aerial-picture".to_owned())
                .spawn(move || load(&placement, side, &tx, &|| wake.request_repaint()));
            self.loaded = Some(Loaded {
                placement: wanted.clone(),
                rx: spawned.is_ok().then_some(rx),
                tiles: Vec::new(),
                status: match spawned {
                    Ok(_) => Status::Loading,
                    Err(e) => Status::Failed(format!("the picture's loading thread did not start: {e}")),
                },
            });
        }
        let Some(loaded) = &mut self.loaded else { return };
        let Some(rx) = &loaded.rx else { return };
        match rx.try_recv() {
            Ok(Msg::Tile { image, sw, ne }) => {
                let options = TextureOptions {
                    magnification: TextureFilter::Linear,
                    minification: TextureFilter::Linear,
                    wrap_mode: TextureWrapMode::ClampToEdge,
                    // Zoomed out, a tile is drawn many times smaller than
                    // it is; without reduced copies it would shimmer.
                    mipmap_mode: Some(TextureFilter::Linear),
                };
                let name = format!("aerial-{}-{}", loaded.placement.name, loaded.tiles.len());
                loaded.tiles.push(Tile { texture: ctx.load_texture(name, image, options), sw, ne });
                ctx.request_repaint();
            }
            Ok(Msg::Done(note)) => {
                loaded.status = Status::Ready(note);
                loaded.rx = None;
            }
            Ok(Msg::Failed(message)) => {
                loaded.status = Status::Failed(message);
                loaded.rx = None;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                loaded.status = Status::Failed("the picture's loading stopped early".to_owned());
                loaded.rx = None;
            }
        }
    }

    /// Draw the picture's tiles in `rect` with the plan's camera. Call it
    /// before every other layer. Tiles already uploaded show while the rest
    /// load.
    pub fn paint(&self, painter: &Painter, rect: Rect, cam: &Camera) {
        let Some(loaded) = self.loaded.as_ref().filter(|_| self.on) else { return };
        let alpha = (self.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        if alpha == 0 {
            return;
        }
        let tint = Color32::from_white_alpha(alpha);
        let view = (cam.screen_to_world(rect.left_bottom(), rect), cam.screen_to_world(rect.right_top(), rect));
        let turn = loaded.placement.turn;
        if turn != 0.0 {
            // A corrected picture (RD_IMAGERYADJUST): each tile a turned quad.
            let pivot = Point::new(loaded.placement.upper_right.n, loaded.placement.lower_left.e);
            for tile in &loaded.tiles {
                let corners = turned_corners((tile.sw, tile.ne), pivot, turn).map(|p| cam.world_to_screen(p, rect));
                let mut mesh = egui::Mesh::with_texture(tile.texture.id());
                for (p, uv) in corners.into_iter().zip([pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)]) {
                    mesh.vertices.push(egui::epaint::Vertex { pos: p, uv, color: tint });
                }
                mesh.indices.extend([0, 1, 2, 0, 2, 3]);
                painter.add(egui::Shape::mesh(mesh));
            }
            return;
        }
        for tile in &loaded.tiles {
            let Some(((sw, ne), uv)) = visible_part((tile.sw, tile.ne), view) else { continue };
            let on_screen = Rect::from_two_pos(cam.world_to_screen(sw, rect), cam.world_to_screen(ne, rect));
            painter.image(tile.texture.id(), on_screen, uv, tint);
        }
    }

    /// The Layers rows: the toggle and, while it is on, the choice of
    /// picture, the opacity and what the load is doing.
    pub fn ui(&mut self, ui: &mut egui::Ui, view: &AlignmentView, bounds: Option<(Point, Point)>) {
        let images = images(view);
        let on = self.on;
        let toggle = ui
            .add_enabled(!images.is_empty(), egui::Checkbox::new(&mut self.on, "Aerial picture"))
            .on_hover_text("Draws the project's aerial picture under the plan")
            .on_disabled_hover_text(format!("The project has no aerial picture. Fetch one in OCS: {}", crate::ocs_path::IMAGERY.path()));
        control::seen_value(toggle, "Layer: Aerial picture", Kind::Button, || on.to_string());
        if !self.on || images.is_empty() {
            return;
        }
        let current = self.current(images, bounds);
        if images.len() > 1 {
            let shown = current.map_or_else(|| "(none)".to_owned(), |image| image.name.clone());
            let mut pick = None;
            let combo = egui::ComboBox::from_id_salt("aerial-picture")
                .selected_text(shown.clone())
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for image in images {
                        let chosen = current.is_some_and(|c| c.name == image.name);
                        if ui.selectable_label(chosen, &image.name).named(&format!("Aerial picture: {}", image.name)).clicked() {
                            pick = Some(image.name.clone());
                        }
                    }
                });
            control::seen_value(combo.response, "Aerial picture choice", Kind::Button, || shown);
            if let Some(name) = pick {
                self.choose(&name);
            }
        }
        let mut percent = (self.opacity * 100.0).round();
        let slider = ui
            .add(egui::Slider::new(&mut percent, 0.0..=100.0).suffix(" %").step_by(5.0).text("opacity"))
            .on_hover_text("How strongly the picture shows under the plan");
        self.opacity = percent / 100.0;
        control::seen_value(slider, "Aerial picture opacity", Kind::Field, || format!("{percent:.0}"));
        let status = match (current, &self.loaded) {
            (None, _) => Some("No picture of the project can be shown.".to_owned()),
            (Some(ImagePlacement { problem: Some(problem), name, .. }), _) => Some(format!("'{name}' is not shown: {problem}")),
            (Some(_), Some(Loaded { status: Status::Loading, .. })) | (Some(_), None) => Some("loading…".to_owned()),
            (Some(_), Some(Loaded { status: Status::Failed(message), .. })) => Some(format!("The picture did not load: {message}")),
            (Some(_), Some(Loaded { status: Status::Ready(note), .. })) => note.clone(),
        };
        if let Some(text) = status {
            let label = ui.add(egui::Label::new(egui::RichText::new(&text).weak()).wrap());
            control::seen_value(label, "Aerial picture status", Kind::Field, || text.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::test_support::TempDir;
    use eframe::egui::vec2;
    use std::path::Path;

    #[test]
    fn a_small_picture_is_one_tile_and_a_wide_one_is_cut() {
        let one = plan_tiles(300, 200, 2048, MAX_PIXELS);
        assert_eq!((one.factor, one.width, one.height), (1, 300, 200));
        assert_eq!(one.tiles, [TileSpan { col: 0, row: 0, cols: 300, rows: 200 }]);

        let cut = plan_tiles(5000, 2048, 2048, MAX_PIXELS);
        assert_eq!(cut.factor, 1);
        assert_eq!(
            cut.tiles,
            [
                TileSpan { col: 0, row: 0, cols: 2048, rows: 2048 },
                TileSpan { col: 2048, row: 0, cols: 2048, rows: 2048 },
                TileSpan { col: 4096, row: 0, cols: 904, rows: 2048 },
            ]
        );
        // The tiles cover every pixel once, none wider than the side.
        let grid = plan_tiles(5000, 5000, 2048, MAX_PIXELS);
        assert_eq!(grid.tiles.len(), 9);
        assert_eq!(grid.tiles.iter().map(|t| t.cols * t.rows).sum::<usize>(), 25_000_000);
        assert!(grid.tiles.iter().all(|t| t.cols <= 2048 && t.rows <= 2048));
    }

    #[test]
    fn a_picture_over_the_limit_is_reduced_by_a_whole_factor() {
        // 101 x 50 = 5050 pixels over a 1500-pixel limit: 1/2 is 51 x 25.
        let plan = plan_tiles(101, 50, 32, 1500);
        assert_eq!((plan.factor, plan.width, plan.height), (2, 51, 25));
        assert_eq!(plan.tiles.len(), 2);
        assert_eq!(plan.tiles[1], TileSpan { col: 32, row: 0, cols: 19, rows: 25 });
        // 25 Mpx stays whole under the real limit; 64 Mpx is halved.
        assert_eq!(plan_tiles(5000, 5000, TILE_SIDE, MAX_PIXELS).factor, 1);
        assert_eq!(plan_tiles(8000, 8000, TILE_SIDE, MAX_PIXELS).factor, 2);
    }

    #[test]
    fn tiles_keep_the_world_files_georeference() {
        // Upper-left outer corner at N 6000, E 1000; 0.5 m pixels.
        let top_left = Point::new(6000.0, 1000.0);
        let plan = plan_tiles(200, 100, 64, MAX_PIXELS);
        let (mut south, mut east) = (f64::INFINITY, f64::NEG_INFINITY);
        for &span in &plan.tiles {
            let (sw, ne) = tile_world(top_left, 0.5, 0.5, plan.factor, span);
            assert_eq!(ne.n, 6000.0 - span.row as f64 * 0.5);
            assert_eq!(sw.e, 1000.0 + span.col as f64 * 0.5);
            south = south.min(sw.n);
            east = east.max(ne.e);
        }
        assert_eq!((south, east), (5950.0, 1100.0), "the tiles end at the picture's far corner");

        // Reduced by 2: a kept pixel is 1 m, and the odd last column reaches
        // half a metre past the source instead of being stretched.
        let plan = plan_tiles(101, 50, 32, 1500);
        let (sw, ne) = tile_world(top_left, 0.5, 0.5, plan.factor, plan.tiles[1]);
        assert_eq!((sw, ne), (Point::new(5975.0, 1032.0), Point::new(6000.0, 1051.0)));
    }

    #[test]
    fn a_turned_tile_turns_about_the_pictures_corner() {
        let pivot = Point::new(100.0, 0.0);
        // A tile right under the corner: E 0..10, N 90..100.
        let tile = (Point::new(90.0, 0.0), Point::new(100.0, 10.0));
        let same = turned_corners(tile, pivot, 0.0);
        assert_eq!(same, [Point::new(100.0, 0.0), Point::new(100.0, 10.0), Point::new(90.0, 10.0), Point::new(90.0, 0.0)]);
        // A quarter turn counter-clockwise: east becomes north, south becomes east.
        let q = turned_corners(tile, pivot, std::f64::consts::FRAC_PI_2);
        let near = |a: Point, n: f64, e: f64| (a.n - n).abs() < 1e-9 && (a.e - e).abs() < 1e-9;
        assert!(near(q[0], 100.0, 0.0) && near(q[1], 110.0, 0.0) && near(q[2], 110.0, 10.0) && near(q[3], 100.0, 10.0), "{q:?}");
    }

    #[test]
    fn cut_tile_copies_and_averages() {
        // 3 x 2, red channel 0..5 by pixel.
        let rgb: Vec<u8> = (0..6_u8).flat_map(|i| [i * 10, 0, 255]).collect();
        let whole = cut_tile(&rgb, 3, 2, 1, TileSpan { col: 1, row: 0, cols: 2, rows: 2 });
        assert_eq!(whole.size, [2, 2]);
        assert_eq!(whole.pixels.iter().map(|p| p.r()).collect::<Vec<_>>(), [10, 20, 40, 50]);
        // Halved: 2 x 1; the first is the mean of 0, 10, 30, 40, the second
        // of the lone last column, 20 and 50.
        let half = cut_tile(&rgb, 3, 2, 2, TileSpan { col: 0, row: 0, cols: 2, rows: 1 });
        assert_eq!(half.pixels.iter().map(|p| (p.r(), p.b())).collect::<Vec<_>>(), [(20, 255), (35, 255)]);
    }

    #[test]
    fn visible_part_clips_in_world_and_texture_space() {
        let tile = (Point::new(0.0, 100.0), Point::new(50.0, 200.0));
        // Wholly in view: the whole texture.
        let (world, uv) = visible_part(tile, (Point::new(-10.0, 0.0), Point::new(90.0, 300.0))).unwrap();
        assert_eq!(world, tile);
        assert_eq!(uv, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)));
        // The view takes the tile's north-east quarter: east half of the
        // columns, top half of the rows.
        let (world, uv) = visible_part(tile, (Point::new(25.0, 150.0), Point::new(90.0, 300.0))).unwrap();
        assert_eq!(world, (Point::new(25.0, 150.0), Point::new(50.0, 200.0)));
        assert_eq!(uv, Rect::from_min_max(pos2(0.5, 0.0), pos2(1.0, 0.5)));
        assert!(visible_part(tile, (Point::new(60.0, 0.0), Point::new(90.0, 300.0))).is_none());
        assert!(visible_part(tile, (Point::new(0.0, 200.0), Point::new(50.0, 300.0))).is_none(), "touching is not in view");
    }

    #[test]
    fn north_is_up_and_east_is_right_on_screen() {
        // The camera puts a larger northing higher and a larger easting to
        // the right; the tile's north-west corner is the texture's (0, 0).
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let cam = Camera { center: Point::new(25.0, 150.0), scale: 2.0 };
        let tile = (Point::new(0.0, 100.0), Point::new(50.0, 200.0));
        let view = (cam.screen_to_world(rect.left_bottom(), rect), cam.screen_to_world(rect.right_top(), rect));
        let ((sw, ne), uv) = visible_part(tile, view).unwrap();
        let on_screen = Rect::from_two_pos(cam.world_to_screen(sw, rect), cam.world_to_screen(ne, rect));
        assert_eq!(on_screen, Rect::from_min_max(pos2(300.0, 250.0), pos2(500.0, 350.0)));
        assert_eq!(uv.min, pos2(0.0, 0.0));
        // The north-west corner (N 50, E 100) is the rectangle's top left.
        assert_eq!(cam.world_to_screen(Point::new(50.0, 100.0), rect), on_screen.min);
    }

    /// A project folder with one tiny picture: `width` x `height` pixels,
    /// pixel (col, row) coloured (col, row, 7), with its world file and record.
    fn write_picture(project: &Path, name: &str, width: u32, height: u32, world: &str) {
        let dir = project.join("imagery");
        std::fs::create_dir_all(&dir).unwrap();
        let picture = image::RgbImage::from_fn(width, height, |col, row| image::Rgb([col as u8, row as u8, 7]));
        picture.save(dir.join(format!("{name}.png"))).unwrap();
        std::fs::write(dir.join(format!("{name}.pgw")), world).unwrap();
        let json = serde_json::json!({"name": name, "image": format!("{name}.png"), "epsg": 32198, "width": width, "height": height});
        std::fs::write(dir.join(format!("{name}.json")), json.to_string()).unwrap();
    }

    fn drain(rx: &Receiver<Msg>) -> (Vec<(ColorImage, Point, Point)>, Result<Option<String>, String>) {
        let mut tiles = Vec::new();
        loop {
            match rx.recv().expect("the loader ends with Done or Failed") {
                Msg::Tile { image, sw, ne } => tiles.push((image, sw, ne)),
                Msg::Done(note) => return (tiles, Ok(note)),
                Msg::Failed(message) => return (tiles, Err(message)),
            }
        }
    }

    #[test]
    fn loads_a_png_with_its_world_file_into_placed_tiles() {
        let tmp = TempDir::new("aerial-load");
        // 6 x 4 pixels of 2 m; the first pixel's centre at E 501, N 899.
        write_picture(tmp.path(), "site", 6, 4, "2\n0\n0\n-2\n501\n899\n");
        let images = plan_images::list(tmp.path());
        assert_eq!(images[0].problem, None);
        let (tx, rx) = mpsc::sync_channel(16);
        // Tiles of 4 pixels: two across.
        load(&images[0], 4, &tx, &|| {});
        let (tiles, done) = drain(&rx);
        assert_eq!(done, Ok(None));
        assert_eq!(tiles.len(), 2);
        assert_eq!((tiles[0].1, tiles[0].2), (Point::new(892.0, 500.0), Point::new(900.0, 508.0)));
        assert_eq!((tiles[1].1, tiles[1].2), (Point::new(892.0, 508.0), Point::new(900.0, 512.0)));
        // The second tile starts at column 4; its first row is row 0.
        assert_eq!(tiles[1].0.size, [2, 4]);
        assert_eq!(tiles[1].0.pixels[0], Color32::from_rgb(4, 0, 7));
        assert_eq!(tiles[1].0.pixels[7], Color32::from_rgb(5, 3, 7));
    }

    /// The window's own path, with no GPU: the toggle starts the load, the
    /// frames take the tiles, and the picture is painted where the camera
    /// puts its world rectangle, tinted by the opacity.
    #[test]
    fn the_toggle_loads_the_picture_and_paints_it_through_the_camera() {
        let tmp = TempDir::new("aerial-window");
        // E 500..512, N 892..900.
        write_picture(tmp.path(), "site", 6, 4, "2\n0\n0\n-2\n501\n899\n");
        let view = AlignmentView {
            name: "A".into(),
            layers: vec![Layer::Images { images: plan_images::list(tmp.path()) }],
            elements: Vec::new(),
            labels: Vec::new(),
            can_edit: false,
            message: None,
            warnings: Vec::new(),
        };
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let cam = Camera { center: Point::new(896.0, 506.0), scale: 10.0 };
        let ctx = egui::Context::default();
        let mut aerial = Aerial::default();
        let mut frame = |aerial: &mut Aerial| {
            let mut output = ctx.run_ui(egui::RawInput { screen_rect: Some(rect), ..Default::default() }, |ui| {
                aerial.update(ui.ctx(), &view, None);
                aerial.paint(ui.painter(), rect, &cam);
            });
            // No GPU takes the uploads here.
            output.textures_delta.clear();
            output
        };
        let images = |output: &egui::FullOutput| -> Vec<Rect> {
            output
                .shapes
                .iter()
                .filter(|clipped| matches!(clipped.shape.texture_id(), egui::TextureId::Managed(id) if id != 0))
                .map(|clipped| clipped.shape.visual_bounding_rect())
                .collect()
        };
        assert!(images(&frame(&mut aerial)).is_empty(), "off: nothing is loaded or drawn");
        assert!(aerial.loaded.is_none());
        aerial.on = true;
        let mut output = frame(&mut aerial);
        assert!(aerial.busy(), "loading");
        for _ in 0..2000 {
            if !aerial.busy() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
            output = frame(&mut aerial);
        }
        assert!(matches!(aerial.loaded.as_ref().unwrap().status, Status::Ready(None)));
        output = frame(&mut aerial);
        // 12 m x 8 m at 10 points a metre, centred: north up, east right.
        assert_eq!(images(&output), [Rect::from_min_max(pos2(340.0, 260.0), pos2(460.0, 340.0))]);
        // Off again hides it and keeps the tiles for the next time.
        aerial.on = false;
        assert!(images(&frame(&mut aerial)).is_empty());
        assert_eq!(aerial.loaded.as_ref().unwrap().tiles.len(), 1);
    }

    #[test]
    fn a_file_that_is_no_picture_fails_with_its_path() {
        let tmp = TempDir::new("aerial-bad");
        write_picture(tmp.path(), "site", 2, 2, "1\n0\n0\n-1\n0\n0\n");
        std::fs::write(tmp.path().join("imagery/site.png"), b"not a png").unwrap();
        let (tx, rx) = mpsc::sync_channel(4);
        load(&plan_images::list(tmp.path())[0], 64, &tx, &|| {});
        let (tiles, done) = drain(&rx);
        assert!(tiles.is_empty());
        assert!(done.unwrap_err().contains("site.png"));
    }

    #[test]
    fn the_choice_defaults_to_the_best_cover_and_follows_the_pick() {
        let tmp = TempDir::new("aerial-choice");
        // 'near' covers E 0..100, N 0..100; 'wide' covers E 0..1000, N -900..100.
        write_picture(tmp.path(), "near", 10, 10, "10\n0\n0\n-10\n5\n95\n");
        write_picture(tmp.path(), "wide", 10, 10, "100\n0\n0\n-100\n50\n50\n");
        write_picture(tmp.path(), "skewed", 10, 10, "10\n1\n-1\n-10\n5\n95\n");
        let images = plan_images::list(tmp.path());
        let mut aerial = Aerial::default();
        assert!(!aerial.on, "off until asked for");
        assert_eq!(aerial.opacity, DEFAULT_OPACITY);
        // The alignment runs out of 'near' and stays inside 'wide'.
        let bounds = Some((Point::new(10.0, 10.0), Point::new(90.0, 400.0)));
        assert_eq!(aerial.current(&images, bounds).unwrap().name, "wide");
        // Inside both: the finer picture.
        let inside = Some((Point::new(10.0, 10.0), Point::new(90.0, 90.0)));
        assert_eq!(aerial.current(&images, inside).unwrap().name, "near");
        aerial.choose("WIDE");
        assert_eq!(aerial.current(&images, inside).unwrap().name, "wide");
        // A skewed picture can be picked, to read why it is not shown.
        aerial.choose("skewed");
        assert!(aerial.current(&images, inside).unwrap().problem.is_some());
        // A pick the project no longer has falls back to the default.
        aerial.choose("gone");
        assert_eq!(aerial.current(&images, inside).unwrap().name, "near");
    }
}
