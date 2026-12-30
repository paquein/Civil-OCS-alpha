// SPDX-License-Identifier: GPL-3.0-only
//! The project's aerial pictures (`RD_IMAGERY`), as the alignment window's
//! image layer lists them: `<project>/imagery/<name>.json` names the image
//! file and its size, and the world file beside the image (`.pgw`, `.jgw`)
//! places it. Nothing here decodes a picture; the window does that.
//!
//! A world file has six lines: pixel width, two rotation terms, pixel
//! height (negative, rows run south), then the easting and northing of the
//! **centre** of the upper-left pixel. The placement's corners are the
//! outer pixel edges, half a pixel out from that centre.

use std::path::{Path, PathBuf};

use crate::view::ImagePlacement;
use crate::Point;

/// A world file's six numbers, in file order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldFile {
    /// Metres per pixel east (line 1).
    pub dx: f64,
    /// Rotation terms (lines 2 and 3); 0 for a north-up picture.
    pub ry: f64,
    pub rx: f64,
    /// Metres per pixel north (line 4); negative for a north-up picture.
    pub dy: f64,
    /// Easting and northing of the upper-left pixel's centre (lines 5, 6).
    pub x_center: f64,
    pub y_center: f64,
}

impl WorldFile {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut v = [0.0_f64; 6];
        let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
        for (i, slot) in v.iter_mut().enumerate() {
            let line = lines.next().ok_or_else(|| format!("the world file has {i} numbers, not 6"))?;
            *slot = line
                .replace(',', ".")
                .parse::<f64>()
                .ok()
                .filter(|x| x.is_finite())
                .ok_or_else(|| format!("line {} of the world file is not a number: '{line}'", i + 1))?;
        }
        Ok(Self { dx: v[0], ry: v[1], rx: v[2], dy: v[3], x_center: v[4], y_center: v[5] })
    }

    /// The placement: the upper-left pixel's outer corner (northing,
    /// easting), the pixel size (east, north), both positive, and the turn
    /// about that corner in radians, counter-clockwise (a picture whose
    /// position was corrected with `RD_IMAGERYADJUST`; 0 when north-up).
    /// A skewed or mirrored picture is refused.
    pub fn place(&self) -> Result<(Point, f64, f64, f64), String> {
        let turn = self.ry.atan2(self.dx);
        let (pe, pn) = (self.dx.hypot(self.ry), self.rx.hypot(self.dy));
        if !(pe > 0.0 && pn > 0.0) {
            return Err("the world file's pixel size is 0".to_owned());
        }
        // A row runs along the turned east, a column along the turned south.
        let (sin, cos) = turn.sin_cos();
        if (self.rx - pn * sin).abs() > 1e-9 * pn || (self.dy + pn * cos).abs() > 1e-9 * pn {
            return Err("the picture is skewed or mirrored (its world file's rows and columns are not square); only north-up or turned pictures are shown".to_owned());
        }
        let x = self.x_center - 0.5 * self.dx - 0.5 * self.rx;
        let y = self.y_center - 0.5 * self.ry - 0.5 * self.dy;
        let turn = if turn.abs() < 1e-12 { 0.0 } else { turn };
        Ok((Point::new(y, x), pe, pn, turn))
    }
}

/// The world file beside an image: `.pgw` for PNG, `.jgw` for JPEG.
pub fn world_file_path(image: &Path) -> PathBuf {
    let ext = image.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    image.with_extension(if ext == "png" { "pgw" } else { "jgw" })
}

/// Every picture of the project, by name. A picture that cannot be placed
/// (no world file, a skewed one, a sidecar that doesn't read) is listed
/// with [`ImagePlacement::problem`] set, so the window can say why.
pub fn list(project_dir: &Path) -> Vec<ImagePlacement> {
    let dir = project_dir.join("imagery");
    let Ok(entries) = std::fs::read_dir(&dir) else { return Vec::new() };
    let mut out: Vec<ImagePlacement> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("json")))
        .map(|json| placement(&dir, &json))
        .collect();
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.name.cmp(&b.name)));
    out
}

