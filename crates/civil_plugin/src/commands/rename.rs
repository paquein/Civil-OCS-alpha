//! Rename commands for profiles, surfaces and corridors (the alignment's is
//! `RD_ALIGNRENAME`): `RD_PROFRENAME`, `RD_SURFRENAME`, `RD_CORRIDORRENAME`.
//! The project side is in `project/rename.rs`; these read the names, ask
//! for them in a dialog when typed bare, and fix up what is drawn.

use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Profile,
    Surface,
    Corridor,
}

impl Kind {
    fn command(self) -> &'static str {
        match self {
            Kind::Profile => "RD_PROFRENAME",
            Kind::Surface => "RD_SURFRENAME",
            Kind::Corridor => "RD_CORRIDORRENAME",
        }
    }
    fn noun(self) -> &'static str {
        match self {
            Kind::Profile => "profile",
            Kind::Surface => "surface",
            Kind::Corridor => "corridor",
        }
    }
}

/// Why `new` can't be a new name, if it can't: it names files (no leading
/// '.', no '/' or '\'), and the command line reads '=' as the split, a
/// leading '#' as a pick and '*' as all.
fn check_new_name(kind: Kind, new: &str) -> Result<(), String> {
    let noun = kind.noun();
    if project::validate_name(new).is_err() {
        return Err(format!("'{new}' can't be a {noun} name: it can't start with '.' or hold '/' or '\\'"));
    }
    if new.contains('=') || new.starts_with('#') || new == "*" {
        return Err(format!("'{new}' can't be a {noun} name: no '=', no leading '#', not '*'"));
    }
    Ok(())
}

/// `<old> = <new>`, split at the first `=` and trimmed; both non-empty.
fn rename_args(args: &str) -> Option<(&str, &str)> {
    args.split_once('=').map(|(a, b)| (a.trim(), b.trim())).filter(|(a, b)| !a.is_empty() && !b.is_empty())
}

fn usage(kind: Kind) -> String {
    match kind {
        Kind::Profile => "Usage: RD_PROFRENAME [<alignment>/]<profile> = <new name>".into(),
        _ => format!("Usage: {} <{}> = <new name>", kind.command(), kind.noun()),
    }
}

/// `RD_PROFRENAME [<alignment>/]<profile> = <new name>`: rename a design or
/// surface profile with what names it (see `Project::rename_profile`), and
/// redraw the profile views that show it.
pub fn prof_rename(host: &mut dyn HostApi, args: &str) {
    run(host, Kind::Profile, args);
}

/// `RD_SURFRENAME <surface> = <new name>`: rename a surface with what names
/// it (see `Project::rename_surface`), and redraw it.
pub fn surf_rename(host: &mut dyn HostApi, args: &str) {
    run(host, Kind::Surface, args);
}

/// `RD_CORRIDORRENAME <corridor> = <new name>`: rename a corridor with what
/// names it (see `Project::rename_corridor`); what is drawn keeps its place.
pub fn corridor_rename(host: &mut dyn HostApi, args: &str) {
    run(host, Kind::Corridor, args);
}

fn run(host: &mut dyn HostApi, kind: Kind, args: &str) {
    report(host, |host| {
        let args = args.trim();
        if args.is_empty() {
            let p = project::current(host)?;
            let items = items_of(&p, kind);
            if items.is_empty() {
                return Err(format!("There are no {}s in the project to rename.", kind.noun()));
            }
            host.start_interactive(crate::commands::polished(Box::new(RenameDialog::new(kind, items))));
            return Ok(());
        }
        let (old, new) = rename_args(args).ok_or_else(|| usage(kind))?;
        // Before anything is looked up or moved: the name becomes a file name.
        check_new_name(kind, new)?;
        let p = project::current(host)?;
        match kind {
            Kind::Profile => rename_profile(host, &p, old, new),
            Kind::Surface => rename_surface(host, &p, old, new),
            Kind::Corridor => rename_corridor(host, &p, old, new),
        }
    });
}

