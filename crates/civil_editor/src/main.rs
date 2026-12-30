// SPDX-License-Identifier: GPL-3.0-only
//! `civil-editor`: the Civil-OCS editor's native window. It draws an
//! alignment's `AlignmentView` layers on a plan canvas with pan, wheel zoom
//! at the pointer and fit, an element table linked to the plan, and PI grip
//! editing with undo and redo; Save writes the project after a review. The
//! profile pane shows the alignment's existing ground and design profile
//! with a vertical exaggeration, PVIs, curves and a PVI table, and extends
//! the plan's editing to the profile: PVI and curve-length grips, PVI and
//! curve tools, typed table cells and undo/redo. A Plan/Profile/Both toggle
//! links the two canvases by station.
//! `--bench` measures the view build and real frame times before the window
//! closes itself; `--screenshot` writes the window's own image and exits.
//! `--drive` runs the window from a script of clicks, keys and screenshots.
//!
//! ```text
//! civil-editor <project> <alignment> [--lines <json>] [--bench] [--aerial] [--background <name>] [--tangent | --restore] [--profile | --both] [--drag-pvi <n>] [--size <WxH>] [--save-profile] [--screenshot <ppm>] [--drive <script>]
//! ```

mod aerial;
mod app;
mod bench;
mod camera;
mod control;
mod composer;
mod composer_starter;
mod drainage_window;
mod drive;
mod edit_view;
mod labels_toggle;
mod mcp;
mod ocs_path;
mod open_window;
mod plan_table;
mod profile_pane;
mod profile_save_view;
mod render;
mod hydraulics_window;
mod utilities_window;
mod reports_window;
mod restore_view;
mod save_dialog;
mod save_view;
mod screenshot;
mod region_live;
mod section_cut_live;
mod selection;
mod sketch;
mod station_check;
mod sections_profile;
mod sections_ranges;
mod sections_window;
mod super_window;
mod tangent_view;
mod theme;
mod tool_strip;
mod ui_kit;
#[cfg(test)]
mod hunt5_tests;

use std::path::PathBuf;
use std::time::Instant;

use civil_engine::project::Project;
use civil_engine::view::AlignmentView;
use eframe::egui;

use crate::profile_pane::ViewMode;

const USAGE: &str = "\
civil-editor - the Civil-OCS editor windows. Each opens from its ribbon button in
Open CAD Studio; the lines below open the same windows from a terminal.

Usage:
  civil-editor <project> <alignment> [--lines <json>] [--bench] [--aerial] [--background <name>] [--tangent | --restore] [--profile | --both] [--drag-pvi <n>] [--size <WxH>] [--save-profile] [--screenshot <ppm>] [--drive <script>]
  civil-editor --composer [--library <folder>] [--project <folder>] [--open <name>] [--lines <json>] [--tab <tab>] [--corridor <name>] [--station <sta>] [--size <WxH>] [--screenshot <ppm>] [--drive <script>]
  civil-editor --superelevation --project <folder> [--open <alignment>] [--size <WxH>] [--screenshot <ppm>] [--drive <script>]
  civil-editor --drainage --project <folder> [--open <alignment>] [--size <WxH>] [--screenshot <ppm>] [--drive <script>]
  civil-editor --sections --project <folder> --open <alignment> [--station <sta>] [--size <WxH>] [--screenshot <ppm>] [--drive <script>]
  civil-editor --reports --project <folder> [--open <template>] [--size <WxH>] [--screenshot <ppm>] [--drive <script>]
  civil-editor --hydraulics [--project <folder>] [--open <calculation>] [--size <WxH>] [--screenshot <ppm>] [--drive <script>]
  civil-editor --utilities --project <folder> [--align <alignment>] [--net <network>] [--size <WxH>] [--screenshot <ppm>] [--drive <script>]

Windows (the name in the title bar, and the ribbon button that opens it):
  Edit Alignment         <project> <alignment>             Road Design › Alignments › Edit Alignment
  Edit Profile           <project> <alignment> --profile   Road Design › Profiles › Edit Profile
  Edit Alignment and Profile  <project> <alignment> --both (the Both tab of either window)
  Assembly Composer      --composer --tab assembly         Road Design › Assemblies › Assembly Composer
  Edit Corridor          --composer --corridor <name>      Road Design › Corridors › Edit Corridor
  Edit Superelevation    --superelevation                  Road Design › Superelevation › Edit Superelevation
  Section Viewer         --sections                        Road Design › Cross Sections › Section Viewer
  Road Drainage          --drainage                        Site & Utilities › Channels & Drainage › Road Drainage
  Hydraulics Calculator  --hydraulics                      Site & Utilities › Channels & Drainage › Hydraulics Calculator
  Utilities Designer     --utilities                       Site & Utilities › Pipe Networks › Utilities Designer
  Report Creator         --reports                         Quantities & Sheets › Reports › My Reports › Report Creator

  <project>    project folder (the one holding align/ and surface/)
  <alignment>  alignment name; spaces may be typed as _. With no other option
               this opens Edit Alignment (the plan)
  --lines      drawing-lines JSON file (see civil_engine::view); with
               --composer, opened as a new unsaved subassembly
  --bench      measure view build and frame times in a real window, then exit
  --aerial     start with the aerial picture layer on (for screenshots and --bench)
  --background select a background alignment at once, offering
               'Switch to This Alignment' (for screenshots)
  --tangent    open the 'Rebuild Curves (keeps the straights)…' preview at once
               (for screenshots)
  --restore    open the Restore list at once (for screenshots)
  --profile    open Edit Profile: start on the profile canvas instead of the plan
  --both       start with the plan and the profile side by side, linked by station
  --drag-pvi   start a PVI grip preview on the k-th PVI (1-based, for screenshots)
  --size       the window's starting size, as WxH (default 1280x800); with
               --drive the window is pinned to it, so a script's clicks land
               on the same points whatever the compositor would tile
  --save-profile open the profile Save review at once; with --drag-pvi the preview is committed first (for screenshots)
  --screenshot write a PPM of the window itself, then exit (never the desktop)
  --drive      run a script of clicks, drags, typed text, keys, waits, wheel scrolls and
               window screenshots, then exit (never the desktop); see drive.rs for the lines
  --composer   open the Assembly Composer instead of a project's window. Its tabs:
               Subassembly (the library on the right, the open subassembly's
               section in the middle, its points and links below), Assembly and
               Corridor. Needs no project or alignment
  --library    the composer's library folder (default
               ~/.config/OpenCADStudio/civil-library/)
  --project    the project folder the composer's Assembly tab saves copies into
  --open       open the library subassembly whose file is <name>.json at once
  --tab        with --composer, the tab the window starts on: subassembly (the
               default), assembly (as the Assembly Composer button opens it) or
               corridor
  --corridor   with --composer and --project, open the project's corridor <name>
               on the Corridor tab at once, as Edit Corridor does (RD_CORREDIT);
               it implies --tab corridor
  --superelevation  open Edit Superelevation on --project's alignments; --open
               picks the alignment at once. Save writes the alignment's
               superelevation settings and balance choices
  --drainage   open Road Drainage on --project's alignments; --open picks
               the alignment at once. It writes only Save and Export CSV
  --sections   open the Section Viewer on --project's alignment --open:
               one free cut line at any station, with the surfaces and
               corridors there, and the Regions and Overrides tabs for the
               corridors' regions. It writes only Export CSV and, after a
               review, the corridor files
  --station    with --sections, the station the cut line starts at (default
               the alignment's start); with --composer --corridor, the
               region at that station is selected
  --reports    open the Report Creator on --project's report templates
               (reports/templates/); --open opens one at once, or starts a
               new one of that name. It writes only templates and exports
  --hydraulics open the Hydraulics Calculator (normal and critical depth, design,
               specific energy, jumps, profiles, section properties); with
               --project it saves calculations in hydraulics/calcs/ (--open
               opens one, or starts a new one of that name) and exports to
               reports/, and samples the project's cross sections
  --utilities  open the Utilities Designer on --project's pipe networks (storm,
               sanitary, water): plan, profile along --align, section and 3D,
               with inverts, rims and sizes edited live against the rules and
               the interference check; Save writes the networks (OCS redraws)
  --align      with --utilities, the alignment the profile and sections follow
  --net        with --utilities, the network selected at once

