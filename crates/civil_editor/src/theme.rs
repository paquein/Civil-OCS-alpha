// SPDX-License-Identifier: GPL-3.0-only
//! The editor's design tokens, taken from OCS's Oxocarbon theme so a Civil
//! window sits comfortably next to the drawing window, and the one place
//! every window takes its colours, spacing, rounding, strokes and type
//! sizes from. The palette is the one `~/.config/OpenCADStudio/settings.json`
//! stores (background 35,35,35; text 208,208,208; primary 0,180,255), with
//! the panels a shade darker to separate them from the plan.
//!
//! Surfaces, dark to light: [`PANEL`] (title bars, side and bottom panels),
//! [`CANVAS`] (the plan, graphs and form areas), [`STRIPE`] (table
//! stripes), [`RAISED`], [`CONTROL`] (buttons and fields at rest),
//! [`HOVER`]. Text: [`TEXT_STRONG`] (titles), [`TEXT`] (body), [`TEXT_DIM`]
//! (hints, units, column headings). Status: [`PRIMARY`] (accent and
//! information), [`SUCCESS`], [`WARNING`], [`DANGER`]. The window frames
//! ([`title_frame`], [`side_frame`], [`dock_frame`], [`content_frame`],
//! [`canvas_frame`], [`card_frame`]) and the shared widgets in `ui_kit`
//! are built from these, so every window looks like one product.

use eframe::egui::{self, Color32, FontId, Stroke, TextStyle};

// ── Surfaces ────────────────────────────────────────────────────────────

/// OCS's model-space background and the canvas fill.
pub const CANVAS: Color32 = Color32::from_rgb(0x23, 0x23, 0x23);
/// Panels (the title bar), a shade darker than the canvas.
pub const PANEL: Color32 = Color32::from_rgb(0x1c, 0x1c, 0x1c);
/// Table stripes: a step up from the panel the tables sit on.
pub const STRIPE: Color32 = Color32::from_rgb(0x25, 0x25, 0x25);
/// A raised layer over the canvas (a floating label's box).
pub const RAISED: Color32 = Color32::from_rgb(0x2a, 0x2a, 0x2a);
/// Buttons and fields at rest, and on hover.
pub const CONTROL: Color32 = Color32::from_rgb(0x2c, 0x2c, 0x2c);
pub const HOVER: Color32 = Color32::from_rgb(0x38, 0x38, 0x38);
/// Separating lines and frame strokes.
pub const DIVIDER: Color32 = Color32::from_rgb(0x35, 0x35, 0x35);

// ── Text ────────────────────────────────────────────────────────────────

/// Titles and the text of a pressed or hovered control.
pub const TEXT_STRONG: Color32 = Color32::from_rgb(0xf2, 0xf2, 0xf2);
/// Body text.
pub const TEXT: Color32 = Color32::from_rgb(0xd0, 0xd0, 0xd0);
/// Hints, units and column headings.
pub const TEXT_DIM: Color32 = Color32::from_rgb(0x8a, 0x8a, 0x8a);

// ── Accent and status ───────────────────────────────────────────────────

/// OCS's primary accent.
pub const PRIMARY: Color32 = Color32::from_rgb(0x00, 0xb4, 0xff);
/// The accent's dark fill: the selection, pressed and primary buttons.
pub const PRIMARY_FILL: Color32 = Color32::from_rgb(0x00, 0x52, 0x74);
/// The accent at a tenth: a section shape's fill on the canvas.
pub const PRIMARY_WASH: Color32 = Color32::from_rgba_unmultiplied_const(0x00, 0xb4, 0xff, 26);
/// Oxocarbon's green, for a saved or passed state.
pub const SUCCESS: Color32 = Color32::from_rgb(0x42, 0xbe, 0x65);
/// OCS's warning accent (Oxocarbon purple).
pub const WARNING: Color32 = Color32::from_rgb(0xbe, 0x95, 0xff);
/// Delete, red everywhere in the icon set (`#e5484d`), so an irreversible
/// action is marked in the dialogs too.
pub const DANGER: Color32 = Color32::from_rgb(0xe5, 0x48, 0x4d);
/// Text on a primary (accent) button and on a danger button.
pub const ON_ACCENT: Color32 = Color32::BLACK;
pub const ON_DANGER: Color32 = Color32::WHITE;
/// A pinned element's stroke on the plan and the station marker on a
/// graph: pure white, a step above [`SELECTED`].
pub const HIGHLIGHT: Color32 = Color32::WHITE;
/// The danger colour's dark fill, under a danger notice's text.
pub const DANGER_FILL: Color32 = Color32::from_rgb(0x5c, 0x1f, 0x22);
/// A tool's miss on the canvas's tool strip (a click the armed tool could
/// not use): amber text on its dark fill, for the two seconds it shows.
pub const MISS: Color32 = Color32::from_rgb(0xf5, 0xb0, 0x2e);
pub const MISS_FILL: Color32 = Color32::from_rgb(0x4d, 0x36, 0x08);
/// The view-only notice's background, a muted purple under the warning text.
pub const NOTICE: Color32 = Color32::from_rgb(0x2a, 0x22, 0x33);