fn rename_profile(host: &mut dyn HostApi, p: &Project, old: &str, new: &str) -> Result<(), String> {
    let (align, name) = match old.split_once('/') {
        Some((a, n)) => (Some(alignment_arg(host, a.trim())?), n.trim().to_owned()),
        None => (None, old.to_owned()),
    };
    let pr = find_profile(p, &name, align.as_deref())?;
    let (al, old) = (pr.alignment.clone(), pr.name.clone());
    p.rename_profile(&al, &old, new)?;
    host.push_undo(&undo_cmd("RD_PROFRENAME"));
    // The views of the alignment, and the views that mark it as a crossing,
    // name its profiles in their bands and labels.
    let views: Vec<_> = p
        .profile_views()
        .into_iter()
        .filter(|v| v.alignment.eq_ignore_ascii_case(&al) || v.crossings.iter().any(|c| c.alignment.eq_ignore_ascii_case(&al)))
        .collect();
    redraw_views(host, p, &views)?;
    host.bump_geometry();
    host.set_dirty();
    host.push_info(&format!("Civil-OCS: renamed profile '{old}' of '{al}' to '{new}'."));
    Ok(())
}

/// Redraw the mass haul views drawn here that `pick` selects, after a
/// rename rewrote their records; one that can't be redrawn keeps its
/// drawing and says why.
pub(super) fn redraw_mass_hauls_of(host: &mut dyn HostApi, p: &Project, pick: impl Fn(&crate::masshaul::MassHaulView) -> bool) {
    let (_, failed) = super::mass_haul::redraw_mass_hauls(host, p, pick);
    for f in failed {
        host.push_output(&format!("  {f} not redrawn"));
    }
}

/// Redraw the volume tables drawn here that `pick` selects, after a rename
/// rewrote their records (their title names the corridor, the group and
/// the surface); one that can't be redrawn keeps its drawing and says why.
pub(super) fn redraw_volume_tables_of(host: &mut dyn HostApi, p: &Project, pick: impl Fn(&crate::sview::VolumeTable) -> bool) {
    let (_, failed) = super::sections::redraw_volume_tables(host, p, pick);
    for f in failed {
        host.push_output(&format!("  {f} not redrawn"));
    }
}

/// Draw again the views that are on the drawing now.
fn redraw_views(host: &mut dyn HostApi, p: &Project, views: &[crate::pview::ProfileView]) -> Result<(), String> {
    for v in views {
        if draw::erase_tagged(host, &crate::pview::PROFILE_LAYERS, &Tag::profile_view(&v.name)) > 0 {
            draw_profile_view(host, p, v)?;
        }
    }
    Ok(())
}

/// What a rename says of the report templates that followed it (`names`,
/// read before the rename): nothing when none names the object.
pub(super) fn templates_followed(names: &[String]) -> String {
    if names.is_empty() {
        String::new()
    } else {
        format!(" Report templates that name it now name it: {}.", names.join(", "))
    }
}

/// The report templates that name the `what` called `old`.
pub(super) fn templates_naming(p: &Project, what: civil_engine::report_creator::Named, old: &str) -> Vec<String> {
    civil_engine::report_creator::templates_renamed(&p.dir, what, old, old).into_iter().map(|(n, _)| n).collect()
}

fn rename_surface(host: &mut dyn HostApi, p: &Project, old: &str, new: &str) -> Result<(), String> {
    let old = p.surface(old)?.name;
    let templates = rename_surface_in(host, p, &old, new, Some("RD_SURFRENAME"))?;
    host.push_info(&format!("Civil-OCS: renamed surface '{old}' to '{new}'.{}", templates_followed(&templates)));
    Ok(())
}

