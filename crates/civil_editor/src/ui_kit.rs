// SPDX-License-Identifier: GPL-3.0-only
//! The editor windows' shared building blocks, so every window looks like
//! one product: the title bar's name and detail ([`window_title`],
//! [`title_detail`]), status text and notice bars in one tone scale
//! ([`Tone`], [`status`], [`notice`]), primary, save and danger buttons,
//! empty states ([`empty_state`]), table column headings ([`col_head`]), and
//! the framed, foldable panels of a side column ([`frame`], [`heading`],
//! [`section`]) with their small headings, hints, even button grids and
//! table rows whose action buttons sit at the right edge and never clip.
//! Colours, spacing and type sizes all come from [`theme`].

use eframe::egui::{self, Layout, RichText};

use crate::control::{self, Kind, Named};
use crate::theme::{self, font, space};

// ── Title bar ───────────────────────────────────────────────────────────

/// The windows' names: each is the label of the ribbon button that opens it
/// (rule 1 of the 2026-11-24 UX pass: one name per thing). civil_plugin's
/// test `editor_windows_are_named_as_their_buttons` reads these lines.
pub(crate) mod window_name {
    pub const EDIT_ALIGNMENT: &str = "Edit Alignment";
    pub const EDIT_PROFILE: &str = "Edit Profile";
    /// Both views in the one window.
    pub const EDIT_BOTH: &str = "Edit Alignment and Profile";
    pub const COMPOSER: &str = "Assembly Composer";
    /// The composer window on its Corridor tab, as RD_CORREDIT opens it.
    pub const EDIT_CORRIDOR: &str = "Edit Corridor";
    /// The composer window on its Subassembly tab (the tab's own name).
    pub const SUBASSEMBLY: &str = "Subassembly";
    pub const SECTIONS: &str = "Section Viewer";
    pub const SUPER: &str = "Edit Superelevation";
    pub const DRAINAGE: &str = "Road Drainage";
    pub const UTILITIES: &str = "Utilities Designer";
    pub const HYDRAULICS: &str = "Hydraulics Calculator";
    pub const REPORTS: &str = "Report Creator";
}

/// The **Open** menu of a title bar: the other windows on this alignment,
/// the same list in every window, minus the window itself. Returns the
/// sibling chosen. `corridor` says whether Edit Corridor has one to open.
pub(crate) fn open_menu(ui: &mut egui::Ui, me: &[crate::open_window::Sibling], corridor: bool) -> Option<crate::open_window::Sibling> {
    use crate::open_window::{siblings, Sibling};
    let mut chosen = None;
    let menu = arrow_menu(ui, "Open", |ui| {
        for sibling in siblings(me) {
            let enabled = sibling != Sibling::Corridor || corridor;
            let item = ui.add_enabled(enabled, egui::Button::new(sibling.label())).named(sibling.label()).on_disabled_hover_text("No corridor on this alignment");
            if item.clicked() {
                chosen = Some(sibling);
                ui.close();
            }
        }
    });
    control::seen(menu.response, "Open", Kind::Button).on_hover_text("Open another window on this alignment (each is its own window)");
    chosen
}

/// The side of the square a painted arrow sits in.
const ARROW: f32 = 8.0;

/// A small filled triangle in `rect`: pointing down (a menu, an open
/// section) or right (a folded section). Painted, as egui paints its
/// dropdown's, because the window's fonts have no glyph for the arrow
/// characters (they drew as an empty box).
pub(crate) fn paint_arrow(painter: &egui::Painter, rect: egui::Rect, down: bool, color: egui::Color32) {
    let size = if down { egui::vec2(ARROW, ARROW * 0.6) } else { egui::vec2(ARROW * 0.6, ARROW) };
    let r = egui::Rect::from_center_size(rect.center(), size);
    let points = if down { vec![r.left_top(), r.right_top(), r.center_bottom()] } else { vec![r.left_top(), r.right_center(), r.left_bottom()] };
    painter.add(egui::Shape::convex_polygon(points, color, egui::Stroke::NONE));
}