// ── Plan and graph series ───────────────────────────────────────────────

/// Plan layer colours, dim to bright bottom to top.
pub const DRAWING_LINE: Color32 = Color32::from_rgb(0x6e, 0x6e, 0x6e);
pub const CONTOUR_MINOR: Color32 = Color32::from_rgb(0x58, 0x58, 0x58);
pub const CONTOUR_MAJOR: Color32 = Color32::from_rgb(0x80, 0x80, 0x80);
pub const POINT: Color32 = Color32::from_rgb(0xe8, 0xc0, 0x4a);
pub const OTHER_ALIGNMENT: Color32 = Color32::from_rgb(0xbe, 0x95, 0xff);
pub const EDITED_ALIGNMENT: Color32 = PRIMARY;
/// The halo under the selected element's stroke, bright against the plan.
pub const SELECTED: Color32 = TEXT_STRONG;
/// The selected element's band on a graph, a faint white.
pub const SELECTED_BAND: Color32 = Color32::from_rgba_unmultiplied_const(0xf2, 0xf2, 0xf2, 26);
/// Profile pane: the existing ground, the design line, its vertical curves
/// and the PVI markers. The ground is a muted red and the design a muted
/// green, the same colours as their drawing layers (`C-PROF-EG` red,
/// `C-PROF-FG` green), and curves the Profiles section's orange, so each
/// reads at a glance.
pub const PROFILE_GROUND: Color32 = Color32::from_rgb(0xd9, 0x6b, 0x6b);
pub const PROFILE_DESIGN: Color32 = Color32::from_rgb(0x7c, 0xc2, 0x7c);
pub const PROFILE_CURVE: Color32 = Color32::from_rgb(0xd4, 0x76, 0x1f);
pub const PROFILE_PVI: Color32 = Color32::from_rgb(0x00, 0xd5, 0xff);
/// Utility networks, one hue per kind (blue storm, brown sanitary, cyan
/// water), the hydraulic grade line over them, and the conflict markers.
pub const UTIL_STORM: Color32 = Color32::from_rgb(0x4a, 0x8c, 0xff);
pub const UTIL_SANITARY: Color32 = Color32::from_rgb(0xd8, 0x8a, 0x3c);
pub const UTIL_WATER: Color32 = Color32::from_rgb(0x3c, 0xd2, 0xd2);
pub const UTIL_HGL: Color32 = Color32::from_rgb(0x7a, 0xb8, 0xff);
pub const CONFLICT_ORDER: Color32 = Color32::from_rgb(0xe0, 0x4a, 0xe0);
pub const CONFLICT_CLEARANCE: Color32 = Color32::from_rgb(0xe8, 0xd0, 0x3a);
pub const CONFLICT_COVER: Color32 = Color32::from_rgb(0xf0, 0x8c, 0x2a);
/// Composer shape fills, one per code (picked by a hash of the code).
pub const SHAPE_PALETTE: [Color32; 6] = [
    Color32::from_rgb(0x4a, 0x9e, 0xd8),
    Color32::from_rgb(0xd9, 0x8a, 0x3d),
    Color32::from_rgb(0x6c, 0xb8, 0x6c),
    Color32::from_rgb(0xb0, 0x7c, 0xd6),
    Color32::from_rgb(0xd6, 0x6c, 0x8e),
    Color32::from_rgb(0x5c, 0xc2, 0xb8),
];
/// Water in a channel section, a translucent blue.
pub const WATER_FILL: Color32 = Color32::from_rgba_unmultiplied_const(0x3a, 0x8f, 0xd8, 110);

// ── Spacing, rounding, strokes, type ────────────────────────────────────

