// SPDX-License-Identifier: GPL-3.0-only
//! The Civil-OCS ribbon: the five fixed tabs ([`TABS`]) and the tabs that
//! show only while an object of their kind is selected ([`CONTEXT_TABS`]).
//! The plugin shows the first fixed tab (Civil-OCS, titled by its manifest
//! name) as its `ribbon` and every other one through `ribbon_tabs` (host
//! API v31).

use ocs_plugin_api::ribbon::{IconKind, ModuleEvent, RibbonGroup, RibbonItem, ToolDef};

/// One Civil-OCS ribbon tab: its title, the plugin that shows it and the
/// groups on it, by title.
pub struct Tab {
    pub title: &'static str,
    pub groups: &'static [&'static str],
}

/// The tabs, left to right: the first is the plugin's `ribbon`, the others its `ribbon_tabs` (host API v31).
///
/// The first tab is split in two (user, 2026-11-30): **Civil-OCS** keeps
/// what is about the whole project, and **Survey & Ground**, right after
/// it, holds the ground data.
pub const TABS: &[Tab] = &[
    Tab { title: "Civil-OCS", groups: &["Project", "Civil Objects", "Update"] },
    Tab { title: "Survey & Ground", groups: &["Imagery", "Survey", "Points", "Surfaces", "Update"] },
    Tab {
        title: "Road Design",
        groups: &["Alignments", "Profiles", "Superelevation", "Assemblies", "Corridors", "Cross Sections", "Update"],
    },
    Tab {
        title: "Site & Utilities",
        groups: &["Grading", "Parcels", "Pipe Networks", "Water Networks", "Channels & Drainage", "Update"],
    },
    Tab {
        title: "Quantities & Sheets",
        groups: &["Quantity Takeoff", "Estimate", "Sheets", "Reports", "Hand Over", "Update"],
    },
];

/// The groups of tab `i` of [`TABS`], left to right.
pub fn tab_groups(i: usize) -> Vec<RibbonGroup> {
    match i {
        0 => civil_ocs(),
        1 => survey_ground(),
        2 => road_design(),
        3 => site_utilities(),
        _ => quantities_sheets(),
    }
}

// ── Ribbon ────────────────────────────────────────────────────────────────
//
// The layout is the 2026-11-24 UX pass (`~/.cache/ux-review/AGREED.md`,
// sections 1 to 3; it replaces the 2026-11-13 "four identical slots" rule).
// Its rules, pinned by the tests below and in civil_plugin:
//
// 1. The ribbon label is the name of the thing, everywhere.
// 2. A large button always does the same thing. The host makes a dropdown's
//    face run the item used last, so each object's main door (its editor,
//    its one create command) is a plain large button, and a large dropdown
//    is used only where every item is the same kind of act; its fixed label
//    names the act and the noun ("New Alignment").
// 3. No face may destroy on one click: Rename, Restore and Delete of a whole
//    named object sit only in a menu named Manage, and no large dropdown
//    holds a Delete, Remove or Rebuild item.
// 4. The road is on one tab, in the order it is built.
// 5. The same small menus everywhere, in this order: Modify, Display,
//    Analyze (it holds a check or an inquiry) or Reports (lists and reports
//    only), Manage. A group may add one of its own (Groups & Keys, Regions,
//    Flows, Calculate).
// 6. No one-item dropdown: one item is a button.
// 7. An Update group closes every tab.
//
// A dropdown entry runs its command with no arguments, and only a top-level
// button can open the host's file picker, so the imports that sit in a
// dropdown open a dialog with a FilePicker when run bare (see ImportDialog
// in commands/common.rs, or the command's own dialog).