/// A button `label` with a painted down arrow after it, which opens a menu:
/// `ui.menu_button` with the arrow as a shape.
pub(crate) fn arrow_menu<R>(ui: &mut egui::Ui, label: &str, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> egui::InnerResponse<Option<R>> {
    let id = egui::Id::new(("arrow-menu", label));
    let button = egui::Button::new((label, egui::Atom::custom(id, egui::vec2(ARROW, ARROW))));
    let (response, inner) = egui::containers::menu::MenuButton::from_button(button).ui(ui, add_contents);
    // The arrow's atom is the button's last: it ends at the right padding.
    let pad = ui.spacing().button_padding.x;
    let rect = egui::Rect::from_center_size(egui::pos2(response.rect.right() - pad - ARROW / 2.0, response.rect.center().y), egui::Vec2::splat(ARROW));
    if ui.is_rect_visible(response.rect) {
        paint_arrow(ui.painter(), rect, true, ui.style().interact(&response).text_color());
    }
    egui::InnerResponse::new(inner.map(|i| i.inner), response)
}

/// A frameless heading button that folds what is under it: a painted arrow
/// (down when `open`, right when folded), then `text`. `width` is its least
/// width (0 for the text's own).
pub(crate) fn fold_button(ui: &mut egui::Ui, open: bool, text: impl Into<egui::WidgetText>, color: egui::Color32, width: f32) -> egui::Response {
    let id = egui::Id::new("fold-arrow");
    let text: egui::WidgetText = text.into();
    let shown = egui::Button::new((egui::Atom::custom(id, egui::vec2(ARROW, ARROW)), text)).frame(false).min_size(egui::vec2(width, 0.0)).atom_ui(ui);
    if let Some(rect) = shown.rect(id) {
        if ui.is_rect_visible(rect) {
            paint_arrow(ui.painter(), rect, open, color);
        }
    }
    shown.response
}

/// Whether the single-key shortcuts (F to fit, Delete to delete the selected
/// thing) may act: never while a text field has the keyboard, where typing a
/// name or a station must not fit the view or delete a PI.
pub(crate) fn plain_keys_allowed(ctx: &egui::Context) -> bool {
    !ctx.egui_wants_keyboard_input()
}

/// A window's name in its title bar.
pub(crate) fn window_title(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).size(font::TITLE).strong().color(theme::TEXT_STRONG));
}

/// The object or folder a title bar names after the window's name.
pub(crate) fn title_detail(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).color(theme::TEXT_DIM));
}

/// A confirmation's question, at the top of its floating window.
pub(crate) fn dialog_title(text: impl Into<String>) -> RichText {
    RichText::new(text.into()).size(font::DIALOG).strong().color(theme::TEXT_STRONG)
}

// ── Leaving with edits ──────────────────────────────────────────────────

/// What the user answered to [`leave_ask`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Leave {
    /// Save, then go on with what was asked.
    Save,
    /// Go on without writing: the edits are dropped.
    Discard,
    /// Stay, edits kept.
    Cancel,
}

/// The ask a window shows before it would drop edits that are not saved
/// (closing, or showing another alignment): **Save**, **Discard edits** or
/// **Cancel**, as the alignment editor's close asks. `title` is the
/// question (`Close the Section Viewer?`), `what` says which edits
/// (`The corridor regions have edits that are not saved.`) and `hint` what
/// Save and Discard edits do here. Esc is Cancel. Hunt 5: the Section
/// Viewer, the superelevation window and the drainage window closed (and
/// the last two switched alignment) with no ask, and the edits were gone.
pub(crate) fn leave_ask(ctx: &egui::Context, title: &str, what: &str, hint: &str) -> Option<Leave> {
    if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
        return Some(Leave::Cancel);
    }
    let mut click = None;
    egui::Modal::new(egui::Id::new("leave-unsaved")).show(ctx, |ui| {
        ui.set_min_width(520.0);
        ui.set_max_width(640.0);
        ui.label(dialog_title(title));
        ui.label(RichText::new(format!("{what} Save them, discard them, or stay.")).size(font::SMALL).color(theme::TEXT_DIM));
        ui.add_space(space::LG);
        ui.horizontal(|ui| {
            if ui.add(primary_button("Save")).named("Close ask: Save").clicked() {
                click = Some(Leave::Save);
            }
            if ui.button("Discard edits").named("Close ask: Discard edits").clicked() {
                click = Some(Leave::Discard);
            }
            if ui.button("Cancel").named("Close ask: Cancel").clicked() {
                click = Some(Leave::Cancel);
            }
        });
        ui.add_space(space::XS);
        ui.label(RichText::new(hint).size(font::TINY).color(theme::TEXT_DIM));
    });
    click
}

