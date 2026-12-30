//! `RD_POLYSECTION`: a surface section along any drawn line, arc or
//! polyline (WS14). The path is sampled on one surface and drawn as a
//! station/elevation view on the section layers (see [`crate::polysect`]);
//! the section is saved in the project, and `RD_POLYSECTION REDRAW` draws
//! every stored section again from the project's own copy of its path.

use super::*;
use crate::polysect::{self, PathPoint, PolylineSection};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// `RD_POLYSECTION`'s arguments as the typed form reads them.
#[derive(Debug, Default, PartialEq)]
struct PolylineSectionArgs {
    /// The path's handle.
    hex: Option<String>,
    /// `SURF=` as typed (the lookup reads `_` as a space).
    surf: Option<String>,
    /// `VEXAG=`: drawing metres per ground metre.
    vexag: Option<f64>,
    /// `REDRAW`: draw every stored section from the project.
    redraw: bool,
    /// `LIST`: list the stored sections.
    list: bool,
    /// `DEL=`: the handle of the section to delete, or `*` for every one.
    del: Option<String>,
}

fn polyline_section_args(args: &str) -> Result<PolylineSectionArgs, String> {
    let (opts, hex, rest) = split_args(args);
    let mut out = PolylineSectionArgs { hex, ..Default::default() };
    match rest.to_ascii_uppercase().as_str() {
        "" => {}
        "REDRAW" => out.redraw = true,
        "LIST" => out.list = true,
        _ => {
            return Err(format!(
                "'{rest}': give the path as #<handle>, REDRAW to draw the stored sections, or LIST to list them"
            ))
        }
    }
    for (k, v) in &opts {
        match k.as_str() {
            "SURF" => out.surf = Some(v.clone()),
            "VEXAG" => {
                let x: f64 = v.parse().map_err(|_| format!("VEXAG={v}: write a number of drawing metres per ground metre"))?;
                if !(x.is_finite() && x > 0.0) {
                    return Err(format!("VEXAG={v}: the exaggeration must be a positive number"));
                }
                out.vexag = Some(x);
            }
            "DEL" => out.del = Some(v.clone()),
            _ => return Err(format!("Unknown option '{k}' (SURF, VEXAG, DEL)")),
        }
    }
    if out.redraw && (out.hex.is_some() || out.surf.is_some() || out.vexag.is_some() || out.list || out.del.is_some()) {
        return Err("REDRAW draws every stored section and takes no other option".into());
    }
    if out.list && (out.hex.is_some() || out.surf.is_some() || out.vexag.is_some() || out.del.is_some()) {
        return Err("LIST lists the stored sections and takes no other option".into());
    }
    if out.del.is_some() && (out.hex.is_some() || out.surf.is_some() || out.vexag.is_some()) {
        return Err("DEL= deletes a stored section and takes no other option".into());
    }
    if out.del.as_deref().is_some_and(|d| d.trim().is_empty()) {
        return Err("DEL= needs the path's handle in hex, or * for every section".into());
    }
    Ok(out)
}

/// The surface `SURF=` names, or the project's only one.
fn section_surface(p: &Project, name: Option<&str>) -> Result<civil_engine::surface::SurfaceData, String> {
    let all = p.surfaces();
    if all.is_empty() {
        return Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name));
    }
    match name {
        Some(n) => p.surface(n),
        None if all.len() == 1 => Ok(all.into_iter().next().unwrap()),
        None => Err(format!("Name the surface with SURF= (surfaces: {}).", all.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", "))),
    }
}

/// `RD_POLYSECTION [#<handle>] [SURF=<name>] [VEXAG=<x>]`, or
/// `RD_POLYSECTION REDRAW`, `LIST` or `DEL=<handle>|*`: samples a surface
/// along a picked line, arc or polyline and draws a station/elevation
/// section view under it, saved in the project under the path's handle;
/// running it again for the same path replaces its section. `REDRAW` draws
/// every stored section again from the project, `LIST` lists them, and
/// `DEL=` drops a stored section and erases its view (`*` for every one).
/// Bare, a dialog asks for the surface and takes the path pick itself (an
/// OK never starts a pick of its own).
pub fn polyline_section(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let a = polyline_section_args(args)?;
        if a.list {
            return list_sections(host, &p);
        }
        if let Some(handle) = &a.del {
            return delete_sections(host, &p, handle);
        }
        if a.redraw {
            return redraw_sections(host, &p);
        }
        if p.surfaces().is_empty() {
            return Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name));
        }
        match &a.hex {
            Some(hex) => run_section(host, &p, &a, hex.clone()),
            // Bare: the dialog, which checks the surface and takes the pick.
            None if a.surf.is_none() && a.vexag.is_none() => {
                let surfaces = p.surfaces().into_iter().map(|s| s.name).collect();
                host.start_interactive(crate::commands::polished(Box::new(PolylineSectionDialog::new(surfaces))));
                Ok(())
            }
            // Typed with options but no path: click the path, then run.
            None => {
                let mut line = String::new();
                if let Some(s) = &a.surf {
                    line += &format!("SURF={s} ");
                }
                if let Some(v) = a.vexag {
                    line += &format!("VEXAG={v} ");
                }
                host.start_interactive(crate::commands::polished(Box::new(PickObject {
                    command: "RD_POLYSECTION",
                    args: line.trim().to_owned(),
                    prompt: "Select the line, arc or polyline to section:",
                })));
                Ok(())
            }
        }
    });
}

