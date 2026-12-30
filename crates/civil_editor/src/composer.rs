// SPDX-License-Identifier: GPL-3.0-only
//! The layout follows the alignment and profile windows (user #2): tabs,
//! Fit and Close in the title bar; Save, Undo, Redo, Rename… and Delete… on
//! an action row over the view; grouped sections in the right column; the
//! table below with its views on the right. Deletes: `composer_delete.rs`.
//!
//! The subassembly composer window (`civil-editor --composer`), phase 2a:
//! the Subassembly tab in the editor's style. A library panel on the right
//! lists the library folder's subassembly files; picking one draws its
//! bones (points, links, codes and names) on the canvas, with a points or
//! links table below. The floating Properties window edits a point's rule (a
//! vertical point's depth; any other's width and slope), its From, Code and
//! Mark, and a link's code; the bones redraw as a value changes, an invalid
//! value is shown beside its field and blocks Save ([`PointDraft`]). Save
//! writes the open file back, after listing any code warnings (warn only,
//! never a refusal). Closing the window or opening another library file with
//! edits that are not saved asks Save, Discard or Cancel first ([`AskNext`]).
//! The Assembly tab (`composer_assembly.rs`) stacks library subassemblies into an
//! assembly, with per-piece attach points, values and Mirror, and draws the
//! live section; it saves to the library's `assemblies/` folder. The Corridor
//! tab comes with a later phase; the tab bar keeps its place.
//!
//! **Import PKT** (phase 1b's button) browses the folders for `.pkt` files,
//! imports the ticked ones with `civil_engine::pkt` and writes each to the
//! library ([`ImportDialog`]); it never replaces a library file without
//! asking. The report window ([`PktEntry`]) lists what each file converted
//! and what it could not, and the codes `codes.json` does not hold, with
//! **Add to codes.json** and a map to a library code.
//!
//! The library is a folder of `*.json` subassembly files plus the shared
//! `codes.json` (see `civil_engine::subassembly`). The default is
//! `~/.config/OpenCADStudio/civil-library/`, and `--library` opens another.
//! `--lines` (from `RD_COMPOSERPLINES`) opens the drawing's picked lines as
//! a new, unsaved piece named `Imported` (the first free name), so Save
//! writes a new library file.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use civil_engine::corridor::{RmeKind, Side, ORIGIN};
use civil_engine::pkt::{self, ImportReport, PktImport};
use civil_engine::subassembly::{
    check_value_syntax, codes_text, parameter_like, parameter_named, Bones, CodeWarning, IntersectLine, LineBy, Entity, Mark, ParamValue, Parameter, PCode, PCodeLibrary, RuleKind, RuleSwitch, RuleTemplate, Subassembly, CODE_WARNING,
    VERSION,
};
use civil_engine::Point;
use eframe::egui::{self, Align, Align2, FontId, Layout, RichText, Sense};

#[path = "composer_assign.rs"]
mod assign;
#[path = "composer_assembly.rs"]
mod assembly;
#[path = "composer_clip.rs"]
mod clip;
#[path = "composer_copy.rs"]
mod copy;
#[path = "composer_corridor.rs"]
mod corridor_tab;
#[path = "composer_delete.rs"]
mod delete;
#[path = "composer_draw.rs"]
mod draw;
#[path = "composer_points.rs"]
mod points;
#[path = "composer_import.rs"]
mod drawing_import;
#[path = "composer_rename.rs"]
mod rename;
#[path = "composer_section.rs"]
pub(crate) mod section;
#[path = "composer_shapes.rs"]
mod shapes;
#[path = "composer_rme.rs"]
mod rme;
#[path = "composer_test.rs"]
mod live;
#[path = "composer_param_types.rs"]
mod param_types;
#[path = "composer_logic.rs"]
mod logic;
#[path = "composer_looks.rs"]
mod looks;

use crate::control::{self, Kind, Named as _};
use crate::camera::Camera;
use crate::composer_starter;
use crate::drive::Driver;
use crate::screenshot::Task as ScreenshotTask;
use crate::theme;
use crate::ui_kit;

/// World metres the fitted bones keep clear of the canvas edge.
const FIT_MARGIN: f32 = 46.0;
/// A point's drawn radius, and the ring a selected one gets.
const POINT_RADIUS: f32 = 4.0;
const SELECTED_RING: f32 = 9.0;
/// How close (screen points) a click must be to pick a point or a link.
const HIT_POINT: f32 = 10.0;
const HIT_LINK: f32 = 6.0;
/// The right panel's width; the library list needs room for file names.
const TOOLS_WIDTH: f32 = 300.0;
/// The narrowest the right panel is dragged to: every section's rows fit.
const TOOLS_MIN_WIDTH: f32 = 250.0;
/// The action row over the view (Save, Undo, Redo, Rename…, Delete…), as
/// tall as the alignment and profile windows' rows.
const ACTION_ROW_HEIGHT: f32 = 34.0;
/// The bottom table's starting height.
const TABLE_HEIGHT: f32 = 230.0;
/// How much a point or link the condition preview leaves out keeps of its
/// colour on the canvas.
const DIMMED: f32 = 0.3;

/// The floating Properties window: its width and height (the height is
/// capped by the view, and the fields scroll inside past it), the space it
/// keeps from the view's top and right edges, and the egui area's id (tests
/// find it by the id; clicks outside the area reach the view).
const PROPERTIES_WIDTH: f32 = 250.0;
const PROPERTIES_HEIGHT: f32 = 420.0;
const PROPERTIES_MARGIN: f32 = 12.0;
const PROPERTIES_AREA: &str = "composer-properties";

/// `~/.config/OpenCADStudio/civil-library/`, the library the composer opens
/// unless `--library` names another. `$XDG_CONFIG_HOME` wins over `$HOME`,
/// as it does for Open CAD Studio's own settings.
/// The plugin's Corridor dialog reads the same folder
/// ([`civil_engine::starter::default_library_folder`]).
pub fn default_library_folder() -> PathBuf {
    civil_engine::starter::default_library_folder()
}

/// [`default_library_folder`] from the two variables, for tests.
#[cfg(test)]
fn library_folder(config_home: Option<&std::ffi::OsStr>, home: Option<&std::ffi::OsStr>) -> PathBuf {
    civil_engine::starter::library_folder(config_home, home)
}

/// The user's home folder, where the Import PKT dialog starts; `/` when the
/// environment names none.
fn home_folder() -> PathBuf {
    Some(civil_engine::paths::home())
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// One subassembly file in the library folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryEntry {
    pub file: PathBuf,
    /// The file's stem, without `.json`: the library's name for it.
    pub label: String,
}

/// The subassembly files in `folder`: every `*.json` except the shared
/// `codes.json`, sorted by label. An absent folder is an empty library.
pub fn scan_library(folder: &Path) -> Result<Vec<LibraryEntry>, String> {
    let read = match std::fs::read_dir(folder) {
        Ok(read) => read,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("Cannot read the library folder {}: {e}", folder.display())),
    };
    let mut out = Vec::new();
    for entry in read {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if path.extension().and_then(|e| e.to_str()).is_none_or(|e| !e.eq_ignore_ascii_case("json")) {
            continue;
        }
        // The shared P-code library is not a subassembly.
        if path.file_name().is_some_and(|name| name == PCodeLibrary::FILE_NAME) {
            continue;
        }
        let Some(label) = path.file_stem().and_then(|stem| stem.to_str()).map(str::to_owned) else { continue };
        out.push(LibraryEntry { file: path, label });
    }
    out.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()).then_with(|| a.label.cmp(&b.label)));
    Ok(out)
}

/// A subassembly opened in the window.
#[derive(Debug)]
struct OpenDoc {
    file: PathBuf,
    sub: Subassembly,
    /// The file's values as they were loaded or last saved; the window is
    /// showing unsaved edits when `sub` differs from it.
    saved: Subassembly,
    /// Where the bones place their points, or why they could not be placed
    /// at all. A file whose surface rules need a ground still opens: the
    /// missing points are listed instead.
    bones: Result<Bones, String>,
}

impl OpenDoc {
    /// Whether the open file has edits that are not saved. Comparing the
    /// values with the file as loaded or last saved (rather than tracking a
    /// flag) means an edit undone back to the saved value is not dirty.
    fn dirty(&self) -> bool {
        self.sub != self.saved
    }
}

/// Where the window goes once the unsaved-edits ask is answered.
#[derive(Debug, Clone, PartialEq, Eq)]
enum AskNext {
    Close,
    /// Open this library file, dropping the edits.
    Open(PathBuf),
    /// Start the new subassembly named in the Drawing panel.
    New,
    /// Open the copy the Copy subassembly… ask made.
    Copy,
}

/// A button in the unsaved-edits ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnsavedClick {
    Save,
    Discard,
    Cancel,
}

/// What the canvas has selected.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum Selection {
    #[default]
    None,
    Point(String),
    /// The link's number in the file, from 1.
    Link(usize),
    /// The origin's cross, with no point on it: Properties offers a point
    /// there (composer_points.rs).
    Origin,
    /// A shape, by its number in the file, from 1 (composer_shapes.rs).
    Shape(usize),
    /// Several points, links and shapes (never just one:
    /// [`Selection::of_all`]).
    Many { points: Vec<String>, links: Vec<usize>, shapes: Vec<usize> },
}

impl Selection {
    /// The selection of these points and links: one of them alone is the
    /// single selection the Properties window edits.
    fn of(points: Vec<String>, links: Vec<usize>) -> Self {
        Self::of_all(points, links, Vec::new())
    }

    /// As [`Self::of`], with shapes (by number).
    fn of_all(points: Vec<String>, links: Vec<usize>, shapes: Vec<usize>) -> Self {
        match (points.len(), links.len(), shapes.len()) {
            (0, 0, 0) => Self::None,
            (1, 0, 0) => Self::Point(points.into_iter().next().unwrap_or_default()),
            (0, 1, 0) => Self::Link(links[0]),
            (0, 0, 1) => Self::Shape(shapes[0]),
            _ => Self::Many { points, links, shapes },
        }
    }

    fn shapes(&self) -> Vec<usize> {
        match self {
            Self::Shape(number) => vec![*number],
            Self::Many { shapes, .. } => shapes.clone(),
            _ => Vec::new(),
        }
    }

    fn has_shape(&self, number: usize) -> bool {
        match self {
            Self::Shape(shape) => *shape == number,
            Self::Many { shapes, .. } => shapes.contains(&number),
            _ => false,
        }
    }

    fn points(&self) -> Vec<String> {
        match self {
            Self::Point(name) => vec![name.clone()],
            Self::Many { points, .. } => points.clone(),
            _ => Vec::new(),
        }
    }

    fn links(&self) -> Vec<usize> {
        match self {
            Self::Link(number) => vec![*number],
            Self::Many { links, .. } => links.clone(),
            _ => Vec::new(),
        }
    }

    fn has_point(&self, name: &str) -> bool {
        match self {
            Self::Point(point) => point == name,
            Self::Many { points, .. } => points.iter().any(|p| p == name),
            _ => false,
        }
    }

    fn has_link(&self, number: usize) -> bool {
        match self {
            Self::Link(link) => *link == number,
            Self::Many { links, .. } => links.contains(&number),
            _ => false,
        }
    }

    /// What is left of the selection in `sub` (after an undo, a rebuild).
    fn kept(&self, sub: &Subassembly) -> Self {
        match self {
            Self::Many { points, links, shapes } => Self::of_all(
                points.iter().filter(|name| sub.points.iter().any(|p| &p.name == *name)).cloned().collect(),
                links.iter().copied().filter(|n| *n <= sub.links.len()).collect(),
                shapes.iter().copied().filter(|n| *n <= sub.shapes.len()).collect(),
            ),
            Self::Shape(number) if *number > sub.shapes.len() => Self::None,
            Self::Origin if !sub.points_at((0.0, 0.0)).is_empty() => Self::None,
            other => other.clone(),
        }
    }
}

/// A line under the panel's Save button.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Status {
    text: String,
    error: bool,
}

impl Status {
    fn info(text: impl Into<String>) -> Self {
        Self { text: text.into(), error: false }
    }

    fn error(text: impl Into<String>) -> Self {
        Self { text: text.into(), error: true }
    }
}

/// Which table the bottom panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum TableView {
    #[default]
    Points,
    Links,
    Shapes,
}

/// One editable field of a point, so its error shows beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    /// A rule value, by its place in the rule kind's fields.
    Value(usize),
    Rule,
    Target,
    Condition,
}

impl Field {
    fn label(self, kind: RuleKind) -> &'static str {
        match self {
            Self::Value(index) => kind.fields().get(index).copied().unwrap_or("Value"),
            Self::Rule => "Rule",
            Self::Target => "Target",
            Self::Condition => "Placed only when",
        }
    }
}

/// The selected point's fields as typed. The text is kept as typed (valid
/// or not): a valid change is applied to the open file at once, so the
/// bones redraw live, while an invalid one is listed by
/// [`point_draft_errors`] beside its field and blocks Save.
#[derive(Debug, Clone, PartialEq)]
struct PointDraft {
    name: String,
    /// The rule's kind and its values as typed, in the order of
    /// [`RuleKind::fields`]. Every kind the engine has is edited here.
    kind: RuleKind,
    values: Vec<String>,
    /// Which values were typed into since they were last put on the file.
    /// An untouched one keeps the file's exact value (its text is rounded).
    touched: Vec<bool>,
    /// What the last switch of rule type or of From did to the point (it
    /// moved, a parameter no longer drives it); cleared by the next edit.
    rule_note: Option<String>,
    /// The rule value whose typing the last Undo step holds, and the
    /// history's depth then: typing on in the same field stays one step.
    undo_mark: Option<(usize, usize)>,
    from: String,
    /// The point's codes, in order: the first names its main feature
    /// line, each further one a line of its own along it.
    codes: Vec<String>,
    mark: Mark,
    /// Whether a rule field was changed since the draft was built. The
    /// rule is rewritten only then: a field shows a rounded value
    /// (`0.128` for `0.1275`), and editing the mark must not round the
    /// file's rule.
    rule_dirty: bool,
    /// Why the engine refused the parsed rule (a depth of 0, say): the
    /// point kept its last rule and Save is blocked.
    rule_error: Option<String>,
    /// The declared target slots as picked in the Properties window. Boxed
    /// so the draft enum stays small (its other variant is a link's code).
    targets: Box<TargetPick>,
    /// The point's rename box (composer_rename.rs), while it is open.
    rename: Option<rename::Rename>,
    /// The Superelevation and Shoulder ticks.
    superelevation: bool,
    shoulder: bool,
    /// "Placed only when": the condition as typed (composer_logic.rs).
    condition: Box<logic::ConditionDraft>,
}

/// The point's generic target slots as the Properties window has them.
#[derive(Debug, Clone, PartialEq, Default)]
struct TargetPick {
    target: Option<String>,
    elevation_target: Option<String>,
    /// Whether the slots were changed since the draft was built (a rename
    /// in the Assign panel changes the names without re-picking them, and
    /// must not be applied again).
    dirty: bool,
    /// Why the engine refused the pick: the point kept its last assignment
    /// and Save is blocked.
    error: Option<String>,
}

/// The selected link's editable field: its code.
#[derive(Debug, Clone, PartialEq)]
struct LinkDraft {
    number: usize,
    codes: Vec<String>,
}

/// What the Properties window edits, built from the open file when the
/// selection changes.
#[derive(Debug, Clone, PartialEq)]
enum Draft {
    Point(PointDraft),
    Link(LinkDraft),
}

impl Draft {
    fn selection(&self) -> Selection {
        match self {
            Self::Point(draft) => Selection::Point(draft.name.clone()),
            Self::Link(draft) => Selection::Link(draft.number),
        }
    }
}

/// One PKT the window imported, or tried to, this session: its report and
/// the library file it was written to, kept so the report can be re-opened
/// per file (composer plan, phase 1b).
#[derive(Debug)]
struct PktEntry {
    /// The `.pkt` file the user picked.
    source: PathBuf,
    /// The import, when the file was read. Its report is what the window
    /// lists.
    import: Option<PktImport>,
    /// The library file the subassembly was written to; `None` when the
    /// write was refused or skipped, or when the import failed.
    written: Option<PathBuf>,
    /// Why the import or its write failed.
    error: Option<String>,
}

impl PktEntry {
    /// The name the report window lists the entry by.
    fn label(&self) -> String {
        match &self.import {
            Some(import) => import.report.source.clone(),
            None => self.source.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| self.source.display().to_string()),
        }
    }
}

/// One import waiting for the answer to "this library file already exists".
#[derive(Debug)]
struct ImportAsk {
    import: PktImport,
    target: PathBuf,
}

/// The Import PKT dialog: a folder browser over the `.pkt` files it can
/// read, the files ticked, and the imports still to run (or the one waiting
/// on an overwrite answer). The composer has no native file dialog, so this
/// browser is the window's own and `--drive` can operate it.
#[derive(Debug)]
struct ImportDialog {
    folder: PathBuf,
    folder_text: String,
    /// The folder's subfolders and `.pkt` files, sorted by name.
    folders: Vec<PathBuf>,
    files: Vec<PathBuf>,
    /// One flag per scanned file: ticked for import.
    selected: Vec<bool>,
    /// The files still to import; the overwrite ask holds the loop.
    pending: VecDeque<PathBuf>,
    /// Where this run's entries start in the composer's `pkt_reports`.
    first: usize,
    ask: Option<ImportAsk>,
    /// Why the folder could not be read.
    error: Option<String>,
}

impl ImportDialog {
    /// A dialog at `folder`, with its `.pkt` files listed.
    fn open(folder: PathBuf) -> Self {
        let mut dialog = Self {
            folder_text: folder.display().to_string(),
            folder,
            folders: Vec::new(),
            files: Vec::new(),
            selected: Vec::new(),
            pending: VecDeque::new(),
            first: 0,
            ask: None,
            error: None,
        };
        dialog.rescan();
        dialog
    }

    /// List the folder's subfolders and `.pkt` files again.
    fn rescan(&mut self) {
        match scan_pkt_folder(&self.folder) {
            Ok((folders, files)) => {
                self.folders = folders;
                self.files = files;
                self.selected = vec![false; self.files.len()];
                self.error = None;
            }
            Err(error) => {
                self.folders.clear();
                self.files.clear();
                self.selected.clear();
                self.error = Some(error);
            }
        }
    }

    /// Enter `folder`, if it can be read; a refused folder keeps the old
    /// listing.
    fn set_folder(&mut self, folder: PathBuf) {
        match scan_pkt_folder(&folder) {
            Ok((folders, files)) => {
                self.folder = folder;
                self.folder_text = self.folder.display().to_string();
                self.folders = folders;
                self.files = files;
                self.selected = vec![false; self.files.len()];
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }

    /// The files ticked for import, in the listed order.
    fn chosen(&self) -> Vec<PathBuf> {
        self.files.iter().zip(&self.selected).filter(|(_, ticked)| **ticked).map(|(file, _)| file.clone()).collect()
    }
}

/// What the report window asks the composer to do after it closes: the
/// buttons cannot change the library while the report is being drawn.
#[derive(Debug, Clone, PartialEq)]
enum ReportAction {
    AddPoint(String),
    AddLink(String),
    MapPoint { from: String, to: String },
    MapLink { from: String, to: String },
}

/// The folders and `.pkt` files in `folder`, sorted by name ignoring case.
/// Hidden entries (a name starting with `.`) are left out.
fn scan_pkt_folder(folder: &Path) -> Result<(Vec<PathBuf>, Vec<PathBuf>), String> {
    let read = std::fs::read_dir(folder).map_err(|error| format!("Cannot read {}: {error}", folder.display()))?;
    let mut folders = Vec::new();
    let mut files = Vec::new();
    for entry in read {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            folders.push(path);
        } else if path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| extension.eq_ignore_ascii_case("pkt")) {
            files.push(path);
        }
    }
    // Names that tie ignoring case (`A.pkt`, `a.pkt`) break the tie on the exact name, so the order never depends on the folder's own.
    let by_name = |a: &PathBuf, b: &PathBuf| {
        let (a, b) = (a.file_name().unwrap_or_default().to_string_lossy(), b.file_name().unwrap_or_default().to_string_lossy());
        a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(&b))
    };
    folders.sort_by(by_name);
    files.sort_by(by_name);
    Ok((folders, files))
}

/// Which tab's view the window shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Subassembly,
    Assembly,
    Corridor,
}

/// `--tab`: the tab the window starts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartTab {
    Subassembly,
    Assembly,
    Corridor,
}

impl StartTab {
    /// The tab `--tab <name>` names, in any case.
    pub fn parse(name: &str) -> Result<Self, String> {
        match name.to_ascii_lowercase().as_str() {
            "subassembly" => Ok(Self::Subassembly),
            "assembly" => Ok(Self::Assembly),
            "corridor" => Ok(Self::Corridor),
            _ => Err(format!("--tab '{name}' is not a composer tab; give subassembly, assembly or corridor")),
        }
    }
}

/// The composer window's state and frame.
pub struct ComposerApp {
    library: PathBuf,
    /// The folder as typed; applied by Refresh or Enter.
    library_text: String,
    entries: Vec<LibraryEntry>,
    library_error: Option<String>,
    /// The shared P-code library, or the starter codes when the folder has
    /// none; `codes_error` says why a `codes.json` could not be read.
    codes: PCodeLibrary,
    codes_error: Option<String>,
    /// Which tab is showing.
    tab: Tab,
    /// The Assembly tab's assemblies and open piece stack (phase 5a).
    assembly: assembly::AssemblyState,
    /// The Corridor tab's state (composer_corridor.rs).
    corridor: corridor_tab::CorridorState,
    open: Option<OpenDoc>,
    /// Why the last open failed, shown until a file opens.
    open_error: Option<String>,
    /// The subassembly rename box (composer_rename.rs), while it is open.
    sub_rename: Option<rename::Rename>,
    /// The Copy… ask and a copy not yet written (composer_copy.rs).
    copy: copy::CopyState,
    selected: Selection,
    /// The selection's editable fields, rebuilt when the selection changes.
    edit: Option<Draft>,
    table: TableView,
    camera: Camera,
    /// The camera is fitted to the bones once the canvas size is known.
    fitted: bool,
    fit_size: egui::Vec2,
    /// The view's rectangle this frame, where the floating Properties
    /// window sits at the top right (the canvas runs before it).
    view_rect: Option<egui::Rect>,
    camera_touched: bool,
    fit_requested: bool,
    /// Save is waiting for "Save anyway" on these code warnings.
    warnings: Option<Vec<CodeWarning>>,
    /// The Import PKT dialog, when it is open.
    import: Option<ImportDialog>,
    /// Every PKT imported (or tried) this session, for its report.
    pkt_reports: Vec<PktEntry>,
    /// The report window's selected entry, an index into `pkt_reports`.
    report_open: Option<usize>,
    /// The folder the import dialog starts at next time.
    pkt_folder: PathBuf,
    /// A P-code added from a report or the Codes section takes an
    /// assignment side (the PKT's own side makes `ETW` into `ETW_L` or
    /// `ETW_R`).
    new_code_side: bool,
    /// The Codes section's name box: a point or link code to add to
    /// `codes.json` from the window itself.
    new_code_name: String,
    /// The Library section's filter over the file list.
    library_filter: String,
    /// The This subassembly section lists its code warnings.
    show_code_warnings: bool,
    status: Option<Status>,
    /// The Close button, the window's own close, or a library file click
    /// found edits that are not saved and is asking Save, Discard or
    /// Cancel; the window goes where it says once answered.
    unsaved: Option<AskNext>,
    /// Where the unsaved-edits ask's Save goes once the file is written
    /// (the code-warning ask can sit between the two).
    after_save: Option<AskNext>,
    close_now: bool,
    /// The desktop title last sent, so it is sent again only on a change.
    shown_title: String,
    screenshot: Option<ScreenshotTask>,
    drive: Option<Driver>,
    /// The drawing tools' state (composer_draw.rs).
    draw: draw::DrawState,
    /// The Assign section's inputs (composer_assign.rs).
    assign: assign::AssignState,
    /// The live test's state (composer_test.rs); never saved.
    live: live::LiveState,
    /// "Import from drawing" (composer_import.rs).
    drawing_import: drawing_import::State,
    /// An Insert in Drawing request OCS has not taken yet
    /// (composer_assembly.rs).
    insert_asked: Option<assembly::InsertAsked>,
    /// Library definitions marked for delete, and the Subassembly tab's
    /// history (composer_delete.rs).
    delete: delete::DeleteState,
    /// The Properties window's "Keep position" tick: a new From recomputes
    /// the rule's numbers so the point stays where it is.
    keep_position: bool,
    /// A Rule cell was clicked in the Points table: the Properties window
    /// puts the keyboard in the point's first rule field.
    focus_rule: bool,
    /// The point tools and the multi-selection's state (composer_points.rs).
    ptools: points::PointTools,
    /// Copy, paste and mirror (composer_clip.rs).
    clip: clip::ClipTools,
    /// The shape tool, a point drag and the measure (composer_shapes.rs).
    stools: shapes::ShapeTools,
    /// The Properties window's RME box while it is typed in (composer_rme.rs).
    rme_box: Option<rme::RmeBox>,
    /// RME's own items, for the RME item box to pick from (U8); read at
    /// start and on Refresh, read-only (`composer_rme_items.rs`).
    rme_items: rme::RmeItems,
}