Keys: drag pans (a grip drags it) · wheel zooms at the pointer · F fits (in the Section Viewer F frames the road, and F again goes back to the whole section) · Ctrl+Z / Ctrl+Y undo/redo in the plan, and in the profile view the profile; in the composer Ctrl+S saves, Enter / Esc answer the code-warning ask, and Esc cancels the unsaved-edits ask";

#[derive(Debug, PartialEq)]
struct Args {
    project: PathBuf,
    alignment: String,
    lines: Option<PathBuf>,
    bench: bool,
    /// Start with the aerial picture on.
    aerial: bool,
    /// Select a background alignment straight away, offering 'Switch to This Alignment'.
    background: Option<String>,
    /// Open the Rebuild Curves preview straight away.
    tangent: bool,
    /// Open the Restore list straight away.
    restore: bool,
    /// Start on the profile canvas.
    profile: bool,
    /// Start with the plan and the profile both shown.
    both: bool,
    /// Start a PVI grip preview (1-based PVI) so a screenshot shows the
    /// live readout mid-drag.
    drag_pvi: Option<usize>,
    /// The window's starting width and height, in points.
    size: (f32, f32),
    /// Open the profile Save review at once.
    save_profile: bool,
    /// Open the Assembly Composer instead of a project window.
    composer: bool,
    /// Open Edit Superelevation instead.
    superelevation: bool,
    /// Open Road Drainage instead.
    drainage: bool,
    /// Open the Section Viewer instead.
    sections: bool,
    /// Open the Report Creator instead.
    reports: bool,
    /// Open the hydraulics calculator instead.
    hydraulics: bool,
    /// Open the utilities designer instead.
    utilities: bool,
    /// The utilities designer's alignment and network.
    align: Option<String>,
    net: Option<String>,
    /// The station the sections window starts at.
    station: Option<f64>,
    /// The composer's library folder; the default is `--composer`'s.
    library: Option<PathBuf>,
    /// The project the composer saves assembly copies into.
    composer_project: Option<PathBuf>,
    /// A library subassembly to open at once.
    open: Option<String>,
    /// The composer tab to start on.
    tab: Option<composer::StartTab>,
    /// The project corridor the composer's Corridor tab opens at once.
    corridor: Option<String>,
    screenshot: Option<PathBuf>,
    /// Run this script of clicks, keys and screenshots.
    drive: Option<PathBuf>,
}