fn placement(dir: &Path, json: &Path) -> ImagePlacement {
    let stem = json.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut out = ImagePlacement {
        name: stem.clone(),
        path: dir.join(format!("{stem}.png")),
        lower_left: Point::new(0.0, 0.0),
        upper_right: Point::new(0.0, 0.0),
        pixel_e: 0.0,
        pixel_n: 0.0,
        turn: 0.0,
        problem: None,
    };
    let read = || -> Result<(String, String, f64, f64), String> {
        let text = std::fs::read_to_string(json).map_err(|e| format!("{}: {e}", json.display()))?;
        let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", json.display()))?;
        let image = v.get("image").and_then(|x| x.as_str()).ok_or("the picture's record names no image file")?;
        let name = v.get("name").and_then(|x| x.as_str()).unwrap_or(&stem);
        let side = |key: &str| {
            v.get(key).and_then(|x| x.as_f64()).filter(|x| *x >= 1.0).ok_or(format!("the picture's record has no {key}"))
        };
        Ok((name.to_owned(), image.to_owned(), side("width")?, side("height")?))
    };
    let (name, image, width, height) = match read() {
        Ok(found) => found,
        Err(problem) => {
            out.problem = Some(problem);
            return out;
        }
    };
    out.name = name;
    // Only a file name: the image sits beside its record.
    let image = Path::new(&image).file_name().map(PathBuf::from).unwrap_or_default();
    out.path = dir.join(image);
    let placed = || -> Result<(Point, f64, f64, f64), String> {
        if !out.path.is_file() {
            return Err(format!("{} is missing", out.path.display()));
        }
        let world = world_file_path(&out.path);
        let text = std::fs::read_to_string(&world).map_err(|e| format!("{}: {e}", world.display()))?;
        WorldFile::parse(&text)?.place()
    };
    match placed() {
        Ok((top_left, pixel_e, pixel_n, turn)) => {
            out.pixel_e = pixel_e;
            out.pixel_n = pixel_n;
            out.turn = turn;
            out.lower_left = Point::new(top_left.n - height * pixel_n, top_left.e);
            out.upper_right = Point::new(top_left.n, top_left.e + width * pixel_e);
        }
        Err(problem) => out.problem = Some(problem),
    }
    out
}