impl ComposerApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        library: PathBuf,
        open: Option<String>,
        lines: Option<PathBuf>,
        screenshot: Option<ScreenshotTask>,
    ) -> Self {
        theme::apply(&cc.egui_ctx);
        let mut app = Self::assemble(library, screenshot);
        if let Some(name) = open {
            app.open_named(&name);
        }
        if let Some(path) = lines {
            app.open_imported(&path);
        }
        app
    }

    /// `--tab` and `--corridor`: start on `tab`, and with the project's
    /// corridor `corridor` open on the Corridor tab (RD_CORREDIT). Call it
    /// after [`Self::set_project`], which the corridor is read from.
    pub fn start_on(&mut self, tab: Option<StartTab>, corridor: Option<&str>, station: Option<f64>) {
        match tab {
            Some(StartTab::Subassembly) => self.tab = Tab::Subassembly,
            Some(StartTab::Assembly) => self.tab = Tab::Assembly,
            Some(StartTab::Corridor) => self.tab = Tab::Corridor,
            None => {}
        }
        if let Some(name) = corridor {
            self.tab = Tab::Corridor;
            self.corridor_start(name);
            if let Some(s) = station {
                self.corridor_select_station(s);
            }
        }
    }

    /// Everything [`Self::new`] sets up except the theme, so tests can
    /// build the window's state without a GL context.
    /// Test seam (the window hunt): the composer on `library` and
    /// `project`, started as `--tab`, `--corridor` and `--open` start it.
    #[cfg(test)]
    pub(crate) fn hunt_open(library: PathBuf, project: Option<PathBuf>, tab: Option<StartTab>, corridor: Option<&str>, open: Option<&str>) -> Self {
        let mut app = Self::assemble(library, None);
        if let Some(name) = open {
            app.open_named(name);
        }
        app.set_project(project);
        app.start_on(tab, corridor, None);
        app
    }

    fn assemble(library: PathBuf, screenshot: Option<ScreenshotTask>) -> Self {
        // A first install has no library folder: start one, so the window
        // has something to open (plan question 6, #1493).
        let seeded = composer_starter::seed_library(&library);
        let mut app = Self {
            library_text: library.display().to_string(),
            library,
            entries: Vec::new(),
            library_error: None,
            codes: PCodeLibrary::default(),
            codes_error: None,
            tab: Tab::Subassembly,
            assembly: assembly::AssemblyState::default(),
            corridor: corridor_tab::CorridorState::default(),
            open: None,
            open_error: None,
            sub_rename: None,
            copy: copy::CopyState::default(),
            selected: Selection::None,
            edit: None,
            table: TableView::Points,
            camera: Camera { center: Point::new(0.0, 0.0), scale: 1.0 },
            fitted: false,
            fit_size: egui::Vec2::ZERO,
            view_rect: None,
            camera_touched: false,
            fit_requested: false,
            warnings: None,
            import: None,
            pkt_reports: Vec::new(),
            report_open: None,
            pkt_folder: home_folder(),
            new_code_side: true,
            new_code_name: String::new(),
            library_filter: String::new(),
            show_code_warnings: false,
            status: None,
            unsaved: None,
            after_save: None,
            close_now: false,
            shown_title: String::new(),
            screenshot,
            drive: None,
            draw: draw::DrawState::default(),
            assign: assign::AssignState::default(),
            live: live::LiveState::default(),
            drawing_import: drawing_import::State::default(),
            insert_asked: None,
            delete: delete::DeleteState::default(),
            keep_position: true,
            focus_rule: false,
            ptools: points::PointTools::default(),
            clip: clip::ClipTools::default(),
            stools: shapes::ShapeTools::default(),
            rme_box: None,
            rme_items: rme::RmeItems::default(),
        };
        app.refresh();
        match seeded {
            Ok(true) => {
                app.status = Some(Status::info(format!("Created the starter library in {}", app.library.display())));
            }
            Ok(false) => {}
            Err(error) => app.library_error = Some(error),
        }
        app
    }

    /// Run a `--drive` script from the first frame.
    pub fn start_drive(&mut self, driver: Driver) {
        self.drive = Some(driver);
    }

    /// Rescan the library folder and reload the shared P-code library.
    fn refresh(&mut self) {
        // RME's items, for the RME item box (never under test).
        self.rme_items_refresh();
        // The Assembly tab follows the same folder: its list and the
        // subassemblies the live section places.
        self.assembly_refresh();
        match scan_library(&self.library) {
            Ok(mut entries) => {
                // A file marked for delete is gone from the list until Undo.
                entries.retain(|entry| !self.delete.marked(&entry.file));
                self.entries = entries;
                self.library_error = None;
            }
            Err(error) => {
                self.entries.clear();
                self.library_error = Some(error);
            }
        }
        let path = PCodeLibrary::path(&self.library);
        if !path.is_file() {
            self.codes = PCodeLibrary::default();
            self.codes_error = None;
            return;
        }
        match PCodeLibrary::load(&path) {
            Ok(codes) => {
                self.codes = codes;
                self.codes_error = None;
            }
            Err(error) => {
                // The starter codes keep the window usable; the panel says
                // the library file could not be read.
                self.codes = PCodeLibrary::default();
                self.codes_error = Some(error.to_string());
            }
        }
    }

    /// Take the folder as typed in the panel.
    ///
    /// Unlike the first start in [`Self::assemble`], a typed folder is
    /// never seeded: the field also applies on Enter and Refresh, so a typo
    /// would make a stray library. A missing folder is just an empty one.
    fn apply_folder(&mut self) {
        let typed = self.library_text.trim();
        if typed.is_empty() {
            self.library_error = Some("The library folder is empty.".to_owned());
            return;
        }
        self.library = PathBuf::from(typed);
        self.refresh();
        self.status = Some(Status::info(format!("Library folder: {}", self.library.display())));
    }

    /// Open the library entry called `name` (the file stem, ignoring case
    /// when no entry matches exactly), as `--open` does.
    fn open_named(&mut self, name: &str) {
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.label == name)
            .or_else(|| self.entries.iter().find(|entry| entry.label.eq_ignore_ascii_case(name)));
        match entry {
            Some(entry) => {
                let file = entry.file.clone();
                self.open_file(&file);
            }
            None => {
                let message = format!("No subassembly file '{name}.json' in {}", self.library.display());
                self.open_error = Some(message.clone());
                self.status = Some(Status::error(message));
            }
        }
    }

    /// Load a subassembly file and show its bones. A file the engine
    /// refuses is reported, and the previous file stays closed rather than
    /// half-shown.
    fn open_file(&mut self, file: &Path) {
        match Subassembly::load(file) {
            Ok(sub) => {
                let bones = sub.bones().map_err(|error| error.to_string());
                self.selected = Selection::None;
                self.edit = None;
                self.sub_rename = None;
                self.draw.reset();
                self.assign.reset();
                self.live.reset();
                self.unsaved = None;
                self.after_save = None;
                self.open = Some(OpenDoc { file: file.to_path_buf(), saved: sub.clone(), sub, bones });
                self.open_error = None;
                self.fitted = false;
                self.camera_touched = false;
                self.status = Some(Status::info(format!("Opened {}", file.display())));
            }
            Err(error) => {
                self.open = None;
                self.selected = Selection::None;
                self.edit = None;
                self.unsaved = None;
                self.after_save = None;
                let message = error.to_string();
                self.open_error = Some(message.clone());
                self.status = Some(Status::error(message));
            }
        }
    }

    /// Open the `--lines` file from `RD_COMPOSERPLINES` as a new, unsaved
    /// subassembly: each line is one polyline of the piece, already moved
    /// so the picked base point is the piece's origin. The name is the
    /// first free `Imported N`, so Save writes a new library file and never
    /// an existing one.
    fn open_imported(&mut self, path: &Path) {
        let lines = match civil_engine::view::read_drawing_lines(path) {
            Ok(lines) => lines,
            Err(error) => {
                self.open_error = Some(error.clone());
                self.status = Some(Status::error(error));
                return;
            }
        };
        if lines.is_empty() {
            let message = format!("{}: no lines to import", path.display());
            self.open_error = Some(message.clone());
            self.status = Some(Status::error(message));
            return;
        }
        let entities: Vec<Entity> = lines
            .iter()
            .map(|line| Entity::Polyline {
                vertices: line.points.iter().map(|p| [p.e, p.n]).collect(),
                closed: line.closed,
            })
            .collect();
        let name = self.first_free_import_name();
        let file = self.library.join(format!("{name}.json"));
        let empty = Subassembly {
            version: VERSION,
            name: name.clone(),
            side: Side::Right,
            parameters: Vec::new(),
            targets: Vec::new(),
            geometry: Vec::new(),
            points: Vec::new(),
            links: Vec::new(),
            shapes: Vec::new(),
            logic: None,
        };
        match draw::rebuild(&empty, None, &entities) {
            Ok(sub) => {
                let bones = sub.bones().map_err(|error| error.to_string());
                let count = entities.len();
                self.selected = Selection::None;
                self.edit = None;
                self.sub_rename = None;
                self.draw.reset();
                // Another file's value boxes and rename boxes name rows this
                // piece may not have: start them fresh, as `open_file` does.
                self.assign.reset();
                self.unsaved = None;
                self.after_save = None;
                self.open_error = None;
                self.fitted = false;
                self.camera_touched = false;
                self.status = Some(Status::info(format!(
                    "Imported {} as '{name}' (unsaved); Save writes {}.",
                    civil_engine::format::plural(count, "line"),
                    file.display()
                )));
                self.open = Some(OpenDoc { file, saved: empty, sub, bones });
            }
            Err(error) => {
                let message = format!("Cannot import the picked lines: {error}");
                self.open_error = Some(message.clone());
                self.status = Some(Status::error(message));
            }
        }
    }

    /// The first free `Imported`, `Imported 2`, … in the library folder.
    fn first_free_import_name(&self) -> String {
        (1..)
            .map(|n| if n == 1 { "Imported".to_owned() } else { format!("Imported {n}") })
            .find(|name| !self.library.join(format!("{name}.json")).exists())
            .expect("a free name exists")
    }

    /// Whether closing the window or opening another file would drop edits.
    fn has_unsaved(&self) -> bool {
        self.open.as_ref().is_some_and(OpenDoc::dirty)
    }

    /// The Close button and the window's own close go through here: close
    /// at once when nothing is unsaved, otherwise ask Save, Discard or
    /// Cancel.
    fn request_close(&mut self) {
        if self.close_now
            || self.unsaved.is_some()
            || self.after_save.is_some()
            || self.warnings.is_some()
            || self.assembly_ask_open()
            || self.corridor_ask_open()
            || self.delete.asking()
        {
            return;
        }
        // The Assembly tab's edits are asked about first; once they are
        // saved or discarded, the subassembly's own ask (if any) follows.
        if self.assembly_close_asked() {
            return;
        }
        if self.corridor_close_asked() {
            return;
        }
        if self.deletes_close_asked() {
            return;
        }
        self.request_leave(AskNext::Close);
    }

    /// A library entry click goes through here: open it at once when
    /// nothing is unsaved, otherwise ask first, as Close does.
    fn request_open(&mut self, file: PathBuf) {
        if self.close_now || self.unsaved.is_some() || self.after_save.is_some() || self.warnings.is_some() {
            return;
        }
        self.request_leave(AskNext::Open(file));
    }

    /// The New subassembly button: asks about unsaved edits first, as
    /// opening another file does.
    pub(super) fn request_new(&mut self) {
        if self.close_now || self.unsaved.is_some() || self.after_save.is_some() || self.warnings.is_some() {
            return;
        }
        self.request_leave(AskNext::New);
    }

    /// Ask about unsaved edits before leaving for `next`, or leave at once.
    fn request_leave(&mut self, next: AskNext) {
        if self.has_unsaved() {
            self.unsaved = Some(next);
        } else {
            self.leave(next);
        }
    }

    /// Go where the ask pointed: close the window, or open the file
    /// (dropping the edits).
    fn leave(&mut self, next: AskNext) {
        match next {
            AskNext::Close => self.close_now = true,
            AskNext::Open(file) => self.open_file(&file),
            AskNext::New => self.start_new_subassembly(),
            AskNext::Copy => self.start_copy(),
        }
    }

    /// Carry out the unsaved-edits ask's button. Save writes the file first;
    /// a save that cannot go ahead (a field does not read, or the write
    /// fails) keeps the window open with its edits and its status says why.
    /// Discard leaves without writing, and Cancel stays.
    fn click_unsaved(&mut self, click: UnsavedClick) {
        let Some(next) = self.unsaved.take() else { return };
        match click {
            UnsavedClick::Cancel => {}
            UnsavedClick::Discard => self.leave(next),
            UnsavedClick::Save => {
                self.after_save = Some(next);
                if !self.request_save() {
                    self.after_save = None;
                }
            }
        }
    }

    /// Whether the active tab has anything to save: its file differs from
    /// the one read or last saved. Each tab judges its own file. Save and
    /// Ctrl+S are off while it is clean (a refresh or a recalculation alone
    /// changes nothing the comparison sees). The window itself asks
    /// [`Self::save_state`], which adds marked deletes.
    #[cfg(test)]
    fn active_has_edits(&self) -> bool {
        match self.tab {
            Tab::Subassembly => self.has_unsaved(),
            Tab::Assembly => self.assembly_dirty(),
            Tab::Corridor => self.corridor_dirty(),
        }
    }

    /// Save the active tab's file: Ctrl+S and the title bar's Save button.
    fn request_save_active(&mut self) -> bool {
        match self.tab {
            Tab::Subassembly => self.request_save(),
            Tab::Assembly => self.assembly_request_save(),
            Tab::Corridor => self.corridor_request_save(),
        }
    }

    /// Fit the active tab's view on the next frame.
    fn request_fit(&mut self) {
        match self.tab {
            Tab::Subassembly => self.fit_requested = true,
            Tab::Assembly => self.assembly_request_fit(),
            Tab::Corridor => {}
        }
    }

    /// Save: a field the Properties window cannot read blocks the save (it
    /// is already marked beside the field); otherwise any code warnings are
    /// listed first, warn only. With none, the file is written at once.
    /// Returns whether the write went ahead or is waiting on the
    /// code-warning ask; `false` says the window's edits are still unsaved.
    fn request_save(&mut self) -> bool {
        if let Some(problem) = self.edit_problem() {
            self.status = Some(Status::error(format!("Save is blocked: {problem}")));
            return false;
        }
        let Some(doc) = &self.open else {
            self.status = Some(Status::error("Open a subassembly before saving."));
            return false;
        };
        let warnings = doc.sub.code_warnings(&self.codes);
        if warnings.is_empty() {
            self.write()
        } else {
            self.warnings = Some(warnings);
            true
        }
    }

    /// Write the open subassembly over its file, and say whether the bytes
    /// changed: a file the composer wrote before comes back byte for byte,
    /// while one written by hand is rewritten in the composer's own layout.
    /// Returns whether the file was written; a written file is the new
    /// saved state, and an ask waiting on the save goes on.
    fn write(&mut self) -> bool {
        let Some(doc) = self.open.as_mut() else { return false };
        let file = doc.file.clone();
        let before = std::fs::read(&file).ok();
        let result = doc.sub.save(&file);
        let written = result.is_ok();
        let status = match result {
            Ok(()) => {
                doc.saved = doc.sub.clone();
                let after = std::fs::read(&file).ok();
                let text = match (&before, &after) {
                    (Some(before), Some(after)) if before == after => {
                        format!("Saved {} (byte for byte)", file.display())
                    }
                    (Some(_), Some(_)) => format!(
                        "Saved {}. The file was rewritten: its bytes differed, so the composer keeps its own layout and field order",
                        file.display()
                    ),
                    _ => format!("Saved {}", file.display()),
                };
                // A piece saved for the first time joins the library list.
                self.refresh();
                Status::info(text)
            }
            Err(error) => Status::error(format!("The save failed: {error}")),
        };
        self.status = Some(status);
        if written {
            self.after_write();
        }
        written
    }

    /// "Save anyway" in the warning ask.
    fn save_anyway(&mut self) {
        self.warnings = None;
        self.write();
    }

    /// Open the Import PKT dialog at the folder last used, the home folder
    /// the first time.
    fn open_import(&mut self) {
        self.import = Some(ImportDialog::open(self.pkt_folder.clone()));
    }

    /// Take the files the import dialog has ticked and import them.
    fn import_chosen(&mut self) {
        let Some(dialog) = &self.import else { return };
        let chosen = dialog.chosen();
        if chosen.is_empty() {
            return;
        }
        self.import_files(chosen);
    }

    /// Import `files` in order. A file whose library name is already taken
    /// stops at the overwrite ask ([`Self::answer_overwrite`] continues);
    /// when nothing stops the run, the reports open on the first new entry.
    fn import_files(&mut self, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        let first = self.pkt_reports.len();
        let Some(dialog) = self.import.as_mut() else { return };
        dialog.pending = files.into();
        dialog.ask = None;
        dialog.first = first;
        self.run_pending_imports();
    }

    /// Import the queued files until the queue empties or one needs an
    /// overwrite answer.
    fn run_pending_imports(&mut self) {
        loop {
            let Some(dialog) = self.import.as_mut() else { return };
            let Some(path) = dialog.pending.pop_front() else {
                self.finish_import();
                return;
            };
            match pkt::import_pkt(&path, &self.codes) {
                Ok(import) => {
                    let target = self.library.join(format!("{}.json", import.subassembly.name));
                    if target.exists() {
                        dialog.ask = Some(ImportAsk { import, target });
                        return;
                    }
                    self.write_pkt(import, target);
                }
                Err(error) => {
                    let message = error.to_string();
                    self.pkt_reports.push(PktEntry {
                        source: path,
                        import: None,
                        written: None,
                        error: Some(message),
                    });
                }
            }
        }
    }

    /// "Overwrite" or "Skip" on a library file that already exists; the run
    /// continues either way.
    fn answer_overwrite(&mut self, overwrite: bool) {
        let Some(dialog) = self.import.as_mut() else { return };
        let Some(ask) = dialog.ask.take() else { return };
        if overwrite {
            self.write_pkt(ask.import, ask.target);
        } else {
            // The library file is kept as it is; the report still lists
            // what the file would have imported.
            let source = PathBuf::from(&ask.import.report.source);
            self.pkt_reports.push(PktEntry { source, import: Some(ask.import), written: None, error: None });
        }
        self.run_pending_imports();
    }

    /// Write an imported subassembly to `target`, open it and refresh the
    /// library; a failed write keeps the report with its error. The open
    /// file's unsaved edits are never dropped: the import is not opened
    /// while they exist, and overwriting that same file is refused until it
    /// is saved.
    fn write_pkt(&mut self, import: PktImport, target: PathBuf) {
        let source = PathBuf::from(&import.report.source);
        let open_is_target = self.open.as_ref().is_some_and(|doc| doc.file == target);
        if open_is_target && self.has_unsaved() {
            let message = format!(
                "Not imported: {} is open with unsaved edits. Save it first, then import again.",
                target.display()
            );
            self.pkt_reports.push(PktEntry { source, import: Some(import), written: None, error: Some(message) });
            return;
        }
        match import.subassembly.save(&target) {
            Ok(()) => {
                self.pkt_reports.push(PktEntry { source, import: Some(import), written: Some(target.clone()), error: None });
                self.refresh();
                // Opening the import would drop the edits still in the
                // window; its library entry asks for them once they are done.
                if !self.has_unsaved() {
                    self.open_file(&target);
                }
            }
            Err(error) => {
                let message = format!("Cannot write {}: {error}", target.display());
                self.pkt_reports.push(PktEntry { source, import: Some(import), written: None, error: Some(message) });
            }
        }
    }

    /// Close the import dialog and open the reports on the run's first
    /// entry.
    fn finish_import(&mut self) {
        let Some(dialog) = self.import.take() else { return };
        self.pkt_folder = dialog.folder;
        self.refresh();
        let first = dialog.first.min(self.pkt_reports.len());
        let count = self.pkt_reports.len().saturating_sub(first);
        self.report_open = Some(first);
        if count == 0 {
            self.status = Some(Status::error("No PKT file was imported.".to_owned()));
        } else {
            let written = self.pkt_reports[first..].iter().filter(|entry| entry.written.is_some()).count();
            self.status = Some(Status::info(format!(
                "Imported {written} of {count} PKT file{}; the report lists what each one converted and what it could not.",
                if count == 1 { "" } else { "s" }
            )));
        }
    }

    /// Add a code the report lists to `codes.json`: a P-code (taking a side
    /// or not, per the report's tick) or a link code.
    fn add_report_code(&mut self, point: bool, code: &str) {
        let mut codes = self.codes.clone();
        let added = if point {
            codes.add_point(PCode { name: code.to_owned(), side: self.new_code_side })
        } else {
            codes.add_link(code)
        };
        match added.and_then(|()| codes.save(&PCodeLibrary::path(&self.library))) {
            Ok(()) => {
                self.refresh();
                self.status = Some(Status::info(format!("Added '{}' to codes.json", code.trim())));
            }
            Err(error) => self.status = Some(Status::error(format!("codes.json: {error}"))),
        }
    }

    /// Add a code typed in the Codes section to `codes.json`: a point code
    /// (taking a side or not, per its tick) or a link code. The loaded
    /// library changes on success, so the Properties window's Code pickers
    /// list the new code without a Refresh; an empty name or a duplicate
    /// (point or link, ignoring case) is refused with the engine's message,
    /// and the box keeps what was typed.
    fn add_library_code(&mut self, point: bool) {
        let name = self.new_code_name.trim().to_owned();
        let mut codes = self.codes.clone();
        let added = if point {
            codes.add_point(PCode { name: name.clone(), side: self.new_code_side })
        } else {
            codes.add_link(&name)
        };
        match added.and_then(|()| codes.save(&PCodeLibrary::path(&self.library))) {
            Ok(()) => {
                self.codes = codes;
                self.new_code_name.clear();
                let what = if point { "point code" } else { "link code" };
                self.status = Some(Status::info(format!("Added {what} '{name}' to codes.json")));
            }
            Err(error) => self.status = Some(Status::error(format!("codes.json: {error}"))),
        }
    }

    /// Replace every use of `from` in the report's library file with the
    /// library code `to`, rewrite that file, and drop `from` from the report.
    /// The file as it is on disk is mapped, not the import-time copy, so
    /// edits saved since the import survive. A file open with edits the disk
    /// copy does not have is left alone (the message says to save or close it
    /// first), and the report lists the change only once the write succeeded.
    fn map_report_code(&mut self, index: usize, point: bool, from: &str, to: &str) {
        let Some(file) = self.pkt_reports.get(index).and_then(|entry| entry.written.clone()) else {
            self.status = Some(Status::error("This import has no library file to rewrite.".to_owned()));
            return;
        };
        if self.open_copy_differs(&file) {
            self.status =
                Some(Status::error(format!("Save or close {} before mapping its codes.", file.display())));
            return;
        }
        let mut sub = match Subassembly::load(&file) {
            Ok(sub) => sub,
            Err(error) => {
                self.status = Some(Status::error(format!("Cannot read {}: {error}", file.display())));
                return;
            }
        };
        // Every use of the code, first or not; a list that has `to`
        // already keeps it once.
        let map = |codes: &mut Vec<String>| {
            let had = codes.iter().any(|c| c.trim().eq_ignore_ascii_case(to.trim()));
            let mut seen = had;
            codes.retain_mut(|code| {
                if !code.trim().eq_ignore_ascii_case(from.trim()) {
                    return true;
                }
                if seen {
                    return false;
                }
                seen = true;
                *code = to.to_owned();
                true
            });
        };
        if point {
            sub.points.iter_mut().for_each(|p| map(&mut p.codes));
        } else {
            sub.links.iter_mut().for_each(|l| map(&mut l.codes));
        }
        let saved = sub
            .validate()
            .map_err(|error| error.to_string())
            .and_then(|()| sub.save(&file).map_err(|error| error.to_string()));
        match saved {
            Ok(()) => {
                if let Some(import) = self.pkt_reports.get_mut(index).and_then(|entry| entry.import.as_mut()) {
                    if point {
                        import.report.unknown_point_codes.retain(|code| !code.eq_ignore_ascii_case(from.trim()));
                    } else {
                        import.report.unknown_link_codes.retain(|code| !code.eq_ignore_ascii_case(from.trim()));
                    }
                    import.subassembly = sub;
                }
                if self.open.as_ref().is_some_and(|doc| doc.file == file) {
                    self.open_file(&file);
                }
                self.status = Some(Status::info(format!("Mapped '{from}' to '{to}' in {}", file.display())));
            }
            Err(error) => self.status = Some(Status::error(format!("The mapping failed: {error}"))),
        }
    }

    /// Whether the open file is `file` with edits the library file does not
    /// have yet, so rewriting the file would lose them.
    fn open_copy_differs(&self, file: &Path) -> bool {
        match (&self.open, Subassembly::load(file)) {
            (Some(doc), Ok(on_disk)) => doc.file == file && doc.sub != on_disk,
            _ => false,
        }
    }

    /// The warning ask's Cancel: nothing is written, so a close or a file
    /// open that was waiting on the save stays open with its edits.
    fn cancel_warnings(&mut self) {
        self.warnings = None;
        self.after_save = None;
    }

    /// Go where an answered ask pointed once the file is written.
    fn after_write(&mut self) {
        if let Some(next) = self.after_save.take() {
            self.leave(next);
        }
    }

    /// Rebuild the selection's draft when the selection (or the open file)
    /// changed; a draft for the same selection is kept, so text being typed
    /// is not thrown away by a redraw.
    fn sync_edit(&mut self) {
        let wanted = match &self.open {
            Some(doc) => draft_for(doc, &self.selected),
            None => None,
        };
        let same = match (&self.edit, &wanted) {
            (Some(current), Some(wanted)) => current.selection() == wanted.selection(),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.edit = wanted;
        }
    }

    /// The first thing blocking Save in the Properties window, if anything:
    /// a field that does not read as a value, or a rule the engine refused.
    fn edit_problem(&self) -> Option<String> {
        let doc = self.open.as_ref()?;
        let draft = self.edit.as_ref().filter(|draft| draft.selection() == self.selected)?;
        match draft {
            Draft::Point(draft) => point_draft_errors(draft, &doc.sub)
                .first()
                .map(|(field, error)| format!("{}: {error}", field.label(draft.kind))),
            // A link's code is picked from the library, so it always reads.
            Draft::Link(_) => None,
        }
    }

    /// Frame the bones on the canvas. The live test has its own window and
    /// its own camera, so its section is framed there, never here.
    fn fit(&mut self, rect: egui::Rect) {
        let bounds = self.open.as_ref().and_then(|doc| doc.bones.as_ref().ok()).and_then(bones_bounds);
        self.camera = Camera::fit_capped(bounds, rect, FIT_MARGIN);
        self.fit_size = rect.size();
    }

    /// Select a point under the pointer, else the origin's cross, else a
    /// link, else nothing (composer_points.rs).
    #[cfg(test)]
    fn click(&mut self, pointer: egui::Pos2, rect: egui::Rect) {
        self.click_select(pointer, rect, false);
    }
}

/// The bones' bounds in the camera's world (northing up, easting right),
/// starting from the origin so an empty piece still has a view.
fn bones_bounds(bones: &Bones) -> Option<(Point, Point)> {
    let mut points = bones.points.iter().map(|(_, x, y)| (*x, *y));
    let (mut min_x, mut min_y) = points.next()?;
    let (mut max_x, mut max_y) = (min_x, min_y);
    for (x, y) in points {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    // The origin is part of the drawing even when no placed point shows it.
    let (min_x, max_x) = (min_x.min(0.0), max_x.max(0.0));
    let (min_y, max_y) = (min_y.min(0.0), max_y.max(0.0));
    Some((Point::new(min_y, min_x), Point::new(max_y, max_x)))
}

/// How far `p` is from the segment `a`-`b`, in screen points.
fn distance_to_segment(p: egui::Pos2, a: egui::Pos2, b: egui::Pos2) -> f32 {
    let ab = b - a;
    let length_sq = ab.length_sq();
    if length_sq <= f32::EPSILON {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / length_sq).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// A rule as the table and the panel read it.
pub fn rule_summary(rule: &RuleTemplate) -> String {
    let value = |value: &ParamValue| match value {
        ParamValue::Number(n) => format_number(*n),
        ParamValue::Name(name) => name.clone(),
    };
    match rule {
        RuleTemplate::DeltaXY { dx, dy } => format!("ΔX {}, ΔY {}", value(dx), value(dy)),
        RuleTemplate::DeltaXAngle { dx, angle } => format!("ΔX {}, angle {}", value(dx), value(angle)),
        RuleTemplate::DeltaYAngle { dy, angle } => format!("ΔY {}, angle {}", value(dy), value(angle)),
        RuleTemplate::DeltaXSlope { dx, slope } => format!("ΔX {}, {}%", value(dx), value(slope)),
        RuleTemplate::DeltaYSlope { dy, slope } => format!("ΔY {}, {}%", value(dy), value(slope)),
        RuleTemplate::DeltaXOnSurface { dx } => format!("ΔX {} on the surface", value(dx)),
        RuleTemplate::SlopeToSurface { cut, fill } => {
            format!("Daylight to surface, cut {}%, fill {}%", value(cut), value(fill))
        }
        RuleTemplate::DistanceAngle { distance, angle } => format!("Distance {}, angle {}", value(distance), value(angle)),
        RuleTemplate::Depth { depth } => format!("Depth {}", value(depth)),
        RuleTemplate::WidthSlope { width, slope } => format!("Width {}, {}%", value(width), value(slope)),
        RuleTemplate::SideSlope { cut, fill, max_width, ditch_width, ditch_depth, foreslope } => format!(
            "Side slope to surface, cut {}:1, fill {}:1, up to {} m; ditch in cut {} wide, {} deep, foreslope {}:1",
            value(cut),
            value(fill),
            value(max_width),
            value(ditch_width),
            value(ditch_depth),
            value(foreslope)
        ),
        RuleTemplate::Intersection { a, b } => {
            let line = |l: &IntersectLine| match l {
                IntersectLine::Slope { point, slope } => format!("{point} at {}%", value(slope)),
                IntersectLine::Angle { point, angle } => format!("{point} at {}°", value(angle)),
                IntersectLine::Points { from, to } => format!("{from}–{to}"),
            };
            format!("Intersection of {} and {}", line(a), line(b))
        }
    }
}

/// The label drawn on a link in the bones view: its code, or nothing for a
/// link with no code (it is in no surface, not `TOP`).
/// A point's or link's codes in the Properties window: the codes as chips
/// (each with × to remove it), and a picker of the library's codes: a code
/// not on the list is added, one on it removed, and `none` clears them.
/// Codes are picked, never typed (#1477). Returns whether they changed.
fn code_chips(ui: &mut egui::Ui, id: &str, label: &str, none: &str, codes: &mut Vec<String>, library: &[String]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Code").size(theme::font::SMALL).color(theme::TEXT_DIM));
        let shown = if codes.is_empty() { none.to_owned() } else { codes.join(", ") };
        let combo = egui::ComboBox::from_id_salt(id).selected_text(shown.clone()).width(126.0).show_ui(ui, |ui| {
            if ui.selectable_label(codes.is_empty(), none).named(&format!("{label}: {none}")).clicked() {
                codes.clear();
                changed = true;
            }
            for code in library {
                let on = codes.iter().position(|c| c.trim().eq_ignore_ascii_case(code));
                let response = ui
                    .selectable_label(on.is_some(), code)
                    .named(&format!("{label}: {code}"))
                    .on_hover_text(if on.is_some() { "On the list: click to remove it" } else { "Add this code" });
                if response.clicked() {
                    match on {
                        Some(at) => {
                            codes.remove(at);
                        }
                        None => codes.push(code.clone()),
                    }
                    changed = true;
                }
            }
        });
        control::seen_value(combo.response, label, Kind::Button, || shown);
    });
    if codes.len() > 1 || codes.iter().any(|c| !library.iter().any(|l| l.eq_ignore_ascii_case(c.trim()))) {
        let mut remove = None;
        ui.horizontal_wrapped(|ui| {
            ui.add_space(theme::space::XS);
            for (at, code) in codes.iter().enumerate() {
                let chip = ui
                    .add(egui::Button::new(RichText::new(format!("{code} \u{00D7}")).size(theme::font::CAPTION)).small())
                    .named(&format!("{label} remove: {code}"))
                    .on_hover_text(if at == 0 { "The first code names the main line; click to remove it" } else { "Click to remove this code" });
                if chip.clicked() {
                    remove = Some(at);
                }
            }
        });
        if let Some(at) = remove {
            codes.remove(at);
            changed = true;
        }
    }
    changed
}

fn link_label(code: Option<&str>) -> String {
    code.unwrap_or_default().to_owned()
}

/// A number with trailing zeros dropped (`3.500` reads `3.5`).
fn format_number(number: f64) -> String {
    let text = format!("{number:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.is_empty() || text == "-0" {
        "0".to_owned()
    } else {
        text.to_owned()
    }
}

/// The tables' Aux column: auxiliary geometry is never in the corridor.
fn aux_cell(auxiliary: bool) -> String {
    if auxiliary { "aux" } else { "" }.to_owned()
}

fn mark_name(mark: Mark) -> &'static str {
    match mark {
        Mark::Always => "Always",
        Mark::CutOnly => "Cut only",
        Mark::FillOnly => "Fill only",
    }
}

/// A rule value as its field shows it.
fn param_text(value: &ParamValue) -> String {
    match value {
        ParamValue::Number(number) => format_number(*number),
        ParamValue::Name(name) => name.clone(),
    }
}

/// The draft for `selection`, or `None` when it names nothing in `doc`.
fn draft_for(doc: &OpenDoc, selection: &Selection) -> Option<Draft> {
    match selection {
        Selection::None | Selection::Origin | Selection::Shape(_) | Selection::Many { .. } => None,
        Selection::Point(name) => {
            let point = doc.sub.points.iter().find(|point| &point.name == name)?;
            Some(Draft::Point(PointDraft {
                name: point.name.clone(),
                kind: point.rule.kind(),
                values: point.rule.values().into_iter().map(param_text).collect(),
                touched: vec![false; point.rule.values().len()],
                rule_note: None,
                undo_mark: None,
                from: point.from.clone().unwrap_or_else(|| ORIGIN.to_owned()),
                codes: point.codes.clone(),
                mark: point.mark,
                rule_dirty: false,
                rule_error: None,
                targets: Box::new(TargetPick {
                    target: point.target.clone(),
                    elevation_target: point.elevation_target.clone(),
                    dirty: false,
                    error: None,
                }),
                rename: None,
                superelevation: point.superelevation,
                shoulder: point.shoulder,
                condition: Box::new(logic::ConditionDraft::of(&doc.sub, &point.name)),
            }))
        }
        Selection::Link(number) => {
            let link = doc.sub.links.get(number.checked_sub(1)?)?;
            Some(Draft::Link(LinkDraft { number: *number, codes: link.codes.clone() }))
        }
    }
}

