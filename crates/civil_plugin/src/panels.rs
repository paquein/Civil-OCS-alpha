//! Civil-OCS dock panels (API 14): lists of the project's alignments,
//! profiles, surfaces and corridors (and, through [`crate::inventory`],
//! everything else the project holds), and the properties of the Civil-OCS
//! object selected in the drawing.
//!
//! API 14 panels are declarative: a [`PanelDef`] of controls the host renders
//! as a dockable palette, updated with `update_panel` and shown or hidden
//! with `toggle_panel`. The panels only read the project folder; nothing new
//! is stored in the drawing. The drawing supplies one thing, the selected
//! entity's `CIVIL` tag (`Tag::read`), exactly as the other commands find
//! what they drew.
//!
//! Each list sits in its own `Fields` section, which the host draws as an
//! arrow button over its children and starts collapsed: a project with many
//! objects opens on a short list of titles, and the host remembers which
//! sections were opened for the session (`collapsed_sections`, untouched by
//! `update_panel`). A `Fields` child that is not a field falls through to the
//! ordinary control view, so a `Table` inside the section renders and updates
//! exactly like a top-level one, by its own id.
//!
//! The host reports a click on a table row as nothing at all: a table cell is
//! a text input, so the only table events are an edited cell, an added row
//! and a removed row (`PanelAction`, actions `cell_change`, `add_row`,
//! `remove_row`). Those are reverted from the cached values, which keeps the
//! tables effectively read-only. A button is the only control that can run
//! an action; its action may name a command (`RD_PANELS REFRESH`).
//!
//! `SelectionChanged` arrives in `on_notification`, which has no [`HostApi`].
//! The plugin keeps the thread-safe `plugin_request_sender` from `on_load`
//! and reads the selected handles' records and updates the panel through it;
//! the host serves those requests at its next message boundary.
//!
//! Those requests block until the host serves them, and the runner delivers
//! notifications on its only thread. A blocking request there deadlocks with
//! a command dispatch for a different tab: the host defers requests that name
//! another tab (`process/v4.rs`, the nested-request branch) and waits for the
//! runner, which waits for the host. `PluginRequestSender` is `Send + Sync`
//! and documented for worker threads, so every request from the notification
//! path goes through a worker thread instead; the runner stays free and the
//! deferred request is served at the host's next drain.
//!
//! A request already in flight when the bound tab closes never returns, and
//! that one stuck send would stop the single worker for good. So the worker
//! checks the binding before a job sends and before the reads it can stop
//! between; a history redraw makes many requests and cannot be interrupted.
//! A rebind that follows a close, or that moves to another tab (the stuck
//! request then belongs to a tab whose close is no longer ours), replaces the
//! worker rather than trust the old one (see [`Panels::rebind`]).
//!
//! The same worker also watches the bound drawing's project version history
//! (`<project>/history`): the host does not signal a save made by the separate
//! alignment editor, so a poll of that folder redraws the saved alignments
//! (see [`crate::history_watch`]). Those writes run on the worker for the same
//! reason as the panel reads, follow the same binding, and never dispatch a
//! command.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::corridor::CorridorData;
use civil_engine::corridor_state::CorridorState;
use civil_engine::surface_state::SurfaceState;
use civil_engine::names::find_stored;
use civil_engine::profile::{ProfileData, Source};
use civil_engine::surface::{Definition, SurfaceData};
use ocs_plugin_api::dialog::{DialogControl, DialogValue, PanelDef};
use ocs_plugin_api::host::{Handle, HostApi, HostNotification, PluginRequestSender};
use ocs_plugin_api::ipc::protocol::{PluginRequest, PluginResponse};

use crate::draw::{self, Tag};
use crate::drawn::{self, Drawn};
use crate::history_watch;
use crate::inventory;
use crate::project::{self, Project, Settings};
use crate::pview::ProfileView;

pub const PROJECT_PANEL_ID: &str = "civil_project";
pub const PROJECT_PANEL_TITLE: &str = "Project Browser";
pub const PROPERTIES_PANEL_ID: &str = "civil_properties";
pub const PROPERTIES_PANEL_TITLE: &str = "Civil Properties";

/// Control ids inside the project panel.
const PROJECT_FIELD: &str = "project";
/// The header's **Project…** button.
const PROJECT_BUTTON: &str = "project_open";
/// The project panel's update status strip (F2.2).
const UPDATES_FIELD: &str = "updates";
/// What the Project field reads with no project open (A10). The header's
/// **Project…** button beside it is the way in; nothing here is typed.
const NO_PROJECT_OPEN: &str = "No project open";
/// The first line of every section while no project is open: its buttons
/// are live (the host cannot hide them) and each opens the Project dialog.
const OPEN_A_PROJECT_FIRST: &str = "Open a project first.";
/// The Updates strip with no project: there is nothing to be out of date.
const NO_UPDATES: &str = "—";

/// The status strip: the auto rebuild switch and what is out of date.
pub fn updates_text(paused: bool, corridors: usize, surfaces: usize) -> String {
    let stale = match (corridors, surfaces) {
        (0, 0) => "everything up to date".to_owned(),
        (c, 0) => format!("{} out of date", plural(c, "corridor")),
        (0, s) => format!("{} out of date", plural(s, "surface")),
        (c, s) => format!("{} and {} out of date", plural(c, "corridor"), plural(s, "surface")),
    };
    if paused && corridors + surfaces == 0 {
        format!("PAUSED · {stale}")
    } else if paused {
        format!("PAUSED · {stale} · Resume rebuilds them")
    } else {
        format!("Auto rebuild on · {stale}")
    }
}
pub(crate) const ALIGNMENTS_TABLE: &str = "alignments";
const PROFILES_TABLE: &str = "profiles";
const SURFACES_TABLE: &str = "surfaces";
const CORRIDORS_TABLE: &str = "corridors";
/// The collapsible section around each table. The host keeps each section's
/// open/closed state (`collapsed_sections`) for the session.
const ALIGNMENTS_SECTION: &str = "section_alignments";
const PROFILES_SECTION: &str = "section_profiles";
const SURFACES_SECTION: &str = "section_surfaces";
const CORRIDORS_SECTION: &str = "section_corridors";
/// Control id inside the properties panel.
const PROPERTIES_TABLE: &str = "properties";

/// The command that shows, hides and refreshes both panels.
pub const COMMAND: &str = "RD_PANELS";

/// Which dock panel a panel command acts on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    /// The Civil-OCS project panel (`RD_PANELCIVIL`).
    Project,
    /// The Civil Properties panel (`RD_PANELPROPS`).
    Properties,
    /// Both panels together (`RD_PANELS`).
    Both,
}

/// The `CIVIL` tag kinds the properties panel describes: a profile's own
/// lines in a view (`PROFILE`) show that profile; the view's frame still
/// shows the view (`PVIEW`). A sample line group's lines and labels
/// (`SAMP`) and its section views (`SVIEW`) show the group.
const SHOWN_KINDS: [&str; 7] = ["ALIGN", "PVIEW", "PROFILE", "SURF", "CORR", "SAMP", "SVIEW"];

/// At most this many selected entities have their `CIVIL` record read per
/// selection change: a selection can hold thousands of entities, and the
/// first Civil-OCS object among them is the one the properties panel shows.
const MAX_PROBES: usize = 64;

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| (*s).to_string()).collect()
}

fn shown_kind(tag: &Tag) -> bool {
    SHOWN_KINDS.contains(&tag.kind.as_str())
}

/// One type's table and buttons as a section that starts collapsed: a
/// `Fields` group's header is a button (arrow + title) that opens and closes
/// its children, and the host keeps that open/closed state for the session.
/// A table nested in the group renders and updates like a top-level one, and
/// a section nested in it renders as its own foldable group.
pub(crate) fn section(section_id: &str, title: &str, controls: Vec<DialogControl>) -> DialogControl {
    DialogControl::Fields {
        id: section_id.into(),
        title: Some(title.into()),
        controls,
        collapsed: true,
    }
}

/// A read-only table with no label (the section's title names it): the
/// project folder is the master copy.
pub(crate) fn table(id: &str, headers: &[&str]) -> DialogControl {
    DialogControl::Table { id: id.into(), label: None, headers: strings(headers), rows: Vec::new(), allow_add: false, allow_delete: false }
}

/// How many rows a kind with a drawn tick shows (alignments, surfaces,
/// corridors). The panel's controls are fixed when it registers (a new
/// registration would reset every section's open/closed state), so each
/// kind has this many rows, the unused ones hidden. More objects than that:
/// the last row says so and the Draw / Remove dialogs list them all.
pub(crate) const DRAWN_SLOTS: usize = 150;
/// The tick box's two faces. They are two buttons of one fixed width, one
/// shown at a time: the host's own check box sits in the value cell of its
/// two-cell grid row, behind a 118 px name cell that would stay blank and
/// push the names off the left edge (seen in OCS v2026.48, 2026-11-29).
/// The glyphs come from the system's fonts, as the host's own ✓ does.
const TICK_ON: &str = "☑";
const TICK_OFF: &str = "☐";
const TICK_WIDTH: f32 = 22.0;
/// The kinds with a drawn tick per row: (table id, noun). Profiles are
/// drawn in their profile views, so their table stays.
const DRAWN_KINDS: [(&str, &str); 3] = [(ALIGNMENTS_TABLE, "alignment"), (SURFACES_TABLE, "surface"), (CORRIDORS_TABLE, "corridor")];

/// The ticks the user changed and has not applied yet: per kind's table id,
/// the row's line (it starts with the object's name) and whether it is to be
/// drawn. Kept in the plugin, since the tick boxes are ours, not the host's.
type PendingTicks = HashMap<String, HashMap<String, bool>>;

fn slot_text_id(table: &str, i: usize) -> String {
    format!("{table}_row{i}")
}
/// The ticked face of row `i`'s box (shown while the row is to be drawn).
fn slot_on_id(table: &str, i: usize) -> String {
    format!("{table}_on{i}")
}
/// The empty face of row `i`'s box.
fn slot_off_id(table: &str, i: usize) -> String {
    format!("{table}_off{i}")
}
fn summary_id(table: &str) -> String {
    format!("{table}_drawn_summary")
}
fn tick_all_id(table: &str) -> String {
    format!("{table}_tick_all")
}
fn tick_none_id(table: &str) -> String {
    format!("{table}_tick_none")
}
fn apply_id(table: &str) -> String {
    format!("{table}_apply_drawn")
}

/// What a press on one of the tick controls asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Tick {
    /// Row `0`: to be drawn (`true`) or not.
    Row(usize, bool),
    /// Every row: to be drawn or not.
    All(bool),
}

/// The kind's table and the tick a button id stands for, when it is one of
/// the tick controls.
fn tick_of(id: &str) -> Option<(&'static str, Tick)> {
    DRAWN_KINDS.iter().find_map(|&(table, _)| {
        let rest = id.strip_prefix(table)?.strip_prefix('_')?;
        let row = |r: &str| r.parse::<usize>().ok().filter(|i| *i < DRAWN_SLOTS);
        let tick = match rest {
            "tick_all" => Tick::All(true),
            "tick_none" => Tick::All(false),
            // A press on the ticked face unticks, and the other way round.
            _ => match (rest.strip_prefix("on").and_then(row), rest.strip_prefix("off").and_then(row)) {
                (Some(i), _) => Tick::Row(i, false),
                (_, Some(i)) => Tick::Row(i, true),
                _ => return None,
            },
        };
        Some((table, tick))
    })
}

/// A kind's check list in place of its table (user, 2026-11-26: "a lot of
/// alignments … that I can draw or not … needs to allow batch"; 2026-11-29:
/// the dropdown rows were not neat): one line saying how many are drawn and
/// what is waiting, Tick All / Untick All / Apply, then one row per object:
/// a tick box and the object's line, name first and whole. A tick changes
/// nothing in the drawing (OCS gives a panel press no access to it); Apply
/// runs `RD_PANELS DRAWN <table>`, which draws or removes every changed one.
fn drawn_rows(table: &str) -> Vec<DialogControl> {
    let button = |id: String, label: &str, action: Option<String>, width: Option<f32>| DialogControl::Button { id, label: label.into(), action, align_h: None, width };
    let mut out = vec![
        DialogControl::Label { id: summary_id(table), text: String::new(), align_h: None },
        DialogControl::Row {
            controls: vec![
                button(tick_all_id(table), "Tick All", None, None),
                button(tick_none_id(table), "Untick All", None, None),
                button(apply_id(table), "Apply", Some(format!("{COMMAND} DRAWN {table}")), None),
            ],
            align_h: None,
            align_v: None,
        },
    ];
    for i in 0..DRAWN_SLOTS {
        out.push(DialogControl::Row {
            controls: vec![
                button(slot_on_id(table, i), TICK_ON, None, Some(TICK_WIDTH)),
                button(slot_off_id(table, i), TICK_OFF, None, Some(TICK_WIDTH)),
                DialogControl::Label { id: slot_text_id(table, i), text: String::new(), align_h: None },
            ],
            align_h: None,
            align_v: None,
        });
    }
    out
}

/// One row's line: the name, then what the kind's other columns say, each
/// readable without a heading; the last column (Drawn) is the tick.
fn slot_line(table: &str, row: &[String]) -> String {
    let cell = |i: usize| row.get(i).map(|c| c.trim()).filter(|c| !c.is_empty());
    let mut parts: Vec<String> = cell(0).map(String::from).into_iter().collect();
    // A status is said only when it asks for something (OUT OF DATE).
    let problem = |parts: &mut Vec<String>, i: usize| parts.extend(cell(i).filter(|c| !c.eq_ignore_ascii_case("Up to date")).map(String::from));
    let add = |parts: &mut Vec<String>, i: usize, before: &str, after: &str| parts.extend(cell(i).map(|c| format!("{before}{c}{after}")));
    match table {
        // Name, type, length, stations.
        ALIGNMENTS_TABLE => {
            add(&mut parts, 1, "", "");
            add(&mut parts, 2, "", " m");
            add(&mut parts, 3, "", "");
        }
        // Name, definition, vertices, triangles, elevations, status.
        SURFACES_TABLE => {
            add(&mut parts, 1, "", "");
            add(&mut parts, 3, "", " triangles");
            parts.extend(cell(4).map(|c| format!("elev. {} m", c.replace(" to ", "–"))));
            problem(&mut parts, 5);
        }
        // Name, alignment, profile, assembly, status (A20): the row
        // reads `name · assembly · profile · state`. The alignment is
        // said (`on X`) only when it is not the corridor's own name, which
        // it is for a corridor that was not given one. The state is always
        // said: a corridor is the kind a save elsewhere puts out of date,
        // so `Up to date` is a fact worth a glance here. It is the table's
        // own status cell, worded as Civil Properties' Status row words it.
        _ => {
            parts.extend(cell(1).filter(|a| !cell(0).is_some_and(|n| n.eq_ignore_ascii_case(a))).map(|a| format!("on {a}")));
            add(&mut parts, 3, "", "");
            add(&mut parts, 2, "", "");
            add(&mut parts, 4, "", "");
        }
    }
    parts.join("  ·  ")
}

/// The rows' values from the kinds' table rows (taken out of the values:
/// the panel has no such table): each row's line and its box ticked when
/// the object is drawn, the rows past the objects hidden. These are the
/// values as the drawing is; [`show_pending`] lays the user's unapplied
/// ticks over them.
fn fill_drawn_rows(values: &mut HashMap<String, DialogValue>) {
    for (table, noun) in DRAWN_KINDS {
        // The table is not on the panel any more: a value for it would
        // make OCS refuse a read back ("stale table_values state id").
        let rows = match values.remove(table) {
            Some(DialogValue::Table(rows)) => rows,
            _ => Vec::new(),
        };
        for i in 0..DRAWN_SLOTS {
            let shown = i < rows.len();
            let more = shown && i + 1 == DRAWN_SLOTS && rows.len() > DRAWN_SLOTS;
            let on = shown && !more && rows[i].last().is_some_and(|c| !c.trim().is_empty());
            let line = match (shown, more) {
                (false, _) => String::new(),
                (true, true) => format!("{} more {noun}s: use the Draw and Remove from Drawing buttons", rows.len() - i),
                (true, false) => slot_line(table, &rows[i]),
            };
            values.insert(slot_text_id(table, i), DialogValue::Text(line));
            values.insert(format!("{}:visible", slot_text_id(table, i)), DialogValue::Visible(shown));
            values.insert(format!("{}:visible", slot_on_id(table, i)), DialogValue::Visible(on));
            values.insert(format!("{}:visible", slot_off_id(table, i)), DialogValue::Visible(shown && !more && !on));
        }
        // No pending ticks yet: the summary and the buttons as the drawing is.
        show_pending_of(table, noun, values, &HashMap::new());
    }
}

/// The rows of `table` as `values` (from [`fill_drawn_rows`], without any
/// pending tick) has them: each object's line and whether it is drawn.
fn drawn_slots_of(table: &str, values: &HashMap<String, DialogValue>) -> Vec<(String, bool)> {
    let visible = |id: String| values.get(&format!("{id}:visible")) == Some(&DialogValue::Visible(true));
    (0..DRAWN_SLOTS)
        .filter_map(|i| {
            let (on, off) = (visible(slot_on_id(table, i)), visible(slot_off_id(table, i)));
            match values.get(&slot_text_id(table, i)) {
                // The "n more" row has no box.
                Some(DialogValue::Text(line)) if on || off => Some((line.clone(), on)),
                _ => None,
            }
        })
        .collect()
}

/// Lay the pending ticks of one kind over its rows in `values`: the boxes,
/// "← draw" / "← remove" after a changed row's line (short: a long line
/// wraps), the summary
/// line, and Apply live only when something is waiting.
/// The check lists' help line (A22), after the count.
const TICK_HELP: &str = "Tick to show in the drawing, then Apply.";

fn show_pending_of(table: &str, noun: &str, values: &mut HashMap<String, DialogValue>, pending: &HashMap<String, bool>) {
    let slots = drawn_slots_of(table, values);
    let (mut drawn, mut to_draw, mut to_remove) = (0, 0, 0);
    // A box's slot index is its place among the rows with a box, which are
    // the first ones (only the last slot can be the "n more" row).
    for (i, (line, on)) in slots.iter().enumerate() {
        let want = pending.get(line).copied().unwrap_or(*on);
        drawn += usize::from(*on);
        let note = match (*on, want) {
            (false, true) => {
                to_draw += 1;
                "      ← draw"
            }
            (true, false) => {
                to_remove += 1;
                "      ← remove"
            }
            _ => "",
        };
        values.insert(slot_text_id(table, i), DialogValue::Text(format!("{line}{note}")));
        values.insert(format!("{}:visible", slot_on_id(table, i)), DialogValue::Visible(want));
        values.insert(format!("{}:visible", slot_off_id(table, i)), DialogValue::Visible(!want));
    }
    let no_project = values.get(PROJECT_FIELD) == Some(&DialogValue::Text(NO_PROJECT_OPEN.into()));
    let summary = if no_project {
        OPEN_A_PROJECT_FIRST.to_string()
    } else if slots.is_empty() {
        format!("No {noun}s in this project yet.")
    } else if to_draw + to_remove == 0 {
        format!("{drawn} of {} drawn.  {TICK_HELP}", slots.len())
    } else {
        let mut waiting = Vec::new();
        if to_draw > 0 {
            waiting.push(format!("{to_draw} to draw"));
        }
        if to_remove > 0 {
            // "Remove" alone could read as deleting the object.
            waiting.push(format!("{to_remove} to remove from the drawing"));
        }
        format!("{drawn} of {} drawn.  Waiting for Apply: {}.", slots.len(), waiting.join(", "))
    };
    values.insert(summary_id(table), DialogValue::Text(summary));
    for id in [tick_all_id(table), tick_none_id(table), apply_id(table)] {
        values.insert(format!("{id}:visible"), DialogValue::Visible(!slots.is_empty()));
    }
    values.insert(format!("{}:enabled", apply_id(table)), DialogValue::Enabled(to_draw + to_remove > 0));
}

/// What the panel shows: `base` (the values as the drawing is) with the
/// pending ticks laid over. A pending tick whose row is gone or changed, or
/// that asks for what the drawing already has, is dropped.
fn show_pending(base: &HashMap<String, DialogValue>, pending: &mut PendingTicks) -> HashMap<String, DialogValue> {
    let mut values = base.clone();
    for (table, noun) in DRAWN_KINDS {
        let slots = drawn_slots_of(table, base);
        let of_table = pending.entry(table.to_string()).or_default();
        of_table.retain(|line, want| slots.iter().any(|(l, on)| l == line && on != want));
        show_pending_of(table, noun, &mut values, of_table);
    }
    values
}

/// Take a tick press into `pending`; the rows are `base`'s.
fn tick(base: &HashMap<String, DialogValue>, pending: &mut PendingTicks, table: &str, tick: Tick) {
    let slots = drawn_slots_of(table, base);
    let of_table = pending.entry(table.to_string()).or_default();
    match tick {
        Tick::Row(i, want) => {
            if let Some((line, _)) = slots.get(i) {
                of_table.insert(line.clone(), want);
            }
        }
        Tick::All(want) => slots.iter().for_each(|(line, _)| {
            of_table.insert(line.clone(), want);
        }),
    }
}

/// A row of buttons under a kind's table, each `(id suffix, label, command
/// line)`; the button ids are `<kind>_<suffix>`. API 14 tables cannot report
/// a row click, so each button runs a bare command (the ones the ribbon also
/// runs bare), which opens its own pick or dialog.
pub(crate) fn buttons(kind: &str, list: &[(&str, &str, &str)]) -> DialogControl {
    DialogControl::Row {
        controls: list
            .iter()
            .map(|(suffix, label, action)| DialogControl::Button {
                id: format!("{kind}_{suffix}"),
                label: (*label).into(),
                action: Some((*action).into()),
                align_h: None,
                width: None,
            })
            .collect(),
        align_h: None,
        align_v: None,
    }
}

/// A section with more sections folded inside it (one level: the host
/// renders and updates a nested table like a top-level one).
fn with_children(parent: DialogControl, title: &str, children: Vec<DialogControl>) -> DialogControl {
    match parent {
        DialogControl::Fields { id, mut controls, collapsed, .. } => {
            controls.extend(children);
            DialogControl::Fields { id, title: Some(title.into()), controls, collapsed }
        }
        other => other,
    }
}

/// A section that starts open: the three a road job lives in.
fn open(section: DialogControl) -> DialogControl {
    match section {
        DialogControl::Fields { id, title, controls, .. } => DialogControl::Fields { id, title, controls, collapsed: false },
        other => other,
    }
}

/// The destructive and housekeeping buttons of a kind, folded away at the
/// bottom of its section in a collapsed group titled `Manage <kind>s`
/// (A12: the host draws a nested group's bar like a top-level section's,
/// so the title says whose it is): Delete…,
/// Rename… and (for kinds drawn in plan) Remove from Drawing. Prospector
/// users look for them on the object; collapsed keeps them out of the first
/// view. The button ids are the ones they always had (`<kind>_delete`…).
fn manage(kind: &str, delete: &str, rename: &str, undraw: Option<&str>) -> DialogControl {
    let list: Vec<(&str, &str, &str)> =
        [Some(("delete", "Delete…", delete)), Some(("rename", "Rename…", rename)), undraw.map(|u| ("undraw", "Remove from Drawing", u))].into_iter().flatten().collect();
    section(&format!("{kind}_manage"), &format!("Manage {kind}s"), vec![buttons(kind, &list)])
}

/// The Project Browser: the project name, its update state with the
/// rebuild buttons and Refresh, the quick row, and then for each kind of
/// object the project holds a read-only table in its own section, in the
/// ribbon's order (2026-11-24 UX pass): ground data, then the road's steps
/// at the top level in the order they are built, then the site and its
/// utilities, quantities and sheets, reports, and the project's settings.
/// Surfaces, Alignments and Corridors start open. A section's first row is
/// its New…, Edit, Draw and one more button; Manage closes it.
pub fn project_panel() -> PanelDef {
    // A23 (user choice U3): 420 px. The alignment rows need about 330; at
    // 600 the panel took a quarter of a 2556 px screen.
    const PROJECT_PANEL_WIDTH: f32 = 420.0;
    let sections = vec![
        // Survey & Ground.
        inventory::survey_section(),
        with_children(inventory::points_section(), "Points", vec![inventory::point_groups_section(), inventory::desc_keys_section(), inventory::figures_section()]),
        open(section(
            SURFACES_SECTION,
            "Surfaces",
            [drawn_rows(SURFACES_TABLE), vec![
                buttons(
                    "surface",
                    &[("new", "Create Surface…", "RD_SURFCREATE"), ("draw", "Draw Surfaces", "RD_SURFDRAW"), ("style", "Surface Style…", "RD_SURFSTYLE"), ("rebuild", "Rebuild Surfaces", "RD_REBUILD SURFACES")],
                ),
                inventory::terrain_section(),
                manage("surface", "RD_SURFDELETE", "RD_SURFRENAME", Some("RD_SURFUNDRAW")),
            ]]
            .concat(),
        )),
        // Road Design, each step at the top level.
        open(section(
            ALIGNMENTS_SECTION,
            "Alignments",
            [drawn_rows(ALIGNMENTS_TABLE), vec![
                buttons("alignment", &[("new", "Draw by PIs…", "RD_ALIGNLAYOUT"), ("window", "Edit Alignment", "RD_ALIGNWINDOW"), ("draw", "Draw Alignments", "RD_ALIGNDRAW")]),
                manage("alignment", "RD_ALIGNDELETE", "RD_ALIGNRENAME", Some("RD_ALIGNUNDRAW")),
            ]]
            .concat(),
        )),
        section(
            PROFILES_SECTION,
            "Profiles and profile views",
            {
                let mut controls = vec![
                    table(PROFILES_TABLE, &["Alignment", "Profile", "Source", "PVIs", "Stations", "Drawn"]),
                    buttons(
                        "profile",
                        &[("surface", "Ground Profile from Surface…", "RD_PROFILESURF"), ("designer", "Design Profile", "RD_PROFILEDESIGN"), ("window", "Edit Profile", "RD_PROFWINDOW")],
                    ),
                ];
                controls.push(inventory::profile_views_section());
                controls.push(manage("profile", "RD_PROFILEDELETE", "RD_PROFRENAME", None));
                controls
            },
        ),
        inventory::superelevation_section(),
        inventory::assemblies_section(),
        open(section(
            CORRIDORS_SECTION,
            "Corridors",
            [drawn_rows(CORRIDORS_TABLE), vec![
                buttons(
                    "corridor",
                    &[("new", "Create Corridor…", "RD_CORRIDOR"), ("edit", "Edit Corridor", "RD_CORREDIT"), ("sections", "Section Viewer", "RD_SECTIONWINDOW"), ("rebuild", "Rebuild Corridors", "RD_REBUILD CORRIDORS")],
                ),
                buttons("corridor", &[("surface", "Corridor Surface…", "RD_CORRIDORSURF")]),
                manage("corridor", "RD_CORRDELETE", "RD_CORRIDORRENAME", Some("RD_CORRUNDRAW")),
            ]]
            .concat(),
        )),
        inventory::intersections_section(),
        with_children(inventory::sample_lines_section(), "Sample lines and section views", vec![inventory::section_views_section(), inventory::polysections_section()]),
        // Site & Utilities.
        with_children(inventory::gradings_section(), "Grading", vec![inventory::feature_lines_section(), inventory::feat_gradings_section()]),
        inventory::parcels_section(),
        inventory::pipenets_section(),
        inventory::rivers_section(),
        inventory::drainage_section(),
        // Quantities & Sheets.
        with_children(inventory::volume_tables_section(), "Quantities", vec![inventory::mass_hauls_section()]),
        with_children(inventory::view_frames_section(), "Sheets", vec![inventory::sheets_section()]),
        inventory::reports_section(),
        // The project's own settings, last.
        with_children(inventory::coordsys_section(), "Project settings", vec![inventory::imagery_section(), inventory::datarefs_section()]),
    ];
    let button = |id: &str, label: &str, action: String| DialogControl::Button { id: id.into(), label: label.into(), action: Some(action), align_h: None, width: None };
    sections.into_iter().fold(
        PanelDef::new(PROJECT_PANEL_ID, PROJECT_PANEL_TITLE)
            .with_width(PROJECT_PANEL_WIDTH)
            // A10: the Project dialog one press away, always: it is how a
            // project is opened with none open, and how it is switched.
            .with_control(DialogControl::Row {
                controls: vec![
                    DialogControl::Text { id: PROJECT_FIELD.into(), label: "Project".into(), default: NO_PROJECT_OPEN.into() },
                    button(PROJECT_BUTTON, "Project…", "RD_PROJECT".into()),
                ],
                align_h: None,
                align_v: None,
            })
            // F2.2: the project's update status, with Rebuild Out of Date,
            // the auto rebuild switch and Refresh beside it (Refresh was the
            // last control, under every section).
            .with_control(DialogControl::Text { id: UPDATES_FIELD.into(), label: "Updates".into(), default: String::new() })
            .with_control(DialogControl::Row {
                controls: vec![
                    button("rebuild_now", "Rebuild Out of Date", "RD_REBUILD".into()),
                    button("auto_rebuild", "Pause / Resume Auto Rebuild", "RD_AUTOREBUILD".into()),
                    button("refresh", "Refresh", format!("{COMMAND} REFRESH")),
                ],
                align_h: None,
                align_v: None,
            })
            // The quick row: the main windows one click away, whatever is
            // scrolled or folded below.
            .with_control(DialogControl::Row { controls: QUICK_BUTTONS.iter().map(open_button).collect(), align_h: None, align_v: None }),
        |panel, c| panel.with_control(c),
    )
}

/// True when `line` is the command line a button of the Project Browser or
/// of Civil Properties runs (`RD_DATAREF LIST`): a press, as a ribbon
/// button's is (`commands::project_door`).
pub(crate) fn is_button_line(line: &str) -> bool {
    fn walk(c: &DialogControl, out: &mut std::collections::HashSet<String>) {
        match c {
            DialogControl::Button { action: Some(line), .. } => {
                out.insert(line.clone());
            }
            DialogControl::Fields { controls, .. } | DialogControl::Row { controls, .. } | DialogControl::Column { controls, .. } => controls.iter().for_each(|c| walk(c, out)),
            _ => {}
        }
    }
    // The two panels' definitions never change in a session: their lines
    // are read once, not at every command line with arguments.
    static LINES: std::sync::OnceLock<std::collections::HashSet<String>> = std::sync::OnceLock::new();
    LINES
        .get_or_init(|| {
            let mut out = std::collections::HashSet::new();
            for p in [project_panel(), properties_panel()] {
                p.controls.iter().for_each(|c| walk(c, &mut out));
            }
            out
        })
        .contains(line)
}