// ── Status ──────────────────────────────────────────────────────────────

/// How a status line or notice reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    /// Plain information.
    Info,
    /// Saved, passed, done.
    Success,
    /// Needs a look (unsaved changes, a check that warns).
    Warning,
    /// Failed or about to be lost.
    Danger,
}

impl Tone {
    /// `Danger` for an error, else `Info`: the usual (message, error) pair.
    pub(crate) fn of_error(err: bool) -> Self {
        if err { Tone::Danger } else { Tone::Info }
    }

    pub(crate) fn color(self) -> egui::Color32 {
        match self {
            Tone::Info => theme::TEXT,
            Tone::Success => theme::SUCCESS,
            Tone::Warning => theme::WARNING,
            Tone::Danger => theme::DANGER,
        }
    }

    /// The bar a [`notice`] sits on.
    fn fill(self) -> egui::Color32 {
        match self {
            Tone::Info => theme::RAISED,
            Tone::Success => egui::Color32::from_rgb(0x1a, 0x2e, 0x20),
            Tone::Warning => theme::NOTICE,
            Tone::Danger => theme::DANGER_FILL,
        }
    }
}

/// Status text in its tone.
pub(crate) fn status_text(msg: impl Into<String>, tone: Tone) -> RichText {
    RichText::new(msg.into()).color(tone.color())
}

/// One status line in its tone.
pub(crate) fn status(ui: &mut egui::Ui, msg: impl Into<String>, tone: Tone) {
    ui.label(status_text(msg, tone));
}

/// A notice bar: a rounded strip tinted for its tone, with whatever the
/// caller adds (the text, then its buttons) in one row.
pub(crate) fn notice<R>(ui: &mut egui::Ui, tone: Tone, body: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(tone.fill())
        .stroke(egui::Stroke::new(theme::stroke::HAIR, tone.color().gamma_multiply(0.45)))
        .corner_radius(theme::radius::SM)
        .inner_margin(egui::Margin::symmetric(space::MD as i8, space::XS as i8))
        .show(ui, |ui| ui.horizontal_wrapped(body).inner)
        .inner
}

// ── Buttons ─────────────────────────────────────────────────────────────

/// A choice's main answer (Save, Save first, Restore, Copy): bold dark
/// text on the accent.
pub(crate) fn primary_button(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.into()).strong().color(theme::ON_ACCENT)).fill(theme::PRIMARY)
}

/// A title bar's Save: the primary look while there is something to save,
/// a plain button otherwise.
pub(crate) fn save_button(text: impl Into<String>, ready: bool) -> egui::Button<'static> {
    if ready { primary_button(text) } else { egui::Button::new(text.into()) }
}

/// An answer that cannot be taken back (Delete): bold white on red.
pub(crate) fn danger_button(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.into()).strong().color(theme::ON_DANGER)).fill(theme::DANGER)
}

// ── Empty states ────────────────────────────────────────────────────────

/// What a pane shows with nothing in it: a short title and, dimmer, what
/// to do about it, centred in the space left.
pub(crate) fn empty_state(ui: &mut egui::Ui, title: &str, hint: &str) {
    ui.add_space(space::LG);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(title).size(font::HEADING).color(theme::TEXT_DIM));
        if !hint.is_empty() {
            ui.add_space(space::XS);
            ui.label(RichText::new(hint).size(font::SMALL).color(theme::TEXT_DIM));
        }
    });
}

// ── Tables ──────────────────────────────────────────────────────────────

/// A table's column heading (dim, small, bold), as the plan table paints.
pub(crate) fn col_head(text: impl Into<String>) -> RichText {
    RichText::new(text.into()).size(font::CAPTION).strong().color(theme::TEXT_DIM)
}

// ── Side-column panels ──────────────────────────────────────────────────

