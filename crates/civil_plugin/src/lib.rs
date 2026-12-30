//! Civil-OCS plugin entry point: manifest, the "Road" ribbon tab, and command
//! dispatch. Everything domain-specific lives in the engine crates; this crate
//! only translates between them and the Open CAD Studio host.

use ocs_plugin_api::host::codec::entities::Line;
use ocs_plugin_api::host::codec::types::Vector3;
use ocs_plugin_api::host::{BuiltinPlugin, CustomGripEvent, CustomGripResponse, EntityType, HostApi, HostNotification, LayerConfig};
use ocs_plugin_api::manifest::{ApiVersion, PluginManifest};
use ocs_plugin_api::ribbon::{CadModule, RibbonGroup, RibbonTab};
#[cfg(test)]
use ocs_plugin_api::ribbon::{ModuleEvent, RibbonItem};
use civil_ribbon::ribbon_groups;

mod commands;
mod draw;
#[cfg(test)]
mod fake_xdata;
mod drawn;
mod imagery;
mod terrain;
mod corridor_watch;
mod corrstyle;
mod history_watch;
mod utility_watch;
mod point_watch;
mod notif;
mod objsel;
mod inventory;
mod panels;
mod quad;
mod proftable;
mod ptable;
mod quickprof;
mod waterdrop;
mod catchment;
mod figures;
mod geotable;
mod pointalign;
mod report;
mod rptout;
mod supertable;
mod superview;
mod masshaul;
mod planprod;
mod project;
mod pissue;
mod plabel;
mod pview;
mod rivdraw;
mod pipedraw;
mod confdraw;
mod parceldraw;
mod sproj;
mod sview;
mod stale_cue;
// Used by the region Add / Split picks (F1.4) and RD_CORRIDOR's picks (F1.9).
#[allow(dead_code)]
mod station_pick;
mod region_live_watch;
mod section_cut_watch;
mod polysect;

static MANIFEST: PluginManifest = PluginManifest {
    id: "io.github.paquein.civil",
    name: "Civil-OCS",
    version: env!("CARGO_PKG_VERSION"),
    description: "Road workbench tools: alignments, profiles, LandXML",
    api_version: ApiVersion::CURRENT,
    ribbon_order: 60,
    xdata_apps: &["CIVIL"],
    command_prefixes: &["RD_"],
};

use draw::LAYER_ALIGN;

struct RoadModule;

impl CadModule for RoadModule {
    fn id(&self) -> &'static str {
        "civil_road"
    }
    fn title(&self) -> &'static str {
        civil_ribbon::TABS[0].title
    }
    fn ribbon_groups(&self) -> &[RibbonGroup] {
        static GROUPS: std::sync::OnceLock<Vec<RibbonGroup>> = std::sync::OnceLock::new();
        GROUPS.get_or_init(|| civil_ribbon::tab_groups(0))
    }
}

/// Tab `i` (1..) of [`civil_ribbon::TABS`] beside the main one: Survey &
/// Ground, Road Design, Site & Utilities, Quantities & Sheets. Host API v31
/// gives a plugin more than one tab, so these no longer need a companion
/// plugin each.
struct ExtraTab(usize);

/// The module ids of the extra tabs, unique within the plugin.
const EXTRA_TAB_IDS: [&str; 4] = ["civil_ground", "civil_design", "civil_analyze", "civil_output"];

impl CadModule for ExtraTab {
    fn id(&self) -> &'static str {
        EXTRA_TAB_IDS[self.0 - 1]
    }
    fn title(&self) -> &'static str {
        civil_ribbon::TABS[self.0].title
    }
    fn ribbon_groups(&self) -> &[RibbonGroup] {
        static GROUPS: [std::sync::OnceLock<Vec<RibbonGroup>>; 4] = [const { std::sync::OnceLock::new() }; 4];
        GROUPS[self.0 - 1].get_or_init(|| civil_ribbon::tab_groups(self.0))
    }
}

/// Contextual tab `i` of [`civil_ribbon::CONTEXT_TABS`]: the host shows it
/// while a selected entity's `CIVIL` tag is of the tab's kind (batch 5).
struct ContextModule(usize);

impl CadModule for ContextModule {
    fn id(&self) -> &'static str {
        civil_ribbon::CONTEXT_TABS[self.0].id
    }
    fn title(&self) -> &'static str {
        civil_ribbon::CONTEXT_TABS[self.0].title
    }
    fn ribbon_groups(&self) -> &[RibbonGroup] {
        const N: usize = civil_ribbon::CONTEXT_TABS.len();
        static GROUPS: [std::sync::OnceLock<Vec<RibbonGroup>>; N] = [const { std::sync::OnceLock::new() }; N];
        GROUPS[self.0].get_or_init(|| civil_ribbon::context_groups(self.0))
    }
}

/// The extra tabs, left to right: the fixed ones, then the contextual ones.
///
/// A contextual tab's rule is the class mark [`draw::Tag::record`] closes
/// the object's `CIVIL` record with ([`draw::class_mark`]). The host
/// matches any string of the record by prefix, so the bare kind word would
/// also match a name that starts with it; the mark cannot be a name.
fn extra_tabs() -> Vec<RibbonTab> {
    let fixed = (1..civil_ribbon::TABS.len()).map(|i| RibbonTab { module: Box::new(ExtraTab(i)), contextual: None });
    let contextual = civil_ribbon::CONTEXT_TABS.iter().enumerate().map(|(i, tab)| RibbonTab {
        module: Box::new(ContextModule(i)),
        contextual: Some(ocs_plugin_api::ribbon::ContextualTab { xdata_app: draw::XDATA_APP.to_string(), value_prefix: Some(draw::class_mark(tab.kind)) }),
    });
    fixed.chain(contextual).collect()
}

struct CivilPlugin {
    panels: panels::Panels,
    /// The PI grips on the drawing's alignments (W13; plugin-declared
    /// custom grips, host API 14).
    grips: commands::PiGrips,
    /// Whole-object selection (`RD_SELECTOBJECT`).
    select: objsel::ObjectSelect,
    /// The Civil-OCS tab of the host's quad (cursor) menu.
    quad: quad::QuadMenu,
}

impl CivilPlugin {
    fn new() -> Self {
        Self { panels: panels::Panels::new(), grips: commands::PiGrips::new(), select: objsel::ObjectSelect::new(), quad: quad::QuadMenu::new() }
    }
}

impl BuiltinPlugin for CivilPlugin {
    fn manifest(&self) -> &'static PluginManifest {
        &MANIFEST
    }
    fn ribbon(&self) -> Box<dyn CadModule> {
        Box::new(RoadModule)
    }
    fn ribbon_tabs(&self) -> Vec<RibbonTab> {
        extra_tabs()
    }
    fn on_load(&mut self, host: &mut dyn HostApi) {
        self.panels.load(host);
        // Not `refresh`: the host has not registered this plugin's id yet
        // (B2); `load` binds and declares once the host takes it.
        self.grips.load(host);
        self.select.load(host);
        // The same boot race: the quad tab registers once the host knows us.
        self.quad.load(host);
    }
    fn on_notification(&mut self, _command_id: Option<u64>, notification: HostNotification) {
        // A document opened or closed replaces what the tab's handles name:
        // forget what the click loops remembered, or a handle from the old
        // document could stand in for an untagged entity in the new one.
        match &notification {
            HostNotification::DocumentOpened { tab_id } | HostNotification::DocumentTabClosed { tab_id } => draw::Tag::forget_tab(*tab_id),
            _ => {}
        }
        // Before the consumers: selection reads asked for the old document
        // are dropped (see `notif`).
        notif::observe(&notification);
        self.panels.on_notification(&notification);
        self.grips.on_notification(&notification);
        self.select.on_notification(&notification);
        self.quad.on_notification(&notification);
    }
    /// A drag on one of this plugin's declared PI grips (API 14). The settle
    /// is the only write window; see [`commands::PiGrips`].
    fn on_custom_grip_event(&mut self, host: &mut dyn HostApi, event: CustomGripEvent) -> CustomGripResponse {
        self.grips.on_event(host, event)
    }
    fn dispatch(&self, host: &mut dyn HostApi, cmd: &str) -> bool {
        commands::set_selection_taken(false);
        commands::take_run_next();
        // One version-history save per command (user, 2026-12-02): the
        // project files this line changes are kept as they were, whichever
        // writer the command reaches them through, and become one line of
        // the Restore list when it ends (civil_engine::history::command).
        if let Ok(p) = project::current(host) {
            civil_engine::history::command::begin(&p.dir);
        }
        let mut handled = self.dispatch_command(host, cmd);
        // A pick step that took the selected object as its pick left the
        // line the pick would have dispatched: run it now, inside the
        // command the user started (commands/common.rs, `start_pick`). The
        // selection has answered once; that line gets no second answer.
        if let Some(line) = commands::take_run_next() {
            commands::set_selection_taken(true);
            handled |= self.dispatch_command(host, &line);
            commands::set_selection_taken(false);
            commands::take_run_next();
        }
        civil_engine::history::command::end(&commands::command_save_label());
        // Project files that were damaged and ignored (Hunt 50).
        for w in civil_engine::damaged::take_warnings() {
            host.push_info(&w);
        }
        handled
    }
}

