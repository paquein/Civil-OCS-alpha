// SPDX-License-Identifier: LGPL-2.1-or-later
//! Project data when a write fails partway (#2503, Hunt 44).
//!
//! A disk cannot be filled in a test, so each check runs in a child of this
//! test binary under `ulimit -f`: a write past the limit fails with EFBIG,
//! as a write to a full disk fails with ENOSPC. The child asserts the file
//! it tried to replace is still there, whole; the parent checks the child
//! ran and passed.
//!
//! A file written with `fs::write` is truncated before the failing write,
//! so a full disk left it half written and the old record was gone. Every
//! project-data writer now goes through `project::write_atomic` (temp file
//! beside it, synced, renamed over the old one), which these checks hold to.

use std::path::Path;
use std::process::{Command, Output};

use civil_engine::corridor::Side;
use civil_engine::project::Project;
use civil_engine::subassembly::{
    AssemblyFile, LinkTemplate, Mark, ParamValue, PCode, PCodeLibrary, Piece, PointTemplate, RuleTemplate, Subassembly,
    ASSEMBLY_VERSION, VERSION,
};
use civil_engine::test_support::TempDir;

/// The file-size limit the child runs under, in KiB (`ulimit -f` is in
/// 1024-byte blocks).
const LIMIT_KIB: &str = "16";

/// Run `test` in this binary, alone and ignored from the normal run, with a
/// file-size limit so writes past it fail.
fn run_limited(test: &str) -> Output {
    run_limited_dir(test, None)
}

/// [`run_limited`], handing the child a prepared folder (used when the
/// fixture itself is larger than the limit).
fn run_limited_dir(test: &str, dir: Option<&Path>) -> Output {
    let exe = std::env::current_exe().expect("the test binary's own path");
    let mut command = Command::new("bash");
    command
        .arg("-c")
        .arg(format!("ulimit -f {LIMIT_KIB}; trap '' XFSZ; exec \"$0\" \"$@\""))
        .arg(exe)
        .arg(test)
        .args(["--exact", "--ignored", "--nocapture"])
        .env("CIVIL_WRITE_LIMIT_TEST", "1");
    if let Some(dir) = dir {
        command.env("CIVIL_WRITE_LIMIT_DIR", dir);
    }
    command.output().expect("run the limited child")
}

/// The child passed, and it really ran (a filter that matches nothing still
/// exits 0 in the test harness).
fn assert_child_ran(out: &Output) {
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "the limited child failed:\n{text}");
    assert!(text.contains("1 passed"), "the limited child did not run its check:\n{text}");
}

/// Whether this is the child run; the checks do nothing in a normal
/// `cargo test -- --ignored`.
fn limited() -> bool {
    std::env::var_os("CIVIL_WRITE_LIMIT_TEST").is_some()
}

/// The temp files a failed writer left in `dir`.
fn temp_files(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".tmp"))
        .collect()
}

/// Text longer than the child's whole file limit.
fn too_long() -> String {
    "X".repeat(64 * 1024)
}

fn point(name: &str, code: &str, rule: RuleTemplate) -> PointTemplate {
    PointTemplate { rme: Vec::new(),
        name: name.to_owned(),
        codes: vec![code.to_owned()],
        line_by_name: false,
        from: None,
        rule,
        reverse: false,
        superelevation: false,
        shoulder: false,
        target: None,
        elevation_target: None,
        mark: Mark::Always,
        auxiliary: false,
    }
}

/// A valid one-point piece, for the save and copy checks.
fn lane(name: &str) -> Subassembly {
    Subassembly {
        version: VERSION,
        name: name.to_owned(),
        side: Side::Right,
        parameters: Vec::new(),
        targets: Vec::new(),
        geometry: Vec::new(),
        points: vec![point(
            "EOP",
            "EOP",
            RuleTemplate::WidthSlope { width: ParamValue::Number(3.5), slope: ParamValue::Number(-2.0) },
        )],
        links: vec![LinkTemplate { rme: Vec::new(),
            from: "Origin".to_owned(),
            to: "EOP".to_owned(),
            codes: vec!["TOP".to_owned()],
            mark: Mark::Always,
            auxiliary: false,
        }],
        shapes: Vec::new(),
        logic: None,
    }
}

fn road(name: &str) -> AssemblyFile {
    AssemblyFile {
        version: ASSEMBLY_VERSION,
        name: name.to_owned(),
        pieces: vec![Piece { subassembly: "Lane".to_owned(), side: None, attach: None, values: Vec::new(), mirror: false }],
    }
}

// --------------------------------------------------------------- checks

#[test]
fn a_library_save_under_a_full_disk_keeps_the_old_file() {
    assert_child_ran(&run_limited("limited_library_save_keeps_the_old_file"));
}

