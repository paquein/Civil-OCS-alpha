// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_SURFVOLTIN`: a stored TIN volume surface (Civil 3D's TIN volume
//! surface): the exact overlay of two surfaces, each vertex at the
//! comparison's elevation minus the base's. The sister of `RD_SURFVOLGRID`
//! (`surface_dem.rs`), whose dialog checks it shares.

use super::surface_dem::{cut_fill_line, next_volume_name, volume_name_tokens, volume_reads_back};
use super::*;
use civil_engine::surface::{Analysis, AnalysisKind, Definition, SurfaceData};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// The cut/fill map a new volume surface starts with (`MAP=` on
/// `RD_SURFVOLTIN` and `RD_SURFVOLGRID`, and the "Cut/fill map" choice of
/// their dialogs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum CutFillMap {
    #[default]
    Off,
    /// `MAP=on`: depth ranges, cut in reds, fill in blues
    /// (`RD_SURFSTYLE ANALYSIS=cutfill BANDS=on`).
    Ranges,
    /// `MAP=two`: plain red cut, green fill
    /// (`RD_SURFSTYLE ANALYSIS=cutfill CUTFILLCOLOR=two BANDS=on`).
    Two,
}

impl CutFillMap {
    /// The dialogs' choices, in [`CutFillMap::index`] order.
    pub(super) const CHOICES: [&'static str; 3] = ["off", "shaded ranges", "two colours (red cut, green fill)"];

    /// `MAP=`'s value: `on` (or `ranges`), `two`, `off`.
    pub(super) fn parse(v: &str) -> Result<Self, String> {
        match v.to_ascii_lowercase().as_str() {
            "on" | "yes" | "1" | "true" | "ranges" | "shaded" => Ok(Self::Ranges),
            "two" | "2" => Ok(Self::Two),
            "off" | "no" | "0" | "false" => Ok(Self::Off),
            _ => Err(format!("MAP={v}: use on, two or off")),
        }
    }

    /// The value the typed form reads back as this.
    pub(super) fn token(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Ranges => "on",
            Self::Two => "two",
        }
    }

    pub(super) fn index(self) -> usize {
        match self {
            Self::Off => 0,
            Self::Ranges => 1,
            Self::Two => 2,
        }
    }

    pub(super) fn from_index(i: usize) -> Self {
        match i {
            1 => Self::Ranges,
            2 => Self::Two,
            _ => Self::Off,
        }
    }
}

/// `DEPTHLABELS=`'s value on the volume surface commands: on or off.
pub(super) fn parse_depth_labels(v: &str) -> Result<bool, String> {
    match v.to_ascii_lowercase().as_str() {
        "on" | "yes" | "1" | "true" => Ok(true),
        "off" | "no" | "0" | "false" => Ok(false),
        _ => Err(format!("DEPTHLABELS={v}: use on or off")),
    }
}

/// The typed `RD_SURFVOLTIN` arguments, or a message. Shared with
/// [`SurfVolTinDialog`], so its line reads as the typed form does.
#[derive(Debug)]
struct VolTinArgs {
    /// The new surface's name token: `_` for each space, as typed.
    name: String,
    base: String,
    comp: String,
    /// `MAP=`: the cut/fill map from the start.
    map: CutFillMap,
    /// `DEPTHLABELS=on`: depth labels from the start.
    depth_labels: bool,
}

/// `args` as `RD_SURFVOLTIN` reads them.
fn voltin_args(args: &str) -> Result<VolTinArgs, String> {
    let usage = "Usage: RD_SURFVOLTIN <name> BASE=<surface> COMP=<surface> [MAP=on|two|off] [DEPTHLABELS=on|off] (spaces in names as _)";
    let (opts, _, name) = split_args(args);
    if name.is_empty() {
        return Err(usage.into());
    }
    let (mut base, mut comp, mut map, mut depth_labels) = (None, None, CutFillMap::Off, false);
    for (k, v) in &opts {
        match k.as_str() {
            "BASE" => base = Some(v.clone()),
            "COMP" => comp = Some(v.clone()),
            "MAP" => map = CutFillMap::parse(v)?,
            "DEPTHLABELS" => depth_labels = parse_depth_labels(v)?,
            _ => return Err(format!("Unknown option '{k}' (BASE, COMP, MAP, DEPTHLABELS). {usage}")),
        }
    }
    let (Some(base), Some(comp)) = (base, comp) else {
        return Err(usage.into());
    };
    Ok(VolTinArgs { name, base, comp, map, depth_labels })
}

/// Volume surface `s` (a `TinVolume`) overlaid again from its sources as
/// they are now; `surfaces` is the project's surfaces. Keeps its name only
/// (the default style, no boundaries or edits), as `SurfaceData::build`
/// gives a grid volume: the callers put the description and style back and
/// re-apply boundaries and edits. Any other surface comes back as is.
pub(super) fn overlaid(s: &SurfaceData, surfaces: &[SurfaceData]) -> Result<SurfaceData, String> {
    let Definition::TinVolume { base, comparison } = &s.definition else {
        return Ok(s.clone());
    };
    let find = |n: &str, role: &str| {
        surfaces.iter().find(|x| x.name.eq_ignore_ascii_case(n)).ok_or_else(|| format!("Surface '{n}', the {role} of volume surface '{}', is gone.", s.name))
    };
    let (b, c) = (find(base, "base")?, find(comparison, "comparison")?);
    SurfaceData::tin_volume(&s.name, &b.name, &c.name, &b.tin, &c.tin).map_err(|e| format!("Surface '{}': {e}", s.name))
}