/// A typed rule value: a finite number, a named number this subassembly
/// declares (`Width`, `-AX`, in any case), or an expression over them and
/// over earlier points (`Width-0.1`, `P4.Y - 0.13`).
fn parse_param(text: &str, parameters: &[Parameter]) -> Result<ParamValue, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("a value is needed".to_owned());
    }
    if let Ok(number) = text.parse::<f64>() {
        return if number.is_finite() {
            Ok(ParamValue::Number(number))
        } else {
            Err("the value is not a finite number".to_owned())
        };
    }
    let name = text.strip_prefix('-').or_else(|| text.strip_prefix('+')).unwrap_or(text);
    let plain = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.');
    if plain {
        // The name as the piece spells it, whatever case was typed.
        if let Some(real) = parameter_named(parameters, name) {
            return Ok(ParamValue::Name(format!("{}{real}", &text[..text.len() - name.len()])));
        }
        if !name.contains('.') {
            return Err(match parameter_like(parameters, name) {
                Some(near) => format!("'{name}' is not a Subassembly Parameter in this piece. Did you mean {near}?"),
                None => format!("'{name}' is not a Subassembly Parameter in this piece"),
            });
        }
    }
    // An expression (`Width-0.1`, `P4.Y - 0.13`): its syntax is checked
    // here; the names it reads are the engine's to check when the rule is
    // put on the point (`rule_error`).
    check_value_syntax(text).map_err(|error| error.to_string())?;
    Ok(ParamValue::Name(text.to_owned()))
}

/// The draft's rule when every field reads, or the field and reason for
/// each one that does not. A value that was not typed into keeps the exact
/// one `current` (the file's rule) has, when the kind is still the same.
fn parse_point_rule(
    draft: &PointDraft,
    current: &RuleTemplate,
    parameters: &[Parameter],
) -> Result<RuleTemplate, Vec<(Field, String)>> {
    let mut errors = Vec::new();
    let file = (current.kind() == draft.kind).then(|| current.values());
    let mut values = Vec::with_capacity(draft.values.len());
    for (index, text) in draft.values.iter().enumerate() {
        let touched = draft.touched.get(index).copied().unwrap_or(true);
        if let (false, Some(value)) = (touched, file.as_ref().and_then(|file| file.get(index))) {
            values.push((*value).clone());
            continue;
        }
        match parse_param(text, parameters) {
            Ok(value) => values.push(value),
            Err(error) => errors.push((Field::Value(index), error)),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    // An Intersection keeps its lines; only their slopes and angles are
    // typed here.
    if draft.kind == RuleKind::Intersection {
        return current.with_values(values).ok_or_else(|| vec![(Field::Rule, "The lines changed; pick the point again".to_owned())]);
    }
    RuleTemplate::from_values(draft.kind, values)
        .ok_or_else(|| vec![(Field::Rule, format!("{} takes {} values", draft.kind.label(), draft.kind.fields().len()))])
}

/// The fields of the point form that do not read, and why; any one of them
/// blocks Save.
fn point_draft_errors(draft: &PointDraft, sub: &Subassembly) -> Vec<(Field, String)> {
    let mut errors = Vec::new();
    // Fields the user has not touched still hold the file's own values.
    if draft.rule_dirty {
        if let Some(point) = sub.points.iter().find(|point| point.name == draft.name) {
            if let Err(field_errors) = parse_point_rule(draft, &point.rule, &sub.parameters) {
                errors.extend(field_errors);
            }
        }
        if let Some(error) = &draft.rule_error {
            errors.push((Field::Rule, error.clone()));
        }
    }
    // A target assignment the engine refused stays marked until it is
    // re-picked, whether or not the rule was touched in the same edit.
    if let Some(error) = &draft.targets.error {
        errors.push((Field::Target, error.clone()));
    }
    if let Some(error) = &draft.condition.error {
        errors.push((Field::Condition, error.clone()));
    }
    errors
}

/// Put the draft's fields on the open file and place the bones again, so
/// the view follows what is typed. Only the fields are touched: the rest of
/// the point (its name, flags) stays exactly as the file has it. A rule or
/// a target assignment the engine refuses leaves the point's last one in
/// place and is kept in `rule_error` / `targets.error`, which blocks Save.
fn apply_point_draft(draft: &mut PointDraft, doc: &mut OpenDoc) {
    let Some(index) = doc.sub.points.iter().position(|point| point.name == draft.name) else { return };
    {
        let point = &mut doc.sub.points[index];
        point.from = (draft.from != ORIGIN).then(|| draft.from.clone());
        point.codes = draft.codes.clone();
        point.mark = draft.mark;
        point.superelevation = draft.superelevation;
        point.shoulder = draft.shoulder;
    }
    draft.condition.apply(&mut doc.sub, &draft.name);
    draft.rule_error = None;
    if draft.rule_dirty {
        if let Ok(rule) = parse_point_rule(draft, &doc.sub.points[index].rule, &doc.sub.parameters) {
            if doc.sub.points[index].rule == rule {
                draft.rule_dirty = false;
                draft.touched.fill(false);
            } else {
                let before = std::mem::replace(&mut doc.sub.points[index].rule, rule);
                match doc.sub.bones() {
                    Ok(bones) => {
                        doc.bones = Ok(bones);
                        draft.rule_dirty = false;
                        draft.touched.fill(false);
                    }
                    Err(error) => {
                        doc.sub.points[index].rule = before;
                        draft.rule_error = Some(error.to_string());
                    }
                }
            }
        }
    }
    // The target slots: the engine says whether the picked targets fit the
    // rule. One it refuses is kept in the draft and the file keeps its last
    // assignment, as a refused rule does.
    draft.targets.error = None;
    if draft.targets.dirty {
        let point = &mut doc.sub.points[index];
        let before = (point.target.clone(), point.elevation_target.clone());
        point.target = draft.targets.target.clone();
        point.elevation_target = draft.targets.elevation_target.clone();
        if let Some(problem) = doc.sub.target_problem(&draft.name) {
            let point = &mut doc.sub.points[index];
            point.target = before.0;
            point.elevation_target = before.1;
            draft.targets.error = Some(problem);
        } else {
            draft.targets.dirty = false;
        }
    }
    doc.bones = doc.sub.bones().map_err(|error| error.to_string());
}

/// Put the link draft's code on the open file and place the bones again
/// (the canvas labels the link with its code).
fn apply_link_draft(draft: &LinkDraft, doc: &mut OpenDoc) {
    let Some(index) = draft.number.checked_sub(1) else { return };
    let Some(link) = doc.sub.links.get_mut(index) else { return };
    if link.codes == draft.codes {
        return;
    }
    link.codes = draft.codes.clone();
    doc.bones = doc.sub.bones().map_err(|error| error.to_string());
}

/// The points a point may start from: the origin, then the points defined
/// before it (the engine's order rule).
fn start_options(doc: &OpenDoc, name: &str) -> Vec<String> {
    std::iter::once(ORIGIN.to_owned())
        .chain(
            doc.sub
                .points
                .iter()
                .take_while(|point| point.name != name)
                .map(|point| point.name.clone()),
        )
        .collect()
}

/// Show `rule` in the draft's rule fields, as the file now has it.
fn set_rule_fields(draft: &mut PointDraft, rule: &RuleTemplate) {
    draft.kind = rule.kind();
    draft.values = rule.values().into_iter().map(param_text).collect();
    draft.touched = vec![false; draft.values.len()];
    draft.rule_dirty = false;
    draft.rule_error = None;
}

/// What a switch of rule type or of From did, for the line under the rule:
/// how far the point moved when the rule could not hold its place, and the
/// Subassembly Parameters that no longer drive it. `None` when it stayed
/// put with its names.
fn switch_note(switch: &RuleSwitch) -> Option<String> {
    let kind = switch.rule.kind();
    let mut notes: Vec<String> = Vec::new();
    match switch.moved {
        Some(moved) if moved > 1e-6 => notes.push(format!(
            "The point moved {} m: {} cannot place it exactly where it was.",
            format_number(moved),
            kind.label()
        )),
        Some(_) => {}
        None if kind.needs_ground() => {
            notes.push("The ground places this point now: the Live test shows it, the bones view cannot.".to_owned());
        }
        None => notes.push("The point had no fixed place: it starts from plain values.".to_owned()),
    }
    if !switch.unbound.is_empty() {
        notes.push(format!(
            "{} no longer drive{} this point: the values are numbers now.",
            switch.unbound.join(", "),
            if switch.unbound.len() == 1 { "s" } else { "" }
        ));
    }
    (!notes.is_empty()).then(|| notes.join(" "))
}

/// Switch the point to another rule type, there and then. Any switch goes
/// through: the engine keeps the point where it is when the new type can,
/// and gives the nearest values when it cannot (the note says how far the
/// point went). Only a rule the piece itself cannot take (the bones refuse
/// it) leaves the point as it was, with the reason.
fn switch_rule_kind(draft: &mut PointDraft, doc: &mut OpenDoc, kind: RuleKind) {
    let Some(index) = doc.sub.points.iter().position(|point| point.name == draft.name) else { return };
    if doc.sub.points[index].rule.kind() == kind {
        return;
    }
    match doc.sub.rule_as(&draft.name, kind) {
        Ok(switch) => {
            doc.sub.points[index].rule = switch.rule.clone();
            set_rule_fields(draft, &switch.rule);
            draft.rule_note = switch_note(&switch);
        }
        Err(error) => draft.rule_note = Some(format!("Not switched to {}: {error}", kind.label())),
    }
}

/// Put an Intersection's changed lines on the point. Lines that do not
/// meet leave the point unplaced (the bones say why); a line through a
/// point the piece refuses keeps the old lines, with the reason.
fn set_intersection_lines(draft: &mut PointDraft, doc: &mut OpenDoc, rule: &RuleTemplate) {
    let Some(index) = doc.sub.points.iter().position(|point| point.name == draft.name) else { return };
    let before = std::mem::replace(&mut doc.sub.points[index].rule, rule.clone());
    match doc.sub.bones() {
        Ok(_) => set_rule_fields(draft, rule),
        Err(error) => {
            doc.sub.points[index].rule = before;
            draft.rule_note = Some(format!("Not changed: {error}"));
        }
    }
}

/// The two lines of an Intersection point in the Properties window: how
/// each is given (a point and a slope, a point and an angle, or two
/// points) and its points; its slope or angle is a rule value below.
/// `starts` are the points a line may go through (the origin and the
/// points before this one). Returns the rule with a changed line.
fn intersection_lines(ui: &mut egui::Ui, rule: &RuleTemplate, starts: &[String], bones: Option<&Bones>) -> Option<RuleTemplate> {
    let RuleTemplate::Intersection { a, b } = rule else { return None };
    let placed = |name: &str| bones.and_then(|bones| bones.get(name));
    let mut lines = [a.clone(), b.clone()];
    let mut changed = false;
    for (i, line) in lines.iter_mut().enumerate() {
        let n = i + 1;
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Line {n}")).size(theme::font::SMALL).color(theme::TEXT_DIM));
            let by = line.by();
            let combo = egui::ComboBox::from_id_salt(("composer-line-by", i)).selected_text(by.label()).width(126.0).show_ui(ui, |ui| {
                for other in LineBy::ALL {
                    if ui.selectable_label(by == other, other.label()).named(&format!("Line {n}: {}", other.label())).clicked() && by != other {
                        *line = line.switched(other, &placed, starts);
                        changed = true;
                    }
                }
            });
            control::seen_value(combo.response, &format!("Line {n}"), Kind::Button, || by.label().to_owned());
        });
        let words: &[&str] = if line.by() == LineBy::Points { &["through", "and"] } else { &["through"] };
        for (k, (word, name)) in words.iter().zip(line.points_mut()).enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(*word).size(theme::font::SMALL).color(theme::TEXT_DIM));
                let combo = egui::ComboBox::from_id_salt(("composer-line-point", i, k)).selected_text(name.clone()).width(126.0).show_ui(ui, |ui| {
                    for start in starts {
                        if ui.selectable_label(name == start, start).named(&format!("Line {n} {word}: {start}")).clicked() && name != start {
                            *name = start.clone();
                            changed = true;
                        }
                    }
                });
                control::seen_value(combo.response, &format!("Line {n} {word}"), Kind::Button, || name.clone());
            });
        }
    }
    let [a, b] = lines;
    changed.then_some(RuleTemplate::Intersection { a, b })
}

/// The labels of an Intersection's rule values: each line with a slope or
/// an angle has one.
fn intersection_labels(rule: &RuleTemplate) -> Vec<String> {
    let RuleTemplate::Intersection { a, b } = rule else { return Vec::new() };
    [a, b]
        .iter()
        .enumerate()
        .filter_map(|(i, line)| match line.by() {
            LineBy::Slope => Some(format!("Line {} slope %", i + 1)),
            LineBy::Angle => Some(format!("Line {} angle °", i + 1)),
            LineBy::Points => None,
        })
        .collect()
}

/// The draft's From was changed with Keep position on: put it on the point
/// with the rule's numbers worked out again, so the point stays where it
/// is. A point the ground places has no place to keep; its From is simply
/// changed (by [`apply_point_draft`]).
fn restart_in_place(draft: &mut PointDraft, doc: &mut OpenDoc) {
    let Some(index) = doc.sub.points.iter().position(|point| point.name == draft.name) else { return };
    let from = (draft.from != ORIGIN).then(|| draft.from.clone());
    if doc.sub.points[index].from == from {
        return;
    }
    let Ok(switch) = doc.sub.rule_from(&draft.name, from.as_deref()) else { return };
    doc.sub.points[index].from = from;
    doc.sub.points[index].rule = switch.rule.clone();
    set_rule_fields(draft, &switch.rule);
    draft.rule_note = switch_note(&switch);
}

/// What the Properties window's point fields changed in one frame.
#[derive(Debug, Clone, Default)]
struct PointEdit {
    /// A rule type picked in the dropdown.
    kind: Option<RuleKind>,
    /// An Intersection's lines changed (how one is given, or its points):
    /// the rule with them.
    lines: Option<RuleTemplate>,
    /// From was changed.
    from: bool,
    /// The rule value typed into, when typing is all that happened.
    value: Option<usize>,
}

/// The line under a rule value that follows a Subassembly Parameter: what
/// it follows and how to change that.
fn bound_hint(text: &str, parameters: &[(String, f64)]) -> Option<String> {
    let text = text.trim();
    let (sign, name) = match text.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, text.strip_prefix('+').unwrap_or(text)),
    };
    let (name, value) = parameters
        .iter()
        .find(|(parameter, _)| parameter == name)
        .or_else(|| parameters.iter().find(|(parameter, _)| parameter.eq_ignore_ascii_case(name)))?;
    Some(format!(
        "Follows {name} (now {}). Type a number to unbind it, or another Subassembly Parameter's name.",
        format_number(sign * value)
    ))
}

/// The text a rule field takes when its dropdown picks `parameter`, or
/// "number" (`None`: the value the field has now, as a plain number).
/// `None` back when the pick changes nothing.
fn pick_rule_value(text: &str, parameter: Option<&str>, parameters: &[(String, f64)]) -> Option<String> {
    let new = match parameter {
        Some(name) => name.to_owned(),
        None => {
            let typed = text.trim();
            let (sign, name) = match typed.strip_prefix('-') {
                Some(rest) => (-1.0, rest),
                None => (1.0, typed.strip_prefix('+').unwrap_or(typed)),
            };
            let (_, value) = parameters.iter().find(|(parameter, _)| parameter.eq_ignore_ascii_case(name))?;
            format_number(sign * value)
        }
    };
    (new != text).then_some(new)
}

/// A labelled rule field, with its error under it; true when the text
/// changed. `focus` puts the keyboard in it.
fn rule_field(
    ui: &mut egui::Ui,
    index: usize,
    label: &str,
    value: &mut String,
    error: Option<String>,
    focus: bool,
    parameters: &[(String, f64)],
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(theme::font::SMALL).color(theme::TEXT_DIM));
        let response = ui
            .add(egui::TextEdit::singleline(value).id_salt(("composer-rule-field", index)).desired_width(104.0))
            .on_hover_text(
                "A number, the name of a Subassembly Parameter of this piece (Assign), or an expression: Width-0.1, P4.Y - 0.13 (+ - * / ( ) abs min max; P4.X and P4.Y read a point earlier in the table)",
            );
        if focus {
            response.request_focus();
        }
        changed = response.changed();
        // The control's name leaves the unit out ("Rule Slope"), as the
        // drive scripts have it.
        let name = label.trim_end_matches([' ', '%', '°', ':', '1']);
        control::seen_value(response, &format!("Rule {name}"), Kind::Field, || value.clone());
        // Pick instead of typing: a plain number, or one of the piece's
        // Subassembly Parameters.
        let menu = ui.menu_button("\u{23f7}", |ui| {
            if ui.button("number").named(&format!("Rule {name} follows: number")).clicked() {
                if let Some(text) = pick_rule_value(value, None, parameters) {
                    *value = text;
                    changed = true;
                }
                ui.close();
            }
            for (parameter, _) in parameters {
                if ui.button(parameter).named(&format!("Rule {name} follows: {parameter}")).clicked() {
                    if let Some(text) = pick_rule_value(value, Some(parameter), parameters) {
                        *value = text;
                        changed = true;
                    }
                    ui.close();
                }
            }
            if parameters.is_empty() {
                ui.label(RichText::new("No Subassembly Parameters yet (Assign adds them).").size(theme::font::TINY).color(theme::TEXT_DIM));
            }
        });
        menu.response.on_hover_text("Follow a Subassembly Parameter, or go back to a plain number").named(&format!("Rule {name} follows"));
    });
    if let Some(error) = error {
        ui.label(RichText::new(error).size(theme::font::TINY).color(theme::DANGER));
    }
    changed
}

impl ComposerApp {
    /// Put what the Properties window's point fields changed on the open
    /// file, as one Undo step: a new rule type and a new From (kept in
    /// place when Keep position is ticked) first, then the typed fields.
    /// Typing on in the same rule value stays one step.
    fn commit_point_edit(&mut self, draft: &mut PointDraft, edit: PointEdit) {
        let depth = self.draw.history_depth().0;
        let keep = self.keep_position;
        let Some(doc) = self.open.as_mut() else { return };
        let before = doc.sub.clone();
        draft.rule_note = None;
        if let Some(kind) = edit.kind {
            switch_rule_kind(draft, doc, kind);
        }
        if let Some(rule) = &edit.lines {
            set_intersection_lines(draft, doc, rule);
        }
        if edit.from && keep {
            restart_in_place(draft, doc);
        }
        apply_point_draft(draft, doc);
        if doc.sub == before {
            return;
        }
        let typing_on = edit.value.is_some_and(|index| draft.undo_mark == Some((index, depth)));
        if !typing_on {
            self.draw.record_edit(before);
        }
        draft.undo_mark = edit.value.map(|index| (index, self.draw.history_depth().0));
    }