#[derive(Debug, PartialEq)]
enum Parsed {
    Run(Box<Args>),
    Help,
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Parsed, String> {
    let mut positional: Vec<String> = Vec::new();
    let mut lines = None;
    let mut bench = false;
    let mut aerial = false;
    let mut background = None;
    let mut tangent = false;
    let mut restore = false;
    let mut profile = false;
    let mut both = false;
    let mut drag_pvi = None;
    let mut size = None;
    let mut save_profile = false;
    let mut composer = false;
    let mut superelevation = false;
    let mut drainage = false;
    let mut sections = false;
    let mut reports = false;
    let mut hydraulics = false;
    let mut utilities = false;
    let mut align = None;
    let mut net = None;
    let mut library = None;
    let mut composer_project = None;
    let mut open = None;
    let mut tab = None;
    let mut corridor = None;
    let mut station = None;
    let mut screenshot = None;
    let mut drive = None;
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Parsed::Help),
            "--bench" => bench = true,
            "--aerial" => aerial = true,
            "--composer" => composer = true,
            "--superelevation" => superelevation = true,
            "--drainage" => drainage = true,
            "--sections" => sections = true,
            "--reports" => reports = true,
            "--hydraulics" => hydraulics = true,
            "--utilities" => utilities = true,
            "--align" => {
                let value = it.next().ok_or_else(|| "--align needs an alignment name".to_owned())?;
                if align.replace(value).is_some() {
                    return Err("--align was given twice".to_owned());
                }
            }
            "--net" => {
                let value = it.next().ok_or_else(|| "--net needs a pipe network name".to_owned())?;
                if net.replace(value).is_some() {
                    return Err("--net was given twice".to_owned());
                }
            }
            "--library" => {
                let value = it.next().ok_or_else(|| "--library needs a folder path".to_owned())?;
                if library.replace(PathBuf::from(value)).is_some() {
                    return Err("--library was given twice".to_owned());
                }
            }
            "--project" => {
                let value = it.next().ok_or_else(|| "--project needs a project folder".to_owned())?;
                if composer_project.replace(PathBuf::from(value)).is_some() {
                    return Err("--project was given twice".to_owned());
                }
            }
            "--tab" => {
                let value = it.next().ok_or_else(|| "--tab needs a tab: subassembly, assembly or corridor".to_owned())?;
                if tab.replace(composer::StartTab::parse(&value)?).is_some() {
                    return Err("--tab was given twice".to_owned());
                }
            }
            "--corridor" => {
                let value = it.next().ok_or_else(|| "--corridor needs a corridor name".to_owned())?;
                if corridor.replace(value).is_some() {
                    return Err("--corridor was given twice".to_owned());
                }
            }
            "--station" => {
                let value = it.next().ok_or_else(|| "--station needs a station".to_owned())?;
                let read = crate::super_window::parse_station(&value).ok_or_else(|| format!("--station '{value}' is not a station"))?;
                if station.replace(read).is_some() {
                    return Err("--station was given twice".to_owned());
                }
            }
            "--open" => {
                let value = it.next().ok_or_else(|| "--open needs a subassembly name".to_owned())?;
                if open.replace(value).is_some() {
                    return Err("--open was given twice".to_owned());
                }
            }
            "--drag-pvi" => {
                let value = it.next().ok_or_else(|| "--drag-pvi needs a PVI number".to_owned())?;
                let number: usize = value
                    .parse()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or_else(|| format!("--drag-pvi '{value}' is not a PVI number above 0"))?;
                if drag_pvi.replace(number).is_some() {
                    return Err("--drag-pvi was given twice".to_owned());
                }
            }
            "--background" => {
                let value = it.next().ok_or_else(|| "--background needs an alignment name".to_owned())?;
                if background.replace(value).is_some() {
                    return Err("--background was given twice".to_owned());
                }
            }
            "--tangent" => tangent = true,
            "--restore" => restore = true,
            "--profile" => profile = true,
            "--both" => both = true,
            "--save-profile" => save_profile = true,
            "--lines" => {
                let value = it.next().ok_or_else(|| "--lines needs a JSON file path".to_owned())?;
                if lines.replace(PathBuf::from(value)).is_some() {
                    return Err("--lines was given twice".to_owned());
                }
            }
            "--screenshot" => {
                let value = it.next().ok_or_else(|| "--screenshot needs a PPM path".to_owned())?;
                if screenshot.replace(PathBuf::from(value)).is_some() {
                    return Err("--screenshot was given twice".to_owned());
                }
            }
            "--drive" => {
                let value = it.next().ok_or_else(|| "--drive needs a script path".to_owned())?;
                if drive.replace(PathBuf::from(value)).is_some() {
                    return Err("--drive was given twice".to_owned());
                }
            }
            "--size" => {
                let value = it.next().ok_or_else(|| "--size needs a width and height, as 1280x800".to_owned())?;
                let (w, h) = value
                    .split_once(['x', 'X'])
                    .ok_or_else(|| format!("--size '{value}' is not WxH, like 1280x800"))?;
                let read = |text: &str| text.parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0);
                let (Some(w), Some(h)) = (read(w), read(h)) else {
                    return Err(format!("--size '{value}' needs a positive width and height"));
                };
                if size.replace((w, h)).is_some() {
                    return Err("--size was given twice".to_owned());
                }
            }
            other if other.starts_with('-') => return Err(format!("unknown option '{other}'")),
            _ => positional.push(arg),
        }
    }
    // The two read-only project windows share their arguments; one at a time.
    if [superelevation, drainage, sections, reports, hydraulics, utilities].iter().filter(|on| **on).count() > 1 {
        return Err("--superelevation, --drainage, --sections, --reports, --hydraulics and --utilities open different windows; give one".to_owned());
    }
    if (align.is_some() || net.is_some()) && !utilities {
        return Err("--align and --net belong to --utilities".to_owned());
    }
    if utilities && open.is_some() {
        return Err("--utilities takes --align and --net, not --open".to_owned());
    }
    let read_only = if superelevation {
        Some("--superelevation")
    } else if drainage {
        Some("--drainage")
    } else if sections {
        Some("--sections")
    } else if reports {
        Some("--reports")
    } else if hydraulics {
        Some("--hydraulics")
    } else if utilities {
        Some("--utilities")
    } else {
        None
    };
    if let Some(flag) = read_only {
        if composer {
            return Err(format!("--composer and {flag} open different windows; give one"));
        }
        if !positional.is_empty() {
            return Err(format!("{flag} takes no project or alignment arguments; use --project and --open"));
        }
        if composer_project.is_none() && !hydraulics {
            return Err(format!("{flag} needs --project <folder>"));
        }
        if library.is_some()
            || lines.is_some()
            || bench
            || aerial
            || background.is_some()
            || tangent
            || restore
            || profile
            || both
            || drag_pvi.is_some()
            || save_profile
        {
            return Err(format!("{flag} takes only --project, --open, --size, --screenshot and --drive"));
        }
    } else if composer {
        // The composer has no project or alignment; its library is the
        // whole input. The alignment window's start flags make no sense.
        if !positional.is_empty() {
            return Err("--composer takes no project or alignment".to_owned());
        }
        if bench
            || aerial
            || background.is_some()
            || tangent
            || restore
            || profile
            || both
            || drag_pvi.is_some()
            || save_profile
        {
            return Err(
                "--composer opens the Assembly Composer; it takes no --bench, --background, --tangent, --restore, --profile, --both, --drag-pvi or --save-profile".to_owned(),
            );
        }
        if lines.is_some() && open.is_some() {
            return Err("--composer --lines opens the lines as a new piece; it takes no --open too".to_owned());
        }
        if corridor.is_some() && composer_project.is_none() {
            return Err("--corridor opens a project's corridor; give --project <folder> too".to_owned());
        }
        if corridor.is_some() && tab.is_some_and(|t| t != composer::StartTab::Corridor) {
            return Err("--corridor opens on the Corridor tab; give --tab corridor or no --tab".to_owned());
        }
    } else {
        if positional.len() != 2 {
            return Err(format!("expected a project folder and an alignment, got {}", positional.len()));
        }
        if library.is_some() || open.is_some() || composer_project.is_some() {
            return Err("--library, --project and --open belong to --composer".to_owned());
        }
    }
    if bench && screenshot.is_some() {
        return Err("--screenshot cannot be combined with --bench".to_owned());
    }
    if drive.is_some() && (bench || screenshot.is_some()) {
        return Err("--drive takes its own screenshots and frames; give it without --bench or --screenshot".to_owned());
    }
    if tangent && restore {
        return Err("--tangent and --restore open different windows; give one".to_owned());
    }
    if profile && both {
        return Err("--profile and --both start the window differently; give one".to_owned());
    }
    if save_profile && !(profile || both) {
        return Err("--save-profile needs the profile canvas; give --profile or --both".to_owned());
    }
    if (tab.is_some() || corridor.is_some()) && !composer {
        return Err("--tab and --corridor belong to --composer".to_owned());
    }
    if station.is_some() && !sections && !(composer && corridor.is_some()) {
        return Err("--station belongs to --sections, or to --composer with --corridor".to_owned());
    }
    let (project, alignment) = if composer || superelevation || drainage || sections || reports || hydraulics || utilities {
        (PathBuf::new(), String::new())
    } else {
        let alignment = positional.pop().unwrap();
        let project = positional.pop().unwrap();
        (PathBuf::from(project), alignment)
    };
    Ok(Parsed::Run(Box::new(Args {
        project,
        alignment,
        lines,
        bench,
        aerial,
        background,
        tangent,
        restore,
        profile,
        both,
        drag_pvi,
        size: size.unwrap_or((1280.0, 800.0)),
        save_profile,
        composer,
        superelevation,
        drainage,
        sections,
        reports,
        hydraulics,
        utilities,
        align,
        net,
        station,
        library,
        composer_project,
        open,
        tab,
        corridor,
        screenshot,
        drive,
    })))
}

