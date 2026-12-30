//! Project folders (Land Desktop style) and the plugin's settings file.
//!
//! ```text
//! <projects root>/<Job>/project.json
//!                      /align/<name>.json    civil_engine AlignmentData
//! ```
//! The current project is the one named in the drawing (XRecord
//! `CIVIL/PROJECT`), else the last one chosen with `RD_PROJECT`.

use std::path::{Path, PathBuf};

use civil_engine::alignment::AlignmentData;
pub use civil_engine::names::file_stem;
use civil_engine::names::{find_named, find_stored};
use ocs_plugin_api::host::{HostApi, PluginRequestSender, XRecordEntry, XRecordValue};
use ocs_plugin_api::ipc::protocol::{PluginRequest, PluginResponse};
use serde::{Deserialize, Serialize};

mod rename;

const PLUGIN_ID: &str = "io.github.paquein.civil";
const XRECORD_DICT: &[&str] = &["CIVIL"];
const XRECORD_NAME: &str = "PROJECT";

fn home() -> PathBuf {
    civil_engine::paths::home()
}

fn config_dir() -> PathBuf {
    civil_engine::paths::config_base().join("OpenCADStudio").join("plugins").join(PLUGIN_ID)
}

/// The folder this plugin is installed in. `tools/install.sh` writes the
/// `.so` and the `civil-editor` window program there.
pub fn install_dir() -> PathBuf {
    config_dir()
}

/// A grading (RD_PAD): a closed footprint graded to a surface. Its result
/// is the surface of the same name (`Definition::Grading`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GradingData {
    pub name: String,
    /// Closed footprint, [northing, easting, elevation], first point not repeated.
    pub footprint: Vec<[f64; 3]>,
    /// The ground surface it is graded to.
    pub surface: String,
    pub cut: f64,
    pub fill: f64,
    pub step: f64,
    #[serde(rename = "maxDist")]
    pub max_dist: f64,
    /// A flat pad at this elevation instead of the footprint's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elev: Option<f64>,
    /// Vertical offset from RAISE= and BALANCE, added to the elevations.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub raise: f64,
}

fn is_zero(x: &f64) -> bool {
    *x == 0.0
}

impl GradingData {
    pub fn criteria(&self) -> civil_engine::grading::Criteria {
        civil_engine::grading::Criteria { cut: self.cut, fill: self.fill, step: self.step, max_dist: self.max_dist, ..Default::default() }
    }

    /// The footprint as graded: flattened to `elev` when set, then raised.
    pub fn points(&self) -> Vec<[f64; 3]> {
        self.footprint.iter().map(|p| [p[0], p[1], self.elev.unwrap_or(p[2]) + self.raise]).collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub projects_root: PathBuf,
    #[serde(default)]
    pub current_project: Option<String>,
    /// Whole-object selection (`RD_SELECTOBJECT`): picking any piece of a
    /// Civil object selects all of it. On, and not written, by default
    /// (ux-interaction D5); only a machine that switched it off writes it.
    #[serde(default = "auto_on", skip_serializing_if = "is_on")]
    pub select_object: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { projects_root: home().join("CivilProjects"), current_project: None, select_object: true }
    }
}

impl Settings {
    fn path() -> PathBuf {
        config_dir().join("settings.json")
    }

    pub fn load() -> Self {
        civil_engine::damaged::read_or_default(&Self::path())
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path();
        write_json(&path, self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ProjectFile {
    name: String,
    units: String,
    /// How drawn text is sized (see [`TextScale`]). Missing in a project
    /// made before this setting existed, which takes the defaults.
    #[serde(default = "TextScale::default_paper_mm")]
    paper_text_height: f64,
    #[serde(default = "TextScale::default_scale")]
    drawing_scale: f64,
    /// The one label size control (`RD_LABELSIZE`): every drawn text height
    /// and the label sizes that go with it are multiplied by it, explicit
    /// `TEXT=`/`LABELSIZE=` heights included. Missing (and not written) at
    /// 1.0, so a project made before it existed reads and draws as before.
    #[serde(default = "LabelScale::one", skip_serializing_if = "LabelScale::is_one")]
    label_scale: f64,
    /// The master auto rebuild switch (`RD_AUTOREBUILD`, read and written
    /// by `civil_engine::update`); kept here so another setting's save
    /// doesn't drop it. Missing (and not written) when on.
    #[serde(default = "auto_on", skip_serializing_if = "is_on")]
    auto_rebuild: bool,
}

fn auto_on() -> bool {
    true
}

fn is_on(b: &bool) -> bool {
    *b
}

/// The project's label scale ([`Project::label_scale`]): a factor on every
/// drawn label, 1.0 by default, kept within [`LabelScale::MIN`]..[`LabelScale::MAX`].
pub struct LabelScale;

impl LabelScale {
    pub const MIN: f64 = 0.1;
    pub const MAX: f64 = 10.0;
    /// One `RD_LABELSIZE +` (or `-`) step: × (or ÷) 1.25.
    pub const STEP: f64 = 1.25;

    fn one() -> f64 {
        1.0
    }

    fn is_one(k: &f64) -> bool {
        *k == 1.0
    }

    /// `k` within the limits, rounded to 4 decimals so steps up and down
    /// come back to the same number (1.25 × 0.8 = 1). Not a finite number:
    /// none.
    pub fn clamp(k: f64) -> Option<f64> {
        k.is_finite().then(|| (k.clamp(Self::MIN, Self::MAX) * 10_000.0).round() / 10_000.0)
    }
}

/// How every drawn text that has no `TEXT=` of its own is sized: a paper
/// height (millimetres) at the drawing scale, as Civil 3D's annotative text.
/// The default, 2 mm at 1:500, draws 1.0 m high in a metric drawing.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextScale {
    /// The text's height on paper, in millimetres.
    pub paper_mm: f64,
    /// The drawing scale's denominator: 500 for 1:500.
    pub scale: f64,
}

impl Default for TextScale {
    fn default() -> Self {
        Self { paper_mm: Self::default_paper_mm(), scale: Self::default_scale() }
    }
}

impl TextScale {
    fn default_paper_mm() -> f64 {
        2.0
    }

    fn default_scale() -> f64 {
        500.0
    }

    /// The drawn height in drawing units (metres, in a metric drawing).
    pub fn height(&self) -> f64 {
        self.paper_mm / 1000.0 * self.scale
    }

    /// The scale refused as "not usable" unless both parts are positive,
    /// finite numbers within what a drawing can hold.
    pub fn checked(&self) -> Result<Self, String> {
        let ok = |v: f64, what: &str, max: f64| {
            (v.is_finite() && v > 0.0 && v <= max).then_some(v).ok_or_else(|| format!("{what} must be above 0 and at most {max}"))
        };
        let paper_mm = ok(self.paper_mm, "The paper text height (mm)", 1000.0)?;
        let scale = ok(self.scale, "The drawing scale (1:n)", 1_000_000.0)?;
        Ok(Self { paper_mm, scale })
    }
}

#[derive(Clone)]
pub struct Project {
    pub name: String,
    pub dir: PathBuf,
}

impl Project {
    pub fn exists(root: &Path, name: &str) -> bool {
        root.join(name).join("project.json").is_file()
    }

    pub fn open(root: &Path, name: &str) -> Result<Self, String> {
        if !Self::exists(root, name) {
            return Err(format!("Project '{name}' not found in {}", root.display()));
        }
        Ok(Self { name: name.to_owned(), dir: root.join(name) })
    }

    pub fn create(root: &Path, name: &str) -> Result<Self, String> {
        validate_name(name)?;
        // A new project's folder must also open on Windows (a project folder
        // moves between machines); existing ones still open as they are.
        if let Some(why) = civil_engine::names::windows_name_problem(name) {
            return Err(format!("{why}: pick another project name"));
        }
        let dir = root.join(name);
        for sub in ["align", "profile"] {
            std::fs::create_dir_all(dir.join(sub)).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        }
        write_json(&dir.join("project.json"), &ProjectFile {
            name: name.to_owned(),
            units: "metric".into(),
            paper_text_height: TextScale::default_paper_mm(),
            drawing_scale: TextScale::default_scale(),
            label_scale: 1.0,
            auto_rebuild: true,
        })?;
        Ok(Self { name: name.to_owned(), dir })
    }

    /// Project folder names under `root`, sorted.
    pub fn list(root: &Path) -> Vec<String> {
        let mut names: Vec<String> = civil_engine::names::sorted_paths(root)
            .into_iter()
            .filter_map(|p| p.file_name()?.to_str().map(String::from))
            .filter(|n| Self::exists(root, n))
            .collect();
        names.sort_by_key(|n| n.to_lowercase());
        names
    }

    /// The engine's view of this project's alignments and profiles, which
    /// owns the save rules (validation, unlinking, re-sampling, superimposed
    /// updates) shared with the editor window.
    pub(crate) fn core(&self) -> civil_engine::project::Project {
        civil_engine::project::Project::new(&self.name, &self.dir)
    }

    /// All stored alignments, sorted by name.
    pub fn alignments(&self) -> Vec<AlignmentData> {
        self.core().alignments()
    }

    /// Alignment by name. Spaces may be typed as `_`, and a real underscore
    /// in the name is still found (see [`find_named`]).
    pub fn alignment(&self, name: &str) -> Result<AlignmentData, String> {
        self.core().alignment(name)
    }

    /// Alignment by a stored name ([`find_stored`]): exact, then ignoring
    /// case; `_` is not read as a space. For the references the project
    /// writes down itself (offset and superimposed links, corridors,
    /// crossings), so one whose target has gone doesn't take a later
    /// alignment with the same name spelled with `_`.
    pub fn alignment_stored(&self, name: &str) -> Result<AlignmentData, String> {
        self.core().alignment_stored(name)
    }

    #[cfg(test)]
    fn profile_dir(&self, alignment: &str) -> PathBuf {
        self.dir.join("profile").join(file_stem(alignment))
    }

    /// Profiles of an alignment, sorted by name.
    pub fn profiles(&self, alignment: &str) -> Vec<civil_engine::profile::ProfileData> {
        self.core().profiles(alignment)
    }

    /// `name` as it is stored on `alignment` when a profile there has it in
    /// another case, else `name` itself. Names are matched as stored (see
    /// [`find_stored`]), so a command given `kerb` for the stored `Kerb`
    /// reuses `Kerb`, while `Kerb_Line` is a name of its own beside
    /// `Kerb Line`.
    pub fn profile_name(&self, alignment: &str, name: &str) -> String {
        self.core().profile_name(alignment, name)
    }

    /// Write a profile; returns true if it replaced an existing one. A
    /// profile already stored under the name in another case is replaced
    /// and keeps its stored spelling (rather than a second file being
    /// written beside it on a case-sensitive disk). The offset and
    /// superimposed profiles that follow it are rebuilt and written too.
    pub fn save_profile(&self, p: &civil_engine::profile::ProfileData) -> Result<bool, String> {
        self.core().save_profile(p)
    }

    /// Profile files that cannot be read ([`civil_engine::project::Project::damaged_profile_files`]).
    pub fn damaged_profile_files(&self) -> Vec<(String, String)> {
        self.core().damaged_profile_files()
    }

    /// Corridor files that cannot be read.
    pub fn damaged_corridor_files(&self) -> Vec<(String, String)> {
        self.core().damaged_corridor_files()
    }

    /// Old assembly files that cannot be read.
    pub fn damaged_assembly_files(&self) -> Vec<(String, String)> {
        self.core().damaged_assembly_files()
    }

    /// A superimposed profile rebuilt from its link (Civil 3D's Superimpose
    /// Profile): the source profile's elevations carried square across to
    /// `pr.alignment`. `pr` keeps its name, description and link.
    pub fn superimposed(&self, pr: &civil_engine::profile::ProfileData) -> Result<civil_engine::profile::ProfileData, String> {
        self.core().superimposed(pr)
    }

    /// Sample line groups of an alignment (`samplelines/<alignment>/<group>.json`).
    /// The engine owns the files, so the sections window reads and writes
    /// them the same way.
    pub fn sample_groups(&self, alignment: &str) -> Vec<civil_engine::section::SampleLines> {
        self.core().sample_groups(alignment)
    }

    pub fn save_sample_group(&self, g: &civil_engine::section::SampleLines) -> Result<(), String> {
        self.core().save_sample_group(g)
    }

    /// Named JSON records in `<dir>/<name>.json`, sorted by name.
    fn records<T: serde::de::DeserializeOwned>(&self, dir: &str, name: impl Fn(&T) -> String) -> Vec<T> {
        let mut out: Vec<T> = civil_engine::names::sorted_paths(&self.dir.join(dir))
            .into_iter()
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .filter_map(|p| serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok())
            .collect();
        out.sort_by_key(|r| name(r).to_lowercase());
        out
    }

    fn save_record<T: serde::Serialize + serde::de::DeserializeOwned>(&self, dir: &str, name: &str, r: &T, name_of: impl Fn(&T) -> Option<String>) -> Result<(), String> {
        self.save_record_replacing(dir, name, None, r, name_of)
    }

    /// [`Self::save_record`] for a rename: the file may hold `replacing`.
    fn save_record_replacing<T: serde::Serialize + serde::de::DeserializeOwned>(&self, dir: &str, name: &str, replacing: Option<&str>, r: &T, name_of: impl Fn(&T) -> Option<String>) -> Result<(), String> {
        let d = self.dir.join(dir);
        std::fs::create_dir_all(&d).map_err(|e| format!("Cannot create {}: {e}", d.display()))?;
        let path = d.join(format!("{}.json", file_stem(name)));
        refuse_shared_file::<T>(&path, name, replacing, name_of)?;
        write_json(&path, r)
    }

    /// Corridors (`corridor/<name>.json`).
    pub fn corridors(&self) -> Vec<civil_engine::corridor::CorridorData> {
        self.records("corridor", |c: &civil_engine::corridor::CorridorData| c.name.clone())
    }

    pub fn save_corridor(&self, c: &civil_engine::corridor::CorridorData) -> Result<(), String> {
        self.save_record("corridor", &c.name, c, |d| Some(d.name.clone()))
    }

    /// Save a corridor under its new name (rename): the file may hold `old`.
    pub(crate) fn save_corridor_renamed(&self, c: &civil_engine::corridor::CorridorData, old: &str) -> Result<(), String> {
        self.save_record_replacing("corridor", &c.name, Some(old), c, |d| Some(d.name.clone()))
    }

    /// Gradings (`grading/<name>.json`, RD_PAD).
    pub fn gradings(&self) -> Vec<GradingData> {
        self.records("grading", |g: &GradingData| g.name.clone())
    }

    pub fn grading(&self, name: &str) -> Result<GradingData, String> {
        let mut all = self.gradings();
        let names = all.iter().map(|g| g.name.clone()).collect::<Vec<_>>().join(", ");
        let typed = name.trim();
        let keyed: Vec<&str> = all.iter().map(|g| g.name.as_str()).collect();
        match find_named(&keyed, typed) {
            Some(i) => Ok(all.swap_remove(i)),
            None => Err(match names.is_empty() {
                true => format!("No grading named '{typed}' (the project has none; make one with RD_PAD)"),
                false => format!("No grading named '{typed}' (gradings: {names})"),
            }),
        }
    }

    /// Grading by a stored name ([`find_stored`]'s reading).
    pub fn grading_stored(&self, name: &str) -> Result<GradingData, String> {
        let mut all = self.gradings();
        let names = all.iter().map(|g| g.name.clone()).collect::<Vec<_>>().join(", ");
        let keyed: Vec<&str> = all.iter().map(|g| g.name.as_str()).collect();
        match find_stored(&keyed, name) {
            Some(i) => Ok(all.swap_remove(i)),
            None => Err(match names.is_empty() {
                true => format!("No grading named '{name}' (the project has none; make one with RD_PAD)"),
                false => format!("No grading named '{name}' (gradings: {names})"),
            }),
        }
    }

    pub fn save_grading(&self, g: &GradingData) -> Result<(), String> {
        self.save_record("grading", &g.name, g, |d| Some(d.name.clone()))
    }

    /// Delete a grading and its surface. Both files are kept in
    /// `grading/deleted/`, as there is no confirmation.
    pub fn delete_grading(&self, name: &str) -> Result<(), String> {
        let bin = self.dir.join("grading").join("deleted");
        std::fs::create_dir_all(&bin).map_err(|e| format!("Cannot create {}: {e}", bin.display()))?;
        let stem = file_stem(name);
        for (from, to) in [
            (self.dir.join("grading").join(format!("{stem}.json")), bin.join(format!("{stem}.json"))),
            (self.surface_dir().join(format!("{stem}.json")), bin.join(format!("{stem}.surface.json"))),
        ] {
            if from.exists() {
                civil_engine::history::rename(&from, &to).map_err(|e| format!("Cannot move {}: {e}", from.display()))?;
            }
        }
        Ok(())
    }

    /// Section view layouts (`sectionviews.json`), one per sample line group.
    /// A damaged layout (a zero or negative grid, which would never end the
    /// draw loop) is skipped, as a damaged profile view is.
    pub fn section_views(&self) -> Vec<crate::sview::SectionViews> {
        let views: Vec<crate::sview::SectionViews> =
            civil_engine::damaged::read_or_default(&self.dir.join("sectionviews.json"));
        views.into_iter().filter(|v| v.drawable()).collect()
    }

    pub fn save_section_views(&self, v: &[crate::sview::SectionViews]) -> Result<(), String> {
        write_json(&self.dir.join("sectionviews.json"), &v)
    }

    /// The project's corridor styles (`corridor-styles.json`); the built-in
    /// ones when the file is missing or damaged.
    pub fn corridor_styles(&self) -> civil_engine::corridor_style::CorridorStyles {
        civil_engine::damaged::read_or_default(&self.dir.join(civil_engine::corridor_style::FILE_NAME))
    }

    pub fn save_corridor_styles(&self, styles: &civil_engine::corridor_style::CorridorStyles) -> Result<(), String> {
        write_json(&self.dir.join(civil_engine::corridor_style::FILE_NAME), styles)
    }

    /// Drawn volume tables' inputs (`volumetables.json`), one per corridor
    /// and group. A missing or damaged file is none; a damaged record is
    /// skipped.
    pub fn volume_tables(&self) -> Vec<crate::sview::VolumeTable> {
        let tables: Vec<crate::sview::VolumeTable> = civil_engine::damaged::read_or_default(&self.dir.join("volumetables.json"));
        tables.into_iter().filter(|t| t.drawable()).collect()
    }

    /// Record a drawn volume table, replacing the one of the same corridor
    /// and group.
    pub fn save_volume_table(&self, t: &crate::sview::VolumeTable) -> Result<(), String> {
        let mut all: Vec<crate::sview::VolumeTable> = civil_engine::damaged::read_or_default(&self.dir.join("volumetables.json"));
        all.retain(|o| !o.key().eq_ignore_ascii_case(&t.key()));
        all.push(t.clone());
        write_json(&self.dir.join("volumetables.json"), &all)
    }

    /// The profile spec check records of an alignment
    /// (`profile-issues/<alignment>.json`, one per checked profile). A
    /// missing or damaged file is none; a damaged record is skipped.
    pub fn profile_issues(&self, alignment: &str) -> Vec<crate::pissue::IssueRecord> {
        let all: Vec<crate::pissue::IssueRecord> = civil_engine::damaged::read_or_default(&self.profile_issues_path(alignment));
        all.into_iter().filter(|r| r.drawable() && r.alignment.eq_ignore_ascii_case(alignment)).collect()
    }

    fn profile_issues_path(&self, alignment: &str) -> PathBuf {
        self.dir.join("profile-issues").join(format!("{}.json", file_stem(alignment)))
    }

    /// Record a profile's check, replacing the one of the same profile.
    pub fn save_profile_issues(&self, r: &crate::pissue::IssueRecord) -> Result<(), String> {
        let mut all = self.profile_issues(&r.alignment);
        all.retain(|o| !o.profile.eq_ignore_ascii_case(&r.profile));
        all.push(r.clone());
        write_json(&self.profile_issues_path(&r.alignment), &all)
    }

    /// Drop a profile's check record (none left: the file goes too).
    pub fn remove_profile_issues(&self, alignment: &str, profile: &str) -> Result<(), String> {
        let mut all = self.profile_issues(alignment);
        all.retain(|o| !o.profile.eq_ignore_ascii_case(profile));
        let path = self.profile_issues_path(alignment);
        if all.is_empty() {
            return civil_engine::history::remove_file(&path).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }).map_err(|e| e.to_string());
        }
        write_json(&path, &all)
    }