    /// The Properties window's fields for a point: its P-code, From, rule
    /// and Mark.
    /// A valid change goes straight into the open file, so the bones redraw
    /// as it is typed; an invalid one stays in the draft and is shown beside
    /// its field until it is fixed (Save is blocked meanwhile).
    fn point_panel(&mut self, ui: &mut egui::Ui, name: &str) {
        let Some(draft) = self.edit.take() else { return };
        let mut draft = match draft {
            Draft::Point(draft) if draft.name == name => draft,
            other => {
                self.edit = Some(other);
                return;
            }
        };
        let Some(doc) = self.open.as_mut() else {
            self.edit = Some(Draft::Point(draft));
            return;
        };
        // The point's name: Rename opens a box; the references inside the
        // piece follow when it is committed (composer_rename.rs).
        let mut rename_commit: Option<String> = None;
        if let Some(box_) = &mut draft.rename {
            let (mut commit, mut cancel) = (false, false);
            rename::rename_row(ui, box_, &mut commit, &mut cancel);
            if commit {
                rename_commit = Some(box_.text.clone());
            } else if cancel {
                draft.rename = None;
            }
        } else {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Name").size(theme::font::SMALL).color(theme::TEXT_DIM));
                ui.label(RichText::new(&draft.name).monospace().size(theme::font::LABEL));
                if rename::rename_button(ui) {
                    draft.rename = Some(rename::Rename::start(&draft.name));
                }
            });
        }
        let mut changed = false;

        // The P-code: picked from the library, never typed free (#1477).
        let codes: Vec<String> = self.codes.points.iter().map(|code| code.name.clone()).collect();
        let line_by_name = doc.sub.points.iter().any(|point| point.name == draft.name && point.line_by_name);
        changed |= code_chips(ui, "composer-point-code", "Point code", "(none)", &mut draft.codes, &codes);
        for code in &draft.codes {
            if !line_by_name && self.codes.find_point(code).is_none() {
                ui.label(
                    RichText::new(format!("'{code}' is not in codes.json: Save lists it as a warning."))
                        .size(theme::font::TINY)
                        .color(theme::WARNING),
                );
            }
        }
        if line_by_name {
            ui.label(
                RichText::new("The feature line uses the point's name, not its code.")
                    .size(theme::font::TINY)
                    .color(theme::TEXT_DIM),
            );
        }

        // F5: the RME item this point's feature line is measured for.
        let rme_commit = {
            let stored = doc.sub.points.iter().find(|p| p.name == draft.name).map(|p| p.rme.clone()).unwrap_or_default();
            let rate = doc.bones.as_ref().ok().and_then(|b| doc.sub.rme_rate(b, RmeKind::Point, 0, &draft.name));
            rme::rme_field(ui, &mut self.rme_box, &self.rme_items, &format!("point:{}", draft.name), &stored, rate.as_deref(), RmeKind::Point)
        };

        // From: the origin, or a point defined before this one.
        let mut edit = PointEdit::default();
        let from_before = draft.from.clone();
        let starts = start_options(doc, &draft.name);
        ui.horizontal(|ui| {
            ui.label(RichText::new("From").size(theme::font::SMALL).color(theme::TEXT_DIM));
            let combo = egui::ComboBox::from_id_salt("composer-point-from")
                .selected_text(draft.from.clone())
                .width(126.0)
                .show_ui(ui, |ui| {
                    for start in &starts {
                        if ui.selectable_label(&draft.from == start, start).named(&format!("Point from: {start}")).clicked() {
                            draft.from = start.clone();
                            changed = true;
                        }
                    }
                });
            control::seen_value(combo.response, "Point from", Kind::Button, || draft.from.clone());
        });
        edit.from = draft.from != from_before;
        let keep = ui
            .checkbox(&mut self.keep_position, RichText::new("Keep position").size(theme::font::SMALL))
            .on_hover_text("A new From works the rule's numbers out again, so the point stays where it is. Unticked, the rule keeps its numbers and the point moves with its new start.");
        control::seen_value(keep, "Keep position", Kind::Button, || self.keep_position.to_string());

        // The rule: its type, then that type's own fields. Every type is
        // offered for every point; a switch keeps the point where it is
        // when the new type can (commit_point_edit).
        ui.horizontal(|ui| {
            ui.label(RichText::new("Rule").size(theme::font::SMALL).color(theme::TEXT_DIM));
            let combo = egui::ComboBox::from_id_salt("composer-point-rule-kind")
                .selected_text(draft.kind.label())
                .width(126.0)
                .show_ui(ui, |ui| {
                    for kind in RuleKind::ALL {
                        if ui.selectable_label(draft.kind == kind, kind.label()).named(&format!("Rule type: {}", kind.label())).clicked() && draft.kind != kind {
                            edit.kind = Some(kind);
                        }
                    }
                });
            control::seen_value(combo.response, "Rule type", Kind::Button, || draft.kind.label().to_owned());
        });
        // An Intersection: its two lines, then their slopes and angles.
        let current = doc.sub.points.iter().find(|point| point.name == draft.name).map(|point| point.rule.clone());
        let mut labels: Vec<String> = draft.kind.fields().iter().map(|label| (*label).to_owned()).collect();
        if let Some(rule @ RuleTemplate::Intersection { .. }) = current.as_ref().filter(|_| draft.kind == RuleKind::Intersection) {
            edit.lines = intersection_lines(ui, rule, &starts, doc.bones.as_ref().ok());
            labels = intersection_labels(rule);
            if let Some((_, why)) = doc.bones.as_ref().ok().and_then(|bones| bones.missed.iter().find(|(name, _)| *name == draft.name)) {
                ui.label(RichText::new(format!("Not placed: {why}.")).size(theme::font::TINY).color(theme::WARNING));
            }
        }
        let errors = point_draft_errors(&draft, &doc.sub);
        let error = |field: Field| errors.iter().find(|(f, _)| *f == field).map(|(_, text)| text.clone());
        let parameters = doc.sub.parameter_values(&[]).unwrap_or_default();
        let focus = std::mem::take(&mut self.focus_rule);
        for index in 0..draft.values.len() {
            let label = labels.get(index).map(String::as_str).unwrap_or("Value");
            let field_error = error(Field::Value(index));
            let unread = field_error.is_some();
            if rule_field(ui, index, label, &mut draft.values[index], field_error, focus && index == 0, &parameters) {
                draft.touched[index] = true;
                draft.rule_dirty = true;
                edit.value = Some(index);
                changed = true;
            }
            if !unread {
                if let Some(hint) = bound_hint(&draft.values[index], &parameters) {
                    ui.label(RichText::new(hint).size(theme::font::TINY).color(theme::TEXT_DIM));
                } else if draft.rule_error.is_none() && ParamValue::Name(draft.values[index].clone()).is_expression() {
                    // What an expression comes to now.
                    if let Ok(value) = doc.sub.rule_value_now(&draft.name, index) {
                        ui.label(RichText::new(format!("= {}", format_number(value))).size(theme::font::TINY).color(theme::TEXT_DIM));
                    }
                }
            }
        }
        if let Some(error) = error(Field::Rule) {
            ui.label(RichText::new(error).size(theme::font::TINY).color(theme::DANGER));
        }
        if let Some(note) = &draft.rule_note {
            ui.label(RichText::new(note).size(theme::font::TINY).color(theme::WARNING));
        }

        ui.horizontal(|ui| {
            ui.label(RichText::new("Mark").size(theme::font::SMALL).color(theme::TEXT_DIM));
            let combo = egui::ComboBox::from_id_salt("composer-point-mark")
                .selected_text(mark_name(draft.mark))
                .width(126.0)
                .show_ui(ui, |ui| {
                    for mark in [Mark::Always, Mark::CutOnly, Mark::FillOnly] {
                        if ui.selectable_label(draft.mark == mark, mark_name(mark)).named(&format!("Point mark: {}", mark_name(mark))).clicked() {
                            draft.mark = mark;
                            changed = true;
                        }
                    }
                });
            control::seen_value(combo.response, "Point mark", Kind::Button, || mark_name(draft.mark).to_owned());
        });

        // Placed only when: the logic block's condition for this point, as
        // rows and raw text, with its answer now (composer_logic.rs).
        let preview = (!draft.condition.text.trim().is_empty())
            .then(|| logic::logic_preview(&doc.sub, &self.codes, &self.live.inputs, self.live.preview_as));
        let condition = logic::condition_editor(ui, &mut draft.condition, &doc.sub, &draft.name, preview.as_ref());
        if condition.changed {
            draft.condition.dirty = true;
            changed = true;
            edit.value = condition.typing;
        }
        if !draft.condition.text.trim().is_empty() || doc.sub.logic().ok().flatten().is_some() {
            logic::preview_as(ui, &mut self.live.preview_as, doc.sub.side);
        }
        if logic::flag_ticks(ui, &mut draft.superelevation, &mut draft.shoulder) {
            changed = true;
            edit.value = None;
        }
        // Auxiliary: its own Undo step, made once the draft is put back.
        let was_auxiliary = doc.sub.points.iter().any(|p| p.name == draft.name && p.auxiliary);
        let mut auxiliary = was_auxiliary;
        let tick = ui.checkbox(&mut auxiliary, RichText::new("Auxiliary").size(theme::font::SMALL)).on_hover_text(points::AUXILIARY_HOVER);
        control::seen_value(tick, "Point auxiliary", Kind::Button, || auxiliary.to_string());

        // The generic target slots, picked from the piece's targets
        // (composer_assign.rs). A pick the engine refuses is kept in the
        // draft with its error and blocks Save, like a rule value.
        changed |= assign::point_targets(ui, &mut draft, &doc.sub);

        if changed || edit.kind.is_some() || edit.lines.is_some() {
            // Anything but typing in one rule value is an Undo step of its own.
            if edit.kind.is_some() || edit.from || edit.lines.is_some() {
                edit.value = None;
            }
            self.commit_point_edit(&mut draft, edit);
        }
        if auxiliary != was_auxiliary && rename_commit.is_none() {
            let name = draft.name.clone();
            self.edit = Some(Draft::Point(draft));
            self.set_auxiliary(&[name], &[], auxiliary);
            return;
        }
        // The rename goes last so the other fields are already in the file;
        // it is no drawing step, so Undo steps back over it on its own.
        if let Some(text) = rename_commit {
            let old = draft.name.clone();
            match rename::rename_point(self, &old, &text) {
                Ok(done) => {
                    let new = done.name.clone();
                    draft.name = new.clone();
                    // A file this build would refuse could have a point
                    // starting from itself; the draft must not write the
                    // old name back on its next field edit.
                    if draft.from == old {
                        draft.from = new.clone();
                    }
                    draft.rename = None;
                    self.selected = Selection::Point(new.clone());
                    let mut message =
                        format!("Renamed point '{old}' to '{new}'; its links, shapes, From and conditions follow.");
                    if let Some(warning) = done.warning {
                        message.push(' ');
                        message.push_str(&warning);
                    }
                    self.status = Some(Status::info(message));
                }
                Err(error) => {
                    // Keep the box open with what was typed, so it can be fixed.
                    if let Some(box_) = &mut draft.rename {
                        box_.text = text;
                        box_.focused = false;
                    }
                    self.status = Some(Status::error(error));
                }
            }
        }
        let name = draft.name.clone();
        self.edit = Some(Draft::Point(draft));
        if let Some(codes) = rme_commit {
            self.set_rme(RmeKind::Point, 0, &name, &codes);
        }
    }

    /// The Properties window's fields for a link: its code, picked from
    /// codes.json (#1491). From, To and Mark stay read-only.
    fn link_panel(&mut self, ui: &mut egui::Ui, number: usize) {
        let Some(draft) = self.edit.take() else { return };
        let mut draft = match draft {
            Draft::Link(draft) if draft.number == number => draft,
            other => {
                self.edit = Some(other);
                return;
            }
        };
        let Some(doc) = self.open.as_mut() else {
            self.edit = Some(Draft::Link(draft));
            return;
        };
        let Some(index) = number.checked_sub(1) else {
            self.edit = Some(Draft::Link(draft));
            return;
        };
        let Some(link) = doc.sub.links.get(index) else {
            self.edit = Some(Draft::Link(draft));
            return;
        };
        let rows = [
            ("From", link.from.clone()),
            ("To", link.to.clone()),
            ("Mark", mark_name(link.mark).to_owned()),
        ];
        let was_auxiliary = link.auxiliary;
        let at_auxiliary_point = doc.sub.points.iter().any(|p| p.auxiliary && (p.name == link.from || p.name == link.to));
        for (key, value) in rows {
            ui.horizontal(|ui| {
                ui.label(RichText::new(key).size(theme::font::SMALL).color(theme::TEXT_DIM));
                ui.label(RichText::new(value).size(theme::font::SMALL));
            });
        }
        if doc.sub.logic().ok().flatten().is_some() {
            // A link has no condition of its own: it goes with its points.
            let (from, to) = (link.from.clone(), link.to.clone());
            let text = match logic::logic_preview(&doc.sub, &self.codes, &self.live.inputs, self.live.preview_as) {
                Ok(preview) => {
                    let out: Vec<&str> = [from.as_str(), to.as_str()].into_iter().filter(|p| preview.unplaced.contains(*p)).collect();
                    if out.is_empty() {
                        "Placed where both its points are; now placed.".to_owned()
                    } else {
                        format!("Placed where both its points are; now left out ({} not placed).", out.join(", "))
                    }
                }
                Err(_) => "Placed where both its points are.".to_owned(),
            };
            ui.label(RichText::new(text).size(theme::font::TINY).color(theme::TEXT_DIM));
            logic::preview_as(ui, &mut self.live.preview_as, doc.sub.side);
        }
        let codes: Vec<String> = self.codes.links.clone();
        let mut changed = false;
        changed |= code_chips(ui, "composer-link-code", "Link code", "(no code)", &mut draft.codes, &codes);
        for code in &draft.codes {
            if self.codes.find_link(code).is_none() {
                ui.label(
                    RichText::new(format!("'{code}' is not in codes.json: Save lists it as a warning."))
                        .size(theme::font::TINY)
                        .color(theme::WARNING),
                );
            }
        }
        // F5: the RME item this link is measured for (sod, topsoil).
        let rme_commit = {
            let rate = doc.bones.as_ref().ok().and_then(|b| doc.sub.rme_rate(b, RmeKind::Link, number, ""));
            rme::rme_field(ui, &mut self.rme_box, &self.rme_items, &format!("link:{number}"), &link.rme, rate.as_deref(), RmeKind::Link)
        };
        let mut auxiliary = was_auxiliary;
        let tick = ui.checkbox(&mut auxiliary, RichText::new("Auxiliary").size(theme::font::SMALL)).on_hover_text(points::AUXILIARY_HOVER);
        control::seen_value(tick, "Link auxiliary", Kind::Button, || auxiliary.to_string());
        if at_auxiliary_point && !auxiliary {
            ui.label(RichText::new("It ends at an auxiliary point, so the corridor leaves it out anyway.").size(theme::font::TINY).color(theme::TEXT_DIM));
        }
        if changed {
            apply_link_draft(&draft, doc);
        }
        self.edit = Some(Draft::Link(draft));
        if auxiliary != was_auxiliary {
            self.set_auxiliary(&[], &[number], auxiliary);
        } else if let Some(codes) = rme_commit {
            self.set_rme(RmeKind::Link, number, "", &codes);
        }
    }

    /// The Subassembly tab's right column, one framed section per job
    /// (composer_section.rs): Library, New subassembly, This subassembly,
    /// Tools, Subassembly Parameters, Targets and Codes (Import is in New
    /// subassembly). Each folds
    /// by its heading. The selection's fields have their own floating
    /// window (properties_window).
    fn tools_panel(&mut self, ui: &mut egui::Ui) {
        let files = civil_engine::format::plural(self.entries.len(), "file");
        section::section(ui, "library", "Library", &files, |ui| self.library_section(ui));
        // Import sits with New (user, 2026-11-30): bringing a piece in is
        // how a new one starts as often as drawing it.
        section::section(ui, "new", "New subassembly", "", |ui| {
            self.new_piece_row(ui);
            ui.add_space(theme::space::SM);
            self.import_panel(ui);
        });
        let badge = match &self.open {
            Some(doc) if doc.dirty() => "unsaved",
            Some(_) => "",
            None => "none open",
        };
        section::section(ui, "this", "This subassembly", badge, |ui| self.this_section(ui));
        if self.open.is_some() {
            section::section(ui, "tools", "Tools", "", |ui| {
                self.point_tools_panel(ui);
                self.origin_point_button(ui);
                self.draw_panel(ui);
                self.tool_settings(ui);
            });
        }
        self.assign_panel(ui);
        section::section(ui, "codes", "Codes", "", |ui| self.codes_panel(ui));

        self.pending_deletes_section(ui, delete::DefKind::Subassembly);

        if let Some(status) = &self.status {
            ui.add_space(theme::space::SM);
            let color = if status.error { theme::DANGER } else { theme::TEXT_DIM };
            ui.label(RichText::new(&status.text).size(theme::font::SMALL).color(color));
        }
    }

    /// The Library section: a filter over the library's files, the list
    /// (a click opens one), Refresh, and the folder.
    fn library_section(&mut self, ui: &mut egui::Ui) {
        if self.entries.len() > 1 {
            let r = ui.add(egui::TextEdit::singleline(&mut self.library_filter).hint_text("Filter by name").desired_width(f32::INFINITY));
            control::seen_value(r, "Library filter", Kind::Field, || self.library_filter.clone());
        }
        if let Some(error) = &self.library_error {
            ui.label(RichText::new(error).size(theme::font::SMALL).color(theme::DANGER));
        }
        if let Some(error) = &self.codes_error {
            ui.label(
                RichText::new(format!("codes.json: {error}\nThe starter codes are used."))
                    .size(theme::font::SMALL)
                    .color(theme::WARNING),
            );
        }
        if self.entries.is_empty() && self.library_error.is_none() {
            section::hint(ui, "No subassembly files in this folder.");
        }
        let filter = self.library_filter.trim().to_lowercase();
        let open_file = self.open.as_ref().map(|doc| doc.file.clone());
        let mut to_open: Option<PathBuf> = None;
        let mut shown = 0;
        // Every row at once (user, 2026-11-25): the tools panel scrolls
        // as a whole, so the list is not boxed to a few rows.
        egui::ScrollArea::vertical()
            .id_salt("composer-library-list")
            .max_height(f32::INFINITY)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for entry in &self.entries {
                    if !filter.is_empty() && !entry.label.to_lowercase().contains(&filter) {
                        continue;
                    }
                    shown += 1;
                    let selected = open_file.as_deref() == Some(entry.file.as_path());
                    let response = ui
                        .add(egui::Button::selectable(selected, RichText::new(&entry.label).monospace().size(theme::font::LABEL)).truncate())
                        .named(&format!("Open subassembly: {}", entry.label))
                        .on_hover_text(format!("{}\n{}", entry.label, entry.file.display()));
                    if response.clicked() {
                        to_open = Some(entry.file.clone());
                    }
                }
            });
        if !filter.is_empty() {
            section::hint(ui, format!("{shown} of {} shown", self.entries.len()));
        }
        if let Some(file) = to_open {
            self.request_open(file);
        }
        ui.add_space(theme::space::XS);
        ui.horizontal(|ui| {
            if ui.button("Refresh").named("Refresh").on_hover_text("Rescan the folder, and reload codes.json").clicked() {
                self.apply_folder();
            }
            ui.label(RichText::new("Folder").size(theme::font::CAPTION).color(theme::TEXT_DIM));
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.library_text)
                    .font(egui::TextStyle::Small)
                    .text_color(theme::TEXT_DIM)
                    .desired_width(ui.available_width()),
            );
            let edit = edit.on_hover_text(format!("{}\nType another folder, then Enter or Refresh.", self.library.display()));
            let edit = control::seen_value(edit, "Library folder", Kind::Field, || self.library_text.clone());
            if edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                self.apply_folder();
            }
        });
    }

    /// The This subassembly section: the open piece's name (Rename… opens
    /// a box in its place), side, file, counts and warnings.
    fn this_section(&mut self, ui: &mut egui::Ui) {
        let mut rename_commit: Option<String> = None;
        let mut rename_cancel = false;
        let mut toggle_warnings = false;
        match (&self.open, &self.open_error) {
            (Some(doc), _) => {
                let placed = doc.bones.as_ref().map(|bones| bones.points.len()).unwrap_or(0);
                // The name and its library file are renamed together
                // (composer_rename.rs); the box replaces the name's row while
                // it is open.
                let mut box_open = false;
                if let Some(box_) = &mut self.sub_rename {
                    let (mut commit, mut cancel) = (false, false);
                    rename::rename_row(ui, box_, &mut commit, &mut cancel);
                    if commit {
                        rename_commit = Some(box_.text.clone());
                    } else if cancel {
                        rename_cancel = true;
                    }
                    box_open = true;
                }
                if !box_open {
                    ui.add(egui::Label::new(RichText::new(&doc.sub.name).size(theme::font::BODY).strong()).truncate()).on_hover_text(&doc.sub.name);
                }
                let side = match doc.sub.side {
                    Side::Left => "Left (mirrored when placed)",
                    Side::Right => "Right",
                };
                egui::Grid::new("composer-this-facts").num_columns(2).spacing([theme::space::LG, theme::space::XXS]).show(ui, |ui| {
                    let file = doc.file.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    let rows = [
                        ("Side", side.to_owned()),
                        ("File", file),
                        ("Points", format!("{} ({placed} placed)", doc.sub.points.len())),
                        ("Links", doc.sub.links.len().to_string()),
                        ("Shapes", doc.sub.shapes.len().to_string()),
                    ];
                    for (key, value) in rows {
                        ui.label(RichText::new(key).size(theme::font::SMALL).color(theme::TEXT_DIM));
                        ui.add(egui::Label::new(RichText::new(&value).size(theme::font::SMALL)).truncate()).on_hover_text(&value);
                        ui.end_row();
                    }
                });
                if let Ok(bones) = &doc.bones {
                    if !bones.unplaced.is_empty() {
                        ui.label(
                            RichText::new(format!(
                                "{} need a ground and are not drawn: {}",
                                bones.unplaced.len(),
                                bones.unplaced.join(", ")
                            ))
                            .size(theme::font::SMALL)
                            .color(theme::WARNING),
                        );
                    }
                }
                if let Err(error) = &doc.bones {
                    ui.label(RichText::new(format!("The bones cannot be placed: {error}")).size(theme::font::SMALL).color(theme::WARNING));
                }
                let warnings = doc.sub.code_warnings(&self.codes);
                if !warnings.is_empty() {
                    let text = civil_engine::format::plural(warnings.len(), "code warning");
                    toggle_warnings = ui_kit::fold_button(ui, self.show_code_warnings, RichText::new(text).size(theme::font::SMALL).color(theme::WARNING), theme::WARNING, 0.0)
                        .on_hover_text("Click to list them. Save lists them too, and still saves.")
                        .named("Code warnings")
                        .clicked();
                    if self.show_code_warnings {
                        for warning in &warnings {
                            ui.label(RichText::new(format!("\u{2022} {}", warning.message())).size(theme::font::CAPTION).color(theme::WARNING));
                        }
                    }
                }
            }
            (None, Some(error)) => {
                ui.label(RichText::new(error).size(theme::font::SMALL).color(theme::DANGER));
            }
            (None, None) => section::hint(ui, "None open. Pick a file in the Library, or start a new one."),
        }
        if toggle_warnings {
            self.show_code_warnings = !self.show_code_warnings;
        }
        if let Some(text) = rename_commit {
            match rename::rename_subassembly(self, &text) {
                Ok(message) => {
                    self.sub_rename = None;
                    self.status = Some(Status::info(message));
                }
                Err(error) => {
                    // Keep the box open with what was typed, so it can be fixed.
                    if let Some(box_) = &mut self.sub_rename {
                        box_.text = text;
                        box_.focused = false;
                    }
                    self.status = Some(Status::error(error));
                }
            }
        } else if rename_cancel {
            self.sub_rename = None;
        }
    }

    /// The import buttons, in the New subassembly section: PKT files into
    /// the library, and lines picked in OCS into the open piece.
    fn import_panel(&mut self, ui: &mut egui::Ui) {
        let full = egui::vec2(ui.available_width(), 0.0);
        if ui
            .add(egui::Button::new("Import PKT...").min_size(full))
            .named("Import PKT...")
            .on_hover_text("Read one or more Civil 3D .pkt files into the library, with a report per file")
            .clicked()
        {
            self.open_import();
        }
        if !self.pkt_reports.is_empty()
            && ui
                .add(egui::Button::new(format!("PKT reports ({})", self.pkt_reports.len())).min_size(full))
                .named("PKT reports")
                .on_hover_text("Read what each imported file converted, and what it could not")
                .clicked()
        {
            self.report_open = Some(0);
        }
        self.drawing_import_ui(ui);
    }

    /// The origin's P-code (user, 2026-11-30: "where is the button"): it was
    /// only in the origin's own Properties, after clicking its cross.
    fn origin_point_button(&mut self, ui: &mut egui::Ui) {
        let full = egui::vec2(ui.available_width(), 0.0);
        let free = self.open.as_ref().map(|doc| doc.sub.points_at((0.0, 0.0)).is_empty());
        if ui
            .add_enabled(free == Some(true), egui::Button::new("Add point at origin").min_size(full))
            .named("Add point at origin (tools)")
            .on_hover_text("A point on the origin (\u{394}X 0, \u{394}Y 0), selected so you can pick its P-code")
            .on_disabled_hover_text(if free == Some(false) { "A point already sits on the origin: select it to change its P-code" } else { "Open or start a piece first" })
            .clicked()
        {
            self.add_origin_point();
        }
    }

    /// The Codes section: the library's point, link and shape codes
    /// (`codes.json`), and a form that adds one for the Code pickers to
    /// offer at once.
    fn codes_panel(&mut self, ui: &mut egui::Ui) {
        let lists: [(&str, Vec<(String, bool)>); 3] = [
            ("Point codes", self.codes.points.iter().map(|c| (c.name.clone(), c.side)).collect()),
            ("Link codes", self.codes.links.iter().map(|c| (c.clone(), false)).collect()),
            ("Shape codes", self.codes.shapes.iter().map(|c| (c.clone(), false)).collect()),
        ];
        for (title, codes) in lists {
            egui::CollapsingHeader::new(RichText::new(format!("{title} ({})", codes.len())).size(theme::font::LABEL))
                .id_salt(("composer-codes-list", title))
                .default_open(false)
                .show(ui, |ui| {
                    if codes.is_empty() {
                        section::hint(ui, "None yet.");
                    }
                    ui.horizontal_wrapped(|ui| {
                        for (name, side) in &codes {
                            let text = if *side { format!("{name}_L/R") } else { name.clone() };
                            let label = ui.label(RichText::new(text).monospace().size(theme::font::SMALL));
                            if *side {
                                label.on_hover_text(format!("Takes the assignment side: stored as {name}_L or {name}_R"));
                            }
                        }
                    });
                });
        }
        section::sub_heading(ui, "Add a code");
        {
            let name = &mut self.new_code_name;
            let side = &mut self.new_code_side;
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.checkbox(side, RichText::new("Takes a side").size(theme::font::SMALL))
                        .named("Takes a side")
                        .on_hover_text("A point code takes the assignment side: ETW is stored as ETW_L or ETW_R");
                    let r = ui.add(egui::TextEdit::singleline(name).hint_text("New code").desired_width(ui.available_width()));
                    control::seen_value(r, "New code name", Kind::Field, || name.clone());
                });
            });
        }
        let cells = [
            section::Cell { label: "Point code", name: "Add point code".into(), hover: "Add it as a point code (a feature line)", enabled: true, selected: None },
            section::Cell { label: "Link code", name: "Add link code".into(), hover: "Add it as a link code (a corridor surface)", enabled: true, selected: None },
            section::Cell { label: "Shape code", name: "Add shape code".into(), hover: "A shape's code is its quantity material (Pavement, Concrete)", enabled: true, selected: None },
        ];
        ui.add_space(theme::space::XXS);
        match section::even_buttons(ui, 56.0, &cells) {
            Some(0) => self.add_library_code(true),
            Some(1) => self.add_library_code(false),
            Some(2) => self.add_shape_code(),
            _ => {}
        }
    }

    /// The floating Properties window: the selected point's or link's fields
    /// (the Selection section used to end the right column). It sits at the
    /// view's top right, like Blender's, and is hidden while nothing is
    /// selected. Its area covers only the window's rectangle, so clicks on
    /// the view outside it still pick points and links.
    fn properties_window(&mut self, ctx: &egui::Context) {
        if self.tab != Tab::Subassembly {
            return;
        }
        self.sync_edit();
        if self.selected == Selection::None {
            return;
        }
        let Some(view) = self.view_rect else { return };
        let width = (view.width() - 2.0 * PROPERTIES_MARGIN).clamp(180.0, PROPERTIES_WIDTH);
        let height = (view.height() - 2.0 * PROPERTIES_MARGIN).clamp(120.0, PROPERTIES_HEIGHT);
        let pos = egui::pos2(view.right() - PROPERTIES_MARGIN - width, view.top() + PROPERTIES_MARGIN);
        egui::Area::new(egui::Id::new(PROPERTIES_AREA))
            .order(egui::Order::Middle)
            // The first frame is egui's sizing pass, drawn at this size (its
            // default 600×400 would cross the screen edge and be moved left);
            // a size that fits the view's corner keeps the fixed position.
            .default_size(egui::vec2(width, height))
            .fixed_pos(pos)
            .show(ctx, |ui| {
                // The right column's frame and heading style
                // (composer_section.rs); the heading names the selection.
                let title = self.selection_title();
                section::frame()
                    .show(ui, |ui| {
                        ui.set_width(width - 24.0);
                        // The area remembers its last size; setting both
                        // bounds keeps the window at the view's cap when the
                        // view (the whole window) is resized.
                        ui.set_height(height - 20.0);
                        // A long warning wraps inside the window instead of
                        // widening it past the view.
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                        ui.add(egui::Label::new(section::heading(&title)).truncate()).on_hover_text("Properties of the selection");
                        ui.separator();
                        // The fields fill the window; when they are taller
                        // than it (or the view is short) they scroll inside.
                        egui::ScrollArea::vertical()
                            .id_salt("composer-properties-scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| match self.selected.clone() {
                                Selection::None => {}
                                Selection::Point(name) => {
                                    self.point_panel(ui, &name);
                                    self.item_actions(ui);
                                }
                                Selection::Link(number) => {
                                    self.link_panel(ui, number);
                                    self.item_actions(ui);
                                }
                                Selection::Origin => self.origin_panel(ui),
                                Selection::Shape(number) => {
                                    self.shape_panel(ui, number);
                                    self.item_actions(ui);
                                }
                                Selection::Many { points, links, shapes } => {
                                    self.many_panel(ui, points.len(), links.len(), shapes.len())
                                }
                            });
                    });
            });
    }

    /// The Properties window's heading: what is selected.
    fn selection_title(&self) -> String {
        match &self.selected {
            Selection::None => "Properties".to_owned(),
            Selection::Point(name) => format!("Point {name}"),
            Selection::Link(number) => format!("Link {number}"),
            Selection::Origin => "Origin".to_owned(),
            Selection::Shape(number) => {
                let name = self.open.as_ref().and_then(|doc| doc.sub.shapes.get(number.wrapping_sub(1))).map(|shape| shape.name.trim().to_owned());
                match name {
                    Some(name) if !name.is_empty() => format!("Shape {number} \u{b7} {name}"),
                    _ => format!("Shape {number}"),
                }
            }
            Selection::Many { points, links, shapes } => {
                let parts = [(points.len(), "point"), (links.len(), "link"), (shapes.len(), "shape")];
                let kinds: Vec<_> = parts.iter().filter(|(n, _)| *n > 0).collect();
                match kinds.as_slice() {
                    [(n, kind)] => format!("{} selected", civil_engine::format::plural(*n, kind)),
                    _ => format!("{} selected", civil_engine::format::plural(points.len() + links.len() + shapes.len(), "item")),
                }
            }
        }
    }

    /// The frame around the bones: pan, wheel zoom, fit and selection.
    fn canvas(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        self.view_rect = Some(rect);
        let response = ui.interact(rect, egui::Id::new("composer-canvas"), Sense::click_and_drag());
        control::seen(response.clone(), "Subassembly canvas", Kind::Canvas);
        if !self.fitted {
            self.fit(rect);
            self.fitted = true;
        } else if !self.camera_touched && rect.size() != self.fit_size {
            // The compositor may give the window its final size after the
            // first fit; frame the bones again unless the user moved them.
            self.fit(rect);
        }
        if self.fit_requested || (!ui.ctx().egui_wants_keyboard_input() && ui.input(|input| input.key_pressed(egui::Key::F))) {
            self.fit_requested = false;
            self.fit(rect);
        }
        // With the Select tool a left drag is a selection box; the middle
        // button pans with every tool.
        let picking = self.clip.pick.is_some() && self.open.is_some();
        let boxing = self.draw.tool == draw::Tool::Select && self.open.is_some() && !picking;
        if response.dragged_by(egui::PointerButton::Middle) || (!boxing && response.dragged_by(egui::PointerButton::Primary)) {
            self.camera.pan(response.drag_delta());
            self.camera_touched = true;
        }
        // A left drag that starts on a selected point moves the point.
        if boxing && !self.point_drag(ui, &response, rect) {
            self.box_drag(ui, &response, rect);
        }
        if response.hovered() {
            let scroll = ui.input(|input| input.smooth_scroll_delta().y);
            if scroll != 0.0 {
                if let Some(pointer) = response.hover_pos() {
                    self.camera.zoom_at(pointer, (scroll as f64 * 0.004).exp(), rect);
                    self.camera_touched = true;
                }
            }
        }
        if picking {
            // A paste or a mirror waits for its point: the click is its.
            if response.clicked() {
                if let Some(pointer) = response.interact_pointer_pos() {
                    self.pick_click(pointer, rect);
                }
            }
        } else if matches!(self.draw.tool, draw::Tool::AddPoint | draw::Tool::AddLink) && self.open.is_some() {
            self.point_tool_canvas(&response, rect);
        } else if matches!(self.draw.tool, draw::Tool::AddShape | draw::Tool::Measure) && self.open.is_some() {
            self.shape_tool_canvas(&response, rect);
        } else if self.draw.tool != draw::Tool::Select && self.open.is_some() {
            self.draw_canvas(&response, rect);
        } else if response.clicked() {
            if let Some(pointer) = response.interact_pointer_pos() {
                // Shift or Ctrl adds to the selection, or takes out of it.
                let add = ui.input(|input| input.modifiers.shift || input.modifiers.command);
                self.click_select(pointer, rect, add);
            }
        }
        // Shapes are areas: under the links and the points.
        self.paint_shapes(&ui.painter().with_clip_rect(rect), rect);
        self.paint(&ui.painter().with_clip_rect(rect), rect);
        self.paint_draw(&ui.painter().with_clip_rect(rect), rect);
        self.paint_points(&ui.painter().with_clip_rect(rect), rect);
        self.paint_shape_tools(&ui.painter().with_clip_rect(rect), rect);
        self.paint_pick(&ui.painter().with_clip_rect(rect), rect);
    }

    /// Draw the bones: links with their codes, then points with their names
    /// and codes. A point or link with a code warning is drawn in the
    /// warning colour, so the Save list is visible on the drawing too.
    fn paint(&self, painter: &egui::Painter, rect: egui::Rect) {
        let Some(doc) = &self.open else {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "Open a subassembly from the library.",
                FontId::proportional(theme::font::TITLE),
                theme::TEXT_DIM,
            );
            return;
        };
        let warnings = doc.sub.code_warnings(&self.codes);
        let warned_point = |name: &str| {
            warnings.iter().any(|warning| matches!(warning, CodeWarning::Point { point, .. } if point == name))
        };
        let warned_link = |number: usize| {
            warnings.iter().any(|warning| matches!(warning, CodeWarning::Link { link, .. } if *link == number))
        };
        let Ok(bones) = &doc.bones else {
            let error = match &doc.bones {
                Err(error) => error.clone(),
                Ok(_) => String::new(),
            };
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                format!("The bones cannot be placed: {error}"),
                FontId::proportional(theme::font::BODY),
                theme::WARNING,
            );
            return;
        };
        let screen = |x: f64, y: f64| self.camera.world_to_screen(Point::new(y, x), rect);
        // Points with a condition (the logic block) draw dashed.
        let conditioned: Vec<String> =
            doc.sub.logic().ok().flatten().map(|logic| logic.when.into_iter().map(|e| e.point).collect()).unwrap_or_default();
        // With conditions, the points the preview leaves out (and their
        // links) are dimmed (composer_logic.rs).
        let logic_preview = if conditioned.is_empty() {
            Default::default()
        } else {
            logic::logic_preview(&doc.sub, &self.codes, &self.live.inputs, self.live.preview_as).unwrap_or_default()
        };
        // Said in words too: which points the preview leaves out, and why.
        let unplaced_line = logic_preview.unplaced_line(&doc.sub);
        let left_out = logic_preview.unplaced;
        let dim = |color: egui::Color32, out: bool| if out { color.gamma_multiply(DIMMED) } else { color };
        // Auxiliary geometry (never in the corridor) draws dashed and dim; a
        // link with an auxiliary point at an end is left out too, so it
        // draws the same.
        let aux_point = |name: &str| doc.sub.points.iter().any(|p| p.auxiliary && p.name == name);
        let aux_link = |i: usize, from: &str, to: &str| doc.sub.links.get(i).is_some_and(|l| l.auxiliary) || aux_point(from) || aux_point(to);

        for (i, (from_name, to_name, code)) in bones.links.iter().enumerate() {
            let (Some(from), Some(to)) = (bones.get(from_name), bones.get(to_name)) else { continue };
            let (a, b) = (screen(from.0, from.1), screen(to.0, to.1));
            let selected = self.selected.has_link(i + 1);
            let color = if warned_link(i + 1) {
                theme::WARNING
            } else if selected {
                theme::SELECTED
            } else {
                theme::PRIMARY
            };
            let auxiliary = aux_link(i, from_name, to_name);
            let color = dim(color, left_out.contains(from_name) || left_out.contains(to_name) || (auxiliary && !selected));
            let stroke = egui::Stroke::new(if selected { 3.0 } else { 2.0 }, color);
            if auxiliary {
                painter.extend(egui::Shape::dashed_line(&[a, b], stroke, 6.0, 4.0));
            } else {
                painter.line_segment([a, b], stroke);
            }
            let label = link_label(code.as_deref());
            let label_is_empty = label.is_empty();
            let galley = painter.layout_no_wrap(label, FontId::monospace(theme::font::TINY), if warned_link(i + 1) { theme::WARNING } else { theme::TEXT_DIM });
            // A link too short to hold its code keeps just its line; the
            // Links table lists the code.
            if !label_is_empty && a.distance(b) >= galley.size().x + 14.0 {
                let at = a + (b - a) * 0.5;
                let box_rect = egui::Rect::from_center_size(at, galley.size() + egui::vec2(8.0, 4.0));
                painter.rect_filled(box_rect, 3.0, theme::PANEL);
                painter.galley(box_rect.min + egui::vec2(4.0, 2.0), galley, theme::TEXT_DIM);
            }
        }

        let mut shown = 0;
        for (name, x, y) in &bones.points {
            let at = screen(*x, *y);
            if name == ORIGIN {
                painter.line_segment([at - egui::vec2(6.0, 0.0), at + egui::vec2(6.0, 0.0)], egui::Stroke::new(1.5, theme::TEXT_DIM));
                painter.line_segment([at - egui::vec2(0.0, 6.0), at + egui::vec2(0.0, 6.0)], egui::Stroke::new(1.5, theme::TEXT_DIM));
                painter.text(at + egui::vec2(8.0, 6.0), Align2::LEFT_TOP, "Origin", FontId::proportional(theme::font::TINY), theme::TEXT_DIM);
                if self.selected == Selection::Origin {
                    painter.circle_stroke(at, SELECTED_RING, egui::Stroke::new(2.0, theme::SELECTED));
                }
                continue;
            }
            let warned = warned_point(name);
            let selected = self.selected.has_point(name);
            let auxiliary = aux_point(name);
            let color = dim(if warned { theme::WARNING } else { theme::POINT }, left_out.contains(name) || auxiliary);
            if auxiliary {
                // A dashed square: construction geometry.
                let r = POINT_RADIUS + 1.0;
                let corners = [egui::vec2(-r, -r), egui::vec2(r, -r), egui::vec2(r, r), egui::vec2(-r, r), egui::vec2(-r, -r)].map(|v| at + v);
                painter.extend(egui::Shape::dashed_line(&corners, egui::Stroke::new(1.5, color), 3.0, 2.0));
            } else if conditioned.contains(name) {
                let ring: Vec<egui::Pos2> = (0..=24)
                    .map(|k| {
                        let angle = k as f32 / 24.0 * std::f32::consts::TAU;
                        at + egui::vec2(angle.cos(), angle.sin()) * (POINT_RADIUS + 1.0)
                    })
                    .collect();
                painter.extend(egui::Shape::dashed_line(&ring, egui::Stroke::new(2.0, color), 3.5, 2.5));
            } else {
                painter.circle_filled(at, POINT_RADIUS, color);
            }
            if selected {
                painter.circle_stroke(at, SELECTED_RING, egui::Stroke::new(2.0, theme::SELECTED));
            }
            // Neighbouring points can be centimetres apart at a fit; the
            // labels alternate sides so two points on a near-vertical
            // segment stay readable. A point near the canvas's edge takes
            // the side with room instead, so a fit never cuts a label off.
            let point = doc.sub.points.iter().find(|point| &point.name == name);
            let (code, color) = match point {
                Some(point) if point.auxiliary => ("(auxiliary)".to_owned(), theme::TEXT_DIM),
                Some(point) if point.line_by_name => ("(by name)".to_owned(), theme::TEXT_DIM),
                Some(point) if point.code().is_some() => (codes_text(&point.codes), if warned { theme::WARNING } else { theme::TEXT_DIM }),
                Some(_) => ("(no P-code)".to_owned(), theme::WARNING),
                None => (String::new(), theme::TEXT_DIM),
            };
            let name_width = painter.layout_no_wrap(name.clone(), FontId::proportional(theme::font::LABEL), theme::TEXT).size().x;
            let code_width = painter.layout_no_wrap(code.clone(), FontId::proportional(theme::font::TINY), color).size().x;
            let width = name_width.max(code_width);
            let right_fits = at.x + 8.0 + width <= rect.right() - 4.0;
            let left_fits = at.x - 8.0 - width >= rect.left() + 4.0;
            let prefer_right = shown % 2 == 0;
            let right = if prefer_right && right_fits {
                true
            } else if left_fits {
                false
            } else if right_fits {
                true
            } else {
                // Neither side holds the whole label: keep it as near the
                // middle of the canvas as the point allows.
                at.x < rect.center().x
            };
            shown += 1;
            let (anchor, offset) = if right {
                (Align2::LEFT_CENTER, egui::vec2(8.0, 0.0))
            } else {
                (Align2::RIGHT_CENTER, egui::vec2(-8.0, 0.0))
            };
            painter.text(at + offset + egui::vec2(0.0, -7.0), anchor, name, FontId::proportional(theme::font::LABEL), theme::TEXT);
            if !code.is_empty() {
                painter.text(at + offset + egui::vec2(0.0, 7.0), anchor, code, FontId::proportional(theme::font::TINY), color);
            }
        }

        let mut notice_y = 10.0;
        if !bones.unplaced.is_empty() {
            let text = format!("Not drawn (need a ground): {}", bones.unplaced.join(", "));
            let galley = painter.layout(text, FontId::proportional(theme::font::TINY), theme::WARNING, (rect.width() - 20.0).max(1.0));
            notice_y += galley.size().y + 4.0;
            painter.galley(rect.min + egui::vec2(10.0, 10.0), galley, theme::WARNING);
        }
        if let Some(text) = unplaced_line {
            let galley = painter.layout(text, FontId::proportional(theme::font::TINY), theme::TEXT_DIM, (rect.width() - 20.0).max(1.0));
            painter.galley(rect.min + egui::vec2(10.0, notice_y), galley, theme::TEXT_DIM);
        }
        painter.text(
            rect.left_bottom() + egui::vec2(10.0, -10.0),
            Align2::LEFT_BOTTOM,
            if self.draw.tool == draw::Tool::Select {
                "F fits · wheel zooms · middle drag pans · drag boxes a selection · drag a selected point moves it · Shift/Ctrl+click adds · Delete removes"
            } else {
                "F fits · wheel zooms · drag pans"
            },
            FontId::proportional(theme::font::TINY),
            theme::TEXT_DIM,
        );
    }

    /// The bottom panel: the points or the links table.
    fn table_panel(&mut self, ui: &mut egui::Ui) {
        // The title on the left and the views on the right, as the
        // alignment window's PI table has them.
        let (points, links, shapes) = self.open.as_ref().map_or((0, 0, 0), |doc| (doc.sub.points.len(), doc.sub.links.len(), doc.sub.shapes.len()));
        ui.horizontal(|ui| {
            let title = match self.table {
                TableView::Points => "Point table",
                TableView::Links => "Link table",
                TableView::Shapes => "Shape table",
            };
            ui.label(ui_kit::heading(title));
            if let Some(doc) = &self.open {
                ui.label(RichText::new(&doc.sub.name).size(theme::font::SMALL).color(theme::TEXT_DIM));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.selectable_value(&mut self.table, TableView::Shapes, RichText::new(format!("Shapes ({shapes})")).size(theme::font::SMALL))
                    .named("Table: Shapes");
                ui.selectable_value(&mut self.table, TableView::Links, RichText::new(format!("Links ({links})")).size(theme::font::SMALL))
                    .named("Table: Links");
                ui.selectable_value(&mut self.table, TableView::Points, RichText::new(format!("Points ({points})")).size(theme::font::SMALL))
                    .named("Table: Points");
                if self.table == TableView::Points && self.open.is_some() {
                    self.move_buttons(ui);
                }
            });
        });
        match self.table {
            TableView::Points => self.points_table(ui),
            TableView::Links => self.links_table(ui),
            TableView::Shapes => self.shapes_table(ui),
        }
    }

    /// One row of a composer table: `cells` with fixed widths, a click
    /// anywhere in the row selecting it.
    /// One row of a composer table: `cells` in fixed columns, a click
    /// anywhere in the row selecting it (the cells' own text takes clicks
    /// too, but a row is wider than its text). Returns the clicked cell's
    /// column.
    fn table_row(
        ui: &mut egui::Ui,
        cells: &[(String, f32, egui::Color32)],
        selected: bool,
        row_id: egui::Id,
        name: &str,
    ) -> Option<usize> {
        let mut clicked = false;
        let mut rects: Vec<egui::Rect> = Vec::with_capacity(cells.len());
        let response = ui.horizontal(|ui| {
            for (i, (text, width, color)) in cells.iter().enumerate() {
                let response = ui
                    .allocate_ui_with_layout(egui::vec2(*width, 20.0), Layout::left_to_right(Align::Center), |ui| {
                        ui.set_width(*width);
                        if i == 0 && selected {
                            ui.add(egui::Button::selectable(true, RichText::new(text).size(theme::font::SMALL).monospace()))
                        } else {
                            ui.add(egui::Label::new(RichText::new(text).size(theme::font::SMALL).monospace().color(*color)).sense(Sense::click()))
                        }
                    });
                clicked |= response.inner.clicked();
                rects.push(response.response.rect);
            }
        });
        let row = ui.interact(response.response.rect, row_id, Sense::click()).named(name);
        if !(clicked || row.clicked()) {
            return None;
        }
        // The cell under the click (the row's own area lies over the cells'
        // text, so the pointer says which column it was); the first when
        // the click came without a pointer (the drive script).
        let x = ui.input(|input| input.pointer.interact_pos()).map(|pos| pos.x);
        Some(x.and_then(|x| rects.iter().position(|rect| rect.x_range().contains(x))).unwrap_or(0))
    }

    /// The headings above a composer table, in the rows' fixed columns.
    fn table_header(ui: &mut egui::Ui, cols: &[(&str, f32)]) {
        ui.scope(|ui| {
            // The rows use 4 px spacing; the headings must match it to sit
            // over their columns.
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.horizontal(|ui| {
                for (name, width) in cols {
                    ui.allocate_ui_with_layout(egui::vec2(*width, 18.0), Layout::left_to_right(Align::Center), |ui| {
                        ui.set_width(*width);
                        ui.label(RichText::new(*name).size(theme::font::SMALL).monospace().color(theme::TEXT_DIM));
                    });
                }
            });
        });
    }

    fn points_table(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.open else {
            ui.label(RichText::new("Open a subassembly to see its points.").size(theme::font::SMALL).color(theme::TEXT_DIM));
            return;
        };
        let warnings = doc.sub.code_warnings(&self.codes);
        let cols = [("Name", 120.0), ("Code", 140.0), ("From", 110.0), ("Rule", 330.0), ("Mark", 90.0), ("Aux", 40.0)];
        Self::table_header(ui, &cols);
        let mut clicked: Option<usize> = None;
        let mut rule_clicked = false;
        let mut seen_rows: Vec<Vec<String>> = Vec::new();
        egui::ScrollArea::both().id_salt("composer-points").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 1.0);
            for (i, point) in doc.sub.points.iter().enumerate() {
                let warned = warnings.iter().any(|warning| matches!(warning, CodeWarning::Point { point: name, .. } if name == &point.name));
                let code = if point.auxiliary {
                    "(auxiliary)".to_owned()
                } else if point.line_by_name {
                    "(by name)".to_owned()
                } else {
                    if point.codes.is_empty() { "(none)".to_owned() } else { codes_text(&point.codes) }
                };
                let code_color = if warned { theme::WARNING } else { theme::TEXT };
                let cells = [
                    (point.name.clone(), cols[0].1, theme::TEXT),
                    (code, cols[1].1, code_color),
                    (point.from.clone().unwrap_or_else(|| ORIGIN.to_owned()), cols[2].1, theme::TEXT),
                    (rule_summary(&point.rule), cols[3].1, theme::TEXT),
                    (mark_name(point.mark).to_owned(), cols[4].1, theme::TEXT),
                    (aux_cell(point.auxiliary), cols[5].1, theme::TEXT_DIM),
                ];
                let selected = self.selected.has_point(&point.name);
                if control::enabled() {
                    seen_rows.push(cells.iter().map(|c| c.0.clone()).collect());
                }
                if let Some(cell) = Self::table_row(ui, &cells, selected, egui::Id::new(("composer-point-row", i)), &format!("Point row {}", i + 1)) {
                    clicked = Some(i);
                    // The Rule column: go straight to the rule's first field.
                    rule_clicked = cell == 3;
                }
            }
        });
        control::table("Point table", &["Name", "Code", "From", "Rule", "Mark", "Aux"], || seen_rows);
        if let Some(row) = clicked {
            let (ctrl, shift) = ui.input(|input| (input.modifiers.command, input.modifiers.shift));
            self.table_pick(true, row, ctrl, shift);
            self.focus_rule = rule_clicked && matches!(self.selected, Selection::Point(_));
        }
    }

    fn links_table(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.open else {
            ui.label(RichText::new("Open a subassembly to see its links.").size(theme::font::SMALL).color(theme::TEXT_DIM));
            return;
        };
        let warnings = doc.sub.code_warnings(&self.codes);
        let cols = [("#", 50.0), ("From", 150.0), ("To", 150.0), ("Code", 170.0), ("Mark", 90.0), ("Aux", 40.0)];
        Self::table_header(ui, &cols);
        let mut clicked: Option<usize> = None;
        let mut seen_rows: Vec<Vec<String>> = Vec::new();
        egui::ScrollArea::both().id_salt("composer-links").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 1.0);
            for (i, link) in doc.sub.links.iter().enumerate() {
                let number = i + 1;
                let warned = warnings.iter().any(|warning| matches!(warning, CodeWarning::Link { link, .. } if *link == number));
                let code = if link.codes.is_empty() { "(no code)".to_owned() } else { codes_text(&link.codes) };
                let cells = [
                    (format!("{}", number), cols[0].1, theme::TEXT),
                    (link.from.clone(), cols[1].1, theme::TEXT),
                    (link.to.clone(), cols[2].1, theme::TEXT),
                    (code, cols[3].1, if warned { theme::WARNING } else { theme::TEXT }),
                    (mark_name(link.mark).to_owned(), cols[4].1, theme::TEXT),
                    (aux_cell(link.auxiliary || doc.sub.points.iter().any(|p| p.auxiliary && (p.name == link.from || p.name == link.to))), cols[5].1, theme::TEXT_DIM),
                ];
                let selected = self.selected.has_link(number);
                if control::enabled() {
                    seen_rows.push(cells.iter().map(|c| c.0.clone()).collect());
                }
                if Self::table_row(ui, &cells, selected, egui::Id::new(("composer-link-row", i)), &format!("Link row {number}")).is_some() {
                    clicked = Some(i);
                }
            }
        });
        control::table("Link table", &["#", "From", "To", "Code", "Mark", "Aux"], || seen_rows);
        if let Some(row) = clicked {
            let (ctrl, shift) = ui.input(|input| (input.modifiers.command, input.modifiers.shift));
            self.table_pick(false, row, ctrl, shift);
        }
    }

    /// The window's name on this tab, and what is open there: Edit Corridor
    /// and the corridor, Assembly Composer and the assembly, Subassembly and
    /// the piece. Each name is the button's that opens the window there.
    fn title_parts(&self) -> (&'static str, Option<String>) {
        match self.tab {
            Tab::Subassembly => (ui_kit::window_name::SUBASSEMBLY, self.open.as_ref().map(|doc| doc.sub.name.clone())),
            Tab::Assembly => (ui_kit::window_name::COMPOSER, self.assembly_open_name()),
            Tab::Corridor => (ui_kit::window_name::EDIT_CORRIDOR, self.corridor_open_name()),
        }
    }

    /// The desktop's title of the window: `Edit Corridor · N1000-MOD`.
    pub(crate) fn os_title(&self) -> String {
        let (name, object) = self.title_parts();
        start_title(name, object.as_deref())
    }

    /// The title bar: the Subassembly and Assembly tabs, the later one
    /// greyed, Fit, Save and Close.
    fn title_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            // The window is named after the tab it is on, then what is
            // open there. (The library folder is in the Library section.)
            let (name, object) = self.title_parts();
            ui_kit::window_title(ui, name);
            if let Some(object) = object {
                ui_kit::title_detail(ui, object);
            }
            if self.has_unsaved() || self.assembly_dirty() || self.corridor_dirty() || !self.delete.pending.is_empty() {
                ui.label(RichText::new("• Unsaved changes").size(theme::font::SMALL).color(theme::WARNING))
                    .on_hover_text("Save them, or answer Discard when closing or opening another file");
            }
            ui.separator();
            if control::seen_value(ui.add(egui::Button::selectable(self.tab == Tab::Subassembly, "Subassembly")), "Subassembly", Kind::Tab, || (self.tab == Tab::Subassembly).to_string()).clicked() {
                self.tab = Tab::Subassembly;
            }
            if control::seen_value(ui.add(egui::Button::selectable(self.tab == Tab::Assembly, "Assembly")), "Assembly", Kind::Tab, || (self.tab == Tab::Assembly).to_string()).clicked() {
                self.tab = Tab::Assembly;
            }
            if control::seen_value(ui.add(egui::Button::selectable(self.tab == Tab::Corridor, "Corridor")), "Corridor", Kind::Tab, || (self.tab == Tab::Corridor).to_string()).clicked() {
                self.tab = Tab::Corridor;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Close").named("Close").on_hover_text("Closes the window; asks about unsaved edits").clicked() {
                    self.request_close();
                }
                if self.tab != Tab::Corridor && ui.button("Fit (F)").named("Fit (F)").clicked() {
                    self.request_fit();
                }
            });
        });
    }

    /// Whether Save on the action row can run, and why not.
    fn save_state(&self) -> (bool, &'static str) {
        match self.tab {
            Tab::Subassembly => {
                if self.delete.has(delete::DefKind::Subassembly) {
                    (true, "")
                } else if self.open.is_none() {
                    (false, "Open a subassembly first")
                } else if self.edit_problem().is_some() {
                    (false, "Fix the value marked in the Properties window first")
                } else if !self.has_unsaved() {
                    (false, "No unsaved changes")
                } else {
                    (true, "")
                }
            }
            Tab::Assembly => {
                if self.assembly_can_save() || self.delete.has(delete::DefKind::Assembly) {
                    (true, "")
                } else if self.assembly_is_open() {
                    (false, "No unsaved changes")
                } else {
                    (false, "Open or start an assembly first")
                }
            }
            Tab::Corridor => (self.corridor_can_save(), "Nothing to save: the corridor has no edits"),
        }
    }

    /// The action row over the view, as the alignment and profile windows
    /// have it: Save, Undo, Redo, then the open definition's Rename… and
    /// Delete…. Save also answers to its older name, `Save (Ctrl+S)`, for
    /// scripts.
    fn action_row(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        let (can_save, save_reason) = self.save_state();
        let (can_undo, can_redo) = match self.tab {
            Tab::Subassembly => (self.subassembly_can_undo(), self.subassembly_can_redo()),
            Tab::Assembly => (self.assembly_can_undo(), self.assembly_can_redo()),
            Tab::Corridor => (false, false),
        };
        let open = match self.tab {
            Tab::Subassembly => self.open.is_some(),
            Tab::Assembly => self.assembly_is_open(),
            Tab::Corridor => false,
        };
        let (mut save, mut undo, mut redo, mut rename, mut delete, mut live, mut copy) = (false, false, false, false, false, false, false);
        let mut to_project = false;
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink2(egui::vec2(8.0, 0.0))).layout(Layout::left_to_right(Align::Center)), |ui| {
            save = ui
                .add_enabled(can_save, egui::Button::new("Save"))
                .on_hover_text("Ctrl+S")
                .on_disabled_hover_text(save_reason)
                .named("Save")
                .named("Save (Ctrl+S)")
                .clicked();
            // With a project open, the Assembly tab's second save sits
            // beside the first (it was in the right column's fourth card,
            // below the fold). It answers to its older name too, for
            // scripts.
            if self.tab == Tab::Assembly {
                if let Some((ready, reason)) = self.assembly_project_save_state() {
                    to_project = ui
                        .add_enabled(ready, egui::Button::new("Save to Project"))
                        .on_hover_text("Copies the saved assembly and the pieces it uses into the project, for its corridors")
                        .on_disabled_hover_text(reason)
                        .named("Save to Project")
                        .named("Save to project")
                        .clicked();
                }
            }
            undo = ui
                .add_enabled(can_undo, egui::Button::new("Undo"))
                .on_hover_text("Ctrl+Z")
                .on_disabled_hover_text("Nothing to undo")
                .named("Undo")
                .clicked();
            redo = ui
                .add_enabled(can_redo, egui::Button::new("Redo"))
                .on_hover_text("Ctrl+Y")
                .on_disabled_hover_text("Nothing to redo")
                .named("Redo")
                .clicked();
            match self.tab {
                Tab::Subassembly => {
                    rename = ui
                        .add_enabled(open && self.sub_rename.is_none(), egui::Button::new("Rename subassembly…"))
                        .on_hover_text("Renames the piece and its library file; the open assembly follows")
                        .on_disabled_hover_text("Open a subassembly first")
                        .named("Rename subassembly…")
                        .clicked();
                    copy = ui
                        .add_enabled(open, egui::Button::new("Copy subassembly…"))
                        .on_hover_text("Copies the whole piece under a new name, optionally for the other side; Save writes the new file")
                        .on_disabled_hover_text("Open a subassembly first")
                        .named("Copy subassembly…")
                        .clicked();
                    delete = ui
                        .add_enabled(open, egui::Button::new("Delete subassembly…"))
                        .on_hover_text("Removes this piece from the library at Save; asks first, and Undo brings it back")
                        .on_disabled_hover_text("Open a subassembly first")
                        .named("Delete subassembly…")
                        .clicked();
                    live = ui
                        .add_enabled(open, egui::Button::new("Live test"))
                        .on_hover_text("Opens the test in its own window: the subassembly placed the way a corridor does, against a made-up ground. Nothing is saved.")
                        .on_disabled_hover_text("Open a subassembly to test it")
                        .named("Live test")
                        .clicked();
                }
                Tab::Assembly => {
                    copy = ui
                        .add_enabled(open, egui::Button::new("Copy assembly…"))
                        .on_hover_text("Copies the whole assembly under a new name; Save writes the new file")
                        .on_disabled_hover_text("Open an assembly first")
                        .named("Copy assembly…")
                        .clicked();
                    delete = ui
                        .add_enabled(open, egui::Button::new("Delete assembly…"))
                        .on_hover_text("Removes this assembly from the library at Save; asks first, and Undo brings it back")
                        .on_disabled_hover_text("Open an assembly first")
                        .named("Delete assembly…")
                        .clicked();
                }
                Tab::Corridor => {}
            }
        });
        if save {
            self.save_clicked();
        }
        if to_project {
            self.assembly_save_to_project();
        }
        if undo {
            self.tab_history(true);
        }
        if redo {
            self.tab_history(false);
        }
        if rename {
            let name = self.open.as_ref().map(|doc| doc.sub.name.clone()).unwrap_or_default();
            self.sub_rename = Some(rename::Rename::start(&name));
        }
        if delete {
            match self.tab {
                Tab::Subassembly => self.request_delete_subassembly(),
                Tab::Assembly => self.request_delete_assembly(),
                Tab::Corridor => {}
            }
        }
        if live {
            self.live.open();
        }
        if copy {
            match self.tab {
                Tab::Subassembly => self.request_copy(delete::DefKind::Subassembly),
                Tab::Assembly => self.request_copy(delete::DefKind::Assembly),
                Tab::Corridor => {}
            }
        }
    }

    /// Undo (`undo`) or Redo on the active tab.
    fn tab_history(&mut self, undo: bool) {
        match (self.tab, undo) {
            (Tab::Subassembly, true) => self.subassembly_undo(),
            (Tab::Subassembly, false) => self.subassembly_redo(),
            (Tab::Assembly, _) => self.assembly_history(undo),
            (Tab::Corridor, _) => {}
        }
    }

    /// The code-warning ask: Save anyway, or Cancel.
    fn warnings_modal(&mut self, ctx: &egui::Context) {
        let Some(warnings) = &self.warnings else { return };
        let (mut save, mut cancel) = (false, false);
        egui::Modal::new(egui::Id::new("composer-code-warnings")).show(ctx, |ui| {
            ui.set_max_width(560.0);
            ui.heading("Save with code warnings?");
            ui.add_space(theme::space::XS);
            ui.label(RichText::new(CODE_WARNING).color(theme::WARNING));
            ui.label(
                RichText::new("The subassembly still saves and an assembly can use it; these feature lines may not work. Enter saves, Esc cancels.")
                    .size(theme::font::SMALL)
                    .color(theme::TEXT_DIM),
            );
            ui.add_space(theme::space::SM);
            egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                for warning in warnings {
                    ui.label(format!("• {}", warning.message()));
                }
            });
            ui.add_space(theme::space::MD);
            ui.horizontal(|ui| {
                if ui.button("Save anyway").named("Warnings: Save anyway").clicked() {
                    save = true;
                }
                if ui.button("Cancel").named("Warnings: Cancel").clicked() {
                    cancel = true;
                }
            });
        });
        if save {
            self.save_anyway();
        } else if cancel {
            self.cancel_warnings();
        }
    }

    /// The Import PKT window: the folder browser and its ticked files, or
    /// the overwrite ask that holds the run. Esc closes it.
    fn import_modal(&mut self, ctx: &egui::Context) {
        enum Act {
            Close,
            Go(PathBuf),
            Up,
            Import,
            Overwrite,
            Skip,
        }
        let Some(mut dialog) = self.import.take() else { return };
        let mut act: Option<Act> = None;
        egui::Modal::new(egui::Id::new("composer-pkt-import")).show(ctx, |ui| {
            ui.set_max_width(620.0);
            match &dialog.ask {
                Some(ask) => {
                    ui.heading("A library file already exists");
                    ui.add_space(theme::space::XS);
                    let name = ask.target.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                    ui.label(
                        RichText::new(format!(
                            "'{name}' is already in the library. Importing '{}' would replace it.",
                            ask.import.report.source
                        ))
                        .color(theme::WARNING),
                    );
                    ui.label(
                        RichText::new("Overwrite replaces that file; Skip keeps it and still lists this file's report.")
                            .size(theme::font::SMALL)
                            .color(theme::TEXT_DIM),
                    );
                    ui.add_space(theme::space::MD);
                    ui.horizontal(|ui| {
                        if ui.button("Overwrite").named("Import: Overwrite").clicked() {
                            act = Some(Act::Overwrite);
                        }
                        if ui.button("Skip").named("Import: Skip").clicked() {
                            act = Some(Act::Skip);
                        }
                    });
                }
                None => {
                    ui.heading("Import PKT");
                    ui.label(
                        RichText::new(
                            "Pick one or more Civil 3D .pkt files; each becomes a subassembly in the library. Only the .xaml and .atc are read, in memory; the .dll is never touched.",
                        )
                        .size(theme::font::SMALL)
                        .color(theme::TEXT_DIM),
                    );
                    ui.add_space(theme::space::SM);
                    ui.horizontal(|ui| {
                        let edit = ui.add(egui::TextEdit::singleline(&mut dialog.folder_text).desired_width(420.0));
                        let edit = control::seen_value(edit, "Import: folder", Kind::Field, || dialog.folder_text.clone());
                        if edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                            act = Some(Act::Go(PathBuf::from(dialog.folder_text.trim())));
                        }
                        if ui.button("Go").named("Import: Go").clicked() {
                            act = Some(Act::Go(PathBuf::from(dialog.folder_text.trim())));
                        }
                        if ui.button("Up").named("Import: Up").clicked() {
                            act = Some(Act::Up);
                        }
                    });
                    if let Some(error) = &dialog.error {
                        ui.label(RichText::new(error).size(theme::font::SMALL).color(theme::DANGER));
                    }
                    ui.add_space(theme::space::XS);
                    let mut enter: Option<PathBuf> = None;
                    egui::ScrollArea::vertical()
                        .id_salt("composer-pkt-list")
                        .max_height(260.0)
                        .show(ui, |ui| {
                            for folder in &dialog.folders {
                                let name = folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                                if ui.selectable_label(false, RichText::new(format!("[dir] {name}")).monospace()).named(&format!("Import: folder {name}")).clicked() {
                                    enter = Some(folder.clone());
                                }
                            }
                            for (index, file) in dialog.files.iter().enumerate() {
                                let name = file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                                ui.checkbox(&mut dialog.selected[index], RichText::new(&name).monospace()).named(&format!("Import: tick {name}"));
                            }
                            if dialog.folders.is_empty() && dialog.files.is_empty() && dialog.error.is_none() {
                                ui.label(RichText::new("No folders or .pkt files here.").size(theme::font::SMALL).color(theme::TEXT_DIM));
                            }
                        });
                    if let Some(folder) = enter {
                        act = Some(Act::Go(folder));
                    }
                    ui.add_space(theme::space::SM);
                    let chosen = dialog.chosen().len();
                    ui.horizontal(|ui| {
                        let text = format!("Import {}", civil_engine::format::plural(chosen, "file"));
                        if ui.add_enabled(chosen > 0, egui::Button::new(text)).named("Import: Import").clicked() {
                            act = Some(Act::Import);
                        }
                        if ui.button("Close").named("Import: Close").clicked() {
                            act = Some(Act::Close);
                        }
                    });
                }
            }
        });
        match act {
            Some(Act::Overwrite) => {
                self.import = Some(dialog);
                self.answer_overwrite(true);
            }
            Some(Act::Skip) => {
                self.import = Some(dialog);
                self.answer_overwrite(false);
            }
            Some(Act::Import) => {
                self.import = Some(dialog);
                self.import_chosen();
            }
            Some(Act::Go(folder)) => {
                dialog.set_folder(folder);
                self.pkt_folder = dialog.folder.clone();
                self.import = Some(dialog);
            }
            Some(Act::Up) => {
                if let Some(parent) = dialog.folder.parent().map(Path::to_path_buf) {
                    dialog.set_folder(parent);
                    self.pkt_folder = dialog.folder.clone();
                }
                self.import = Some(dialog);
            }
            Some(Act::Close) => {
                self.pkt_folder = dialog.folder;
                self.import = None;
            }
            None => {
                if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
                    self.pkt_folder = dialog.folder;
                    self.import = None;
                } else {
                    self.import = Some(dialog);
                }
            }
        }
    }

    /// The report window: each file's import, what it converted, the notes
    /// for what it could not, and its unknown codes with their add and map
    /// controls.
    fn reports_modal(&mut self, ctx: &egui::Context) {
        let Some(mut open) = self.report_open else { return };
        let mut acts: Vec<ReportAction> = Vec::new();
        let mut close = false;
        let mut pick: Option<usize> = None;
        egui::Modal::new(egui::Id::new("composer-pkt-reports")).show(ctx, |ui| {
            ui.set_width(760.0);
            ui.heading("PKT import reports");
            ui.label(
                RichText::new(
                    "Every .pkt imported this session. Pick a file to read what was converted, what was limited and which codes codes.json does not hold.",
                )
                .size(theme::font::SMALL)
                .color(theme::TEXT_DIM),
            );
            ui.add_space(theme::space::SM);
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_min_width(170.0);
                    egui::ScrollArea::vertical()
                        .id_salt("composer-pkt-reports-list")
                        .max_height(420.0)
                        .show(ui, |ui| {
                            for (index, entry) in self.pkt_reports.iter().enumerate() {
                                let color = if entry.error.is_some() { theme::DANGER } else { theme::TEXT };
                                let label = RichText::new(entry.label()).monospace().size(theme::font::SMALL).color(color);
                                if ui.selectable_label(open == index, label).named(&format!("Report {}", index + 1)).clicked() {
                                    pick = Some(index);
                                }
                            }
                        });
                });
                // Not `ui.separator()`: in a horizontal row it takes the
                // auto-sized window's whole (unbounded) height.
                ui.add_space(theme::space::LG);
                ui.vertical(|ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("composer-pkt-report-scroll")
                        .max_height(420.0)
                        .show(ui, |ui| self.report_body(ui, open, &mut acts));
                });
            });
            ui.add_space(theme::space::MD);
            if ui.button("Close").named("Reports: Close").clicked() {
                close = true;
            }
        });
        if let Some(index) = pick {
            open = index;
        }
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if close {
            self.report_open = None;
            return;
        }
        self.report_open = Some(open);
        for act in acts {
            match act {
                ReportAction::AddPoint(code) => self.add_report_code(true, &code),
                ReportAction::AddLink(code) => self.add_report_code(false, &code),
                ReportAction::MapPoint { from, to } => self.map_report_code(open, true, &from, &to),
                ReportAction::MapLink { from, to } => self.map_report_code(open, false, &from, &to),
            }
        }
    }

    /// One file's report inside the report window: its counts, notes and
    /// the codes to add or map. The controls only record what was clicked;
    /// the window applies them after it closes.
    fn report_body(&mut self, ui: &mut egui::Ui, index: usize, acts: &mut Vec<ReportAction>) {
        let new_code_side = &mut self.new_code_side;
        let library_codes = &self.codes;
        let Some(entry) = self.pkt_reports.get(index) else { return };
        ui.label(RichText::new(entry.label()).size(theme::font::BODY).strong());
        if let Some(error) = &entry.error {
            ui.label(RichText::new(error).color(theme::DANGER));
        }
        let Some(import) = &entry.import else { return };
        let report: &ImportReport = &import.report;
        let side = match report.side {
            Side::Left => "Left (mirrored when placed)",
            Side::Right => "Right",
        };
        ui.label(
            RichText::new(format!("Side {side} · the PKT declares {}", report.source_side))
                .size(theme::font::SMALL)
                .color(theme::TEXT_DIM),
        );
        match &entry.written {
            Some(file) => {
                ui.label(RichText::new(format!("Library file: {}", file.display())).size(theme::font::SMALL).color(theme::TEXT_DIM));
            }
            None if entry.error.is_none() => {
                ui.label(
                    RichText::new("Not written: the library file was kept as it was.")
                        .size(theme::font::SMALL)
                        .color(theme::WARNING),
                );
            }
            None => {}
        }
        ui.add_space(theme::space::XS);
        ui.label(
            RichText::new(format!(
                "Converted: {} · {} · {} · {} · {}",
                civil_engine::format::plural(report.points, "point"),
                civil_engine::format::plural(report.links, "link"),
                civil_engine::format::plural(report.shapes, "shape"),
                civil_engine::format::plural(report.parameters.len(), "parameter"),
                civil_engine::format::plural(report.targets.len(), "target")
            ))
            .size(theme::font::SMALL),
        );
        ui.add_space(theme::space::SM);
        if report.notes.is_empty() {
            ui.label(
                RichText::new("Everything in the file was converted; nothing was limited.")
                    .size(theme::font::SMALL)
                    .color(theme::TEXT_DIM),
            );
        } else {
            ui.label(RichText::new(format!("Incomplete: converted with limits ({})", report.notes.len())).size(theme::font::LABEL).strong());
            for note in &report.notes {
                ui.label(RichText::new(format!("• {note}")).size(theme::font::SMALL));
            }
        }
        let point_codes: Vec<&String> =
            report.unknown_point_codes.iter().filter(|code| library_codes.find_point(code).is_none()).collect();
        let link_codes: Vec<&String> =
            report.unknown_link_codes.iter().filter(|code| library_codes.find_link(code).is_none()).collect();
        if point_codes.is_empty() && link_codes.is_empty() {
            return;
        }
        ui.add_space(theme::space::MD);
        ui.label(RichText::new("Codes not in codes.json").size(theme::font::LABEL).strong());
        ui.label(
            RichText::new(
                "Add a code for every subassembly that uses it, or map this file's use to a code the library holds. Mapping rewrites the imported file.",
            )
            .size(theme::font::TINY)
            .color(theme::TEXT_DIM),
        );
        ui.checkbox(new_code_side, RichText::new("A new P-code takes an assignment side (ETW becomes ETW_L or ETW_R)").size(theme::font::SMALL));
        let written = entry.written.is_some();
        for code in point_codes {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("P-code '{code}'")).size(theme::font::SMALL));
                if written {
                    egui::ComboBox::from_id_salt(("composer-map-point", code.as_str()))
                        .selected_text("Map to…")
                        .width(120.0)
                        .show_ui(ui, |ui| {
                            for target in &library_codes.points {
                                if ui.selectable_label(false, &target.name).clicked() {
                                    acts.push(ReportAction::MapPoint { from: code.clone(), to: target.name.clone() });
                                }
                            }
                        });
                }
                if ui.button("Add to codes.json").named(&format!("Add point code {code} to codes.json")).clicked() {
                    acts.push(ReportAction::AddPoint(code.clone()));
                }
            });
        }
        for code in link_codes {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Link code '{code}'")).size(theme::font::SMALL));
                if written {
                    egui::ComboBox::from_id_salt(("composer-map-link", code.as_str()))
                        .selected_text("Map to…")
                        .width(120.0)
                        .show_ui(ui, |ui| {
                            for target in &library_codes.links {
                                if ui.selectable_label(false, target).clicked() {
                                    acts.push(ReportAction::MapLink { from: code.clone(), to: target.clone() });
                                }
                            }
                        });
                }
                if ui.button("Add to codes.json").named(&format!("Add link code {code} to codes.json")).clicked() {
                    acts.push(ReportAction::AddLink(code.clone()));
                }
            });
        }
    }

    /// The unsaved-edits ask: the Close button, the window's own close, or a
    /// library file click found edits that are not saved. Save, Discard or
    /// Cancel, as the editor's window asks; Esc cancels.
    fn unsaved_modal(&mut self, ctx: &egui::Context) {
        let Some(next) = &self.unsaved else { return };
        let name = self.open.as_ref().map(|doc| doc.sub.name.clone()).unwrap_or_default();
        let (heading, hint) = match next {
            AskNext::Close => (
                "Close the composer?".to_owned(),
                "Save writes the file, then the window closes. Discard edits closes without writing.",
            ),
            AskNext::New => (
                "Start a new subassembly?".to_owned(),
                "Save writes this file, then starts the new one. Discard edits starts it without writing.",
            ),
            AskNext::Copy => (
                "Open the copy?".to_owned(),
                "Save writes this file, then opens the copy. Discard edits opens it without writing; the copy keeps the edits as shown.",
            ),
            AskNext::Open(file) => {
                let label = file.file_stem().map_or_else(|| file.display().to_string(), |stem| stem.to_string_lossy().into_owned());
                (
                    format!("Open {label}?"),
                    "Save writes this file, then opens the picked one. Discard edits opens it without writing.",
                )
            }
        };
        let mut click = None;
        egui::Modal::new(egui::Id::new("composer-unsaved")).show(ctx, |ui| {
            ui.set_min_width(470.0);
            ui.set_max_width(600.0);
            ui.label(ui_kit::dialog_title(heading));
            ui.label(
                RichText::new(format!("'{name}' has edits that are not saved. Save them, discard them, or stay open."))
                    .size(theme::font::SMALL)
                    .color(theme::TEXT_DIM),
            );
            ui.add_space(theme::space::LG);
            ui.horizontal(|ui| {
                if ui
                    .add(ui_kit::primary_button("Save")).named("Unsaved ask: Save")
                    .clicked()
                {
                    click = Some(UnsavedClick::Save);
                }
                if ui.button("Discard edits").named("Unsaved ask: Discard edits").clicked() {
                    click = Some(UnsavedClick::Discard);
                }
                if ui.button("Cancel").named("Unsaved ask: Cancel").clicked() {
                    click = Some(UnsavedClick::Cancel);
                }
            });
            ui.add_space(theme::space::XS);
            ui.label(RichText::new(hint).size(theme::font::TINY).color(theme::TEXT_DIM));
        });
        if let Some(click) = click {
            self.click_unsaved(click);
        }
    }

    /// Ctrl+S saves (or opens the warning ask); Enter and Esc answer it, and
    /// Esc cancels the unsaved-edits ask. While either ask is open the
    /// shortcuts wait for its answer. A modal import or report window takes
    /// the keys instead.
    fn keyboard(&mut self, ui: &egui::Ui) {
        if self.import.is_some() || self.report_open.is_some() {
            return;
        }
        if self.assembly_ask_key(ui) || self.corridor_ask_key(ui) {
            return;
        }
        // The delete asks, the Save review and the Copy… ask take their own keys.
        if self.delete.asking() || self.copy.ask.is_some() {
            return;
        }
        if self.warnings.is_some() {
            let (enter, escape) = ui.input(|input| (input.key_pressed(egui::Key::Enter), input.key_pressed(egui::Key::Escape)));
            if enter {
                self.save_anyway();
            } else if escape {
                self.cancel_warnings();
            }
            return;
        }
        if self.unsaved.is_some() {
            if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                self.unsaved = None;
            }
            return;
        }
        if ui.input(|input| input.modifiers.command && input.key_pressed(egui::Key::S)) && self.save_state().0 {
            self.save_clicked();
        }
        // Drawing keys belong to the Subassembly tab: on Assembly they would
        // undo or finish edits in the drawing tool hidden behind the tab.
        if self.tab == Tab::Subassembly {
            self.draw_keys(ui);
        }
        // The Assembly tab: Ctrl+Z / Ctrl+Y undo and redo its piece edits,
        // and Delete removes the selected piece, unless a box is typed in.
        if self.tab == Tab::Assembly && !ui.ctx().egui_wants_keyboard_input() {
            let (undo, redo, delete) = ui.input(|input| {
                let ctrl = input.modifiers.command;
                (
                    ctrl && !input.modifiers.shift && input.key_pressed(egui::Key::Z),
                    ctrl && (input.key_pressed(egui::Key::Y) || (input.modifiers.shift && input.key_pressed(egui::Key::Z))),
                    input.key_pressed(egui::Key::Delete),
                )
            });
            if undo {
                self.assembly_history(true);
            }
            if redo {
                self.assembly_history(false);
            }
            if delete {
                self.assembly_delete_key();
            }
        }
    }

    /// End a finished `--drive` run. The window closes without the
    /// unsaved-edits ask, as `--screenshot` does: a script is not a person
    /// answering it, and a run that ends on an edit must still exit with the
    /// file untouched.
    fn finish_drive(&mut self) {
        self.drive = None;
        self.close_now = true;
    }
}