/// Rename surface `old` (its stored name) to `new` in the project and in
/// the drawing, without the closing line. `undo` is the step the drawing
/// changes open; `None` when the caller's step is open (Rename Corridor
/// taking its surfaces along). Returns the report templates that named it.
fn rename_surface_in(host: &mut dyn HostApi, p: &Project, old: &str, new: &str, undo: Option<&str>) -> Result<Vec<String>, String> {
    let templates = templates_naming(p, civil_engine::report_creator::Named::Surface, old);
    p.rename_surface(old, new)?;
    if let Some(cmd) = undo {
        host.push_undo(&undo_cmd(cmd));
    }
    // What is drawn under the old name is drawn again under the new one.
    // (A surface rebuilt from the corridor or the points is not rebuilt.)
    let renamed = p.surface_stored(new)?;
    if draw::erase_tagged(host, &draw::SURFACE_LAYERS, &Tag::surface(&old)) > 0 {
        super::surface::draw_surface(host, p, &renamed);
    }
    // F2.3: its OUT OF DATE cue follows the name (the state file did).
    draw::retag(host, &[crate::stale_cue::LAYER_STALE], &Tag::surface(&old), &Tag::surface(new));
    // Surface profiles sampled from it show its name.
    let mut views = Vec::new();
    for a in p.alignments().into_iter().filter_map(|a| a.name) {
        let sampled = p.profiles(&a).iter().any(|q| matches!(&q.source, civil_engine::profile::Source::Surface { surface, .. } if surface.eq_ignore_ascii_case(new)));
        if sampled {
            views.extend(p.profile_views().into_iter().filter(|v| v.alignment.eq_ignore_ascii_case(&a)));
        }
    }
    redraw_views(host, p, &views)?;
    redraw_mass_hauls_of(host, p, |v| v.surface.eq_ignore_ascii_case(new));
    redraw_volume_tables_of(host, p, |t| t.surface.eq_ignore_ascii_case(new));
    host.bump_geometry();
    host.set_dirty();
    Ok(templates)
}

/// The name Corridor Surface gives a surface of corridor `corridor` when
/// none is typed: `<corridor> Top`, or `<corridor> <code>` for a link code.
fn default_corridor_surface_name(corridor: &str, code: Option<&str>) -> String {
    match code {
        Some(code) if !code.eq_ignore_ascii_case(civil_engine::corridor::TOP_CODE) => format!("{corridor} {code}"),
        _ => format!("{corridor} Top"),
    }
}

/// DEFAULT (leader, 2026-12-02; to reverse, drop the call in
/// `rename_corridor`): the surfaces of corridor `new` (just renamed from
/// `old`) that still carry the name Corridor Surface gave them (`<old>
/// Top`, `<old> <code>`) take the corridor's new name too. Before this the
/// next Corridor Surface made a second surface `<new> Top` beside `<old>
/// Top`. A surface the user named stays, and so does one whose new name is
/// taken. Returns the lines to add to the rename's closing message.
fn rename_default_corridor_surfaces(host: &mut dyn HostApi, p: &Project, old: &str, new: &str) -> Vec<String> {
    use civil_engine::surface::Definition;
    let mut said = Vec::new();
    for s in p.surfaces() {
        let Definition::Corridor { corridor, code, .. } = &s.definition else { continue };
        if !corridor.eq_ignore_ascii_case(new) || !s.name.eq_ignore_ascii_case(&default_corridor_surface_name(old, code.as_deref())) {
            continue;
        }
        let to = default_corridor_surface_name(new, code.as_deref());
        if to.eq_ignore_ascii_case(&s.name) {
            continue;
        }
        match rename_surface_in(host, p, &s.name, &to, None) {
            Ok(_) => said.push(format!(" Its surface '{}' is now '{to}'.", s.name)),
            Err(e) => said.push(format!(" Its surface '{}' keeps its name: {e}", s.name)),
        }
    }
    said
}

