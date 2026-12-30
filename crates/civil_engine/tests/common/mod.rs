// SPDX-License-Identifier: LGPL-2.1-or-later
//! Helpers shared by the integration tests.

use civil_engine::project::Project;
use civil_engine::test_support::TempDir;

/// A fresh project folder for one test. It is removed when the test's thread
/// ends, even after a panic; the folder takes a per-call number as well as
/// the tag and pid, so tests that happen to use the same tag (they run in
/// parallel) never share a folder.
pub fn temp(tag: &str) -> Project {
    let root = TempDir::new(&format!("engine-{tag}"));
    Project::new("P", root.path())
}
