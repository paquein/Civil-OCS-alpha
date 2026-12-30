// SPDX-License-Identifier: GPL-3.0-or-later
//! RD_VIEWFRAMES and RD_SHEETS end to end on a temporary project through a
//! fake host that keeps layouts the way OCS does: `LayoutCreate`,
//! `LayoutSetPage`, `LayoutSetCurrent` and `LayoutDelete` are recorded, and
//! an entity added while a paper layout is current goes on that layout
//! (OCS's PSPACE routing), not into model space.

use super::*;
use crate::project::{Project, Settings};
use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::data::AlignmentData;
use civil_engine::profile::{ProfileData, Pvi, Source};
use civil_engine::Point;
use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord};

struct TestHost {
    doc: Document,
    records: std::collections::HashMap<u64, ExtendedDataRecord>,
    ops: Vec<TableOperation>,
    layouts: Vec<String>,
    current: String,
    /// Paper-space entities: (layout, handle, entity).
    paper: Vec<(String, Handle, EntityType)>,
    next: u64,
    undo: Vec<String>,
    groups_open: i32,
    infos: Vec<String>,
    errors: Vec<String>,
    interactive: usize,
    /// A command (a dialog, a prompt) is open in the host: it runs no
    /// command line for the plugin meanwhile.
    command_open: bool,
}

impl TestHost {
    fn new() -> Self {
        Self {
            doc: Document::new(),
            records: Default::default(),
            ops: Vec::new(),
            layouts: Vec::new(),
            current: "Model".into(),
            paper: Vec::new(),
            next: 0x100_0000,
            undo: Vec::new(),
            groups_open: 0,
            infos: Vec::new(),
            errors: Vec::new(),
            interactive: 0,
            command_open: false,
        }
    }

    fn on_layer(&self, layer: &str) -> Vec<&EntityType> {
        self.doc.entities().filter(|e| e.common().layer == layer).collect()
    }

    fn paper_of(&self, layout: &str) -> Vec<&EntityType> {
        self.paper.iter().filter(|(l, _, _)| l == layout).map(|(_, _, e)| e).collect()
    }

    fn viewports(&self, layout: &str) -> Vec<Viewport> {
        self.paper_of(layout).into_iter().filter_map(|e| match e { EntityType::Viewport(v) => Some((**v).clone()), _ => None }).collect()
    }

    fn paper_texts(&self, layout: &str) -> Vec<String> {
        self.paper_of(layout).into_iter().filter_map(|e| match e { EntityType::Text(t) => Some(t.value.clone()), _ => None }).collect()
    }
}