fn rename_corridor(host: &mut dyn HostApi, p: &Project, old: &str, new: &str) -> Result<(), String> {
    let list = p.corridors();
    let names: Vec<&str> = list.iter().map(|c| c.name.as_str()).collect();
    let i = find_named(&names, old).ok_or_else(|| format!("No corridor '{old}'"))?;
    let old = list[i].name.clone();
    // Read before the rename: the corridor's own display switches follow it.
    let mut styles = p.corridor_styles();
    let layers = crate::corrstyle::layers(&styles);
    let layers: Vec<&str> = layers.iter().map(String::as_str).collect();
    let templates = templates_naming(p, civil_engine::report_creator::Named::Corridor, &old);
    p.rename_corridor(&old, new)?;
    if styles.rename_corridor(&old, new) {
        if let Err(e) = p.save_corridor_styles(&styles) {
            host.push_output(&name_the_buttons(&format!("  The corridor's display switches (RD_CORRSTYLE) were not carried over: {e}")));
        }
    }
    host.push_undo(&undo_cmd("RD_CORRIDORRENAME"));
    // The sections and the ditch marks stay as they are, under the new name.
    draw::retag(host, &layers, &Tag::corridor(&old), &Tag::corridor(new));
    draw::retag(host, &[draw::LAYER_DITCH], &Tag::ditch_marks(&old), &Tag::ditch_marks(new));
    // F2.3: its OUT OF DATE cue follows the name (the state file did).
    draw::retag(host, &[crate::stale_cue::LAYER_STALE], &Tag::corridor(&old), &Tag::corridor(new));
    // Mass haul views name it in their title.
    redraw_mass_hauls_of(host, p, |v| v.corridor.eq_ignore_ascii_case(new));
    // Volume tables are tagged "<corridor>/<group>" and name it in their
    // title: retagged to the new name, then redrawn.
    let tables: Vec<_> = p.volume_tables().into_iter().filter(|t| t.corridor.eq_ignore_ascii_case(new)).collect();
    for t in &tables {
        let from = Tag::bare("VTABLE", &format!("{old}/{}", t.group));
        draw::retag(host, &[crate::sview::LAYER_TABLE], &from, &Tag::bare("VTABLE", &t.key()));
    }
    redraw_volume_tables_of(host, p, |t| t.corridor.eq_ignore_ascii_case(new));
    // Its surfaces still named for it (`<old> Top`) follow, in this step.
    let surfaces = rename_default_corridor_surfaces(host, p, &old, new).concat();
    host.bump_geometry();
    host.set_dirty();
    host.push_info(&format!("Civil-OCS: renamed corridor '{old}' to '{new}'.{surfaces}{}", templates_followed(&templates)));
    Ok(())
}

/// What a dialog can rename: the text shown, the text before `=` on the
/// dispatched line, the name as stored, and what it must not collide with
/// (the alignment, for a profile).
#[derive(Debug, Clone)]
struct Item {
    label: String,
    key: String,
    name: String,
    group: String,
}

fn items_of(p: &Project, kind: Kind) -> Vec<Item> {
    match kind {
        Kind::Profile => p
            .alignments()
            .into_iter()
            .filter_map(|a| a.name)
            .flat_map(|a| p.profiles(&a))
            .map(|q| Item { label: format!("{} ({})", q.name, q.alignment), key: format!("{}/{}", q.alignment, q.name), name: q.name, group: q.alignment })
            .collect(),
        Kind::Surface => p
            .surfaces()
            .into_iter()
            .filter(|s| !matches!(s.definition, civil_engine::surface::Definition::Grading { .. }))
            .map(|s| Item { label: s.name.clone(), key: s.name.clone(), name: s.name, group: String::new() })
            .collect(),
        Kind::Corridor => p.corridors().into_iter().map(|c| Item { label: c.name.clone(), key: c.name.clone(), name: c.name, group: String::new() }).collect(),
    }
}

/// The bare dialog: the item and its new name. OK dispatches the typed
/// form, which keeps spaces and `_` as typed (the line splits at the first
/// `=`). Empty, taken or unusable names reopen the dialog with the message
/// and the values. OK takes no pick.
struct RenameDialog {
    kind: Kind,
    items: Vec<Item>,
    chosen: usize,
    new_name: String,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
}