/// Sample object `hex`'s path on the named surface, save the section (or
/// replace the stored one for that path) and draw its view in one undo
/// group.
fn run_section(host: &mut dyn HostApi, p: &Project, a: &PolylineSectionArgs, hex: String) -> Result<(), String> {
    let handle = u64::from_str_radix(hex.trim_start_matches("0x"), 16).map_err(|_| format!("bad handle '{hex}'"))?;
    let entity = host
        .entities_batch(&[Handle::from(handle)])?
        .into_iter()
        .next()
        .flatten()
        .ok_or_else(|| format!("Object {hex} is not in the drawing."))?;
    let segs = draw::entity_segments(&entity)
        .ok_or_else(|| format!("Object {hex} is {}. Pick a line, arc or polyline.", draw::entity_kind(&entity)))?;
    let chords = civil_engine::surface::path_chords(&segs, 1.0).map_err(|e| e.to_string())?;
    let length = chords.last().map_or(0.0, |c| c.0);
    if !length.is_finite() || length <= 0.0 {
        return Err(format!("Object {hex} has no plan length to section; a zero-length or vertical path has none."));
    }
    if chords.iter().any(|(s, q)| !s.is_finite() || !q.n.is_finite() || !q.e.is_finite()) {
        return Err(format!("Object {hex} has a point that is not a finite number."));
    }
    let surface = section_surface(p, a.surf.as_deref())?;
    let idx = civil_engine::surface::TinIndex::new(&surface.tin);
    let runs = civil_engine::surface::sample_chords(&idx, &chords);
    if runs.iter().all(Vec::is_empty) {
        return Err(format!("The path of object {hex} is not on surface '{}'.", surface.name));
    }
    if runs.iter().flatten().any(|(s, z)| !s.is_finite() || !z.is_finite()) {
        return Err(format!("Surface '{}' gave a point that is not a finite number on this path.", surface.name));
    }
    let key = format!("{handle:X}");
    let mut stored = p.polyline_sections();
    let old = stored.iter().position(|s| s.handle.eq_ignore_ascii_case(&key));
    let path: Vec<PathPoint> = chords.iter().map(|&(station, q)| PathPoint { station, n: q.n, e: q.e }).collect();
    let (zlo, zhi) = polysect::runs_z_range(&runs);
    let (hgrid, vgrid) = polysect::auto_grids(length, zlo, zhi);
    let h = p.label_set().text_height;
    // A rerun keeps the view where it was; a new path goes under it.
    let (vexag, origin) = match old {
        Some(i) => (a.vexag.unwrap_or(stored[i].vexag), stored[i].origin),
        None => {
            let vexag = a.vexag.unwrap_or(1.0);
            let (datum, top) = polysect::elevation_range(&runs, vgrid);
            (vexag, polysect::auto_origin(&path, datum, top, vexag, h))
        }
    };
    let record = PolylineSection { handle: key.clone(), surface: surface.name.clone(), path, origin, vexag, hgrid, vgrid };
    match old {
        Some(i) => stored[i] = record.clone(),
        None => stored.push(record.clone()),
    }
    p.save_polyline_sections(&stored)?;
    let entities = polysect::view_entities(&record, &runs, h, p.label_set().station_format);
    let tag = Tag::polyline_section(&key);
    host.push_undo(&undo_cmd("RD_POLYSECTION"));
    draw::ensure_layers(host);
    draw::erase_tagged(host, &polysect::POLYSECTION_LAYERS, &tag);
    let n = draw::add_tagged(host, entities, &tag);
    host.bump_geometry();
    host.set_dirty();
    let on: f64 = runs.iter().filter_map(|r| Some(r.last()?.0 - r.first()?.0)).sum();
    let partial = if on < length - 1e-6 { format!(", {on:.2} of {length:.2} m on the surface") } else { String::new() };
    host.push_info(&say_the_buttons(&format!(
        "Civil-OCS: section of '{}' along {length:.2} m of object {hex}{partial}, {n_entities} on the section layers. To draw it again from the project, type RD_POLYSECTION REDRAW.",
        surface.name, n_entities = plural(n, "entity")
    )));
    Ok(())
}

/// Draw every stored section again from the project: its own copy of the
/// path is re-sampled on its surface, so a surface edit shows. Sections
/// whose surface or path the project can't draw are reported and their old
/// drawing is left alone.
fn redraw_sections(host: &mut dyn HostApi, p: &Project) -> Result<(), String> {
    let stored = p.polyline_sections();
    if stored.is_empty() {
        return Err("No polyline sections are stored in this project: make one with RD_POLYSECTION.".into());
    }
    let (jobs, warnings) = section_jobs(p, stored);
    if jobs.is_empty() {
        return Err(format!("Nothing was redrawn from the project:\n{}", warnings.join("\n")));
    }
    host.push_undo(&undo_cmd("RD_POLYSECTION"));
    let n = draw_section_jobs(host, &jobs);
    host.bump_geometry();
    host.set_dirty();
    for w in &warnings {
        host.push_output(w);
    }
    let missed = if warnings.is_empty() { String::new() } else { format!(" {} not drawn (see above).", warnings.len()) };
    host.push_info(&format!("Civil-OCS: {} redrawn from the project, {n_entities}.{missed}", plural(jobs.len(), "polyline section"), n_entities = plural(n, "entity")));
    Ok(())
}

/// Redraw the stored sections already drawn here (`RD_LABELSIZE`), inside
/// the caller's undo group; undrawn ones stay undrawn. Returns how many were
/// redrawn and the reasons the others were not.
pub(super) fn redraw_drawn_sections(host: &mut dyn HostApi, p: &Project) -> (usize, Vec<String>) {
    let drawn = draw::drawn_names(host, &polysect::POLYSECTION_LAYERS, "PSECT");
    let stored: Vec<_> = p.polyline_sections().into_iter().filter(|s| drawn.iter().any(|d| d.eq_ignore_ascii_case(&s.handle))).collect();
    let (jobs, warnings) = section_jobs(p, stored);
    draw_section_jobs(host, &jobs);
    (jobs.len(), warnings)
}

/// Each section of `stored` the project can draw, with its entities, and a
/// reason for each one it can't.
fn section_jobs(p: &Project, stored: Vec<PolylineSection>) -> (Vec<(PolylineSection, Vec<EntityType>)>, Vec<String>) {
    let h = p.label_set().text_height;
    let mut jobs = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for s in stored {
        if s.path.is_empty() || s.path.iter().any(|q| !q.station.is_finite() || !q.n.is_finite() || !q.e.is_finite()) {
            warnings.push(format!("  section {}: its stored path is damaged; nothing drawn", s.handle));
            continue;
        }
        let positive = |x: f64| x.is_finite() && x > 0.0;
        if !(positive(s.vexag) && positive(s.hgrid) && positive(s.vgrid) && s.origin.iter().all(|x| x.is_finite())) {
            warnings.push(format!("  section {}: its stored grid, exaggeration or corner is damaged; nothing drawn", s.handle));
            continue;
        }
        let surface = match p.surface_stored(&s.surface) {
            Ok(x) => x,
            Err(_) => {
                warnings.push(format!("  section {}: the project has no surface '{}'; nothing drawn", s.handle, s.surface));
                continue;
            }
        };
        let idx = civil_engine::surface::TinIndex::new(&surface.tin);
        let runs = civil_engine::surface::sample_chords(&idx, &s.chords());
        if runs.iter().all(Vec::is_empty) {
            warnings.push(format!("  section {}: its path is not on surface '{}'; nothing drawn", s.handle, surface.name));
            continue;
        }
        if runs.iter().flatten().any(|(s, z)| !s.is_finite() || !z.is_finite()) {
            warnings.push(format!("  section {}: surface '{}' gave a point that is not a finite number; nothing drawn", s.handle, surface.name));
            continue;
        }
        jobs.push((s.clone(), polysect::view_entities(&s, &runs, h, p.label_set().station_format)));
    }
    (jobs, warnings)
}

