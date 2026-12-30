// SPDX-License-Identifier: GPL-3.0-only
//! One editor window opening another, so the user gets from the corridor
//! being edited to its cross sections, from a wrong lane in the Section
//! Viewer to the corridor that makes it, and from the alignment to its
//! superelevation, without going back to OCS for a ribbon button. The new
//! window is its own process, as when OCS starts it, and the buttons carry
//! the ribbon's names (docs/ux-findability.md, B5).

use std::path::Path;
use std::process::{Command, Stdio};

/// `civil-editor --sections --project <folder> --open <alignment> [--station
/// <sta>]`: the Section Viewer, as `RD_SECTIONWINDOW` starts it.
pub fn section_viewer_command(program: &Path, project: &Path, alignment: &str, station: Option<f64>) -> Command {
    let mut cmd = Command::new(program);
    cmd.arg("--sections").arg("--project").arg(project).arg("--open").arg(alignment);
    if let Some(s) = station {
        cmd.arg("--station").arg(format!("{s:.3}"));
    }
    quiet(cmd)
}

/// `civil-editor --composer --tab corridor --corridor <name> [--station
/// <sta>] --project <folder>`: the composer on a corridor, the region at
/// the station selected, as `RD_CORREDIT` starts it.
pub fn edit_corridor_command(program: &Path, project: &Path, corridor: &str, station: Option<f64>) -> Command {
    let mut cmd = Command::new(program);
    cmd.arg("--composer").arg("--tab").arg("corridor").arg("--corridor").arg(corridor);
    if let Some(s) = station {
        cmd.arg("--station").arg(format!("{s:.3}"));
    }
    cmd.arg("--project").arg(project);
    quiet(cmd)
}

/// `civil-editor --superelevation --project <folder> --open <alignment>`:
/// the superelevation window, as `RD_SUPERWINDOW` starts it.
pub fn superelevation_command(program: &Path, project: &Path, alignment: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.arg("--superelevation").arg("--project").arg(project).arg("--open").arg(alignment);
    quiet(cmd)
}

/// `civil-editor <project> <alignment> [--profile]`: the alignment and
/// profile window, as `RD_ALIGNWINDOW` and `RD_PROFWINDOW` start it.
pub fn editor_command(program: &Path, project: &Path, alignment: &str, profile: bool) -> Command {
    let mut cmd = Command::new(program);
    cmd.arg(project).arg(alignment);
    if profile {
        cmd.arg("--profile");
    }
    quiet(cmd)
}

/// `civil-editor --drainage --project <folder> --open <alignment>`: the
/// road drainage window, as `RD_DRAINAGE` starts it.
pub fn drainage_command(program: &Path, project: &Path, alignment: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.arg("--drainage").arg("--project").arg(project).arg("--open").arg(alignment);
    quiet(cmd)
}

/// The window reads nothing from, and writes nothing to, this one's streams.
fn quiet(mut cmd: Command) -> Command {
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    cmd
}

/// Whether windows may be started: never from a test build, and not with
/// `CIVIL_NO_OPEN` set (the plugin's own gate).
fn may_open() -> bool {
    !cfg!(test) && std::env::var_os("CIVIL_NO_OPEN").is_none_or(|v| v.is_empty())
}

/// Start `build(<this program>)` as its own process. `window` is the
/// window's name with its article ("the Section Viewer"), `on` what it opens
/// on. Returns what to tell the user.
fn open(window: &str, on: &str, build: impl FnOnce(&Path) -> Command) -> Result<String, String> {
    let name = window.strip_prefix("the ").unwrap_or(window);
    if !may_open() {
        return Ok(format!("{name} not opened (CIVIL_NO_OPEN): {on}"));
    }
    let program = std::env::current_exe().map_err(|e| format!("Cannot open {window}: {e}"))?;
    let mut child = build(&program).spawn().map_err(|e| format!("Cannot open {window}: {e}"))?;
    // Reap it, so it does not linger as a zombie of this window.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(format!("Opened {window} on {on}"))
}

fn at(station: Option<f64>) -> String {
    station.map(|s| format!(" at station {}", civil_engine::format::format_station(s, 2))).unwrap_or_default()
}