impl RenameDialog {
    fn new(kind: Kind, items: Vec<Item>) -> Self {
        // The name field opens with the current name to edit (user,
        // 2026-11-25: no name field opens blank).
        //
        // The object selected in the drawing is the one to rename (batch
        // 5): the list and the name field both open on it. For a profile
        // that is the selected profile line's, else the first profile of
        // the selected road, which is where the dialog rule puts the list.
        let selection = super::dialog_rules::selection();
        let named = |name: &Option<String>| name.as_ref().and_then(|n| items.iter().position(|i| i.name.eq_ignore_ascii_case(n)));
        let on_road = |i: &Item| selection.alignment.as_ref().is_some_and(|a| i.group.eq_ignore_ascii_case(a));
        let chosen = match kind {
            Kind::Surface => named(&selection.surface),
            Kind::Corridor => named(&selection.corridor),
            Kind::Profile => selection
                .profile
                .as_ref()
                .and_then(|q| items.iter().position(|i| i.name.eq_ignore_ascii_case(q) && on_road(i)))
                .or_else(|| items.iter().position(on_road)),
        }
        .unwrap_or(0);
        let new_name = items.get(chosen).map(|i| i.name.clone()).unwrap_or_default();
        Self { kind, items, chosen, new_name, error: None, closed: false }
    }

    fn dialog(&self) -> DialogDef {
        let noun = self.kind.noun();
        let mut label = noun.to_owned();
        label[..1].make_ascii_uppercase();
        let mut d = DialogDef::new(format!("Rename {}{}", noun[..1].to_uppercase(), &noun[1..])).width(380.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not renamed: {e}"), align_h: None });
        }
        d.with_control(DialogControl::Choice {
            id: "item".into(),
            label: format!("{label}:"),
            options: self.items.iter().map(|i| i.label.clone()).collect(),
            default_index: self.chosen,
        })
        .with_control(DialogControl::Text { id: "name".into(), label: "New name:".into(), default: self.new_name.clone() })
        .submit_label("Rename")
    }

    /// Keep the submitted values, then the line to dispatch for them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let was = self.items.get(self.chosen).map(|i| i.name.clone()).unwrap_or_default();
        if let Some(DialogValue::Choice { index, .. }) = values.get("item") {
            if *index < self.items.len() {
                self.chosen = *index;
            }
        }
        if let Some(DialogValue::Text(t)) = values.get("name") {
            self.new_name = t.trim().to_owned();
        }
        // Another one chosen and the name left as the first one's: the field
        // shows the chosen one's name to edit, and asks for the new name.
        if let Some(item) = self.items.get(self.chosen) {
            if self.new_name == was && item.name != was {
                self.new_name = item.name.clone();
                return Err(format!("type the new name for '{}'", item.name));
            }
        }
        let item = self.items.get(self.chosen).ok_or("nothing chosen")?;
        let (noun, new) = (self.kind.noun(), &self.new_name);
        if new.is_empty() {
            return Err("type a new name".into());
        }
        if item.key.contains('=') {
            return Err(format!("'{}' has '=' in its name, which the rename line can't carry", item.name));
        }
        if item.key.starts_with('#') {
            return Err(format!("'{}' starts with '#', which the rename line would read as a pick", item.name));
        }
        if self.kind == Kind::Profile && item.name.contains('/') {
            return Err(format!("'{}' has '/' in its name, which the rename line can't carry", item.name));
        }
        check_new_name(self.kind, new)?;
        if *new == item.name {
            return Err(format!("the {noun} is already called '{new}'"));
        }
        // A change of case alone renames the same one.
        let same_group = |i: &Item| i.group.eq_ignore_ascii_case(&item.group);
        if self.items.iter().enumerate().any(|(n, i)| n != self.chosen && same_group(i) && i.name.eq_ignore_ascii_case(new)) {
            return Err(format!("there is already a {noun} named '{new}'"));
        }
        Ok(format!("{} {} = {new}", self.kind.command(), item.key))
    }
}