    /// Surface sections along drawn paths (`polysections.json`), one per
    /// path, by its handle.
    pub fn polyline_sections(&self) -> Vec<crate::polysect::PolylineSection> {
        civil_engine::damaged::read_or_default(&self.dir.join("polysections.json"))
    }

    pub fn save_polyline_sections(&self, v: &[crate::polysect::PolylineSection]) -> Result<(), String> {
        write_json(&self.dir.join("polysections.json"), &v)
    }

    /// Mass haul views' inputs (`masshauls.json`), by name. A missing or
    /// damaged file is none; a damaged record is skipped.
    pub fn mass_hauls(&self) -> Vec<crate::masshaul::MassHaulView> {
        let all: Vec<crate::masshaul::MassHaulView> = civil_engine::damaged::read_or_default(&self.dir.join("masshauls.json"));
        all.into_iter().filter(|v| v.drawable()).collect()
    }

    /// Record a mass haul view, replacing the one of the same name.
    pub fn save_mass_haul(&self, v: &crate::masshaul::MassHaulView) -> Result<(), String> {
        let mut all: Vec<crate::masshaul::MassHaulView> = civil_engine::damaged::read_or_default(&self.dir.join("masshauls.json"));
        all.retain(|o| !o.name.eq_ignore_ascii_case(&v.name));
        all.push(v.clone());
        write_json(&self.dir.join("masshauls.json"), &all)
    }

    /// Forget the mass haul view `name`; false when there was none.
    pub fn delete_mass_haul(&self, name: &str) -> Result<bool, String> {
        let mut all: Vec<crate::masshaul::MassHaulView> = civil_engine::damaged::read_or_default(&self.dir.join("masshauls.json"));
        let n = all.len();
        all.retain(|o| !o.name.eq_ignore_ascii_case(name));
        if all.len() == n {
            return Ok(false);
        }
        write_json(&self.dir.join("masshauls.json"), &all).map(|_| true)
    }

    /// View frame groups (`viewframes.json`), by name. A missing or
    /// damaged file is none; a damaged record is skipped.
    pub fn view_frame_groups(&self) -> Vec<crate::planprod::ViewFrameGroup> {
        let all: Vec<crate::planprod::ViewFrameGroup> = civil_engine::damaged::read_or_default(&self.dir.join("viewframes.json"));
        all.into_iter().filter(|g| g.drawable()).collect()
    }

    /// Record a view frame group, replacing the one of the same name.
    pub fn save_view_frame_group(&self, g: &crate::planprod::ViewFrameGroup) -> Result<(), String> {
        let mut all: Vec<crate::planprod::ViewFrameGroup> = civil_engine::damaged::read_or_default(&self.dir.join("viewframes.json"));
        match all.iter_mut().find(|o| o.name.eq_ignore_ascii_case(&g.name)) {
            Some(o) => *o = g.clone(),
            None => all.push(g.clone()),
        }
        write_json(&self.dir.join("viewframes.json"), &all)
    }

    /// Forget the view frame group `name`; false when there was none.
    pub fn delete_view_frame_group(&self, name: &str) -> Result<bool, String> {
        let mut all: Vec<crate::planprod::ViewFrameGroup> = civil_engine::damaged::read_or_default(&self.dir.join("viewframes.json"));
        let n = all.len();
        all.retain(|o| !o.name.eq_ignore_ascii_case(name));
        if all.len() == n {
            return Ok(false);
        }
        write_json(&self.dir.join("viewframes.json"), &all).map(|_| true)
    }

    /// Where each superelevation view was drawn (`superviews.json`); none
    /// for a view drawn before this was saved.
    pub fn super_views(&self) -> Vec<crate::superview::SuperViewPlace> {
        civil_engine::damaged::read_or_default(&self.dir.join("superviews.json"))
    }

    /// Save where `v.alignment`'s superelevation view is drawn, replacing
    /// its earlier place (one view per alignment, as its tag).
    pub fn save_super_view(&self, v: &crate::superview::SuperViewPlace) -> Result<(), String> {
        let mut all = self.super_views();
        all.retain(|o| !o.alignment.eq_ignore_ascii_case(&v.alignment));
        all.push(v.clone());
        write_json(&self.dir.join("superviews.json"), &all)
    }

    /// The project's coordinate system (`coordsys.json`), if set.
    pub fn coord_system(&self) -> Option<civil_engine::coords::CoordSystem> {
        civil_engine::damaged::read(&self.dir.join("coordsys.json"))
    }