/// Open the Section Viewer on `alignment` of the project in `project`, its
/// cut line at `station`. Returns what to tell the user.
pub fn open_section_viewer(project: &Path, alignment: &str, station: Option<f64>) -> Result<String, String> {
    open("the Section Viewer", &format!("'{alignment}'{}", at(station)), |program| section_viewer_command(program, project, alignment, station))
}

/// Open the composer on `corridor` (Edit Corridor), the region holding
/// `station` selected. Returns what to tell the user.
pub fn open_edit_corridor(project: &Path, corridor: &str, station: Option<f64>) -> Result<String, String> {
    open("Edit Corridor", &format!("'{corridor}'{}", at(station)), |program| edit_corridor_command(program, project, corridor, station))
}

/// Open the superelevation window on `alignment` (Edit Superelevation).
/// Returns what to tell the user.
pub fn open_superelevation(project: &Path, alignment: &str) -> Result<String, String> {
    open("Edit Superelevation", &format!("'{alignment}'"), |program| superelevation_command(program, project, alignment))
}

/// Open the alignment and profile window on `alignment` (Edit Alignment,
/// or Edit Profile with `profile`). Returns what to tell the user.
pub fn open_editor(project: &Path, alignment: &str, profile: bool) -> Result<String, String> {
    let window = if profile { "Edit Profile" } else { "Edit Alignment" };
    open(window, &format!("'{alignment}'"), |program| editor_command(program, project, alignment, profile))
}

/// Open the road drainage window on `alignment` (Road Drainage). Returns
/// what to tell the user.
pub fn open_drainage(project: &Path, alignment: &str) -> Result<String, String> {
    open("Road Drainage", &format!("'{alignment}'"), |program| drainage_command(program, project, alignment))
}

/// The windows on one alignment, named as their ribbon buttons, in the
/// order of the work. Every window's title bar offers the others in one
/// **Open** menu (2026-11-24 UX pass), so no window is a dead end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sibling {
    Alignment,
    Profile,
    Superelevation,
    Corridor,
    Sections,
    Drainage,
}

impl Sibling {
    pub const ALL: [Sibling; 6] = [Sibling::Alignment, Sibling::Profile, Sibling::Superelevation, Sibling::Corridor, Sibling::Sections, Sibling::Drainage];

    /// The ribbon label of the button that opens it.
    pub fn label(self) -> &'static str {
        match self {
            Sibling::Alignment => "Edit Alignment",
            Sibling::Profile => "Edit Profile",
            Sibling::Superelevation => "Edit Superelevation",
            Sibling::Corridor => "Edit Corridor",
            Sibling::Sections => "Section Viewer",
            Sibling::Drainage => "Road Drainage",
        }
    }
}

/// The entries of the Open menu of a window that is itself `me` (a window
/// showing both the alignment and its profile lists neither): every other
/// sibling, in order.
pub fn siblings(me: &[Sibling]) -> Vec<Sibling> {
    Sibling::ALL.into_iter().filter(|s| !me.contains(s)).collect()
}

/// Open `window` on `alignment`. Edit Corridor opens the first corridor of
/// the alignment (`corridor`), at `station` when the caller has one.
pub fn open_sibling(window: Sibling, project: &Path, alignment: &str, corridor: Option<&str>, station: Option<f64>) -> Result<String, String> {
    match window {
        Sibling::Alignment => open_editor(project, alignment, false),
        Sibling::Profile => open_editor(project, alignment, true),
        Sibling::Superelevation => open_superelevation(project, alignment),
        Sibling::Corridor => match corridor {
            Some(name) => open_edit_corridor(project, name, station),
            None => Err(format!("No corridor on '{alignment}' to open")),
        },
        Sibling::Sections => open_section_viewer(project, alignment, station),
        Sibling::Drainage => open_drainage(project, alignment),
    }
}