impl CivilPlugin {
    fn dispatch_command(&self, host: &mut dyn HostApi, cmd: &str) -> bool {
        let _turn = panels::CommandGuard::enter(host.tab_id());
        // What is selected in the drawing: the command's first dialog opens
        // on the selected alignment (commands/dialog_rules.rs), and a pick
        // step takes the selected object as its pick (commands/common.rs).
        let mut selection = selection(host);
        // Bind the panels and the history watcher to this drawing before the
        // command runs. A command that writes a version-history save and
        // relies on the watcher to redraw it (a surface or corridor delete,
        // a restore) needs its save to count as new: the watcher takes its
        // baseline here, before the save, rather than at its first poll
        // afterwards, which would swallow it. The tail call below follows a
        // project the command itself opens or switches.
        self.panels.watch(host);
        // Selection changes are completed in this command's drawing.
        self.select.bind(host);
        // The cursor menu's Civil-OCS tab, if the boot tries did not land.
        self.quad.ensure(host, MANIFEST.id);
        // Its items follow this drawing's selection.
        self.quad.bind(host);
        // Preview marks are sized from this project's drawn text (break 6).
        if let Ok(p) = project::current(host) {
            station_pick::set_text_height(p.label_set().text_height);
            if selection.alignment.is_none() {
                selection.alignment = road_of(&selection, &p);
            }
            selection.project = Some(p);
        }
        commands::set_selection(selection);
        let cmd = cmd.trim();
        let (verb, args) = cmd.split_once(char::is_whitespace).unwrap_or((cmd, ""));
        let args = args.trim();
        // One spelling per option in every command: SURF=/SURFACE=,
        // DEL=/DELETE=, and a bare LIST/SHOW (2026-11-24 UX pass).
        let typed = args;
        let aliased = commands::keyword_aliases(verb, args);
        let args = aliased.as_str();
        // The host offers every command to its plugins before its own. In
        // whole-object mode its MOVE, ERASE and OFFSET, run on a selection
        // that is one Civil object, become ours and act on the project;
        // anything else is left to the host.
        let taken = (self.select.enabled() && args.is_empty()).then(|| commands::object_verb(host, &verb.to_ascii_uppercase())).flatten();
        let verb = taken.unwrap_or(verb);
        // A ribbon slot with no commands yet: its button only says so.
        if verb.to_ascii_uppercase().starts_with("RD_NOTHING_") {
            host.push_info("Civil-OCS: Nothing here yet.");
            return true;
        }
        // No project open: a pressed button opens the Project dialog, and
        // the command does not start (workflow pass A2.1). The line as it
        // was sent is what a button runs.
        if commands::project_door(host, &verb.to_ascii_uppercase(), typed) {
            return true;
        }
        // The alignment a refusal's button carries to the prerequisite it
        // runs: the host has emptied the selection by then.
        commands::carry_selection(&verb.to_ascii_uppercase(), typed);
        // Remember the road (B10b): with no alignment selected the
        // project's working alignment stands in for one in the command's
        // first dialog, and the alignment this line names is the working
        // one from here on.
        commands::working_selection();
        commands::note_working(host, &verb.to_ascii_uppercase(), args);
        // What was run, for a refusal that offers a button (commands::needs).
        commands::set_running(&verb.to_ascii_uppercase(), typed);
        // A road-job button pressed in a project that has nothing for it
        // to work on: one refusal, before its dialog or pick (batch 4).
        if commands::needs_door(host, &verb.to_ascii_uppercase(), typed) {
            return true;
        }
        match verb.to_ascii_uppercase().as_str() {
            "RD_HELLO" => hello(host),
            "RD_PROJECT" => commands::project(host, args),
            "RD_LABELSIZE" => commands::label_size(host, args),
            "RD_GRIPSTYLE" => commands::grip_style(host, args),
            "RD_SELECTOBJECT" => objsel::command(&self.select, host, args),
            "RD_SELECTCIVIL" => objsel::select_civil(host),
            "RD_MOVE" => commands::object_move(host, args),
            "RD_EDIT" => commands::object_edit(host, args),
            "RD_ERASE" => commands::object_erase(host, args),
            "RD_OFFSET" => commands::object_offset(host, args),
            "RD_PANELS" => panels::command(&self.panels, host, args),
            "RD_PANELCIVIL" => panels::command_project(&self.panels, host, args),
            "RD_PANELPROPS" => panels::command_properties(&self.panels, host, args),
            "RD_LANDXMLIMPORT" => commands::landxml_import(host, args),
            "RD_ALIGNDEFINE" => commands::align_define(host, args),
            "RD_ALIGNFROMCORR" => commands::align_from_corr(host, args),
            "RD_ALIGNWINDOW" => commands::align_window(host, args),
            "RD_SUPERWINDOW" => commands::super_window(host, args),
            "RD_DRAINAGE" => commands::drainage_window(host, args),
            "RD_HYDROCALC" => commands::hydro_calc(host, args),
            "RD_RIVER" => commands::river_cmd(host, args),
            "RD_RIVERRUN" => commands::river_run(host, args),
            "RD_PIPENET" => commands::pipe_net(host, args),
            "RD_PIPERUN" => commands::pipe_run(host, args),
            "RD_PIPEDRAW" => commands::pipe_draw(host, args),
            "RD_WATERDEMAND" => commands::water_demand(host, args),
            "RD_WATERSOURCE" => commands::water_source(host, args),
            "RD_WATERFIT" => commands::water_fit(host, args),
            "RD_WATERLOWER" => commands::water_lower(host, args),
            "RD_WATERRUN" => commands::water_run(host, args),
            "RD_CONFLICTS" => commands::conflicts(host, args),
            "RD_UTILDESIGN" => commands::util_design(host, args),
            "RD_PIPEFLOW" => commands::pipe_flow(host, args),
            "RD_PIPECATCH" => commands::pipe_catch(host, args),
            "RD_IDF" => commands::idf_cmd(host, args),
            "RD_PIPEADD" => commands::pipe_add(host, args),
            "RD_PIPEDEL" => commands::pipe_del(host, args),
            "RD_PIPEEDIT" => commands::pipe_edit(host, args),
            "RD_STRUCTADD" => commands::struct_add(host, args),
            "RD_STRUCTEDIT" => commands::struct_edit(host, args),
            "RD_ALIGNEDIT" => commands::align_edit(host, args),
            "RD_ALIGNELEMENTS" => commands::align_elements(host, args),
            "RD_ALIGNREDRAW" => commands::align_redraw(host, args),
            "RD_PIINSERT" => commands::pi_tool(host, commands::PiTool::Insert, args),
            "RD_PIDELETE" => commands::pi_tool(host, commands::PiTool::Delete, args),
            "RD_PIMOVE" => commands::pi_tool(host, commands::PiTool::Move, args),
            "RD_PICURVE" => commands::pi_tool(host, commands::PiTool::Curve, args),
            "RD_ALIGNOFFSET" => commands::align_offset(host, args),
            "RD_ALIGNWIDEN" => commands::align_widen(host, args),
            "RD_LANDXMLEXPORT" => commands::landxml_export(host, args),
            "RD_ALIGNSTATION" => commands::align_station(host, args),
            "RD_ALIGNLABELS" => commands::align_labels(host, args),
            "RD_ALIGNREVERSE" => commands::align_reverse(host, args),
            // A14: the list is the Project Browser's Alignments section;
            // the button shows the panel, and the lines are printed as before.
            "RD_ALIGNLIST" => {
                commands::align_list(host, args);
                if args.trim().is_empty() {
                    self.panels.show_project(host);
                }
            }
            "RD_ALIGNRENAME" => commands::align_rename(host, args),
            "RD_ALIGNTYPE" => commands::align_type(host, args),
            "RD_ALIGNCONNECT" => commands::align_connect(host, args),
            "RD_CURBRETURN" => commands::curb_return(host, args),
            "RD_ALIGNSPLIT" => commands::align_split(host, args),
            "RD_ALIGNJOIN" => commands::align_join(host, args),
            "RD_ALIGNADD" => commands::align_add(host, args),
            "RD_ALIGNBESTFIT" => commands::align_best_fit(host, args),
            "RD_LAYOUTALIGN" => commands::layout_align(host, args),
            "RD_ALIGNDELETE" => commands::align_delete(host, args),
            "RD_ALIGNUNDRAW" => commands::align_undraw(host, args),
            "RD_ALIGNREPORT" => commands::align_report(host, args),
            "RD_REPORTS" => commands::reports(host, args),
            "RD_REPORTCREATE" => commands::report_create(host, args),
            "RD_REPORTRUN" => commands::report_run(host, args),
            "RD_RPTSTAEQ" => commands::rpt(host, "RD_RPTSTAEQ", args),
            "RD_RPTSPEEDS" => commands::rpt(host, "RD_RPTSPEEDS", args),
            "RD_RPTSUPER" => commands::rpt(host, "RD_RPTSUPER", args),
            "RD_RPTPOINTSTAOFF" => commands::rpt(host, "RD_RPTPOINTSTAOFF", args),
            "RD_RPTCURVES" => commands::rpt(host, "RD_RPTCURVES", args),
            "RD_RPTCROSSINGS" => commands::rpt(host, "RD_RPTCROSSINGS", args),
            "RD_RPTGRADEBREAKS" => commands::rpt(host, "RD_RPTGRADEBREAKS", args),
            "RD_RPTPROFDIFF" => commands::rpt(host, "RD_RPTPROFDIFF", args),
            "RD_RPTSLOPESTAKE" => commands::rpt(host, "RD_RPTSLOPESTAKE", args),
            "RD_RPTPOINTCODES" => commands::rpt(host, "RD_RPTPOINTCODES", args),
            "RD_RPTREGIONS" => commands::rpt(host, "RD_RPTREGIONS", args),
            "RD_RPTSHAPEAREAS" => commands::rpt(host, "RD_RPTSHAPEAREAS", args),
            "RD_RPTLINKS" => commands::rpt(host, "RD_RPTLINKS", args),
            "RD_RPTCORRSUMMARY" => commands::rpt(host, "RD_RPTCORRSUMMARY", args),
            "RD_RPTCURBRETURNS" => commands::rpt(host, "RD_RPTCURBRETURNS", args),
            "RD_RPTMASSHAUL" => commands::rpt(host, "RD_RPTMASSHAUL", args),
            "RD_RPTSECTIONVIEWS" => commands::rpt(host, "RD_RPTSECTIONVIEWS", args),
            "RD_RPTELEVBANDS" => commands::rpt(host, "RD_RPTELEVBANDS", args),
            "RD_RPTSLOPEBANDS" => commands::rpt(host, "RD_RPTSLOPEBANDS", args),
            "RD_RPTSURFVOLUMES" => commands::rpt(host, "RD_RPTSURFVOLUMES", args),
            "RD_RPTSURFPOINTS" => commands::rpt(host, "RD_RPTSURFPOINTS", args),
            "RD_RPTPOINTLIST" => commands::rpt(host, "RD_RPTPOINTLIST", args),
            "RD_RPTPOINTINVERSE" => commands::rpt(host, "RD_RPTPOINTINVERSE", args),
            "RD_RPTDESCKEYS" => commands::rpt(host, "RD_RPTDESCKEYS", args),
            "RD_RPTRIVERPROFILE" => commands::rpt(host, "RD_RPTRIVERPROFILE", args),
            "RD_RPTRIVERXS" => commands::rpt(host, "RD_RPTRIVERXS", args),
            "RD_RPTRIVERSTRUCT" => commands::rpt(host, "RD_RPTRIVERSTRUCT", args),
            "RD_RPTPIPES" => commands::rpt(host, "RD_RPTPIPES", args),
            "RD_RPTSTRUCTURES" => commands::rpt(host, "RD_RPTSTRUCTURES", args),
            "RD_RPTPIPEVIOLATIONS" => commands::rpt(host, "RD_RPTPIPEVIOLATIONS", args),
            "RD_RPTSTORMSEWER" => commands::rpt(host, "RD_RPTSTORMSEWER", args),
            "RD_RPTSANITARY" => commands::rpt(host, "RD_RPTSANITARY", args),
            "RD_RPTPIPEQTY" => commands::rpt(host, "RD_RPTPIPEQTY", args),
            "RD_RPTCONFLICTS" => commands::rpt(host, "RD_RPTCONFLICTS", args),
            "RD_RPTUTILCROSS" => commands::rpt(host, "RD_RPTUTILCROSS", args),
            "RD_RPTINVENTORY" => commands::rpt(host, "RD_RPTINVENTORY", args),
            "RD_RPTDATAREFS" => commands::rpt(host, "RD_RPTDATAREFS", args),
            "RD_RPTSHEETS" => commands::rpt(host, "RD_RPTSHEETS", args),
            "RD_ALIGNSPEED" => commands::align_speed(host, args),
            "RD_ALIGNCHECK" => commands::align_check(host, args),
            "RD_ALIGNLAYOUT" => commands::align_layout(host, args),
            "RD_POINTIMPORT" => commands::point_import(host, args),
            "RD_POINTDRAW" => commands::point_draw(host, args),
            "RD_POINTADD" => commands::point_add(host, args),
            "RD_POINTALIGN" => commands::point_align(host, args),
            "RD_POINTSURF" => commands::point_surf(host, args),
            "RD_POINTINTERP" => commands::point_interp(host, args),
            "RD_POINTSLOPE" => commands::point_slope(host, args),
            "RD_POINTINT" => commands::point_int(host, args),
            "RD_POINTCORRIDOR" => commands::point_corridor(host, args),
            "RD_FIGURES" => commands::figures(host, args),
            "RD_POINTEDIT" => commands::point_edit(host, args),
            "RD_POINTMOVE" => commands::point_move(host, args),
            "RD_POINTDEL" => commands::point_del(host, args),
            "RD_POINTRENUMBER" => commands::point_renumber(host, args),
            "RD_POINTLOCK" => commands::point_lock(host, args),
            "RD_POINTNEXT" => commands::point_next(host, args),
            "RD_POINTGROUP" => commands::point_group(host, args),
            "RD_POINTLIST" => commands::point_list(host, args),
            "RD_POINTEXPORT" => commands::point_export(host, args),
            "RD_POINTTABLE" => commands::point_table(host, args),
            "RD_DESCKEY" => commands::desc_key(host, args),
            "RD_POINTSTYLE" => commands::point_style(host, args),
            "RD_COORDSYS" => commands::coord_sys(host, args),
            "RD_IMAGERY" => commands::imagery(host, args),
            "RD_IMAGERYKEY" => commands::imagery_key(host, args),
            "RD_IMAGERYADJUST" => commands::imagery_adjust(host, args),
            "RD_SAMPLELINES" => commands::sample_lines(host, args),
            "RD_SLEDIT" => commands::sample_line_edit(host, args),
            "RD_SECTIONVIEWS" => commands::section_views(host, args),
            "RD_SECTIONPROJECT" => commands::section_project(host, args),
            "RD_SECTIONWINDOW" => commands::section_window(host, args),
            "RD_POLYSECTION" => commands::polyline_section(host, args),
            "RD_SECTIONREPORT" => commands::section_report(host, args),
            "RD_COMPOSER" => commands::composer(host, args),
            "RD_COMPOSERPLINES" => commands::composer_plines(host, args),
            "RD_ASSEMBLYINSERT" => commands::assembly_insert(host, args),
            "RD_CORRIDOR" => commands::corridor(host, args),
            "RD_REBUILD" => commands::rebuild(host, args),
            "RD_AUTOREBUILD" => commands::auto_rebuild(host, args),
            "RD_SUPERELEV" => commands::super_elev(host, args),
            "RD_SUPEREDIT" => commands::super_edit(host, args),
            "RD_SUPERVIEW" => commands::super_view(host, args),
            "RD_SUPERAPPLY" => commands::super_apply(host, args),
            "RD_RAILCANT" => commands::rail_cant(host, args),
            "RD_VOLUMES" => commands::volumes(host, args),
            "RD_QUANTITIES" => commands::quantities(host, args),
            "RD_VOLUMETABLE" => commands::volume_table(host, args),
            "RD_MASSHAUL" => commands::mass_haul(host, args),
            "RD_VIEWFRAMES" => commands::view_frames(host, args),
            "RD_DATAREF" => commands::data_ref(host, args),
            "RD_SHEETS" => commands::sheets(host, args),
            "RD_RMEEXPORT" => commands::rme_export(host, args),
            "RD_CORRIDORSURF" => commands::corridor_surf(host, args),
            "RD_DITCHMARKS" => commands::ditch_marks_command(host, args),
            "RD_CORRDELETE" => commands::corr_delete(host, args),
            "RD_CORRUNDRAW" => commands::corr_undraw(host, args),
            "RD_CORREDIT" => commands::corr_edit(host, args),
            "RD_CORRSTYLE" => commands::corr_style(host, args),
            "RD_CORRHATCH" => commands::corr_hatch(host, args),
            "RD_CORRHATCHLEGEND" => commands::corr_hatch_legend(host, args),
            "RD_CORRREGION" => commands::corr_region(host, args),
            "RD_CORRADDREGION" => commands::corr_add_region(host, args),
            "RD_CORRSPLIT" => commands::corr_split(host, args),
            "RD_CORREDITREGION" => commands::corr_edit_region(host, args),
            "RD_CORRGRIPS" => commands::corr_grips(host, args),
            "RD_CORREDGE" => commands::corr_edge(host, args),
            "RD_RESTORE" => commands::restore(host, args),
            "RD_CORRRESTORE" => commands::corr_restore(host, args),
            "RD_INTERSECTION" => commands::intersection(host, args),
            "RD_CULDESAC" => commands::culdesac(host, args),
            "RD_SURFVOLUME" => commands::surf_volume(host, args),
            "RD_SURFCREATE" => commands::surf_create(host, args),
            "RD_SURFREBUILD" => commands::surf_rebuild(host, args),
            "RD_SURFDRAW" => commands::surf_draw(host, args),
            "RD_SURFSTATS" => commands::surf_stats(host, args),
            "RD_SURFLABEL" => commands::surf_label(host, args),
            "RD_SURFEXTRACT" => commands::surf_extract(host, args),
            "RD_SURFDELETE" => commands::surf_delete(host, args),
            "RD_SURFUNDRAW" => commands::surf_undraw(host, args),
            "RD_SURFRESTORE" => commands::surf_restore(host, args),
            "RD_SURFSTYLE" => commands::surf_style(host, args),
            "RD_SURFLEGEND" => commands::surf_legend(host, args),
            "RD_SURFELEV" => commands::surf_elev(host, args),
            "RD_SURFADDPT" => commands::surf_add_point(host, args),
            "RD_SURFDELPT" => commands::surf_edit(host, "RD_SURFDELPT", args),
            "RD_SURFSWAP" => commands::surf_edit(host, "RD_SURFSWAP", args),
            "RD_SURFADDLINE" => commands::surf_add_line(host, args),
            "RD_SURFDELLINE" => commands::surf_del_line(host, args),
            "RD_SURFEDITS" => commands::surf_edits(host, args),
            "RD_SURFSMOOTH" => commands::surf_smooth(host, args),
            "RD_SURFRAISE" => commands::surf_raise(host, args),
            "RD_SURFPTELEV" => commands::surf_pt_elev(host, args),
            "RD_SURFDELPOLY" => commands::surf_del_poly(host, args),
            "RD_SURFPASTE" => commands::surf_paste(host, args),
            "RD_SURFSIMPLIFY" => commands::surf_simplify(host, args),
            "RD_SURFFLAT" => commands::surf_flat(host, args),
            "RD_SURFADDGROUP" => commands::surf_add_group(host, args),
            "RD_PAD" => commands::pad(host, args),
            "RD_FEATLINE" => commands::feat_line(host, args),
            "RD_FEATEDIT" => commands::feat_edit(host, args),
            "RD_FEATGRADE" => commands::feat_grade(host, args),
            "RD_FEATVOLUME" => commands::feat_volume(host, args),
            "RD_FEATDELETE" => commands::feat_delete(host, args),
            "RD_FEATLIST" => commands::feat_list(host, args),
            "RD_TRAVERSE" => commands::trav_cmd(host, args),
            "RD_TRAVADJUST" => commands::trav_adjust(host, args),
            "RD_TRAVPOINTS" => commands::trav_points(host, args),
            "RD_TRAVREPORT" => commands::trav_report(host, args),
            "RD_TRAVDRAW" => commands::trav_draw(host, args),
            "RD_TRAVLIST" => commands::trav_list(host, args),
            "RD_TRAVDELETE" => commands::trav_delete(host, args),
            "RD_PARCEL" => commands::parcel_cmd(host, args),
            "RD_PARCELSUB" => commands::parcel_sub(host, args),
            "RD_PARCELEDIT" => commands::parcel_edit(host, args),
            "RD_PARCELLABEL" => commands::parcel_label(host, args),
            "RD_PARCELTABLE" => commands::parcel_table(host, args),
            "RD_PARCELREPORT" => commands::parcel_report(host, args),
            "RD_PARCELLIST" => commands::parcel_list(host, args),
            "RD_PARCELDELETE" => commands::parcel_delete(host, args),
            "RD_PADRAISE" => commands::pad_raise(host, args),
            "RD_PADBALANCE" => commands::pad_balance(host, args),
            "RD_PADVOLUME" => commands::pad_volume(host, args),
            "RD_SURFBREAK" => commands::surf_break(host, args),
            "RD_SURFCONTOUR" => commands::surf_contour(host, args),
            "RD_SURFADDOBJ" => commands::surf_add_obj(host, args),
            "RD_SURFDEM" => commands::surf_dem(host, args),
            "RD_SURFGRID" => commands::surf_grid(host, args),
            "RD_TERRAIN" => commands::terrain(host, args),
            "RD_LASIMPORT" => commands::las_import(host, args),
            "RD_SURFVOLGRID" => commands::surf_volgrid(host, args),
            "RD_SURFVOLTIN" => commands::surf_voltin(host, args),
            "RD_SURFBOUNDARY" => commands::surf_boundary(host, args),
            "RD_PROFILESURF" => commands::profile_surf(host, args),
            "RD_QUICKPROFILE" => commands::quick_profile(host, args),
            "RD_WATERDROP" => commands::water_drop(host, args),
            "RD_CATCHMENT" => commands::catchment(host, args),
            "RD_PROFILEVIEW" => commands::profile_view(host, args),
            "RD_PROFVIEWBATCH" => commands::prof_view_batch(host, args),
            "RD_PROFWINDOW" => commands::prof_window(host, args),
            "RD_PROFILEDRAW" => commands::profile_draw(host, args),
            "RD_PROFILEDELETE" => commands::prof_delete(host, args),
            "RD_PROFILEPROJECT" => commands::profile_project(host, args),
            "RD_PROFILELIST" => commands::profile_list(host, args),
            "RD_PVI" => commands::pvi(host, args),
            "RD_PROFBESTFIT" => commands::profile_best_fit(host, args),
            "RD_PROFLAYOUT" => commands::profile_layout(host, args),
            "RD_PROFEDIT" => commands::prof_edit(host, args),
            "RD_PROFAPPLY" => commands::prof_apply(host, args),
            "RD_PROFELEMENTS" => commands::prof_elements(host, args),
            "RD_PROFCOPY" => commands::prof_copy(host, args),
            "RD_PROFRENAME" => commands::prof_rename(host, args),
            "RD_SURFRENAME" => commands::surf_rename(host, args),
            "RD_CORRIDORRENAME" => commands::corridor_rename(host, args),
            "RD_PROFRAISE" => commands::prof_raise(host, args),
            "RD_PROFOFFSET" => commands::prof_offset(host, args),
            "RD_PROFSUPERIMPOSE" => commands::prof_superimpose(host, args),
            "RD_PROFILEDESIGN" => commands::profile_design(host, args),
            "RD_PROFIMPORT" => commands::prof_import(host, args),
            "RD_PROFREPORT" => commands::prof_report(host, args),
            "RD_STAKEOUT" => commands::stakeout(host, args),
            "RD_PROFCHECK" => commands::prof_check(host, args),
            "RD_PROFSPECCHECK" => commands::prof_spec_check(host, args),
            "RD_SIGHTDIST" => commands::sight_dist(host, args),
            "RD_PVIINSERT" => commands::pvi_insert(host, args),
            "RD_PVIDELETE" => commands::pvi_delete(host, args),
            "RD_PVIMOVE" => commands::pvi_move(host, args),
            "RD_PVICURVE" => commands::pvi_curve(host, args),
            "RD_PROFLABELS" => commands::prof_labels(host, args),
            "RD_PROFVIEWSTYLE" => commands::prof_view_style(host, args),
            "RD_ALIGNDRAW" => commands::align_draw(host, args),
            "RD_STAOFF" => commands::sta_off(host, args),
            "RD_ALIGNINQ" => commands::align_inq(host, args),
            "RD_ALIGNTABLE" => commands::align_table(host, args),
            "RD_STAOFFLABEL" => commands::staoff_label(host, args),
            _ => return false,
        }
        // The project list follows commands that add, rename or delete
        // alignments while a panel is on screen. The panel commands themselves
        // have already refreshed the panels.
        let verb_upper = verb.to_ascii_uppercase();
        if !matches!(verb_upper.as_str(), "RD_PANELS" | "RD_PANELCIVIL" | "RD_PANELPROPS") {
            self.panels.after_command(host);
        }
        // Follow this drawing's project for saves made outside OCS (the
        // editor window), after the command has applied any project change.
        self.panels.watch(host);
        // The drawing changed: re-declare the PI grips (the host pulls them
        // at message boundaries; `on_notification` has no HostApi for this).
        if !matches!(verb_upper.as_str(), "RD_PANELS" | "RD_PANELCIVIL" | "RD_PANELPROPS") {
            self.grips.refresh(host);
        }
        true
    }
}