    pub fn save_coord_system(&self, cs: Option<&civil_engine::coords::CoordSystem>) -> Result<(), String> {
        let path = self.dir.join("coordsys.json");
        match cs {
            Some(cs) => write_json(&path, cs),
            None => civil_engine::history::remove_file(&path).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }).map_err(|e| e.to_string()),
        }
    }

    /// The coordinate systems imported files named (`crs_seen.json`),
    /// newest last: what `RD_COORDSYS` offers under "From your files".
    pub fn crs_seen(&self) -> Vec<CrsSeen> {
        civil_engine::damaged::read_or_default(&self.dir.join("crs_seen.json"))
    }

    /// Remember that the file `from` named the system `epsg`. Best
    /// effort: an import never fails over this note.
    pub fn note_crs_seen(&self, epsg: u32, from: &str) {
        let mut all = self.crs_seen();
        all.retain(|s| !(s.epsg == epsg && s.from == from));
        all.push(CrsSeen { epsg, from: from.to_owned() });
        let skip = all.len().saturating_sub(CrsSeen::KEPT);
        let _ = write_json(&self.dir.join("crs_seen.json"), &all[skip..].to_vec());
    }

    /// Profile views (`profileviews.json`). A view whose grid or scale is
    /// not a positive finite number (a hand-edited file; the commands
    /// refuse those values) is skipped: drawing it would loop forever on a
    /// zero or negative grid step. One with no name is skipped too.
    pub fn profile_views(&self) -> Vec<crate::pview::ProfileView> {
        let views: Vec<crate::pview::ProfileView> =
            civil_engine::damaged::read_or_default(&self.dir.join("profileviews.json"));
        views.into_iter().filter(|v| v.drawable()).collect()
    }

    pub fn save_profile_views(&self, v: &[crate::pview::ProfileView]) -> Result<(), String> {
        write_json(&self.dir.join("profileviews.json"), &v)
    }

    fn surface_dir(&self) -> PathBuf {
        self.dir.join("surface")
    }

    /// All stored surfaces, sorted by name.
    pub fn surfaces(&self) -> Vec<civil_engine::surface::SurfaceData> {
        self.core().surfaces()
    }

    /// The TIN of the surface with that name as stored (see
    /// [`find_stored`]), as saved: what a paste edit pastes.
    pub fn surface_tin(&self, name: &str) -> Option<civil_engine::surface::Tin> {
        let mut all = self.surfaces();
        let names: Vec<&str> = all.iter().map(|s| s.name.as_str()).collect();
        find_stored(&names, name).map(|i| all.swap_remove(i).tin)
    }

    /// Surface by name ([`find_named`]'s reading).
    pub fn surface(&self, name: &str) -> Result<civil_engine::surface::SurfaceData, String> {
        let mut all = self.surfaces();
        if name.trim().is_empty() {
            // A click on a ribbon button: the project's only surface.
            return match all.len() {
                0 => Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", self.name)),
                1 => Ok(all.remove(0)),
                _ => Err(format!("Name the surface: {}.", all.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", "))),
            };
        }
        let names = all.iter().map(|s| s.name.clone()).collect::<Vec<_>>().join(", ");
        let keyed: Vec<&str> = all.iter().map(|s| s.name.as_str()).collect();
        match find_named(&keyed, name) {
            Some(i) => Ok(all.swap_remove(i)),
            None => {
                if let Some(note) = self.core().broken_reference_note(civil_engine::datarefs::RefKind::Surface, None, name) {
                    return Err(note);
                }
                let damaged = self.core().damaged_surface_files();
                let damaged = if damaged.is_empty() {
                    String::new()
                } else {
                    format!(
                        ". Unreadable surface {}: {}",
                        civil_engine::format::one_or(damaged.len(), "file", "files"),
                        damaged.iter().map(|(f, why)| format!("surface/{f} ({why})")).collect::<Vec<_>>().join("; ")
                    )
                };
                Err(if names.is_empty() {
                    format!("No surface named '{name}' in project '{}' (it has none yet){damaged}", self.name)
                } else {
                    format!("No surface named '{name}' in project '{}' (surfaces: {names}){damaged}", self.name)
                })
            }
        }
    }

    /// Surface by a stored name ([`find_stored`]'s reading): exact, then
    /// ignoring case; `_` is not read as a space.
    pub fn surface_stored(&self, name: &str) -> Result<civil_engine::surface::SurfaceData, String> {
        let mut all = self.surfaces();
        let names = all.iter().map(|s| s.name.clone()).collect::<Vec<_>>().join(", ");
        let keyed: Vec<&str> = all.iter().map(|s| s.name.as_str()).collect();
        match find_stored(&keyed, name) {
            Some(i) => Ok(all.swap_remove(i)),
            None => Err(self.core().broken_reference_note(civil_engine::datarefs::RefKind::Surface, None, name).unwrap_or_else(|| {
                if names.is_empty() {
                    format!("No surface named '{name}' in project '{}' (it has none yet)", self.name)
                } else {
                    format!("No surface named '{name}' in project '{}' (surfaces: {names})", self.name)
                }
            })),
        }
    }

    fn surface_labels_path(&self, surface: &str) -> PathBuf {
        self.surface_dir().join("labels").join(format!("{}.json", file_stem(surface)))
    }

    /// A surface's labels (`surface/labels/<surface>.json`), or none.
    pub fn surface_labels(&self, surface: &str) -> Vec<civil_engine::surface::SurfaceLabel> {
        civil_engine::damaged::read_or_default(&self.surface_labels_path(surface))
    }

    /// Save a surface's labels; none removes the file.
    pub fn save_surface_labels(&self, surface: &str, labels: &[civil_engine::surface::SurfaceLabel]) -> Result<(), String> {
        let path = self.surface_labels_path(surface);
        if labels.is_empty() {
            let _ = civil_engine::history::remove_file(&path);
            return Ok(());
        }
        write_json(&path, &labels)
    }

    /// Write a surface; returns true if it replaced an existing one.
    pub fn save_surface(&self, s: &civil_engine::surface::SurfaceData) -> Result<bool, String> {
        self.save_surface_replacing(s, None)
    }

    /// [`Self::save_surface`] for a rename: the file may hold `old`.
    pub(crate) fn save_surface_replacing(&self, s: &civil_engine::surface::SurfaceData, replacing: Option<&str>) -> Result<bool, String> {
        let core = self.core();
        core.refuse_referenced(civil_engine::datarefs::RefKind::Surface, None, &s.name)?;
        if let Some(old) = replacing {
            core.refuse_referenced(civil_engine::datarefs::RefKind::Surface, None, old)?;
        }
        let path = self.surface_dir().join(format!("{}.json", file_stem(&s.name)));
        let existed = path.exists();
        refuse_shared_file::<civil_engine::surface::SurfaceData>(&path, &s.name, replacing, |d| Some(d.name.clone()))?;
        // Compact: a pretty TIN is five lines per vertex.
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        }
        let text = civil_engine::finite::json(s, false, &format!("surface '{}' ({})", s.name, path.display()))?;
        civil_engine::project::write_atomic(&path, text)?;
        Ok(existed)
    }

    /// The project's points (`points.json`), or none. (The reader lives in
    /// the engine, which the editor window shares.)
    pub fn points(&self) -> Result<civil_engine::points::PointStore, String> {
        self.core().points()
    }

    /// The survey-figure code set (`figure_codes.txt`) and its bad lines;
    /// the defaults when there is no file. (The reader lives in the engine.)
    pub fn figure_code_set(&self) -> Result<(civil_engine::figures::CodeSet, Vec<String>), String> {
        self.core().figure_code_set()
    }

    /// Write the point store as it is, outside the version history: a
    /// project being made or copied, and the tests' fixtures. A command
    /// that changes points saves with [`Self::commit_points`].
    pub fn save_points(&self, store: &civil_engine::points::PointStore) -> Result<(), String> {
        write_json(&self.dir.join("points.json"), store)
    }

    /// Save the points and point groups (`points.json`) as one save of the
    /// project's version history, so Restore takes the command back (a
    /// rename, a delete, an import). Inside [`Self::point_save`] it is part
    /// of that save.
    pub fn commit_points(&self, store: &civil_engine::points::PointStore) -> Result<(), String> {
        self.point_save(&[self.dir.join("points.json")], || self.save_points(store))
    }

    /// Save the description keys (`desckeys.json`) as one save of the
    /// version history (see [`Self::commit_points`]).
    pub fn commit_desc_keys(&self, keys: &[civil_engine::points::DescKey]) -> Result<(), String> {
        self.point_save(&[self.dir.join("desckeys.json")], || self.save_desc_keys(keys))
    }

    /// Run `write`, which writes `files`, as one save of the version
    /// history: the files as they are now are kept first
    /// ([`civil_engine::history::apply_files`]), under the running
    /// command's plain name ([`crate::commands::point_save_label`]). The
    /// commits `write` makes itself join this save, so a command that
    /// writes the points, the keys and what follows a rename is one line
    /// of the Restore list. The save is marked `drawn`: the command
    /// redraws its points itself.
    pub fn point_save<T>(&self, files: &[std::path::PathBuf], write: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        thread_local! {
            static OPEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        }
        struct Close;
        impl Drop for Close {
            fn drop(&mut self) {
                OPEN.with(|o| o.set(false));
            }
        }
        if OPEN.with(|o| o.replace(true)) {
            return write();
        }
        let _close = Close;
        civil_engine::history::apply_files(&self.core(), files, &crate::commands::point_save_label(), write).map(|r| r.applied)
    }

    /// The description key set (`desckeys.json`), in order; none if missing.
    pub fn desc_keys(&self) -> Vec<civil_engine::points::DescKey> {
        self.core().desc_keys()
    }

    /// Save the key set; none removes the file.
    pub fn save_desc_keys(&self, keys: &[civil_engine::points::DescKey]) -> Result<(), String> {
        let path = self.dir.join("desckeys.json");
        if keys.is_empty() {
            let _ = civil_engine::history::remove_file(&path);
            return Ok(());
        }
        write_json(&path, &keys)
    }

    /// The project's profile design criteria (`criteria.json`), or none.
    pub fn criteria(&self) -> ProfileCriteria {
        civil_engine::damaged::read_or_default(&self.dir.join("criteria.json"))
    }

    pub fn save_criteria(&self, c: &ProfileCriteria) -> Result<(), String> {
        write_json(&self.dir.join("criteria.json"), c)
    }

    /// The project's profile label set (`profilelabels.json`), or the defaults.
    pub fn profile_label_set(&self) -> crate::plabel::ProfileLabelSet {
        civil_engine::damaged::read_or_default(&self.dir.join("profilelabels.json"))
    }

    pub fn save_profile_label_set(&self, set: &crate::plabel::ProfileLabelSet) -> Result<(), String> {
        write_json(&self.dir.join("profilelabels.json"), set)
    }

    /// How drawn text is sized in this project: the paper height × drawing
    /// scale from `project.json`, or the defaults (2 mm at 1:500).
    pub fn text_scale(&self) -> TextScale {
        civil_engine::damaged::read::<ProjectFile>(&self.dir.join("project.json"))
            .map(|f| TextScale { paper_mm: f.paper_text_height, scale: f.drawing_scale })
            .and_then(|t| t.checked().ok())
            .unwrap_or_default()
    }

    /// Save this project's text scale, keeping the rest of `project.json`.
    pub fn set_text_scale(&self, t: TextScale) -> Result<(), String> {
        let t = t.checked()?;
        let path = self.dir.join("project.json");
        let mut f: ProjectFile = serde_json::from_str(&std::fs::read_to_string(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?)
            .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        f.paper_text_height = t.paper_mm;
        f.drawing_scale = t.scale;
        write_json(&path, &f)
    }

    /// The height every drawn text uses unless a command's `TEXT=` sets its
    /// own, in drawing units. This is the one setting the whole plugin's
    /// drawn text follows (plan labels, tables, profile views, sections).
    ///
    /// This is the height before the label scale ([`Project::label_scale`]):
    /// what `TEXT=DEFAULT` stores and the settings show. Drawing code takes
    /// its heights from [`Project::label_set`] / [`Project::label_set_for`],
    /// which apply the scale.
    pub fn text_height(&self) -> f64 {
        self.text_scale().height()
    }

    /// The label scale (`RD_LABELSIZE`): 1.0 unless set; a damaged or
    /// out-of-range value reads as the nearest usable one.
    pub fn label_scale(&self) -> f64 {
        civil_engine::damaged::read::<ProjectFile>(&self.dir.join("project.json"))
            .and_then(|f| LabelScale::clamp(f.label_scale))
            .unwrap_or(1.0)
    }

    /// Save the label scale (clamped to its limits), keeping the rest of
    /// `project.json`. Returns the value saved.
    pub fn set_label_scale(&self, k: f64) -> Result<f64, String> {
        let k = LabelScale::clamp(k).ok_or_else(|| format!("The label size must be a number from {} to {}.", LabelScale::MIN, LabelScale::MAX))?;
        let path = self.dir.join("project.json");
        let mut f: ProjectFile = serde_json::from_str(&std::fs::read_to_string(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?)
            .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        f.label_scale = k;
        write_json(&path, &f)?;
        Ok(k)
    }

    /// The project's alignment label set as saved (`labels.json`), or the
    /// defaults, without the label scale: what the label settings show and
    /// save. A set that doesn't set `TEXT=` itself takes the project's paper
    /// height × scale.
    pub fn label_set_unscaled(&self) -> crate::draw::LabelSet {
        match civil_engine::damaged::read(&self.dir.join("labels.json")) {
            Some(set) => {
                let mut set: crate::draw::LabelSet = set;
                if !set.text_height_set {
                    set.text_height = self.text_height();
                }
                set
            }
            None => crate::draw::LabelSet { text_height: self.text_height(), text_height_set: false, ..Default::default() },
        }
    }

    /// The label set every drawing uses: [`Project::label_set_unscaled`]
    /// with the label scale applied ([`crate::draw::LabelSet::scaled`]), so
    /// one project setting sizes every drawn text.
    pub fn label_set(&self) -> crate::draw::LabelSet {
        self.label_set_unscaled().scaled(self.label_scale())
    }

    pub fn save_label_set(&self, set: &crate::draw::LabelSet) -> Result<(), String> {
        write_json(&self.dir.join("labels.json"), set)
    }

    /// An alignment's own label-set options (`labels/<alignment>.labels.json`),
    /// or none: it follows the project set in every option.
    pub fn label_overrides(&self, alignment: &str) -> crate::draw::LabelOverrides {
        civil_engine::damaged::read_or_default(&self.label_overrides_path(alignment))
    }

    /// Save an alignment's own label-set options; none removes the file, so
    /// the alignment follows the project set again.
    pub fn save_label_overrides(&self, alignment: &str, o: &crate::draw::LabelOverrides) -> Result<(), String> {
        let path = self.label_overrides_path(alignment);
        if o.is_empty() {
            return match civil_engine::history::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(format!("Cannot remove {}: {e}", path.display())),
            };
        }
        write_json(&path, o)
    }

    /// The label set drawing `alignment` uses: the project's, with the
    /// alignment's own options on top.
    pub fn label_set_for(&self, alignment: &str) -> crate::draw::LabelSet {
        self.label_set_for_unscaled(alignment).scaled(self.label_scale())
    }

    /// [`Project::label_set_for`] without the label scale: what
    /// `RD_ALIGNLABELS ALIGN=` shows and builds its overrides on.
    pub fn label_set_for_unscaled(&self, alignment: &str) -> crate::draw::LabelSet {
        self.label_overrides(alignment).apply(&self.label_set_unscaled())
    }

    fn label_overrides_path(&self, alignment: &str) -> PathBuf {
        self.core().label_overrides_path(alignment)
    }

    /// Where the PI table of an alignment is written for editing.
    pub fn pi_table_path(&self, name: &str) -> PathBuf {
        self.core().pi_table_path(name)
    }

    #[cfg(test)]
    fn alignment_path(&self, name: &str) -> PathBuf {
        self.core().alignment_path(name)
    }

    /// Move an alignment, its PI table and its superelevation to
    /// `align/deleted/` (the superelevation as `<name>.super.json`);
    /// returns that folder. The engine owns the move so the editor window's
    /// Delete and `RD_ALIGNDELETE` keep the same files.
    pub fn delete_alignment(&self, name: &str) -> Result<PathBuf, String> {
        self.core().delete_alignment(name)
    }

    fn staoff_path(&self, alignment: &str) -> PathBuf {
        self.core().staoff_path(alignment)
    }

    /// An alignment's station/offset labels, plan points [n, e]
    /// (`labels/<alignment>.staoff.json`).
    pub fn staoff_labels(&self, alignment: &str) -> Vec<[f64; 2]> {
        civil_engine::damaged::read_or_default(&self.staoff_path(alignment))
    }

    /// Save them; none removes the file.
    pub fn save_staoff_labels(&self, alignment: &str, l: &[[f64; 2]]) -> Result<(), String> {
        let path = self.staoff_path(alignment);
        if l.is_empty() {
            let _ = civil_engine::history::remove_file(&path);
            return Ok(());
        }
        write_json(&path, &l)
    }

    fn tables_path(&self, alignment: &str) -> PathBuf {
        self.core().tables_path(alignment)
    }

    /// The geometry tables drawn for an alignment (`tables/<alignment>.json`).
    pub fn alignment_tables(&self, alignment: &str) -> Vec<crate::geotable::TableDef> {
        civil_engine::damaged::read_or_default(&self.tables_path(alignment))
    }

    /// Save them; none removes the file.
    pub fn save_alignment_tables(&self, alignment: &str, t: &[crate::geotable::TableDef]) -> Result<(), String> {
        let path = self.tables_path(alignment);
        if t.is_empty() {
            let _ = civil_engine::history::remove_file(&path);
            return Ok(());
        }
        write_json(&path, &t)
    }

    fn super_path(&self, alignment: &str) -> PathBuf {
        self.core().super_path(alignment)
    }

    /// An alignment's rail cant settings (`rail/<alignment>.json`), if it has any.
    pub fn load_rail(&self, alignment: &str) -> Option<civil_engine::rail_cant::RailSettings> {
        self.core().load_rail(alignment)
    }

    pub fn save_rail(&self, alignment: &str, s: &civil_engine::rail_cant::RailSettings) -> Result<(), String> {
        write_json(&self.core().rail_path(alignment), s)
    }

    /// Remove an alignment's rail cant settings; false if it had none.
    pub fn delete_rail(&self, alignment: &str) -> Result<bool, String> {
        let path = self.core().rail_path(alignment);
        match civil_engine::history::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(format!("Cannot remove {}: {e}", path.display())),
        }
    }

    /// An alignment's superelevation settings (`super/<alignment>.json`),
    /// if it has any. The critical stations are not stored: they are
    /// recalculated from the current alignment, then hand overrides apply.
    pub fn load_super(&self, alignment: &str) -> Option<civil_engine::superelevation::SuperelevationSettings> {
        self.load_super_file(alignment).map(|f| f.settings)
    }

    /// Settings and overrides.
    pub fn load_super_file(&self, alignment: &str) -> Option<civil_engine::superelevation::SuperFile> {
        self.core().load_super_file(alignment)
    }

    /// Save the settings, keeping everything else in the file: hand overrides,
    /// the balance switch and the balance choices ([`SuperFile::with_settings`]).
    /// The design e formula is Method 5, so the saved file records it.
    pub fn save_super(&self, alignment: &str, s: &civil_engine::superelevation::SuperelevationSettings) -> Result<(), String> {
        let old = self.load_super_file(alignment).unwrap_or_default();
        let mut f = old.with_settings(s.clone());
        f.formula = Some(civil_engine::superelevation::SuperFormula::Method5);
        self.save_super_file(alignment, &f)
    }

    pub fn save_super_file(&self, alignment: &str, f: &civil_engine::superelevation::SuperFile) -> Result<(), String> {
        // A file that exists but cannot be read is not "no superelevation":
        // its overrides and balance switch are unknown, so writing over it
        // would lose them. Remove it first (RD_SUPERELEV <alignment> -) to
        // start again.
        if let Err(e) = self.core().read_super_file(alignment) {
            return Err(format!("Not saved: {e}"));
        }
        write_json(&self.super_path(alignment), f)
    }

    /// Where the superelevation table of an alignment is written for editing.
    pub fn super_table_path(&self, alignment: &str) -> PathBuf {
        self.core().super_table_path(alignment)
    }

    /// Remove an alignment's superelevation (its settings and the table
    /// written for `RD_SUPEREDIT`); false if it had none. The table goes
    /// too, or a later `RD_SUPERELEV` would re-apply its stale edits.
    pub fn delete_super(&self, alignment: &str) -> Result<bool, String> {
        let mut had = false;
        for path in [self.super_path(alignment), self.super_table_path(alignment)] {
            match civil_engine::history::remove_file(&path) {
                Ok(()) => had = true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("Cannot remove {}: {e}", path.display())),
            }
        }
        Ok(had)
    }

    /// Rename an alignment in the project, with every file and reference
    /// that belongs to it or names it (see the engine's
    /// `Project::rename_alignment`, which the editor window shares).
    pub fn rename_alignment(&self, data: &AlignmentData, new_name: &str) -> Result<(), String> {
        self.core().rename_alignment(data, new_name)?;
        // The superelevation view's saved place follows (its drawing is
        // retagged by the command). Best effort: without it RD_LABELSIZE
        // only asks for RD_SUPERVIEW again.
        let old = data.name.as_deref().unwrap_or_default();
        let mut places = self.super_views();
        if let Some(v) = places.iter_mut().find(|v| v.alignment.eq_ignore_ascii_case(old)) {
            v.alignment = new_name.to_owned();
            let _ = write_json(&self.dir.join("superviews.json"), &places);
        }
        // The working alignment keeps naming it (B10b): the rename's own
        // line wrote the old name down a moment ago.
        if working_in(&self.dir).is_some_and(|w| w.eq_ignore_ascii_case(old)) {
            set_working_in(&self.dir, new_name);
        }
        Ok(())
    }

    /// Write an alignment; returns true if it replaced an existing file.
    /// Superimposed profiles from it or on it follow its new geometry.
    pub fn save_alignment(&self, a: &AlignmentData) -> Result<bool, String> {
        self.core().save_alignment(a)
    }
}