use ocs_plugin_api::host::codec::entities::Viewport;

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
        if self.current == "Model" {
            return crate::fake_xdata::add_entity(&mut self.doc, &mut self.records, entity);
        }
        // A paper entity keeps its XDATA too.
        if let Some(r) = entity.common().extended_data.get_record(crate::draw::XDATA_APP) {
            self.records.insert(self.next + 1, r.clone());
        }
        self.next += 1;
        let h = Handle::new(self.next);
        self.paper.push((self.current.clone(), h, entity));
        h
    }
    fn remove_entity(&mut self, handle: Handle) -> bool {
        self.doc.remove_entity(handle).is_some()
    }
    fn add_layer(&mut self, _config: LayerConfig) -> Option<Handle> {
        None
    }
    fn bump_geometry(&mut self) {}
    fn read_record(&self, handle: Handle, app_name: &str) -> Option<&ExtendedDataRecord> {
        crate::fake_xdata::read_record(&self.doc, &self.records, handle, app_name)
    }
    fn write_record(&mut self, handle: Handle, record: ExtendedDataRecord) -> bool {
        if let Some((_, _, e)) = self.paper.iter_mut().find(|(_, h, _)| *h == handle) {
            e.common_mut().extended_data.upsert_record(record.clone());
            self.records.insert(u64::from(handle), record);
            return true;
        }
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
    fn begin_undo_group(&mut self, label: &str) {
        self.undo.push(format!("begin {label}"));
        self.groups_open += 1;
    }
    fn end_undo_group(&mut self) {
        self.groups_open -= 1;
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
    fn run_command(&mut self, request: ocs_plugin_api::host::CommandRequest) -> Result<ocs_plugin_api::host::CommandOutcome, String> {
        // As OCS v2026.48 answers a line (`plugin_host/commands.rs`).
        match request {
            ocs_plugin_api::host::CommandRequest::Run { .. } | ocs_plugin_api::host::CommandRequest::RunQuiet { .. } if self.command_open => Err("a command is already active; cancel it first".to_owned()),
            _ => Err("running commands is not supported by this host".to_owned()),
        }
    }
    fn table_operation(&mut self, op: TableOperation) -> Result<Handle, String> {
        // Only the layout requests (the text style's are not watched here).
        if matches!(op, TableOperation::LayoutCreate { .. } | TableOperation::LayoutDelete { .. } | TableOperation::LayoutSetCurrent { .. } | TableOperation::LayoutSetPage { .. } | TableOperation::LayoutRename { .. }) {
            self.ops.push(op.clone());
        }
        let has = |ls: &[String], n: &str| ls.iter().position(|l| l.eq_ignore_ascii_case(n));
        match op {
            TableOperation::LayoutCreate { name } => {
                if has(&self.layouts, &name).is_some() {
                    return Err(format!("layout {name:?} already exists"));
                }
                self.layouts.push(name);
            }
            TableOperation::LayoutDelete { name } => {
                let i = has(&self.layouts, &name).ok_or_else(|| format!("layout {name:?} does not exist"))?;
                let n = self.layouts.remove(i);
                self.paper.retain(|(l, _, _)| *l != n);
                if self.current == n {
                    self.current = "Model".into();
                }
            }
            TableOperation::LayoutSetCurrent { name } => {
                if name == "Model" {
                    self.current = name;
                } else {
                    let i = has(&self.layouts, &name).ok_or_else(|| format!("layout {name:?} does not exist"))?;
                    self.current = self.layouts[i].clone();
                }
            }
            TableOperation::LayoutSetPage { name, .. } => {
                has(&self.layouts, &name).ok_or_else(|| format!("layout {name:?} does not exist"))?;
            }
            _ => {}
        }
        Ok(Handle::new(1))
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

fn with_config<T>(p: &Project, f: impl FnOnce() -> T) -> T {
    let _guard = crate::project::tests::CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let config = civil_engine::test_support::TempDir::new("ocs-config-planprod");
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

/// "Main Road", running east from (0,0) for `len` m (and on through a
/// curve to the north when `curve`), with a flat FG profile at 100 m.
fn project(tag: &str, len: f64, curve: bool) -> Project {
    let p = crate::project::tests::temp_project(tag);
    save_road(&p, len, curve);
    p
}

fn save_road(p: &Project, len: f64, curve: bool) {
    let mut pis = vec![Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, len), if curve { Some(150.0) } else { None })];
    if curve {
        pis.push(Pi::new(Point::new(400.0, len), None));
    }
    let data = AlignmentData { name: Some("Main Road".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
    p.save_alignment(&data).unwrap();
    let total = Alignment::new(&data).unwrap().length;
    let prof = ProfileData { name: "FG".into(), alignment: "Main Road".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(total / 2.0, 104.0), Pvi::new(total, 100.0)], ..Default::default() };
    p.save_profile(&prof).unwrap();
}

fn frames_drawn(host: &TestHost) -> usize {
    host.on_layer(crate::planprod::LAYER_VFRM_FRAME).len()
}

/// The whole flow on a straight 1000 m road, A3 at 1:500: frames with
/// match lines snapped to 10 m, sheets with title block and two viewports
/// on each, REBUILD, plan only, the frames following a shorter alignment,
/// and DELETE taking the layouts and profile views with it.
#[test]
fn view_frames_then_sheets_then_rebuild_and_delete() {
    let p = project("planprod-flow", 1000.0, false);
    let mut host = TestHost::new();
    with_config(&p, || view_frames(&mut host, "SCALE=1:500 SHEET=A3 TEMPLATE=plan-profile NAME=VF_A Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.groups_open, 0);
    assert_eq!(host.undo, ["begin Create View Frames"]);
    // A3: plan viewport 380 x 116.15 mm = 190 x 58.075 m; overlap 5 m
    // (10 mm), so pieces of at most 185 m snapped down to 180.
    assert_eq!(frames_drawn(&host), 6);
    let matches: Vec<f64> = host.on_layer(crate::planprod::LAYER_VFRM_MATCH).into_iter().filter_map(|e| match e { EntityType::Line(l) => Some(l.start.x), _ => None }).collect();
    assert_eq!(matches.iter().map(|x| x.round()).collect::<Vec<_>>(), [180.0, 360.0, 540.0, 720.0, 900.0]);
    let texts: Vec<String> = host.on_layer(crate::planprod::LAYER_VFRM_TEXT).into_iter().filter_map(|e| match e { EntityType::Text(t) => Some(t.value.clone()), _ => None }).collect();
    assert!(texts.contains(&"MATCH LINE STA 0+180.00 \u{2014} SEE SHEET 2".to_string()), "{texts:?}");
    assert!(texts.contains(&"MATCH LINE STA 0+180.00 \u{2014} SEE SHEET 1".to_string()), "{texts:?}");
    assert!(texts.contains(&"VF A - 6".to_string()), "{texts:?}");
    assert!(host.infos.iter().any(|l| l.contains("6 frames of 190.0 x 58.1 m (1:500 on A3 plan-profile), 5 match lines")), "{:?}", host.infos);
    // Batch 6: the step's first button names its second, from the workflow table.
    assert_eq!(host.infos.last().unwrap(), &format!("  Next: {}.", civil_ribbon::next_after("RD_VIEWFRAMES").unwrap()));
    assert_eq!(host.infos.last().unwrap(), "  Next: Quantities & Sheets › Sheets › Create Sheets.");
    let g = &p.view_frame_groups()[0];
    assert_eq!((g.name.as_str(), g.scale, g.sheet, g.overlap, g.snap), ("VF A", 500.0, [420.0, 297.0], 5.0, 10.0));
    assert!(g.sheets.is_none());
    assert!(host.ops.is_empty(), "no layout work for frames");

    // Sheets.
    with_config(&p, || sheets(&mut host, "VF_A"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    // The last step of the road job hands the design on.
    assert_eq!(host.infos.last().unwrap(), &format!("  Next: {}.", civil_ribbon::next_after("RD_SHEETS").unwrap()));
    assert_eq!(host.infos.last().unwrap(), "  Next: Civil-OCS › Project › Export LandXML.");
    assert_eq!(host.groups_open, 0);
    assert_eq!(host.undo.last().unwrap(), "begin Create Sheets");
    let names: Vec<String> = (1..=6).map(|n| format!("Main Road Sheet {n}")).collect();
    assert_eq!(host.layouts, names);
    assert_eq!(host.current, "Model", "back in model space");
    assert_eq!(host.ops[0], TableOperation::LayoutSetCurrent { name: "Model".into() });
    assert_eq!(
        host.ops[1..4],
        [
            TableOperation::LayoutCreate { name: names[0].clone() },
            TableOperation::LayoutSetPage { name: names[0].clone(), paper_size: Some([420.0, 297.0]), rotation: Some(0), scale: Some([1.0, 1.0]) },
            TableOperation::LayoutSetCurrent { name: names[0].clone() },
        ]
    );
    assert_eq!(*host.ops.last().unwrap(), TableOperation::LayoutSetCurrent { name: "Model".into() });
    let views = p.profile_views();
    assert_eq!(views.len(), 6);
    assert_eq!(views[1].name, "Main Road Sheet 2 - PV");
    assert_eq!((views[1].from, views[1].to), (Some(180.0), Some(360.0)));
    for (k, n) in names.iter().enumerate() {
        let vps = host.viewports(n);
        assert_eq!(vps.len(), 2, "{n}: plan and profile viewports");
        let (plan, prof) = (&vps[0], &vps[1]);
        // Plan: on the frame, unturned (the road runs east), 1:500.
        let s0 = 180.0 * k as f64;
        let s1 = (s0 + 180.0).min(1000.0);
        assert!((plan.view_target.x - (s0 + s1) / 2.0).abs() < 1e-6, "{n}: {}", plan.view_target.x);
        assert!(plan.view_target.y.abs() < 1e-6);
        assert!((plan.view_height - 58.075).abs() < 1e-6);
        assert_eq!(plan.twist_angle, 0.0);
        assert!((plan.custom_scale - 2.0).abs() < 1e-9);
        assert!((plan.center.x - 215.0).abs() < 1e-9 && (plan.width - 380.0).abs() < 1e-9);
        // Profile: the same horizontal scale, centred on its view's stations.
        let v = &views[k];
        assert!((prof.view_height - plan.view_height).abs() < 1e-6);
        assert!((prof.view_target.x - (v.origin[0] + (s1 - s0) / 2.0)).abs() < 1e-6, "{n}");
        assert!(prof.center.y < plan.center.y, "profile below plan");
        let t = host.paper_texts(n);
        assert!(t.contains(&format!("{} of 6", k + 1)), "{t:?}");
        assert!(t.contains(&"H 1:500  V 1:50".to_string()), "{t:?}");
        assert!(t.contains(&p.name), "{t:?}");
        assert_eq!(t.iter().any(|x| x.ends_with(&format!("SEE SHEET {k}"))), k > 0, "{t:?}");
        assert_eq!(t.iter().any(|x| x.ends_with(&format!("SEE SHEET {}", k + 2))), k < 5, "{t:?}");
    }
    // The profile views stand beside the road, out of the plan.
    assert!(views.iter().all(|v| v.origin[0] > 1000.0));
    assert!(!host.on_layer("C-PROF-GRID").is_empty() || host.doc.entities().any(|e| e.common().layer.starts_with("C-PROF")));
    let g = &p.view_frame_groups()[0];
    assert_eq!(g.sheets.as_ref().unwrap().layouts, names);

    // Again without REBUILD: refused, nothing touched.
    let ops = host.ops.len();
    with_config(&p, || sheets(&mut host, "VF_A"));
    assert!(host.errors.last().unwrap().contains("REBUILD"), "{:?}", host.errors);
    assert_eq!(host.ops.len(), ops);

    // REBUILD replaces them: the old layouts deleted first.
    host.errors.clear();
    with_config(&p, || sheets(&mut host, "VF_A REBUILD"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let deleted = host.ops[ops..].iter().filter(|o| matches!(o, TableOperation::LayoutDelete { .. })).count();
    assert_eq!(deleted, 6);
    assert_eq!(host.layouts, names);
    assert_eq!(p.profile_views().len(), 6, "the views are reused, not stacked again");
    assert_eq!(p.profile_views()[0].origin, views[0].origin);
    assert!(names.iter().all(|n| host.viewports(n).len() == 2));

    // The alignment shortens: its frames follow (sheets on REBUILD).
    save_road(&p, 500.0, false);
    let mut sum = civil_engine::update::Summary::default();
    with_config(&p, || super::super::sections::refresh_sections_into(&mut host, &p, Some("Main Road"), &mut sum));
    assert_eq!(frames_drawn(&host), 3);

    // Plan only: one viewport a sheet, the profile views gone.
    with_config(&p, || sheets(&mut host, "TEMPLATE=plan-only PREFIX=PO_ VF_A REBUILD"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let po: Vec<String> = (1..=3).map(|n| format!("PO {n}")).collect();
    assert_eq!(host.layouts, po, "the old layouts went");
    assert!(po.iter().all(|n| host.viewports(n).len() == 1));
    assert!(p.profile_views().is_empty());
    assert_eq!(p.view_frame_groups()[0].template, Template::PlanOnly);
    // A3 plan only: frame 380 x 237.3 mm.
    assert!((host.viewports("PO 1")[0].view_height - 118.65).abs() < 1e-6);

    // DELETE: frames, layouts and record.
    with_config(&p, || view_frames(&mut host, "NAME=VF_A DELETE"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.layouts.is_empty());
    assert_eq!(frames_drawn(&host), 0);
    assert!(host.on_layer(crate::planprod::LAYER_VFRM_TEXT).is_empty());
    assert!(p.view_frame_groups().is_empty());
    assert_eq!(host.groups_open, 0);
    let _ = std::fs::remove_dir_all(&p.dir);
}

/// On a curve the plan viewport is turned by its frame's twist, so the
/// road reads left to right; a frame on the north leg is a quarter turn.
#[test]
fn curved_road_sheets_turn_their_plan_viewports() {
    let p = project("planprod-curve", 400.0, true);
    let mut host = TestHost::new();
    with_config(&p, || view_frames(&mut host, "SCALE=1:1000 SHEET=A3 NAME=C Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    with_config(&p, || sheets(&mut host, "C"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    let f = p.view_frame_groups()[0].frames(&a).unwrap();
    assert_eq!(host.layouts.len(), f.frames.len());
    for (n, fr) in host.layouts.clone().iter().zip(&f.frames) {
        let plan = &host.viewports(n)[0];
        assert!((plan.twist_angle - fr.twist()).abs() < 1e-12);
        assert!((plan.view_target.x - fr.center[0]).abs() < 1e-9 && (plan.view_target.y - fr.center[1]).abs() < 1e-9);
    }
    // The first frame is turned a little into the curve, the last near a
    // quarter turn (north up the sheet's left).
    assert!(f.frames[0].rotation >= 0.0 && f.frames[0].rotation < 0.5, "{}", f.frames[0].rotation);
    let last = f.frames.last().unwrap();
    assert!(last.rotation > 1.2 && last.rotation <= std::f64::consts::FRAC_PI_2 + 1e-9, "{}", last.rotation);
    assert!(f.frames.iter().all(|fr| fr.twist() > 0.0), "every frame is turned");
    let _ = std::fs::remove_dir_all(&p.dir);
}

/// Hunt 3: `RD_SHEETS <group>` run while a Civil-OCS dialog was still open
/// made the host stop answering (the layout switch cancels the open
/// command, and host and plugin then wait on each other:
/// `docs/host-notes.md`). With a command open, making sheets and deleting
/// a group that has sheets are refused before any layout is touched, and
/// say to close it; once it is closed they go through.
#[test]
fn no_layout_is_switched_under_an_open_command() {
    let p = project("planprod-open-command", 300.0, false);
    let mut host = TestHost::new();
    with_config(&p, || view_frames(&mut host, "SCALE=1:1000 SHEET=A3 NAME=C Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    host.command_open = true;
    with_config(&p, || sheets(&mut host, "C"));
    assert_eq!(host.errors.len(), 1, "{:?}", host.errors);
    assert!(host.errors[0].contains("A dialog or a prompt is still open") && host.errors[0].contains("Close it (Cancel or Esc), then make the sheets again"), "{:?}", host.errors);
    assert!(host.ops.is_empty() && host.layouts.is_empty() && host.groups_open == 0, "nothing was switched or made: {:?}", host.ops);
    assert!(p.view_frame_groups()[0].sheets.is_none());
    host.errors.clear();
    host.command_open = false;
    with_config(&p, || sheets(&mut host, "C"));
    assert!(host.errors.is_empty() && !host.layouts.is_empty(), "{:?}", host.errors);
    // Deleting the group takes its layouts with it: the same switch.
    let (made, ops) = (host.layouts.len(), host.ops.len());
    host.command_open = true;
    with_config(&p, || view_frames(&mut host, "C DELETE"));
    assert_eq!(host.errors.len(), 1, "{:?}", host.errors);
    assert!(host.errors[0].contains("then delete the group again"), "{:?}", host.errors);
    assert!(host.layouts.len() == made && host.ops.len() == ops && p.view_frame_groups().len() == 1, "the group and its sheets stay");
    host.errors.clear();
    host.command_open = false;
    with_config(&p, || view_frames(&mut host, "C DELETE"));
    assert!(host.errors.is_empty() && host.layouts.is_empty() && p.view_frame_groups().is_empty(), "{:?}", host.errors);
    let _ = std::fs::remove_dir_all(&p.dir);
}

/// Refusals come before anything is drawn or laid out.
#[test]
fn refusals_touch_nothing() {
    let p = project("planprod-refuse", 300.0, false);
    let mut host = TestHost::new();
    for (args, says) in [
        ("SCALE=abc Main Road", "SCALE=abc"),
        ("SHEET=B9 Main Road", "SHEET=B9"),
        ("TEMPLATE=x Main Road", "TEMPLATE=x"),
        ("PROFILE=Nope Main Road", "no such profile"),
        ("OVERLAP=500 Main Road", "OVERLAP"),
        ("COLOR=1 Main Road", "Unknown option"),
        ("SCALE=500", "Name the alignment"),
        ("Nowhere", "Nowhere"),
    ] {
        with_config(&p, || view_frames(&mut host, args));
        assert!(host.errors.last().is_some_and(|e| e.contains(says)), "{args}: {:?}", host.errors);
    }
    with_config(&p, || sheets(&mut host, "Nope"));
    assert!(host.errors.last().unwrap().ends_with("No view frame group 'Nope'. Create view frames first: Quantities & Sheets › Sheets › Create View Frames."), "{:?}", host.errors);
    with_config(&p, || view_frames(&mut host, "NAME=G Main Road"));
    with_config(&p, || sheets(&mut host, "PREFIX=a/b G"));
    assert!(host.errors.last().unwrap().contains("layout name"), "{:?}", host.errors);
    assert!(host.ops.is_empty() && host.layouts.is_empty());
    assert_eq!(frames_drawn(&host), 1, "only G's frame (A1 at 1:500 holds 300 m)");
    let _ = std::fs::remove_dir_all(&p.dir);
}

fn submit(d: &mut dyn InteractiveCommand, values: &[(&str, DialogValue)]) -> CommandStep {
    d.on_dialog_response(DialogResponse::Submitted(values.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()))
}

fn txt(s: &str) -> DialogValue {
    DialogValue::Text(s.into())
}

fn pick(i: usize) -> DialogValue {
    DialogValue::Choice { index: i, text: String::new() }
}

/// The bare forms open dialogs at command start, and OK dispatches the
/// typed line with no pick after it.
#[test]
fn dialogs_dispatch_typed_lines() {
    let p = project("planprod-dialogs", 300.0, false);
    let mut host = TestHost::new();
    with_config(&p, || view_frames(&mut host, ""));
    assert_eq!(host.interactive, 1);
    with_config(&p, || sheets(&mut host, ""));
    assert!(host.errors.last().unwrap().contains("Create view frames first: "), "{:?}", host.errors);
    with_config(&p, || view_frames(&mut host, "DELETE"));
    assert!(host.errors.last().unwrap().contains("no view frame groups"), "{:?}", host.errors);

    let mut d = ViewFramesDialog::new(&p).unwrap();
    assert!(d.modal_dialog().is_some());
    let step = submit(&mut d, &[("alignment", pick(0)), ("template", pick(1)), ("sheet", txt("A1")), ("scale", txt("1:250")), ("snap", txt("20")), ("name", txt("My frames")), ("start", txt("0+050"))]);
    match step {
        CommandStep::Dispatch(l) => assert_eq!(l, "RD_VIEWFRAMES TEMPLATE=plan-only SHEET=A1 SCALE=1:250 SNAP=20 START=0+050 NAME=My_frames Main Road"),
        other => panic!("{other:?}"),
    }
    assert!(d.modal_dialog().is_none());
    // A bad value keeps it open with the reason.
    let mut d = ViewFramesDialog::new(&p).unwrap();
    assert!(matches!(submit(&mut d, &[("scale", txt("big"))]), CommandStep::NeedPoint));
    let def = d.modal_dialog().unwrap();
    assert!(format!("{def:?}").contains("Not applied: SCALE=big"));
    assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));

    // The dispatched line runs.
    with_config(&p, || view_frames(&mut host, "RD_VIEWFRAMES TEMPLATE=plan-only SHEET=A1 SCALE=1:250 SNAP=20 START=0+050 NAME=My_frames Main Road".strip_prefix("RD_VIEWFRAMES ").unwrap()));
    assert!(host.errors.len() == 2, "{:?}", host.errors);
    let groups = p.view_frame_groups();
    assert_eq!(groups[0].name, "My frames");
    assert_eq!(groups[0].start, Some(50.0));

    let mut s = SheetsDialog::new(&groups).unwrap();
    let def = s.modal_dialog().unwrap();
    assert!(format!("{def:?}").contains("Plan only"));
    match submit(&mut s, &[("group", pick(0)), ("template", pick(1)), ("prefix", txt("MF "))]) {
        CommandStep::Dispatch(l) => assert_eq!(l, "RD_SHEETS TEMPLATE=plan-only PREFIX=MF_ My frames"),
        other => panic!("{other:?}"),
    }
    with_config(&p, || sheets(&mut host, "TEMPLATE=plan-only PREFIX=MF_ My frames"));
    assert!(host.errors.len() == 2, "{:?}", host.errors);
    assert_eq!(host.layouts[0], "MF 1");
    // With sheets made, the dialog says so and dispatches REBUILD.
    let mut s = SheetsDialog::new(&p.view_frame_groups()).unwrap();
    assert!(format!("{:?}", s.modal_dialog().unwrap()).contains("are replaced"));
    match submit(&mut s, &[("group", pick(0)), ("template", pick(1))]) {
        CommandStep::Dispatch(l) => assert_eq!(l, "RD_SHEETS TEMPLATE=plan-only My frames REBUILD"),
        other => panic!("{other:?}"),
    }
    // The delete dialog is the confirm: it names what goes.
    let mut del = DeleteDialog::new(&p).unwrap();
    assert!(format!("{:?}", del.modal_dialog().unwrap()).contains("sheet layouts"));
    match submit(&mut del, &[("group", pick(0))]) {
        CommandStep::Dispatch(l) => assert_eq!(l, "RD_VIEWFRAMES NAME=My_frames DELETE"),
        other => panic!("{other:?}"),
    }
    with_config(&p, || view_frames(&mut host, "NAME=My_frames DELETE"));
    assert!(host.layouts.is_empty());
    let _ = std::fs::remove_dir_all(&p.dir);
}

/// Day plan: sheets made from an alignment go out of date when its
/// geometry changes (not its description): the Civil panel's Sheets
/// column, RD_SHEETS and its dialog say so, and nothing is rebuilt until
/// RD_SHEETS … REBUILD. A record from before the hash was kept is never
/// called out of date.
#[test]
fn sheets_go_out_of_date_when_their_alignment_changes() {
    let p = project("planprod-stale", 1000.0, false);
    let mut host = TestHost::new();
    with_config(&p, || view_frames(&mut host, "SCALE=1:500 SHEET=A3 TEMPLATE=plan-only NAME=VF_A Main Road"));
    with_config(&p, || sheets(&mut host, "VF_A"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let column = |p: &Project| -> String {
        let rows = crate::inventory::rows(p, &[], &[], &[]);
        rows.into_iter().find(|(t, _)| *t == crate::inventory::VIEW_FRAMES_TABLE).unwrap().1[0][6].clone()
    };
    let g = || p.view_frame_groups().remove(0);
    let n = host.layouts.len();
    assert!(g().sheets.as_ref().unwrap().alignment_hash.is_some());
    assert!(!g().sheets_out_of_date(&p));
    assert_eq!(column(&p), n.to_string());

    // A new description is no geometry change.
    let mut d = p.alignment("Main Road").unwrap();
    d.desc = Some("renamed street".into());
    p.save_alignment(&d).unwrap();
    assert!(!g().sheets_out_of_date(&p));

    // The road is lengthened: out of date, the layouts untouched.
    let ops = host.ops.len();
    save_road(&p, 1100.0, false);
    assert!(g().sheets_out_of_date(&p));
    assert_eq!(column(&p), format!("{n} (out of date)"));
    assert_eq!(host.ops.len(), ops, "no automatic rebuild");
    let mut sum = civil_engine::update::Summary::default();
    with_config(&p, || super::super::sections::refresh_sections_into(&mut host, &p, Some("Main Road"), &mut sum));
    assert!(format!("{sum:?}").contains("sheets out of date: RD_SHEETS makes them again"), "{sum:?}");
    assert_eq!(host.layouts.len(), n);
    with_config(&p, || sheets(&mut host, "VF_A"));
    assert!(host.errors.last().unwrap().contains(&format!("{n} sheets, out of date (its alignment changed since): RD_SHEETS VF A REBUILD")), "{:?}", host.errors);
    let d = SheetsDialog::new(&p.view_frame_groups()).unwrap().with_stale(&p);
    assert!(format!("{:?}", d.modal_dialog().unwrap()).contains("sheets are out of date and are replaced"));

    // REBUILD makes them again from the alignment as it is: current.
    host.errors.clear();
    with_config(&p, || sheets(&mut host, "VF_A REBUILD"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|o| o.contains("replace sheets that were out of date")), "{:?}", host.infos);
    assert!(!g().sheets_out_of_date(&p));
    assert_eq!(column(&p), host.layouts.len().to_string());

    // An older record (no hash) is never out of date.
    let mut old = g();
    old.sheets.as_mut().unwrap().alignment_hash = None;
    p.save_view_frame_group(&old).unwrap();
    save_road(&p, 900.0, false);
    assert!(!g().sheets_out_of_date(&p));
    let _ = std::fs::remove_dir_all(&p.dir);
}

/// One frame: the message names one sheet, one layout and one view, not
/// a run from 'X' to 'X'.
#[test]
fn one_sheet_is_named_alone() {
    let p = project("planprod-one", 150.0, false);
    let mut host = TestHost::new();
    with_config(&p, || view_frames(&mut host, "NAME=VF_A Main Road"));
    with_config(&p, || sheets(&mut host, "VF_A"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let m = host.infos.iter().rev().find(|l| l.starts_with("Civil-OCS:")).unwrap();
    assert!(m.contains("1 plan-profile sheet for view frame group 'VF A': layout 'Main Road Sheet 1' ("), "{m}");
    assert!(m.contains(", profile view 'Main Road Sheet 1 - PV' beside"), "{m}");
    assert!(!m.contains(".."), "{m}");
    let _ = std::fs::remove_dir_all(&p.dir);
}

/// Bug hunt on copies of real projects (#ignored; `HUNT_ROOT` names a
/// folder of project copies, `HUNT_ONLY=a,b` limits them). With this
/// layout-keeping host: view frames and sheets on alignments, then the
/// alignment's start station moved (an alignment save), the sheets read
/// out of date and are rebuilt. Writes into the projects.
#[test]
#[ignore]
fn copies_sheets_hunt() {
    let Ok(root) = std::env::var("HUNT_ROOT") else { return };
    let root = std::path::PathBuf::from(root);
    let only = std::env::var("HUNT_ONLY").ok();
    for name in Project::list(&root) {
        if only.as_deref().is_some_and(|o| !o.split(',').any(|x| x == name)) {
            continue;
        }
        let p = Project::open(&root, &name).unwrap();
        for a in p.alignments().into_iter().take(6) {
            let an = a.name.clone().unwrap_or_default();
            let tok = an.replace(' ', "_");
            let mut host = TestHost::new();
            let t = std::time::Instant::now();
            let step = |host: &mut TestHost, what: &str, f: &dyn Fn(&mut TestHost)| {
                let t = std::time::Instant::now();
                let (ni, ne) = (host.infos.len(), host.errors.len());
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| with_config(&p, || f(host))));
                eprintln!(
                    "[{}] {}ms {name}/{an} {what}\n   info: {}\n   err: {}",
                    if r.is_err() { "PANIC" } else { "ok" },
                    t.elapsed().as_millis(),
                    host.infos[ni..].join(" || ").chars().take(400).collect::<String>(),
                    host.errors[ne..].join(" || ").chars().take(400).collect::<String>()
                );
            };
            step(&mut host, "frames", &|h| view_frames(h, &format!("NAME=hs_{tok} {tok}")));
            step(&mut host, "sheets", &|h| sheets(h, &format!("hs_{tok}")));
            let layouts = host.layouts.len();
            let Ok(mut d) = p.alignment(&an) else { continue };
            let s0 = d.sta_start;
            d.sta_start = Some(s0.unwrap_or(0.0) + 100.0);
            if p.save_alignment(&d).is_err() {
                continue;
            }
            let stale = p.view_frame_groups().into_iter().find(|g| g.name.replace(' ', "_").eq_ignore_ascii_case(&format!("hs_{tok}"))).map(|g| g.sheets_out_of_date(&p));
            eprintln!("   after station move: sheets out of date = {stale:?}, {layouts} layouts");
            step(&mut host, "sheets again", &|h| sheets(h, &format!("hs_{tok}")));
            step(&mut host, "sheets rebuild", &|h| sheets(h, &format!("hs_{tok} REBUILD")));
            eprintln!("   layouts {} -> {}, total {}ms", layouts, host.layouts.len(), t.elapsed().as_millis());
            d.sta_start = s0;
            let _ = p.save_alignment(&d);
            step(&mut host, "frames delete", &|h| view_frames(h, &format!("NAME=hs_{tok} DELETE")));
            eprintln!("   layouts after delete: {}", host.layouts.len());
        }
    }
}

/// Create View Frames and Create Sheets through the dispatcher are each
/// one save of the version history (user, 2026-12-02; hunt 3 found they
/// made none), and Take Back Last Save puts the group back as it was. The
/// other commands are walked in `command_history_hunt`, whose host has no
/// layouts.
#[test]
fn view_frames_and_sheets_are_saves_in_the_version_history() {
    use civil_engine::history;
    let p = project("planprod-history", 1000.0, false);
    let mut host = TestHost::new();
    let run = |host: &mut TestHost, line: &str| {
        host.errors.clear();
        // The config lock first, then the panels' flag lock, as
        // `dialogs_hunt::dispatch` under `with_config` takes them: the
        // other order deadlocks against every test that dispatches.
        with_config(&p, || {
            let _flags = crate::panels::FLAG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            crate::CivilPlugin::new().dispatch(host, line)
        });
        assert!(host.errors.is_empty(), "{line}: {:?}", host.errors);
    };
    let labels = || history::saves(&p.core()).into_iter().map(|s| s.label).collect::<Vec<_>>();
    run(&mut host, "RD_VIEWFRAMES SCALE=1:500 SHEET=A3 TEMPLATE=plan-profile NAME=VF_A Main Road");
    assert_eq!(labels(), ["Create View Frames"]);
    let before = std::fs::read(p.dir.join("viewframes.json")).unwrap();
    run(&mut host, "RD_SHEETS VF_A");
    assert_eq!(labels()[0], "Create Sheets", "{:?}", labels());
    assert_eq!(labels().len(), 2, "one command, one save: {:?}", labels());
    assert!(p.view_frame_groups()[0].sheets.is_some());
    let save = &history::saves(&p.core())[0];
    assert!(save.files.iter().any(|f| f.path == "viewframes.json"), "{:?}", save.files);
    run(&mut host, "RD_RESTORE LAST");
    assert_eq!(std::fs::read(p.dir.join("viewframes.json")).unwrap(), before, "the group is as it was before its sheets");
    assert!(p.view_frame_groups()[0].sheets.is_none());
}