macro_rules! svg {
    ($file:literal) => {
        IconKind::Svg(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../civil_plugin/assets/", $file)))
    };
}

fn def(id: &'static str, label: &'static str, icon: IconKind) -> ToolDef {
    ToolDef { id, label, icon, event: ModuleEvent::Command(id.to_string()) }
}

/// Full-height button.
fn large(id: &'static str, label: &'static str, icon: IconKind) -> RibbonItem {
    RibbonItem::LargeTool(def(id, label, icon))
}

/// Full-height button that runs a command line; `id` is the button's own
/// (a second button for a command, or one with arguments).
fn large_line(id: &'static str, label: &'static str, icon: IconKind, line: &str) -> RibbonItem {
    RibbonItem::LargeTool(ToolDef { id, label, icon, event: ModuleEvent::Command(line.to_string()) })
}

/// One-row button with its label; three stack in a column.
fn small(id: &'static str, label: &'static str, icon: IconKind) -> RibbonItem {
    RibbonItem::LabeledTool(def(id, label, icon))
}

/// One-row button that runs a command line with its arguments
/// (`RD_RESTORE LAST`); `id` is the button's own.
fn small_line(id: &'static str, label: &'static str, icon: IconKind, line: &str) -> RibbonItem {
    RibbonItem::LabeledTool(ToolDef { id, label, icon, event: ModuleEvent::Command(line.to_string()) })
}

/// A button that opens the host's file picker and runs `<command> <path>`.
fn file_tool(id: &'static str, label: &'static str, icon: IconKind, title: &str, filter: &str, ext: &[&str], big: bool) -> RibbonItem {
    let t = ToolDef {
        id,
        label,
        icon,
        event: ModuleEvent::PluginFileDialog {
            // The host runs "<command> <path>". Import LandXML goes through
            // its picker (`PICK`); the bare typed form imports everything.
            command: if id == "RD_LANDXMLIMPORT" { format!("{id} PICK") } else { id.into() },
            title: title.into(),
            filter_name: filter.into(),
            extensions: ext.iter().map(|e| e.to_string()).collect(),
        },
    };
    if big { RibbonItem::LargeTool(t) } else { RibbonItem::LabeledTool(t) }
}

type Items = Vec<(&'static str, &'static str, IconKind)>;

/// A dropdown with nothing in it yet holds one "Nothing here yet" item (the
/// host needs a default); none is on the ribbon today.
fn or_nothing(id: &'static str, items: Items) -> Items {
    if items.is_empty() { vec![(id, "Nothing here yet", svg!("civil/nothing.svg"))] } else { items }
}

/// Full-height dropdown with a fixed label. The face runs the item used
/// last (the first until then), so every item is the same kind of act.
/// A `\n` in the label is where the host breaks it (a large dropdown's
/// label is otherwise one unwrapped line, and the button as wide as it);
/// [`Place::menu`] and every name read it with a space.
fn large_menu(id: &'static str, label: &'static str, items: Items) -> RibbonItem {
    let items = or_nothing(id, items);
    let (default, _, icon) = items[0];
    RibbonItem::LargeDropdown { id, label, icon, items, default }
}

/// One-row dropdown with a fixed label; three stack in a column.
fn small_menu(id: &'static str, label: &'static str, items: Items) -> RibbonItem {
    let items = or_nothing(id, items);
    let (default, _, icon) = items[0];
    RibbonItem::LabeledDropdown { id, label, icon, items, default }
}

/// The Update group that closes tab `tab`: Rebuild Out of Date, the two
/// panels and the rebuild options. The same on every tab; a button id and a
/// dropdown id may be on the ribbon once (the host keys a dropdown's
/// last-used item by its id), so each tab has its own and runs the same
/// command lines.
fn update_group(tab: usize) -> RibbonGroup {
    const IDS: [[&str; 4]; 5] = [
        ["RD_REBUILD", "RD_PANELCIVIL", "RD_PANELPROPS", "RD_DD_REBUILDOPT"],
        ["RD_REBUILD_GROUND", "RD_PANELCIVIL_GROUND", "RD_PANELPROPS_GROUND", "RD_DD_REBUILDOPT_GROUND"],
        ["RD_REBUILD_DESIGN", "RD_PANELCIVIL_DESIGN", "RD_PANELPROPS_DESIGN", "RD_DD_REBUILDOPT_DESIGN"],
        ["RD_REBUILD_SITE", "RD_PANELCIVIL_SITE", "RD_PANELPROPS_SITE", "RD_DD_REBUILDOPT_SITE"],
        ["RD_REBUILD_OUTPUT", "RD_PANELCIVIL_OUTPUT", "RD_PANELPROPS_OUTPUT", "RD_DD_REBUILDOPT_OUTPUT"],
    ];
    let [rebuild, browser, properties, options] = IDS[tab];
    RibbonGroup {
        title: "Update",
        tools: vec![
            large_line(rebuild, "Rebuild Out of Date", svg!("civil/rebuild-all.svg"), "RD_REBUILD"),
            small_line(browser, "Project Browser", svg!("civil/panels.svg"), "RD_PANELCIVIL"),
            small_line(properties, "Civil Properties", svg!("civil/panel-properties.svg"), "RD_PANELPROPS"),
            small_menu(options, "Rebuild Options", vec![
                // Bare and `TOGGLE` are the same switch (commands/rebuild.rs).
                ("RD_AUTOREBUILD", "Pause / Resume Auto Rebuild", svg!("civil/corr-autorebuild.svg")),
                // Only the out of date (`RD_SURFREBUILD`, typed, rebuilds every surface).
                ("RD_REBUILD SURFACES", "Rebuild Surfaces", svg!("civil/surf-rebuild.svg")),
                ("RD_REBUILD CORRIDORS", "Rebuild Corridors", svg!("civil/corr-rebuild.svg")),
                ("RD_INTERSECTION REBUILD", "Rebuild Intersections", svg!("civil/corr-intersection-rebuild.svg")),
            ]),
        ],
    }
}

/// Tab 1, Civil-OCS: the project and what acts on any Civil object.
fn civil_ocs() -> Vec<RibbonGroup> {
    vec![
        RibbonGroup {
            title: "Project",
            tools: vec![
                large("RD_PROJECT", "Project", svg!("civil/project.svg")),
                file_tool("RD_LANDXMLIMPORT", "Import LandXML", svg!("civil/landxml-import.svg"), "Import LandXML", "LandXML", &["xml", "landxml"], true),
                small("RD_LANDXMLEXPORT", "Export LandXML", svg!("civil/landxml-export.svg")),
                small("RD_COORDSYS", "Coordinate System", svg!("civil/coordsys.svg")),
                small("RD_DATAREF", "Data Reference", svg!("civil/dataref.svg")),
                // The one label size control: the dialog, then a step either
                // way; then OCS's grip size and colours (user, 2026-11-26).
                small_menu("RD_DD_LABELSIZE", "Label Size", vec![
                    ("RD_LABELSIZE", "Label Size…", svg!("civil/label-size.svg")),
                    ("RD_LABELSIZE +", "Labels Bigger", svg!("civil/label-bigger.svg")),
                    ("RD_LABELSIZE -", "Labels Smaller", svg!("civil/label-smaller.svg")),
                    ("RD_GRIPSTYLE", "Grip Style…", svg!("civil/grip-style.svg")),
                ]),
                // Undo for the project folder: the newest version-history
                // save taken back (bare `RD_RESTORE`, typed, lists them).
                small_line("RD_RESTORE_LAST", "Take Back Last Save", svg!("civil/project-restore.svg"), "RD_RESTORE LAST"),
            ],
        },
        // Civil objects as a whole: whatever is selected in its own editor,
        // the Move, Erase and Offset that act on the project, and the two
        // selection helpers (the ribbon has no pressed state; the command
        // line says on or off).
        RibbonGroup {
            title: "Civil Objects",
            tools: vec![
                large("RD_EDIT", "Edit Object", svg!("civil/object-edit.svg")),
                small("RD_MOVE", "Move Object", svg!("civil/object-move.svg")),
                small("RD_ERASE", "Erase Object", svg!("civil/object-erase.svg")),
                small("RD_OFFSET", "Offset Object", svg!("civil/object-offset.svg")),
                // Two long names in one short menu, so the group stays narrow.
                small_menu("RD_DD_OBJSELECT", "Selection", vec![
                    ("RD_SELECTOBJECT", "Whole-Object Selection On/Off", svg!("civil/object-select.svg")),
                    ("RD_SELECTCIVIL", "Grow to Whole Object", svg!("civil/object-grow.svg")),
                ]),
            ],
        },
        update_group(0),
    ]
}

/// Tab 2, Survey & Ground: the ground data.
fn survey_ground() -> Vec<RibbonGroup> {
    vec![
        // The picture, then its position correction (user, 2026-11-25); a
        // group of its own since the 2026-11-30 tab split.
        RibbonGroup {
            title: "Imagery",
            tools: vec![
                large("RD_IMAGERY", "Aerial Imagery…", svg!("civil/imagery.svg")),
                large("RD_IMAGERYADJUST", "Adjust Picture Position…", svg!("civil/imagery-adjust.svg")),
            ],
        },
        // Survey traverses (Civil 3D Survey).
        RibbonGroup {
            title: "Survey",
            tools: vec![
                large_menu("RD_DD_SURVNEW", "New\nTraverse", vec![
                    ("RD_TRAVERSE", "Create Traverse", svg!("civil/survey-traverse.svg")),
                    ("RD_TRAVPOINTS", "Traverse Points", svg!("civil/survey-points.svg")),
                ]),
                small_menu("RD_DD_SURVMODIFY", "Modify", vec![
                    ("RD_TRAVADJUST", "Adjust Traverse", svg!("civil/survey-adjust.svg")),
                    ("RD_TRAVDELETE", "Delete Traverse", svg!("civil/survey-delete.svg")),
                ]),
                small("RD_TRAVDRAW", "Draw Traverse", svg!("civil/survey-draw.svg")),
                small_menu("RD_DD_SURVREPORTS", "Reports", vec![
                    ("RD_TRAVREPORT", "Traverse Reports", svg!("civil/survey-report.svg")),
                    ("RD_TRAVLIST", "List Traverses", svg!("civil/survey-list.svg")),
                ]),
            ],
        },
        RibbonGroup {
            title: "Points",
            tools: vec![
                large("RD_POINTIMPORT", "Import Points", svg!("civil/point-import.svg")),
                large_menu("RD_DD_POINTNEW", "New\nPoints", vec![
                    ("RD_POINTADD", "Pick on Screen", svg!("civil/point-pick.svg")),
                    ("RD_POINTALIGN", "Along Alignment", svg!("civil/point-along-alignment.svg")),
                    ("RD_POINTSURF", "From Surface", svg!("civil/point-from-surface.svg")),
                    ("RD_POINTCORRIDOR", "From Corridor", svg!("civil/point-from-corridor.svg")),
                    ("RD_POINTINTERP", "Interpolate", svg!("civil/point-interpolate.svg")),
                    ("RD_POINTSLOPE", "By Slope", svg!("civil/point-slope.svg")),
                    ("RD_POINTINT", "At Intersections", svg!("civil/point-intersections.svg")),
                ]),
                small_menu("RD_DD_POINTMODIFY", "Modify", vec![
                    ("RD_POINTEDIT", "Edit Points", svg!("civil/point-edit.svg")),
                    ("RD_POINTMOVE", "Move / Rotate / Scale", svg!("civil/point-move.svg")),
                    ("RD_POINTRENUMBER", "Renumber Points", svg!("civil/point-renumber.svg")),
                    ("RD_POINTLOCK", "Lock Points", svg!("civil/point-lock.svg")),
                    ("RD_POINTNEXT", "Next Point Number", svg!("civil/point-next.svg")),
                    ("RD_POINTDEL", "Delete Points", svg!("civil/point-delete.svg")),
                ]),
                // Data, not display: what the points are grouped and keyed by.
                small_menu("RD_DD_POINTGROUPS", "Groups & Keys", vec![
                    ("RD_POINTGROUP", "Point Groups", svg!("civil/point-groups.svg")),
                    ("RD_DESCKEY", "Description Keys", svg!("civil/point-desckey.svg")),
                    ("RD_FIGURES", "Survey Figures", svg!("civil/point-figures.svg")),
                ]),
                small_menu("RD_DD_POINTDISPLAY", "Display", vec![
                    ("RD_POINTDRAW", "Draw Points", svg!("civil/point-draw.svg")),
                    ("RD_POINTSTYLE", "Point Styles", svg!("civil/point-style.svg")),
                    ("RD_POINTTABLE", "Point Table", svg!("civil/point-table.svg")),
                ]),
                small_menu("RD_DD_POINTREPORTS", "Reports", vec![
                    ("RD_POINTLIST", "List Points", svg!("civil/point-list.svg")),
                    ("RD_POINTEXPORT", "Export Points", svg!("civil/point-export.svg")),
                ]),
            ],
        },
        RibbonGroup {
            title: "Surfaces",
            tools: vec![
                large_menu("RD_DD_SURFNEW", "New\nSurface", vec![
                    ("RD_SURFCREATE", "Create Surface", svg!("civil/surf-create.svg")),
                    ("RD_SURFDEM", "From DEM File", svg!("civil/surf-dem.svg")),
                    ("RD_SURFGRID", "Grid Surface", svg!("civil/surf-grid.svg")),
                    ("RD_TERRAIN", "Online Terrain", svg!("civil/terrain.svg")),
                    ("RD_LASIMPORT", "Point Cloud (LAS)", svg!("civil/surf-las.svg")),
                ]),
                large_menu("RD_DD_SURFDATA", "Add\nData", vec![
                    ("RD_SURFBREAK", "Breaklines", svg!("civil/surf-breaklines.svg")),
                    ("RD_SURFBOUNDARY", "Boundaries", svg!("civil/surf-boundaries.svg")),
                    ("RD_SURFCONTOUR", "Contours", svg!("civil/surf-contours.svg")),
                    ("RD_SURFADDOBJ", "Drawing Objects", svg!("civil/surf-drawing-objects.svg")),
                    ("RD_SURFADDGROUP", "Point Groups", svg!("civil/surf-point-groups.svg")),
                ]),
                small_menu("RD_DD_SURFMODIFY", "Modify", vec![
                    ("RD_SURFADDPT", "Add Point", svg!("civil/surf-add-point.svg")),
                    ("RD_SURFDELPT", "Delete Point", svg!("civil/surf-delete-point.svg")),
                    ("RD_SURFPTELEV", "Set Point Elevation", svg!("civil/surf-point-elevation.svg")),
                    ("RD_SURFDELPOLY", "Delete Points in Polygon", svg!("civil/surf-delete-points-polygon.svg")),
                    ("RD_SURFSWAP", "Swap Edge", svg!("civil/surf-swap-edge.svg")),
                    ("RD_SURFADDLINE", "Add Line", svg!("civil/surf-add-line.svg")),
                    ("RD_SURFDELLINE", "Delete Line", svg!("civil/surf-delete-line.svg")),
                    ("RD_SURFSMOOTH", "Smooth Surface", svg!("civil/surf-smooth.svg")),
                    ("RD_SURFRAISE", "Raise / Lower Surface", svg!("civil/surf-raise.svg")),
                    ("RD_SURFPASTE", "Paste Surface", svg!("civil/surf-paste.svg")),
                    ("RD_SURFSIMPLIFY", "Simplify Surface", svg!("civil/surf-simplify.svg")),
                    ("RD_SURFFLAT", "Minimize Flat Areas", svg!("civil/surf-minimize-flat.svg")),
                    ("RD_SURFEDITS", "List / Undo Edits", svg!("civil/surf-edits.svg")),
                ]),
                small_menu("RD_DD_SURFDISPLAY", "Display", vec![
                    ("RD_SURFDRAW", "Draw Surfaces", svg!("civil/surf-draw.svg")),
                    ("RD_SURFSTYLE", "Surface Style", svg!("civil/surf-style.svg")),
                    ("RD_SURFLABEL", "Spot / Slope Labels", svg!("civil/surf-labels.svg")),
                    ("RD_SURFLEGEND", "Analysis Legend", svg!("civil/surf-legend.svg")),
                    ("RD_SURFEXTRACT", "Extract Objects", svg!("civil/surf-extract.svg")),
                    ("RD_SURFUNDRAW", "Remove from Drawing", svg!("civil/surf-undraw.svg")),
                ]),
                small_menu("RD_DD_SURFANALYZE", "Analyze", vec![
                    ("RD_SURFELEV", "Elevation Inquiry", svg!("civil/surf-elevation.svg")),
                    ("RD_WATERDROP", "Water Drop", svg!("civil/surf-water-drop.svg")),
                    ("RD_CATCHMENT", "Catchment", svg!("civil/surf-catchment.svg")),
                    ("RD_SURFSTATS", "Statistics", svg!("civil/surf-stats.svg")),
                ]),
                small_menu("RD_DD_SURFMANAGE", "Manage", vec![
                    ("RD_SURFRENAME", "Rename Surface", svg!("civil/surf-rename.svg")),
                    ("RD_SURFRESTORE", "Restore Surface", svg!("civil/surf-restore.svg")),
                    ("RD_SURFDELETE", "Delete Surface", svg!("civil/surf-delete.svg")),
                ]),
            ],
        },
        update_group(1),
    ]
}

/// Tab 3, Road Design: the road, left to right in the order it is built.
fn road_design() -> Vec<RibbonGroup> {
    vec![
        RibbonGroup {
            title: "Alignments",
            tools: vec![
                large_menu("RD_DD_ALIGNNEW", "New\nAlignment", vec![
                    ("RD_ALIGNLAYOUT", "Draw by PIs", svg!("civil/align-layout.svg")),
                    ("RD_ALIGNDEFINE", "From Objects", svg!("civil/align-from-objects.svg")),
                    ("RD_LAYOUTALIGN", "From a Chain of Lines and Arcs", svg!("civil/align-layout-entities.svg")),
                    ("RD_ALIGNBESTFIT", "Best Fit Alignment", svg!("civil/align-best-fit.svg")),
                    ("RD_ALIGNOFFSET", "Offset Alignment", svg!("civil/align-offset.svg")),
                    ("RD_ALIGNWIDEN", "Widening", svg!("civil/align-widening.svg")),
                    ("RD_ALIGNCONNECT", "Connected Alignment", svg!("civil/align-connected.svg")),
                    ("RD_CURBRETURN", "Curb Return", svg!("civil/align-curb-return.svg")),
                    ("RD_ALIGNFROMCORR", "From Corridor", svg!("civil/align-from-corr.svg")),
                ]),
                large("RD_ALIGNWINDOW", "Edit Alignment", svg!("civil/align-window.svg")),
                small_menu("RD_DD_ALIGNMODIFY", "Modify", vec![
                    ("RD_PIINSERT", "Insert PI", svg!("civil/align-insert-pi.svg")),
                    ("RD_PIMOVE", "Move PI", svg!("civil/align-move-pi.svg")),
                    ("RD_PIDELETE", "Delete PI", svg!("civil/align-delete-pi.svg")),
                    ("RD_PICURVE", "PI Curve", svg!("civil/align-pi-curve.svg")),
                    ("RD_ALIGNADD", "Add Line / Arc", svg!("civil/align-add.svg")),
                    ("RD_ALIGNREDRAW", "Apply PI Table File", svg!("civil/align-apply-pi-table.svg")),
                    ("RD_ALIGNSTATION", "Stations & Equations", svg!("civil/align-stations.svg")),
                    ("RD_ALIGNSPEED", "Design Speeds", svg!("civil/align-speeds.svg")),
                    ("RD_ALIGNSPLIT", "Split Alignment", svg!("civil/align-split.svg")),
                    ("RD_ALIGNJOIN", "Join Alignments", svg!("civil/align-join.svg")),
                    ("RD_ALIGNREVERSE", "Reverse Alignment", svg!("civil/align-reverse.svg")),
                    ("RD_ALIGNTYPE", "Alignment Type", svg!("civil/align-type.svg")),
                ]),
                small_menu("RD_DD_ALIGNDISPLAY", "Display", vec![
                    ("RD_ALIGNDRAW", "Draw Alignments", svg!("civil/align-draw.svg")),
                    ("RD_ALIGNLABELS", "Alignment Labels", svg!("civil/align-labels.svg")),
                    ("RD_STAOFFLABEL", "Station / Offset Label", svg!("civil/align-station-offset-label.svg")),
                    ("RD_ALIGNTABLE", "Geometry Table", svg!("civil/align-table.svg")),
                    ("RD_ALIGNUNDRAW", "Remove from Drawing", svg!("civil/align-undraw.svg")),
                ]),
                small_menu("RD_DD_ALIGNANALYZE", "Analyze", vec![
                    ("RD_ALIGNCHECK", "Design Check", svg!("civil/align-check.svg")),
                    ("RD_STAOFF", "Station / Offset Inquiry", svg!("civil/align-station-offset.svg")),
                    ("RD_ALIGNINQ", "Alignment Inquiry", svg!("civil/align-inquiry.svg")),
                    ("RD_ALIGNLIST", "List Alignments", svg!("civil/align-list.svg")),
                    ("RD_ALIGNREPORT", "Alignment Reports", svg!("civil/align-report.svg")),
                    ("RD_STAKEOUT", "Stakeout Report", svg!("civil/align-stakeout.svg")),
                ]),
                small_menu("RD_DD_ALIGNMANAGE", "Manage", vec![
                    ("RD_ALIGNRENAME", "Rename Alignment", svg!("civil/align-rename.svg")),
                    ("RD_ALIGNDELETE", "Delete Alignment", svg!("civil/align-delete.svg")),
                ]),
            ],
        },
        RibbonGroup {
            title: "Profiles",
            tools: vec![
                large_menu("RD_DD_PROFNEW", "New\nProfile", vec![
                    ("RD_PROFILESURF", "Ground Profile from Surface", svg!("civil/prof-surface.svg")),
                    ("RD_PROFILEDESIGN", "Design Profile", svg!("civil/prof-designer.svg")),
                    ("RD_PVI", "Design Profile by PVIs", svg!("civil/prof-pvis.svg")),
                    ("RD_PROFLAYOUT", "Design Profile from Typed Tangents", svg!("civil/prof-layout.svg")),
                    ("RD_PROFBESTFIT", "Best Fit Profile", svg!("civil/prof-best-fit.svg")),
                    ("RD_PROFCOPY", "Copy Profile", svg!("civil/prof-copy.svg")),
                    ("RD_PROFOFFSET", "Offset Profile", svg!("civil/prof-offset.svg")),
                    ("RD_PROFIMPORT", "From File", svg!("civil/prof-import.svg")),
                ]),
                // Views only: a creator list holds no settings (they are in Display).
                large_menu("RD_DD_PROFVIEW", "Profile\nView", vec![
                    ("RD_PROFILEVIEW", "Profile View", svg!("civil/prof-view.svg")),
                    ("RD_PROFVIEWBATCH", "Profile Views (Batch)", svg!("civil/prof-view-batch.svg")),
                    ("RD_QUICKPROFILE", "Quick Profile", svg!("civil/prof-quick.svg")),
                    ("RD_PROFILEPROJECT", "Project Objects into View", svg!("civil/prof-project-objects.svg")),
                ]),
                large("RD_PROFWINDOW", "Edit Profile", svg!("civil/prof-window.svg")),
                small_menu("RD_DD_PROFMODIFY", "Modify", vec![
                    ("RD_PVIINSERT", "Insert PVI", svg!("civil/prof-insert-pvi.svg")),
                    ("RD_PVIMOVE", "Move PVI", svg!("civil/prof-move-pvi.svg")),
                    ("RD_PVIDELETE", "Delete PVI", svg!("civil/prof-delete-pvi.svg")),
                    ("RD_PVICURVE", "Vertical Curve", svg!("civil/prof-vertical-curve.svg")),
                    ("RD_PROFEDIT", "PVI Table", svg!("civil/prof-pvi-table.svg")),
                    ("RD_PROFELEMENTS", "Element Table", svg!("civil/prof-elements.svg")),
                    ("RD_PROFRAISE", "Raise / Lower Profile", svg!("civil/prof-raise.svg")),
                    ("RD_PROFSUPERIMPOSE", "Superimpose Profile", svg!("civil/prof-superimpose.svg")),
                ]),
                small_menu("RD_DD_PROFDISPLAY", "Display", vec![
                    ("RD_PROFILEDRAW", "Redraw Profile Views", svg!("civil/prof-redraw.svg")),
                    ("RD_PROFVIEWSTYLE", "View Style", svg!("civil/prof-view-style.svg")),
                    ("RD_PROFLABELS", "Profile Labels", svg!("civil/prof-labels.svg")),
                ]),
                small_menu("RD_DD_PROFANALYZE", "Analyze", vec![
                    ("RD_PROFCHECK", "Design Check", svg!("civil/prof-check.svg")),
                    ("RD_PROFSPECCHECK", "Spec Check", svg!("civil/prof-spec-check.svg")),
                    ("RD_SIGHTDIST", "Sight Distance", svg!("civil/prof-sight-distance.svg")),
                    ("RD_PROFREPORT", "Profile Reports", svg!("civil/prof-pvi-report.svg")),
                    ("RD_PROFILELIST", "List Profiles", svg!("civil/prof-list.svg")),
                ]),
                small_menu("RD_DD_PROFMANAGE", "Manage", vec![
                    ("RD_PROFRENAME", "Rename Profile", svg!("civil/prof-rename.svg")),
                    ("RD_PROFILEDELETE", "Delete Profile", svg!("civil/prof-delete.svg")),
                ]),
            ],
        },
        // Rail cant is a railway's superelevation, so it lives here.
        RibbonGroup {
            title: "Superelevation",
            tools: vec![
                large("RD_SUPERWINDOW", "Edit Superelevation", svg!("civil/super-window.svg")),
                small_menu("RD_DD_SUPERCALC", "Calculate", vec![
                    ("RD_SUPERELEV", "Calculate Superelevation", svg!("civil/super-calc.svg")),
                    ("RD_RAILCANT", "Rail Cant", svg!("civil/super-rail-cant.svg")),
                ]),
                small("RD_SUPEREDIT", "Superelevation Table", svg!("civil/super-table.svg")),
                small("RD_SUPERVIEW", "Draw Superelevation", svg!("civil/super-view.svg")),
            ],
        },
        // The assembly is a step of its own, before the corridor.
        RibbonGroup {
            title: "Assemblies",
            tools: vec![
                large("RD_COMPOSER", "Assembly Composer", svg!("civil/corr-composer.svg")),
                small("RD_COMPOSERPLINES", "Import Polylines", svg!("civil/corr-composer-import.svg")),
                small("RD_ASSEMBLYINSERT", "Insert Assembly", svg!("civil/corr-assembly-insert.svg")),
            ],
        },
        RibbonGroup {
            title: "Corridors",
            tools: vec![
                large("RD_CORRIDOR", "Create Corridor", svg!("civil/corr-corridor.svg")),
                large("RD_CORREDIT", "Edit Corridor", svg!("civil/corr-edit.svg")),
                // Two creators; Rebuild Intersections is in Update.
                large_menu("RD_DD_CORRINTERSECT", "New\nIntersection", vec![
                    ("RD_INTERSECTION", "Create Intersection", svg!("civil/corr-intersection.svg")),
                    ("RD_CULDESAC", "Create Cul-de-sac", svg!("civil/corr-culdesac.svg")),
                ]),
                small("RD_CORRIDORSURF", "Corridor Surface", svg!("civil/corr-surface.svg")),
                small_menu("RD_DD_CORRREGIONS", "Regions", vec![
                    ("RD_CORRADDREGION", "Add Region", svg!("civil/corr-region-add.svg")),
                    ("RD_CORRSPLIT", "Split Region", svg!("civil/corr-region-split.svg")),
                    ("RD_CORREDITREGION", "Edit Region", svg!("civil/corr-region-edit.svg")),
                    ("RD_CORREDGE", "Remove Edge", svg!("civil/corr-edge-remove.svg")),
                    // The switches for the grips, so a user who finds them
                    // in the way need not know a typed word.
                    ("RD_CORRGRIPS", "Region Grips On/Off", svg!("civil/corr-region-grips.svg")),
                    ("RD_CORRGRIPS EDGE", "Edge Grips On/Off", svg!("civil/corr-edge-grips.svg")),
                ]),
                small_menu("RD_DD_CORRDISPLAY", "Display", vec![
                    ("RD_CORRSTYLE", "Corridor Styles", svg!("civil/corr-style.svg")),
                    ("RD_CORRHATCH", "Plan Hatch", svg!("civil/corr-hatch.svg")),
                    ("RD_CORRHATCHLEGEND", "Plan Hatch Legend", svg!("civil/corr-hatch-legend.svg")),
                    ("RD_DITCHMARKS", "Ditch Marks", svg!("civil/corr-ditch-marks.svg")),
                    ("RD_CORRUNDRAW", "Remove from Drawing", svg!("civil/corr-undraw.svg")),
                ]),
                small_menu("RD_DD_CORRMANAGE", "Manage", vec![
                    ("RD_CORRIDORRENAME", "Rename Corridor", svg!("civil/corr-rename.svg")),
                    ("RD_CORRRESTORE", "Restore Corridor", svg!("civil/corr-restore.svg")),
                    ("RD_CORRDELETE", "Delete Corridor", svg!("civil/corr-delete.svg")),
                ]),
            ],
        },
        // After the corridor that they cut.
        RibbonGroup {
            title: "Cross Sections",
            tools: vec![
                large("RD_SECTIONWINDOW", "Section Viewer", svg!("civil/sect-window.svg")),
                large("RD_SAMPLELINES", "Sample Lines", svg!("civil/sect-sample-lines.svg")),
                large_menu("RD_DD_SECTIONVIEWS", "Section\nViews", vec![
                    ("RD_SECTIONVIEWS", "Section Views", svg!("civil/sect-views.svg")),
                    ("RD_SECTIONPROJECT", "Project Objects into Views", svg!("civil/sect-project-objects.svg")),
                    ("RD_POLYSECTION", "Polyline Section", svg!("civil/sect-polyline.svg")),
                ]),
                // Pick a point in a drawn corridor: the viewer opens there.
                small_line("RD_SECTIONWINDOW_PICK", "Section Viewer at a Picked Station", svg!("civil/sect-window-pick.svg"), "RD_SECTIONWINDOW PICK"),
                small("RD_SLEDIT", "Edit Sample Line Group", svg!("civil/sect-sample-edit.svg")),
                small_line("RD_SECTIONREPORT_XS", "Section Report", svg!("civil/sect-report.svg"), "RD_SECTIONREPORT"),
            ],
        },
        update_group(2),
    ]
}

/// Tab 4, Site & Utilities: everything designed beside the road.
fn site_utilities() -> Vec<RibbonGroup> {
    vec![
        RibbonGroup {
            title: "Grading",
            tools: vec![
                large_menu("RD_DD_GRADENEW", "New\nGrading", vec![
                    ("RD_PAD", "Create Pad", svg!("civil/grade-pad.svg")),
                    ("RD_FEATLINE", "Create Feature Line", svg!("civil/grade-featline.svg")),
                    ("RD_FEATGRADE", "Grade from Feature Line", svg!("civil/grade-featgrade.svg")),
                ]),
                small_menu("RD_DD_GRADEMODIFY", "Modify", vec![
                    ("RD_PADRAISE", "Raise / Lower Pad", svg!("civil/grade-raise.svg")),
                    ("RD_PADBALANCE", "Balance Cut & Fill", svg!("civil/grade-balance.svg")),
                    ("RD_FEATEDIT", "Edit Feature Line", svg!("civil/grade-featedit.svg")),
                    ("RD_FEATDELETE", "Delete Feature Line / Grading", svg!("civil/grade-featdelete.svg")),
                ]),
                small_menu("RD_DD_GRADEREPORTS", "Reports", vec![
                    ("RD_PADVOLUME", "Pad Volumes", svg!("civil/grade-volume.svg")),
                    ("RD_FEATVOLUME", "Feature Line Grading Volumes", svg!("civil/grade-featvolume.svg")),
                    ("RD_FEATLIST", "Feature Line Elevations", svg!("civil/grade-featlist.svg")),
                ]),
            ],
        },
        // Sites and parcels (Civil 3D Parcels).
        RibbonGroup {
            title: "Parcels",
            tools: vec![
                large_menu("RD_DD_PARCELNEW", "New\nParcels", vec![
                    ("RD_PARCEL", "Create Parcels", svg!("civil/parcel-create.svg")),
                    ("RD_PARCELSUB", "Subdivide a Parcel", svg!("civil/parcel-layout.svg")),
                ]),
                small_menu("RD_DD_PARCELMODIFY", "Modify", vec![
                    ("RD_PARCELEDIT", "Edit Parcels", svg!("civil/parcel-edit.svg")),
                    ("RD_PARCELDELETE", "Delete Parcels", svg!("civil/parcel-delete.svg")),
                ]),
                small_menu("RD_DD_PARCELDISPLAY", "Display", vec![
                    ("RD_PARCELLABEL", "Parcel Labels", svg!("civil/parcel-label.svg")),
                    ("RD_PARCELTABLE", "Parcel Tables", svg!("civil/parcel-table.svg")),
                ]),
                small_menu("RD_DD_PARCELREPORTS", "Reports", vec![
                    ("RD_PARCELREPORT", "Parcel Reports", svg!("civil/parcel-report.svg")),
                    ("RD_PARCELLIST", "List Parcels", svg!("civil/parcel-list.svg")),
                ]),
            ],
        },
        // Gravity networks: storm and sanitary (H4, U1, U3, U4).
        RibbonGroup {
            title: "Pipe Networks",
            tools: vec![
                large("RD_UTILDESIGN", "Utilities Designer", svg!("civil/hydro-util-design.svg")),
                large("RD_PIPERUN", "Compute Pipe Network", svg!("civil/hydro-pipe-run.svg")),
                small("RD_PIPENET", "Pipe Network", svg!("civil/hydro-pipe-net.svg")),
                small_menu("RD_DD_PIPEMODIFY", "Modify", vec![
                    ("RD_STRUCTADD", "Add Structure", svg!("civil/hydro-struct-add.svg")),
                    ("RD_PIPEADD", "Add Pipe", svg!("civil/hydro-pipe-add.svg")),
                    ("RD_STRUCTEDIT", "Edit Structure", svg!("civil/hydro-struct-edit.svg")),
                    ("RD_PIPEEDIT", "Edit Pipe", svg!("civil/hydro-pipe-edit.svg")),
                    ("RD_PIPEDEL", "Delete Pipes", svg!("civil/hydro-pipe-delete.svg")),
                ]),
                // Rational-method runoff (H5).
                small_menu("RD_DD_PIPEFLOWS", "Flows", vec![
                    ("RD_PIPEFLOW", "Pipe Flows", svg!("civil/hydro-pipe-flow.svg")),
                    ("RD_PIPECATCH", "Catchments", svg!("civil/hydro-catchments.svg")),
                    ("RD_IDF", "IDF Curves", svg!("civil/hydro-idf.svg")),
                ]),
                small("RD_PIPEDRAW", "Draw Pipe Network", svg!("civil/hydro-pipe-draw.svg")),
                small("RD_CONFLICTS", "Conflict Check", svg!("civil/hydro-conflicts.svg")),
            ],
        },
        // Pressure networks (U2).
        RibbonGroup {
            title: "Water Networks",
            tools: vec![
                large("RD_WATERRUN", "Compute Water Network", svg!("civil/hydro-water-run.svg")),
                small("RD_WATERDEMAND", "Water Demands", svg!("civil/hydro-water-demand.svg")),
                small("RD_WATERSOURCE", "Water Sources", svg!("civil/hydro-water-source.svg")),
                small_menu("RD_DD_WATERMODIFY", "Modify", vec![
                    ("RD_WATERFIT", "Water Fittings", svg!("civil/hydro-water-fit.svg")),
                    ("RD_WATERLOWER", "Lower Water Pipe", svg!("civil/hydro-water-lower.svg")),
                ]),
            ],
        },
        // Open channels (H2), HEC-RAS-style steady profiles (H3) and the
        // road's own drainage reaches.
        RibbonGroup {
            title: "Channels & Drainage",
            tools: vec![
                large("RD_HYDROCALC", "Hydraulics Calculator", svg!("civil/hydro-calc.svg")),
                large("RD_RIVERRUN", "Compute River", svg!("civil/hydro-river-run.svg")),
                small("RD_RIVER", "River Model", svg!("civil/hydro-river.svg")),
                small("RD_DRAINAGE", "Road Drainage", svg!("civil/grade-drainage.svg")),
            ],
        },
        update_group(3),
    ]
}

/// Tab 5, Quantities & Sheets: where the job ends.
fn quantities_sheets() -> Vec<RibbonGroup> {
    vec![
        RibbonGroup {
            title: "Quantity Takeoff",
            tools: vec![
                large_line("RD_VOLUMES_QTO", "Earthwork", svg!("civil/qty-earthwork.svg"), "RD_VOLUMES"),
                large_line("RD_QUANTITIES_QTO", "Material Quantities", svg!("civil/qty-quantities.svg"), "RD_QUANTITIES"),
                small("RD_VOLUMETABLE", "Volume Table", svg!("civil/qty-volume-table.svg")),
                small("RD_MASSHAUL", "Mass Haul", svg!("civil/qty-mass-haul.svg")),
                small_menu("RD_DD_QTOSURFACES", "Surface Volumes", vec![
                    ("RD_SURFVOLUME", "Surface to Surface", svg!("civil/qty-surface-to-surface.svg")),
                    ("RD_SURFVOLGRID", "Grid Volume Surface", svg!("civil/qty-grid-surface.svg")),
                    ("RD_SURFVOLTIN", "TIN Volume Surface", svg!("civil/qty-tin-surface.svg")),
                ]),
            ],
        },
        // RME (Regina Master Estimator): quantities out to the estimate (SPEC F5).
        RibbonGroup { title: "Estimate", tools: vec![large("RD_RMEEXPORT", "Export to RME", svg!("civil/rme-export.svg"))] },
        // Civil 3D's plan production: view frames, then sheets from them.
        RibbonGroup {
            title: "Sheets",
            tools: vec![
                large("RD_VIEWFRAMES", "Create View Frames", svg!("civil/plan-view-frames.svg")),
                large("RD_SHEETS", "Create Sheets", svg!("civil/plan-sheets.svg")),
                small_line("RD_VIEWFRAMES_DELETE", "Delete View Frames", svg!("civil/plan-delete-frames.svg"), "RD_VIEWFRAMES DELETE"),
            ],
        },
        // Every report in one place, by object (Civil 3D's Toolbox), in the
        // order of the work. The older report commands keep their place in
        // their own group too, under the same label.
        RibbonGroup {
            title: "Reports",
            tools: vec![
                large("RD_REPORTS", "All Reports", svg!("civil/rpt-picker.svg")),
                large_menu("RD_DD_RPTMINE", "My\nReports", vec![
                    ("RD_REPORTCREATE", "Report Creator", svg!("civil/rpt-creator.svg")),
                    ("RD_REPORTRUN", "Run My Report", svg!("civil/rpt-run.svg")),
                ]),
                small_menu("RD_DD_RPTPROJECT", "Project", vec![
                    ("RD_RPTINVENTORY", "Inventory", svg!("civil/rpt-inventory.svg")),
                    ("RD_RPTDATAREFS", "Data References", svg!("civil/rpt-datarefs.svg")),
                    ("RD_RPTSHEETS", "Sheets", svg!("civil/rpt-sheets.svg")),
                ]),
                small_line("RD_TRAVREPORT_RPT", "Traverse Reports", svg!("civil/survey-report.svg"), "RD_TRAVREPORT"),
                small_menu("RD_DD_RPTPOINTS", "Points", vec![
                    ("RD_RPTPOINTLIST", "Point List", svg!("civil/rpt-point-list.svg")),
                    ("RD_RPTPOINTINVERSE", "Point Inverse", svg!("civil/rpt-point-inverse.svg")),
                    ("RD_RPTDESCKEYS", "Description Keys", svg!("civil/rpt-desc-keys.svg")),
                ]),
                small_menu("RD_DD_RPTSURF", "Surfaces", vec![
                    ("RD_RPTELEVBANDS", "Elevation Bands", svg!("civil/rpt-elev-bands.svg")),
                    ("RD_RPTSLOPEBANDS", "Slope Bands", svg!("civil/rpt-slope-bands.svg")),
                    ("RD_RPTSURFVOLUMES", "Volume Surfaces", svg!("civil/rpt-surf-volumes.svg")),
                    ("RD_RPTSURFPOINTS", "Surface Points", svg!("civil/rpt-surf-points.svg")),
                    ("RD_SURFSTATS", "Statistics", svg!("civil/surf-stats.svg")),
                ]),
                small_menu("RD_DD_RPTALIGN", "Alignments", vec![
                    ("RD_RPTSTAEQ", "Station Equations", svg!("civil/rpt-station-equations.svg")),
                    ("RD_RPTSPEEDS", "Design Speeds", svg!("civil/rpt-speeds.svg")),
                    ("RD_RPTSUPER", "Superelevation Stations", svg!("civil/rpt-super.svg")),
                    ("RD_RPTPOINTSTAOFF", "Points Station / Offset", svg!("civil/rpt-point-station-offset.svg")),
                    ("RD_RPTCURVES", "Curves Only", svg!("civil/rpt-curves.svg")),
                    ("RD_RPTCROSSINGS", "Alignment Crossings", svg!("civil/rpt-crossings.svg")),
                    ("RD_ALIGNREPORT", "Alignment Reports", svg!("civil/align-report.svg")),
                    ("RD_STAKEOUT", "Stakeout Report", svg!("civil/align-stakeout.svg")),
                ]),
                small_menu("RD_DD_RPTPROF", "Profiles", vec![
                    ("RD_RPTGRADEBREAKS", "Grade Breaks", svg!("civil/rpt-grade-breaks.svg")),
                    ("RD_RPTPROFDIFF", "Profile Difference", svg!("civil/rpt-profile-difference.svg")),
                    ("RD_PROFREPORT", "Profile Reports", svg!("civil/prof-pvi-report.svg")),
                    ("RD_SIGHTDIST", "Sight Distance", svg!("civil/prof-sight-distance.svg")),
                ]),
                small_menu("RD_DD_RPTCORR", "Corridors", vec![
                    ("RD_RPTSLOPESTAKE", "Slope Stake", svg!("civil/rpt-slope-stake.svg")),
                    ("RD_RPTPOINTCODES", "Point Codes", svg!("civil/rpt-point-codes.svg")),
                    ("RD_RPTREGIONS", "Regions", svg!("civil/rpt-regions.svg")),
                    ("RD_RPTSHAPEAREAS", "Link and Shape Areas", svg!("civil/rpt-shape-areas.svg")),
                    ("RD_RPTLINKS", "Corridor Links", svg!("civil/rpt-links.svg")),
                    ("RD_RPTCORRSUMMARY", "Corridor Summary", svg!("civil/rpt-corridor-summary.svg")),
                    ("RD_RPTCURBRETURNS", "Curb Returns", svg!("civil/rpt-curb-returns.svg")),
                ]),
                small_menu("RD_DD_RPTSECT", "Sections & Volumes", vec![
                    ("RD_RPTMASSHAUL", "Mass Haul Table", svg!("civil/rpt-mass-haul.svg")),
                    ("RD_RPTSECTIONVIEWS", "Section View List", svg!("civil/rpt-section-views.svg")),
                    ("RD_SECTIONREPORT", "Section Report", svg!("civil/sect-report.svg")),
                    ("RD_VOLUMES", "Earthwork", svg!("civil/qty-earthwork.svg")),
                    ("RD_QUANTITIES", "Material Quantities", svg!("civil/qty-quantities.svg")),
                    ("RD_PADVOLUME", "Pad Volumes", svg!("civil/grade-volume.svg")),
                    ("RD_FEATVOLUME", "Feature Line Grading Volumes", svg!("civil/grade-featvolume.svg")),
                    ("RD_FEATLIST", "Feature Line Elevations", svg!("civil/grade-featlist.svg")),
                ]),
                small_menu("RD_DD_RPTHYDR", "Hydraulics", vec![
                    ("RD_RPTRIVERPROFILE", "River Profile Table", svg!("civil/rpt-river-profile.svg")),
                    ("RD_RPTRIVERXS", "River Cross Sections", svg!("civil/rpt-river-sections.svg")),
                    ("RD_RPTRIVERSTRUCT", "River Structures", svg!("civil/rpt-river-structures.svg")),
                    ("RD_RPTPIPES", "Pipe Table", svg!("civil/rpt-pipes.svg")),
                    ("RD_RPTSTRUCTURES", "Structure Table", svg!("civil/rpt-structures.svg")),
                    ("RD_RPTPIPEVIOLATIONS", "Pipe Violations", svg!("civil/rpt-pipe-violations.svg")),
                    ("RD_RPTSTORMSEWER", "Storm Sewer Design", svg!("civil/rpt-storm-sewer.svg")),
                    ("RD_RPTSANITARY", "Sanitary Sewer Design", svg!("civil/rpt-sanitary.svg")),
                    ("RD_RPTPIPEQTY", "Pipe Quantities", svg!("civil/rpt-pipe-quantities.svg")),
                    // The interference check (U3).
                    ("RD_RPTCONFLICTS", "Utility Conflicts", svg!("civil/rpt-conflicts.svg")),
                    ("RD_RPTUTILCROSS", "Utility Crossings", svg!("civil/rpt-utility-crossings.svg")),
                ]),
                small_line("RD_PARCELREPORT_RPT", "Parcel Reports", svg!("civil/parcel-report.svg"), "RD_PARCELREPORT"),
            ],
        },
        // The job ends on this tab: a second button for Export LandXML.
        RibbonGroup {
            title: "Hand Over",
            tools: vec![large_line("RD_LANDXMLEXPORT_HANDOVER", "Export LandXML", svg!("civil/landxml-export.svg"), "RD_LANDXMLEXPORT")],
        },
        update_group(4),
    ]
}

/// Every group of every Civil-OCS tab, in tab order.
pub fn ribbon_groups() -> Vec<RibbonGroup> {
    (0..TABS.len()).flat_map(tab_groups).collect()
}

/// Every command line the ribbon can run, with its arguments, sorted and
/// without repeats: plain buttons, file-picker buttons (the line the host
/// completes with the path) and dropdown entries.
pub fn command_lines() -> Vec<String> {
    fn of(t: &ToolDef, out: &mut Vec<String>) {
        match &t.event {
            ModuleEvent::Command(c) => out.push(c.clone()),
            ModuleEvent::PluginFileDialog { command, .. } => out.push(command.clone()),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for g in ribbon_groups() {
        for item in &g.tools {
            match item {
                RibbonItem::Tool(t) | RibbonItem::LabeledTool(t) | RibbonItem::LargeTool(t) => of(t, &mut out),
                RibbonItem::Dropdown { items, .. } | RibbonItem::LabeledDropdown { items, .. } | RibbonItem::LargeDropdown { items, .. } => {
                    out.extend(items.iter().map(|(c, _, _)| c.to_string()))
                }
                _ => {}
            }
        }
    }
    out.sort();
    out.dedup();
    out
}


/// Where a command line sits on the ribbon.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    /// Index into [`TABS`].
    pub tab: usize,
    pub group: &'static str,
    /// The dropdown's label on one line; `None` for a plain button.
    pub menu: Option<String>,
    pub label: &'static str,
    /// The command line the button runs.
    pub line: String,
}

impl Place {
    /// `<group> › <button>` or `<group> › <menu> › <item>`, as `docs/HELP.md`
    /// writes it.
    pub fn path(&self) -> String {
        match &self.menu {
            Some(menu) => format!("{} › {menu} › {}", self.group, self.label),
            None => format!("{} › {}", self.group, self.label),
        }
    }

    /// [`Place::path`] with the tab in front.
    pub fn full_path(&self) -> String {
        format!("{} › {}", TABS[self.tab].title, self.path())
    }
}

/// Every button and dropdown entry, in ribbon order.
pub fn places() -> Vec<Place> {
    let mut out = Vec::new();
    for tab in 0..TABS.len() {
        for g in tab_groups(tab) {
            for item in &g.tools {
                match item {
                    RibbonItem::Tool(t) | RibbonItem::LabeledTool(t) | RibbonItem::LargeTool(t) => {
                        let line = match &t.event {
                            ModuleEvent::Command(c) => c.clone(),
                            ModuleEvent::PluginFileDialog { command, .. } => command.clone(),
                            _ => continue,
                        };
                        out.push(Place { tab, group: g.title, menu: None, label: t.label, line });
                    }
                    RibbonItem::Dropdown { items, .. } => {
                        out.extend(items.iter().map(|(c, l, _)| Place { tab, group: g.title, menu: None, label: l, line: c.to_string() }))
                    }
                    RibbonItem::LabeledDropdown { label, items, .. } | RibbonItem::LargeDropdown { label, items, .. } => {
                        out.extend(items.iter().map(|(c, l, _)| Place { tab, group: g.title, menu: Some(label.replace('\n', " ")), label: l, line: c.to_string() }))
                    }
                    _ => {}
                }
            }
        }
    }
    out
}

/// The place of command `cmd` (its first word, `RD_…`): the first button
/// that runs it bare, else the first that runs it with arguments
/// (`RD_RESTORE LAST`). A file-picker button counts as bare.
pub fn place_of(cmd: &str) -> Option<Place> {
    let all = places();
    let verb = |p: &Place| p.line.split_whitespace().next() == Some(cmd);
    let bare = |p: &Place| p.line == cmd || (cmd == "RD_LANDXMLIMPORT" && p.line == "RD_LANDXMLIMPORT PICK");
    all.iter().find(|p| bare(p)).or_else(|| all.iter().find(|p| verb(p))).cloned()
}

/// The place of the button that runs exactly `line` (`RD_SECTIONWINDOW
/// PICK`); a bare command goes through [`place_of`].
pub fn place_of_line(line: &str) -> Option<Place> {
    if line.contains(' ') { places().into_iter().find(|p| p.line == line) } else { place_of(line) }
}

/// How a step of [`WORKFLOW`] stands in the road job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    /// The road cannot go on without it: a `Next:` line names it.
    Main,
    /// A refinement the road works without (design speed and checks,
    /// superelevation, an assembly of one's own): `docs/HELP.md` marks it
    /// *optional*, and the `Next:` line of the step before goes past it.
    Optional,
    /// Nothing is made, the result is looked at (the Section Viewer): the
    /// step before names it and the step after it, in one line.
    Look,
}

/// One row of `docs/HELP.md` → *Typical workflow*.
#[derive(Debug)]
pub struct WorkflowStep {
    /// HELP's Step column (without the optional mark).
    pub name: &'static str,
    pub kind: StepKind,
    /// The command lines of the buttons a `Next:` line names for this step.
    pub doors: &'static [&'static str],
    /// The doors are pressed one after the other (`A, then B`: A's own
    /// `Next:` is B), not one or the other (`A, or B`).
    pub in_turn: bool,
    /// Other buttons that do this step. HELP's row names them too and each
    /// ends with the same `Next:`, but no `Next:` line names them.
    pub also: &'static [&'static str],
}