pub fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\']) {
        return Err(format!("'{name}' is not a valid project name"));
    }
    Ok(())
}

/// Two names can share one file (`A/B` and `A_B` both make `A_B.json`):
/// refuse to write `name` over a record that holds another name. A file with
/// no `name` is not in the way. A file that does not parse as a `T` is kept
/// as `<file>.damaged` with a message (listings skip it, so the user would
/// not know the save replaced it), and then it is not in the way either.
fn refuse_shared_file<T: serde::de::DeserializeOwned>(path: &Path, name: &str, replacing: Option<&str>, name_of: impl Fn(&T) -> Option<String>) -> Result<(), String> {
    let other = civil_engine::damaged::before_overwrite::<T>(path).and_then(|d| name_of(&d));
    match other {
        Some(o) if !o.eq_ignore_ascii_case(name) && !replacing.is_some_and(|r| o.eq_ignore_ascii_case(r)) => {
            Err(format!("Cannot save '{name}': '{o}' already uses the file {}", path.display()))
        }
        _ => Ok(()),
    }
}

/// The working alignment's file in the project folder (workflow pass B10b).
const WORKING_FILE: &str = "working.json";

#[derive(Default, Serialize, Deserialize)]
struct Working {
    #[serde(default)]
    alignment: Option<String>,
}

/// The name written down as the working alignment of the project in `dir`,
/// as it was written (it may be gone since: [`Project::working_alignment`]).
pub(crate) fn working_in(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(WORKING_FILE)).ok()?;
    serde_json::from_str::<Working>(&text).ok()?.alignment.filter(|a| !a.trim().is_empty())
}

/// Write `name` down as the working alignment of the project in `dir`: the
/// alignment the last command or editor Save acted on. Written only when
/// it changes; a folder that cannot be written keeps the old one (it is a
/// convenience, never a reason to stop a command).
pub(crate) fn set_working_in(dir: &Path, name: &str) {
    if name.trim().is_empty() || working_in(dir).as_deref() == Some(name) {
        return;
    }
    let _ = write_json(&dir.join(WORKING_FILE), &Working { alignment: Some(name.to_string()) });
}

impl Project {
    /// The working alignment (B10b): the one the last command or editor
    /// Save acted on, while the project still holds it. With nothing
    /// selected, every dialog's alignment-bound dropdowns open on it.
    pub(crate) fn working_alignment(&self) -> Option<String> {
        let name = working_in(&self.dir)?;
        self.alignment(&name).ok()?.name
    }

    pub(crate) fn set_working_alignment(&self, name: &str) {
        set_working_in(&self.dir, name);
    }
}

fn write_json<T: Serialize>(path: &Path, v: &T) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    }
    let text = civil_engine::finite::json(v, true, &path.display().to_string())?;
    civil_engine::project::write_atomic(path, text)
}

/// A coordinate system an imported file named (see [`Project::crs_seen`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrsSeen {
    pub epsg: u32,
    /// The file's name, as shown to the user.
    pub from: String,
}

impl CrsSeen {
    /// How many notes a project keeps.
    const KEPT: usize = 20;
}

/// Project named in the drawing, if any.
fn drawing_project(host: &dyn HostApi) -> Option<String> {
    let entries = host.read_xrecord(XRECORD_DICT, XRECORD_NAME).ok()?;
    entries.into_iter().find_map(|e| match e.value {
        XRecordValue::String(s) => Some(s),
        _ => None,
    })
}

/// Store the project name in the drawing so reopening it reconnects.
pub fn set_drawing_project(host: &mut dyn HostApi, name: &str) -> Result<(), String> {
    let entries = || vec![XRecordEntry::new(1, XRecordValue::String(name.to_owned()))];
    if host.update_xrecord(XRECORD_DICT, XRECORD_NAME, entries()).is_ok() {
        return Ok(());
    }
    host.create_xrecord(XRECORD_DICT, XRECORD_NAME, entries()).map(|_| ())
}

/// The project a drawing works on: the one its `CIVIL/PROJECT` link names,
/// else the last one chosen with `RD_PROJECT`.
///
/// The drawing's link is authoritative. A link to a project folder that is
/// not there is an error, never a fallback to the settings' project: after a
/// project is moved or renamed, or a drawing is copied to a machine without
/// it, commands must not quietly work on another project.
pub(crate) fn resolve(drawing: Option<&str>, settings: &Settings, saved_at: Option<&Path>) -> Result<Project, String> {
    let root = &settings.projects_root;
    if let Some(name) = drawing {
        // A copied DWG can name anything; a project name is a folder name.
        validate_name(name).map_err(|e| format!("The drawing's project link is broken: {e}."))?;
        return Project::open(root, name).map_err(|_| {
            let mut msg = format!(
                "The drawing is linked to project '{name}', which is not in {}. Restore the folder, or run RD_PROJECT <name> to link the drawing to the project you want.",
                root.display()
            );
            if let Some(hint) = project_around(root, saved_at) {
                msg.push_str(&hint);
            }
            msg
        });
    }
    match &settings.current_project {
        Some(name) => Project::open(root, name),
        None => Err(no_project_message()),
    }
}

/// What a command that needs a project says when none is open (workflow
/// pass A2.1). A command run bare never gets this far: it opens the Project
/// dialog instead (`commands::project_door`). The button's place is read
/// from the ribbon, never typed out.
pub(crate) fn no_project_message() -> String {
    let door = civil_ribbon::place_of("RD_PROJECT").map_or_else(|| "RD_PROJECT".to_string(), |p| p.full_path());
    format!("No project open. Open one with {door}.")
}

/// No project is open: the drawing names none and none was chosen before.
/// A drawing linked to a project that is missing is not this case: it has a
/// project, and [`resolve`] says what is wrong with the link.
pub(crate) fn none_open(host: &dyn HostApi) -> bool {
    drawing_project(host).is_none() && Settings::load().current_project.is_none()
}

/// The project folder a saved drawing sits in, when it is directly under
/// `root`: an error hint for a link to a renamed or missing project (the
/// drawing often moves with its folder). `None` for a drawing outside the
/// root or not saved yet: its folder is not a project the commands could
/// open by name.
fn project_around(root: &Path, saved_at: Option<&Path>) -> Option<String> {
    let mut dir = saved_at?.parent()?;
    loop {
        if dir.join("project.json").is_file() {
            let name = dir.file_name()?.to_string_lossy();
            return (dir.parent() == Some(root)).then(|| {
                format!(" The drawing is saved inside project '{name}'; run RD_PROJECT {name} to link it to that folder.")
            });
        }
        if dir == root {
            return None;
        }
        dir = dir.parent()?;
    }
}

/// The project commands work on (see [`resolve`]).
pub fn current(host: &dyn HostApi) -> Result<Project, String> {
    let drawing = drawing_project(host);
    let settings = Settings::load();
    // The saved path only feeds the hint on a broken link: ask the host for it
    // only when the first attempt fails.
    resolve(drawing.as_deref(), &settings, None).or_else(|first| {
        if drawing.is_none() {
            return Err(first);
        }
        let saved = host.document_path(host.tab_id());
        resolve(drawing.as_deref(), &settings, saved.as_deref())
    })
}

/// [`current`] through the plugin request sender: the notification path has
/// no [`HostApi`], and the worker thread reads a tab's drawing and project
/// link this way. Same rule as [`resolve`]: the drawing's link is
/// authoritative, and a broken link names no project.
pub(crate) fn current_via_sender(sender: &dyn PluginRequestSender) -> Option<Project> {
    let settings = Settings::load();
    let named = match sender.request(PluginRequest::ReadXRecord {
        dictionary_path: XRECORD_DICT.iter().map(|s| (*s).to_owned()).collect(),
        name: XRECORD_NAME.to_owned(),
    }) {
        Ok(PluginResponse::XRecordEntries(Ok(entries))) => {
            entries.into_iter().find_map(|e| match e.value {
                XRecordValue::String(s) => Some(s),
                _ => None,
            })
        }
        _ => None,
    };
    resolve(named.as_deref(), &settings, None).ok()
}