/// The picture that covers `bounds` (the alignment's world min/max) best:
/// the largest share of the bounds inside the picture, then the finer
/// pixel, then the list order. Pictures with a problem are never chosen;
/// with no bounds, or none overlapping, the first usable one is.
pub fn best_cover(images: &[ImagePlacement], bounds: Option<(Point, Point)>) -> Option<usize> {
    let cover = |image: &ImagePlacement| -> f64 {
        let Some((min, max)) = bounds else { return 0.0 };
        // A straight north-south or east-west alignment has no area: pad it.
        let (min, max) = (Point::new(min.n - 0.5, min.e - 0.5), Point::new(max.n + 0.5, max.e + 0.5));
        let dn = (max.n.min(image.upper_right.n) - min.n.max(image.lower_left.n)).max(0.0);
        let de = (max.e.min(image.upper_right.e) - min.e.max(image.lower_left.e)).max(0.0);
        dn * de / ((max.n - min.n) * (max.e - min.e))
    };
    let mut best: Option<(usize, f64, f64)> = None;
    for (i, image) in images.iter().enumerate() {
        if image.problem.is_some() {
            continue;
        }
        let (c, pixel) = (cover(image), image.pixel_e);
        let better = match best {
            None => true,
            Some((_, bc, bp)) => c > bc + 1e-9 || ((c - bc).abs() <= 1e-9 && pixel < bp),
        };
        if better {
            best = Some((i, c, pixel));
        }
    }
    best.map(|(i, _, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    /// A picture's record and world file (and an empty image file: nothing
    /// here decodes it).
    fn write_picture(project: &Path, name: &str, ext: &str, size: (u32, u32), world: &str) {
        let dir = project.join("imagery");
        std::fs::create_dir_all(&dir).unwrap();
        let image = format!("{name}.{ext}");
        std::fs::write(dir.join(&image), b"").unwrap();
        std::fs::write(world_file_path(&dir.join(&image)), world).unwrap();
        let json = serde_json::json!({"name": name, "image": image, "epsg": 32198, "width": size.0, "height": size.1, "res": 0.5});
        std::fs::write(dir.join(format!("{name}.json")), json.to_string()).unwrap();
    }

    #[test]
    fn world_file_parses_and_places_the_outer_corner() {
        let w = WorldFile::parse("0.5\n0.0\n0.0\n-0.5\n1000.25\n 5999.75\n").unwrap();
        assert_eq!(w, WorldFile { dx: 0.5, ry: 0.0, rx: 0.0, dy: -0.5, x_center: 1000.25, y_center: 5999.75 });
        // The centre of the upper-left pixel is half a pixel inside.
        let (top_left, pe, pn, turn) = w.place().unwrap();
        assert_eq!((top_left, pe, pn, turn), (Point::new(6000.0, 1000.0), 0.5, 0.5, 0.0));
        assert!(WorldFile::parse("1\n0\n0\n-1\n5\n").unwrap_err().contains("5 numbers"));
        assert!(WorldFile::parse("1\n0\nx\n-1\n5\n6\n").unwrap_err().contains("line 3"));
    }

    #[test]
    fn turned_pictures_are_placed_and_skewed_or_mirrored_ones_refused() {
        // Turned 0.3 rad counter-clockwise, 0.5 m pixels.
        let (sin, cos) = (0.3_f64.sin() * 0.5, 0.3_f64.cos() * 0.5);
        let turned = WorldFile::parse(&format!("{cos}\n{sin}\n{sin}\n{}\n100\n200\n", -cos)).unwrap();
        let (top_left, pe, pn, turn) = turned.place().unwrap();
        assert!((pe - 0.5).abs() < 1e-12 && (pn - 0.5).abs() < 1e-12 && (turn - 0.3).abs() < 1e-12);
        assert!((top_left.e - (100.0 - 0.5 * cos - 0.5 * sin)).abs() < 1e-9 && (top_left.n - (200.0 - 0.5 * sin + 0.5 * cos)).abs() < 1e-9);
        let skewed = WorldFile::parse("0.5\n0.01\n-0.01\n-0.5\n0\n0").unwrap();
        assert!(skewed.place().unwrap_err().contains("skewed or mirrored"));
        let south_up = WorldFile::parse("0.5\n0\n0\n0.5\n0\n0").unwrap();
        assert!(south_up.place().unwrap_err().contains("skewed or mirrored"));
    }

    #[test]
    fn lists_the_projects_pictures_with_their_extents() {
        let tmp = TempDir::new("plan-images");
        assert!(list(tmp.path()).is_empty(), "no imagery folder");
        write_picture(tmp.path(), "site", "png", (200, 100), "0.5\n0\n0\n-0.5\n1000.25\n5999.75\n");
        write_picture(tmp.path(), "Turned", "jpg", (10, 10), "0.5\n0.1\n-0.1\n-0.5\n0\n0\n");
        std::fs::write(tmp.path().join("imagery/broken.json"), "{").unwrap();
        let images = list(tmp.path());
        assert_eq!(images.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["broken", "site", "Turned"]);
        let site = &images[1];
        assert_eq!(site.problem, None);
        assert_eq!(site.path, tmp.path().join("imagery/site.png"));
        // 200 x 100 pixels of 0.5 m: 100 m east, 50 m south of the corner.
        assert_eq!(site.lower_left, Point::new(5950.0, 1000.0));
        assert_eq!(site.upper_right, Point::new(6000.0, 1100.0));
        assert_eq!((site.pixel_e, site.pixel_n), (0.5, 0.5));
        assert!(images[0].problem.is_some());
        assert!(images[2].problem.as_deref().unwrap().contains("skewed"));
        assert_eq!(world_file_path(Path::new("a/b.JPG")), Path::new("a/b.jgw"));
    }

    #[test]
    fn a_missing_world_file_is_a_problem_not_a_guess() {
        let tmp = TempDir::new("plan-images-noworld");
        write_picture(tmp.path(), "site", "png", (4, 4), "1\n0\n0\n-1\n0\n0\n");
        std::fs::remove_file(tmp.path().join("imagery/site.pgw")).unwrap();
        assert!(list(tmp.path())[0].problem.as_deref().unwrap().contains("site.pgw"));
    }

    fn image(name: &str, ll: (f64, f64), ur: (f64, f64), pixel: f64) -> ImagePlacement {
        ImagePlacement {
            name: name.into(),
            path: PathBuf::from(format!("{name}.png")),
            lower_left: Point::new(ll.0, ll.1),
            upper_right: Point::new(ur.0, ur.1),
            pixel_e: pixel,
            pixel_n: pixel,
            turn: 0.0,
            problem: None,
        }
    }

    #[test]
    fn the_default_picture_covers_the_alignment_best() {
        let bounds = Some((Point::new(0.0, 0.0), Point::new(100.0, 400.0)));
        let half = image("half", (-10.0, -10.0), (110.0, 200.0), 0.1);
        let whole = image("whole", (-10.0, -10.0), (110.0, 410.0), 1.0);
        let fine = image("fine", (-50.0, -50.0), (500.0, 500.0), 0.25);
        let far = image("far", (9000.0, 9000.0), (9100.0, 9100.0), 0.1);
        assert_eq!(best_cover(&[half.clone(), whole.clone()], bounds), Some(1));
        // Equal cover: the finer pixel wins.
        assert_eq!(best_cover(&[half.clone(), whole.clone(), fine.clone()], bounds), Some(2));
        // Nothing overlaps, or nothing to cover: the first usable picture.
        assert_eq!(best_cover(&[far.clone()], bounds), Some(0));
        assert_eq!(best_cover(&[whole.clone(), half.clone()], None), Some(1), "finer pixel on a tie");
        let mut bad = fine.clone();
        bad.problem = Some("rotated".into());
        assert_eq!(best_cover(&[bad.clone(), half.clone()], bounds), Some(1));
        assert_eq!(best_cover(&[bad], bounds), None);
        assert_eq!(best_cover(&[], bounds), None);
        // A due-north alignment (no width) still picks the picture it lies in.
        let line = Some((Point::new(0.0, 50.0), Point::new(100.0, 50.0)));
        assert_eq!(best_cover(&[far, half], line), Some(1));
    }
}