impl InteractiveCommand for RenameDialog {
    /// Hunt (pattern 1): the name field follows the list. Another one
    /// chosen while the field still holds the first one's name: the field
    /// shows the chosen one's name to edit (it took an OK and a reopened
    /// dialog before). A name the user typed stays.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        use ocs_plugin_api::dialog::DialogActionResponse;
        let Some(i) = super::dialog_rules::changed_choice(&event, "item", self.items.len()).filter(|_| !self.closed) else {
            return DialogActionResponse::None;
        };
        let old = self.items[self.chosen].name.clone();
        self.chosen = i;
        let new = self.items[i].name.clone();
        super::dialog_rules::follow_name(&event, "name", &old, new, &mut self.new_name).map_or(DialogActionResponse::None, DialogActionResponse::UpdateValues)
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("{}  {e}. Fix the values:", self.kind.command()),
            None => format!("{}  Rename {}:", self.kind.command(), self.kind.noun()),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter while the dialog is open (such as the one ending a
    /// dispatched line) keeps it; once answered it just ends.
    fn on_enter(&mut self) -> CommandStep {
        if self.closed { CommandStep::Done } else { CommandStep::NeedPoint }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.closed = true;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) => {
                self.closed = true;
                self.error = None;
                CommandStep::Dispatch(line)
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(kind: Kind) -> Vec<Item> {
        let mk = |g: &str, n: &str| Item {
            label: if g.is_empty() { n.into() } else { format!("{n} ({g})") },
            key: if g.is_empty() { n.into() } else { format!("{g}/{n}") },
            name: n.into(),
            group: g.into(),
        };
        match kind {
            Kind::Profile => vec![mk("Main St", "FG"), mk("Main St", "EG"), mk("Side Rd", "FG")],
            _ => vec![mk("", "Ground"), mk("", "Design_2"), mk("", "Pad")],
        }
    }

    fn submit(d: &mut RenameDialog, i: usize, name: &str) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        v.insert("item".to_string(), DialogValue::Choice { index: i, text: String::new() });
        v.insert("name".to_string(), DialogValue::Text(name.into()));
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// Hunt: choosing another item puts its name in the field at once;
    /// a typed name stays.
    #[test]
    fn the_name_field_follows_the_list() {
        use super::super::dialog_rules::{choice_event, sets};
        let mut d = RenameDialog { kind: Kind::Surface, items: items(Kind::Surface), chosen: 0, new_name: "Ground".into(), error: None, closed: false };
        let set = sets(d.on_dialog_action(choice_event("item", 2, &[("name", DialogValue::Text("Ground".into()))])));
        assert_eq!(set.get("name"), Some(&DialogValue::Text("Pad".into())));
        assert_eq!((d.chosen, d.new_name.as_str()), (2, "Pad"));
        // The OK that follows renames 'Pad', with no "type the new name" stop.
        assert_eq!(dispatched(submit(&mut d, 2, "Pad North")), "RD_SURFRENAME Pad = Pad North");
        // A typed name is kept when the list changes.
        let mut d = RenameDialog { kind: Kind::Surface, items: items(Kind::Surface), chosen: 0, new_name: "Ground".into(), error: None, closed: false };
        let r = d.on_dialog_action(choice_event("item", 1, &[("name", DialogValue::Text("Mine".into()))]));
        assert_eq!(r, ocs_plugin_api::dialog::DialogActionResponse::None);
        assert_eq!((d.chosen, d.new_name.as_str()), (1, "Mine"));
    }

    fn dispatched(step: CommandStep) -> String {
        match step {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// OK dispatches the typed form, which reads back to the same old and
    /// new names; the dialog is then closed, so the host doesn't ask again.
    #[test]
    fn dialog_dispatches_the_typed_form() {
        for (kind, i, new, line) in [
            (Kind::Profile, 0, " Finished Grade ", "RD_PROFRENAME Main St/FG = Finished Grade"),
            (Kind::Profile, 2, "EG", "RD_PROFRENAME Side Rd/FG = EG"),
            (Kind::Surface, 1, "Design 2", "RD_SURFRENAME Design_2 = Design 2"),
            (Kind::Surface, 0, "ground", "RD_SURFRENAME Ground = ground"),
            (Kind::Corridor, 2, "Road_1", "RD_CORRIDORRENAME Pad = Road_1"),
        ] {
            let mut d = RenameDialog::new(kind, items(kind));
            let got = dispatched(submit(&mut d, i, new));
            assert_eq!(got, line);
            let (old, n) = rename_args(got.strip_prefix(kind.command()).unwrap()).unwrap();
            assert_eq!((old, n), (line.strip_prefix(kind.command()).unwrap().split(" = ").next().unwrap().trim(), new.trim()));
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
        }
    }

    /// Empty, same, taken and unusable names reopen with the message; the
    /// same profile name on another alignment is fine.
    #[test]
    fn dialog_refuses_names() {
        for (kind, i, new, err) in [
            (Kind::Profile, 0, "  ", "type a new name"),
            (Kind::Profile, 0, "FG", "already called 'FG'"),
            (Kind::Profile, 0, "eg", "already a profile named 'eg'"),
            (Kind::Surface, 0, "design_2", "already a surface named 'design_2'"),
            (Kind::Corridor, 0, "A=B", "'A=B' can't be a corridor name"),
            (Kind::Surface, 0, "#1F", "'#1F' can't be a surface name"),
            (Kind::Surface, 0, "*", "'*' can't be"),
            (Kind::Surface, 0, "..", "'..' can't be"),
            (Kind::Profile, 0, "A/B", "'A/B' can't be a profile name"),
        ] {
            let mut d = RenameDialog::new(kind, items(kind));
            assert!(matches!(submit(&mut d, i, new), CommandStep::NeedPoint), "{new}");
            assert!(d.error.as_deref().unwrap().contains(err), "{:?}", d.error);
            assert!(d.prompt().contains(err));
            let def = d.modal_dialog().expect("reopened");
            assert!(matches!(&def.rows[0].controls[0], DialogControl::InfoText { text, .. } if text.contains(err)));
        }
        // Opens with the first one's name; another chosen with that name
        // left shows the chosen one's name and asks for the new one.
        let mut d = RenameDialog::new(Kind::Surface, items(Kind::Surface));
        assert_eq!(d.new_name, "Ground");
        assert!(matches!(submit(&mut d, 1, "Ground"), CommandStep::NeedPoint));
        assert_eq!(d.new_name, "Design_2");
        assert!(d.error.as_deref().unwrap().contains("type the new name for 'Design_2'"), "{:?}", d.error);
        // The same name on another alignment is not a clash.
        let mut d = RenameDialog::new(Kind::Profile, items(Kind::Profile));
        assert_eq!(dispatched(submit(&mut d, 2, "EG")), "RD_PROFRENAME Side Rd/FG = EG");
        // A name the line can't carry.
        let mut d = RenameDialog::new(Kind::Surface, vec![Item { label: "A=B".into(), key: "A=B".into(), name: "A=B".into(), group: String::new() }]);
        assert!(matches!(submit(&mut d, 0, "C"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("'A=B' has '='"));
        let mut d = RenameDialog::new(Kind::Corridor, items(Kind::Corridor));
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }

    #[test]
    fn typed_names_are_checked_before_any_lookup() {
        for new in ["..", ".x", "A/B", "A\\B", "#old", "*", "a=b"] {
            assert!(check_new_name(Kind::Corridor, new).is_err(), "{new}");
        }
        for new in ["Road 1", "Side_Road", "A.1", "B-2"] {
            assert_eq!(check_new_name(Kind::Profile, new), Ok(()), "{new}");
        }
        assert_eq!(rename_args("A/FG = New Name"), Some(("A/FG", "New Name")));
        assert_eq!(rename_args("A = "), None);
        assert_eq!(rename_args("= B"), None);
    }
}