/// Replace each job's section drawing with its entities. Returns how many
/// entities were added.
fn draw_section_jobs(host: &mut dyn HostApi, jobs: &[(PolylineSection, Vec<EntityType>)]) -> usize {
    if jobs.is_empty() {
        return 0;
    }
    draw::ensure_layers(host);
    let mut n = 0;
    for (s, entities) in jobs {
        let tag = Tag::polyline_section(&s.handle);
        draw::erase_tagged(host, &polysect::POLYSECTION_LAYERS, &tag);
        n += draw::add_tagged(host, entities.clone(), &tag);
    }
    n
}

/// `RD_POLYSECTION LIST`: the project's stored sections, one per line.
fn list_sections(host: &mut dyn HostApi, p: &Project) -> Result<(), String> {
    let stored = p.polyline_sections();
    if stored.is_empty() {
        host.push_info(&say_the_buttons(&format!("Civil-OCS: project '{}' has no polyline sections. Make one with RD_POLYSECTION.", p.name)));
        return Ok(());
    }
    host.push_info(&format!("Civil-OCS: project '{}' has {}:", p.name, plural(stored.len(), "polyline section")));
    for s in &stored {
        host.push_output(&format!(
            "  {}: surface '{}', {:.2} m along the path, {}, VEXAG={}",
            s.handle,
            s.surface,
            s.length(),
            plural(s.path.len(), "path point"),
            s.vexag
        ));
    }
    Ok(())
}

/// The stored handle as a number, so `2A`, `2a` and `0x2A` are one path.
fn hex_handle(handle: &str) -> Option<u64> {
    u64::from_str_radix(handle.trim().trim_start_matches("0x").trim_start_matches("0X"), 16).ok()
}

/// Whether a stored handle is the one asked for.
fn same_handle(stored: &str, asked: &str) -> bool {
    stored.eq_ignore_ascii_case(asked.trim())
        || matches!((hex_handle(stored), hex_handle(asked)), (Some(a), Some(b)) if a == b)
}

/// `RD_POLYSECTION DEL=<handle>|*`: drop the stored section(s) from the
/// project and erase their drawn views in one undo group. An unknown handle
/// is refused, changing nothing.
fn delete_sections(host: &mut dyn HostApi, p: &Project, asked: &str) -> Result<(), String> {
    let stored = p.polyline_sections();
    if stored.is_empty() {
        return Err("No polyline sections are stored in this project: make one with RD_POLYSECTION.".into());
    }
    let all = asked.trim() == "*";
    let doomed: Vec<PolylineSection> = if all {
        stored.clone()
    } else {
        match stored.iter().find(|s| same_handle(&s.handle, asked)) {
            Some(s) => vec![s.clone()],
            None => {
                return Err(format!(
                    "No polyline section '{asked}' is stored in this project. RD_POLYSECTION LIST shows them."
                ))
            }
        }
    };
    let kept: Vec<PolylineSection> = stored.iter().filter(|s| !doomed.iter().any(|d| d.handle == s.handle)).cloned().collect();
    p.save_polyline_sections(&kept)?;
    host.push_undo(&undo_cmd("RD_POLYSECTION"));
    for s in &doomed {
        draw::erase_tagged(host, &polysect::POLYSECTION_LAYERS, &Tag::polyline_section(&s.handle));
    }
    host.bump_geometry();
    host.set_dirty();
    match doomed.as_slice() {
        [one] => host.push_info(&format!(
            "Civil-OCS: deleted polyline section '{}' of surface '{}'; its view was erased from the drawing.",
            one.handle, one.surface
        )),
        many => host.push_info(&format!(
            "Civil-OCS: deleted {} polyline sections; their views were erased from the drawing.",
            many.len()
        )),
    }
    Ok(())
}

/// Where [`PolylineSectionDialog`] is: showing the dialog, picking the path
/// after an OK, or dispatched.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Stage {
    Form,
    Pick,
    Done,
}

/// The bare `RD_POLYSECTION` dialog: the surface to sample (blank means the
/// project's only one). OK checks the name as the typed form would, then
/// takes the path pick here (a Dispatch may not lead into a pick) and
/// dispatches once with the handle. Enter at the path prompt cancels. A
/// refusal reopens the dialog with the message and the value as given.
/// Cancel changes nothing.
struct PolylineSectionDialog {
    /// The project's surface names, to check the name and carry its stored
    /// spelling on the line.
    surfaces: Vec<String>,
    surf: String,
    error: Option<String>,
    stage: Stage,
    /// The typed line after OK, for the path pick's dispatch.
    rest: String,
}

impl PolylineSectionDialog {
    fn new(surfaces: Vec<String>) -> Self {
        Self { surfaces, surf: String::new(), error: None, stage: Stage::Form, rest: String::new() }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Polyline Section").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not drawn: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: format!(
                "Samples a surface along a line, arc or polyline and draws a station/elevation section on the \
                 section layers, saved in the project. After Draw, select the line, arc or polyline to section."
            ),
            align_h: None,
        })
        // Hunt (pattern 5): the surface is chosen from a list. It was a
        // name typed from memory (the note recited the project's surfaces).
        .with_control(DialogControl::Choice {
            id: "surf".into(),
            label: "Surface:".into(),
            options: self.surfaces.clone(),
            default_index: find_named(&self.surfaces, &self.surf).unwrap_or(0),
        })
        .submit_label("Draw")
    }

    /// The typed line for the surface as given, or why the typed form would
    /// refuse it. The path's handle is added after the pick.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        match values.get("surf") {
            Some(DialogValue::Choice { index, .. }) => {
                if let Some(name) = self.surfaces.get(*index) {
                    self.surf.clone_from(name);
                }
            }
            // A dialog answered with a typed name is still read.
            Some(DialogValue::Text(t)) => self.surf = t.trim().to_owned(),
            _ => {}
        }
        let name = if self.surf.is_empty() {
            match self.surfaces.as_slice() {
                [only] => only.clone(),
                _ => return Err(format!("Name one surface (surfaces: {}).", self.surfaces.join(", "))),
            }
        } else {
            let i = find_named(&self.surfaces, &self.surf)
                .ok_or_else(|| format!("No surface named '{}' (surfaces: {}).", self.surf, self.surfaces.join(", ")))?;
            self.surfaces[i].clone()
        };
        let token = carried_token(&name)
            .ok_or_else(|| format!("'{name}': the typed line can't carry this surface's name in SURF="))?;
        if find_named(&self.surfaces, &token) != find_named(&self.surfaces, &name) {
            return Err(format!("'{name}': the typed line would read another surface."));
        }
        let line = format!("RD_POLYSECTION SURF={token}");
        let read = polyline_section_args(line.strip_prefix("RD_POLYSECTION ").unwrap_or(""))?;
        if read.surf.as_deref() != Some(token.as_str()) || read.hex.is_some() || read.redraw {
            return Err("The typed line would read another surface.".into());
        }
        Ok(line)
    }
}