#[test]
#[ignore = "run by a_library_save_under_a_full_disk_keeps_the_old_file, with a file-size limit"]
fn limited_library_save_keeps_the_old_file() {
    if !limited() {
        return;
    }
    let dir = TempDir::new("write-limit-library");
    let path = dir.path().join("codes.json");
    PCodeLibrary::default().save(&path).expect("the old library saves");
    let old = std::fs::read(&path).unwrap();
    let mut big = PCodeLibrary::default();
    big.points.push(PCode { name: too_long(), side: true });
    let err = big.save(&path).expect_err("the write past the limit fails");
    assert!(err.0.contains("Cannot write"), "{err}");
    assert_eq!(std::fs::read(&path).unwrap(), old, "the old library is still there, whole");
    assert!(temp_files(dir.path()).is_empty(), "{:?}", temp_files(dir.path()));
}

#[test]
fn a_subassembly_save_under_a_full_disk_keeps_the_old_file() {
    assert_child_ran(&run_limited("limited_subassembly_save_keeps_the_old_file"));
}

#[test]
#[ignore = "run by a_subassembly_save_under_a_full_disk_keeps_the_old_file, with a file-size limit"]
fn limited_subassembly_save_keeps_the_old_file() {
    if !limited() {
        return;
    }
    let dir = TempDir::new("write-limit-suba");
    let path = dir.path().join("Lane.json");
    lane("Lane").save(&path).expect("the old piece saves");
    let old = std::fs::read(&path).unwrap();
    let err = lane(&too_long()).save(&path).expect_err("the write past the limit fails");
    assert!(err.0.contains("Cannot write"), "{err}");
    assert_eq!(std::fs::read(&path).unwrap(), old, "the old piece is still there, whole");
    assert!(temp_files(dir.path()).is_empty(), "{:?}", temp_files(dir.path()));
}

#[test]
fn an_assembly_save_under_a_full_disk_keeps_the_old_file() {
    assert_child_ran(&run_limited("limited_assembly_save_keeps_the_old_file"));
}

#[test]
#[ignore = "run by an_assembly_save_under_a_full_disk_keeps_the_old_file, with a file-size limit"]
fn limited_assembly_save_keeps_the_old_file() {
    if !limited() {
        return;
    }
    let dir = TempDir::new("write-limit-assembly");
    let path = dir.path().join("Road.json");
    road("Road").save(&path).expect("the old assembly saves");
    let old = std::fs::read(&path).unwrap();
    let err = road(&too_long()).save(&path).expect_err("the write past the limit fails");
    assert!(err.0.contains("Cannot write"), "{err}");
    assert_eq!(std::fs::read(&path).unwrap(), old, "the old assembly is still there, whole");
    assert!(temp_files(dir.path()).is_empty(), "{:?}", temp_files(dir.path()));
}

#[test]
fn save_to_project_under_a_full_disk_keeps_the_old_copy() {
    // The library's assembly parses (its content is the same as the copy's)
    // but is larger than the child's whole file limit; that file is built
    // here, where there is no limit, and the child only writes the copy.
    let root = TempDir::new("write-limit-copy");
    let library = root.path().join("library");
    std::fs::create_dir_all(library.join("assemblies")).unwrap();
    road("Road").save(&library.join("assemblies").join("Road.json")).unwrap();
    lane("Lane").save(&library.join("Lane.json")).unwrap();
    let mut big = std::fs::read_to_string(library.join("assemblies").join("Road.json")).unwrap();
    big.push_str(&" ".repeat(64 * 1024));
    std::fs::write(library.join("assemblies").join("Road.json"), big).unwrap();

    let pdir = root.path().join("P");
    std::fs::create_dir_all(pdir.join("composer").join("assemblies")).unwrap();
    let copy = pdir.join("composer").join("assemblies").join("Road.json");
    road("Road").save(&copy).unwrap();
    let old = std::fs::read(&copy).unwrap();

    assert_child_ran(&run_limited_dir("limited_save_to_project_keeps_the_old_copy", Some(root.path())));
    assert_eq!(std::fs::read(&copy).unwrap(), old, "the project copy is still there, whole");
    assert!(temp_files(copy.parent().unwrap()).is_empty(), "{:?}", temp_files(copy.parent().unwrap()));
}

#[test]
#[ignore = "run by save_to_project_under_a_full_disk_keeps_the_old_copy, with a file-size limit"]
fn limited_save_to_project_keeps_the_old_copy() {
    if !limited() {
        return;
    }
    let root = std::path::PathBuf::from(std::env::var_os("CIVIL_WRITE_LIMIT_DIR").expect("the parent's fixture folder"));
    let root = Path::new(&root);
    let p = Project::new("P", root.join("P"));
    let err = p.save_assembly_copy(&root.join("library"), "Road").expect_err("the copy past the limit fails");
    assert!(err.0.contains("Cannot write"), "{err}");
}