impl ComposerApp {
    /// The right column, resizable down to [`TOOLS_MIN_WIDTH`]; `exact`
    /// pins its width (the layout tests draw it at its narrowest).
    fn tools_column(&mut self, ui: &mut egui::Ui, exact: Option<f32>) -> egui::Rect {
        let mut panel = egui::Panel::right("composer-tools")
            .resizable(true)
            .default_size(TOOLS_WIDTH)
            .size_range(TOOLS_MIN_WIDTH..=460.0)
            .frame(theme::side_frame());
        if let Some(width) = exact {
            panel = panel.exact_size(width);
        }
        panel
            .show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("composer-tools-scroll").auto_shrink([false, false]).show(ui, |ui| {
                    match self.tab {
                        Tab::Subassembly => self.tools_panel(ui),
                        Tab::Assembly => self.assembly_tools(ui),
                        Tab::Corridor => self.corridor_tools(ui),
                    }
                });
            })
            .response
            .rect
    }
}

/// A composer window's desktop title: its name, then what is open.
pub(crate) fn start_title(name: &str, object: Option<&str>) -> String {
    match object {
        Some(object) if !object.is_empty() => format!("{name} \u{b7} {object}"),
        _ => name.to_owned(),
    }
}

impl StartTab {
    /// The window's name when it starts on this tab.
    pub(crate) fn window_name(self) -> &'static str {
        match self {
            StartTab::Subassembly => ui_kit::window_name::SUBASSEMBLY,
            StartTab::Assembly => ui_kit::window_name::COMPOSER,
            StartTab::Corridor => ui_kit::window_name::EDIT_CORRIDOR,
        }
    }
}