impl InteractiveCommand for PolylineSectionDialog {
    fn prompt(&self) -> String {
        match self.stage {
            Stage::Form => match &self.error {
                Some(e) => format!("RD_POLYSECTION  {e}. Fix the values:"),
                None => "RD_POLYSECTION  Surface section:".into(),
            },
            Stage::Pick => "RD_POLYSECTION  Select the line, arc or polyline to section:".into(),
            Stage::Done => String::new(),
        }
    }
    /// After OK, the path is picked here; before that, clicks do nothing.
    fn needs_object_pick(&self) -> bool {
        self.stage == Stage::Pick
    }
    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        if self.stage != Stage::Pick {
            return CommandStep::NeedPoint;
        }
        self.stage = Stage::Done;
        CommandStep::Dispatch(format!("{} #{:X}", self.rest, u64::from(handle)))
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// Enter keeps the dialog while it is open; at the path pick it cancels,
    /// as at any pick prompt; it just ends after a dispatch.
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            Stage::Form => CommandStep::NeedPoint,
            Stage::Pick => CommandStep::Cancel,
            Stage::Done => CommandStep::Done,
        }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == Stage::Form).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = Stage::Done;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) => {
                self.error = None;
                self.rest = line;
                self.stage = Stage::Pick;
                CommandStep::NeedPoint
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
    use crate::project::tests::{temp_project, CONFIG_LOCK};
    use crate::project::Settings;
    use civil_engine::surface::{Definition, SurfaceData, Tin};
    use ocs_plugin_api::host::codec::entities::{Line, Polyline3D};
    use ocs_plugin_api::host::codec::types::Vector3;
    use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};

    // --- The fake host ---

    /// A host with a drawing, its `CIVIL` records, undo and the command
    /// line: enough for this command.
    struct TestHost {
        doc: Document,
        records: std::collections::HashMap<u64, ExtendedDataRecord>,
        undo: Vec<String>,
        infos: Vec<String>,
        errors: Vec<String>,
        interactive: usize,
    }

    impl TestHost {
        fn new() -> Self {
            Self { doc: Document::new(), records: Default::default(), undo: Vec::new(), infos: Vec::new(), errors: Vec::new(), interactive: 0 }
        }

        fn on_layer(&self, layer: &str) -> Vec<&EntityType> {
            self.doc.entities().filter(|e| e.common().layer == layer).collect()
        }

        fn texts_on(&self, layer: &str) -> Vec<String> {
            self.on_layer(layer).into_iter().filter_map(|e| match e { EntityType::Text(t) => Some(t.value.clone()), _ => None }).collect()
        }

        /// The section line's vertices on `C-SECT-EG`, as (x, y).
        fn section_line(&self) -> Vec<(f64, f64)> {
            self.on_layer(crate::sview::LAYER_SECT_EG)
                .into_iter()
                .filter_map(|e| match e {
                    EntityType::LwPolyline(p) => Some(p.vertices.iter().map(|v| (v.location.x, v.location.y)).collect::<Vec<_>>()),
                    _ => None,
                })
                .flatten()
                .collect()
        }
    }

    impl HostApi for TestHost {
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
            crate::fake_xdata::add_entity(&mut self.doc, &mut self.records, entity)
        }
        fn entities_batch(&self, handles: &[Handle]) -> Result<Vec<Option<EntityType>>, String> {
            Ok(handles.iter().map(|&h| self.doc.get_entity(h).cloned()).collect())
        }
        fn add_layer(&mut self, _config: LayerConfig) -> Option<Handle> {
            None
        }
        fn bump_geometry(&mut self) {}
        fn read_record(&self, handle: Handle, app_name: &str) -> Option<&ExtendedDataRecord> {
            crate::fake_xdata::read_record(&self.doc, &self.records, handle, app_name)
        }
        fn write_record(&mut self, handle: Handle, record: ExtendedDataRecord) -> bool {
            crate::fake_xdata::write_record(&mut self.doc, &mut self.records, handle, record)
        }
        fn remove_record(&mut self, handle: Handle, app_name: &str) -> bool {
            crate::fake_xdata::remove_record(&mut self.doc, &mut self.records, handle, app_name)
        }
        fn push_undo(&mut self, label: &str) {
            self.undo.push(label.into());
        }
        fn set_dirty(&mut self) {}
        fn push_info(&mut self, msg: &str) {
            self.infos.push(msg.into());
        }
        fn push_output(&mut self, msg: &str) {
            self.infos.push(msg.into());
        }
        fn push_error(&mut self, msg: &str) {
            self.errors.push(msg.into());
        }
        fn start_interactive(&mut self, _command: Box<dyn InteractiveCommand>) {
            self.interactive += 1;
        }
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
    }

    // --- Projects ---

    /// Point the plugin's settings at `p` for the duration of `f`, then put
    /// `$XDG_CONFIG_HOME` back.
    fn with_config<T>(p: &Project, f: impl FnOnce() -> T) -> T {
        let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let config = civil_engine::test_support::TempDir::new("ocs-config-polysect");
        let old = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", config.path());
        Settings { projects_root: p.dir.parent().expect("a project under a root").to_path_buf(), current_project: Some(p.name.clone()), select_object: false }.save().unwrap();
        let out = f();
        match old {
            Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        out
    }

    fn surface(name: &str, tin: Tin) -> SurfaceData {
        SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
    }

    /// A flat TIN at `z` over n −20…400, e −100…100.
    fn flat_surface(name: &str, z: f64) -> SurfaceData {
        let pts = [(-20.0, -100.0), (-20.0, 100.0), (400.0, -100.0), (400.0, 100.0)].iter().map(|&(n, e)| (Point::new(n, e), z)).collect::<Vec<_>>();
        surface(name, Tin::build(&pts, &[], 1e9, 180.0).unwrap().0)
    }

    /// z = 0.1·n + 0.2·e over a 100 m square (the engine quick-profile
    /// fixture), so the hand values are exact.
    fn plane_surface(name: &str) -> SurfaceData {
        surface(
            name,
            Tin { vertices: vec![[0.0, 0.0, 0.0], [0.0, 100.0, 20.0], [100.0, 100.0, 30.0], [100.0, 0.0, 10.0]], triangles: vec![[0, 1, 2], [0, 2, 3]] },
        )
    }

    /// A line in drawing coordinates: (x, y) = (easting, northing).
    fn line(a: [f64; 2], b: [f64; 2]) -> EntityType {
        EntityType::Line(Line::from_points(Vector3::new(a[0], a[1], 0.0), Vector3::new(b[0], b[1], 0.0)))
    }

    fn polysections_file(p: &Project) -> bool {
        p.dir.join("polysections.json").exists()
    }

    /// Two-metre text on purpose: the hand-computed datum offsets below use
    /// five text heights, and the project's default scale would move them.
    fn text_two(p: &Project) {
        p.save_label_set(&crate::draw::LabelSet { text_height: 2.0, text_height_set: true, ..Default::default() }).unwrap();
    }

    // --- The typed form ---

    /// A level surface: the section is one level line at the surface's
    /// height, framed by the grid, saved under the path's handle.
    #[test]
    fn a_flat_surface_gives_a_level_section() {
        let p = temp_project("polysect-flat");
        text_two(&p);
        p.save_surface(&flat_surface("EG", 100.0)).unwrap();
        let mut host = TestHost::new();
        let h = host.doc.add_entity(line([0.0, 0.0], [100.0, 0.0])).unwrap();
        let hex = format!("{h:X}");
        with_config(&p, || super::polyline_section(&mut host, &format!("SURF=EG #{hex}")));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(host.undo, ["Polyline Section"], "one undo group");
        let stored = p.polyline_sections();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].handle, hex);
        assert_eq!(stored[0].surface, "EG");
        assert_eq!(stored[0].length(), 100.0);
        // The view sits 5 text heights (2 m) under the path: 100 m wide and
        // 5 m tall over the grid's 99…104.
        assert_eq!(stored[0].origin, [0.0, -15.0]);
        assert_eq!(stored[0].vexag, 1.0);
        // The line runs at z = 100, 1 m above the datum 99. The built TIN's
        // triangulation may add points along the way; they stay on the line.
        let v = host.section_line();
        assert_eq!((v.first(), v.last()), (Some(&(0.0, -14.0)), Some(&(100.0, -14.0))), "{v:?}");
        assert!(v.iter().all(|p| (p.1 + 14.0).abs() < 1e-9), "{v:?}");
        let texts = host.texts_on(crate::sview::LAYER_SECT_TEXT);
        for want in ["Section - EG", "0+000.00", "0+100.00", "0+020.00", "99", "100", "104"] {
            assert!(texts.iter().any(|t| t == want), "missing {want:?} in {texts:?}");
        }
        assert!(host.infos.iter().any(|m| m.contains("section of 'EG' along 100.00 m")), "{:?}", host.infos);
        // Read back as a saved record: the path is the project's own copy.
        let saved: Vec<PolylineSection> = serde_json::from_str(&std::fs::read_to_string(p.dir.join("polysections.json")).unwrap()).unwrap();
        assert_eq!(saved[0].path.last().unwrap().station, 100.0);
    }

    /// A path across a TIN edge: the plane's hand values, with the diagonal
    /// crossed as a point of its own.
    #[test]
    fn a_path_across_a_tin_edge_has_the_hand_elevations() {
        let p = temp_project("polysect-edge");
        text_two(&p);
        p.save_surface(&plane_surface("EG")).unwrap();
        let mut host = TestHost::new();
        // (n, e) from (−20, 20) to (120, 20): drawing (e, n).
        let h = host.doc.add_entity(line([20.0, -20.0], [20.0, 120.0])).unwrap();
        let hex = format!("{h:X}");
        with_config(&p, || super::polyline_section(&mut host, &format!("SURF=EG #{hex}")));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        // Inside from station 20 to 120; z = 0.1 n + 0.2 e is 4 at n = 0,
        // 6 at the diagonal (n = 20) and 14 at n = 100. The grid's datum is
        // 2 and the view's corner is [20, −20 − 10 − 14].
        assert_eq!(host.section_line(), [(40.0, -42.0), (60.0, -40.0), (140.0, -32.0)]);
        let texts = host.texts_on(crate::sview::LAYER_SECT_TEXT);
        for want in ["0+020.00", "0+040.00", "0+120.00", "4", "6", "14"] {
            assert!(texts.iter().any(|t| t == want), "missing {want:?} in {texts:?}");
        }
    }

    /// A surface that covers only the middle of the path: only that part is
    /// drawn, and the message says how much was on it.
    #[test]
    fn partial_coverage_draws_only_the_covered_part() {
        let p = temp_project("polysect-partial");
        text_two(&p);
        // A 60 m square (n and e 0…60) at 50 m.
        let pts = [(0.0, 0.0), (0.0, 60.0), (60.0, 60.0), (60.0, 0.0)].iter().map(|&(n, e)| (Point::new(n, e), 50.0)).collect::<Vec<_>>();
        p.save_surface(&surface("EG", Tin::build(&pts, &[], 1e9, 180.0).unwrap().0)).unwrap();
        let mut host = TestHost::new();
        // From e = −20 to e = 100 at n = 30: 120 m, covered from station 20
        // to 80. The view's corner is [−20, 30 − 10 − 5].
        let h = host.doc.add_entity(line([-20.0, 30.0], [100.0, 30.0])).unwrap();
        let hex = format!("{h:X}");
        with_config(&p, || super::polyline_section(&mut host, &format!("SURF=EG #{hex}")));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(p.polyline_sections()[0].length(), 120.0);
        let v = host.section_line();
        assert_eq!((v.first(), v.last()), (Some(&(0.0, 16.0)), Some(&(60.0, 16.0))), "only stations 20…80 are drawn: {v:?}");
        assert!(v.iter().all(|p| (p.1 - 16.0).abs() < 1e-9), "{v:?}");
        assert!(host.infos.iter().any(|m| m.contains("60.00 of 120.00 m on the surface")), "{:?}", host.infos);
    }

    /// Refusals: no surface, an unknown one, no plan length (zero-length or
    /// a vertical path), no coverage, a non-finite point, bad options. Each
    /// changes nothing.
    #[test]
    fn refusals_change_nothing() {
        let p = temp_project("polysect-refuse");
        let mut host = TestHost::new();
        let empty = host.doc.add_entity(line([0.0, 0.0], [100.0, 0.0])).unwrap();
        with_config(&p, || super::polyline_section(&mut host, &format!("#{empty:X}")));
        assert!(host.errors.last().unwrap().contains("has no surfaces"), "{:?}", host.errors);
        assert!(!polysections_file(&p));
        assert!(host.undo.is_empty());

        p.save_surface(&flat_surface("EG", 100.0)).unwrap();
        let zero = host.doc.add_entity(line([0.0, 0.0], [0.0, 0.0])).unwrap();
        with_config(&p, || super::polyline_section(&mut host, &format!("SURF=EG #{zero:X}")));
        assert!(host.errors.last().unwrap().contains("no length"), "{:?}", host.errors);
        // A vertical 3D polyline has no plan length either.
        let vertical = host
            .doc
            .add_entity(EntityType::Polyline3D(Polyline3D::from_points(vec![Vector3::new(0.0, 0.0, 0.0), Vector3::new(0.0, 0.0, 10.0)])))
            .unwrap();
        with_config(&p, || super::polyline_section(&mut host, &format!("SURF=EG #{vertical:X}")));
        assert!(host.errors.last().unwrap().contains("no length"), "{:?}", host.errors);
        // Off the surface.
        let off = host.doc.add_entity(line([0.0, 500.0], [100.0, 500.0])).unwrap();
        with_config(&p, || super::polyline_section(&mut host, &format!("SURF=EG #{off:X}")));
        assert!(host.errors.last().unwrap().contains("is not on surface 'EG'"), "{:?}", host.errors);
        // A point that is not a finite number.
        let nan = host.doc.add_entity(line([f64::NAN, 0.0], [100.0, 0.0])).unwrap();
        with_config(&p, || super::polyline_section(&mut host, &format!("SURF=EG #{nan:X}")));
        assert!(!host.errors.is_empty());
        // No object at all.
        with_config(&p, || super::polyline_section(&mut host, "SURF=EG #DEAD"));
        assert!(host.errors.last().unwrap().contains("not in the drawing"), "{:?}", host.errors);
        // Bad arguments are refused before any pick.
        for (cmd, want) in [
            ("SURF=EG VEXAG=0", "positive"),
            ("SURF=EG VEXAG=x", "VEXAG=x"),
            ("SURF=EG STEP=2", "Unknown option 'STEP'"),
            ("NOTES", "REDRAW"),
            ("DEL=", "DEL= needs"),
            ("LIST SURF=EG", "LIST lists the stored sections"),
            ("DEL=1 SURF=EG", "DEL= deletes a stored section"),
            ("REDRAW LIST", "give the path as #<handle>"),
        ] {
            with_config(&p, || super::polyline_section(&mut host, cmd));
            assert!(host.errors.last().unwrap().contains(want), "{cmd}: {:?}", host.errors);
        }
        with_config(&p, || super::polyline_section(&mut host, "REDRAW SURF=EG"));
        assert!(host.errors.last().unwrap().contains("takes no other option"), "{:?}", host.errors);
        with_config(&p, || super::polyline_section(&mut host, "DEL=*"));
        assert!(host.errors.last().unwrap().contains("No polyline sections are stored"), "{:?}", host.errors);
        with_config(&p, || super::polyline_section(&mut host, "LIST"));
        assert!(host.infos.last().unwrap().contains("has no polyline sections"), "{:?}", host.infos);
        assert!(p.polyline_sections().is_empty(), "a refusal saved nothing");
        assert!(host.undo.is_empty(), "a refusal drew nothing");
    }

    /// Bare (and typed with only options) starts the dialog or the click
    /// pick; nothing is drawn until a handle arrives.
    #[test]
    fn bare_and_pathless_run_start_a_pick() {
        let p = temp_project("polysect-pick");
        p.save_surface(&flat_surface("EG", 100.0)).unwrap();
        let mut host = TestHost::new();
        with_config(&p, || super::polyline_section(&mut host, ""));
        assert_eq!(host.interactive, 1, "bare opens the dialog");
        with_config(&p, || super::polyline_section(&mut host, "SURF=EG"));
        assert_eq!(host.interactive, 2, "typed without a path clicks it");
        assert!(p.polyline_sections().is_empty());
        assert!(host.undo.is_empty());
    }

    /// A rerun for the same path replaces its section and keeps its place;
    /// a new exaggeration takes effect at that place.
    #[test]
    fn rerunning_replaces_the_section_and_keeps_its_place() {
        let p = temp_project("polysect-rerun");
        text_two(&p);
        p.save_surface(&flat_surface("EG", 100.0)).unwrap();
        let mut host = TestHost::new();
        let h = host.doc.add_entity(line([0.0, 0.0], [100.0, 0.0])).unwrap();
        let hex = format!("{h:X}");
        with_config(&p, || super::polyline_section(&mut host, &format!("SURF=EG #{hex}")));
        let first = p.polyline_sections()[0].clone();
        let drawn = host.section_line().len();
        with_config(&p, || super::polyline_section(&mut host, &format!("SURF=EG VEXAG=2 #{hex}")));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let stored = p.polyline_sections();
        assert_eq!(stored.len(), 1, "one section per path");
        assert_eq!(stored[0].origin, first.origin, "the view stays where it was");
        assert_eq!(stored[0].vexag, 2.0);
        assert_eq!(host.section_line().len(), drawn, "the view was replaced, not doubled");
        let v = host.section_line();
        assert_eq!((v.first(), v.last()), (Some(&(0.0, -13.0)), Some(&(100.0, -13.0))), "1 m above the datum is 2 drawing metres: {v:?}");
        assert!(v.iter().all(|p| (p.1 + 13.0).abs() < 1e-9), "{v:?}");
        assert_eq!(host.undo, ["Polyline Section", "Polyline Section"], "one group each");
    }

    // --- REDRAW ---

    /// REDRAW draws a stored section in a fresh drawing, from the project's
    /// own copy of the path, and a surface edit shows when it runs again.
    #[test]
    fn redraw_draws_from_the_project_and_follows_the_surface() {
        let p = temp_project("polysect-redraw");
        text_two(&p);
        p.save_surface(&flat_surface("EG", 100.0)).unwrap();
        let mut host = TestHost::new();
        // North from (n 0, e 0) to (n 100, e 0): drawing (x, y) = (e, n).
        let h = host.doc.add_entity(line([0.0, 0.0], [0.0, 100.0])).unwrap();
        with_config(&p, || super::polyline_section(&mut host, &format!("SURF=EG #{h:X}")));
        assert!(host.errors.is_empty(), "{:?}", host.errors);

        // Now a sloped surface (z = 100 + 0.1 n): the section must rise.
        let pts = [(-20.0, -100.0, 98.0), (-20.0, 400.0, 98.0), (200.0, -100.0, 120.0), (200.0, 400.0, 120.0)]
            .iter()
            .map(|&(n, e, z)| (Point::new(n, e), z))
            .collect::<Vec<_>>();
        p.save_surface(&surface("EG", Tin::build(&pts, &[], 1e9, 180.0).unwrap().0)).unwrap();
        // The replaced surface is what the project now reads.
        let stored = p.surface_stored("EG").unwrap();
        let idx = civil_engine::surface::TinIndex::new(&stored.tin);
        assert!((idx.elevation_at(Point::new(100.0, 0.0)).unwrap() - 110.0).abs() < 1e-9);

        // A fresh drawing knows nothing but the project.
        let mut host = TestHost::new();
        with_config(&p, || super::polyline_section(&mut host, "REDRAW"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(host.undo, ["Polyline Section"]);
        // The section's grid keeps the 1 m spacing it was saved with, so
        // the datum stays 99 at the stored corner [0, −15]: z = 100 → −14,
        // z = 110 → −4, and every point between is on that straight rise.
        let v = host.section_line();
        assert_eq!((v.first(), v.last()), (Some(&(0.0, -14.0)), Some(&(100.0, -4.0))), "{v:?}");
        assert!(v.iter().all(|&(x, y)| (y - (-14.0 + 0.1 * x)).abs() < 1e-9), "{v:?}");
        assert!(host.infos.iter().any(|m| m.contains("1 polyline section redrawn from the project")), "{:?}", host.infos);

        // Again: replaced, not doubled.
        let before = host.doc.entities().count();
        with_config(&p, || super::polyline_section(&mut host, "REDRAW"));
        assert_eq!(host.doc.entities().count(), before);
        assert!(host.on_layer(crate::sview::LAYER_SECT_EG).len() == 1);
    }

    /// A stored section whose surface is gone is reported; nothing changes.
    #[test]
    fn redraw_reports_a_section_whose_surface_is_gone() {
        let p = temp_project("polysect-redraw-gone");
        p.save_surface(&flat_surface("EG", 100.0)).unwrap();
        let mut host = TestHost::new();
        let h = host.doc.add_entity(line([0.0, 0.0], [100.0, 0.0])).unwrap();
        with_config(&p, || super::polyline_section(&mut host, &format!("SURF=EG #{h:X}")));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        std::fs::remove_file(p.dir.join("surface").join("EG.json")).unwrap();
        let mut host = TestHost::new();
        with_config(&p, || super::polyline_section(&mut host, "REDRAW"));
        let e = host.errors.last().expect("a refusal");
        assert!(e.contains("Nothing was redrawn") && e.contains("no surface 'EG'"), "{e}");
        assert!(host.undo.is_empty(), "nothing drawn");
        // REDRAW with nothing stored says so too.
        let q = temp_project("polysect-redraw-empty");
        with_config(&q, || super::polyline_section(&mut host, "REDRAW"));
        assert!(host.errors.last().unwrap().contains("No polyline sections are stored"), "{:?}", host.errors);
    }

    /// A stored record with a bad exaggeration, grid or corner is skipped,
    /// not drawn with a nonsense grid.
    #[test]
    fn redraw_skips_a_damaged_record() {
        let p = temp_project("polysect-redraw-bad");
        p.save_surface(&flat_surface("EG", 100.0)).unwrap();
        p.save_polyline_sections(&[PolylineSection {
            handle: "A2".into(),
            surface: "EG".into(),
            path: vec![PathPoint { station: 0.0, n: 0.0, e: 0.0 }, PathPoint { station: 10.0, n: 10.0, e: 0.0 }],
            origin: [0.0, 0.0],
            vexag: 0.0,
            hgrid: 20.0,
            vgrid: 1.0,
        }])
        .unwrap();
        let mut host = TestHost::new();
        with_config(&p, || super::polyline_section(&mut host, "REDRAW"));
        assert!(host.errors.last().unwrap().contains("grid, exaggeration or corner is damaged"), "{:?}", host.errors);
        assert!(host.undo.is_empty(), "nothing drawn");
    }

    // --- LIST and DEL ---

    /// How many entities carry the tag of the section along path `h`.
    fn tagged(host: &TestHost, h: &str) -> usize {
        let want = Tag::polyline_section(h);
        host.doc.entities().filter(|e| Tag::read(host, e.common().handle).is_some_and(|t| t.same_as(&want))).count()
    }

    /// LIST names the stored sections; RD_SURFDELETE is refused while one
    /// samples the surface and says how to remove it; DEL=<handle> drops one
    /// and erases its view in one undo group; DEL=* drops the rest, after
    /// which the surface's delete succeeds.
    #[test]
    fn list_and_del_stored_sections_unblock_the_surface() {
        let p = temp_project("polysect-list-del");
        p.save_surface(&flat_surface("EG", 100.0)).unwrap();
        let mut host = TestHost::new();
        let a = host.doc.add_entity(line([0.0, 0.0], [100.0, 0.0])).unwrap();
        let b = host.doc.add_entity(line([0.0, 20.0], [100.0, 20.0])).unwrap();
        let (ha, hb) = (format!("{a:X}"), format!("{b:X}"));
        with_config(&p, || super::polyline_section(&mut host, &format!("SURF=EG #{ha}")));
        with_config(&p, || super::polyline_section(&mut host, &format!("SURF=EG #{hb}")));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(tagged(&host, &ha) > 0 && tagged(&host, &hb) > 0, "each view is tagged with its path's handle");

        // LIST names both, with their surface and plan length.
        with_config(&p, || super::polyline_section(&mut host, "LIST"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(host.infos.iter().any(|m| m.contains("has 2 polyline sections")), "{:?}", host.infos);
        let rows: Vec<&String> = host.infos.iter().filter(|m| m.starts_with("  ")).collect();
        assert_eq!(rows.len(), 2, "{:?}", host.infos);
        assert!(rows.iter().any(|m| m.trim_start().starts_with(&hb) && m.contains("surface 'EG'") && m.contains("100.00 m")), "{rows:?}");

        // The surface's delete is refused, names the section and says how
        // to remove it.
        let errors = host.errors.len();
        with_config(&p, || super::surf_delete(&mut host, "EG"));
        assert_eq!(host.errors.len(), errors + 1, "the delete is refused");
        let e = host.errors.last().unwrap();
        assert!(e.contains("polyline section") && e.contains(&format!("RD_POLYSECTION DEL={ha}")), "{e}");
        assert!(!e.contains("DEL=*"), "DEL=* would remove sections on other surfaces too: {e}");

        // DEL=<handle> reads a handle in any case, with 0x.
        let (errors, undo_before) = (host.errors.len(), host.undo.len());
        with_config(&p, || super::polyline_section(&mut host, &format!("DEL=0x{}", ha.to_lowercase())));
        assert_eq!(host.errors.len(), errors, "{:?}", host.errors);
        assert_eq!(host.undo.len(), undo_before + 1, "one undo group");
        assert_eq!(p.polyline_sections().len(), 1);
        assert_eq!(p.polyline_sections()[0].handle, hb);
        assert_eq!(tagged(&host, &ha), 0, "the deleted section's view is erased");
        assert!(tagged(&host, &hb) > 0, "the other view stays");
        let errors = host.errors.len();
        with_config(&p, || super::surf_delete(&mut host, "EG"));
        assert_eq!(host.errors.len(), errors + 1, "the delete is still refused");
        assert!(host.errors.last().unwrap().contains(&format!("RD_POLYSECTION DEL={hb}")), "{:?}", host.errors);

        // DEL=* drops the rest; the surface can go.
        let errors = host.errors.len();
        with_config(&p, || super::polyline_section(&mut host, "DEL=*"));
        assert_eq!(host.errors.len(), errors, "{:?}", host.errors);
        assert!(p.polyline_sections().is_empty(), "no records left");
        assert_eq!(tagged(&host, &hb), 0, "every view is erased");
        with_config(&p, || super::polyline_section(&mut host, "LIST"));
        assert!(host.infos.last().unwrap().contains("has no polyline sections"), "{:?}", host.infos);
        with_config(&p, || super::surf_delete(&mut host, "EG"));
        assert_eq!(host.errors.len(), errors, "nothing refuses the delete now: {:?}", host.errors);
        assert!(p.surface_stored("EG").is_err(), "the surface is gone");
    }

    /// An unknown handle is refused, changing nothing.
    #[test]
    fn del_refuses_a_handle_that_is_not_stored() {
        let p = temp_project("polysect-del-unknown");
        p.save_surface(&flat_surface("EG", 100.0)).unwrap();
        let mut host = TestHost::new();
        let h = host.doc.add_entity(line([0.0, 0.0], [100.0, 0.0])).unwrap();
        with_config(&p, || super::polyline_section(&mut host, &format!("SURF=EG #{h:X}")));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        with_config(&p, || super::polyline_section(&mut host, "DEL=DEAD"));
        assert!(host.errors.last().unwrap().contains("No polyline section 'DEAD' is stored"), "{:?}", host.errors);
        assert_eq!(p.polyline_sections().len(), 1, "the stored section is kept");
        assert!(tagged(&host, &format!("{h:X}")) > 0, "its view is kept");
    }

    // --- The dialog ---

    fn dialog(surfaces: &[&str]) -> PolylineSectionDialog {
        PolylineSectionDialog::new(surfaces.iter().map(|s| s.to_string()).collect())
    }

    fn submit(d: &mut PolylineSectionDialog, surf: &str) -> CommandStep {
        let v = std::collections::HashMap::from([("surf".to_string(), DialogValue::Text(surf.into()))]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn dispatch_of(step: CommandStep) -> String {
        match step {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    #[test]
    fn the_dialog_checks_the_surface_then_picks_the_path() {
        let mut d = dialog(&["Existing Ground", "Rock"]);
        assert_eq!(d.modal_dialog().unwrap().title, "Polyline Section");
        assert!(!d.needs_object_pick(), "no pick before OK");
        // Blank with several surfaces: one must be named.
        assert!(matches!(submit(&mut d, ""), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_some(), "the dialog stays open");
        assert!(d.error.as_deref().unwrap().contains("Name one surface"), "{:?}", d.error);
        // A name: the typed line carries its stored spelling.
        assert!(matches!(submit(&mut d, "Existing Ground"), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none(), "the dialog is gone after OK");
        assert!(d.needs_object_pick());
        assert!(d.prompt().contains("Select the line, arc or polyline"), "{}", d.prompt());
        assert_eq!(dispatch_of(d.on_object_pick(Handle::from(0xA2u64), [0.0; 3])), "RD_POLYSECTION SURF=Existing_Ground #A2");
    }

    #[test]
    fn a_single_surface_is_the_default_and_bad_ones_reopen() {
        let mut d = dialog(&["EG"]);
        assert!(matches!(submit(&mut d, ""), CommandStep::NeedPoint));
        assert_eq!(dispatch_of(d.on_object_pick(Handle::from(0x1Fu64), [0.0; 3])), "RD_POLYSECTION SURF=EG #1F");
        // An unknown surface reopens the dialog with the message.
        let mut d = dialog(&["EG", "Rock"]);
        assert!(matches!(submit(&mut d, "Lava"), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_some(), "the dialog stays open");
        assert!(d.error.as_deref().unwrap().contains("No surface named 'Lava'"), "{:?}", d.error);
        // Enter at the pick cancels; Cancel closes it.
        assert!(matches!(submit(&mut d, "Rock"), CommandStep::NeedPoint));
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        let mut d = dialog(&["EG"]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }
}
