// SPDX-License-Identifier: GPL-3.0-only
//! The plan window: a title bar, the plan canvas, a narrow tools column on
//! the right and the element table below the plan. The window owns an edit
//! session: the plan's edited strokes and the table are rebuilt from the
//! session's current alignment, and its grips are drawn on the plan.
//! Dragging a grip previews the edit live and commits it as one undo step;
//! Undo and Redo (buttons, Ctrl+Z and Ctrl+Y) walk the session's stack. Save
//! opens a review of what the write changes; only its Save writes, and the
//! session then restarts from the saved data. Closing with unsaved changes
//! discards them without a prompt.

use std::path::PathBuf;
use std::time::Instant;

use civil_engine::alignment::AlignmentData;
use civil_engine::dependents::{AlignmentDependents, ProfileDependents};
use civil_engine::edit_session::{EditSession, Grip, GripInfo, GripValues, RebuildMode};
use civil_engine::history::{self, RestorePreview, SaveManifest};
use civil_engine::profile::ProfileData;
use civil_engine::project::Project;
use civil_engine::save_review::{ProfileSaveReview, SaveReview};
use civil_engine::view::AlignmentView;
use civil_engine::Point;
use eframe::egui::{self, Align, FontId, Layout, RichText, Sense};
use eframe::glow::HasContext as _;

use crate::aerial::Aerial;
use crate::bench::{BenchInfo, BenchRun};
use crate::camera::Camera;
use crate::control::{self, Kind, Named as _};
use crate::edit_view::{self, Opened};
use crate::labels_toggle;
use crate::plan_table::{self, TableView};
use crate::profile_pane::{ProfilePane, StationPath, ViewMode};
use crate::profile_save_view;
use crate::render::{self, LayerVisibility};
use crate::restore_view;
use crate::save_dialog::{Notice, ReviewAction, ReviewLine, SaveDialog, Tone};
use crate::save_view::{self, Decision};
use crate::screenshot::Task as ScreenshotTask;
use crate::selection::{self, Selection};
use civil_engine::alignment::warnings::{geometry_warnings, GeometryWarning};
use crate::tangent_view;
use crate::theme;
use crate::ui_kit;

/// World metres the fitted plan keeps clear of the canvas edge.
const FIT_MARGIN: f32 = 40.0;
/// Screen points a revealed element keeps clear of the canvas edge.
const REVEAL_MARGIN: f32 = 24.0;
/// The tangent table's switch column, reserved on rows without one so the
/// numbers line up.
const SWITCH_WIDTH: f32 = 118.0;
/// The action row's strip over each canvas: the button height and its gap.
const ACTION_ROW_HEIGHT: f32 = 34.0;

pub struct EditorApp {
    view: AlignmentView,
    /// The project folder Save writes to.
    project: Project,
    /// The read-only drawing-lines file the window opened with, so the
    /// rebuild after a save keeps that layer.
    drawing_lines: Option<PathBuf>,
    /// The alignment as stored, kept so the open-time choice can start a
    /// session for it.
    data: AlignmentData,
    camera: Camera,
    /// The camera is fitted to the canvas once its size is known.
    fitted: bool,
    /// The canvas size the camera was last fitted to. A tiling compositor
    /// may give the window its requested size only after the first frames,
    /// so a fit is redone when the size changes until the user pans or
    /// zooms.
    fit_size: egui::Vec2,
    /// Whether pan or zoom has moved the camera since the last fit.
    camera_touched: bool,
    fit_requested: bool,
    /// The selected element, shared by the table and the plan.
    selection: Selection,
    /// The PI the plan's side tools act on, selected by clicking one of its
    /// grips. `None` when no PI is selected.
    selected_pi: Option<usize>,
    /// The profile's selected PVI as the last frame saw it, and whether the
    /// newest selection was a PVI (not a PI): in Both the Delete key acts on
    /// the one selected last, never on the other half's older selection.
    seen_pvi: Option<usize>,
    pvi_selected_last: bool,
    /// Whether the bottom table lists elements or PIs.
    table_view: TableView,
    /// The Add PI tool is waiting for a click on a leg; Esc cancels it.
    adding_pi: bool,
    /// The Add curve ask: a typed radius, until Add or Cancel.
    plan_curve_ask: Option<PlanCurveAsk>,
    /// Why the last plan tool did nothing, for the tools column.
    plan_error: Option<String>,
    /// The strip along the top of the plan while a tool is armed; a click
    /// off every leg turns it amber for two seconds.
    plan_strip: crate::tool_strip::ToolStrip,
    /// The background alignment a plan click or the side dropdown selected,
    /// offered for 'Edit this'; the first one stands selected on open.
    background: Option<String>,
    /// Which background layers the plan draws.
    visibility: LayerVisibility,
    /// The aerial picture under the plan: off until asked for, and kept
    /// for the session.
    aerial: Aerial,
    /// Which canvas the window shows: the plan, the profile, or both.
    mode: ViewMode,
    /// The profile pane, built the first time Profile or Both is shown.
    profile: Option<ProfilePane>,
    /// The PI edit session; `None` when the alignment is view-only or the
    /// open-time choice has not been made.
    session: Option<EditSession>,
    /// Why the alignment opens view-only, for the notice.
    session_error: Option<String>,
    /// Why an alignment that doesn't round-trip exactly offers a choice,
    /// which openings work for it, until the user picks one.
    choice: Option<edit_view::Choice>,
    /// The session's grips, rebuilt with its geometry.
    grips: Vec<GripInfo>,
    /// Whether the session has changes over 1 mm, so Save would write.
    dirty: bool,
    /// The Close button or the window's own close found unsaved plan or
    /// profile edits and is asking Save, Discard or Cancel.
    close_ask: bool,
    /// The Close ask chose Save: close once its review is written.
    close_after_save: bool,
    /// The window may close now; `ui` sends the command.
    close_now: bool,
    /// The Save review in progress, if any.
    save: Option<SaveState>,
    /// The Restore window: the unsaved-edits ask, the save list, or one
    /// save's preview.
    restore: Option<RestoreState>,
    /// Which Restore list a Save started from the ask opens once written.
    restore_after_save: Option<RestoreTarget>,
    /// The ask before switching away from unsaved edits.
    switch: Option<SwitchState>,
    /// The alignment a Save started from that ask opens once it is written.
    switch_after_save: Option<String>,
    /// A Save or Replace stopped because the alignment's file changed on
    /// disk, waiting for Reload, Overwrite or Cancel.
    conflict: Option<ConflictState>,
    /// The edited alignment's file as the window last read or wrote it, so
    /// an outside change is noticed by content, not by mtime.
    baseline: Option<Vec<u8>>,
    /// The Rebuild as Tangent preview, when the window shows it instead of
    /// the plan and element table.
    tangent: Option<tangent_view::Preview>,
    /// What the last save wrote and left as it was, until dismissed.
    save_notice: Option<Notice>,
    /// What the title bar's Section Viewer or Edit Superelevation button
    /// last said: the window opened, or why it could not.
    open_note: Option<Result<String, String>>,
    /// The profile Save review in progress, if any.
    profile_save: Option<ProfileSaveState>,
    /// What to do once the profile Save review writes (an action's Save
    /// first, or the plan Save it was asked for on the way).
    profile_save_after: Option<ProfileNext>,
    /// The design profile to show once the profile Save review writes (the
    /// design combo's Save first).
    profile_switch_after_save: Option<String>,
    /// A profile Save stopped because the profile's file changed on disk.
    profile_conflict: Option<ProfileConflict>,
    /// The ask before an action would drop the profile's unsaved edits.
    profile_ask: Option<ProfileAsk>,
    /// The Delete tool's ask: unsaved edits first, then the confirmation
    /// naming what depends on the alignment.
    delete: Option<DeleteState>,
    /// The Delete ask chose Save first: show the confirmation once the write
    /// is done.
    delete_after_save: bool,
    /// The Rename tool uses the Delete ask's unsaved-edits step and its
    /// Save-first hooks: set while that ask is on its way to the name box.
    rename_pending: Option<RenameKind>,
    /// The Rename tool's name box.
    rename: Option<RenameState>,
    /// The profile Delete tool's confirmation.
    profile_delete: Option<ProfileDeleteState>,
    /// The grip drag in progress, if any.
    drag: Option<GripDrag>,
    /// A primary press that grabbed a grip, until it is released. Undo
    /// during the drag cancels the preview, but the held button must not
    /// start panning.
    grip_press: bool,
    bench: Option<BenchRun>,
    /// Taken when the first frame knows the camera to start the bench from.
    pending_bench: Option<BenchInfo>,
    /// The GL context, kept so the bench can drain GPU work before it reads
    /// a frame interval.
    gl: Option<std::sync::Arc<eframe::glow::Context>>,
    /// The `--screenshot` task, until the window's image is written.
    screenshot: Option<ScreenshotTask>,
    /// The `--drive` script, until its last step and settling frames.
    drive: Option<crate::drive::Driver>,
}

/// A grip drag in progress: the live preview in the session, where the
/// pointer is, and what to show beside it.
struct GripDrag {
    grip: Grip,
    pointer: egui::Pos2,
    values: Option<GripValues>,
    error: Option<String>,
}

/// Radii the Add curve tool tries, longest first, so one fits. A blank
/// radius uses the first that does; a typed radius uses exactly that.
const CURVE_RADII: [f64; 8] = [1000.0, 500.0, 250.0, 100.0, 50.0, 25.0, 10.0, 5.0];

/// The Delete tool's label in the project's version history.
const DELETE_HISTORY_LABEL: &str = "Editor Delete";
/// The Rename tools' labels in the project's version history.
const RENAME_ALIGNMENT_HISTORY_LABEL: &str = "Editor Rename alignment";
const RENAME_PROFILE_HISTORY_LABEL: &str = "Editor Rename profile";
/// The profile Delete tool's label in the project's version history.
const PROFILE_DELETE_HISTORY_LABEL: &str = "Editor Delete Profile";

/// The plan's tool strip: what an armed tool waits for, and the Add PI
/// tool's miss.
const ADD_PI_HINT: &str = "Add PI: click a leg to insert one, or past an end to extend. Esc cancels.";
const ADD_PI_MISS: &str = "Click on a leg of the alignment, or past one of its ends";
const PLAN_CURVE_HINT: &str = "Add curve: type a radius and press Enter. Blank: the largest of 1000, 500, 250, 100, 50, 25, 10 or 5 m that fits. Esc cancels.";
/// The Add curve ask's radius field, so opening the ask can hand it the
/// keyboard.
const PLAN_CURVE_FIELD: &str = "plan-curve-ask-radius";

/// The Add curve ask's typed radius. Blank uses the fitting default; a
/// typed value must be a number above zero.
#[derive(Debug, Default, Clone, PartialEq)]
struct PlanCurveAsk {
    radius: String,
}

impl PlanCurveAsk {
    /// The radius typed, or `None` for the fitting default, or the reason
    /// the typed value can't be used.
    fn value(&self) -> Result<Option<f64>, String> {
        let text = self.radius.trim();
        if text.is_empty() {
            return Ok(None);
        }
        let value: f64 = text.parse().map_err(|_| format!("'{text}' is not a number for the radius"))?;
        if !(value.is_finite() && value > 0.0) {
            return Err("The radius must be a number above 0".into());
        }
        Ok(Some(value))
    }
}

/// The Save review in progress: the data Save would write, the mode to
/// restart the session in afterwards, the profile's part when its unsaved
/// edits go in the same Save, and the dialog.
struct SaveState {
    data: AlignmentData,
    mode: RebuildMode,
    /// The profile pane's unsaved edits, written by the same Save after the
    /// alignment (item 8).
    profile: Option<ProfilePart>,
    dialog: SaveDialog,
}

/// The profile pane's part of a Save: what it shows and its unsaved edits.
struct ProfilePart {
    data: ProfileData,
    /// The shown profile's name, for the review and the notice.
    name: String,
}

/// Whose saves a Restore window lists: the alignment's, as before, or one of
/// its design profiles'.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RestoreTarget {
    Alignment,
    Profile,
}

/// The Restore window in progress.
struct RestoreState {
    /// The saves this window lists and goes back to.
    target: RestoreTarget,
    step: RestoreStep,
    /// Why the last pick or restore failed, shown above the buttons.
    error: Option<String>,
    /// The save this window went back to before, for the list's status
    /// line after a restore refreshed it.
    restored: Option<String>,
}

/// What the Restore window shows.
enum RestoreStep {
    /// This alignment has unsaved edits: save them first or discard them.
    AskUnsaved,
    /// This alignment's saves, newest first.
    List(Vec<SaveManifest>),
    /// One save and what going back to before it would change.
    Preview(RestorePreview),
}

/// What a button in the Restore window asked for.
enum RestoreClick {
    SaveFirst,
    Discard,
    Pick(String),
    Restore,
    Cancel,
}

/// The ask before switching to editing another alignment: the current one
/// has unsaved edits.
struct SwitchState {
    /// The background alignment 'Edit this' was pressed on.
    name: String,
}

/// What a button in the switch ask asked for.
enum SwitchClick {
    SaveFirst,
    Discard,
    Cancel,
}

/// What a button in the close ask asked for.
enum CloseClick {
    Save,
    Discard,
    Cancel,
}

/// The Delete tool's ask before anything is removed.
struct DeleteState {
    step: DeleteStep,
}

/// The Rename name box's id.
const RENAME_BOX: &str = "rename-box-name";

/// What the Rename tool renames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RenameKind {
    /// The alignment the window shows.
    Alignment,
    /// The design profile the profile pane shows.
    Profile,
}

/// The Rename tool's name box, shown once unsaved edits are saved or
/// discarded.
struct RenameState {
    kind: RenameKind,
    /// What is typed.
    text: String,
    /// Why the last Rename was refused, or the name can't be used.
    error: Option<String>,
    /// The box takes the keyboard on its first frame.
    focus: bool,
}

/// What the Delete ask shows.
enum DeleteStep {
    /// The plan or the profile has unsaved edits: save them first, discard
    /// them, or cancel.
    Unsaved,
    /// The confirmation: what depends on the alignment.
    Confirm(AlignmentDependents),
}

/// What a button in the Delete ask asked for.
enum DeleteClick {
    SaveFirst,
    Discard,
    Cancel,
    Delete,
}

/// The profile Delete tool's confirmation: the design profile and what uses
/// it. Its Delete button is refused while a corridor uses the profile.
struct ProfileDeleteState {
    name: String,
    dependents: ProfileDependents,
}

/// A write stopped because the alignment's file changed on disk since the
/// window last read or wrote it.
/// A write stopped because a file changed on disk since the window last
/// read or wrote it.
struct ConflictState {
    /// What would have been written, so Overwrite can go ahead.
    pending: PendingWrite,
    /// Whether the alignment's file changed.
    alignment_changed: bool,
    /// Whether the profile's file changed, when the save has a profile part.
    profile_changed: bool,
}

/// The write waiting behind the conflict warning.
enum PendingWrite {
    /// The Save review, taken out of `save` until the choice is made.
    Save(Box<SaveState>),
    /// The tangent preview's Replace; the preview stays open.
    TangentReplace,
}

/// What a button in the conflict warning asked for.
enum ConflictClick {
    Reload,
    Overwrite,
    Cancel,
}

/// The profile Save review in progress: the data Save would write, the
/// alignment's part when its unsaved edits go in the same Save, and the
/// dialog.
struct ProfileSaveState {
    data: ProfileData,
    /// The plan session's unsaved edits, written by the same Save before the
    /// profile (item 8).
    plan: Option<PlanPart>,
    dialog: SaveDialog,
}

/// The plan session's part of a Save: the edited alignment and the rebuild
/// mode to restart the session in after the write.
struct PlanPart {
    data: AlignmentData,
    mode: RebuildMode,
}

/// A profile Save stopped because a file changed on disk since the window
/// last read or wrote it.
struct ProfileConflict {
    /// What would have been written, so Overwrite can go ahead.
    pending: Box<ProfileSaveState>,
    /// Whether the profile's file changed.
    profile_changed: bool,
    /// Whether the alignment's file changed, when the save has a plan part.
    alignment_changed: bool,
}

/// The ask before an action would drop the profile pane's unsaved edits.
struct ProfileAsk {
    /// What to carry on with once the edits are saved or discarded.
    then: ProfileNext,
}

/// What a profile's unsaved edits are being answered for.
enum ProfileNext {
    /// Switch the window to editing this alignment ('Edit this').
    EditThis(String),
    /// Open this Restore list.
    Restore(RestoreTarget),
    /// Carry out the Rebuild as Tangent preview's Save.
    TangentSave,
    /// Show the Delete confirmation once the save is written.
    DeleteConfirm,
}

/// What a button in the profile unsaved-edits ask asked for.
enum ProfileAskClick {
    SaveFirst,
    Discard,
    Cancel,
}

impl EditorApp {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        view: AlignmentView,
        data: AlignmentData,
        opened: Opened,
        project: Project,
        drawing_lines: Option<PathBuf>,
        mut bench: Option<BenchInfo>,
        screenshot: Option<ScreenshotTask>,
    ) -> Self {
        theme::apply(&cc.egui_ctx);
        if let Some(info) = &mut bench {
            info.renderer = gl_info(cc);
            info.gpu_finish = cc.gl.is_some();
        }
        let mut app = Self::assemble(view, data, opened, project, drawing_lines, bench, screenshot);
        app.gl = cc.gl.clone();
        app
    }

    /// Everything [`Self::new`] sets up except the window's theme and GL
    /// context, so tests can build the window's state without one.
    /// Test seam (the window hunt): the window on alignment `name` of
    /// `project`, opened as the program opens it, in `mode`.
    #[cfg(test)]
    pub(crate) fn hunt_open(project: Project, name: &str, mode: ViewMode) -> Result<Self, String> {
        let data = project.alignment(name)?;
        let view = AlignmentView::build(&project, name, None)?;
        let opened = edit_view::open(&data, &view.name);
        let mut app = Self::assemble(view, data, opened, project, None, None, None);
        app.set_mode(mode);
        Ok(app)
    }

    fn assemble(
        view: AlignmentView,
        data: AlignmentData,
        opened: Opened,
        project: Project,
        drawing_lines: Option<PathBuf>,
        bench: Option<BenchInfo>,
        screenshot: Option<ScreenshotTask>,
    ) -> Self {
        let (session, session_error, choice) = match opened {
            Opened::Editing(session) => (Some(*session), None, None),
            Opened::Choice(choice) => (None, None, Some(choice)),
            Opened::ViewOnly(message) => (None, Some(message), None),
        };
        let view_notice = view_notice(&view);
        let mut app = Self {
            view,
            project,
            drawing_lines,
            data,
            camera: Camera { center: Point::new(0.0, 0.0), scale: 1.0 },
            fitted: false,
            fit_size: egui::Vec2::ZERO,
            camera_touched: false,
            fit_requested: false,
            selection: Selection::default(),
            selected_pi: None,
            seen_pvi: None,
            pvi_selected_last: false,
            adding_pi: false,
            plan_curve_ask: None,
            plan_error: None,
            plan_strip: crate::tool_strip::ToolStrip::default(),
            table_view: TableView::default(),
            background: None,
            visibility: LayerVisibility::default(),
            aerial: Aerial::default(),
            mode: ViewMode::Plan,
            profile: None,
            session,
            session_error,
            choice,
            grips: Vec::new(),
            dirty: false,
            close_ask: false,
            close_after_save: false,
            close_now: false,
            save: None,
            restore: None,
            restore_after_save: None,
            switch: None,
            switch_after_save: None,
            conflict: None,
            baseline: None,
            tangent: None,
            save_notice: view_notice,
            open_note: None,
            profile_save: None,
            profile_save_after: None,
            profile_switch_after_save: None,
            profile_conflict: None,
            profile_ask: None,
            delete: None,
            delete_after_save: false,
            rename_pending: None,
            rename: None,
            profile_delete: None,
            drag: None,
            grip_press: false,
            bench: None,
            pending_bench: bench,
            gl: None,
            screenshot,
            drive: None,
        };
        app.reset_baseline();
        app.refresh_edited();
        app
    }

    /// Run a `--drive` script from the first frame.
    pub fn start_drive(&mut self, driver: crate::drive::Driver) {
        self.drive = Some(driver);
    }

    /// Rebuild the plan's edited strokes, the table rows and the grips from
    /// the session's current alignment. An edit, undo or redo can shorten
    /// the chain, so a selection past its end is cleared.
    fn refresh_edited(&mut self) {
        let Some(session) = &self.session else {
            // No session: the table shows the stored alignment, so a
            // selection from an earlier session may point past its last
            // row, and grips drawn for that session are stale.
            self.selection.keep_within(self.view.elements.len());
            self.grips.clear();
            self.dirty = false;
            self.selected_pi = None;
            self.adding_pi = false;
            self.plan_curve_ask = None;
            self.plan_error = None;
            return;
        };
        let current = edit_view::session_view(session);
        self.dirty = !session.changed_elements().is_empty();
        self.selection.keep_within(current.rows.len());
        // An edit, undo or redo can leave fewer PIs than the selected index.
        if self.selected_pi.is_some_and(|index| index >= session.pis().len()) {
            self.select_pi(None);
        }
        self.view.set_edited(current.strokes, current.rows, current.labels);
        self.grips = current.grips;
        // A plan edit changes the ground the profile shows. Re-sample it
        // along the edited alignment, but not mid-drag: a grip drag previews
        // every frame and re-samples once, on release.
        if self.drag.is_none() {
            self.follow_plan_in_profile();
        }
    }

    /// Start on a given canvas (the `--profile` and `--both` options), so a
    /// screenshot can open the profile pane at once.
    pub fn set_mode(&mut self, mode: ViewMode) {
        self.mode = mode;
        self.ensure_profile();
    }

    /// Start a PVI grip preview on the profile for a screenshot, so the shot
    /// shows the live readout mid-drag. `index` is 0-based; the profile must
    /// already be shown.
    pub fn start_preview_drag(&mut self, index: usize) {
        if let Some(profile) = &mut self.profile {
            profile.start_preview_drag(index);
        }
    }

    /// Commit the preview drag a screenshot started, as releasing the
    /// pointer would, so the profile Save review has a change to list.
    pub fn commit_preview_drag(&mut self) {
        if let Some(profile) = &mut self.profile {
            profile.commit_preview_drag();
        }
    }

    /// Build the profile pane the first time it is shown. It reads the
    /// project's profiles then, not on every open of the window.
    fn ensure_profile(&mut self) {
        if !self.mode.has_profile() || self.profile.is_some() {
            return;
        }
        let alignment = self.view.name.clone();
        self.profile = Some(ProfilePane::open(&self.project, &alignment));
        // The pane opens from the project's files; a plan edit made before
        // it opened (in Plan view) must still show in its ground.
        self.follow_plan_in_profile();
    }

    /// Re-read the profile pane after a save or restore rewrote the
    /// project, so its ground and design lines are the saved ones.
    fn refresh_profile(&mut self, alignment: &str) {
        if let Some(profile) = &mut self.profile {
            profile.refresh(&self.project, alignment);
        }
    }

    /// Keep the profile pane's existing ground on the plan's current
    /// geometry: re-sample it from its surface while the plan has unsaved
    /// edits, and put the stored ground back when it has none again (an
    /// undo, a redo back to the saved state, or Discard edits). Nothing is
    /// written and the design profile is untouched.
    fn follow_plan_in_profile(&mut self) {
        let (Some(session), Some(profile)) = (self.session.as_ref(), self.profile.as_mut()) else {
            return;
        };
        if session.changed_elements().is_empty() {
            profile.restore_ground();
        } else {
            profile.follow_plan(&self.project, session.alignment());
        }
    }

    /// Follow the plan again after the profile pane re-read its stored
    /// ground (a design pick, a profile Discard, a conflict Reload or a
    /// Restore). The pane raises a flag rather than each caller following
    /// the plan itself; the window takes it here, once a frame, before the
    /// canvases paint.
    fn follow_plan_after_reread(&mut self) {
        if self.profile.as_mut().is_some_and(ProfilePane::take_ground_reread) {
            self.follow_plan_in_profile();
        }
    }

    /// The selected element row's displayed station range, for the
    /// profile's selection band.
    fn selected_range(&self) -> Option<(f64, f64)> {
        let index = self.selection.element?;
        self.view.elements.iter().find(|row| row.index == index).map(|row| (row.sta_start, row.sta_end))
    }

    /// Remember the edited alignment's file as it is now: the window read
    /// it when it opened and wrote it when it saved, so a later Save can
    /// tell whether something outside the window changed it.
    fn reset_baseline(&mut self) {
        self.baseline = std::fs::read(self.project.alignment_path(&self.view.name)).ok();
    }

    /// Add a rebuilt plan's warnings (background data it could not read) to
    /// the notice, without repeating a line the notice already shows (a save
    /// rebuilds the plan every time).
    fn note_view_warnings(&mut self) {
        let Some(fresh) = view_notice(&self.view) else { return };
        match &mut self.save_notice {
            Some(notice) => {
                for line in fresh.lines {
                    if !notice.lines.iter().any(|old| old.text == line.text) {
                        notice.lines.push(line);
                    }
                }
            }
            None => self.save_notice = Some(fresh),
        }
    }

    /// Whether the alignment's file no longer holds what the window last
    /// read or wrote. Compared by content, not mtime.
    fn stored_file_changed(&self) -> bool {
        std::fs::read(self.project.alignment_path(&self.view.name)).ok() != self.baseline
    }

    /// Switch the aerial picture on at once. For the `--aerial` flag.
    pub fn show_aerial(&mut self) {
        self.aerial.on = true;
    }

    /// Select a background alignment by name, as a plan click does. For the
    /// `--background` screenshot flag.
    pub fn select_background(&mut self, name: &str) {
        self.background = Some(name.to_owned());
    }

    /// Offer 'Edit this' for the background alignment the plan selected:
    /// switch at once when there are no unsaved edits, otherwise ask about
    /// them first.
    fn edit_this(&mut self, name: &str) {
        if self.tangent.is_some() || name.eq_ignore_ascii_case(&self.view.name) {
            return;
        }
        // The switch re-reads the project for the profile pane, so its
        // unsaved edits would be dropped.
        if self.ask_profile_unsaved(ProfileNext::EditThis(name.to_owned())) {
            return;
        }
        if self.dirty {
            self.switch = Some(SwitchState { name: name.to_owned() });
        } else {
            self.switch_alignment(name);
        }
    }

    /// Carry out the switch ask's button.
    fn click_switch(&mut self, click: SwitchClick) {
        match click {
            SwitchClick::SaveFirst => {
                let Some(state) = self.switch.take() else { return };
                self.switch_after_save = Some(state.name);
                if !self.open_save() {
                    self.switch_after_save = None;
                }
            }
            SwitchClick::Discard => {
                let Some(state) = self.switch.take() else { return };
                // Check the target builds before dropping the edits: a target
                // that fails leaves them and the window where they are.
                let view = match self.view_for(&state.name) {
                    Ok(view) => view,
                    Err(message) => {
                        self.cannot_open(&state.name, &message);
                        return;
                    }
                };
                self.discard_edits();
                self.apply_switch(&state.name, view);
            }
            SwitchClick::Cancel => self.switch = None,
        }
    }

    /// Whether closing the window would drop edits: the plan's or the
    /// profile pane's.
    fn has_unsaved_edits(&self) -> bool {
        self.dirty || self.profile_unsaved()
    }

    /// The Close button and the window's own close go through here: close
    /// at once when nothing is unsaved, otherwise ask Save, Discard or
    /// Cancel.
    fn request_close(&mut self) {
        // The Delete ask owns the window until it is answered or cancelled.
        if self.close_ask || self.close_now || self.close_after_save || self.delete.is_some() || self.rename.is_some() {
            return;
        }
        if self.has_unsaved_edits() {
            self.close_ask = true;
        } else {
            self.close_now = true;
        }
    }

    /// End a finished `--drive` run. The window closes without the
    /// unsaved-edits ask, as `--screenshot` does: a script is not a person
    /// answering it, and a run that ends on an edit must still exit with the
    /// project files untouched.
    fn finish_drive(&mut self) {
        self.drive = None;
        self.close_now = true;
    }

    /// Carry out the close ask's button. Save opens the review the unsaved
    /// edits need and closes once it is written; Discard drops the edits
    /// and closes; Cancel keeps the window.
    fn click_close(&mut self, click: CloseClick) {
        match click {
            CloseClick::Cancel => self.close_ask = false,
            CloseClick::Discard => {
                self.close_ask = false;
                self.discard_edits();
                if let Some(pane) = &mut self.profile {
                    pane.reload(&self.project);
                }
                self.close_now = true;
            }
            CloseClick::Save => {
                self.close_ask = false;
                self.close_after_save = true;
                // One review carries both views, opened from the Save the
                // mode shows: the profile's in Profile (when editable), the
                // plan's otherwise.
                let profile_editable = self.profile.as_ref().and_then(ProfilePane::edit_session).is_some();
                let opened = if self.mode == ViewMode::Profile && profile_editable {
                    self.open_profile_save()
                } else if self.session.is_some() {
                    self.open_save()
                } else {
                    self.open_profile_save()
                };
                // A review that didn't open has nothing to wait for; the
                // check in `ui` keeps the window open with its edits.
                if !opened && self.save.is_none() && self.profile_save.is_none() && self.profile_ask.is_none() {
                    self.close_after_save = false;
                }
            }
        }
    }

    /// Close the window once the Close ask's Save has finished and no
    /// other ask is on screen; a Cancel leaves the edits, so it stays open.
    fn finish_close(&mut self) {
        if self.close_after_save && !self.close_busy() {
            self.close_after_save = false;
            if !self.has_unsaved_edits() {
                self.close_now = true;
            }
        }
    }

    /// Whether an ask or review a Close's Save started is still on screen.
    fn close_busy(&self) -> bool {
        self.save.is_some()
            || self.restore.is_some()
            || self.switch.is_some()
            || self.conflict.is_some()
            || self.profile_save.is_some()
            || self.profile_ask.is_some()
            || self.profile_conflict.is_some()
            || (self.mode.has_profile() && self.profile.as_ref().is_some_and(ProfilePane::has_modal))
    }

    /// The Delete button: ask about the plan's or profile's unsaved edits
    /// first, otherwise go straight to the confirmation.
    fn open_delete(&mut self) {
        if self.delete.is_some() || self.rename.is_some() || self.close_now {
            return;
        }
        self.rename_pending = None;
        if self.has_unsaved_edits() {
            self.delete = Some(DeleteState { step: DeleteStep::Unsaved });
        } else {
            self.open_delete_confirm();
        }
    }

    /// Show what depends on the alignment before anything is removed.
    fn open_delete_confirm(&mut self) {
        self.delete_after_save = false;
        // The Rename tool comes through the same ask: its name box follows.
        if let Some(kind) = self.rename_pending.take() {
            self.delete = None;
            self.open_rename_box(kind);
            return;
        }
        let dependents = self.project.alignment_dependents(&self.view.name);
        self.delete = Some(DeleteState { step: DeleteStep::Confirm(dependents) });
    }

    /// Carry out the Delete ask's button. Save first opens the review the
    /// unsaved edits need and shows the confirmation once it is written;
    /// Discard drops them and confirms; Delete removes the alignment.
    fn click_delete(&mut self, click: DeleteClick) {
        match click {
            DeleteClick::Cancel => {
                self.delete = None;
                self.rename_pending = None;
            }
            DeleteClick::Discard => {
                self.delete = None;
                self.discard_edits();
                if let Some(pane) = &mut self.profile {
                    pane.reload(&self.project);
                }
                self.open_delete_confirm();
            }
            DeleteClick::SaveFirst => {
                self.delete = None;
                let plan = self.dirty;
                let profile = self.profile_unsaved();
                if profile && !plan {
                    // The profile's own review; the confirmation follows it.
                    self.profile_save_after = Some(ProfileNext::DeleteConfirm);
                    if !self.open_profile_save() {
                        self.profile_save_after = None;
                    }
                } else if plan {
                    // The plan review asks about a dirty profile first, so
                    // one Save choice carries both.
                    self.delete_after_save = true;
                    if !self.open_save() && self.profile_ask.is_none() && self.profile_save.is_none() {
                        self.delete_after_save = false;
                    }
                } else {
                    self.open_delete_confirm();
                }
            }
            DeleteClick::Delete => self.finish_delete(),
        }
    }

    /// The Rename button: ask about unsaved edits first (the Delete ask's
    /// step, with the same Save first), then the name box.
    fn open_rename(&mut self, kind: RenameKind) {
        if self.delete.is_some() || self.rename.is_some() || self.close_now {
            return;
        }
        self.rename_pending = Some(kind);
        if self.has_unsaved_edits() {
            self.delete = Some(DeleteState { step: DeleteStep::Unsaved });
        } else {
            self.open_delete_confirm();
        }
    }

    /// Show the name box for `kind`, with the current name selected.
    fn open_rename_box(&mut self, kind: RenameKind) {
        let current = match kind {
            RenameKind::Alignment => self.view.name.clone(),
            RenameKind::Profile => self.profile.as_ref().and_then(|p| p.shown()).map(str::to_owned).unwrap_or_default(),
        };
        if current.is_empty() {
            self.save_notice =
                Some(Notice::new(vec![ReviewLine::warning("There is no design profile shown to rename.")]));
            return;
        }
        self.rename = Some(RenameState { kind, text: current, error: None, focus: true });
    }

    /// Why `new` can't replace `old`, if it can't. Names become file names,
    /// so a leading '.', '/', '\\' and '=' are out; one already used by
    /// another alignment (or another profile of this alignment) is refused.
    fn rename_refusal(&self, kind: RenameKind, old: &str, new: &str) -> Option<String> {
        let what = match kind {
            RenameKind::Alignment => "alignment",
            RenameKind::Profile => "profile",
        };
        if new.is_empty() {
            return Some(format!("Type a name for the {what}."));
        }
        if new.starts_with('.') || new.contains(['/', '\\', '=']) {
            return Some("A name can't start with '.' or hold '/', '\\' or '='.".to_owned());
        }
        if new == old {
            return Some(format!("The {what} is already called '{old}'."));
        }
        let taken = match kind {
            RenameKind::Alignment => self.project.alignments().into_iter().filter_map(|a| a.name).collect::<Vec<_>>(),
            RenameKind::Profile => {
                self.profile.as_ref().map(|p| p.designs().to_vec()).unwrap_or_default()
            }
        };
        let others: Vec<&String> = taken.iter().filter(|n| !n.eq_ignore_ascii_case(old)).collect();
        if others.iter().any(|n| n.eq_ignore_ascii_case(new)) {
            let a = if what == "alignment" { "an" } else { "a" };
            return Some(format!("There is already {a} {what} named '{new}'."));
        }
        None
    }

    /// Rename through the version history, so Restore puts the old name
    /// back and the drawing OCS follows is moved without a command.
    fn finish_rename(&mut self) {
        let Some(state) = self.rename.take() else { return };
        let new = state.text.trim().to_owned();
        match state.kind {
            RenameKind::Alignment => {
                let old = self.view.name.clone();
                if let Some(error) = self.rename_refusal(state.kind, &old, &new) {
                    self.rename = Some(RenameState { error: Some(error), focus: true, ..state });
                    return;
                }
                match history::apply_rename_alignment(&self.project, &old, &new, RENAME_ALIGNMENT_HISTORY_LABEL) {
                    Ok(_) => {
                        self.save_notice = Some(Notice::new(vec![ReviewLine::plain(format!(
                            "Renamed '{old}' to '{new}'. Its profiles, sample lines, views and corridors follow."
                        ))]));
                        self.drag = None;
                        self.grip_press = false;
                        self.switch_alignment(&new);
                    }
                    Err(message) => {
                        self.rename = Some(RenameState { error: Some(message), focus: true, ..state });
                    }
                }
            }
            RenameKind::Profile => {
                let old = self.profile.as_ref().and_then(|p| p.shown()).map(str::to_owned).unwrap_or_default();
                if let Some(error) = self.rename_refusal(state.kind, &old, &new) {
                    self.rename = Some(RenameState { error: Some(error), focus: true, ..state });
                    return;
                }
                let alignment = self.view.name.clone();
                match history::apply_rename_profile(&self.project, &alignment, &old, &new, RENAME_PROFILE_HISTORY_LABEL) {
                    Ok(_) => {
                        if let Some(pane) = &mut self.profile {
                            pane.refresh(&self.project, &alignment);
                            pane.choose(&self.project, &new);
                        }
                        self.save_notice = Some(Notice::new(vec![ReviewLine::plain(format!(
                            "Renamed profile '{old}' to '{new}'. Corridors, views and profiles that follow it use the new name."
                        ))]));
                    }
                    Err(message) => {
                        self.rename = Some(RenameState { error: Some(message), focus: true, ..state });
                    }
                }
            }
        }
    }

    /// Draw the Rename name box. Enter renames, Esc cancels.
    fn rename_window(&mut self, ctx: &egui::Context) {
        let Some(state) = &self.rename else { return };
        let kind = state.kind;
        let old = match kind {
            RenameKind::Alignment => self.view.name.clone(),
            RenameKind::Profile => self.profile.as_ref().and_then(|p| p.shown()).map(str::to_owned).unwrap_or_default(),
        };
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.rename = None;
            return;
        }
        let dependents = match kind {
            RenameKind::Alignment => self.project.alignment_dependents(&old).summary(),
            RenameKind::Profile => Vec::new(),
        };
        let mut text = state.text.clone();
        let error = state.error.clone();
        let focus = state.focus;
        let (mut rename, mut cancel) = (false, false);
        egui::Modal::new(egui::Id::new("rename-box")).show(ctx, |ui| {
            ui.set_min_width(460.0);
            ui.set_max_width(640.0);
            let title = match kind {
                RenameKind::Alignment => format!("Rename '{old}'"),
                RenameKind::Profile => format!("Rename profile '{old}'"),
            };
            ui.label(ui_kit::dialog_title(title));
            ui.label(
                RichText::new(match kind {
                    RenameKind::Alignment => {
                        "The new name goes on the alignment, its profiles, sample lines, views and corridors, and on the drawing once OCS sees the change. Restore from the Save list puts the old name back."
                    }
                    RenameKind::Profile => {
                        "The new name goes on the profile, the profiles that follow it, the corridors and views that use it. Restore puts the old name back."
                    }
                })
                .size(theme::font::SMALL)
                .color(theme::TEXT_DIM),
            );
            ui.add_space(theme::space::MD);
            ui.label("New name");
            let response = ui.add(egui::TextEdit::singleline(&mut text).id(egui::Id::new(RENAME_BOX)).desired_width(f32::INFINITY));
            if focus {
                ui_kit::focus_selected(ui, &response, &text);
            }
            if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                rename = true;
            }
            if let Some(error) = &error {
                ui.add_space(theme::space::XS);
                ui.label(RichText::new(error).size(theme::font::SMALL).color(theme::WARNING));
            }
            if !dependents.is_empty() {
                ui.add_space(theme::space::SM);
                ui.label(RichText::new("Carried with it").size(theme::font::LABEL).strong());
                for line in &dependents {
                    ui.label(RichText::new(format!("• {line}")).size(theme::font::SMALL));
                }
            }
            ui.add_space(theme::space::LG);
            ui.horizontal(|ui| {
                if ui
                    .add(ui_kit::primary_button("Rename"))
                    .clicked()
                {
                    rename = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });
        if let Some(state) = &mut self.rename {
            if state.text != text {
                state.text = text;
                state.error = None;
            }
            state.focus = false;
        }
        if cancel {
            self.rename = None;
        } else if rename {
            self.finish_rename();
        }
    }

    /// Remove the alignment, as RD_ALIGNDELETE does, and move the window to
    /// another alignment or close it. The delete is a version-history save,
    /// so the drawing OCS follows is redrawn without a command.
    fn finish_delete(&mut self) {
        let name = self.view.name.clone();
        let result = history::apply_delete(&self.project, &name, DELETE_HISTORY_LABEL);
        self.delete = None;
        match result {
            Ok(recorded) => {
                let applied = &recorded.applied;
                let mut lines = vec![ReviewLine::plain(format!(
                    "Deleted '{name}' (kept in {}).",
                    applied.bin.display()
                ))];
                for child in &applied.unlinked {
                    lines.push(ReviewLine::plain(format!("Offset '{child}' no longer follows it.")));
                }
                self.save_notice = Some(Notice::new(lines));
                self.drag = None;
                self.grip_press = false;
                self.open_after_delete(&name);
            }
            Err(message) => {
                self.save_notice = Some(Notice::new(vec![ReviewLine::warning(format!(
                    "'{name}' was not deleted: {message}"
                ))]));
            }
        }
    }

    /// The window after a delete: another alignment in the project, or
    /// closed when there is none (or none opens).
    fn open_after_delete(&mut self, deleted: &str) {
        let names: Vec<String> = self.project.alignments().into_iter().filter_map(|a| a.name).collect();
        for name in names {
            if name.eq_ignore_ascii_case(deleted) {
                continue;
            }
            if self.view_for(&name).is_ok() {
                self.switch_alignment(&name);
                return;
            }
        }
        self.close_now = true;
    }

    /// Open another alignment in the window: its plan, a session the way a
    /// new window would open it, and the camera fitted to it. A target that
    /// does not build leaves the window on the current alignment.
    fn switch_alignment(&mut self, name: &str) {
        match self.view_for(name) {
            Ok(view) => self.apply_switch(name, view),
            Err(message) => self.cannot_open(name, &message),
        }
    }

    /// The plan a switch to `name` would show, or why it cannot open.
    fn view_for(&self, name: &str) -> Result<AlignmentView, String> {
        AlignmentView::build(&self.project, name, self.drawing_lines.as_deref())
    }

    /// Say that a switch target cannot be opened.
    fn cannot_open(&mut self, name: &str, message: &str) {
        self.save_notice = Some(Notice::new(vec![ReviewLine::warning(format!(
            "'{name}' cannot be opened for editing: {message}"
        ))]));
    }

    /// Make a plan built by [`Self::view_for`] the window's current
    /// alignment.
    fn apply_switch(&mut self, name: &str, view: AlignmentView) {
        self.view = view;
        self.note_view_warnings();
        self.background = None;
        self.selection = Selection::default();
        self.selected_pi = None;
        self.adding_pi = false;
        self.plan_curve_ask = None;
        self.plan_error = None;
        self.drag = None;
        self.grip_press = false;
        match self.project.alignment(name) {
            Ok(saved) => {
                self.data = saved.clone();
                let opened = edit_view::open(&saved, &self.view.name);
                self.apply_opened(opened);
            }
            Err(message) => {
                // The plan read the file a moment ago; a read that fails
                // now is a race, so say only what is known.
                self.session = None;
                self.choice = None;
                self.session_error = Some(format!("The alignment '{name}' cannot be read: {message}"));
            }
        }
        self.refresh_edited();
        self.reset_baseline();
        self.fit_requested = true;
        // The profile pane follows the alignment now open.
        let alignment = self.view.name.clone();
        self.refresh_profile(&alignment);
    }

    /// Take option C for an alignment that doesn't round-trip exactly: edit
    /// it as it is, rebuilding only around the edited part.
    fn start_editing_as_it_is(&mut self) {
        match edit_view::edit_as_it_is(&self.data) {
            Ok(session) => {
                self.session = Some(session);
                self.session_error = None;
                self.choice = None;
                self.drag = None;
                self.grip_press = false;
                self.refresh_edited();
            }
            Err(message) => {
                // The open-time check said this opens; keep the choice (and
                // with it any Rebuild as Tangent) reachable rather than
                // claiming the alignment is view-only.
                self.save_notice = Some(Notice::new(vec![ReviewLine::warning(format!(
                    "The alignment can't be edited as it is: {message}"
                ))]));
            }
        }
    }

    /// Keep an alignment that doesn't round-trip exactly view-only.
    fn stay_view_only(&mut self) {
        if let Some(choice) = self.choice.take() {
            self.session_error = Some(format!("{} View-only; no editing session was opened.", choice.reason));
        }
    }

    /// Open the Rebuild as Tangent preview for the alignment the open-time
    /// choice is about. The engine's refusal (a spiral, no reference lines)
    /// is shown in the tools panel and the choice stays open.
    pub fn start_tangent_rebuild(&mut self) {
        match tangent_view::Preview::open(&self.project, &self.data) {
            Ok(preview) => {
                self.tangent = Some(preview);
                self.save_notice = None;
                self.selection = Selection::default();
                self.background = None;
                self.fit_requested = true;
            }
            Err(message) => {
                self.save_notice = Some(Notice::new(vec![ReviewLine::warning(format!(
                    "The alignment cannot be rebuilt as tangent: {message}"
                ))]));
            }
        }
    }

    /// Close the tangent preview without writing; the open-time choice is
    /// still there.
    fn cancel_tangent(&mut self) {
        self.tangent = None;
    }

    /// Carry out the tangent preview's Save: a new alignment by default or
    /// the original when Replace is ticked. Replacing writes over the
    /// original's file, so an outside change to it is warned about first;
    /// saving under a new name touches no existing file. A refusal keeps
    /// the preview open with the reason.
    fn save_tangent(&mut self) {
        if self.tangent.is_none() {
            return;
        }
        // Writing a rebuild reopens the alignment in the window, which drops
        // the profile pane's edits.
        if self.ask_profile_unsaved(ProfileNext::TangentSave) {
            return;
        }
        let Some(preview) = &self.tangent else { return };
        if preview.replace && self.stored_file_changed() {
            self.conflict = Some(ConflictState {
                pending: PendingWrite::TangentReplace,
                alignment_changed: true,
                profile_changed: false,
            });
            return;
        }
        self.write_tangent();
    }

    /// Write the tangent preview's Save once the conflict check is past.
    fn write_tangent(&mut self) {
        let Some(preview) = &self.tangent else { return };
        let saved = match preview.save(&self.project) {
            Ok(saved) => saved,
            Err(message) => {
                if let Some(preview) = &mut self.tangent {
                    preview.error = Some(message);
                }
                return;
            }
        };
        let original = preview.original_name().to_owned();
        self.tangent = None;
        self.choice = None;
        self.drag = None;
        self.grip_press = false;
        let mut notice = save_view::notice(&saved.name, &saved.recorded.applied);
        let line = if saved.replaced {
            format!("Replaced '{original}' with its tangent rebuild.")
        } else {
            format!("Saved '{}' as a new alignment; '{original}' was not changed.", saved.name)
        };
        notice.lines.insert(1, ReviewLine::plain(line));
        self.save_notice = Some(notice);
        self.load_saved_alignment(&saved.name);
        self.fit_requested = true;
    }

    /// Reopen a saved alignment in the window: the plan from the project, the
    /// stored data and the editing session, keeping the camera and the layer
    /// toggles. Used after Save and after a tangent rebuild is written.
    /// Returns whether the alignment's data was read; a file that cannot be
    /// read leaves the old view and `session_error` says why.
    fn load_saved_alignment(&mut self, name: &str) -> bool {
        match AlignmentView::build(&self.project, name, self.drawing_lines.as_deref()) {
            Ok(view) => {
                self.view = view;
                self.note_view_warnings();
            }
            Err(message) => {
                if let Some(notice) = &mut self.save_notice {
                    notice.lines.push(ReviewLine::warning(format!(
                        "The plan could not be rebuilt from the saved project: {message}"
                    )));
                }
            }
        }
        let read = match self.project.alignment(name) {
            Ok(saved) => {
                self.data = saved.clone();
                let opened = edit_view::open(&saved, &self.view.name);
                self.apply_opened(opened);
                true
            }
            Err(message) => {
                self.session = None;
                // A restore can remove the alignment's file, so this is not
                // necessarily right after a save: say only what is known.
                self.choice = None;
                self.session_error =
                    Some(format!("The alignment '{name}' cannot be read back: {message}"));
                false
            }
        };
        self.reset_baseline();
        self.refresh_edited();
        let alignment = self.view.name.clone();
        self.refresh_profile(&alignment);
        read
    }

    /// Put the window in the state [`Opened`] describes.
    fn apply_opened(&mut self, opened: Opened) {
        // A different session (after a switch, load or restore) has its own
        // PIs: a selected index, a pending tool and a refusal no longer
        // describe it.
        self.selected_pi = None;
        self.adding_pi = false;
        self.plan_curve_ask = None;
        self.plan_error = None;
        match opened {
            Opened::Editing(session) => {
                self.session = Some(*session);
                self.session_error = None;
                self.choice = None;
            }
            Opened::Choice(choice) => {
                self.session = None;
                self.session_error = None;
                self.choice = Some(choice);
            }
            Opened::ViewOnly(message) => {
                self.session = None;
                self.choice = None;
                self.session_error = Some(message);
            }
        }
    }

    fn fit(&mut self, rect: egui::Rect) {
        // Frame the edited alignment alone; far-off background layers (the
        // project's points, say) would zoom it out. With no alignment
        // geometry, fall back to everything visible. The first open fits
        // through this same path. The tangent preview frames both geometries
        // so a large shift stays on screen.
        let bounds = match &self.tangent {
            Some(preview) => render::tangent_bounds(preview.old_strokes(), preview.new_strokes())
                .or_else(|| render::fit_bounds(&self.view, &self.visibility)),
            None => render::fit_bounds(&self.view, &self.visibility),
        };
        self.camera = Camera::fit_capped(bounds, rect, FIT_MARGIN);
        self.fit_size = rect.size();
        self.camera_touched = false;
    }

    fn title_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            // The window is named as the ribbon button that opens it; the
            // name follows the view (Edit Alignment, Edit Profile, or both).
            ui_kit::window_title(
                ui,
                match self.mode {
                    ViewMode::Plan => ui_kit::window_name::EDIT_ALIGNMENT,
                    ViewMode::Profile => ui_kit::window_name::EDIT_PROFILE,
                    ViewMode::Both => ui_kit::window_name::EDIT_BOTH,
                },
            );
            // The object switcher: this alignment, and the project's others.
            // Picking one runs the switch that Edit this runs: it asks about
            // unsaved edits first.
            let mut pick = None;
            let combo = egui::ComboBox::from_id_salt("alignment-switcher").selected_text(RichText::new(&self.view.name).color(theme::PRIMARY)).show_ui(ui, |ui| {
                for name in self.switch_names() {
                    if ui.selectable_label(name == self.view.name, &name).named(&format!("Switch to: {name}")).clicked() && name != self.view.name {
                        pick = Some(name);
                    }
                }
            });
            control::seen_value(combo.response, "Alignment", Kind::Button, || self.view.name.clone()).on_hover_text("Switch this window to another alignment of the project (asks about unsaved edits first)");
            if let Some(name) = pick {
                self.edit_this(&name);
            }
            ui.label(RichText::new(&self.project.name).size(theme::font::LABEL).color(theme::TEXT_DIM));
            ui.separator();
            {
                let response = ui.selectable_value(&mut self.mode, ViewMode::Plan, "Plan");
                let on = self.mode == ViewMode::Plan;
                control::seen_value(response, "Plan", Kind::Tab, || on.to_string());
            }
            {
                let response = ui.selectable_value(&mut self.mode, ViewMode::Profile, "Profile");
                let on = self.mode == ViewMode::Profile;
                control::seen_value(response, "Profile", Kind::Tab, || on.to_string());
            }
            {
                let response = ui.selectable_value(&mut self.mode, ViewMode::Both, "Both");
                let on = self.mode == ViewMode::Both;
                control::seen_value(response, "Both", Kind::Tab, || on.to_string());
            }
            // The alignment's other windows, under their ribbon names, in
            // the one Open menu every window has: no trip back to OCS for
            // a button and a "which alignment?".
            ui.separator();
            let has_corridor = !self.open_corridors().is_empty();
            if let Some(window) = ui_kit::open_menu(ui, &[crate::open_window::Sibling::Alignment, crate::open_window::Sibling::Profile], has_corridor) {
                self.open_sibling(window);
            }
            match &self.open_note {
                Some(Ok(done)) => {
                    ui.label(RichText::new(done).size(theme::font::SMALL).color(theme::TEXT_DIM));
                }
                Some(Err(why)) => {
                    ui.label(RichText::new(why).size(theme::font::SMALL).color(theme::WARNING));
                }
                None => {}
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if control::seen(ui.button("Close"), "Close", Kind::Button)
                    .on_hover_text("Closes the window; asks about unsaved edits")
                    .clicked()
                {
                    self.request_close();
                }
                if control::seen(ui.button("Fit (F)"), "Fit", Kind::Button).on_hover_text("Fit the view to the alignment (F)").clicked() {
                    if self.mode != ViewMode::Profile {
                        self.fit_requested = true;
                    }
                    if self.mode != ViewMode::Plan {
                        if let Some(profile) = &mut self.profile {
                            profile.request_fit();
                        }
                    }
                }
                if self.mode != ViewMode::Profile {
                    ui.label(
                        RichText::new(format!("{:.1} m / 100 px", render::metres_per_100px(self.camera.scale)))
                            .size(theme::font::SMALL)
                            .color(theme::TEXT_DIM),
                    );
                }
            });
        });
    }

    /// The project's alignments, this one included, for the title bar's
    /// switcher.
    fn switch_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.project.alignments().into_iter().filter_map(|a| a.name).collect();
        if !names.iter().any(|n| *n == self.view.name) {
            names.insert(0, self.view.name.clone());
        }
        names
    }

    /// The corridors on this alignment: what the Open menu's Edit Corridor
    /// can open.
    fn open_corridors(&self) -> Vec<String> {
        crate::open_window::corridors_on(&self.project, &self.view.name)
    }

    /// Open one of the alignment's other windows (the Open menu).
    fn open_sibling(&mut self, window: crate::open_window::Sibling) {
        let corridors = self.open_corridors();
        self.open_note = Some(crate::open_window::open_sibling(window, &self.project.dir, &self.view.name, corridors.first().map(String::as_str), None));
    }

    /// The window's one Save (its button, and Ctrl+S): the plan's review,
    /// which carries the profile's unsaved edits too; with no plan edits
    /// the profile's review carries the Save. Returns whether a review, a
    /// notice or an ask opened.
    fn save_all(&mut self) -> bool {
        if self.drag.is_some() {
            return false;
        }
        if self.dirty || self.session.is_some() && self.profile_unsaved() {
            return self.open_save();
        }
        if self.profile_unsaved() {
            return self.open_profile_save();
        }
        false
    }

    /// The action row over the plan canvas: Save, Undo, Redo, and More ▾
    /// with the rare and destructive ones (Restore…, Rebuild as Tangent,
    /// Rename alignment…, Delete alignment…).
    fn plan_action_row(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        let (can_undo, can_redo) =
            self.session.as_ref().map_or((false, false), |session| (session.can_undo(), session.can_redo()));
        let both = self.mode == ViewMode::Both;
        // One Save per window (2026-11-24): in Both, as in Plan, it writes
        // the alignment and the profile's unsaved edits through the one
        // review; the profile's row has no Save of its own there.
        let can_save = self.session.is_some() && (self.dirty || self.profile_unsaved()) && self.drag.is_none();
        let save_reason =
            if self.drag.is_some() { "Finish the grip drag first" } else { "No unsaved changes" };
        let mut undo = false;
        let mut redo = false;
        let mut save = false;
        let mut restore = false;
        let mut rebuild = false;
        let mut rename = false;
        let mut delete = false;
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center)),
            |ui| {
                save = ui
                    .add_enabled(can_save, egui::Button::new("Save"))
                    .on_hover_text("Review and save the alignment, and the profile's edits with it (Ctrl+S)")
                    .on_disabled_hover_text(save_reason)
                    .named("Save")
                    .clicked();
                undo = ui
                    .add_enabled(can_undo, egui::Button::new("Undo"))
                    .on_hover_text("Undo the last plan edit (Ctrl+Z)")
                    .on_disabled_hover_text("Nothing to undo")
                    .named("Undo")
                    .clicked();
                redo = ui
                    .add_enabled(can_redo, egui::Button::new("Redo"))
                    .on_hover_text("Redo (Ctrl+Y)")
                    .on_disabled_hover_text("Nothing to redo")
                    .named("Redo")
                    .clicked();
                // The tools sit with Save, Undo and Redo, not in the right
                // column between the lists.
                if self.session.is_some() && self.tangent.is_none() {
                    self.plan_tool_buttons(ui, both);
                    ui.separator();
                }
                // The rare and the destructive stay out of Save's row: one
                // menu, at the row's end.
                let can_act = self.drag.is_none();
                let more = crate::ui_kit::arrow_menu(ui, "More", |ui| {
                    restore = ui
                        .add_enabled(can_act, egui::Button::new("Restore…"))
                        .on_disabled_hover_text("Finish the grip drag first")
                        .on_hover_text("Goes back to how this alignment was before an earlier save")
                        .named("Restore…")
                        .clicked();
                    rebuild = ui
                        .add(egui::Button::new(REBUILD_LABEL))
                        .on_hover_text("Keeps the long straight lines, drops short leftover pieces and refits the curves between them so each one is tangent. Shows the old and the new first; works from the saved file")
                        .named("Rebuild as Tangent")
                        .clicked();
                    rename = ui
                        .add(egui::Button::new("Rename alignment…"))
                        .on_hover_text("Renames this alignment with everything that uses it")
                        .named("Rename alignment…")
                        .clicked();
                    delete = ui
                        .add(egui::Button::new("Delete alignment…"))
                        .on_hover_text("Removes this alignment from the project; asks first")
                        .named("Delete alignment…")
                        .clicked();
                    if restore || rebuild || rename || delete {
                        ui.close();
                    }
                });
                more.response.named("More").on_hover_text("Restore, Rebuild Curves, Rename and Delete");
            },
        );
        if undo {
            self.undo();
        }
        if redo {
            self.redo();
        }
        if save {
            self.save_all();
        }
        if restore {
            self.open_restore();
        }
        if rebuild {
            self.rebuild_tool();
        }
        if rename {
            self.open_rename(RenameKind::Alignment);
        }
        if delete {
            self.open_delete();
        }
    }

    /// The action row over the profile canvas: Save, Undo, Redo, Restore…,
    /// Rename profile… and Delete profile…. In Both it saves the profile
    /// alone; in Profile the one Save carries the alignment's hidden edits.
    fn profile_action_row(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        let plan_edits = self.mode == ViewMode::Profile && self.dirty;
        // In Both the window's one Save is on the plan's row.
        let both = self.mode == ViewMode::Both;
        let action = ui
            .scope_builder(
                egui::UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center)),
                |ui| {
                    self.profile.as_mut().map(|profile| {
                        // The PVI tools sit in this row while the profile can be edited.
                        let tools = profile.edit_session().is_some().then_some(both);
                        profile.action_buttons_with_tools(ui, plan_edits, !both, tools)
                    })
                },
            )
            .inner
            .unwrap_or_default();
        if action.save {
            self.save_all();
        }
        if action.restore {
            self.open_profile_restore();
        }
        if action.rename {
            self.open_rename(RenameKind::Profile);
        }
        if action.delete {
            self.open_profile_delete();
        }
    }

    /// Undo the session's last edit, or cancel an open grip preview.
    fn undo(&mut self) {
        let before = self.pis_now();
        if let Some(session) = &mut self.session {
            if self.drag.take().is_some() {
                session.cancel_drag();
            } else {
                session.undo();
            }
        }
        self.keep_pi_selection(&before);
        self.refresh_edited();
    }

    /// The session's PIs as they are now (none without a session).
    fn pis_now(&self) -> Vec<civil_engine::alignment::build::Pi> {
        self.session.as_ref().map(|s| s.pis().to_vec()).unwrap_or_default()
    }

    /// After an Undo or Redo: the selected PI stays selected while it is
    /// still there, followed to its new place in the list when a PI was
    /// added or removed before it ([`ui_kit::same_item`]); a PI that is
    /// gone leaves nothing selected, so no tool acts on a different PI.
    /// The Add curve ask closes: the step may have changed the PI's curve.
    fn keep_pi_selection(&mut self, before: &[civil_engine::alignment::build::Pi]) {
        self.selected_pi = ui_kit::same_item(before, &self.pis_now(), self.selected_pi, |a, b| a.point == b.point);
        self.plan_curve_ask = None;
    }

    /// Redo the last undone edit, or cancel an open grip preview.
    fn redo(&mut self) {
        let before = self.pis_now();
        if let Some(session) = &mut self.session {
            if self.drag.take().is_some() {
                session.cancel_drag();
            } else {
                session.redo();
            }
        }
        self.keep_pi_selection(&before);
        self.refresh_edited();
    }

    /// Open the Save review: the session's stored form, the engine's review
    /// of what the write changes and follows, and every changed element.
    /// When the profile pane has unsaved edits they go in the same Save, so
    /// the review lists both parts (item 8); a plan with nothing of its own
    /// to write leaves the whole Save to the profile's review. Reading the
    /// project writes nothing. True when the review opened.
    fn open_save(&mut self) -> bool {
        self.open_save_with(true)
    }

    /// `include_profile`: the window's one Save also writes the profile
    /// pane's unsaved edits (Plan and Profile modes, and the asks that save
    /// before switching, restoring or deleting).
    fn open_save_with(&mut self, include_profile: bool) -> bool {
        self.close_curve_asks();
        // Without a plan session there is no Save here: the profile's own
        // Save covers its edits.
        if self.session.is_none() {
            return false;
        }
        // The plan has no edits of its own: the profile's review carries the
        // Save, so nothing writes the alignment unnecessarily.
        if include_profile && !self.dirty && self.profile_unsaved() {
            return self.open_profile_save();
        }
        let Some(session) = &self.session else { return false };
        let data = match session.data() {
            Ok(data) => data,
            Err(message) => {
                self.save_notice = Some(Notice::new(vec![ReviewLine::warning(format!("The edit cannot be saved: {message}"))]));
                return false;
            }
        };
        let mode = session.mode();
        let changes = session.changed_elements();
        let profile = if include_profile { self.profile_part() } else { None };
        let review = match SaveReview::build(&self.project, &self.view.name, &data) {
            Ok(review) => review,
            Err(message) => {
                self.save_notice = Some(Notice::new(vec![ReviewLine::warning(format!(
                    "The save cannot be reviewed: {message}"
                ))]));
                return false;
            }
        };
        let profile_review = match &profile {
            Some(part) => match ProfileSaveReview::build(&self.project, &part.data) {
                Ok(review) => Some(review),
                Err(message) => {
                    self.save_notice = Some(Notice::new(vec![ReviewLine::warning(format!(
                        "The profile save cannot be reviewed: {message}"
                    ))]));
                    return false;
                }
            },
            None => None,
        };
        let dialog = match (&profile, profile_review) {
            (Some(part), Some(profile_review)) => {
                let pvi_changes = self
                    .profile
                    .as_ref()
                    .and_then(ProfilePane::edit_session)
                    .map(|session| session.changed_pvis())
                    .unwrap_or_default();
                save_view::both_dialog(
                    &self.project.dir,
                    &self.view.name,
                    &part.name,
                    &changes,
                    &review,
                    &pvi_changes,
                    &profile_review,
                )
            }
            _ => save_view::dialog(&self.project.dir, &self.view.name, &changes, &review),
        };
        self.save = Some(SaveState { data, mode, profile, dialog });
        true
    }

    /// The profile pane's unsaved edits as the profile part of a Save, or
    /// `None` when it has none (or has no editing session).
    fn profile_part(&self) -> Option<ProfilePart> {
        if !self.profile_unsaved() {
            return None;
        }
        let pane = self.profile.as_ref()?;
        let session = pane.edit_session()?;
        let name = pane.shown()?.to_owned();
        Some(ProfilePart { data: session.data(), name })
    }

    /// The plan session's unsaved edits as the plan part of a profile-side
    /// Save, or `None` when the plan has none or has no session.
    fn plan_part(&self) -> Option<PlanPart> {
        if !self.dirty {
            return None;
        }
        let session = self.session.as_ref()?;
        let data = session.data().ok()?;
        Some(PlanPart { data, mode: session.mode() })
    }

    /// Carry out the review's decision. Save writes and restarts the session
    /// from the saved data (empty undo stack), then shows what the save
    /// skipped; Cancel writes nothing. A refused write keeps the dialog open
    /// with the reason. If a file the save would write changed on disk since
    /// the window last read or wrote it, Save warns first and writes nothing
    /// until Overwrite is chosen. A profile part is written after the
    /// alignment, in the same history entry.
    fn finish_save(&mut self, decision: Decision) {
        if self.save.is_none() {
            return;
        }
        if decision == Decision::Save {
            let alignment_changed = self.stored_file_changed();
            let profile_changed = self
                .save
                .as_ref()
                .is_some_and(|state| state.profile.is_some())
                && self.profile.as_ref().is_some_and(|pane| pane.stored_file_changed(&self.project));
            if alignment_changed || profile_changed {
                let state = self.save.take().expect("checked above");
                self.conflict = Some(ConflictState {
                    pending: PendingWrite::Save(Box::new(state)),
                    alignment_changed,
                    profile_changed,
                });
                return;
            }
        }
        let mut state = self.save.take().expect("checked above");
        // The corridor ticks are stored before the write, which marks those
        // corridors out of date for the watcher to rebuild by their ticks.
        if decision == Decision::Save {
            if let Err(message) = state.dialog.store_corridor_ticks(&self.project.dir) {
                state.dialog.error = Some(message);
                self.save = Some(state);
                return;
            }
        }
        let profile_data = state.profile.as_ref().map(|part| &part.data);
        match save_view::decide(&self.project, &self.view.name, &state.data, profile_data, decision) {
            Ok(Some(recorded)) => {
                self.save_notice = Some(match (&recorded.applied.alignment, &recorded.applied.profile, &state.profile) {
                    (Some(alignment), Some(profile), Some(part)) => {
                        save_view::both_notice(&self.view.name, &part.name, alignment, profile)
                    }
                    (Some(alignment), _, _) => save_view::notice(&self.view.name, alignment),
                    (None, _, _) => Notice::new(vec![ReviewLine::warning("The save wrote nothing.")]),
                });
                self.drag = None;
                self.grip_press = false;
                // Restart from what the save wrote, not from the in-memory
                // edit, so the session and the project can't drift apart.
                self.restart_plan_after_save(state.mode, state.profile.is_some());
                // A save started from the Restore, switch or Delete ask
                // carries on once the write is done, so the user gets what
                // they asked for without starting over.
                if std::mem::take(&mut self.delete_after_save) {
                    self.open_delete_confirm();
                } else if let Some(name) = self.switch_after_save.take() {
                    self.switch_alignment(&name);
                } else if let Some(target) = self.restore_after_save.take() {
                    self.open_restore_list(target);
                }
            }
            Ok(None) => {
                self.restore_after_save = None;
                self.switch_after_save = None;
                self.delete_after_save = false;
            }
            Err(message) => {
                let mut state = state;
                let profile = state.profile.as_ref().map(|part| part.name.clone());
                state.dialog.error = Some(self.partial_save_error(&state.data, state.mode, profile.as_deref(), message));
                self.save = Some(state);
            }
        }
    }

    /// The error a Save that failed leaves in its review. A Save writes the
    /// alignment first and the profile after it, so a failure on the profile
    /// leaves the alignment written; a bare write error hides that. When the
    /// alignment part is on disk, the plan is restarted from what was written
    /// and the review says the alignment was saved.
    fn partial_save_error(&mut self, data: &AlignmentData, mode: RebuildMode, profile: Option<&str>, message: String) -> String {
        // The file is compared with the bytes the write would produce, not
        // with the data read back: a JSON round trip moves a float by an
        // ULP.
        let expected = AlignmentData { name: self.data.name.clone(), ..data.clone() };
        let Ok(text) = serde_json::to_string_pretty(&expected) else { return message };
        let written = std::fs::read_to_string(self.project.alignment_path(&self.view.name))
            .is_ok_and(|on_disk| on_disk == text);
        if !written {
            return message;
        }
        // The plan's edits are the file now. Restart the plan only: the
        // profile pane keeps its unsaved edits for the next Save.
        self.restart_plan_from_saved(mode);
        match profile {
            Some(name) => format!("The alignment '{}' was saved, but profile '{name}' was not: {message}", self.view.name),
            None => format!("The alignment '{}' was saved, but the rest of the save failed: {message}", self.view.name),
        }
    }

    /// Restart the plan from what a save wrote, keeping the session's
    /// rebuild mode: the stored data, a fresh session (empty undo stack), the
    /// whole plan rebuilt from the saved project (so offsets that followed
    /// show their new geometry), a clean conflict baseline and the profile
    /// pane re-read. Used after any Save that wrote the alignment, whichever
    /// view opened it.
    fn restart_plan_after_save(&mut self, mode: RebuildMode, profile_written: bool) {
        self.restart_plan_from_saved(mode);
        // The save may have re-sampled the alignment's ground profiles or
        // written a design profile, so a profile pane showing them reads the
        // project again. The plan row's Save in Both writes only the
        // alignment, so it must keep the profile's unsaved edits and re-read
        // just its ground.
        let alignment = self.view.name.clone();
        let keep_profile_edits =
            !profile_written && self.profile.as_ref().is_some_and(ProfilePane::has_unsaved);
        if let Some(profile) = &mut self.profile {
            if keep_profile_edits {
                profile.refresh_ground(&self.project, &alignment);
            } else {
                profile.refresh(&self.project, &alignment);
            }
        }
    }

    /// [`Self::restart_plan_after_save`]'s plan part, without re-reading the
    /// profile pane: a failed save leaves the profile's unsaved edits for the
    /// next Save.
    fn restart_plan_from_saved(&mut self, mode: RebuildMode) {
        match self.project.alignment(&self.view.name) {
            Ok(saved) => {
                self.data = saved.clone();
                match edit_view::reopen(&saved, mode) {
                    Ok(session) => {
                        self.session = Some(session);
                        self.session_error = None;
                    }
                    Err(message) => {
                        self.session = None;
                        self.session_error = Some(format!(
                            "'{}' was saved but cannot reopen for editing: {message}",
                            self.view.name
                        ));
                    }
                }
                // Rebuild the whole plan, not only the edited strokes, so the
                // background layers the save rewrote (an offset alignment,
                // say) show the saved geometry. The camera and the layer
                // toggles live outside the view and are kept as they were.
                match AlignmentView::build(&self.project, &self.view.name, self.drawing_lines.as_deref()) {
                    Ok(view) => {
                        self.view = view;
                        self.note_view_warnings();
                    }
                    Err(message) => {
                        if let Some(notice) = &mut self.save_notice {
                            notice.lines.push(ReviewLine::warning(format!(
                                "The plan could not be rebuilt from the saved project: {message}"
                            )));
                        }
                    }
                }
            }
            Err(message) => {
                self.session = None;
                self.session_error = Some(format!(
                    "'{}' was saved but cannot be read back: {message}",
                    self.view.name
                ));
            }
        }
        self.refresh_edited();
        // The window's own write is the new baseline: a later Save must not
        // warn about the change this save just made.
        self.reset_baseline();
    }

    /// Carry out the conflict warning's button.
    fn click_conflict(&mut self, click: ConflictClick) {
        let Some(state) = self.conflict.take() else { return };
        match (click, state.pending) {
            (ConflictClick::Overwrite, PendingWrite::Save(save)) => {
                // The outside change is accepted as what this write replaces.
                self.reset_baseline();
                if save.profile.is_some() {
                    if let Some(pane) = &mut self.profile {
                        pane.accept_stored(&self.project);
                    }
                }
                self.save = Some(*save);
                self.finish_save(Decision::Save);
            }
            (ConflictClick::Overwrite, PendingWrite::TangentReplace) => self.write_tangent(),
            (ConflictClick::Reload, PendingWrite::Save(_)) => {
                let name = self.view.name.clone();
                self.save = None;
                if state.alignment_changed {
                    let dropped = if state.profile_changed {
                        "the alignment's and the profile's unsaved edits were dropped"
                    } else {
                        "the unsaved edits were dropped"
                    };
                    self.reload_from_disk(&name, dropped);
                } else if state.profile_changed {
                    let shown = self.profile.as_ref().and_then(ProfilePane::shown).unwrap_or_default().to_owned();
                    if let Some(pane) = &mut self.profile {
                        pane.reload(&self.project);
                    }
                    self.save_notice = Some(Notice::new(vec![ReviewLine::plain(format!(
                        "Reloaded profile '{shown}' from the project; the unsaved edits were dropped."
                    ))]));
                }
                // The save was asked for to reach a Restore or a switch: the
                // edits are gone now, so carry on there as Discard would.
                if let Some(next) = self.switch_after_save.take() {
                    self.switch_alignment(&next);
                } else if let Some(target) = self.restore_after_save.take() {
                    self.open_restore_list(target);
                }
            }
            (ConflictClick::Reload, PendingWrite::TangentReplace) => {
                let name = self.view.name.clone();
                self.tangent = None;
                self.reload_from_disk(&name, "the tangent rebuild was dropped");
            }
            (ConflictClick::Cancel, PendingWrite::Save(save)) => {
                // Nothing is written; the review comes back so the user can
                // look at it again or cancel it.
                self.save = Some(*save);
            }
            (ConflictClick::Cancel, PendingWrite::TangentReplace) => {}
        }
    }

    /// Take the alignment's file as it is now, dropping what the window had
    /// unsaved. `dropped` completes the notice.
    fn reload_from_disk(&mut self, name: &str, dropped: &str) {
        self.drag = None;
        self.grip_press = false;
        self.save_notice = Some(Notice::new(vec![ReviewLine::plain(format!(
            "Reloaded '{name}' from the project; {dropped}."
        ))]));
        // A file that cannot be read is not a reload: say so in place of
        // the success line (the view keeps what it showed before).
        if !self.load_saved_alignment(name) {
            if let Some(notice) = &mut self.save_notice {
                let why = self.session_error.clone().unwrap_or_else(|| "its file cannot be read".to_owned());
                notice.lines[0] = ReviewLine::plain(format!("Could not reload '{name}': {why}"));
            }
        }
    }

    /// Open the alignment's Restore window from the Edit, Choice or view-only
    /// panel. Unsaved edits are asked about first, so a restore can't
    /// silently throw them away. With no saves there is nothing to restore,
    /// so the refusal comes before the ask and the edits are kept.
    pub fn open_restore(&mut self) {
        self.open_restore_for(RestoreTarget::Alignment);
    }

    /// Open the profile pane's Restore window: the saves that name the shown
    /// profile's file, newest first. The same ask and refusal rules apply.
    pub fn open_profile_restore(&mut self) {
        self.open_restore_for(RestoreTarget::Profile);
    }

    fn open_restore_for(&mut self, target: RestoreTarget) {
        // Check the saves before asking about unsaved edits: a Discard would
        // throw them away, and then there would be no list to show for it.
        if self.restore_saves(target).is_empty() {
            self.open_restore_list(target);
            return;
        }
        // A restore re-reads the project into the profile pane whichever
        // list it came from, so the profile's edits are asked about before
        // the window opens; the plan's own edits are asked about in the
        // window, as before.
        if self.ask_profile_unsaved(ProfileNext::Restore(target)) {
            return;
        }
        if self.dirty {
            self.restore = Some(RestoreState {
                target,
                step: RestoreStep::AskUnsaved,
                error: None,
                restored: None,
            });
            return;
        }
        self.open_restore_list(target);
    }

    /// The saves a Restore window lists: this alignment's, or the shown
    /// profile's (an alignment save that wrote its file counts for it too).
    fn restore_saves(&self, target: RestoreTarget) -> Vec<SaveManifest> {
        match target {
            RestoreTarget::Alignment => restore_view::saves_for(&self.project, &self.view.name),
            RestoreTarget::Profile => match self.profile.as_ref().and_then(ProfilePane::shown) {
                Some(profile) => profile_save_view::saves_for_shown_or_deleted(&self.project, &self.view.name, profile),
                None => profile_save_view::saves_touching_profiles(&self.project, &self.view.name),
            },
        }
    }

    /// The notice for a Restore window with nothing to list.
    fn nothing_to_restore(&self, target: RestoreTarget) -> String {
        match target {
            RestoreTarget::Alignment => format!("Nothing to restore: '{}' has no saves, and the project has no point saves.", self.view.name),
            RestoreTarget::Profile => match self.profile.as_ref().and_then(ProfilePane::shown) {
                Some(profile) => {
                    format!("Nothing to restore: profile '{profile}' on '{}' has no saves.", self.view.name)
                }
                None => format!("Nothing to restore: '{}' has no profile saves.", self.view.name),
            },
        }
    }

    /// List the target's saves, newest first. With no saves there is nothing
    /// to restore, which is a notice rather than an empty window.
    fn open_restore_list(&mut self, target: RestoreTarget) {
        let saves = self.restore_saves(target);
        if saves.is_empty() {
            self.restore = None;
            self.save_notice = Some(Notice::new(vec![ReviewLine::warning(self.nothing_to_restore(target))]));
            return;
        }
        self.restore =
            Some(RestoreState { target, step: RestoreStep::List(saves), error: None, restored: None });
    }

    /// Show what going back to before save `id` would change. Reading only.
    fn pick_restore(&mut self, id: &str) {
        let Some(state) = &mut self.restore else { return };
        match history::preview_restore(&self.project, id) {
            Ok(preview) => {
                state.step = RestoreStep::Preview(preview);
                state.error = None;
                state.restored = None;
            }
            Err(message) => state.error = Some(message),
        }
    }

    /// Discard the session's unsaved edits by reopening it from the stored
    /// data in the same mode, as Save does after writing.
    fn discard_edits(&mut self) {
        let Some(mode) = self.session.as_ref().map(EditSession::mode) else { return };
        match edit_view::reopen(&self.data, mode) {
            Ok(session) => {
                self.session = Some(session);
                self.session_error = None;
            }
            Err(message) => {
                self.session = None;
                self.session_error = Some(format!(
                    "The edits were discarded, but the stored alignment cannot reopen: {message}"
                ));
            }
        }
        self.drag = None;
        self.grip_press = false;
        self.refresh_edited();
    }

    /// Carry out the Restore preview: go back to before the save, restart
    /// the session from the restored data as Save does, and refresh the list
    /// (the restore is itself a save, so it is the newest entry). A save the
    /// project is already back to the state before is refused, which is
    /// shown as a notice.
    fn finish_restore(&mut self) {
        let Some(state) = &self.restore else { return };
        let target = state.target;
        let RestoreStep::Preview(preview) = &state.step else { return };
        let id = preview.save.id.clone();
        match history::restore(&self.project, &id) {
            Ok(applied) => {
                let name = self.view.name.clone();
                let restored = applied.restored.label.clone();
                self.save_notice = Some(restore_view::notice(&applied));
                self.drag = None;
                self.grip_press = false;
                // The restored data may have been saved in another mode; open
                // it the way a fresh window would. This also reopens the
                // profile pane's session from the restored files.
                self.load_saved_alignment(&name);
                self.restore = Some(RestoreState {
                    target,
                    step: RestoreStep::List(self.restore_saves(target)),
                    error: None,
                    restored: Some(restored),
                });
            }
            Err(message) if message.starts_with("Nothing to restore") => {
                self.restore = None;
                self.save_notice = Some(Notice::new(vec![ReviewLine::warning(message)]));
            }
            Err(message) => {
                if let Some(state) = &mut self.restore {
                    state.error = Some(message);
                }
            }
        }
    }

    /// Close the Restore window; nothing is written.
    fn cancel_restore(&mut self) {
        self.restore = None;
        self.restore_after_save = None;
    }

    /// Carry out the Restore window's button.
    fn click_restore(&mut self, click: RestoreClick) {
        match click {
            RestoreClick::SaveFirst => {
                let target = self.restore.take().map_or(RestoreTarget::Alignment, |state| state.target);
                self.restore_after_save = Some(target);
                if !self.open_save() {
                    self.restore_after_save = None;
                }
            }
            RestoreClick::Discard => {
                let target = self.restore.take().map_or(RestoreTarget::Alignment, |state| state.target);
                self.discard_edits();
                self.open_restore_list(target);
            }
            RestoreClick::Pick(id) => self.pick_restore(&id),
            RestoreClick::Restore => self.finish_restore(),
            RestoreClick::Cancel => self.cancel_restore(),
        }
    }

    /// Whether the profile pane has edits that a project re-read would drop.
    /// The pane keeps them when another canvas is shown, so the current
    /// canvas does not matter.
    fn profile_unsaved(&self) -> bool {
        self.profile.as_ref().is_some_and(ProfilePane::has_unsaved)
    }

    /// Ask about the profile pane's unsaved edits before `then` would drop
    /// them; true when the ask opened, so the caller must stop.
    fn ask_profile_unsaved(&mut self, then: ProfileNext) -> bool {
        if !self.profile_unsaved() {
            return false;
        }
        self.profile_ask = Some(ProfileAsk { then });
        true
    }

    /// Open the profile Save review for the design profile shown: the
    /// session's data, the engine's review of what the write changes, and
    /// every changed PVI. When the plan has unsaved edits they go in the
    /// same Save, so the review lists both parts (the asks and Plan or
    /// Profile mode); Both's profile row saves the profile alone. Reading
    /// the project writes nothing. True when the review opened.
    fn open_profile_save(&mut self) -> bool {
        self.open_profile_save_with(true)
    }

    fn open_profile_save_with(&mut self, include_plan: bool) -> bool {
        self.close_curve_asks();
        let Some(pane) = self.profile.as_ref() else { return false };
        let Some(session) = pane.edit_session() else { return false };
        let Some(profile) = pane.shown().map(str::to_owned) else { return false };
        let data = session.data();
        let changes = session.changed_pvis();
        let plan = if include_plan { self.plan_part() } else { None };
        let review = match ProfileSaveReview::build(&self.project, &data) {
            Ok(review) => review,
            Err(message) => {
                self.save_notice = Some(Notice::new(vec![ReviewLine::warning(format!(
                    "The profile save cannot be reviewed: {message}"
                ))]));
                return false;
            }
        };
        let plan_review = match &plan {
            Some(part) => match SaveReview::build(&self.project, &self.view.name, &part.data) {
                Ok(review) => Some(review),
                Err(message) => {
                    self.save_notice = Some(Notice::new(vec![ReviewLine::warning(format!(
                        "The alignment's save cannot be reviewed: {message}"
                    ))]));
                    return false;
                }
            },
            None => None,
        };
        let dialog = match (&plan, plan_review) {
            (Some(_), Some(plan_review)) => {
                let plan_changes =
                    self.session.as_ref().map(|session| session.changed_elements()).unwrap_or_default();
                save_view::both_dialog(&self.project.dir, &self.view.name, &profile, &plan_changes, &plan_review, &changes, &review)
            }
            _ => profile_save_view::dialog(&self.project.dir, &self.view.name, &profile, &changes, &review),
        };
        self.profile_save = Some(ProfileSaveState { data, plan, dialog });
        true
    }

    /// Open the profile Save review for the `--save-profile` screenshot
    /// flag, which has no button to press.
    pub fn start_profile_save(&mut self) -> bool {
        self.open_profile_save()
    }

    /// Carry out the profile review's decision. Save writes and re-reads the
    /// profile from the saved file (empty undo stack); Cancel writes
    /// nothing. A refused write keeps the dialog open with the reason. If a
    /// file the save would write changed on disk since the window last read
    /// or wrote it, Save warns first and writes nothing until Overwrite is
    /// chosen. A plan part is written before the profile, in the same
    /// history entry.
    fn finish_profile_save(&mut self, decision: profile_save_view::Decision) {
        let Some(state) = self.profile_save.take() else { return };
        if decision == profile_save_view::Decision::Save {
            let profile_changed = self.profile.as_ref().is_some_and(|pane| pane.stored_file_changed(&self.project));
            let alignment_changed = state.plan.is_some() && self.stored_file_changed();
            if profile_changed || alignment_changed {
                self.profile_conflict = Some(ProfileConflict {
                    pending: Box::new(state),
                    profile_changed,
                    alignment_changed,
                });
                return;
            }
        }
        let mut state = state;
        if decision == profile_save_view::Decision::Save {
            if let Err(message) = state.dialog.store_corridor_ticks(&self.project.dir) {
                state.dialog.error = Some(message);
                self.profile_save = Some(state);
                return;
            }
        }
        let result = match &state.plan {
            Some(plan) => profile_save_view::decide_with_alignment(
                &self.project,
                &self.view.name,
                &plan.data,
                &state.data,
                decision,
            ),
            None => profile_save_view::decide(&self.project, &state.data, decision),
        };
        match result {
            Ok(Some(recorded)) => {
                let mut notice = match (&recorded.applied.alignment, &recorded.applied.profile) {
                    (Some(alignment), Some(profile)) => {
                        save_view::both_notice(&self.view.name, &state.data.name, alignment, profile)
                    }
                    (_, Some(profile)) => profile_save_view::notice(&state.data.alignment, &state.data.name, profile),
                    (_, None) => Notice::new(vec![ReviewLine::warning("The save wrote nothing.")]),
                };
                // B5: a saved profile on a road with no corridor yet names
                // the step that follows, last in the notice.
                if recorded.applied.profile.is_some() {
                    notice.lines.extend(profile_save_view::next_line(!self.open_corridors().is_empty()));
                }
                self.save_notice = Some(notice);
                // A plan part writes the alignment too: restart the plan from
                // the saved file, which also re-reads the profile pane. A
                // profile-only save re-reads just the pane.
                match &state.plan {
                    Some(plan) => self.restart_plan_after_save(plan.mode, true),
                    None => {
                        if let Some(pane) = &mut self.profile {
                            pane.reload(&self.project);
                        }
                    }
                }
                // The design combo's ask: show the profile it asked for once
                // the edits are safe.
                if let Some(name) = self.profile_switch_after_save.take() {
                    if let Some(pane) = &mut self.profile {
                        pane.choose(&self.project, &name);
                    }
                }
                // The action whose Save first this was carries on. The
                // pane raises its re-read flag; the next frame follows the
                // plan's unsaved edits again like any other caller.
                if let Some(next) = self.profile_save_after.take() {
                    self.continue_profile(next);
                }
            }
            Ok(None) => {
                self.profile_switch_after_save = None;
                self.profile_save_after = None;
                self.switch_after_save = None;
                self.restore_after_save = None;
                self.delete_after_save = false;
            }
            Err(message) => {
                let mut state = state;
                let error = match &state.plan {
                    Some(plan) => self.partial_save_error(&plan.data, plan.mode, Some(&state.data.name), message),
                    None => message,
                };
                state.dialog.error = Some(error);
                self.profile_save = Some(state);
            }
        }
    }

    /// Carry out the profile conflict warning's button: Reload takes the
    /// file as it is and drops the window's edits, Overwrite writes the
    /// window's version, Cancel writes nothing. Reload carries on with
    /// whatever asked for the save, as Discard would.
    fn click_profile_conflict(&mut self, click: ConflictClick) {
        let Some(state) = self.profile_conflict.take() else { return };
        match click {
            ConflictClick::Overwrite => {
                if state.profile_changed {
                    if let Some(pane) = &mut self.profile {
                        pane.accept_stored(&self.project);
                    }
                }
                if state.alignment_changed {
                    self.reset_baseline();
                }
                self.profile_save = Some(*state.pending);
                self.finish_profile_save(profile_save_view::Decision::Save);
            }
            ConflictClick::Reload => {
                let shown = self.profile.as_ref().and_then(ProfilePane::shown).unwrap_or_default().to_owned();
                let name = self.view.name.clone();
                if state.profile_changed {
                    if let Some(pane) = &mut self.profile {
                        pane.reload(&self.project);
                    }
                }
                // Only the warnings the reload itself raises (background data
                // it could not read) go on in the notice, after its line.
                self.save_notice = None;
                let plan_read = !state.alignment_changed || self.load_saved_alignment(&name);
                // A damaged file is not a reload: say what could not be read
                // instead of claiming the project was reloaded.
                let profile_error = if state.profile_changed {
                    self.profile
                        .as_ref()
                        .filter(|pane| !pane.shown_view())
                        .map(|pane| pane.message().unwrap_or("its file cannot be read").to_owned())
                } else {
                    None
                };
                let what = match (state.alignment_changed, state.profile_changed) {
                    (true, true) => format!("'{name}' and profile '{shown}'"),
                    (true, false) => format!("'{name}'"),
                    (false, true) => format!("profile '{shown}'"),
                    (false, false) => "the project".to_owned(),
                };
                let text = if !plan_read {
                    let why = self.session_error.clone().unwrap_or_else(|| "its file cannot be read".to_owned());
                    format!("Could not reload '{name}': {why}")
                } else if let Some(error) = profile_error {
                    format!("Could not reload profile '{shown}': {error}. The unsaved edits were dropped.")
                } else {
                    format!("Reloaded {what} from the project; the unsaved edits were dropped.")
                };
                let mut lines = vec![ReviewLine::plain(text)];
                if let Some(warned) = self.save_notice.take() {
                    lines.extend(warned.lines);
                }
                self.save_notice = Some(Notice::new(lines));
                if let Some(next) = self.profile_switch_after_save.take() {
                    if let Some(pane) = &mut self.profile {
                        pane.choose(&self.project, &next);
                    }
                }
                if let Some(next) = self.profile_save_after.take() {
                    self.continue_profile(next);
                }
            }
            ConflictClick::Cancel => {
                // Nothing is written; the review comes back.
                self.profile_save = Some(*state.pending);
            }
        }
    }

    /// Carry out the profile unsaved-edits ask's button.
    fn click_profile_ask(&mut self, click: ProfileAskClick) {
        let Some(state) = self.profile_ask.take() else { return };
        match click {
            ProfileAskClick::SaveFirst => {
                self.profile_save_after = Some(state.then);
                if !self.open_profile_save() {
                    self.profile_save_after = None;
                    self.switch_after_save = None;
                    self.restore_after_save = None;
                    self.delete_after_save = false;
                }
            }
            ProfileAskClick::Discard => {
                // Re-read the profile as the project holds it, dropping the
                // edits, then carry on.
                if let Some(pane) = &mut self.profile {
                    pane.reload(&self.project);
                }
                self.continue_profile(state.then);
            }
            ProfileAskClick::Cancel => {
                self.switch_after_save = None;
                self.restore_after_save = None;
                self.delete_after_save = false;
            }
        }
    }

    /// Carry on with the action the profile's unsaved edits were asked
    /// about, now that they are saved or discarded.
    fn continue_profile(&mut self, next: ProfileNext) {
        match next {
            ProfileNext::EditThis(name) => self.edit_this(&name),
            ProfileNext::Restore(target) => self.open_restore_for(target),
            ProfileNext::TangentSave => self.save_tangent(),
            ProfileNext::DeleteConfirm => self.open_delete_confirm(),
        }
    }

    fn keyboard(&mut self, ui: &egui::Ui) {
        // Which half was selected in last: a PVI newly selected since the
        // last frame makes the profile the Delete key's target in Both.
        let pvi = self.profile.as_ref().and_then(ProfilePane::selected_pvi_index);
        if pvi != self.seen_pvi {
            self.seen_pvi = pvi;
            if pvi.is_some() {
                self.pvi_selected_last = true;
            }
        }
        // The Save review, the Restore window, the switch ask and the
        // conflict warning show a state of the project. Undo or redo behind
        // them would move the window away from what is being shown, so the
        // shortcuts wait until they close.
        if self.save.is_some()
            || self.restore.is_some()
            || self.switch.is_some()
            || self.delete.is_some()
            || self.rename.is_some()
            || self.conflict.is_some()
            || self.profile_save.is_some()
            || self.profile_conflict.is_some()
            || self.profile_ask.is_some()
            || self.close_ask
        {
            return;
        }
        // The profile pane's own Choice and unsaved-edits ask are the same:
        // undo behind them would move the window away from what they show.
        // A pane the window no longer shows has no ask on screen.
        if self.mode.has_profile() && self.profile.as_ref().is_some_and(ProfilePane::has_modal) {
            return;
        }
        // Escape closes the tangent preview, as Cancel would; nothing is
        // written.
        if self.tangent.is_some() && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.cancel_tangent();
            return;
        }
        // Escape also cancels the Add PI tool and the Add curve ask, as the
        // strip over the plan says.
        if (self.adding_pi || self.plan_curve_ask.is_some()) && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.adding_pi = false;
            self.plan_curve_ask = None;
            self.plan_strip.clear();
            self.plan_error = None;
            return;
        }
        let (undo, redo, save, delete) = ui.input(|input| {
            (
                input.modifiers.command && !input.modifiers.shift && input.key_pressed(egui::Key::Z),
                input.modifiers.command && (input.key_pressed(egui::Key::Y) || input.modifiers.shift && input.key_pressed(egui::Key::Z)),
                input.modifiers.command && input.key_pressed(egui::Key::S),
                input.modifiers.is_none() && input.key_pressed(egui::Key::Delete),
            )
        });
        // Ctrl+S is the window's one Save, whatever the view.
        if save {
            self.save_all();
            return;
        }
        // Delete removes the selected PI (plan) or PVI (profile), as their
        // buttons do; in Both, the one selected last. Never while a text
        // field has the keyboard.
        if delete && ui_kit::plain_keys_allowed(ui.ctx()) {
            let on_profile = self.mode == ViewMode::Profile || (self.mode == ViewMode::Both && self.pvi_selected_last && pvi.is_some());
            if on_profile {
                if let Some(profile) = &mut self.profile {
                    profile.delete_selected_pvi();
                }
            } else if self.selected_pi.is_some() && self.delete_pi_disabled().is_none() {
                self.delete_selected_pi();
            }
            return;
        }
        // The profile view's session takes the shortcuts while it is the
        // only canvas; Both keeps them on the plan, whose tools panel sits
        // first, and the profile's Undo and Redo buttons are always there.
        if self.mode == ViewMode::Profile {
            if let Some(profile) = &mut self.profile {
                if undo {
                    profile.undo();
                }
                if redo {
                    profile.redo();
                }
            }
        } else {
            if undo {
                self.undo();
            }
            if redo {
                self.redo();
            }
        }
    }

    /// A primary drag that starts on a grip grabs it. The hit test uses the
    /// position where the press began, not where the pointer reached the
    /// drag threshold, so a grip is grabbed under the press.
    fn start_grip_drag(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        let Some(origin) = ui.input(|input| input.pointer.press_origin()) else { return };
        let Some(grip) = selection::grip_hit_test(&self.grips, &self.camera, rect, origin, selection::GRIP_TOLERANCE)
        else {
            return;
        };
        self.drag = Some(GripDrag { grip, pointer: origin, values: None, error: None });
        self.grip_press = true;
    }

    /// Preview the grabbed grip at the pointer's world position and keep
    /// its live values (or the refusal) for the readout.
    fn update_grip_drag(&mut self, response: &egui::Response, rect: egui::Rect) {
        let Some(drag) = &self.drag else { return };
        let Some(pointer) = response.interact_pointer_pos() else { return };
        let grip = drag.grip;
        let to = self.camera.screen_to_world(pointer, rect);
        let result = self.session.as_mut().map(|session| session.drag(grip, to));
        if let Some(drag) = &mut self.drag {
            drag.pointer = pointer;
        }
        self.note_grip_drag(result);
        self.refresh_edited();
    }

    /// Keep a grip drag's live values, or its refusal, for the readout. A
    /// refused drag changes nothing: the preview stays where the last
    /// accepted drag left it, and the message is shown beside the pointer.
    fn note_grip_drag(&mut self, result: Option<Result<GripValues, String>>) {
        let Some(drag) = &mut self.drag else { return };
        match result {
            Some(Ok(values)) => {
                drag.values = Some(values);
                drag.error = None;
            }
            Some(Err(error)) => {
                drag.values = None;
                drag.error = Some(error);
            }
            None => {}
        }
    }

    fn canvas_input(&mut self, response: &egui::Response, rect: egui::Rect, ui: &egui::Ui) {
        // F fits; not while a text field has the keyboard (an F typed in a
        // name must not move the view).
        if self.fit_requested || (ui_kit::plain_keys_allowed(ui.ctx()) && ui.input(|i| i.modifiers.is_none() && i.key_pressed(egui::Key::F))) {
            self.fit_requested = false;
            self.fit(rect);
        }
        // The tangent preview has no grips and nothing selectable: the plan
        // pans and zooms only.
        let previewing = self.tangent.is_some();
        // A press that begins on the Labels box belongs to the box: it
        // grabs no grip and pans nothing, even with a tool waiting.
        let press_on_labels = ui
            .input(|input| input.pointer.press_origin())
            .is_some_and(|origin| labels_toggle::rect(rect).contains(origin));
        if !previewing && !press_on_labels && response.drag_started_by(egui::PointerButton::Primary) {
            self.start_grip_drag(ui, rect);
        }
        let gripping = !previewing && self.drag.is_some();
        // A press that grabbed a grip never pans, even after undo cancelled
        // the preview while the button is still held.
        if !press_on_labels
            && (response.dragged_by(egui::PointerButton::Middle)
                || (response.dragged_by(egui::PointerButton::Primary) && !self.grip_press))
        {
            self.camera.pan(response.drag_delta());
            self.camera_touched = true;
        }
        if gripping && response.dragged_by(egui::PointerButton::Primary) {
            self.update_grip_drag(response, rect);
        }
        // Releasing the button commits the preview as one undo step.
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            self.grip_press = false;
            if self.drag.take().is_some() {
                if let Some(session) = &mut self.session {
                    session.commit_drag();
                }
                self.refresh_edited();
            }
        }
        // One wheel notch is about 50 points: exp(0.2) ≈ 22% per notch.
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta().y);
            if scroll != 0.0 {
                if let Some(pointer) = response.hover_pos() {
                    self.camera.zoom_at(pointer, (scroll as f64 * 0.004).exp(), rect);
                    self.camera_touched = true;
                }
            }
        }
        // A click (not a drag) runs the pending tool, selects a PI by its
        // grip, selects the element stroke under it, or selects a
        // background alignment to offer 'Edit this'; empty space clears.
        if !previewing && response.clicked() {
            if let Some(pointer) = response.interact_pointer_pos() {
                self.canvas_click(pointer, rect);
            }
        }
    }

    /// Point the PI tools at `index`, or at no PI. The Add curve ask
    /// belongs to the PI selected when it opened: a different selection
    /// (including none) closes it, so a typed radius never lands on another
    /// PI or replaces an existing curve's radius.
    fn select_pi(&mut self, index: Option<usize>) {
        if self.selected_pi != index {
            self.plan_curve_ask = None;
        }
        if index.is_some() {
            self.pvi_selected_last = false;
        }
        self.selected_pi = index;
    }

    /// A click on the plan: place the pending Add PI, select a PI from one
    /// of its grips, or select the element or background alignment under
    /// the pointer.
    fn canvas_click(&mut self, pointer: egui::Pos2, rect: egui::Rect) {
        // A click on the Labels box belongs to the box, not to the plan: it
        // picks nothing and places no PI, even with Add PI waiting.
        if labels_toggle::rect(rect).contains(pointer) {
            return;
        }
        if self.adding_pi {
            self.place_added_pi(pointer, rect);
            return;
        }
        if let Some(index) =
            selection::pi_grip_hit_test(&self.grips, &self.camera, rect, pointer, selection::GRIP_TOLERANCE)
        {
            self.select_pi(Some(index));
            self.selection = Selection::default();
            self.background = None;
            return;
        }
        self.select_pi(None);
        let hit = selection::hit_test(&self.view, &self.camera, rect, pointer, selection::PICK_TOLERANCE);
        let other = if hit.is_none() && self.visibility.other_alignments {
            selection::other_alignment_hit_test(&self.view, &self.camera, rect, pointer, selection::PICK_TOLERANCE)
        } else {
            None
        };
        if hit.is_some() {
            self.selection.select_canvas(hit);
            self.background = None;
        } else if let Some(name) = other {
            self.selection = Selection::default();
            self.background = Some(name.to_owned());
        } else {
            self.selection.select_canvas(None);
            self.background = None;
        }
    }

    /// The Add PI tool's click: put a PI on the leg nearest the pointer, or,
    /// away from every leg and past the first or the last PI, append one
    /// there, so the alignment is lengthened in one click (B24). A click
    /// beside the alignment says so and leaves the tool waiting for
    /// another click.
    fn place_added_pi(&mut self, pointer: egui::Pos2, rect: egui::Rect) {
        let world = self.camera.screen_to_world(pointer, rect);
        let (placed, past) = match &self.session {
            Some(session) => {
                let leg = selection::leg_hit_test(session.pis(), &self.camera, rect, pointer, selection::LEG_TOLERANCE);
                // A click on an end's grip is on the alignment, not past it.
                let on_grip = selection::pi_grip_hit_test(&self.grips, &self.camera, rect, pointer, selection::GRIP_TOLERANCE).is_some();
                (leg, if leg.is_none() && !on_grip { civil_engine::edit_session::past_end(session.pis(), world) } else { None })
            }
            None => {
                self.adding_pi = false;
                return;
            }
        };
        let session = self.session.as_mut().expect("a session was just read");
        let result = match (placed, past) {
            (Some((leg, at)), _) => session.add_pi(leg, at),
            (None, Some(at_start)) => session.extend(at_start, world),
            (None, None) => {
                // A miss: the strip over the plan says so in amber for two
                // seconds. No box, no Dismiss; the tool is still armed.
                self.plan_strip.miss(ADD_PI_MISS);
                return;
            }
        };
        match result {
            Ok(index) => {
                self.select_pi(Some(index));
                self.selection = Selection::default();
                self.background = None;
                self.plan_error = None;
            }
            Err(message) => self.plan_error = Some(message),
        }
        self.adding_pi = false;
        self.refresh_edited();
    }

    /// The side column's content for the mode: the plan's background, layers
    /// and PI tools; the profile's related-profile picker and PVI tools; or
    /// both in Both. Save, Undo, Redo and the other actions sit in the action
    /// row over each canvas, not here.
    fn tools_panel(&mut self, ui: &mut egui::Ui) {
        match self.mode {
            ViewMode::Plan => self.plan_side_panel(ui),
            ViewMode::Profile => self.profile_side_panel(ui),
            ViewMode::Both => self.both_side_panel(ui),
        }
    }

    /// The Background alignment picker: the plan's other alignments, then
    /// Edit this. A plan click still selects one too.
    fn background_section(&mut self, ui: &mut egui::Ui) {
        ui.label(ui_kit::heading("Background alignment"));
        let mut names: Vec<String> = Vec::new();
        for layer in &self.view.layers {
            if let civil_engine::view::Layer::OtherAlignment { name, .. } = layer {
                if !names.iter().any(|known| known == name) {
                    names.push(name.clone());
                }
            }
        }
        // A background a save or a switch left behind is dropped, and the
        // first one stands selected, as the layout draws the picker: Edit
        // this is ready without a click first.
        if self.background.as_ref().is_some_and(|name| !names.iter().any(|known| known == name)) {
            self.background = None;
        }
        if self.background.is_none() {
            self.background = names.first().cloned();
        }
        let shown = match &self.background {
            Some(name) => name.clone(),
            None => "None".to_owned(),
        };
        let mut pick = None;
        let combo = egui::ComboBox::from_id_salt("background-alignment")
            .selected_text(shown.clone())
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for name in &names {
                    if ui
                        .selectable_label(self.background.as_deref() == Some(name.as_str()), name)
                        .named(&format!("Background: {name}"))
                        .clicked()
                    {
                        pick = Some(name.clone());
                    }
                }
            });
        control::seen_value(combo.response, "Background alignment", Kind::Button, || shown);
        if let Some(name) = pick {
            self.background = Some(name);
        }
        let background = self.background.clone();
        let can_edit = background
            .as_ref()
            .is_some_and(|name| !name.eq_ignore_ascii_case(&self.view.name));
        let reason = if self.background.is_none() {
            "Click an alignment on the plan or pick one above"
        } else {
            "This is the alignment the window edits"
        };
        if ui
            .add_enabled(can_edit, egui::Button::new(SWITCH_LABEL).min_size(egui::vec2(ui.available_width(), 0.0)))
            .on_disabled_hover_text(reason)
            .on_hover_text("Switches the window to editing this alignment")
            .named("Edit this")
            .clicked()
        {
            if let Some(name) = background {
                self.edit_this(&name);
            }
        }
    }

    /// The plan's Layers checkboxes.
    fn layers_section(&mut self, ui: &mut egui::Ui) {
        ui.label(ui_kit::heading("Layers"));
        let on = self.visibility.contours;
        control::seen_value(ui.checkbox(&mut self.visibility.contours, "Contours"), "Layer: Contours", Kind::Button, || on.to_string());
        let on = self.visibility.points;
        control::seen_value(ui.checkbox(&mut self.visibility.points, "Points"), "Layer: Points", Kind::Button, || on.to_string());
        let on = self.visibility.drawing_lines;
        control::seen_value(ui.checkbox(&mut self.visibility.drawing_lines, "Drawing lines"), "Layer: Drawing lines", Kind::Button, || on.to_string());
        let on = self.visibility.other_alignments;
        control::seen_value(ui.checkbox(&mut self.visibility.other_alignments, "Other alignments"), "Layer: Other alignments", Kind::Button, || on.to_string());
        self.aerial.ui(ui, &self.view, render::edited_bounds(&self.view));
    }

    /// The window's last save or tool notice, when there is one.
    fn notice_panel(&mut self, ui: &mut egui::Ui) {
        let mut dismiss = false;
        if let Some(notice) = &self.save_notice {
            dismiss = notice.show(ui);
        }
        if dismiss {
            self.save_notice = None;
        }
        if self.save_notice.is_some() {
            ui.add_space(theme::space::XS);
        }
    }

    fn plan_side_panel(&mut self, ui: &mut egui::Ui) {
        self.background_section(ui);
        ui.add_space(theme::space::XS);
        self.layers_section(ui);
        ui.add_space(theme::space::XS);
        self.warnings_panel(ui);
        ui.separator();
        self.notice_panel(ui);
        if self.session.is_some() {
            self.plan_tools(ui, false);
        } else if let Some(choice) = self.choice.clone() {
            self.choice_panel(ui, &choice);
        } else if let Some(message) = self.session_error.clone() {
            self.session_error_panel(ui, &message);
        }
    }

    fn both_side_panel(&mut self, ui: &mut egui::Ui) {
        self.background_section(ui);
        ui.add_space(theme::space::XS);
        self.layers_section(ui);
        ui.add_space(theme::space::XS);
        self.warnings_panel(ui);
        ui.separator();
        self.notice_panel(ui);
        if self.session.is_some() {
            self.plan_tools(ui, true);
        } else if let Some(choice) = self.choice.clone() {
            self.choice_panel(ui, &choice);
        } else if let Some(message) = self.session_error.clone() {
            self.session_error_panel(ui, &message);
        }
        ui.separator();
        // The related-profiles picker has no home in the Both mockup; it
        // sits above the vertical tools so a design profile can still be
        // switched here.
        if let Some(profile) = &mut self.profile {
            profile.design_combo(ui, &self.project);
        }
        self.profile_tools_panel(ui, true);
    }

    fn profile_side_panel(&mut self, ui: &mut egui::Ui) {
        // The dropdown's own heading (`Profile`) heads the column.
        if let Some(profile) = &mut self.profile {
            profile.design_combo(ui, &self.project);
        }
        ui.separator();
        self.notice_panel(ui);
        self.profile_tools_panel(ui, false);
    }

    /// The profile pane's side controls; `both` gives the Both window's
    /// group name and button names.
    fn profile_tools_panel(&mut self, ui: &mut egui::Ui, both: bool) {
        let editable = self.profile.as_ref().is_some_and(|pane| pane.edit_session().is_some());
        if let Some(profile) = &mut self.profile {
            profile.message_panel(ui);
            if editable {
                profile.pvi_tools(ui, both);
            }
        }
    }

    /// The open-time choice for an alignment that doesn't round trip: edit
    /// as it is, Rebuild as Tangent, or stay view-only.
    fn choice_panel(&mut self, ui: &mut egui::Ui, choice: &edit_view::Choice) {
        theme::notice_frame()
            .show(ui, |ui| {
                ui.label(RichText::new(&choice.reason).size(theme::font::SMALL).color(theme::WARNING));
            });
        ui.add_space(theme::space::SM);
        ui.label(RichText::new("Choose how to open it:").size(theme::font::SMALL).strong());
        let mut edit = false;
        let mut tangent = false;
        let mut view_only = false;
        if choice.edit_as_is {
            if ui.button("Edit as it is").named("Edit as it is").clicked() {
                edit = true;
            }
            ui.label(
                RichText::new("Rebuilds only around the edited part; a moved curve turns onto the new legs.")
                    .size(theme::font::TINY)
                    .color(theme::TEXT_DIM),
            );
        }
        if choice.tangent {
            if ui.button(REBUILD_LABEL).named("Choice: Rebuild as Tangent").clicked() {
                tangent = true;
            }
            ui.label(
                RichText::new("Previews old and new; saves as a new alignment unless told to replace.")
                    .size(theme::font::TINY)
                    .color(theme::TEXT_DIM),
            );
        }
        if ui.button("Stay view-only").named("Stay view-only").clicked() {
            view_only = true;
        }
        if edit {
            self.start_editing_as_it_is();
        }
        if tangent {
            self.start_tangent_rebuild();
        }
        if view_only {
            self.stay_view_only();
        }
    }

    /// A view-only alignment: why, and nothing to edit.
    fn session_error_panel(&mut self, ui: &mut egui::Ui, message: &str) {
        theme::notice_frame()
            .show(ui, |ui| {
                ui.label(RichText::new(message).size(theme::font::SMALL).color(theme::WARNING));
            });
    }

    /// The profile Delete button: name what uses the shown design profile
    /// and ask before removing it.
    fn open_profile_delete(&mut self) {
        let Some(name) = self.profile.as_ref().and_then(ProfilePane::shown).map(str::to_owned) else {
            return;
        };
        let dependents = self.project.profile_dependents(&self.view.name, &name);
        self.profile_delete = Some(ProfileDeleteState { name, dependents });
    }

    /// Remove the shown design profile, as RD_PROFILEDELETE does, through
    /// the version history: Restore puts it back, and a version-history
    /// watcher redraws the profile views that showed it. The pane re-reads
    /// the project afterwards, so it shows another design profile or the
    /// ground alone.
    fn finish_profile_delete(&mut self) {
        let Some(state) = self.profile_delete.take() else {
            return;
        };
        let result = history::apply_profile_delete(&self.project, &self.view.name, &state.name, PROFILE_DELETE_HISTORY_LABEL);
        match result {
            Ok(recorded) => {
                let applied = &recorded.applied;
                let mut lines = vec![ReviewLine::plain(format!(
                    "Deleted profile '{}' (kept in {}).",
                    applied.name,
                    applied.bin.display()
                ))];
                for child in &applied.unlinked {
                    lines.push(ReviewLine::plain(format!("Offset profile '{child}' no longer follows it.")));
                }
                self.save_notice = Some(Notice::new(lines));
                self.profile = Some(ProfilePane::open(&self.project, &self.view.name));
            }
            Err(message) => {
                self.save_notice = Some(Notice::new(vec![ReviewLine::warning(format!(
                    "Profile '{}' was not deleted: {message}",
                    state.name
                ))]));
            }
        }
    }

    /// The plan's PI tools, in the row over the plan beside Save, Undo and
    /// Redo (they were in the right column, between the lists): Add PI
    /// (click a leg; filled while it is on), Delete PI, Add curve and Remove
    /// curve on the selected PI. Each is one undo step and none writes the
    /// project; only Save does that. `both` gives the Both window's longer
    /// curve names.
    fn plan_tool_buttons(&mut self, ui: &mut egui::Ui, both: bool) {
        ui.separator();
        let add = ui
            .add(egui::Button::new("Add PI").selected(self.adding_pi))
            .on_hover_text("Places one where you click a leg, or past an end to lengthen the alignment (Esc cancels); click a PI's grip to select it for the other tools")
            .named("Add PI");
        if add.clicked() {
            self.adding_pi = !self.adding_pi;
            self.plan_curve_ask = None;
            self.plan_strip.clear();
            self.plan_error = None;
        }
        let delete_reason = self.delete_pi_disabled();
        let delete = ui
            .add_enabled(delete_reason.is_none(), egui::Button::new("Delete PI"))
            .on_hover_text("Deletes the selected PI (Delete)")
            .on_disabled_hover_text(delete_reason.unwrap_or_default())
            .named("Delete PI")
            .clicked();
        // The curve tools say why they can't run while disabled, rather
        // than leaving a grey button with no explanation. Both mode names
        // them after the horizontal alignment.
        let add_reason = self.add_curve_disabled();
        let remove_reason = self.remove_curve_disabled();
        let (add_name, remove_name) = if both { ("Add horizontal curve", "Remove horizontal curve") } else { ("Add curve", "Remove curve") };
        let ask_curve = ui
            .add_enabled(add_reason.is_none(), egui::Button::new(add_name).selected(self.plan_curve_ask.is_some()))
            .on_disabled_hover_text(add_reason.unwrap_or_default())
            .on_hover_text("Asks for a radius, here in this row")
            .named(add_name)
            .clicked();
        // The ask sits beside the button that opened it: Enter adds, Esc
        // cancels (the strip over the plan says so).
        let mut add_typed = false;
        let mut cancel_typed = false;
        if let Some(ask) = &mut self.plan_curve_ask {
            ui.label(RichText::new("Radius").size(theme::font::SMALL));
            let field = ui.add(
                egui::TextEdit::singleline(&mut ask.radius)
                    .id(egui::Id::new(PLAN_CURVE_FIELD))
                    .desired_width(60.0)
                    .hint_text("m"),
            );
            let entered = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            let text = ask.radius.clone();
            control::seen_value(field, "Curve radius (m)", Kind::Field, || text);
            add_typed = ui.button("Add").named("Curve ask: Add").on_hover_text("Enter").clicked() || entered;
            cancel_typed = ui.button("Cancel").named("Curve ask: Cancel").on_hover_text("Esc").clicked();
        }
        let remove_curve = ui
            .add_enabled(remove_reason.is_none(), egui::Button::new(remove_name))
            .on_disabled_hover_text(remove_reason.unwrap_or_default())
            .on_hover_text("Takes the selected PI's curve away")
            .named(remove_name)
            .clicked();
        if delete {
            self.delete_selected_pi();
        }
        if ask_curve {
            // One tool at a time: the ask takes over from a waiting Add PI,
            // and its field takes the keyboard.
            self.plan_curve_ask = Some(PlanCurveAsk::default());
            self.adding_pi = false;
            self.plan_strip.clear();
            self.plan_error = None;
            ui.memory_mut(|memory| memory.request_focus(egui::Id::new(PLAN_CURVE_FIELD)));
        }
        if remove_curve {
            self.remove_selected_curve();
        }
        if cancel_typed {
            self.plan_curve_ask = None;
        }
        if add_typed {
            self.add_asked_curve();
            // A refused value keeps the ask open: hand the keyboard back to
            // its field, so the next try needs no click.
            if self.plan_curve_ask.is_some() {
                ui.memory_mut(|memory| memory.request_focus(egui::Id::new(PLAN_CURVE_FIELD)));
            }
        }
    }

    /// The Add curve ask's Add (or Enter): add the curve with the typed
    /// radius, or the fitting default when blank. The ask closes when the
    /// curve is in; a refused value keeps it open and says why.
    fn add_asked_curve(&mut self) {
        match self.plan_curve_ask.as_ref().map(PlanCurveAsk::value) {
            Some(Ok(radius)) => {
                if self.add_curve_with_radius(radius) {
                    self.plan_curve_ask = None;
                }
            }
            Some(Err(message)) => self.plan_error = Some(message),
            None => {}
        }
    }

    /// What the strip over the plan says: the armed tool's hint, or `None`
    /// with no tool armed.
    fn plan_tool_hint(&self) -> Option<&'static str> {
        if self.adding_pi {
            Some(ADD_PI_HINT)
        } else if self.plan_curve_ask.is_some() {
            Some(PLAN_CURVE_HINT)
        } else {
            None
        }
    }

    /// Close the Add curve asks of the plan and the profile. Save does it:
    /// a review over a half-typed ask would leave it open behind the review
    /// and after the write.
    fn close_curve_asks(&mut self) {
        // A radius that was typed and not added is not dropped without a
        // word: the right column says so.
        if let Some(ask) = self.plan_curve_ask.take() {
            let typed = ask.radius.trim();
            if !typed.is_empty() {
                self.plan_error = Some(format!("Add curve closed for the save; the typed radius {typed} was not added."));
            }
        }
        if let Some(profile) = &mut self.profile {
            profile.close_curve_ask();
        }
    }

    /// What the plan's tools say in the right column: the last refused
    /// edit. The Add PI hint is the strip over the plan
    /// ([`crate::tool_strip`]) and the curve radius ask is in the action
    /// row ([`Self::plan_tool_buttons`]).
    fn plan_tools(&mut self, ui: &mut egui::Ui, both: bool) {
        let _ = both;
        let mut dismiss = false;
        if let Some(error) = &self.plan_error {
            theme::notice_frame()
                .show(ui, |ui| {
                    ui.label(RichText::new(error).size(theme::font::SMALL).color(theme::WARNING));
                    dismiss = ui.small_button("Dismiss").named("Dismiss plan error").clicked();
                });
            ui.add_space(theme::space::SM);
        }
        if dismiss {
            self.plan_error = None;
        }
    }

    /// Why the Delete PI tool can't run, or `None` when it can. The first
    /// and last PIs are the alignment's ends.
    fn delete_pi_disabled(&self) -> Option<&'static str> {
        if self.drag.is_some() {
            return Some("Finish the grip drag first");
        }
        let Some(index) = self.selected_pi else { return Some("Select a PI on the plan first") };
        let Some(session) = &self.session else { return Some("This alignment opens view-only") };
        if index == 0 || index + 1 == session.pis().len() {
            return Some("The first and last PIs are the alignment's ends; they can't be deleted");
        }
        None
    }

    /// Why the Add curve tool can't run, or `None` when it can.
    fn add_curve_disabled(&self) -> Option<&'static str> {
        if self.drag.is_some() {
            return Some("Finish the grip drag first");
        }
        let Some(index) = self.selected_pi else { return Some("Select a PI on the plan first") };
        let Some(session) = &self.session else { return Some("This alignment opens view-only") };
        if index == 0 || index + 1 == session.pis().len() {
            return Some("The first and last PIs are the alignment's ends; they can't have a curve");
        }
        match session.pis().get(index) {
            Some(pi) if pi.radius.is_some() => Some("This PI already has a curve; Remove curve takes it away"),
            _ => None,
        }
    }

    /// Why the Remove curve tool can't run, or `None` when it can.
    fn remove_curve_disabled(&self) -> Option<&'static str> {
        if self.drag.is_some() {
            return Some("Finish the grip drag first");
        }
        let Some(index) = self.selected_pi else { return Some("Select a PI on the plan first") };
        let Some(session) = &self.session else { return Some("This alignment opens view-only") };
        match session.pis().get(index) {
            Some(pi) if pi.radius.is_some() => None,
            _ => Some("This PI has no curve; Add curve gives it one"),
        }
    }

    /// Delete the selected PI, as one undo step. Saved only by Save.
    fn delete_selected_pi(&mut self) -> bool {
        let Some(index) = self.selected_pi else {
            self.plan_error = Some("Select a PI to delete".into());
            return false;
        };
        let result = match &mut self.session {
            Some(session) => session.delete_pi(index),
            None => Err("This alignment opens view-only".to_owned()),
        };
        match result {
            Ok(()) => {
                self.select_pi(None);
                self.plan_error = None;
                self.refresh_edited();
                true
            }
            Err(message) => {
                self.plan_error = Some(message);
                self.refresh_edited();
                false
            }
        }
    }

    /// Give the selected PI a curve of `radius`, or of the largest of
    /// [`CURVE_RADII`] that fits when it is `None`. One undo step, saved
    /// only by Save.
    fn add_curve_with_radius(&mut self, radius: Option<f64>) -> bool {
        let Some(index) = self.selected_pi else {
            self.plan_error = Some("Select a PI to give a curve".into());
            return false;
        };
        let Some(session) = &mut self.session else {
            self.plan_error = Some("This alignment opens view-only".into());
            return false;
        };
        // Add curve gives a PI a curve; it never swaps the radius of one it
        // already has, so a stale ask cannot quietly change a built curve.
        if session.pis().get(index).is_some_and(|pi| pi.radius.is_some()) {
            self.plan_error = Some("This PI already has a curve; Remove curve takes it away".into());
            return false;
        }
        let result = match radius {
            Some(radius) => session.add_curve(index, radius),
            None => {
                let mut last = Err("No curve radius fits at this PI".to_owned());
                for radius in CURVE_RADII {
                    match session.add_curve(index, radius) {
                        Ok(()) => {
                            last = Ok(());
                            break;
                        }
                        Err(message) => last = Err(message),
                    }
                }
                last
            }
        };
        match result {
            Ok(()) => {
                self.plan_error = None;
                self.refresh_edited();
                true
            }
            Err(message) => {
                self.plan_error = Some(message);
                self.refresh_edited();
                false
            }
        }
    }

    /// Remove the selected PI's curve (and its spirals), as one undo step,
    /// saved only by Save.
    fn remove_selected_curve(&mut self) -> bool {
        let Some(index) = self.selected_pi else {
            self.plan_error = Some("Select a PI whose curve goes".into());
            return false;
        };
        let result = match &mut self.session {
            Some(session) => session.remove_curve(index),
            None => Err("This alignment opens view-only".to_owned()),
        };
        match result {
            Ok(()) => {
                self.plan_error = None;
                self.refresh_edited();
                true
            }
            Err(message) => {
                self.plan_error = Some(message);
                self.refresh_edited();
                false
            }
        }
    }

    /// The plan's geometry warnings, under the side column's layers list;
    /// a view-only alignment has none.
    fn warnings_panel(&mut self, ui: &mut egui::Ui) {
        let warnings = match &self.session {
            Some(session) => geometry_warnings(session.alignment()),
            None => Vec::new(),
        };
        Self::warnings_list(ui, &warnings);
    }

    /// The geometry warnings as a list by station; says so when there are
    /// none. They warn only and never block a save.
    fn warnings_list(ui: &mut egui::Ui, warnings: &[GeometryWarning]) {
        ui.label(ui_kit::heading("Geometry warnings"));
        if warnings.is_empty() {
            ui.label(RichText::new("None").size(theme::font::TINY).color(theme::TEXT_DIM));
            return;
        }
        ui.label(RichText::new(warnings_count(warnings.len())).size(theme::font::TINY).color(theme::TEXT_DIM))
            .on_hover_text("Each one is marked on the plan. They warn only: Save is never blocked.");
        egui::ScrollArea::vertical().id_salt("warnings-scroll").max_height(160.0).show(ui, |ui| {
            for w in warnings {
                ui.label(RichText::new(w.text()).size(theme::font::TINY).color(theme::WARNING));
            }
        });
    }

    /// The Rebuild tool button: open the Rebuild as Tangent preview for the
    /// alignment as saved. Unsaved edits would be left out of it, so those
    /// are refused with a note.
    fn rebuild_tool(&mut self) {
        if self.dirty {
            self.save_notice = Some(Notice::new(vec![ReviewLine::warning(
                "Save or undo your edits first: Rebuild works from the saved alignment.".to_owned(),
            )]));
            return;
        }
        self.start_tangent_rebuild();
    }

    /// The Rebuild as Tangent tools column: the summary, the save target and
    /// the buttons. Accept saves the rebuild; Cancel writes nothing.
    fn tangent_panel(&mut self, ui: &mut egui::Ui) {
        let mut save_clicked = false;
        let mut cancel_clicked = false;
        if let Some(preview) = &mut self.tangent {
            let original = preview.original_name().to_owned();
            ui.label(ui_kit::heading("Rebuild Curves"));
            ui.label(
                RichText::new(format!(
                    "{} · largest shift {:.4} m at corner {}",
                    civil_engine::format::plural(preview.corner_count(), "corner"),
                    preview.largest_shift(),
                    preview.largest_corner()
                ))
                .size(theme::font::SMALL)
                .color(theme::TEXT_DIM),
            );
            ui.label(
                RichText::new("The table below lists every corner, largest shift first.")
                    .size(theme::font::TINY)
                    .color(theme::TEXT_DIM),
            );
            if preview.drops_old_settings() {
                ui.label(
                    RichText::new("Station equations and design speeds describe the old geometry and are not carried over.")
                        .size(theme::font::TINY)
                        .color(theme::WARNING),
                );
            }

            ui.separator();
            Self::warnings_list(ui, preview.warnings());

            ui.separator();
            ui.label(ui_kit::heading("Save"));
            let replace_label = format!("Replace '{original}'");
            ui.checkbox(&mut preview.replace, replace_label);
            if preview.replace {
                ui.label(
                    RichText::new(format!(
                        "Accept overwrites '{original}'; its files go to the version history."
                    ))
                    .size(theme::font::TINY)
                    .color(theme::TEXT_DIM),
                );
            } else {
                ui.label(RichText::new("New alignment name").size(theme::font::SMALL));
                ui.add(egui::TextEdit::singleline(&mut preview.new_name).desired_width(f32::INFINITY));
                ui.label(
                    RichText::new(format!("'{original}' stays as it is."))
                        .size(theme::font::TINY)
                        .color(theme::TEXT_DIM),
                );
            }
            let accept = if preview.replace { "Replace" } else { "Save as new" };
            if ui
                .add(
                    ui_kit::primary_button(accept)
                        .min_size(egui::vec2(ui.available_width(), 0.0)),
                )
                .clicked()
            {
                save_clicked = true;
            }
            if ui.button("Cancel").clicked() {
                cancel_clicked = true;
            }
            ui.label(RichText::new("Cancel writes nothing. Esc cancels too.").size(theme::font::TINY).color(theme::TEXT_DIM));
            if let Some(error) = &preview.error {
                ui.add_space(theme::space::SM);
                theme::notice_frame()
                    .show(ui, |ui| {
                        ui.label(RichText::new(error).size(theme::font::SMALL).color(theme::WARNING));
                    });
            }
        }
        if save_clicked {
            self.save_tangent();
        }
        if cancel_clicked {
            self.cancel_tangent();
        }
    }

    /// The Rebuild as Tangent corner table: every corner largest shift first,
    /// with the switch at back-to-back corners.
    fn tangent_table(&mut self, ui: &mut egui::Ui) {
        let mut switch = None;
        if let Some(preview) = &self.tangent {
            ui.label(
                RichText::new(format!("Corners ({}) — largest shift first", preview.corner_count()))
                    .size(theme::font::TITLE)
                    .strong(),
            );
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.horizontal(|ui| {
                    ui.add_space(SWITCH_WIDTH + ui.spacing().item_spacing.x);
                    ui.label(
                        RichText::new(tangent_view::header())
                            .size(theme::font::SMALL)
                            .monospace()
                            .color(theme::TEXT_DIM),
                    );
                });
                for row in preview.rows() {
                    ui.horizontal(|ui| {
                        if let Some(alternative) = row.switch {
                            // The tick replaces the corner's curves with one.
                            let mut one_curve = row.choice == civil_engine::alignment::tangent_rebuild::BackToBack::OneCurve;
                            let before = one_curve;
                            ui.add_sized([SWITCH_WIDTH, 20.0], egui::Checkbox::new(&mut one_curve, RichText::new("One curve").size(theme::font::TINY)));
                            if one_curve != before {
                                switch = Some((row.index, alternative));
                            }
                        } else {
                            ui.add_space(SWITCH_WIDTH + ui.spacing().item_spacing.x);
                        }
                        ui.label(RichText::new(row.text()).size(theme::font::SMALL).monospace());
                    });
                    if let Some(note) = &row.note {
                        ui.label(
                            RichText::new(format!("    {note}"))
                                .size(theme::font::TINY)
                                .color(theme::WARNING),
                        );
                    }
                }
            });
        }
        if let Some((corner, choice)) = switch {
            if let Some(preview) = &mut self.tangent {
                if let Err(message) = preview.set_choice(corner, choice) {
                    preview.error = Some(message);
                }
            }
        }
    }

    /// Draw the Restore window: the unsaved-edits ask, this alignment's
    /// saves, or one save's preview. Only its buttons act; Esc cancels.
    fn restore_window(&mut self, ctx: &egui::Context) {
        if self.restore.is_none() {
            return;
        }
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.cancel_restore();
            return;
        }
        let name = self.view.name.clone();
        let target = self.restore.as_ref().map_or(RestoreTarget::Alignment, |state| state.target);
        let profile = self.profile.as_ref().and_then(ProfilePane::shown).unwrap_or_default().to_owned();
        let mut click = None;
        {
            let state = self.restore.as_ref().expect("checked above");
            match &state.step {
                RestoreStep::AskUnsaved => {
                    egui::Modal::new(egui::Id::new("restore-unsaved")).show(ctx, |ui| {
                        ui.set_min_width(520.0);
                        ui.set_max_width(640.0);
                        ui.label(ui_kit::dialog_title(format!("Restore '{name}'?")));
                        ui.label(
                            RichText::new(
                                "This alignment has edits that are not saved. Save them first, or discard them and go back to before an earlier save.",
                            )
                            .size(theme::font::SMALL)
                            .color(theme::TEXT_DIM),
                        );
                        ui.add_space(theme::space::LG);
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    ui_kit::primary_button("Save first"),
                                )
                                .named("Restore ask: Save first")
                                .clicked()
                            {
                                click = Some(RestoreClick::SaveFirst);
                            }
                            if ui.button("Discard edits").named("Restore ask: Discard edits").clicked() {
                                click = Some(RestoreClick::Discard);
                            }
                            if ui.button("Cancel").named("Restore ask: Cancel").clicked() {
                                click = Some(RestoreClick::Cancel);
                            }
                        });
                        ui.add_space(theme::space::XS);
                        ui.label(
                            RichText::new(
                                "Save first opens the Save review; the list opens once the save is written. Discard edits loses them.",
                            )
                            .size(theme::font::TINY)
                            .color(theme::TEXT_DIM),
                        );
                    });
                }
                RestoreStep::List(saves) => {
                    let mixed = target == RestoreTarget::Profile
                        && !profile.is_empty()
                        && profile_save_view::lists_other_profiles(&self.project, &name, &profile, saves);
                    let (title, mut intro) = restore_list_wording(target, &name, &profile, mixed);
                    if let Some(note) = restore_view::point_saves_note(saves) {
                        intro = format!("{intro} {note}");
                    }
                    egui::Modal::new(egui::Id::new("restore-list")).show(ctx, |ui| {
                        ui.set_min_width(560.0);
                        ui.set_max_width(680.0);
                        ui.label(ui_kit::dialog_title(title));
                        ui.label(RichText::new(intro).size(theme::font::SMALL).color(theme::TEXT_DIM));
                        if let Some(restored) = &state.restored {
                            ui.add_space(theme::space::SM);
                            theme::notice_frame()
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "Back to before '{restored}'. The list now includes the restore itself."
                                        ))
                                        .size(theme::font::SMALL)
                                        .color(theme::TEXT),
                                    );
                                });
                        }
                        if let Some(error) = &state.error {
                            ui.add_space(theme::space::SM);
                            theme::notice_frame()
                                .show(ui, |ui| {
                                    ui.label(RichText::new(error).size(theme::font::SMALL).color(theme::WARNING));
                                });
                        }
                        ui.add_space(theme::space::MD);
                        egui::ScrollArea::vertical()
                            .max_height(380.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                for save in saves {
                                    let row = egui::Button::new(
                                        RichText::new(restore_view::save_row(save)).size(theme::font::LABEL),
                                    )
                                    .min_size(egui::vec2(ui.available_width(), 0.0));
                                    if ui.add(row).clicked() {
                                        click = Some(RestoreClick::Pick(save.id.clone()));
                                    }
                                }
                            });
                        ui.add_space(theme::space::MD);
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button("Cancel").named("Restore list: Cancel").clicked() {
                                click = Some(RestoreClick::Cancel);
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new("Cancel writes nothing. Esc closes.")
                                        .size(theme::font::TINY)
                                        .color(theme::TEXT_DIM),
                                );
                            });
                        });
                    });
                }
                RestoreStep::Preview(preview) => {
                    egui::Modal::new(egui::Id::new("restore-preview")).show(ctx, |ui| {
                        ui.set_min_width(560.0);
                        ui.set_max_width(680.0);
                        ui.label(ui_kit::dialog_title(format!("Go back to before '{}'?", preview.save.label)));
                        ui.label(
                            RichText::new(format!(
                                "The save from {}. It holds the files as they were just before it was written, so Restore returns them to that state; files it did not record stay as they are. Nothing is written until you press Restore.",
                                restore_view::time_label(&preview.save.time)
                            ))
                            .size(theme::font::SMALL)
                            .color(theme::TEXT_DIM),
                        );
                        if let Some(error) = &state.error {
                            ui.add_space(theme::space::SM);
                            theme::notice_frame()
                                .show(ui, |ui| {
                                    ui.label(RichText::new(error).size(theme::font::SMALL).color(theme::WARNING));
                                });
                        }
                        ui.add_space(theme::space::MD);
                        egui::ScrollArea::vertical()
                            .max_height(420.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.add_space(theme::space::XS);
                                ui.label(RichText::new("What changes").size(theme::font::LABEL).strong());
                                for line in restore_view::change_lines(&preview.changes) {
                                    let color = match line.tone {
                                        Tone::Plain => theme::TEXT,
                                        Tone::Warning => theme::WARNING,
                                    };
                                    ui.add(
                                        egui::Label::new(RichText::new(&line.text).size(theme::font::SMALL).color(color)).wrap(),
                                    );
                                }
                            });
                        ui.add_space(theme::space::MD);
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    ui_kit::primary_button("Restore"),
                                )
                                .named("Restore preview: Restore")
                                .clicked()
                            {
                                click = Some(RestoreClick::Restore);
                            }
                            if ui.button("Cancel").named("Restore preview: Cancel").clicked() {
                                click = Some(RestoreClick::Cancel);
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new("Cancel writes nothing.").size(theme::font::TINY).color(theme::TEXT_DIM));
                            });
                        });
                    });
                }
            }
        }
        if let Some(click) = click {
            self.click_restore(click);
        }
    }

    /// The plan canvas alone, allocating its own response.
    fn plan_canvas(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        let response = ui.interact(rect, egui::Id::new("plan-canvas"), Sense::click_and_drag());
        self.plan_canvas_in(ui, &ui.painter().with_clip_rect(rect), rect, &response, None);
    }

    /// Paint and drive the plan canvas in `rect`. `marker` is the station
    /// linked from the profile (point, station, pinned), drawn over the plan.
    fn plan_canvas_in(
        &mut self,
        ui: &mut egui::Ui,
        painter: &egui::Painter,
        rect: egui::Rect,
        response: &egui::Response,
        marker: Option<(Point, f64, bool)>,
    ) {
        let ctx = ui.ctx().clone();
        if !self.fitted {
            self.fit(rect);
            self.fitted = true;
            if let Some(info) = self.pending_bench.take() {
                self.bench = Some(BenchRun::new(self.camera, info));
            }
        } else if !self.camera_touched && rect.size() != self.fit_size {
            // The compositor gave the window its final size after the
            // first fit; frame the content again unless the user has
            // already panned or zoomed.
            self.fit(rect);
        }
        // The canvas is named for a client, with the ground it shows so a
        // click can be aimed at a point.
        control::seen_value(response.clone(), "Plan canvas", Kind::Canvas, || {
            let a = self.camera.screen_to_world(rect.left_bottom(), rect);
            let b = self.camera.screen_to_world(rect.right_top(), rect);
            format!(
                "easting {:.1} to {:.1}, northing {:.1} to {:.1}; click_in fx fy are fractions from the left and top",
                a.e, b.e, a.n, b.n
            )
        });

        // The aerial picture goes under every layer, in every plan mode.
        self.aerial.update(&ctx, &self.view, render::edited_bounds(&self.view));
        self.aerial.paint(painter, rect, &self.camera);

        if self.bench.is_some() && self.aerial.busy() {
            // The bench measures the picture drawn, not its upload: its
            // frames start once every tile is there.
            render::paint_view(painter, rect, &self.camera, &self.view, &self.visibility, None, None);
            ctx.request_repaint();
        } else if let Some(bench) = &mut self.bench {
            // The interval tick() reads ends here. Finish the previous
            // frame's GL work first, so it covers rendering and not just
            // command submission. This serializes CPU and GPU, making
            // the numbers a conservative upper bound.
            if let Some(gl) = &self.gl {
                unsafe { gl.finish() };
            }
            let started = Instant::now();
            render::paint_view(painter, rect, &self.camera, &self.view, &self.visibility, None, None);
            let paint_ms = started.elapsed().as_secs_f64() * 1000.0;
            if bench.tick(&mut self.camera, paint_ms, &ctx) {
                bench.report(&self.view, &ctx);
                self.close_now = true;
            }
        } else if self.tangent.is_some() {
            // The preview has no grips or selectable elements, but the
            // plan still pans, zooms and fits.
            self.canvas_input(response, rect, ui);
            if let Some(preview) = &self.tangent {
                render::paint_tangent(
                    painter,
                    rect,
                    &self.camera,
                    &self.view,
                    &self.visibility,
                    preview.old_strokes(),
                    preview.new_strokes(),
                );
                render::paint_tangent_legend(painter, rect, preview.largest_shift(), preview.largest_corner());
                render::paint_warning_markers(painter, rect, &self.camera, preview.warnings());
            }
        } else {
            // A row click from the table, drawn earlier this frame,
            // pans the plan to its stroke when the stroke is off-screen.
            if self.selection.reveal {
                if let Some(index) = self.selection.element {
                    if let Some(center) =
                        selection::reveal_center(&self.view, index, &self.camera, rect, REVEAL_MARGIN)
                    {
                        self.camera.center = center;
                    }
                }
                self.selection.reveal = false;
            }
            self.canvas_input(response, rect, ui);
            render::paint_view(
                painter,
                rect,
                &self.camera,
                &self.view,
                &self.visibility,
                self.selection.element,
                self.background.as_deref(),
            );
            if let Some(session) = &self.session {
                render::paint_warning_markers(painter, rect, &self.camera, &geometry_warnings(session.alignment()));
            }
            render::paint_grips(painter, rect, &self.camera, &self.grips, self.drag.as_ref().map(|drag| drag.grip));
            // The PI the side tools act on gets a ring, so Delete PI and the
            // curve tools say which PI they mean.
            if let Some(index) = self.selected_pi {
                if let Some(info) = self.grips.iter().find(|info| info.grip == Grip::Pi { index }) {
                    let at = self.camera.world_to_screen(info.point, rect);
                    painter.circle_stroke(at, 9.0, egui::Stroke::new(1.5, theme::PRIMARY));
                }
            }
            if let Some((point, station, pinned)) = marker {
                render::paint_station_marker(painter, rect, &self.camera, point, station, pinned);
            }
            if let Some(drag) = &self.drag {
                let (text, color) = match &drag.error {
                    Some(error) => (error.clone(), theme::WARNING),
                    None => (grip_readout(drag, &self.grips), theme::TEXT),
                };
                let galley = painter.layout_no_wrap(text, FontId::monospace(theme::font::SMALL), color);
                let at = drag.pointer + egui::vec2(14.0, -14.0);
                painter.rect_filled(egui::Rect::from_min_size(at, galley.size()).expand(4.0), 4.0, theme::PANEL);
                painter.galley(at, galley, color);
            }
            // The plan's own Labels box, in the canvas's lower-left corner.
            labels_toggle::show(
                ui,
                "plan",
                painter,
                rect,
                &mut self.visibility.labels,
                "PI blocks and element figures; at a fit, labels that would touch are left out",
            );
            // The armed tool's hint, along the top of the plan.
            let hint = self.plan_tool_hint();
            self.plan_strip.show(ui, "plan", painter, rect, hint);
        }
    }

    /// The profile pane's PVI table alone.
    fn profile_table(&mut self, ui: &mut egui::Ui) {
        if let Some(profile) = &mut self.profile {
            let title = table_title(None, &format!("PVIs ({})", profile.pvi_count()));
            profile.tables(ui, &title, &self.project);
        }
    }

    /// Both bottom tables side by side, always visible: the horizontal
    /// alignment's table and the vertical alignment's, each keeping its own
    /// selection.
    fn both_tables(&mut self, ui: &mut egui::Ui) {
        // Two columns, each with its own Ui id, so their scroll areas and
        // widgets don't share state.
        ui.columns(2, |columns| {
            self.element_table(&mut columns[0], Some("Plan"));
            if let Some(profile) = &mut self.profile {
                let title = table_title(Some("Profile"), &format!("PVIs ({})", profile.pvi_count()));
                profile.tables(&mut columns[1], &title, &self.project);
            }
        });
    }

    /// Draw the switch ask: the current alignment has unsaved edits, so
    /// switching offers saving them first or discarding them. Esc cancels.
    fn switch_window(&mut self, ctx: &egui::Context) {
        let Some(state) = &self.switch else { return };
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.switch = None;
            return;
        }
        let name = state.name.clone();
        let current = self.view.name.clone();
        let mut click = None;
        egui::Modal::new(egui::Id::new("switch-unsaved")).show(ctx, |ui| {
            ui.set_min_width(520.0);
            ui.set_max_width(640.0);
            ui.label(ui_kit::dialog_title(format!("Edit '{name}'?")));
            ui.label(
                RichText::new(format!(
                    "'{current}' has edits that are not saved. Save them first, or discard them and switch to editing '{name}'."
                ))
                .size(theme::font::SMALL)
                .color(theme::TEXT_DIM),
            );
            ui.add_space(theme::space::LG);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        ui_kit::primary_button("Save first"),
                    )
                    .named("Switch ask: Save first")
                    .clicked()
                {
                    click = Some(SwitchClick::SaveFirst);
                }
                if ui.button("Discard edits").named("Switch ask: Discard edits").clicked() {
                    click = Some(SwitchClick::Discard);
                }
                if ui.button("Cancel").named("Switch ask: Cancel").clicked() {
                    click = Some(SwitchClick::Cancel);
                }
            });
            ui.add_space(theme::space::XS);
            ui.label(
                RichText::new(format!(
                    "Save first opens the Save review for '{current}'; the switch happens once the save is written. Discard edits loses them."
                ))
                .size(theme::font::TINY)
                .color(theme::TEXT_DIM),
            );
        });
        if let Some(click) = click {
            self.click_switch(click);
        }
    }

    /// Draw the close ask: the plan or the profile pane has unsaved edits.
    /// Esc cancels it, like the switch ask.
    fn close_window(&mut self, ctx: &egui::Context) {
        if !self.close_ask {
            return;
        }
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.close_ask = false;
            return;
        }
        let plan = self.dirty;
        let profile = self.profile_unsaved();
        let mut click = None;
        egui::Modal::new(egui::Id::new("close-unsaved")).show(ctx, |ui| {
            ui.set_min_width(520.0);
            ui.set_max_width(640.0);
            ui.label(ui_kit::dialog_title("Close the editor?"));
            let what = match (plan, profile) {
                (true, true) => "The plan and the profile have edits that are not saved.",
                (true, false) => "The plan has edits that are not saved.",
                (false, true) => "The profile has edits that are not saved.",
                (false, false) => "There are edits that are not saved.",
            };
            ui.label(
                RichText::new(format!("{what} Save them, discard them, or stay open."))
                    .size(theme::font::SMALL)
                    .color(theme::TEXT_DIM),
            );
            ui.add_space(theme::space::LG);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        ui_kit::primary_button("Save"),
                    )
                    .named("Close ask: Save")
                    .clicked()
                {
                    click = Some(CloseClick::Save);
                }
                if ui.button("Discard edits").named("Close ask: Discard edits").clicked() {
                    click = Some(CloseClick::Discard);
                }
                if ui.button("Cancel").named("Close ask: Cancel").clicked() {
                    click = Some(CloseClick::Cancel);
                }
            });
            ui.add_space(theme::space::XS);
            ui.label(
                RichText::new(
                    "Save opens the Save review; the window closes once the write is done. Discard edits closes without writing.",
                )
                .size(theme::font::TINY)
                .color(theme::TEXT_DIM),
            );
        });
        if let Some(click) = click {
            self.click_close(click);
        }
    }

    /// Draw the Delete ask: unsaved edits first, then the confirmation naming
    /// what depends on the alignment. Esc cancels it.
    fn delete_window(&mut self, ctx: &egui::Context) {
        let Some(state) = &self.delete else { return };
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.delete = None;
            self.rename_pending = None;
            return;
        }
        let name = self.view.name.clone();
        // The Rename tool asks about unsaved edits through this window.
        let renaming = self.rename_pending;
        let mut click = None;
        match &state.step {
            DeleteStep::Unsaved => {
                let plan = self.dirty;
                let profile = self.profile_unsaved();
                egui::Modal::new(egui::Id::new("delete-unsaved")).show(ctx, |ui| {
                    ui.set_min_width(520.0);
                    ui.set_max_width(640.0);
                    let title = match renaming {
                        Some(RenameKind::Alignment) => format!("Rename '{name}'?"),
                        Some(RenameKind::Profile) => "Rename the profile?".to_owned(),
                        None => format!("Delete '{name}'?"),
                    };
                    ui.label(ui_kit::dialog_title(title));
                    let what = match (plan, profile) {
                        (true, true) => "The plan and the profile have edits that are not saved.",
                        (true, false) => "The plan has edits that are not saved.",
                        (false, true) => "The profile has edits that are not saved.",
                        (false, false) => "There are edits that are not saved.",
                    };
                    ui.label(
                        RichText::new(format!("{what} Save them, discard them, or cancel."))
                            .size(theme::font::SMALL)
                            .color(theme::TEXT_DIM),
                    );
                    ui.add_space(theme::space::LG);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                ui_kit::primary_button("Save first"),
                            )
                            .named("Delete ask: Save first")
                            .clicked()
                        {
                            click = Some(DeleteClick::SaveFirst);
                        }
                        if ui.button("Discard edits").named("Delete ask: Discard edits").clicked() {
                            click = Some(DeleteClick::Discard);
                        }
                        if ui.button("Cancel").named("Delete ask: Cancel").clicked() {
                            click = Some(DeleteClick::Cancel);
                        }
                    });
                    ui.add_space(theme::space::XS);
                    ui.label(
                        RichText::new(
                            if renaming.is_some() {
                                "Save first opens the Save review; the name box follows once the write is done. Discard edits loses them."
                            } else {
                                "Save first opens the Save review; the confirmation follows once the write is done. Discard edits loses them."
                            },
                        )
                        .size(theme::font::TINY)
                        .color(theme::TEXT_DIM),
                    );
                });
            }
            DeleteStep::Confirm(dependents) => {
                let summary = dependents.summary();
                egui::Modal::new(egui::Id::new("delete-confirm")).show(ctx, |ui| {
                    ui.set_min_width(520.0);
                    ui.set_max_width(720.0);
                    ui.label(ui_kit::dialog_title(format!("Delete '{name}'?")));
                    ui.label(
                        RichText::new(
                            "Removing it takes the alignment out of the project and the drawing. Its files are kept in align/deleted/, and OCS redraws the drawing with no command once it sees the change.",
                        )
                        .size(theme::font::SMALL)
                        .color(theme::TEXT_DIM),
                    );
                    ui.add_space(theme::space::MD);
                    ui.label(RichText::new("What depends on it").size(theme::font::BODY).strong());
                    if summary.is_empty() {
                        ui.label(RichText::new("Nothing in the project uses it.").size(theme::font::SMALL));
                    } else {
                        for line in &summary {
                            ui.label(RichText::new(format!("• {line}")).size(theme::font::SMALL));
                        }
                        if !dependents.offsets.is_empty() {
                            ui.label(
                                RichText::new("Offsets keep their shape and stop following it.")
                                    .size(theme::font::TINY)
                                    .color(theme::TEXT_DIM),
                            );
                        }
                    }
                    ui.add_space(theme::space::LG);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                ui_kit::danger_button("Delete"),
                            )
                            .named("Delete confirm: Delete")
                            .clicked()
                        {
                            click = Some(DeleteClick::Delete);
                        }
                        if ui.button("Cancel").named("Delete confirm: Cancel").clicked() {
                            click = Some(DeleteClick::Cancel);
                        }
                    });
                });
            }
        }
        if let Some(click) = click {
            self.click_delete(click);
        }
    }

    /// Draw the profile Delete confirmation: what uses the shown design
    /// profile, and Delete or Cancel. A corridor that uses it takes the
    /// Delete button away. Esc cancels it.
    fn profile_delete_window(&mut self, ctx: &egui::Context) {
        let Some(state) = &self.profile_delete else { return };
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.profile_delete = None;
            return;
        }
        let summary = state.dependents.summary();
        let refused = !state.dependents.corridors.is_empty();
        let unsaved = self.profile_unsaved();
        let name = state.name.clone();
        let mut delete = false;
        let mut cancel = false;
        egui::Modal::new(egui::Id::new("profile-delete-confirm")).show(ctx, |ui| {
            ui.set_min_width(520.0);
            ui.set_max_width(720.0);
            ui.label(ui_kit::dialog_title(format!("Delete profile '{name}'?")));
            ui.label(
                RichText::new(
                    "Removing it takes the profile out of the project. Its file is kept in \
                     profile/<alignment>/deleted/, and OCS redraws the profile views that show it \
                     with no command once it sees the change.",
                )
                .size(theme::font::SMALL)
                .color(theme::TEXT_DIM),
            );
            ui.add_space(theme::space::MD);
            ui.label(RichText::new("What depends on it").size(theme::font::BODY).strong());
            if summary.is_empty() {
                ui.label(RichText::new("Nothing in the project uses it.").size(theme::font::SMALL));
            } else {
                for line in &summary {
                    ui.label(RichText::new(format!("• {line}")).size(theme::font::SMALL));
                }
            }
            if !state.dependents.offsets.is_empty() {
                ui.label(
                    RichText::new("Offset profiles keep their shape and stop following it.")
                        .size(theme::font::TINY)
                        .color(theme::TEXT_DIM),
                );
            }
            if !state.dependents.superimposed.is_empty() {
                ui.label(
                    RichText::new("Superimposed profiles keep their last elevations.")
                        .size(theme::font::TINY)
                        .color(theme::TEXT_DIM),
                );
            }
            if unsaved {
                ui.label(RichText::new("Its unsaved edits are discarded.").size(theme::font::TINY).color(theme::TEXT_DIM));
            }
            if refused {
                ui.add_space(theme::space::SM);
                ui.label(
                    RichText::new("A corridor uses it; change or delete the corridor first.")
                        .size(theme::font::SMALL)
                        .color(theme::WARNING),
                );
            }
            ui.add_space(theme::space::LG);
            ui.horizontal(|ui| {
                if !refused
                    && ui
                        .add(ui_kit::danger_button("Delete"))
                        .named("Delete profile: Delete")
                        .clicked()
                {
                    delete = true;
                }
                if ui.button(if refused { "Close" } else { "Cancel" }).clicked() {
                    cancel = true;
                }
            });
        });
        if delete {
            self.finish_profile_delete();
        } else if cancel {
            self.profile_delete = None;
        }
    }

    /// Draw the conflict warning: a file the save would write changed on
    /// disk since the window last read or wrote it. Reload takes the file as
    /// it is and drops the window's work; Overwrite writes the window's
    /// version; Cancel writes nothing. Esc cancels the warning only, keeping
    /// the Save review under it open.
    fn conflict_window(&mut self, ctx: &egui::Context) {
        let Some(state) = &self.conflict else { return };
        // Consume the key: the review under the warning is shown in the same
        // frame and would otherwise take the same Esc as its own Cancel.
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.click_conflict(ConflictClick::Cancel);
            return;
        }
        let name = self.view.name.clone();
        let file = self
            .project
            .alignment_path(&name)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("The alignment file")
            .to_owned();
        let replacing = matches!(state.pending, PendingWrite::TangentReplace);
        let profile_name = match &state.pending {
            PendingWrite::Save(save) => save.profile.as_ref().map(|part| part.name.clone()),
            PendingWrite::TangentReplace => None,
        };
        let (alignment_changed, profile_changed) = (state.alignment_changed, state.profile_changed);
        let mut click = None;
        egui::Modal::new(egui::Id::new("save-conflict")).show(ctx, |ui| {
            ui.set_min_width(560.0);
            ui.set_max_width(680.0);
            let title = if replacing {
                format!("Replace '{name}'?")
            } else if let Some(profile) = &profile_name {
                format!("Save '{name}' and profile '{profile}'?")
            } else {
                format!("Save '{name}'?")
            };
            ui.label(ui_kit::dialog_title(title));
            let changed = match (&profile_name, alignment_changed, profile_changed) {
                (Some(profile), true, true) => {
                    format!("{file} and profile '{profile}' on '{name}' changed on disk since this window last read or wrote them")
                }
                (Some(profile), false, true) => {
                    format!("Profile '{profile}' on '{name}' changed on disk since this window last read or wrote it")
                }
                (_, true, _) => {
                    format!("{file} changed on disk since this window last read or wrote it")
                }
                (_, false, _) => "A file this save writes changed on disk since this window last read it".to_owned(),
            };
            let verb = if replacing { "Replacing" } else { "Saving" };
            ui.label(
                RichText::new(format!("{changed}. {verb} now would write over that change."))
                    .size(theme::font::SMALL)
                    .color(theme::WARNING),
            );
            ui.add_space(theme::space::LG);
            ui.horizontal(|ui| {
                let reload = if replacing { "Reload (drops the rebuild)" } else { "Reload (drops edits)" };
                if ui.button(reload).clicked() {
                    click = Some(ConflictClick::Reload);
                }
                if ui.button("Overwrite").named("Conflict: Overwrite").clicked() {
                    click = Some(ConflictClick::Overwrite);
                }
                if ui.button("Cancel").named("Conflict: Cancel").clicked() {
                    click = Some(ConflictClick::Cancel);
                }
            });
            ui.add_space(theme::space::XS);
            let dropped = if replacing { "the rebuild" } else { "this window's edits" };
            ui.label(
                RichText::new(format!(
                    "Reload reads the changed file as it is now and drops {dropped}. Overwrite writes this window's version over it. Cancel writes nothing."
                ))
                .size(theme::font::TINY)
                .color(theme::TEXT_DIM),
            );
        });
        if let Some(click) = click {
            self.click_conflict(click);
        }
    }

    /// Why the action behind a profile unsaved-edits ask would drop the
    /// profile pane's edits, in the ask's own words.
    fn profile_next_reason(&self, next: &ProfileNext) -> String {
        match next {
            ProfileNext::EditThis(name) => format!(
                "Switching to editing '{name}' re-reads the project for the profile pane, which would drop them."
            ),
            ProfileNext::Restore(_) => {
                "Restoring goes back to the saved files, which would drop them.".to_owned()
            }
            ProfileNext::TangentSave => {
                "Saving the rebuild reopens the alignment, which would drop them.".to_owned()
            }
            ProfileNext::DeleteConfirm => {
                "Deleting the alignment re-reads the project, which would drop them.".to_owned()
            }
        }
    }

    /// Draw the profile unsaved-edits ask: an action is about to re-read the
    /// project into the profile pane, so its edits are saved, discarded or
    /// the action is cancelled. Esc cancels.
    fn profile_ask_window(&mut self, ctx: &egui::Context) {
        let Some(state) = &self.profile_ask else { return };
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.click_profile_ask(ProfileAskClick::Cancel);
            return;
        }
        let current = self.profile.as_ref().and_then(ProfilePane::shown).unwrap_or_default().to_owned();
        let reason = self.profile_next_reason(&state.then);
        let mut click = None;
        egui::Modal::new(egui::Id::new("profile-unsaved")).show(ctx, |ui| {
            ui.set_min_width(540.0);
            ui.set_max_width(660.0);
            ui.label(ui_kit::dialog_title(format!("Profile '{current}' has unsaved edits")));
            ui.label(
                RichText::new(format!("'{current}' has edits that are not saved. {reason}"))
                    .size(theme::font::SMALL)
                    .color(theme::TEXT_DIM),
            );
            ui.add_space(theme::space::LG);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        ui_kit::primary_button("Save first"),
                    )
                    .named("Profile ask: Save first")
                    .clicked()
                {
                    click = Some(ProfileAskClick::SaveFirst);
                }
                if ui.button("Discard edits").named("Profile ask: Discard edits").clicked() {
                    click = Some(ProfileAskClick::Discard);
                }
                if ui.button("Cancel").named("Profile ask: Cancel").clicked() {
                    click = Some(ProfileAskClick::Cancel);
                }
            });
            ui.add_space(theme::space::XS);
            ui.label(
                RichText::new(
                    "Save first opens the profile's Save review; the action carries on once it is written. Discard edits loses them.",
                )
                .size(theme::font::TINY)
                .color(theme::TEXT_DIM),
            );
        });
        if let Some(click) = click {
            self.click_profile_ask(click);
        }
    }

    /// Draw the profile Save conflict warning: a file the save would write
    /// changed on disk since the pane last read or wrote it. Reload takes
    /// the file as it is and drops the window's edits; Overwrite writes the
    /// window's version; Cancel writes nothing. Esc cancels the warning only,
    /// keeping the Save review under it open.
    fn profile_conflict_window(&mut self, ctx: &egui::Context) {
        let Some(state) = self.profile_conflict.as_ref() else {
            return;
        };
        // Consume the key: the review under the warning is shown in the same
        // frame and would otherwise take the same Esc as its own Cancel.
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.click_profile_conflict(ConflictClick::Cancel);
            return;
        }
        let shown = self.profile.as_ref().and_then(ProfilePane::shown).unwrap_or_default().to_owned();
        let alignment = self.view.name.clone();
        let plan_part = state.pending.plan.is_some();
        let (alignment_changed, profile_changed) = (state.alignment_changed, state.profile_changed);
        let mut click = None;
        egui::Modal::new(egui::Id::new("profile-save-conflict")).show(ctx, |ui| {
            ui.set_min_width(560.0);
            ui.set_max_width(680.0);
            let title = if plan_part {
                format!("Save '{alignment}' and profile '{shown}'?")
            } else {
                format!("Save profile '{shown}' on '{alignment}'?")
            };
            ui.label(ui_kit::dialog_title(title));
            let changed = match (alignment_changed, profile_changed) {
                (true, true) => format!(
                    "The alignment file and profile '{shown}' on '{alignment}' changed on disk since this window last read or wrote them"
                ),
                (true, false) => {
                    "The alignment file changed on disk since this window last read or wrote it".to_owned()
                }
                (false, _) => format!(
                    "Profile '{shown}' on '{alignment}' changed on disk since this window last read or wrote it"
                ),
            };
            ui.label(
                RichText::new(format!("{changed}. Saving now would write over that change."))
                    .size(theme::font::SMALL)
                    .color(theme::WARNING),
            );
            ui.add_space(theme::space::LG);
            ui.horizontal(|ui| {
                if ui.button("Reload (drops edits)").named("Profile conflict: Reload (drops edits)").clicked() {
                    click = Some(ConflictClick::Reload);
                }
                if ui.button("Overwrite").named("Profile conflict: Overwrite").clicked() {
                    click = Some(ConflictClick::Overwrite);
                }
                if ui.button("Cancel").named("Profile conflict: Cancel").clicked() {
                    click = Some(ConflictClick::Cancel);
                }
            });
            ui.add_space(theme::space::XS);
            ui.label(
                RichText::new(
                    "Reload reads the changed file as it is now and drops this window's edits. Overwrite writes this window's version over it. Cancel writes nothing.",
                )
                .size(theme::font::TINY)
                .color(theme::TEXT_DIM),
            );
        });
        if let Some(click) = click {
            self.click_profile_conflict(click);
        }
    }

    /// The bottom panel's plan table: the elements (Radius and spiral Length
    /// typed cells) or the PIs (N, E, Radius, spirals), switched at the top.
    /// A typed value is one session edit, one undo step; a refusal shows in
    /// the notice and the cell falls back to the session's value.
    fn element_table(&mut self, ui: &mut egui::Ui, side: Option<&str>) {
        // The table is named after what it lists, the same word as its
        // tab, in every view; Both says whose it is (`Plan · PIs`).
        let title = table_title(side, if self.table_view == TableView::Pis { "PIs" } else { "Elements" });
        ui.horizontal(|ui| {
            ui.label(ui_kit::heading(title));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let pis = self.session.as_ref().map_or(0, |s| s.pis().len());
                let on_pis = self.table_view == TableView::Pis;
                control::seen_value(
                    ui.selectable_value(&mut self.table_view, TableView::Pis, RichText::new(format!("PIs ({pis})")).size(theme::font::SMALL)),
                    "PIs", Kind::Tab, || on_pis.to_string());
                let n = self.view.elements.len();
                let on_elements = self.table_view == TableView::Elements;
                control::seen_value(
                    ui.selectable_value(&mut self.table_view, TableView::Elements, RichText::new(format!("Elements ({n})")).size(theme::font::SMALL)),
                    "Elements", Kind::Tab, || on_elements.to_string());
            });
        });
        let pis: Vec<civil_engine::alignment::build::Pi> =
            self.session.as_ref().map(|s| s.pis().to_vec()).unwrap_or_default();
        let editable = self.session.is_some();
        let out = match self.table_view {
            TableView::Elements => {
                let kinds: Vec<_> = self.view.elements.iter().map(|r| r.kind).collect();
                let roles = if editable { plan_table::element_roles(&pis, &kinds) } else { None };
                let mut scroll = self.selection.scroll_row;
                let out = plan_table::elements(ui, &self.view.elements, roles.as_deref(), self.selection.element, &mut scroll);
                self.selection.scroll_row = scroll;
                out
            }
            TableView::Pis => {
                let (stations, lengths) = match &self.session {
                    Some(session) => {
                        plan_table::pi_table_extra(session.alignment(), &pis, &self.view.elements)
                    }
                    None => (vec![None; pis.len()], vec![None; pis.len()]),
                };
                plan_table::pi_table(ui, &pis, self.selected_pi, &stations, &lengths)
            }
        };
        if let Some(index) = out.clicked_element {
            self.select_pi(None);
            self.selection.select_row(index);
        }
        if let Some(index) = out.clicked_pi {
            self.select_pi(Some(index));
            self.selection = Selection::default();
            self.background = None;
        }
        for edit in out.edits {
            self.apply_plan_edit(edit);
        }
    }

    /// Apply one typed table value to the session as one undo step.
    fn apply_plan_edit(&mut self, edit: plan_table::PlanEdit) -> bool {
        let Some(session) = &mut self.session else {
            self.plan_error = Some("This alignment opens view-only".into());
            return false;
        };
        let result = plan_table::apply(session, edit);
        let ok = result.is_ok();
        self.plan_error = result.err();
        self.refresh_edited();
        ok
    }
}

/// A bottom table's heading: the word its tab uses (`PIs`, `Elements`,
/// `PVIs (16)`), the same in every view. Both shows two tables side by
/// side, so each says whose it is: `Plan · PIs`, `Profile · PVIs (16)`.
fn table_title(side: Option<&str>, table: &str) -> String {
    match side {
        Some(side) => format!("{side} \u{b7} {table}"),
        None => table.to_owned(),
    }
}

/// A freshly built plan's warnings (background data it could not read, such
/// as a damaged points file) as a notice, or `None` when it read everything.
fn view_notice(view: &AlignmentView) -> Option<Notice> {
    (!view.warnings.is_empty())
        .then(|| Notice::new(view.warnings.iter().map(|w| ReviewLine::warning(w.clone())).collect()))
}

/// The live text beside a dragged grip: the value it changes, or a PI's
/// position when the drag only moves it.
fn grip_readout(drag: &GripDrag, grips: &[GripInfo]) -> String {
    if let Some(values) = drag.values {
        if let Some(radius) = values.radius {
            return format!("R {radius:.2} m");
        }
        if let Some(length) = values.length {
            return format!("L {length:.2} m");
        }
    }
    match drag.grip {
        Grip::Pi { .. } => grips.iter().find(|info| info.grip == drag.grip).map_or_else(
            || "PI".to_owned(),
            |info| format!("N {:.2}  E {:.2}", info.point.n, info.point.e),
        ),
        Grip::Start => "Start".to_owned(),
        Grip::End => "End".to_owned(),
        Grip::Radius { .. } | Grip::SpiralIn { .. } | Grip::SpiralOut { .. } => "Drag".to_owned(),
    }
}

impl eframe::App for EditorApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        // A scripted run injects its clicks, keys and screenshots here, so
        // egui sees them like any other input.
        if let Some(driver) = &mut self.drive {
            driver.tick(ctx, raw_input);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // The window's own close (its title bar X) asks about unsaved plan
        // or profile edits; it closes at once when there are none.
        if ctx.input(|input| input.viewport().close_requested()) {
            self.request_close();
            if !self.close_now {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
        if let Some(task) = &mut self.screenshot {
            if task.tick(&ctx) {
                // The shot is written: close, without asking about any edits
                // it was taken of.
                self.screenshot = None;
                self.close_now = true;
            }
        }
        // The last steps are drawn before the window closes, so the final
        // state is painted even when the script ends on a click. `close_now`
        // makes the window's own close skip the unsaved-edits ask: a script
        // that ends with edits on screen (its last step was Cancel, say) is
        // over, and waiting for an answer would hang the run.
        if self.drive.as_ref().is_some_and(crate::drive::Driver::finished) {
            self.finish_drive();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.keyboard(ui);
        let tangent = self.tangent.is_some();
        egui::Panel::top("title")
            .frame(theme::title_frame())
            .show(ui, |ui| self.title_bar(ui));
        self.ensure_profile();
        // A pane that re-read its stored ground must show the plan's
        // unsaved edits again; the callbacks that re-read it run after the
        // canvases paint, so it happens here, at the start of the frame.
        self.follow_plan_after_reread();
        // The tools column is a right panel of the full window height, so
        // dragging the table's divider can't clip it; it scrolls when Both
        // mode's tools are taller than the window. The plan's geometry
        // warnings are in it, right under the layers list. The table is
        // the bottom panel across the space the column leaves. The plan
        // shows its table, the profile its PVIs, and Both the two side by
        // side. The tangent preview replaces both with its corner table and
        // controls, and keeps the whole tools column for itself.
        egui::Panel::right("tools")
            .resizable(true)
            .default_size(268.0)
            .size_range(200.0..=360.0)
            .frame(theme::side_frame())
            .show(ui, |ui| {
                if tangent {
                    egui::ScrollArea::vertical().id_salt("tools-scroll").auto_shrink([false, false]).show(ui, |ui| {
                        self.tangent_panel(ui);
                    });
                    return;
                }
                egui::ScrollArea::vertical().id_salt("tools-scroll").auto_shrink([false, false]).show(ui, |ui| {
                    self.tools_panel(ui);
                });
            });
        egui::Panel::bottom("elements")
            .resizable(true)
            .default_size(250.0)
            .size_range(120.0..=640.0)
            .frame(theme::dock_frame())
            .show(ui, |ui| {
                if tangent {
                    self.tangent_table(ui);
                } else {
                    match self.mode {
                        ViewMode::Plan => self.element_table(ui, None),
                        ViewMode::Profile => self.profile_table(ui),
                        ViewMode::Both => self.both_tables(ui),
                    }
                }
            });

        egui::CentralPanel::default().frame(theme::canvas_frame()).show(ui, |ui| {
            let rect = ui.available_rect_before_wrap();
            // The bench and the Rebuild preview are plan-only and keep the
            // whole canvas; the canvases that follow draw their action row
            // across the top and paint below it.
            if tangent || self.bench.is_some() {
                self.plan_canvas(ui, rect);
                return;
            }
            if !self.mode.has_profile() {
                let (row, canvas) = action_row_split(rect);
                self.plan_action_row(ui, row);
                self.plan_canvas(ui, canvas);
                return;
            }
            match self.mode {
                ViewMode::Plan => {}
                ViewMode::Profile => {
                    let (row, rect) = action_row_split(rect);
                    self.profile_action_row(ui, row);
                    let response = ui.interact(rect, egui::Id::new("profile-canvas"), Sense::click_and_drag());
                    let selection = self.selected_range();
                    if let Some(profile) = &mut self.profile {
                        profile.canvas(ui, &ui.painter().with_clip_rect(rect), rect, &response, selection);
                        profile.start_card(ui, rect, &self.project);
                    }
                }
                ViewMode::Both => {
                    // Plan on top, profile below, with a thin gap between.
                    // Each has its own action row across its top.
                    let gap = 8.0;
                    let plan_area = egui::Rect::from_min_size(
                        rect.min,
                        egui::vec2(rect.width(), ((rect.height() - gap) * 0.5).max(1.0)),
                    );
                    let profile_area = egui::Rect::from_min_size(
                        egui::pos2(rect.min.x, plan_area.bottom() + gap),
                        egui::vec2(rect.width(), (rect.height() - plan_area.height() - gap).max(1.0)),
                    );
                    let (plan_row, plan_rect) = action_row_split(plan_area);
                    let (profile_row, profile_rect) = action_row_split(profile_area);
                    self.plan_action_row(ui, plan_row);
                    self.profile_action_row(ui, profile_row);
                    let plan_response = ui.interact(plan_rect, egui::Id::new("plan-canvas"), Sense::click_and_drag());
                    let profile_response =
                        ui.interact(profile_rect, egui::Id::new("profile-canvas"), Sense::click_and_drag());

                    // Both station links are read from the pointer before
                    // either canvas paints, so each marker shows the same
                    // frame's hover.
                    let pointer = ui.ctx().input(|input| input.pointer.hover_pos());
                    let path = StationPath::from_view(&self.view);
                    let plan_hover = pointer.filter(|p| plan_rect.contains(*p)).and_then(|pointer| {
                        let world = self.camera.screen_to_world(pointer, plan_rect);
                        let (station, distance) = path.nearest(world)?;
                        ((distance * self.camera.scale) as f32 <= crate::profile_pane::PLAN_LINK_TOLERANCE)
                            .then_some(station)
                    });
                    if let Some(profile) = &mut self.profile {
                        profile.set_plan_hover(plan_hover);
                        profile.set_hover(
                            pointer
                                .filter(|p| profile_rect.contains(*p))
                                .map(|pointer| profile.station_at_x(pointer.x, profile_rect)),
                        );
                    }
                    let marker = self
                        .profile
                        .as_ref()
                        .and_then(ProfilePane::plan_marker)
                        .and_then(|(station, pinned)| path.point_at(station).map(|point| (point, station, pinned)));
                    self.plan_canvas_in(ui, &ui.painter().with_clip_rect(plan_rect), plan_rect, &plan_response, marker);
                    let selection = self.selected_range();
                    if let Some(profile) = &mut self.profile {
                        profile.canvas(
                            ui,
                            &ui.painter().with_clip_rect(profile_rect),
                            profile_rect,
                            &profile_response,
                            selection,
                        );
                        profile.start_card(ui, profile_rect, &self.project);
                    }
                    ui.painter().rect_filled(
                        egui::Rect::from_min_size(
                            egui::pos2(rect.min.x, plan_rect.bottom()),
                            egui::vec2(rect.width(), gap),
                        ),
                        0.0,
                        theme::PANEL,
                    );
                }
            }
        });

        // The Restore window, the switch ask, the conflict warning and the
        // Save review sit above everything; only their buttons decide.
        self.restore_window(&ctx);
        self.switch_window(&ctx);
        self.delete_window(&ctx);
        self.rename_window(&ctx);
        self.profile_delete_window(&ctx);
        self.conflict_window(&ctx);
        match self.save.as_mut().map(|state| state.dialog.show(&ctx)) {
            Some(ReviewAction::Save) => self.finish_save(Decision::Save),
            Some(ReviewAction::Cancel) => self.finish_save(Decision::Cancel),
            _ => {}
        }
        // The profile's Save review, conflict warning and unsaved-edits ask
        // sit above everything, like the plan's.
        self.profile_ask_window(&ctx);
        self.profile_conflict_window(&ctx);
        match self.profile_save.as_mut().map(|state| state.dialog.show(&ctx)) {
            Some(ReviewAction::Save) => self.finish_profile_save(profile_save_view::Decision::Save),
            Some(ReviewAction::Cancel) => self.finish_profile_save(profile_save_view::Decision::Cancel),
            _ => {}
        }
        // The profile Choice and its unsaved-edits ask are asked over the
        // window, like Restore.
        let mut switch_save = None;
        if self.mode.has_profile() {
            if let Some(profile) = &mut self.profile {
                profile.choice_window(&ctx, &self.project);
                profile.new_design_window(&ctx, &self.project);
                switch_save = profile.switch_window(&ctx, &self.project);
            }
        }
        if let Some(name) = switch_save {
            self.profile_switch_after_save = Some(name);
            if !self.open_profile_save() {
                self.profile_switch_after_save = None;
            }
        }
        // The close ask sits above everything. `close_now` stays set: the
        // close event it sends comes back as a close request on a later
        // frame, and `request_close` must not mistake it for the user's and
        // ask again.
        self.close_window(&ctx);
        self.finish_close();
        if self.close_now {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

/// The action row's strip across the top of `rect`, and the canvas that
/// gets the rest.
fn action_row_split(rect: egui::Rect) -> (egui::Rect, egui::Rect) {
    let row = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), ACTION_ROW_HEIGHT));
    let canvas = egui::Rect::from_min_max(egui::pos2(rect.min.x, row.max.y.min(rect.max.y)), rect.max);
    (row, canvas)
}

/// The GL renderer's own description, so a benchmark number names the
/// hardware and driver that produced it.
fn gl_info(cc: &eframe::CreationContext<'_>) -> String {
    let Some(gl) = &cc.gl else {
        return "no GL context".to_owned();
    };
    // glow queries the current context; eframe made it current for us.
    let (renderer, vendor, version) = unsafe {
        (
            gl.get_parameter_string(eframe::glow::RENDERER),
            gl.get_parameter_string(eframe::glow::VENDOR),
            gl.get_parameter_string(eframe::glow::VERSION),
        )
    };
    format!("{renderer} · {vendor} · {version}")
}

/// The Restore list's title and intro. `mixed`: a profile is shown but the
/// list also holds saves of profiles that no longer exist.
fn restore_list_wording(target: RestoreTarget, name: &str, profile: &str, mixed: bool) -> (String, String) {
    match target {
        RestoreTarget::Alignment => (
            format!("Restore '{name}'?"),
            "This alignment's saves, newest first. Each save holds the files as they were just before it, so picking one goes back to before that save; nothing is written until Restore.".to_owned(),
        ),
        RestoreTarget::Profile if profile.is_empty() => (
            format!("Restore a profile on '{name}'?"),
            "No design profile is shown, so these are the saves that touched a profile of this alignment, newest first; picking the delete brings that profile back. Nothing is written until Restore.".to_owned(),
        ),
        RestoreTarget::Profile if mixed => (
            format!("Restore a profile on '{name}'?"),
            format!("Saves of profile '{profile}', and also saves of profiles that no longer exist, newest first; picking a delete brings that profile back. Each save holds the files as they were just before it; nothing is written until Restore."),
        ),
        RestoreTarget::Profile => (
            format!("Restore profile '{profile}' on '{name}'?"),
            "This profile's saves, newest first (an alignment save that wrote its file counts too). Each save holds the files as they were just before it, so picking one goes back to before that save; nothing is written until Restore.".to_owned(),
        ),
    }
}

/// The Background alignment button: what a press does, not "Edit this".
pub(crate) const SWITCH_LABEL: &str = "Switch to This Alignment";

/// The rebuild's button, in More and in the open-time choice. The rebuild
/// keeps the long straight lines and refits the curves between them
/// (`civil_engine::tangent_rebuild`): it removes no curve, and by default a
/// corner with back-to-back curves keeps them all, so neither "remove all
/// curves" nor "one curve per corner" is true of it. It opens a preview
/// first (hence the `…`).
pub(crate) const REBUILD_LABEL: &str = "Rebuild Curves (keeps the straights)…";

/// The geometry warnings' count line: `1 warning`, `2 warnings`.
pub(crate) fn warnings_count(n: usize) -> String {
    civil_engine::format::plural(n, "warning")
}

#[cfg(test)]
mod tests {
    use super::*;

    use civil_engine::alignment::build::{self, Pi};
    use civil_engine::alignment::data::{ElementData, Rotation, SpiralData};
    use civil_engine::alignment::{Element, OffsetOf};
    use civil_engine::view::Layer;
    use eframe::egui::{Event, Key, Modifiers, RawInput};

    /// B12: one table, one name. A bottom table is headed by the word its
    /// tab uses, in every view; Both, which shows two, says whose each is.
    /// The headings the views used to give the same tables are gone.
    #[test]
    fn a_bottom_table_is_headed_by_its_tab_s_word_in_every_view() {
        assert_eq!(table_title(None, "PIs"), "PIs");
        assert_eq!(table_title(None, "Elements"), "Elements");
        assert_eq!(table_title(Some("Plan"), "PIs"), "Plan \u{b7} PIs");
        assert_eq!(table_title(Some("Profile"), "PVIs (16)"), "Profile \u{b7} PVIs (16)");
        let source = include_str!("app.rs");
        for old in [["Horizontal Alignment", " Table"], ["Vertical Alignment", " Table"], ["\"PI table\"", ".to_owned()"], ["\"Element table\"", ".to_owned()"]] {
            assert!(!source.contains(&old.concat()), "{old:?} still heads a table");
        }
    }

    /// A fresh project folder for one test, removed when the test's thread
    /// ends even if it panics.
    fn temp(tag: &str) -> Project {
        let root = civil_engine::test_support::TempDir::new(&format!("editor-app-{tag}"));
        Project::new("P", root.path())
    }

    fn line(name: &str, from: (f64, f64), to: (f64, f64)) -> AlignmentData {
        let pis = [Pi::new(Point::new(from.0, from.1), None), Pi::new(Point::new(to.0, to.1), None)];
        AlignmentData { name: Some(name.into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
    }

    /// Save a surface named `Ground`: the tilted plane
    /// `z = 100 + 0.02·(N+50) + 0.01·(E+50)` on a jittered 10 m grid from
    /// -50 to 250 m, as the plugin's `Project::save_surface` writes one.
    fn save_ground_surface(project: &Project) {
        use civil_engine::surface::{Definition, SurfaceData, SurfaceStyle, Tin};
        let z = |n: f64, e: f64| 100.0 + 0.02 * (n + 50.0) + 0.01 * (e + 50.0);
        let mut pts = Vec::new();
        for i in 0..=30 {
            for j in 0..=30 {
                let (n, e) = (
                    i as f64 * 10.0 - 50.0 + ((i * 7 + j * 3) % 5) as f64 * 0.37,
                    j as f64 * 10.0 - 50.0 + ((i * 3 + j * 5) % 7) as f64 * 0.21,
                );
                pts.push((Point::new(n, e), z(n, e)));
            }
        }
        let (tin, _) = Tin::build(&pts, &[], 500.0, 180.0).unwrap();
        let surface = SurfaceData {
            name: "Ground".into(),
            desc: None,
            definition: Definition::Tin,
            style: SurfaceStyle::default(),
            edits: Vec::new(),
            boundaries: Vec::new(),
            base: None,
            tin,
        };
        let dir = project.dir.join("surface");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Ground.json"), serde_json::to_string(&surface).unwrap()).unwrap();
    }

    /// A line, a curve and a line: an exact PI round trip, so it opens for
    /// editing with the full rebuild.
    fn curved() -> AlignmentData {
        let pis = [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(0.0, 100.0), Some(50.0)),
            Pi::new(Point::new(100.0, 100.0), None),
        ];
        AlignmentData { name: Some("Main".into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
    }

    /// Four straight legs from five PIs: an exact PI round trip with four
    /// elements, so a row selection can point past a shorter restored chain.
    fn straight() -> AlignmentData {
        let pis = [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(0.0, 50.0), None),
            Pi::new(Point::new(50.0, 50.0), None),
            Pi::new(Point::new(50.0, 100.0), None),
            Pi::new(Point::new(100.0, 100.0), None),
        ];
        AlignmentData { name: Some("Main".into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
    }

    /// [`curved`] with the first line pulled 0.5 m sideways, so the PI round
    /// trip differs and the window offers the open-time choice.
    fn kinked() -> AlignmentData {
        let mut data = curved();
        let ElementData::Line(line) = &mut data.coord_geom[0] else {
            panic!("the test alignment starts with a line")
        };
        line.end = Point::new(line.end.n + 0.5, line.end.e);
        data
    }

    /// [`curved`] with the last line heading back toward the curve, so its
    /// 40 m tangents don't fit the 31.6 m leg to the end: the full PI
    /// rebuild refuses, though the PI table exists.
    fn refused_pi() -> AlignmentData {
        let mut data = curved();
        let ElementData::Line(last) = data.coord_geom.last_mut().expect("the chain ends with a line") else {
            panic!("the chain ends with a line")
        };
        last.end = Point::new(30.0, 90.0);
        data
    }

    /// A long line, a spiral and a long line: Rebuild as Tangent refuses it.
    fn spiral() -> AlignmentData {
        let s = ElementData::Spiral(SpiralData {
            name: None,
            desc: None,
            sta_start: None,
            spi_type: None,
            rot: Rotation::Cw,
            start: Point::new(0.0, 0.0),
            pi: Point::new(10.0, 10.0),
            end: Point::new(20.0, 20.0),
            length: 20.0,
            radius_start: f64::INFINITY,
            radius_end: 30.0,
            theta: None,
            total_x: None,
            total_y: None,
            tan_long: None,
            tan_short: None,
            dir_start: None,
            dir_end: None,
            constant: None,
            chord: None,
        });
        AlignmentData {
            name: Some("Spiral".into()),
            coord_geom: vec![
                ElementData::Line(civil_engine::alignment::data::LineData {
                    name: None,
                    desc: None,
                    sta_start: None,
                    start: Point::new(0.0, -100.0),
                    end: Point::new(0.0, 0.0),
                    length: None,
                    dir: None,
                }),
                s,
                ElementData::Line(civil_engine::alignment::data::LineData {
                    name: None,
                    desc: None,
                    sta_start: None,
                    start: Point::new(20.0, 20.0),
                    end: Point::new(20.0, 120.0),
                    length: None,
                    dir: None,
                }),
            ],
            ..Default::default()
        }
    }

    /// The window's state for a kinked alignment, which offers the open-time
    /// choice.
    fn choice_app(tag: &str) -> EditorApp {
        let project = temp(tag);
        let data = kinked();
        project.save_alignment(&data).unwrap();
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let app = app_for(view, data, project);
        assert!(app.choice.is_some(), "the kinked alignment offers a choice");
        assert!(app.session.is_none());
        app
    }

    /// Every file under `dir` with its bytes, to prove a Cancel wrote nothing.
    fn tree(dir: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for entry in std::fs::read_dir(&d).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    out.push((path.clone(), std::fs::read(&path).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    /// The window's state for `data` without a window (no theme or GL).
    fn app_for(view: AlignmentView, data: AlignmentData, project: Project) -> EditorApp {
        let opened = edit_view::open(&data, "Main");
        EditorApp::assemble(view, data, opened, project, None, None, None)
    }

    fn opened_app(tag: &str) -> EditorApp {
        let project = temp(tag);
        let data = curved();
        project.save_alignment(&data).unwrap();
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        app_for(view, data, project)
    }

    /// The window for the four-leg [`straight`] alignment, which opens for
    /// editing with five PIs and four legs.
    fn straight_app(tag: &str) -> EditorApp {
        let project = temp(tag);
        let data = straight();
        project.save_alignment(&data).unwrap();
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        app_for(view, data, project)
    }

    /// Two 700 m legs meeting at a right angle, so a blank Add curve radius
    /// finds 1000 m too large and 500 m fitting.
    fn long() -> AlignmentData {
        let pis = [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(0.0, 700.0), None),
            Pi::new(Point::new(700.0, 700.0), None),
        ];
        AlignmentData { name: Some("Main".into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
    }

    /// The plan canvas the window tests click on: 800 x 600 points.
    fn canvas_rect() -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0))
    }

    /// A camera centred on (50 N, 50 E) at 2 points per metre, so world
    /// points map to simple screen positions.
    fn test_camera() -> Camera {
        Camera { center: Point::new(50.0, 50.0), scale: 2.0 }
    }

    fn screen(app: &EditorApp, at: Point) -> egui::Pos2 {
        app.camera.world_to_screen(at, canvas_rect())
    }

    fn curve_radius(session: &EditSession) -> f64 {
        match &session.alignment().elements[1] {
            Element::Curve(c) => c.radius,
            _ => panic!("the second element is the curve"),
        }
    }

    /// One egui frame with `events`, so key presses reach [`EditorApp::keyboard`].
    /// Hunt 5, answer 3c: Undo and Redo keep the selected PI while it is
    /// still there (it used to be dropped every time).
    #[test]
    fn undo_and_redo_keep_the_selected_pi() {
        let mut app = straight_app("undo-keeps-pi");
        let pis = |app: &EditorApp| app.session.as_ref().unwrap().pis().to_vec();
        let third = pis(&app)[3].point;
        // A moved PI: the same PI stays selected.
        let second = pis(&app)[2].point;
        app.session.as_mut().unwrap().move_pi(2, Point { e: second.e + 5.0, ..second }).unwrap();
        app.selected_pi = Some(2);
        app.undo();
        assert_eq!(app.selected_pi, Some(2));
        // A PI deleted before it: Undo puts it back, the selection follows.
        app.session.as_mut().unwrap().delete_pi(1).unwrap();
        app.selected_pi = Some(2);
        assert_eq!(pis(&app)[2].point, third);
        app.undo();
        assert_eq!(app.selected_pi, Some(3));
        app.redo();
        assert_eq!(app.selected_pi, Some(2));
        // The selected PI is the one the Undo takes away: nothing selected.
        app.undo();
        app.selected_pi = Some(1);
        app.redo();
        assert_eq!(app.selected_pi, None);
    }

    /// Hunt 5, answer 3b: the Rename box opens with the old name selected,
    /// so the first key typed replaces it (the cursor sat at the end).
    #[test]
    fn the_rename_box_opens_with_the_old_name_selected() {
        let mut app = opened_app("rename-selected");
        let old = app.view.name.clone();
        app.open_rename_box(RenameKind::Alignment);
        let ctx = egui::Context::default();
        let pass = |events: Vec<Event>, app: &mut EditorApp| {
            let mut output = ctx.run_ui(RawInput { events, ..Default::default() }, |ui| app.rename_window(ui.ctx()));
            output.textures_delta.clear();
        };
        pass(Vec::new(), &mut app);
        assert_eq!(crate::ui_kit::selected_chars(&ctx, egui::Id::new(RENAME_BOX)), Some((0, old.chars().count())));
        pass(vec![Event::Text("Trunk".into())], &mut app);
        assert_eq!(app.rename.as_ref().map(|r| r.text.as_str()), Some("Trunk"), "typing replaced the old name");
    }

    fn frame(ctx: &egui::Context, events: Vec<Event>, app: &mut EditorApp) {
        let input = RawInput { events, ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| app.keyboard(ui));
        output.textures_delta.clear();
    }

    fn ctrl(key: Key) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND }
    }

    fn release(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }
    }

    fn escape() -> Event {
        Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    /// One headless frame of the plan canvas and its Labels box, with the
    /// canvas response made as the window makes it.
    fn plan_input_frame(ctx: &egui::Context, app: &mut EditorApp, events: Vec<Event>, time: f64) {
        let rect = canvas_rect();
        let input = RawInput { screen_rect: Some(rect), time: Some(time), events, ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            let response = ui.interact(rect, egui::Id::new("plan-canvas"), Sense::click_and_drag());
            app.canvas_input(&response, rect, ui);
            let painter = ui.painter().with_clip_rect(rect);
            labels_toggle::show(ui, "plan", &painter, rect, &mut app.visibility.labels, "hint");
        });
        output.textures_delta.clear();
    }

    fn pointer_button(pos: egui::Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    /// One egui frame in the order the window draws the plan's conflict
    /// warning and the Save review under it, so a key the warning handles is
    /// offered to the review too. Returns what the review asked for on each
    /// pass, so a stray Cancel shows even if egui runs another pass.
    fn conflict_under_review(ctx: &egui::Context, events: Vec<Event>, app: &mut EditorApp) -> Vec<ReviewAction> {
        let input = RawInput { events, ..Default::default() };
        let mut actions = Vec::new();
        let mut output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            app.conflict_window(&ctx);
            actions.push(app.save.as_mut().map_or(ReviewAction::None, |state| state.dialog.show(&ctx)));
        });
        output.textures_delta.clear();
        actions
    }

    /// The profile's conflict warning and its Save review, in the window's
    /// order, with what the review asked for on each pass.
    fn profile_conflict_under_review(
        ctx: &egui::Context,
        events: Vec<Event>,
        app: &mut EditorApp,
    ) -> Vec<ReviewAction> {
        let input = RawInput { events, ..Default::default() };
        let mut actions = Vec::new();
        let mut output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            app.profile_conflict_window(&ctx);
            actions.push(app.profile_save.as_mut().map_or(ReviewAction::None, |state| state.dialog.show(&ctx)));
        });
        output.textures_delta.clear();
        actions
    }

    #[test]
    fn profile_mode_builds_the_pane_from_the_project() {
        use civil_engine::profile::{Pvi, ProfileData};

        let project = temp("profile-mode");
        let data = curved();
        project.save_alignment(&data).unwrap();
        project
            .save_profile(&ProfileData {
                name: "FG".into(),
                alignment: "Main".into(),
                pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(190.0, 100.0)],
                ..Default::default()
            })
            .unwrap();
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, data, project);
        assert!(app.profile.is_none(), "the profile is read when first shown");
        app.set_mode(ViewMode::Profile);
        let profile = app.profile.expect("the first switch builds the pane");
        assert!(profile.bounds().is_some(), "the design profile is drawn");
        assert!(!profile.has_choice(), "one design profile opens at once");
    }

    /// A design profile with these PVIs, and a surface (ground) profile.
    fn design_profile(name: &str, alignment: &str, pvis: Vec<civil_engine::profile::Pvi>) -> civil_engine::profile::ProfileData {
        civil_engine::profile::ProfileData { name: name.into(), alignment: alignment.into(), pvis, ..Default::default() }
    }

    fn ground_profile(
        name: &str,
        alignment: &str,
        pvis: Vec<civil_engine::profile::Pvi>,
    ) -> civil_engine::profile::ProfileData {
        civil_engine::profile::ProfileData {
            name: name.into(),
            alignment: alignment.into(),
            source: civil_engine::profile::Source::Surface { surface: "Ground".into(), offset: 0.0 },
            pvis,
            ..Default::default()
        }
    }

    #[test]
    fn the_profile_pane_follows_an_edit_this_switch() {
        use civil_engine::profile::Pvi;

        let project = temp("profile-switch");
        let main = curved();
        project.save_alignment(&main).unwrap();
        let side = line("Side", (200.0, 200.0), (200.0, 320.0));
        project.save_alignment(&side).unwrap();
        project.save_profile(&design_profile("Main FG", "Main", vec![Pvi::new(0.0, 100.0), Pvi::new(190.0, 100.0)])).unwrap();
        project.save_profile(&design_profile("Side FG", "Side", vec![Pvi::new(0.0, 50.0), Pvi::new(120.0, 52.0)])).unwrap();
        project.save_profile(&ground_profile("Side EG", "Side", vec![Pvi::new(0.0, 49.0), Pvi::new(120.0, 51.0)])).unwrap();

        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, main, project);
        app.set_mode(ViewMode::Profile);
        assert_eq!(app.profile.as_ref().unwrap().view().unwrap().name, "Main FG");

        // Edit this on the background alignment: the profile pane reads the
        // new alignment's profiles, not the old ones.
        app.switch_alignment("Side");
        let profile = app.profile.as_ref().expect("the pane stays open");
        let view = profile.view().expect("Side's design profile");
        assert_eq!(view.name, "Side FG");
        assert_eq!(view.alignment, "Side");
        assert_eq!(profile.ground().map(|g| g.name.as_str()), Some("Side EG"));
    }

    #[test]
    fn the_profile_pane_follows_a_reload_from_disk() {
        use civil_engine::profile::Pvi;

        let project = temp("profile-reload");
        let main = curved();
        project.save_alignment(&main).unwrap();
        project.save_profile(&design_profile("FG", "Main", vec![Pvi::new(0.0, 100.0), Pvi::new(190.0, 100.0)])).unwrap();
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, main, project);
        app.set_mode(ViewMode::Profile);
        assert_eq!(app.profile.as_ref().unwrap().view().unwrap().pvis.len(), 2);

        // OCS rewrites the profile while the window is open; Reload must
        // take the file as it is now.
        app.project
            .save_profile(&design_profile(
                "FG",
                "Main",
                vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 102.0), Pvi::new(190.0, 100.0)],
            ))
            .unwrap();
        app.reload_from_disk("Main", "the unsaved edits were dropped");
        assert_eq!(app.profile.as_ref().unwrap().view().unwrap().pvis.len(), 3);
    }

    /// The [`straight`] alignment with a real surface named `Ground`, a
    /// ground profile `EG` (flat 100 m) and a design profile `FG` (also flat),
    /// opened in the window on the plan.
    fn follow_plan_app(tag: &str) -> EditorApp {
        use civil_engine::profile::Pvi;

        let project = temp(tag);
        let data = straight();
        project.save_alignment(&data).unwrap();
        save_ground_surface(&project);
        project.save_profile(&ground_profile("EG", "Main", vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, 100.0)])).unwrap();
        project.save_profile(&design_profile("FG", "Main", vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, 100.0)])).unwrap();
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        app_for(view, data, project)
    }

    #[test]
    fn a_plan_edit_follows_into_the_profile_ground_and_undo_puts_it_back() {
        let mut app = follow_plan_app("profile-follow-plan");
        app.set_mode(ViewMode::Both);
        let stored = app.profile.as_ref().unwrap().ground().cloned().expect("the stored ground");
        let stored_design = app.profile.as_ref().unwrap().view().cloned().expect("the design view");
        let files = project_files(&app.project.dir);
        assert!(!app.profile.as_ref().unwrap().ground_revised());

        // Move an interior PI as a grip drag would: the ground follows the
        // edited alignment at once, before any Save.
        app.session.as_mut().unwrap().move_pi(2, Point::new(51.0, 50.0)).unwrap();
        app.refresh_edited();
        let pane = app.profile.as_ref().unwrap();
        assert!(pane.ground_revised(), "the ground did not follow the plan edit");
        assert_ne!(pane.ground().unwrap().runs, stored.runs, "the ground is still the stored one");
        // The design profile is untouched, and nothing was written.
        assert!(!pane.has_unsaved(), "the plan edit dirtied the design profile");
        assert_eq!(pane.view(), Some(&stored_design), "the design view changed");
        assert_eq!(project_files(&app.project.dir), files, "a plan edit wrote a project file");

        // Undo back to the saved geometry restores the stored ground; Redo
        // re-samples it.
        app.undo();
        let pane = app.profile.as_ref().unwrap();
        assert!(!pane.ground_revised(), "the ground stayed re-sampled after undo");
        assert_eq!(pane.ground(), Some(&stored));
        app.redo();
        assert!(app.profile.as_ref().unwrap().ground_revised(), "the ground did not follow the redo");
    }

    #[test]
    fn a_plan_edit_made_before_the_profile_opened_shows_in_its_ground() {
        let mut app = follow_plan_app("profile-follow-later");
        assert!(app.profile.is_none(), "the pane is built when first shown");
        app.session.as_mut().unwrap().move_pi(2, Point::new(51.0, 50.0)).unwrap();
        app.refresh_edited();

        // Opening Both builds the pane from the project's files and then
        // follows the plan's unsaved edits.
        app.set_mode(ViewMode::Both);
        assert!(app.profile.as_ref().unwrap().ground_revised(), "the pane opened with the stored ground");
    }

    #[test]
    fn a_design_pick_keeps_the_ground_revised_along_the_plan() {
        use civil_engine::profile::Pvi;

        let project = temp("profile-pick-follow-plan");
        let data = straight();
        project.save_alignment(&data).unwrap();
        save_ground_surface(&project);
        project.save_profile(&ground_profile("EG", "Main", vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, 100.0)])).unwrap();
        project.save_profile(&design_profile("FG", "Main", vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, 100.0)])).unwrap();
        project.save_profile(&design_profile("FG2", "Main", vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, 100.0)])).unwrap();
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, data, project);
        app.set_mode(ViewMode::Both);
        // Several designs wait for a choice; pick one before any plan edit.
        app.profile.as_mut().unwrap().request_choose(&app.project, "FG");
        let stored = app.profile.as_ref().unwrap().ground().cloned().expect("the stored ground");

        // A plan edit re-samples the ground along the edited alignment.
        app.session.as_mut().unwrap().move_pi(2, Point::new(51.0, 50.0)).unwrap();
        app.refresh_edited();
        assert!(app.profile.as_ref().unwrap().ground_revised());

        // The design combo's pick re-reads the profile from the project, and
        // must not lose the plan's unsaved edits in the ground.
        app.profile.as_mut().unwrap().request_choose(&app.project, "FG2");
        assert_eq!(app.profile.as_ref().unwrap().shown(), Some("FG2"));
        assert!(!app.profile.as_ref().unwrap().ground_revised(), "show() kept the revision instead of flagging it");
        app.follow_plan_after_reread();
        let pane = app.profile.as_ref().unwrap();
        assert!(pane.ground_revised(), "the design pick put the stored ground back");
        assert_ne!(pane.ground().unwrap().runs, stored.runs, "the ground is still the stored one");
    }

    #[test]
    fn discarding_profile_edits_keeps_the_ground_revised_along_the_plan() {
        use civil_engine::profile::Pvi;

        // A window on Main with a recorded profile save, so Restore has a
        // list to offer.
        let project = temp("profile-discard-follow-plan");
        let data = straight();
        project.save_alignment(&data).unwrap();
        save_ground_surface(&project);
        project.save_profile(&ground_profile("EG", "Main", vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, 100.0)])).unwrap();
        project.save_profile(&design_profile("FG", "Main", vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, 100.0)])).unwrap();
        history::apply_profile(
            &project,
            &design_profile("FG", "Main", vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, 100.0)]),
            "test save",
        )
        .unwrap();
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, data, project);
        app.set_mode(ViewMode::Both);
        let stored = app.profile.as_ref().unwrap().ground().cloned().expect("the stored ground");

        // Unsaved plan and profile edits at once: the ground follows the plan.
        app.session.as_mut().unwrap().move_pi(2, Point::new(51.0, 50.0)).unwrap();
        app.refresh_edited();
        assert!(app.profile.as_mut().unwrap().set_elevation(1, 104.0), "the PVI edit applies");
        assert!(app.profile.as_ref().unwrap().ground_revised());

        // Restore's ask: Discard drops the profile's edits and re-reads the
        // profile from the project.
        app.open_profile_restore();
        assert!(app.profile_ask.is_some(), "the profile ask opens over the edits");
        app.click_profile_ask(ProfileAskClick::Discard);
        assert!(!app.profile.as_ref().unwrap().has_unsaved(), "Discard kept the profile edit");

        // The next frame puts the plan's unsaved edits back into the ground.
        app.follow_plan_after_reread();
        let pane = app.profile.as_ref().unwrap();
        assert!(pane.ground_revised(), "the ground went back to the stored one after Discard");
        assert_ne!(pane.ground().unwrap().runs, stored.runs, "the ground is still the stored one");
    }

    #[test]
    fn the_profile_pane_follows_a_restore() {
        use civil_engine::profile::Pvi;

        let project = temp("profile-restore");
        let main = curved();
        project.save_alignment(&main).unwrap();
        project.save_profile(&design_profile("FG", "Main", vec![Pvi::new(0.0, 100.0), Pvi::new(190.0, 100.0)])).unwrap();
        // A recorded profile save changes FG to three PVIs; something else
        // then changes it again on disk.
        let changed = design_profile(
            "FG",
            "Main",
            vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 102.0), Pvi::new(190.0, 100.0)],
        );
        history::apply_profile(&project, &changed, "profile test").unwrap();
        let outside = design_profile(
            "FG",
            "Main",
            vec![Pvi::new(0.0, 100.0), Pvi::new(60.0, 101.0), Pvi::new(120.0, 99.0), Pvi::new(190.0, 100.0)],
        );
        project.save_profile(&outside).unwrap();

        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, main, project);
        app.set_mode(ViewMode::Profile);
        assert_eq!(app.profile.as_ref().unwrap().view().unwrap().pvis.len(), 4);

        // Restoring the recorded save puts FG back as it was before it, and
        // the pane follows the restored data.
        let save = history::saves(&app.project)[0].id.clone();
        app.open_restore();
        app.pick_restore(&save);
        app.finish_restore();
        assert_eq!(app.profile.as_ref().unwrap().view().unwrap().pvis.len(), 2);
    }

    /// A point command's save names no alignment (3c0da2e): the window's
    /// Restore list has it all the same, and Restore puts the points back.
    #[test]
    fn the_restore_window_lists_a_point_save_and_puts_the_points_back() {
        let project = temp("restore-points");
        let main = curved();
        project.save_alignment(&main).unwrap();
        let points = project.dir.join("points.json");
        std::fs::write(&points, "before").unwrap();
        history::apply_files(&project, &[points.clone()], "Points: Delete Points", || std::fs::write(&points, "after").map_err(|e| e.to_string())).unwrap();
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, main, project);

        app.open_restore();
        let Some(RestoreState { step: RestoreStep::List(saves), .. }) = &app.restore else { panic!("the list opens: {:?}", app.save_notice.as_ref().map(|n| &n.lines)) };
        assert_eq!(saves.len(), 1);
        assert!(restore_view::save_row(&saves[0]).ends_with("Points: Delete Points  \u{b7}  points and point groups"));
        let id = saves[0].id.clone();
        app.pick_restore(&id);
        app.finish_restore();
        assert_eq!(std::fs::read_to_string(&points).unwrap(), "before");
        let state = app.restore.as_ref().expect("the list stays open");
        assert_eq!(state.restored.as_deref(), Some("Points: Delete Points"));
        assert!(state.error.is_none(), "{:?}", state.error);
    }

    #[test]
    fn ctrl_z_and_y_edit_the_profile_session_in_profile_mode() {
        use civil_engine::profile::Pvi;

        let project = temp("profile-keys");
        let main = curved();
        project.save_alignment(&main).unwrap();
        project
            .save_profile(&design_profile(
                "FG",
                "Main",
                vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 102.0), Pvi::new(190.0, 100.0)],
            ))
            .unwrap();
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, main, project);
        app.set_mode(ViewMode::Profile);
        let profile = app.profile.as_mut().expect("the pane is built");
        assert!(profile.set_elevation(1, 103.0));
        assert!(profile.has_unsaved());

        let ctx = egui::Context::default();
        let pressed = vec![Event::ModifiersChanged(Modifiers::COMMAND), ctrl(Key::Z)];
        frame(&ctx, pressed, &mut app);
        let profile = app.profile.as_ref().expect("the pane stays open");
        assert_eq!(profile.view().unwrap().pvis[1].pvi.elevation, 102.0, "Ctrl+Z undoes the profile edit");
        assert!(!profile.has_unsaved());

        frame(&ctx, vec![release(Key::Z), release(Key::Y)], &mut app);
        frame(&ctx, vec![Event::ModifiersChanged(Modifiers::COMMAND), ctrl(Key::Y)], &mut app);
        let profile = app.profile.as_ref().expect("the pane stays open");
        assert_eq!(profile.view().unwrap().pvis[1].pvi.elevation, 103.0, "Ctrl+Y reapplies it");
    }

    #[test]
    fn the_profile_choice_holds_the_shortcuts_in_both_mode() {
        use civil_engine::profile::Pvi;

        let project = temp("profile-modal-keys");
        let main = curved();
        project.save_alignment(&main).unwrap();
        for name in ["FG", "Other"] {
            project
                .save_profile(&design_profile(name, "Main", vec![Pvi::new(0.0, 100.0), Pvi::new(190.0, 100.0)]))
                .unwrap();
        }
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, main, project);
        app.set_mode(ViewMode::Both);
        assert!(app.profile.as_ref().unwrap().has_choice(), "two design profiles ask");

        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).unwrap();
        app.refresh_edited();
        let ctx = egui::Context::default();
        frame(&ctx, vec![Event::ModifiersChanged(Modifiers::COMMAND), ctrl(Key::Z)], &mut app);
        let session = app.session.as_ref().unwrap();
        assert!(session.can_undo(), "Ctrl+Z ran behind the profile's ask");
        assert!((curve_radius(session) - 75.0).abs() < 1e-9);

        // Answering the Choice shows the profile; the shortcut reaches the
        // plan again.
        app.profile.as_mut().unwrap().choose(&app.project, "FG");
        frame(&ctx, vec![release(Key::Z)], &mut app);
        frame(&ctx, vec![Event::ModifiersChanged(Modifiers::COMMAND), ctrl(Key::Z)], &mut app);
        let session = app.session.as_ref().unwrap();
        assert!(!session.can_undo());
        assert!((curve_radius(session) - 50.0).abs() < 1e-9, "{}", curve_radius(session));
    }

    #[test]
    fn undo_and_redo_shortcuts_do_nothing_while_the_save_review_is_open() {
        let mut app = opened_app("review-keys");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        app.open_save();
        assert!(app.save.is_some(), "the review opens");

        let ctx = egui::Context::default();
        let pressed = vec![Event::ModifiersChanged(Modifiers::COMMAND), ctrl(Key::Z), ctrl(Key::Y)];
        frame(&ctx, pressed, &mut app);
        let session = app.session.as_ref().expect("the session stays open");
        assert!(session.can_undo(), "Ctrl+Z moved the stack behind the review");
        assert!((curve_radius(session) - 75.0).abs() < 1e-9, "the reviewed geometry changed");

        // Once the review is gone the shortcut reaches the session again.
        app.save = None;
        frame(&ctx, vec![release(Key::Z), release(Key::Y)], &mut app);
        frame(&ctx, vec![ctrl(Key::Z)], &mut app);
        let session = app.session.as_ref().expect("the session stays open");
        assert!(!session.can_undo(), "Ctrl+Z is ignored after the review closes");
        assert!((curve_radius(session) - 50.0).abs() < 1e-9, "{}", curve_radius(session));
    }

    fn other_alignment(view: &AlignmentView, name: &str) -> Vec<Point> {
        view.layers
            .iter()
            .find_map(|layer| match layer {
                Layer::OtherAlignment { name: n, line } if n == name => Some(line.points.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("'{name}' is not a background layer"))
    }

    #[test]
    fn a_save_rebuilds_the_plan_so_other_alignments_show_the_saved_geometry() {
        let project = temp("save-rebuild");
        let data = curved();
        project.save_alignment(&data).unwrap();
        let mut offset = line("Main Offset", (0.0, 5.0), (100.0, 5.0));
        offset.offset_of = Some(OffsetOf { parent: "Main".into(), offset: 5.0, ..Default::default() });
        project.save_alignment(&offset).unwrap();

        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, data, project);
        let before = other_alignment(&app.view, "Main Offset");

        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        app.open_save();
        assert!(app.save.is_some(), "the review opens");
        app.finish_save(Decision::Save);

        // The save rebuilt the offset alignment too, and the plan now shows
        // its saved geometry rather than the pre-save one.
        let after = other_alignment(&app.view, "Main Offset");
        assert_ne!(before, after, "the plan kept the pre-save offset geometry");
        let fresh = AlignmentView::build(&app.project, "Main", None).unwrap();
        assert_eq!(
            after,
            other_alignment(&fresh, "Main Offset"),
            "the background layer is what a fresh build of the saved project shows"
        );

        // The session restarted from the saved data: nothing to undo or save.
        let session = app.session.as_ref().expect("the saved alignment reopens");
        assert!(!session.can_undo() && !session.can_redo());
        assert!(session.changed_elements().is_empty());
        assert!(!app.dirty);
    }

    #[test]
    fn a_refused_pi_rebuild_offers_the_choice_and_edit_as_it_is_opens_it() {
        let project = temp("refused-choice");
        let data = refused_pi();
        project.save_alignment(&data).unwrap();
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, data, project);
        let choice = app.choice.as_ref().expect("a refused PI rebuild offers the choice");
        assert!(choice.edit_as_is, "the PI table opens for editing");
        assert!(choice.tangent, "the tangent rebuild builds");
        assert!(app.session.is_none());

        app.start_editing_as_it_is();
        assert!(app.session.is_some(), "option C opens the refused chain: {:?}", app.session_error);
        assert!(app.choice.is_none());
    }

    #[test]
    fn an_edit_as_is_save_on_a_refused_alignment_writes_and_records_history() {
        let project = temp("refused-save");
        let data = refused_pi();
        project.save_alignment(&data).unwrap();
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, data, project);
        app.start_editing_as_it_is();
        let session = app.session.as_mut().expect("option C opens the refused chain");
        session.set_radius(1, Some(30.0)).expect("the radius edit builds around the curve");
        app.refresh_edited();
        assert!(app.dirty, "the radius change is a saveable edit");

        app.open_save();
        assert!(app.save.is_some(), "the review opens");
        app.finish_save(Decision::Save);
        assert!(app.session_error.is_none(), "{:?}", app.session_error);

        let written = app.project.alignment("Main").expect("the save wrote the alignment");
        let built = civil_engine::alignment::Alignment::new(&written).expect("the saved data builds");
        let Element::Curve(curve) = &built.elements[1] else { panic!("the second element is the curve") };
        assert!((curve.radius - 30.0).abs() < 1e-9, "{}", curve.radius);
        assert_eq!(civil_engine::history::saves(&app.project).len(), 1, "the save is a history entry");
        let session = app.session.as_ref().expect("the saved alignment reopens for editing");
        assert!(session.changed_elements().is_empty(), "the session restarted from the save");
    }

    #[test]
    fn the_open_choice_opens_the_tangent_preview_with_both_geometries() {
        let mut app = choice_app("tangent-open");
        app.start_tangent_rebuild();
        let preview = app.tangent.as_ref().expect("the preview opens");
        assert!(!preview.old_strokes().is_empty());
        assert!(!preview.new_strokes().is_empty());
        assert!(preview.corner_count() >= 1);
        assert!(preview.largest_shift() >= 0.0);
        assert!(app.session.is_none(), "the preview does not start an edit session");
    }

    #[test]
    fn cancelling_the_tangent_preview_writes_nothing() {
        let mut app = choice_app("tangent-cancel");
        let before = tree(&app.project.dir);
        app.start_tangent_rebuild();
        assert!(app.tangent.is_some(), "the preview opens");
        app.cancel_tangent();
        assert!(app.tangent.is_none());
        assert!(app.choice.is_some(), "the open-time choice is still there");
        assert_eq!(tree(&app.project.dir), before, "Cancel wrote something");
    }

    #[test]
    fn a_tangent_save_as_new_opens_the_new_alignment_and_keeps_the_original() {
        let mut app = choice_app("tangent-save");
        let original_path = app.project.alignment_path("Main");
        let before = std::fs::read(&original_path).unwrap();
        app.start_tangent_rebuild();
        let new_name = app.tangent.as_ref().expect("the preview opens").new_name.clone();
        assert_ne!(new_name, "Main");

        app.save_tangent();
        assert!(app.tangent.is_none(), "the preview closes after the save");
        assert!(app.choice.is_none(), "the choice is settled");
        assert_eq!(std::fs::read(&original_path).unwrap(), before, "the original changed");
        assert!(app.project.alignment(&new_name).is_ok(), "the new alignment is in the project");
        assert_eq!(app.view.name, new_name, "the window shows the saved alignment");
        assert!(app.session.is_some(), "the saved alignment opens for editing");
        let notice = app.save_notice.as_ref().expect("the save is reported");
        assert!(
            notice.lines.iter().any(|l| l.text.contains("as a new alignment")),
            "{:?}",
            notice.lines
        );
    }

    #[test]
    fn replacing_with_a_tangent_rebuild_overwrites_the_original() {
        let mut app = choice_app("tangent-replace");
        app.start_tangent_rebuild();
        app.tangent.as_mut().expect("the preview opens").replace = true;
        app.save_tangent();
        assert!(app.tangent.is_none());
        assert_eq!(app.view.name, "Main");
        assert!(app.session.is_some());
        assert_eq!(
            app.project.alignment("Main").unwrap().coord_geom.len(),
            3,
            "the original now holds the tangent rebuild"
        );
        let notice = app.save_notice.as_ref().expect("the save is reported");
        assert!(notice.lines.iter().any(|l| l.text.contains("Replaced")), "{:?}", notice.lines);
    }

    #[test]
    fn the_rebuild_tool_previews_the_saved_alignment_and_refuses_unsaved_edits() {
        let mut app = choice_app("rebuild-tool");
        app.start_editing_as_it_is();
        assert!(app.session.is_some());
        app.dirty = true;
        app.rebuild_tool();
        assert!(app.tangent.is_none(), "unsaved edits are not left out silently");
        let notice = app.save_notice.as_ref().expect("the refusal is said");
        assert!(notice.lines.iter().any(|l| l.text.contains("Save or undo")), "{:?}", notice.lines);
        app.dirty = false;
        app.rebuild_tool();
        assert!(app.tangent.is_some(), "the preview opens from the tool");
        assert!(app.session.is_some(), "the editing session waits underneath");
        app.cancel_tangent();
        assert!(app.session.is_some());
    }

    /// [`curved`] with a different radius, to change "Main"'s file from
    /// outside the window.
    fn curved_radius(radius: f64) -> AlignmentData {
        let pis = [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(0.0, 100.0), Some(radius)),
            Pi::new(Point::new(100.0, 100.0), None),
        ];
        AlignmentData { name: Some("Main".into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
    }

    /// A window on "Main" with "Side" drawn as a background alignment.
    fn two_alignment_app(tag: &str) -> EditorApp {
        let project = temp(tag);
        let data = curved();
        project.save_alignment(&data).unwrap();
        project.save_alignment(&line("Side", (0.0, 200.0), (100.0, 200.0))).unwrap();
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        app_for(view, data, project)
    }

    fn background_names(app: &EditorApp) -> Vec<&str> {
        app.view
            .layers
            .iter()
            .filter_map(|layer| match layer {
                Layer::OtherAlignment { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_clean_switch_to_a_background_alignment_reopens_the_window_on_it() {
        let mut app = two_alignment_app("switch-clean");
        assert_eq!(app.view.name, "Main");
        assert_eq!(background_names(&app), vec!["Side"]);

        app.edit_this("Side");

        // The title, table and session follow the new alignment; the old
        // one becomes background context.
        assert_eq!(app.view.name, "Side");
        assert_eq!(app.view.elements.len(), 1, "the table shows Side's element");
        let session = app.session.as_ref().expect("Side opens for editing");
        assert_eq!(session.alignment().elements.len(), 1);
        assert!(session.changed_elements().is_empty());
        assert!(!app.dirty);
        assert_eq!(background_names(&app), vec!["Main"]);
        assert!(app.background.is_none(), "the offer is spent");
        assert!(app.fit_requested, "Fit follows the switch");
        // The file as read is the baseline: a Save of the new alignment
        // must not warn about it.
        assert_eq!(app.baseline, Some(std::fs::read(app.project.alignment_path("Side")).unwrap()));

        // Restore follows the alignment: Side has no saves.
        app.open_restore();
        let notice = app.save_notice.as_ref().expect("the refusal is a notice");
        assert!(notice.lines[0].text.contains("'Side'"), "{:?}", notice.lines);
    }

    #[test]
    fn switching_with_unsaved_edits_asks_and_cancel_keeps_editing() {
        let mut app = two_alignment_app("switch-ask");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        let before = std::fs::read(app.project.alignment_path("Main")).unwrap();

        app.edit_this("Side");
        assert_eq!(app.switch.as_ref().expect("the ask opens").name, "Side");
        assert_eq!(app.view.name, "Main", "the switch happened before the ask");

        app.click_switch(SwitchClick::Cancel);
        assert!(app.switch.is_none());
        assert_eq!(app.view.name, "Main");
        assert!(app.dirty, "the edits were dropped");
        let session = app.session.as_ref().expect("the session stays open");
        assert!((curve_radius(session) - 75.0).abs() < 1e-9);
        assert_eq!(
            std::fs::read(app.project.alignment_path("Main")).unwrap(),
            before,
            "Cancel wrote something"
        );
    }

    #[test]
    fn saving_first_from_the_switch_ask_saves_then_switches() {
        let mut app = two_alignment_app("switch-save-first");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();

        app.edit_this("Side");
        app.click_switch(SwitchClick::SaveFirst);
        assert!(app.switch.is_none(), "the ask closed");
        assert!(app.save.is_some(), "the Save review opens");
        assert_eq!(app.switch_after_save.as_deref(), Some("Side"));

        app.finish_save(Decision::Save);
        assert_eq!(app.view.name, "Side", "the switch did not wait for the save");
        assert!(app.switch_after_save.is_none(), "the pending switch was left set");
        assert!((stored_radius(&app.project) - 75.0).abs() < 1e-9, "the edit was not saved");
    }

    #[test]
    fn discarding_from_the_switch_ask_switches_without_writing() {
        let mut app = two_alignment_app("switch-discard");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        let before = std::fs::read(app.project.alignment_path("Main")).unwrap();

        app.edit_this("Side");
        app.click_switch(SwitchClick::Discard);
        assert!(app.switch.is_none());
        assert_eq!(app.view.name, "Side");
        assert_eq!(
            std::fs::read(app.project.alignment_path("Main")).unwrap(),
            before,
            "Discard wrote something"
        );
        assert!((stored_radius(&app.project) - 50.0).abs() < 1e-9);
    }

    #[test]
    fn discarding_to_a_target_that_cannot_open_keeps_the_edits() {
        let mut app = two_alignment_app("switch-discard-fails");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        let before = std::fs::read(app.project.alignment_path("Main")).unwrap();
        // A target the plan cannot build, so the switch would fail.
        app.project
            .save_alignment(&AlignmentData { name: Some("Broken".into()), coord_geom: Vec::new(), ..Default::default() })
            .unwrap();

        app.edit_this("Broken");
        assert_eq!(app.switch.as_ref().expect("the ask opens").name, "Broken");
        app.click_switch(SwitchClick::Discard);
        assert!(app.switch.is_none(), "the ask closes");
        assert_eq!(app.view.name, "Main", "the window stays put");
        assert!(app.dirty, "this window's edits were dropped");
        let session = app.session.as_ref().expect("the session stays open");
        assert!((curve_radius(session) - 75.0).abs() < 1e-9, "the edit was dropped");
        assert_eq!(
            std::fs::read(app.project.alignment_path("Main")).unwrap(),
            before,
            "Discard wrote something"
        );
        let notice = app.save_notice.as_ref().expect("the refusal is a notice");
        assert!(notice.lines.iter().any(|line| line.text.contains("'Broken' cannot be opened")), "{:?}", notice.lines);
    }

    #[test]
    fn closing_with_no_edits_closes_at_once() {
        let mut app = opened_app("close-clean");
        app.request_close();
        assert!(app.close_now, "a clean window closes at once");
        assert!(!app.close_ask, "a clean window has nothing to ask");
    }

    #[test]
    fn a_finished_drive_run_closes_without_asking_about_its_edits() {
        let mut app = opened_app("drive-close");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        assert!(app.dirty);
        // A script cannot answer the close ask, so the run ends without it
        // and writes nothing: the shots show the edits, Save was never
        // pressed.
        let before = tree(&app.project.dir);
        app.finish_drive();
        assert!(app.close_now, "the driven run closes");
        assert!(!app.close_ask, "the driven run does not ask");
        assert_eq!(tree(&app.project.dir), before, "the driven run wrote the project");
    }

    #[test]
    fn closing_with_plan_edits_asks_and_cancel_keeps_the_window() {
        let mut app = opened_app("close-ask");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();

        app.request_close();
        assert!(app.close_ask, "the ask opens over unsaved edits");
        assert!(!app.close_now, "the window closed before the ask was answered");

        app.click_close(CloseClick::Cancel);
        assert!(!app.close_ask);
        assert!(!app.close_now);
        assert!(app.dirty, "Cancel dropped the edit");
    }

    #[test]
    fn closing_with_discard_drops_the_edits_and_closes() {
        let mut app = opened_app("close-discard");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        let before = std::fs::read(app.project.alignment_path("Main")).unwrap();

        app.request_close();
        app.click_close(CloseClick::Discard);
        assert!(app.close_now, "Discard closes the window");
        assert!(!app.dirty, "the edits were kept");
        assert_eq!(
            std::fs::read(app.project.alignment_path("Main")).unwrap(),
            before,
            "Discard wrote something"
        );
    }

    #[test]
    fn closing_with_save_writes_through_the_review_and_closes() {
        let mut app = opened_app("close-save");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();

        app.request_close();
        app.click_close(CloseClick::Save);
        assert!(app.save.is_some(), "the Save review opens");
        assert!(!app.close_now, "the window closed before the review was answered");

        app.finish_save(Decision::Save);
        app.finish_close();
        assert!(app.close_now, "the window did not close after the save");
        assert!((stored_radius(&app.project) - 75.0).abs() < 1e-9, "the edit was not saved");
    }

    #[test]
    fn cancelling_the_close_save_review_keeps_the_window_open() {
        let mut app = opened_app("close-save-cancel");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();

        app.request_close();
        app.click_close(CloseClick::Save);
        app.finish_save(Decision::Cancel);
        app.finish_close();
        assert!(!app.close_now, "Cancel in the review still closed the window");
        assert!(!app.close_after_save, "the pending close was left set");
        assert!(app.dirty);
    }

    #[test]
    fn closing_with_profile_edits_saves_through_the_profile_review() {
        let mut app = profile_app("close-profile-save");
        edit_profile(&mut app);

        app.request_close();
        assert!(app.close_ask, "the profile's unsaved edits open the ask");
        app.click_close(CloseClick::Save);
        assert!(app.profile_save.is_some(), "the profile Save review opens");
        app.finish_profile_save(profile_save_view::Decision::Save);
        app.finish_close();
        assert!(app.close_now, "the window did not close after the profile save");
        assert!((stored_elevation(&app.project, "FG", 1) - 104.0).abs() < 1e-9, "the edit was not saved");
    }

    #[test]
    fn closing_with_both_edited_saves_them_in_one_review() {
        let mut app = profile_app("close-both-save");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        edit_profile(&mut app);

        app.request_close();
        app.click_close(CloseClick::Save);
        // Profile view's Save is the one review, and it carries the plan's
        // edits too: no ask stands between the two views.
        assert!(app.profile_save.is_some(), "the one Save review did not open");
        assert!(app.profile_ask.is_none(), "an ask stood between the views");
        assert!(!app.close_now);
        let dialog = &app.profile_save.as_ref().unwrap().dialog;
        assert!(dialog.title.contains("and profile"), "{}", dialog.title);
        assert!(dialog.sections.iter().any(|s| s.title == "Alignment changes"), "{:?}", dialog.sections);

        app.finish_profile_save(profile_save_view::Decision::Save);
        app.finish_close();
        assert!(app.close_now, "the window did not close after the save");
        assert!((stored_radius(&app.project) - 75.0).abs() < 1e-9);
        assert!((stored_elevation(&app.project, "FG", 1) - 104.0).abs() < 1e-9);
    }

    #[test]
    fn cancelling_the_one_save_keeps_the_window_with_both_edits() {
        let mut app = profile_app("close-both-cancel");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        edit_profile(&mut app);

        app.request_close();
        app.click_close(CloseClick::Save);
        app.finish_profile_save(profile_save_view::Decision::Cancel);
        app.finish_close();
        assert!(!app.close_now, "Cancel in the review still closed the window");
        assert!(!app.close_after_save, "the pending close was left set");
        assert!(app.dirty && app.profile.as_ref().unwrap().has_unsaved());
    }

    #[test]
    fn deleting_asks_about_unsaved_edits_first_then_moves_the_files_and_switches() {
        let mut app = two_alignment_app("delete-switch");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();

        app.open_delete();
        assert!(
            matches!(app.delete.as_ref().map(|state| &state.step), Some(DeleteStep::Unsaved)),
            "unsaved edits are asked about first"
        );
        app.click_delete(DeleteClick::Cancel);
        assert!(app.delete.is_none() && app.dirty, "Cancel kept the edits");
        assert!(app.project.alignment("Main").is_ok());

        app.open_delete();
        app.click_delete(DeleteClick::Discard);
        assert!(
            matches!(app.delete.as_ref().map(|state| &state.step), Some(DeleteStep::Confirm(_))),
            "the confirmation follows the discard"
        );
        assert!(!app.dirty, "Discard dropped the edit");

        app.click_delete(DeleteClick::Delete);
        assert!(app.delete.is_none());
        assert!(app.project.alignment("Main").is_err(), "Main is gone from the project");
        assert!(!app.project.alignment_path("Main").exists());
        assert!(
            app.project.dir.join("align").join("deleted").join("Main.json").exists(),
            "the file is kept in align/deleted/"
        );
        assert_eq!(app.view.name, "Side", "the window moved to another alignment");
        assert!(!app.close_now);
        let notice: Vec<&str> = app.save_notice.as_ref().unwrap().lines.iter().map(|line| line.text.as_str()).collect();
        assert!(
            notice.iter().any(|line| line.contains("Deleted 'Main'") && line.contains("align/deleted")),
            "{notice:?}"
        );
    }

    #[test]
    fn the_delete_confirmation_names_what_depends_on_the_alignment() {
        use civil_engine::profile::Pvi;

        let project = temp("delete-users");
        let data = curved();
        project.save_alignment(&data).unwrap();
        project.save_alignment(&line("Side", (0.0, 200.0), (100.0, 200.0))).unwrap();
        project
            .save_profile(&design_profile("FG", "Main", vec![Pvi::new(0.0, 100.0), Pvi::new(190.0, 100.0)]))
            .unwrap();
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, data, project);

        app.open_delete();
        let DeleteStep::Confirm(dependents) = &app.delete.as_ref().unwrap().step else {
            panic!("a clean window goes straight to the confirmation")
        };
        assert_eq!(dependents.profiles, ["FG"]);
        assert!(dependents.summary().contains(&"profile 'FG'".to_owned()), "{:?}", dependents.summary());
        app.click_delete(DeleteClick::Cancel);
        assert!(app.project.alignment("Main").is_ok(), "Cancel removes nothing");
    }

    /// The Rename alignment tool on a clean window goes straight to the name
    /// box; a used or unusable name is refused with the box kept; a good one
    /// renames through the history and the window moves to the new name, and
    /// Restore puts the old name back.
    #[test]
    fn renaming_the_alignment_goes_through_the_history() {
        use civil_engine::profile::Pvi;

        let project = temp("rename-align");
        let data = curved();
        project.save_alignment(&data).unwrap();
        project.save_alignment(&line("Side", (0.0, 200.0), (100.0, 200.0))).unwrap();
        project.save_profile(&design_profile("FG", "Main", vec![Pvi::new(0.0, 100.0), Pvi::new(190.0, 100.0)])).unwrap();
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, data, project);

        app.open_rename(RenameKind::Alignment);
        assert!(app.delete.is_none() && app.rename.is_some(), "a clean window goes straight to the name box");
        assert_eq!(app.rename.as_ref().unwrap().text, "Main");
        for (text, error) in [("", "Type a name"), ("side", "already an alignment named 'side'"), ("Main", "already called"), ("A/B", "can't start with")] {
            app.rename.as_mut().unwrap().text = text.into();
            app.finish_rename();
            let state = app.rename.as_ref().expect("the box stays open");
            assert!(state.error.as_deref().unwrap().contains(error), "{text}: {:?}", state.error);
        }
        assert!(app.project.alignment("Main").is_ok() && history::saves(&app.project).is_empty(), "a refusal writes nothing");

        app.rename.as_mut().unwrap().text = " Highway ".into();
        app.finish_rename();
        assert!(app.rename.is_none());
        assert!(app.project.alignment("Main").is_err() && app.project.alignment("Highway").is_ok());
        assert_eq!(app.project.profiles("Highway")[0].alignment, "Highway");
        assert_eq!(app.view.name, "Highway", "the window moved to the new name");
        let saves = history::saves(&app.project);
        assert_eq!(saves.len(), 1);
        assert_eq!(saves[0].renamed, [["Main".to_string(), "Highway".to_string()]]);

        history::restore(&app.project, &saves[0].id).unwrap();
        assert!(app.project.alignment("Main").is_ok() && app.project.alignment("Highway").is_err());
        assert_eq!(app.project.profiles("Main")[0].alignment, "Main");
    }

    #[test]
    fn rename_asks_about_unsaved_edits_first_and_cancel_forgets_it() {
        let mut app = two_alignment_app("rename-unsaved");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();

        app.open_rename(RenameKind::Alignment);
        assert!(matches!(app.delete.as_ref().map(|s| &s.step), Some(DeleteStep::Unsaved)), "unsaved edits are asked about first");
        assert_eq!(app.rename_pending, Some(RenameKind::Alignment));
        app.click_delete(DeleteClick::Cancel);
        assert!(app.delete.is_none() && app.rename.is_none() && app.rename_pending.is_none());
        assert!(app.dirty, "Cancel kept the edit");

        // Save first: the name box (not the delete confirmation) follows the write.
        app.open_rename(RenameKind::Alignment);
        app.click_delete(DeleteClick::SaveFirst);
        assert!(app.save.is_some(), "the Save review opens");
        app.finish_save(Decision::Save);
        assert!((stored_radius(&app.project) - 75.0).abs() < 1e-9, "the edit was saved first");
        assert!(app.delete.is_none(), "no delete confirmation");
        assert!(app.rename.is_some(), "the name box follows the save");
        app.rename = None;

        // A later Delete is a delete, not the rename that was started before.
        app.open_delete();
        assert!(matches!(app.delete.as_ref().map(|s| &s.step), Some(DeleteStep::Confirm(_))));
        app.click_delete(DeleteClick::Cancel);
        assert!(app.project.alignment("Main").is_ok());

        // Discard drops the edits and goes to the box.
        app.session.as_mut().unwrap().set_radius(1, Some(80.0)).expect("the radius edit applies");
        app.refresh_edited();
        app.open_rename(RenameKind::Alignment);
        app.click_delete(DeleteClick::Discard);
        assert!(app.rename.is_some() && !app.dirty);
    }

    #[test]
    fn renaming_the_profile_keeps_it_shown_and_restore_undoes_it() {
        let mut app = profile_app("rename-profile");
        app.open_rename(RenameKind::Profile);
        assert_eq!(app.rename.as_ref().unwrap().text, "FG");
        app.rename.as_mut().unwrap().text = "FG".into();
        app.finish_rename();
        assert!(app.rename.as_ref().unwrap().error.as_deref().unwrap().contains("already called"));

        app.rename.as_mut().unwrap().text = "Finished".into();
        app.finish_rename();
        assert!(app.rename.is_none());
        let names: Vec<String> = app.project.profiles("Main").into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["Finished"]);
        assert_eq!(app.profile.as_ref().unwrap().shown(), Some("Finished"), "the pane shows the renamed profile");
        assert_eq!(app.view.name, "Main");

        let id = history::saves(&app.project)[0].id.clone();
        history::restore(&app.project, &id).unwrap();
        let names: Vec<String> = app.project.profiles("Main").into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["FG"]);
    }

    #[test]
    fn the_profile_delete_confirmation_removes_the_shown_profile_through_history() {
        let mut app = profile_app("profile-delete");
        app.open_profile_delete();
        let state = app.profile_delete.as_ref().expect("the confirmation opens");
        assert_eq!(state.name, "FG");
        assert!(state.dependents.is_empty(), "{:?}", state.dependents.summary());

        app.finish_profile_delete();
        assert!(app.profile_delete.is_none());
        assert!(!app.project.profiles("Main").iter().any(|p| p.name == "FG"), "FG is gone from the project");
        assert!(app.project.dir.join("profile").join("Main").join("deleted").join("FG.json").exists(), "the file is kept in profile/Main/deleted/");
        let notice: Vec<&str> = app.save_notice.as_ref().unwrap().lines.iter().map(|line| line.text.as_str()).collect();
        assert!(notice.iter().any(|line| line.contains("Deleted profile 'FG'") && line.contains("deleted")), "{notice:?}");
        // A version-history entry holds it, so Restore can put it back.
        let saves = civil_engine::history::saves(&app.project);
        assert!(saves.iter().any(|s| s.label == PROFILE_DELETE_HISTORY_LABEL), "{saves:?}");
        // The pane re-reads the project: no design profile is shown now.
        assert!(app.profile.as_ref().unwrap().shown().is_none());
    }

    #[test]
    fn restore_is_reachable_with_no_design_profile_and_brings_a_deleted_profile_back() {
        let mut app = profile_app("profile-delete-restore");
        app.open_profile_delete();
        app.finish_profile_delete();
        assert!(app.profile.as_ref().unwrap().shown().is_none());

        app.open_profile_restore();
        let state = app.restore.as_ref().expect("the list opens with no profile shown");
        let RestoreStep::List(listed) = &state.step else { panic!("the list step") };
        let delete = listed.iter().find(|s| s.label == PROFILE_DELETE_HISTORY_LABEL).expect("the delete is listed");
        let id = delete.id.clone();
        app.pick_restore(&id);
        app.finish_restore();
        assert!(app.project.profiles("Main").iter().any(|p| p.name == "FG"), "FG is back in the project");
        assert_eq!(app.profile.as_ref().unwrap().shown(), Some("FG"), "the pane shows it again");
    }

    #[test]
    fn restore_lists_a_deleted_profile_while_another_one_is_shown() {
        let mut app = profile_app("profile-delete-restore-two");
        app.project
            .save_profile(&design_profile(
                "FG2",
                "Main",
                vec![civil_engine::profile::Pvi::new(0.0, 90.0), civil_engine::profile::Pvi::new(190.0, 91.0)],
            ))
            .unwrap();
        app.open_profile_delete();
        app.finish_profile_delete();
        assert!(!app.project.profiles("Main").iter().any(|p| p.name == "FG"), "FG is deleted");
        assert!(app.profile.as_ref().unwrap().shown().is_some(), "another profile stays shown");

        app.open_profile_restore();
        let state = app.restore.as_ref().expect("the list opens");
        let RestoreStep::List(listed) = &state.step else { panic!("the list step") };
        let shown = app.profile.as_ref().and_then(ProfilePane::shown).unwrap().to_owned();
        assert!(profile_save_view::lists_other_profiles(&app.project, "Main", &shown, listed), "the delete is another profile's");
        let delete = listed.iter().find(|s| s.label == PROFILE_DELETE_HISTORY_LABEL).expect("the delete is listed");
        let id = delete.id.clone();
        app.pick_restore(&id);
        app.finish_restore();
        assert!(app.project.profiles("Main").iter().any(|p| p.name == "FG"), "FG is back in the project");
    }

    #[test]
    fn restore_list_wording_names_deleted_profiles_only_when_listed() {
        let own = restore_list_wording(RestoreTarget::Profile, "Main", "FG2", false);
        assert_eq!(own.0, "Restore profile 'FG2' on 'Main'?");
        assert!(own.1.starts_with("This profile's saves"));
        let mixed = restore_list_wording(RestoreTarget::Profile, "Main", "FG2", true);
        assert_eq!(mixed.0, "Restore a profile on 'Main'?");
        assert!(mixed.1.contains("no longer exist"), "{}", mixed.1);
    }

    #[test]
    fn the_profile_delete_is_refused_while_a_corridor_uses_it() {
        let mut app = profile_app("profile-delete-corridor");
        let corridor = civil_engine::corridor::CorridorData {
            name: "C".into(),
            alignment: "Main".into(),
            profile: "FG".into(),
            assembly: "Road".into(),
            surface: None,
            start: None,
            end: None,
            frequency: 10.0,
            targets: vec![],
            elevation_targets: vec![],
            regions: vec![],
            slots: Default::default(),
            curve_frequency: None,
        };
        let dir = app.project.dir.join("corridor");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("C.json"), serde_json::to_string(&corridor).unwrap()).unwrap();

        app.open_profile_delete();
        let dependents = &app.profile_delete.as_ref().unwrap().dependents;
        assert_eq!(dependents.corridors, ["C"]);
        assert!(dependents.summary().contains(&"corridor 'C'".to_owned()), "{:?}", dependents.summary());

        app.finish_profile_delete();
        assert!(app.project.profiles("Main").iter().any(|p| p.name == "FG"), "the profile stays");
        let notice: Vec<&str> = app.save_notice.as_ref().unwrap().lines.iter().map(|line| line.text.as_str()).collect();
        assert!(notice.iter().any(|line| line.contains("was not deleted") && line.contains("corridor 'C'")), "{notice:?}");
    }

    #[test]
    fn deleting_the_only_alignment_closes_the_window() {
        let mut app = opened_app("delete-only");
        app.open_delete();
        app.click_delete(DeleteClick::Delete);
        assert!(app.close_now, "with no alignment left the window closes");
        assert!(app.project.alignment("Main").is_err());
    }

    #[test]
    fn save_first_on_delete_confirms_once_the_review_is_written() {
        let mut app = two_alignment_app("delete-save");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();

        app.open_delete();
        app.click_delete(DeleteClick::SaveFirst);
        assert!(app.save.is_some(), "the Save review opens");
        app.finish_save(Decision::Save);
        assert!((stored_radius(&app.project) - 75.0).abs() < 1e-9, "the edit was saved first");
        assert!(
            matches!(app.delete.as_ref().map(|state| &state.step), Some(DeleteStep::Confirm(_))),
            "the confirmation follows the save"
        );
        app.click_delete(DeleteClick::Cancel);
        assert!(app.project.alignment("Main").is_ok(), "Cancel removes nothing");
    }

    #[test]
    fn save_first_on_delete_saves_profile_edits_before_the_confirmation() {
        let mut app = profile_app("delete-profile-save");
        edit_profile(&mut app);

        app.open_delete();
        assert!(
            matches!(app.delete.as_ref().map(|state| &state.step), Some(DeleteStep::Unsaved)),
            "the profile's unsaved edits are asked about first"
        );
        app.click_delete(DeleteClick::SaveFirst);
        assert!(app.profile_save.is_some(), "the profile Save review opens");
        app.finish_profile_save(profile_save_view::Decision::Save);
        assert!(
            matches!(app.delete.as_ref().map(|state| &state.step), Some(DeleteStep::Confirm(_))),
            "the confirmation follows the profile save"
        );
        assert!((stored_elevation(&app.project, "FG", 1) - 104.0).abs() < 1e-9, "the edit was not saved");
        app.click_delete(DeleteClick::Cancel);
        assert!(app.project.alignment("Main").is_ok(), "Cancel removes nothing");
    }

    #[test]
    fn save_first_on_delete_writes_both_edits_in_one_review_before_the_confirmation() {
        let mut app = profile_app("delete-both-save");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        edit_profile(&mut app);

        app.open_delete();
        assert!(
            matches!(app.delete.as_ref().map(|state| &state.step), Some(DeleteStep::Unsaved)),
            "the unsaved edits are asked about first"
        );
        app.click_delete(DeleteClick::SaveFirst);
        let dialog = &app.save.as_ref().expect("the one Save review opens").dialog;
        assert!(dialog.title.contains("and profile"), "{}", dialog.title);
        app.finish_save(Decision::Save);
        assert!((stored_radius(&app.project) - 75.0).abs() < 1e-9, "the plan edit was saved");
        assert!((stored_elevation(&app.project, "FG", 1) - 104.0).abs() < 1e-9, "the profile edit was saved");
        assert!(
            matches!(app.delete.as_ref().map(|state| &state.step), Some(DeleteStep::Confirm(_))),
            "the confirmation follows the combined save"
        );
        app.click_delete(DeleteClick::Cancel);
        assert!(app.project.alignment("Main").is_ok(), "Cancel removes nothing");
    }

    #[test]
    fn a_save_first_switch_carries_on_through_a_conflict() {
        let mut app = two_alignment_app("switch-save-conflict");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        // Another program changes Main while the window has it open, so the
        // save started from the ask meets the conflict warning.
        app.project.save_alignment(&curved_radius(60.0)).unwrap();

        app.edit_this("Side");
        app.click_switch(SwitchClick::SaveFirst);
        assert!(app.save.is_some(), "the Save review opens");
        app.finish_save(Decision::Save);
        assert!(app.conflict.is_some(), "the conflict warning opens");
        assert_eq!(app.view.name, "Main", "the switch happened before the save");

        app.click_conflict(ConflictClick::Reload);
        assert!(app.conflict.is_none());
        assert_eq!(app.view.name, "Side", "the switch did not carry on after the reload");
        assert!(app.switch_after_save.is_none(), "the pending switch was left set");
        assert!((stored_radius(&app.project) - 60.0).abs() < 1e-9, "the reload's file was written over");
    }

    #[test]
    fn a_save_over_a_file_changed_on_disk_warns_and_overwrite_writes() {
        let mut app = opened_app("conflict-overwrite");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        // Another program saves the alignment while the window has it open.
        app.project.save_alignment(&curved_radius(60.0)).unwrap();

        app.open_save();
        assert!(app.save.is_some(), "the review opens");
        app.finish_save(Decision::Save);
        assert!(app.save.is_none(), "the review wrote without the warning");
        assert!(app.conflict.is_some(), "the conflict warning did not open");
        assert!((stored_radius(&app.project) - 60.0).abs() < 1e-9, "nothing was written yet");

        app.click_conflict(ConflictClick::Overwrite);
        assert!(app.conflict.is_none());
        assert!((stored_radius(&app.project) - 75.0).abs() < 1e-9, "Overwrite did not write the edit");
        let session = app.session.as_ref().expect("the saved alignment reopens");
        assert!(session.changed_elements().is_empty());

        // The window's own write is the new baseline: the next Save must not
        // warn about a change the window itself made.
        app.session.as_mut().unwrap().set_radius(1, Some(80.0)).expect("the radius edit applies");
        app.refresh_edited();
        app.open_save();
        app.finish_save(Decision::Save);
        assert!(app.conflict.is_none(), "a false conflict after the window's own save");
        assert!((stored_radius(&app.project) - 80.0).abs() < 1e-9);
    }

    #[test]
    fn rewriting_the_same_content_on_disk_is_not_a_conflict() {
        let mut app = opened_app("conflict-same-content");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        // Rewrite the file with the same bytes: only its mtime changes.
        let path = app.project.alignment_path("Main");
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes).unwrap();

        app.open_save();
        app.finish_save(Decision::Save);
        assert!(app.conflict.is_none(), "an unchanged file was reported as a conflict");
        assert!((stored_radius(&app.project) - 75.0).abs() < 1e-9);
    }

    #[test]
    fn reloading_from_the_save_conflict_takes_the_file_and_drops_the_edits() {
        let mut app = opened_app("conflict-reload");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        app.project.save_alignment(&curved_radius(60.0)).unwrap();
        let external = std::fs::read(app.project.alignment_path("Main")).unwrap();

        app.open_save();
        app.finish_save(Decision::Save);
        assert!(app.conflict.is_some());

        app.click_conflict(ConflictClick::Reload);
        assert!(app.conflict.is_none());
        assert!(app.save.is_none(), "the review closed with the reload");
        assert_eq!(
            std::fs::read(app.project.alignment_path("Main")).unwrap(),
            external,
            "Reload wrote something"
        );
        let session = app.session.as_ref().expect("the file as it is now opens");
        assert!((curve_radius(session) - 60.0).abs() < 1e-9, "the window kept the dropped edit");
        assert!(!app.dirty);
        assert_eq!(app.baseline, Some(external));
        let notice = app.save_notice.as_ref().expect("the reload is a notice");
        assert!(notice.lines[0].text.contains("Reloaded"), "{:?}", notice.lines);
    }

    #[test]
    fn reloading_a_damaged_alignment_file_says_it_could_not_be_reloaded() {
        let mut app = opened_app("conflict-damaged-align");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        // The outside change cannot be read at all.
        std::fs::write(app.project.alignment_path("Main"), "{not json").unwrap();

        app.open_save();
        app.finish_save(Decision::Save);
        assert!(app.conflict.is_some(), "a damaged file is still an outside change");
        app.click_conflict(ConflictClick::Reload);
        let text = &app.save_notice.as_ref().expect("a notice").lines[0].text;
        assert!(text.contains("Could not reload 'Main'") && !text.contains("Reloaded"), "{text}");
        assert!(app.session.is_none(), "the damaged file cannot open for editing");
        assert!(
            app.session_error.as_deref().is_some_and(|e| e.contains("cannot be read back")),
            "{:?}",
            app.session_error
        );
    }

    #[test]
    fn reloading_a_damaged_profile_file_says_it_could_not_be_reloaded() {
        let mut app = profile_app("conflict-damaged-profile");
        edit_profile(&mut app);
        std::fs::write(profile_path(&app), "{not json").unwrap();

        assert!(app.open_profile_save(), "the profile review opens");
        app.finish_profile_save(profile_save_view::Decision::Save);
        assert!(app.profile_conflict.is_some(), "a damaged file is still an outside change");
        app.click_profile_conflict(ConflictClick::Reload);
        let text = &app.save_notice.as_ref().expect("a notice").lines[0].text;
        assert!(text.contains("Could not reload profile 'FG'") && !text.contains("Reloaded"), "{text}");
        let pane = app.profile.as_ref().unwrap();
        assert!(!pane.shown_view(), "the damaged profile is not shown");
        assert!(pane.message().is_some(), "the pane says why");
    }

    #[test]
    fn a_damaged_points_file_opens_the_plan_with_a_warning() {
        let project = temp("editor-bad-points");
        let data = curved();
        project.save_alignment(&data).unwrap();
        std::fs::write(project.dir.join("points.json"), "{not json").unwrap();
        let view = AlignmentView::build(&project, "Main", None).expect("the plan opens without its points");
        let app = app_for(view, data, project);
        let notice = app.save_notice.as_ref().expect("the warning is shown");
        assert!(
            notice.lines.iter().any(|line| line.text.contains("points") && line.text.contains("not drawn")),
            "{:?}",
            notice.lines
        );
    }

    #[test]
    fn reload_keeps_the_damaged_points_warning_after_an_alignment_conflict() {
        let mut app = opened_app("conflict-reload-points");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        app.project.save_alignment(&curved_radius(60.0)).unwrap();
        std::fs::write(app.project.dir.join("points.json"), "{not json").unwrap();
        app.open_save();
        app.finish_save(Decision::Save);
        assert!(app.conflict.is_some());
        app.click_conflict(ConflictClick::Reload);
        let notice = app.save_notice.as_ref().expect("a notice");
        assert!(notice.lines[0].text.contains("Reloaded"), "{:?}", notice.lines);
        assert!(
            notice.lines.iter().any(|l| l.text.contains("points") && l.text.contains("not drawn")),
            "{:?}",
            notice.lines
        );
    }

    #[test]
    fn reload_keeps_the_damaged_points_warning_after_a_profile_conflict() {
        let mut app = profile_app("profile-reload-points");
        edit_profile(&mut app);
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        app.project.save_alignment(&curved_radius(60.0)).unwrap();
        std::fs::write(app.project.dir.join("points.json"), "{not json").unwrap();
        assert!(app.open_profile_save(), "the profile review opens");
        app.finish_profile_save(profile_save_view::Decision::Save);
        assert!(app.profile_conflict.is_some(), "the alignment change is a conflict");
        app.click_profile_conflict(ConflictClick::Reload);
        let notice = app.save_notice.as_ref().expect("a notice");
        assert!(notice.lines[0].text.contains("Reloaded"), "{:?}", notice.lines);
        assert!(
            notice.lines.iter().any(|l| l.text.contains("points") && l.text.contains("not drawn")),
            "{:?}",
            notice.lines
        );
    }

    #[test]
    fn cancelling_the_save_conflict_writes_nothing_and_keeps_the_review() {
        let mut app = opened_app("conflict-cancel");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        app.project.save_alignment(&curved_radius(60.0)).unwrap();

        app.open_save();
        app.finish_save(Decision::Save);
        app.click_conflict(ConflictClick::Cancel);
        assert!(app.conflict.is_none());
        assert!(app.save.is_some(), "the review comes back");
        assert!((stored_radius(&app.project) - 60.0).abs() < 1e-9, "Cancel wrote something");
        let session = app.session.as_ref().expect("the edits are kept");
        assert!((curve_radius(session) - 75.0).abs() < 1e-9);

        // Cancelling the review itself writes nothing either.
        let before = tree(&app.project.dir);
        app.finish_save(Decision::Cancel);
        assert!(app.save.is_none());
        assert_eq!(tree(&app.project.dir), before);
    }

    #[test]
    fn escape_on_the_save_conflict_keeps_the_review_under_it() {
        let mut app = opened_app("conflict-escape");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        app.project.save_alignment(&curved_radius(60.0)).unwrap();
        app.open_save();
        app.finish_save(Decision::Save);
        assert!(app.conflict.is_some(), "the warning opens");

        let ctx = egui::Context::default();
        let actions = conflict_under_review(&ctx, vec![escape()], &mut app);
        assert!(app.conflict.is_none(), "Esc cancels the warning");
        assert!(app.save.is_some(), "the same Esc cancelled the review under the warning");
        assert!(actions.iter().all(|action| *action == ReviewAction::None), "the review saw the warning's Esc: {actions:?}");
        assert!((stored_radius(&app.project) - 60.0).abs() < 1e-9, "nothing was written");
        let session = app.session.as_ref().expect("the edits are kept");
        assert!((curve_radius(session) - 75.0).abs() < 1e-9, "the edits were dropped");
    }

    #[test]
    fn replacing_over_a_file_changed_on_disk_warns_and_overwrite_replaces() {
        let mut app = choice_app("tangent-conflict-overwrite");
        app.start_tangent_rebuild();
        app.tangent.as_mut().expect("the preview opens").replace = true;
        app.project.save_alignment(&curved_radius(60.0)).unwrap();
        let external = std::fs::read(app.project.alignment_path("Main")).unwrap();

        app.save_tangent();
        assert!(app.tangent.is_some(), "the preview closed before the warning");
        assert!(matches!(app.conflict.as_ref().expect("the warning opens").pending, PendingWrite::TangentReplace));
        assert_eq!(
            std::fs::read(app.project.alignment_path("Main")).unwrap(),
            external,
            "nothing was written yet"
        );

        app.click_conflict(ConflictClick::Overwrite);
        assert!(app.conflict.is_none());
        assert!(app.tangent.is_none(), "the preview stayed open after the replace");
        assert_ne!(std::fs::read(app.project.alignment_path("Main")).unwrap(), external);
        let notice = app.save_notice.as_ref().expect("the replace is a notice");
        assert!(notice.lines.iter().any(|l| l.text.contains("Replaced 'Main'")), "{:?}", notice.lines);
    }

    #[test]
    fn reloading_from_the_replace_conflict_takes_the_file_and_drops_the_rebuild() {
        let mut app = choice_app("tangent-conflict-reload");
        app.start_tangent_rebuild();
        app.tangent.as_mut().expect("the preview opens").replace = true;
        app.project.save_alignment(&curved_radius(60.0)).unwrap();
        let external = std::fs::read(app.project.alignment_path("Main")).unwrap();

        app.save_tangent();
        app.click_conflict(ConflictClick::Reload);
        assert!(app.conflict.is_none());
        assert!(app.tangent.is_none(), "the rebuild was not dropped");
        assert_eq!(std::fs::read(app.project.alignment_path("Main")).unwrap(), external);
        // The file as it is now opens the way a fresh window would: this one
        // round-trips exactly, so it opens for editing.
        assert!(app.session.is_some(), "the reloaded alignment did not open");
        assert_eq!(app.view.name, "Main");
        assert_eq!(app.baseline, Some(external));
    }

    #[test]
    fn saving_a_tangent_rebuild_as_new_does_not_check_the_original() {
        let mut app = choice_app("tangent-new-no-conflict");
        app.start_tangent_rebuild();
        assert!(!app.tangent.as_ref().expect("the preview opens").replace);
        app.project.save_alignment(&curved_radius(60.0)).unwrap();

        app.save_tangent();
        assert!(app.conflict.is_none(), "a new name touches no existing file");
        assert!(app.tangent.is_none(), "the save did not run");
        assert!((stored_radius(&app.project) - 60.0).abs() < 1e-9, "the original changed");
    }

    #[test]
    fn a_restore_updates_the_baseline_so_save_does_not_warn() {
        let mut app = opened_app("restore-baseline");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        save_now(&mut app);
        app.session.as_mut().unwrap().set_radius(1, Some(80.0)).expect("the radius edit applies");
        app.refresh_edited();

        // Restore the save from before the first edit: back to R 50. The
        // window is dirty, so the ask comes first; discard, then pick.
        app.open_restore();
        app.click_restore(RestoreClick::Discard);
        let id = history::saves(&app.project)[0].id.clone();
        app.pick_restore(&id);
        app.finish_restore();
        app.cancel_restore();
        assert!((stored_radius(&app.project) - 50.0).abs() < 1e-9);
        assert_eq!(
            app.baseline,
            Some(std::fs::read(app.project.alignment_path("Main")).unwrap()),
            "the restored file is not the baseline"
        );

        // Editing and saving now must not warn about the restore's write.
        app.session.as_mut().unwrap().set_radius(1, Some(70.0)).expect("the radius edit applies");
        app.refresh_edited();
        app.open_save();
        app.finish_save(Decision::Save);
        assert!(app.conflict.is_none(), "a false conflict after a restore");
        assert!((stored_radius(&app.project) - 70.0).abs() < 1e-9);
    }

    #[test]
    fn a_spiral_refusal_is_shown_and_opens_no_preview() {
        let project = temp("tangent-spiral");
        let data = spiral();
        project.save_alignment(&data).unwrap();
        let view = AlignmentView::build(&project, "Spiral", None).unwrap();
        let mut app = app_for(view, data, project);
        app.start_tangent_rebuild();
        assert!(app.tangent.is_none(), "a spiral opens no preview");
        let notice = app.save_notice.as_ref().expect("the refusal is shown");
        assert!(notice.lines.iter().any(|l| l.text.contains("spiral")), "{:?}", notice.lines);
    }

    /// The stored radius of the test curve, as the project holds it now.
    fn stored_radius(project: &Project) -> f64 {
        let data = project.alignment("Main").expect("the alignment is stored");
        let alignment = civil_engine::alignment::Alignment::new(&data).expect("the stored data builds");
        match &alignment.elements[1] {
            Element::Curve(c) => c.radius,
            _ => panic!("the second element is the curve"),
        }
    }

    /// Save the window's edit through the Save review, making one history
    /// entry: the state before the write.
    fn save_now(app: &mut EditorApp) {
        assert!(app.open_save(), "the review opens");
        app.finish_save(Decision::Save);
    }

    #[test]
    fn the_restore_list_shows_only_this_alignments_saves_newest_first() {
        let mut app = opened_app("restore-list");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        save_now(&mut app);
        app.session.as_mut().unwrap().set_radius(1, Some(60.0)).expect("the radius edit applies");
        app.refresh_edited();
        save_now(&mut app);

        // Another alignment's save is not this alignment's.
        let other = line("Other", (0.0, 0.0), (10.0, 10.0));
        app.project.save_alignment(&other).unwrap();
        history::apply(&app.project, "Other", &other, "Other save").unwrap();
        app.save_notice = None;

        app.open_restore();
        let state = app.restore.as_ref().expect("the list opens");
        let RestoreStep::List(saves) = &state.step else { panic!("the list step") };
        assert_eq!(saves.len(), 2, "only Main's saves: {:?}", saves.iter().map(|s| &s.label).collect::<Vec<_>>());
        assert!(saves.iter().all(|s| s.alignments.iter().any(|a| a.eq_ignore_ascii_case("Main"))));
        assert!(
            saves[0].id > saves[1].id,
            "newest first: {:?}",
            saves.iter().map(|s| &s.id).collect::<Vec<_>>()
        );
        assert!(app.save_notice.is_none(), "no refusal: {:?}", app.save_notice);
    }

    #[test]
    fn picking_a_save_previews_the_changes_and_cancel_writes_nothing() {
        let mut app = opened_app("restore-cancel");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        save_now(&mut app);
        let id = history::saves(&app.project)[0].id.clone();

        app.open_restore();
        let before = tree(&app.project.dir);
        app.pick_restore(&id);
        let state = app.restore.as_ref().expect("the preview opens");
        let RestoreStep::Preview(preview) = &state.step else { panic!("the preview step") };
        assert_eq!(preview.changes.len(), 1, "{:?}", preview.changes);
        assert!(preview.changes[0].path.contains("Main.json"), "{:?}", preview.changes);
        assert_eq!(tree(&app.project.dir), before, "picking wrote something");

        app.cancel_restore();
        assert!(app.restore.is_none());
        assert_eq!(tree(&app.project.dir), before, "Cancel wrote something");
        assert!(!app.dirty, "Cancel dropped an unsaved edit");
        let session = app.session.as_ref().expect("the session stays open");
        assert!((curve_radius(session) - 75.0).abs() < 1e-9, "{}", curve_radius(session));
    }

    #[test]
    fn restoring_a_save_goes_back_to_before_it_and_restoring_the_restore_returns() {
        let mut app = opened_app("restore-twice");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        save_now(&mut app);
        let first = history::saves(&app.project)[0].id.clone();

        app.open_restore();
        app.pick_restore(&first);
        app.finish_restore();

        // The save is back in the project, and the session restarted from it
        // with nothing to undo or save.
        assert!((stored_radius(&app.project) - 50.0).abs() < 1e-9, "{}", stored_radius(&app.project));
        let session = app.session.as_ref().expect("the restored alignment reopens");
        assert!((curve_radius(session) - 50.0).abs() < 1e-9);
        assert!(!app.dirty && session.changed_elements().is_empty());
        assert!(!session.can_undo() && !session.can_redo());
        assert!(app.restore.is_some(), "the list stays open after a restore");

        // The list refreshed in place; the restore is itself the newest save.
        let saves = history::saves(&app.project);
        assert_eq!(saves.len(), 2);
        assert_eq!(saves[0].label, "Restore of Editor Save");
        let state = app.restore.as_ref().expect("the list stays open");
        assert_eq!(state.restored.as_deref(), Some("Editor Save"));
        let RestoreStep::List(listed) = &state.step else { panic!("the list step") };
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, saves[0].id, "the list kept the old order");

        // Restoring the restore gets back the state before it.
        let undo = saves[0].id.clone();
        app.pick_restore(&undo);
        app.finish_restore();
        assert!((stored_radius(&app.project) - 75.0).abs() < 1e-9, "{}", stored_radius(&app.project));
        let session = app.session.as_ref().expect("the restored alignment reopens");
        assert!((curve_radius(session) - 75.0).abs() < 1e-9);
    }

    #[test]
    fn restoring_into_the_open_time_choice_keeps_restore_reachable_and_undoes() {
        let project = temp("restore-choice");
        let exact = straight();
        project.save_alignment(&exact).unwrap();
        // A save records the files as they are before it is written: store
        // the kinked alignment, then record a save that puts the exact one in
        // its place, so the entry holds the kinked files.
        project.save_alignment(&kinked()).unwrap();
        let kinked_id = history::apply(&project, "Main", &exact, "Kinked save").unwrap().save.id;

        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, exact, project);
        assert_eq!(app.view.elements.len(), 4, "the exact chain has four elements");
        app.selection.select_row(3);
        assert!(!app.grips.is_empty(), "the session has grips");

        app.open_restore();
        app.pick_restore(&kinked_id);
        app.finish_restore();

        // The restored chain is shorter and does not round-trip: the window
        // offers the open-time choice, with no session left behind.
        assert!(app.session.is_none(), "a choice has no session");
        assert!(app.choice.is_some(), "the restored alignment offers a choice");
        assert_eq!(app.view.elements.len(), 3, "the kinked chain has three elements");
        assert!(app.grips.is_empty(), "grips from the closed session are stale");
        assert!(app.selection.element.is_none(), "a selection past the restored rows was left");

        // The list stays open, and Cancel lands in the choice. From there the
        // Choice panel's Restore button reaches the list again.
        assert!(app.restore.is_some(), "the list stays open after a restore");
        app.cancel_restore();
        app.open_restore();
        let state = app.restore.as_ref().expect("the list opens from the choice");
        let RestoreStep::List(saves) = &state.step else { panic!("the list step") };
        assert_eq!(saves[0].label, "Restore of Kinked save");

        // Undo the restore with the save it recorded: the exact chain is
        // back and opens for editing again.
        let undo = saves[0].id.clone();
        app.pick_restore(&undo);
        app.finish_restore();
        let session = app.session.as_ref().expect("undoing the restore edits again");
        assert_eq!(session.alignment().elements.len(), 4);
        assert!(app.choice.is_none());
        assert!(!app.grips.is_empty(), "the reopened session has grips");
    }

    #[test]
    fn restore_asks_about_unsaved_edits_before_listing_the_saves() {
        let mut app = opened_app("restore-ask");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        save_now(&mut app);
        app.session.as_mut().unwrap().set_radius(1, Some(80.0)).expect("the radius edit applies");
        app.refresh_edited();
        assert!(app.dirty);

        let before = tree(&app.project.dir);
        app.open_restore();
        let state = app.restore.as_ref().expect("the ask opens");
        assert!(matches!(state.step, RestoreStep::AskUnsaved), "the list opened without asking");
        assert_eq!(tree(&app.project.dir), before, "the ask wrote something");

        // Discard: the session goes back to the stored state, then the list
        // opens on its own.
        app.click_restore(RestoreClick::Discard);
        assert!(!app.dirty, "the edits were kept");
        let session = app.session.as_ref().expect("the session stays open");
        assert!((curve_radius(session) - 75.0).abs() < 1e-9, "{}", curve_radius(session));
        assert!(matches!(app.restore.as_ref().expect("the list opens").step, RestoreStep::List(_)));
    }

    #[test]
    fn saving_first_from_the_restore_ask_opens_the_list_after_the_save() {
        let mut app = opened_app("restore-save-first");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        save_now(&mut app);
        app.session.as_mut().unwrap().set_radius(1, Some(80.0)).expect("the radius edit applies");
        app.refresh_edited();

        app.open_restore();
        app.click_restore(RestoreClick::SaveFirst);
        assert!(app.restore.is_none(), "the ask closed");
        assert!(app.save.is_some(), "the Save review opens");
        assert_eq!(app.restore_after_save, Some(RestoreTarget::Alignment), "the list waits for the save");

        app.finish_save(Decision::Save);
        assert!(!app.dirty);
        assert_eq!(app.restore_after_save, None, "the pending restore was left set");
        assert!(
            matches!(app.restore.as_ref().expect("the list opens after the save").step, RestoreStep::List(_)),
            "the list did not open"
        );
    }

    #[test]
    fn nothing_to_restore_is_shown_as_a_notice() {
        // No saves at all: the button refuses instead of opening an empty
        // list.
        let mut app = opened_app("restore-none");
        app.open_restore();
        assert!(app.restore.is_none());
        let notice = app.save_notice.as_ref().expect("the refusal is a notice");
        assert!(notice.lines[0].text.contains("Nothing to restore"), "{:?}", notice.lines);

        // A save the project is already back to the state before: the
        // preview lists no changes, and pressing Restore refuses with a
        // notice rather than writing. The second apply snapshots the stored
        // form the first one wrote, so that newest save is exactly the
        // current state.
        let data = app.project.alignment("Main").unwrap();
        history::apply(&app.project, "Main", &data, "First save").unwrap();
        history::apply(&app.project, "Main", &data, "Editor Save").unwrap();
        let id = history::saves(&app.project)[0].id.clone();
        assert_eq!(history::saves(&app.project)[0].label, "Editor Save");
        app.save_notice = None;
        app.open_restore();
        app.pick_restore(&id);
        let state = app.restore.as_ref().expect("the preview opens");
        let RestoreStep::Preview(preview) = &state.step else { panic!("the preview step") };
        assert!(preview.changes.is_empty(), "{:?}", preview.changes);
        let before = tree(&app.project.dir);
        app.finish_restore();
        assert!(app.restore.is_none(), "the refusal left the window open");
        let notice = app.save_notice.as_ref().expect("the refusal is a notice");
        assert!(notice.lines[0].text.contains("Nothing to restore"), "{:?}", notice.lines);
        assert_eq!(tree(&app.project.dir), before, "the refusal wrote something");
    }

    #[test]
    fn restore_with_no_saves_keeps_the_unsaved_edits() {
        // Dirty with no saves to restore: asking about the edits would lead
        // to a Discard that throws them away for nothing, so the refusal
        // comes first and the edits stay.
        let mut app = opened_app("restore-none-dirty");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        assert!(app.dirty);
        let before = tree(&app.project.dir);

        app.open_restore();
        assert!(app.restore.is_none(), "the ask would throw the edits away for nothing");
        let notice = app.save_notice.as_ref().expect("the refusal is a notice");
        assert!(notice.lines[0].text.contains("Nothing to restore"), "{:?}", notice.lines);
        assert!(app.dirty, "the unsaved edit was dropped");
        let session = app.session.as_ref().expect("the session stays open");
        assert!((curve_radius(session) - 75.0).abs() < 1e-9, "{}", curve_radius(session));
        assert_eq!(tree(&app.project.dir), before, "the refusal wrote something");
    }

    #[test]
    fn a_restore_that_removes_the_alignment_clears_the_choice_and_restore_undoes_it() {
        // A save recorded before the alignment's file existed holds it as
        // absent, so restoring that save removes the file the window shows.
        let project = temp("restore-removes-file");
        let data = kinked();
        history::apply(&project, "Main", &data, "Before the file").unwrap();

        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, data, project);
        assert!(app.choice.is_some(), "the kinked alignment offers a choice");

        app.open_restore();
        let id = history::saves(&app.project)[0].id.clone();
        app.pick_restore(&id);
        app.finish_restore();

        // The restore removed Main.json: there is nothing to read back, so
        // the open-time choice is stale and the window says why without
        // claiming the alignment was saved.
        assert!(app.project.alignment("Main").is_err(), "the restore kept the alignment file");
        assert!(app.choice.is_none(), "the stale open-time choice was left");
        let message = app.session_error.as_ref().expect("the window says why");
        assert!(!message.contains("was saved"), "{message}");

        // The view-only panel's Restore button still reaches the list, and
        // the restore's own save puts the file back.
        app.cancel_restore();
        app.open_restore();
        let state = app.restore.as_ref().expect("Restore stays reachable");
        let RestoreStep::List(saves) = &state.step else { panic!("the list step") };
        assert_eq!(saves[0].label, "Restore of Before the file");
        let undo = saves[0].id.clone();
        app.pick_restore(&undo);
        app.finish_restore();
        assert!(app.project.alignment("Main").is_ok(), "undoing the restore did not put the file back");
    }

    /// A window on `Main` (an exact PI round trip) with one design profile
    /// `FG`, starting on the profile canvas.
    fn profile_app(tag: &str) -> EditorApp {
        let project = temp(tag);
        let data = curved();
        project.save_alignment(&data).unwrap();
        project
            .save_profile(&design_profile(
                "FG",
                "Main",
                vec![
                    civil_engine::profile::Pvi::new(0.0, 100.0),
                    civil_engine::profile::Pvi::new(100.0, 102.0),
                    civil_engine::profile::Pvi::new(190.0, 100.0),
                ],
            ))
            .unwrap();
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, data, project);
        app.set_mode(ViewMode::Profile);
        assert!(
            app.profile.as_ref().unwrap().edit_session().is_some(),
            "the design profile opens for editing"
        );
        app
    }

    /// A window on `Main` with a design profile on `Main` and on `Side`.
    fn two_profile_app(tag: &str) -> EditorApp {
        let project = temp(tag);
        let main = curved();
        project.save_alignment(&main).unwrap();
        let side = line("Side", (200.0, 200.0), (200.0, 320.0));
        project.save_alignment(&side).unwrap();
        project
            .save_profile(&design_profile(
                "Main FG",
                "Main",
                vec![
                    civil_engine::profile::Pvi::new(0.0, 100.0),
                    civil_engine::profile::Pvi::new(100.0, 102.0),
                    civil_engine::profile::Pvi::new(190.0, 100.0),
                ],
            ))
            .unwrap();
        project
            .save_profile(&design_profile(
                "Side FG",
                "Side",
                vec![civil_engine::profile::Pvi::new(0.0, 50.0), civil_engine::profile::Pvi::new(120.0, 52.0)],
            ))
            .unwrap();
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, main, project);
        app.set_mode(ViewMode::Profile);
        assert_eq!(app.profile.as_ref().unwrap().shown(), Some("Main FG"));
        app
    }

    /// The profile the window's Save review writes.
    fn profile_path(app: &EditorApp) -> std::path::PathBuf {
        app.project.dir.join("profile/Main/FG.json")
    }

    fn stored_elevation(project: &Project, profile: &str, index: usize) -> f64 {
        project.profiles("Main").into_iter().find(|p| p.name == profile).unwrap().pvis[index].elevation
    }

    /// Move the shown profile's middle PVI, leaving one unsaved edit.
    fn edit_profile(app: &mut EditorApp) {
        edit_profile_to(app, 104.0);
    }

    /// Move the shown profile's middle PVI to `elevation`, leaving one
    /// unsaved edit.
    fn edit_profile_to(app: &mut EditorApp, elevation: f64) {
        assert!(app.profile.as_mut().unwrap().set_elevation(1, elevation), "the PVI edit applies");
        assert!(app.profile.as_ref().unwrap().has_unsaved());
    }

    #[test]
    fn a_profile_save_reviews_writes_and_reopens_from_the_file() {
        let mut app = profile_app("profile-save");
        edit_profile(&mut app);
        let path = profile_path(&app);
        let before = std::fs::read(&path).unwrap();

        assert!(app.open_profile_save(), "the review opens");
        let dialog = &app.profile_save.as_ref().expect("the review is held").dialog;
        assert_eq!(dialog.title, "Save profile 'FG'?");
        let changes = &dialog.sections.iter().find(|s| s.title == crate::save_view::CHANGES).unwrap().lines;
        assert!(
            changes.iter().any(|l| l.text.contains("elevation 102.000 -> 104.000")),
            "{changes:?}"
        );

        // Cancel writes nothing, byte for byte, and keeps the edit.
        let tree_before = tree(&app.project.dir);
        app.finish_profile_save(profile_save_view::Decision::Cancel);
        assert!(app.profile_save.is_none());
        assert_eq!(tree(&app.project.dir), tree_before, "Cancel wrote something");
        assert!(app.profile.as_ref().unwrap().has_unsaved(), "Cancel dropped the edit");

        // Save writes through the version history, then reopens the session
        // from the saved file: nothing left to undo or save.
        assert!(app.open_profile_save());
        app.finish_profile_save(profile_save_view::Decision::Save);
        assert_ne!(std::fs::read(&path).unwrap(), before);
        assert!((stored_elevation(&app.project, "FG", 1) - 104.0).abs() < 1e-9);
        let notice = app.save_notice.as_ref().expect("the save is a notice");
        assert!(notice.lines[0].text.contains("Saved profile 'FG' on 'Main'"), "{:?}", notice.lines);
        let pane = app.profile.as_ref().unwrap();
        assert!(!pane.has_unsaved());
        assert!(!pane.stored_file_changed(&app.project), "the window's own save is the baseline");
        let session = pane.edit_session().expect("the saved profile reopens");
        assert!(!session.can_undo() && !session.can_redo(), "the undo stack restarted");
        assert!(session.changed_pvis().is_empty(), "nothing left to save");
        let saves = history::saves(&app.project);
        assert_eq!(saves.len(), 1);
        assert_eq!(saves[0].label, profile_save_view::HISTORY_LABEL);
    }

    #[test]
    fn a_profile_save_over_a_file_changed_on_disk_warns_and_overwrite_writes() {
        let mut app = profile_app("profile-conflict");
        edit_profile(&mut app);
        // Another program saves the profile while the window has it open.
        app.project
            .save_profile(&design_profile(
                "FG",
                "Main",
                vec![
                    civil_engine::profile::Pvi::new(0.0, 100.0),
                    civil_engine::profile::Pvi::new(100.0, 101.0),
                    civil_engine::profile::Pvi::new(190.0, 100.0),
                ],
            ))
            .unwrap();
        let path = profile_path(&app);
        let external = std::fs::read(&path).unwrap();

        assert!(app.open_profile_save());
        app.finish_profile_save(profile_save_view::Decision::Save);
        assert!(app.profile_save.is_none(), "the review wrote without the warning");
        assert!(app.profile_conflict.is_some(), "the conflict warning did not open");
        assert_eq!(std::fs::read(&path).unwrap(), external, "nothing was written yet");

        // Cancel brings the review back and writes nothing.
        app.click_profile_conflict(ConflictClick::Cancel);
        assert!(app.profile_conflict.is_none());
        assert!(app.profile_save.is_some(), "the review comes back");
        assert_eq!(std::fs::read(&path).unwrap(), external, "Cancel wrote something");

        // Overwrite writes the window's edit over the outside change.
        app.finish_profile_save(profile_save_view::Decision::Save);
        assert!(app.profile_conflict.is_some());
        app.click_profile_conflict(ConflictClick::Overwrite);
        assert!(app.profile_conflict.is_none());
        assert!(app.profile_save.is_none());
        assert_ne!(std::fs::read(&path).unwrap(), external);
        assert!((stored_elevation(&app.project, "FG", 1) - 104.0).abs() < 1e-9);
    }

    #[test]
    fn escape_on_the_profile_save_conflict_keeps_the_review_under_it() {
        let mut app = profile_app("profile-conflict-escape");
        edit_profile(&mut app);
        app.project
            .save_profile(&design_profile(
                "FG",
                "Main",
                vec![
                    civil_engine::profile::Pvi::new(0.0, 100.0),
                    civil_engine::profile::Pvi::new(100.0, 101.0),
                    civil_engine::profile::Pvi::new(190.0, 100.0),
                ],
            ))
            .unwrap();
        let path = profile_path(&app);
        let external = std::fs::read(&path).unwrap();
        assert!(app.open_profile_save());
        app.finish_profile_save(profile_save_view::Decision::Save);
        assert!(app.profile_conflict.is_some(), "the warning opens");

        let ctx = egui::Context::default();
        let actions = profile_conflict_under_review(&ctx, vec![escape()], &mut app);
        assert!(app.profile_conflict.is_none(), "Esc cancels the warning");
        assert!(app.profile_save.is_some(), "the same Esc cancelled the review under the warning");
        assert!(actions.iter().all(|action| *action == ReviewAction::None), "the review saw the warning's Esc: {actions:?}");
        assert_eq!(std::fs::read(&path).unwrap(), external, "nothing was written");
        assert!(app.profile.as_ref().unwrap().has_unsaved(), "the edits were dropped");
    }

    #[test]
    fn reloading_from_the_profile_save_conflict_takes_the_file_and_drops_the_edits() {
        let mut app = profile_app("profile-conflict-reload");
        edit_profile(&mut app);
        app.project
            .save_profile(&design_profile(
                "FG",
                "Main",
                vec![
                    civil_engine::profile::Pvi::new(0.0, 100.0),
                    civil_engine::profile::Pvi::new(100.0, 101.0),
                    civil_engine::profile::Pvi::new(190.0, 100.0),
                ],
            ))
            .unwrap();
        let external = std::fs::read(profile_path(&app)).unwrap();

        assert!(app.open_profile_save());
        app.finish_profile_save(profile_save_view::Decision::Save);
        assert!(app.profile_conflict.is_some());
        app.click_profile_conflict(ConflictClick::Reload);

        assert!(app.profile_conflict.is_none());
        assert!(app.profile_save.is_none(), "the review closed with the reload");
        assert_eq!(std::fs::read(profile_path(&app)).unwrap(), external, "Reload wrote something");
        let pane = app.profile.as_ref().unwrap();
        assert!(!pane.has_unsaved(), "the dropped edit survived the reload");
        assert!(!pane.stored_file_changed(&app.project), "the file as it is now is the baseline");
        let session = pane.edit_session().expect("the file as it is now opens");
        assert!((session.data().pvis[1].elevation - 101.0).abs() < 1e-9, "the window kept the dropped edit");
        let notice = app.save_notice.as_ref().expect("the reload is a notice");
        assert!(notice.lines[0].text.contains("Reloaded profile 'FG'"), "{:?}", notice.lines);
    }

    #[test]
    fn the_profile_restore_list_shows_only_this_profiles_saves_and_restores_them() {
        let mut app = profile_app("profile-restore");
        edit_profile(&mut app);
        assert!(app.open_profile_save());
        app.finish_profile_save(profile_save_view::Decision::Save);
        // Another profile's save does not belong to FG's list.
        history::apply_profile(
            &app.project,
            &design_profile(
                "Building line",
                "Main",
                vec![
                    civil_engine::profile::Pvi::new(0.0, 99.0),
                    civil_engine::profile::Pvi::new(100.0, 99.0),
                    civil_engine::profile::Pvi::new(190.0, 99.0),
                ],
            ),
            "Another profile",
        )
        .unwrap();
        app.save_notice = None;

        app.open_profile_restore();
        let state = app.restore.as_ref().expect("the list opens");
        assert_eq!(state.target, RestoreTarget::Profile);
        let RestoreStep::List(saves) = &state.step else { panic!("the list step") };
        assert_eq!(saves.len(), 1, "only FG's saves: {:?}", saves.iter().map(|s| &s.label).collect::<Vec<_>>());
        assert!(
            saves[0].files.iter().any(|f| f.path == "profile/Main/FG.json"),
            "the profile's file is in the save: {:?}",
            saves[0].files
        );
        let id = saves[0].id.clone();

        // Picking previews and writes nothing; Cancel writes nothing either.
        let before = tree(&app.project.dir);
        app.pick_restore(&id);
        let RestoreStep::Preview(preview) = &app.restore.as_ref().unwrap().step else { panic!("the preview step") };
        assert!(
            preview.changes.iter().any(|c| c.path == "profile/Main/FG.json"),
            "{:?}",
            preview.changes
        );
        app.cancel_restore();
        assert_eq!(tree(&app.project.dir), before, "picking or cancelling wrote something");

        // Restore goes back to before the save and reopens the session from
        // the restored file.
        app.open_profile_restore();
        app.pick_restore(&id);
        app.finish_restore();
        assert!((stored_elevation(&app.project, "FG", 1) - 102.0).abs() < 1e-9);
        let pane = app.profile.as_ref().unwrap();
        assert!(!pane.has_unsaved());
        let session = pane.edit_session().expect("the restored profile reopens");
        assert!(!session.can_undo() && !session.can_redo());
        assert!((session.data().pvis[1].elevation - 102.0).abs() < 1e-9);
        assert!(app.restore.is_some(), "the list stays open after a restore");
    }

    #[test]
    fn nothing_to_restore_for_a_profile_is_shown_as_a_notice() {
        let mut app = profile_app("profile-restore-none");
        app.open_profile_restore();
        assert!(app.restore.is_none(), "an empty list window opened");
        let notice = app.save_notice.as_ref().expect("the refusal is a notice");
        assert!(
            notice.lines[0].text.contains("profile 'FG' on 'Main' has no saves"),
            "{:?}",
            notice.lines
        );
    }

    #[test]
    fn edit_this_asks_about_unsaved_profile_edits_first() {
        let mut app = two_profile_app("profile-guard-switch");
        edit_profile(&mut app);

        // 'Edit this' asks instead of switching.
        app.edit_this("Side");
        assert!(app.switch.is_none(), "the alignment ask opened over the profile ask");
        assert!(app.profile_ask.is_some(), "the profile ask did not open");
        assert_eq!(app.view.name, "Main", "the window switched before the answer");

        // Cancel keeps the edits and the alignment.
        app.click_profile_ask(ProfileAskClick::Cancel);
        assert!(app.profile_ask.is_none());
        assert!(app.profile.as_ref().unwrap().has_unsaved(), "Cancel dropped the edit");
        assert_eq!(app.view.name, "Main");

        // Discard drops the edits and switches.
        app.edit_this("Side");
        app.click_profile_ask(ProfileAskClick::Discard);
        assert_eq!(app.view.name, "Side");
        assert_eq!(app.profile.as_ref().unwrap().shown(), Some("Side FG"));
        assert!(!app.profile.as_ref().unwrap().has_unsaved());
        assert!((stored_elevation(&app.project, "Main FG", 1) - 102.0).abs() < 1e-9, "Discard wrote the edit");
    }

    #[test]
    fn edit_this_save_first_saves_the_profile_then_switches() {
        let mut app = two_profile_app("profile-guard-switch-save");
        edit_profile(&mut app);

        app.edit_this("Side");
        app.click_profile_ask(ProfileAskClick::SaveFirst);
        assert!(app.profile_save.is_some(), "the profile Save review did not open");
        assert_eq!(app.view.name, "Main", "the switch went ahead before the save");

        app.finish_profile_save(profile_save_view::Decision::Save);
        assert_eq!(app.view.name, "Side", "the switch did not happen after the save");
        assert_eq!(app.profile.as_ref().unwrap().shown(), Some("Side FG"));
        assert!(
            (stored_elevation(&app.project, "Main FG", 1) - 104.0).abs() < 1e-9,
            "the save did not write Main FG"
        );
    }

    #[test]
    fn the_one_save_writes_both_views_as_one_history_entry() {
        let mut app = profile_app("one-save-both");
        app.set_mode(ViewMode::Both);
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        edit_profile(&mut app);

        // One review lists both parts, and no ask stands between them.
        assert!(app.open_save(), "the one Save review did not open");
        assert!(app.profile_ask.is_none(), "an ask stood between the views");
        let dialog = &app.save.as_ref().unwrap().dialog;
        assert_eq!(dialog.title, "Save 'Main' and profile 'FG'?");
        let titles: Vec<&str> = dialog.sections.iter().map(|section| section.title.as_str()).collect();
        assert!(titles.contains(&"Alignment changes"), "{titles:?}");
        assert!(titles.contains(&"Profile changes"), "{titles:?}");
        // The alignment part must not say the profile is left as it is: the
        // same Save writes it.
        let left = dialog.sections.iter().find(|section| section.title == "Alignment: left as it is").unwrap();
        assert!(!left.lines.iter().any(|line| line.text.contains("'FG'")), "{:?}", left.lines);

        app.finish_save(Decision::Save);
        assert!((stored_radius(&app.project) - 75.0).abs() < 1e-9, "the alignment was not written");
        assert!((stored_elevation(&app.project, "FG", 1) - 104.0).abs() < 1e-9, "the profile was not written");
        assert!(!app.dirty && !app.profile.as_ref().unwrap().has_unsaved(), "a view stayed dirty");

        // One history entry names both files, so one Restore puts both back.
        let saves = history::saves(&app.project);
        assert_eq!(saves.len(), 1, "the save is not one entry");
        assert_eq!(saves[0].label, save_view::BOTH_HISTORY_LABEL);
        assert!(saves[0].files.iter().any(|f| f.path.ends_with("align/Main.json")), "{:?}", saves[0].files);
        assert!(saves[0].files.iter().any(|f| f.path == "profile/Main/FG.json"), "{:?}", saves[0].files);
    }

    /// One Save per window (2026-11-24 UX pass; it replaces the two rows
    /// that each saved their own part): in Both, the Save button and Ctrl+S
    /// open the one review, and it writes the alignment and the profile.
    #[test]
    fn both_mode_has_one_save_that_writes_both_parts() {
        let mut app = profile_app("both-one-save");
        app.set_mode(ViewMode::Both);
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        edit_profile(&mut app);

        assert!(app.save_all(), "the one Save review did not open");
        assert!(app.profile_save.is_none(), "a second, profile-only review opened");
        app.finish_save(Decision::Save);
        assert!((stored_radius(&app.project) - 75.0).abs() < 1e-9, "the alignment was not written");
        assert!((stored_elevation(&app.project, "FG", 1) - 104.0).abs() < 1e-9, "the profile was not written by the one Save");
        assert!(!app.dirty && !app.profile.as_ref().unwrap().has_unsaved(), "something stayed unsaved");
        // Nothing left: the Save has nothing to open.
        assert!(!app.save_all());
    }

    /// With only the profile edited, the one Save is the profile's review
    /// and the clean alignment is not written, in Both as in Profile.
    #[test]
    fn the_one_save_with_only_profile_edits_writes_the_profile_alone() {
        let mut app = profile_app("both-one-save-profile-only");
        app.set_mode(ViewMode::Both);
        edit_profile(&mut app);
        let alignment_before = std::fs::read(app.project.dir.join("align/Main.json")).unwrap();

        assert!(app.save_all(), "the Save did not open for the profile's edits");
        let state = app.profile_save.as_ref().expect("the profile's review carries the save");
        assert!(state.plan.is_none(), "a plan with no edits was written anyway");
        app.finish_profile_save(profile_save_view::Decision::Save);
        assert!((stored_elevation(&app.project, "FG", 1) - 104.0).abs() < 1e-9);
        assert_eq!(std::fs::read(app.project.dir.join("align/Main.json")).unwrap(), alignment_before, "the clean alignment was rewritten");
    }

    /// Ctrl+S is the window's Save in every view; Delete removes the
    /// selected PI; and F and Delete do nothing while a text field has the
    /// keyboard (typing a name must never fit the view or delete a PI).
    #[test]
    fn ctrl_s_saves_and_delete_removes_the_selected_pi_but_not_while_typing() {
        let plain = |key: Key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let mut app = profile_app("keys-save-delete");
        app.set_mode(ViewMode::Plan);
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        let ctx = egui::Context::default();
        frame(&ctx, vec![Event::ModifiersChanged(Modifiers::COMMAND), ctrl(Key::S)], &mut app);
        assert!(app.save.is_some(), "Ctrl+S did not open the Save review");
        app.finish_save(Decision::Cancel);
        frame(&ctx, vec![release(Key::S), Event::ModifiersChanged(Modifiers::NONE)], &mut app);

        // Typing: a text field has the keyboard, so Delete is the field's.
        let pis = app.session.as_ref().unwrap().pis().len();
        app.selected_pi = Some(1);
        let mut text = String::from("Main");
        let typing = |ctx: &egui::Context, events: Vec<Event>, app: &mut EditorApp, text: &mut String| {
            let input = RawInput { events, ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                ui.text_edit_singleline(text).request_focus();
                app.keyboard(ui);
            });
            output.textures_delta.clear();
        };
        typing(&ctx, vec![], &mut app, &mut text);
        typing(&ctx, vec![plain(Key::Delete)], &mut app, &mut text);
        assert!(ctx.egui_wants_keyboard_input(), "the test's text field never took the keyboard");
        assert_eq!(app.session.as_ref().unwrap().pis().len(), pis, "Delete in a text field deleted a PI");
        assert!(!ui_kit::plain_keys_allowed(&ctx));

        // Not typing: Delete removes the selected PI, as its button does.
        let ctx = egui::Context::default();
        assert!(ui_kit::plain_keys_allowed(&ctx));
        app.selected_pi = Some(1);
        assert!(app.delete_pi_disabled().is_none(), "the fixture's PI 1 cannot be deleted");
        frame(&ctx, vec![plain(Key::Delete)], &mut app);
        assert_eq!(app.session.as_ref().unwrap().pis().len(), pis - 1, "Delete did not remove the selected PI");
        // With nothing selected it does nothing.
        frame(&ctx, vec![Event::Key { key: Key::Delete, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE }], &mut app);
        app.selected_pi = None;
        frame(&ctx, vec![plain(Key::Delete)], &mut app);
        assert_eq!(app.session.as_ref().unwrap().pis().len(), pis - 1);
    }

    /// In Both a PI and a PVI can be selected at once. Delete acts on the
    /// one selected last, so a PVI just clicked is the one that goes, not a
    /// PI selected earlier in the other half.
    #[test]
    fn delete_in_both_acts_on_the_half_selected_last() {
        let plain = |key: Key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let up = |key: Key| Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE };
        let mut app = profile_app("keys-delete-both");
        app.set_mode(ViewMode::Both);
        let ctx = egui::Context::default();
        let pis = app.session.as_ref().unwrap().pis().len();

        // A PI first, then a PVI: Delete removes the PVI and keeps the PI.
        app.select_pi(Some(1));
        assert!(app.delete_pi_disabled().is_none(), "the fixture's PI 1 cannot be deleted");
        assert!(app.profile.as_mut().unwrap().insert_pvi(50.0, 101.5), "the new PVI was refused");
        let pvis = app.profile.as_ref().unwrap().pvi_count();
        assert!(app.profile.as_ref().unwrap().selected_pvi_index().is_some());
        frame(&ctx, vec![plain(Key::Delete)], &mut app);
        assert_eq!(app.profile.as_ref().unwrap().pvi_count(), pvis - 1, "Delete did not remove the PVI selected last");
        assert_eq!(app.session.as_ref().unwrap().pis().len(), pis, "Delete removed the PI selected earlier");
        frame(&ctx, vec![up(Key::Delete)], &mut app);

        // A PVI first, then a PI: Delete removes the PI.
        assert!(app.profile.as_mut().unwrap().insert_pvi(50.0, 101.5));
        frame(&ctx, vec![], &mut app);
        app.select_pi(Some(1));
        let pvis = app.profile.as_ref().unwrap().pvi_count();
        frame(&ctx, vec![plain(Key::Delete)], &mut app);
        assert_eq!(app.session.as_ref().unwrap().pis().len(), pis - 1, "Delete did not remove the PI selected last");
        assert_eq!(app.profile.as_ref().unwrap().pvi_count(), pvis, "Delete removed the PVI selected earlier");
    }

    #[test]
    fn a_profile_write_that_fails_after_the_alignment_was_written_says_so() {
        let mut app = profile_app("partial-profile-fail");
        app.set_mode(ViewMode::Both);
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        edit_profile(&mut app);
        // A read-only profile file: the alignment is written first, then the
        // profile's write fails.
        let path = profile_path(&app);
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&path, perms).unwrap();

        assert!(app.open_save(), "the one Save review opens");
        app.finish_save(Decision::Save);
        assert!((stored_radius(&app.project) - 75.0).abs() < 1e-9, "the alignment was written first");
        // The review says the alignment was saved and the profile was not;
        // a bare permission error would hide the half that was written.
        let error = app.save.as_ref().expect("the review stays open").dialog.error.clone().unwrap_or_default();
        assert!(error.contains("alignment 'Main' was saved") && error.contains("profile 'FG' was not"), "{error}");
        assert!(!error.is_empty() && error.to_lowercase().contains("permission denied"), "{error}");
        // The plan's written edits are not "unsaved" and not an outside
        // change: the next Save must not ask about a conflict.
        assert!(!app.dirty, "the written plan is still dirty");
        assert!(!app.stored_file_changed(), "the window's own write is the baseline");
        assert!(app.profile.as_ref().unwrap().has_unsaved(), "the profile's edits are kept for the next Save");

        // Fix the file and save again: no conflict, both parts written.
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(false);
        std::fs::set_permissions(&path, perms).unwrap();
        app.finish_save(Decision::Save);
        assert!(app.conflict.is_none(), "{:?}", app.conflict.is_some());
        assert!((stored_elevation(&app.project, "FG", 1) - 104.0).abs() < 1e-9, "the profile was not written");
        assert!(!app.profile.as_ref().unwrap().has_unsaved());
    }

    #[test]
    fn the_one_save_in_plan_mode_includes_hidden_profile_edits() {
        let mut app = profile_app("plan-mode-hidden-profile");
        app.set_mode(ViewMode::Both);
        edit_profile(&mut app);
        app.set_mode(ViewMode::Plan);
        assert!(!app.mode.has_profile(), "the profile is hidden");

        // The plan has no edits of its own, but the profile's unsaved ones
        // open the one Save; the profile's review carries them and the clean
        // plan is not written.
        assert!(app.save_all(), "the Save did not open for the hidden edits");
        let state = app.profile_save.as_ref().expect("the profile's review carries the save");
        assert_eq!(state.data.name, "FG");
        assert!(state.plan.is_none(), "a plan with no edits was written anyway");
        app.finish_profile_save(profile_save_view::Decision::Save);
        assert!(
            (stored_elevation(&app.project, "FG", 1) - 104.0).abs() < 1e-9,
            "the hidden profile edit was not saved"
        );
        assert!(!app.profile.as_ref().unwrap().has_unsaved());
    }

    #[test]
    fn cancelling_the_one_save_writes_neither_part() {
        let mut app = profile_app("one-save-cancel");
        app.set_mode(ViewMode::Both);
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        edit_profile(&mut app);
        let before = tree(&app.project.dir);

        assert!(app.open_save());
        app.finish_save(Decision::Cancel);
        assert_eq!(tree(&app.project.dir), before, "Cancel wrote something");
        assert!((stored_radius(&app.project) - 50.0).abs() < 1e-9);
        assert!((stored_elevation(&app.project, "FG", 1) - 102.0).abs() < 1e-9);
        assert!(app.dirty && app.profile.as_ref().unwrap().has_unsaved());
    }

    #[test]
    fn the_one_save_warns_when_the_profile_file_changed_too() {
        use civil_engine::profile::Pvi;

        let mut app = profile_app("conflict-one-save-profile");
        app.set_mode(ViewMode::Both);
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        edit_profile(&mut app);
        // Another program changes the profile's file while the window is open.
        app.project
            .save_profile(&design_profile(
                "FG",
                "Main",
                vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 103.0), Pvi::new(190.0, 100.0)],
            ))
            .unwrap();

        assert!(app.open_save(), "the one Save review opens");
        app.finish_save(Decision::Save);
        let conflict = app.conflict.as_ref().expect("the conflict warning did not open");
        assert!(!conflict.alignment_changed, "the alignment did not change on disk");
        assert!(conflict.profile_changed, "the profile's change was not noticed");
        assert!((stored_radius(&app.project) - 50.0).abs() < 1e-9, "nothing was written yet");

        // Overwrite accepts both outside changes and writes both parts.
        app.click_conflict(ConflictClick::Overwrite);
        assert!(app.conflict.is_none());
        assert!((stored_radius(&app.project) - 75.0).abs() < 1e-9);
        assert!((stored_elevation(&app.project, "FG", 1) - 104.0).abs() < 1e-9);
    }

    #[test]
    fn reloading_a_changed_profile_keeps_the_plan_edits() {
        use civil_engine::profile::Pvi;

        let mut app = profile_app("conflict-one-save-profile-reload");
        app.set_mode(ViewMode::Both);
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        edit_profile(&mut app);
        app.project
            .save_profile(&design_profile(
                "FG",
                "Main",
                vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 103.0), Pvi::new(190.0, 100.0)],
            ))
            .unwrap();

        assert!(app.open_save());
        app.finish_save(Decision::Save);
        assert!(app.conflict.is_some());
        // Reload re-reads the changed profile only; the plan's edits, whose
        // file did not change, are kept and still unsaved.
        app.click_conflict(ConflictClick::Reload);
        assert!(app.conflict.is_none());
        assert!(!app.profile.as_ref().unwrap().has_unsaved(), "Reload kept the profile edit");
        assert!(app.dirty, "Reload dropped the plan's edit");
        assert!((stored_radius(&app.project) - 50.0).abs() < 1e-9, "Reload wrote something");
        assert_eq!(stored_elevation(&app.project, "FG", 1), 103.0, "the outside profile was written over");
    }

    #[test]
    fn the_profile_side_save_warns_when_the_alignment_changed_too() {
        let mut app = profile_app("conflict-profile-plan");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        edit_profile(&mut app);
        app.project.save_alignment(&curved_radius(60.0)).unwrap();

        assert!(app.open_profile_save(), "the one Save review opens");
        app.finish_profile_save(profile_save_view::Decision::Save);
        let conflict = app.profile_conflict.as_ref().expect("the conflict warning did not open");
        assert!(conflict.alignment_changed, "the alignment's change was not noticed");
        assert!(!conflict.profile_changed, "the profile did not change on disk");

        app.click_profile_conflict(ConflictClick::Overwrite);
        assert!(app.profile_conflict.is_none());
        assert!((stored_radius(&app.project) - 75.0).abs() < 1e-9);
        assert!((stored_elevation(&app.project, "FG", 1) - 104.0).abs() < 1e-9);
    }

    #[test]
    fn a_profile_side_save_that_fails_on_the_profile_says_the_alignment_was_saved() {
        let mut app = profile_app("profile-side-partial");
        app.session.as_mut().unwrap().set_radius(1, Some(75.0)).expect("the radius edit applies");
        app.refresh_edited();
        edit_profile(&mut app);
        let path = profile_path(&app);
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&path, perms).unwrap();

        assert!(app.open_profile_save(), "the profile-side review opens");
        app.finish_profile_save(profile_save_view::Decision::Save);
        assert!((stored_radius(&app.project) - 75.0).abs() < 1e-9, "the alignment is written first");
        let error = app.profile_save.as_ref().expect("the review stays open").dialog.error.clone().unwrap_or_default();
        assert!(error.contains("alignment 'Main' was saved") && error.contains("profile 'FG' was not"), "{error}");
        assert!(!app.dirty, "the written plan is still dirty");
        assert!(!app.stored_file_changed(), "the window's own write is the baseline");
        assert!(app.profile.as_ref().unwrap().has_unsaved(), "the profile's edits are kept");

        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(false);
        std::fs::set_permissions(&path, perms).unwrap();
    }

    #[test]
    fn restore_asks_about_unsaved_profile_edits_first() {
        let mut app = profile_app("profile-guard-restore");
        edit_profile(&mut app);
        assert!(app.open_profile_save());
        app.finish_profile_save(profile_save_view::Decision::Save);
        edit_profile_to(&mut app, 106.0);

        // Without an answer, no list opens.
        app.open_profile_restore();
        assert!(app.restore.is_none(), "the list opened over the profile ask");
        assert!(app.profile_ask.is_some());
        app.click_profile_ask(ProfileAskClick::Cancel);
        assert!(app.restore.is_none());
        assert!(app.profile.as_ref().unwrap().has_unsaved(), "Cancel dropped the edit");

        // Discard drops the edits and opens the list.
        app.open_profile_restore();
        app.click_profile_ask(ProfileAskClick::Discard);
        assert!(app.restore.is_some(), "the list did not open after Discard");
        assert!(!app.profile.as_ref().unwrap().has_unsaved());
    }

    #[test]
    fn save_first_from_the_restore_ask_saves_the_profile_then_opens_the_list() {
        let mut app = profile_app("profile-guard-restore-save");
        edit_profile(&mut app);
        assert!(app.open_profile_save());
        app.finish_profile_save(profile_save_view::Decision::Save);
        edit_profile_to(&mut app, 106.0);

        app.open_profile_restore();
        app.click_profile_ask(ProfileAskClick::SaveFirst);
        assert!(app.profile_save.is_some(), "the profile Save review did not open");
        assert!(app.restore.is_none(), "the list opened before the save was written");

        app.finish_profile_save(profile_save_view::Decision::Save);
        assert!((stored_elevation(&app.project, "FG", 1) - 106.0).abs() < 1e-9);
        let state = app.restore.as_ref().expect("the list opens after the save");
        assert_eq!(state.target, RestoreTarget::Profile);
        assert!(matches!(state.step, RestoreStep::List(_)), "the list did not open after the save");
    }

    #[test]
    fn a_tangent_save_asks_about_unsaved_profile_edits_first() {
        let project = temp("profile-guard-tangent");
        let data = kinked();
        project.save_alignment(&data).unwrap();
        project
            .save_profile(&design_profile(
                "FG",
                "Main",
                vec![
                    civil_engine::profile::Pvi::new(0.0, 100.0),
                    civil_engine::profile::Pvi::new(100.0, 102.0),
                    civil_engine::profile::Pvi::new(190.0, 100.0),
                ],
            ))
            .unwrap();
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, data, project);
        assert!(app.choice.is_some(), "the kinked alignment offers a choice");
        app.set_mode(ViewMode::Profile);
        app.start_tangent_rebuild();
        assert!(app.tangent.is_some(), "the preview opens");
        edit_profile(&mut app);

        // Cancel: nothing is written and the preview and edits stay.
        let before = tree(&app.project.dir);
        app.save_tangent();
        assert!(app.tangent.is_some(), "the preview closed before the answer");
        assert!(app.profile_ask.is_some());
        app.click_profile_ask(ProfileAskClick::Cancel);
        assert_eq!(tree(&app.project.dir), before, "Cancel wrote something");
        assert!(app.profile.as_ref().unwrap().has_unsaved(), "Cancel dropped the edit");

        // Save first writes the profile, then the rebuild.
        app.save_tangent();
        app.click_profile_ask(ProfileAskClick::SaveFirst);
        assert!(app.profile_save.is_some());
        app.finish_profile_save(profile_save_view::Decision::Save);
        assert!((stored_elevation(&app.project, "FG", 1) - 104.0).abs() < 1e-9);
        assert!(app.tangent.is_none(), "the rebuild was not written after the profile save");
        assert_ne!(app.view.name, "Main", "the window did not open the rebuilt alignment");
    }

    #[test]
    fn the_design_combo_save_first_switches_after_the_profile_save() {
        // The pane's switch ask hands the name to the window; the window
        // saves and then shows it.
        let mut app = two_profile_app("profile-combo-save");
        edit_profile(&mut app);
        app.project
            .save_profile(&design_profile(
                "Another design",
                "Main",
                vec![
                    civil_engine::profile::Pvi::new(0.0, 98.0),
                    civil_engine::profile::Pvi::new(100.0, 98.0),
                    civil_engine::profile::Pvi::new(190.0, 98.0),
                ],
            ))
            .unwrap();
        // Rebuild the pane so the combo knows both designs.
        app.profile.as_mut().unwrap().refresh(&app.project, "Main");
        edit_profile(&mut app);
        app.profile.as_mut().unwrap().request_choose(&app.project, "Another design");
        assert_eq!(app.profile.as_ref().unwrap().switch_to_name(), Some("Another design"));

        // The window's Save first path.
        let name = app.profile.as_mut().unwrap().save_first_switch();
        assert_eq!(name.as_deref(), Some("Another design"));
        app.profile_switch_after_save = name;
        assert!(app.open_profile_save());
        app.finish_profile_save(profile_save_view::Decision::Save);
        assert_eq!(app.profile.as_ref().unwrap().shown(), Some("Another design"), "the combo did not switch");
        assert!((stored_elevation(&app.project, "Main FG", 1) - 104.0).abs() < 1e-9, "the edits were not saved");
    }

    // ---- End-to-end on a copy of the user's project (tools/editor_e2e.py) ----

    /// Every project file except the version history, with its bytes: what
    /// a Save writes and a Restore puts back, without the history entries
    /// each one adds.
    fn project_files(dir: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
        tree(dir)
            .into_iter()
            .filter(|(path, _)| !path.strip_prefix(dir).is_ok_and(|rel| rel.starts_with("history")))
            .collect()
    }

    /// One path relative to the project folder, for a readable report.
    fn relative_to_project(dir: &std::path::Path, path: &std::path::Path) -> String {
        path.strip_prefix(dir).unwrap_or(path).display().to_string()
    }

    /// Open `name` the way the window opens it. Returns the window and how it
    /// opened.
    fn e2e_open(dir: &std::path::Path, name: &str) -> Result<(EditorApp, String), String> {
        let project = Project::new("Cad_Test", dir);
        let data = project.alignment(name).map_err(|e| format!("read: {e}"))?;
        let view = AlignmentView::build(&project, name, None).map_err(|e| format!("open: {e}"))?;
        let opened = edit_view::open(&data, name);
        let mut app = EditorApp::assemble(view, data, opened, project, None, None, None);
        let opening = if app.session.is_some() {
            "exact".to_owned()
        } else if let Some(choice) = &app.choice {
            if !choice.edit_as_is {
                return Err(format!(
                    "open: only tangent ({}) or view-only ({})",
                    choice.tangent,
                    app.session_error.clone().unwrap_or_default()
                ));
            }
            let tangent_also = choice.tangent;
            app.start_editing_as_it_is();
            if tangent_also {
                "choice, edit as it is, tangent also offered".to_owned()
            } else {
                "choice, edit as it is".to_owned()
            }
        } else {
            return Err(format!("open: view-only ({})", app.session_error.clone().unwrap_or_default()));
        };
        Ok((app, opening))
    }

    /// Open `name` the way the window opens it and move one PI a metre to
    /// the right of its incoming leg. Returns the window, how it opened and
    /// what the edit changed.
    fn e2e_open_and_edit(dir: &std::path::Path, name: &str) -> Result<(EditorApp, String, String), String> {
        let (mut app, opening) = e2e_open(dir, name)?;
        let session = app.session.as_mut().ok_or("open: Edit as it is opened no session")?;
        // Move the first interior PI that takes a 1 m move to the right, as
        // a user would try the next one after a refusal.
        let mut moved = None;
        for index in 1..session.pis().len().saturating_sub(1) {
            let pis = session.pis().to_vec();
            let point = pis[index].point;
            let previous = pis[index - 1].point;
            let angle = (point.e - previous.e).atan2(point.n - previous.n);
            let to = point.polar(angle + std::f64::consts::FRAC_PI_2, 1.0);
            if session.move_pi(index, to).is_ok() {
                moved = Some(index);
                break;
            }
        }
        let index = moved.ok_or("edit: no interior PI takes a 1 m move")?;
        let changed = session.changed_elements().len();
        app.refresh_edited();
        if !app.dirty {
            return Err("edit: the window does not see the change".to_owned());
        }
        Ok((app, opening, format!("PI {} moved 1 m, {changed} element(s) changed", index + 1)))
    }

    /// The id of the save entry a Save just added for `name`.
    fn e2e_new_save_id(app: &EditorApp, name: &str, before: &[String]) -> Result<String, String> {
        history::saves(&app.project)
            .into_iter()
            .find(|save| {
                !before.contains(&save.id) && save.alignments.iter().any(|a| a.eq_ignore_ascii_case(name))
            })
            .map(|save| save.id)
            .ok_or_else(|| "save: no new history entry names the alignment".to_owned())
    }

    /// A row of the end-to-end table.
    #[derive(Default)]
    struct E2eRow {
        name: String,
        open: String,
        edit: String,
        save: String,
        restore: String,
        note: String,
    }

    impl E2eRow {
        fn line(&self) -> String {
            let note = if self.note.is_empty() { String::new() } else { format!("|note={}", self.note) };
            format!(
                "E2E|{}|open={}|edit={}|save={}|restore={}{note}",
                self.name, self.open, self.edit, self.save, self.restore
            )
        }
    }

    /// One alignment: open, edit, Save, check the files, Restore, check them
    /// again. Nothing here asserts: the caller prints the row and fails at
    /// the end, so one bad alignment doesn't hide the rest.
    fn e2e_one(dir: &std::path::Path, name: &str) -> E2eRow {
        let mut row = E2eRow { name: name.to_owned(), ..Default::default() };
        if let Err(note) = e2e_one_inner(dir, name, &mut row) {
            row.note = note;
        }
        row
    }

    fn e2e_one_inner(dir: &std::path::Path, name: &str, row: &mut E2eRow) -> Result<(), String> {
        let before = project_files(dir);
        let (mut app, opening, edit) = e2e_open_and_edit(dir, name)?;
        row.open = opening;
        row.edit = edit;
        // The edit lives in the window until Save: opening and editing write
        // nothing.
        if project_files(dir) != before {
            return Err("edit: opening or editing wrote to the project".to_owned());
        }

        // Save: the review opens, its Save writes, the session restarts
        // clean and the files change.
        let saves_before: Vec<String> = history::saves(&app.project).into_iter().map(|s| s.id).collect();
        let alignment_path = app.project.alignment_path(name);
        let alignment_before = std::fs::read(&alignment_path).unwrap_or_default();
        if !app.open_save() {
            let why = app
                .save_notice
                .as_ref()
                .map(|n| n.lines.iter().map(|l| l.text.clone()).collect::<Vec<_>>().join(" / "))
                .unwrap_or_default();
            return Err(format!("save: the review did not open: {why}"));
        }
        app.finish_save(Decision::Save);
        if let Some(error) = app.save.as_ref().and_then(|s| s.dialog.error.clone()) {
            return Err(format!("save: refused: {error}"));
        }
        if app.save.is_some() {
            return Err("save: the review stayed open".to_owned());
        }
        if let Some(error) = &app.session_error {
            return Err(format!("save: {error}"));
        }
        if app.session.is_none() {
            return Err("save: the session did not reopen".to_owned());
        }
        if !app.session.as_ref().is_some_and(|s| s.changed_elements().is_empty()) {
            return Err("save: the reopened session still lists changes".to_owned());
        }
        let after_save = project_files(dir);
        let written = after_save
            .iter()
            .filter(|(path, bytes)| {
                !before.iter().any(|(old, old_bytes)| old == path && old_bytes == bytes)
            })
            .count();
        if written == 0 {
            return Err("save: wrote no project file".to_owned());
        }
        if std::fs::read(&alignment_path).unwrap_or_default() == alignment_before {
            return Err("save: the alignment's file is unchanged".to_owned());
        }
        row.save = format!("{written} file(s) written");

        // Restore: the list opens (the save left nothing unsaved), the
        // preview lists the files, and Restore puts them back byte for byte.
        let save_id = e2e_new_save_id(&app, name, &saves_before)?;
        app.open_restore();
        let state = app.restore.as_ref().ok_or("restore: the window did not open")?;
        let RestoreStep::List(listed) = &state.step else {
            return Err("restore: the unsaved-edits ask opened after a clean save".to_owned());
        };
        if !listed.iter().any(|save| save.id == save_id) {
            return Err("restore: the save just made is not in the list".to_owned());
        }
        app.pick_restore(&save_id);
        let previewed = match &app.restore.as_ref().map(|s| &s.step) {
            Some(RestoreStep::Preview(preview)) => preview.changes.len(),
            _ => return Err("restore: picking the save opened no preview".to_owned()),
        };
        if previewed == 0 {
            return Err("restore: the preview lists no change".to_owned());
        }
        app.finish_restore();
        if let Some(error) = app.restore.as_ref().and_then(|state| state.error.clone()) {
            return Err(format!("restore: refused: {error}"));
        }
        let after_restore = project_files(dir);
        if after_restore != before {
            let mut differ: Vec<String> = Vec::new();
            for (path, bytes) in &before {
                match after_restore.iter().find(|(now, _)| now == path) {
                    Some((_, now)) if now == bytes => {}
                    Some(_) => differ.push(format!("{} changed", relative_to_project(dir, path))),
                    None => differ.push(format!("{} missing", relative_to_project(dir, path))),
                }
            }
            for (path, _) in &after_restore {
                if !before.iter().any(|(old, _)| old == path) {
                    differ.push(format!("{} added", relative_to_project(dir, path)));
                }
            }
            let shown = differ.iter().take(6).cloned().collect::<Vec<_>>().join(", ");
            return Err(format!("restore: {} file(s) differ: {shown}", differ.len()));
        }
        if !app
            .save_notice
            .as_ref()
            .is_some_and(|notice| notice.lines.iter().any(|line| line.text.starts_with("Back to before")))
        {
            return Err("restore: no restore notice".to_owned());
        }
        row.restore = format!("{previewed} file(s) put back, byte-equal");
        Ok(())
    }

    /// `CIVIL_E2E_PROJECT`: the fresh project copy the script made.
    fn e2e_project_dir() -> std::path::PathBuf {
        let dir = std::env::var_os("CIVIL_E2E_PROJECT")
            .expect("CIVIL_E2E_PROJECT: the fresh project copy (tools/editor_e2e.py makes one)");
        std::path::PathBuf::from(dir)
    }

    /// The alignment names, one per line, from `CIVIL_E2E_NAMES`.
    fn e2e_names() -> Vec<String> {
        let path = std::env::var_os("CIVIL_E2E_NAMES")
            .expect("CIVIL_E2E_NAMES: a file with one alignment name per line");
        std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", std::path::Path::new(&path).display()))
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn clicking_a_pi_grip_selects_it_for_the_tools_and_empty_space_clears_it() {
        let mut app = opened_app("plan-select-pi");
        app.camera = test_camera();
        let rect = canvas_rect();
        // curved(): PI 1 sits at (0 N, 100 E) with a 50 m curve.
        let pi = app.grips.iter().find(|info| info.grip == Grip::Pi { index: 1 }).expect("PI 1 has a grip");
        let at = screen(&app, pi.point);
        app.canvas_click(at, rect);
        assert_eq!(app.selected_pi, Some(1), "the PI's square selects it");
        assert!(app.selection.element.is_none(), "a PI click clears the element row");

        // The curve's radius diamond belongs to the same PI.
        app.selected_pi = None;
        let radius = app.grips.iter().find(|info| info.grip == Grip::Radius { index: 1 }).expect("the radius grip");
        let at = screen(&app, radius.point);
        app.canvas_click(at, rect);
        assert_eq!(app.selected_pi, Some(1));

        // Empty space clears it, as it clears the element selection.
        app.canvas_click(egui::pos2(10.0, 590.0), rect);
        assert_eq!(app.selected_pi, None);
    }

    #[test]
    fn a_radius_drag_across_the_pi_is_refused_and_leaves_the_preview() {
        let mut app = opened_app("plan-radius-across");
        // curved(): PI 1 sits at (0 N, 100 E) with a 50 m curve; its
        // mid-point grip is 20.710678 m from the PI along the bisector.
        let pi = app.grips.iter().find(|info| info.grip == Grip::Pi { index: 1 }).expect("PI 1 has a grip").point;
        let grip = app.grips.iter().find(|info| info.grip == Grip::Radius { index: 1 }).expect("the radius grip").point;
        let direction = pi.angle_to(grip);
        let distance = grip.distance(pi);
        app.drag = Some(GripDrag { grip: Grip::Radius { index: 1 }, pointer: egui::pos2(0.0, 0.0), values: None, error: None });
        // A drag on the curve's side previews: 1.25 times as far is R 62.5.
        let result = app.session.as_mut().expect("the session is open").drag(Grip::Radius { index: 1 }, pi.polar(direction, 1.25 * distance));
        app.note_grip_drag(Some(result));
        let previewed = app.session.as_ref().unwrap().pis()[1].radius.expect("the curve stays");
        assert!((previewed - 62.5).abs() < 1e-9, "{previewed}");
        assert!(app.drag.as_ref().unwrap().error.is_none());
        // Across the PI the engine refuses: the preview stays on the last
        // accepted radius and the refusal is what the readout shows.
        let before = app.session.as_ref().unwrap().alignment().clone();
        let result = app
            .session
            .as_mut()
            .expect("the session is open")
            .drag(Grip::Radius { index: 1 }, pi.polar(direction + std::f64::consts::PI, 0.5 * distance));
        app.note_grip_drag(Some(result));
        let drag = app.drag.as_ref().unwrap();
        assert!(drag.values.is_none());
        assert!(drag.error.as_deref().unwrap().contains("curve's side of PI 2"), "{:?}", drag.error);
        assert_eq!(app.session.as_ref().unwrap().alignment(), &before, "a refused drag changed nothing");
    }

    #[test]
    fn the_strip_over_the_plan_names_the_armed_tool() {
        let mut app = straight_app("plan-strip-hint");
        assert_eq!(app.plan_tool_hint(), None, "no tool, no strip");
        app.adding_pi = true;
        assert_eq!(app.plan_tool_hint(), Some(ADD_PI_HINT));
        app.adding_pi = false;
        app.plan_curve_ask = Some(PlanCurveAsk::default());
        let hint = app.plan_tool_hint().expect("the ask has a hint");
        assert!(hint.contains("radius") && hint.contains("Enter") && hint.contains("Esc cancels"), "{hint}");
        assert!(hint.contains("Blank: the largest of 1000"), "{hint}");
    }

    #[test]
    fn the_add_curve_ask_adds_with_its_radius_and_save_closes_it() {
        let mut app = straight_app("plan-curve-ask-add");
        app.selected_pi = Some(2);
        // Add (or Enter): the typed radius goes in and the ask closes.
        app.plan_curve_ask = Some(PlanCurveAsk { radius: "20".into() });
        app.add_asked_curve();
        assert!(app.plan_curve_ask.is_none(), "{:?}", app.plan_error);
        assert_eq!(app.session.as_ref().unwrap().pis()[2].radius, Some(20.0));
        // A value it can't use keeps the ask open and says why.
        app.selected_pi = Some(3);
        app.plan_curve_ask = Some(PlanCurveAsk { radius: "abc".into() });
        app.add_asked_curve();
        assert!(app.plan_curve_ask.is_some());
        assert!(app.plan_error.as_deref().unwrap().contains("not a number"), "{:?}", app.plan_error);
        // Save closes it: no ask is left open behind the review.
        assert!(app.dirty);
        assert!(app.save_all(), "the Save review opens");
        assert!(app.plan_curve_ask.is_none(), "Save left the ask open");
        // The value it held was not added, and the right column says so.
        assert_eq!(app.plan_error.as_deref(), Some("Add curve closed for the save; the typed radius abc was not added."));
        assert_eq!(app.plan_tool_hint(), None);
    }

    #[test]
    fn the_add_curve_ask_closes_when_the_selected_pi_changes() {
        let mut app = straight_app("plan-curve-ask-selection");
        app.camera = test_camera();
        let rect = canvas_rect();
        // The ask holds a typed radius for the PI selected when it opened.
        app.selected_pi = Some(1);
        app.plan_curve_ask = Some(PlanCurveAsk::default());
        // Selecting another PI by its grip closes it.
        let other = app.grips.iter().find(|info| info.grip == Grip::Pi { index: 2 }).expect("PI 2 has a grip");
        app.canvas_click(screen(&app, other.point), rect);
        assert_eq!(app.selected_pi, Some(2));
        assert!(app.plan_curve_ask.is_none(), "selecting another PI closed the ask");

        // Empty space clears the selection, and the ask with it.
        app.plan_curve_ask = Some(PlanCurveAsk::default());
        app.canvas_click(egui::pos2(10.0, 590.0), rect);
        assert_eq!(app.selected_pi, None);
        assert!(app.plan_curve_ask.is_none(), "clearing the selection closed the ask");

        // Undo and redo keep the PI selected (hunt 5, answer 3c) but close
        // the ask: the step may have changed its curve.
        app.selected_pi = Some(1);
        app.plan_curve_ask = Some(PlanCurveAsk::default());
        app.undo();
        assert_eq!(app.selected_pi, Some(1));
        assert!(app.plan_curve_ask.is_none(), "undo closed the ask");

        app.selected_pi = Some(1);
        app.plan_curve_ask = Some(PlanCurveAsk::default());
        app.redo();
        assert_eq!(app.selected_pi, Some(1));
        assert!(app.plan_curve_ask.is_none(), "redo closed the ask");

        // Selecting the same PI again keeps what was typed.
        app.selected_pi = Some(1);
        app.plan_curve_ask = Some(PlanCurveAsk { radius: "25".into() });
        app.select_pi(Some(1));
        assert!(app.plan_curve_ask.is_some(), "the same PI keeps the ask");
    }

    #[test]
    fn add_curve_refuses_a_pi_that_already_has_one() {
        let mut app = straight_app("plan-curve-replace");
        let before = tree(&app.project.dir);
        app.selected_pi = Some(2);
        assert!(app.add_curve_with_radius(Some(30.0)));
        // A stale Add (its ask left open while the PI changed under it)
        // must not quietly replace the curve's radius.
        assert!(!app.add_curve_with_radius(Some(40.0)), "a second Add was refused");
        assert!(app.plan_error.as_deref().unwrap().contains("already has a curve"), "{:?}", app.plan_error);
        assert_eq!(app.session.as_ref().unwrap().pis()[2].radius, Some(30.0));
        assert_eq!(tree(&app.project.dir), before, "the refusal wrote the project");
    }

    #[test]
    fn add_pi_places_one_on_the_leg_clicked_and_undo_takes_it_back() {
        let mut app = straight_app("plan-add-pi");
        app.camera = test_camera();
        let rect = canvas_rect();
        let before = tree(&app.project.dir);
        app.adding_pi = true;
        // Leg 0 runs from PI 0 (0, 0) to PI 1 (0, 50): click its middle.
        let at = screen(&app, Point::new(0.0, 25.0));
        app.canvas_click(at, rect);
        assert!(!app.adding_pi, "the click placed the PI");
        let session = app.session.as_ref().expect("the session stays open");
        assert_eq!(session.pis().len(), 6, "a PI was added");
        assert_eq!(app.selected_pi, Some(1), "the new PI is selected");
        let pi = session.pis()[1];
        assert!((pi.point.n - 0.0).abs() < 1e-9, "{:?}", pi.point);
        assert!((pi.point.e - 25.0).abs() < 1e-9, "{:?}", pi.point);
        assert!(app.dirty, "the window sees the change");
        assert_eq!(tree(&app.project.dir), before, "the tool wrote the project");

        // It is one undo step, and undoing drops the PI selection with it.
        app.undo();
        assert_eq!(app.session.as_ref().unwrap().pis().len(), 5);
        assert_eq!(app.selected_pi, None);
        assert!(!app.dirty, "undo took the edit back");
        assert_eq!(tree(&app.project.dir), before);
    }

    /// B24: a click past either end appends a PI there, one undo step
    /// each; the old end keeps its place as an interior PI.
    #[test]
    fn add_pi_past_an_end_extends_the_alignment() {
        let mut app = straight_app("plan-add-pi-extend");
        app.camera = test_camera();
        let rect = canvas_rect();
        let before = tree(&app.project.dir);
        let pis = app.session.as_ref().unwrap().pis().to_vec();
        let (first, second, last, prev) = (pis[0].point, pis[1].point, pis[pis.len() - 1].point, pis[pis.len() - 2].point);
        // 20 m past the last PI, along its leg and 5 m to the side.
        let leg = last.distance(prev);
        let (un, ue) = ((last.n - prev.n) / leg, (last.e - prev.e) / leg);
        let beyond = Point::new(last.n + 20.0 * un - 5.0 * ue, last.e + 20.0 * ue + 5.0 * un);
        app.adding_pi = true;
        app.canvas_click(screen(&app, beyond), rect);
        assert!(!app.adding_pi, "the click placed the PI: {:?}", app.plan_error);
        let now = app.session.as_ref().unwrap().pis().to_vec();
        assert_eq!(now.len(), pis.len() + 1);
        assert_eq!(app.selected_pi, Some(pis.len()), "the new end is selected");
        assert!(now[pis.len()].point.distance(beyond) < 0.5, "{:?}", now[pis.len()].point);
        assert!(now[pis.len() - 1].point.distance(last) < 1e-9, "the old end stays where it was");
        assert!(app.dirty);

        // Past the start: the new PI is the first.
        let lead = first.distance(second);
        let before_start = Point::new(first.n + 15.0 * (first.n - second.n) / lead, first.e + 15.0 * (first.e - second.e) / lead);
        app.adding_pi = true;
        app.canvas_click(screen(&app, before_start), rect);
        let now = app.session.as_ref().unwrap().pis().to_vec();
        assert_eq!(now.len(), pis.len() + 2, "{:?}", app.plan_error);
        assert_eq!(app.selected_pi, Some(0));
        assert!(now[0].point.distance(before_start) < 0.5 && now[1].point.distance(first) < 1e-9);

        app.undo();
        app.undo();
        assert_eq!(app.session.as_ref().unwrap().pis().len(), pis.len(), "one undo step each");
        assert_eq!(tree(&app.project.dir), before, "the tool wrote the project");
    }

    #[test]
    fn a_click_away_from_every_leg_keeps_add_pi_waiting() {
        let mut app = straight_app("plan-add-pi-off");
        app.camera = test_camera();
        app.adding_pi = true;
        app.canvas_click(screen(&app, Point::new(25.0, 25.0)), canvas_rect());
        assert!(app.adding_pi, "the tool waits for a click on a leg");
        // The miss is on the strip over the plan, amber for two seconds; no
        // box with a Dismiss button in the side column.
        assert_eq!(app.plan_error, None);
        assert_eq!(app.plan_tool_hint(), Some(ADD_PI_HINT));
        let shown = app.plan_strip.shown(app.plan_tool_hint(), 5.0).expect("the strip shows");
        assert_eq!(shown, (ADD_PI_MISS.to_owned(), crate::tool_strip::Tone::Miss));
        let later = app.plan_strip.shown(app.plan_tool_hint(), 7.0).expect("the strip shows");
        assert_eq!(later, (ADD_PI_HINT.to_owned(), crate::tool_strip::Tone::Hint));
        assert_eq!(app.session.as_ref().unwrap().pis().len(), 5);
        assert!(!app.dirty);
    }

    #[test]
    fn the_labels_box_takes_its_click_from_the_plan_and_its_add_pi_tool() {
        let mut app = straight_app("plan-labels-box");
        app.camera = test_camera();
        let rect = canvas_rect();
        let at = labels_toggle::rect(rect).center();

        // The box's click clears nothing: the selected element stays.
        app.selection.select_canvas(Some(0));
        app.canvas_click(at, rect);
        assert_eq!(app.selection.element, Some(0), "the box's click cleared the selection");

        // With Add PI waiting, the click places no PI and does not cancel
        // the tool.
        app.adding_pi = true;
        app.canvas_click(at, rect);
        assert!(app.adding_pi, "the box's click cancelled Add PI");
        assert_eq!(app.session.as_ref().unwrap().pis().len(), 5, "the box's click placed a PI");
        assert!(!app.dirty, "the box's click edited the alignment");
    }

    #[test]
    fn a_drag_from_the_labels_box_does_not_pan_the_plan_or_toggle_the_labels() {
        let ctx = egui::Context::default();
        let mut app = opened_app("plan-labels-drag");
        app.camera = test_camera();
        let rect = canvas_rect();
        let at = labels_toggle::rect(rect).center();
        let away = at + egui::vec2(80.0, -40.0);
        let mut time = 0.0;
        // Settle, so egui has the box's widget rect before the press.
        plan_input_frame(&ctx, &mut app, Vec::new(), time);
        time += 1.0 / 60.0;
        plan_input_frame(&ctx, &mut app, vec![Event::PointerMoved(at)], time);
        time += 1.0 / 60.0;
        plan_input_frame(&ctx, &mut app, vec![pointer_button(at, true)], time);
        time += 1.0 / 60.0;
        plan_input_frame(&ctx, &mut app, vec![Event::PointerMoved(away)], time);
        time += 1.0 / 60.0;
        plan_input_frame(&ctx, &mut app, vec![pointer_button(away, false)], time);
        assert_eq!(app.camera.center.n, 50.0, "the box's drag panned the plan");
        assert_eq!(app.camera.center.e, 50.0, "the box's drag panned the plan");
        assert_eq!(app.camera.scale, 2.0, "the box's drag zoomed the plan");
        assert!(app.visibility.labels, "the drag toggled the labels");
    }

    #[test]
    fn escape_cancels_add_pi() {
        let ctx = egui::Context::default();
        let mut app = straight_app("plan-add-pi-esc");
        app.adding_pi = true;
        frame(&ctx, vec![escape()], &mut app);
        assert!(!app.adding_pi);
    }

    #[test]
    fn delete_pi_removes_the_selected_corner_and_undo_brings_it_back() {
        let mut app = straight_app("plan-delete-pi");
        let before = tree(&app.project.dir);
        app.selected_pi = Some(2);
        assert!(app.delete_selected_pi());
        assert_eq!(app.session.as_ref().unwrap().pis().len(), 4);
        assert_eq!(app.selected_pi, None);
        assert!(app.dirty);
        assert_eq!(tree(&app.project.dir), before, "the tool wrote the project");
        app.undo();
        assert_eq!(app.session.as_ref().unwrap().pis().len(), 5);
        assert!(!app.dirty);
    }

    #[test]
    fn the_plan_tools_say_why_they_are_disabled() {
        let mut app = straight_app("plan-tool-reasons");
        assert!(app.delete_pi_disabled().unwrap().contains("Select a PI"));
        assert!(app.add_curve_disabled().unwrap().contains("Select a PI"));
        assert!(app.remove_curve_disabled().unwrap().contains("Select a PI"));

        // The first and last PIs are the alignment's ends.
        app.selected_pi = Some(0);
        assert!(app.delete_pi_disabled().unwrap().contains("ends"));
        assert!(app.add_curve_disabled().unwrap().contains("ends"));
        assert!(app.remove_curve_disabled().unwrap().contains("no curve"));

        app.selected_pi = Some(2);
        assert!(app.delete_pi_disabled().is_none());
        assert!(app.add_curve_disabled().is_none());
        assert!(app.remove_curve_disabled().unwrap().contains("no curve"));

        // Once the PI has a curve the two curve tools swap reasons.
        assert!(app.add_curve_with_radius(Some(20.0)));
        assert!(app.add_curve_disabled().unwrap().contains("already has a curve"));
        assert!(app.remove_curve_disabled().is_none());
    }

    #[test]
    fn add_and_remove_curve_are_undoable_and_written_only_by_save() {
        let mut app = straight_app("plan-curve-tools");
        let before = tree(&app.project.dir);
        app.selected_pi = Some(2);
        assert!(app.add_curve_with_radius(Some(30.0)));
        assert_eq!(app.session.as_ref().unwrap().pis()[2].radius, Some(30.0));
        assert!(app.dirty);
        assert_eq!(tree(&app.project.dir), before, "adding a curve wrote the project");
        assert!(app.remove_selected_curve());
        assert_eq!(app.session.as_ref().unwrap().pis()[2].radius, None);
        assert_eq!(tree(&app.project.dir), before);

        // Undo once brings the curve back; another undo takes it away.
        app.undo();
        assert_eq!(app.session.as_ref().unwrap().pis()[2].radius, Some(30.0));
        app.undo();
        assert_eq!(app.session.as_ref().unwrap().pis()[2].radius, None);
        assert!(!app.dirty, "two undos are back at the saved alignment");
        assert_eq!(tree(&app.project.dir), before);
    }

    #[test]
    fn a_typed_radius_that_does_not_fit_is_shown_and_changes_nothing() {
        let mut app = straight_app("plan-curve-too-big");
        let before = tree(&app.project.dir);
        app.selected_pi = Some(2);
        assert!(!app.add_curve_with_radius(Some(10_000.0)));
        assert!(app.plan_error.as_deref().unwrap().contains("too large"), "{:?}", app.plan_error);
        assert_eq!(app.session.as_ref().unwrap().pis()[2].radius, None);
        assert!(!app.dirty);
        assert_eq!(tree(&app.project.dir), before);
    }

    #[test]
    fn a_blank_radius_uses_the_largest_candidate_that_fits() {
        let project = temp("plan-curve-default");
        let data = long();
        project.save_alignment(&data).unwrap();
        let view = AlignmentView::build(&project, "Main", None).unwrap();
        let mut app = app_for(view, data, project);
        app.selected_pi = Some(1);
        assert!(app.add_curve_with_radius(None), "{:?}", app.plan_error);
        // 1000 m needs a 1000 m tangent on each 700 m leg; 500 m fits.
        assert_eq!(app.session.as_ref().unwrap().pis()[1].radius, Some(500.0));
    }

    #[test]
    fn plan_table_edits_are_single_undo_steps_and_never_write_the_project() {
        use crate::plan_table::{element_roles, PlanEdit, Role};
        let mut app = straight_app("plan-table-edits");
        let before = tree(&app.project.dir);
        app.selected_pi = Some(2);
        assert!(app.add_curve_with_radius(Some(20.0)));
        let kinds: Vec<_> = app.view.elements.iter().map(|r| r.kind).collect();
        let roles = element_roles(app.session.as_ref().unwrap().pis(), &kinds).expect("roles match");
        assert!(roles.contains(&Some((2, Role::Curve))));

        // A radius typed in the table.
        assert!(app.apply_plan_edit(PlanEdit::Radius(2, 15.0)), "{:?}", app.plan_error);
        assert_eq!(app.session.as_ref().unwrap().pis()[2].radius, Some(15.0));
        // A spiral added to the curve that has none, and its length changed.
        assert!(app.apply_plan_edit(PlanEdit::Spiral(2, true, 6.0)), "{:?}", app.plan_error);
        assert_eq!(app.session.as_ref().unwrap().pis()[2].spiral_in, 6.0);
        let kinds: Vec<_> = app.view.elements.iter().map(|r| r.kind).collect();
        let roles = element_roles(app.session.as_ref().unwrap().pis(), &kinds).expect("roles match");
        assert!(roles.contains(&Some((2, Role::SpiralIn))));
        assert!(app.apply_plan_edit(PlanEdit::Spiral(2, true, 8.0)));
        // A PI moved by its N and E.
        assert!(app.apply_plan_edit(PlanEdit::Move(1, Point::new(2.0, 50.0))), "{:?}", app.plan_error);
        assert!(app.dirty);
        assert_eq!(tree(&app.project.dir), before, "a table edit wrote the project");

        // One undo each, newest first.
        app.undo();
        assert_eq!(app.session.as_ref().unwrap().pis()[1].point, Point::new(0.0, 50.0));
        app.undo();
        assert_eq!(app.session.as_ref().unwrap().pis()[2].spiral_in, 6.0);
        app.undo();
        assert_eq!(app.session.as_ref().unwrap().pis()[2].spiral_in, 0.0);
        app.undo();
        assert_eq!(app.session.as_ref().unwrap().pis()[2].radius, Some(20.0));
    }

    #[test]
    fn plan_table_refusals_say_why_and_change_nothing() {
        use crate::plan_table::PlanEdit;
        let mut app = straight_app("plan-table-refusals");
        // A spiral on a PI with no curve.
        assert!(!app.apply_plan_edit(PlanEdit::Spiral(2, true, 5.0)));
        assert!(app.plan_error.as_deref().unwrap().contains("no curve"), "{:?}", app.plan_error);
        assert!(!app.dirty);
        // A radius on an end.
        assert!(!app.apply_plan_edit(PlanEdit::Radius(0, 10.0)));
        assert!(app.plan_error.as_deref().unwrap().contains("ends"));
        // A radius too large for its legs.
        assert!(!app.apply_plan_edit(PlanEdit::Radius(2, 10_000.0)));
        assert!(app.plan_error.as_deref().unwrap().contains("too large"), "{:?}", app.plan_error);
        assert_eq!(app.session.as_ref().unwrap().pis()[2].radius, None);
        assert!(!app.dirty);
    }

    #[test]
    fn the_add_curve_ask_reads_a_blank_or_one_radius() {
        assert_eq!(PlanCurveAsk::default().value(), Ok(None));
        assert_eq!(PlanCurveAsk { radius: " 25 ".into() }.value(), Ok(Some(25.0)));
        assert!(PlanCurveAsk { radius: "abc".into() }.value().unwrap_err().contains("not a number"));
        assert!(PlanCurveAsk { radius: "0".into() }.value().unwrap_err().contains("above 0"));
        assert!(PlanCurveAsk { radius: "-2".into() }.value().unwrap_err().contains("above 0"));
    }

    /// End-to-end on a fresh Cad_Test copy: every 11th Ave alignment opens
    /// the way the window opens it, a PI is moved, Save's review writes and
    /// Restore puts the files back byte for byte, checking the project files
    /// after each step.
    ///
    /// Ignored: reads the user's project (a copy) and takes minutes. Run it
    /// through `tools/editor_e2e.py`, which makes the copy and prints the
    /// table.
    #[test]
    #[ignore = "reads CIVIL_E2E_PROJECT; run with tools/editor_e2e.py"]
    fn editor_e2e_every_alignment_opens_edits_saves_and_restores() {
        let dir = e2e_project_dir();
        let names = e2e_names();
        assert!(!names.is_empty(), "CIVIL_E2E_NAMES listed no alignments");
        let mut failed = Vec::new();
        for name in &names {
            let row = e2e_one(&dir, name);
            if !row.note.is_empty() {
                failed.push(row.name.clone());
            }
            println!("{}", row.line());
        }
        assert!(failed.is_empty(), "{} of {} alignment(s) failed: {}", failed.len(), names.len(), failed.join(", "));
    }

    /// The OCS redraw check's save: one alignment, opened and edited, then
    /// Saved with nothing after it, so the plugin's history watcher sees a
    /// new entry while the drawing is followed.
    ///
    /// Ignored: run it through `tools/editor_e2e.py`, which sets up
    /// the isolated OCS instance and checks the redraw and one undo.
    #[test]
    #[ignore = "reads CIVIL_E2E_PROJECT; run with tools/editor_e2e.py"]
    fn editor_e2e_one_save_for_the_ocs_redraw() {
        let dir = e2e_project_dir();
        let name = std::env::var("CIVIL_E2E_ALIGNMENT").expect("CIVIL_E2E_ALIGNMENT");
        let (mut app, opening, edit) = e2e_open_and_edit(&dir, &name).unwrap_or_else(|e| panic!("{name}: {e}"));
        let saves_before: Vec<String> = history::saves(&app.project).into_iter().map(|s| s.id).collect();
        assert!(app.open_save(), "the review opens: {opening}, {edit}");
        app.finish_save(Decision::Save);
        assert!(app.save.is_none(), "the save was refused: {:?}", app.save.as_ref().and_then(|s| s.dialog.error.clone()));
        let save_id = e2e_new_save_id(&app, &name, &saves_before).expect("the save recorded history");
        let stored = app.project.alignment(&name).expect("the save reads back");
        println!("E2E-SAVE|{name}|ok|{save_id}|{}", stored.coord_geom.len());
    }

    /// Move one PVI of the shown design profile up by `delta`, picking one
    /// whose new elevation stays inside the profile's own range: the drawn
    /// view's automatic datum and top are then unchanged, so its entity
    /// counts and vertex stations stay put, which the OCS check relies on to
    /// tell a redraw from a duplicate. Returns the index and the old and new
    /// elevations.
    fn e2e_move_profile_pvi(app: &mut EditorApp, delta: f64) -> Option<(usize, f64, f64)> {
        let pane = app.profile.as_mut()?;
        let pvis = pane.edit_session()?.pvis().to_vec();
        if pvis.len() < 2 {
            return None;
        }
        let lo = pvis.iter().map(|p| p.elevation).fold(f64::INFINITY, f64::min);
        let hi = pvis.iter().map(|p| p.elevation).fold(f64::NEG_INFINITY, f64::max);
        // The middle of the view first: it is certainly inside the grid.
        let middle = pvis.len() / 2;
        let mut order: Vec<usize> = (0..pvis.len()).collect();
        order.sort_by_key(|&index| index.abs_diff(middle));
        for index in order {
            let from = pvis[index].elevation;
            // Keep the profile's minimum and maximum where they are.
            if from <= lo + 1e-9 || from + delta > hi - 1e-9 {
                continue;
            }
            if pane.set_elevation(index, from + delta) {
                return Some((index, from, from + delta));
            }
        }
        None
    }

    /// The OCS redraw check's profile save: the alignment is opened with its
    /// profile pane shown, one PVI is moved without changing the view's
    /// frame, and the profile is Saved through the review, so the plugin's
    /// watcher sees a profile save while the view is drawn.
    ///
    /// Ignored: run it through `tools/editor_e2e.py`, which checks the
    /// view's redraw, its tags, no duplicates and one undo.
    #[test]
    #[ignore = "reads CIVIL_E2E_PROJECT; run with tools/editor_e2e.py"]
    fn editor_e2e_one_profile_save_for_the_ocs_redraw() {
        let dir = e2e_project_dir();
        let name = std::env::var("CIVIL_E2E_ALIGNMENT").expect("CIVIL_E2E_ALIGNMENT");
        let (mut app, opening) = e2e_open(&dir, &name).unwrap_or_else(|e| panic!("{name}: {e}"));
        app.set_mode(ViewMode::Profile);
        assert!(
            app.profile.as_ref().is_some_and(|pane| pane.edit_session().is_some()),
            "the design profile opens for editing ({opening})"
        );
        let profile = app.profile.as_ref().and_then(ProfilePane::shown).expect("a design profile is shown").to_owned();
        let saves_before: Vec<String> = history::saves(&app.project).into_iter().map(|s| s.id).collect();
        let (index, from, to) = e2e_move_profile_pvi(&mut app, 0.3).expect("a PVI takes the move");
        assert!(app.profile.as_ref().is_some_and(ProfilePane::has_unsaved), "the move is an edit to save");
        assert!(app.open_profile_save(), "the profile review opens");
        let title = format!("Save profile '{profile}'?");
        assert_eq!(app.profile_save.as_ref().unwrap().dialog.title, title);
        app.finish_profile_save(profile_save_view::Decision::Save);
        if let Some(state) = &app.profile_save {
            panic!("the profile save was refused: {:?}", state.dialog.error);
        }
        assert!(!app.profile.as_ref().unwrap().has_unsaved(), "the saved profile reopens clean");
        let save_id = e2e_new_save_id(&app, &name, &saves_before).expect("the profile save recorded history");
        println!("E2E-PSAVE|{name}|{profile}|{index}|{from}|{to}|{save_id}");
    }

    /// The OCS redraw check's Restore: the save named in
    /// `CIVIL_E2E_RESTORE_SAVE` is put back through the window's Restore
    /// list, so the watcher sees the restore's own save entry and must
    /// redraw both the alignment and the drawn profile view.
    ///
    /// Ignored: run it through `tools/editor_e2e.py`.
    #[test]
    #[ignore = "reads CIVIL_E2E_PROJECT; run with tools/editor_e2e.py"]
    fn editor_e2e_one_restore_for_the_ocs_redraw() {
        let dir = e2e_project_dir();
        let name = std::env::var("CIVIL_E2E_ALIGNMENT").expect("CIVIL_E2E_ALIGNMENT");
        let save_id = std::env::var("CIVIL_E2E_RESTORE_SAVE").expect("CIVIL_E2E_RESTORE_SAVE");
        let (mut app, _opening) = e2e_open(&dir, &name).unwrap_or_else(|e| panic!("{name}: {e}"));
        app.open_restore();
        let state = app.restore.as_ref().expect("the Restore list opens");
        let RestoreStep::List(listed) = &state.step else { panic!("the Restore window is not a list") };
        assert!(listed.iter().any(|save| save.id == save_id), "the save '{save_id}' is not in the Restore list");
        app.pick_restore(&save_id);
        assert!(
            matches!(app.restore.as_ref().map(|state| &state.step), Some(RestoreStep::Preview(_))),
            "the save's preview opens"
        );
        app.finish_restore();
        if let Some(state) = &app.restore {
            assert!(state.error.is_none(), "the restore was refused: {:?}", state.error);
        }
        assert!(
            app.save_notice
                .as_ref()
                .is_some_and(|notice| notice.lines.iter().any(|line| line.text.starts_with("Back to before"))),
            "the restore is not a notice"
        );
        println!("E2E-RESTORE|{name}|{save_id}|ok");
    }

    /// The OCS redraw check's Delete: the window's Delete tool removes the
    /// alignment through a version-history save, so the plugin's watcher
    /// erases its drawing entities with no command typed.
    ///
    /// Ignored: reads CIVIL_E2E_PROJECT; run it through
    /// `tools/check_item18_delete.py`, which sets up the isolated OCS
    /// instance and checks the drawing.
    #[test]
    #[ignore = "reads CIVIL_E2E_PROJECT; run with tools/check_item18_delete.py"]
    fn editor_e2e_one_delete_for_the_ocs_redraw() {
        let dir = e2e_project_dir();
        let name = std::env::var("CIVIL_E2E_ALIGNMENT").expect("CIVIL_E2E_ALIGNMENT");
        let (mut app, _opening) = e2e_open(&dir, &name).unwrap_or_else(|e| panic!("{name}: {e}"));
        app.open_delete();
        assert!(
            matches!(app.delete.as_ref().map(|state| &state.step), Some(DeleteStep::Confirm(_))),
            "a clean window goes straight to the confirmation"
        );
        app.click_delete(DeleteClick::Delete);
        assert!(app.delete.is_none(), "the delete finished");
        assert!(app.project.alignment(&name).is_err(), "the alignment is gone from the project");
        let bin = app.project.dir.join("align").join("deleted");
        let kept = bin.join(format!("{}.json", civil_engine::names::file_stem(&name)));
        assert!(kept.exists(), "the file is kept at {}", kept.display());
        println!("E2E-DELETE|{name}|ok|{}", bin.display());
    }

    /// The window's Rename for the OCS redraw check: renames the alignment
    /// (and then its first design profile) through the model, the same
    /// `open_rename`/`finish_rename` the buttons run. The drawing is checked
    /// by `tools/check_item21_rename.py`, with an OCS following the project.
    #[test]
    #[ignore = "reads CIVIL_E2E_PROJECT; run with tools/check_item21_rename.py"]
    fn editor_e2e_one_rename_for_the_ocs_redraw() {
        let dir = e2e_project_dir();
        let name = std::env::var("CIVIL_E2E_ALIGNMENT").expect("CIVIL_E2E_ALIGNMENT");
        let new = std::env::var("CIVIL_E2E_NEW_NAME").expect("CIVIL_E2E_NEW_NAME");
        let (mut app, _opening) = e2e_open(&dir, &name).unwrap_or_else(|e| panic!("{name}: {e}"));
        app.open_rename(RenameKind::Alignment);
        assert!(app.rename.is_some(), "a clean window goes straight to the name box");
        app.rename.as_mut().unwrap().text = new.clone();
        app.finish_rename();
        assert!(app.rename.is_none(), "the rename finished");
        assert!(app.project.alignment(&name).is_err(), "the old name is gone from the project");
        assert!(app.project.alignment(&new).is_ok(), "the new name is in the project");
        assert_eq!(app.view.name, new, "the window moved to the new name");
        let save = history::saves(&app.project).remove(0);
        println!("E2E-RENAME|{name}|{new}|{}|{:?}", save.id, save.renamed);
    }

    /// The rect of a painted text in a headless frame's output.
    fn painted(output: &egui::FullOutput, text: &str) -> Option<egui::Rect> {
        fn find(shape: &egui::Shape, text: &str) -> Option<egui::Rect> {
            match shape {
                egui::Shape::Text(shape) if shape.galley.text() == text => Some(egui::Rect::from_min_size(shape.pos, shape.galley.size())),
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, text)),
                _ => None,
            }
        }
        output.shapes.iter().find_map(|clipped| find(&clipped.shape, text))
    }

    /// Batch 12 (B25): the count line and the two button names.
    #[test]
    fn the_warnings_count_and_the_button_names_read_plainly() {
        assert_eq!(warnings_count(1), "1 warning");
        assert_eq!(warnings_count(2), "2 warnings");
        assert_eq!(warnings_count(11), "11 warnings");
        assert_eq!(SWITCH_LABEL, "Switch to This Alignment");
        assert_eq!(REBUILD_LABEL, "Rebuild Curves (keeps the straights)…", "it opens a preview first, and promises no curve count");
    }

    /// The plan's side column: Background alignment with its Switch button,
    /// Layers, then the geometry warnings right under the layers list and
    /// above the PI tools.
    #[test]
    fn the_geometry_warnings_sit_under_the_layers_list() {
        let mut app = straight_app("plan-warnings-place");
        let ctx = egui::Context::default();
        let input = RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(268.0, 900.0))), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| app.plan_side_panel(ui));
        output.textures_delta.clear();
        let switch = painted(&output, SWITCH_LABEL).expect("the Switch to This Alignment button");
        let layers = painted(&output, "Layers").expect("the Layers heading");
        let last_layer = painted(&output, "Other alignments").expect("the last layer tick");
        let warnings = painted(&output, "Geometry warnings").expect("the Geometry warnings heading");
        assert!(painted(&output, "Edit this").is_none());
        assert!(switch.bottom() <= layers.top() && layers.bottom() <= last_layer.top(), "{switch:?} {layers:?} {last_layer:?}");
        assert!(last_layer.bottom() <= warnings.top(), "the warnings are under the layers list: {last_layer:?} {warnings:?}");
        // Nothing of the tools is between the layers and the warnings.
        if let Some(tools) = painted(&output, "PI tools") {
            assert!(warnings.bottom() <= tools.top(), "the warnings are above the tools: {warnings:?} {tools:?}");
        }
    }
}