impl eframe::App for ComposerApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if let Some(driver) = &mut self.drive {
            driver.tick(ctx, raw_input);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // The window's own close (its title bar's X, or the desktop's quit)
        // asks about unsaved edits; it closes at once when there are none.
        if ctx.input(|input| input.viewport().close_requested()) {
            self.request_close();
            if !self.close_now {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
        if let Some(task) = &mut self.screenshot {
            if task.tick(&ctx) {
                self.screenshot = None;
                self.close_now = true;
            }
        }
        if self.drive.as_ref().is_some_and(Driver::finished) {
            self.finish_drive();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.poll_drawing_import(&ctx);
        self.poll_insert_in_drawing(&ctx);
        self.keyboard(ui);
        // The desktop's title follows the tab and what is open on it.
        let title = self.os_title();
        if title != self.shown_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.shown_title = title;
        }
        egui::Panel::top("composer-title")
            .frame(theme::title_frame())
            .show(ui, |ui| self.title_bar(ui));
        self.tools_column(ui, None);
        if self.tab != Tab::Corridor {
            egui::Panel::bottom("composer-table")
                .resizable(true)
                .default_size(TABLE_HEIGHT)
                .size_range(120.0..=560.0)
                .frame(theme::dock_frame())
                .show(ui, |ui| match self.tab {
                    Tab::Subassembly => self.table_panel(ui),
                    Tab::Assembly => self.assembly_table(ui),
                    Tab::Corridor => {}
                });
        }
        egui::CentralPanel::default().frame(theme::canvas_frame()).show(ui, |ui| {
            let rect = ui.available_rect_before_wrap();
            // The action row runs across the view's top, as in the
            // alignment and profile windows; the view paints below it. The
            // Corridor tab keeps its own Save and Revert in its column.
            let row = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), ACTION_ROW_HEIGHT));
            let view = egui::Rect::from_min_max(egui::pos2(rect.min.x, row.max.y.min(rect.max.y)), rect.max);
            match self.tab {
                Tab::Subassembly => {
                    self.action_row(ui, row);
                    self.canvas(ui, view);
                }
                Tab::Assembly => {
                    self.action_row(ui, row);
                    self.assembly_canvas(ui, view);
                }
                Tab::Corridor => self.corridor_canvas(ui),
            }
        });
        // Drawn after the central panel so it sits over the view.
        self.properties_window(&ctx);
        // The live test has a window of its own (an immediate viewport), so
        // the main view stays the plain bones while it is open.
        self.live_window(&ctx);
        self.unsaved_modal(&ctx);
        self.warnings_modal(&ctx);
        // The drawing outlines the selected region (the plugin draws it).
        self.corridor_publish_live(&ctx, self.close_now);
        self.assembly_unsaved_modal(&ctx);
        self.assembly_browse_window(&ctx);
        self.corridor_unsaved_modal(&ctx);
        self.import_modal(&ctx);
        self.reports_modal(&ctx);
        self.delete_windows(&ctx);
        self.copy_window(&ctx);
        if self.close_now {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use civil_engine::subassembly::{LinkTemplate, Parameter, ParameterValue, PointTemplate};
    use civil_engine::test_support::{zip, TempDir};

    #[test]
    fn link_label_is_blank_without_a_code() {
        assert_eq!(link_label(None), "");
        assert_eq!(link_label(Some("DATUM")), "DATUM");
    }

    fn point(name: &str, code: Option<&str>, from: Option<&str>, rule: RuleTemplate) -> PointTemplate {
        PointTemplate { rme: Vec::new(),
            name: name.to_owned(),
            codes: code.map(str::to_owned).into_iter().collect(),
            line_by_name: false,
            from: from.map(str::to_owned),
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

    fn link(from: &str, to: &str, code: Option<&str>) -> LinkTemplate {
        LinkTemplate { rme: Vec::new(), from: from.to_owned(), to: to.to_owned(), codes: code.map(str::to_owned).into_iter().collect(), mark: Mark::Always, auxiliary: false }
    }

    fn number(value: f64) -> ParamValue {
        ParamValue::Number(value)
    }

    /// A lane with a code, a pavement bottom and a link code per link.
    fn lane() -> Subassembly {
        Subassembly {
            version: civil_engine::subassembly::VERSION,
            name: "Lane".to_owned(),
            side: Side::Right,
            parameters: vec![Parameter::new("Width".to_owned(), ParameterValue::Number(3.5))],
            targets: Vec::new(),
            geometry: Vec::new(),
            points: vec![
                point("P1", Some("EOP"), None, RuleTemplate::WidthSlope { width: ParamValue::Name("Width".to_owned()), slope: number(-2.0) }),
                point("P2", Some("CL"), Some("P1"), RuleTemplate::Depth { depth: number(0.07) }),
            ],
            links: vec![link("Origin", "P1", Some("TOP")), link("P1", "P2", Some("DATUM"))],
            shapes: Vec::new(),
            logic: None,
        }
    }

    /// A library folder with the subassembly `file.json` and the starter
    /// codes, as a library a person would have.
    fn library(dir: &TempDir, file: &str, sub: &Subassembly) {
        PCodeLibrary::default().save(&PCodeLibrary::path(dir.path())).unwrap();
        sub.save(&dir.join(file)).unwrap();
    }

    /// A small hand-written PKT: two points (P1, then P2 three metres out)
    /// and the link between them, with the given point and link codes.
    fn pkt_bytes(point_code: &str, link_code: &str) -> Vec<u8> {
        let xaml = format!(
            r#"<Activity xmlns="http://schemas.microsoft.com/netfx/2009/xaml/activities"
 xmlns:asa1="clr-namespace:Autodesk.SubassemblyComposer.ActivityLibrary;assembly=Subassembly.ActivityLibrary"
 xmlns:scg="clr-namespace:System.Collections.Generic;assembly=mscorlib"
 xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml"
 xmlns:this="clr-namespace:" this:Subassembly.Side="[new EnumType(0, &quot;Right&quot;, &quot;Side&quot;)]">
 <x:Members />
 <Flowchart><Flowchart.StartNode><FlowStep>
   <asa1:CreatePoint PointNumber="P1" DisplayName="P1" Positioning="DeltaXAndDeltaY" AutoLink="False">
     <asa1:CreatePoint.Arguments>
       <InArgument x:TypeArguments="x:Double" x:Key="DeltaX1">0</InArgument>
       <InArgument x:TypeArguments="x:Double" x:Key="DeltaY1">0</InArgument>
     </asa1:CreatePoint.Arguments>
     <asa1:CreatePoint.PointCodes><scg:List><scg:String>{point_code}</scg:String></scg:List></asa1:CreatePoint.PointCodes>
   </asa1:CreatePoint>
   <asa1:CreatePoint PointNumber="P2" DisplayName="P2" Positioning="DeltaXAndDeltaY" FromPoint="P1" AutoLink="False">
     <asa1:CreatePoint.Arguments>
       <InArgument x:TypeArguments="x:Double" x:Key="DeltaX1">3</InArgument>
       <InArgument x:TypeArguments="x:Double" x:Key="DeltaY1">0</InArgument>
     </asa1:CreatePoint.Arguments>
     <asa1:CreatePoint.PointCodes><scg:List><scg:String>{point_code}</scg:String></scg:List></asa1:CreatePoint.PointCodes>
   </asa1:CreatePoint>
   <asa1:CreateLink LinkNumber="L1" StartPoint="P1" EndPoint="P2">
     <asa1:CreateLink.LinkCodes><scg:List><scg:String>{link_code}</scg:String></scg:List></asa1:CreateLink.LinkCodes>
   </asa1:CreateLink>
 </FlowStep></Flowchart.StartNode></Flowchart>
</Activity>"#
        );
        let atc = r#"<?xml version="1.0"?><Category><Params></Params></Category>"#;
        zip(&[("tool.xaml", xaml.as_bytes(), true), ("tool.atc", atc.as_bytes(), true)])
    }

    /// A composer at `library`, with the starter codes written.
    fn app_at(library: &TempDir) -> ComposerApp {
        PCodeLibrary::default().save(&PCodeLibrary::path(library.path())).unwrap();
        ComposerApp::assemble(library.path().to_path_buf(), None)
    }

    /// Type into a point's form as its fields do, then apply it. The fields
    /// the panel watches for a rule change are the rule ones; a change to
    /// any other field leaves the rule alone.
    fn edit_point(app: &mut ComposerApp, name: &str, typing: impl FnOnce(&mut PointDraft)) {
        app.selected = Selection::Point(name.to_owned());
        app.sync_edit();
        let Some(Draft::Point(mut draft)) = app.edit.take() else { panic!("no point draft for {name}") };
        let before = (draft.kind, draft.values.clone());
        typing(&mut draft);
        draft.touched.resize(draft.values.len(), true);
        for (index, text) in draft.values.iter().enumerate() {
            if draft.kind != before.0 || before.1.get(index) != Some(text) {
                draft.touched[index] = true;
            }
        }
        draft.rule_dirty |= before != (draft.kind, draft.values.clone());
        let doc = app.open.as_mut().expect("a file is open");
        apply_point_draft(&mut draft, doc);
        app.edit = Some(Draft::Point(draft));
    }

    fn draft_point(app: &ComposerApp) -> &PointDraft {
        match app.edit.as_ref().expect("a draft is open") {
            Draft::Point(draft) => draft,
            other => panic!("expected a point draft, got {other:?}"),
        }
    }

    fn placed(app: &ComposerApp, name: &str) -> (f64, f64) {
        app.open.as_ref().unwrap().bones.as_ref().unwrap().get(name).unwrap()
    }

    #[test]
    fn the_default_folder_follows_xdg_config_home_then_home() {
        let xdg = library_folder(Some(std::ffi::OsStr::new("/cfg")), Some(std::ffi::OsStr::new("/home/u")));
        assert_eq!(xdg, PathBuf::from("/cfg/OpenCADStudio/civil-library"));
        let home = library_folder(None, Some(std::ffi::OsStr::new("/home/u")));
        assert_eq!(home, PathBuf::from("/home/u/.config/OpenCADStudio/civil-library"));
    }

    #[test]
    fn pkt_names_that_tie_ignoring_case_come_back_in_exact_name_order() {
        // 30 pairs, so the folder's own order (hash order on ext4) is very unlikely to be the sorted one.
        let dir = TempDir::new("composer-pkt-tie");
        let mut want = Vec::new();
        for n in 0..30 {
            for name in [format!("P{n:02}.pkt"), format!("p{n:02}.pkt")] {
                std::fs::write(dir.join(&name), b"").unwrap();
                want.push(name);
            }
            std::fs::create_dir(dir.join(format!("F{n:02}"))).unwrap();
            std::fs::create_dir(dir.join(format!("f{n:02}"))).unwrap();
        }
        want.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b)));
        let (folders, files) = scan_pkt_folder(dir.path()).unwrap();
        let names = |v: &[PathBuf]| v.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(names(&files), want);
        let folder_names = names(&folders);
        assert!(folder_names.windows(2).all(|w| (w[0].to_lowercase(), &w[0]) < (w[1].to_lowercase(), &w[1])), "{folder_names:?}");
        assert_eq!(folder_names.len(), 60);
    }

    #[test]
    fn a_missing_library_folder_starts_with_the_starter_library() {
        let dir = TempDir::new("composer-starter");
        let folder = dir.join("civil-library");
        let mut app = ComposerApp::assemble(folder.clone(), None);
        assert_eq!(app.entries.iter().map(|entry| entry.label.as_str()).collect::<Vec<_>>(), ["Curb", "Daylight", "Lane", "Shoulder"]);
        assert!(app.library_error.is_none(), "{:?}", app.library_error);
        assert!(app.codes_error.is_none(), "{:?}", app.codes_error);
        assert!(app.codes.find_point("EOP").is_some(), "the starter codes are loaded");
        // The first run opens a starter, as `--open Lane` does.
        app.open_named("Lane");
        assert_eq!(app.open.as_ref().expect("the starter opened").sub.name, "Lane");
    }

    #[test]
    fn a_typed_missing_folder_is_not_seeded() {
        // The field also applies on Enter and Refresh, so seeding here would
        // turn a typo into a stray library. Only the first start seeds.
        let dir = TempDir::new("composer-typed-missing");
        let empty = TempDir::new("composer-typed-missing-lib");
        let mut app = ComposerApp::assemble(empty.path().to_path_buf(), None);
        assert!(app.entries.is_empty());
        let folder = dir.join("new-library");
        app.library_text = folder.display().to_string();
        app.apply_folder();
        assert!(!folder.exists(), "a typed folder is not created");
        assert!(app.entries.is_empty());
        assert!(app.library_error.is_none(), "{:?}", app.library_error);
        assert_eq!(app.library, folder);
    }

    #[test]
    fn imported_lines_open_as_a_new_unsaved_piece() {
        let dir = TempDir::new("composer-import");
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        // The lines file's points are [northing, easting] = [y, x], as the
        // alignment window's --lines file is.
        let lines = dir.join("lines.json");
        std::fs::write(
            &lines,
            r#"{"lines":[{"points":[[0,0],[0,2],[1,2]],"closed":false},{"points":[[0,0],[0,4]],"closed":false}]}"#,
        )
        .unwrap();
        app.open_imported(&lines);
        let doc = app.open.as_ref().expect("the piece opened");
        assert_eq!(doc.sub.name, "Imported");
        assert_eq!(doc.file, dir.path().join("Imported.json"));
        assert!(!doc.file.exists(), "opening imports nothing to the library");
        assert_eq!(
            doc.sub.geometry,
            vec![
                Entity::Polyline { vertices: vec![[0.0, 0.0], [2.0, 0.0], [2.0, 1.0]], closed: false },
                Entity::Polyline { vertices: vec![[0.0, 0.0], [4.0, 0.0]], closed: false },
            ]
        );
        // The bones follow the geometry; Save writes the new library file.
        let bones = doc.bones.as_ref().expect("the bones place");
        assert!(bones.unplaced.is_empty());
        assert_eq!(bones.get("P1"), Some((2.0, 0.0)));
        assert_eq!(bones.get("P2"), Some((2.0, 1.0)));
        assert!(doc.dirty(), "a new piece has unsaved edits");

        // A second import takes the next free name; an existing
        // Imported.json is never targeted.
        std::fs::write(dir.path().join("Imported.json"), b"{}").unwrap();
        app.open_imported(&lines);
        let doc = app.open.as_ref().expect("the second piece opened");
        assert_eq!(doc.sub.name, "Imported 2");
        assert_eq!(doc.file, dir.path().join("Imported 2.json"));
    }

    #[test]
    fn an_unreadable_lines_file_opens_nothing_and_says_why() {
        let dir = TempDir::new("composer-import-bad");
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        let lines = dir.join("lines.json");
        std::fs::write(&lines, r#"{"lines":[]}"#).unwrap();
        app.open_imported(&lines);
        assert!(app.open.is_none());
        assert!(app.open_error.as_deref().is_some_and(|e| e.contains("no lines to import")), "{:?}", app.open_error);
        std::fs::write(&lines, b"not json").unwrap();
        app.open_imported(&lines);
        assert!(app.open.is_none());
        assert!(app.open_error.is_some());
    }

    #[test]
    fn the_library_lists_subassemblies_but_not_the_shared_codes() {
        let dir = TempDir::new("composer-library");
        library(&dir, "Lane.json", &lane());
        std::fs::write(dir.join("notes.txt"), b"not a subassembly").unwrap();
        std::fs::create_dir(dir.join("subfolder")).unwrap();
        let entries = scan_library(dir.path()).unwrap();
        assert_eq!(entries.iter().map(|entry| entry.label.as_str()).collect::<Vec<_>>(), ["Lane"]);
        assert_eq!(entries[0].file, dir.join("Lane.json"));
        // A folder that does not exist yet is an empty library, not an error.
        assert!(scan_library(&dir.join("missing")).unwrap().is_empty());
    }

    #[test]
    fn opening_a_file_shows_its_bones_and_its_code_warnings() {
        let dir = TempDir::new("composer-open");
        library(&dir, "Lane.json", &lane());
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("lane");
        let doc = app.open.as_ref().expect("the file opened");
        let bones = doc.bones.as_ref().unwrap();
        let (x, y) = bones.get("P1").unwrap();
        assert!((x - 3.5).abs() < 1e-9 && (y + 0.07).abs() < 1e-9, "({x}, {y})");
        assert_eq!(bones.links.len(), 2);
        assert!(doc.sub.code_warnings(&app.codes).is_empty());
    }

    #[test]
    fn saving_back_keeps_a_composer_file_byte_for_byte() {
        let dir = TempDir::new("composer-save");
        library(&dir, "Lane.json", &lane());
        let before = std::fs::read(dir.join("Lane.json")).unwrap();
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        app.request_save();
        assert!(app.warnings.is_none(), "a clean file saves without an ask");
        assert_eq!(std::fs::read(dir.join("Lane.json")).unwrap(), before);
        assert!(app.status.as_ref().unwrap().text.contains("byte for byte"), "{:?}", app.status);
    }

    #[test]
    fn a_hand_written_file_saves_and_says_it_was_rewritten() {
        let dir = TempDir::new("composer-rewrite");
        std::fs::create_dir_all(dir.path()).unwrap();
        // Compact JSON with the fields in another order: a valid file the
        // composer's save rewrites in its own layout.
        let text = r#"{"name":"Lane","version":2,"side":"Right","points":[{"name":"P1","code":"EOP","rule":{"type":"WidthSlope","width":3.5,"slope":-2.0}}],"links":[]}"#;
        std::fs::write(dir.join("Lane.json"), text).unwrap();
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        assert!(app.open.is_some(), "{:?}", app.open_error);
        app.request_save();
        let status = &app.status.as_ref().unwrap();
        assert!(status.text.contains("rewritten") && status.text.contains("bytes differed"), "{}", status.text);
        // And the rewritten file is now stable.
        let after = std::fs::read(dir.join("Lane.json")).unwrap();
        app.request_save();
        assert_eq!(std::fs::read(dir.join("Lane.json")).unwrap(), after);
    }

    #[test]
    fn code_warnings_open_the_save_ask_and_save_anyway_writes() {
        let dir = TempDir::new("composer-warn");
        let mut sub = lane();
        sub.points[0].codes = Vec::new();
        library(&dir, "Lane.json", &sub);
        let before = std::fs::read(dir.join("Lane.json")).unwrap();
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        app.request_save();
        let warnings = app.warnings.as_ref().expect("the ask opened");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].message().contains("P1"), "{warnings:?}");
        assert_eq!(std::fs::read(dir.join("Lane.json")).unwrap(), before, "nothing is written before the answer");
        // Change the file under the window: Save anyway must put the
        // loaded subassembly back.
        std::fs::write(dir.join("Lane.json"), b"{}").unwrap();
        app.save_anyway();
        assert!(app.warnings.is_none());
        assert_eq!(std::fs::read(dir.join("Lane.json")).unwrap(), before, "Save anyway writes");
        assert!(app.status.as_ref().unwrap().text.contains("Saved"), "{:?}", app.status);
    }

    /// A second library file, so the open ask has somewhere to go.
    fn curb() -> Subassembly {
        let mut sub = lane();
        sub.name = "Curb".to_owned();
        sub
    }

    #[test]
    fn a_real_edit_is_unsaved_and_typing_the_saved_value_back_is_not() {
        let dir = TempDir::new("composer-dirty");
        library(&dir, "Lane.json", &lane());
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        assert!(!app.has_unsaved(), "a freshly opened file has no edits");
        edit_point(&mut app, "P1", |draft| draft.values[0] = "4".to_owned());
        assert!(app.has_unsaved(), "a changed rule is an unsaved edit");
        // The field shows the file's value again, so the values match it:
        // there is nothing to save (an undo in the text box lands here too).
        edit_point(&mut app, "P1", |draft| draft.values[0] = "Width".to_owned());
        assert!(!app.has_unsaved());
        // The same for a picked value: a mark changed and changed back.
        edit_point(&mut app, "P1", |draft| draft.mark = Mark::CutOnly);
        assert!(app.has_unsaved());
        edit_point(&mut app, "P1", |draft| draft.mark = Mark::Always);
        assert!(!app.has_unsaved());
        // A save makes the written values the clean state.
        edit_point(&mut app, "P1", |draft| draft.values[0] = "4".to_owned());
        assert!(app.request_save());
        assert!(!app.has_unsaved(), "a saved file is clean again");
    }

    /// Save and Ctrl+S act on edits: the Subassembly tab is clean when it is
    /// opened, after a refresh and when an edit is typed back, on after an
    /// edit, off again after the save.
    #[test]
    fn the_subassembly_tab_offers_save_only_with_edits() {
        let dir = TempDir::new("composer-save-dirty");
        library(&dir, "Lane.json", &lane());
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        assert!(!app.active_has_edits(), "nothing open");
        app.open_named("Lane");
        assert_eq!(app.tab, Tab::Subassembly);
        assert!(!app.active_has_edits(), "a freshly opened file is clean");
        app.refresh();
        assert!(!app.active_has_edits(), "a refresh alone is not an edit");
        edit_point(&mut app, "P1", |draft| draft.values[0] = "4".to_owned());
        assert!(app.active_has_edits());
        edit_point(&mut app, "P1", |draft| draft.values[0] = "Width".to_owned());
        assert!(!app.active_has_edits(), "typed back to the saved value");
        edit_point(&mut app, "P1", |draft| draft.values[0] = "4".to_owned());
        assert!(app.request_save_active());
        assert!(!app.active_has_edits(), "saved: clean again");
    }

    #[test]
    fn closing_a_clean_file_closes_without_asking() {
        let dir = TempDir::new("composer-close-clean");
        library(&dir, "Lane.json", &lane());
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        app.request_close();
        assert!(app.unsaved.is_none(), "a clean file has nothing to ask");
        assert!(app.close_now);
    }

    #[test]
    fn the_live_test_never_makes_the_file_unsaved_and_resets_on_open() {
        let dir = TempDir::new("composer-live-test");
        library(&dir, "Lane.json", &lane());
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        app.live.open();
        app.live.inputs.ground_level = 0.5;
        app.live.inputs.super_on = true;
        app.live.inputs.offsets.insert("Edge".to_owned(), 5.0);
        let section = app.live_result().expect("a file is open").expect("the lane places");
        assert!(section.placed.get("EOP_R").is_some());
        assert!(!app.has_unsaved(), "testing is not an edit");
        assert!(app.live_bounds().is_some());
        // Closing the test's window is not a close of the file: it ends the
        // test and asks nothing.
        app.live.close();
        assert!(!app.live.on && app.unsaved.is_none(), "closing the test window asks nothing");
        assert!(!app.has_unsaved(), "testing is still not an edit");
        // Another file opening drops the test's values.
        app.open_named("Lane");
        assert_eq!(app.live.inputs, live::LiveInputs::default());
    }

    #[test]
    fn closing_with_unsaved_edits_cancel_keeps_it_open() {
        let dir = TempDir::new("composer-close-cancel");
        library(&dir, "Lane.json", &lane());
        let before = std::fs::read(dir.join("Lane.json")).unwrap();
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        edit_point(&mut app, "P1", |draft| draft.values[0] = "4".to_owned());
        app.request_close();
        assert_eq!(app.unsaved, Some(AskNext::Close), "the close ask opened");
        assert!(!app.close_now, "the window waits for an answer");
        app.click_unsaved(UnsavedClick::Cancel);
        assert!(app.unsaved.is_none() && !app.close_now, "Cancel stays open");
        assert!(app.open.is_some() && app.has_unsaved(), "the edits are kept");
        assert_eq!(std::fs::read(dir.join("Lane.json")).unwrap(), before, "nothing is written");
    }

    #[test]
    fn closing_with_unsaved_edits_discard_closes_without_writing() {
        let dir = TempDir::new("composer-close-discard");
        library(&dir, "Lane.json", &lane());
        let before = std::fs::read(dir.join("Lane.json")).unwrap();
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        edit_point(&mut app, "P1", |draft| draft.values[0] = "4".to_owned());
        app.request_close();
        app.click_unsaved(UnsavedClick::Discard);
        assert!(app.unsaved.is_none() && app.close_now, "Discard closes");
        assert_eq!(std::fs::read(dir.join("Lane.json")).unwrap(), before, "Discard writes nothing");
    }

    #[test]
    fn closing_with_unsaved_edits_save_writes_then_closes() {
        let dir = TempDir::new("composer-close-save");
        library(&dir, "Lane.json", &lane());
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        edit_point(&mut app, "P1", |draft| draft.values[0] = "4".to_owned());
        app.request_close();
        app.click_unsaved(UnsavedClick::Save);
        assert!(app.unsaved.is_none() && app.close_now, "a written file closes");
        let saved = Subassembly::load(&dir.join("Lane.json")).unwrap();
        assert_eq!(
            saved.points[0].rule,
            RuleTemplate::WidthSlope { width: number(4.0), slope: number(-2.0) }
        );
    }

    #[test]
    fn a_blocked_save_in_the_close_ask_keeps_the_window_open_and_says_why() {
        let dir = TempDir::new("composer-close-blocked");
        library(&dir, "Lane.json", &lane());
        let before = std::fs::read(dir.join("Lane.json")).unwrap();
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        // A valid edit makes the file dirty; a value that does not read
        // then leaves the point at its last rule and blocks Save.
        edit_point(&mut app, "P1", |draft| draft.values[0] = "4".to_owned());
        edit_point(&mut app, "P1", |draft| draft.values[0] = "1+".to_owned());
        assert!(app.has_unsaved());
        app.request_close();
        app.click_unsaved(UnsavedClick::Save);
        assert!(app.unsaved.is_none(), "the ask is answered");
        assert!(app.after_save.is_none(), "there is no save to wait for");
        assert!(!app.close_now, "a blocked Save keeps the window open");
        assert!(app.warnings.is_none(), "the warning ask does not open");
        let status = app.status.as_ref().expect("the block is reported");
        assert!(status.error && status.text.contains("Width"), "{status:?}");
        assert_eq!(std::fs::read(dir.join("Lane.json")).unwrap(), before, "nothing is written");
    }

    #[test]
    fn a_close_save_goes_through_the_code_warning_ask() {
        let dir = TempDir::new("composer-close-warn");
        let mut sub = lane();
        sub.points[0].codes = Vec::new();
        library(&dir, "Lane.json", &sub);
        let before = std::fs::read(dir.join("Lane.json")).unwrap();
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        edit_point(&mut app, "P1", |draft| draft.values[0] = "4".to_owned());
        app.request_close();
        app.click_unsaved(UnsavedClick::Save);
        assert!(app.warnings.is_some(), "the code warnings ask first");
        assert_eq!(app.after_save, Some(AskNext::Close), "the close waits for the save");
        assert!(!app.close_now);
        assert_eq!(std::fs::read(dir.join("Lane.json")).unwrap(), before, "nothing written yet");
        // Cancelling here cancels the close too: the window stays with its
        // edits, and the next Close asks again.
        app.cancel_warnings();
        assert!(app.after_save.is_none() && !app.close_now);
        assert!(app.has_unsaved());
        app.request_close();
        assert_eq!(app.unsaved, Some(AskNext::Close));
        app.click_unsaved(UnsavedClick::Save);
        // Save anyway writes, then the waiting close goes on.
        app.save_anyway();
        assert!(app.warnings.is_none() && app.close_now);
        let saved = Subassembly::load(&dir.join("Lane.json")).unwrap();
        assert_eq!(
            saved.points[0].rule,
            RuleTemplate::WidthSlope { width: number(4.0), slope: number(-2.0) }
        );
    }

    #[test]
    fn picking_another_file_with_unsaved_edits_asks_first() {
        let dir = TempDir::new("composer-open-ask");
        library(&dir, "Lane.json", &lane());
        library(&dir, "Curb.json", &curb());
        let lane_file = dir.join("Lane.json");
        let curb_file = dir.join("Curb.json");
        let before = std::fs::read(&lane_file).unwrap();
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        edit_point(&mut app, "P1", |draft| draft.values[0] = "4".to_owned());
        // Cancel: the pick is dropped and Lane keeps its edits.
        app.request_open(curb_file.clone());
        assert_eq!(app.unsaved, Some(AskNext::Open(curb_file.clone())));
        app.click_unsaved(UnsavedClick::Cancel);
        assert!(app.unsaved.is_none() && app.open.as_ref().unwrap().file == lane_file);
        assert!(app.has_unsaved());
        // Discard: Curb opens and Lane's file is untouched.
        app.request_open(curb_file.clone());
        app.click_unsaved(UnsavedClick::Discard);
        assert_eq!(app.open.as_ref().unwrap().file, curb_file);
        assert_eq!(std::fs::read(&lane_file).unwrap(), before, "Discard writes nothing");
        // Save: Lane is written, then Curb opens.
        app.open_file(&lane_file);
        edit_point(&mut app, "P1", |draft| draft.values[0] = "4".to_owned());
        app.request_open(curb_file.clone());
        app.click_unsaved(UnsavedClick::Save);
        assert_eq!(app.open.as_ref().unwrap().file, curb_file);
        let saved = Subassembly::load(&lane_file).unwrap();
        assert_eq!(
            saved.points[0].rule,
            RuleTemplate::WidthSlope { width: number(4.0), slope: number(-2.0) }
        );
    }

    #[test]
    fn a_refused_file_opens_with_its_reason() {
        let dir = TempDir::new("composer-bad");
        std::fs::create_dir_all(dir.path()).unwrap();
        std::fs::write(dir.join("Broken.json"), b"{ not json").unwrap();
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Broken");
        assert!(app.open.is_none());
        let error = app.open_error.as_ref().expect("the reason is kept");
        assert!(error.contains("Broken.json"), "{error}");
        assert!(app.status.as_ref().unwrap().error);
    }

    #[test]
    fn a_click_picks_the_nearest_point_then_a_link_then_nothing() {
        let dir = TempDir::new("composer-click");
        library(&dir, "Lane.json", &lane());
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        app.fit(rect);
        let (p1, origin) = {
            let bones = app.open.as_ref().unwrap().bones.as_ref().unwrap();
            (bones.get("P1").unwrap(), bones.get("Origin").unwrap())
        };
        let at = app.camera.world_to_screen(Point::new(p1.1, p1.0), rect);
        app.click(at + egui::vec2(2.0, 2.0), rect);
        assert_eq!(app.selected, Selection::Point("P1".to_owned()));
        // The middle of the Origin–P1 link, well clear of both ends: the
        // first link in the file.
        let a = app.camera.world_to_screen(Point::new(origin.1, origin.0), rect);
        let middle = a + (at - a) * 0.5;
        app.click(middle + egui::vec2(4.0, 0.0), rect);
        assert_eq!(app.selected, Selection::Link(1));
        // Empty space clears the selection. The origin's cross has no point
        // on it here: a click selects the origin itself, where Properties
        // offers a point (composer_points.rs).
        app.click(rect.left_top() + egui::vec2(3.0, 3.0), rect);
        assert_eq!(app.selected, Selection::None);
        app.click(a, rect);
        assert_eq!(app.selected, Selection::Origin);
    }

    #[test]
    fn the_table_reads_each_rule_and_mark() {
        assert_eq!(rule_summary(&RuleTemplate::WidthSlope { width: number(3.5), slope: number(-2.0) }), "Width 3.5, -2%");
        assert_eq!(rule_summary(&RuleTemplate::Depth { depth: number(0.07) }), "Depth 0.07");
        assert_eq!(
            rule_summary(&RuleTemplate::WidthSlope { width: ParamValue::Name("-AX".to_owned()), slope: number(2.0) }),
            "Width -AX, 2%"
        );
        assert_eq!(
            rule_summary(&RuleTemplate::SlopeToSurface { cut: number(50.0), fill: number(33.0) }),
            "Daylight to surface, cut 50%, fill 33%"
        );
        assert_eq!(rule_summary(&RuleTemplate::DeltaXOnSurface { dx: number(4.0) }), "ΔX 4 on the surface");
        assert_eq!(mark_name(Mark::Always), "Always");
        assert_eq!(mark_name(Mark::CutOnly), "Cut only");
        assert_eq!(mark_name(Mark::FillOnly), "Fill only");
    }

    #[test]
    fn editing_a_rule_redraws_the_bones_and_the_saved_file_reopens_with_it() {
        let dir = TempDir::new("composer-edit-rule");
        library(&dir, "Lane.json", &lane());
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        edit_point(&mut app, "P1", |draft| {
            draft.values[0] = "4.25".to_owned();
            draft.values[1] = "-3".to_owned();
        });
        // The view follows the typed value at once.
        let (x, y) = placed(&app, "P1");
        assert!((x - 4.25).abs() < 1e-9 && (y + 0.1275).abs() < 1e-9, "({x}, {y})");
        assert!(app.edit_problem().is_none());
        app.request_save();
        assert!(!app.status.as_ref().unwrap().error, "{:?}", app.status);
        let saved = Subassembly::load(&dir.join("Lane.json")).unwrap();
        assert_eq!(
            saved.points[0].rule,
            RuleTemplate::WidthSlope { width: ParamValue::Number(4.25), slope: ParamValue::Number(-3.0) }
        );
        // Open it again, as a second run of the window would: the form shows
        // the saved value.
        app.open_named("Lane");
        app.selected = Selection::Point("P1".to_owned());
        app.sync_edit();
        let draft = draft_point(&app);
        assert_eq!((draft.values[0].as_str(), draft.values[1].as_str()), ("4.25", "-3"));
    }

    #[test]
    fn an_invalid_rule_value_is_shown_by_its_field_and_blocks_save() {
        let dir = TempDir::new("composer-edit-bad");
        library(&dir, "Lane.json", &lane());
        let before = std::fs::read(dir.join("Lane.json")).unwrap();
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        edit_point(&mut app, "P1", |draft| draft.values[0] = "1+".to_owned());
        let problem = app.edit_problem().expect("the width does not read");
        assert!(problem.starts_with("Width:"), "{problem}");
        assert!(problem.contains("ends early"), "{problem}");
        app.request_save();
        assert!(app.status.as_ref().unwrap().error, "{:?}", app.status);
        assert!(app.warnings.is_none(), "the warning ask does not open");
        assert_eq!(std::fs::read(dir.join("Lane.json")).unwrap(), before, "nothing is written while blocked");
        // The point keeps its last rule and the view stays put.
        let (x, y) = placed(&app, "P1");
        assert!((x - 3.5).abs() < 1e-9 && (y + 0.07).abs() < 1e-9, "({x}, {y})");
        // Fixing the field unblocks Save.
        edit_point(&mut app, "P1", |draft| draft.values[0] = "4".to_owned());
        assert!(app.edit_problem().is_none());
        let (x, _) = placed(&app, "P1");
        assert!((x - 4.0).abs() < 1e-9, "{x}");
    }

    #[test]
    fn a_rule_value_may_name_only_a_parameter_the_file_declares() {
        let dir = TempDir::new("composer-edit-name");
        library(&dir, "Lane.json", &lane());
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        edit_point(&mut app, "P1", |draft| draft.values[0] = "Breadth".to_owned());
        let problem = app.edit_problem().expect("Breadth is not a declared name");
        assert!(problem.contains("not a Subassembly Parameter"), "{problem}");
        // The file's own named number, signed as a PKT needs it, reads.
        edit_point(&mut app, "P1", |draft| draft.values[0] = "-Width".to_owned());
        assert!(app.edit_problem().is_none());
        let (x, _) = placed(&app, "P1");
        assert!((x + 3.5).abs() < 1e-9, "{x}");
    }

    #[test]
    fn a_rule_the_engine_refuses_keeps_the_point_and_blocks_save() {
        let dir = TempDir::new("composer-edit-zero");
        library(&dir, "Lane.json", &lane());
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        edit_point(&mut app, "P1", |draft| {
            draft.kind = RuleKind::Depth;
            draft.values = vec!["0".to_owned()];
        });
        let problem = app.edit_problem().expect("a depth of 0 is refused");
        assert!(problem.contains("depth of 0"), "{problem}");
        // The width rule and the drawn place are kept.
        let (x, y) = placed(&app, "P1");
        assert!((x - 3.5).abs() < 1e-9 && (y + 0.07).abs() < 1e-9, "({x}, {y})");
        let rule = &app.open.as_ref().unwrap().sub.points[0].rule;
        assert!(matches!(rule, RuleTemplate::WidthSlope { .. }), "{rule:?}");
    }

    /// A curb like the one in the user's finding: P9 from P6 by a ΔX and a
    /// ΔY, and a point whose rule follows two Subassembly Parameters.
    fn rule_curb() -> Subassembly {
        let delta = |dx: f64, dy: f64| RuleTemplate::DeltaXY { dx: number(dx), dy: number(dy) };
        let mut sub = lane();
        sub.name = "Curb".to_owned();
        sub.parameters = vec![
            Parameter::new("WIDTH".to_owned(), ParameterValue::Number(1.63)),
            Parameter::new("XSLOPE".to_owned(), ParameterValue::Number(1.0)),
        ];
        sub.points = vec![
            point("P5", None, None, delta(0.0, -0.2)),
            point("P6", None, Some("P5"), delta(0.4, 0.0)),
            point("P9", None, Some("P6"), delta(0.265, -0.071)),
            point(
                "P3",
                None,
                None,
                RuleTemplate::DeltaXSlope { dx: ParamValue::Name("WIDTH".to_owned()), slope: ParamValue::Name("XSLOPE".to_owned()) },
            ),
        ];
        sub.links = vec![link("P5", "P6", None), link("P6", "P9", None)];
        sub
    }

    fn curb_app(dir: &TempDir) -> ComposerApp {
        library(dir, "Curb.json", &rule_curb());
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Curb");
        app
    }

    /// One frame's change in the Properties window's point fields, put on
    /// the file as the panel does (`typing` is what the frame typed or
    /// picked in the draft).
    fn commit(app: &mut ComposerApp, name: &str, edit: PointEdit, typing: impl FnOnce(&mut PointDraft)) {
        app.selected = Selection::Point(name.to_owned());
        app.sync_edit();
        let Some(Draft::Point(mut draft)) = app.edit.take() else { panic!("no point draft for {name}") };
        typing(&mut draft);
        if let Some(index) = edit.value {
            draft.touched[index] = true;
            draft.rule_dirty = true;
        }
        app.commit_point_edit(&mut draft, edit);
        app.edit = Some(Draft::Point(draft));
    }

    fn type_value(app: &mut ComposerApp, name: &str, index: usize, text: &str) {
        commit(app, name, PointEdit { value: Some(index), ..Default::default() }, |draft| draft.values[index] = text.to_owned());
    }

    fn switch_kind(app: &mut ComposerApp, name: &str, kind: RuleKind) {
        commit(app, name, PointEdit { kind: Some(kind), ..Default::default() }, |_| {});
    }

    fn rule_of<'a>(app: &'a ComposerApp, name: &str) -> &'a RuleTemplate {
        &app.open.as_ref().unwrap().sub.points.iter().find(|point| point.name == name).unwrap().rule
    }

    #[test]
    fn a_delta_rule_is_typed_into_and_each_field_is_one_undo_step() {
        let dir = TempDir::new("composer-rule-delta");
        let mut app = curb_app(&dir);
        app.selected = Selection::Point("P9".to_owned());
        app.sync_edit();
        assert_eq!(draft_point(&app).kind, RuleKind::DeltaXY);
        assert_eq!(draft_point(&app).values, ["0.265", "-0.071"]);
        assert!(!app.subassembly_can_undo());
        // Typing in ΔX moves the point at once; typing on is the same step.
        type_value(&mut app, "P9", 0, "0.3");
        type_value(&mut app, "P9", 0, "0.35");
        let (x, y) = placed(&app, "P9");
        assert!((x - 0.75).abs() < 1e-9 && (y + 0.271).abs() < 1e-9, "({x}, {y})");
        // Another field is another step.
        type_value(&mut app, "P9", 1, "-0.1");
        assert_eq!(rule_of(&app, "P9"), &RuleTemplate::DeltaXY { dx: number(0.35), dy: number(-0.1) });
        app.subassembly_undo();
        assert_eq!(rule_of(&app, "P9"), &RuleTemplate::DeltaXY { dx: number(0.35), dy: number(-0.071) });
        app.subassembly_undo();
        assert_eq!(rule_of(&app, "P9"), &RuleTemplate::DeltaXY { dx: number(0.265), dy: number(-0.071) });
        assert!(!app.subassembly_can_undo());
        assert!(!app.has_unsaved(), "undone back to the file");
        // The fields show the file's values again.
        app.sync_edit();
        assert_eq!(draft_point(&app).values, ["0.265", "-0.071"]);
        app.subassembly_redo();
        assert_eq!(rule_of(&app, "P9"), &RuleTemplate::DeltaXY { dx: number(0.35), dy: number(-0.071) });
    }

    #[test]
    fn typing_one_value_keeps_the_other_ones_exact_value() {
        let dir = TempDir::new("composer-rule-exact");
        let mut app = curb_app(&dir);
        switch_kind(&mut app, "P9", RuleKind::WidthSlope);
        // The slope shows rounded (-26.792) and is not typed into.
        assert_eq!(draft_point(&app).values, ["0.265", "-26.792"]);
        type_value(&mut app, "P9", 0, "0.53");
        let (x, y) = placed(&app, "P9");
        assert!((x - 0.93).abs() < 1e-9 && (y + 0.2 + 0.142).abs() < 1e-8, "({x}, {y})");
    }

    #[test]
    fn every_rule_type_is_offered_and_a_switch_keeps_the_point_in_place() {
        let dir = TempDir::new("composer-rule-switch");
        let mut app = curb_app(&dir);
        let at = placed(&app, "P9");
        for kind in [
            RuleKind::WidthSlope,
            RuleKind::DeltaXSlope,
            RuleKind::DeltaYSlope,
            RuleKind::DeltaXAngle,
            RuleKind::DeltaYAngle,
            RuleKind::DistanceAngle,
            RuleKind::DeltaXY,
        ] {
            switch_kind(&mut app, "P9", kind);
            assert_eq!(rule_of(&app, "P9").kind(), kind);
            let draft = draft_point(&app);
            assert_eq!((draft.kind, draft.values.len()), (kind, kind.fields().len()));
            assert_eq!(draft.rule_note, None, "{kind:?}");
            let now = placed(&app, "P9");
            assert!((now.0 - at.0).abs() < 1e-8 && (now.1 - at.1).abs() < 1e-8, "{kind:?}: {now:?}");
            assert!(app.edit_problem().is_none());
        }
        // Back as deltas, with the numbers it had.
        assert_eq!(rule_of(&app, "P9"), &RuleTemplate::DeltaXY { dx: number(0.265), dy: number(-0.071) });
        // Each switch is an Undo step of its own.
        app.subassembly_undo();
        assert_eq!(rule_of(&app, "P9").kind(), RuleKind::DistanceAngle);
        // The saved file reopens with the switched rule.
        switch_kind(&mut app, "P9", RuleKind::WidthSlope);
        app.request_save();
        // The curb's points have no codes: Save asks, and writes anyway.
        if app.warnings.is_some() {
            app.save_anyway();
        }
        assert!(!app.has_unsaved(), "{:?}", app.status);
        let saved = Subassembly::load(&dir.join("Curb.json")).unwrap();
        assert_eq!(saved.points[2].rule.kind(), RuleKind::WidthSlope);
    }

    #[test]
    fn a_switch_that_cannot_hold_the_place_goes_through_and_says_how_far_the_point_moved() {
        let dir = TempDir::new("composer-rule-moved");
        let mut app = curb_app(&dir);
        // A depth has no ΔX: the drop stays, the point moves under its start.
        switch_kind(&mut app, "P9", RuleKind::Depth);
        assert_eq!(rule_of(&app, "P9"), &RuleTemplate::Depth { depth: number(0.071) });
        let (x, y) = placed(&app, "P9");
        assert!((x - 0.4).abs() < 1e-9 && (y + 0.271).abs() < 1e-9, "({x}, {y})");
        let note = draft_point(&app).rule_note.clone().expect("the move is said");
        assert!(note.contains("moved 0.265 m"), "{note}");
        assert!(app.edit_problem().is_none(), "a note does not block Save");
        // The next edit clears the note.
        type_value(&mut app, "P9", 0, "0.1");
        assert_eq!(draft_point(&app).rule_note, None);
        // A ground rule: the point leaves the bones view, and comes back.
        switch_kind(&mut app, "P9", RuleKind::SideSlope);
        assert_eq!(draft_point(&app).values.len(), 6);
        assert!(draft_point(&app).rule_note.as_ref().unwrap().contains("ground"));
        assert!(app.open.as_ref().unwrap().bones.as_ref().unwrap().get("P9").is_none());
        switch_kind(&mut app, "P9", RuleKind::DeltaXY);
        assert_eq!(rule_of(&app, "P9"), &RuleTemplate::DeltaXY { dx: number(1.0), dy: number(0.0) });
    }

    #[test]
    fn a_switch_turns_parameter_values_into_numbers_and_says_so() {
        let dir = TempDir::new("composer-rule-unbind");
        let mut app = curb_app(&dir);
        switch_kind(&mut app, "P3", RuleKind::DeltaXY);
        assert_eq!(draft_point(&app).values, ["1.63", "0.016"]);
        let note = draft_point(&app).rule_note.clone().expect("the unbinding is said");
        assert!(note.contains("WIDTH, XSLOPE no longer drive this point"), "{note}");
        let (x, y) = placed(&app, "P3");
        assert!((x - 1.63).abs() < 1e-9 && (y - 0.0163).abs() < 1e-9, "({x}, {y})");
    }

    #[test]
    fn a_bound_value_is_unbound_by_a_number_and_rebound_by_a_name() {
        let dir = TempDir::new("composer-rule-bound");
        let mut app = curb_app(&dir);
        app.selected = Selection::Point("P3".to_owned());
        app.sync_edit();
        assert_eq!(draft_point(&app).values, ["WIDTH", "XSLOPE"]);
        let parameters = app.open.as_ref().unwrap().sub.parameter_values(&[]).unwrap();
        let hint = bound_hint("WIDTH", &parameters).expect("a bound value has its hint");
        assert!(hint.contains("Follows WIDTH (now 1.63)") && hint.contains("unbind"), "{hint}");
        assert!(bound_hint("-WIDTH", &parameters).unwrap().contains("now -1.63"));
        assert_eq!(bound_hint("2", &parameters), None);
        // A number unbinds.
        type_value(&mut app, "P3", 0, "2");
        assert_eq!(
            rule_of(&app, "P3"),
            &RuleTemplate::DeltaXSlope { dx: number(2.0), slope: ParamValue::Name("XSLOPE".to_owned()) }
        );
        // A name rebinds, to another parameter too.
        type_value(&mut app, "P3", 0, "XSLOPE");
        assert_eq!(placed(&app, "P3").0, 1.0);
        // A name the piece does not declare is refused and blocks Save.
        type_value(&mut app, "P3", 0, "NOPE");
        let problem = app.edit_problem().expect("an unknown name is refused");
        assert!(problem.starts_with("ΔX:") && problem.contains("'NOPE' is not a Subassembly Parameter"), "{problem}");
        assert_eq!(placed(&app, "P3").0, 1.0, "the point keeps its last rule");
        type_value(&mut app, "P3", 0, "WIDTH");
        assert!(app.edit_problem().is_none());
        assert!(!app.has_unsaved(), "bound again as the file has it");
    }

    #[test]
    fn a_new_from_keeps_the_point_in_place_unless_keep_position_is_unticked() {
        let dir = TempDir::new("composer-rule-from");
        let mut app = curb_app(&dir);
        assert!(app.keep_position, "Keep position starts ticked");
        let at = placed(&app, "P9");
        let from = PointEdit { from: true, ..Default::default() };
        commit(&mut app, "P9", from.clone(), |draft| draft.from = ORIGIN.to_owned());
        let sub = &app.open.as_ref().unwrap().sub;
        assert_eq!(sub.points[2].from, None);
        assert_eq!(sub.points[2].rule, RuleTemplate::DeltaXY { dx: number(0.665), dy: number(-0.271) });
        assert_eq!(placed(&app, "P9"), at);
        assert_eq!(draft_point(&app).values, ["0.665", "-0.271"]);
        // One Undo step brings the start and the numbers back together.
        app.subassembly_undo();
        let sub = &app.open.as_ref().unwrap().sub;
        assert_eq!(sub.points[2].from.as_deref(), Some("P6"));
        assert_eq!(sub.points[2].rule, RuleTemplate::DeltaXY { dx: number(0.265), dy: number(-0.071) });
        // Unticked: the rule keeps its numbers and the point goes with its start.
        app.keep_position = false;
        commit(&mut app, "P9", from, |draft| draft.from = "P5".to_owned());
        let sub = &app.open.as_ref().unwrap().sub;
        assert_eq!(sub.points[2].from.as_deref(), Some("P5"));
        assert_eq!(sub.points[2].rule, RuleTemplate::DeltaXY { dx: number(0.265), dy: number(-0.071) });
        let (x, y) = placed(&app, "P9");
        assert!((x - 0.265).abs() < 1e-9 && (y + 0.271).abs() < 1e-9, "({x}, {y})");
    }

    #[test]
    fn an_intersection_point_edits_its_lines_and_a_point_keeps_two_codes() {
        let dir = TempDir::new("composer-intersection-lines");
        let mut app = curb_app(&dir);
        let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6;
        let at = placed(&app, "P9");
        switch_kind(&mut app, "P9", RuleKind::Intersection);
        assert!(near(placed(&app, "P9"), at), "the switch keeps the point");
        assert_eq!(draft_point(&app).values.len(), 2, "two slopes");
        let RuleTemplate::Intersection { a, .. } = rule_of(&app, "P9").clone() else { panic!("{:?}", rule_of(&app, "P9")) };
        assert_eq!(a.points(), ["P6"], "line 1 goes through its start");
        // Line 2 through the origin and P5 (plumb at x 0): one slope left.
        let lines = RuleTemplate::Intersection { a: a.clone(), b: IntersectLine::Points { from: ORIGIN.into(), to: "P5".into() } };
        commit(&mut app, "P9", PointEdit { lines: Some(lines.clone()), ..Default::default() }, |_| {});
        assert_eq!(rule_of(&app, "P9"), &lines);
        assert_eq!(draft_point(&app).values.len(), 1);
        assert_eq!(intersection_labels(&lines), ["Line 1 slope %"]);
        // Its slope is typed like any rule value: level from P6 meets x 0 at P5.
        type_value(&mut app, "P9", 0, "0");
        assert!(near(placed(&app, "P9"), (0.0, -0.2)), "{:?}", placed(&app, "P9"));
        // The Properties window draws the lines.
        let ctx = egui::Context::default();
        app.view_rect = Some(egui::Rect::from_min_size(egui::pos2(260.0, 40.0), egui::vec2(700.0, 480.0)));
        properties_frame(&mut app, &ctx);
        assert!(properties_shown(&ctx));
        // Parallel lines: not placed, and the bones say why.
        let parallel = RuleTemplate::Intersection {
            a: IntersectLine::Slope { point: "P6".into(), slope: number(0.0) },
            b: IntersectLine::Slope { point: "P5".into(), slope: number(0.0) },
        };
        commit(&mut app, "P9", PointEdit { lines: Some(parallel), ..Default::default() }, |_| {});
        let bones = app.open.as_ref().unwrap().bones.as_ref().unwrap();
        assert!(bones.get("P9").is_none());
        assert!(bones.missed.iter().any(|(name, why)| name == "P9" && why.contains("parallel")), "{:?}", bones.missed);
        properties_frame(&mut app, &ctx);
        // Two codes on one point: kept in order, written as a list.
        commit(&mut app, "P6", PointEdit::default(), |draft| draft.codes = vec!["ETW".to_owned(), "EOP".to_owned()]);
        assert_eq!(app.open.as_ref().unwrap().sub.points[1].codes, ["ETW", "EOP"]);
        assert_eq!(codes_text(&app.open.as_ref().unwrap().sub.points[1].codes), "ETW, EOP");
        properties_frame(&mut app, &ctx);
        let text = serde_json::to_string(&app.open.as_ref().unwrap().sub).unwrap();
        assert!(text.contains(r#""code":["ETW","EOP"]"#), "{text}");
        let saved: Subassembly = serde_json::from_str(&text).unwrap();
        assert_eq!(saved.points[1].codes, ["ETW", "EOP"]);
        assert_eq!(saved.points[2].rule.kind(), RuleKind::Intersection);
    }

    #[test]
    fn the_properties_window_draws_every_rule_type_and_a_rule_cell_click_focuses_its_first_field() {
        let dir = TempDir::new("composer-rule-frames");
        let mut app = curb_app(&dir);
        app.view_rect = Some(egui::Rect::from_min_size(egui::pos2(260.0, 40.0), egui::vec2(700.0, 480.0)));
        let ctx = egui::Context::default();
        for kind in RuleKind::ALL {
            switch_kind(&mut app, "P9", kind);
            properties_frame(&mut app, &ctx);
            assert!(properties_shown(&ctx), "{kind:?}");
            assert_eq!(draft_point(&app).kind, kind);
        }
        // The frames changed nothing on their own.
        assert_eq!(rule_of(&app, "P9").kind(), RuleKind::Intersection);
        // The Points table's Rule cell sets the flag; the window takes it
        // and puts the keyboard in the first rule field.
        app.selected = Selection::Point("P3".to_owned());
        app.focus_rule = true;
        assert!(ctx.memory(|memory| memory.focused()).is_none());
        properties_frame(&mut app, &ctx);
        assert!(!app.focus_rule, "the click is used once");
        assert!(ctx.memory(|memory| memory.focused()).is_some(), "a rule field has the keyboard");
    }

    /// Change a point's draft as the Properties window's fields do and
    /// commit it, as one Undo step unless `typing` goes on in the same field.
    fn commit_draft(app: &mut ComposerApp, name: &str, typing: Option<usize>, change: impl FnOnce(&mut PointDraft)) {
        app.selected = Selection::Point(name.to_owned());
        app.sync_edit();
        let Some(Draft::Point(mut draft)) = app.edit.take() else { panic!("no point draft for {name}") };
        change(&mut draft);
        app.commit_point_edit(&mut draft, PointEdit { value: typing, ..Default::default() });
        app.edit = Some(Draft::Point(draft));
    }

    #[test]
    fn a_condition_and_the_flags_are_edited_checked_undone_and_saved() {
        let dir = TempDir::new("composer-condition-edit");
        library(&dir, "Lane.json", &lane());
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        let depth = |app: &ComposerApp| app.draw.history_depth().0;
        let start = depth(&app);

        // A condition that reads the point itself breaks the order rule: it
        // is refused with the reason, kept in the draft, and blocks Save.
        commit_draft(&mut app, "P2", Some(logic::TEXT_FIELD), |draft| {
            draft.condition.text = "P2.Y > 0".to_owned();
            draft.condition.dirty = true;
        });
        let problem = app.edit_problem().expect("a refused condition blocks Save");
        assert!(problem.starts_with("Placed only when") && problem.contains("only earlier points"), "{problem}");
        assert_eq!((doc_sub(&app).condition_of("P2"), depth(&app)), (None, start));

        // Typed on in the text field: one Undo step for the whole typing.
        commit_draft(&mut app, "P2", Some(logic::TEXT_FIELD), |draft| {
            draft.condition.text = "side = l".to_owned();
            draft.condition.dirty = true;
        });
        commit_draft(&mut app, "P2", Some(logic::TEXT_FIELD), |draft| {
            draft.condition.text = "side = left".to_owned();
            draft.condition.dirty = true;
        });
        assert!(app.edit_problem().is_none());
        assert_eq!(doc_sub(&app).condition_of("P2").as_deref(), Some("side = left"));
        assert_eq!(depth(&app), start + 1, "typing on stays one step");
        // The piece is drawn on the right, so P2 is left out now.
        let preview = logic::logic_preview(doc_sub(&app), &app.codes, &app.live.inputs, app.live.preview_as).unwrap();
        assert!(preview.unplaced.contains("P2") && preview.answers.get("P2") == Some(&Ok(false)), "{preview:?}");
        app.live.preview_as.side = Some(Side::Left);
        let preview = logic::logic_preview(doc_sub(&app), &app.codes, &app.live.inputs, app.live.preview_as).unwrap();
        assert!(preview.unplaced.is_empty(), "previewed on the left, P2 is placed");

        // The ticks: a step of their own.
        commit_draft(&mut app, "P1", None, |draft| {
            draft.superelevation = true;
            draft.shoulder = true;
        });
        assert_eq!(depth(&app), start + 2);
        assert!(doc_sub(&app).points[0].superelevation && doc_sub(&app).points[0].shoulder);

        // The window draws the rows, the text, the answer and the ticks.
        app.view_rect = Some(egui::Rect::from_min_size(egui::pos2(260.0, 40.0), egui::vec2(700.0, 480.0)));
        let ctx = egui::Context::default();
        app.selected = Selection::Point("P2".to_owned());
        properties_frame(&mut app, &ctx);
        assert!(properties_shown(&ctx));
        assert_eq!(doc_sub(&app).condition_of("P2").as_deref(), Some("side = left"), "drawing changed nothing");

        app.draw_history(true);
        assert!(!doc_sub(&app).points[0].superelevation);
        app.draw_history(true);
        assert_eq!(doc_sub(&app).condition_of("P2"), None);
        app.draw_history(false);
        app.draw_history(false);
        app.request_save();
        let saved = Subassembly::load(&dir.join("Lane.json")).unwrap();
        assert_eq!(saved.condition_of("P2").as_deref(), Some("side = left"));
        assert!(saved.points[0].superelevation && saved.points[0].shoulder);
        assert_eq!(saved.version, civil_engine::subassembly::LOGIC_VERSION);

        // Back to always: the file returns to its old version.
        commit_draft(&mut app, "P2", None, |draft| {
            draft.condition.text.clear();
            draft.condition.dirty = true;
        });
        app.request_save();
        let saved = Subassembly::load(&dir.join("Lane.json")).unwrap();
        assert_eq!((saved.condition_of("P2"), saved.version), (None, civil_engine::subassembly::VERSION));
    }

    fn doc_sub(app: &ComposerApp) -> &Subassembly {
        &app.open.as_ref().expect("a file is open").sub
    }

    #[test]
    fn editing_a_point_keeps_every_field_the_form_does_not_edit() {
        let dir = TempDir::new("composer-edit-keep");
        let mut sub = lane();
        sub.points[0].reverse = true;
        sub.points[0].superelevation = true;
        sub.points[0].shoulder = true;
        sub.points[0].line_by_name = true;
        library(&dir, "Lane.json", &sub);
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        edit_point(&mut app, "P1", |draft| draft.values[0] = "4.0".to_owned());
        app.request_save();
        let saved = Subassembly::load(&dir.join("Lane.json")).unwrap();
        let point = &saved.points[0];
        // The form edits these fields on the point in place; anything it
        // does not know (a target, a PKT file's extra field) is untouched.
        assert!(point.reverse && point.superelevation && point.shoulder && point.line_by_name);
        assert_eq!(point.code(), Some("EOP"));
        assert_eq!(
            point.rule,
            RuleTemplate::WidthSlope { width: ParamValue::Number(4.0), slope: ParamValue::Number(-2.0) }
        );
    }

    #[test]
    fn editing_another_field_keeps_the_rules_exact_value() {
        let dir = TempDir::new("composer-edit-round");
        let mut sub = lane();
        sub.points[0].rule =
            RuleTemplate::WidthSlope { width: ParamValue::Number(0.1275), slope: ParamValue::Number(-2.0) };
        library(&dir, "Lane.json", &sub);
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        app.selected = Selection::Point("P1".to_owned());
        app.sync_edit();
        // The field shows the value rounded to three decimals...
        assert_eq!(draft_point(&app).values[0], "0.128");
        // ...but a change to the mark does not put that rounding back into
        // the file's rule.
        edit_point(&mut app, "P1", |draft| draft.mark = Mark::CutOnly);
        app.request_save();
        let saved = Subassembly::load(&dir.join("Lane.json")).unwrap();
        assert_eq!(
            saved.points[0].rule,
            RuleTemplate::WidthSlope { width: ParamValue::Number(0.1275), slope: ParamValue::Number(-2.0) }
        );
        assert_eq!(saved.points[0].mark, Mark::CutOnly);
    }

    #[test]
    fn a_points_code_and_mark_are_edited_and_saved() {
        let dir = TempDir::new("composer-edit-code");
        library(&dir, "Lane.json", &lane());
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        edit_point(&mut app, "P1", |draft| {
            draft.codes = vec!["LOG_TOP".to_owned()];
            draft.mark = Mark::CutOnly;
        });
        assert!(app.edit_problem().is_none());
        app.request_save();
        assert!(app.warnings.is_none(), "LOG_TOP is in the library");
        let saved = Subassembly::load(&dir.join("Lane.json")).unwrap();
        assert_eq!(saved.points[0].code(), Some("LOG_TOP"));
        assert_eq!(saved.points[0].mark, Mark::CutOnly);
    }

    #[test]
    fn a_points_start_is_the_origin_or_a_point_before_it() {
        let dir = TempDir::new("composer-edit-from");
        library(&dir, "Lane.json", &lane());
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        {
            let doc = app.open.as_ref().unwrap();
            assert_eq!(start_options(doc, "P1"), ["Origin"]);
            assert_eq!(start_options(doc, "P2"), ["Origin", "P1"]);
        }
        // Starting from the origin moves the point; its rule is unchanged.
        edit_point(&mut app, "P2", |draft| draft.from = "Origin".to_owned());
        let (x, y) = placed(&app, "P2");
        assert!(x.abs() < 1e-9 && (y + 0.07).abs() < 1e-9, "({x}, {y})");
        app.request_save();
        let saved = Subassembly::load(&dir.join("Lane.json")).unwrap();
        assert_eq!(saved.points[1].from, None, "the origin is stored as no From");
    }

    #[test]
    fn a_links_code_is_edited_and_saved() {
        let dir = TempDir::new("composer-edit-link");
        library(&dir, "Lane.json", &lane());
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        app.selected = Selection::Link(1);
        app.sync_edit();
        let Some(Draft::Link(mut draft)) = app.edit.take() else { panic!("no link draft") };
        draft.codes = vec!["DATUM".to_owned()];
        let doc = app.open.as_mut().unwrap();
        apply_link_draft(&draft, doc);
        app.edit = Some(Draft::Link(draft));
        // The canvas labels the link with the new code at once.
        assert_eq!(app.open.as_ref().unwrap().bones.as_ref().unwrap().links[0].2.as_deref(), Some("DATUM"));
        app.request_save();
        let saved = Subassembly::load(&dir.join("Lane.json")).unwrap();
        assert_eq!(saved.links[0].code(), Some("DATUM"));
    }

    #[test]
    fn a_daylight_rule_is_edited_like_any_other() {
        let dir = TempDir::new("composer-edit-daylight");
        let mut sub = lane();
        sub.points[0].rule = RuleTemplate::SlopeToSurface { cut: number(50.0), fill: number(33.0) };
        library(&dir, "Lane.json", &sub);
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        app.selected = Selection::Point("P1".to_owned());
        app.sync_edit();
        assert_eq!(draft_point(&app).kind, RuleKind::SlopeToSurface);
        assert_eq!(draft_point(&app).values, ["50", "33"]);
        assert!(app.edit_problem().is_none());
        // A mark edit leaves the rule alone; a typed value changes only it.
        edit_point(&mut app, "P1", |draft| draft.mark = Mark::FillOnly);
        edit_point(&mut app, "P1", |draft| draft.values[0] = "40".to_owned());
        assert!(app.edit_problem().is_none());
        app.request_save();
        let saved = Subassembly::load(&dir.join("Lane.json")).unwrap();
        assert_eq!(saved.points[0].mark, Mark::FillOnly);
        assert_eq!(
            saved.points[0].rule,
            RuleTemplate::SlopeToSurface { cut: ParamValue::Number(40.0), fill: ParamValue::Number(33.0) }
        );
    }

    #[test]
    fn the_bones_bounds_include_the_origin_and_a_degenerate_piece() {
        let bones = Bones { missed: Vec::new(),
            points: vec![("Origin".to_owned(), 0.0, 0.0), ("P1".to_owned(), 3.0, -0.5)],
            links: Vec::new(),
            unplaced: Vec::new(),
        };
        let (min, max) = bones_bounds(&bones).unwrap();
        assert_eq!((min.e, min.n), (0.0, -0.5));
        assert_eq!((max.e, max.n), (3.0, 0.0));
        let vertical = Bones { missed: Vec::new(),
            points: vec![("Origin".to_owned(), 0.0, 0.0), ("P1".to_owned(), 0.0, -0.5)],
            links: Vec::new(),
            unplaced: Vec::new(),
        };
        let (min, max) = bones_bounds(&vertical).unwrap();
        // A vertical piece has no width, but the fit still gets a usable
        // scale from its height (Camera::fit handles the zero-width side).
        assert_eq!((min.e, min.n), (0.0, -0.5));
        assert_eq!((max.e, max.n), (0.0, 0.0));
    }

    #[test]
    fn distance_to_a_segment_clamps_to_its_ends() {
        let a = egui::pos2(0.0, 0.0);
        let b = egui::pos2(10.0, 0.0);
        assert!((distance_to_segment(egui::pos2(5.0, 3.0), a, b) - 3.0).abs() < 1e-4);
        assert!((distance_to_segment(egui::pos2(-4.0, 0.0), a, b) - 4.0).abs() < 1e-4);
        assert!((distance_to_segment(egui::pos2(14.0, 0.0), a, b) - 4.0).abs() < 1e-4);
        // A zero-length link is its point.
        assert!((distance_to_segment(egui::pos2(3.0, 4.0), a, a) - 5.0).abs() < 1e-4);
    }

    #[test]
    fn the_import_dialog_lists_pkt_files_and_folders_only() {
        let dir = TempDir::new("composer-pkt-scan");
        std::fs::write(dir.join("Curb.pkt"), pkt_bytes("EOP", "TOP")).unwrap();
        std::fs::write(dir.join("notes.txt"), b"not a PKT").unwrap();
        std::fs::write(dir.join("Lane.json"), b"{}").unwrap();
        std::fs::create_dir(dir.join("more")).unwrap();
        std::fs::create_dir(dir.join(".hidden")).unwrap();
        let dialog = ImportDialog::open(dir.path().to_path_buf());
        assert_eq!(dialog.files.len(), 1);
        assert!(dialog.files[0].ends_with("Curb.pkt"));
        assert_eq!(dialog.folders.len(), 1);
        assert!(dialog.folders[0].ends_with("more"), "hidden folders are left out");
        assert!(dialog.error.is_none());
        assert_eq!(dialog.selected, vec![false]);
    }

    #[test]
    fn importing_a_pkt_writes_opens_and_reports_it() {
        let library_dir = TempDir::new("composer-pkt-import");
        let source = TempDir::new("composer-pkt-source");
        std::fs::write(source.join("Curb.pkt"), pkt_bytes("EOP", "TOP")).unwrap();
        let mut app = app_at(&library_dir);
        app.pkt_folder = source.path().to_path_buf();
        app.open_import();
        let dialog = app.import.as_mut().unwrap();
        assert_eq!(dialog.files.len(), 1, "the dialog lists the PKT");
        dialog.selected[0] = true;
        app.import_chosen();
        assert!(app.import.is_none(), "a run with nothing to ask closes the dialog");
        let target = library_dir.join("Curb.json");
        assert!(target.is_file(), "the subassembly is written to the library");
        assert_eq!(app.open.as_ref().unwrap().file, target, "the import opens");
        assert_eq!(app.report_open, Some(0), "its report is shown");
        assert!(app.entries.iter().any(|entry| entry.file == target), "the library now lists it");
        let entry = &app.pkt_reports[0];
        assert_eq!(entry.written.as_deref(), Some(target.as_path()));
        let report = &entry.import.as_ref().unwrap().report;
        assert_eq!((report.points, report.links), (2, 1));
        assert!(report.unknown_point_codes.is_empty(), "EOP and TOP are starter codes");
        let sub = &entry.import.as_ref().unwrap().subassembly;
        assert_eq!(sub.points.len(), 2);
        assert_eq!(sub.links.len(), 1);
    }

    #[test]
    fn an_existing_library_file_is_kept_until_the_import_asks() {
        let library_dir = TempDir::new("composer-pkt-overwrite");
        let source = TempDir::new("composer-pkt-overwrite-src");
        std::fs::write(source.join("Curb.pkt"), pkt_bytes("EOP", "TOP")).unwrap();
        let target = library_dir.join("Curb.json");
        std::fs::write(&target, b"keep me").unwrap();
        let mut app = app_at(&library_dir);
        app.open_import();
        app.import_files(vec![source.join("Curb.pkt")]);
        assert!(app.import.as_ref().unwrap().ask.is_some(), "the overwrite is asked");
        assert_eq!(std::fs::read(&target).unwrap(), b"keep me", "nothing is written before the answer");

        app.answer_overwrite(false);
        assert!(app.import.is_none(), "Skip ends a one-file run");
        assert_eq!(std::fs::read(&target).unwrap(), b"keep me", "Skip keeps the library file");
        assert_eq!(app.pkt_reports.len(), 1);
        assert!(app.pkt_reports[0].written.is_none());
        assert!(app.pkt_reports[0].import.is_some(), "the report is still listed");

        let mut app = app_at(&library_dir);
        app.open_import();
        app.import_files(vec![source.join("Curb.pkt")]);
        app.answer_overwrite(true);
        assert!(app.import.is_none());
        let sub = Subassembly::load(&target).unwrap();
        assert_eq!(sub.name, "Curb", "Overwrite replaces the library file");
    }

    #[test]
    fn report_codes_can_be_added_to_codes_json_or_mapped_into_the_file() {
        let library_dir = TempDir::new("composer-pkt-codes");
        let source = TempDir::new("composer-pkt-codes-src");
        std::fs::write(source.join("Ditch.pkt"), pkt_bytes("FOO", "BAR")).unwrap();
        let mut app = app_at(&library_dir);
        app.open_import();
        app.import_files(vec![source.join("Ditch.pkt")]);
        let report = &app.pkt_reports[0].import.as_ref().unwrap().report;
        assert_eq!(report.unknown_point_codes, ["FOO"]);
        assert_eq!(report.unknown_link_codes, ["BAR"]);

        app.new_code_side = true;
        app.add_report_code(true, "FOO");
        app.add_report_code(false, "BAR");
        let codes = PCodeLibrary::load(&PCodeLibrary::path(library_dir.path())).unwrap();
        assert!(codes.find_point("FOO").is_some_and(|code| code.side), "the P-code takes a side");
        assert!(codes.find_link("BAR").is_some());

        app.map_report_code(0, true, "FOO", "EOP");
        app.map_report_code(0, false, "BAR", "DATUM");
        let sub = Subassembly::load(&library_dir.join("Ditch.json")).unwrap();
        assert!(sub.points.iter().all(|point| point.code() == Some("EOP")));
        assert_eq!(sub.links[0].code(), Some("DATUM"));
        assert!(app.pkt_reports[0].import.as_ref().unwrap().report.unknown_point_codes.is_empty());
        assert!(app.pkt_reports[0].import.as_ref().unwrap().report.unknown_link_codes.is_empty());
    }

    #[test]
    fn codes_can_be_added_from_the_composer_codes_section() {
        let library_dir = TempDir::new("composer-add-codes");
        let mut app = app_at(&library_dir);

        app.new_code_name = "ETW".to_owned();
        app.new_code_side = true;
        app.add_library_code(true);
        assert!(app.status.as_ref().is_some_and(|status| !status.error), "the add is reported as done");
        assert!(app.new_code_name.is_empty(), "the box clears after an add");
        assert!(app.codes.find_point("ETW").is_some_and(|code| code.side), "the pickers see the code at once");
        let saved = PCodeLibrary::load(&PCodeLibrary::path(library_dir.path())).unwrap();
        assert!(saved.find_point("ETW").is_some_and(|code| code.side), "the code is written to codes.json");

        app.new_code_name = "etw".to_owned();
        app.add_library_code(true);
        assert!(app.status.as_ref().is_some_and(|status| status.error), "a duplicate point code is refused");
        assert_eq!(app.new_code_name, "etw", "the refused name stays in the box");
        assert_eq!(app.codes.points.iter().filter(|code| code.name.eq_ignore_ascii_case("ETW")).count(), 1);

        app.new_code_name = "SUBBASE".to_owned();
        app.add_library_code(false);
        assert!(app.codes.find_link("subbase").is_some(), "a link code is added");
        assert!(app.new_code_name.is_empty());
        app.new_code_name = "subbase".to_owned();
        app.add_library_code(false);
        assert!(app.status.as_ref().is_some_and(|status| status.error), "link duplicates ignore case");
        assert_eq!(app.codes.links.iter().filter(|code| code.eq_ignore_ascii_case("SUBBASE")).count(), 1);

        app.new_code_name = "  ".to_owned();
        app.add_library_code(false);
        assert!(app.status.as_ref().is_some_and(|status| status.error), "an empty name is refused");
    }

    #[test]
    fn importing_a_pkt_keeps_the_open_files_unsaved_edits() {
        let library_dir = TempDir::new("composer-pkt-keep-edits");
        let source = TempDir::new("composer-pkt-keep-edits-src");
        std::fs::write(source.join("Curb.pkt"), pkt_bytes("EOP", "TOP")).unwrap();
        library(&library_dir, "Lane.json", &lane());
        let mut app = app_at(&library_dir);
        app.open_named("Lane");
        edit_point(&mut app, "P1", |draft| draft.mark = Mark::FillOnly);
        assert!(app.has_unsaved());

        app.open_import();
        app.import_files(vec![source.join("Curb.pkt")]);
        assert!(app.import.is_none(), "the run finishes");
        assert!(library_dir.join("Curb.json").is_file(), "the import is still written");
        assert_eq!(
            app.open.as_ref().unwrap().file,
            library_dir.join("Lane.json"),
            "the open file stays open, so its edits are kept"
        );
        assert!(app.has_unsaved(), "the edits are still unsaved");
        assert_eq!(app.open.as_ref().unwrap().sub.points[0].mark, Mark::FillOnly);
    }

    #[test]
    fn overwriting_the_open_file_with_unsaved_edits_is_refused() {
        let library_dir = TempDir::new("composer-pkt-refuse-open");
        let source = TempDir::new("composer-pkt-refuse-open-src");
        std::fs::write(source.join("Lane.pkt"), pkt_bytes("EOP", "TOP")).unwrap();
        library(&library_dir, "Lane.json", &lane());
        let before = std::fs::read(library_dir.join("Lane.json")).unwrap();
        let mut app = app_at(&library_dir);
        app.open_named("Lane");
        edit_point(&mut app, "P1", |draft| draft.mark = Mark::FillOnly);

        app.open_import();
        app.import_files(vec![source.join("Lane.pkt")]);
        assert!(app.import.as_ref().unwrap().ask.is_some(), "the overwrite is asked");
        app.answer_overwrite(true);
        let entry = &app.pkt_reports[0];
        assert!(entry.written.is_none(), "the open file is not overwritten");
        let error = entry.error.as_deref().unwrap_or_default();
        assert!(error.contains("open with unsaved edits") && error.contains("Save it first"), "{error}");
        assert_eq!(std::fs::read(library_dir.join("Lane.json")).unwrap(), before, "the file is untouched");
        assert!(app.has_unsaved(), "the edits are kept");
    }

    #[test]
    fn mapping_a_code_keeps_edits_saved_since_the_import() {
        let library_dir = TempDir::new("composer-map-disk");
        let source = TempDir::new("composer-map-disk-src");
        std::fs::write(source.join("Ditch.pkt"), pkt_bytes("FOO", "BAR")).unwrap();
        let mut app = app_at(&library_dir);
        app.open_import();
        app.import_files(vec![source.join("Ditch.pkt")]);
        let file = library_dir.join("Ditch.json");
        assert!(file.is_file(), "the import is written");
        // Edit and save the library file after the import: the mapping must
        // work on this copy, not on the one the import made.
        edit_point(&mut app, "P1", |draft| draft.mark = Mark::FillOnly);
        app.request_save();
        app.save_anyway();
        assert_eq!(Subassembly::load(&file).unwrap().points[0].mark, Mark::FillOnly);

        app.map_report_code(0, true, "FOO", "EOP");
        let sub = Subassembly::load(&file).unwrap();
        assert_eq!(sub.points[0].mark, Mark::FillOnly, "the edit saved since the import is kept");
        assert!(sub.points.iter().all(|point| point.code() == Some("EOP")));
        assert!(app.pkt_reports[0].import.as_ref().unwrap().report.unknown_point_codes.is_empty());
    }

    // Read-only through Unix permission bits.
    #[cfg(unix)]
    #[test]
    fn a_failed_mapping_leaves_the_report_list_alone() {
        use std::os::unix::fs::PermissionsExt;
        let library_dir = TempDir::new("composer-map-fail");
        let source = TempDir::new("composer-map-fail-src");
        std::fs::write(source.join("Ditch.pkt"), pkt_bytes("FOO", "BAR")).unwrap();
        let mut app = app_at(&library_dir);
        app.open_import();
        app.import_files(vec![source.join("Ditch.pkt")]);
        let file = library_dir.join("Ditch.json");
        let mut permissions = std::fs::metadata(&file).unwrap().permissions();
        permissions.set_mode(0o444);
        std::fs::set_permissions(&file, permissions).unwrap();

        app.map_report_code(0, true, "FOO", "EOP");
        let report = &app.pkt_reports[0].import.as_ref().unwrap().report;
        assert_eq!(report.unknown_point_codes, ["FOO"], "the list changes only on a successful write");
        assert!(app.status.as_ref().is_some_and(|status| status.text.contains("mapping failed")), "{:?}", app.status);

        let mut permissions = std::fs::metadata(&file).unwrap().permissions();
        permissions.set_mode(0o644);
        std::fs::set_permissions(&file, permissions).unwrap();
    }

    /// Whether the floating Properties area was drawn in the frame just run.
    fn properties_shown(ctx: &egui::Context) -> bool {
        let id = egui::Id::new(PROPERTIES_AREA);
        ctx.memory(|memory| memory.areas().visible_layer_ids().iter().any(|layer| layer.id == id))
    }

    /// Run the Properties window alone for two frames, as the composer does
    /// after the central panel (the first frame is egui's sizing pass).
    fn properties_frame(app: &mut ComposerApp, ctx: &egui::Context) {
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                app.properties_window(&ctx);
            });
            output.textures_delta.clear();
        }
    }

    #[test]
    fn the_properties_window_hides_with_nothing_selected_and_sits_at_the_views_top_right() {
        let dir = TempDir::new("composer-properties-window");
        library(&dir, "Lane.json", &lane());
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        let view = egui::Rect::from_min_size(egui::pos2(260.0, 40.0), egui::vec2(700.0, 480.0));
        app.view_rect = Some(view);
        let ctx = egui::Context::default();

        properties_frame(&mut app, &ctx);
        assert!(!properties_shown(&ctx), "nothing selected: no Properties window");

        app.selected = Selection::Point("P1".to_owned());
        properties_frame(&mut app, &ctx);
        assert!(properties_shown(&ctx), "a point's fields show the window");
        let rect = ctx
            .memory(|memory| memory.area_rect(egui::Id::new(PROPERTIES_AREA)))
            .expect("the window has a rect");
        assert!(rect.width() <= PROPERTIES_WIDTH + 2.0, "the window stays small: {rect:?}");
        assert!(rect.height() <= PROPERTIES_HEIGHT + 2.0, "the window stays small: {rect:?}");
        assert!(view.contains_rect(rect), "the window stays in the view: {rect:?} not in {view:?}");
        assert!((rect.right() - (view.right() - PROPERTIES_MARGIN)).abs() <= 2.0, "at the view's right edge: {rect:?}");
        assert!((rect.top() - (view.top() + PROPERTIES_MARGIN)).abs() <= 2.0, "at the view's top edge: {rect:?}");

        app.selected = Selection::Link(1);
        properties_frame(&mut app, &ctx);
        assert!(properties_shown(&ctx), "a link's fields show the window");

        // The Assembly tab has its own selection; the Subassembly's point
        // or link keeps its fields to itself while that tab shows.
        app.selected = Selection::Point("P1".to_owned());
        app.tab = Tab::Assembly;
        properties_frame(&mut app, &ctx);
        assert!(!properties_shown(&ctx), "the Assembly tab hides the subassembly's window");
        app.tab = Tab::Subassembly;

        // A short view: the fields scroll inside rather than leave the view.
        app.view_rect = Some(egui::Rect::from_min_size(egui::pos2(260.0, 40.0), egui::vec2(700.0, 200.0)));
        app.selected = Selection::Point("P1".to_owned());
        properties_frame(&mut app, &ctx);
        let short = app.view_rect.unwrap();
        let rect = ctx
            .memory(|memory| memory.area_rect(egui::Id::new(PROPERTIES_AREA)))
            .expect("the window has a rect");
        assert!(short.contains_rect(rect), "a short view caps the window: {rect:?} not in {short:?}");

        app.selected = Selection::None;
        properties_frame(&mut app, &ctx);
        properties_frame(&mut app, &ctx);
        assert!(!properties_shown(&ctx), "clearing the selection hides the window");
    }
}