/// The frame every panel of the right column (and the Properties window)
/// is drawn in.
pub(crate) fn frame() -> egui::Frame {
    theme::card_frame()
}

/// A panel's heading text.
pub(crate) fn heading(title: impl Into<String>) -> RichText {
    RichText::new(title.into()).size(font::HEADING).strong().color(theme::PRIMARY)
}

/// One part of the right column in its own framed panel, with a heading
/// that opens and closes it. The open state is kept in egui's memory for
/// the session, per `id`; every section starts open. `badge` (a count, a
/// state) follows the heading in plain text.
pub(crate) fn section<R>(ui: &mut egui::Ui, id: &str, title: &str, badge: &str, body: impl FnOnce(&mut egui::Ui) -> R) -> Option<R> {
    ui.add_space(space::MD);
    frame()
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let key = egui::Id::new(("composer-section", id));
            let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), key, true);
            let open = state.is_open();
            let mut text = egui::text::LayoutJob::default();
            RichText::new(title).size(font::HEADING).strong().color(theme::PRIMARY).append_to(
                &mut text,
                ui.style(),
                egui::FontSelection::Default,
                egui::Align::Center,
            );
            if !badge.is_empty() {
                RichText::new(format!("  {badge}")).size(font::SMALL).color(theme::TEXT_DIM).append_to(
                    &mut text,
                    ui.style(),
                    egui::FontSelection::Default,
                    egui::Align::Center,
                );
            }
            let header = fold_button(ui, open, text, theme::PRIMARY, ui.available_width())
                .on_hover_text(if open { "Click to fold this section" } else { "Click to open this section" });
            let header = control::seen_value(header, &format!("Section: {title}"), Kind::Button, || open.to_string());
            if header.clicked() {
                state.toggle(ui);
            }
            state.store(ui.ctx());
            if !state.is_open() {
                return None;
            }
            ui.separator();
            Some(body(ui))
        })
        .inner
}

/// A small heading inside a section ("Edit points & links").
pub(crate) fn sub_heading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(space::XS);
    ui.label(RichText::new(text).size(font::LABEL).strong().color(theme::TEXT));
}

/// A dim hint line.
pub(crate) fn hint(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).size(font::CAPTION).color(theme::TEXT_DIM));
}

/// One button of an [`even_buttons`] grid.
pub(crate) struct Cell<'a> {
    pub label: &'a str,
    /// The control name drive scripts press it by.
    pub name: String,
    pub hover: &'a str,
    pub enabled: bool,
    /// `Some` for a tool (drawn selected or not), `None` for an action.
    pub selected: Option<bool>,
}

/// Columns of `min_width` buttons that fit across the row (2 to 4).
fn columns(ui: &egui::Ui, min_width: f32) -> usize {
    let gap = ui.spacing().item_spacing.x;
    (((ui.available_width() + gap) / (min_width + gap)).floor() as usize).clamp(2, 4)
}

/// An even grid of same-width buttons; returns the clicked one's index.
pub(crate) fn even_buttons(ui: &mut egui::Ui, min_width: f32, cells: &[Cell]) -> Option<usize> {
    let cols = columns(ui, min_width);
    let gap = ui.spacing().item_spacing.x;
    let width = ((ui.available_width() - gap * (cols - 1) as f32) / cols as f32).floor();
    let height = ui.spacing().interact_size.y + 2.0;
    let mut clicked = None;
    for (row, chunk) in cells.chunks(cols).enumerate() {
        ui.horizontal(|ui| {
            for (k, cell) in chunk.iter().enumerate() {
                let button = match cell.selected {
                    Some(on) => egui::Button::selectable(on, cell.label),
                    None => egui::Button::new(cell.label),
                }
                .truncate();
                let mut response = ui.add_enabled_ui(cell.enabled, |ui| ui.add_sized([width, height], button)).inner;
                if !cell.hover.is_empty() {
                    response = response.on_hover_text(cell.hover);
                }
                if response.named(&cell.name).clicked() {
                    clicked = Some(row * cols + k);
                }
            }
        });
    }
    clicked
}