fn main() -> std::process::ExitCode {
    // `--mcp` is a stdio server for an AI client, not a window.
    if std::env::args().nth(1).as_deref() == Some("--mcp") {
        return mcp::serve();
    }
    let parsed = match parse_args(std::env::args().skip(1)) {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("civil-editor: {message}\n\n{USAGE}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let args = match parsed {
        Parsed::Help => {
            println!("{USAGE}");
            return std::process::ExitCode::SUCCESS;
        }
        Parsed::Run(args) => *args,
    };
    match run(args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("civil-editor: {message}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// The driver a window runs: the `--drive` script, or else a live control
/// channel when `CIVIL_EDITOR_CONTROL=1`; none otherwise.
fn driver_for(script: Option<drive::Script>, title: &str, kind: &str, project: &str) -> Option<drive::Driver> {
    if let Some(script) = script {
        return Some(drive::Driver::new(script));
    }
    let info = control::WindowInfo { title: title.to_owned(), kind: kind.to_owned(), project: project.to_owned() };
    control::start_if(control::wanted(), &control::control_dir(), info)
        .map_err(|error| eprintln!("civil-editor: {error}; the window runs without control"))
        .ok()
        .flatten()
        .map(drive::Driver::live)
}

fn run(args: Args) -> Result<(), String> {
    if args.composer {
        return run_composer(args);
    }
    if args.superelevation {
        return run_superelevation(args);
    }
    if args.drainage {
        return run_drainage(args);
    }
    if args.sections {
        return run_sections(args);
    }
    if args.reports {
        return run_reports(args);
    }
    if args.hydraulics {
        return run_hydraulics(args);
    }
    if args.utilities {
        return run_utilities(args);
    }
    let dir = args.project;
    let screenshot_task = args.screenshot.map(screenshot::Task::new);
    // A bad script is a usage error, not a half-run window.
    let script = args.drive.as_deref().map(drive::Script::load).transpose()?;
    if !dir.is_dir() {
        return Err(format!("no project folder at {}", dir.display()));
    }
    let project_name = dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("project")
        .to_owned();
    let project = Project::new(&project_name, &dir);

    // The bench measures a few builds because contour generation makes the
    // first one noisy; a normal open builds once.
    let runs = if args.bench { 3 } else { 1 };
    let mut build_ms = Vec::with_capacity(runs);
    let mut view = None;
    for _ in 0..runs {
        let started = Instant::now();
        let built = AlignmentView::build(&project, &args.alignment, args.lines.as_deref())?;
        build_ms.push(started.elapsed().as_secs_f64() * 1000.0);
        view = Some(built);
    }
    let view = view.expect("the view is built at least once");

    // How the window opens is chosen in one place (`edit_view`): an exact
    // PI round trip opens for editing, one that differs offers option C or
    // view-only, and one with no PI form opens view-only.
    let data = project.alignment(&args.alignment)?;
    let opened = edit_view::open(&data, &view.name);

    let bench = args.bench.then(|| bench::BenchInfo {
        project: dir.display().to_string(),
        renderer: String::new(), // filled in once the GL context exists
        gpu_finish: false,       // likewise, from whether that context exists
        machine: bench::machine_line(),
        build_ms,
    });

    let title = format!("{} — {} — {}", ui_kit::window_name::EDIT_ALIGNMENT, project_name, view.name);
    let control_title = title.clone();
    let control_project = dir.display().to_string();
    let control_kind = if args.bench {
        "plan"
    } else if args.both {
        "both"
    } else if args.profile {
        "profile"
    } else if args.tangent {
        "tangent"
    } else if args.restore {
        "restore"
    } else {
        "plan"
    };
    let options = native_options(title, args.size, args.drive.is_some() || screenshot_task.is_some());
    let drawing_lines = args.lines;
    let background = args.background;
    let aerial = args.aerial;
    let tangent = args.tangent;
    let restore = args.restore;
    let drag_pvi = args.drag_pvi;
    let save_profile = args.save_profile;
    // The bench measures the plan; a profile start mode has nothing to do
    // with it.
    let start_mode = if args.bench {
        ViewMode::Plan
    } else if args.both {
        ViewMode::Both
    } else if args.profile {
        ViewMode::Profile
    } else {
        ViewMode::Plan
    };
    eframe::run_native(
        "civil-editor",
        options,
        Box::new(move |cc| {
            let mut app = app::EditorApp::new(cc, view, data, opened, project, drawing_lines, bench, screenshot_task);
            // The background pick can change the open alignment, so it
            // comes before the profile pane is built.
            if let Some(name) = background {
                app.select_background(&name);
            }
            if aerial {
                app.show_aerial();
            }
            app.set_mode(start_mode);
            if let Some(number) = drag_pvi {
                app.start_preview_drag(number.saturating_sub(1));
                // A Save review shot with a change in it: the preview is
                // committed as a release would.
                if save_profile {
                    app.commit_preview_drag();
                }
            }
            if save_profile {
                app.start_profile_save();
            }
            if tangent {
                app.start_tangent_rebuild();
            }
            if restore {
                app.open_restore();
            }
            // The script runs from the first frame, over whatever start
            // state the flags above set.
            if let Some(driver) = driver_for(script, &control_title, control_kind, &control_project) {
                app.start_drive(driver);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| format!("the window could not open: {error}"))
}

/// `civil-editor --composer`: the subassembly composer window. It needs no
/// project or alignment; `--library` names the folder, `--open` picks a
/// library file at once, and `--lines` opens the picked lines as a new,
/// unsaved piece instead (RD_COMPOSERPLINES).
fn run_composer(args: Args) -> Result<(), String> {
    let screenshot_task = args.screenshot.map(screenshot::Task::new);
    let script = args.drive.as_deref().map(drive::Script::load).transpose()?;
    let library = args.library.unwrap_or_else(composer::default_library_folder);
    let open = args.open;
    let lines = args.lines;
    let project = args.composer_project;
    let (tab, corridor, station) = (args.tab, args.corridor, args.station);
    // The title the window opens with; it follows the tab from then on.
    let start_tab = if corridor.is_some() { composer::StartTab::Corridor } else { tab.unwrap_or(composer::StartTab::Subassembly) };
    let title = composer::start_title(start_tab.window_name(), corridor.as_deref());
    let control_title = title.clone();
    let control_project = project.as_deref().map(|p| p.display().to_string()).unwrap_or_default();
    let options = native_options(title, args.size, args.drive.is_some() || screenshot_task.is_some());
    eframe::run_native(
        "civil-composer",
        options,
        Box::new(move |cc| {
            let mut app = composer::ComposerApp::new(cc, library, open, lines, screenshot_task);
            app.set_project(project);
            app.start_on(tab, corridor.as_deref(), station);
            if let Some(driver) = driver_for(script, &control_title, "composer", &control_project) {
                app.start_drive(driver);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| format!("the window could not open: {error}"))
}

/// `civil-editor --superelevation`: the read-only superelevation window on a
/// project's alignments (`--open` picks one at once).
fn run_superelevation(args: Args) -> Result<(), String> {
    let screenshot_task = args.screenshot.map(screenshot::Task::new);
    let script = args.drive.as_deref().map(drive::Script::load).transpose()?;
    let folder = args.composer_project.ok_or_else(|| "--superelevation needs --project <folder>".to_owned())?;
    if !folder.is_dir() {
        return Err(format!("no project folder at {}", folder.display()));
    }
    let pick = args.open;
    let title = format!("{} — {}", ui_kit::window_name::SUPER, folder.display());
    let control_title = title.clone();
    let control_project = folder.display().to_string();
    let options = native_options(title, args.size, args.drive.is_some() || screenshot_task.is_some());
    eframe::run_native(
        "civil-superelevation",
        options,
        Box::new(move |cc| {
            let mut app = super_window::SuperApp::new(cc, folder, pick.as_deref(), screenshot_task);
            if let Some(driver) = driver_for(script, &control_title, "super", &control_project) {
                app.start_drive(driver);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| format!("the window could not open: {error}"))
}

/// `civil-editor --drainage`: the drainage window on a project's alignments
/// (`--open` picks one at once).
fn run_drainage(args: Args) -> Result<(), String> {
    let screenshot_task = args.screenshot.map(screenshot::Task::new);
    let script = args.drive.as_deref().map(drive::Script::load).transpose()?;
    let folder = args.composer_project.ok_or_else(|| "--drainage needs --project <folder>".to_owned())?;
    if !folder.is_dir() {
        return Err(format!("no project folder at {}", folder.display()));
    }
    let pick = args.open;
    let title = format!("{} — {}", ui_kit::window_name::DRAINAGE, folder.display());
    let control_title = title.clone();
    let control_project = folder.display().to_string();
    let options = native_options(title, args.size, args.drive.is_some() || screenshot_task.is_some());
    eframe::run_native(
        "civil-drainage",
        options,
        Box::new(move |cc| {
            let mut app = drainage_window::DrainageApp::new(cc, folder, pick.as_deref(), screenshot_task);
            if let Some(driver) = driver_for(script, &control_title, "drainage", &control_project) {
                app.start_drive(driver);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| format!("the window could not open: {error}"))
}

/// `civil-editor --reports`: the Report Creator on a project's report
/// templates (`--open` opens one at once, or starts a new one of that name).
fn run_reports(args: Args) -> Result<(), String> {
    let screenshot_task = args.screenshot.map(screenshot::Task::new);
    let script = args.drive.as_deref().map(drive::Script::load).transpose()?;
    let folder = args.composer_project.ok_or_else(|| "--reports needs --project <folder>".to_owned())?;
    if !folder.is_dir() {
        return Err(format!("no project folder at {}", folder.display()));
    }
    let pick = args.open;
    let title = reports_window::title(&folder);
    let control_title = title.clone();
    let control_project = folder.display().to_string();
    let options = native_options(title, args.size, args.drive.is_some() || screenshot_task.is_some());
    eframe::run_native(
        "civil-reports",
        options,
        Box::new(move |cc| {
            let mut app = reports_window::ReportsApp::new(cc, folder, pick.as_deref(), screenshot_task);
            if let Some(driver) = driver_for(script, &control_title, "reports", &control_project) {
                app.start_drive(driver);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| format!("the window could not open: {error}"))
}

/// `civil-editor --hydraulics`: the hydraulics calculator, on a project's
/// saved calculations when `--project` is given.
fn run_hydraulics(args: Args) -> Result<(), String> {
    let screenshot_task = args.screenshot.map(screenshot::Task::new);
    let script = args.drive.as_deref().map(drive::Script::load).transpose()?;
    let folder = args.composer_project;
    if let Some(f) = &folder {
        if !f.is_dir() {
            return Err(format!("no project folder at {}", f.display()));
        }
    }
    let pick = args.open;
    let title = hydraulics_window::title(folder.as_deref());
    let control_title = title.clone();
    let control_project = folder.as_ref().map(|f| f.display().to_string()).unwrap_or_default();
    let options = native_options(title, args.size, args.drive.is_some() || screenshot_task.is_some());
    eframe::run_native(
        "civil-hydraulics",
        options,
        Box::new(move |cc| {
            let mut app = hydraulics_window::HydroApp::new(cc, folder, pick.as_deref(), screenshot_task);
            if let Some(driver) = driver_for(script, &control_title, "hydraulics", &control_project) {
                app.start_drive(driver);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| format!("the window could not open: {error}"))
}

/// `civil-editor --utilities`: the utilities designer on a project's pipe
/// networks.
fn run_utilities(args: Args) -> Result<(), String> {
    let screenshot_task = args.screenshot.map(screenshot::Task::new);
    let script = args.drive.as_deref().map(drive::Script::load).transpose()?;
    let folder = args.composer_project.ok_or_else(|| "--utilities needs --project <folder>".to_owned())?;
    if !folder.is_dir() {
        return Err(format!("no project folder at {}", folder.display()));
    }
    // Open the project first: a bad --align or --net is said here, not in
    // an empty window.
    let app = utilities_window::UtilApp::open_folder(folder.clone(), args.align.as_deref(), args.net.as_deref(), screenshot_task)?;
    let title = utilities_window::title(&folder, app.alignment().map(|(n, _)| n.as_str()));
    let control_title = title.clone();
    let control_project = folder.display().to_string();
    let options = native_options(title, args.size, args.drive.is_some() || app_has_shot(&app));
    eframe::run_native(
        "civil-utilities",
        options,
        Box::new(move |cc| {
            crate::theme::apply(&cc.egui_ctx);
            let mut app = app;
            if let Some(driver) = driver_for(script, &control_title, "utilities", &control_project) {
                app.start_drive(driver);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| format!("the window could not open: {error}"))
}

fn app_has_shot(app: &utilities_window::UtilApp) -> bool {
    app.has_screenshot()
}

/// `civil-editor --sections`: the cross-section window on one of a project's
/// alignments (`--open`).
fn run_sections(args: Args) -> Result<(), String> {
    let screenshot_task = args.screenshot.map(screenshot::Task::new);
    let script = args.drive.as_deref().map(drive::Script::load).transpose()?;
    let folder = args.composer_project.ok_or_else(|| "--sections needs --project <folder>".to_owned())?;
    if !folder.is_dir() {
        return Err(format!("no project folder at {}", folder.display()));
    }
    let pick = args.open;
    let at = args.station;
    let title = format!("{} — {}", ui_kit::window_name::SECTIONS, pick.as_deref().unwrap_or("no alignment"));
    let control_title = title.clone();
    let control_project = folder.display().to_string();
    let options = native_options(title, args.size, args.drive.is_some() || screenshot_task.is_some());
    eframe::run_native(
        "civil-sections",
        options,
        Box::new(move |cc| {
            let remembers = script.is_none() && screenshot_task.is_none() && !control::wanted();
            let mut app = sections_window::SectionsApp::new(cc, folder, pick.as_deref(), at, screenshot_task);
            // A driven, screenshotted or controlled window opens as new, so
            // its clicks land the same on every run.
            if remembers {
                app.remember_settings(sections_profile::Settings::user_path());
            }
            if let Some(driver) = driver_for(script, &control_title, "section", &control_project) {
                app.start_drive(driver);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| format!("the window could not open: {error}"))
}

/// The window's options, shared by the editor and the composer. A driven or
/// screenshotted window is pinned to `size`: a script clicks at the window's
/// own points, so the size must be the same on every run, not whatever the
/// compositor would tile. A hand-opened window opens maximized (the title bar
/// and Close stay usable) and is resizable.
fn native_options(title: String, size: (f32, f32), pinned: bool) -> eframe::NativeOptions {
    // A window under live control is pinned too: the client's coordinates
    // must be the same on every run.
    let pinned = pinned || control::wanted();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(title)
        .with_inner_size([size.0, size.1])
        .with_min_inner_size([640.0, 400.0]);
    if pinned {
        viewport = viewport
            .with_min_inner_size([size.0, size.1])
            .with_max_inner_size([size.0, size.1])
            .with_resizable(false);
    } else {
        // The compositor may ignore the request (a tiling layout); the window
        // keeps its own size then.
        viewport = viewport.with_maximized(true);
    }
    eframe::NativeOptions {
        viewport,
        glow_options: eframe::egui_glow::GlowConfiguration {
            // eframe 0.36's vsynced swap blocks forever on the second frame
            // under this machine's Hyprland (NVIDIA and llvmpipe alike), which
            // freezes the window. The canvas repaints on input only, so
            // without vsync it stays idle instead of busy-looping; the bench
            // is the only thing driving frames back to back.
            vsync: false,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_the_plain_form() {
        let parsed = parse_args(args(&["/p/Job", "Main Road"])).unwrap();
        assert_eq!(
            parsed,
            Parsed::Run(Box::new(Args {
                project: PathBuf::from("/p/Job"),
                alignment: "Main Road".into(),
                lines: None,
                bench: false,
                aerial: false,
                background: None,
                tangent: false,
                restore: false,
                profile: false,
                both: false,
                drag_pvi: None,
                size: (1280.0, 800.0),
                save_profile: false,
                composer: false,
                superelevation: false,
                drainage: false,
                sections: false,
                reports: false,
                hydraulics: false,
                utilities: false,
                align: None,
                net: None,
                station: None,
                library: None,
                composer_project: None,
                tab: None,
                corridor: None,
                open: None,
                screenshot: None,
                drive: None,
            }))
        );
    }

    #[test]
    fn parses_the_superelevation_form() {
        let Parsed::Run(a) =
            parse_args(args(&["--superelevation", "--project", "/p/Job", "--open", "Main"])).unwrap()
        else {
            panic!("expected a run")
        };
        assert!(a.superelevation && !a.composer);
        assert_eq!(a.composer_project, Some(PathBuf::from("/p/Job")));
        assert_eq!(a.open.as_deref(), Some("Main"));
        // It needs its project, and takes nothing of the other windows'.
        assert!(parse_args(args(&["--superelevation"])).is_err());
        assert!(parse_args(args(&["--superelevation", "--project", "/p", "--composer"])).is_err());
        assert!(parse_args(args(&["--superelevation", "--project", "/p", "--profile"])).is_err());
        assert!(parse_args(args(&["--superelevation", "--project", "/p", "Main"])).is_err());
    }

    #[test]
    fn parses_the_reports_form() {
        let Parsed::Run(a) = parse_args(args(&["--reports", "--project", "/p/Job", "--open", "Edge list"])).unwrap() else {
            panic!("expected a run");
        };
        assert!(a.reports && !a.drainage && !a.composer);
        assert_eq!((a.composer_project.as_deref(), a.open.as_deref()), (Some(std::path::Path::new("/p/Job")), Some("Edge list")));
        assert!(parse_args(args(&["--reports"])).is_err());
        assert!(parse_args(args(&["--reports", "--sections", "--project", "/p"])).is_err());
        assert!(parse_args(args(&["--reports", "--project", "/p", "--profile"])).is_err());
    }

    #[test]
    fn parses_the_utilities_form() {
        let Parsed::Run(a) = parse_args(args(&["--utilities", "--project", "/p/Job", "--align", "Main Road", "--net", "Storm A"])).unwrap() else {
            panic!("expected a run")
        };
        assert!(a.utilities && !a.hydraulics && !a.composer);
        assert_eq!((a.composer_project.as_deref(), a.align.as_deref(), a.net.as_deref()), (Some(std::path::Path::new("/p/Job")), Some("Main Road"), Some("Storm A")));
        let Parsed::Run(a) = parse_args(args(&["--utilities", "--project", "/p"])).unwrap() else { panic!("expected a run") };
        assert_eq!((a.align, a.net), (None, None));
        assert!(parse_args(args(&["--utilities"])).is_err(), "needs its project");
        assert!(parse_args(args(&["--utilities", "--hydraulics", "--project", "/p"])).is_err());
        assert!(parse_args(args(&["--utilities", "--project", "/p", "--open", "x"])).is_err());
        assert!(parse_args(args(&["--utilities", "--project", "/p", "--profile"])).is_err());
        assert!(parse_args(args(&["--hydraulics", "--align", "Main"])).is_err(), "--align belongs to --utilities");
        assert!(parse_args(args(&["--utilities", "--project", "/p", "--net", "a", "--net", "b"])).is_err());
    }

    #[test]
    fn parses_the_hydraulics_form() {
        let Parsed::Run(a) = parse_args(args(&["--hydraulics", "--project", "/p/Job", "--open", "Ditch A"])).unwrap() else {
            panic!("expected a run");
        };
        assert!(a.hydraulics && !a.reports && !a.composer);
        assert_eq!((a.composer_project.as_deref(), a.open.as_deref()), (Some(std::path::Path::new("/p/Job")), Some("Ditch A")));
        // The project is optional: the calculator works without one.
        let Parsed::Run(a) = parse_args(args(&["--hydraulics"])).unwrap() else { panic!("expected a run") };
        assert!(a.hydraulics && a.composer_project.is_none());
        assert!(parse_args(args(&["--hydraulics", "--reports", "--project", "/p"])).is_err());
        assert!(parse_args(args(&["--hydraulics", "--composer"])).is_err());
        assert!(parse_args(args(&["--hydraulics", "--profile"])).is_err());
        assert!(parse_args(args(&["--hydraulics", "/p", "Main"])).is_err());
    }

    #[test]
    fn parses_the_drainage_form() {
        let Parsed::Run(a) = parse_args(args(&["--drainage", "--project", "/p/Job", "--open", "Main"])).unwrap() else {
            panic!("expected a run")
        };
        assert!(a.drainage && !a.superelevation && !a.composer);
        assert_eq!(a.composer_project, Some(PathBuf::from("/p/Job")));
        assert_eq!(a.open.as_deref(), Some("Main"));
        // It needs its project, and takes nothing of the other windows'.
        assert!(parse_args(args(&["--drainage"])).is_err());
        assert!(parse_args(args(&["--drainage", "--project", "/p", "--composer"])).is_err());
        assert!(parse_args(args(&["--drainage", "--project", "/p", "--profile"])).is_err());
        assert!(parse_args(args(&["--drainage", "--project", "/p", "Main"])).is_err());
        // The two read-only windows are one at a time.
        assert!(parse_args(args(&["--drainage", "--superelevation", "--project", "/p"])).is_err());
    }

    #[test]
    fn parses_the_sections_form() {
        let Parsed::Run(a) = parse_args(args(&["--sections", "--project", "/p/Job", "--open", "Main"])).unwrap() else {
            panic!("expected a run")
        };
        assert!(a.sections && !a.drainage && !a.superelevation && !a.composer);
        assert_eq!(a.composer_project, Some(PathBuf::from("/p/Job")));
        assert_eq!(a.open.as_deref(), Some("Main"));
        assert!(parse_args(args(&["--sections"])).is_err());
        let Parsed::Run(a) = parse_args(args(&["--sections", "--project", "/p", "--open", "Main", "--station", "0+120.5"])).unwrap() else {
            panic!("expected a run")
        };
        assert_eq!(a.station, Some(120.5));
        assert!(parse_args(args(&["--drainage", "--project", "/p", "--station", "10"])).is_err());
        // F1.5: the composer opens on the region at a station.
        let Parsed::Run(a) = parse_args(args(&["--composer", "--tab", "corridor", "--corridor", "Main Road", "--station", "0+045", "--project", "/p/Job"])).unwrap() else {
            panic!("expected a run")
        };
        assert_eq!((a.corridor.as_deref(), a.station), (Some("Main Road"), Some(45.0)));
        assert!(parse_args(args(&["--composer", "--station", "10"])).is_err(), "a station needs the corridor");
        assert!(parse_args(args(&["--sections", "--project", "/p", "--station", "x"])).is_err());
        assert!(parse_args(args(&["--sections", "--project", "/p", "--profile"])).is_err());
        assert!(parse_args(args(&["--sections", "--drainage", "--project", "/p"])).is_err());
    }

    /// RD_CORREDIT's form: the composer on its Corridor tab with a corridor
    /// of the project open.
    #[test]
    fn parses_the_composer_tab_and_corridor() {
        use composer::StartTab;
        let Parsed::Run(a) = parse_args(args(&["--composer", "--tab", "corridor", "--corridor", "Main Road", "--project", "/p/Job"])).unwrap() else {
            panic!("expected a run")
        };
        assert!(a.composer);
        assert_eq!((a.tab, a.corridor.as_deref()), (Some(StartTab::Corridor), Some("Main Road")));
        assert_eq!(a.composer_project, Some(PathBuf::from("/p/Job")));
        // --corridor alone means the Corridor tab; --tab alone picks a tab, in any case.
        let Parsed::Run(a) = parse_args(args(&["--composer", "--corridor", "Main Road", "--project", "/p/Job"])).unwrap() else { panic!("expected a run") };
        assert_eq!((a.tab, a.corridor.as_deref()), (None, Some("Main Road")));
        let Parsed::Run(a) = parse_args(args(&["--composer", "--tab", "Assembly"])).unwrap() else { panic!("expected a run") };
        assert_eq!((a.tab, a.corridor), (Some(StartTab::Assembly), None));
        let Parsed::Run(a) = parse_args(args(&["--composer"])).unwrap() else { panic!("expected a run") };
        assert_eq!((a.tab, a.corridor), (None, None));

        let err = |list: &[&str]| parse_args(args(list)).unwrap_err();
        assert!(err(&["--composer", "--corridor", "Main Road"]).contains("--project"), "a corridor is read from a project");
        assert!(err(&["--composer", "--tab", "regions"]).contains("subassembly, assembly or corridor"));
        assert!(err(&["--composer", "--tab", "assembly", "--corridor", "C", "--project", "/p"]).contains("Corridor tab"));
        assert!(err(&["--composer", "--tab"]).contains("--tab needs"));
        assert!(err(&["--composer", "--corridor"]).contains("--corridor needs"));
        assert!(err(&["--composer", "--tab", "corridor", "--tab", "corridor"]).contains("twice"));
        assert!(err(&["--composer", "--corridor", "A", "--corridor", "B", "--project", "/p"]).contains("twice"));
        // They belong to the composer only.
        assert!(err(&["/p/Job", "Main", "--tab", "corridor"]).contains("belong to --composer"));
        assert!(err(&["--sections", "--project", "/p", "--open", "Main", "--corridor", "C"]).contains("belong to --composer"));
    }

    #[test]
    fn parses_the_composer_form() {
        let Parsed::Run(a) = parse_args(args(&["--composer"])).unwrap() else { panic!("expected a run") };
        assert!(a.composer);
        assert_eq!(a.project, PathBuf::new());
        assert_eq!(a.alignment, "");
        assert_eq!(a.library, None);
        assert_eq!(a.open, None);
        let Parsed::Run(a) =
            parse_args(args(&["--composer", "--library", "/lib", "--open", "Lane", "--size", "900x700"])).unwrap()
        else {
            panic!("expected a run")
        };
        assert_eq!(a.library, Some(PathBuf::from("/lib")));
        assert_eq!(a.open.as_deref(), Some("Lane"));
        assert_eq!(a.size, (900.0, 700.0));
        // The composer takes no project, no alignment and no window start
        // flags; the alignment window takes no library.
        assert!(parse_args(args(&["--composer", "/p/Job", "Main"])).is_err());
        assert!(parse_args(args(&["--composer", "--profile"])).is_err());
        assert!(parse_args(args(&["--composer", "--open", "Lane", "--lines", "/l.json"])).is_err());
        assert!(parse_args(args(&["--composer", "--open", "Lane", "--open", "Curb"])).is_err());
        assert!(parse_args(args(&["--composer", "--library"])).is_err());
        assert!(parse_args(args(&["/p/Job", "Main", "--library", "/lib"])).is_err());
        assert!(parse_args(args(&["/p/Job", "Main", "--open", "Lane"])).is_err());
        // --lines opens the imported piece: a new, unsaved subassembly.
        let Parsed::Run(a) = parse_args(args(&["--composer", "--lines", "/l.json"])).unwrap() else {
            panic!("expected a run")
        };
        assert_eq!(a.lines, Some(PathBuf::from("/l.json")));
        assert_eq!(a.open, None);
    }

    #[test]
    fn parses_the_window_size() {
        let Parsed::Run(a) = parse_args(args(&["/p/Job", "Main", "--size", "1600x900"])).unwrap() else { panic!("expected a run") };
        assert_eq!(a.size, (1600.0, 900.0));
        // An upper-case X reads the same, and the size is a number of each.
        let Parsed::Run(a) = parse_args(args(&["/p/Job", "Main", "--size", "1600X900"])).unwrap() else { panic!("expected a run") };
        assert_eq!(a.size, (1600.0, 900.0));
        assert!(parse_args(args(&["/p/Job", "A", "--size", "1600"])).is_err());
        assert!(parse_args(args(&["/p/Job", "A", "--size", "x900"])).is_err());
        assert!(parse_args(args(&["/p/Job", "A", "--size", "0x900"])).is_err());
        assert!(parse_args(args(&["/p/Job", "A", "--size"])).is_err());
        assert!(parse_args(args(&["/p/Job", "A", "--size", "800x600", "--size", "1024x768"])).is_err());
    }

    #[test]
    fn a_hand_opened_window_opens_maximized_and_a_pinned_one_does_not() {
        // The super window, the editor and the composer all use this.
        let free = native_options("t".into(), (1280.0, 800.0), false);
        assert_eq!(free.viewport.maximized, Some(true));
        assert_ne!(free.viewport.resizable, Some(false));
        // A driven or screenshotted run keeps its points: the exact size,
        // no resize and no maximize.
        let pinned = native_options("t".into(), (1280.0, 800.0), true);
        assert_ne!(pinned.viewport.maximized, Some(true));
        assert_eq!(pinned.viewport.inner_size, Some(egui::vec2(1280.0, 800.0)));
        assert_eq!(pinned.viewport.min_inner_size, Some(egui::vec2(1280.0, 800.0)));
        assert_eq!(pinned.viewport.max_inner_size, Some(egui::vec2(1280.0, 800.0)));
        assert_eq!(pinned.viewport.resizable, Some(false));
    }

    #[test]
    fn parses_the_save_profile_screenshot_flag() {
        let parsed = parse_args(args(&["--profile", "--save-profile", "/p/Job", "Main"])).unwrap();
        let Parsed::Run(a) = parsed else { panic!("expected a run") };
        assert!(a.save_profile && a.profile);
        assert!(parse_args(args(&["--both", "/p/Job", "Main", "--save-profile"])).is_ok());
        // The review is the profile pane's; the plan canvas has none.
        assert!(parse_args(args(&["/p/Job", "Main", "--save-profile"])).is_err());
    }

    #[test]
    fn parses_the_screenshot_drag_flag() {
        let parsed = parse_args(args(&["--profile", "--drag-pvi", "2", "/p/Job", "Main"])).unwrap();
        let Parsed::Run(a) = parsed else { panic!("expected a run") };
        assert_eq!(a.drag_pvi, Some(2));
        // A PVI is numbered from 1, and one preview is enough.
        assert!(parse_args(args(&["/p/Job", "A", "--drag-pvi", "0"])).is_err());
        assert!(parse_args(args(&["/p/Job", "A", "--drag-pvi", "x"])).is_err());
        assert!(parse_args(args(&["/p/Job", "A", "--drag-pvi"])).is_err());
        assert!(parse_args(args(&["/p/Job", "A", "--drag-pvi", "1", "--drag-pvi", "2"])).is_err());
    }

    #[test]
    fn parses_the_profile_and_both_start_modes() {
        let Parsed::Run(a) = parse_args(args(&["--profile", "/p/Job", "Main"])).unwrap() else { panic!("expected a run") };
        assert!(a.profile && !a.both);
        let Parsed::Run(a) = parse_args(args(&["/p/Job", "Main", "--both"])).unwrap() else { panic!("expected a run") };
        assert!(a.both && !a.profile);
        // One start layout at a time.
        assert!(parse_args(args(&["/p/Job", "Main", "--profile", "--both"])).is_err());
    }

    #[test]
    fn parses_options_in_any_order() {
        let parsed = parse_args(args(&["--bench", "/p/Job", "--lines", "/tmp/l.json", "Main_Road"])).unwrap();
        let Parsed::Run(a) = parsed else { panic!("expected a run") };
        assert!(a.bench);
        assert_eq!(a.lines, Some(PathBuf::from("/tmp/l.json")));
        assert_eq!(a.alignment, "Main_Road");
        assert!(!a.tangent);
    }

    #[test]
    fn parses_the_tangent_preview_flag() {
        let parsed = parse_args(args(&["--tangent", "/p/Job", "Main"])).unwrap();
        let Parsed::Run(a) = parsed else { panic!("expected a run") };
        assert!(a.tangent);
        assert!(!a.restore);
        assert!(parse_args(args(&["/p/Job", "A", "--tangent"])).is_ok());
    }

    #[test]
    fn parses_the_background_flag() {
        let parsed = parse_args(args(&["--background", "Side Road", "/p/Job", "Main"])).unwrap();
        let Parsed::Run(a) = parsed else { panic!("expected a run") };
        assert_eq!(a.background.as_deref(), Some("Side Road"));
        assert!(parse_args(args(&["/p/Job", "A", "--background"])).is_err());
        assert!(parse_args(args(&["/p/Job", "A", "--background", "B", "--background", "C"])).is_err());
    }

    #[test]
    fn parses_the_restore_list_flag() {
        let parsed = parse_args(args(&["--restore", "/p/Job", "Main"])).unwrap();
        let Parsed::Run(a) = parsed else { panic!("expected a run") };
        assert!(a.restore);
        assert!(parse_args(args(&["/p/Job", "A", "--restore"])).is_ok());
        // The two previews replace the window differently; one at a time.
        assert!(parse_args(args(&["/p/Job", "A", "--tangent", "--restore"])).is_err());
    }

    /// SPEC 17o: --help names each window as its title bar and its ribbon
    /// button do, and none of the names they had before.
    #[test]
    fn help_names_the_windows_as_their_title_bars_and_ribbon_buttons_do() {
        use crate::ui_kit::window_name as w;
        for name in [w::EDIT_ALIGNMENT, w::EDIT_PROFILE, w::EDIT_BOTH, w::COMPOSER, w::EDIT_CORRIDOR, w::SUBASSEMBLY, w::SECTIONS, w::SUPER, w::DRAINAGE, w::UTILITIES, w::HYDRAULICS, w::REPORTS] {
            assert!(USAGE.contains(name), "--help does not name '{name}'");
        }
        for button in [
            "Road Design › Alignments › Edit Alignment",
            "Road Design › Profiles › Edit Profile",
            "Road Design › Superelevation › Edit Superelevation",
            "Site & Utilities › Channels & Drainage › Road Drainage",
            "Site & Utilities › Channels & Drainage › Hydraulics Calculator",
            "Site & Utilities › Pipe Networks › Utilities Designer",
            "Quantities & Sheets › Reports › My Reports › Report Creator",
        ] {
            assert!(USAGE.contains(button), "--help does not name the button {button}");
        }
        for place in [crate::ocs_path::COMPOSER, crate::ocs_path::EDIT_CORRIDOR, crate::ocs_path::SECTION_VIEWER] {
            assert!(USAGE.contains(place.path()), "--help does not name the button {}", place.path());
        }
        // The buttons a start-up option presses are named as they read.
        assert!(USAGE.contains(crate::app::SWITCH_LABEL) && USAGE.contains(crate::app::REBUILD_LABEL));
        for old in ["Edit this", "Rebuild as Tangent", "subassembly composer", "read-only", "It saves nothing", "superelevation window", "drainage window", "cross-section window", "utilities designer", "hydraulics calculator", "plan and profile window"] {
            assert!(!USAGE.contains(old), "--help still says '{old}'");
        }
        // Every option the parser takes is in the help.
        for option in ["--lines", "--bench", "--aerial", "--background", "--tangent", "--restore", "--profile", "--both", "--drag-pvi", "--size", "--save-profile", "--screenshot", "--drive", "--composer", "--library", "--project", "--open", "--tab", "--corridor", "--superelevation", "--drainage", "--sections", "--station", "--reports", "--hydraulics", "--utilities", "--align", "--net"] {
            assert!(USAGE.contains(&format!("  {option} ")), "--help does not explain {option}");
        }
    }

    #[test]
    fn help_wins_over_missing_positionals() {
        assert_eq!(parse_args(args(&["--help"])).unwrap(), Parsed::Help);
    }

    #[test]
    fn missing_and_extra_positionals_are_errors() {
        assert!(parse_args(args(&["/p/Job"])).is_err());
        assert!(parse_args(args(&["/p/Job", "A", "B"])).is_err());
    }

    #[test]
    fn unknown_options_and_missing_values_are_errors() {
        assert!(parse_args(args(&["--bogus", "/p/Job", "A"])).is_err());
        assert!(parse_args(args(&["/p/Job", "A", "--lines"])).is_err());
        assert!(parse_args(args(&["/p/Job", "A", "--lines", "/a", "--lines", "/b"])).is_err());
    }

    #[test]
    fn parses_and_checks_the_screenshot_option() {
        let parsed = parse_args(args(&["/p/Job", "A", "--screenshot", "/tmp/shot.ppm"])).unwrap();
        let Parsed::Run(a) = parsed else { panic!("expected a run") };
        assert_eq!(a.screenshot, Some(PathBuf::from("/tmp/shot.ppm")));
        assert!(parse_args(args(&["/p/Job", "A", "--screenshot"])).is_err());
        assert!(parse_args(args(&["/p/Job", "A", "--screenshot", "/a", "--screenshot", "/b"])).is_err());
        // A benchmark closes by itself; an image of it makes no sense.
        assert!(parse_args(args(&["/p/Job", "A", "--bench", "--screenshot", "/a"])).is_err());
    }

    #[test]
    fn parses_and_checks_the_drive_option() {
        let parsed = parse_args(args(&["/p/Job", "A", "--profile", "--drive", "/tmp/run.txt"])).unwrap();
        let Parsed::Run(a) = parsed else { panic!("expected a run") };
        assert_eq!(a.drive, Some(PathBuf::from("/tmp/run.txt")));
        assert!(a.profile);
        assert!(parse_args(args(&["/p/Job", "A", "--drive"])).is_err());
        assert!(parse_args(args(&["/p/Job", "A", "--drive", "/a", "--drive", "/b"])).is_err());
        // A script takes its own screenshots and frames.
        assert!(parse_args(args(&["/p/Job", "A", "--drive", "/a", "--screenshot", "/b"])).is_err());
        assert!(parse_args(args(&["/p/Job", "A", "--drive", "/a", "--bench"])).is_err());
    }
}