/// [`overlaid`] from the sources as saved in `p` now; the project's
/// surfaces are read only for a TIN volume surface. The error is the line
/// RD_SURFREBUILD prints: "<name>: not overlaid: …".
pub(super) fn overlaid_saved(p: &Project, s: &SurfaceData) -> Result<SurfaceData, String> {
    if !matches!(s.definition, Definition::TinVolume { .. }) {
        return Ok(s.clone());
    }
    overlaid(s, &p.surfaces()).map_err(|e| format!("{}: not overlaid: {e}", s.name))
}

/// Give a new volume surface's style its `MAP=` and `DEPTHLABELS=`: the
/// cut/fill analysis in 5 depth steps or in two colours, banded
/// (`RD_SURFSTYLE ANALYSIS=cutfill [CUTFILLCOLOR=two] BANDS=on`), and
/// depth labels on the automatic grid (`DEPTHLABELS=on`). `Off` and
/// `false` leave the style as it is.
pub(super) fn apply_map(style: &mut civil_engine::surface::SurfaceStyle, map: CutFillMap, depth_labels: bool) {
    if map != CutFillMap::Off {
        let mut a = Analysis::equal(AnalysisKind::CutFill, 5);
        if map == CutFillMap::Two {
            a.cut_fill_colors = civil_engine::surface::CutFillColors::Two;
        }
        style.analysis = Some(a);
        style.bands = true;
    }
    if depth_labels {
        style.depth_labels = true;
    }
}

/// What the command's line says about the map and labels it set, after
/// the depth range: "; cut/fill map on (RD_SURFSTYLE <name> ANALYSIS=cutfill
/// BANDS=on); depth labels on (DEPTHLABELS=on)". Empty with neither.
pub(super) fn map_note(name: &str, map: CutFillMap, depth_labels: bool) -> String {
    let name = name.replace(' ', "_");
    let mut s = match map {
        CutFillMap::Off => String::new(),
        CutFillMap::Ranges => format!("; cut/fill map on (RD_SURFSTYLE {name} ANALYSIS=cutfill BANDS=on)"),
        CutFillMap::Two => format!("; two-colour cut/fill map on (RD_SURFSTYLE {name} ANALYSIS=cutfill CUTFILLCOLOR=two BANDS=on)"),
    };
    if depth_labels {
        s.push_str(&format!("; depth labels on (RD_SURFSTYLE {name} DEPTHLABELS=on)"));
    }
    s
}

/// The map and depth-label controls of the volume surface dialogs, after
/// the surfaces: the "Cut/fill map" choice and the "Depth labels" tick.
pub(super) fn map_controls(d: DialogDef, map: CutFillMap, depth_labels: bool) -> DialogDef {
    d.with_control(DialogControl::Choice { id: "map".into(), label: "Cut/fill map:".into(), options: CutFillMap::CHOICES.iter().map(|s| s.to_string()).collect(), default_index: map.index() })
        .with_control(DialogControl::Checkbox { id: "depthlabels".into(), label: "Depth labels (C/F numbers on a grid)".into(), default: depth_labels })
}

/// The map and depth-label values a volume surface dialog was given, or
/// `was` where a control is missing.
pub(super) fn take_map(values: &std::collections::HashMap<String, DialogValue>, was: (CutFillMap, bool)) -> (CutFillMap, bool) {
    let map = match values.get("map") {
        Some(DialogValue::Choice { index, .. }) if *index < CutFillMap::CHOICES.len() => CutFillMap::from_index(*index),
        _ => was.0,
    };
    let depth_labels = match values.get("depthlabels") {
        Some(DialogValue::Bool(b)) => *b,
        _ => was.1,
    };
    (map, depth_labels)
}

/// `RD_SURFVOLTIN <name> BASE=<surface> COMP=<surface> [MAP=on|two|off]
/// [DEPTHLABELS=on|off]`: a new
/// stored TIN volume surface (Civil 3D's TIN volume surface): the two
/// surfaces' triangles overlaid exactly, every vertex at the comparison's
/// elevation minus the base's (cut below zero, fill above), nothing where
/// either surface is missing (outside it, or in a hole). Its cut and fill
/// are RD_SURFVOLUME's exact figures. `MAP=on` turns the cut/fill colour
/// map on from the start (`two`: plain red cut, green fill), and
/// `DEPTHLABELS=on` the depth labels. RD_SURFREBUILD overlays the two
/// surfaces again. Spaces in names as `_`. Bare, with two surfaces,
/// [`SurfVolTinDialog`] asks for them; with fewer it says so.
pub fn surf_voltin(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match SurfVolTinDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' needs two surfaces for a TIN volume. Make them with RD_SURFCREATE.", p.name)),
            };
        }
        let a = voltin_args(args)?;
        let p = project::current(host)?;
        let surfaces = p.surfaces();
        let names: Vec<&str> = surfaces.iter().map(|s| s.name.as_str()).collect();
        // A new surface's name: the same only in the same spelling (any
        // case); a typed `_` stands for a space unless a surface has that
        // name already.
        let name = if find_stored(&names, &a.name).is_some() { a.name.clone() } else { a.name.replace('_', " ") };
        if let Some(i) = find_stored(&names, &name) {
            return Err(format!("Surface '{}' already exists; give another name.", surfaces[i].name));
        }
        let list = || names.join(", ");
        let source = |n: &str| find_named(&names, n).map(|i| &surfaces[i]).ok_or_else(|| format!("No surface named '{n}' in project '{}' (surfaces: {})", p.name, list()));
        let (b, c) = (source(&a.base)?, source(&a.comp)?);
        let mut s = SurfaceData::tin_volume(&name, &b.name, &c.name, &b.tin, &c.tin).map_err(|e| format!("'{}' → '{}': {e}", b.name, c.name))?;
        apply_map(&mut s.style, a.map, a.depth_labels);
        host.push_undo(&undo_cmd("RD_SURFVOLTIN"));
        p.save_surface(&s)?;
        draw_surface(host, &p, &s);
        host.bump_geometry();
        host.set_dirty();
        let (lo, hi) = s.tin.z_range();
        let map = map_note(&name, a.map, a.depth_labels);
        host.push_info(&format!(
            "Civil-OCS: TIN volume surface '{name}' ('{}' → '{}'), {} triangles: {}; depth {lo:.3} to {hi:.3}{map}.",
            b.name,
            c.name,
            s.tin.triangles.len(),
            cut_fill_line(s.tin.cut_fill_volume()),
        ));
        Ok(())
    });
}