/// A table row: `name` in a first column `name_width` wide (truncated, the
/// whole name on hover), then `rest` laid out right to left from the row's
/// right edge, so its action buttons are always inside the panel. `rest`
/// adds the actions first and its fill-the-gap widget (a value box) last.
pub(crate) fn table_row<R>(ui: &mut egui::Ui, name: &str, name_width: f32, rest: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        let height = ui.spacing().interact_size.y;
        ui.allocate_ui_with_layout(egui::vec2(name_width, height), Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_width(name_width);
            ui.add(egui::Label::new(RichText::new(name).monospace().size(font::SMALL)).truncate()).on_hover_text(name);
        });
        ui.with_layout(Layout::right_to_left(egui::Align::Center), rest).inner
    })
    .inner
}

/// The column headings of a [`table_row`] table: the name's, then the
/// others from the left of the rest.
pub(crate) fn table_header(ui: &mut egui::Ui, name: &str, name_width: f32, other: &str) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(egui::vec2(name_width, 14.0), Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_width(name_width);
            ui.label(RichText::new(name).size(font::CAPTION).strong().color(theme::TEXT_DIM));
        });
        ui.label(RichText::new(other).size(font::CAPTION).strong().color(theme::TEXT_DIM));
    });
}

/// The width a table's name column gets: a share of the row, within limits.
pub(crate) fn name_width(ui: &egui::Ui) -> f32 {
    (ui.available_width() * 0.36).clamp(48.0, 120.0)
}

/// A small icon button (Rename, Delete) for a table row, with its tooltip.
pub(crate) fn icon_button(ui: &mut egui::Ui, icon: &str, hover: &str, name: &str) -> bool {
    ui.add(egui::Button::new(RichText::new(icon).size(font::LABEL)).small()).on_hover_text(hover).named(name).clicked()
}

/// The pencil and bin of a table row.
pub(crate) const RENAME_ICON: &str = "\u{270F}";
pub(crate) const DELETE_ICON: &str = "\u{1F5D1}";

/// Where the item selected at `index` in `before` is in `after`, an Undo
/// or Redo later (hunt 5, answer 3c: the PI or PVI selection is kept when
/// the item still exists). The same count is the same items, one maybe
/// moved or changed: the index stays. Otherwise an item was added or taken
/// away: the selection follows the item `same` finds unchanged, and is
/// dropped when the selected one is gone.
pub(crate) fn same_item<T>(before: &[T], after: &[T], index: Option<usize>, same: impl Fn(&T, &T) -> bool) -> Option<usize> {
    let index = index?;
    if before.len() == after.len() {
        return (index < after.len()).then_some(index);
    }
    let was = before.get(index)?;
    after.iter().position(|item| same(was, item))
}

/// Give the text box `response` the keyboard with all of `text` selected,
/// so typing replaces it: a Rename box opens on the old name this way
/// (hunt 5, answer 3b: the cursor sat at the end and typing added to it).
/// Call it on the box's first frame only.
pub(crate) fn focus_selected(ui: &egui::Ui, response: &egui::Response, text: &str) {
    use egui::text::{CCursor, CCursorRange};
    response.request_focus();
    let mut state = egui::TextEdit::load_state(ui.ctx(), response.id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(text.chars().count()))));
    egui::TextEdit::store_state(ui.ctx(), response.id, state);
}

/// What the text box `id` has selected, as a char range: for the tests of
/// [`focus_selected`].
#[cfg(test)]
pub(crate) fn selected_chars(ctx: &egui::Context, id: egui::Id) -> Option<(usize, usize)> {
    let range = egui::TextEdit::load_state(ctx, id)?.cursor.char_range()?;
    let (a, b) = (range.primary.index.0, range.secondary.index.0);
    Some((a.min(b), a.max(b)))
}


#[cfg(test)]
mod tests {
    /// The selection follows its item across an Undo or Redo.
    #[test]
    fn same_item_follows_the_selection() {
        let same = |a: &i32, b: &i32| a == b;
        // Moved in place: the same index.
        assert_eq!(super::same_item(&[1, 2, 3], &[1, 5, 3], Some(1), same), Some(1));
        // One added before it, or taken away before it: it is found.
        assert_eq!(super::same_item(&[1, 2, 3], &[1, 9, 2, 3], Some(2), same), Some(3));
        assert_eq!(super::same_item(&[1, 2, 3], &[2, 3], Some(1), same), Some(0));
        // The selected one is gone: no selection.
        assert_eq!(super::same_item(&[1, 2, 3], &[1, 3], Some(1), same), None);
        assert_eq!(super::same_item(&[1, 2], &[1, 2], None, same), None);
    }

