// SPDX-License-Identifier: GPL-3.0-or-later
//! Test helpers: temporary folders and a small ZIP builder.
//!
//! Test helpers used to create a folder under the system temp dir and remove
//! it at the end of the test, so a test that returned early or panicked left
//! its folder behind. [`TempDir`] records its folder in a thread-local
//! guard; the guard removes every folder the thread made when the thread
//! ends. The test harness runs each test on its own thread, so that is the
//! end of the test, and it happens after a panic too.
//!
//! [`zip`] builds a `.pkt` the way a writer would, so tests here and in the
//! editor's importer can read one without a Civil 3D file.
//!
//! Names are unique per process and counter, and [`std::env::temp_dir`]
//! honours `TMPDIR`.
//!
//! The module is compiled into the library because the integration tests in
//! `tests/` link the library rather than a test build of it; nothing in the
//! program uses it.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

const ZIP_LOCAL: u32 = 0x0403_4b50;
const ZIP_CENTRAL: u32 = 0x0201_4b50;
const ZIP_EOCD: u32 = 0x0605_4b50;

/// Build a minimal ZIP from (name, contents, deflated?) triples, the way a
/// writer would. Used only by tests: the importer reads such a file, and a
/// test does not need a real Civil 3D PKT.
pub fn zip(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
    use flate2::write::DeflateEncoder;
    use flate2::Compression;
    use std::io::Write;

    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data, deflate) in entries {
        let (method, body): (u16, Vec<u8>) = if *deflate {
            let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
            enc.write_all(data).unwrap();
            (8, enc.finish().unwrap())
        } else {
            (0, data.to_vec())
        };
        let local_at = out.len();
        out.extend_from_slice(&ZIP_LOCAL.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // time
        out.extend_from_slice(&0u16.to_le_bytes()); // date
        out.extend_from_slice(&0u32.to_le_bytes()); // crc
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&body);

        central.extend_from_slice(&ZIP_CENTRAL.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // made by
        central.extend_from_slice(&20u16.to_le_bytes()); // needed
        central.extend_from_slice(&0u16.to_le_bytes()); // flags
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // time
        central.extend_from_slice(&0u16.to_le_bytes()); // date
        central.extend_from_slice(&0u32.to_le_bytes()); // crc
        central.extend_from_slice(&(body.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra
        central.extend_from_slice(&0u16.to_le_bytes()); // comment
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // internal
        central.extend_from_slice(&0u32.to_le_bytes()); // external
        central.extend_from_slice(&(local_at as u32).to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let cd_at = out.len();
    out.extend_from_slice(&central);
    out.extend_from_slice(&ZIP_EOCD.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&(cd_at as u32).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

thread_local! {
    /// The folders this thread made, removed when the thread ends.
    static ROOTS: TempRoots = const { TempRoots(RefCell::new(Vec::new())) };
}

/// The thread's temp folders, removed on drop (thread exit).
struct TempRoots(RefCell<Vec<PathBuf>>);

impl Drop for TempRoots {
    fn drop(&mut self) {
        for path in self.0.get_mut().drain(..) {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

/// A fresh, empty folder under the system temp dir.
///
/// Drop this value as soon as the test no longer needs the path; the folder
/// itself is removed when the test's thread ends, so a helper may return a
/// project handle that outlives the value.
pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    /// Make a new, empty folder whose name starts with `tag`. A stale folder
    /// with the same name is left alone; the next number is tried.
    pub fn new(tag: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let base = std::env::temp_dir();
        let _ = std::fs::create_dir_all(&base);
        let path = loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = base.join(format!("civil-{tag}-{}-{n}", std::process::id()));
            match std::fs::create_dir(&path) {
                Ok(()) => break path,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("cannot create a test temp folder {}: {e}", path.display()),
            }
        };
        ROOTS.with(|roots| roots.0.borrow_mut().push(path.clone()));
        Self { path }
    }

    /// The folder itself.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// `part` inside the folder.
    pub fn join(&self, part: impl AsRef<Path>) -> PathBuf {
        self.path.join(part)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_removed_when_its_thread_ends() {
        let path = std::thread::spawn(|| {
            let dir = TempDir::new("thread-end");
            assert!(dir.path().is_dir());
            dir.path().to_path_buf()
        })
        .join()
        .unwrap();
        assert!(!path.exists(), "the thread's temp folder is gone after it ends");
    }
}

/// A synthetic utilities project (U4 tests) in `dir`: alignment `Main`
/// due east from (0, 0) to (200, 0) with a design profile `FG` (100.5
/// level), a flat ground `EG` at 100 over x −50…250, y −60…60, and three
/// networks:
///
/// - `Storm` (on `Main`): manholes S1 (20, 5), S2 (100, 5) and outfall S3
///   (180, 5); P1 S1→S2 inverts 98.0 → 97.6, P2 S2→S3 97.5 → 97.1; 600 mm
///   concrete with a 50 mm wall (OD 0.7). The material carries catalog
///   sizes 450/600/750.
/// - `Water`: nodes W1 (60, −30), W2 (60, 30), W3 (120, −30); WP1 W1→W2
///   crosses `Main` square at station 60, WP2 W2→W3 at 45° at station 90;
///   200 mm with a 10 mm wall (OD 0.22), inverts 98.8 level.
/// - `Sewer` (sanitary), well away: manholes M1 (0, 50), M2 (200, 50),
///   pipe SP1 at inverts 99.5 → 99.3 (too shallow under the ground).
pub fn utility_project(dir: &Path) {
    use crate::alignment::build::{from_pis, Pi};
    use crate::alignment::AlignmentData;
    use crate::hydraulics::pipenet::{self, Material, NetKind, PipeNetwork, PipeShape, PipeSize, StructKind};
    use crate::profile::{ProfileData, Pvi, Source};
    use crate::surface::{Definition, SurfaceData, Tin};
    use crate::Point;
    let p = crate::project::Project::new("Utilities", dir);
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 200.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    p.save_profile(&ProfileData { name: "FG".into(), alignment: "Main".into(), source: Source::Layout, pvis: vec![Pvi::new(0.0, 100.5), Pvi::new(200.0, 100.5)], ..Default::default() }).unwrap();
    let pts: Vec<(Point, f64)> = [(-60.0, -50.0), (60.0, -50.0), (60.0, 250.0), (-60.0, 250.0), (0.0, 100.0)].iter().map(|&(n, e): &(f64, f64)| (Point::new(n, e), 100.0)).collect();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    let s = SurfaceData { name: "EG".into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin };
    let path = p.surface_path("EG");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, serde_json::to_string(&s).unwrap()).unwrap();

    let mut storm = PipeNetwork { surface: "EG".into(), alignment: "Main".into(), ..Default::default() };
    if let Some(m) = storm.parts.materials.iter_mut().find(|m| m.name == "Concrete") {
        m.sizes = [(450.0, 40.0), (600.0, 50.0), (750.0, 60.0)].iter().map(|&(n, w)| PipeSize { nominal: n, inside: Some(n), outside: None, wall: Some(w) }).collect();
    }
    for (kind, x, y) in [(StructKind::Manhole, 20.0, 5.0), (StructKind::Manhole, 100.0, 5.0), (StructKind::Outfall, 180.0, 5.0)] {
        let mut s = storm.new_structure(kind, x, y);
        s.rim = 100.0;
        s.rim_auto = false;
        storm.structures.push(s);
    }
    for (from, to, a, b) in [("S1", "S2", 98.0, 97.6), ("S2", "S3", 97.5, 97.1)] {
        let mut q = storm.new_pipe(from, to);
        storm.size_pipe(&mut q, 0.6);
        q.inv_start = a;
        q.inv_end = b;
        q.locked = true;
        storm.pipes.push(q);
    }
    let mut water = PipeNetwork { kind: NetKind::Water, surface: "EG".into(), ..Default::default() };
    water.parts.materials.push(Material::plain("PVC-W", 0.010));
    for (x, y) in [(60.0, -30.0), (60.0, 30.0), (120.0, -30.0)] {
        let mut s = water.new_structure(StructKind::Junction, x, y);
        s.id = format!("W{}", water.structures.len() + 1);
        s.diameter = 0.0;
        s.rim = 100.0;
        s.rim_auto = false;
        water.structures.push(s);
    }
    for (k, (from, to)) in [("W1", "W2"), ("W2", "W3")].iter().enumerate() {
        let mut q = water.new_pipe(from, to);
        q.id = format!("WP{}", k + 1);
        q.shape = PipeShape::Circular { d: 0.2 };
        q.nominal = Some(0.2);
        q.wall = Some(0.01);
        q.inv_start = 98.8;
        q.inv_end = 98.8;
        q.locked = true;
        water.pipes.push(q);
    }
    let mut sewer = PipeNetwork { kind: NetKind::Sanitary, surface: "EG".into(), ..Default::default() };
    for (x, y) in [(0.0, 50.0), (200.0, 50.0)] {
        let mut s = sewer.new_structure(StructKind::Manhole, x, y);
        s.id = format!("M{}", sewer.structures.len() + 1);
        s.rim = 100.0;
        s.rim_auto = false;
        sewer.structures.push(s);
    }
    let mut q = sewer.new_pipe("M1", "M2");
    q.id = "SP1".into();
    q.shape = PipeShape::Circular { d: 0.3 };
    q.inv_start = 99.5;
    q.inv_end = 99.3;
    q.locked = true;
    sewer.pipes.push(q);
    for (name, net) in [("Storm", &storm), ("Water", &water), ("Sewer", &sewer)] {
        pipenet::save_network(dir, name, net).unwrap();
    }
}