/// Every table of the project panel with its column count, sections
/// searched to any depth.
fn panel_tables() -> Vec<(String, usize)> {
    fn walk(c: &DialogControl, out: &mut Vec<(String, usize)>) {
        match c {
            DialogControl::Table { id, headers, .. } => out.push((id.clone(), headers.len())),
            DialogControl::Fields { controls, .. } | DialogControl::Row { controls, .. } | DialogControl::Column { controls, .. } => {
                controls.iter().for_each(|c| walk(c, out))
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    project_panel().controls.iter().for_each(|c| walk(c, &mut out));
    out
}

/// The one row an empty kind's table shows: `none`, the other cells blank.
/// With no project open it says what to do instead.
fn none_row(columns: usize, project_open: bool) -> Vec<String> {
    let mut row = vec![String::new(); columns.max(1)];
    row[0] = if project_open { inventory::NONE.into() } else { OPEN_A_PROJECT_FIRST.into() };
    row
}

/// The Civil-OCS panel's quick row, always open at the top under the
/// Updates strip: the road's main windows in the order of the work, so they
/// are one click away instead of three (open Alignments, open a nested
/// section, press). `(id, label, command)`; labels are the ribbon's, and
/// each command opens on the object selected in the drawing.
pub(crate) const QUICK_BUTTONS: [(&str, &str, &str); 5] = [
    ("quick_alignment", "Edit Alignment", "RD_ALIGNWINDOW"),
    ("quick_profile", "Edit Profile", "RD_PROFWINDOW"),
    ("quick_corridor", "Edit Corridor", "RD_CORREDIT"),
    ("quick_sections", "Section Viewer", "RD_SECTIONWINDOW"),
    ("quick_earthwork", "Earthwork", "RD_VOLUMES"),
];

/// Civil Properties' "open the selected object in…" buttons, in the order
/// of the work: `(id, label, command)`. Labels are the ribbon's.
pub(crate) const OPEN_BUTTONS: [(&str, &str, &str); 6] = [
    ("open_alignment", "Edit Alignment", "RD_ALIGNWINDOW"),
    ("open_profile", "Edit Profile", "RD_PROFWINDOW"),
    ("open_super", "Edit Superelevation", "RD_SUPERWINDOW"),
    ("open_corridor", "Edit Corridor", "RD_CORREDIT"),
    ("open_sections", "Section Viewer", "RD_SECTIONWINDOW"),
    ("open_sample_lines", "Edit Sample Line Group", "RD_SLEDIT"),
];

/// Civil Properties' region buttons (SPEC F1.7), under the editors: what a
/// selected corridor's region rows lead to. `(id, label, command)`; labels
/// and commands are the ribbon's (Road Design › Corridors › Regions). Add and Split
/// open their dialog on the selected corridor; Edit Region asks for a point
/// inside the region and opens the composer on it; the last one shows or
/// hides the square grips on the region boundaries.
pub(crate) const REGION_BUTTONS: [(&str, &str, &str); 4] = [
    ("region_add", "Add Region", "RD_CORRADDREGION"),
    ("region_split", "Split Region", "RD_CORRSPLIT"),
    ("region_edit", "Edit Region", "RD_CORREDITREGION"),
    ("region_grips", "Region Grips On/Off", "RD_CORRGRIPS"),
];

/// Civil Properties' edge buttons, under the region buttons: what a
/// selected corridor's **Edge lines** rows lead to. Remove Edge opens the
/// dialog on the selected corridor's edge lines; the other shows or hides
/// the triangle grips at the corridor's edges.
pub(crate) const EDGE_BUTTONS: [(&str, &str, &str); 2] = [("edge_remove", "Remove Edge", "RD_CORREDGE"), ("edge_grips", "Edge Grips On/Off", "RD_CORRGRIPS EDGE")];

fn open_button((id, label, action): &(&str, &str, &str)) -> DialogControl {
    DialogControl::Button { id: (*id).into(), label: (*label).into(), action: Some((*action).into()), align_h: None, width: None }
}

/// The properties panel: key/value rows for the selected Civil-OCS object,
/// then what can be done with it. The host draws a panel's controls once,
/// so the buttons are the same for every kind of object; they are grouped so
/// the layout reads for any selection (2026-11-24 UX pass): Edit Object,
/// then Open (the editor windows), Corridor regions and edges, and Update.
pub fn properties_panel() -> PanelDef {
    let row = |list: &[(&str, &str, &str)]| DialogControl::Row { controls: list.iter().map(open_button).collect(), align_h: None, align_v: None };
    let group = |id: &str, title: &str, collapsed: bool, controls: Vec<DialogControl>| DialogControl::Fields { id: id.into(), title: Some(title.into()), controls, collapsed };
    PanelDef::new(PROPERTIES_PANEL_ID, PROPERTIES_PANEL_TITLE)
        .with_width(480.0)
        .with_control(DialogControl::Table {
            id: PROPERTIES_TABLE.into(),
            label: Some("Selected object".into()),
            headers: strings(&["Property", "Value"]),
            rows: Vec::new(),
            allow_add: false,
            allow_delete: false,
        })
        // The selected object's own editor, whatever it is (`RD_EDIT`).
        .with_control(DialogControl::Button { id: "edit_object".into(), label: "Edit Object".into(), action: Some("RD_EDIT".into()), align_h: None, width: None })
        // "Selected X: what can I do with it?" Each button runs the
        // ribbon's own command bare, and the command opens on the selected
        // object ([`selected`]): its alignment, the corridor on it, its
        // sample line group. One that has nothing to open on asks which,
        // as its ribbon button does.
        .with_control(group(OPEN_GROUP, "Open", false, vec![row(&OPEN_BUTTONS[..3]), row(&OPEN_BUTTONS[3..])]))
        // F1.7: a corridor's rows list its regions and its edge lines;
        // these change them. F3.4: Plan Hatch… chooses which corridor
        // shapes the plan hatch shows, opened on the selected corridor.
        .with_control(group(
            CORRIDOR_GROUP,
            CORRIDOR_GROUP_TITLE,
            true,
            vec![row(&REGION_BUTTONS), row(&EDGE_BUTTONS), row(&[("plan_hatch", "Plan Hatch…", "RD_CORRHATCH")])],
        ))
        // The amber OUT OF DATE cue leads here (selecting it shows why).
        // F2.2: the selected corridor's or surface's own auto rebuild.
        .with_control(group(
            UPDATE_GROUP,
            "Update",
            true,
            vec![row(&[("rebuild_out_of_date", "Rebuild Out of Date", "RD_REBUILD"), ("object_auto_rebuild", "This Object: Auto Rebuild On/Off", "RD_REBUILD AUTOREBUILD=TOGGLE")])],
        ))
        // The notice says "press Refresh"; keep the button in the same panel
        // so the user does not have to find the Project Browser's copy.
        .with_control(DialogControl::Button {
            id: "refresh".into(),
            label: "Refresh".into(),
            action: Some(format!("{COMMAND} REFRESH")),
            align_h: None,
            width: None,
        })
}

/// The corridor group's title (A15): it carries the how-to the table's
/// rows used to hold (`Change regions | Add Region, …`, `drag a triangle
/// grip…`), so the rows are facts only.
pub(crate) const CORRIDOR_GROUP_TITLE: &str = "Corridor regions and edges \u{2014} or drag the grips";

/// Civil Properties' three button groups.
pub(crate) const OPEN_GROUP: &str = "props_open";
pub(crate) const CORRIDOR_GROUP: &str = "props_corridor";
pub(crate) const UPDATE_GROUP: &str = "props_update";

/// Table rows for the alignments table, one alignment per row: name, type,
/// length, station range and whether it is drawn in this drawing.
pub fn project_rows(alignments: &[AlignmentData], drawn: &[String]) -> Vec<Vec<String>> {
    alignments
        .iter()
        .map(|d| {
            let name = d.name.clone().unwrap_or_default();
            let in_drawing = if drawn.iter().any(|n| n.eq_ignore_ascii_case(&name)) { "yes" } else { "" };
            match Alignment::new(d) {
                Ok(a) => vec![
                    name,
                    d.kind().label().into(),
                    format!("{:.3}", a.length),
                    format!("{}-{}", draw::format_station(a.sta_start, 0), draw::format_station(a.sta_end(), 0)),
                    in_drawing.into(),
                ],
                Err(e) => vec![name, d.kind().label().into(), String::new(), format!("does not build: {e}"), in_drawing.into()],
            }
        })
        .collect()
}

/// The Drawn cell of a profile: blank, `yes`, or `yes (n views)` when
/// several profile views draw its line.
fn drawn_in_views(views: usize) -> String {
    match views {
        0 => String::new(),
        1 => "yes".into(),
        n => format!("yes ({n} views)"),
    }
}

/// One row per profile, with the alignment it belongs to: source, PVI count,
/// station range and whether a profile view in this drawing draws its line.
pub fn profile_rows(profiles: &[(String, ProfileData)], drawn: &Drawn) -> Vec<Vec<String>> {
    profiles
        .iter()
        .map(|(alignment, p)| {
            let source = match &p.source {
                Source::Surface { surface, offset } if *offset != 0.0 => format!("surface {surface}, offset {offset}"),
                Source::Surface { surface, .. } => format!("surface {surface}"),
                Source::Layout => "design".into(),
            };
            let (s0, s1) = (p.pvis.first().map_or(0.0, |q| q.station), p.pvis.last().map_or(0.0, |q| q.station));
            let stations = if p.pvis.is_empty() {
                String::new()
            } else {
                format!("{}-{}", draw::format_station(s0, 0), draw::format_station(s1, 0))
            };
            vec![alignment.clone(), p.name.clone(), source, p.pvis.len().to_string(), stations, drawn_in_views(drawn.profile_views(alignment, &p.name))]
        })
        .collect()
}

/// A surface definition in a word, as the panels name it.
fn definition_label(d: &Definition) -> &'static str {
    match d {
        Definition::Points { .. } => "Point group",
        Definition::Tin => "TIN",
        Definition::Corridor { .. } => "Corridor",
        Definition::Grading { .. } => "Grading",
        Definition::Grid { .. } => "Grid",
        Definition::GridVolume { .. } | Definition::TinVolume { .. } => "Volume",
    }
}

/// One row per surface: definition, TIN size, elevation range, status and
/// whether it is drawn in this drawing. `stale` lists the surfaces a point
/// change made out of date (`civil_engine::surface_state`); they read
/// `OUT OF DATE`, and the Civil Properties panel gives the why.
pub fn surface_rows(surfaces: &[SurfaceData], stale: &[SurfaceState], drawn: &Drawn) -> Vec<Vec<String>> {
    surfaces
        .iter()
        .map(|s| {
            let elevation = if s.tin.vertices.is_empty() {
                String::new()
            } else {
                let (lo, hi) = s.tin.z_range();
                format!("{lo:.1} to {hi:.1}")
            };
            let status = match stale.iter().find(|t| t.name.eq_ignore_ascii_case(&s.name)).and_then(|t| t.out_of_date.as_deref()) {
                Some(_) => "OUT OF DATE",
                None => "Up to date",
            };
            let in_drawing = if drawn.surface(&s.name) { "yes" } else { "" };
            vec![
                s.name.clone(),
                definition_label(&s.definition).into(),
                s.tin.vertices.len().to_string(),
                s.tin.triangles.len().to_string(),
                elevation,
                status.into(),
                in_drawing.into(),
            ]
        })
        .collect()
}

/// One row per corridor: name, alignment, profile, assembly, status and
/// whether it is drawn in this drawing. Regions bring their own assembly
/// (`per region`). `stale` lists the corridors a save made out of date
/// (`civil_engine::corridor_state`); they read `OUT OF DATE`, and the Civil
/// Properties panel gives the why.
pub fn corridor_rows(corridors: &[CorridorData], stale: &[CorridorState], drawn: &Drawn) -> Vec<Vec<String>> {
    corridors
        .iter()
        .map(|c| {
            let assembly = if c.regions.is_empty() { c.assembly.clone() } else { "per region".into() };
            // The reason is too long for a cell (the host cuts a cell at its
            // column width); the frequency is in the properties panel.
            let status = match stale.iter().find(|s| s.name.eq_ignore_ascii_case(&c.name)).and_then(|s| s.out_of_date.as_deref()) {
                Some(_) => "OUT OF DATE",
                None => "Up to date",
            };
            let in_drawing = if drawn.corridor(&c.name) { "yes" } else { "" };
            vec![c.name.clone(), c.alignment.clone(), c.profile.clone(), assembly, status.into(), in_drawing.into()]
        })
        .collect()
}

/// Values for the project panel's controls. `drawn` is what the bound
/// drawing holds of the project ([`crate::drawn::read`]).
#[allow(clippy::too_many_arguments)]
pub fn project_values(
    project: Option<&str>,
    alignments: &[AlignmentData],
    profiles: &[(String, ProfileData)],
    surfaces: &[SurfaceData],
    corridors: &[CorridorData],
    stale: &[CorridorState],
    stale_surfaces: &[SurfaceState],
    drawn: &Drawn,
    others: &[(&'static str, Vec<Vec<String>>)],
) -> HashMap<String, DialogValue> {
    let mut values = HashMap::new();
    values.insert(PROJECT_FIELD.to_string(), DialogValue::Text(project.unwrap_or(NO_PROJECT_OPEN).to_string()));
    values.insert(ALIGNMENTS_TABLE.to_string(), DialogValue::Table(project_rows(alignments, &drawn.alignments)));
    values.insert(PROFILES_TABLE.to_string(), DialogValue::Table(profile_rows(profiles, drawn)));
    values.insert(SURFACES_TABLE.to_string(), DialogValue::Table(surface_rows(surfaces, stale_surfaces, drawn)));
    values.insert(CORRIDORS_TABLE.to_string(), DialogValue::Table(corridor_rows(corridors, stale, drawn)));
    for (id, rows) in others {
        values.insert((*id).to_string(), DialogValue::Table(rows.clone()));
    }
    // An empty kind shows one `none` row rather than an empty grid.
    for (id, columns) in panel_tables() {
        let empty = !matches!(values.get(&id), Some(DialogValue::Table(rows)) if !rows.is_empty());
        if empty {
            values.insert(id, DialogValue::Table(vec![none_row(columns, project.is_some())]));
        }
    }
    values
}

/// The project's objects and what the drawing holds of them, as both
/// refresh paths read them: the project folder first, then one small
/// layer read per kind through `src` (see [`crate::drawn`]).
struct ProjectContents {
    alignments: Vec<AlignmentData>,
    profiles: Vec<(String, ProfileData)>,
    surfaces: Vec<SurfaceData>,
    corridors: Vec<CorridorData>,
    stale: Vec<CorridorState>,
    stale_surfaces: Vec<SurfaceState>,
    drawn: Drawn,
    /// The other kinds' tables ([`crate::inventory`]).
    others: Vec<(&'static str, Vec<Vec<String>>)>,
    /// The project's data references, for the ↗ marks.
    refs: Vec<civil_engine::datarefs::DataRef>,
    /// The project's auto rebuild switch is paused (`RD_AUTOREBUILD`).
    paused: bool,
}

/// The ↗ mark after a referenced alignment's, profile's or surface's name
/// in its table (Civil 3D's shortcut arrow): it is read from another
/// project and can't be edited here.
pub fn mark_references(values: &mut HashMap<String, DialogValue>, refs: &[civil_engine::datarefs::DataRef]) {
    use civil_engine::datarefs::RefKind;
    let is = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let mut mark = |table: &str, col: usize, hit: &dyn Fn(&[String]) -> bool| {
        if let Some(DialogValue::Table(rows)) = values.get_mut(table) {
            for row in rows.iter_mut().filter(|r| r.len() > col && hit(r)) {
                row[col].push_str(" ↗");
            }
        }
    };
    mark(ALIGNMENTS_TABLE, 0, &|r| refs.iter().any(|x| x.kind == RefKind::Alignment && is(&x.local, &r[0])));
    mark(SURFACES_TABLE, 0, &|r| refs.iter().any(|x| x.kind == RefKind::Surface && is(&x.local, &r[0])));
    mark(PROFILES_TABLE, 1, &|r| refs.iter().any(|x| x.kind == RefKind::Profile && is(&x.local, &r[1]) && x.on.as_deref().is_some_and(|o| is(o, &r[0]))));
}

impl ProjectContents {
    fn read(project: Option<&Project>, src: &mut dyn drawn::TagSource) -> Self {
        let alignments = project.map(|p| p.alignments()).unwrap_or_default();
        let profiles = project.map(|p| all_profiles(p, &alignments)).unwrap_or_default();
        let surfaces = project.map(|p| p.surfaces()).unwrap_or_default();
        let corridors = project.map(|p| p.corridors()).unwrap_or_default();
        let views = project.map(|p| p.profile_views()).unwrap_or_default();
        let stale = project.map(|p| civil_engine::corridor_state::out_of_date(&p.dir)).unwrap_or_default();
        let stale_surfaces = project.map(|p| civil_engine::surface_state::out_of_date(&p.dir)).unwrap_or_default();
        let names: Vec<String> = alignments.iter().filter_map(|a| a.name.clone()).collect();
        let corridor_styles = project.map(|p| p.corridor_styles()).unwrap_or_default();
        let drawn = drawn::read(src, &names, &views, &profiles, &surfaces, &corridors, &corridor_styles);
        let others = project.map(|p| inventory::rows(p, &alignments, &corridors, &views)).unwrap_or_default();
        let refs = project.map(|p| p.core().references()).unwrap_or_default();
        let paused = project.is_some_and(|p| !civil_engine::update::auto_rebuild_on(&p.dir));
        Self { alignments, profiles, surfaces, corridors, stale, stale_surfaces, drawn, others, refs, paused }
    }

    fn values(&self, project: Option<&str>) -> HashMap<String, DialogValue> {
        let mut values = project_values(project, &self.alignments, &self.profiles, &self.surfaces, &self.corridors, &self.stale, &self.stale_surfaces, &self.drawn, &self.others);
        mark_references(&mut values, &self.refs);
        fill_drawn_rows(&mut values);
        // Only what the tables below show as OUT OF DATE counts: the state
        // file of a deleted corridor or surface stays until the next rebuild
        // clears it. No project: the strip reads `—`, not what it last said.
        let corridors = self.stale.iter().filter(|s| self.corridors.iter().any(|c| c.name.eq_ignore_ascii_case(&s.name))).count();
        let surfaces = self.stale_surfaces.iter().filter(|s| self.surfaces.iter().any(|x| x.name.eq_ignore_ascii_case(&s.name))).count();
        let text = if project.is_some() { updates_text(self.paused, corridors, surfaces) } else { NO_UPDATES.to_string() };
        values.insert(UPDATES_FIELD.to_string(), DialogValue::Text(text));
        values
    }
}

use civil_engine::format::plural;

/// The project-folder record behind the object selected in the drawing, by
/// its `CIVIL` tag kind.
#[derive(Debug)]
pub enum SelectionData {
    /// `ALIGN`: the alignment and the names of its profiles.
    Alignment { data: AlignmentData, profiles: Vec<String> },
    /// `PVIEW`: the profile view, its alignment when stored, and the
    /// alignment's profiles (a view draws them all).
    ProfileView { view: ProfileView, data: Option<AlignmentData>, profiles: Vec<String> },
    /// `PROFILE`: one profile's line in a view, the view that drew it, and
    /// its alignment when stored (to show stations as displayed).
    Profile { view: String, data: ProfileData, alignment: Option<AlignmentData> },
    /// `SURF`, with its auto-rebuild setting and why a point change made it
    /// out of date.
    Surface { data: Box<SurfaceData>, state: SurfaceState, paused: bool },
    /// `CORR`, why a save made it out of date (`None`: up to date), and
    /// whether it rebuilds after a save.
    /// `rme`: its RME totals by code from its last rebuild (SPEC F5.4).
    Corridor {
        data: Box<CorridorData>,
        out_of_date: Option<String>,
        rebuild_after_save: bool,
        paused: bool,
        rme: Vec<civil_engine::rme_corridor::CodeTotal>,
        /// How those totals stand against the last Export to RME (`None`:
        /// it has no capture, so nothing to compare).
        rme_export: Option<civil_engine::rme_corridor::ExportState>,
        /// Its edge lines (`civil_engine::corridor_edge`), dragged in the drawing.
        edges: Vec<civil_engine::corridor_edge::EdgeLine>,
    },
    /// `SAMP` or `SVIEW`: the sample line group and its alignment when
    /// stored (to count its lines).
    SampleLines { group: Box<civil_engine::section::SampleLines>, alignment: Option<AlignmentData> },
}

/// Key/value rows for the properties panel. `tag` is the selected entity's
/// `CIVIL` tag and `data` the record of that name read from the project
/// folder.
pub fn properties_rows(project: Option<&str>, tag: Option<&Tag>, data: Option<&SelectionData>) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let Some(tag) = tag else {
        rows.push(strings(&["Selection", "No Civil-OCS object selected"]));
        return rows;
    };
    // One row says what is selected, in words: `Alignment | Main Road`
    // (A16: never the drawing tag's own code, `ALIGN 'Main Road'`). The tag
    // names the object even when the project folder no longer holds it.
    let name_label = match tag.kind.as_str() {
        "ALIGN" => "Alignment",
        "PVIEW" => "View",
        "PROFILE" => "Profile",
        "SURF" => "Surface",
        "CORR" => "Corridor",
        "SAMP" => "Sample line group",
        "SVIEW" => "Section views of group",
        _ => "Object",
    };
    rows.push(vec![name_label.into(), tag.name.clone()]);
    rows.push(vec!["Project".into(), project.unwrap_or("(none)").into()]);
    match (tag.kind.as_str(), data) {
        ("ALIGN", Some(SelectionData::Alignment { data, profiles })) => alignment_rows(&mut rows, data, profiles),
        ("PVIEW", Some(SelectionData::ProfileView { view, data, profiles })) => profile_view_rows(&mut rows, view, data.as_ref(), profiles),
        ("PROFILE", Some(SelectionData::Profile { view, data, alignment })) => profile_detail_rows(&mut rows, view, data, alignment.as_ref()),
        ("SURF", Some(SelectionData::Surface { data, state, paused })) => surface_detail_rows(&mut rows, data, state, *paused),
        ("CORR", Some(SelectionData::Corridor { data, out_of_date, rebuild_after_save, paused, rme, rme_export, edges })) => {
            corridor_detail_rows(&mut rows, data, out_of_date.as_deref(), *rebuild_after_save, *paused);
            edge_rows(&mut rows, data, edges);
            rme_rows(&mut rows, rme, out_of_date.is_some());
            if let Some(note) = rme_export_note(*rme_export, !rme.is_empty(), out_of_date.is_some()) {
                rows.push(strings(&["RME export", note]));
            }
        }
        ("SAMP" | "SVIEW", Some(SelectionData::SampleLines { group, alignment })) => sample_line_rows(&mut rows, group, alignment.as_ref()),
        (_, None) => rows.push(strings(&["Status", "The drawing tag is not in the project folder"])),
        _ => rows.push(strings(&["Status", "Not an alignment, profile, profile view, surface, corridor or sample line group"])),
    }
    rows
}

fn alignment_rows(rows: &mut Vec<Vec<String>>, data: &AlignmentData, profiles: &[String]) {
    rows.push(vec!["Type".into(), data.kind().label().into()]);
    if let Some(desc) = data.desc.as_deref().filter(|d| !d.is_empty()) {
        rows.push(vec!["Description".into(), desc.into()]);
    }
    match Alignment::new(data) {
        Ok(a) => {
            rows.push(vec!["Length".into(), format!("{:.3} m", a.length)]);
            rows.push(vec!["Start station".into(), draw::format_station(a.sta_start, 2)]);
            rows.push(vec!["End station".into(), draw::format_station(a.sta_end(), 2)]);
            let count = |t: &str| a.elements.iter().filter(|e| e.type_name() == t).count();
            rows.push(vec![
                "Elements".into(),
                format!(
                    "{}, {}, {}",
                    plural(count("Line"), "line"),
                    plural(count("Curve"), "curve"),
                    plural(count("Spiral"), "spiral")
                ),
            ]);
            if !a.station_equations.is_empty() {
                rows.push(vec!["Station equations".into(), a.station_equations.len().to_string()]);
            }
        }
        Err(e) => rows.push(vec!["Status".into(), format!("Does not build: {e}")]),
    }
    rows.push(vec!["Profiles".into(), if profiles.is_empty() { "(none)".into() } else { profiles.join(", ") }]);
    if !data.design_speeds.is_empty() {
        let speeds: Vec<String> = data
            .design_speeds
            .iter()
            .map(|s| format!("{} km/h from {}", s.speed_kmh, draw::format_station(s.station, 2)))
            .collect();
        rows.push(vec!["Design speeds".into(), speeds.join("; ")]);
    }
    if let Some(o) = &data.offset_of {
        rows.push(vec!["Offset of".into(), format!("'{}' {:.3} m", o.parent, o.offset)]);
    }
}

fn profile_view_rows(rows: &mut Vec<Vec<String>>, view: &ProfileView, data: Option<&AlignmentData>, profiles: &[String]) {
    rows.push(vec!["Alignment".into(), view.alignment.clone()]);
    rows.push(vec!["Profiles".into(), if profiles.is_empty() { "(none)".into() } else { profiles.join(", ") }]);
    let alignment = data.and_then(|d| Alignment::new(d).ok());
    let (from, to) = (
        view.from.or_else(|| alignment.as_ref().map(|a| a.sta_start)),
        view.to.or_else(|| alignment.as_ref().map(|a| a.sta_end())),
    );
    rows.push(vec![
        "Station range".into(),
        match (from, to) {
            (Some(from), Some(to)) => format!("{} to {}", draw::format_station(from, 2), draw::format_station(to, 2)),
            _ => "(unknown)".into(),
        },
    ]);
    rows.push(vec!["Vertical exaggeration".into(), format!("×{}", view.vexag)]);
}

/// One profile, from a click on its own line in a view: where it comes
/// from, how much of it there is, and its vertical curves with their K (or
/// radius, for a circular curve).
fn profile_detail_rows(rows: &mut Vec<Vec<String>>, view: &str, p: &ProfileData, data: Option<&AlignmentData>) {
    let alignment = data.and_then(|d| Alignment::new(d).ok());
    // PVI stations are the alignment's internal ones; show the stations the
    // rest of Civil-OCS shows.
    let show = |s: f64| match &alignment {
        Some(a) => draw::format_station(a.internal_to_station(s), 2),
        None => draw::format_station(s, 2),
    };
    rows.push(vec!["View".into(), view.to_string()]);
    rows.push(vec!["Alignment".into(), p.alignment.clone()]);
    let source = match &p.source {
        Source::Surface { surface, offset } if *offset != 0.0 => format!("Surface profile ({surface}, offset {offset} m)"),
        Source::Surface { surface, .. } => format!("Surface profile ({surface})"),
        Source::Layout => "Design profile".into(),
    };
    rows.push(vec!["Type".into(), source]);
    if let Some(desc) = p.desc.as_deref().filter(|d| !d.is_empty()) {
        rows.push(vec!["Description".into(), desc.into()]);
    }
    if let Some(link) = &p.offset_of {
        rows.push(vec!["Follows".into(), format!("'{}', {:+.3} m", link.parent, link.dz)]);
    }
    if let Some(link) = &p.superimposed_of {
        rows.push(vec!["Superimposed from".into(), format!("'{}' of '{}'", link.profile, link.alignment)]);
    }
    rows.push(vec!["PVIs".into(), p.pvis.len().to_string()]);
    if let (Some(first), Some(last)) = (p.pvis.first(), p.pvis.last()) {
        rows.push(vec!["Station range".into(), format!("{} to {}", show(first.station), show(last.station))]);
    }
    if let Some(lo) = p.pvis.iter().map(|q| q.elevation).reduce(f64::min) {
        let hi = p.pvis.iter().map(|q| q.elevation).fold(f64::NEG_INFINITY, f64::max);
        rows.push(vec!["Elevation range".into(), format!("{lo:.3} to {hi:.3} m")]);
    }
    let curves: Vec<_> = civil_engine::profile::pvi_report(&p.pvis).unwrap_or_default().into_iter().filter_map(|r| r.curve.map(|c| (r.station, c))).collect();
    rows.push(vec!["Vertical curves".into(), curves.len().to_string()]);
    for (station, curve) in curves {
        // K and length first: the value column clips at the default panel
        // width, and those are the numbers the user asked to see; the kind
        // follows for a wider panel.
        let k = if curve.k.is_finite() { format!("K {:.3}, ", curve.k) } else { String::new() };
        let mut text = format!("{k}L {:.3}", curve.length);
        if let Some(radius) = curve.radius {
            text.push_str(&format!(", R {radius:.3}"));
        }
        text.push_str(&format!(", {}", curve.kind));
        rows.push(vec![format!("Curve at {}", show(station)), text]);
    }
}

/// The Auto rebuild cell of a surface or corridor: its own setting, and
/// that the project's switch is PAUSED when it is (B4: paused wins, so
/// "on" alone would promise a rebuild that won't come).
fn auto_rebuild_cell(own: bool, paused: bool, on: &str) -> String {
    match (own, paused) {
        (true, false) => on.to_owned(),
        (true, true) => "on, but the project is PAUSED (waits for RD_AUTOREBUILD or RD_REBUILD)".to_owned(),
        (false, false) => "off (waits for RD_REBUILD)".to_owned(),
        (false, true) => "off, and the project is PAUSED (waits for RD_REBUILD)".to_owned(),
    }
}

fn surface_detail_rows(rows: &mut Vec<Vec<String>>, s: &SurfaceData, state: &SurfaceState, paused: bool) {
    status_rows(rows, state.out_of_date.as_deref());
    rows.push(vec!["Auto rebuild".into(), auto_rebuild_cell(state.auto_rebuild, paused, "on (rebuilds when its points change)")]);
    if let Some(desc) = s.desc.as_deref().filter(|d| !d.is_empty()) {
        rows.push(vec!["Description".into(), desc.into()]);
    }
    rows.push(vec!["Definition".into(), definition_label(&s.definition).into()]);
    rows.push(vec!["Vertices".into(), s.tin.vertices.len().to_string()]);
    rows.push(vec!["Triangles".into(), s.tin.triangles.len().to_string()]);
    if !s.tin.vertices.is_empty() {
        let (lo, hi) = s.tin.z_range();
        rows.push(vec!["Elevation".into(), format!("{lo:.3} to {hi:.3} m")]);
    }
    if !s.edits.is_empty() {
        rows.push(vec!["Edits".into(), s.edits.len().to_string()]);
    }
    if !s.boundaries.is_empty() {
        rows.push(vec!["Boundaries".into(), s.boundaries.len().to_string()]);
    }
    rows.push(vec![
        "Contours".into(),
        if s.style.contours {
            format!("major {} m, minor {} m", s.style.major_interval, s.style.minor_interval)
        } else {
            "off".into()
        },
    ]);
}

/// Characters of a Status line that fit the Civil Properties value column.
const STATUS_WRAP: usize = 34;

/// `text` broken at spaces into lines of at most `width` characters; a word
/// longer than that is cut.
fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let mut word = word.to_string();
        while word.chars().count() > width {
            if !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
            }
            let head: String = word.chars().take(width).collect();
            word = word.chars().skip(width).collect();
            lines.push(head);
        }
        if !cur.is_empty() && cur.chars().count() + 1 + word.chars().count() > width {
            lines.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(&word);
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

/// The Status row(s): the project panel's table only says OUT OF DATE; the
/// reason is here. The host draws a cell on one line and cuts it at the
/// column, so a long reason goes over several rows, wrapped at words.
fn status_rows(rows: &mut Vec<Vec<String>>, out_of_date: Option<&str>) {
    match out_of_date {
        None => rows.push(vec!["Status".into(), "Up to date".into()]),
        Some(why) => {
            for (i, line) in wrap_words(&format!("OUT OF DATE: {why}"), STATUS_WRAP).into_iter().enumerate() {
                rows.push(vec![if i == 0 { "Status".into() } else { String::new() }, line]);
            }
        }
    }
}

/// The heading row of a corridor's estimate (RME) totals (A15: "RME" alone
/// means nothing to a designer).
const ESTIMATE_ITEMS: &str = "Estimate items";
/// What a per-code row's name starts with (`Estimate CON-19`): the same
/// word as the heading row, which is there only with no code or out of date.
/// The `RME export` row keeps its name: it is about the Export to RME button.
const ESTIMATE_CODE: &str = "Estimate";

/// The corridor's RME totals by code (SPEC F5.4): one row per code with
/// what Export to RME will send; `Estimate items | none` with no code.
///
/// The totals are the last rebuild's. On a corridor that is out of date
/// (auto rebuild paused, or its own off) a row above them says so: the
/// status row is a screen of regions further up.
fn rme_rows(rows: &mut Vec<Vec<String>>, rme: &[civil_engine::rme_corridor::CodeTotal], out_of_date: bool) {
    if rme.is_empty() {
        rows.push(strings(&[ESTIMATE_ITEMS, "none"]));
        return;
    }
    if out_of_date {
        rows.push(strings(&[ESTIMATE_ITEMS, "from the last rebuild (out of date)"]));
    }
    for t in rme {
        rows.push(vec![format!("{ESTIMATE_CODE} {}", t.code), t.text()]);
    }
}

/// The `RME export` row: whether the estimate in RME still holds what this
/// corridor sends (night job 2, 2026-11-23). Compared by content with the
/// last export's lines, so a rebuild that changed no number is no change.
/// A corridor that is itself out of date is RME out of date too: its
/// totals are old, and Export to RME rebuilds it first. Nothing is said of
/// a corridor with no items that the export has no lines of.
fn rme_export_note(state: Option<civil_engine::rme_corridor::ExportState>, has_items: bool, out_of_date: bool) -> Option<&'static str> {
    use civil_engine::rme_corridor::ExportState;
    match state? {
        ExportState::Changed => Some("RME out of date: changed since the last export"),
        ExportState::Current if has_items && out_of_date => Some("RME out of date: Export to RME rebuilds it first"),
        ExportState::Current if has_items => Some("matches the last export"),
        ExportState::Never if has_items => Some("not exported yet (Quantities & Sheets \u{203a} Estimate \u{203a} Export to RME)"),
        ExportState::Current | ExportState::Never => None,
    }
}

fn corridor_detail_rows(rows: &mut Vec<Vec<String>>, c: &CorridorData, out_of_date: Option<&str>, rebuild_after_save: bool, paused: bool) {
    status_rows(rows, out_of_date);
    rows.push(vec!["Auto rebuild".into(), auto_rebuild_cell(rebuild_after_save, paused, "on (rebuilds after a save that touches it)")]);
    rows.push(vec!["Alignment".into(), c.alignment.clone()]);
    rows.push(vec!["Profile".into(), c.profile.clone()]);
    if c.regions.is_empty() {
        rows.push(vec!["Assembly".into(), c.assembly.clone()]);
        rows.push(vec!["Frequency".into(), format!("{:.3} m", c.frequency)]);
    } else {
        rows.push(vec!["Assembly".into(), "per region".into()]);
        rows.push(vec!["Frequency".into(), "per region".into()]);
    }
    rows.push(vec!["Surface".into(), c.surface.clone().unwrap_or_else(|| "(none)".into())]);
    // Regions replace `start`/`end`; their first and last end to end cover
    // the corridor (stations between them may have no corridor).
    let (from, to) = (
        c.start.or_else(|| c.regions.first().map(|r| r.start)),
        c.end.or_else(|| c.regions.last().map(|r| r.end)),
    );
    if let (Some(from), Some(to)) = (from, to) {
        rows.push(vec!["Stations".into(), format!("{} to {}", draw::format_station(from, 2), draw::format_station(to, 2))]);
    }
    if !c.targets.is_empty() {
        rows.push(vec!["Width targets".into(), c.targets.len().to_string()]);
    }
    if !c.elevation_targets.is_empty() {
        rows.push(vec!["Elevation targets".into(), c.elevation_targets.len().to_string()]);
    }
    region_rows(rows, c);
}

/// The corridor's edge lines (dragged edge grips): a count, then per edge
/// line its name and side, its stations and points, and what follows it.
/// A corridor with none reads `none`. Rows hold facts only (A15): how an
/// edge line is made or removed is the group's title and its buttons.
fn edge_rows(rows: &mut Vec<Vec<String>>, c: &civil_engine::corridor::CorridorData, edges: &[civil_engine::corridor_edge::EdgeLine]) {
    if edges.is_empty() {
        rows.push(strings(&["Edge lines", "none"]));
        return;
    }
    rows.push(vec!["Edge lines".into(), edges.len().to_string()]);
    for e in edges.iter().take(MAX_REGION_ROWS) {
        let side = if e.side == civil_engine::corridor::Side::Left { "left" } else { "right" };
        let span = match e.span() {
            Some((from, to)) => format!("{} \u{2192} {}", draw::format_station(from, 2), draw::format_station(to, 2)),
            None => "no points".into(),
        };
        rows.push(vec![format!("{} \u{b7} {side}", e.name), format!("{span} \u{b7} {} points", e.points.len())]);
        // User-choices A4: an edge line nothing follows any more (its
        // slot was given another line, its region is gone) is marked, and
        // stays until Remove Edge takes it off.
        let follows = if civil_engine::corridor_edge::followed_in(c, e) { format!("{} follows it", e.what()) } else { format!("{}: {} no longer follows it", civil_engine::corridor_edge::NOT_FOLLOWED, e.what()) };
        rows.extend(wrap_words(&follows, STATUS_WRAP).into_iter().map(|line| vec![String::new(), line]));
    }
    if edges.len() > MAX_REGION_ROWS {
        rows.push(vec![String::new(), format!("and {} more (RD_CORREDGE LIST)", edges.len() - MAX_REGION_ROWS)]);
    }
}

/// At most this many regions are listed in Civil Properties; the composer
/// lists them all.
const MAX_REGION_ROWS: usize = 40;

/// The corridor's regions (SPEC F1.7): a count, then per region its number
/// and colour as drawn (`R2 · orange`, the label's `R2` and the colour of
/// its boundary lines), its stations and length, and under them its
/// assembly, frequency and how many parameter overrides it has. A corridor
/// with no regions stored is one region over its whole length. The last row
/// names the buttons that change them.
fn region_rows(rows: &mut Vec<Vec<String>>, c: &CorridorData) {
    let colors = civil_engine::region_color::indices(&c.regions.iter().map(|r| r.assembly.as_str()).collect::<Vec<_>>());
    if c.regions.is_empty() {
        let color = civil_engine::region_color::NAMES[civil_engine::region_color::indices(&[c.assembly.as_str()])[0]];
        rows.push(vec!["Regions".into(), "1 (the whole corridor)".into()]);
        rows.push(vec![format!("R1 \u{b7} {color}"), c.assembly.clone()]);
    } else {
        rows.push(vec!["Regions".into(), c.regions.len().to_string()]);
    }
    for (k, r) in c.regions.iter().enumerate().take(MAX_REGION_ROWS) {
        let length = format!("{:.2}", (r.end - r.start).abs());
        let length = length.trim_end_matches('0').trim_end_matches('.');
        rows.push(vec![
            format!("R{} \u{b7} {}", k + 1, civil_engine::region_color::NAMES[colors[k]]),
            format!("{} \u{2192} {} \u{b7} {length} m", draw::format_station(r.start, 2), draw::format_station(r.end, 2)),
        ]);
        let overrides = match r.overrides.len() {
            0 => "no overrides".to_owned(),
            1 => "1 override".to_owned(),
            n => format!("{n} overrides"),
        };
        // Whole parts to a line where they fit; a long assembly name wraps.
        let mut lines: Vec<String> = Vec::new();
        for part in [r.assembly.clone(), format!("every {} m", r.frequency.unwrap_or(c.frequency)), overrides] {
            match lines.last_mut() {
                Some(last) if last.chars().count() + 3 + part.chars().count() <= STATUS_WRAP => {
                    last.push_str(" \u{b7} ");
                    last.push_str(&part);
                }
                _ => lines.extend(wrap_words(&part, STATUS_WRAP)),
            }
        }
        rows.extend(lines.into_iter().map(|line| vec![String::new(), line]));
    }
    if c.regions.len() > MAX_REGION_ROWS {
        rows.push(vec![String::new(), format!("and {} more (Edit Corridor lists them)", c.regions.len() - MAX_REGION_ROWS)]);
    }
}

fn sample_line_rows(rows: &mut Vec<Vec<String>>, g: &civil_engine::section::SampleLines, data: Option<&AlignmentData>) {
    rows.push(vec!["Alignment".into(), g.alignment.clone()]);
    rows.push(vec!["Group".into(), g.name.clone()]);
    match data.map(Alignment::new) {
        Some(Ok(a)) => match g.lines(&a) {
            Ok(lines) => {
                rows.push(vec!["Lines".into(), lines.len().to_string()]);
                if let (Some(f), Some(l)) = (lines.first(), lines.last()) {
                    rows.push(vec!["Stations".into(), format!("{} to {}", draw::format_station(f.station, 2), draw::format_station(l.station, 2))]);
                }
            }
            Err(e) => rows.push(vec!["Status".into(), e.to_string()]),
        },
        Some(Err(e)) => rows.push(vec!["Status".into(), e.to_string()]),
        None => rows.push(strings(&["Status", "Its alignment is not in the project folder"])),
    }
    let m = |x: f64| format!("{x} m");
    rows.push(vec!["Left swath".into(), m(g.left)]);
    rows.push(vec!["Right swath".into(), m(g.right)]);
    rows.push(vec!["Increments (tangent / curve / spiral)".into(), format!("{} / {} / {} m", g.inc_tangent, g.inc_curve, g.inc_spiral)]);
    rows.push(vec!["At geometry points".into(), if g.at_geometry { "yes" } else { "no" }.into()]);
    let end = |s: Option<f64>, what: &str| s.map_or_else(|| what.to_string(), |x| draw::format_station(x, 2));
    rows.push(vec!["From / to".into(), format!("{} / {}", end(g.start, "start"), end(g.end, "end"))]);
    if !g.extra.is_empty() {
        rows.push(vec!["Stations added by hand".into(), g.extra.iter().map(|x| draw::format_station(*x, 2)).collect::<Vec<_>>().join(", ")]);
    }
    rows.push(strings(&["Edit", "Edit Sample Lines (below)"]));
}

/// Values for the properties panel's controls.
pub fn properties_values(project: Option<&str>, tag: Option<&Tag>, data: Option<&SelectionData>) -> HashMap<String, DialogValue> {
    let mut values = HashMap::new();
    values.insert(PROPERTIES_TABLE.to_string(), DialogValue::Table(properties_rows(project, tag, data)));
    values
}

/// What the panels last showed, plus the two things `on_notification` needs
/// to refresh them without a [`HostApi`]: the request sender and the project
/// name. All of it behind a mutex because `BuiltinPlugin::dispatch` and
/// `on_notification` take `&self` and `&mut self` respectively.
#[derive(Default)]
struct State {
    sender: Option<Arc<dyn PluginRequestSender>>,
    /// The host tab this plugin process is bound to; other tabs' selections
    /// are not ours (the sender targets this one).
    tab_id: Option<u64>,
    /// The host reported the bound tab closed. Its sender can no longer be
    /// used: the host defers a request for a tab it no longer has for ever,
    /// and the blocking send would freeze this process.
    tab_closed: bool,
    selection: Vec<Handle>,
    /// The properties panel is showing the "Drawing changed" notice, not the
    /// cached values. The next notification from the bound tab must read again
    /// even when its handles match `selection`: switching back to that drawing
    /// re-sends the selection it already had, and the panel is not showing it.
    notice_shown: bool,
    /// The properties panel is showing the "Composer is waiting for lines"
    /// notice (a composer window asked for lines from the drawing).
    import_waiting: bool,
    /// The composer request whose pick this plugin already started (its
    /// token): each request starts Import Polylines once, by itself.
    import_started: Option<String>,
    /// Whether each panel is meant to be shown. The host keeps the real state;
    /// these decide what a toggle sends, whether the properties panel reads
    /// selections, and whether commands refresh after themselves.
    project_shown: bool,
    properties_shown: bool,
    registered: bool,
    /// Bumped by every notification and by every refresh. A queued worker
    /// update carries the epoch it was queued under and is dropped when a
    /// newer refresh or notification has already changed the panel.
    epoch: u64,
    /// The project folder the history watcher follows, once a command ran in
    /// a drawing that has one.
    watch_project: Option<PathBuf>,
    /// Which saves the watcher has already seen.
    watch: history_watch::Watch,
    /// The Sections window's cut line shown in the bound drawing (see
    /// [`crate::section_cut_watch`]).
    cut: crate::section_cut_watch::CutWatch,
    /// The composer's selected region outlined in the bound drawing (see
    /// [`crate::region_live_watch`]).
    region_live: crate::region_live_watch::RegionWatch,
    /// Bumped when the watch binding changes (another tab or project, or the
    /// tab closing): a redraw decided before the change must not write to the
    /// new binding.
    watch_generation: u64,
    /// Bumped when a whole document replaces the bound tab's content and by
    /// every command refresh: a queued document-opened read for an older
    /// document must not put its project and objects back on the panels.
    document_generation: u64,
    /// The Project Browser's values as the drawing is; what it shows is
    /// these with `drawn_pending` laid over ([`show_pending`]).
    project_values: HashMap<String, DialogValue>,
    properties_values: HashMap<String, DialogValue>,
    /// The drawn ticks changed in the Project Browser and not applied yet.
    drawn_pending: PendingTicks,
}

impl State {
    /// Point the notification path at the tab of the host call running now.
    ///
    /// `on_load` runs once, on the Start tab: the host boots with only that
    /// tab and loads plugins before any drawing exists. Its tab id and sender
    /// therefore belong to a document the user never draws in. Every command
    /// dispatch carries the active tab's `HostApi`, so re-binding from one is
    /// what lets a selection in the drawing tab pass the tab check and have
    /// its `CIVIL` record read from that tab's document.
    /// Drop the ticks waiting for Apply unless `project` is still the
    /// project they were made in (the one bound by the last dispatch).
    fn keep_ticks_of(&mut self, project: Option<&Path>) {
        if self.watch_project.as_deref() != project {
            self.drawn_pending.clear();
        }
    }

    fn bind(&mut self, tab_id: u64, sender: Option<Box<dyn PluginRequestSender>>) {
        self.tab_id = Some(tab_id);
        self.tab_closed = false;
        if let Some(sender) = sender {
            self.sender = Some(Arc::from(sender));
        }
    }
}

/// One piece of panel work handed to the worker thread. Everything in it is
/// `Send`: the sender itself is `Send + Sync` (see the module docs).
enum Job {
    /// Read the selected handles' `CIVIL` tags and project folder, then write
    /// the properties panel. The reads block, so they must not run on the
    /// runner thread.
    Selection { sender: Arc<dyn PluginRequestSender>, handles: Vec<Handle>, epoch: u64 },
    /// Write fixed values with no host reads (the "Drawing changed" notice).
    Update { panel_id: String, values: HashMap<String, DialogValue>, sender: Arc<dyn PluginRequestSender>, epoch: u64 },
    /// Put the cached (read-only) values back after the host applied an edit
    /// to a text field or table. Reads the cache when it runs, so a selection
    /// update queued before it is already in the cache.
    Restore { panel_id: String, sender: Arc<dyn PluginRequestSender>, epoch: u64 },
    /// A whole document replaced the bound tab's content: read its
    /// `CIVIL/PROJECT` link, point the history watcher at it (the old
    /// project's saves must not be redrawn into this drawing), and put the
    /// new project and an empty selection on the panels.
    DocumentOpened { sender: Arc<dyn PluginRequestSender>, tab: u64, document: u64 },
}

/// Start a worker thread and return the sending half of its queue.
fn spawn_worker(state: &Arc<Mutex<State>>) -> Sender<Job> {
    let (jobs, work) = mpsc::channel();
    let worker_state = Arc::clone(state);
    // See the module docs: requests from `on_notification` run here so the
    // runner can answer a command dispatch while the host defers a cross-tab
    // request. The sender is Send + Sync for worker threads.
    let _ = thread::Builder::new().name("civil-panels".into()).spawn(move || run_jobs(worker_state, work));
    jobs
}

/// Commands running now, and whether the history watcher is mid-redraw.
/// A watcher rebuild and a command both erase "what is drawn" before they
/// draw it again, so if they overlap each erases only what existed at its
/// start and the drawing ends up doubled. They take turns instead: the
/// watcher skips its tick (the save entry stays unseen) while a command
/// runs, and a command waits for a redraw already under way.
static COMMANDS_RUNNING: AtomicUsize = AtomicUsize::new(0);
static WATCHER_BUSY: AtomicBool = AtomicBool::new(false);
/// The tab whose drawing the redraw under way belongs to (`NO_TAB` if none).
static WATCHER_TAB: AtomicU64 = AtomicU64::new(NO_TAB);
const NO_TAB: u64 = u64::MAX;

/// The flags above are process-wide, so tests touching them run one at a
/// time. A test that drives a command through `BuiltinPlugin::dispatch`
/// touches `COMMANDS_RUNNING` too, for as long as the dispatch runs, so it
/// holds this lock around each dispatch (see `dialogs_hunt::dispatch`).
#[cfg(test)]
pub(crate) static FLAG_LOCK: Mutex<()> = Mutex::new(());

/// The longest a command waits for a redraw. The host kills the plugin if a
/// dispatch takes 30 s without a request, so stay well under that.
const COMMAND_WAIT: Duration = Duration::from_secs(20);

/// Held by `dispatch` for the length of its own work. Interactive steps
/// (picks, dialogs) that continue after `dispatch` returns are NOT guarded:
/// a redraw can run during them. Those steps draw only after the user
/// answers, then in a new dispatch-like call; none was found to draw what
/// the watcher erases except the same-corridor rebuild this guards.
pub struct CommandGuard;

impl CommandGuard {
    /// `tab_id` is the tab the command runs in. A redraw under way in
    /// another tab can't double this tab's drawing, and the host defers that
    /// tab's worker request while this dispatch runs, so waiting could never
    /// end before the host's timeout: don't wait.
    pub fn enter(tab_id: u64) -> Self {
        COMMANDS_RUNNING.fetch_add(1, Ordering::SeqCst);
        let start = std::time::Instant::now();
        while WATCHER_BUSY.load(Ordering::SeqCst)
            && WATCHER_TAB.load(Ordering::SeqCst) == tab_id
            && start.elapsed() < COMMAND_WAIT
        {
            thread::sleep(Duration::from_millis(10));
        }
        CommandGuard
    }
}

impl Drop for CommandGuard {
    fn drop(&mut self) {
        COMMANDS_RUNNING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Marks the watcher busy; clears the flag on drop, even on a panic (the
/// worker has no catch_unwind).
struct BusyFlag;

impl BusyFlag {
    fn set(tab_id: u64) -> Self {
        WATCHER_TAB.store(tab_id, Ordering::SeqCst);
        WATCHER_BUSY.store(true, Ordering::SeqCst);
        BusyFlag
    }
}

impl Drop for BusyFlag {
    fn drop(&mut self) {
        WATCHER_BUSY.store(false, Ordering::SeqCst);
        WATCHER_TAB.store(NO_TAB, Ordering::SeqCst);
    }
}

/// How often the worker checks the bound project's history folder.
const HISTORY_POLL: Duration = Duration::from_millis(250);
/// How often it checks the Sections window's live cut line: often enough
/// for the drawing's line to follow a station drag.
const CUT_POLL: Duration = Duration::from_millis(100);

/// The worker loop: every blocking sender request from a notification lands
/// here, one job at a time, so the runner thread never waits on the host.
/// Between jobs it polls the bound project's version history and the
/// Sections window's live cut line.
fn run_jobs(state: Arc<Mutex<State>>, jobs: Receiver<Job>) {
    let mut history_due = std::time::Instant::now();
    loop {
        match jobs.recv_timeout(CUT_POLL) {
            Ok(job) => run_job(&state, job),
            Err(RecvTimeoutError::Timeout) => {
                // Tests drive the watcher turn flags directly; a live worker
                // ticking in parallel would race them.
                #[cfg(not(test))]
                poll_section_cut(&state);
                if std::time::Instant::now() < history_due {
                    continue;
                }
                history_due = std::time::Instant::now() + HISTORY_POLL;
                #[cfg(not(test))]
                poll_history(&state);
                poll_import_request(&state);
                #[cfg(not(test))]
                run_window_requests(&state, &civil_engine::composer_import::import_dir());
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// One panel job, from the worker loop.
fn run_job(state: &Mutex<State>, job: Job) {
    match job {
        Job::Selection { sender, handles, epoch } => {
            // The tag reads below are host requests too, so check before
            // the first one: a closed tab's request never returns.
            if !current_binding(state, epoch) {
                return;
            }
            let project = project_name_via_sender(&*sender);
            if !current_binding(state, epoch) {
                return;
            }
            let values = selection_values(&*sender, project.as_deref(), &handles);
            {
                let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                // A newer refresh or notification already owns the panel,
                // or the tab closed while the reads ran.
                if !job_is_current(&st, epoch) {
                    return;
                }
                st.properties_values = values.clone();
            }
            crate::notif::trace(|| format!("properties {:?}", values.get(PROPERTIES_TABLE)));
            let _ = sender.request(PluginRequest::UpdatePanel { panel_id: PROPERTIES_PANEL_ID.into(), values });
        }
        Job::Update { panel_id, values, sender, epoch } => {
            if !current_binding(state, epoch) {
                return;
            }
            let _ = sender.request(PluginRequest::UpdatePanel { panel_id, values });
        }
        Job::Restore { panel_id, sender, epoch } => {
            let values = {
                let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                if !job_is_current(&st, epoch) {
                    return;
                }
                if panel_id.as_str() == PROJECT_PANEL_ID {
                    // With the ticks still waiting for Apply.
                    let st = &mut *st;
                    show_pending(&st.project_values, &mut st.drawn_pending)
                } else {
                    st.properties_values.clone()
                }
            };
            if values.is_empty() {
                return;
            }
            let _ = sender.request(PluginRequest::UpdatePanel { panel_id, values });
        }
        Job::DocumentOpened { sender, tab, document } => run_document_opened(state, &*sender, tab, document),
    }
}

/// A document opened in the bound tab: follow the new drawing's project link
/// and replace what the panels show. The reads block, so this runs on the
/// worker; the generation checks make a newer open, a command (which refreshes
/// the panels itself) or a closed tab win.
fn run_document_opened(state: &Mutex<State>, sender: &dyn PluginRequestSender, tab: u64, document: u64) {
    if !document_is_current(state, tab, document) {
        return;
    }
    let project = project::current_via_sender(sender);
    if !document_is_current(state, tab, document) {
        return;
    }
    // The same drawn sets `refresh` reads through a `HostApi`, through the
    // sender here: a few small layer reads (see `crate::drawn`).
    let contents = ProjectContents::read(project.as_ref(), &mut drawn::SenderSource(sender));
    let name = project.as_ref().map(|p| p.name.as_str());
    let project_vals = contents.values(name);
    let properties_vals = {
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        if st.tab_closed || st.tab_id != Some(tab) || st.document_generation != document {
            return;
        }
        let dir = project.as_ref().map(|p| p.dir.clone());
        st.watch = match &dir {
            Some(dir) => history_watch::Watch::bound(dir),
            None => history_watch::Watch::new(),
        };
        st.watch_project = dir;
        st.watch_generation = st.watch_generation.wrapping_add(1);
        st.project_values = project_vals.clone();
        // Ticks waiting for Apply were about the old drawing.
        st.drawn_pending.clear();
        // A selection read or a "drawing changed" notice that arrived after
        // the open owns the properties panel; a fresh drawing shows nothing
        // selected.
        if st.selection.is_empty() && !st.notice_shown {
            let values = properties_values(name, None, None);
            st.properties_values = values.clone();
            Some(values)
        } else {
            None
        }
    };
    let _ = sender.request(PluginRequest::UpdatePanel { panel_id: PROJECT_PANEL_ID.into(), values: project_vals });
    if let Some(values) = properties_vals {
        let _ = sender.request(PluginRequest::UpdatePanel { panel_id: PROPERTIES_PANEL_ID.into(), values });
    }
}

/// Whether the binding is still the document a queued job was decided for.
fn document_is_current(state: &Mutex<State>, tab: u64, document: u64) -> bool {
    let st = state.lock().unwrap_or_else(|e| e.into_inner());
    !st.tab_closed && st.tab_id == Some(tab) && st.document_generation == document
}

/// The history watcher's tick, on the worker loop: if a save entry the
/// watcher has not seen appeared in the bound project, redraw the alignments
/// it names that are drawn in the bound drawing. The watcher only takes an
/// entry once the engine marks its project writes finished, so the redraw
/// reads the files the save produced.
fn poll_history(state: &Mutex<State>) {
    if COMMANDS_RUNNING.load(Ordering::SeqCst) > 0 {
        return;
    }
    let tab_id = state.lock().unwrap_or_else(|e| e.into_inner()).tab_id.unwrap_or(NO_TAB);
    let _busy = BusyFlag::set(tab_id);
    // A command may have started between the check and the flag: let it go
    // first (its entry stays unseen, the next tick takes it).
    if COMMANDS_RUNNING.load(Ordering::SeqCst) > 0 {
        return;
    }
    poll_history_inner(state);
}

fn poll_history_inner(state: &Mutex<State>) {
    let pending = {
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        if st.tab_closed {
            return;
        }
        let (Some(sender), Some(dir)) = (st.sender.clone(), st.watch_project.clone()) else { return };
        let generation = st.watch_generation;
        let what = st.watch.poll(Some(&dir));
        let scan = st.watch.take_scan();
        let points = st.watch.take_points();
        if what.is_none() && !scan {
            return;
        }
        Pending { sender, dir, generation, what, scan, points }
    };
    {
        // The tab may have closed or the project changed since the poll:
        // the redraw must not write to the new binding.
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        if st.tab_closed || st.watch_generation != pending.generation || st.watch_project.as_deref() != Some(pending.dir.as_path()) {
            // The saves the poll took were not drawn: give them back, so the
            // new binding (or the reopened tab) draws them on a later poll.
            st.watch.retract();
            return;
        }
    }
    let name = pending.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let project = Project { name, dir: pending.dir };
    // Points an outside Restore put back: redrawn first, and the profile
    // views that project points join the views redrawn below.
    let mut what = pending.what;
    if !pending.points.is_empty() {
        match crate::point_watch::run(&pending.sender, &project, &pending.points) {
            Ok(out) => {
                if let Some(what) = &mut what {
                    for a in out.view_alignments {
                        if !what.profiles.iter().any(|q| q.eq_ignore_ascii_case(&a)) {
                            what.profiles.push(a);
                        }
                    }
                }
            }
            Err(e) => {
                let _ = pending.sender.request(PluginRequest::PushError(format!("Civil-OCS: the point redraw after a restore failed: {e}")));
            }
        }
    }
    if let Some(what) = &what {
        // Networks the Utilities window saved (U4): their plan, 3D, markers
        // and section views first, so the profile views redrawn below read
        // the conflict check run again here.
        if !what.networks.is_empty() {
            if let Err(e) = crate::utility_watch::run(&pending.sender, &project, &what.networks) {
                let _ = pending
                    .sender
                    .request(PluginRequest::PushError(format!("Civil-OCS: the utilities redraw after a save failed: {e}")));
            }
        }
        if let Err(e) = history_watch::redraw(&pending.sender, &project, what) {
            let _ = pending
                .sender
                .request(PluginRequest::PushError(format!("Civil-OCS: the version-history redraw failed: {e}")));
        }
    }
    // After the alignments and profile views: a save marks the corridors
    // that use it out of date, and the ticked ones are rebuilt here.
    if pending.scan {
        if let Err(e) = crate::corridor_watch::run(&pending.sender, &project) {
            let _ = pending
                .sender
                .request(PluginRequest::PushError(format!("Civil-OCS: the corridor rebuild after a save failed: {e}")));
        }
    }
    // F2.3: whatever the save left out of date (or a rebuild cleared) shows
    // in the drawing; a step of its own when the rebuild above had none.
    if let Err(e) = crate::stale_cue::sync_via(&pending.sender, &project, true) {
        let _ = pending.sender.request(PluginRequest::PushError(format!("Civil-OCS: the OUT OF DATE marks were not updated: {e}")));
    }
}

/// The cut line's tick, on the worker loop: show the bound project's live
/// Sections window cut line in the bound drawing, or remove it. Skipped
/// while a command runs, as the history redraw is. Its writes open no undo
/// scope (see [`crate::section_cut_watch`]); a failure only leaves the line
/// as it was, so it is not reported: this runs ten times a second.
#[cfg_attr(test, allow(dead_code))]
fn poll_section_cut(state: &Mutex<State>) {
    if COMMANDS_RUNNING.load(Ordering::SeqCst) > 0 {
        return;
    }
    let (sender, dir, generation, mut cut, mut region) = {
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        if st.tab_closed {
            return;
        }
        let Some(sender) = st.sender.clone() else { return };
        let cut = std::mem::take(&mut st.cut);
        let region = std::mem::take(&mut st.region_live);
        (sender, st.watch_project.clone(), st.watch_generation, cut, region)
    };
    cut.follow(generation);
    let _ = cut.tick(&*sender, dir.as_deref(), std::time::Instant::now());
    // F1.7: the composer's selected region, the same way.
    region.follow(generation);
    let _ = region.tick(&*sender, dir.as_deref(), std::time::Instant::now());
    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    // A binding that changed meanwhile starts over (`CutWatch::follow`).
    if st.watch_generation == generation {
        st.cut = cut;
        st.region_live = region;
    }
}

/// The worker tick that shows a composer's wait for lines in the properties
/// panel: while a live request exists the panel says to run Import Polylines
/// (its button below does), and when the request goes the cached values come
/// back. Only while the properties panel is shown and its tab is open.
fn poll_import_request(state: &Mutex<State>) {
    let waiting = civil_engine::composer_import::live_request(&civil_engine::composer_import::import_dir());
    start_import_pick(state, waiting.as_ref());
    let (sender, values) = {
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        if st.tab_closed || !st.properties_shown || st.import_waiting == waiting.is_some() {
            return;
        }
        let Some(sender) = st.sender.clone() else { return };
        st.import_waiting = waiting.is_some();
        let values = match &waiting {
            Some(request) => import_waiting_values(&request.piece),
            None => st.properties_values.clone(),
        };
        (sender, values)
    };
    // An empty cache has nothing to put back: clear the table.
    let values = if values.is_empty() {
        HashMap::from([(PROPERTIES_TABLE.to_string(), DialogValue::Table(Vec::new()))])
    } else {
        values
    };
    let _ = sender.request(PluginRequest::UpdatePanel { panel_id: PROPERTIES_PANEL_ID.into(), values });
}

/// A composer's Import from drawing starts the pick in OCS by itself
/// (user, 2026-11-30: pressing a second button in OCS was "awful"): a new
/// live request runs Import Polylines once on the active drawing; the user
/// only switches to OCS and picks.
fn start_import_pick(state: &Mutex<State>, waiting: Option<&civil_engine::composer_import::Request>) {
    let sender = {
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(request) = waiting else {
            st.import_started = None;
            return;
        };
        if st.import_started.as_deref() == Some(request.token.as_str()) {
            return;
        }
        let Some(sender) = st.sender.clone() else { return };
        st.import_started = Some(request.token.clone());
        sender
    };
    let _ = sender.request(PluginRequest::ExecuteCommand("RD_COMPOSERPLINES".into()));
}

/// Hunt (pattern 3): a command an editor window asked OCS to run (the
/// composer's **Insert in Drawing**) starts by itself on the active
/// drawing, as Import from drawing does: no second button in OCS. Each
/// request runs once (`civil_engine::composer_import::take_runs`).
fn run_window_requests(state: &Mutex<State>, dir: &std::path::Path) {
    let Some(sender) = state.lock().unwrap_or_else(|e| e.into_inner()).sender.clone() else { return };
    for line in civil_engine::composer_import::take_runs(dir) {
        let _ = sender.request(PluginRequest::ExecuteCommand(line));
    }
}

/// The properties table while a composer waits for lines from the drawing.
fn import_waiting_values(piece: &str) -> HashMap<String, DialogValue> {
    let mut values = HashMap::new();
    values.insert(
        PROPERTIES_TABLE.to_string(),
        DialogValue::Table(vec![
            strings(&["Composer waiting", piece]),
            // The button left this panel (2026-11-24): the row names where
            // the ribbon has it.
            // The pick starts by itself (start_import_pick); the ribbon
            // button is named for a pick that was cancelled.
            strings(&["Next", &format!("pick the lines in the drawing, then Enter (if cancelled: {})", civil_ribbon::place_of("RD_COMPOSERPLINES").map_or_else(|| "Import Polylines".to_string(), |p| p.full_path()))]),
        ]),
    );
    values
}

/// A history redraw decided by a poll, with the binding it was decided for.
struct Pending {
    sender: Arc<dyn PluginRequestSender>,
    dir: PathBuf,
    generation: u64,
    /// The redraw a new outside save calls for, if any.
    what: Option<history_watch::Redraw>,
    /// Whether the corridors a save marked out of date are to be rebuilt.
    scan: bool,
    /// Outside saves that wrote the points or the description keys: the
    /// points are redrawn ([`crate::point_watch`]).
    points: Vec<String>,
}

/// Whether a queued job may still send: its epoch still owns the panel and the
/// bound tab is open.
///
/// The worker checks this right before every blocking request, reads included.
/// A request for a closed tab never returns, so sending one would stop the
/// worker for good; the check makes a job queued before `DocumentTabClosed`
/// harmless even when the close arrives while it waits.
fn job_is_current(st: &State, epoch: u64) -> bool {
    !st.tab_closed && st.epoch == epoch
}

/// [`job_is_current`] with the state lock taken here.
fn current_binding(state: &Mutex<State>, epoch: u64) -> bool {
    let st = state.lock().unwrap_or_else(|e| e.into_inner());
    job_is_current(&st, epoch)
}

#[derive(Clone)]
pub struct Panels {
    state: Arc<Mutex<State>>,
    /// Standard `Sender` is `Send` but not `Sync`, and `BuiltinPlugin` must be
    /// `Sync`; the lock is held only for the non-blocking `send`.
    jobs: Arc<Mutex<Sender<Job>>>,
}

impl Panels {
    pub fn new() -> Self {
        let state = Arc::new(Mutex::new(State::default()));
        let jobs = Arc::new(Mutex::new(spawn_worker(&state)));
        Self { state, jobs }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn enqueue(&self, job: Job) {
        // A failed send means the worker is gone; panels then stay as they
        // are and the next command's refresh repairs them.
        let _ = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).send(job);
    }

    /// Point the notification path and the history watcher at the tab of the
    /// host call running now (see [`State::bind`]), retiring the worker when
    /// the tab changes or the old one closed.
    ///
    /// A worker can be blocked for ever in a request sent just before its
    /// tab closes: the host defers requests for a tab it no longer has. A
    /// binding move must retire it too: the request it was inside may be
    /// deferred for the old tab, and that tab's later close notification is
    /// ignored (it is no longer ours), so nothing else would replace the
    /// worker and every later job would queue behind it for good. Replacing
    /// the channel leaves the blocked thread where it is (it holds no lock
    /// while it waits) and gives every later job a fresh worker. Jobs still
    /// queued on the old channel are dropped with it: they name the old tab.
    fn rebind(&self, tab_id: u64, sender: Option<Box<dyn PluginRequestSender>>, project: Option<PathBuf>) {
        let retire = {
            let mut st = self.lock();
            let retire = st.tab_closed || st.tab_id != Some(tab_id);
            // Ticks waiting for Apply were made looking at the old tab's
            // drawing: they are not about this one. This is the only place
            // that sees the move (every dispatch binds here before its
            // command runs, so `refresh` and Apply already find the new tab).
            if retire {
                st.drawn_pending.clear();
            }
            st.bind(tab_id, sender);
            // This command read the drawing through its own `HostApi`: a
            // document-opened read queued before it is out of date.
            st.document_generation = st.document_generation.wrapping_add(1);
            if retire {
                st.watch_generation = st.watch_generation.wrapping_add(1);
            }
            if st.watch_project != project {
                // Another drawing's project: its history is not new saves.
                // The baseline is taken now, not on the first poll: the
                // command that binds the project may write a save (a delete
                // or a restore), and that save must still count as new when
                // the watcher next polls (the dispatch binds before it runs).
                st.watch = match &project {
                    Some(dir) => history_watch::Watch::bound(dir),
                    None => history_watch::Watch::new(),
                };
                st.watch_project = project;
                st.watch_generation = st.watch_generation.wrapping_add(1);
            }
            retire
        };
        // The state (tab, sender, project) is already the new one when the
        // fresh worker starts, so it cannot act on the old binding.
        if retire {
            *self.jobs.lock().unwrap_or_else(|e| e.into_inner()) = spawn_worker(&self.state);
        }
    }

    /// Follow the running command's drawing: its tab, its request sender and
    /// its project folder's history. Called after every dispatch, so a
    /// project opened or switched by a command is watched from then on.
    pub fn watch(&self, host: &mut dyn HostApi) {
        let tab_id = host.tab_id();
        let sender = host.plugin_request_sender();
        let project = project::current(host).ok().map(|p| p.dir);
        self.rebind(tab_id, sender, project);
    }

    /// Register both panels and fill them, once, at plugin load. The
    /// Project Browser opens with it (user, 2026-11-24: on by default);
    /// Object Properties stays hidden until asked for.
    pub fn load(&self, host: &mut dyn HostApi) {
        // The host call must not run under the state lock: a host that serves
        // it on another thread and comes back for the state would deadlock.
        let registered = host.register_panel(project_panel()) & host.register_panel(properties_panel());
        self.lock().registered = registered;
        self.rebind(host.tab_id(), host.plugin_request_sender(), None);
        if registered && host.toggle_panel(PROJECT_PANEL_ID, Some(true)) {
            self.lock().project_shown = true;
        }
        self.refresh(host);
    }

    /// Show the Project Browser if it is hidden (A14: List Alignments is
    /// its Alignments section). A panel already open stays as it is; a
    /// host that does not show it changes nothing.
    pub fn show_project(&self, host: &mut dyn HostApi) {
        let registered = self.lock().registered;
        if registered && host.toggle_panel(PROJECT_PANEL_ID, Some(true)) {
            self.lock().project_shown = true;
        }
    }

    /// Re-read the project folder and the drawing selection and update both
    /// panels. Cheap enough to run when the panels are shown; `RD_PANELS`
    /// runs it even when they are hidden.
    pub fn refresh(&self, host: &mut dyn HostApi) -> bool {
        // The host call belongs to the active tab; follow it (see `State::bind`).
        let tab_id = host.tab_id();
        let sender = host.plugin_request_sender();
        let project = project::current(host).ok();
        let contents = ProjectContents::read(project.as_ref(), &mut drawn::HostSource(host));
        let project_vals = contents.values(project.as_ref().map(|p| p.name.as_str()));

        let selection = host.selection();
        let (tag, data) = match host_selection(host, project.as_ref(), &selection) {
            Some((tag, data)) => (Some(tag), data),
            None => (None, None),
        };
        let properties_vals = properties_values(project.as_ref().map(|p| p.name.as_str()), tag.as_ref(), data.as_ref());

        let registered = {
            let st = self.lock();
            st.registered
        };
        let registered = if registered {
            true
        } else {
            host.register_panel(project_panel()) & host.register_panel(properties_panel())
        };
        {
            // This refresh writes the panel directly (through `HostApi`, on
            // the dispatch thread). Bump the epoch so a queued notification
            // update cannot overwrite the fresh values afterwards, and the
            // document generation so a queued document-opened read cannot.
            let mut st = self.lock();
            st.epoch = st.epoch.wrapping_add(1);
            st.document_generation = st.document_generation.wrapping_add(1);
        }
        // Ticks waiting for Apply outlive a refresh (every command ends in
        // one), as long as their rows are still there.
        // Ticks made in another tab's drawing were cleared when the
        // dispatch bound this one ([`Panels::rebind`]).
        // A command that switched the project: its lists are other objects,
        // even where a line reads the same (a copied project).
        let project_shown = {
            let mut st = self.lock();
            st.keep_ticks_of(project.as_ref().map(|p| p.dir.as_path()));
            show_pending(&project_vals, &mut st.drawn_pending)
        };
        let updated = host.update_panel(PROJECT_PANEL_ID, project_shown)
            & host.update_panel(PROPERTIES_PANEL_ID, properties_vals.clone());
        let mut st = self.lock();
        st.registered = registered & updated;
        st.selection = selection;
        // A refresh replaces whatever the panel showed, notice included.
        st.notice_shown = false;
        st.project_values = project_vals;
        st.properties_values = properties_vals;
        drop(st);
        self.rebind(tab_id, sender, project.as_ref().map(|p| p.dir.clone()));
        registered & updated
    }

    /// Refresh the panels when either may be visible. Commands call this after
    /// they run so the list follows alignment edits without a manual refresh.
    pub fn after_command(&self, host: &mut dyn HostApi) {
        let st = self.lock();
        let shown = st.project_shown || st.properties_shown;
        drop(st);
        if shown {
            self.refresh(host);
        }
    }

    /// Show or hide `target`. Returns the new state, or an error when the host
    /// refused to toggle one of the panels.
    pub fn toggle(&self, host: &mut dyn HostApi, target: Target) -> Result<bool, String> {
        let show = {
            let mut st = self.lock();
            // `RD_PANELS` opens both unless both were already open, so from one
            // panel it opens the other rather than closing the visible one.
            let show = match target {
                Target::Project => !st.project_shown,
                Target::Properties => !st.properties_shown,
                Target::Both => !(st.project_shown && st.properties_shown),
            };
            match target {
                Target::Project => st.project_shown = show,
                Target::Properties => st.properties_shown = show,
                Target::Both => {
                    st.project_shown = show;
                    st.properties_shown = show;
                }
            }
            show
        };
        let (project, properties) = match target {
            Target::Project => (host.toggle_panel(PROJECT_PANEL_ID, Some(show)), true),
            Target::Properties => (true, host.toggle_panel(PROPERTIES_PANEL_ID, Some(show))),
            Target::Both => (
                host.toggle_panel(PROJECT_PANEL_ID, Some(show)),
                host.toggle_panel(PROPERTIES_PANEL_ID, Some(show)),
            ),
        };
        if project && properties {
            Ok(show)
        } else {
            // The host keeps its own state; put ours back so the next press
            // sends the same request again.
            let mut st = self.lock();
            if target != Target::Properties {
                st.project_shown = !show;
            }
            if target != Target::Project {
                st.properties_shown = !show;
            }
            Err(match target {
                Target::Project => "the host did not toggle the Project Browser panel".into(),
                Target::Properties => "the host did not toggle the Civil Properties panel".into(),
                Target::Both => "the host did not toggle the Project Browser and Civil Properties panels".into(),
            })
        }
    }

    /// `on_notification`'s entry point: selection changes and panel control
    /// events.
    pub fn on_notification(&self, notification: &HostNotification) {
        match notification {
            HostNotification::SelectionChangedV4 { tab_id, handles } => {
                let (bound, closed) = {
                    let st = self.lock();
                    (st.tab_id, st.tab_closed)
                };
                match tab_event(bound, closed, *tab_id) {
                    TabEvent::Ours => self.selection_changed(handles),
                    TabEvent::OtherDrawing => self.show_drawing_changed(),
                    TabEvent::Gone => {}
                }
            }
            // API 22 and later: the host sends this digest INSTEAD OF the two
            // handle-list variants (see `notif`). The handles are read off
            // this thread and take the same path.
            HostNotification::SelectionChangedDigest { tab_id, revision, count } => {
                let (bound, closed, shown, sender) = {
                    let st = self.lock();
                    (st.tab_id, st.tab_closed, st.properties_shown, st.sender.clone())
                };
                match tab_event(bound, closed, *tab_id) {
                    // A hidden panel reads nothing (`should_read_selection`).
                    TabEvent::Ours if shown => {
                        let panels = self.clone();
                        crate::notif::selection(crate::notif::Consumer::Panels, sender, *tab_id, *revision, *count, Box::new(move |handles| panels.selection_changed(handles)));
                    }
                    TabEvent::Ours => {}
                    TabEvent::OtherDrawing => self.show_drawing_changed(),
                    TabEvent::Gone => {}
                }
            }
            // The tab-independent variant is only safe to use when `on_load`
            // gave us no tab id.
            HostNotification::SelectionChanged { handles } => {
                if self.lock().tab_id.is_none() {
                    self.selection_changed(handles);
                }
            }
            HostNotification::DocumentTabClosed { tab_id } => {
                let mut st = self.lock();
                if st.tab_id == Some(*tab_id) {
                    st.tab_closed = true;
                    // Invalidate every job queued before the close: it still
                    // names this tab's sender, and the worker must not send.
                    st.epoch = st.epoch.wrapping_add(1);
                    // A history redraw decided for this tab must not write
                    // after it is gone either.
                    st.watch_generation = st.watch_generation.wrapping_add(1);
                    st.document_generation = st.document_generation.wrapping_add(1);
                }
            }
            HostNotification::DocumentOpened { tab_id } => {
                let queued = {
                    let mut st = self.lock();
                    if st.tab_id != Some(*tab_id) || st.tab_closed {
                        return;
                    }
                    // Ticks waiting for Apply were about the old drawing.
                    // Dropped here, not only when the queued read lands: a
                    // command run before it (it outdates that read) must not
                    // find them.
                    st.drawn_pending.clear();
                    let Some(sender) = st.sender.clone() else { return };
                    // The tab's whole document was replaced: its tags, its
                    // selection and its project link may all be new. Stop the
                    // watcher before its next tick can redraw the old
                    // project into the new drawing, and let a worker read the
                    // new link (it has no `HostApi`).
                    st.selection.clear();
                    st.notice_shown = false;
                    st.epoch = st.epoch.wrapping_add(1);
                    st.document_generation = st.document_generation.wrapping_add(1);
                    st.watch = history_watch::Watch::new();
                    st.watch_project = None;
                    st.watch_generation = st.watch_generation.wrapping_add(1);
                    (sender, *tab_id, st.document_generation)
                };
                self.enqueue(Job::DocumentOpened { sender: queued.0, tab: queued.1, document: queued.2 });
            }
            HostNotification::PanelAction { panel_id, action, control_id, .. } => {
                if panel_id == PROJECT_PANEL_ID && action == "click" {
                    if let Some((table, tick)) = tick_of(control_id) {
                        self.ticked(table, tick);
                    }
                } else if panel_id == PROJECT_PANEL_ID || panel_id == PROPERTIES_PANEL_ID {
                    // A table cell, row or text field was edited in the host's
                    // copy. Put our read-only values back.
                    if matches!(action.as_str(), "cell_change" | "add_row" | "remove_row" | "change") {
                        self.restore(panel_id);
                    }
                }
            }
            _ => {}
        }
    }

    /// The selected handle's alignment tag changed: queue a read of it and the
    /// project folder, then update the properties panel.
    ///
    /// The reads block on the host, so they run on the worker thread (module
    /// docs); only the cheap bookkeeping happens here, on the runner thread.
    fn selection_changed(&self, handles: &[Handle]) {
        let (sender, epoch) = {
            let mut st = self.lock();
            if !should_read_selection(st.properties_shown, st.notice_shown, &st.selection, handles) {
                return;
            }
            st.selection = handles.to_vec();
            st.notice_shown = false;
            st.epoch = st.epoch.wrapping_add(1);
            (st.sender.clone(), st.epoch)
        };
        let Some(sender) = sender else { return };
        self.enqueue(Job::Selection { sender, handles: handles.to_vec(), epoch });
    }

    /// The active drawing is no longer the one the panel is bound to: say so
    /// instead of silently showing the last drawing's alignment.
    ///
    /// The host routes an `UpdatePanel` by the *sender's* tab, not the active
    /// one, and serves it from that tab's session while the tab still exists
    /// (`DrainPluginRequests` loops every tab). A closed tab is the exception:
    /// the host defers the request for ever and the blocking send would freeze
    /// this process, so [`TabEvent::Gone`] never reaches here.
    fn show_drawing_changed(&self) {
        let (sender, shown) = {
            let st = self.lock();
            (st.sender.clone(), st.properties_shown)
        };
        let Some(sender) = sender.filter(|_| shown) else { return };
        let values = drawing_changed_values();
        let epoch = {
            let mut st = self.lock();
            st.properties_values = values.clone();
            st.notice_shown = true;
            st.epoch = st.epoch.wrapping_add(1);
            st.epoch
        };
        self.enqueue(Job::Update { panel_id: PROPERTIES_PANEL_ID.into(), values, sender, epoch });
    }

    /// A tick box, Tick All or Untick All was pressed in the Project Browser:
    /// note what the user wants and show it (the boxes, the rows' "to be
    /// drawn" notes, the summary and Apply). Nothing is drawn until Apply:
    /// a panel press has no `HostApi`.
    fn ticked(&self, table: &str, tick_pressed: Tick) {
        let (sender, epoch, values) = {
            let mut st = self.lock();
            if st.tab_closed {
                return;
            }
            let st = &mut *st;
            tick(&st.project_values, &mut st.drawn_pending, table, tick_pressed);
            let mut values = show_pending(&st.project_values, &mut st.drawn_pending);
            // Only this kind's rows changed.
            values.retain(|id, _| id.strip_prefix(table).is_some_and(|rest| rest.starts_with('_')));
            (st.sender.clone(), st.epoch, values)
        };
        let Some(sender) = sender else { return };
        self.enqueue(Job::Update { panel_id: PROJECT_PANEL_ID.into(), values, sender, epoch });
    }

    /// Put back the cached (read-only) values after the host applied an edit
    /// to a text field or table in one of our panels.
    ///
    /// A closed binding's request would never return, so it stays silent
    /// until a command in a live tab binds again.
    fn restore(&self, panel_id: &str) {
        let (sender, epoch) = {
            let st = self.lock();
            if st.tab_closed {
                return;
            }
            (st.sender.clone(), st.epoch)
        };
        let Some(sender) = sender else { return };
        self.enqueue(Job::Restore { panel_id: panel_id.into(), sender, epoch });
    }
}

/// Whether a selection change is worth reading for the properties panel.
///
/// The host sends `SelectionChanged` in every session, shown or not, and each
/// read costs up to [`MAX_PROBES`] round trips plus `Settings::load` and the
/// project folder reads. So read only while the properties panel is shown, and
/// only when the selection actually changed. Showing a hidden panel goes
/// through `RD_PANELPROPS`, which refreshes from `HostApi::selection` first.
///
/// `notice` covers the exception: while the panel says "Drawing changed", the
/// cached selection is not on screen. Switching back to the bound drawing
/// re-sends the selection it already had (the host keys the notification by
/// tab and fingerprint), so matching handles still need a read to replace the
/// notice with the drawing's real selection, empty or not.
fn should_read_selection(shown: bool, notice: bool, cached: &[Handle], handles: &[Handle]) -> bool {
    shown && (notice || cached != handles)
}

/// What a tab-scoped selection notification means for the properties panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabEvent {
    /// From the tab this process is bound to: read its tag.
    Ours,
    /// Another drawing is active and the bound tab is still open, so its
    /// sender can still update the panel.
    OtherDrawing,
    /// Another drawing is active and the bound tab closed: its sender is
    /// unusable, so leave the panel as it is.
    Gone,
}

/// `bound` is `None` only before `on_load` binds a tab, or on a host that
/// cannot name its tab; then accept every notification.
fn tab_event(bound: Option<u64>, tab_closed: bool, notification_tab: u64) -> TabEvent {
    match bound {
        None => TabEvent::Ours,
        Some(t) if t == notification_tab => TabEvent::Ours,
        Some(_) if tab_closed => TabEvent::Gone,
        Some(_) => TabEvent::OtherDrawing,
    }
}

/// Values for the properties panel while another drawing is active.
///
/// Kept short: the Value column is narrow, and "Drawing changed: press
/// Refresh" was clipped to "Drawing changed: pre…", hiding the instruction.
fn drawing_changed_values() -> HashMap<String, DialogValue> {
    let mut values = HashMap::new();
    values.insert(
        PROPERTIES_TABLE.to_string(),
        DialogValue::Table(vec![strings(&["Drawing changed", "press Refresh"])]),
    );
    values
}

/// The current project, as `project::current` resolves it, read through the
/// request sender: the drawing's `CIVIL/PROJECT` XRecord, else the last
/// project chosen with `RD_PROJECT`. A link to a missing project names no
/// project here either (see `project::resolve`): the panel must not show
/// another project's data for a drawing linked elsewhere.
fn project_name_via_sender(sender: &dyn PluginRequestSender) -> Option<String> {
    project::current_via_sender(sender).map(|p| p.name)
}

/// Every profile of the project, as (alignment name, profile), in the
/// alignments' order.
fn all_profiles(p: &Project, alignments: &[AlignmentData]) -> Vec<(String, ProfileData)> {
    let mut out = Vec::new();
    for a in alignments {
        let Some(name) = a.name.as_deref() else { continue };
        for profile in p.profiles(name) {
            out.push((name.to_string(), profile));
        }
    }
    out
}

/// The first `CIVIL` tag of an object the panels show among `handles`, read
/// through the request sender (for use outside a [`HostApi`] call).
fn read_selection_tag(sender: &dyn PluginRequestSender, handles: &[Handle]) -> Option<Tag> {
    for &handle in handles.iter().take(MAX_PROBES) {
        let request = PluginRequest::ReadRecord { handle, app_name: draw::XDATA_APP.into() };
        let Ok(PluginResponse::Record(Some(record))) = sender.request(request) else { continue };
        let Some(tag) = Tag::from_record(&record) else { continue };
        if shown_kind(&tag) {
            return Some(tag);
        }
    }
    None
}

/// What Civil Properties shows for the selection `handles` of the drawing
/// behind `sender`, in project `project`: the tag read from the drawing,
/// its record from the project folder.
pub(crate) fn selection_values(sender: &dyn PluginRequestSender, project: Option<&str>, handles: &[Handle]) -> HashMap<String, DialogValue> {
    match read_selection_tag(sender, handles) {
        Some(tag) => {
            let data = open_selection(project, &tag);
            properties_values(project, Some(&tag), data.as_ref())
        }
        None => properties_values(project, None, None),
    }
}

/// The first object the panels show among `handles`, read through `host`,
/// with its record from the project folder when that still holds it.
fn host_selection(host: &dyn HostApi, project: Option<&Project>, handles: &[Handle]) -> Option<(Tag, Option<SelectionData>)> {
    let tag = handles.iter().take(MAX_PROBES).filter_map(|&h| Tag::read(host, h)).find(shown_kind)?;
    let data = project.and_then(|p| selection_data(p, &tag));
    Some((tag, data))
}

/// What the Civil-OCS object selected in the drawing names, for the bare
/// commands Civil Properties' buttons run: with an object selected, "Edit
/// Alignment", "Edit Profile", "Edit Corridor", "Section Viewer" and the
/// rest open on it instead of asking which one.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Selected {
    /// The alignment the object is, or is built on.
    pub alignment: Option<String>,
    /// The corridor selected, or the only corridor on the selected alignment.
    pub corridor: Option<String>,
    /// The sample line group selected (its lines or its section views), as
    /// `alignment/group`.
    pub sample_group: Option<String>,
}

/// [`Selected`] for the drawing's selection; all `None` with no Civil-OCS
/// object selected (or one the project folder no longer holds).
pub(crate) fn selected(host: &dyn HostApi, p: &Project) -> Selected {
    let Some((_, Some(data))) = host_selection(host, Some(p), &host.selection()) else { return Selected::default() };
    let mut out = Selected::default();
    match data {
        SelectionData::Alignment { data, .. } => out.alignment = data.name,
        SelectionData::ProfileView { view, .. } => out.alignment = Some(view.alignment),
        SelectionData::Profile { data, .. } => out.alignment = Some(data.alignment),
        SelectionData::Surface { .. } => {}
        SelectionData::Corridor { data, .. } => {
            out.alignment = Some(data.alignment.clone());
            out.corridor = Some(data.name.clone());
        }
        SelectionData::SampleLines { group, .. } => {
            out.sample_group = Some(format!("{}/{}", group.alignment, group.name));
            out.alignment = Some(group.alignment.clone());
        }
    }
    if out.corridor.is_none() {
        if let Some(a) = &out.alignment {
            let mut on: Vec<String> = p.corridors().into_iter().filter(|c| c.alignment.eq_ignore_ascii_case(a)).map(|c| c.name).collect();
            if on.len() == 1 {
                out.corridor = on.pop();
            }
        }
    }
    out
}

/// The project folder's record behind a drawing object's `CIVIL` tag.
pub(crate) fn selection_data(p: &Project, tag: &Tag) -> Option<SelectionData> {
    match tag.kind.as_str() {
        "ALIGN" => {
            let data = p.alignment_stored(&tag.name).ok()?;
            let name = data.name.clone().unwrap_or_else(|| tag.name.clone());
            let profiles = p.profiles(&name).into_iter().map(|pr| pr.name).collect();
            Some(SelectionData::Alignment { data, profiles })
        }
        "PVIEW" => {
            let mut views = p.profile_views();
            let i = {
                let names: Vec<&str> = views.iter().map(|v| v.name.as_str()).collect();
                find_stored(&names, &tag.name)?
            };
            let view = views.swap_remove(i);
            let data = p.alignment_stored(&view.alignment).ok();
            // The ones the view shows (`PROFILES=`).
            let profiles = p.profiles(&view.alignment).into_iter().map(|pr| pr.name).filter(|n| view.shows(n)).collect();
            Some(SelectionData::ProfileView { view, data, profiles })
        }
        "PROFILE" => {
            // A profile line's tag names the profile and the view that drew
            // it; the view names the alignment (several alignments may have
            // a profile of the same name).
            let view_name = tag.owner.as_deref()?;
            let mut views = p.profile_views();
            let i = {
                let names: Vec<&str> = views.iter().map(|v| v.name.as_str()).collect();
                find_stored(&names, view_name)?
            };
            let view = views.swap_remove(i);
            let mut profiles = p.profiles(&view.alignment);
            let j = {
                let names: Vec<&str> = profiles.iter().map(|pr| pr.name.as_str()).collect();
                find_stored(&names, &tag.name)?
            };
            let data = profiles.swap_remove(j);
            let alignment = p.alignment_stored(&view.alignment).ok();
            Some(SelectionData::Profile { view: view.name, data, alignment })
        }
        "SURF" => p.surface_stored(&tag.name).ok().map(|s| {
            let state = civil_engine::surface_state::read(&p.dir, &s.name);
            SelectionData::Surface { data: Box::new(s), state, paused: !civil_engine::update::auto_rebuild_on(&p.dir) }
        }),
        "CORR" => {
            let mut all = p.corridors();
            let i = {
                let names: Vec<&str> = all.iter().map(|c| c.name.as_str()).collect();
                find_stored(&names, &tag.name)?
            };
            let data = all.swap_remove(i);
            let state = civil_engine::corridor_state::read(&p.dir, &data.name);
            let captured = civil_engine::rme_corridor::CorridorQuantities::read(&p.dir, &data.name);
            let rme_export = captured.as_ref().map(|q| q.export_state(civil_engine::rme::Export::read(&p.dir).as_ref()));
            let rme = captured.map(|q| q.totals()).unwrap_or_default();
            let edges = civil_engine::corridor_edge::read(&p.dir, &data.name).edges;
            Some(SelectionData::Corridor { data: Box::new(data), out_of_date: state.out_of_date, rebuild_after_save: state.rebuild_after_save, paused: !civil_engine::update::auto_rebuild_on(&p.dir), rme, rme_export, edges })
        }
        "SAMP" | "SVIEW" => {
            // The tag names `<alignment>/<group>`; either name may hold a `/`.
            for a in p.alignments() {
                let Some(name) = a.name.clone() else { continue };
                let Some(group) = p.sample_groups(&name).into_iter().find(|g| format!("{name}/{}", g.name).eq_ignore_ascii_case(&tag.name)) else { continue };
                return Some(SelectionData::SampleLines { group: Box::new(group), alignment: Some(a) });
            }
            None
        }
        _ => None,
    }
}

/// [`selection_data`] for the project named, opened through the settings'
/// project root (the notification path, on the worker).
fn open_selection(project: Option<&str>, tag: &Tag) -> Option<SelectionData> {
    let root = Settings::load().projects_root;
    let p = Project::open(&root, project?).ok()?;
    selection_data(&p, tag)
}

/// `RD_PANELS [REFRESH]`: show or hide both panels, or just re-read the
/// project folder. Called from the command line and the panels' Refresh button.
pub fn command(panels: &Panels, host: &mut dyn HostApi, args: &str) {
    let arg = args.trim().to_ascii_uppercase();
    if let Some(table) = arg.strip_prefix("DRAWN") {
        return apply_drawn(panels, host, &table.trim().to_lowercase());
    }
    if !matches!(arg.as_str(), "" | "REFRESH") {
        host.push_error("Civil-OCS: RD_PANELS [REFRESH].");
        return;
    }
    let refreshed = panels.refresh(host);
    match arg.as_str() {
        "" => match panels.toggle(host, Target::Both) {
            Ok(show) => {
                let p = project::current(host).ok();
                let count = p.as_ref().map(|p| p.alignments().len()).unwrap_or(0);
                let name = p.map(|p| p.name).unwrap_or_else(|| "(no project)".into());
                if !refreshed {
                    host.push_error("Civil-OCS: the host did not accept the panel contents.");
                }
                host.push_info(&format!(
                    "Civil-OCS: panels {}. {} in project '{}'.",
                    if show { "shown" } else { "hidden" },
                    plural(count, "alignment"),
                    name
                ));
            }
            Err(e) => host.push_error(&format!("Civil-OCS: {e}.")),
        },
        "REFRESH" => {
            if refreshed {
                host.push_info("Civil-OCS: panels refreshed from the project folder.");
            } else {
                host.push_error("Civil-OCS: the host did not accept the panel contents.");
            }
        }
        _ => host.push_error("Civil-OCS: RD_PANELS [REFRESH]."),
    }
}

/// What Apply does for a kind: the names to draw and to remove. `slots` are
/// the kind's rows as the drawing is now (each line and whether it is
/// drawn), `names` the objects in the same order, `pending` the ticks the
/// user changed. A tick for a row that is gone or changed since is not in
/// `slots` and does nothing.
fn plan_drawn(slots: &[(String, bool)], names: &[String], pending: &HashMap<String, bool>) -> (Vec<String>, Vec<String>) {
    let (mut draw, mut remove) = (Vec::new(), Vec::new());
    for ((line, on), name) in slots.iter().zip(names) {
        match (*on, pending.get(line).copied().unwrap_or(*on)) {
            (false, true) => draw.push(name.clone()),
            (true, false) => remove.push(name.clone()),
            _ => {}
        }
    }
    (draw, remove)
}

/// `RD_PANELS DRAWN <table>` (the Apply button): draw every object ticked
/// since the last Apply and remove every one unticked, with the commands
/// the Draw and Remove buttons run, then refresh.
fn apply_drawn(panels: &Panels, host: &mut dyn HostApi, table: &str) {
    let Some(&(table, noun)) = DRAWN_KINDS.iter().find(|(t, _)| *t == table) else {
        return host.push_error("Civil-OCS: RD_PANELS DRAWN alignments|surfaces|corridors.");
    };
    let project = match project::current(host) {
        Ok(p) => p,
        Err(e) => return host.push_error(&format!("Civil-OCS: Apply: {e}")),
    };
    let contents = ProjectContents::read(Some(&project), &mut drawn::HostSource(host));
    let slots = drawn_slots_of(table, &contents.values(Some(&project.name)));
    let names: Vec<String> = match table {
        ALIGNMENTS_TABLE => contents.alignments.iter().map(|a| a.name.clone().unwrap_or_default()).collect(),
        SURFACES_TABLE => contents.surfaces.iter().map(|s| s.name.clone()).collect(),
        _ => contents.corridors.iter().map(|c| c.name.clone()).collect(),
    };
    // Taken: applied or not, these ticks are done with.
    let pending = panels.lock().drawn_pending.remove(table).unwrap_or_default();
    let (draw, remove) = plan_drawn(&slots, &names, &pending);
    if draw.is_empty() && remove.is_empty() {
        panels.refresh(host);
        return host.push_info(&format!("Civil-OCS: Apply: no {noun} to draw or remove; tick or untick one in the Project Browser first."));
    }
    // NAMES= takes a list in one undo step, single spaces written as `_`;
    // a name it can't carry (, = #, or spaces at an end or doubled, as
    // "L6000 - South ") goes alone, by its name.
    let carried = |n: &str| !n.contains([',', '=', '#', '_']) && n.trim() == n && !n.contains("  ");
    match table {
        ALIGNMENTS_TABLE => {
            for (list, run) in [(&remove, crate::commands::align_undraw as fn(&mut dyn HostApi, &str)), (&draw, crate::commands::align_draw)] {
                let (listed, alone): (Vec<&String>, Vec<&String>) = list.iter().partition(|n| carried(n));
                if !listed.is_empty() {
                    run(host, &format!("NAMES={}", listed.iter().map(|n| n.replace(' ', "_")).collect::<Vec<_>>().join(",")));
                }
                alone.into_iter().for_each(|n| run(host, n));
            }
        }
        SURFACES_TABLE => {
            remove.iter().for_each(|n| crate::commands::surf_undraw(host, n));
            draw.iter().for_each(|n| crate::commands::surf_draw(host, n));
        }
        _ => {
            remove.iter().for_each(|n| crate::commands::corr_undraw(host, n));
            for n in &draw {
                // `RD_CORRIDOR <alignment> NAME=<corridor>` rebuilds and
                // draws the stored corridor with its own settings.
                if let Some(c) = contents.corridors.iter().find(|c| &c.name == n) {
                    crate::commands::corridor(host, &format!("{} NAME={}", c.alignment, n.replace(' ', "_")));
                }
            }
        }
    }
    panels.refresh(host);
    host.push_info(&format!("Civil-OCS: Apply: {} drawn, {} removed from the drawing.", draw.len(), remove.len()));
}

/// `RD_PANELCIVIL`: show or hide only the Civil-OCS project panel.
pub fn command_project(panels: &Panels, host: &mut dyn HostApi, args: &str) {
    toggle_one(panels, host, args, Target::Project, PROJECT_PANEL_TITLE);
}

/// `RD_PANELPROPS`: show or hide only the Civil Properties panel.
pub fn command_properties(panels: &Panels, host: &mut dyn HostApi, args: &str) {
    toggle_one(panels, host, args, Target::Properties, PROPERTIES_PANEL_TITLE);
}

/// The one-panel commands: read the project first, then flip just that panel.
fn toggle_one(panels: &Panels, host: &mut dyn HostApi, args: &str, target: Target, title: &str) {
    let arg = args.trim();
    if !arg.is_empty() {
        host.push_error(&format!("Civil-OCS: {} takes no options.", command_name(target)));
        return;
    }
    let refreshed = panels.refresh(host);
    match panels.toggle(host, target) {
        Ok(show) => {
            if !refreshed {
                host.push_error("Civil-OCS: the host did not accept the panel contents.");
            }
            host.push_info(&format!("Civil-OCS: {title} panel {}.", if show { "shown" } else { "hidden" }));
        }
        Err(e) => host.push_error(&format!("Civil-OCS: {e}.")),
    }
}

fn command_name(target: Target) -> &'static str {
    match target {
        Target::Project => "RD_PANELCIVIL",
        Target::Properties => "RD_PANELPROPS",
        Target::Both => "RD_PANELS",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::DesignSpeed;
    use civil_engine::Point;
    use ocs_plugin_api::host::{
        CadDocumentReader, Document, DocumentReader, EntityPage, EntityType, ExtendedDataRecord, InteractiveCommand,
        XRecordEntry, XRecordValue,
    };
    use std::time::{Duration, Instant};

    #[test]
    fn the_watcher_and_a_command_take_turns() {
        // Serial: the flags are process-wide, dispatch tests take it too.
        let _l = FLAG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let state = Mutex::new(State::default());
        state.lock().unwrap().tab_id = Some(7);
        // A command running: the watcher skips its tick and stays idle.
        let guard = CommandGuard::enter(7);
        poll_history(&state);
        assert!(!WATCHER_BUSY.load(Ordering::SeqCst));
        drop(guard);
        // A redraw under way: a command waits for it to finish.
        WATCHER_TAB.store(7, Ordering::SeqCst);
        WATCHER_BUSY.store(true, Ordering::SeqCst);
        let releaser = thread::spawn(|| {
            thread::sleep(Duration::from_millis(150));
            WATCHER_BUSY.store(false, Ordering::SeqCst);
        });
        let t = Instant::now();
        let guard = CommandGuard::enter(7);
        assert!(t.elapsed() >= Duration::from_millis(100), "the command must wait for the redraw");
        drop(guard);
        releaser.join().unwrap();
        assert_eq!(COMMANDS_RUNNING.load(Ordering::SeqCst), 0);
        // A redraw in another tab: the command goes on at once.
        WATCHER_TAB.store(8, Ordering::SeqCst);
        WATCHER_BUSY.store(true, Ordering::SeqCst);
        let t = Instant::now();
        let guard = CommandGuard::enter(7);
        assert!(t.elapsed() < Duration::from_millis(100), "another tab's redraw must not stall the command");
        drop(guard);
        WATCHER_BUSY.store(false, Ordering::SeqCst);
        WATCHER_TAB.store(NO_TAB, Ordering::SeqCst);
    }

    #[test]
    fn the_busy_flag_clears_on_panic() {
        let _l = FLAG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let r = std::panic::catch_unwind(|| {
            let _busy = BusyFlag::set(3);
            assert!(WATCHER_BUSY.load(Ordering::SeqCst));
            panic!("boom");
        });
        assert!(r.is_err());
        assert!(!WATCHER_BUSY.load(Ordering::SeqCst));
    }

    fn alignment(name: &str, start_sta: f64, length: f64) -> AlignmentData {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, length), None)];
        AlignmentData {
            name: Some(name.to_owned()),
            sta_start: Some(start_sta),
            coord_geom: from_pis(&pis).unwrap(),
            ..Default::default()
        }
    }

    fn row<'a>(rows: &'a [Vec<String>], key: &str) -> &'a str {
        rows.iter().find(|r| r[0].as_str() == key).unwrap_or_else(|| panic!("no {key} row: {rows:?}"))[1].as_str()
    }

    /// The quick row is the panel's fourth control, above every section:
    /// the road's windows in workflow order, under their ribbon names, with
    /// ids no section button uses.
    #[test]
    fn the_project_panel_opens_with_the_roads_windows_one_click_away() {
        let p = project_panel();
        let rows: Vec<Vec<(String, String, String)>> = p
            .controls
            .iter()
            .filter_map(|c| match c {
                DialogControl::Row { controls, .. } => Some(
                    controls
                        .iter()
                        .filter_map(|b| match b {
                            DialogControl::Button { id, label, action, .. } => Some((id.clone(), label.clone(), action.clone().unwrap_or_default())),
                            // The header row: the project's name beside its button.
                            DialogControl::Text { id, .. } if id == PROJECT_FIELD => None,
                            other => panic!("a top row holds {other:?}"),
                        })
                        .collect(),
                ),
                _ => None,
            })
            .collect();
        assert_eq!(rows.len(), 3, "the header's Project… button, the Updates buttons, then the quick row");
        assert_eq!(rows[0], [(PROJECT_BUTTON.to_string(), "Project…".to_string(), "RD_PROJECT".to_string())]);
        let rows = &rows[1..];
        let labels: Vec<(&str, &str)> = rows[1].iter().map(|(_, l, a)| (l.as_str(), a.as_str())).collect();
        assert_eq!(
            labels,
            [("Edit Alignment", "RD_ALIGNWINDOW"), ("Edit Profile", "RD_PROFWINDOW"), ("Edit Corridor", "RD_CORREDIT"), ("Section Viewer", "RD_SECTIONWINDOW"), ("Earthwork", "RD_VOLUMES")]
        );
        assert!(matches!(p.controls[3], DialogControl::Row { .. }), "the quick row sits right under the Updates strip");
        assert!(p.controls[4..].iter().all(|c| matches!(c, DialogControl::Fields { .. } | DialogControl::Button { .. })), "the sections follow it");
        // The ribbon gives each of these commands the same label.
        let ribbon: Vec<(String, String)> = civil_ribbon::places().into_iter().map(|p| (p.line, p.label.to_string())).collect();
        for (id, label, action) in QUICK_BUTTONS {
            assert!(id.starts_with("quick_"), "{id}");
            assert!(ribbon.iter().any(|(c, l)| c == action && l == label), "the ribbon does not call {action} {label:?}");
        }
    }

    /// F2.2: the update strip says whether auto rebuild is on and what is
    /// out of date, with Rebuild Out of Date and Pause / Resume Auto Rebuild beside it.
    #[test]
    fn the_update_strip_reads_the_switch_and_the_stale_count() {
        assert_eq!(updates_text(false, 0, 0), "Auto rebuild on · everything up to date");
        assert_eq!(updates_text(false, 2, 0), "Auto rebuild on · 2 corridors out of date");
        assert_eq!(updates_text(true, 1, 3), "PAUSED · 1 corridor and 3 surfaces out of date · Resume rebuilds them");
        assert_eq!(updates_text(true, 0, 0), "PAUSED · everything up to date", "nothing for Resume to rebuild");
        // Civil Properties: the object's own setting never hides the pause.
        assert!(auto_rebuild_cell(true, false, "on (x)").starts_with("on (x)"));
        assert!(auto_rebuild_cell(true, true, "on (x)").contains("PAUSED"));
        assert!(auto_rebuild_cell(false, true, "on (x)").starts_with("off") && auto_rebuild_cell(false, false, "on (x)").starts_with("off"));
        // The strip counts only objects the project still has.
        let contents = ProjectContents {
            alignments: vec![],
            profiles: vec![],
            surfaces: vec![],
            corridors: vec![],
            stale: vec![CorridorState { name: "Deleted".into(), rebuild_after_save: true, out_of_date: Some("x".into()) }],
            stale_surfaces: vec![SurfaceState { name: "Gone".into(), auto_rebuild: true, out_of_date: Some("x".into()) }],
            drawn: Drawn::default(),
            others: vec![],
            refs: vec![],
            paused: true,
        };
        assert_eq!(contents.values(Some("Job"))[UPDATES_FIELD], DialogValue::Text("PAUSED · everything up to date".into()));
        assert_eq!(contents.values(None)[UPDATES_FIELD], DialogValue::Text("—".into()), "no project: the strip says nothing is waiting");
        let p = project_panel();
        let buttons: Vec<String> = p
            .controls
            .iter()
            .filter_map(|c| match c {
                DialogControl::Row { controls, .. } => Some(controls.iter().filter_map(|b| match b {
                    DialogControl::Button { action, .. } => action.clone(),
                    _ => None,
                })),
                _ => None,
            })
            .flatten()
            .collect();
        // The header's Project… button, then the strip's two; the quick
        // row follows (its own test).
        assert_eq!(buttons[..3], ["RD_PROJECT", "RD_REBUILD", "RD_AUTOREBUILD"]);
        assert!(p.controls.iter().any(|c| matches!(c, DialogControl::Text { id, .. } if id == UPDATES_FIELD)));
    }

    #[test]
    fn panels_have_the_agreed_titles_and_read_only_tables() {
        let p = project_panel();
        assert_eq!(p.id, PROJECT_PANEL_ID);
        assert_eq!(p.title, "Project Browser");
        // Each table sits in its own section with the buttons that run that
        // kind's bare commands; sections nest one level (point groups in
        // Points, profile views in Profiles…), and every section starts
        // collapsed but the three a road job lives in.
        #[derive(Default)]
        struct Found {
            sections: Vec<(String, Option<String>, usize)>,
            tables: Vec<(String, bool, bool)>,
            actions: Vec<(String, String, Option<String>)>,
        }
        fn walk(c: &DialogControl, depth: usize, f: &mut Found) {
            match c {
                DialogControl::Fields { id, title, controls, collapsed } => {
                    let open = [SURFACES_SECTION, ALIGNMENTS_SECTION, CORRIDORS_SECTION].contains(&id.as_str());
                    assert_eq!(*collapsed, !open, "section {id}: Surfaces, Alignments and Corridors start open, the rest collapsed");
                    assert!(depth <= 1, "section {id} is nested {depth} deep; the host is only known to update one level");
                    f.sections.push((id.clone(), title.clone(), depth));
                    for inner in controls {
                        match inner {
                            DialogControl::Table { id, label, allow_add, allow_delete, .. } => {
                                assert_eq!(*label, None, "the section's title names the table");
                                f.tables.push((id.clone(), *allow_add, *allow_delete));
                            }
                            DialogControl::Row { controls, .. } => {
                                for b in controls {
                                    match b {
                                        // The tick boxes, Tick All and Untick All: no command, the plugin hears the press.
                                        DialogControl::Button { id, action: None, .. } if tick_of(id).is_some() => {}
                                        DialogControl::Button { id, label, action, .. } => f.actions.push((id.clone(), label.clone(), action.clone())),
                                        // A drawn row's line (the kinds in DRAWN_KINDS).
                                        DialogControl::Label { id: c, .. } if c.contains("_row") => {}
                                        other => panic!("section {id} has a {other:?}"),
                                    }
                                }
                            }
                            DialogControl::Label { id: c, .. } if c.ends_with("_drawn_summary") => {}
                            DialogControl::Fields { .. } => walk(inner, depth + 1, f),
                            other => panic!("section {id} has a {other:?}"),
                        }
                    }
                }
                DialogControl::Text { .. } | DialogControl::Button { .. } => {}
                // The update strip's Rebuild Out of Date and Pause / Resume Auto Rebuild (F2.2).
                DialogControl::Row { controls, .. } if controls.iter().all(|b| matches!(b, DialogControl::Button { .. })) => {}
                // The header: the project's name with the Project… button (A10).
                DialogControl::Row { controls, .. } if matches!(controls.as_slice(), [DialogControl::Text { id, .. }, DialogControl::Button { id: b, .. }] if id == PROJECT_FIELD && b == PROJECT_BUTTON) => {}
                other => panic!("unexpected top-level control {other:?}"),
            }
        }
        let mut found = Found::default();
        p.controls.iter().for_each(|c| walk(c, 0, &mut found));
        // The ribbon's order, the road's steps at the top level; Manage
        // closes each of the four kinds that can be renamed and deleted.
        let titles: Vec<(&str, usize)> = found.sections.iter().map(|(_, t, d)| (t.as_deref().unwrap(), *d)).collect();
        assert_eq!(
            titles,
            [
                // Survey & Ground
                ("Traverses (survey)", 0),
                ("Points", 0),
                ("Point groups", 1),
                ("Description keys", 1),
                ("Figures (from point descriptions)", 1),
                ("Surfaces", 0),
                ("Surfaces: online terrain", 1),
                ("Manage surfaces", 1),
                // Road Design
                ("Alignments", 0),
                ("Manage alignments", 1),
                ("Profiles and profile views", 0),
                ("Profile views", 1),
                ("Manage profiles", 1),
                ("Superelevation", 0),
                ("Assemblies", 0),
                ("Corridors", 0),
                ("Manage corridors", 1),
                ("Intersections", 0),
                ("Sample lines and section views", 0),
                ("Section view groups", 1),
                ("Polyline sections", 1),
                // Site & Utilities
                ("Grading", 0),
                ("Feature lines", 1),
                ("Feature line gradings", 1),
                ("Parcels", 0),
                ("Pipe networks", 0),
                ("Rivers (hydraulics)", 0),
                ("Drainage", 0),
                // Quantities & Sheets
                ("Quantities", 0),
                ("Mass haul views", 1),
                ("Sheets", 0),
                ("Sheets", 1),
                ("Reports", 0),
                // The project's settings
                ("Project settings", 0),
                ("Imagery", 1),
                ("Data references", 1),
            ]
        );
        // The top-level sections follow the ribbon: each names the ribbon
        // group it belongs to, and the groups come in the ribbon's order.
        let group_of = |title: &str| match title {
            "Traverses (survey)" => "Survey",
            "Profiles and profile views" => "Profiles",
            "Intersections" => "Corridors",
            "Sample lines and section views" => "Cross Sections",
            "Rivers (hydraulics)" | "Drainage" => "Channels & Drainage",
            "Pipe networks" => "Pipe Networks",
            "Quantities" => "Quantity Takeoff",
            "Project settings" => "~settings",
            t => t,
        }
        .to_string();
        let ribbon_order: Vec<String> = civil_ribbon::TABS.iter().flat_map(|t| t.groups.iter().map(|g| g.to_string())).chain(["~settings".to_string()]).collect();
        let at: Vec<usize> = titles
            .iter()
            .filter(|(_, d)| *d == 0)
            .map(|(t, _)| ribbon_order.iter().position(|g| *g == group_of(t)).unwrap_or_else(|| panic!("section {t} names no ribbon group")))
            .collect();
        assert!(at.windows(2).all(|w| w[0] <= w[1]), "top-level sections are not in the ribbon's order: {at:?}");
        let ids: Vec<&str> = found.sections.iter().map(|(id, _, _)| id.as_str()).collect();
        for id in [ALIGNMENTS_SECTION, PROFILES_SECTION, SURFACES_SECTION, CORRIDORS_SECTION] {
            assert!(ids.contains(&id), "{id} keeps its id, so the host's open/closed state still applies");
        }
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), ids.len(), "section ids are unique");
        assert!(found.tables.iter().all(|(_, add, del)| !add && !del), "every table is read-only");
        let manage = found.sections.iter().filter(|(id, _, _)| id.ends_with("_manage")).count();
        assert_eq!(manage, 4, "Manage under alignments, profiles, surfaces and corridors");
        // One table per section, none in Manage; the three kinds with drawn
        // ticks show rows instead (DRAWN_KINDS).
        assert_eq!(found.tables.len(), 32 - DRAWN_KINDS.len(), "one table per section, none in Manage");
        assert_eq!(found.sections.len(), 32 + manage);
        for (table, ..) in DRAWN_KINDS {
            assert!(found.actions.iter().any(|(b, l, a)| b == &apply_id(table) && l == "Apply" && a.as_deref() == Some(format!("{COMMAND} DRAWN {table}").as_str())), "{table}");
        }
        let tables: Vec<(String, usize)> = panel_tables();
        assert_eq!(tables.len(), found.tables.len());
        // The four drawn kinds end with Drawn.
        for (id, headers) in [ALIGNMENTS_TABLE, PROFILES_TABLE, SURFACES_TABLE, CORRIDORS_TABLE].iter().filter_map(|id| {
            fn headers_of(c: &DialogControl, id: &str) -> Option<Vec<String>> {
                match c {
                    DialogControl::Table { id: t, headers, .. } if t == id => Some(headers.clone()),
                    DialogControl::Fields { controls, .. } => controls.iter().find_map(|c| headers_of(c, id)),
                    _ => None,
                }
            }
            p.controls.iter().find_map(|c| headers_of(c, id)).map(|h| (*id, h))
        }) {
            assert_eq!(headers.last().map(String::as_str), Some("Drawn"), "{id}");
        }
        // Delete and Rename in each drawn kind's Manage group, with Remove
        // from Drawing where the kind is drawn in plan; Rebuild where it
        // goes out of date, and its editor window, in the first row. Every
        // button keeps the id it had before the 2026-11-24 regroup.
        let action = |id: &str| found.actions.iter().find(|(b, _, _)| b == id).and_then(|(_, _, a)| a.clone()).unwrap_or_else(|| panic!("no button {id}"));
        for (id, want) in [
            ("alignment_delete", "RD_ALIGNDELETE"),
            ("alignment_rename", "RD_ALIGNRENAME"),
            ("alignment_undraw", "RD_ALIGNUNDRAW"),
            ("alignment_window", "RD_ALIGNWINDOW"),
            ("profile_delete", "RD_PROFILEDELETE"),
            ("profile_rename", "RD_PROFRENAME"),
            ("profile_window", "RD_PROFWINDOW"),
            ("surface_delete", "RD_SURFDELETE"),
            ("surface_rename", "RD_SURFRENAME"),
            ("surface_undraw", "RD_SURFUNDRAW"),
            ("surface_rebuild", "RD_REBUILD SURFACES"),
            ("corridor_delete", "RD_CORRDELETE"),
            ("corridor_rename", "RD_CORRIDORRENAME"),
            ("corridor_undraw", "RD_CORRUNDRAW"),
            ("corridor_rebuild", "RD_REBUILD CORRIDORS"),
            ("corridor_edit", "RD_CORREDIT"),
            ("corridor_new", "RD_CORRIDOR"),
            ("corridor_surface", "RD_CORRIDORSURF"),
            ("corridor_sections", "RD_SECTIONWINDOW"),
            ("alignment_new", "RD_ALIGNLAYOUT"),
            ("alignment_draw", "RD_ALIGNDRAW"),
            ("profile_surface", "RD_PROFILESURF"),
            ("profile_designer", "RD_PROFILEDESIGN"),
            ("surface_new", "RD_SURFCREATE"),
            ("surface_draw", "RD_SURFDRAW"),
            ("surface_style", "RD_SURFSTYLE"),
            ("points_draw", "RD_POINTDRAW"),
            ("point_group_edit", "RD_POINTGROUP"),
            ("desc_key_edit", "RD_DESCKEY"),
            ("figure_draw", "RD_FIGURES"),
            ("intersection_new", "RD_INTERSECTION"),
            ("intersection_culdesac", "RD_CULDESAC"),
            ("intersection_rebuild", "RD_INTERSECTION REBUILD"),
            ("profile_view_new", "RD_PROFILEVIEW"),
            ("super_calc", "RD_SUPERELEV"),
            ("super_table", "RD_SUPEREDIT"),
            ("super_window", "RD_SUPERWINDOW"),
            ("super_view", "RD_SUPERVIEW"),
            ("sample_lines_new", "RD_SAMPLELINES"),
            ("sample_lines_window", "RD_SECTIONWINDOW"),
            ("section_views_draw", "RD_SECTIONVIEWS"),
            ("volume_table_draw", "RD_VOLUMETABLE"),
            ("mass_haul_draw", "RD_MASSHAUL"),
            ("view_frames_new", "RD_VIEWFRAMES"),
            ("view_frames_delete", "RD_VIEWFRAMES DELETE"),
            ("sheets_new", "RD_SHEETS"),
            ("polysection_new", "RD_POLYSECTION"),
            ("assembly_composer", "RD_COMPOSER"),
            ("assembly_insert", "RD_ASSEMBLYINSERT"),
            ("grading_new", "RD_PAD"),
            ("grading_volume", "RD_PADVOLUME"),
            ("drainage_window", "RD_DRAINAGE"),
            ("imagery_draw", "RD_IMAGERY DRAW"),
            ("coordsys_edit", "RD_COORDSYS"),
            ("coordsys_show", "RD_COORDSYS LIST"),
            ("dataref_add", "RD_DATAREF"),
            ("dataref_list", "RD_DATAREF LIST"),
            ("dataref_sync", "RD_DATAREF SYNC ALL"),
        ] {
            assert_eq!(action(id), want, "{id}");
        }
        // Every button runs a command the plugin dispatches, and no two
        // buttons share an id.
        let dispatched: Vec<String> = include_str!("lib.rs")
            .lines()
            .filter_map(|l| l.trim().strip_prefix('"')?.split_once("\" =>").map(|(c, _)| c.to_string()))
            .collect();
        for (id, _, a) in &found.actions {
            let first = a.as_deref().unwrap_or_default().split_whitespace().next().unwrap_or_default();
            assert!(dispatched.iter().any(|c| c == first), "{id}: {a:?} is not a command");
        }
        let mut button_ids: Vec<&str> = found.actions.iter().map(|(id, _, _)| id.as_str()).collect();
        button_ids.sort();
        button_ids.dedup();
        assert_eq!(button_ids.len(), found.actions.len(), "button ids are unique");
        // Refresh sits in the Updates row at the top, not under every section.
        let update_row: Vec<(String, String)> = p
            .controls
            .iter()
            .filter_map(|c| match c {
                DialogControl::Row { controls, .. } => Some(
                    controls
                        .iter()
                        .filter_map(|b| match b {
                            DialogControl::Button { id, action, .. } => Some((id.clone(), action.clone().unwrap_or_default())),
                            _ => None,
                        })
                        .collect(),
                ),
                _ => None,
            })
            // The header row (the project's name and Project…) comes first.
            .nth(1)
            .unwrap();
        assert_eq!(
            update_row,
            [("rebuild_now".to_string(), "RD_REBUILD".to_string()), ("auto_rebuild".to_string(), "RD_AUTOREBUILD".to_string()), ("refresh".to_string(), "RD_PANELS REFRESH".to_string())]
        );
        assert!(!p.controls.iter().any(|c| matches!(c, DialogControl::Button { .. })), "no loose button under the sections");
        // A section's first row holds at most four buttons.
        fn first_rows(c: &DialogControl, out: &mut Vec<(String, usize)>) {
            if let DialogControl::Fields { id, controls, .. } = c {
                if let Some(DialogControl::Row { controls: row, .. }) = controls.iter().find(|c| matches!(c, DialogControl::Row { .. })) {
                    out.push((id.clone(), row.len()));
                }
                controls.iter().for_each(|c| first_rows(c, out));
            }
        }
        let mut rows = Vec::new();
        for c in &p.controls {
            first_rows(c, &mut rows);
        }
        for (id, n) in [ALIGNMENTS_SECTION, PROFILES_SECTION, SURFACES_SECTION, CORRIDORS_SECTION].iter().map(|s| rows.iter().find(|(id, _)| id == s).unwrap()) {
            assert!(*n <= 4, "{id}: {n} buttons in its first row");
        }

        let q = properties_panel();
        assert_eq!(q.id, PROPERTIES_PANEL_ID);
        assert_eq!(q.title, "Civil Properties");
        let table = q.controls.iter().find_map(|c| match c {
            DialogControl::Table { id, headers, allow_add, allow_delete, .. } => Some((id.as_str(), headers.clone(), *allow_add, *allow_delete)),
            _ => None,
        });
        assert_eq!(table, Some((PROPERTIES_TABLE, strings(&["Property", "Value"]), false, false)));
        // Table, Edit Object, three groups, Refresh: the layout reads for
        // any selection. The notice tells the user to press Refresh; the
        // button is in the same panel.
        let shape: Vec<String> = q
            .controls
            .iter()
            .map(|c| match c {
                DialogControl::Table { id, .. } => format!("table {id}"),
                DialogControl::Button { id, action, .. } => format!("button {id} {}", action.clone().unwrap_or_default()),
                DialogControl::Fields { id, title, collapsed, .. } => format!("group {id} {:?} {}", title.as_deref().unwrap_or_default(), if *collapsed { "collapsed" } else { "open" }),
                other => panic!("unexpected control {other:?}"),
            })
            .collect();
        assert_eq!(
            shape,
            [
                "table properties",
                "button edit_object RD_EDIT",
                "group props_open \"Open\" open",
                "group props_corridor \"Corridor regions and edges \u{2014} or drag the grips\" collapsed",
                "group props_update \"Update\" collapsed",
                "button refresh RD_PANELS REFRESH",
            ]
        );
        let in_group = |group: &str| -> Vec<(String, String)> {
            q.controls
                .iter()
                .filter_map(|c| match c {
                    DialogControl::Fields { id, controls, .. } if id == group => Some(controls),
                    _ => None,
                })
                .flatten()
                .flat_map(|c| match c {
                    DialogControl::Row { controls, .. } => controls.iter().collect::<Vec<_>>(),
                    other => panic!("{group} holds a {other:?}"),
                })
                .filter_map(|c| match c {
                    DialogControl::Button { label, action, .. } => Some((label.clone(), action.clone().unwrap_or_default())),
                    _ => None,
                })
                .collect()
        };
        let pairs = |list: &[(&str, &str, &str)]| -> Vec<(String, String)> { list.iter().map(|(_, l, a)| (l.to_string(), a.to_string())).collect() };
        // The selected object's next steps, named as on the ribbon.
        assert_eq!(in_group(OPEN_GROUP), pairs(&OPEN_BUTTONS));
        // The selected corridor's region and edge buttons (F1.7), and its plan hatch.
        let mut corridor = pairs(&REGION_BUTTONS);
        corridor.extend(pairs(&EDGE_BUTTONS));
        corridor.push(("Plan Hatch…".into(), "RD_CORRHATCH".into()));
        assert_eq!(in_group(CORRIDOR_GROUP), corridor);
        assert_eq!(
            in_group(UPDATE_GROUP),
            [("Rebuild Out of Date".to_string(), "RD_REBUILD".to_string()), ("This Object: Auto Rebuild On/Off".to_string(), "RD_REBUILD AUTOREBUILD=TOGGLE".to_string())]
        );
        for (_, _, a) in OPEN_BUTTONS.iter().chain(&REGION_BUTTONS).chain(&EDGE_BUTTONS) {
            // A button may give its command a word (`RD_CORRGRIPS EDGE`).
            let a = a.split_whitespace().next().unwrap();
            assert!(dispatched.iter().any(|c| c == a), "{a} is not a command");
        }
        let notice = import_waiting_values("Lane");
        let Some(DialogValue::Table(rows)) = notice.get(PROPERTIES_TABLE) else { panic!("no table") };
        assert_eq!(rows[0], strings(&["Composer waiting", "Lane"]));
        // Import Polylines left this panel: the notice names its ribbon place.
        assert_eq!(rows[1][1], "pick the lines in the drawing, then Enter (if cancelled: Road Design › Assemblies › Import Polylines)");
    }

    #[test]
    fn project_rows_show_what_the_project_holds() {
        let job = alignment("Main Road", 1000.0, 250.0);
        let rows = project_rows(&[job], &["main road".into()]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0], strings(&["Main Road", "Centerline", "250.000", "1+000-1+250", "yes"]));
        assert_eq!(project_rows(&[], &[]), Vec::<Vec<String>>::new());
    }

    #[test]
    fn a_broken_alignment_still_gets_a_row() {
        let broken = AlignmentData { name: Some("Broken".into()), ..Default::default() };
        let rows = project_rows(&[broken], &[]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0], "Broken");
        assert!(rows[0][3].starts_with("does not build:"), "{:?}", rows[0]);
        assert_eq!(rows[0][4], "");
    }

    /// A refresh after a command fills every Drawn column from the drawing
    /// with a few small layer reads: the alignment line, the two profile
    /// line layers, the surface's boundary and the corridor's feature
    /// lines. The drawn surface's 20 000 triangle edges cost nothing: no
    /// page of them and no record read per entity.
    #[test]
    fn a_refresh_fills_every_drawn_column_without_reading_the_triangles() {
        use crate::drawn::tests::{tagged_line, CountingHost};
        use civil_engine::surface::{Definition, SurfaceData, Tin};
        let _config = crate::project::tests::CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = civil_engine::test_support::TempDir::new("ocs-panels-drawn");
        let p = Project::create(root.path(), "Job").unwrap();
        p.save_alignment(&alignment("Main Road", 1000.0, 250.0)).unwrap();
        p.save_alignment(&alignment("Side", 0.0, 100.0)).unwrap();
        p.save_profile(&ProfileData { name: "FG".into(), alignment: "Main Road".into(), source: Source::Layout, ..Default::default() }).unwrap();
        p.save_profile(&ProfileData { name: "FG".into(), alignment: "Side".into(), source: Source::Layout, ..Default::default() }).unwrap();
        p.save_profile_views(&[ProfileView::new("Main view", "Main Road", [0.0, 0.0])]).unwrap();
        let tin = Tin {
            vertices: vec![[0.0, 0.0, 1.0], [0.0, 10.0, 2.0], [10.0, 0.0, 3.0], [10.0, 10.0, 4.0]],
            triangles: vec![[0, 1, 2], [1, 3, 2]],
        };
        for name in ["EG", "Other"] {
            let s = SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin: tin.clone() };
            p.save_surface(&s).unwrap();
        }
        let config = civil_engine::test_support::TempDir::new("ocs-config-panels-drawn");
        let old_config = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", config.path());
        Settings { projects_root: root.path().to_path_buf(), current_project: Some(p.name.clone()), select_object: false }.save().unwrap();

        let mut host = CountingHost::new();
        host.add(tagged_line(draw::LAYER_ALIGN, &Tag::alignment("Main Road")));
        host.add(tagged_line(draw::LAYER_ALIGN_LBL, &Tag::alignment("Side")));
        host.add(tagged_line(crate::pview::LAYER_PROF_FG, &Tag::profile("Main view", "FG")));
        host.add(tagged_line(draw::LAYER_TOPO_BNDY, &Tag::surface("EG")));
        for _ in 0..20_000 {
            host.add(tagged_line(draw::LAYER_TOPO_TIN, &Tag::surface("EG")));
        }
        let panels = Panels::new();
        panels.refresh(&mut host);
        let values = panels.lock().project_values.clone();
        match old_config {
            Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }

        let table = |id: &str| match &values[id] {
            DialogValue::Table(rows) => rows.clone(),
            other => panic!("{id}: {other:?}"),
        };
        let last = |rows: Vec<Vec<String>>| rows.into_iter().map(|r| (r[0].clone(), r.last().cloned().unwrap_or_default())).collect::<Vec<_>>();
        assert_eq!(drawn_slots(&values, ALIGNMENTS_TABLE), [("Main Road".to_string(), "yes".to_string()), ("Side".to_string(), String::new())]);
        let profiles = table(PROFILES_TABLE);
        let drawn: Vec<(&str, &str, &str)> = profiles.iter().map(|r| (r[0].as_str(), r[1].as_str(), r[5].as_str())).collect();
        assert_eq!(drawn, [("Main Road", "FG", "yes"), ("Side", "FG", "")], "the same profile name on another alignment is not drawn");
        assert_eq!(drawn_slots(&values, SURFACES_TABLE), [("EG".to_string(), "yes".to_string()), ("Other".to_string(), String::new())]);
        let _ = last;
        assert_eq!(host.record_reads.get(), 0, "no tag is read entity by entity");
        assert_eq!(
            host.layers.borrow().as_slice(),
            [draw::LAYER_ALIGN, crate::pview::LAYER_PROF_EG, crate::pview::LAYER_PROF_FG, draw::LAYER_TOPO_BNDY],
            "one page of each light layer; the project has no corridor, so no corridor layer"
        );
    }

    #[test]
    fn project_values_name_the_project_or_say_how_to_pick_one() {
        let v = project_values(Some("Job"), &[], &[], &[], &[], &[], &[], &Drawn::default(), &[]);
        assert_eq!(v[PROJECT_FIELD], DialogValue::Text("Job".into()));
        // An empty kind shows one `none` row, padded to its columns.
        for (table, columns) in panel_tables() {
            let mut none = vec![String::new(); columns];
            none[0] = "none".into();
            assert_eq!(v[&table], DialogValue::Table(vec![none]), "{table}");
        }
        let rows = vec![strings(&["P1", "Surf"])];
        let v = project_values(Some("Job"), &[], &[], &[], &[], &[], &[], &Drawn::default(), &[(inventory::POLYSECTIONS_TABLE, rows.clone())]);
        assert_eq!(v[inventory::POLYSECTIONS_TABLE], DialogValue::Table(rows));
        let v = project_values(None, &[], &[], &[], &[], &[], &[], &Drawn::default(), &[]);
        // A10: no name to type; the header's button is the way in.
        assert_eq!(v[PROJECT_FIELD], DialogValue::Text("No project open".into()));
    }

    fn selected_alignment(data: AlignmentData, profiles: &[&str]) -> SelectionData {
        SelectionData::Alignment { data, profiles: profiles.iter().map(|p| (*p).to_string()).collect() }
    }

    #[test]
    fn project_rows_list_profiles_surfaces_and_corridors() {
        use civil_engine::profile::{ProfileData, Pvi, Source};
        let profile = ProfileData {
            name: "FG".into(),
            alignment: "Main Road".into(),
            source: Source::Layout,
            pvis: vec![Pvi::new(1000.0, 10.0), Pvi::new(1100.0, 12.0)],
            ..Default::default()
        };
        // What the drawing holds: Main Road's FG in two views, its EG in
        // none; surface EG and corridor Road 1 (any case in the tag).
        let mut drawn = Drawn::default();
        drawn.profiles.insert(("main road".into(), "fg".into()), 2);
        drawn.surfaces = vec!["eg".into()];
        drawn.corridors = vec!["ROAD 1".into()];
        let none = Drawn::default();
        assert_eq!(
            profile_rows(&[("Main Road".to_string(), profile.clone())], &drawn),
            vec![strings(&["Main Road", "FG", "design", "2", "1+000-1+100", "yes (2 views)"])]
        );
        assert_eq!(profile_rows(&[("Main Road".to_string(), profile)], &none)[0][5], "");
        let sampled = ProfileData {
            name: "EG".into(),
            alignment: "Main Road".into(),
            source: Source::Surface { surface: "Old Ground".into(), offset: 5.0 },
            ..Default::default()
        };
        let rows = profile_rows(&[("Main Road".to_string(), sampled.clone()), ("Side".to_string(), sampled)], &drawn);
        assert_eq!(rows[0][2], "surface Old Ground, offset 5");
        assert_eq!((rows[0][5].as_str(), rows[1][5].as_str()), ("", ""), "EG is drawn for neither alignment");
        drawn.profiles.insert(("side".into(), "eg".into()), 1);
        assert_eq!(profile_rows(&[("Side".to_string(), ProfileData { name: "EG".into(), ..Default::default() })], &drawn)[0][5], "yes");

        use civil_engine::surface::{Definition, SurfaceData, Tin};
        let tin = Tin {
            vertices: vec![[0.0, 0.0, 1.0], [0.0, 10.0, 2.0], [10.0, 0.0, 3.0], [10.0, 10.0, 4.0]],
            triangles: vec![[0, 1, 2], [1, 3, 2]],
        };
        let surface = SurfaceData { name: "EG".into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin };
        assert_eq!(surface_rows(std::slice::from_ref(&surface), &[], &drawn), vec![strings(&["EG", "TIN", "4", "2", "1.0 to 4.0", "Up to date", "yes"])]);
        assert_eq!(surface_rows(std::slice::from_ref(&surface), &[], &none)[0][6], "");
        let stale_surface = SurfaceState { name: "eg".into(), auto_rebuild: false, out_of_date: Some("Points changed".into()) };
        assert_eq!(surface_rows(&[surface], &[stale_surface], &drawn)[0][5], "OUT OF DATE", "a surface a point change made stale says so in the panel");

        use civil_engine::corridor::CorridorData;
        let corridor = CorridorData {
            name: "Road 1".into(),
            alignment: "Main Road".into(),
            profile: "FG".into(),
            assembly: "Two lanes".into(),
            surface: None,
            start: None,
            end: None,
            frequency: 10.0,
            targets: Vec::new(),
            elevation_targets: Vec::new(),
            regions: Vec::new(),
            slots: Default::default(),
            curve_frequency: None,
        };
        assert_eq!(corridor_rows(std::slice::from_ref(&corridor), &[], &drawn), vec![strings(&["Road 1", "Main Road", "FG", "Two lanes", "Up to date", "yes"])]);
        assert_eq!(corridor_rows(std::slice::from_ref(&corridor), &[], &none)[0][5], "");
        let stale = CorridorState { name: "road 1".into(), rebuild_after_save: false, out_of_date: Some("Alignment 'Main Road' was saved".into()) };
        assert_eq!(
            corridor_rows(std::slice::from_ref(&corridor), &[stale], &drawn)[0][4],
            "OUT OF DATE",
            "a corridor a save made stale says so in the panel"
        );
    }

    #[test]
    fn the_panels_show_alignments_profile_views_surfaces_corridors_and_sample_lines() {
        for tag in [Tag::alignment("A"), Tag::profile_view("PV"), Tag::profile("PV", "FG"), Tag::surface("S"), Tag::corridor("C"), Tag::sample_lines("A", "SL"), Tag::section_views("A", "SL")] {
            assert!(shown_kind(&tag), "{tag:?}");
        }
        for tag in [Tag::grading("G"), Tag::points()] {
            assert!(!shown_kind(&tag), "{tag:?}");
        }
    }

    #[test]
    fn selection_data_reads_each_tag_kind_from_the_project_folder() {
        use civil_engine::surface::{Definition, SurfaceData, Tin};
        let p = crate::project::tests::temp_project("panels-selection");
        crate::project::tests::populate(&p, "A");
        let tin = Tin { vertices: vec![[0.0, 0.0, 1.0], [0.0, 10.0, 2.0], [10.0, 0.0, 3.0]], triangles: vec![[0, 1, 2]] };
        let surface = SurfaceData { name: "EG".into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin };
        p.save_surface(&surface).unwrap();

        match selection_data(&p, &Tag::alignment("A")).expect("alignment") {
            SelectionData::Alignment { data, profiles } => {
                assert_eq!(data.name.as_deref(), Some("A"));
                assert_eq!(profiles, ["FG"]);
            }
            other => panic!("{other:?}"),
        }
        match selection_data(&p, &Tag::profile_view("PV")).expect("profile view") {
            SelectionData::ProfileView { view, data, profiles } => {
                assert_eq!(view.alignment, "A");
                assert!(data.is_some(), "the view's alignment is stored");
                assert_eq!(profiles, ["FG"], "a view draws every profile of its alignment");
            }
            other => panic!("{other:?}"),
        }
        match selection_data(&p, &Tag::profile("PV", "FG")).expect("profile") {
            SelectionData::Profile { view, data, alignment } => {
                assert_eq!(view, "PV");
                assert_eq!(data.name, "FG");
                assert_eq!(data.alignment, "A");
                assert!(alignment.is_some(), "the view's alignment is stored");
            }
            other => panic!("{other:?}"),
        }
        assert!(selection_data(&p, &Tag::profile("PV", "Gone")).is_none(), "a profile the alignment no longer has");
        assert!(selection_data(&p, &Tag::profile("Gone", "FG")).is_none(), "a view no longer in the project");
        let no_view = Tag { kind: "PROFILE".into(), name: "FG".into(), owner: None };
        assert!(selection_data(&p, &no_view).is_none(), "a profile line without its view");
        match selection_data(&p, &Tag::surface("EG")).expect("surface") {
            SelectionData::Surface { data: s, state, .. } => {
                assert_eq!(s.tin.triangles.len(), 1);
                assert!(state.auto_rebuild && state.out_of_date.is_none(), "{state:?}");
            }
            other => panic!("{other:?}"),
        }
        match selection_data(&p, &Tag::corridor("C1")).expect("corridor") {
            SelectionData::Corridor { data: c, out_of_date, rebuild_after_save, .. } => {
                assert_eq!(c.alignment, "A");
                assert_eq!(c.profile, "FG");
                assert_eq!(out_of_date, None);
                assert!(rebuild_after_save, "the default");
            }
            other => panic!("{other:?}"),
        }
        assert!(selection_data(&p, &Tag::surface("Gone")).is_none(), "a stale tag reads as no record");
        assert!(selection_data(&p, &Tag::corridor("gone")).is_none());
    }

    #[test]
    fn properties_rows_describe_the_selected_alignment() {
        let mut job = alignment("Main Road", 1000.0, 250.0);
        job.desc = Some("Test road".into());
        job.design_speeds = vec![DesignSpeed { station: 1000.0, speed_kmh: 50.0 }];
        let tag = Tag::alignment("Main Road");
        let data = selected_alignment(job, &["EG"]);
        let rows = properties_rows(Some("Job"), Some(&tag), Some(&data));
        assert_eq!(row(&rows, "Alignment"), "Main Road");
        assert_eq!(row(&rows, "Project"), "Job");
        assert_eq!(row(&rows, "Type"), "Centerline");
        assert_eq!(row(&rows, "Description"), "Test road");
        assert_eq!(row(&rows, "Length"), "250.000 m");
        assert_eq!(row(&rows, "Start station"), "1+000.00");
        assert_eq!(row(&rows, "End station"), "1+250.00");
        assert_eq!(row(&rows, "Elements"), "1 line, 0 curves, 0 spirals");
        assert_eq!(row(&rows, "Profiles"), "EG");
        assert_eq!(row(&rows, "Design speeds"), "50 km/h from 1+000.00");
    }

    #[test]
    fn properties_rows_describe_a_profile_view_and_its_profiles() {
        // The view's PVIEW tag shows the view and lists the profiles it
        // holds; a profile line's own tag shows just that profile (the
        // next test).
        let job = alignment("Main Road", 1000.0, 250.0);
        let view = ProfileView { from: Some(1020.0), ..ProfileView::new("Road view", "Main Road", [0.0, 0.0]) };
        let tag = Tag::profile_view("Road view");
        let data = SelectionData::ProfileView { view, data: Some(job), profiles: vec!["EG".into(), "FG".into()] };
        let rows = properties_rows(Some("Job"), Some(&tag), Some(&data));
        assert_eq!(rows[0], strings(&["View", "Road view"]), "what is selected leads, in words");
        assert!(rows.iter().all(|r| r[0] != "Object" && !r[1].contains("PVIEW")), "no tag code: {rows:?}");
        assert_eq!(row(&rows, "Alignment"), "Main Road");
        assert_eq!(row(&rows, "Profiles"), "EG, FG");
        assert_eq!(row(&rows, "Station range"), "1+020.00 to 1+250.00", "a missing end is the alignment's");
        assert_eq!(row(&rows, "Vertical exaggeration"), "×10");
    }

    #[test]
    fn properties_rows_describe_the_selected_profile() {
        use civil_engine::profile::{Pvi, VCurve};
        let job = alignment("Main Road", 1000.0, 250.0);
        let pvi = |station, elevation, curve| Pvi { station, elevation, curve };
        let data = ProfileData {
            name: "FG".into(),
            alignment: "Main Road".into(),
            desc: Some("Finished grade".into()),
            source: Source::Layout,
            pvis: vec![
                pvi(1000.0, 10.0, None),
                pvi(1100.0, 12.0, Some(VCurve::Parabola { length: Some(60.0), k: None })),
                pvi(1200.0, 16.0, None),
            ],
            ..Default::default()
        };
        let tag = Tag::profile("Road view", "FG");
        let selected = SelectionData::Profile { view: "Road view".into(), data, alignment: Some(job) };
        let rows = properties_rows(Some("Job"), Some(&tag), Some(&selected));
        assert_eq!(rows[0], strings(&["Profile", "FG"]), "the line's tag names the profile");
        assert_eq!(row(&rows, "Profile"), "FG");
        assert_eq!(row(&rows, "View"), "Road view");
        assert_eq!(row(&rows, "Alignment"), "Main Road");
        assert_eq!(row(&rows, "Type"), "Design profile");
        assert_eq!(row(&rows, "Description"), "Finished grade");
        assert_eq!(row(&rows, "PVIs"), "3");
        assert_eq!(row(&rows, "Station range"), "1+000.00 to 1+200.00", "stations are shown as displayed");
        assert_eq!(row(&rows, "Elevation range"), "10.000 to 16.000 m");
        assert_eq!(row(&rows, "Vertical curves"), "1");
        assert_eq!(row(&rows, "Curve at 1+100.00"), "K 30.000, L 60.000, Parabola");

        // A surface profile says which surface it came from.
        let sampled = ProfileData {
            name: "EG".into(),
            alignment: "Main Road".into(),
            source: Source::Surface { surface: "Old Ground".into(), offset: 5.0 },
            pvis: vec![Pvi::new(1000.0, 10.0), Pvi::new(1050.0, 11.0)],
            ..Default::default()
        };
        let tag = Tag::profile("Road view", "EG");
        let rows = properties_rows(Some("Job"), Some(&tag), Some(&SelectionData::Profile { view: "Road view".into(), data: sampled, alignment: None }));
        assert_eq!(row(&rows, "Type"), "Surface profile (Old Ground, offset 5 m)");
        assert_eq!(row(&rows, "Vertical curves"), "0");
        assert_eq!(row(&rows, "Station range"), "1+000.00 to 1+050.00", "no alignment: the stored stations as they are");
    }

    #[test]
    fn properties_rows_describe_the_selected_surface() {
        use civil_engine::surface::{Definition, SurfaceData, Tin};
        let tin = Tin {
            vertices: vec![[0.0, 0.0, 1.0], [0.0, 10.0, 2.0], [10.0, 0.0, 3.0], [10.0, 10.0, 4.0]],
            triangles: vec![[0, 1, 2], [1, 3, 2]],
        };
        let surface = SurfaceData { name: "EG".into(), desc: Some("Existing ground".into()), definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin };
        let tag = Tag::surface("EG");
        let state = SurfaceState { name: "EG".into(), auto_rebuild: false, out_of_date: Some("Points changed".into()) };
        let rows = properties_rows(Some("Job"), Some(&tag), Some(&SelectionData::Surface { data: Box::new(surface), state, paused: false }));
        assert_eq!(rows[0], strings(&["Surface", "EG"]));
        assert_eq!(row(&rows, "Surface"), "EG");
        assert_eq!(row(&rows, "Status"), "OUT OF DATE: Points changed");
        assert!(row(&rows, "Auto rebuild").starts_with("off"), "{rows:?}");
        assert_eq!(row(&rows, "Description"), "Existing ground");
        assert_eq!(row(&rows, "Definition"), "TIN");
        assert_eq!(row(&rows, "Vertices"), "4");
        assert_eq!(row(&rows, "Triangles"), "2");
        assert_eq!(row(&rows, "Elevation"), "1.000 to 4.000 m");
        assert_eq!(row(&rows, "Contours"), "major 5 m, minor 1 m");
    }

    #[test]
    fn properties_rows_describe_the_selected_corridor() {
        use civil_engine::corridor::CorridorData;
        let corridor = CorridorData {
            name: "Road 1".into(),
            alignment: "Main Road".into(),
            profile: "FG".into(),
            assembly: "Two lanes".into(),
            surface: Some("EG".into()),
            start: Some(1000.0),
            end: Some(1250.0),
            frequency: 10.0,
            targets: Vec::new(),
            elevation_targets: Vec::new(),
            regions: Vec::new(),
            slots: Default::default(),
            curve_frequency: None,
        };
        let tag = Tag::corridor("Road 1");
        let rows = properties_rows(Some("Job"), Some(&tag), Some(&SelectionData::Corridor { edges: Vec::new(), rme_export: None, data: Box::new(corridor.clone()), out_of_date: None, rebuild_after_save: true, paused: false, rme: vec![civil_engine::rme_corridor::CodeTotal { code: "CON-19".into(), lines: 2, volume: 71.5, plan_area: 1430.0, length: 220.0 }] }));
        assert_eq!(row(&rows, "Status"), "Up to date");
        assert_eq!(row(&rows, "Estimate CON-19"), "71.50 m\u{b3} \u{b7} 1,430.00 m\u{b2} \u{b7} 220.00 m");
        assert!(row(&rows, "Auto rebuild").starts_with("on"), "{rows:?}");
        assert!(!rows.iter().any(|r| r[0] == "Estimate items"), "up to date: nothing to say about the totals");
        // Review F5: out of date (paused, or its own rebuild off), the
        // totals are the last rebuild's, and the rows beside them say so.
        let old = properties_rows(Some("Job"), Some(&tag), Some(&SelectionData::Corridor { edges: Vec::new(), rme_export: None, data: Box::new(corridor.clone()), out_of_date: Some("Its regions were saved".into()), rebuild_after_save: true, paused: true, rme: vec![civil_engine::rme_corridor::CodeTotal { code: "CON-19".into(), lines: 2, volume: 71.5, plan_area: 1430.0, length: 220.0 }] }));
        // A15: a fact, with no command name to type.
        assert_eq!(row(&old, "Estimate items"), "from the last rebuild (out of date)", "{old:?}");
        assert!(!old.iter().any(|r| r[0] == "RME export"), "no capture to compare: no row");
        // The RME export row: by what the last export holds, and an
        // out-of-date corridor is RME out of date whatever the file says.
        {
            use civil_engine::rme_corridor::ExportState::*;
            assert_eq!(rme_export_note(None, true, false), None);
            assert_eq!(rme_export_note(Some(Changed), true, false), Some("RME out of date: changed since the last export"));
            assert_eq!(rme_export_note(Some(Changed), false, false), Some("RME out of date: changed since the last export"), "its codes were removed: the export still has its lines");
            assert_eq!(rme_export_note(Some(Current), true, false), Some("matches the last export"));
            assert_eq!(rme_export_note(Some(Current), true, true), Some("RME out of date: Export to RME rebuilds it first"));
            assert_eq!(rme_export_note(Some(Current), false, false), None);
            assert!(rme_export_note(Some(Never), true, false).unwrap().starts_with("not exported yet"));
            // The note names the button where the ribbon has it.
            let at = civil_ribbon::place_of("RD_RMEEXPORT").unwrap().full_path().replace('›', "\u{203a}");
            assert!(rme_export_note(Some(Never), true, false).unwrap().contains(&at), "the note must say {at}");
            assert_eq!(rme_export_note(Some(Never), false, true), None);
        }
        assert!(old.iter().position(|r| r[0] == "Estimate items").unwrap() < old.iter().position(|r| r[0] == "Estimate CON-19").unwrap());
        let stale = properties_rows(
            Some("Job"),
            Some(&tag),
            Some(&SelectionData::Corridor { edges: Vec::new(), rme_export: None, data: Box::new(corridor), out_of_date: Some("Alignment 'Main Road' was saved".into()), rebuild_after_save: false, paused: false, rme: Vec::new() }),
        );
        assert!(row(&stale, "Auto rebuild").starts_with("off"), "{stale:?}");
        assert_eq!(row(&stale, "Estimate items"), "none", "{stale:?}");
        assert_eq!(row(&stale, "Edge lines"), "none", "{stale:?}");
        // A15: every row is a fact. No row tells the user what to do; the
        // corridor group's title and its buttons do.
        for r in &stale {
            let text = format!("{} {}", r[0], r[1]).to_lowercase();
            for how_to in ["change regions", "change edges", "drag", "(below)", "type them"] {
                assert!(!text.contains(how_to), "{r:?} is an instruction, not a fact");
            }
        }
        assert!(CORRIDOR_GROUP_TITLE.contains("drag the grips"));
        let status: Vec<&Vec<String>> = {
            let i = stale.iter().position(|r| r[0] == "Status").unwrap();
            stale[i..].iter().take_while(|r| r[0] == "Status" || r[0].is_empty()).collect()
        };
        assert!(status.len() > 1, "a long reason wraps onto more rows");
        assert!(status.iter().all(|r| r[1].chars().count() <= STATUS_WRAP));
        let joined: Vec<&str> = status.iter().map(|r| r[1].as_str()).collect();
        assert_eq!(joined.join(" "), "OUT OF DATE: Alignment 'Main Road' was saved");
        assert_eq!(wrap_words("a verylongwordthatexceedsthewidth b", 10), ["a", "verylongwo", "rdthatexce", "edsthewidt", "h b"]);
        assert_eq!(rows[0], strings(&["Corridor", "Road 1"]));
        assert!(rows.iter().all(|r| r[0] != "Object" && !r[1].starts_with("CORR ")), "one row names it: {rows:?}");
        assert_eq!(row(&rows, "Corridor"), "Road 1");
        assert_eq!(row(&rows, "Alignment"), "Main Road");
        assert_eq!(row(&rows, "Profile"), "FG");
        assert_eq!(row(&rows, "Assembly"), "Two lanes");
        assert_eq!(row(&rows, "Frequency"), "10.000 m");
        assert_eq!(row(&rows, "Surface"), "EG");
        assert_eq!(row(&rows, "Stations"), "1+000.00 to 1+250.00");
        // No regions stored: one, over the whole corridor, in its colour.
        assert_eq!(row(&rows, "Regions"), "1 (the whole corridor)");
        let color = civil_engine::region_color::NAMES[civil_engine::region_color::indices(&["Two lanes"])[0]];
        assert_eq!(row(&rows, &format!("R1 \u{b7} {color}")), "Two lanes");
    }

    #[test]
    fn properties_rows_list_the_corridor_s_regions_and_name_what_changes_them() {
        use civil_engine::corridor::{CorridorData, ParamOverride, Region};
        let region = |start: f64, end: f64, assembly: &str, frequency: Option<f64>, overrides: usize| Region {
            start,
            end,
            assembly: assembly.into(),
            frequency,
            slots: Default::default(),
            overrides: (0..overrides).map(|k| ParamOverride { piece: 1, name: format!("W{k}"), value: serde_json::from_str("3.5").unwrap() }).collect(),
        };
        let corridor = CorridorData {
            name: "Road 1".into(),
            alignment: "Main Road".into(),
            profile: "FG".into(),
            assembly: "Basic Road".into(),
            surface: None,
            start: None,
            end: None,
            frequency: 10.0,
            targets: Vec::new(),
            elevation_targets: Vec::new(),
            regions: vec![region(0.0, 120.0, "Basic Road", None, 0), region(120.0, 340.5, "Wide Road with median", Some(5.0), 2), region(340.5, 400.0, "Basic Road", None, 1)],
            slots: Default::default(),
            curve_frequency: None,
        };
        let rows = properties_rows(Some("Job"), Some(&Tag::corridor("Road 1")), Some(&SelectionData::Corridor { edges: Vec::new(), rme_export: None, data: Box::new(corridor.clone()), out_of_date: None, rebuild_after_save: true, paused: false, rme: Vec::new() }));
        assert_eq!(row(&rows, "Regions"), "3");
        let names = civil_engine::region_color::NAMES;
        let colors = civil_engine::region_color::indices(&["Basic Road", "Wide Road with median", "Basic Road"]);
        assert_eq!(colors[0], colors[2]);
        // Stations and length on the region's own row, the rest under it.
        let key = |k: usize| format!("R{} \u{b7} {}", k + 1, names[colors[k]]);
        assert_eq!(row(&rows, &key(0)), "0+000.00 \u{2192} 0+120.00 \u{b7} 120 m");
        assert_eq!(row(&rows, &key(1)), "0+120.00 \u{2192} 0+340.50 \u{b7} 220.5 m");
        let under = |k: usize| -> Vec<&str> {
            let i = rows.iter().position(|r| r[0] == key(k)).unwrap();
            rows[i + 1..].iter().take_while(|r| r[0].is_empty()).map(|r| r[1].as_str()).collect()
        };
        assert_eq!(under(0), ["Basic Road \u{b7} every 10 m", "no overrides"]);
        assert_eq!(under(1), ["Wide Road with median \u{b7} every 5 m", "2 overrides"]);
        assert_eq!(under(2), ["Basic Road \u{b7} every 10 m", "1 override"]);
        // Every value fits the column, and no row is an instruction (A15).
        let from = rows.iter().position(|r| r[0] == "Regions").unwrap();
        let to = rows.iter().position(|r| r[0] == "Estimate items").unwrap();
        assert!(rows[from..to].iter().all(|r| r[1].chars().count() <= STATUS_WRAP), "{rows:?}");
        assert!(!rows.iter().any(|r| r[0] == "Change regions"), "{rows:?}");
        // A long corridor's list is cut, saying where the rest is.
        let mut long = corridor;
        long.regions = (0..60).map(|k| region(f64::from(k) * 10.0, f64::from(k + 1) * 10.0, "Basic Road", None, 0)).collect();
        let rows = properties_rows(Some("Job"), Some(&Tag::corridor("Road 1")), Some(&SelectionData::Corridor { edges: Vec::new(), rme_export: None, data: Box::new(long), out_of_date: None, rebuild_after_save: true, paused: false, rme: Vec::new() }));
        assert_eq!(rows.iter().filter(|r| r[0].starts_with('R') && r[0].contains('\u{b7}')).count(), MAX_REGION_ROWS);
        assert!(rows.iter().any(|r| r[1] == "and 20 more (Edit Corridor lists them)"));
    }

    #[test]
    fn properties_rows_describe_a_sample_line_group() {
        let mut g = civil_engine::section::SampleLines::new("SL 1", "Main");
        (g.left, g.right, g.extra) = (12.5, 30.0, vec![105.0]);
        for tag in [Tag::sample_lines("Main", "SL 1"), Tag::section_views("Main", "SL 1")] {
            let rows = properties_rows(Some("Job"), Some(&tag), Some(&SelectionData::SampleLines { group: Box::new(g.clone()), alignment: None }));
            assert_eq!(row(&rows, "Group"), "SL 1");
            assert_eq!(row(&rows, "Left swath"), "12.5 m");
            assert_eq!(row(&rows, "Right swath"), "30 m");
            assert_eq!(row(&rows, "Edit"), "Edit Sample Lines (below)");
            assert_eq!(row(&rows, "Stations added by hand"), "0+105.00");
        }
    }

    #[test]
    fn properties_rows_can_say_nothing_is_selected_or_the_tag_is_stale() {
        let empty = properties_rows(Some("Job"), None, None);
        assert_eq!(empty, vec![strings(&["Selection", "No Civil-OCS object selected"])]);
        let tag = Tag::alignment("Gone");
        let stale = properties_rows(Some("Job"), Some(&tag), None);
        assert_eq!(row(&stale, "Alignment"), "Gone");
        assert_eq!(row(&stale, "Status"), "The drawing tag is not in the project folder");
        assert_eq!(stale.len(), 3, "Alignment, Project, Status: {stale:?}");
        // A kind with no page of its own is still named without its code.
        let other = properties_rows(Some("Job"), Some(&Tag::grading("Pad 1")), None);
        assert_eq!(other[0], strings(&["Object", "Pad 1"]));
    }

    #[test]
    fn properties_rows_show_offset_and_station_equations() {
        let mut job = alignment("Side Road", 0.0, 100.0);
        job.offset_of = Some(civil_engine::alignment::OffsetOf { parent: "Main Road".into(), offset: -5.0, ..Default::default() });
        job.sta_equations = vec![civil_engine::alignment::data::StaEquationData {
            sta_back: 50.0,
            sta_ahead: 100.0,
            sta_internal: Some(50.0),
            desc: None,
        }];
        let tag = Tag::alignment("Side Road");
        let data = selected_alignment(job, &[]);
        let rows = properties_rows(Some("Job"), Some(&tag), Some(&data));
        assert_eq!(row(&rows, "Offset of"), "'Main Road' -5.000 m");
        assert_eq!(row(&rows, "Station equations"), "1");
        assert_eq!(row(&rows, "Profiles"), "(none)");
    }

    /// A request sender that records what the plugin would send, and on which
    /// thread it sent it. With `project` set it answers the drawing's
    /// `CIVIL/PROJECT` read; every drawing query is empty.
    #[derive(Default)]
    struct Recorder {
        calls: Mutex<Vec<PluginRequest>>,
        threads: Mutex<Vec<thread::ThreadId>>,
        project: Mutex<Option<String>>,
        /// What `GetSelection` answers (the digest path reads it).
        selected: Mutex<Vec<Handle>>,
    }

    impl PluginRequestSender for Recorder {
        fn request(&self, request: PluginRequest) -> Result<PluginResponse, ocs_plugin_api::host::PluginRequestError> {
            self.threads.lock().unwrap().push(thread::current().id());
            let response = match &request {
                PluginRequest::ReadXRecord { .. } => {
                    let entries = self
                        .project
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .as_ref()
                        .map(|name| vec![XRecordEntry::new(1, XRecordValue::String(name.clone()))])
                        .unwrap_or_default();
                    PluginResponse::XRecordEntries(Ok(entries))
                }
                PluginRequest::QueryEntities { .. } => {
                    PluginResponse::EntityPage(Ok(EntityPage { count: 0, entities: Vec::new(), next_offset: None }))
                }
                PluginRequest::GetSelection => PluginResponse::Selection(self.selected.lock().unwrap().clone()),
                _ => PluginResponse::Ok,
            };
            self.calls.lock().unwrap().push(request);
            Ok(response)
        }
    }

    fn properties_updates(rec: &Recorder) -> Vec<Vec<Vec<String>>> {
        let calls = rec.calls.lock().unwrap();
        let mut updates = Vec::new();
        for call in calls.iter() {
            let PluginRequest::UpdatePanel { panel_id, values } = call else { continue };
            if panel_id != PROPERTIES_PANEL_ID {
                continue;
            }
            let DialogValue::Table(rows) = &values[PROPERTIES_TABLE] else { panic!("{values:?}") };
            updates.push(rows.clone());
        }
        updates
    }

    /// The worker is a separate thread, so a panel update happens some time
    /// after `on_notification`. Wait for at least `n + 1` properties updates
    /// and return the values of the `n`-th one.
    fn wait_for_properties_update(rec: &Recorder, n: usize) -> Vec<Vec<String>> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(rows) = properties_updates(rec).into_iter().nth(n) {
                return rows;
            }
            assert!(Instant::now() < deadline, "no properties update #{}; calls: {:?}", n + 1, rec.calls.lock().unwrap());
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Wait for the worker's `n`-th update of `panel_id`, and return its
    /// values.
    fn wait_for_panel_update(rec: &Recorder, panel_id: &str, n: usize) -> HashMap<String, DialogValue> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let updates: Vec<_> = {
                let calls = rec.calls.lock().unwrap();
                calls
                    .iter()
                    .filter_map(|call| match call {
                        PluginRequest::UpdatePanel { panel_id: id, values } if id == panel_id => Some(values.clone()),
                        _ => None,
                    })
                    .collect()
            };
            if let Some(values) = updates.into_iter().nth(n) {
                return values;
            }
            assert!(Instant::now() < deadline, "no {panel_id} update #{}; calls: {:?}", n + 1, rec.calls.lock().unwrap());
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Wait until the worker has entered `n` requests on `sender`; the last
    /// one is still inside `BlockingSender::request`.
    fn wait_for_calls(sender: &BlockingSender, n: usize) {
        wait_for_calls_on(&sender.calls, n);
    }

    fn wait_for_calls_on(calls: &Mutex<Vec<thread::ThreadId>>, n: usize) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while calls.lock().unwrap().len() < n {
            assert!(Instant::now() < deadline, "the worker never started request #{}", n);
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_command_in_the_drawing_tab_rebinds_the_notification_path() {
        // `on_load` binds the Start tab. The user's drawing lives in a tab the
        // host creates later, with a different id, so its selections must not
        // be read until a command dispatch in that tab re-binds the path
        // (bug #970: Civil Properties ignored every selection in the GUI).
        let mut st = State::default();
        st.bind(1, None);
        assert_eq!(tab_event(st.tab_id, st.tab_closed, 7), TabEvent::OtherDrawing, "the drawing tab is not ours yet");

        st.bind(7, Some(Box::new(Recorder::default())));
        assert_eq!(tab_event(st.tab_id, st.tab_closed, 7), TabEvent::Ours, "RD_PANELS in the drawing tab binds it");
        assert_eq!(tab_event(st.tab_id, st.tab_closed, 1), TabEvent::OtherDrawing, "the Start tab is no longer ours");
        assert!(st.sender.is_some(), "the sender follows the bound tab");
    }

    #[test]
    fn a_bad_panels_option_is_refused_before_anything_is_read_or_sent() {
        let rec = Arc::new(Recorder::default());
        let panels = Panels::new();
        {
            let mut st = panels.lock();
            st.tab_id = Some(7);
            st.sender = Some(rec.clone());
        }
        let mut host = ToggleHost::new();
        command(&panels, &mut host, "JUNK");
        assert!(host.errors.iter().any(|e| e.contains("RD_PANELS [REFRESH]")), "{:?}", host.errors);
        assert!(rec.threads.lock().unwrap().is_empty(), "nothing was sent to the host");
    }

    /// A composer's Import from drawing starts Import Polylines in OCS by
    /// itself, once per request; a new request starts it again.
    #[test]
    fn a_composer_request_starts_the_polyline_pick_once() {
        let rec = Arc::new(Recorder::default());
        let state = Mutex::new(State::default());
        state.lock().unwrap().sender = Some(rec.clone());
        let request = |token: &str| civil_engine::composer_import::Request { pid: 1, token: token.into(), piece: "Lane".into(), started: 1 };
        let runs = |rec: &Recorder| rec.calls.lock().unwrap().iter().filter(|r| matches!(r, PluginRequest::ExecuteCommand(c) if c == "RD_COMPOSERPLINES")).count();
        start_import_pick(&state, None);
        assert_eq!(runs(&rec), 0, "no request, no pick");
        start_import_pick(&state, Some(&request("a")));
        start_import_pick(&state, Some(&request("a")));
        assert_eq!(runs(&rec), 1, "one pick per request");
        start_import_pick(&state, Some(&request("b")));
        assert_eq!(runs(&rec), 2, "a new request picks again");
        start_import_pick(&state, None);
        start_import_pick(&state, Some(&request("b")));
        assert_eq!(runs(&rec), 3, "after the wait ended, the same token is a new wait");
    }

    /// Hunt (pattern 3): a window's run request starts its command in OCS,
    /// once; with no drawing bound yet it waits.
    #[test]
    fn a_window_s_run_request_starts_its_command_once() {
        let dir = std::env::temp_dir().join(format!("civil-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rec = Arc::new(Recorder::default());
        let state = Mutex::new(State::default());
        civil_engine::composer_import::write_run(&dir, std::process::id(), "RD_ASSEMBLYINSERT Basic Road").unwrap();
        run_window_requests(&state, &dir);
        assert!(rec.calls.lock().unwrap().is_empty(), "no drawing yet: the request waits");
        state.lock().unwrap().sender = Some(rec.clone());
        run_window_requests(&state, &dir);
        run_window_requests(&state, &dir);
        let runs: Vec<String> = rec.calls.lock().unwrap().iter().filter_map(|r| match r { PluginRequest::ExecuteCommand(c) => Some(c.clone()), _ => None }).collect();
        assert_eq!(runs, ["RD_ASSEMBLYINSERT Basic Road"], "run once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_selection_in_another_drawing_asks_for_a_refresh() {
        let rec = Arc::new(Recorder::default());
        let panels = Panels::new();
        {
            let mut st = panels.lock();
            st.tab_id = Some(7);
            st.sender = Some(rec.clone());
            st.properties_shown = true;
        }
        panels.on_notification(&HostNotification::SelectionChangedV4 { tab_id: 9, handles: vec![Handle::new(1)] });
        let rows = wait_for_properties_update(&rec, 0);
        assert_eq!(rows, vec![strings(&["Drawing changed", "press Refresh"])]);
        let threads = rec.threads.lock().unwrap();
        assert!(threads.iter().all(|t| *t != thread::current().id()), "the notice is sent on the worker: {threads:?}");
    }

    #[test]
    fn a_closed_drawing_is_never_sent_an_update() {
        // The host defers a request for a tab it no longer has, and the
        // blocking send would freeze the worker, so a closed binding stays
        // silent until a command in a live tab re-binds it.
        let rec = Arc::new(Recorder::default());
        let panels = Panels::new();
        {
            let mut st = panels.lock();
            st.tab_id = Some(7);
            st.sender = Some(rec.clone());
            st.properties_shown = true;
        }
        panels.on_notification(&HostNotification::DocumentTabClosed { tab_id: 8 });
        assert!(!panels.lock().tab_closed, "another tab closing is not ours");
        panels.on_notification(&HostNotification::DocumentTabClosed { tab_id: 7 });
        assert!(panels.lock().tab_closed);
        panels.on_notification(&HostNotification::SelectionChangedV4 { tab_id: 9, handles: vec![Handle::new(1)] });
        // Give the worker room to misbehave before saying it sent nothing.
        thread::sleep(Duration::from_millis(100));
        assert!(rec.calls.lock().unwrap().is_empty(), "a closed tab's request would block for ever");
        panels.lock().bind(9, None);
        assert!(!panels.lock().tab_closed, "a command binds again");
    }

    #[test]
    fn a_panel_edit_after_the_tab_closed_does_not_restore() {
        // `restore` used to enqueue a request to the closed binding: the host
        // defers it for ever and the worker goes with it.
        let rec = Arc::new(Recorder::default());
        let panels = Panels::new();
        {
            let mut st = panels.lock();
            st.tab_id = Some(7);
            st.sender = Some(rec.clone());
            st.properties_shown = true;
            st.properties_values = properties_values(Some("Job"), None, None);
        }
        panels.on_notification(&HostNotification::DocumentTabClosed { tab_id: 7 });
        panels.on_notification(&HostNotification::PanelAction {
            panel_id: PROPERTIES_PANEL_ID.into(),
            control_id: PROPERTIES_TABLE.into(),
            action: "change".into(),
            value: None,
        });
        thread::sleep(Duration::from_millis(100));
        assert!(rec.calls.lock().unwrap().is_empty(), "a restore must not send to a closed tab");
    }

    #[test]
    fn a_job_queued_behind_a_blocked_request_is_dropped_after_the_tab_closes() {
        // The close lands while the worker waits behind a request that is
        // already in flight. The queued job must re-check the binding and
        // stay silent: its sender names the tab that just closed.
        let (release, blocked) = mpsc::channel();
        let sender = Arc::new(BlockingSender { calls: Mutex::new(Vec::new()), release: Mutex::new(blocked) });
        let panels = Panels::new();
        {
            let mut st = panels.lock();
            st.tab_id = Some(7);
            st.sender = Some(sender.clone());
            st.properties_shown = true;
            st.properties_values = properties_values(Some("Job"), None, None);
        }
        panels.on_notification(&HostNotification::SelectionChangedV4 { tab_id: 9, handles: vec![Handle::new(1)] });
        wait_for_calls(&sender, 1);
        panels.on_notification(&HostNotification::PanelAction {
            panel_id: PROPERTIES_PANEL_ID.into(),
            control_id: PROPERTIES_TABLE.into(),
            action: "change".into(),
            value: None,
        });
        panels.on_notification(&HostNotification::DocumentTabClosed { tab_id: 7 });
        drop(release);
        // Request #1 returns and the queued restore is reached; it must drop.
        thread::sleep(Duration::from_millis(200));
        assert_eq!(sender.calls.lock().unwrap().len(), 1, "the queued job must not send to the closed tab");
    }

    /// A boxed sender for [`Panels::bind`] that records into a shared
    /// [`Recorder`], so the test can read what the worker sent afterwards.
    struct Forward(Arc<Recorder>);

    impl PluginRequestSender for Forward {
        fn request(&self, request: PluginRequest) -> Result<PluginResponse, ocs_plugin_api::host::PluginRequestError> {
            self.0.request(request)
        }
    }

    #[test]
    fn a_rebind_after_a_close_starts_a_fresh_worker() {
        // The old worker is blocked for ever in a request for the closed tab.
        // The rebind retires its channel, so a later selection still updates
        // the panel.
        let rec = Arc::new(Recorder::default());
        let (release, blocked) = mpsc::channel();
        let stuck = Arc::new(BlockingSender { calls: Mutex::new(Vec::new()), release: Mutex::new(blocked) });
        let panels = Panels::new();
        {
            let mut st = panels.lock();
            st.tab_id = Some(7);
            st.sender = Some(stuck.clone());
            st.properties_shown = true;
        }
        panels.on_notification(&HostNotification::SelectionChangedV4 { tab_id: 9, handles: vec![Handle::new(1)] });
        wait_for_calls(&stuck, 1);

        panels.on_notification(&HostNotification::DocumentTabClosed { tab_id: 7 });
        panels.rebind(9, Some(Box::new(Forward(rec.clone()))), None);
        panels.on_notification(&HostNotification::SelectionChangedV4 { tab_id: 9, handles: vec![Handle::new(2)] });
        assert_eq!(
            wait_for_properties_update(&rec, 0),
            vec![strings(&["Selection", "No Civil-OCS object selected"])],
            "the fresh worker delivers the update after the rebind"
        );
        assert!(!panels.lock().tab_closed);
        drop(release);
    }

    #[test]
    fn a_binding_move_retires_a_worker_stuck_on_the_old_tab() {
        // The worker can be inside a request for the bound tab when a command
        // in another tab moves the binding. The host defers that request, and
        // if the old tab closes before it is served its close notification is
        // no longer ours: it is ignored, `tab_closed` stays false, and the
        // stuck worker is never replaced. Every later job would queue behind
        // it. A binding move must retire the worker on its own.
        let rec = Arc::new(Recorder::default());
        let (release, blocked) = mpsc::channel();
        let stuck = Arc::new(StuckSender { calls: Mutex::new(Vec::new()), release: Mutex::new(blocked) });
        let panels = Panels::new();
        {
            let mut st = panels.lock();
            st.tab_id = Some(7);
            st.sender = Some(stuck.clone());
            st.properties_shown = true;
        }
        // The bound tab's selection starts a read that never returns here.
        panels.on_notification(&HostNotification::SelectionChangedV4 { tab_id: 7, handles: vec![Handle::new(1)] });
        wait_for_calls_on(&stuck.calls, 1);

        // A command in tab 9 moves the binding while tab 7 is still open.
        panels.rebind(9, Some(Box::new(Forward(rec.clone()))), None);
        // Tab 7 closes afterwards: it is not the bound tab any more, so the
        // notification is ignored (as `tab_event` says it must be).
        panels.on_notification(&HostNotification::DocumentTabClosed { tab_id: 7 });
        assert!(!panels.lock().tab_closed, "the close is another tab's");

        panels.on_notification(&HostNotification::SelectionChangedV4 { tab_id: 9, handles: vec![Handle::new(2)] });
        assert_eq!(
            wait_for_properties_update(&rec, 0),
            vec![strings(&["Selection", "No Civil-OCS object selected"])],
            "the binding move must leave a live worker for the new tab"
        );
        drop(release);
    }

    #[test]
    fn the_worker_holds_no_panel_lock_across_a_host_request() {
        // The request blocks until the host serves it, and the runner locks
        // the same state for every notification. A lock held across that
        // request would freeze the runner for as long as the host is busy.
        let (release, blocked) = mpsc::channel();
        let sender = Arc::new(BlockingSender { calls: Mutex::new(Vec::new()), release: Mutex::new(blocked) });
        let panels = Panels::new();
        {
            let mut st = panels.lock();
            st.tab_id = Some(7);
            st.sender = Some(sender.clone());
            st.properties_shown = true;
        }
        panels.on_notification(&HostNotification::SelectionChangedV4 { tab_id: 9, handles: vec![Handle::new(1)] });
        wait_for_calls(&sender, 1);
        // The worker is inside the request now (the sender holds it until
        // `release` drops); the state must be lockable while it waits. The
        // worker's other tick may hold the lock for a moment, so try for a
        // while; a lock held across the request would never let go.
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            let guard = panels.state.try_lock();
            if guard.is_ok() {
                break;
            }
            assert!(Instant::now() < deadline, "the worker holds the panel state lock across the host request");
            thread::sleep(Duration::from_millis(5));
        }
        drop(release);
    }

    #[test]
    fn selection_is_read_only_while_the_panels_are_shown_and_only_when_it_changed() {
        let a = Handle::new(1);
        let b = Handle::new(2);
        assert!(should_read_selection(true, false, &[], &[a]));
        assert!(should_read_selection(true, false, &[a], &[b]));
        assert!(!should_read_selection(true, false, &[a], &[a]), "same selection: nothing to read");
        assert!(!should_read_selection(false, false, &[], &[a]), "hidden: a selection change costs nothing");
        assert!(!should_read_selection(false, false, &[a], &[b]), "hidden: even a new selection is not read");
        assert!(should_read_selection(true, true, &[a], &[a]), "after a notice the panel shows nothing cached: read again");
        assert!(should_read_selection(true, true, &[], &[]), "after a notice an empty selection is re-read too");
        assert!(!should_read_selection(false, true, &[a], &[a]), "hidden: there is no notice to replace");
    }

    #[test]
    fn returning_to_the_bound_drawing_after_a_notice_reads_the_selection_again() {
        // Select X in tab 7, select something in tab 9 (the notice shows), go
        // back to 7: the host re-sends X, which matches the cached handles.
        // Comparing handles alone would leave the panel on "Drawing changed"
        // in the drawing it is showing; the notice must be replaced by a read
        // of the selection the bound tab actually has, including empty.
        let notice = vec![strings(&["Drawing changed", "press Refresh"])];
        for cached in [vec![Handle::new(1)], Vec::new()] {
            let rec = Arc::new(Recorder::default());
            let panels = Panels::new();
            {
                let mut st = panels.lock();
                st.tab_id = Some(7);
                st.sender = Some(rec.clone());
                st.properties_shown = true;
                st.selection = cached.clone();
            }
            panels.on_notification(&HostNotification::SelectionChangedV4 { tab_id: 9, handles: vec![Handle::new(2)] });
            assert_eq!(wait_for_properties_update(&rec, 0), notice);
            panels.on_notification(&HostNotification::SelectionChangedV4 { tab_id: 7, handles: cached.clone() });
            let rows = wait_for_properties_update(&rec, 1);
            assert_ne!(rows, notice, "the notice is gone, for {cached:?}");
            assert_eq!(rows, vec![strings(&["Selection", "No Civil-OCS object selected"])]);
            assert!(!panels.lock().notice_shown, "the read clears the notice");
        }
    }

    /// A whole document opened in the bound tab replaces the drawing under
    /// the panels: its `CIVIL/PROJECT` link is the one to follow, and the
    /// history watcher must stop watching the old project at once. Otherwise
    /// a save of the old project would redraw the old project's alignments
    /// into the new drawing.
    #[test]
    fn a_document_opened_in_the_bound_tab_follows_its_own_project() {
        let _config = crate::project::tests::CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = civil_engine::test_support::TempDir::new("ocs-tabs-open");
        let old = Project::create(root.path(), "OldJob").unwrap();
        let new = Project::create(root.path(), "NewJob").unwrap();
        new.save_alignment(&alignment("Main Road", 1000.0, 250.0)).unwrap();
        let config = civil_engine::test_support::TempDir::new("ocs-config-tabs");
        let old_config = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", config.path());
        Settings { projects_root: root.path().to_path_buf(), current_project: Some(old.name.clone()), select_object: false }.save().unwrap();

        let rec = Arc::new(Recorder::default());
        *rec.project.lock().unwrap() = Some(new.name.clone());
        let panels = Panels::new();
        {
            let mut st = panels.lock();
            st.tab_id = Some(7);
            st.sender = Some(rec.clone());
            st.watch_project = Some(old.dir.clone());
            st.watch = history_watch::Watch::bound(&old.dir);
            st.selection = vec![Handle::new(1)];
            st.project_values = project_values(Some(&old.name), &[], &[], &[], &[], &[], &[], &Drawn::default(), &[]);
            st.properties_values = properties_values(Some(&old.name), None, None);
        }
        panels.on_notification(&HostNotification::DocumentOpened { tab_id: 7 });

        let project_vals = wait_for_panel_update(&rec, PROJECT_PANEL_ID, 0);
        let rows = wait_for_properties_update(&rec, 0);
        let (watched, selected, cached) = {
            let st = panels.lock();
            (st.watch_project.clone(), st.selection.clone(), st.project_values[PROJECT_FIELD].clone())
        };
        match old_config {
            Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }

        assert_eq!(project_vals[PROJECT_FIELD], DialogValue::Text("NewJob".into()));
        assert_eq!(drawn_slots(&project_vals, ALIGNMENTS_TABLE).iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), ["Main Road"]);
        assert_eq!(rows, vec![strings(&["Selection", "No Civil-OCS object selected"])], "the old drawing's selection is gone");
        assert_eq!(watched.as_deref(), Some(new.dir.as_path()), "the watcher follows the new drawing's project");
        assert!(selected.is_empty());
        assert_eq!(cached, DialogValue::Text("NewJob".into()));
    }

    /// The same notification in a tab that is not the bound one, or after the
    /// bound tab closed, changes nothing: its drawing is not what the panels
    /// show.
    #[test]
    fn a_document_opened_elsewhere_does_not_move_the_panels() {
        let rec = Arc::new(Recorder::default());
        *rec.project.lock().unwrap() = Some("NewJob".into());
        let panels = Panels::new();
        let old = PathBuf::from("/tmp/old-project");
        {
            let mut st = panels.lock();
            st.tab_id = Some(7);
            st.sender = Some(rec.clone());
            st.watch_project = Some(old.clone());
        }
        panels.on_notification(&HostNotification::DocumentOpened { tab_id: 9 });
        assert_eq!(panels.lock().watch_project, Some(old.clone()));
        panels.on_notification(&HostNotification::DocumentTabClosed { tab_id: 7 });
        panels.on_notification(&HostNotification::DocumentOpened { tab_id: 7 });
        assert_eq!(panels.lock().watch_project, Some(old));
        assert!(rec.calls.lock().unwrap().is_empty(), "no read or write for another tab: {:?}", rec.calls.lock().unwrap());
    }

    /// A sender whose requests block until the test releases them: if the
    /// notification path called it on the runner thread, `on_notification`
    /// would wait here and the thread ids would show it.
    struct BlockingSender {
        calls: Mutex<Vec<thread::ThreadId>>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl PluginRequestSender for BlockingSender {
        fn request(&self, _request: PluginRequest) -> Result<PluginResponse, ocs_plugin_api::host::PluginRequestError> {
            self.calls.lock().unwrap().push(thread::current().id());
            let _ = self.release.lock().unwrap().recv_timeout(Duration::from_secs(5));
            Err(ocs_plugin_api::host::PluginRequestError("blocked for the test".into()))
        }
    }

    /// A sender that blocks until the test drops the other end, like the real
    /// host does for a request it will never serve (a closed tab). No timeout:
    /// a test that forgets to release it hangs, which is the point.
    struct StuckSender {
        calls: Mutex<Vec<thread::ThreadId>>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl PluginRequestSender for StuckSender {
        fn request(&self, _request: PluginRequest) -> Result<PluginResponse, ocs_plugin_api::host::PluginRequestError> {
            self.calls.lock().unwrap().push(thread::current().id());
            let _ = self.release.lock().unwrap().recv();
            Err(ocs_plugin_api::host::PluginRequestError("blocked for the test".into()))
        }
    }

    #[test]
    fn the_notification_path_never_blocks_on_a_host_request() {
        let (release, blocked) = mpsc::channel();
        let sender = Arc::new(BlockingSender { calls: Mutex::new(Vec::new()), release: Mutex::new(blocked) });
        let panels = Panels::new();
        {
            let mut st = panels.lock();
            st.tab_id = Some(7);
            st.sender = Some(sender.clone());
            st.properties_shown = true;
        }
        // The sender is still blocked when this returns: the runner did not
        // wait for the host.
        panels.on_notification(&HostNotification::SelectionChangedV4 { tab_id: 9, handles: vec![Handle::new(1)] });
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            {
                let calls = sender.calls.lock().unwrap();
                if let Some(id) = calls.first() {
                    assert_ne!(*id, thread::current().id(), "the request must run on the worker, not the runner");
                    break;
                }
            }
            assert!(Instant::now() < deadline, "the worker never sent the notice");
            thread::sleep(Duration::from_millis(5));
        }
        drop(release);
    }

    /// API 22+: the host sends `SelectionChangedDigest` INSTEAD OF the handle
    /// lists. It must drive Civil Properties exactly as they did (the
    /// regression of the 13 → 33 manifest bump: the panel followed nothing
    /// until Refresh).
    #[test]
    fn a_selection_digest_drives_civil_properties_like_the_handle_list() {
        let bound = |selected: &[u64]| {
            let rec = Arc::new(Recorder::default());
            *rec.selected.lock().unwrap() = selected.iter().map(|h| Handle::new(*h)).collect();
            let panels = Panels::new();
            {
                let mut st = panels.lock();
                st.tab_id = Some(7);
                st.sender = Some(rec.clone());
                st.properties_shown = true;
                st.properties_values = properties_values(Some("Job"), None, None);
            }
            (rec, panels)
        };
        let after_the_read = |rec: &Recorder| -> Vec<String> {
            rec.calls.lock().unwrap().iter().filter(|c| !matches!(c, PluginRequest::GetSelection)).map(|c| format!("{c:?}")).collect()
        };
        let reads = |rec: &Recorder| rec.calls.lock().unwrap().iter().filter(|c| matches!(c, PluginRequest::GetSelection)).count();
        let (legacy_rec, legacy) = bound(&[1]);
        legacy.on_notification(&HostNotification::SelectionChangedV4 { tab_id: 7, handles: vec![Handle::new(1)] });
        let want = wait_for_properties_update(&legacy_rec, 0);

        let (rec, panels) = bound(&[1]);
        panels.on_notification(&HostNotification::SelectionChangedDigest { tab_id: 7, revision: 1, count: 1 });
        assert_eq!(wait_for_properties_update(&rec, 0), want, "the digest wrote what the handle list writes");
        assert_eq!(reads(&rec), 1, "one read of the selection");
        assert_eq!(panels.lock().selection, vec![Handle::new(1)], "the cached selection is the one read");
        assert_eq!(after_the_read(&rec), after_the_read(&legacy_rec), "and then the same requests");

        // Deselecting: count 0 needs no read, and the panel follows.
        panels.on_notification(&HostNotification::SelectionChangedDigest { tab_id: 7, revision: 2, count: 0 });
        wait_for_properties_update(&rec, 1);
        assert!(panels.lock().selection.is_empty());
        assert_eq!(reads(&rec), 1, "an empty selection is not read");

        // Another drawing's digest: the notice, and its selection is not read
        // (the sender is pinned to tab 7).
        let (rec, panels) = bound(&[1]);
        panels.on_notification(&HostNotification::SelectionChangedDigest { tab_id: 9, revision: 1, count: 1 });
        assert_eq!(wait_for_properties_update(&rec, 0), vec![strings(&["Drawing changed", "press Refresh"])]);
        assert_eq!(reads(&rec), 0);

        // A hidden panel reads nothing, as with the handle list.
        let (rec, panels) = bound(&[1]);
        panels.lock().properties_shown = false;
        panels.on_notification(&HostNotification::SelectionChangedDigest { tab_id: 7, revision: 1, count: 1 });
        thread::sleep(Duration::from_millis(40));
        assert!(rec.calls.lock().unwrap().is_empty(), "{:?}", rec.calls.lock().unwrap());
    }

    #[test]
    fn selection_reads_and_restores_run_on_the_worker_too() {
        let rec = Arc::new(Recorder::default());
        let panels = Panels::new();
        {
            let mut st = panels.lock();
            st.tab_id = Some(7);
            st.sender = Some(rec.clone());
            st.properties_shown = true;
            st.properties_values = properties_values(Some("Job"), None, None);
        }
        panels.on_notification(&HostNotification::SelectionChangedV4 { tab_id: 7, handles: vec![Handle::new(1)] });
        assert_eq!(
            wait_for_properties_update(&rec, 0),
            vec![strings(&["Selection", "No Civil-OCS object selected"])],
            "the selection was read and written"
        );
        panels.on_notification(&HostNotification::PanelAction {
            panel_id: PROPERTIES_PANEL_ID.into(),
            control_id: PROPERTIES_TABLE.into(),
            action: "change".into(),
            value: None,
        });
        assert_eq!(
            wait_for_properties_update(&rec, 1),
            vec![strings(&["Selection", "No Civil-OCS object selected"])],
            "restore re-puts the cached values"
        );
        let threads = rec.threads.lock().unwrap();
        assert!(threads.iter().all(|t| *t != thread::current().id()), "all requests run off the runner: {threads:?}");
    }

    /// A host that only records the panel toggles asked of it; everything the
    /// trait requires but a toggle never touches is inert.
    struct ToggleHost {
        doc: Document,
        toggled: Vec<(String, Option<bool>)>,
        refuse: Vec<String>,
        errors: Vec<String>,
    }

    impl ToggleHost {
        fn new() -> Self {
            Self { doc: Document::new(), toggled: Vec::new(), refuse: Vec::new(), errors: Vec::new() }
        }
    }

    impl HostApi for ToggleHost {
        fn tab_index(&self) -> usize {
            0
        }
        fn document(&self) -> &Document {
            &self.doc
        }
        fn document_mut(&mut self) -> &mut Document {
            &mut self.doc
        }
        fn add_entity(&mut self, entity: EntityType) -> Handle {
            self.doc.add_entity(entity).expect("add entity")
        }
        fn bump_geometry(&mut self) {}
        fn read_record(&self, handle: Handle, app_name: &str) -> Option<&ExtendedDataRecord> {
            crate::fake_xdata::read_on_entity(&self.doc, handle, app_name)
        }
        fn write_record(&mut self, handle: Handle, record: ExtendedDataRecord) -> bool {
            crate::fake_xdata::write_on_entity(&mut self.doc, handle, record)
        }
        fn remove_record(&mut self, handle: Handle, app_name: &str) -> bool {
            crate::fake_xdata::remove_on_entity(&mut self.doc, handle, app_name)
        }
        fn push_undo(&mut self, _label: &str) {}
        fn set_dirty(&mut self) {}
        fn push_info(&mut self, _msg: &str) {}
        fn push_output(&mut self, _msg: &str) {}
        fn push_error(&mut self, msg: &str) {
            self.errors.push(msg.to_string());
        }
        fn start_interactive(&mut self, _command: Box<dyn InteractiveCommand>) {}
        fn plugin_state_any(&self, _plugin_id: &str) -> Option<&(dyn std::any::Any + Send + Sync)> {
            None
        }
        fn plugin_state_any_mut(&mut self, _plugin_id: &str) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
            None
        }
        fn ensure_plugin_state_any(
            &mut self,
            _plugin_id: &'static str,
            _init: &mut dyn FnMut() -> Box<dyn std::any::Any + Send + Sync>,
        ) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
            None
        }
        fn document_reader(&self) -> Box<dyn DocumentReader + '_> {
            Box::new(CadDocumentReader(&self.doc))
        }
        fn toggle_panel(&mut self, panel_id: &str, show: Option<bool>) -> bool {
            self.toggled.push((panel_id.to_string(), show));
            !self.refuse.iter().any(|id| id == panel_id)
        }
        fn register_panel(&mut self, _panel: PanelDef) -> bool {
            true
        }
        fn update_panel(&mut self, _panel_id: &str, _values: std::collections::HashMap<String, DialogValue>) -> bool {
            true
        }
    }

    /// At load the Project Browser opens (on by default), Object
    /// Properties stays hidden, and the next toggle press closes it.
    #[test]
    fn the_project_browser_opens_at_load() {
        let panels = Panels::new();
        let mut host = ToggleHost::new();
        panels.load(&mut host);
        assert_eq!(host.toggled, vec![(PROJECT_PANEL_ID.to_string(), Some(true))]);
        assert!(panels.lock().project_shown && !panels.lock().properties_shown);
        host.toggled.clear();
        assert_eq!(panels.toggle(&mut host, Target::Project), Ok(false));
    }

    #[test]
    fn each_panel_toggle_acts_on_only_its_own_panel() {
        let panels = Panels::new();
        let mut host = ToggleHost::new();

        assert_eq!(panels.toggle(&mut host, Target::Project), Ok(true));
        assert_eq!(host.toggled, vec![(PROJECT_PANEL_ID.to_string(), Some(true))]);
        assert!(panels.lock().project_shown);
        assert!(!panels.lock().properties_shown, "Civil Properties stays closed");

        host.toggled.clear();
        assert_eq!(panels.toggle(&mut host, Target::Properties), Ok(true));
        assert_eq!(host.toggled, vec![(PROPERTIES_PANEL_ID.to_string(), Some(true))]);
        assert!(panels.lock().properties_shown);

        host.toggled.clear();
        assert_eq!(panels.toggle(&mut host, Target::Project), Ok(false));
        assert_eq!(host.toggled, vec![(PROJECT_PANEL_ID.to_string(), Some(false))]);
        assert!(!panels.lock().project_shown);
        assert!(panels.lock().properties_shown, "the other panel is untouched");
    }

    #[test]
    fn both_panels_open_together_and_close_together() {
        let panels = Panels::new();
        let mut host = ToggleHost::new();

        // One panel open: RD_PANELS opens the other rather than closing the
        // visible one.
        panels.lock().project_shown = true;
        assert_eq!(panels.toggle(&mut host, Target::Both), Ok(true));
        assert_eq!(
            host.toggled,
            vec![(PROJECT_PANEL_ID.to_string(), Some(true)), (PROPERTIES_PANEL_ID.to_string(), Some(true))]
        );
        assert!(panels.lock().project_shown && panels.lock().properties_shown);

        host.toggled.clear();
        assert_eq!(panels.toggle(&mut host, Target::Both), Ok(false));
        assert_eq!(
            host.toggled,
            vec![(PROJECT_PANEL_ID.to_string(), Some(false)), (PROPERTIES_PANEL_ID.to_string(), Some(false))]
        );
        let st = panels.lock();
        assert!(!st.project_shown && !st.properties_shown);
    }

    #[test]
    fn a_refused_toggle_leaves_the_button_state_unchanged() {
        let panels = Panels::new();
        let mut host = ToggleHost::new();
        host.refuse.push(PROPERTIES_PANEL_ID.to_string());
        assert!(panels.toggle(&mut host, Target::Properties).is_err());
        assert!(!panels.lock().properties_shown, "the next press must send the same request");

        host.toggled.clear();
        host.refuse.clear();
        assert_eq!(panels.toggle(&mut host, Target::Properties), Ok(true));
        assert_eq!(host.toggled, vec![(PROPERTIES_PANEL_ID.to_string(), Some(true))]);
    }

    #[test]
    fn only_the_properties_panel_reads_the_selection() {
        // The project list does not depend on the selection, so its panel
        // being open must not pay for a selection read.
        assert!(!should_read_selection(false, false, &[], &[Handle::new(1)]));
        assert!(should_read_selection(true, false, &[], &[Handle::new(1)]));
    }

    /// Rule 1 of the 2026-11-24 UX pass: one name per thing. A button of
    /// either panel, or an item of the cursor menu, that runs a command line
    /// the ribbon has a button for carries the ribbon's label (with `…`
    /// allowed after it). The Delete…, Rename… and Remove from Drawing
    /// buttons in a kind's Manage group are short on purpose: the section
    /// names the object.
    #[test]
    fn panel_and_cursor_menu_buttons_carry_the_ribbon_labels() {
        fn walk(c: &DialogControl, out: &mut Vec<(String, String, String)>) {
            match c {
                DialogControl::Button { id, label, action: Some(a), .. } => out.push((id.clone(), label.clone(), a.clone())),
                DialogControl::Row { controls, .. } | DialogControl::Fields { controls, .. } => controls.iter().for_each(|c| walk(c, out)),
                _ => {}
            }
        }
        let mut found = Vec::new();
        for p in [project_panel(), properties_panel()] {
            p.controls.iter().for_each(|c| walk(c, &mut found));
        }
        for kind in std::iter::once(None).chain(civil_ribbon::CONTEXT_TABS.iter().map(|t| Some(t.kind))) {
            found.extend(crate::quad::items(kind).into_iter().map(|(id, label, cmd, _)| (id.to_string(), label.to_string(), cmd.to_string())));
        }
        let (mut checked, mut odd) = (0, Vec::new());
        for (id, label, action) in &found {
            let short = ["_delete", "_rename", "_undraw"].iter().any(|s| id.ends_with(s));
            let Some(place) = civil_ribbon::place_of_line(action) else { continue };
            if short {
                continue;
            }
            checked += 1;
            if label.trim_end_matches('…') != place.label.trim_end_matches('…') {
                odd.push(format!("{id}: {label:?} runs {action}, which the ribbon calls {:?}", place.label));
            }
        }
        assert!(checked > 60, "only {checked} buttons checked");
        assert!(odd.is_empty(), "{}", odd.join("\n"));
    }

    /// Where an editor window sends the user back to OCS it gives the
    /// button's place as the ribbon has it, never a command to type
    /// (workflow pass 2026-11-29, rule 5). Edit Profile's start card names
    /// Ground Profile from Surface.
    #[test]
    fn the_editor_names_ribbon_places_as_the_ribbon_has_them() {
        let src = include_str!("../../civil_editor/src/profile_pane.rs");
        let line = src.lines().find(|l| l.starts_with("pub(crate) const NO_GROUND_LINE: &str = ")).expect("profile_pane.rs has NO_GROUND_LINE");
        let text = line.split('"').nth(1).unwrap();
        let place = civil_ribbon::place_of("RD_PROFILESURF").unwrap().full_path();
        assert!(text.contains(&place), "'{text}' against the ribbon's '{place}'");
        assert!(!text.contains("RD_"), "{text}");
    }

    /// The editor windows are named as the ribbon buttons that open them
    /// (`civil_editor/src/ui_kit.rs`, `window_name`). Edit Alignment and
    /// Profile is the one window showing both views.
    #[test]
    fn editor_windows_are_named_as_their_buttons() {
        let src = include_str!("../../civil_editor/src/ui_kit.rs");
        let name = |konst: &str| -> String {
            let line = src.lines().find(|l| l.trim_start().starts_with(&format!("pub const {konst}: &str = "))).unwrap_or_else(|| panic!("no window_name::{konst}"));
            line.split('"').nth(1).unwrap().to_string()
        };
        for (konst, cmd) in [
            ("EDIT_ALIGNMENT", "RD_ALIGNWINDOW"),
            ("EDIT_PROFILE", "RD_PROFWINDOW"),
            ("COMPOSER", "RD_COMPOSER"),
            ("EDIT_CORRIDOR", "RD_CORREDIT"),
            ("SECTIONS", "RD_SECTIONWINDOW"),
            ("SUPER", "RD_SUPERWINDOW"),
            ("DRAINAGE", "RD_DRAINAGE"),
            ("UTILITIES", "RD_UTILDESIGN"),
            ("HYDRAULICS", "RD_HYDROCALC"),
            ("REPORTS", "RD_REPORTCREATE"),
        ] {
            assert_eq!(name(konst), civil_ribbon::place_of(cmd).unwrap().label, "window_name::{konst} against the button of {cmd}");
        }
        assert_eq!(name("EDIT_BOTH"), "Edit Alignment and Profile");
        // No window keeps a "Civil X" title of its own.
        for f in ["app.rs", "composer.rs", "sections_window.rs", "super_window.rs", "drainage_window.rs", "utilities_window.rs", "hydraulics_window.rs", "reports_window.rs", "main.rs"] {
            let text = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../civil_editor/src").join(f)).unwrap();
            for old in ["\"Civil Composer", "\"Civil Superelevation", "\"Civil Drainage", "\"Civil Utilities", "\"Civil Hydraulics", "\"Civil Report Creator", "\"Civil Editor"] {
                assert!(!text.contains(old), "{f} still titles a window {old}\"");
            }
        }
    }

    /// The shown drawn rows of `table` as (name, "yes" or "").
    fn drawn_slots(values: &HashMap<String, DialogValue>, table: &str) -> Vec<(String, String)> {
        drawn_slots_of(table, values).into_iter().map(|(line, on)| (line.split("  ·  ").next().unwrap_or_default().to_string(), if on { "yes".into() } else { String::new() })).collect()
    }

    fn alignment_rows() -> HashMap<String, DialogValue> {
        let rows = vec![strings(&["Main Road", "Centerline", "100.000", "0+000-0+100", "yes"]), strings(&["Side", "Centerline", "50.000", "0+000-0+050", ""]), strings(&["Ramp", "Offset", "20.000", "0+000-0+020", ""])];
        let mut base = HashMap::from([(ALIGNMENTS_TABLE.to_string(), DialogValue::Table(rows))]);
        fill_drawn_rows(&mut base);
        base
    }

    fn visible(values: &HashMap<String, DialogValue>, id: String) -> bool {
        values[&format!("{id}:visible")] == DialogValue::Visible(true)
    }

    /// Each kind is a check list: per row one tick box (two buttons of one
    /// width, one shown) and then the whole line as text, so no row has a
    /// blank or cut-off cell; above them the summary and the three buttons.
    #[test]
    fn a_drawn_kind_is_a_check_list() {
        for (table, _) in DRAWN_KINDS {
            let controls = drawn_rows(table);
            assert!(matches!(&controls[0], DialogControl::Label { id, .. } if id == &summary_id(table)));
            let DialogControl::Row { controls: top, .. } = &controls[1] else { panic!() };
            let labels: Vec<(&str, bool)> = top.iter().map(|c| match c { DialogControl::Button { label, action, width: None, .. } => (label.as_str(), action.is_some()), other => panic!("{other:?}") }).collect();
            assert_eq!(labels, [("Tick All", false), ("Untick All", false), ("Apply", true)], "only Apply runs a command");
            assert_eq!(controls.len(), 2 + DRAWN_SLOTS);
            for (i, row) in controls[2..].iter().enumerate() {
                let DialogControl::Row { controls: c, .. } = row else { panic!() };
                assert!(matches!(&c[0], DialogControl::Button { id, label, action: None, width: Some(w), .. } if id == &slot_on_id(table, i) && label == TICK_ON && *w == TICK_WIDTH));
                assert!(matches!(&c[1], DialogControl::Button { id, label, action: None, width: Some(w), .. } if id == &slot_off_id(table, i) && label == TICK_OFF && *w == TICK_WIDTH));
                assert!(matches!(&c[2], DialogControl::Label { id, .. } if id == &slot_text_id(table, i)), "the name comes whole, as text");
                assert_eq!(c.len(), 3);
            }
        }
        assert_eq!(tick_of("alignments_on3"), Some((ALIGNMENTS_TABLE, Tick::Row(3, false))), "a press on the ticked face unticks");
        assert_eq!(tick_of("corridors_off149"), Some((CORRIDORS_TABLE, Tick::Row(149, true))));
        assert_eq!(tick_of("surfaces_tick_all"), Some((SURFACES_TABLE, Tick::All(true))));
        assert_eq!(tick_of("surfaces_tick_none"), Some((SURFACES_TABLE, Tick::All(false))));
        for other in ["alignments_on150", "alignments_apply_drawn", "alignments_row3", "alignment_draw", "profiles_on1", "alignments_on"] {
            assert_eq!(tick_of(other), None, "{other}");
        }
    }

    /// A row's line reads without a heading: the name first, then the
    /// facts with their units; a status only when it asks for something.
    #[test]
    fn a_drawn_row_reads_without_a_heading() {
        assert_eq!(slot_line(ALIGNMENTS_TABLE, &strings(&["Main Road", "Centerline", "100.000", "0+000-0+100", "yes"])), "Main Road  ·  Centerline  ·  100.000 m  ·  0+000-0+100");
        assert_eq!(slot_line(ALIGNMENTS_TABLE, &strings(&["Bad", "Centerline", "", "does not build: no elements", ""])), "Bad  ·  Centerline  ·  does not build: no elements");
        assert_eq!(slot_line(SURFACES_TABLE, &strings(&["EG", "TIN", "999", "1783", "575.8 to 578.3", "Up to date", ""])), "EG  ·  TIN  ·  1783 triangles  ·  elev. 575.8–578.3 m");
        assert_eq!(slot_line(SURFACES_TABLE, &strings(&["EG", "TIN", "0", "0", "", "OUT OF DATE", "yes"])), "EG  ·  TIN  ·  0 triangles  ·  OUT OF DATE");
        assert_eq!(slot_line(CORRIDORS_TABLE, &strings(&["Road", "Main Road", "FG", "Two lanes", "Up to date", ""])), "Road  ·  on Main Road  ·  Two lanes  ·  FG  ·  Up to date");
        assert_eq!(slot_line(CORRIDORS_TABLE, &strings(&["Road", "Main Road", "FG", "Two lanes", "OUT OF DATE", ""])), "Road  ·  on Main Road  ·  Two lanes  ·  FG  ·  OUT OF DATE");
        // A20: a corridor named as its alignment does not say it twice.
        assert_eq!(slot_line(CORRIDORS_TABLE, &strings(&["N1000-MOD", "N1000-MOD", "FG-MOD", "Basic Road", "Up to date", "yes"])), "N1000-MOD  ·  Basic Road  ·  FG-MOD  ·  Up to date");
        assert_eq!(slot_line(CORRIDORS_TABLE, &strings(&["Road", "Main Road", "FG", "per region", "Up to date", ""])), "Road  ·  on Main Road  ·  per region  ·  FG  ·  Up to date");
    }

    /// The rows as the drawing is: a ticked box for a drawn object, an
    /// empty one otherwise, the unused rows hidden; Apply waits for a tick.
    /// A10 (workflow pass, batch 3): with no project open the Project
    /// Browser says so in plain words, has the **Project…** button beside
    /// the name, and every section's first line says what to do; its ticks
    /// and their buttons are hidden. With a project the lines are as before.
    #[test]
    fn with_no_project_the_browser_says_so_and_has_the_project_button() {
        let contents = ProjectContents { alignments: vec![], profiles: vec![], surfaces: vec![], corridors: vec![], stale: vec![], stale_surfaces: vec![], drawn: Drawn::default(), others: vec![], refs: vec![], paused: false };
        let none = contents.values(None);
        assert_eq!(none[PROJECT_FIELD], DialogValue::Text("No project open".into()));
        assert_eq!(none[UPDATES_FIELD], DialogValue::Text("—".into()));
        let open = contents.values(Some("Job"));
        for (table, noun) in DRAWN_KINDS {
            assert_eq!(none[&summary_id(table)], DialogValue::Text("Open a project first.".into()), "{table}");
            assert_eq!(open[&summary_id(table)], DialogValue::Text(format!("No {noun}s in this project yet.")), "{table}");
            for id in [apply_id(table), tick_all_id(table), tick_none_id(table), slot_text_id(table, 0)] {
                assert!(!visible(&none, id));
            }
        }
        // A pending-tick pass over the values keeps the line.
        let shown = show_pending(&none, &mut PendingTicks::new());
        assert_eq!(shown[&summary_id(SURFACES_TABLE)], DialogValue::Text("Open a project first.".into()));
        // The tables: one row, its first cell the same line (`none` with a project).
        let mut tables = 0;
        for (id, columns) in panel_tables() {
            let first = |v: &HashMap<String, DialogValue>| match &v[&id] {
                DialogValue::Table(rows) => {
                    assert_eq!((rows.len(), rows[0].len()), (1, columns.max(1)), "{id}");
                    assert!(rows[0][1..].iter().all(String::is_empty), "{id}");
                    rows[0][0].clone()
                }
                other => panic!("{id}: {other:?}"),
            };
            assert_eq!(first(&none), "Open a project first.", "{id}");
            assert_eq!(first(&open), "none", "{id}");
            tables += 1;
        }
        assert!(tables > 10, "{tables}");
        // No value tells the user to type a command.
        for (id, v) in &none {
            if let DialogValue::Text(t) = v {
                assert!(!t.contains("RD_"), "{id}: {t}");
            }
        }
        // The header: the name and the Project… button in one row, first.
        let p = project_panel();
        match &p.controls[0] {
            DialogControl::Row { controls, .. } => {
                assert!(matches!(&controls[0], DialogControl::Text { id, label, default } if id == PROJECT_FIELD && label == "Project" && default == "No project open"));
                assert!(matches!(&controls[1], DialogControl::Button { id, label, action, .. } if id == PROJECT_BUTTON && label == "Project…" && action.as_deref() == Some("RD_PROJECT")));
                assert_eq!(controls.len(), 2);
            }
            other => panic!("the header row comes first: {other:?}"),
        }
    }

    #[test]
    fn drawn_rows_show_what_is_drawn() {
        let base = alignment_rows();
        assert_eq!(base[&slot_text_id(ALIGNMENTS_TABLE, 0)], DialogValue::Text("Main Road  ·  Centerline  ·  100.000 m  ·  0+000-0+100".into()));
        assert!(visible(&base, slot_on_id(ALIGNMENTS_TABLE, 0)) && !visible(&base, slot_off_id(ALIGNMENTS_TABLE, 0)));
        assert!(!visible(&base, slot_on_id(ALIGNMENTS_TABLE, 1)) && visible(&base, slot_off_id(ALIGNMENTS_TABLE, 1)));
        for id in [slot_text_id(ALIGNMENTS_TABLE, 3), slot_on_id(ALIGNMENTS_TABLE, 3), slot_off_id(ALIGNMENTS_TABLE, 3)] {
            assert!(!visible(&base, id));
        }
        assert_eq!(base[&summary_id(ALIGNMENTS_TABLE)], DialogValue::Text("1 of 3 drawn.  Tick to show in the drawing, then Apply.".into()));
        assert_eq!(base[&format!("{}:enabled", apply_id(ALIGNMENTS_TABLE))], DialogValue::Enabled(false));
        assert!(visible(&base, apply_id(ALIGNMENTS_TABLE)) && visible(&base, tick_all_id(ALIGNMENTS_TABLE)));
        // No surfaces: no rows, no buttons, and the line says so.
        assert_eq!(base[&summary_id(SURFACES_TABLE)], DialogValue::Text("No surfaces in this project yet.".into()));
        for id in [slot_text_id(SURFACES_TABLE, 0), slot_off_id(SURFACES_TABLE, 0), apply_id(SURFACES_TABLE), tick_all_id(SURFACES_TABLE), tick_none_id(SURFACES_TABLE)] {
            assert!(!visible(&base, id));
        }
        // The table itself is not sent: the panel has no such control.
        assert!(!base.contains_key(ALIGNMENTS_TABLE));
        // Every value is for a control the panel has (an unknown id makes
        // the host refuse a read back of the panel).
        let mut ids = std::collections::BTreeSet::new();
        fn walk(c: &DialogControl, out: &mut std::collections::BTreeSet<String>) {
            if let Some(id) = c.id() {
                out.insert(id.to_string());
            }
            if let DialogControl::Row { controls, .. } | DialogControl::Fields { controls, .. } | DialogControl::Column { controls, .. } = c {
                controls.iter().for_each(|c| walk(c, out));
            }
        }
        project_panel().controls.iter().for_each(|c| walk(c, &mut ids));
        for key in base.keys() {
            let id = key.split(':').next().unwrap();
            assert!(ids.contains(id), "{key} is for no control of the panel");
        }
        // Past the last slot: the last row says how many more, with no box.
        let many: Vec<Vec<String>> = (0..DRAWN_SLOTS + 5).map(|i| strings(&[&format!("A{i}"), "Centerline", "1.000", "0+000-0+001", "yes"])).collect();
        let mut base = HashMap::from([(ALIGNMENTS_TABLE.to_string(), DialogValue::Table(many))]);
        fill_drawn_rows(&mut base);
        let last = DRAWN_SLOTS - 1;
        assert_eq!(base[&slot_text_id(ALIGNMENTS_TABLE, last)], DialogValue::Text("6 more alignments: use the Draw and Remove from Drawing buttons".into()));
        assert!(visible(&base, slot_text_id(ALIGNMENTS_TABLE, last)) && !visible(&base, slot_on_id(ALIGNMENTS_TABLE, last)) && !visible(&base, slot_off_id(ALIGNMENTS_TABLE, last)));
        assert_eq!(drawn_slots_of(ALIGNMENTS_TABLE, &base).len(), DRAWN_SLOTS - 1);
    }

    /// Ticks wait for Apply: a press flips the box, notes the row and the
    /// summary and wakes Apply; pressing back clears it; Apply's plan is
    /// what changed, by name; a refresh keeps the ticks whose rows remain.
    #[test]
    fn drawn_ticks_plan_the_batch() {
        let base = alignment_rows();
        let names = strings(&["Main Road", "Side", "Ramp"]);
        let slots = drawn_slots_of(ALIGNMENTS_TABLE, &base);
        let mut pending = PendingTicks::new();
        // As shown: nothing to do.
        assert_eq!(show_pending(&base, &mut pending), base);
        assert_eq!(plan_drawn(&slots, &names, &pending[ALIGNMENTS_TABLE]), (vec![], vec![]));
        // Main Road off, Ramp on.
        tick(&base, &mut pending, ALIGNMENTS_TABLE, Tick::Row(0, false));
        tick(&base, &mut pending, ALIGNMENTS_TABLE, Tick::Row(2, true));
        let shown = show_pending(&base, &mut pending);
        assert!(!visible(&shown, slot_on_id(ALIGNMENTS_TABLE, 0)) && visible(&shown, slot_off_id(ALIGNMENTS_TABLE, 0)));
        assert!(visible(&shown, slot_on_id(ALIGNMENTS_TABLE, 2)) && !visible(&shown, slot_off_id(ALIGNMENTS_TABLE, 2)));
        assert_eq!(shown[&slot_text_id(ALIGNMENTS_TABLE, 0)], DialogValue::Text("Main Road  ·  Centerline  ·  100.000 m  ·  0+000-0+100      ← remove".into()));
        assert_eq!(shown[&slot_text_id(ALIGNMENTS_TABLE, 2)], DialogValue::Text("Ramp  ·  Offset  ·  20.000 m  ·  0+000-0+020      ← draw".into()));
        assert_eq!(shown[&slot_text_id(ALIGNMENTS_TABLE, 1)], base[&slot_text_id(ALIGNMENTS_TABLE, 1)]);
        assert_eq!(shown[&summary_id(ALIGNMENTS_TABLE)], DialogValue::Text("1 of 3 drawn.  Waiting for Apply: 1 to draw, 1 to remove from the drawing.".into()));
        assert_eq!(shown[&format!("{}:enabled", apply_id(ALIGNMENTS_TABLE))], DialogValue::Enabled(true));
        assert_eq!(plan_drawn(&slots, &names, &pending[ALIGNMENTS_TABLE]), (strings(&["Ramp"]), strings(&["Main Road"])));
        // The base values are untouched: the notes never become the rows' keys.
        assert_eq!(drawn_slots_of(ALIGNMENTS_TABLE, &base), slots);
        // Pressing a box back is no change, and is forgotten.
        tick(&base, &mut pending, ALIGNMENTS_TABLE, Tick::Row(0, true));
        show_pending(&base, &mut pending);
        assert_eq!(pending[ALIGNMENTS_TABLE].len(), 1);
        // Tick All and Untick All.
        tick(&base, &mut pending, ALIGNMENTS_TABLE, Tick::All(true));
        assert_eq!(plan_drawn(&slots, &names, &pending[ALIGNMENTS_TABLE]), (strings(&["Side", "Ramp"]), vec![]));
        tick(&base, &mut pending, ALIGNMENTS_TABLE, Tick::All(false));
        let shown = show_pending(&base, &mut pending);
        assert_eq!(plan_drawn(&slots, &names, &pending[ALIGNMENTS_TABLE]), (vec![], strings(&["Main Road"])));
        assert_eq!(shown[&summary_id(ALIGNMENTS_TABLE)], DialogValue::Text("1 of 3 drawn.  Waiting for Apply: 1 to remove from the drawing.".into()));
        // A press past the rows does nothing.
        tick(&base, &mut pending, ALIGNMENTS_TABLE, Tick::Row(7, true));
        assert_eq!(pending[ALIGNMENTS_TABLE].len(), 1, "only Main Road differs from the drawing");
        // A refresh where Ramp is gone and Side was renamed: only the tick
        // for the row that is still there (Main Road) stays.
        tick(&base, &mut pending, ALIGNMENTS_TABLE, Tick::Row(1, true));
        let rows = vec![strings(&["Main Road", "Centerline", "100.000", "0+000-0+100", "yes"]), strings(&["Side Street", "Centerline", "50.000", "0+000-0+050", ""])];
        let mut newer = HashMap::from([(ALIGNMENTS_TABLE.to_string(), DialogValue::Table(rows))]);
        fill_drawn_rows(&mut newer);
        let shown = show_pending(&newer, &mut pending);
        assert_eq!(pending[ALIGNMENTS_TABLE].keys().collect::<Vec<_>>(), ["Main Road  ·  Centerline  ·  100.000 m  ·  0+000-0+100"]);
        assert!(visible(&shown, slot_off_id(ALIGNMENTS_TABLE, 1)), "Side Street is as the drawing has it");
        let slots = drawn_slots_of(ALIGNMENTS_TABLE, &newer);
        assert_eq!(plan_drawn(&slots, &strings(&["Main Road", "Side Street"]), &pending[ALIGNMENTS_TABLE]), (vec![], strings(&["Main Road"])));
        // Once the drawing has what a tick asked for, the tick is done.
        let rows = vec![strings(&["Main Road", "Centerline", "100.000", "0+000-0+100", ""])];
        let mut after = HashMap::from([(ALIGNMENTS_TABLE.to_string(), DialogValue::Table(rows))]);
        fill_drawn_rows(&mut after);
        assert_eq!(show_pending(&after, &mut pending), after);
        assert!(pending[ALIGNMENTS_TABLE].is_empty());
    }

    /// A press on a tick box reaches the plugin as a panel "click" with no
    /// `HostApi`: the plugin notes it and sends the kind's rows back; other
    /// kinds and other panels are left alone.
    #[test]
    fn a_tick_press_is_kept_until_apply() {
        let panels = Panels::new();
        panels.lock().project_values = alignment_rows();
        let press = |control: &str, panel: &str, action: &str| {
            panels.on_notification(&HostNotification::PanelAction { panel_id: panel.into(), control_id: control.into(), action: action.into(), value: None });
        };
        press("alignments_off1", PROJECT_PANEL_ID, "click");
        press("alignments_on0", PROPERTIES_PANEL_ID, "click");
        press("alignments_on0", PROJECT_PANEL_ID, "change");
        press("alignment_draw", PROJECT_PANEL_ID, "click");
        let side = HashMap::from([("Side  ·  Centerline  ·  50.000 m  ·  0+000-0+050".to_string(), true)]);
        assert_eq!(panels.lock().drawn_pending[ALIGNMENTS_TABLE], side);
        // A command in the same tab keeps the ticks (every dispatch binds
        // before its command runs); one in another tab is about another
        // drawing, so the ticks are gone before Apply or a refresh can use
        // them there.
        panels.rebind(7, None, None);
        press("alignments_off1", PROJECT_PANEL_ID, "click");
        panels.rebind(7, None, None);
        assert_eq!(panels.lock().drawn_pending[ALIGNMENTS_TABLE], side);
        panels.rebind(9, None, None);
        assert!(panels.lock().drawn_pending.is_empty(), "ticks do not follow the user into another drawing");
        // Nor into another drawing opened in the same tab: gone at the
        // notice itself, since a command run before the queued read of the
        // new drawing lands outdates that read.
        press("alignments_off1", PROJECT_PANEL_ID, "click");
        panels.on_notification(&HostNotification::DocumentOpened { tab_id: 9 });
        assert!(panels.lock().drawn_pending.is_empty(), "a drawing opened in the bound tab");
        // Nor into another project in the same tab (RD_PROJECT), even one
        // whose rows read the same.
        panels.rebind(9, None, Some(PathBuf::from("/projects/Job")));
        press("alignments_off1", PROJECT_PANEL_ID, "click");
        panels.lock().keep_ticks_of(Some(Path::new("/projects/Job")));
        assert_eq!(panels.lock().drawn_pending[ALIGNMENTS_TABLE], side);
        panels.lock().keep_ticks_of(Some(Path::new("/projects/Job copy")));
        assert!(panels.lock().drawn_pending.is_empty());
    }

    /// The regroup of 2026-11-24 moved controls, it did not rename them:
    /// every table, section, field and button id the two panels had before
    /// (`panel_ids.txt`) is still there, so the host's open/closed state,
    /// the value updates and the `--serve` scripts keep working. The one id
    /// that left on purpose is listed.
    #[test]
    fn the_panels_keep_every_control_id() {
        const LEFT: [&str; 4] = [
            // Civil Properties' Import Polylines: the ribbon has it (Road Design › Assemblies).
            "button import_polylines",
            // Rows with a drawn tick in their place (2026-11-26, 2026-11-29).
            "table surfaces",
            "table alignments",
            "table corridors",
        ];
        fn walk(c: &DialogControl, out: &mut Vec<String>) {
            match c {
                DialogControl::Button { id, .. } => out.push(format!("button {id}")),
                DialogControl::Table { id, .. } => out.push(format!("table {id}")),
                DialogControl::Text { id, .. } => out.push(format!("text {id}")),
                DialogControl::Row { controls, .. } => controls.iter().for_each(|c| walk(c, out)),
                DialogControl::Fields { id, controls, .. } => {
                    out.push(format!("section {id}"));
                    controls.iter().for_each(|c| walk(c, out))
                }
                _ => {}
            }
        }
        let mut now = Vec::new();
        for p in [project_panel(), properties_panel()] {
            now.push(format!("panel {}", p.id));
            p.controls.iter().for_each(|c| walk(c, &mut now));
        }
        let gone: Vec<&str> = include_str!("panel_ids.txt").lines().filter(|l| !l.is_empty() && !LEFT.contains(l) && !now.iter().any(|n| n == l)).collect();
        assert!(gone.is_empty(), "control ids that left the panels: {gone:?}");
        for l in LEFT {
            assert!(!now.iter().any(|n| n == l), "{l} is back: take it off the list");
        }
        // No id is used twice within a panel kind (a button id may repeat
        // across the two panels: `refresh`).
        let mut seen = std::collections::BTreeSet::new();
        for p in [project_panel()] {
            let mut ids = Vec::new();
            p.controls.iter().for_each(|c| walk(c, &mut ids));
            for id in ids {
                assert!(seen.insert(id.clone()), "{id} is in the Project Browser twice");
            }
        }
    }
}