const fn step(name: &'static str, kind: StepKind, doors: &'static [&'static str], in_turn: bool, also: &'static [&'static str]) -> WorkflowStep {
    WorkflowStep { name, kind, doors, in_turn, also }
}

/// The road job from the project to the sheets: the one table behind every
/// `Next:` line and behind `docs/HELP.md` → *Typical workflow*, which a
/// test in `civil_plugin` holds against it row by row.
pub const WORKFLOW: [WorkflowStep; 15] = [
    step("Start or open a project", StepKind::Main, &["RD_PROJECT"], false, &[]),
    step("Bring in the survey", StepKind::Main, &["RD_POINTIMPORT", "RD_LANDXMLIMPORT"], false, &[]),
    step("Existing ground", StepKind::Main, &["RD_SURFCREATE"], false, &[]),
    step("Alignment", StepKind::Main, &["RD_ALIGNLAYOUT"], false, &["RD_ALIGNDEFINE"]),
    step("Design speed and checks", StepKind::Optional, &["RD_ALIGNSPEED", "RD_ALIGNCHECK"], true, &[]),
    step("Ground profile and its view", StepKind::Main, &["RD_PROFILESURF", "RD_PROFILEVIEW"], true, &[]),
    step("Design profile", StepKind::Main, &["RD_PROFWINDOW"], false, &["RD_PVI"]),
    step("Superelevation", StepKind::Optional, &["RD_SUPERELEV", "RD_SUPERWINDOW"], true, &[]),
    step("Assembly", StepKind::Optional, &["RD_COMPOSER"], false, &[]),
    step("Corridor", StepKind::Main, &["RD_CORRIDOR"], false, &[]),
    step("Look at the sections", StepKind::Look, &["RD_SECTIONWINDOW PICK"], false, &["RD_SECTIONWINDOW"]),
    step("Corridor surface", StepKind::Main, &["RD_CORRIDORSURF"], false, &[]),
    step("Sample lines and section views", StepKind::Main, &["RD_SAMPLELINES", "RD_SECTIONVIEWS"], true, &[]),
    step("Quantities", StepKind::Main, &["RD_VOLUMES"], false, &["RD_QUANTITIES", "RD_VOLUMETABLE", "RD_MASSHAUL"]),
    step("Sheets and reports", StepKind::Main, &["RD_VIEWFRAMES", "RD_SHEETS"], true, &[]),
];

/// What the last step's `Next:` names: handing the design on.
pub const WORKFLOW_END: &str = "RD_LANDXMLEXPORT";

/// The workflow commands that open an editor window. The command only
/// starts the window, so it prints no `Next:`: the window says it after a
/// Save where it makes something (Edit Profile, the Assembly Composer).
pub const WORKFLOW_WINDOWS: [&str; 4] = ["RD_PROFWINDOW", "RD_SUPERWINDOW", "RD_COMPOSER", "RD_SECTIONWINDOW"];

impl WorkflowStep {
    /// The step as a `Next:` line names it: its doors' ribbon paths, joined
    /// by `, then ` or `, or `.
    pub fn named(&self) -> String {
        let paths: Vec<String> = self.doors.iter().map(|l| place_of_line(l).map_or_else(|| l.to_string(), |p| p.full_path())).collect();
        paths.join(if self.in_turn { ", then " } else { ", or " })
    }

    /// Every command of the step (its first words), doors first.
    pub fn commands(&self) -> Vec<&'static str> {
        self.doors.iter().chain(self.also).filter_map(|l| l.split_whitespace().next()).collect()
    }
}

/// What follows command `cmd` (`RD_…`) in the road job, as the text of its
/// `Next:` line; `None` for a command that is no step of [`WORKFLOW`].
///
/// Inside a step done in turn it is the step's next button. After a step
/// it is the next [`StepKind::Main`] step, with any [`StepKind::Look`] step
/// on the way named before it (`<look>; <main>`); optional steps are passed
/// over. After the last step it is [`WORKFLOW_END`].
pub fn next_after(cmd: &str) -> Option<String> {
    let verb = |l: &str| l.split_whitespace().next() == Some(cmd);
    let path = |l: &str| place_of_line(l).map_or_else(|| l.to_string(), |p| p.full_path());
    let at = WORKFLOW.iter().position(|s| s.doors.iter().chain(s.also).any(|l| verb(l)))?;
    let step = &WORKFLOW[at];
    if step.in_turn {
        if let Some(i) = step.doors.iter().position(|l| verb(l)).filter(|i| i + 1 < step.doors.len()) {
            return Some(path(step.doors[i + 1]));
        }
    }
    let mut said = Vec::new();
    for s in &WORKFLOW[at + 1..] {
        match s.kind {
            StepKind::Optional => {}
            StepKind::Look => said.push(s.named()),
            StepKind::Main => {
                said.push(s.named());
                return Some(said.join("; "));
            }
        }
    }
    said.push(path(WORKFLOW_END));
    Some(said.join("; "))
}

// ── Contextual tabs ───────────────────────────────────────────────────────
//
// "The object's verbs where the object is" (workflow polish pass, batch 5;
// user, 2026-11-30: "very Civil 3D like"). While an object of a tab's kind
// is selected the host shows the tab, after the fixed ones, and takes it
// away when the selection no longer holds one. The host decides from the
// entity's `CIVIL` XDATA alone (`ContextualTab { xdata_app, value_prefix }`:
// a string of the record starts with the prefix), so a tab's rule is the
// tag's kind word.
//
// A tab holds only buttons the fixed tabs have, under the same label and
// icon, read from them by command line: nothing is named twice. Each is in
// the order of the work: the object's own window and what changes, checks
// and shows it, then **Open** (the other windows on its road, in the order
// of the editor windows' Open menu; plain buttons, since a dropdown item's
// id is its command and the fixed tabs' window buttons have those ids),
// **Next** (the step of the road job that follows) and **Manage** (Rename
// and Delete; Restore brings back a deleted object, never the selected
// one, so it stays on the fixed tab).
//
// Only commands that go on with the selected object are on a tab
// (`civil_plugin`'s `commands/context_hunt.rs` presses every one): the
// project-wide ones (Profile Labels, the one label set of every view) are
// not.

/// One slot of a contextual tab, naming the fixed ribbon's button by the
/// command line it runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ContextItem {
    /// Full-height button.
    Large(&'static str),
    /// One-row button.
    Small(&'static str),
    /// One-row dropdown: its label and its items.
    Menu(&'static str, &'static [&'static str]),
}

/// A group of a contextual tab.
#[derive(Debug)]
pub struct ContextGroup {
    pub title: &'static str,
    pub items: &'static [ContextItem],
}

/// A tab shown while an object of one kind is selected.
#[derive(Debug)]
pub struct ContextTab {
    /// The tab's title: the object, as the ribbon's groups name it.
    pub title: &'static str,
    /// The tab's module id, unique in the plugin.
    pub id: &'static str,
    /// The kind word of the object's `CIVIL` tag (`ALIGN`, `CORR`…): the
    /// host shows the tab while a selected entity's record holds a string
    /// that starts with it.
    pub kind: &'static str,
    pub groups: &'static [ContextGroup],
}

use ContextItem::{Large, Menu, Small};

/// The editor windows in the order of their own **Open** menu
/// (`civil_editor::open_window::Sibling::ALL`): a tab's Open group lists
/// them in this order, without the tab's own large buttons.
pub const OPEN_ORDER: [&str; 6] = ["RD_ALIGNWINDOW", "RD_PROFWINDOW", "RD_SUPERWINDOW", "RD_CORREDIT", "RD_SECTIONWINDOW", "RD_DRAINAGE"];

/// The contextual tabs, in the order of the work. A profile view answers
/// to two tags (its grid is `PVIEW`, a profile line in it `PROFILE`) and
/// the host's rule is one prefix, so it is two tabs: **Profile View** for
/// the grid, **Profile** for a line.
pub const CONTEXT_TABS: &[ContextTab] = &[
    ContextTab {
        title: "Surface",
        id: "civil_ctx_surface",
        kind: "SURF",
        groups: &[
            ContextGroup {
                title: "Surface",
                items: &[
                    Large("RD_SURFSTYLE"),
                    Menu("Add Data", &["RD_SURFBREAK", "RD_SURFBOUNDARY", "RD_SURFCONTOUR", "RD_SURFADDOBJ", "RD_SURFADDGROUP"]),
                    Menu("Modify", &["RD_SURFSMOOTH", "RD_SURFRAISE", "RD_SURFPASTE", "RD_SURFSIMPLIFY", "RD_SURFFLAT", "RD_SURFEDITS"]),
                    Menu("Display", &["RD_SURFLABEL", "RD_SURFLEGEND", "RD_SURFEXTRACT"]),
                    Small("RD_SURFSTATS"),
                    Small("RD_REBUILD SURFACES"),
                ],
            },
            ContextGroup { title: "Next", items: &[Small("RD_PROFILESURF")] },
            ContextGroup { title: "Manage Surface", items: &[Menu("Manage", &["RD_SURFRENAME", "RD_SURFDELETE"])] },
        ],
    },
    ContextTab {
        title: "Alignment",
        id: "civil_ctx_alignment",
        kind: "ALIGN",
        groups: &[
            ContextGroup {
                title: "Alignment",
                items: &[
                    Large("RD_ALIGNWINDOW"),
                    Menu("PIs", &["RD_PIINSERT", "RD_PIMOVE", "RD_PIDELETE", "RD_PICURVE"]),
                    Small("RD_ALIGNSPEED"),
                    Small("RD_ALIGNCHECK"),
                    Small("RD_ALIGNLABELS"),
                ],
            },
            ContextGroup { title: "Open", items: &[Small("RD_PROFWINDOW"), Small("RD_SUPERWINDOW"), Small("RD_CORREDIT"), Small("RD_SECTIONWINDOW"), Small("RD_DRAINAGE")] },
            ContextGroup { title: "Next", items: &[Small("RD_PROFILESURF"), Small("RD_PROFILEVIEW"), Small("RD_CORRIDOR")] },
            ContextGroup { title: "Manage Alignment", items: &[Menu("Manage", &["RD_ALIGNRENAME", "RD_ALIGNDELETE"])] },
        ],
    },
    ContextTab {
        title: "Profile View",
        id: "civil_ctx_profile_view",
        kind: "PVIEW",
        groups: &[
            ContextGroup {
                title: "Profile View",
                items: &[
                    Large("RD_PROFWINDOW"),
                    Menu("PVIs", &["RD_PVIINSERT", "RD_PVIMOVE", "RD_PVIDELETE", "RD_PVICURVE"]),
                    Small("RD_PROFCHECK"),
                    Small("RD_PROFSPECCHECK"),
                    Small("RD_PROFVIEWSTYLE"),
                ],
            },
            ContextGroup { title: "Open", items: &[Small("RD_ALIGNWINDOW"), Small("RD_SUPERWINDOW"), Small("RD_CORREDIT"), Small("RD_SECTIONWINDOW"), Small("RD_DRAINAGE")] },
            ContextGroup { title: "Next", items: &[Small("RD_CORRIDOR")] },
        ],
    },
    ContextTab {
        title: "Profile",
        id: "civil_ctx_profile",
        kind: "PROFILE",
        groups: &[
            ContextGroup {
                title: "Profile",
                items: &[
                    Large("RD_PROFWINDOW"),
                    Menu("PVIs", &["RD_PVIINSERT", "RD_PVIMOVE", "RD_PVIDELETE", "RD_PVICURVE"]),
                    Small("RD_PROFCHECK"),
                    Small("RD_PROFSPECCHECK"),
                ],
            },
            ContextGroup { title: "Open", items: &[Small("RD_ALIGNWINDOW"), Small("RD_SUPERWINDOW"), Small("RD_CORREDIT"), Small("RD_SECTIONWINDOW"), Small("RD_DRAINAGE")] },
            ContextGroup { title: "Next", items: &[Small("RD_CORRIDOR")] },
            ContextGroup { title: "Manage Profile", items: &[Menu("Manage", &["RD_PROFRENAME", "RD_PROFILEDELETE"])] },
        ],
    },
    ContextTab {
        title: "Corridor",
        id: "civil_ctx_corridor",
        kind: "CORR",
        groups: &[
            ContextGroup {
                title: "Corridor",
                items: &[
                    Large("RD_CORREDIT"),
                    Large("RD_SECTIONWINDOW"),
                    Menu("Regions", &["RD_CORRADDREGION", "RD_CORRSPLIT", "RD_CORREDITREGION"]),
                    Menu("Display", &["RD_CORRHATCH", "RD_CORRHATCHLEGEND"]),
                    Small("RD_REBUILD CORRIDORS"),
                ],
            },
            ContextGroup { title: "Open", items: &[Small("RD_ALIGNWINDOW"), Small("RD_PROFWINDOW"), Small("RD_SUPERWINDOW"), Small("RD_DRAINAGE")] },
            ContextGroup { title: "Next", items: &[Small("RD_CORRIDORSURF"), Small("RD_SAMPLELINES")] },
            ContextGroup { title: "Manage Corridor", items: &[Menu("Manage", &["RD_CORRIDORRENAME", "RD_CORRDELETE"])] },
        ],
    },
];

impl ContextItem {
    /// The command lines of the slot.
    pub fn lines(&self) -> Vec<&'static str> {
        match self {
            Large(line) | Small(line) => vec![line],
            Menu(_, lines) => lines.to_vec(),
        }
    }
}

impl ContextTab {
    /// Every command line of the tab, in its order.
    pub fn lines(&self) -> Vec<&'static str> {
        self.groups.iter().flat_map(|g| g.items.iter()).flat_map(|i| i.lines()).collect()
    }
}

/// A string kept for the life of the process: a contextual button's id is
/// made from its tab and its command line, and the host API wants it
/// `&'static`. Each id is made once.
fn kept(text: String) -> &'static str {
    static KEPT: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut all = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(have) = all.iter().find(|have| **have == text) {
        return have;
    }
    let made: &'static str = Box::leak(text.into_boxed_str());
    all.push(made);
    made
}

/// `text` as part of an id: upper case, anything else an underscore.
fn id_part(text: &str) -> String {
    text.trim_start_matches("RD_").chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' }).collect()
}

/// The label and icon of the fixed ribbon's button that runs `line`.
fn fixed_button(line: &str) -> Option<(&'static str, IconKind)> {
    let place = place_of_line(line)?;
    for g in tab_groups(place.tab).iter().filter(|g| g.title == place.group) {
        for item in &g.tools {
            match item {
                RibbonItem::Tool(t) | RibbonItem::LabeledTool(t) | RibbonItem::LargeTool(t) => {
                    if t.label == place.label && matches!(&t.event, ModuleEvent::Command(c) if *c == place.line) {
                        return Some((t.label, t.icon));
                    }
                }
                RibbonItem::Dropdown { items, .. } | RibbonItem::LabeledDropdown { items, .. } | RibbonItem::LargeDropdown { items, .. } => {
                    if let Some((_, label, icon)) = items.iter().find(|(c, l, _)| *c == place.line && *l == place.label) {
                        return Some((label, *icon));
                    }
                }
                _ => {}
            }
        }
    }
    None
}

/// The groups of contextual tab `i` of [`CONTEXT_TABS`], left to right.
/// Every button has an id of its own (the host keys a button by its id,
/// and the fixed tabs hold the same command): `RD_CX_<kind>_<command>`,
/// and a dropdown `RD_DD_CX_<kind>_<label>`.
///
/// # Panics
/// When a slot names a command line the fixed ribbon has no button for
/// (a test holds every slot against it).
pub fn context_groups(i: usize) -> Vec<RibbonGroup> {
    let tab = &CONTEXT_TABS[i];
    let button = |line: &'static str| {
        let (label, icon) = fixed_button(line).unwrap_or_else(|| panic!("{}: {line} has no button on the fixed tabs", tab.title));
        ToolDef { id: kept(format!("RD_CX_{}_{}", tab.kind, id_part(line))), label, icon, event: ModuleEvent::Command(line.to_string()) }
    };
    tab.groups
        .iter()
        .map(|g| RibbonGroup {
            title: g.title,
            tools: g
                .items
                .iter()
                .map(|item| match *item {
                    Large(line) => RibbonItem::LargeTool(button(line)),
                    Small(line) => RibbonItem::LabeledTool(button(line)),
                    Menu(label, lines) => {
                        let items: Items = lines
                            .iter()
                            .map(|line| {
                                let b = button(line);
                                (*line, b.label, b.icon)
                            })
                            .collect();
                        let (default, _, icon) = items[0];
                        RibbonItem::LabeledDropdown { id: kept(format!("RD_DD_CX_{}_{}", tab.kind, id_part(label))), label, icon, items, default }
                    }
                })
                .collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// Every tab follows the 2026-11-24 rules.
    const CONVERTED: usize = TABS.len();

    #[test]
    fn every_tab_shows_its_groups_in_order() {
        for (i, t) in TABS.iter().enumerate() {
            let got: Vec<&str> = tab_groups(i).iter().map(|g| g.title).collect();
            assert_eq!(got, t.groups, "{}", t.title);
        }
        // A group title is on one tab, except Update, which closes every
        // converted tab (the host needs its ids to differ, not its title).
        let mut seen = BTreeSet::new();
        for (i, t) in TABS.iter().enumerate() {
            for g in t.groups {
                if *g == "Update" {
                    assert!(i < CONVERTED, "{}: Update before its tab is converted", t.title);
                    assert_eq!(t.groups.last(), Some(g), "{}: Update closes the tab", t.title);
                } else {
                    assert!(seen.insert(*g), "{g} is on two tabs");
                }
            }
        }
        for t in &TABS[..CONVERTED] {
            assert_eq!(t.groups.last(), Some(&"Update"), "{}: no Update group", t.title);
        }
    }

    /// The host keys a button by its id and a dropdown's last-used item by
    /// the dropdown's id, so each is on the ribbon once, over the five fixed
    /// tabs and the contextual ones, and no dropdown id is a command.
    #[test]
    fn every_button_id_and_dropdown_id_is_unique() {
        let (mut buttons, mut menus) = (BTreeSet::new(), BTreeSet::new());
        for g in ribbon_groups().into_iter().chain((0..CONTEXT_TABS.len()).flat_map(context_groups)) {
            for item in &g.tools {
                match item {
                    RibbonItem::Tool(t) | RibbonItem::LabeledTool(t) | RibbonItem::LargeTool(t) => {
                        assert!(buttons.insert(t.id), "button id {} is on the ribbon twice", t.id)
                    }
                    RibbonItem::Dropdown { id, .. } | RibbonItem::LabeledDropdown { id, .. } | RibbonItem::LargeDropdown { id, .. } => {
                        assert!(id.starts_with("RD_DD_"), "dropdown id {id} must start RD_DD_");
                        assert!(menus.insert(*id), "dropdown id {id} is on the ribbon twice")
                    }
                    _ => panic!("{}: unexpected ribbon item", g.title),
                }
            }
        }
        assert!(buttons.is_disjoint(&menus));
        // A dropdown item's id is its command line, and the host lights a
        // button by its id: a plain button that runs a command some
        // dropdown also holds (the older reports in Reports) has an id of
        // its own, so no id is on the ribbon twice in any form.
        let all: Vec<RibbonGroup> = ribbon_groups().into_iter().chain((0..CONTEXT_TABS.len()).flat_map(context_groups)).collect();
        let items: BTreeSet<&str> = all
            .iter()
            .flat_map(|g| g.tools.iter())
            .flat_map(|t| match t {
                RibbonItem::Dropdown { items, .. } | RibbonItem::LabeledDropdown { items, .. } | RibbonItem::LargeDropdown { items, .. } => items.iter().map(|(c, _, _)| *c).collect(),
                _ => Vec::new(),
            })
            .collect();
        let shared: Vec<&&str> = buttons.intersection(&items).collect();
        assert!(shared.is_empty(), "plain buttons that share an id with a dropdown item: {shared:?}");
    }

    /// The fixed tabs' groups and the contextual tabs': the rules below
    /// hold for both.
    fn converted_groups() -> Vec<RibbonGroup> {
        (0..CONVERTED).flat_map(tab_groups).chain((0..CONTEXT_TABS.len()).flat_map(context_groups)).collect()
    }

    /// Rule 6: one item is a button, not a dropdown. And a dropdown's
    /// default is its first item.
    #[test]
    fn no_dropdown_has_one_item() {
        for g in converted_groups() {
            for item in &g.tools {
                if let RibbonItem::LabeledDropdown { label, items, default, .. } | RibbonItem::LargeDropdown { label, items, default, .. } = item {
                    assert!(items.len() >= 2, "{} › {label}: a dropdown with {} item(s)", g.title, items.len());
                    assert_eq!(*default, items[0].0, "{} › {label}: the default is the first item", g.title);
                }
            }
        }
    }

    /// Rule 3: a large dropdown's face runs the item used last, so none
    /// holds a Delete, Remove or Rebuild item; and Rename, Restore and
    /// Delete of a whole surface, alignment, profile or corridor are only
    /// in a menu named Manage.
    #[test]
    fn no_face_destroys_on_one_click() {
        for g in converted_groups() {
            for item in &g.tools {
                match item {
                    RibbonItem::LargeDropdown { label, items, .. } => {
                        for (_, text, _) in items {
                            assert!(
                                !["Delete", "Remove", "Rebuild", "Erase"].iter().any(|w| text.starts_with(w)),
                                "{} › {label}: {text} is in a large dropdown",
                                g.title
                            );
                        }
                    }
                    RibbonItem::LabeledDropdown { label, items, .. } => {
                        for (_, text, _) in items {
                            let whole = ["Rename ", "Restore ", "Delete "].iter().any(|verb| {
                                text.strip_prefix(verb).is_some_and(|rest| ["Surface", "Alignment", "Profile", "Corridor"].contains(&rest))
                            });
                            assert_eq!(whole, *label == "Manage", "{} › {label}: {text}", g.title);
                        }
                    }
                    RibbonItem::LabeledTool(t) | RibbonItem::LargeTool(t) | RibbonItem::Tool(t) => {
                        assert!(
                            !["Rename ", "Restore ", "Delete "].iter().any(|verb| {
                                t.label.strip_prefix(verb).is_some_and(|rest| ["Surface", "Alignment", "Profile", "Corridor"].contains(&rest))
                            }),
                            "{}: {} is a plain button",
                            g.title,
                            t.label
                        );
                    }
                    _ => {}
                }
            }
        }
    }

    /// Rule 5: the shared small menus keep one order in every group; a
    /// group's own menu (Groups & Keys, Regions, Flows, Calculate…) may sit
    /// anywhere among them.
    #[test]
    fn the_small_menus_keep_one_order() {
        let order = ["Modify", "Display", "Analyze", "Reports", "Manage"];
        for g in converted_groups().iter().filter(|g| g.title != "Reports") {
            let at: Vec<usize> = g
                .tools
                .iter()
                .filter_map(|t| match t {
                    RibbonItem::LabeledDropdown { label, .. } => order.iter().position(|o| o == label),
                    _ => None,
                })
                .collect();
            assert!(at.windows(2).all(|w| w[0] < w[1]), "{}: small menus out of order", g.title);
            assert!(!(at.contains(&2) && at.contains(&3)), "{}: Analyze and Reports in one group", g.title);
        }
    }

    /// Rule 2: every large dropdown has a fixed label that names an act
    /// (never the host's follow-the-last-item label).
    #[test]
    fn large_dropdowns_have_a_fixed_label() {
        for g in converted_groups() {
            for item in &g.tools {
                if let RibbonItem::LargeDropdown { label, .. } = item {
                    assert!(!label.is_empty() && *label != ocs_plugin_api::ribbon::FOLLOW_CHOSEN, "{}: a large dropdown with no fixed label", g.title);
                    assert!(!["Create", "Edit", "Export", "Styles"].contains(label), "{} › {label}: one of the four old slot words", g.title);
                }
            }
        }
    }

    /// Lines of `command_lines.txt` that were folded into another on purpose:
    /// `(old line, the line that does the same)`.
    const MERGED: [(&str, &str); 1] = [
        // Bare and TOGGLE are the same switch (civil_plugin commands/rebuild.rs).
        ("RD_AUTOREBUILD TOGGLE", "RD_AUTOREBUILD"),
    ];

    /// The command lines the ribbon ran before the 2026-11-24 UX pass
    /// (`command_lines.txt`, one per line). A regroup may move and relabel
    /// them; none may become unreachable.
    #[test]
    fn no_command_line_leaves_the_ribbon() {
        let now = command_lines();
        let on = |line: &str| now.iter().any(|c| c == line);
        let gone: Vec<&str> = include_str!("command_lines.txt")
            .lines()
            .filter(|l| !l.is_empty() && !on(l) && !MERGED.iter().any(|(old, new)| old == l && on(new)))
            .collect();
        assert!(gone.is_empty(), "command lines no longer on the ribbon: {gone:?}");
    }

    #[test]
    fn a_command_is_placed_at_its_bare_button() {
        assert_eq!(place_of("RD_LABELSIZE").unwrap().path(), "Project › Label Size › Label Size…");
        assert_eq!(place_of("RD_RESTORE").unwrap().path(), "Project › Take Back Last Save");
        assert_eq!(place_of("RD_REBUILD").unwrap().full_path(), "Civil-OCS › Update › Rebuild Out of Date");
        // The 2026-11-30 split: the project stays on the first tab, the ground data has its own.
        assert_eq!(place_of("RD_IMAGERY").unwrap().full_path(), "Survey & Ground › Imagery › Aerial Imagery…");
        assert_eq!(place_of("RD_IMAGERYADJUST").unwrap().full_path(), "Survey & Ground › Imagery › Adjust Picture Position…");
        assert_eq!(place_of("RD_EDIT").unwrap().full_path(), "Civil-OCS › Civil Objects › Edit Object");
        assert_eq!(place_of("RD_SURFCREATE").unwrap().full_path(), "Survey & Ground › Surfaces › New Surface › Create Surface");
        assert_eq!(place_of("RD_LANDXMLIMPORT").unwrap().path(), "Project › Import LandXML");
        assert_eq!(place_of("RD_SURFSTATS").unwrap().path(), "Surfaces › Analyze › Statistics");
        // The second Export LandXML button (Hand Over) is not its place.
        assert_eq!(place_of("RD_LANDXMLEXPORT").unwrap().full_path(), "Civil-OCS › Project › Export LandXML");
        assert_eq!(place_of("RD_SECTIONWINDOW").unwrap().full_path(), "Road Design › Cross Sections › Section Viewer");
        assert_eq!(place_of("RD_CORRGRIPS").unwrap().path(), "Corridors › Regions › Region Grips On/Off");
        assert!(place_of("RD_NOSUCH").is_none());
        assert_eq!(place_of_line("RD_SECTIONWINDOW PICK").unwrap().full_path(), "Road Design › Cross Sections › Section Viewer at a Picked Station");
        assert_eq!(place_of_line("RD_VOLUMES").unwrap().full_path(), "Quantities & Sheets › Quantity Takeoff › Earthwork");
        assert!(place_of_line("RD_VOLUMES NOSUCH").is_none());
    }
    /// A contextual tab is made of the fixed ribbon's own buttons: every
    /// slot names a command line that has one, and shows its label. Its
    /// title, module id and tag kind are its own, and no kind word starts
    /// another (the host's rule is a prefix).
    #[test]
    fn a_contextual_tab_holds_only_buttons_the_fixed_tabs_have() {
        let (mut titles, mut ids, mut kinds) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        for (i, tab) in CONTEXT_TABS.iter().enumerate() {
            assert!(titles.insert(tab.title) && ids.insert(tab.id) && kinds.insert(tab.kind), "{}: a title, id or kind is used twice", tab.title);
            assert!(TABS.iter().all(|t| t.title != tab.title), "{}: a fixed tab has this title", tab.title);
            let groups = context_groups(i);
            assert_eq!(groups.iter().map(|g| g.title).collect::<Vec<_>>(), tab.groups.iter().map(|g| g.title).collect::<Vec<_>>());
            assert_eq!(groups.iter().map(|g| g.title).collect::<BTreeSet<_>>().len(), groups.len(), "{}: a group title twice", tab.title);
            let mut seen = BTreeSet::new();
            for line in tab.lines() {
                let place = place_of_line(line).unwrap_or_else(|| panic!("{}: {line} has no button on the fixed tabs", tab.title));
                assert_eq!(place.line, line, "{}: {line} is not what its fixed button runs", tab.title);
                assert!(seen.insert(line), "{}: {line} is on the tab twice", tab.title);
            }
            for (g, want) in groups.iter().zip(tab.groups) {
                for (item, slot) in g.tools.iter().zip(want.items) {
                    match (item, slot) {
                        (RibbonItem::LargeTool(t), Large(line)) | (RibbonItem::LabeledTool(t), Small(line)) => {
                            assert_eq!(t.label, place_of_line(line).unwrap().label);
                            assert!(matches!(&t.event, ModuleEvent::Command(c) if c == line));
                        }
                        (RibbonItem::LabeledDropdown { label, items, .. }, Menu(name, lines)) => {
                            assert_eq!(label, name);
                            let got: Vec<(&str, &str)> = items.iter().map(|(c, l, _)| (*c, *l)).collect();
                            let want: Vec<(&str, &str)> = lines.iter().map(|l| (*l, place_of_line(l).unwrap().label)).collect();
                            assert_eq!(got, want, "{} › {name}", tab.title);
                        }
                        _ => panic!("{} › {}: a slot came out as another kind of item", tab.title, g.title),
                    }
                }
            }
        }
        for a in &kinds {
            assert!(kinds.iter().all(|b| a == b || !b.starts_with(a)), "kind {a} starts another kind: the host would show both tabs");
        }
    }

    /// The shape of every contextual tab: the object's own window leads as
    /// a large button, **Open** lists the other editor windows in the order
    /// of the editors' own Open menu, **Next** names steps of the road job,
    /// and Manage (when the object has one) closes the tab.
    #[test]
    fn a_contextual_tab_reads_in_the_order_of_the_work() {
        for tab in CONTEXT_TABS {
            let first = &tab.groups[0];
            assert_eq!(first.title, tab.title, "the first group is the object's");
            assert!(matches!(first.items[0], Large(_)), "{}: a large button leads", tab.title);
            let large: Vec<&str> = first.items.iter().filter_map(|i| if let Large(l) = i { Some(*l) } else { None }).collect();
            let titles: Vec<&str> = tab.groups.iter().map(|g| g.title).collect();
            let next = titles.iter().position(|t| *t == "Next").unwrap_or_else(|| panic!("{}: no Next group", tab.title));
            if tab.kind == "SURF" {
                assert_eq!(next, 1, "a surface is on no road: no Open group");
            } else {
                assert_eq!((titles[1], next), ("Open", 2), "{}: Open, then Next, follow the object's group", tab.title);
                let open: Vec<&str> = tab.groups[1].items.iter().map(|i| if let Small(l) = i { *l } else { panic!("{} › Open: a small button each", tab.title) }).collect();
                let want: Vec<&str> = OPEN_ORDER.iter().copied().filter(|w| !large.contains(w)).collect();
                assert_eq!(open, want, "{} › Open: the editor windows, in the editors' order, without the tab's own", tab.title);
            }
            for line in tab.groups[next].items.iter().flat_map(|i| i.lines()) {
                let cmd = line.split_whitespace().next().unwrap();
                assert!(WORKFLOW.iter().any(|s| s.commands().contains(&cmd)), "{} › Next: {line} is no step of the road job", tab.title);
            }
            if let Some(manage) = tab.groups.get(next + 1) {
                assert!(manage.title.starts_with("Manage ") && tab.groups.len() == next + 2, "{}: Manage closes the tab", tab.title);
                assert!(matches!(manage.items, [Menu("Manage", _)]), "{}: Rename and Delete sit in a menu named Manage", tab.title);
            }
        }
        // The user's four objects (U2), a profile view under its two tags.
        assert_eq!(CONTEXT_TABS.iter().map(|t| (t.title, t.kind)).collect::<Vec<_>>(), [("Surface", "SURF"), ("Alignment", "ALIGN"), ("Profile View", "PVIEW"), ("Profile", "PROFILE"), ("Corridor", "CORR")]);
    }

    #[test]
    fn every_workflow_command_has_a_button() {
        let mut seen = BTreeSet::new();
        for s in &WORKFLOW {
            assert!(!s.doors.is_empty(), "{}", s.name);
            for line in s.doors.iter().chain(s.also) {
                assert!(place_of_line(line).is_some(), "{}: {line} has no ribbon button", s.name);
                assert!(seen.insert(*line), "{line} is in two steps");
            }
        }
        assert!(place_of_line(WORKFLOW_END).is_some());
        for w in WORKFLOW_WINDOWS {
            assert!(WORKFLOW.iter().any(|s| s.commands().contains(&w)), "{w} is no workflow command");
        }
    }

    #[test]
    fn next_goes_to_the_next_main_step() {
        let next = |c: &str| next_after(c).unwrap();
        assert_eq!(next("RD_PROJECT"), "Survey & Ground › Points › Import Points, or Civil-OCS › Project › Import LandXML");
        assert_eq!(next("RD_SURFCREATE"), "Road Design › Alignments › New Alignment › Draw by PIs");
        // Past the optional design speed and checks.
        let ground = "Road Design › Profiles › New Profile › Ground Profile from Surface, then Road Design › Profiles › Profile View › Profile View";
        assert_eq!(next("RD_ALIGNLAYOUT"), ground);
        assert_eq!(next("RD_ALIGNDEFINE"), ground);
        // Inside a step done in turn: its next button; then the next step.
        assert_eq!(next("RD_ALIGNSPEED"), "Road Design › Alignments › Analyze › Design Check");
        assert_eq!(next("RD_ALIGNCHECK"), ground);
        assert_eq!(next("RD_PROFILEVIEW"), "Road Design › Profiles › Edit Profile");
        assert_eq!(next("RD_SUPERELEV"), "Road Design › Superelevation › Edit Superelevation");
        // Past superelevation and the assembly.
        for c in ["RD_PVI", "RD_PROFWINDOW", "RD_SUPERWINDOW", "RD_COMPOSER"] {
            assert_eq!(next(c), "Road Design › Corridors › Create Corridor", "{c}");
        }
        // The look is named with the step after it.
        assert_eq!(next("RD_CORRIDOR"), "Road Design › Cross Sections › Section Viewer at a Picked Station; Road Design › Corridors › Corridor Surface");
        assert_eq!(next("RD_SECTIONWINDOW"), "Road Design › Corridors › Corridor Surface");
        assert_eq!(next("RD_MASSHAUL"), "Quantities & Sheets › Sheets › Create View Frames, then Quantities & Sheets › Sheets › Create Sheets");
        assert_eq!(next("RD_VIEWFRAMES"), "Quantities & Sheets › Sheets › Create Sheets");
        assert_eq!(next("RD_SHEETS"), "Civil-OCS › Project › Export LandXML");
        assert_eq!(next_after("RD_ALIGNDRAW"), None);
    }

}