/// Slice 1 smoke test: draw one 100 m line on `C-ALIGN` as a single undo step.
fn hello(host: &mut dyn HostApi) {
    host.push_undo(&crate::commands::undo_cmd("RD_HELLO"));
    // Returns None when the layer already exists, which is fine.
    host.add_layer(LayerConfig { name: LAYER_ALIGN.to_string(), ..Default::default() });
    let mut line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(100.0, 0.0, 0.0));
    line.common.layer = LAYER_ALIGN.to_string();
    host.add_entity(EntityType::Line(line));
    host.bump_geometry();
    host.set_dirty();
    host.push_info("Civil-OCS: drew a 100 m line on C-ALIGN from (0,0) to (100,0).");
}

// API 14's export_plugin! emits `ocs_plugin_run(socket: *const c_char)`, a
// safe extern "C" fn that dereferences the host's NUL-terminated socket name.
// Clippy wants such a function marked unsafe, but the C ABI the host calls
// does not, so allow the lint for the generated items only.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub mod plugin_exports {
    ocs_plugin_api::export_plugin!(super::CivilPlugin::new());
}

#[cfg(test)]
mod ribbon_tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    /// Command ids the ribbon runs (tools and dropdown entries), and the dropdown ids.
    fn ribbon_ids() -> (Vec<String>, Vec<&'static str>) {
        let (mut cmds, mut menus) = (Vec::new(), Vec::new());
        for g in ribbon_groups() {
            for item in &g.tools {
                match item {
                    RibbonItem::Tool(t) | RibbonItem::LabeledTool(t) | RibbonItem::LargeTool(t) => match &t.event {
                        ModuleEvent::Command(c) => cmds.push(c.clone()),
                        ModuleEvent::PluginFileDialog { command, .. } => cmds.push(command.clone()),
                        _ => panic!("{}: unexpected event", t.id),
                    },
                    RibbonItem::LargeDropdown { id, items, default, .. } | RibbonItem::LabeledDropdown { id, items, default, .. } => {
                        assert!(items.iter().any(|(c, _, _)| c == default), "{id}: default not in its items");
                        menus.push(*id);
                        cmds.extend(items.iter().map(|(c, _, _)| c.to_string()));
                    }
                    _ => panic!("unexpected ribbon item"),
                }
            }
        }
        (cmds, menus)
    }

    /// The `"RD_…" =>` arms of `dispatch`.
    fn dispatched() -> BTreeSet<String> {
        include_str!("lib.rs")
            .lines()
            .filter_map(|l| l.trim().strip_prefix('"')?.split_once("\" =>").map(|(c, _)| c.to_string()))
            .filter(|c| c.starts_with("RD_"))
            .collect()
    }

    use crate::commands::TYPED_ONLY;

    #[test]
    fn every_button_runs_a_command_and_every_command_has_a_button() {
        let (cmds, menus) = ribbon_ids();
        let known = dispatched();
        // The Reports group repeats the older report commands on purpose
        // (once each), the Update group that closes a tab repeats the
        // rebuild and panel buttons, and Hand Over repeats Export LandXML
        // where the job ends; anywhere else a command line is on the
        // ribbon once.
        let outside_update: Vec<String> =
            civil_ribbon::places().into_iter().filter(|p| p.group != "Update" && p.group != "Hand Over").map(|p| p.line).collect();
        let mut seen = BTreeSet::new();
        for c in &outside_update {
            let again = !seen.insert(c.clone());
            let repeat = commands::report_def(c).is_some_and(|d| !d.new);
            assert!(!again || repeat, "{c} is on the ribbon twice");
        }
        for d in commands::REPORT_DEFS {
            let n = outside_update.iter().filter(|c| *c == d.cmd).count();
            assert_eq!(n, if d.new { 1 } else { 2 }, "{}: a new report is on the ribbon once (Reports), an older one twice", d.cmd);
        }
        // A button may run a command with arguments (`RD_LABELSIZE +`): the
        // command is its first word.
        let on_ribbon: BTreeSet<String> = cmds.iter().map(|c| c.split_whitespace().next().unwrap_or_default().to_string()).collect();
        for c in &on_ribbon {
            // "Nothing here yet" buttons are dispatched by their prefix.
            assert!(known.contains(c) || c.starts_with("RD_NOTHING_"), "{c} is on the ribbon but not dispatched");
        }
        let missing: Vec<_> = known
            .iter()
            .filter(|c| !on_ribbon.contains(*c) && *c != "RD_HELLO" && !TYPED_ONLY.contains(&c.as_str()))
            .collect();
        assert!(missing.is_empty(), "commands with no ribbon button: {missing:?}");
        for m in &menus {
            assert!(!known.contains(*m), "dropdown id {m} clashes with a command");
        }
        assert_eq!(menus.iter().collect::<BTreeSet<_>>().len(), menus.len(), "dropdown ids must be unique");
    }

    /// `docs/HELP.md`, the user's command reference (bug hunt 39).
    const HELP: &str = include_str!("../../../docs/HELP.md");

    /// The command table rows in `docs/HELP.md`: line number, command and the
    /// Ribbon button cell. A cell is split on `|`, except an escaped `\|` and
    /// a `|` inside backticks (a command signature may hold both).
    fn help_rows() -> Vec<(usize, String, String)> {
        let mut rows = Vec::new();
        for (n, line) in HELP.lines().enumerate() {
            let Some(line) = line.strip_prefix('|') else { continue };
            let (mut cells, mut cell, mut backtick) = (Vec::new(), String::new(), false);
            let mut chars = line.chars().peekable();
            while let Some(c) = chars.next() {
                match c {
                    '`' => {
                        backtick = !backtick;
                        cell.push(c);
                    }
                    '\\' if chars.peek() == Some(&'|') => {
                        chars.next();
                        cell.push('|');
                    }
                    '|' if !backtick => {
                        cells.push(cell.trim().to_string());
                        cell = String::new();
                    }
                    _ => cell.push(c),
                }
            }
            cells.push(cell.trim().to_string());
            if cells.len() < 3 {
                continue;
            }
            let Some(rest) = cells[0].strip_prefix('`') else { continue };
            let Some(cmd) = rest.split_whitespace().next().map(|c| c.trim_end_matches('`')).filter(|c| c.starts_with("RD_")) else {
                continue;
            };
            rows.push((n + 1, cmd.to_string(), cells[1].clone()));
        }
        rows
    }

    /// Where the ribbon puts each command, as HELP's Ribbon button cell
    /// writes it: `<tab> › <group> › <button>`, or `<tab> › <group> › <menu> ›
    /// <item>` for a dropdown entry (`civil_ribbon::place_of`: the button that runs it
    /// bare, else the first with arguments).
    fn ribbon_places() -> BTreeMap<String, String> {
        let mut places = BTreeMap::new();
        for p in civil_ribbon::places() {
            let cmd = p.line.split_whitespace().next().unwrap_or_default().to_string();
            if let (false, Some(at)) = (places.contains_key(&cmd), civil_ribbon::place_of(&cmd)) {
                places.insert(cmd, at.full_path());
            }
        }
        places
    }

    /// A row split into a lead and details (ux-findability B10) says where
    /// its details are, and they are there: under that heading of the same
    /// section, a paragraph that opens with the command. And the other way
    /// round: every details paragraph belongs to a row that points at its
    /// heading. A split row is still a three-cell row (a `|` not escaped in
    /// its text would cut the lead short without any other test noticing).
    #[test]
    fn split_help_rows_and_their_details_point_at_each_other() {
        let lines: Vec<&str> = HELP.lines().collect();
        // heading -> (line, the commands whose details open a paragraph there)
        let mut details: BTreeMap<String, (usize, BTreeSet<String>)> = BTreeMap::new();
        let mut heading: Option<String> = None;
        for (n, l) in lines.iter().enumerate() {
            if let Some(h) = l.strip_prefix("### ") {
                heading = (h.ends_with("command details") || h == "The Section Viewer").then(|| h.to_string());
                if let Some(h) = &heading {
                    assert!(details.insert(h.clone(), (n + 1, BTreeSet::new())).is_none(), "HELP.md:{}: a second '{h}' heading", n + 1);
                }
            } else if l.starts_with('#') {
                heading = None;
            } else if let (Some(h), Some(rest)) = (&heading, l.strip_prefix("**`RD_")) {
                let cmd = format!("RD_{}", rest.split('`').next().unwrap_or_default());
                assert!(details.get_mut(h).unwrap().1.insert(cmd.clone()), "HELP.md:{}: {cmd} has two details paragraphs under '{h}'", n + 1);
            }
        }
        let mut pointed: BTreeSet<(String, String)> = BTreeSet::new();
        for (line, cmd, _) in help_rows() {
            let row = lines[line - 1];
            let Some(at) = row.find("**Details:** *") else { continue };
            let tail = &row[at + "**Details:** *".len()..];
            let (h, end) = tail.split_once("* below.").unwrap_or_else(|| panic!("HELP.md:{line}: {cmd}: the Details pointer must read '*<heading>* below.'"));
            assert_eq!(end.trim(), "|", "HELP.md:{line}: {cmd}: the Details pointer ends the row");
            let (at_line, cmds) = details.get(h).unwrap_or_else(|| panic!("HELP.md:{line}: {cmd} points at '{h}', and there is no such heading"));
            assert!(*at_line > line, "HELP.md:{line}: {cmd} says its details are below; '{h}' is at line {at_line}");
            // The Section Viewer's section is prose about one window.
            assert!(h == "The Section Viewer" || cmds.contains(&cmd), "HELP.md:{line}: {cmd} points at '{h}', which has no paragraph opening with **`{cmd}`**");
            // Three cells: the signature may hold `|` in backticks or
            // escaped; nothing else may.
            let bars = {
                let (mut n, mut backtick, mut prev) = (0, false, ' ');
                for c in row.chars() {
                    match c {
                        '`' => backtick = !backtick,
                        '|' if !backtick && prev != '\\' => n += 1,
                        _ => {}
                    }
                    prev = c;
                }
                n
            };
            assert_eq!(bars, 4, "HELP.md:{line}: {cmd}: a split row has three cells; an unescaped | cuts its lead");
            pointed.insert((h.to_string(), cmd));
        }
        for (h, (line, cmds)) in &details {
            for cmd in cmds {
                assert!(pointed.contains(&(h.clone(), cmd.clone())), "HELP.md:{line}: '{h}' has details for {cmd}, but no row of {cmd} points there");
            }
        }
        assert!(pointed.iter().any(|(_, c)| c == "RD_LASIMPORT"), "RD_LASIMPORT is a split row");
    }

    /// Every command has a HELP row, every HELP row is a command, and each
    /// row's Ribbon button gives the place lib.rs puts it. A second row for
    /// an alternate typed form says `—`; typed-only commands must.
    #[test]
    fn help_lists_every_command_where_the_ribbon_puts_it() {
        let rows = help_rows();
        let mut by_cmd: BTreeMap<String, Vec<(usize, String)>> = BTreeMap::new();
        for (line, cmd, ribbon) in rows {
            by_cmd.entry(cmd).or_default().push((line, ribbon));
        }
        let known = dispatched();
        let help: BTreeSet<String> = by_cmd.keys().cloned().collect();
        let missing: Vec<String> = known.iter().filter(|c| *c != "RD_HELLO" && !help.contains(*c)).cloned().collect();
        assert!(missing.is_empty(), "commands with no docs/HELP.md row: {missing:?}");
        let extra: Vec<&String> = help.iter().filter(|c| !known.contains(*c)).collect();
        assert!(extra.is_empty(), "HELP rows for commands that are not dispatched: {extra:?}");
        let places = ribbon_places();
        for (cmd, rows) in &by_cmd {
            match places.get(cmd) {
                Some(place) => {
                    let found: Vec<usize> = rows.iter().filter(|(_, r)| r == place).map(|(l, _)| *l).collect();
                    assert!(!found.is_empty(), "{cmd}: no HELP row says {place:?}; rows are {:?}", rows);
                    for (line, ribbon) in rows {
                        assert!(ribbon == place || ribbon.starts_with('—'), "{cmd}: HELP.md:{line} says {ribbon:?}, but the ribbon puts it at {place:?}");
                    }
                }
                None => {
                    assert!(TYPED_ONLY.contains(&cmd.as_str()), "{cmd} has no ribbon button but is not in TYPED_ONLY");
                    for (line, ribbon) in rows {
                        assert!(ribbon.starts_with('—'), "{cmd}: HELP.md:{line} gives a ribbon place {ribbon:?}, but there is no button");
                    }
                }
            }
        }
    }

    /// The HELP Layers table and the built-in `C-` layers in the source are
    /// the same set, so a new layer is documented and a removed one leaves.
    #[test]
    fn the_help_layers_table_lists_every_built_in_layer() {
        fn collect(dir: &std::path::Path, out: &mut BTreeSet<String>) {
            for entry in std::fs::read_dir(dir).expect("src is missing") {
                let path = entry.expect("unreadable src entry").path();
                if path.is_dir() {
                    collect(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).expect("unreadable source");
                    for line in text.lines() {
                        let line = line.trim();
                        if let Some(rest) = line.strip_prefix("pub const LAYER_") {
                            if let Some((_, value)) = rest.split_once("= \"") {
                                if let Some((layer, _)) = value.split_once('"') {
                                    if layer.starts_with("C-") {
                                        out.insert(layer.to_string());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let mut declared = BTreeSet::new();
        collect(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src").as_path(), &mut declared);
        let mut table = BTreeSet::new();
        let mut in_layers = false;
        for line in HELP.lines() {
            if line.trim() == "## Layers" {
                in_layers = true;
            } else if in_layers && line.starts_with("## ") {
                break;
            } else if in_layers && line.starts_with("| `C-") {
                let mut rest = line;
                while let Some((_, after)) = rest.split_once('`') {
                    let Some((layer, tail)) = after.split_once('`') else { break };
                    if layer.starts_with("C-") {
                        table.insert(layer.to_string());
                    }
                    rest = tail;
                }
            }
        }
        assert!(!declared.is_empty(), "no LAYER_ constants found");
        let undocumented: Vec<&String> = declared.difference(&table).collect();
        assert!(undocumented.is_empty(), "layers with no row in HELP.md's Layers table: {undocumented:?}");
        let unknown: Vec<&String> = table.difference(&declared).collect();
        assert!(unknown.is_empty(), "HELP.md's Layers table names layers no constant declares: {unknown:?}");
    }

    /// The five tabs and their groups, left to right (UX pass, 2026-11-24;
    /// first tab split by the user, 2026-11-30): the project, the ground
    /// data, then the road on one tab in the order it is built, then the
    /// site and its utilities, then quantities, sheets and reports. Every
    /// tab ends with Update.
    #[test]
    fn the_tabs_follow_the_work_and_the_road_is_on_one_tab() {
        let tabs: Vec<(&str, Vec<&str>)> =
            (0..civil_ribbon::TABS.len()).map(|i| (civil_ribbon::TABS[i].title, civil_ribbon::tab_groups(i).iter().map(|g| g.title).collect())).collect();
        assert_eq!(
            tabs,
            [
                ("Civil-OCS", vec!["Project", "Civil Objects", "Update"]),
                ("Survey & Ground", vec!["Imagery", "Survey", "Points", "Surfaces", "Update"]),
                ("Road Design", vec!["Alignments", "Profiles", "Superelevation", "Assemblies", "Corridors", "Cross Sections", "Update"]),
                ("Site & Utilities", vec!["Grading", "Parcels", "Pipe Networks", "Water Networks", "Channels & Drainage", "Update"]),
                ("Quantities & Sheets", vec!["Quantity Takeoff", "Estimate", "Sheets", "Reports", "Hand Over", "Update"]),
            ]
        );
        for g in ribbon_groups() {
            for item in &g.tools {
                if let RibbonItem::LargeDropdown { id, label, items, .. } | RibbonItem::LabeledDropdown { id, label, items, .. } = item {
                    assert!(!id.starts_with("RD_NOTHING_") && !items.is_empty(), "{} › {label}: an empty dropdown is on the ribbon", g.title);
                    assert!(items.iter().all(|(c, _, _)| !c.starts_with("RD_DD_")), "{} › {label}: a placeholder item", g.title);
                }
            }
        }
    }

    /// Each object's main door is a plain large button, so its click never
    /// changes meaning (the host makes a dropdown's face run the item used
    /// last): the editors, the one create command of a corridor, the
    /// compute and quantity commands. Each dispatches when run bare.
    #[test]
    fn main_doors_are_plain_large_buttons() {
        let groups = ribbon_groups();
        for (group, label, cmd) in [
            ("Project", "Project", "RD_PROJECT"),
            ("Points", "Import Points", "RD_POINTIMPORT"),
            ("Civil Objects", "Edit Object", "RD_EDIT"),
            ("Alignments", "Edit Alignment", "RD_ALIGNWINDOW"),
            ("Profiles", "Edit Profile", "RD_PROFWINDOW"),
            ("Superelevation", "Edit Superelevation", "RD_SUPERWINDOW"),
            ("Assemblies", "Assembly Composer", "RD_COMPOSER"),
            ("Corridors", "Create Corridor", "RD_CORRIDOR"),
            ("Corridors", "Edit Corridor", "RD_CORREDIT"),
            ("Cross Sections", "Section Viewer", "RD_SECTIONWINDOW"),
            ("Cross Sections", "Sample Lines", "RD_SAMPLELINES"),
            ("Pipe Networks", "Utilities Designer", "RD_UTILDESIGN"),
            ("Pipe Networks", "Compute Pipe Network", "RD_PIPERUN"),
            ("Water Networks", "Compute Water Network", "RD_WATERRUN"),
            ("Channels & Drainage", "Hydraulics Calculator", "RD_HYDROCALC"),
            ("Channels & Drainage", "Compute River", "RD_RIVERRUN"),
            ("Quantity Takeoff", "Earthwork", "RD_VOLUMES"),
            ("Quantity Takeoff", "Material Quantities", "RD_QUANTITIES"),
            ("Estimate", "Export to RME", "RD_RMEEXPORT"),
            ("Sheets", "Create View Frames", "RD_VIEWFRAMES"),
            ("Sheets", "Create Sheets", "RD_SHEETS"),
            ("Reports", "All Reports", "RD_REPORTS"),
        ] {
            let g = groups.iter().find(|g| g.title == group).unwrap_or_else(|| panic!("no {group} group"));
            let found = g.tools.iter().any(|t| matches!(t, RibbonItem::LargeTool(t) if t.label == label && matches!(&t.event, ModuleEvent::Command(c) if c == cmd)));
            assert!(found, "{group}: {label} ({cmd}) must be a plain large button");
            // No dropdown of its group may hold it too: one door.
            let again = g.tools.iter().any(|t| matches!(t, RibbonItem::LargeDropdown { items, .. } | RibbonItem::LabeledDropdown { items, .. } if items.iter().any(|(c, _, _)| *c == cmd)));
            assert!(!again, "{group}: {label} is also inside a dropdown");
        }
        // Rebuild Out of Date closes every tab, as a plain large button.
        for i in 0..civil_ribbon::TABS.len() {
            let tab = civil_ribbon::tab_groups(i);
            let update = tab.last().unwrap();
            assert_eq!(update.title, "Update");
            assert!(
                matches!(&update.tools[0], RibbonItem::LargeTool(t) if t.label == "Rebuild Out of Date" && matches!(&t.event, ModuleEvent::Command(c) if c == "RD_REBUILD")),
                "{}: Update must lead with Rebuild Out of Date",
                civil_ribbon::TABS[i].title
            );
        }
    }

    /// The superelevation commands have their own section (#2342/#2345): it
    /// sits between Profiles and Assemblies and holds the five buttons (Rail
    /// Cant joined from Corridors on 2026-11-10, being a railway's
    /// superelevation). Corridors holds none of them, keeps its own in the
    /// 2026-11-24 slots, and every button's command dispatches when its
    /// click runs it bare.
    #[test]
    fn superelevation_has_its_own_section_between_profiles_and_assemblies() {
        let groups = ribbon_groups();
        let pos = |title: &str| groups.iter().position(|g| g.title == title).unwrap_or_else(|| panic!("no {title} group"));
        assert_eq!(pos("Superelevation"), pos("Profiles") + 1, "Superelevation must follow Profiles");
        assert_eq!(pos("Assemblies"), pos("Superelevation") + 1, "Assemblies must follow Superelevation");
        assert_eq!(pos("Corridors"), pos("Assemblies") + 1, "Corridors must follow Assemblies");
        assert_eq!(pos("Cross Sections"), pos("Corridors") + 1, "Cross Sections must follow Corridors");

        let in_group = |group: &str| -> Vec<(String, String, &'static str)> {
            civil_ribbon::places().into_iter().filter(|p| p.group == group).map(|p| (p.menu.unwrap_or_default(), p.line, p.label)).collect()
        };
        let owned = |list: &[(&str, &str, &'static str)]| -> Vec<(String, String, &'static str)> {
            list.iter().map(|(m, c, l)| (m.to_string(), c.to_string(), *l)).collect()
        };
        assert_eq!(
            in_group("Superelevation"),
            owned(&[
                ("", "RD_SUPERWINDOW", "Edit Superelevation"),
                ("Calculate", "RD_SUPERELEV", "Calculate Superelevation"),
                ("Calculate", "RD_RAILCANT", "Rail Cant"),
                ("", "RD_SUPEREDIT", "Superelevation Table"),
                ("", "RD_SUPERVIEW", "Draw Superelevation"),
            ])
        );
        assert_eq!(
            in_group("Corridors"),
            owned(&[
                ("", "RD_CORRIDOR", "Create Corridor"),
                ("", "RD_CORREDIT", "Edit Corridor"),
                ("New Intersection", "RD_INTERSECTION", "Create Intersection"),
                ("New Intersection", "RD_CULDESAC", "Create Cul-de-sac"),
                ("", "RD_CORRIDORSURF", "Corridor Surface"),
                ("Regions", "RD_CORRADDREGION", "Add Region"),
                ("Regions", "RD_CORRSPLIT", "Split Region"),
                ("Regions", "RD_CORREDITREGION", "Edit Region"),
                ("Regions", "RD_CORREDGE", "Remove Edge"),
                ("Regions", "RD_CORRGRIPS", "Region Grips On/Off"),
                ("Regions", "RD_CORRGRIPS EDGE", "Edge Grips On/Off"),
                ("Display", "RD_CORRSTYLE", "Corridor Styles"),
                ("Display", "RD_CORRHATCH", "Plan Hatch"),
                ("Display", "RD_CORRHATCHLEGEND", "Plan Hatch Legend"),
                ("Display", "RD_DITCHMARKS", "Ditch Marks"),
                ("Display", "RD_CORRUNDRAW", "Remove from Drawing"),
                ("Manage", "RD_CORRIDORRENAME", "Rename Corridor"),
                ("Manage", "RD_CORRRESTORE", "Restore Corridor"),
                ("Manage", "RD_CORRDELETE", "Delete Corridor"),
            ])
        );
        // The way from a drawn corridor to its cross sections sits with the
        // viewer now, on the same tab.
        assert_eq!(civil_ribbon::place_of("RD_SECTIONWINDOW").unwrap().path(), "Cross Sections › Section Viewer");
        assert!(in_group("Cross Sections").contains(&(String::new(), "RD_SECTIONWINDOW PICK".to_string(), "Section Viewer at a Picked Station")));
        assert!(crate::commands::dispatched_on_a_project("RD_CORREDIT"), "RD_CORREDIT does not dispatch");
        let corridor_lines: Vec<String> = in_group("Corridors").into_iter().map(|(_, c, _)| c).collect();
        for moved in ["RD_SUPERELEV", "RD_SUPERVIEW", "RD_SUPERWINDOW", "RD_SUPEREDIT", "RD_RAILCANT"] {
            assert!(!corridor_lines.iter().any(|c| c == moved), "Corridors still holds {moved}");
            assert!(crate::commands::dispatched_on_a_project(moved), "{moved} does not dispatch");
        }
    }

    /// HELP's prose names buttons by the paths the ribbon has now: none of
    /// the four old slot words is a path segment, the old tab names are
    /// gone, and wherever a tab is named with a `›` after it, a group of
    /// that tab follows.
    #[test]
    fn help_prose_names_the_ribbon_as_it_is() {
        for old in ["› Create ›", "› Export ›", "› Edit ›", "› Styles ›", "Ground Data", "Grading & Drainage", "Plan Production", "Output › "] {
            let at = HELP.lines().position(|l| l.contains(old));
            assert!(at.is_none(), "HELP.md:{}: still says {old:?}", at.unwrap_or(0) + 1);
        }
        let mut named = 0;
        for (n, line) in HELP.lines().enumerate() {
            for tab in civil_ribbon::TABS {
                let lead = format!("{} › ", tab.title);
                for rest in line.split(lead.as_str()).skip(1) {
                    let group = tab.groups.iter().find(|g| rest.starts_with(**g));
                    assert!(group.is_some(), "HELP.md:{}: after '{}' comes no group of that tab: {:?}", n + 1, tab.title, rest.chars().take(40).collect::<String>());
                    named += 1;
                }
            }
        }
        assert!(named >= 20, "only {named} tab paths found in HELP: the scan lost them");
    }

    /// One plugin shows every tab (host API v31): the main one from
    /// `ribbon`, titled by the manifest's name, the other four fixed ones
    /// from `ribbon_tabs` (Survey & Ground right after it), then the
    /// contextual ones; each with its own module id and the groups
    /// `civil_ribbon` gives it.
    #[test]
    fn the_plugin_shows_every_tab_itself() {
        let plugin = CivilPlugin::new();
        assert!(MANIFEST.api_version.major >= 31, "ribbon_tabs needs API 31");
        let main = plugin.ribbon();
        assert_eq!(main.title(), MANIFEST.name, "the main tab is titled by the plugin's name");
        let extra = plugin.ribbon_tabs();
        let fixed = civil_ribbon::TABS.len() - 1;
        let mut titles = vec![main.title()];
        let mut ids = vec![main.id()];
        for (k, t) in extra.iter().enumerate() {
            titles.push(t.module.title());
            ids.push(t.module.id());
            let got: Vec<&str> = t.module.ribbon_groups().iter().map(|g| g.title).collect();
            if k < fixed {
                assert!(t.contextual.is_none(), "{} is a fixed tab", t.module.title());
                let want: Vec<&str> = civil_ribbon::tab_groups(k + 1).iter().map(|g| g.title).collect();
                assert_eq!(got, want, "{}", t.module.title());
            } else {
                // Shown while a selected entity's CIVIL tag is of its kind:
                // the rule is the record `draw::Tag` writes for that kind.
                let tab = &civil_ribbon::CONTEXT_TABS[k - fixed];
                assert_eq!((t.module.title(), t.module.id()), (tab.title, tab.id));
                let rule = t.contextual.as_ref().unwrap_or_else(|| panic!("{} is contextual", tab.title));
                assert_eq!((rule.xdata_app.as_str(), rule.value_prefix.clone()), ("CIVIL", Some(draw::class_mark(tab.kind))));
                assert!(MANIFEST.xdata_apps.contains(&rule.xdata_app.as_str()));
                let want: Vec<&str> = tab.groups.iter().map(|g| g.title).collect();
                assert_eq!(got, want, "{}", tab.title);
            }
        }
        assert_eq!(titles[..=fixed], civil_ribbon::TABS.iter().map(|t| t.title).collect::<Vec<_>>());
        assert_eq!(titles[1], "Survey & Ground", "right after the main tab");
        assert_eq!(extra.len(), fixed + civil_ribbon::CONTEXT_TABS.len());
        assert_eq!(ids.iter().collect::<BTreeSet<_>>().len(), ids.len(), "{ids:?}");
    }

    /// The row of HELP's *When an object is selected* table for contextual
    /// tab `tab`, from the ribbon itself: each group, its buttons by their
    /// labels, a dropdown with its items in brackets.
    fn context_help_cell(tab: &civil_ribbon::ContextTab) -> String {
        let label = |line: &str| civil_ribbon::place_of_line(line).unwrap_or_else(|| panic!("{line} has no button")).label;
        tab.groups
            .iter()
            .map(|g| {
                let items: Vec<String> = g
                    .items
                    .iter()
                    .map(|item| match item {
                        civil_ribbon::ContextItem::Large(line) | civil_ribbon::ContextItem::Small(line) => label(line).to_string(),
                        civil_ribbon::ContextItem::Menu(name, lines) => format!("{name} ▾ ({})", lines.iter().map(|l| label(l)).collect::<Vec<_>>().join(", ")),
                    })
                    .collect();
                format!("**{}:** {}", g.title, items.join(", "))
            })
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// Done-when of batch 5, the HELP half: *When an object is selected*
    /// lists every contextual tab with exactly the buttons the ribbon gives
    /// it, in its order, and every one of those commands has its own row in
    /// HELP's command tables, at the place of its fixed button.
    #[test]
    fn help_lists_each_contextual_tab_and_every_command_on_it() {
        let section = HELP.split_once("\n## When an object is selected\n").expect("HELP has no 'When an object is selected' section").1;
        let section = section.split_once("\n## ").expect("a section follows").0;
        let rows: Vec<&str> = section.lines().filter(|l| l.starts_with("| **")).collect();
        assert_eq!(rows.len(), civil_ribbon::CONTEXT_TABS.len(), "one row per contextual tab: {rows:?}");
        let documented: BTreeMap<String, String> = help_rows().into_iter().map(|(_, cmd, place)| (cmd, place)).collect();
        for (row, tab) in rows.iter().zip(civil_ribbon::CONTEXT_TABS) {
            let cells: Vec<&str> = row.trim_matches('|').split(" | ").map(str::trim).collect();
            assert_eq!(cells.len(), 3, "{row}");
            assert_eq!(cells[0], format!("**{}**", tab.title), "the tabs in the ribbon's order");
            assert_eq!(cells[2], context_help_cell(tab), "{}: HELP's buttons against the ribbon's", tab.title);
            for line in tab.lines() {
                let cmd = line.split_whitespace().next().unwrap();
                let place = documented.get(cmd).unwrap_or_else(|| panic!("{}: {cmd} has no row in HELP", tab.title));
                assert_eq!(*place, civil_ribbon::place_of(cmd).unwrap().full_path(), "{cmd}: its HELP row names its fixed button");
                assert!(crate::commands::dispatched_on_a_project(cmd), "{}: {cmd} does not dispatch", tab.title);
            }
        }
    }

    /// What the host's contextual rule reads (`contextual_rule_matches`:
    /// the record's application, and a string of it that starts with the
    /// prefix): each tab answers to the tag of its own kind of object and
    /// to no other tag this plugin writes.
    #[test]
    fn a_contextual_tab_answers_to_its_own_objects_tag() {
        let matches = |kind: &str, tag: &draw::Tag| {
            let (record, prefix) = (tag.record(), draw::class_mark(kind));
            record.application_name == draw::XDATA_APP && record.values.iter().any(|v| matches!(v, ocs_plugin_api::host::XDataValue::String(s) if s.starts_with(&prefix)))
        };
        let tags = [
            ("ALIGN", draw::Tag::alignment("Main Road")),
            ("PVIEW", draw::Tag::profile_view("Main Road view")),
            ("PROFILE", draw::Tag::profile("Main Road view", "Design")),
            ("CORR", draw::Tag::corridor("Main Road")),
            ("SURF", draw::Tag::surface("EG")),
            ("", draw::Tag::sample_lines("Main Road", "SL-1")),
            ("", draw::Tag::section_views("Main Road", "SL-1")),
            ("", draw::Tag::super_view("Main Road")),
            ("", draw::Tag::points()),
            ("", draw::Tag::point_table()),
            ("", draw::Tag::polyline_section("1F")),
            ("", draw::Tag::grading("Pad")),
            // A name or an owner that starts with another kind's word
            // shows only its own kind's tab (B's review of batch 5).
            ("ALIGN", draw::Tag::alignment("CORRIDOR ROAD")),
            ("SURF", draw::Tag::surface("ALIGNMENT EG")),
            ("PROFILE", draw::Tag::profile("PVIEW 1", "SURFACE")),
            ("", draw::Tag::sample_lines("ALIGNMENT 1", "PROFILE")),
        ];
        for tab in civil_ribbon::CONTEXT_TABS {
            let on: Vec<&str> = tags.iter().filter(|(_, tag)| matches(tab.kind, tag)).map(|(kind, _)| *kind).collect();
            assert!(!on.is_empty() && on.iter().all(|kind| *kind == tab.kind), "{}: {on:?}", tab.title);
        }
    }
}

/// How much of the selection a command reads when it starts: a dialog's
/// default is not worth more.
const SELECTION_PROBE: usize = 200;
/// How much of it is read before a pick step takes a selected object as
/// its pick ([`selected_picks`]); a longer selection is asked about.
const SELECTION_MAX: usize = 5000;

/// Selected objects of one kind: (a selected piece of it, its name).
type Named = Vec<(ocs_plugin_api::host::Handle, String)>;

/// What a selection holds, by kind of object, each object once.
#[derive(Default)]
struct SelectedObjects {
    alignments: Named,
    /// A view by its grid or by a profile line it drew.
    views: Named,
    corridors: Named,
    surfaces: Named,
    /// The profiles selected by a line of theirs, as (piece, profile).
    profiles: Named,
}

/// The alignments, profile views, corridors and surfaces among `handles`,
/// each once, as (a selected piece of it, its name); a view by its grid or
/// by a profile line it drew. `None` when the host cannot send the
/// entities.
///
/// One round trip for the tags, whatever is selected: a selected alignment
/// is hundreds of pieces, and a record read is a round trip each in the
/// plugin's process.
fn selected_objects(host: &dyn HostApi, handles: &[ocs_plugin_api::host::Handle]) -> Option<SelectedObjects> {
    let entities = host.entities_batch(handles).ok()?;
    let SelectedObjects { mut alignments, mut views, mut corridors, mut surfaces, mut profiles } = SelectedObjects::default();
    for (&h, entity) in handles.iter().zip(entities) {
        let Some(tag) = entity.as_ref().and_then(|e| e.common().extended_data.get_record(draw::XDATA_APP)).and_then(draw::Tag::from_record) else { continue };
        let (list, name) = match tag.kind.as_str() {
            "ALIGN" => (&mut alignments, tag.name),
            "PVIEW" => (&mut views, tag.name),
            "PROFILE" => match tag.owner {
                Some(view) => {
                    if !profiles.iter().any(|(_, n)| n.eq_ignore_ascii_case(&tag.name)) {
                        profiles.push((h, tag.name));
                    }
                    (&mut views, view)
                }
                None => continue,
            },
            "CORR" => (&mut corridors, tag.name),
            "SURF" => (&mut surfaces, tag.name),
            _ => continue,
        };
        if !list.iter().any(|(_, n)| n.eq_ignore_ascii_case(&name)) {
            list.push((h, name));
        }
    }
    Some(SelectedObjects { alignments, views, corridors, surfaces, profiles })
}

/// The one of `list`, or `None` with none or several.
fn the_one(list: &[(ocs_plugin_api::host::Handle, String)]) -> Option<(ocs_plugin_api::host::Handle, String)> {
    if list.len() == 1 { list.first().cloned() } else { None }
}

/// What the drawing's selection names, for [`commands::set_selection`]:
/// the alignment it is on (the first selected entity tagged as one), that
/// entity as a pick when no other alignment is selected with it, and the
/// one profile view selected. Only the first [`SELECTION_PROBE`] entities
/// are read here; a longer selection is marked `unread`, and a pick step
/// reads all of it before it takes a pick ([`selected_picks`]). A host
/// that cannot send the entities gets the old read, which stops at the
/// first alignment (so no pick is taken).
fn selection(host: &dyn HostApi) -> commands::Selection {
    let all = host.selection();
    if all.is_empty() {
        return commands::Selection::default();
    }
    let unread = all.len() > SELECTION_PROBE;
    let handles = &all[..all.len().min(SELECTION_PROBE)];
    let Some(SelectedObjects { alignments, views, corridors, surfaces, profiles }) = selected_objects(host, handles) else {
        let alignment = handles.iter().filter_map(|&h| draw::Tag::read(host, h)).find(|t| t.kind == "ALIGN").map(|t| t.name);
        return commands::Selection { alignment, ..Default::default() };
    };
    commands::Selection {
        alignment: alignments.first().map(|(_, name)| name.clone()),
        alignment_pick: the_one(&alignments).map(|(h, _)| h),
        view_pick: the_one(&views),
        corridor: the_one(&corridors).map(|(_, name)| name),
        surface: the_one(&surfaces).map(|(_, name)| name),
        // One profile line, in the one view selected.
        profile: the_one(&profiles).filter(|_| views.len() == 1).map(|(_, name)| name),
        project: None,
        unread,
    }
}

/// The road a selection with no alignment in it is on (batch 5): the one
/// selected corridor's alignment, else the one selected profile view's.
/// The command's first dialog then opens on that road, as it does for a
/// selected alignment; no pick is taken from it.
fn road_of(selection: &commands::Selection, p: &project::Project) -> Option<String> {
    if let Some(corridor) = &selection.corridor {
        return p.corridors().into_iter().find(|c| c.name.eq_ignore_ascii_case(corridor)).map(|c| c.alignment);
    }
    let (_, view) = selection.view_pick.as_ref()?;
    p.profile_views().into_iter().find(|v| v.name.eq_ignore_ascii_case(view)).map(|v| v.alignment)
}

/// The one alignment and the one profile view of the **whole** selection,
/// for a pick step when the selection is longer than what [`selection`]
/// read (B, 2026-11-30: Cad_Test's `11th Avenue` is 233 entities, so with
/// it and a second road selected the first 200 named one alignment, and
/// Reverse Alignment would have run on it without asking which). Neither,
/// past [`SELECTION_MAX`] entities or when the host cannot send them: the
/// step then asks.
pub(crate) fn selected_picks(host: &dyn HostApi) -> (Option<(ocs_plugin_api::host::Handle, String)>, Option<(ocs_plugin_api::host::Handle, String)>) {
    let all = host.selection();
    if all.len() > SELECTION_MAX {
        return (None, None);
    }
    match selected_objects(host, &all) {
        Some(found) => (the_one(&found.alignments), the_one(&found.views)),
        None => (None, None),
    }
}