/// The spacing scale, in points; gaps and margins are one of these.
pub mod space {
    pub const XXS: f32 = 2.0;
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 6.0;
    pub const MD: f32 = 8.0;
    pub const LG: f32 = 12.0;
    pub const XL: f32 = 16.0;
}

/// Corner rounding: controls, cards and floating windows.
pub mod radius {
    pub const SM: f32 = 4.0;
    pub const MD: f32 = 6.0;
    pub const LG: f32 = 8.0;
}

/// Stroke widths: hairlines (frames, grids, notices).
pub mod stroke {
    pub const HAIR: f32 = 1.0;
}

/// The type scale, in points.
pub mod font {
    /// A confirmation's question ("Delete 'L1'?").
    pub const DIALOG: f32 = 18.0;
    /// A window's name in its title bar.
    pub const TITLE: f32 = 16.0;
    /// A panel or section heading.
    pub const HEADING: f32 = 15.0;
    pub const BODY: f32 = 14.0;
    /// Sub-headings and compact controls.
    pub const LABEL: f32 = 13.0;
    /// Secondary text: units, table cells, notes.
    pub const SMALL: f32 = 12.0;
    /// Hints and column headings.
    pub const CAPTION: f32 = 11.5;
    /// Canvas annotations (graph ticks, plan labels).
    pub const TINY: f32 = 11.0;
}

// ── Frames ──────────────────────────────────────────────────────────────

fn margin(x: f32, y: f32) -> egui::Margin {
    egui::Margin::symmetric(x as i8, y as i8)
}

/// A window's title bar across the top: its name, the object, the status.
pub fn title_frame() -> egui::Frame {
    egui::Frame::NONE.fill(PANEL).inner_margin(margin(space::XL, space::MD))
}

/// A side column (pickers, tools, properties).
pub fn side_frame() -> egui::Frame {
    egui::Frame::NONE.fill(PANEL).inner_margin(margin(space::LG, space::MD))
}

/// A bottom dock (tables, the lower tabs).
pub fn dock_frame() -> egui::Frame {
    egui::Frame::NONE.fill(PANEL).inner_margin(margin(space::XL, space::MD))
}

/// The central area when it holds forms, results or a graph with its own
/// margin.
pub fn content_frame() -> egui::Frame {
    egui::Frame::NONE.fill(CANVAS).inner_margin(margin(space::LG, space::MD))
}

/// The central area when a canvas paints edge to edge.
pub fn canvas_frame() -> egui::Frame {
    egui::Frame::NONE.fill(CANVAS)
}

/// A framed card: one section of a side column.
pub fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(stroke::HAIR, DIVIDER))
        .corner_radius(radius::MD)
        .inner_margin(margin(space::LG, 10.0))
}

/// A warning notice in a panel (a refused edit, a view-only reason): the
/// muted purple under [`WARNING`] text.
pub fn notice_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(NOTICE)
        .stroke(Stroke::new(stroke::HAIR, Color32::from_rgb(0x4a, 0x3c, 0x5c)))
        .corner_radius(radius::SM)
        .inner_margin(margin(10.0, space::MD))
}

