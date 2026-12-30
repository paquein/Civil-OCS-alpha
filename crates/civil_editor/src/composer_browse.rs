//! Browse Subassemblies (user, 2026-11-25): every library subassembly as a
//! picture in a large window, in groups, with a filter and a preview. Place
//! closes the window and the view waits for a click on a ring, the way
//! Civil 3D's tool palette works: pick the subassembly, then click where it
//! attaches. Shift-click places it again; Esc stops placing.
//!
//! The side panel's Add piece list still adds and drags as before.

use super::*;

/// The size of one picture in the grid.
const TILE: egui::Vec2 = egui::vec2(136.0, 100.0);
/// The picture inside a tile, above its name.
const TILE_THUMB: egui::Vec2 = egui::vec2(124.0, 62.0);
/// The preview picture beside the grid.
const PREVIEW: egui::Vec2 = egui::vec2(264.0, 132.0);
/// The width of the preview column.
const PREVIEW_WIDTH: f32 = 280.0;

/// The groups the window lists, each with the words (English and Spanish)
/// that put a subassembly in it, in this order: the first group with a
/// word in the name wins, so "Curb_Gutter_Section_Without_Walk" is a curb.
/// A name with none of the words is under Other.
pub(super) const GROUPS: [(&str, &[&str]); 7] = [
    ("Curbs and gutters", &["curb", "gutter", "cg", "bordillo", "cordon", "sardinel", "solera"]),
    ("Sidewalks", &["walk", "_fp", "fp_", "footpath", "path", "acera", "vereda", "anden", "banqueta"]),
    ("Lanes", &["lane", "carril", "calle", "calzada", "ampliacion", "widen", "pave", "paviment", "road"]),
    ("Shoulders", &["shoulder", "berma", "hombro", "arcen", "acotamiento"]),
    ("Ditches and channels", &["ditch", "swale", "channel", "cuneta", "zanja", "canal"]),
    ("Daylight and slopes", &["daylight", "slope", "talud", "cut", "fill", "corte", "relleno", "terraplen"]),
    ("Verges and grass", &["verge", "grass", "grama", "cesped", "jardin", "median", "parterre"]),
];

/// The heading for names no group's word matches.
pub(super) const OTHER: &str = "Other";

/// The group `name` is listed under.
pub(super) fn group_of(name: &str) -> &'static str {
    let lower = name.to_lowercase();
    GROUPS.iter().find(|(_, words)| words.iter().any(|w| lower.contains(w))).map_or(OTHER, |(g, _)| g)
}

/// The window's state while it is open.
#[derive(Debug, Default)]
pub(super) struct BrowseState {
    filter: String,
    /// The subassembly clicked last: the preview shows it, Place takes it.
    selected: Option<String>,
}

/// `names` that pass `filter` (case ignored), grouped in [`GROUPS`] order
/// with Other last; empty groups are left out.
pub(super) fn grouped<'a>(names: &'a [String], filter: &str) -> Vec<(&'static str, Vec<&'a str>)> {
    let filter = filter.trim().to_lowercase();
    let shown: Vec<&str> = names.iter().map(String::as_str).filter(|n| filter.is_empty() || n.to_lowercase().contains(&filter)).collect();
    GROUPS
        .iter()
        .map(|(g, _)| *g)
        .chain([OTHER])
        .map(|g| (g, shown.iter().copied().filter(|n| group_of(n) == g).collect::<Vec<_>>()))
        .filter(|(_, n)| !n.is_empty())
        .collect()
}

/// `name` cut to `chars` letters with an ellipsis, for a tile.
fn short(name: &str, chars: usize) -> String {
    if name.chars().count() <= chars {
        name.to_owned()
    } else {
        format!("{}…", name.chars().take(chars.saturating_sub(1)).collect::<String>())
    }
}

impl ComposerApp {
    /// Browse subassemblies…: open the window (from the Add piece section).
    pub(super) fn assembly_browse_open(&mut self) {
        if self.assembly.browse.is_none() {
            self.assembly.browse = Some(BrowseState::default());
        }
        self.assembly.placing = None;
    }

    /// Whether a picked subassembly waits for a click on a ring.
    pub(crate) fn assembly_placing(&self) -> Option<&str> {
        self.assembly.placing.as_deref()
    }

    /// Place: close the window; the view waits for a click on a ring.
    pub(super) fn assembly_start_placing(&mut self, name: &str) {
        self.assembly.browse = None;
        self.assembly.placing = Some(name.to_owned());
        self.assembly.selected = None;
        self.status = Some(Status::info(format!("Click a ring in the view to attach '{name}' there. Shift-click to place it again; Esc stops.")));
    }