/// The corridors on `alignment`, by name: what Edit Corridor can open.
pub fn corridors_on(project: &civil_engine::project::Project, alignment: &str) -> Vec<String> {
    project.corridors().into_iter().filter(|c| c.alignment.eq_ignore_ascii_case(alignment)).map(|c| c.name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(cmd: &Command) -> Vec<String> {
        cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn the_section_viewer_starts_on_the_alignment_and_station() {
        let cmd = section_viewer_command(Path::new("/cfg/civil-editor"), Path::new("/p/My Job"), "Main Road", Some(45.5));
        assert_eq!(args(&cmd), ["--sections", "--project", "/p/My Job", "--open", "Main Road", "--station", "45.500"]);
        let cmd = section_viewer_command(Path::new("/cfg/civil-editor"), Path::new("/p/My Job"), "Main Road", None);
        assert_eq!(cmd.get_args().count(), 5);
        // A test build never starts a window.
        assert!(open_section_viewer(Path::new("/p/My Job"), "Main Road", Some(10.0)).unwrap().contains("not opened"));
    }

    /// The same command lines the plugin's `RD_CORREDIT` and
    /// `RD_SUPERWINDOW` start, and `main.rs` parses them.
    #[test]
    fn edit_corridor_and_superelevation_start_as_the_ribbon_starts_them() {
        let cmd = edit_corridor_command(Path::new("/cfg/civil-editor"), Path::new("/p/My Job"), "Main Road Corridor", Some(120.0));
        let got = args(&cmd);
        assert_eq!(got, ["--composer", "--tab", "corridor", "--corridor", "Main Road Corridor", "--station", "120.000", "--project", "/p/My Job"]);
        assert!(matches!(crate::parse_args(got), Ok(crate::Parsed::Run(_))), "main.rs refuses the Edit Corridor line");
        let cmd = edit_corridor_command(Path::new("/cfg/civil-editor"), Path::new("/p/My Job"), "C", None);
        assert_eq!(args(&cmd), ["--composer", "--tab", "corridor", "--corridor", "C", "--project", "/p/My Job"]);
        let cmd = superelevation_command(Path::new("/cfg/civil-editor"), Path::new("/p/My Job"), "Main Road");
        let got = args(&cmd);
        assert_eq!(got, ["--superelevation", "--project", "/p/My Job", "--open", "Main Road"]);
        assert!(matches!(crate::parse_args(got), Ok(crate::Parsed::Run(_))), "main.rs refuses the superelevation line");
        let cmd = section_viewer_command(Path::new("/cfg/civil-editor"), Path::new("/p/My Job"), "Main Road", Some(1.0));
        assert!(matches!(crate::parse_args(args(&cmd)), Ok(crate::Parsed::Run(_))), "main.rs refuses the Section Viewer line");
        // A test build never starts a window, and says what it would open.
        let said = open_edit_corridor(Path::new("/p/My Job"), "Main Road Corridor", Some(120.0)).unwrap();
        assert_eq!(said, "Edit Corridor not opened (CIVIL_NO_OPEN): 'Main Road Corridor' at station 0+120.00");
        assert_eq!(open_superelevation(Path::new("/p/My Job"), "Main Road").unwrap(), "Edit Superelevation not opened (CIVIL_NO_OPEN): 'Main Road'");
    }

    #[test]
    fn the_open_menu_lists_every_other_window_in_the_order_of_the_work() {
        let labels = |me: &[Sibling]| -> Vec<&'static str> { siblings(me).into_iter().map(Sibling::label).collect() };
        assert_eq!(labels(&[]), ["Edit Alignment", "Edit Profile", "Edit Superelevation", "Edit Corridor", "Section Viewer", "Road Drainage"]);
        assert_eq!(labels(&[Sibling::Sections]), ["Edit Alignment", "Edit Profile", "Edit Superelevation", "Edit Corridor", "Road Drainage"]);
        // The alignment and profile window is both of its entries.
        assert_eq!(labels(&[Sibling::Alignment, Sibling::Profile]), ["Edit Superelevation", "Edit Corridor", "Section Viewer", "Road Drainage"]);
    }

    #[test]
    fn the_editor_and_drainage_windows_start_as_their_commands_do() {
        let program = Path::new("/bin/civil-editor");
        let project = Path::new("/p/My Job");
        assert_eq!(args(&editor_command(program, project, "Main Road", false)), ["/p/My Job", "Main Road"]);
        assert_eq!(args(&editor_command(program, project, "Main Road", true)), ["/p/My Job", "Main Road", "--profile"]);
        assert_eq!(args(&drainage_command(program, project, "Main Road")), ["--drainage", "--project", "/p/My Job", "--open", "Main Road"]);
        // A test build opens nothing; Edit Corridor with no corridor says why.
        assert!(open_sibling(Sibling::Corridor, project, "Main Road", None, None).unwrap_err().contains("No corridor"));
        assert!(open_sibling(Sibling::Drainage, project, "Main Road", None, None).unwrap().contains("not opened"));
    }
}