/// The bare `RD_SURFVOLTIN` dialog: the new surface's name (the next free
/// `Volume Surface n`), the base and comparison surfaces, the cut/fill
/// map to show (shaded ranges by default) and whether to add depth labels
/// (off). OK checks the values as the typed form would and dispatches it;
/// a refusal reopens the dialog with the message and the values as given.
/// Cancel changes nothing.
struct SurfVolTinDialog {
    surfaces: Vec<String>,
    name: String,
    base: usize,
    comp: usize,
    map: CutFillMap,
    depth_labels: bool,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl SurfVolTinDialog {
    fn new(surfaces: Vec<String>) -> Self {
        let name = next_volume_name(&surfaces);
        let comp = usize::from(surfaces.len() > 1);
        Self { surfaces, name, base: 0, comp, map: CutFillMap::Ranges, depth_labels: false, error: None, closed: false }
    }

    /// `None` with fewer than two surfaces.
    fn from_project(p: &Project) -> Option<Self> {
        let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        (surfaces.len() >= 2).then(|| Self::new(surfaces))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("TIN Volume Surface").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not created: {e}"), align_h: None });
        }
        let d = d.with_control(DialogControl::InfoText {
            text: "A new surface of the comparison's elevations over the base's, exact: the two surfaces' triangles overlaid. The cut/fill map shades depth ranges (cut in reds, fill in blues) or uses two plain colours.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Text { id: "name".into(), label: "New surface name:".into(), default: self.name.clone() })
        .with_control(DialogControl::Choice { id: "base".into(), label: "Base surface:".into(), options: self.surfaces.clone(), default_index: self.base })
        .with_control(DialogControl::Choice { id: "comp".into(), label: "Comparison surface:".into(), options: self.surfaces.clone(), default_index: self.comp });
        map_controls(d, self.map, self.depth_labels).submit_label("Create")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("BASE", "Base surface"), ("COMP", "Comparison surface")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let choice = |id: &str, n: usize, was: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => *index,
            _ => was,
        };
        self.base = choice("base", self.surfaces.len(), self.base);
        self.comp = choice("comp", self.surfaces.len(), self.comp);
        if let Some(DialogValue::Text(t)) = values.get("name") {
            self.name = t.trim().to_owned();
        }
        (self.map, self.depth_labels) = take_map(values, (self.map, self.depth_labels));
        let (_, name_token, base_token, comp_token) = volume_name_tokens(&self.surfaces, &self.name, self.base, self.comp)?;
        // The typed form's own checks, on the line OK would dispatch.
        let args = format!("{name_token} BASE={base_token} COMP={comp_token} MAP={} DEPTHLABELS={}", self.map.token(), if self.depth_labels { "on" } else { "off" });
        let parsed = voltin_args(&args)?;
        volume_reads_back(&self.surfaces, &name_token, self.base, self.comp, (&parsed.name, &parsed.base, &parsed.comp))?;
        Ok(format!("RD_SURFVOLTIN {args}"))
    }
}

impl InteractiveCommand for SurfVolTinDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SURFVOLTIN  {e}. Fix the values:"),
            None => "RD_SURFVOLTIN  TIN volume surface:".into(),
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
    use crate::project::Settings;
    use civil_engine::surface::Tin;
    use civil_engine::Point;
    use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};

    /// The fake host: a real `CadDocument`, the command line, no window.
    struct TestHost {
        doc: Document,
        records: std::collections::HashMap<u64, ExtendedDataRecord>,
        undo: Vec<String>,
        infos: Vec<String>,
        errors: Vec<String>,
    }

    impl TestHost {
        fn new() -> Self {
            Self { doc: Document::new(), records: Default::default(), undo: Vec::new(), infos: Vec::new(), errors: Vec::new() }
        }
        fn on_layer(&self, layer: &str) -> Vec<&EntityType> {
            self.doc.entities().filter(|e| e.common().layer == layer).collect()
        }
        fn texts_on(&self, layer: &str) -> Vec<String> {
            self.on_layer(layer).into_iter().filter_map(|e| match e { EntityType::Text(t) => Some(t.value.clone()), _ => None }).collect()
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
        fn entities_batch(&self, handles: &[Handle]) -> Result<Vec<Option<EntityType>>, String> {
            Ok(handles.iter().map(|h| self.doc.get_entity(*h).cloned()).collect())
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
    }

    /// Point the plugin's settings at `p` for the duration of `f` (see
    /// `grading_hunt::with_config`).
    fn with_config<T>(p: &Project, f: impl FnOnce() -> T) -> T {
        let _guard = crate::project::tests::CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let config = civil_engine::test_support::TempDir::new("ocs-config-voltin");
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

    fn reloaded(p: &Project) -> Project {
        Project::open(p.dir.parent().expect("a project under a root"), &p.name).unwrap()
    }

    /// A TIN over the square 0–100 with inner points `inner`, z from `z`.
    fn square(name: &str, inner: &[(f64, f64)], z: &dyn Fn(f64, f64) -> f64) -> SurfaceData {
        let mut pts = vec![(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (100.0, 100.0)];
        pts.extend_from_slice(inner);
        let pts: Vec<_> = pts.iter().map(|&(n, e)| (Point::new(n, e), z(n, e))).collect();
        let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
        SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
    }

    /// EG rolling, FG a plane crossing it: cut in the west, fill in the east.
    fn project(tag: &str) -> Project {
        let p = crate::project::tests::temp_project(tag);
        p.save_surface(&square("EG", &[(30.0, 20.0), (70.0, 60.0), (20.0, 80.0)], &|n, e| 10.0 + n / 200.0 - e / 300.0)).unwrap();
        p.save_surface(&square("Finished Grade", &[(50.0, 50.0), (85.0, 15.0)], &|_, e| 10.0 + (e - 45.0) / 50.0)).unwrap();
        p
    }

    /// "cut X m³, fill Y m³" from a command's line.
    fn cut_fill_of(line: &str) -> (f64, f64) {
        let num = |key: &str| {
            let at = line.find(key).unwrap_or_else(|| panic!("no {key:?} in {line}")) + key.len();
            line[at..].split_whitespace().next().unwrap().parse::<f64>().unwrap()
        };
        (num("cut "), num("fill "))
    }

    #[test]
    fn args_read_as_the_grid_form_does() {
        let a = voltin_args("Volume_Surface_1 BASE=EG COMP=Finished_Grade").unwrap();
        assert_eq!((a.name.as_str(), a.base.as_str(), a.comp.as_str(), a.map, a.depth_labels), ("Volume_Surface_1", "EG", "Finished_Grade", CutFillMap::Off, false));
        assert_eq!(voltin_args("V base=EG comp=FG map=ON").unwrap().map, CutFillMap::Ranges);
        let a = voltin_args("V base=EG comp=FG MAP=two DEPTHLABELS=on").unwrap();
        assert_eq!((a.map, a.depth_labels), (CutFillMap::Two, true));
        for (bad, want) in [("", "Usage"), ("V BASE=EG", "Usage"), ("V BASE=EG COMP=FG GRID=5", "Unknown option 'GRID'"), ("V BASE=EG COMP=FG MAP=maybe", "use on, two or off"), ("V BASE=EG COMP=FG DEPTHLABELS=x", "DEPTHLABELS=x: use on or off")] {
            assert!(voltin_args(bad).unwrap_err().contains(want), "{bad:?}");
        }
    }

    /// The stored surface is the exact overlay: its cut and fill are what
    /// RD_SURFVOLUME prints for the same two surfaces, and it is drawn and
    /// saved with its sources in its definition.
    #[test]
    fn creates_the_exact_volume_surface() {
        let p = project("voltin");
        let mut host = TestHost::new();
        with_config(&p, || super::super::surf_volume(&mut host, "EG Finished_Grade"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let exact = cut_fill_of(host.infos.last().unwrap());
        assert!(exact.0 > 100.0 && exact.1 > 100.0, "{exact:?}");
        host.infos.clear();
        with_config(&p, || surf_voltin(&mut host, "Volume_Surface_1 BASE=EG COMP=Finished_Grade"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let line = host.infos.last().unwrap();
        assert!(line.starts_with("Civil-OCS: TIN volume surface 'Volume Surface 1' ('EG' → 'Finished Grade')"), "{line}");
        assert_eq!(cut_fill_of(line), exact, "{line}");
        assert!(!line.contains("cut/fill map"), "{line}");
        assert_eq!(host.undo, ["TIN Volume Surface"]);
        let s = reloaded(&p).surface("Volume Surface 1").unwrap();
        assert_eq!(s.definition, Definition::TinVolume { base: "EG".into(), comparison: "Finished Grade".into() });
        assert!(s.style.analysis.is_none() && !s.style.bands);
        let (cut, fill, _) = s.tin.cut_fill_volume();
        assert!((cut - exact.0).abs() < 0.06 && (fill - exact.1).abs() < 0.06, "{cut} {fill} vs {exact:?}");
        // Drawn: contours of depth (the zero contour is the daylight line).
        assert!(!host.on_layer(draw::LAYER_TOPO_MAJOR).is_empty() || !host.on_layer(draw::LAYER_TOPO_MINOR).is_empty());
        // The sources can't be deleted while it exists, and renaming one follows.
        let deps = p.core().surface_dependents("EG");
        assert_eq!(deps.volumes, ["Volume Surface 1"]);
        assert!(deps.is_blocked());
        p.rename_surface("Finished Grade", "FG").unwrap();
        let s = reloaded(&p).surface("Volume Surface 1").unwrap();
        assert_eq!(s.definition.volume_sources(), Some(("EG", "FG")));
        // Refusals: a name in use, a missing source, the same surface twice.
        for (bad, want) in [
            ("Volume_Surface_1 BASE=EG COMP=FG", "already exists"),
            ("V2 BASE=EG COMP=Old", "No surface named 'Old'"),
            ("V2 BASE=EG COMP=eg", "both 'EG'"),
            ("V2 BASE=EG COMP=Volume_Surface_1 MAP=x", "use on, two or off"),
        ] {
            let mut host = TestHost::new();
            with_config(&p, || surf_voltin(&mut host, bad));
            assert!(host.errors.last().is_some_and(|e| e.contains(want)), "{bad}: {:?}", host.errors);
        }
        assert!(p.surface("V2").is_err());
    }

    /// MAP=on stores the cut/fill analysis, banded, and the drawing has the
    /// bands on C-TOPO-BAND; RD_SURFSTYLE lists the ranges as cut and fill
    /// depths with zero as a break, and the legend table reads the same.
    #[test]
    fn map_on_gives_the_cut_fill_bands_and_legend() {
        let p = project("voltin-map");
        let mut host = TestHost::new();
        with_config(&p, || surf_voltin(&mut host, "V BASE=EG COMP=Finished_Grade MAP=on"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(host.infos.last().unwrap().contains("cut/fill map on (RD_SURFSTYLE V ANALYSIS=cutfill BANDS=on)"));
        let s = reloaded(&p).surface("V").unwrap();
        let a = s.style.analysis.clone().unwrap();
        assert_eq!((a.kind, a.ranges, a.breaks.clone(), s.style.bands), (AnalysisKind::CutFill, 5, None, true));
        let pieces: usize = s.tin.analysis_pieces(&a).iter().map(|v| v.len()).sum();
        assert_eq!(host.on_layer(draw::LAYER_TOPO_BAND).len(), pieces);
        assert!(host.on_layer(draw::LAYER_TOPO_ANLS).is_empty());
        // The bounds never straddle zero, and cut is red, fill blue.
        let (_, bounds) = s.tin.analysis(&a);
        assert!(bounds.iter().all(|&(lo, hi)| hi <= 0.0 || lo >= 0.0), "{bounds:?}");
        assert!(bounds.iter().any(|&(_, hi)| hi <= 0.0) && bounds.iter().any(|&(lo, _)| lo >= 0.0), "{bounds:?}");
        for (k, &(lo, hi)) in bounds.iter().enumerate() {
            let (r, g, b) = draw::range_color(&a, &bounds, k);
            if hi <= 0.0 {
                assert!(r > g && r > b, "cut range {k} ({lo}, {hi}) is red: {r} {g} {b}");
            } else {
                assert!(b > r && b > g, "fill range {k} ({lo}, {hi}) is blue: {r} {g} {b}");
            }
        }
        // Deeper is darker on each side.
        let lum = |k: usize| {
            let (r, g, b) = draw::range_color(&a, &bounds, k);
            r as u32 + g as u32 + b as u32
        };
        let cut: Vec<usize> = (0..bounds.len()).filter(|&k| bounds[k].1 <= 0.0).collect();
        let fill: Vec<usize> = (0..bounds.len()).filter(|&k| bounds[k].0 >= 0.0).collect();
        assert!(cut.windows(2).all(|w| lum(w[0]) < lum(w[1])), "deepest cut first, darkest");
        assert!(fill.windows(2).all(|w| lum(w[0]) > lum(w[1])), "deepest fill last, darkest");
        // The command line listing.
        host.infos.clear();
        with_config(&p, || super::super::surf_style(&mut host, "V"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let out = host.infos.join("\n");
        assert!(out.contains("ANALYSIS=CutFill RANGES=5"), "{out}");
        assert!(out.contains(": Cut ") && out.contains(": Fill "), "{out}");
        // The legend table.
        with_config(&p, || super::super::surf_legend(&mut host, "V AT=0,0"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let texts = host.texts_on(draw::LAYER_SURF_LEGD);
        assert!(texts.iter().any(|t| t == "Cut/Fill Analysis — V"), "{texts:?}");
        assert!(texts.iter().any(|t| t.starts_with("Cut ") && t.ends_with(" m")), "{texts:?}");
        assert!(texts.iter().any(|t| t.starts_with("Fill 0.00–")), "{texts:?}");
        assert!(texts.iter().any(|t| t == "Range"), "{texts:?}");
        // User breaks keep zero: −0.5 and 0.5 give four ranges.
        with_config(&p, || super::super::surf_style(&mut host, "V BREAKS=-0.5,0.5"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let s = reloaded(&p).surface("V").unwrap();
        let (_, bounds) = s.tin.analysis(s.style.analysis.as_ref().unwrap());
        assert_eq!(bounds.len(), 4, "{bounds:?}");
        assert_eq!((bounds[1].1, bounds[2].0), (0.0, 0.0));
    }

    /// The cut/fill analysis is for volume surfaces only; a grid volume
    /// surface takes it too.
    #[test]
    fn cut_fill_analysis_needs_a_volume_surface() {
        let p = project("voltin-refuse");
        let mut host = TestHost::new();
        with_config(&p, || super::super::surf_style(&mut host, "EG ANALYSIS=cutfill"));
        assert!(host.errors.last().is_some_and(|e| e.contains("ANALYSIS=cutfill needs a volume surface")), "{:?}", host.errors);
        assert!(p.surface("EG").unwrap().style.analysis.is_none());
        host.errors.clear();
        with_config(&p, || super::super::surf_volgrid(&mut host, "G BASE=EG COMP=Finished_Grade GRID=5"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        with_config(&p, || super::super::surf_style(&mut host, "G ANALYSIS=cutfill BANDS=on CONTOURCOLOR=range"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let s = reloaded(&p).surface("G").unwrap();
        assert_eq!(s.style.analysis.map(|a| a.kind), Some(AnalysisKind::CutFill));
        assert!(!host.on_layer(draw::LAYER_TOPO_BAND).is_empty());
    }

    /// MAP=two DEPTHLABELS=on: two bands (plain red cut, green fill) split
    /// at zero, depth labels on C-TOPO-DPTH coloured by sign on the
    /// automatic grid, the legend with a Cut and a Fill row and their
    /// volumes; RD_SURFUNDRAW takes the labels too and RD_SURFDRAW brings
    /// them back; a grid over the cap and the other refusals; and
    /// RD_SURFVOLGRID takes the same options.
    #[test]
    fn two_colour_map_and_depth_labels() {
        use ocs_plugin_api::host::codec::types::Color;
        let rgb = |(r, g, b): (u8, u8, u8)| format!("{:?}", Color::Rgb { r, g, b });
        let p = project("voltin-two");
        let mut host = TestHost::new();
        with_config(&p, || surf_voltin(&mut host, "V BASE=EG COMP=Finished_Grade MAP=two DEPTHLABELS=on"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let info = host.infos.last().unwrap().clone();
        assert!(info.contains("two-colour cut/fill map on (RD_SURFSTYLE V ANALYSIS=cutfill CUTFILLCOLOR=two BANDS=on); depth labels on (RD_SURFSTYLE V DEPTHLABELS=on)"), "{info}");
        let s = reloaded(&p).surface("V").unwrap();
        let a = s.style.analysis.clone().unwrap();
        assert!(a.two_tone() && a.ranges == 5 && s.style.bands && s.style.depth_labels && s.style.depth_grid.is_none());
        // Two ranges split exactly at zero, red and green, two band colours.
        let (_, bounds) = s.tin.analysis(&a);
        let (lo, hi) = s.tin.z_range();
        assert_eq!(bounds, vec![(lo, 0.0), (0.0, hi)]);
        assert_eq!((draw::range_color(&a, &bounds, 0), draw::range_color(&a, &bounds, 1)), (draw::CUT_COLOR, draw::FILL_COLOR));
        let colors: std::collections::BTreeSet<String> = host.on_layer(draw::LAYER_TOPO_BAND).iter().map(|e| format!("{:?}", e.common().color)).collect();
        assert_eq!(colors, [rgb(draw::CUT_COLOR), rgb(draw::FILL_COLOR)].into_iter().collect::<std::collections::BTreeSet<String>>());
        assert!(host.on_layer(draw::LAYER_TOPO_ANLS).is_empty());
        // Depth labels: C/F text on the 10 m automatic grid (100 m square),
        // coloured by sign, one per label the engine gives.
        let step = draw::depth_grid_step(&s.tin, &s.style);
        assert_eq!(step, 10.0);
        let labels = s.tin.depth_labels(step);
        assert!(labels.iter().any(|l| l.is_cut()) && labels.iter().any(|l| !l.is_cut()), "{labels:?}");
        let drawn = host.on_layer(draw::LAYER_TOPO_DPTH);
        assert_eq!(drawn.len(), labels.len());
        for (e, l) in drawn.iter().zip(&labels) {
            let EntityType::Text(t) = e else { panic!("{e:?}") };
            assert_eq!(t.value, l.text());
            assert_eq!(format!("{:?}", e.common().color), rgb(if l.is_cut() { draw::CUT_COLOR } else { draw::FILL_COLOR }), "{}", t.value);
            assert!((t.height - p.label_set().text_height).abs() < 1e-9);
            let at = t.alignment_point.unwrap_or(t.insertion_point);
            assert!((at.x - l.at.e).abs() < 1e-9 && (at.y - l.at.n).abs() < 1e-9, "{t:?}");
        }
        // The legend: a Cut and a Fill row, each with its volume.
        with_config(&p, || super::super::surf_legend(&mut host, "V AT=0,0"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let texts = host.texts_on(draw::LAYER_SURF_LEGD);
        assert!(texts.iter().any(|t| t.starts_with("Cut (to ")) && texts.iter().any(|t| t.starts_with("Fill (to ")) && texts.iter().any(|t| t == "Volume (m³)"), "{texts:?}");
        let (cut, fill, _) = s.tin.cut_fill_volume();
        assert!(texts.contains(&format!("{cut:.2}")) && texts.contains(&format!("{fill:.2}")), "{texts:?}");
        // The listing.
        host.infos.clear();
        with_config(&p, || super::super::surf_style(&mut host, "V"));
        let out = host.infos.join("\n");
        assert!(out.contains("ANALYSIS=CutFill RANGES=5 CUTFILLCOLOR=two") && out.contains("DEPTHLABELS=on DEPTHGRID=auto") && out.contains("Depth labels every 10 m (auto): "), "{out}");
        assert!(out.contains("1: Cut (to ") && out.contains("2: Fill (to "), "{out}");
        // Undraw takes the labels and bands; draw brings them back.
        with_config(&p, || super::super::surf_undraw(&mut host, "V"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(host.on_layer(draw::LAYER_TOPO_DPTH).is_empty() && host.on_layer(draw::LAYER_TOPO_BAND).is_empty());
        with_config(&p, || super::super::surf_draw(&mut host, "V"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(host.on_layer(draw::LAYER_TOPO_DPTH).len(), labels.len());
        // DEPTHGRID=2 is 51 × 51 points, over the cap: refused with the step
        // to use; 5 is fine and redraws the grid.
        with_config(&p, || super::super::surf_style(&mut host, "V DEPTHGRID=2"));
        assert!(host.errors.last().is_some_and(|e| e.contains("2601 points") && e.contains("over the 2000 allowed") && e.contains("use DEPTHGRID=10")), "{:?}", host.errors);
        assert!(reloaded(&p).surface("V").unwrap().style.depth_grid.is_none(), "not saved");
        host.errors.clear();
        with_config(&p, || super::super::surf_style(&mut host, "V DEPTHGRID=5"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(reloaded(&p).surface("V").unwrap().style.depth_grid, Some(5.0));
        assert_eq!(host.on_layer(draw::LAYER_TOPO_DPTH).len(), s.tin.depth_labels(5.0).len());
        // Back to the shaded ranges: five-odd ranges again, labels still on.
        with_config(&p, || super::super::surf_style(&mut host, "V CUTFILLCOLOR=ranges"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let s2 = reloaded(&p).surface("V").unwrap();
        assert!(!s2.style.analysis.as_ref().unwrap().two_tone() && s2.style.depth_labels);
        assert!(host.on_layer(draw::LAYER_TOPO_BAND).len() > 2);
        // DEPTHLABELS=off clears the layer.
        with_config(&p, || super::super::surf_style(&mut host, "V DEPTHLABELS=off"));
        assert!(host.errors.is_empty() && host.on_layer(draw::LAYER_TOPO_DPTH).is_empty(), "{:?}", host.errors);
        // Refusals: depth labels off a volume surface, two colours off the
        // cut/fill analysis, bad values.
        for (args, want) in [
            ("EG DEPTHLABELS=on", "DEPTHLABELS=on needs a volume surface"),
            ("EG ANALYSIS=elevation CUTFILLCOLOR=two", "CUTFILLCOLOR needs the cut/fill analysis"),
            ("V CUTFILLCOLOR=three", "use ranges or two"),
            ("V DEPTHGRID=0", "needs a step above 0 m"),
            ("V DEPTHLABELS=maybe", "use on or off"),
        ] {
            host.errors.clear();
            with_config(&p, || super::super::surf_style(&mut host, args));
            assert!(host.errors.last().is_some_and(|e| e.contains(want)), "{args}: {:?}", host.errors);
        }
        assert!(!reloaded(&p).surface("EG").unwrap().style.depth_labels);
        host.errors.clear();
        with_config(&p, || super::super::surf_style(&mut host, "EG DEPTHLABELS=off DEPTHGRID=auto"));
        assert!(host.errors.is_empty(), "off is fine anywhere: {:?}", host.errors);
        // RD_SURFVOLGRID takes the same options.
        with_config(&p, || super::super::surf_volgrid(&mut host, "G BASE=EG COMP=Finished_Grade GRID=5 MAP=two DEPTHLABELS=on"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let g = reloaded(&p).surface("G").unwrap();
        assert!(g.style.analysis.as_ref().is_some_and(|a| a.two_tone()) && g.style.bands && g.style.depth_labels);
        assert!(host.infos.last().unwrap().contains("two-colour cut/fill map on (RD_SURFSTYLE G ANALYSIS=cutfill CUTFILLCOLOR=two BANDS=on); depth labels on (RD_SURFSTYLE G DEPTHLABELS=on)"), "{:?}", host.infos.last());
        let g_labels = g.tin.depth_labels(draw::depth_grid_step(&g.tin, &g.style)).len();
        assert!(g_labels > 0);
        assert_eq!(host.on_layer(draw::LAYER_TOPO_DPTH).len(), g_labels, "only G's labels are drawn now");
        host.errors.clear();
        with_config(&p, || super::super::surf_volgrid(&mut host, "G2 BASE=EG COMP=Finished_Grade GRID=5 MAP=maybe"));
        assert!(host.errors.last().is_some_and(|e| e.contains("MAP=maybe: use on, two or off")), "{:?}", host.errors);
        with_config(&p, || super::super::surf_volgrid(&mut host, "G2 BASE=EG COMP=Finished_Grade GRID=5 MAP=on"));
        assert!(host.errors.len() == 1, "{:?}", host.errors);
        let g2 = reloaded(&p).surface("G2").unwrap();
        assert!(g2.style.analysis.as_ref().is_some_and(|a| !a.two_tone() && a.ranges == 5) && g2.style.bands && !g2.style.depth_labels);
    }

    /// A rebuild overlays the sources as they are now: raising the
    /// comparison deepens the fill; a boundary added to it is kept and
    /// re-applied, as on a grid volume surface.
    #[test]
    fn rebuild_overlays_the_sources_again() {
        let p = project("voltin-rebuild");
        let mut host = TestHost::new();
        with_config(&p, || surf_voltin(&mut host, "V BASE=EG COMP=Finished_Grade"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let before = p.surface("V").unwrap();
        let order: Vec<String> = super::super::surface_dem::rebuild_order(p.surfaces()).into_iter().map(|s| s.name).collect();
        assert_eq!(order.last().map(String::as_str), Some("V"));
        // Finished Grade raised by 1 m and saved: the overlay follows.
        let mut fg = p.surface("Finished Grade").unwrap();
        for v in fg.tin.vertices.iter_mut() {
            v[2] += 1.0;
        }
        p.save_surface(&fg).unwrap();
        let after = overlaid_saved(&p, &before).unwrap();
        assert_eq!(after.definition, before.definition);
        let (bc, bf, ba) = before.tin.cut_fill_volume();
        let (ac, af, aa) = after.tin.cut_fill_volume();
        assert!((aa - ba).abs() < 1e-6, "same overlap: {ba} vs {aa}");
        assert!(((af - ac) - (bf - bc) - 10_000.0).abs() < 1e-6, "net up by 1 m over 10 000 m²: {} → {}", bf - bc, af - ac);
        // Through RD_SURFREBUILD: the line names the overlay.
        host.infos.clear();
        with_config(&p, || super::super::surf_rebuild(&mut host, "V"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let out = host.infos.join("\n");
        assert!(out.contains("V: 'EG' → 'Finished Grade' overlaid again: cut "), "{out}");
        let (cut, fill, _) = reloaded(&p).surface("V").unwrap().tin.cut_fill_volume();
        assert!((cut - ac).abs() < 1e-6 && (fill - af).abs() < 1e-6);
        // A gone source is reported, not fatal.
        let mut lost = before.clone();
        lost.definition = Definition::TinVolume { base: "EG".into(), comparison: "Old".into() };
        let e = overlaid_saved(&p, &lost).unwrap_err();
        assert!(e.starts_with("V: not overlaid: ") && e.contains("'Old', the comparison of volume surface 'V', is gone"), "{e}");
        // Any other surface comes back as is.
        assert_eq!(overlaid_saved(&p, &fg).unwrap(), fg);
    }

    fn dialog() -> SurfVolTinDialog {
        SurfVolTinDialog::new(vec!["EG".into(), "Finished Grade".into()])
    }

    fn submit(d: &mut SurfVolTinDialog, name: &str, base: usize, comp: usize, map: bool) -> CommandStep {
        let values = std::collections::HashMap::from([
            ("name".to_string(), DialogValue::Text(name.into())),
            ("base".to_string(), DialogValue::Choice { index: base, text: d.surfaces[base].clone() }),
            ("comp".to_string(), DialogValue::Choice { index: comp, text: d.surfaces[comp].clone() }),
            ("map".to_string(), DialogValue::Choice { index: usize::from(map), text: CutFillMap::CHOICES[usize::from(map)].into() }),
            ("depthlabels".to_string(), DialogValue::Bool(false)),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(values))
    }

    fn line(d: &mut SurfVolTinDialog, name: &str, base: usize, comp: usize, map: bool) -> String {
        match submit(d, name, base, comp, map) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The dialog: the next free name, the map ticked, the line reads back.
    #[test]
    fn dialog_defaults_lines_and_refusals() {
        let d = SurfVolTinDialog::new(vec!["Volume Surface 1".into(), "EG".into(), "FG".into()]);
        assert_eq!((d.name.as_str(), d.base, d.comp, d.map, d.depth_labels), ("Volume Surface 2", 0, 1, CutFillMap::Ranges, false));
        let def = d.modal_dialog().unwrap();
        assert_eq!(def.title, "TIN Volume Surface");
        let controls: Vec<DialogControl> = def.rows.iter().flat_map(|r| r.controls.clone()).collect();
        // The map choice opens on the shaded ranges; depth labels unticked.
        assert!(controls.iter().any(|c| matches!(c, DialogControl::Choice { id, default_index: 1, options, .. } if id == "map" && options.len() == 3)), "{controls:?}");
        assert!(controls.iter().any(|c| matches!(c, DialogControl::Checkbox { id, default: false, .. } if id == "depthlabels")), "{controls:?}");
        assert!(!controls.iter().any(|c| matches!(c, DialogControl::Text { id, .. } if id == "grid")));

        let mut d = dialog();
        let l = line(&mut d, "Volume Surface 1", 0, 1, true);
        assert_eq!(l, "RD_SURFVOLTIN Volume_Surface_1 BASE=EG COMP=Finished_Grade MAP=on DEPTHLABELS=off");
        let a = voltin_args(l.strip_prefix("RD_SURFVOLTIN ").unwrap()).unwrap();
        assert_eq!((a.name.as_str(), a.base.as_str(), a.comp.as_str(), a.map, a.depth_labels), ("Volume_Surface_1", "EG", "Finished_Grade", CutFillMap::Ranges, false));
        assert!(d.closed && d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let mut d = dialog();
        assert_eq!(line(&mut d, "  New  Volume ", 1, 0, false), "RD_SURFVOLTIN New_Volume BASE=Finished_Grade COMP=EG MAP=off DEPTHLABELS=off");
        // Two colours and depth labels, as the user's main use ticks them.
        let mut d = dialog();
        let values = std::collections::HashMap::from([
            ("name".to_string(), DialogValue::Text("V".into())),
            ("base".to_string(), DialogValue::Choice { index: 0, text: "EG".into() }),
            ("comp".to_string(), DialogValue::Choice { index: 1, text: "Finished Grade".into() }),
            ("map".to_string(), DialogValue::Choice { index: 2, text: CutFillMap::CHOICES[2].into() }),
            ("depthlabels".to_string(), DialogValue::Bool(true)),
        ]);
        match d.on_dialog_response(DialogResponse::Submitted(values)) {
            CommandStep::Dispatch(l) => {
                assert_eq!(l, "RD_SURFVOLTIN V BASE=EG COMP=Finished_Grade MAP=two DEPTHLABELS=on");
                let a = voltin_args(l.strip_prefix("RD_SURFVOLTIN ").unwrap()).unwrap();
                assert_eq!((a.map, a.depth_labels), (CutFillMap::Two, true));
            }
            other => panic!("expected a dispatch, got {other:?}"),
        }

        for (name, base, comp, want) in [
            ("", 0, 1, "needs a name"),
            ("EG", 0, 1, "already exists"),
            ("Volume_Surface_1", 0, 1, "reads _ as a space"),
            ("V", 1, 1, "both 'Finished Grade'"),
            ("V=1", 0, 1, "can't hold ="),
        ] {
            let mut d = dialog();
            assert!(matches!(submit(&mut d, name, base, comp, true), CommandStep::NeedPoint), "{name}");
            assert!(d.error.as_deref().is_some_and(|e| e.contains(want)), "{name}: {:?}", d.error);
            assert!(!d.closed && d.prompt().contains(want));
            // The values are kept for the reopened dialog.
            assert_eq!((d.name.as_str(), d.base, d.comp), (name.trim(), base, comp));
        }
        let mut d = dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.closed);
    }
}