    /// One word for throwing edits away, in every window's toolbar:
    /// **Discard Edits** (not Revert, not a bare Discard). The asks about
    /// unsaved edits keep their own buttons.
    #[test]
    fn toolbars_say_discard_edits() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap();
            for old in [concat!("Button::new(\"Rev", "ert\")"), concat!("Button::new(\"Disc", "ard\")")] {
                assert!(!text.contains(old), "{} still has a toolbar button {old}", path.display());
            }
            found += text.matches(concat!("Button::new(\"Discard ", "Edits\")")).count();
        }
        assert!(found >= 2, "only {found} Discard Edits buttons found");
    }

    /// The text of every string and character literal in `source`, with its
    /// escapes read. Comments are skipped, and so is everything from the
    /// file's test module on (its strings are never drawn).
    fn literals(source: &str) -> Vec<String> {
        let source = source.split("#[cfg(test)]\nmod tests").next().unwrap();
        let c: Vec<char> = source.chars().collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i < c.len() {
            let next = c.get(i + 1).copied();
            match c[i] {
                '/' if next == Some('/') => {
                    while i < c.len() && c[i] != '\n' {
                        i += 1;
                    }
                }
                '/' if next == Some('*') => {
                    i += 2;
                    while i + 1 < c.len() && !(c[i] == '*' && c[i + 1] == '/') {
                        i += 1;
                    }
                    i += 2;
                }
                'r' if (next == Some('"') || next == Some('#')) && !(i > 0 && (c[i - 1].is_alphanumeric() || c[i - 1] == '_')) => {
                    let mut j = i + 1;
                    while c.get(j) == Some(&'#') {
                        j += 1;
                    }
                    if c.get(j) != Some(&'"') {
                        i += 1;
                        continue;
                    }
                    let hashes = j - i - 1;
                    let mut text = String::new();
                    j += 1;
                    while j < c.len() && !(c[j] == '"' && (1..=hashes).all(|k| c.get(j + k) == Some(&'#'))) {
                        text.push(c[j]);
                        j += 1;
                    }
                    out.push(text);
                    i = j + 1 + hashes;
                }
                quote @ ('"' | '\'') => {
                    // A lifetime ('a, 'static) is not a character literal.
                    if quote == '\'' && next != Some('\\') && c.get(i + 2) != Some(&'\'') {
                        i += 1;
                        continue;
                    }
                    let mut text = String::new();
                    let mut j = i + 1;
                    while j < c.len() && c[j] != quote {
                        if c[j] == '\\' {
                            j += 1;
                            if c[j] == 'u' {
                                let end = (j..c.len()).find(|&k| c[k] == '}').unwrap();
                                let hex: String = c[j + 2..end].iter().collect();
                                text.push(char::from_u32(u32::from_str_radix(&hex, 16).unwrap()).unwrap());
                                j = end;
                            }
                            // Every other escape is ASCII; the test ignores those.
                        } else {
                            text.push(c[j]);
                        }
                        j += 1;
                    }
                    out.push(text);
                    i = j + 1;
                }
                _ => i += 1,
            }
        }
        out
    }

    /// Whether the fonts of `family` draw `ch` as itself: its glyph is not
    /// the box they draw for a character no font has. (egui's own
    /// `has_glyph` answers no for every character of the font that holds
    /// the box, so it cannot be asked.)
    fn has_glyph(ctx: &eframe::egui::Context, family: eframe::egui::FontFamily, ch: char) -> bool {
        use eframe::egui;
        let uv = |ch: char| {
            let galley = ctx.fonts_mut(|f| f.layout_no_wrap(ch.to_string(), egui::FontId::new(14.0, family.clone()), egui::Color32::WHITE));
            let glyph = &galley.rows[0].glyphs[0];
            (glyph.uv_rect.min, glyph.uv_rect.max)
        };
        // U+0378 is unassigned: no font has it.
        uv(ch) != uv('\u{378}')
    }

    #[test]
    fn has_glyph_tells_a_drawn_character_from_the_empty_box() {
        use eframe::egui;
        let ctx = egui::Context::default();
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            for ch in ['…', '·', '°', '◀', '▶', '✏'] {
                assert!(has_glyph(&ctx, family.clone(), ch), "{ch} in {family:?}");
            }
        }
        // The two that drew as a box on 2026-11-29 (a button's text is proportional).
        for ch in ['\u{25BE}', '\u{25B8}'] {
            assert!(!has_glyph(&ctx, egui::FontFamily::Proportional, ch), "U+{:04X}", ch as u32);
        }
    }

    #[test]
    fn literals_reads_strings_escapes_and_raw_strings_and_skips_comments() {
        let source = "// a \"comment\" ▾\nlet a = \"Open \\u{25BE}\"; /* \"x\" */ let b: &'static str = r#\"raw \"é\"\"#; let c = '▸'; let d = '\\'';\n#[cfg(test)]\nmod tests { \"☐\" }";
        assert_eq!(literals(source), ["Open \u{25BE}", "raw \"é\"", "\u{25B8}", ""]);
    }

    /// Every character the windows can draw has a glyph in the fonts they
    /// load (2026-11-29: "Open ▾", "More ▾" and the fold arrows drew as an
    /// empty box in every window). An arrow or icon the fonts lack is
    /// painted as a shape ([`paint_arrow`](super::paint_arrow)).
    #[test]
    fn every_character_of_the_ui_strings_has_a_glyph() {
        use eframe::egui;
        let ctx = egui::Context::default();
        // What `main` sets up: the theme changes no fonts, so these are the
        // window's own.
        crate::theme::apply(&ctx);
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut missing = std::collections::BTreeMap::<char, String>::new();
        let mut seen = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if !name.ends_with(".rs") || name.ends_with("_tests.rs") || name.ends_with("_test.rs") {
                continue;
            }
            for text in literals(&std::fs::read_to_string(&path).unwrap()) {
                for ch in text.chars().filter(|ch| !ch.is_ascii()) {
                    seen += 1;
                    let lacks: Vec<&str> = [("proportional", egui::FontFamily::Proportional), ("monospace", egui::FontFamily::Monospace)]
                        .into_iter()
                        .filter(|(_, family)| !has_glyph(&ctx, family.clone(), ch))
                        .map(|(name, _)| name)
                        .collect();
                    if !lacks.is_empty() {
                        missing.entry(ch).or_insert_with(|| format!("{name}: {text:?} (not in the {} font)", lacks.join(" or ")));
                    }
                }
            }
        }
        assert!(seen > 50, "only {seen} non-ASCII characters found: the scan is broken");
        let list: Vec<String> = missing.iter().map(|(ch, at)| format!("U+{:04X} {ch} in {at}", *ch as u32)).collect();
        assert!(list.is_empty(), "no glyph in the window's fonts (paint it, or use one they have):\n{}", list.join("\n"));
    }

    /// The menu and fold arrows are painted: the button's text is the bare
    /// word, and each still draws and answers by its name.
    #[test]
    fn menu_and_fold_buttons_draw_with_a_painted_arrow() {
        use crate::control::{self, Kind};
        use eframe::egui;
        control::enable_registry();
        let ctx = egui::Context::default();
        let mut sizes = Vec::new();
        for _ in 0..2 {
            control::frame_start();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.horizontal(|ui| {
                    let plain = ui.button("More").rect.width();
                    let menu = super::arrow_menu(ui, "More", |_| ());
                    sizes = vec![plain, menu.response.rect.width()];
                    control::seen(menu.response, "More", Kind::Button);
                });
                let fold = super::fold_button(ui, true, "Pieces", crate::theme::PRIMARY, 200.0);
                sizes.push(fold.rect.width());
            });
            output.textures_delta.clear();
        }
        assert!(sizes[1] > sizes[0] + super::ARROW, "the menu button leaves room for its arrow: {sizes:?}");
        assert!(sizes[2] >= 200.0, "the fold heading spans its width: {sizes:?}");
    }
}