/// Project-wide profile design criteria (`criteria.json`). AASHTO's
/// maximum grade depends on terrain and road class, so it is set here.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProfileCriteria {
    /// Steepest tangent grade allowed (%); `None` is not checked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_grade: Option<f64>,
    /// What a new rail cant starts from (`RD_RAILCANT`); `None`: the built-in
    /// defaults.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rail: Option<civil_engine::rail_cant::RailCriteria>,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::corridor::{CorridorData, ElevationTarget, Target};
    use civil_engine::profile::{ProfileData, Pvi, Source};
    use civil_engine::section::SampleLines;
    use civil_engine::Point;

    /// Tests that point `$XDG_CONFIG_HOME` at a temp folder hold this lock
    /// while they do, so the user's settings and each other's never race.
    pub(crate) static CONFIG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// A fresh project in its own folder, removed when the test's thread ends
    /// even if the test panics. The folder takes a per-call number as well as
    /// the tag and pid, so two tests that happen to use the same tag (they
    /// run in parallel) never share or wipe a folder.
    pub(crate) fn temp_project(tag: &str) -> Project {
        let root = civil_engine::test_support::TempDir::new(&format!("ocs-test-{tag}"));
        Project::create(root.path(), "P").unwrap()
    }

    /// Every temp file left in `dir`, whatever its writer called it.
    fn temp_files(dir: &std::path::Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect()
    }

    #[test]
    fn a_failed_write_keeps_the_old_file_and_leaves_no_temp() {
        let p = temp_project("atomic");
        let f = p.dir.join("coordsys.json");
        civil_engine::project::write_atomic(&f, "old").unwrap();
        civil_engine::project::write_atomic(&f, "new").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "new");
        assert!(temp_files(&p.dir).is_empty(), "{:?}", temp_files(&p.dir));
        // A folder where the file goes: the rename fails, nothing is left.
        let d = p.dir.join("dir.json");
        std::fs::create_dir(&d).unwrap();
        assert!(civil_engine::project::write_atomic(&d, "x").is_err());
        assert!(d.is_dir());
        assert!(temp_files(&p.dir).is_empty(), "{:?}", temp_files(&p.dir));
    }

    #[cfg(unix)]
    #[test]
    fn a_rewrite_keeps_permissions_and_a_stale_temp_is_ignored() {
        use std::os::unix::fs::PermissionsExt;
        let p = temp_project("atomic-perm");
        let f = p.dir.join("keep.json");
        civil_engine::project::write_atomic(&f, "old").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o640)).unwrap();
        // A crash left a stale temp beside it (an older build's fixed-name
        // temp, or another process's abandoned one). It is not ours: it is
        // ignored and left alone, and the write is still whole.
        let stale = p.dir.join("keep.json.tmp");
        std::fs::write(&stale, "half").unwrap();
        civil_engine::project::write_atomic(&f, "new").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "new");
        assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o640);
        assert_eq!(std::fs::read_to_string(&stale).unwrap(), "half");
    }

    /// Two writers to one path (the plugin and the editor window, a worker and
    /// a command) get their own temp names, so no write can land half of each
    /// and no reader or failed rename sees the other's temp. The old fixed
    /// `<file>.tmp` let one truncate the other mid-write.
    #[test]
    fn concurrent_writers_leave_one_whole_content_and_no_temp() {
        let p = temp_project("atomic-race");
        let f = p.dir.join("race.json");
        civil_engine::project::write_atomic(&f, "start").unwrap();
        // A payload size that spans many write calls, so an interleaved
        // writer would be caught part way.
        let payload = |byte: u8| vec![byte; 256 * 1024];
        let contents: Vec<Vec<u8>> = (b'A'..=b'D').map(payload).collect();
        std::thread::scope(|scope| {
            for content in &contents {
                let f = f.clone();
                scope.spawn(move || {
                    for _ in 0..12 {
                        civil_engine::project::write_atomic(&f, content).unwrap();
                    }
                });
            }
        });
        let got = std::fs::read(&f).unwrap();
        assert!(contents.contains(&got), "final file is not one writer's whole content ({} bytes)", got.len());
        assert!(temp_files(&p.dir).is_empty(), "{:?}", temp_files(&p.dir));
    }

    /// A composer copy of one lane saved into the project, for tests that
    /// need an assembly a corridor can build: the right-side subassembly
    /// "Lane" places its edge point 3.5 m out at -2 % (code `ETW`, the
    /// generic "Edge" slot) and links it to the origin with `TOP`. The
    /// point's placed name comes from the project's codes: `ETW_R`.
    pub(crate) fn save_composer_copy(p: &Project, name: &str) {
        use civil_engine::subassembly::*;
        let edge = PointTemplate { rme: Vec::new(),
            name: "E".into(),
            codes: vec!["ETW".into()],
            line_by_name: false,
            from: None,
            rule: RuleTemplate::WidthSlope { width: ParamValue::Number(3.5), slope: ParamValue::Number(-2.0) },
            reverse: false,
            superelevation: false,
            shoulder: false,
            target: Some("Edge".into()),
            elevation_target: None,
            mark: Mark::Always,
            auxiliary: false,
        };
        let sub = Subassembly {
            version: VERSION,
            name: "Lane".into(),
            side: civil_engine::corridor::Side::Right,
            parameters: Vec::new(),
            targets: vec![TargetDef { name: "Edge".into(), kind: TargetKind::Offset }],
            geometry: Vec::new(),
            points: vec![edge],
            links: vec![LinkTemplate { rme: Vec::new(), from: "Origin".into(), to: "E".into(), codes: vec!["Top".into()], mark: Mark::Always, auxiliary: false }],
            shapes: Vec::new(),
            logic: None,
        };
        let file = AssemblyFile {
            version: ASSEMBLY_VERSION,
            name: name.into(),
            pieces: vec![Piece { subassembly: "Lane".into(), side: None, attach: None, values: Vec::new(), mirror: false }],
        };
        let dir = p.dir.join("composer");
        sub.save(&dir.join("subassemblies").join("Lane.json")).unwrap();
        file.save(&dir.join("assemblies").join(format!("{name}.json"))).unwrap();
    }

    /// A composer copy named `name` of a two-sided road section: 3.5 m
    /// lanes at -2 % and 1.5 m shoulders at -4 %, with one left-side
    /// subassembly "Road Lane" and its mirrored copy on the right, its
    /// points named from the project's codes (`ETW_L`, `EPS_R`, ...). Links
    /// are `TOP`; a `depth` > 0 adds the pavement bottom under the lane with
    /// the `DATUM` link and the `Pavement` shape quantities use: the section
    /// `Assembly::basic_with_depth` builds. The left side is the piece so
    /// its feature lines come first, as an old assembly's do.
    pub(crate) fn save_road_copy(p: &Project, name: &str, depth: f64) {
        use civil_engine::subassembly::*;
        let pt = |name: &str, code: &str, from: Option<&str>, rule: RuleTemplate| PointTemplate { rme: Vec::new(),
            name: name.into(),
            codes: vec![code.into()],
            line_by_name: false,
            from: from.map(str::to_owned),
            rule,
            reverse: false,
            superelevation: false,
            shoulder: false,
            target: None,
            elevation_target: None,
            mark: Mark::Always,
            auxiliary: false,
        };
        let link = |from: &str, to: &str, code: &str| LinkTemplate { rme: Vec::new(), from: from.into(), to: to.into(), codes: vec![code.into()], mark: Mark::Always, auxiliary: false };
        let mut points = vec![
            PointTemplate { superelevation: true, ..pt("E", "ETW", None, RuleTemplate::WidthSlope { width: ParamValue::Number(3.5), slope: ParamValue::Number(-2.0) }) },
            PointTemplate { shoulder: true, ..pt("S", "EPS", Some("E"), RuleTemplate::WidthSlope { width: ParamValue::Number(1.5), slope: ParamValue::Number(-4.0) }) },
        ];
        let mut links = vec![link("Origin", "E", "Top"), link("E", "S", "Top")];
        let mut shapes = Vec::new();
        if depth > 0.0 {
            let down = || RuleTemplate::Depth { depth: ParamValue::Number(depth) };
            points.push(pt("EB", "ETWB", Some("E"), down()));
            points.push(pt("PB", "PB", None, down()));
            links.extend([link("E", "EB", "Top"), link("EB", "PB", "DATUM"), link("Origin", "PB", "Top")]);
            shapes.push(ShapeTemplate { rme: Vec::new(), name: "Pave".into(), code: Some("Pavement".into()), points: vec!["Origin".into(), "E".into(), "EB".into(), "PB".into()], look: None });
        }
        let sub = Subassembly {
            version: VERSION,
            name: "Road Lane".into(),
            side: civil_engine::corridor::Side::Left,
            parameters: Vec::new(),
            targets: Vec::new(),
            geometry: Vec::new(),
            points,
            links,
            shapes,
            logic: None,
        };
        let file = AssemblyFile {
            version: ASSEMBLY_VERSION,
            name: name.into(),
            pieces: vec![Piece { subassembly: "Road Lane".into(), side: None, attach: None, values: Vec::new(), mirror: true }],
        };
        let dir = p.dir.join("composer");
        sub.save(&dir.join("subassemblies").join("Road Lane.json")).unwrap();
        file.save(&dir.join("assemblies").join(format!("{name}.json"))).unwrap();
    }

    fn line(name: &str) -> AlignmentData {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)];
        AlignmentData { name: Some(name.into()), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }
    }

    /// An alignment with a profile (and its PVI table), a sample line group,
    /// a PI table, superelevation, an offset that follows it, views, and a
    /// corridor on it that also targets it; plus a corridor on another one.
    pub(crate) fn populate(p: &Project, a: &str) {
        p.save_alignment(&line(a)).unwrap();
        p.save_alignment(&AlignmentData { offset_of: Some(civil_engine::alignment::OffsetOf { parent: a.into(), offset: 5.0, ..Default::default() }), ..line("Off") }).unwrap();
        p.save_alignment(&line("Other")).unwrap();
        std::fs::write(p.pi_table_path(a), "pi table").unwrap();
        p.save_super(a, &Default::default()).unwrap();
        p.save_alignment_tables(a, &[crate::geotable::TableDef { kind: crate::geotable::TableKind::Curve, corner: [1.0, 2.0] }]).unwrap();
        p.save_staoff_labels(a, &[[1.0, 2.0], [3.0, 4.0]]).unwrap();
        p.save_label_overrides(a, &crate::draw::LabelOverrides { major_station: Some(25.0), ..Default::default() }).unwrap();
        let prof = ProfileData { name: "FG".into(), alignment: a.into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 1.0), Pvi::new(100.0, 1.0)], gaps: vec![], offset_of: None, superimposed_of: None };
        p.save_profile(&prof).unwrap();
        std::fs::write(p.profile_dir(a).join("FG.pvi.csv"), "pvi table").unwrap();
        p.save_sample_group(&SampleLines::new("SL", a)).unwrap();
        p.save_profile_views(&[crate::pview::ProfileView::new("PV", a, [0.0, 0.0]), crate::pview::ProfileView::new("PV2", "Other", [0.0, 0.0])]).unwrap();
        p.save_section_views(&[crate::sview::SectionViews::new(a, "SL", [0.0, 0.0])]).unwrap();
        let c = |name: &str, on: &str| CorridorData {
            name: name.into(),
            alignment: on.into(),
            profile: "FG".into(),
            assembly: "Road".into(),
            surface: None,
            start: None,
            end: None,
            frequency: 10.0,
            targets: vec![Target { point: "ETW_R".into(), alignment: a.into() }],
            elevation_targets: vec![ElevationTarget { point: "ETW_R".into(), alignment: a.into(), profile: "FG".into() }],
            regions: vec![],
            slots: Default::default(),
            curve_frequency: None,
        };
        p.save_corridor(&c("C1", a)).unwrap();
        p.save_corridor(&c("C2", "Other")).unwrap();
    }

    /// An alignment's label set: its own options on top of the project's,
    /// unset ones following the project set. An old project has no file and
    /// follows the project set; an empty save removes it again.
    #[test]
    fn alignment_label_set_overrides_the_project_set() {
        let p = temp_project("labelset");
        p.save_alignment(&line("A")).unwrap();
        p.save_alignment(&line("B")).unwrap();
        assert_eq!(p.label_set_for("A"), p.label_set(), "an old project has no alignment set");
        p.save_label_set(&crate::draw::LabelSet { major_station: 100.0, text_height: 3.0, text_height_set: true, ..Default::default() }).unwrap();
        p.save_label_overrides("A", &crate::draw::LabelOverrides { major_station: Some(25.0), stations: Some(false), ..Default::default() }).unwrap();
        let a = p.label_set_for("A");
        assert_eq!((a.major_station, a.text_height, a.stations), (25.0, 3.0, false));
        assert_eq!(p.label_set_for("B"), p.label_set());
        // The unset option follows the project set when it changes.
        p.save_label_set(&crate::draw::LabelSet { major_station: 100.0, text_height: 4.0, text_height_set: true, ..Default::default() }).unwrap();
        assert_eq!(p.label_set_for("A").text_height, 4.0);
        assert_eq!(p.label_set_for("A").major_station, 25.0);
        // Back to the project set: no file, every option from the project.
        let path = p.label_overrides_path("A");
        assert!(path.exists());
        p.save_label_overrides("A", &crate::draw::LabelOverrides::default()).unwrap();
        assert!(!path.exists());
        assert_eq!(p.label_set_for("A"), p.label_set());
        let _ = std::fs::remove_dir_all(p.dir.parent().unwrap());
    }

    /// One text scale per project: paper height × drawing scale. The default
    /// is 2 mm at 1:500 = 1.0 m; a set that doesn't name TEXT= follows it,
    /// and one that does keeps its own height.
    #[test]
    fn project_text_scale_sizes_labels_unless_text_is_set() {
        let p = temp_project("textscale");
        let t = p.text_scale();
        assert_eq!((t.paper_mm, t.scale, t.height()), (2.0, 500.0, 1.0));
        assert_eq!(p.label_set().text_height, 1.0, "the default label height is the project's");
        // A saved set without TEXT= still follows the project scale.
        p.save_label_set(&crate::draw::LabelSet { major_station: 50.0, ..Default::default() }).unwrap();
        assert_eq!(p.label_set().text_height, 1.0);
        p.set_text_scale(TextScale { paper_mm: 2.5, scale: 1000.0 }).unwrap();
        assert_eq!(p.label_set().text_height, 2.5, "the label follows a later change");
        // TEXT= wins over the scale, now and after it changes.
        p.save_label_set(&crate::draw::LabelSet { text_height: 3.0, text_height_set: true, ..Default::default() }).unwrap();
        assert_eq!(p.label_set().text_height, 3.0);
        p.set_text_scale(TextScale { paper_mm: 1.5, scale: 200.0 }).unwrap();
        assert_eq!(p.label_set().text_height, 3.0, "TEXT= still wins");
        assert!((p.text_height() - 0.3).abs() < 1e-12, "1.5 mm at 1:200: {}", p.text_height());
        // Bad sizes are refused and change nothing.
        assert!(p.set_text_scale(TextScale { paper_mm: 0.0, scale: 500.0 }).is_err());
        assert!(p.set_text_scale(TextScale { paper_mm: 2.0, scale: -1.0 }).is_err());
        assert_eq!(p.text_scale(), TextScale { paper_mm: 1.5, scale: 200.0 });
        let _ = std::fs::remove_dir_all(p.dir.parent().unwrap());
    }

    /// Deleting an alignment keeps its own label set with its other files.
    #[test]
    fn deleting_an_alignment_keeps_its_label_set() {        let p = temp_project("labeldel");
        p.save_alignment(&line("A")).unwrap();
        p.save_label_overrides("A", &crate::draw::LabelOverrides { text_height: Some(5.0), ..Default::default() }).unwrap();
        let bin = p.delete_alignment("A").unwrap();
        assert!(bin.join("A.labels.json").exists(), "{}", bin.display());
        assert!(!p.label_overrides_path("A").exists());
        let _ = std::fs::remove_dir_all(p.dir.parent().unwrap());
    }

    #[test]
    fn alignment_reads_underscores() {
        let p = temp_project("typed");
        for n in ["Main Road", "Main Road_offset_5", "Side_Road", "Old Ground", "Old_Ground"] {
            p.save_alignment(&line(n)).unwrap();
        }
        let got = |t: &str| p.alignment(t).ok().and_then(|d| d.name);
        assert_eq!(got("Main_Road").as_deref(), Some("Main Road"));
        assert_eq!(got("main road").as_deref(), Some("Main Road"));
        // mixed: what the dialogs dispatch, and the literal name
        assert_eq!(got("Main_Road_offset_5").as_deref(), Some("Main Road_offset_5"));
        assert_eq!(got("Main Road_offset_5").as_deref(), Some("Main Road_offset_5"));
        assert_eq!(got("Side_Road").as_deref(), Some("Side_Road"));
        // Both spellings stored: the literal one wins.
        assert_eq!(got("Old_Ground").as_deref(), Some("Old_Ground"));
        assert_eq!(got("Old Ground").as_deref(), Some("Old Ground"));
        // A stored reference ignores only case, not `_`.
        let stored = |t: &str| p.alignment_stored(t).ok().and_then(|d| d.name);
        assert_eq!(stored("OLD GROUND").as_deref(), Some("Old Ground"));
        assert_eq!(stored("old_ground").as_deref(), Some("Old_Ground"));
        assert!(got("Main_Road_offset_6").is_none());
        let _ = std::fs::remove_dir_all(p.dir.parent().unwrap());
    }

    /// Every project has the built-in All Points group: a new one, and an
    /// old points file written before it existed.
    #[test]
    fn points_load_has_all_points_group() {
        use civil_engine::points::ALL_POINTS_GROUP;
        let p = temp_project("allpointsnew");
        let s = p.points().unwrap();
        assert!(s.groups.iter().any(|g| g.is_all_points()));
        let _ = std::fs::remove_dir_all(p.dir.parent().unwrap());

        let p = temp_project("allpointsold");
        let old = r#"{"points":[{"number":1,"northing":0.0,"easting":0.0},{"number":2,"northing":1.0,"easting":1.0}],"groups":[{"name":"G","points":[1]}]}"#;
        std::fs::write(p.dir.join("points.json"), old).unwrap();
        let s = p.points().unwrap();
        assert_eq!(s.members(ALL_POINTS_GROUP).unwrap(), [1, 2]);
        assert!(s.groups.last().unwrap().is_all_points());
        // A file written before locks and the next number existed loads
        // with no locked points and no next-number setting.
        assert!(s.locked.is_empty() && s.next_number.is_none());
        // Reading alone doesn't rewrite the file; a save would.
        assert_eq!(std::fs::read_to_string(p.dir.join("points.json")).unwrap(), old);
        let _ = std::fs::remove_dir_all(p.dir.parent().unwrap());
    }

    #[test]
    fn stored_references_do_not_read_underscores_as_spaces() {
        use civil_engine::surface::{Definition, SurfaceData};
        let p = temp_project("storedrefs");
        let surf = |name: &str| SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin: Default::default() };
        p.save_surface(&surf("Old Ground")).unwrap();
        p.save_surface(&surf("Old_Ground")).unwrap();
        assert_eq!(p.surface_stored("OLD GROUND").unwrap().name, "Old Ground");
        assert_eq!(p.surface_stored("old_ground").unwrap().name, "Old_Ground");
        // With 'Old Ground' gone, a typed lookup reads `_` as a space; a
        // stored reference must not, or it would silently use the other.
        std::fs::remove_file(p.dir.join("surface").join("Old Ground.json")).unwrap();
        assert_eq!(p.surface("Old Ground").unwrap().name, "Old_Ground");
        let e = p.surface_stored("Old Ground").unwrap_err();
        assert!(e.contains("Old Ground"), "{e}");
        assert_eq!(p.surface_tin("Old Ground"), None);
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    fn check_renamed(p: &Project, old: &str, new: &str) {
        let mut names: Vec<String> = p.alignments().into_iter().filter_map(|a| a.name).collect();
        names.sort();
        let mut want = vec!["Off".to_owned(), "Other".to_owned(), new.to_owned()];
        want.sort();
        assert_eq!(names, want);
        assert!(p.alignment(new).is_ok());
        assert_eq!(std::fs::read_to_string(p.pi_table_path(new)).unwrap(), "pi table");
        assert!(p.load_super(new).is_some());
        assert_eq!(p.alignment_tables(new).len(), 1);
        assert_eq!(p.staoff_labels(new), [[1.0, 2.0], [3.0, 4.0]]);
        assert_eq!(p.label_overrides(new), crate::draw::LabelOverrides { major_station: Some(25.0), ..Default::default() });
        let profs = p.profiles(new);
        assert_eq!(profs.len(), 1);
        assert_eq!(profs[0].alignment, new);
        assert_eq!(std::fs::read_to_string(p.profile_dir(new).join("FG.pvi.csv")).unwrap(), "pvi table");
        let groups = p.sample_groups(new);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].alignment, new);
        assert_eq!(p.alignment("Off").unwrap().offset_of.unwrap().parent, new);
        assert_eq!(p.profile_views().iter().map(|v| v.alignment.as_str()).collect::<Vec<_>>(), [new, "Other"]);
        assert_eq!(p.section_views()[0].alignment, new);
        let cs = p.corridors();
        assert_eq!((cs[0].alignment.as_str(), cs[1].alignment.as_str()), (new, "Other"));
        for c in &cs {
            assert_eq!(c.targets[0].alignment, new);
            assert_eq!(c.elevation_targets[0].alignment, new);
        }
        if file_stem(old) != file_stem(new) {
            for gone in [p.alignment_path(old), p.pi_table_path(old), p.super_path(old), p.profile_dir(old), p.core().sample_dir(old), p.tables_path(old), p.staoff_path(old), p.label_overrides_path(old)] {
                assert!(!gone.exists(), "{} is still there", gone.display());
            }
        }
        // No project file still names the old alignment. The version
        // history keeps old names by design, so the scan leaves it out.
        let mut stack = vec![p.dir.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let path = e.path();
                if path.is_dir() {
                    if e.file_name() != "history" {
                        stack.push(path);
                    }
                } else if path.extension().is_some_and(|x| x == "json") {
                    let t = std::fs::read_to_string(&path).unwrap();
                    assert!(!t.contains(&format!("\"{old}\"")), "{} still names '{old}': {t}", path.display());
                }
            }
        }
    }

    #[test]
    fn superimposed_profiles_follow_source_and_alignments() {
        use civil_engine::profile::{ProfileData, Pvi, SuperimposeLink};
        let p = temp_project("superimpose");
        let along = |name: &str, e: f64, n0: f64| {
            let pis = [Pi::new(Point::new(n0, e), None), Pi::new(Point::new(n0 + 100.0, e), None)];
            AlignmentData { name: Some(name.into()), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }
        };
        p.save_alignment(&line("A")).unwrap();
        // B runs 10 m east of A, starting 20 m before it: B's t is A's t − 20.
        p.save_alignment(&along("B", 10.0, -20.0)).unwrap();
        let fg = |z1: f64| ProfileData { name: "FG".into(), alignment: "A".into(), pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, z1)], ..Default::default() };
        p.save_profile(&fg(110.0)).unwrap();
        let stub = ProfileData { name: "FG (A)".into(), alignment: "B".into(), superimposed_of: Some(SuperimposeLink { profile: "FG".into(), alignment: "A".into() }), ..Default::default() };
        p.save_profile(&p.superimposed(&stub).unwrap()).unwrap();
        let sb = || p.profiles("B").into_iter().find(|q| q.name == "FG (A)").unwrap();
        let ends = || {
            let s = sb();
            let (f, l) = (s.pvis[0], s.pvis[s.pvis.len() - 1]);
            (f.station, f.elevation, l.station, l.elevation)
        };
        let near = |got: (f64, f64, f64, f64), want: (f64, f64, f64, f64)| {
            let ok = [(got.0, want.0), (got.1, want.1), (got.2, want.2), (got.3, want.3)].iter().all(|(a, b)| (a - b).abs() < 2e-3);
            assert!(ok, "{got:?} vs {want:?}");
        };
        near(ends(), (20.0, 100.0, 100.0, 108.0));
        // The source profile changes: it follows.
        p.save_profile(&fg(90.0)).unwrap();
        near(ends(), (20.0, 100.0, 100.0, 92.0));
        // The target moves alongside A: now all of it.
        p.save_alignment(&along("B", 10.0, 0.0)).unwrap();
        near(ends(), (0.0, 100.0, 100.0, 90.0));
        // The source alignment moves 30 m north: B's t is A's t + 30.
        p.save_alignment(&along("A", 0.0, 30.0)).unwrap();
        near(ends(), (30.0, 100.0, 100.0, 93.0));
        // Renamed, the link follows the name and still rebuilds.
        p.rename_alignment(&p.alignment("A").unwrap(), "Main").unwrap();
        assert_eq!(sb().superimposed_of.unwrap().alignment, "Main");
        p.save_profile(&ProfileData { alignment: "Main".into(), ..fg(110.0) }).unwrap();
        near(ends(), (30.0, 100.0, 100.0, 107.0));
        // An unrelated save leaves it alone; a profile the link can't find keeps the last one.
        p.save_profile(&ProfileData { name: "Other".into(), ..ProfileData { alignment: "Main".into(), ..fg(50.0) } }).unwrap();
        near(ends(), (30.0, 100.0, 100.0, 107.0));
    }

    #[test]
    fn offset_profiles_follow_their_parent() {
        use civil_engine::profile::{ProfileData, ProfileLink, Pvi};
        let p = temp_project("profoffset");
        let prof = |name: &str, z: f64, link: Option<(&str, f64)>| ProfileData {
            name: name.into(),
            alignment: "A".into(),
            pvis: vec![Pvi::new(0.0, z), Pvi::new(100.0, z + 1.0)],
            offset_of: link.map(|(parent, dz)| ProfileLink { parent: parent.into(), dz }),
            ..Default::default()
        };
        p.save_profile(&prof("FG", 100.0, None)).unwrap();
        p.save_profile(&prof("Edge", 99.928, Some(("FG", -0.072)))).unwrap();
        // An offset of the offset, and an unrelated profile.
        p.save_profile(&prof("Ditch", 99.428, Some(("edge", -0.5)))).unwrap();
        p.save_profile(&prof("Other", 50.0, None)).unwrap();
        // Edit the parent: both offsets follow, the other doesn't move.
        let mut fg = prof("FG", 100.0, None);
        fg.pvis = vec![Pvi::new(0.0, 101.0), Pvi::new(50.0, 103.0), Pvi::new(100.0, 102.0)];
        p.save_profile(&fg).unwrap();
        let z = |n: &str| p.profiles("A").into_iter().find(|q| q.name == n).unwrap().pvis.iter().map(|q| q.elevation).collect::<Vec<_>>();
        let close = |a: Vec<f64>, b: &[f64]| assert!(a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9), "{a:?} vs {b:?}");
        close(z("Edge"), &[100.928, 102.928, 101.928]);
        close(z("Ditch"), &[100.428, 102.428, 101.428]);
        close(z("Other"), &[50.0, 51.0]);
        // A loop of links doesn't hang.
        p.save_profile(&prof("Loop1", 0.0, Some(("Loop2", 1.0)))).unwrap();
        p.save_profile(&prof("Loop2", 0.0, Some(("Loop1", 1.0)))).unwrap();
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn profile_saved_in_another_case_replaces_the_stored_one() {
        use civil_engine::profile::{ProfileData, ProfileLink, Pvi, SuperimposeLink};
        let p = temp_project("profcase");
        p.save_alignment(&line("A")).unwrap();
        p.save_alignment(&AlignmentData { name: Some("B".into()), ..line("A") }).unwrap();
        let prof = |name: &str, z: f64| ProfileData { name: name.into(), alignment: "A".into(), pvis: vec![Pvi::new(0.0, z), Pvi::new(100.0, z)], ..Default::default() };
        assert!(!p.save_profile(&prof("Kerb", 100.0)).unwrap());
        p.save_profile(&ProfileData { offset_of: Some(ProfileLink { parent: "Kerb".into(), dz: -0.5 }), ..prof("Edge", 0.0) }).unwrap();
        let stub = ProfileData { name: "Kerb (A)".into(), alignment: "B".into(), superimposed_of: Some(SuperimposeLink { profile: "Kerb".into(), alignment: "A".into() }), ..Default::default() };
        p.save_profile(&p.superimposed(&stub).unwrap()).unwrap();
        assert_eq!(p.profile_name("A", "KERB"), "Kerb");
        assert_eq!(p.profile_name("A", "New"), "New");
        // Saved as `KERB`: replaced, one file, the stored spelling kept.
        assert!(p.save_profile(&prof("KERB", 110.0)).unwrap());
        let files: Vec<_> = std::fs::read_dir(p.profile_dir("A")).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).filter(|n| n.to_lowercase().starts_with("kerb")).collect();
        assert_eq!(files, ["Kerb.json"]);
        // `_` is not read as a space for a stored name: Kerb_Line is its own.
        p.save_profile(&prof("Kerb Line", 100.0)).unwrap();
        assert_eq!(p.profile_name("A", "Kerb_Line"), "Kerb_Line");
        assert_eq!(p.profile_name("A", "kerb line"), "Kerb Line");
        let a = p.profiles("A");
        let get = |n: &str| a.iter().find(|q| q.name == n).unwrap();
        assert_eq!(get("Kerb").pvis[0].elevation, 110.0);
        // What follows it follows the new elevations.
        assert_eq!(get("Edge").pvis[0].elevation, 109.5);
        assert!((p.profiles("B")[0].pvis[0].elevation - 110.0).abs() < 1e-6);
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn rename_carries_everything() {
        let p = temp_project("rename");
        populate(&p, "Main Road");
        p.rename_alignment(&p.alignment("Main Road").unwrap(), "Highway 1").unwrap();
        check_renamed(&p, "Main Road", "Highway 1");
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn rename_changing_only_case() {
        let p = temp_project("case");
        populate(&p, "road");
        p.rename_alignment(&p.alignment("road").unwrap(), "Road").unwrap();
        check_renamed(&p, "road", "Road");
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn rename_to_the_same_name_keeps_everything() {
        let p = temp_project("same");
        populate(&p, "Road");
        p.rename_alignment(&p.alignment("Road").unwrap(), "Road").unwrap();
        assert_eq!(p.profiles("Road").len(), 1);
        assert_eq!(p.sample_groups("Road").len(), 1);
        assert!(p.load_super("Road").is_some());
        assert_eq!(std::fs::read_to_string(p.pi_table_path("Road")).unwrap(), "pi table");
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn rename_refuses_an_occupied_destination() {
        let p = temp_project("occupied");
        populate(&p, "Road");
        // Left over from somewhere: profiles under the new name.
        std::fs::create_dir_all(p.profile_dir("New")).unwrap();
        std::fs::write(p.profile_dir("New").join("X.json"), "{}").unwrap();
        let err = p.rename_alignment(&p.alignment("Road").unwrap(), "New").unwrap_err();
        assert!(err.contains("already exists"), "{err}");
        // Nothing was touched.
        assert!(p.alignment("Road").is_ok() && p.alignment("New").is_err());
        assert_eq!(p.corridors()[0].alignment, "Road");
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn delete_super_removes_the_table_too() {
        let p = temp_project("delsuper");
        p.save_alignment(&line("Road")).unwrap();
        p.save_super("Road", &Default::default()).unwrap();
        std::fs::write(p.super_table_path("Road"), "curve,station\n1,0.0\n").unwrap();
        assert!(p.delete_super("Road").unwrap());
        assert!(!p.super_path("Road").exists());
        assert!(!p.super_table_path("Road").exists());
        // A table left behind without settings is removed as well.
        std::fs::write(p.super_table_path("Road"), "curve,station\n").unwrap();
        assert!(p.delete_super("Road").unwrap());
        assert!(!p.super_table_path("Road").exists());
        assert!(!p.delete_super("Road").unwrap());
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn saving_a_super_file_never_overwrites_an_unreadable_one() {
        let p = temp_project("superdamaged");
        p.save_alignment(&line("Road")).unwrap();
        std::fs::create_dir_all(p.super_path("Road").parent().unwrap()).unwrap();
        std::fs::write(p.super_path("Road"), "{not json").unwrap();
        let e = p.save_super("Road", &Default::default()).unwrap_err();
        assert!(e.starts_with("Not saved") && e.contains("super/Road.json"), "{e}");
        assert_eq!(std::fs::read_to_string(p.super_path("Road")).unwrap(), "{not json");
        // With no file it creates one, and a readable one is replaced.
        std::fs::remove_file(p.super_path("Road")).unwrap();
        p.save_super("Road", &Default::default()).unwrap();
        assert!(p.load_super_file("Road").is_some());
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    /// RD_SUPERELEV's save changes the settings and nothing else: hand
    /// overrides, the balance switch and every balance choice survive a rerun.
    #[test]
    fn save_super_keeps_every_other_field() {
        use civil_engine::superelevation::{BalanceMode, BalancePlan, CurveChoice, CurveOverride, PairChoice, PairFix, SuperFile, SuperFormula, SuperelevationSettings};
        let p = temp_project("superkeeps");
        p.save_alignment(&line("Road")).unwrap();
        let old = SuperFile {
            overrides: vec![CurveOverride { curve_start: 12.0, e_design: Some(5.0), ..Default::default() }],
            formula: Some(SuperFormula::Method5),
            balance: true,
            plan: BalancePlan {
                settings: Some(civil_engine::balance::BalanceSettings { pct_min: 70.0, ..Default::default() }),
                whole_metre: true,
                reduce_pct: Some(10.0),
                mode: BalanceMode::Manual,
                curves: vec![CurveChoice { curve_start: 12.0, pct_in: Some(71.0), pct_out: None }],
                pairs: vec![PairChoice { first_start: 12.0, second_start: 90.0, fix: PairFix::Leave, forced: false }],
            },
            ..Default::default()
        };
        p.save_super_file("Road", &old).unwrap();
        let s = SuperelevationSettings { design_speed_kmh: 50.0, ..Default::default() };
        p.save_super("Road", &s).unwrap();
        let now = p.load_super_file("Road").unwrap();
        assert_eq!(now, SuperFile { settings: s, ..old });
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn surface_with_no_name_is_the_only_one() {
        use civil_engine::surface::{Definition, SurfaceData};
        let p = temp_project("onlysurf");
        let surf = |name: &str| SurfaceData {
            name: name.into(),
            desc: None,
            definition: Definition::Tin,
            style: Default::default(),
            edits: vec![],
            boundaries: vec![],
            base: None,
            tin: Default::default(),
        };
        assert!(p.surface("").unwrap_err().contains("has no surfaces"));
        p.save_surface(&surf("EG")).unwrap();
        assert_eq!(p.surface("").unwrap().name, "EG");
        assert_eq!(p.surface("eg").unwrap().name, "EG");
        p.save_surface(&surf("Top")).unwrap();
        let e = p.surface("").unwrap_err();
        assert!(e.starts_with("Name the surface") && e.contains("EG") && e.contains("Top"), "{e}");
        assert!(p.surface("XX").unwrap_err().contains("surfaces: "));
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    /// Damaged project files: each loader skips a file it can't read, and a
    /// surface whose TIN names a vertex that isn't there is refused at load
    /// (every surface query indexes `vertices` with it) rather than loaded
    /// and panicking later.
    #[test]
    fn damaged_files_are_skipped_and_a_bad_surface_is_refused() {
        use civil_engine::surface::{Definition, SurfaceData, Tin};
        let p = temp_project("damaged");
        for dir in ["assembly", "corridor", "grading", "samplelines/A"] {
            let d = p.dir.join(dir);
            std::fs::create_dir_all(&d).unwrap();
            for (name, text) in [("Empty", ""), ("Truncated", "{"), ("Wrong", "[1,2]")] {
                std::fs::write(d.join(format!("{name}.json")), text).unwrap();
            }
        }
        for file in ["sectionviews.json", "profileviews.json", "polysections.json", "coordsys.json", "desckeys.json", "criteria.json", "profilelabels.json"] {
            std::fs::write(p.dir.join(file), "{").unwrap();
        }
        std::fs::write(p.dir.join("points.json"), "[").unwrap();
        assert!(p.core().assemblies().is_empty());
        assert!(p.corridors().is_empty());
        assert!(p.gradings().is_empty());
        assert!(p.sample_groups("A").is_empty());
        assert!(p.surfaces().is_empty());
        assert!(p.section_views().is_empty());
        assert!(p.profile_views().is_empty());
        assert!(p.polyline_sections().is_empty());
        assert!(p.coord_system().is_none());
        assert!(p.desc_keys().is_empty());
        assert_eq!(p.criteria(), ProfileCriteria::default());
        assert_eq!(p.profile_label_set(), crate::plabel::ProfileLabelSet::default());
        assert!(p.points().is_err());
        // A triangle naming a vertex that isn't there: refused, not loaded.
        let bad = r#"{"name":"Bad","definition":{"type":"Tin"},"tin":{"vertices":[[0,0,0],[1,0,0],[0,1,0]],"triangles":[[0,1,9]]}}"#;
        std::fs::create_dir_all(p.surface_dir()).unwrap();
        std::fs::write(p.surface_dir().join("Bad.json"), bad).unwrap();
        assert!(p.surface("Bad").is_err());
        assert!(p.surface_tin("Bad").is_none());
        // Its sound sibling still loads and answers.
        let good = SurfaceData {
            name: "Good".into(),
            desc: None,
            definition: Definition::Tin,
            style: Default::default(),
            edits: vec![],
            boundaries: vec![],
            base: None,
            tin: Tin { vertices: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], triangles: vec![[0, 1, 2]] },
        };
        p.save_surface(&good).unwrap();
        assert_eq!(p.surface("Good").unwrap().name, "Good");
        assert!(p.surface_tin("Good").is_some());
        assert!(p.load_super("A").is_none());
        assert!(p.staoff_labels("A").is_empty());
        assert!(p.alignment_tables("A").is_empty());
        let _ = std::fs::remove_dir_all(p.dir.parent().unwrap());
    }

    // ---- profile, surface and corridor renames (project/rename.rs) ----

    fn pr(a: &str, name: &str, z: f64) -> ProfileData {
        ProfileData { name: name.into(), alignment: a.into(), pvis: vec![Pvi::new(0.0, z), Pvi::new(100.0, z)], ..Default::default() }
    }

    #[test]
    fn rename_profile_carries_its_links() {
        use civil_engine::profile::{ProfileLink, SuperimposeLink};
        let p = temp_project("profren");
        populate(&p, "A");
        p.save_profile(&ProfileData { offset_of: Some(ProfileLink { parent: "FG".into(), dz: -0.5 }), ..pr("A", "Edge", 0.0) }).unwrap();
        let stub = ProfileData { name: "FG (A)".into(), alignment: "Other".into(), superimposed_of: Some(SuperimposeLink { profile: "FG".into(), alignment: "A".into() }), ..Default::default() };
        p.save_profile(&p.superimposed(&stub).unwrap()).unwrap();
        // A same-named profile on another alignment is not touched.
        p.save_profile(&pr("Other", "FG", 7.0)).unwrap();
        let mut v = crate::pview::ProfileView::new("PV3", "A", [0.0, 0.0]);
        v.band = crate::pview::Band::Pair { surface: "EG".into(), layout: "FG".into() };
        v.crossings = vec![crate::pview::CrossingRef { alignment: "A".into(), profile: Some("FG".into()) }];
        v.profiles = Some(vec!["EG".into(), "FG".into()]);
        let mut views = p.profile_views();
        views.push(v);
        p.save_profile_views(&views).unwrap();

        p.rename_profile("A", "fg", "Finished").unwrap();

        let names: Vec<String> = p.profiles("A").into_iter().map(|q| q.name).collect();
        assert_eq!(names, ["Edge", "Finished"]);
        assert_eq!(std::fs::read_to_string(p.profile_dir("A").join("Finished.pvi.csv")).unwrap(), "pvi table");
        assert!(!p.profile_dir("A").join("FG.pvi.csv").exists() && !p.profile_dir("A").join("FG.json").exists());
        assert_eq!(p.profiles("A")[0].offset_of.as_ref().unwrap().parent, "Finished");
        assert_eq!(p.profiles("Other").iter().find(|q| q.name == "FG (A)").unwrap().superimposed_of.as_ref().unwrap().profile, "Finished");
        assert!(p.profiles("Other").iter().any(|q| q.name == "FG"));
        let cs = p.corridors();
        assert_eq!(cs[0].profile, "Finished");
        assert_eq!(cs[0].elevation_targets[0].profile, "Finished");
        // C2 is on "Other", whose elevation target is A's FG.
        assert_eq!(cs[1].profile, "FG");
        assert_eq!(cs[1].elevation_targets[0].profile, "Finished");
        let views = p.profile_views();
        let v3 = views.iter().find(|v| v.name == "PV3").unwrap();
        assert_eq!(v3.band, crate::pview::Band::Pair { surface: "EG".into(), layout: "Finished".into() });
        assert_eq!(v3.crossings[0].profile.as_deref(), Some("Finished"));
        assert_eq!(v3.profiles, Some(vec!["EG".to_string(), "Finished".to_string()]));
    }

    #[test]
    fn rename_profile_refuses_a_name_in_use_and_changes_case() {
        let p = temp_project("profren2");
        populate(&p, "A");
        p.save_profile(&pr("A", "Kerb", 5.0)).unwrap();
        let e = p.rename_profile("A", "FG", "kerb").unwrap_err();
        assert!(e.contains("already a profile named 'kerb'"), "{e}");
        assert_eq!(p.profiles("A").len(), 2);
        assert!(p.rename_profile("A", "Nope", "X").is_err());
        // Case alone renames in place.
        p.rename_profile("A", "FG", "fg").unwrap();
        let names: Vec<String> = p.profiles("A").into_iter().map(|q| q.name).collect();
        assert_eq!(names, ["fg", "Kerb"]);
        assert_eq!(p.corridors()[0].profile, "fg");
        assert_eq!(std::fs::read_to_string(p.profile_dir("A").join("fg.pvi.csv")).unwrap(), "pvi table");
    }

    fn tin_surface(name: &str, def: civil_engine::surface::Definition) -> civil_engine::surface::SurfaceData {
        civil_engine::surface::SurfaceData { name: name.into(), desc: None, definition: def, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin: Default::default() }
    }

    #[test]
    fn rename_surface_carries_its_links() {
        use civil_engine::surface::{Definition, SurfaceEdit};
        let p = temp_project("surfren");
        populate(&p, "A");
        p.save_surface(&tin_surface("EG", Definition::Tin)).unwrap();
        p.save_surface(&tin_surface("Other", Definition::Tin)).unwrap();
        let mut pasting = tin_surface("Pasting", Definition::Tin);
        pasting.edits.push(SurfaceEdit::Paste { surface: "EG".into() });
        p.save_surface(&pasting).unwrap();
        p.save_surface_labels("EG", &[civil_engine::surface::SurfaceLabel::Spot { at: [1.0, 2.0] }]).unwrap();
        p.save_polyline_sections(&[crate::polysect::PolylineSection {
            handle: "A2".into(),
            surface: "EG".into(),
            path: Vec::new(),
            origin: [0.0, 0.0],
            vexag: 1.0,
            hgrid: 20.0,
            vgrid: 1.0,
        }])
        .unwrap();
        p.save_profile(&ProfileData { source: Source::Surface { surface: "EG".into(), offset: 0.0 }, ..pr("A", "EG", 1.0) }).unwrap();
        let mut c = p.corridors().remove(0);
        c.surface = Some("EG".into());
        let slot = |s: &str| civil_engine::corridor_slots::SlotRange {
            piece: 1,
            slot: "Ground".into(),
            mirrored: false,
            start: 0.0,
            end: 10.0,
            line: civil_engine::corridor_slots::SlotLine::Surface { surface: s.into() },
        };
        c.slots.ranges = vec![slot("EG"), slot("Other")];
        p.save_corridor(&c).unwrap();
        p.save_grading(&GradingData { name: "Pad".into(), footprint: vec![], surface: "EG".into(), cut: 1.0, fill: 1.0, step: 1.0, max_dist: 1.0, elev: None, raise: 0.0 }).unwrap();

        p.rename_surface("eg", "Existing Ground").unwrap();

        let names: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["Existing Ground", "Other", "Pasting"]);
        assert!(!p.dir.join("surface").join("EG.json").exists());
        assert_eq!(p.surface_labels("Existing Ground").len(), 1);
        assert!(p.surface_labels("EG").is_empty());
        let pasting = p.surface_stored("Pasting").unwrap();
        assert!(matches!(&pasting.edits[0], SurfaceEdit::Paste { surface } if surface == "Existing Ground"));
        let sp = p.profiles("A").into_iter().find(|q| q.name == "EG").unwrap();
        assert!(matches!(sp.source, Source::Surface { ref surface, .. } if surface == "Existing Ground"));
        assert_eq!(p.corridors()[0].surface.as_deref(), Some("Existing Ground"));
        let lines: Vec<_> = p.corridors()[0].slots.ranges.iter().map(|r| r.line.clone()).collect();
        assert_eq!(lines[0], civil_engine::corridor_slots::SlotLine::Surface { surface: "Existing Ground".into() });
        assert_eq!(lines[1], civil_engine::corridor_slots::SlotLine::Surface { surface: "Other".into() }, "another surface is untouched");
        assert_eq!(p.grading("Pad").unwrap().surface, "Existing Ground");
        assert_eq!(p.polyline_sections()[0].surface, "Existing Ground");
    }

    #[test]
    fn rename_surface_refuses() {
        use civil_engine::surface::Definition;
        let p = temp_project("surfren2");
        p.save_surface(&tin_surface("EG", Definition::Tin)).unwrap();
        p.save_surface(&tin_surface("Design", Definition::Tin)).unwrap();
        p.save_surface(&tin_surface("Pad", Definition::Grading { grading: "Pad".into() })).unwrap();
        let e = p.rename_surface("EG", "design").unwrap_err();
        assert!(e.contains("already a surface named 'design'"), "{e}");
        let e = p.rename_surface("Pad", "Pad 2").unwrap_err();
        assert!(e.contains("grading"), "{e}");
        assert_eq!(p.surfaces().len(), 3);
        p.rename_surface("EG", "eg").unwrap();
        assert!(p.surfaces().iter().any(|s| s.name == "eg"));
        assert_eq!(p.surfaces().len(), 3);
    }

    #[test]
    fn rename_corridor_carries_its_links() {
        use civil_engine::surface::Definition;
        let p = temp_project("corrren");
        populate(&p, "A");
        p.save_surface(&tin_surface("C1 Top", Definition::Corridor { corridor: "C1".into(), code: None, boundary: None, overhang: None })).unwrap();
        p.save_surface(&tin_surface("C1 Datum", Definition::Corridor { corridor: "C1".into(), code: Some("DATUM".into()), boundary: None, overhang: None })).unwrap();
        civil_engine::corridor_state::mark_out_of_date(&p.dir, "C1", "points changed").unwrap();
        let e = p.rename_corridor("C1", "c2").unwrap_err();
        assert!(e.contains("already a corridor named 'c2'"), "{e}");
        p.rename_corridor("C1", "Road 1").unwrap();
        let names: Vec<String> = p.corridors().into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["C2", "Road 1"]);
        assert!(!p.dir.join("corridor").join("C1.json").exists());
        let s = p.surface_stored("C1 Top").unwrap();
        assert!(matches!(s.definition, Definition::Corridor { ref corridor, .. } if corridor == "Road 1"));
        // The link code each surface follows is kept.
        let datum = p.surface_stored("C1 Datum").unwrap();
        assert_eq!(datum.definition, Definition::Corridor { corridor: "Road 1".into(), code: Some("DATUM".into()), boundary: None, overhang: None });
        assert_eq!(civil_engine::corridor_state::read(&p.dir, "Road 1").out_of_date.as_deref(), Some("points changed"));
        assert!(civil_engine::corridor_state::read(&p.dir, "C1").out_of_date.is_none());
        assert!(!p.dir.join("corridor-state").join("C1.json").exists());
        // Case alone.
        p.rename_corridor("Road 1", "road 1").unwrap();
        assert_eq!(p.corridors().into_iter().map(|c| c.name).collect::<Vec<_>>(), ["C2", "road 1"]);
    }
    /// `A/B` and `A_B` make one file name: the second save is refused, not
    /// written over the first (hunt 25).
    #[test]
    fn two_names_on_one_file_are_refused() {
        use civil_engine::surface::{Definition, SurfaceData};
        let p = temp_project("sharedfile");
        let surf = |name: &str| SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin: Default::default() };
        p.save_surface(&surf("A/B")).unwrap();
        let e = p.save_surface(&surf("A_B")).unwrap_err();
        assert!(e.contains("A/B"), "{e}");
        assert_eq!(p.surfaces().len(), 1);
        assert!(p.save_surface(&surf("A/B")).unwrap());

        let c = |name: &str| CorridorData {
            name: name.into(),
            alignment: "x".into(),
            profile: "FG".into(),
            assembly: "Road".into(),
            surface: None,
            start: None,
            end: None,
            frequency: 10.0,
            targets: vec![],
            elevation_targets: vec![],
            regions: vec![],
            slots: Default::default(),
            curve_frequency: None,
        };
        p.save_corridor(&c("C/1")).unwrap();
        assert!(p.save_corridor(&c("C_1")).is_err());
        assert_eq!(p.corridors().len(), 1);
        p.save_corridor(&c("c/1")).unwrap();
    }
    /// A rename between two names that share one file (`A/B` to `A_B`) keeps
    /// the file and changes the name (hunt 25 review).
    #[test]
    fn rename_within_one_file_name_works() {
        use civil_engine::surface::{Definition, SurfaceData};
        let p = temp_project("sharedren");
        let surf = |name: &str| SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin: Default::default() };
        p.save_surface(&surf("A/B")).unwrap();
        p.rename_surface("A/B", "A_B").unwrap();
        assert_eq!(p.surfaces().into_iter().map(|s| s.name).collect::<Vec<_>>(), ["A_B"]);
        assert_eq!(std::fs::read_dir(p.surface_dir()).unwrap().flatten().filter(|e| e.path().is_file()).count(), 1);

        let c = CorridorData {
            name: "C/1".into(),
            alignment: "x".into(),
            profile: "FG".into(),
            assembly: "Road".into(),
            surface: None,
            start: None,
            end: None,
            frequency: 10.0,
            targets: vec![],
            elevation_targets: vec![],
            regions: vec![],
            slots: Default::default(),
            curve_frequency: None,
        };
        p.save_corridor(&c).unwrap();
        p.rename_corridor("C/1", "C_1").unwrap();
        assert_eq!(p.corridors().into_iter().map(|c| c.name).collect::<Vec<_>>(), ["C_1"]);
        assert_eq!(std::fs::read_dir(p.dir.join("corridor")).unwrap().flatten().filter(|e| e.path().is_file()).count(), 1);

        populate(&p, "Main");
        p.save_profile(&pr("Main", "F/G", 1.0)).unwrap();
        p.rename_profile("Main", "F/G", "F_G").unwrap();
        assert!(p.profiles("Main").iter().any(|q| q.name == "F_G"));
        assert!(!p.profiles("Main").iter().any(|q| q.name == "F/G"));
    }

    /// Two sample line groups on one file name: the second is refused.
    #[test]
    fn sample_groups_on_one_file_are_refused() {
        let p = temp_project("sharedsample");
        p.save_sample_group(&SampleLines::new("S/1", "Main")).unwrap();
        assert!(p.save_sample_group(&SampleLines::new("S_1", "Main")).is_err());
        assert_eq!(p.sample_groups("Main").len(), 1);
        p.save_sample_group(&SampleLines::new("s/1", "Main")).unwrap();
    }

    /// The drawing's link wins; a link to a missing project is an error, not
    /// a silent fallback to the settings' project (a moved or renamed project
    /// folder, or a drawing copied from another machine).
    #[test]
    fn the_drawing_link_wins_and_a_missing_one_is_an_error() {
        let p = temp_project("link");
        let other = Project::create(p.dir.parent().unwrap(), "Other").unwrap();
        let settings = Settings { projects_root: p.dir.parent().unwrap().to_path_buf(), current_project: Some("Other".into()), select_object: false };

        let linked = resolve(Some("P"), &settings, None).unwrap();
        assert_eq!(linked.dir, p.dir, "the drawing's project, not the settings'");
        assert_eq!(other.name, "Other");

        let e = resolve(Some("Gone"), &settings, None).err().unwrap();
        assert!(e.contains("linked to project 'Gone'") && e.contains("RD_PROJECT"), "{e}");

        // No link: the last project chosen with RD_PROJECT.
        assert_eq!(resolve(None, &settings, None).unwrap().name, "Other");
        let none = Settings { current_project: None, ..settings.clone() };
        let e = resolve(None, &none, None).err().unwrap();
        // Rule 5: the button's place, not a name to type.
        assert_eq!(e, "No project open. Open one with Civil-OCS › Project › Project.");

        // A link names a folder, never a path (a copied DWG can carry any
        // string): refused before it reaches the file system.
        assert!(resolve(Some("../P"), &settings, None).err().unwrap().contains("broken"));
        assert!(resolve(Some(""), &settings, None).err().unwrap().contains("broken"));
    }

    /// A drawing saved inside a project folder whose name no longer matches
    /// its link (the folder was renamed or moved with the drawing inside):
    /// the error names the folder, so the user knows what to run.
    #[test]
    fn a_broken_link_names_the_project_folder_the_drawing_is_saved_in() {
        let p = temp_project("around");
        let root = p.dir.parent().unwrap();
        let settings = Settings { projects_root: root.to_path_buf(), current_project: Some("P".into()), select_object: false };
        let moved = Project::create(root, "Moved Job").unwrap();

        let saved = moved.dir.join("drawings").join("plan.dwg");
        let e = resolve(Some("Old Job"), &settings, Some(&saved)).err().unwrap();
        assert!(e.contains("saved inside project 'Moved Job'"), "{e}");
        assert!(e.contains("RD_PROJECT Moved Job"), "{e}");
        // A drawing at the project folder's own level gets the same hint.
        let e = resolve(Some("Old Job"), &settings, Some(&moved.dir.join("plan.dwg"))).err().unwrap();
        assert!(e.contains("saved inside project 'Moved Job'"), "{e}");

        // Outside the projects root the folder is not one RD_PROJECT can
        // open by name, so there is no such advice.
        let outside = civil_engine::test_support::TempDir::new("ocs-test-around-outside");
        std::fs::create_dir_all(outside.path().join("Copy")).unwrap();
        std::fs::write(outside.path().join("Copy").join("project.json"), "{}").unwrap();
        let e = resolve(Some("Old Job"), &settings, Some(&outside.path().join("Copy").join("plan.dwg"))).err().unwrap();
        assert!(!e.contains("saved inside"), "{e}");

        // A drawing that is not in a project folder says nothing extra.
        let e = resolve(Some("Old Job"), &settings, Some(&root.join("plan.dwg"))).err().unwrap();
        assert!(!e.contains("saved inside"), "{e}");
    }

    /// D5: whole-object selection is on unless this machine switched it off.
    #[test]
    fn whole_object_selection_is_on_by_default() {
        assert!(Settings::default().select_object);
        let old: Settings = serde_json::from_str(r#"{"projects_root":"/x"}"#).unwrap();
        assert!(old.select_object, "a settings file from before the default changed");
        let off = Settings { select_object: false, ..Settings::default() };
        let text = serde_json::to_string(&off).unwrap();
        assert!(text.contains("select_object"), "off is written: {text}");
        assert!(!serde_json::from_str::<Settings>(&text).unwrap().select_object);
        assert!(!serde_json::to_string(&Settings::default()).unwrap().contains("select_object"), "on is not");
    }
}