/// Apply the Oxocarbon look and OCS-like spacing to the whole window.
pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Dark);
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = PANEL;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = CANVAS;
    visuals.faint_bg_color = STRIPE;
    visuals.override_text_color = Some(TEXT);
    visuals.hyperlink_color = PRIMARY;
    visuals.warn_fg_color = WARNING;
    visuals.error_fg_color = DANGER;
    visuals.selection.bg_fill = PRIMARY_FILL;
    visuals.selection.stroke = Stroke::new(stroke::HAIR, PRIMARY);
    visuals.window_corner_radius = radius::LG.into();
    visuals.menu_corner_radius = radius::MD.into();
    visuals.window_stroke = Stroke::new(stroke::HAIR, DIVIDER);
    visuals.window_shadow = egui::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(110) };
    visuals.popup_shadow = egui::Shadow { offset: [0, 3], blur: 10, spread: 0, color: Color32::from_black_alpha(90) };
    let w = &mut visuals.widgets;
    w.noninteractive.fg_stroke = Stroke::new(stroke::HAIR, TEXT_DIM);
    w.noninteractive.bg_stroke = Stroke::new(stroke::HAIR, DIVIDER);
    w.inactive.weak_bg_fill = CONTROL;
    w.inactive.bg_fill = CONTROL;
    w.inactive.fg_stroke = Stroke::new(stroke::HAIR, TEXT);
    w.hovered.weak_bg_fill = HOVER;
    w.hovered.bg_fill = HOVER;
    w.hovered.bg_stroke = Stroke::new(stroke::HAIR, PRIMARY);
    w.hovered.fg_stroke = Stroke::new(stroke::HAIR, TEXT_STRONG);
    w.active.weak_bg_fill = PRIMARY_FILL;
    w.active.bg_fill = PRIMARY_FILL;
    w.active.bg_stroke = Stroke::new(stroke::HAIR, PRIMARY);
    w.active.fg_stroke = Stroke::new(stroke::HAIR, TEXT_STRONG);
    w.open.weak_bg_fill = HOVER;
    w.open.bg_fill = HOVER;
    for state in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        state.corner_radius = radius::SM.into();
    }
    ctx.set_visuals(visuals);

    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(10.0, space::MD);
        style.spacing.button_padding = egui::vec2(space::LG, 5.0);
        style.spacing.interact_size.y = 24.0;
        style.spacing.menu_margin = egui::Margin::same(space::SM as i8);
        style.spacing.window_margin = egui::Margin::same(space::XL as i8);
        style.spacing.scroll = egui::style::ScrollStyle::thin();
        style.text_styles.insert(TextStyle::Body, FontId::proportional(font::BODY));
        style.text_styles.insert(TextStyle::Button, FontId::proportional(font::BODY));
        style.text_styles.insert(TextStyle::Small, FontId::proportional(font::SMALL));
        style.text_styles.insert(TextStyle::Heading, FontId::proportional(font::TITLE));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_sets_the_ocs_palette_and_spacing() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let style = ctx.global_style();
        assert_eq!(style.visuals.panel_fill, PANEL);
        assert_eq!(style.visuals.override_text_color, Some(TEXT));
        assert_eq!(style.spacing.item_spacing, egui::vec2(10.0, 8.0));
        assert_eq!(style.text_styles.get(&TextStyle::Body).map(|f| f.size), Some(14.0));
    }

    #[test]
    fn profile_ground_is_red_and_design_is_green() {
        // The drawing's C-PROF-EG layer is red and C-PROF-FG green; the pane
        // uses the same hues so a profile reads the same in both windows.
        let (ground, design) = (PROFILE_GROUND, PROFILE_DESIGN);
        assert!(ground.r() > ground.g() && ground.r() > ground.b(), "ground {ground:?}");
        assert!(design.g() > design.r() && design.g() > design.b(), "design {design:?}");
    }
}

/// A filled polygon of any outline (ear-clipped), for section shapes:
/// `Shape::convex_polygon` fans from the first corner, which paints wrong
/// triangles across a hollow-cornered shape such as a curb (user, 2026-11-13).
pub fn filled_polygon(points: &[egui::Pos2], fill: egui::Color32) -> egui::Shape {
    let outline: Vec<(f64, f64)> = points.iter().map(|p| (p.x as f64, p.y as f64)).collect();
    let mut mesh = egui::Mesh::default();
    for p in points {
        mesh.colored_vertex(*p, fill);
    }
    for [a, b, c] in civil_engine::subassembly::triangulate(&outline) {
        mesh.add_triangle(a as u32, b as u32, c as u32);
    }
    egui::Shape::mesh(mesh)
}

#[cfg(test)]
mod filled_polygon_tests {
    #[test]
    fn a_hollow_cornered_outline_fills_inside_only() {
        use eframe::egui::{self, Pos2};
        // An L: the fan from corner 0 would cover the missing corner.
        let l = [Pos2::new(0.0, 0.0), Pos2::new(2.0, 0.0), Pos2::new(2.0, 1.0), Pos2::new(1.0, 1.0), Pos2::new(1.0, 2.0), Pos2::new(0.0, 2.0)];
        let egui::Shape::Mesh(mesh) = super::filled_polygon(&l, egui::Color32::WHITE) else { panic!("a mesh") };
        let area: f32 = mesh.indices.chunks(3).map(|t| {
            let (a, b, c) = (mesh.vertices[t[0] as usize].pos, mesh.vertices[t[1] as usize].pos, mesh.vertices[t[2] as usize].pos);
            ((b - a).x * (c - a).y - (b - a).y * (c - a).x).abs() / 2.0
        }).sum();
        assert!((area - 3.0).abs() < 1e-4, "the L's area is 3, got {area}");
    }
}