    /// Esc, or the window closed: stop placing.
    pub(super) fn assembly_stop_placing(&mut self) {
        if let Some(name) = self.assembly.placing.take() {
            self.status = Some(Status::info(format!("Stopped placing '{name}'.")));
        }
    }

    /// The window, drawn over everything while it is open.
    pub(crate) fn assembly_browse_window(&mut self, ctx: &egui::Context) {
        let Some(mut b) = self.assembly.browse.take() else { return };
        // Esc closes it (not while the filter box has the keys).
        if !ctx.egui_wants_keyboard_input() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            return;
        }
        let names: Vec<String> = self.entries.iter().map(|e| e.label.clone()).collect();
        for n in &names {
            self.assembly.thumbs.entry(n.clone()).or_insert_with(|| looks::thumb(n, &self.assembly.subs, &self.codes));
        }
        let assembly_open = self.assembly.open.is_some();
        let (thumbs, subs) = (&self.assembly.thumbs, &self.assembly.subs);
        let mut open = true;
        let mut close = false;
        let mut place: Option<String> = None;
        let mut add_next: Option<String> = None;
        let screen = ctx.content_rect();
        egui::Window::new("Browse Subassemblies")
            .id(egui::Id::new("composer-browse"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([screen.width().min(900.0) * 0.95, screen.height().min(640.0) * 0.9])
            .pivot(Align2::CENTER_CENTER)
            .default_pos(screen.center())
            .show(ctx, |ui| {
                let groups = grouped(&names, &b.filter);
                let shown: usize = groups.iter().map(|(_, n)| n.len()).sum();
                ui.horizontal(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut b.filter).hint_text("Filter by name").desired_width(260.0));
                    control::seen_value(r, "Browse filter", Kind::Field, || b.filter.clone());
                    let count = if shown == names.len() { format!("{} {}", names.len(), civil_engine::format::one_or(names.len(), "subassembly", "subassemblies")) } else { format!("{shown} of {} shown", names.len()) };
                    ui.label(RichText::new(count).size(theme::font::SMALL).color(theme::TEXT_DIM));
                });
                ui.add_space(theme::space::SM);
                // The buttons stay at the bottom; the grid takes the rest.
                let body = (ui.available_height() - 44.0).max(160.0);
                ui.horizontal_top(|ui| {
                    let grid_width = (ui.available_width() - PREVIEW_WIDTH - theme::space::LG).max(TILE.x + 16.0);
                    ui.vertical(|ui| {
                        ui.set_width(grid_width);
                        egui::ScrollArea::vertical().id_salt("composer-browse-grid").max_height(body).auto_shrink([false, false]).show(ui, |ui| {
                            if names.is_empty() {
                                section::hint(ui, "No subassemblies in the library.");
                            } else if groups.is_empty() {
                                section::hint(ui, "No name matches the filter.");
                            }
                            for (group, members) in &groups {
                                ui.label(RichText::new(format!("{group}  ({})", members.len())).size(theme::font::LABEL).strong().color(theme::TEXT_STRONG));
                                ui.add_space(theme::space::XS);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(theme::space::SM, theme::space::SM);
                                    for name in members {
                                        let on = b.selected.as_deref() == Some(*name);
                                        let (rect, tile) = ui.allocate_exact_size(TILE, Sense::click());
                                        let fill = if on { theme::PRIMARY_FILL } else if tile.hovered() { theme::HOVER } else { theme::RAISED };
                                        ui.painter().rect_filled(rect, 4.0, fill);
                                        if on {
                                            ui.painter().rect_stroke(rect, 4.0, egui::Stroke::new(1.5, theme::PRIMARY), egui::StrokeKind::Inside);
                                        }
                                        let pic = egui::Rect::from_min_size(rect.min + egui::vec2((TILE.x - TILE_THUMB.x) / 2.0, 6.0), TILE_THUMB);
                                        ui.painter().rect_filled(pic, 3.0, theme::CANVAS);
                                        match thumbs.get(*name).and_then(Option::as_ref) {
                                            Some(t) => looks::paint_thumb(&ui.painter().with_clip_rect(pic), pic, t),
                                            None => {
                                                ui.painter().text(pic.center(), Align2::CENTER_CENTER, "no picture", FontId::proportional(theme::font::SMALL), theme::TEXT_DIM);
                                            }
                                        }
                                        ui.painter().text(
                                            egui::pos2(rect.center().x, rect.max.y - 8.0),
                                            Align2::CENTER_BOTTOM,
                                            short(name, 18),
                                            FontId::proportional(theme::font::SMALL),
                                            if on { theme::TEXT_STRONG } else { theme::TEXT },
                                        );
                                        let tile = tile.named(&format!("Browse: {name}")).on_hover_text(format!("{name}\nClick: preview. Double-click: place it in the assembly."));
                                        if tile.clicked() {
                                            b.selected = Some((*name).to_owned());
                                        }
                                        if tile.double_clicked() && assembly_open {
                                            place = Some((*name).to_owned());
                                        }
                                    }
                                });
                                ui.add_space(theme::space::LG);
                            }
                        });
                    });
                    ui.add_space(theme::space::LG);
                    ui.vertical(|ui| {
                        ui.set_width(PREVIEW_WIDTH);
                        let Some(name) = b.selected.clone() else {
                            section::hint(ui, "Click a picture to see it here.");
                            return;
                        };
                        let (pic, _) = ui.allocate_exact_size(PREVIEW, Sense::hover());
                        ui.painter().rect_filled(pic, 4.0, theme::CANVAS);
                        if let Some(t) = thumbs.get(&name).and_then(Option::as_ref) {
                            looks::paint_thumb(&ui.painter().with_clip_rect(pic), pic.shrink(6.0), t);
                        }
                        ui.add_space(theme::space::SM);
                        ui.add(egui::Label::new(RichText::new(&name).size(theme::font::BODY).strong()).wrap());
                        ui.label(RichText::new(group_of(&name)).size(theme::font::SMALL).color(theme::TEXT_DIM));
                        if let Some(sub) = find_subassembly(subs, &name) {
                            ui.label(RichText::new(format!("Side: {}", side_label(Some(sub.side)))).size(theme::font::SMALL));
                            if !sub.parameters.is_empty() {
                                ui.add_space(theme::space::XS);
                                egui::ScrollArea::vertical().id_salt("composer-browse-params").max_height((body - PREVIEW.y - 90.0).max(60.0)).show(ui, |ui| {
                                    for p in &sub.parameters {
                                        ui.label(RichText::new(format!("{}  {}", p.name, p.value)).monospace().size(theme::font::SMALL).color(theme::TEXT));
                                    }
                                });
                            }
                        }
                    });
                });
                ui.add_space(theme::space::SM);
                ui.horizontal(|ui| {
                    let chosen = b.selected.clone();
                    let can = chosen.is_some() && assembly_open;
                    if ui.add_enabled(can, ui_kit::primary_button("Place in Assembly")).named("Browse: Place in Assembly").on_hover_text("Close this window, then click a ring in the view to attach it there.").clicked() {
                        place = chosen.clone();
                    }
                    if ui.add_enabled(can, egui::Button::new("Add as Next Piece")).named("Browse: Add as Next Piece").on_hover_text("Add it after the last piece, as the Add piece list does; the window stays open.").clicked() {
                        add_next = chosen.clone();
                    }
                    if ui.button("Close").named("Browse: Close").clicked() {
                        close = true;
                    }
                    if !assembly_open {
                        ui.label(RichText::new("Open or start an assembly to place pieces.").size(theme::font::SMALL).color(theme::TEXT_DIM));
                    }
                });
            });
        if !open || close {
            return;
        }
        if let Some(name) = place {
            self.assembly_start_placing(&name);
            return;
        }
        self.assembly.browse = Some(b);
        if let Some(name) = add_next {
            self.assembly_add_piece(name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::test_support::TempDir;

    /// The starter library, opened on its Sample assembly (lane and curb).
    fn starter_app() -> (TempDir, ComposerApp) {
        let dir = TempDir::new("composer-browse");
        let mut app = ComposerApp::assemble(dir.join("civil-library"), None);
        let file = app.library.join(ASSEMBLIES).join("Sample.json");
        app.assembly_open(&file);
        (dir, app)
    }

    fn screen() -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(900.0, 600.0))
    }

    /// One frame of the view and the window with `events`.
    fn frame(app: &mut ComposerApp, ctx: &egui::Context, events: Vec<egui::Event>) {
        let input = egui::RawInput { screen_rect: Some(screen()), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            let r = ui.max_rect();
            app.assembly_canvas(ui, r);
            let c = ui.ctx().clone();
            app.assembly_browse_window(&c);
        });
        out.textures_delta.clear();
    }

    fn click(at: egui::Pos2, modifiers: egui::Modifiers) -> [Vec<egui::Event>; 2] {
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers };
        [vec![egui::Event::ModifiersChanged(modifiers), egui::Event::PointerMoved(at), button(true)], vec![button(false)]]
    }

    /// Browse, Place, then a click on a ring attaches the piece there and
    /// ends placing; Shift-click places again; a click off every ring only
    /// says what to do; Esc stops.
    #[test]
    fn a_placed_subassembly_attaches_where_the_ring_is_clicked() {
        let (_dir, mut app) = starter_app();
        let ctx = egui::Context::default();
        app.assembly_browse_open();
        assert!(app.assembly.browse.is_some());
        frame(&mut app, &ctx, Vec::new());
        assert!(app.assembly.browse.is_some(), "the window stays open");
        let pieces = |app: &ComposerApp| app.assembly.open.as_ref().unwrap().assembly.pieces.len();
        let before = pieces(&app);
        app.assembly_start_placing("Lane");
        assert!(app.assembly.browse.is_none(), "Place closes the window");
        assert_eq!(app.assembly_placing(), Some("Lane"));
        frame(&mut app, &ctx, Vec::new());
        // The curb's back, on screen.
        app.assembly.ensure_section(&app.codes);
        let Some(Ok(placed)) = app.assembly.section.clone() else { panic!("placed") };
        let (x, y) = placed.get("CurbTopBack_R").expect("the curb's back");
        let at = app.assembly.camera.world_to_screen(Point::new(y, x), screen());
        // Off every ring: nothing added, still placing.
        for events in click(at + egui::vec2(0.0, 200.0), egui::Modifiers::NONE) {
            frame(&mut app, &ctx, events);
        }
        assert_eq!(pieces(&app), before);
        assert_eq!(app.assembly_placing(), Some("Lane"), "a miss keeps placing");
        // Shift-click on the ring: added, and placing goes on.
        for events in click(at, egui::Modifiers::SHIFT) {
            frame(&mut app, &ctx, events);
        }
        assert_eq!(pieces(&app), before + 1, "{:?}", app.status);
        let added = app.assembly.open.as_ref().unwrap().assembly.pieces.iter().find(|p| p.subassembly == "Lane" && p.attach.as_deref() == Some("CurbTopBack_R"));
        assert!(added.is_some(), "the lane hangs on the curb's back: {:?}", app.assembly.open.as_ref().unwrap().assembly.pieces);
        assert_eq!(app.assembly_placing(), Some("Lane"), "Shift keeps placing");
        // Esc stops.
        let esc = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        frame(&mut app, &ctx, vec![esc]);
        assert_eq!(app.assembly_placing(), None);
    }

    #[test]
    fn the_library_names_fall_into_groups_in_order() {
        for (name, group) in [
            ("Lane", "Lanes"),
            ("Single_Lane_Left", "Lanes"),
            ("CALLE-MOD1", "Lanes"),
            ("Ampliacion1", "Lanes"),
            ("Curb", "Curbs and gutters"),
            ("R4A_Curb_Gutter_Section_Without_Walk_Lip_Curb_Extension_Right", "Curbs and gutters"),
            ("R7_Monolithic_120_WCG_Right", "Curbs and gutters"),
            ("R7_Mono_FP", "Sidewalks"),
            ("Grama1", "Verges and grass"),
            ("BasicSideSlopeCutDitch", "Ditches and channels"),
            ("Daylight_General", "Daylight and slopes"),
            ("Construccion", OTHER),
        ] {
            assert_eq!(group_of(name), group, "{name}");
        }
    }

    #[test]
    fn the_filter_keeps_group_order_and_drops_empty_groups() {
        let names: Vec<String> = ["Lane", "Curb", "Construccion", "Single_Lane_Left", "Grama1"].map(String::from).to_vec();
        let all = grouped(&names, "");
        let heads: Vec<&str> = all.iter().map(|(g, _)| *g).collect();
        assert_eq!(heads, ["Curbs and gutters", "Lanes", "Verges and grass", OTHER]);
        assert_eq!(all[1].1, ["Lane", "Single_Lane_Left"]);
        let lane = grouped(&names, " LANE ");
        assert_eq!(lane.len(), 1);
        assert_eq!(lane[0], ("Lanes", vec!["Lane", "Single_Lane_Left"]));
        assert!(grouped(&names, "zzz").is_empty());
        assert_eq!(short("R4A_Curb_Gutter_Section", 10), "R4A_Curb_…");
        assert_eq!(short("Lane", 10), "Lane");
    }
}
