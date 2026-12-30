//! What the Civil-OCS panel's **Drawn** columns report: which of the
//! project's alignments, profiles, surfaces and corridors have their main
//! graphics in the bound drawing.
//!
//! The panel is refreshed after every command, so the reads here are kept
//! to a few small host requests. A drawn surface can be tens of thousands
//! of tagged lines (its triangles), and a page of those is megabytes, so the
//! drawing is never scanned entity by entity: each object names the one
//! layer its own style certainly draws on, lightest first (a surface's
//! boundary is one polyline; its triangle edges are the whole TIN), and that
//! layer is read once for every object that needs it. A layer no object
//! needs is never read, and an object whose style draws nothing certain
//! (watersheds only, say) reads nothing and shows blank.
//!
//! The same reads serve both refresh paths: a command's [`HostApi`] (after a
//! command, `RD_PANELS`) and the worker's request sender (a document opened
//! in the bound tab), through [`TagSource`].

use std::collections::{HashMap, HashSet};

use civil_engine::corridor::CorridorData;
use civil_engine::corridor_style::CorridorStyles;
use civil_engine::profile::ProfileData;
use civil_engine::surface::{contour_levels, SurfaceData};
use ocs_plugin_api::host::{HostApi, PluginRequestSender};

use crate::draw::{self, Tag};
use crate::pview::ProfileView;
use crate::sview;

/// Where the `CIVIL` tags of a layer's entities come from: a command's host
/// or a worker's request sender. One call reads one layer, page by page,
/// with the tags carried in the page (no per-entity record read).
pub(crate) trait TagSource {
    /// The tags of the entities on `layer` (an exact layer name) that carry
    /// a `CIVIL` record that is a tag.
    fn tags_on(&mut self, layer: &str) -> Result<Vec<Tag>, String>;
}

/// A worker's view of the drawing (`PluginRequest::QueryEntities`).
pub(crate) struct SenderSource<'a>(pub &'a dyn PluginRequestSender);

impl TagSource for SenderSource<'_> {
    fn tags_on(&mut self, layer: &str) -> Result<Vec<Tag>, String> {
        Ok(crate::history_watch::query_civil(self.0, layer)?
            .iter()
            .filter_map(|e| e.common().extended_data.get_record(draw::XDATA_APP).and_then(Tag::from_record))
            .collect())
    }
}

/// A command's view of the drawing (`HostApi::query_entities`, with the
/// per-entity fallback of a host that cannot answer the query).
pub(crate) struct HostSource<'a>(pub &'a mut dyn HostApi);

impl TagSource for HostSource<'_> {
    fn tags_on(&mut self, layer: &str) -> Result<Vec<Tag>, String> {
        Ok(draw::tagged_on_layers(self.0, &[layer]).into_iter().map(|(_, t)| t).collect())
    }
}

/// The project's objects with their main graphics in the drawing.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Drawn {
    /// Alignments with a line on `C-ALIGN` (a label or PI dot alone is not
    /// the drawing). Names as the tags spell them.
    pub alignments: Vec<String>,
    /// Profiles with their own line in a profile view, by (alignment,
    /// profile) in lower case, with how many views draw it.
    pub profiles: HashMap<(String, String), usize>,
    /// Surfaces with their style's certain graphics in the drawing.
    pub surfaces: Vec<String>,
    /// Corridors with feature lines or section lines in the drawing.
    pub corridors: Vec<String>,
}

impl Drawn {
    /// How many profile views draw `profile` of `alignment` (0: not drawn).
    pub fn profile_views(&self, alignment: &str, profile: &str) -> usize {
        self.profiles.get(&(alignment.to_lowercase(), profile.to_lowercase())).copied().unwrap_or(0)
    }

    pub fn surface(&self, name: &str) -> bool {
        self.surfaces.iter().any(|n| n.eq_ignore_ascii_case(name))
    }

    pub fn corridor(&self, name: &str) -> bool {
        self.corridors.iter().any(|n| n.eq_ignore_ascii_case(name))
    }
}

/// Everything the panel's Drawn columns show, read from `src`. A read that
/// fails leaves that kind's column blank, as the alignment column always
/// did; the others are still read.
pub(crate) fn read(
    src: &mut dyn TagSource,
    alignments: &[String],
    views: &[ProfileView],
    profiles: &[(String, ProfileData)],
    surfaces: &[SurfaceData],
    corridors: &[CorridorData],
    corridor_styles: &CorridorStyles,
) -> Drawn {
    Drawn {
        alignments: drawn_alignments(src, alignments).unwrap_or_default(),
        profiles: drawn_profiles(src, views, profiles).unwrap_or_default(),
        surfaces: drawn_surfaces(src, surfaces).unwrap_or_default(),
        corridors: drawn_corridors_styled(src, corridors, corridor_styles).unwrap_or_default(),
    }
}

/// The alignments among `names` with a line on `C-ALIGN`: what
/// `draw::drawn_alignments` reports, in one layer read.
pub(crate) fn drawn_alignments(src: &mut dyn TagSource, names: &[String]) -> Result<Vec<String>, String> {
    let wanted: Vec<(String, Vec<&str>)> = names.iter().map(|n| (n.clone(), vec![draw::LAYER_ALIGN])).collect();
    decide(src, "ALIGN", &[draw::LAYER_ALIGN], &wanted)
}

/// For each project profile that has its own line in a profile view, how
/// many views draw it, by (alignment, profile) in lower case. A line's tag
/// names the profile and the view that drew it; the view's record gives the
/// alignment (profile names repeat across alignments). A line whose view
/// has no record, or drawn before lines named their view, counts for the
/// one alignment that has a profile of that name, if there is exactly one.
pub(crate) fn drawn_profiles(src: &mut dyn TagSource, views: &[ProfileView], profiles: &[(String, ProfileData)]) -> Result<HashMap<(String, String), usize>, String> {
    let mut out = HashMap::new();
    if profiles.is_empty() {
        return Ok(out);
    }
    let known: HashSet<(String, String)> = profiles.iter().map(|(a, p)| (a.to_lowercase(), p.name.to_lowercase())).collect();
    // (alignment, profile) → the views (lower case; None: a view with no
    // record) whose lines were seen, so a view's many pieces count once.
    let mut seen: HashMap<(String, String), HashSet<Option<String>>> = HashMap::new();
    for layer in [crate::pview::LAYER_PROF_EG, crate::pview::LAYER_PROF_FG] {
        for tag in src.tags_on(layer)? {
            if tag.kind != "PROFILE" {
                continue;
            }
            let profile = tag.name.to_lowercase();
            let view = tag.owner.as_deref().and_then(|o| views.iter().find(|v| v.name.eq_ignore_ascii_case(o)));
            let alignment = match view {
                Some(v) => v.alignment.to_lowercase(),
                None => {
                    let mut owners = known.iter().filter(|(_, p)| *p == profile).map(|(a, _)| a.clone());
                    match (owners.next(), owners.next()) {
                        (Some(a), None) => a,
                        _ => continue,
                    }
                }
            };
            let key = (alignment, profile);
            if known.contains(&key) {
                seen.entry(key).or_default().insert(tag.owner.map(|o| o.to_lowercase()));
            }
        }
    }
    for (key, views) in seen {
        out.insert(key, views.len());
    }
    Ok(out)
}

/// The surface layers lightest first: what one polyline or text per
/// surface costs against one line per triangle.
const SURFACE_ORDER: [&str; 7] =
    [draw::LAYER_TOPO_BNDY, draw::LAYER_SURF_LEGD, draw::LAYER_TOPO_LBL, draw::LAYER_TOPO_USER, draw::LAYER_TOPO_MAJOR, draw::LAYER_TOPO_MINOR, draw::LAYER_TOPO_ANLS];
/// The heavy end of the order: one entity per triangle (or piece of one).
const SURFACE_ORDER_HEAVY: [&str; 3] = [draw::LAYER_TOPO_BAND, draw::LAYER_TOPO_TIN, draw::LAYER_TOPO_PNTS];

/// The lightest layer surface `s`'s drawing certainly puts entities on
/// under its own style, or `None` when nothing is certain (the style draws
/// nothing, or only what may come out empty: watersheds, slope arrows, spot
/// and depth labels). A style change redraws the surface, so the style on
/// file is the style of the drawing.
pub(crate) fn surface_layer(s: &SurfaceData) -> Option<&'static str> {
    let (tin, style) = (&s.tin, &s.style);
    if tin.triangles.is_empty() {
        return None;
    }
    if style.boundary {
        return Some(draw::LAYER_TOPO_BNDY);
    }
    if style.analysis.is_some() && style.legend.is_some() {
        return Some(draw::LAYER_SURF_LEGD);
    }
    // A level strictly inside the elevation range always cuts an edge, so a
    // contour with two points is drawn (one at the very top or bottom may
    // meet the TIN at a vertex only). A user contour at the same level
    // replaces the regular one, so it goes on `C-TOPO-USER` instead.
    let (lo, hi) = tin.z_range();
    let inside = |z: f64| z > lo + 1e-6 && z < hi - 1e-6;
    let is_user = |z: f64| style.user_contours.iter().any(|u| (u - z).abs() <= 1e-6);
    if style.contours {
        let levels = contour_levels(tin, style);
        let major = levels.iter().any(|&(z, major)| major && inside(z) && !is_user(z));
        if major && style.labels {
            return Some(draw::LAYER_TOPO_LBL);
        }
        if style.user_contours.iter().any(|&z| inside(z)) {
            return Some(draw::LAYER_TOPO_USER);
        }
        if major {
            return Some(draw::LAYER_TOPO_MAJOR);
        }
        if levels.iter().any(|&(z, major)| !major && inside(z) && !is_user(z)) {
            return Some(draw::LAYER_TOPO_MINOR);
        }
    } else if style.user_contours.iter().any(|&z| inside(z)) {
        return Some(draw::LAYER_TOPO_USER);
    }
    if let Some(a) = &style.analysis {
        // Banding fills each range's pieces of every triangle; otherwise
        // every triangle is one coloured solid (`draw::surface_entities`).
        return Some(if style.bands && a.kind.by_elevation() { draw::LAYER_TOPO_BAND } else { draw::LAYER_TOPO_ANLS });
    }
    if style.triangles {
        return Some(draw::LAYER_TOPO_TIN);
    }
    // Every triangle has vertices; over the cap none are drawn.
    if style.points && draw::surface_points(tin).len() <= draw::SURFACE_POINTS_CAP {
        return Some(draw::LAYER_TOPO_PNTS);
    }
    None
}

/// The surfaces among `surfaces` whose certain layer carries their tag.
pub(crate) fn drawn_surfaces(src: &mut dyn TagSource, surfaces: &[SurfaceData]) -> Result<Vec<String>, String> {
    let wanted: Vec<(String, Vec<&str>)> = surfaces.iter().map(|s| (s.name.clone(), surface_layer(s).into_iter().collect())).collect();
    let order: Vec<&str> = SURFACE_ORDER.iter().chain(SURFACE_ORDER_HEAVY.iter()).copied().collect();
    decide(src, "SURF", &order, &wanted)
}

/// The corridors among `corridors` with a feature line on `C-CORR-FEAT`,
/// else a section line on `C-CORR-SECT` (a corridor of one station has no
/// feature line). The feature lines are a few dozen polylines; the
/// section layer, one per station, is read only when a corridor is on
/// neither list yet.
#[cfg(test)]
pub(crate) fn drawn_corridors(src: &mut dyn TagSource, corridors: &[CorridorData]) -> Result<Vec<String>, String> {
    drawn_corridors_styled(src, corridors, &CorridorStyles::default())
}

/// [`drawn_corridors`] with the project's corridor styles (RD_CORRSTYLE).
/// A code's own layer may hold all of a corridor's feature lines, so those
/// are read after `C-CORR-FEAT`; a corridor with its frequency lines
/// switched off may show only its region boundaries (`C-CORR-RGN`) or
/// labels, which are read last and for such a corridor only.
pub(crate) fn drawn_corridors_styled(src: &mut dyn TagSource, corridors: &[CorridorData], styles: &CorridorStyles) -> Result<Vec<String>, String> {
    use crate::corrstyle::{LAYER_CORR_RGN, LAYER_CORR_RGN_LBL};
    let own = styles.own_layers();
    let mut order: Vec<&str> = vec![sview::LAYER_CORR_FEAT];
    order.extend(own.iter().map(String::as_str));
    order.push(sview::LAYER_CORR_SECT);
    let lines = order.clone();
    order.extend([LAYER_CORR_RGN, LAYER_CORR_RGN_LBL]);
    let wanted: Vec<(String, Vec<&str>)> = corridors
        .iter()
        .map(|c| {
            let d = styles.display_of(&c.name);
            let mut layers = lines.clone();
            if !d.sections {
                layers.extend([(d.regions, LAYER_CORR_RGN), (d.region_labels, LAYER_CORR_RGN_LBL)].into_iter().filter(|(on, _)| *on).map(|(_, l)| l));
            }
            (c.name.clone(), layers)
        })
        .collect();
    decide(src, "CORR", &order, &wanted)
}

/// Which of `wanted` (an object's name and the layers its drawing is
/// certainly on, lightest first) have an owner-less `kind` tag on one of
/// their layers. Layers are read in `order`, each once and only while an
/// undecided object lists it; an object is drawn at its first hit and not
/// drawn once all its layers are read, so a layer the decided objects no
/// longer need is never read. An object listing no layer reads nothing.
fn decide(src: &mut dyn TagSource, kind: &str, order: &[&str], wanted: &[(String, Vec<&str>)]) -> Result<Vec<String>, String> {
    let lists = |l: &str, layers: &[&str]| layers.iter().any(|x| x.eq_ignore_ascii_case(l));
    let mut found = Vec::new();
    let mut undecided: Vec<usize> = (0..wanted.len()).filter(|&i| !wanted[i].1.is_empty()).collect();
    let mut read: Vec<&str> = Vec::new();
    for layer in order {
        if undecided.is_empty() {
            break;
        }
        if !undecided.iter().any(|&i| lists(layer, &wanted[i].1)) {
            continue;
        }
        let names: HashSet<String> =
            src.tags_on(layer)?.into_iter().filter(|t| t.kind == kind && t.owner.is_none()).map(|t| t.name.to_lowercase()).collect();
        read.push(layer);
        undecided.retain(|&i| {
            let (name, layers) = &wanted[i];
            if lists(layer, layers) && names.contains(&name.to_lowercase()) {
                found.push(name.clone());
                return false;
            }
            !layers.iter().all(|l| lists(l, &read))
        });
    }
    Ok(found)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::sync::Mutex;

    use civil_engine::surface::{Analysis, AnalysisKind, Definition, SurfaceStyle, Tin};
    use ocs_plugin_api::host::codec::entities::Line;
    use ocs_plugin_api::host::codec::types::Vector3;
    use ocs_plugin_api::host::{
        CadDocumentReader, Document, DocumentReader, EntityPage, EntityType, ExtendedDataRecord, Handle, InteractiveCommand, PluginRequestError,
    };
    use ocs_plugin_api::ipc::protocol::{PluginRequest, PluginResponse};

    /// A line on `layer` carrying `tag`.
    pub(crate) fn tagged_line(layer: &str, tag: &Tag) -> EntityType {
        let mut line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        line.common.layer = layer.into();
        line.common.extended_data.upsert_record(tag.record());
        EntityType::Line(line)
    }

    /// A host that answers the entity query from its document (tags in the
    /// page, as the real host puts them) and counts every request: queries
    /// and per-entity record reads apart.
    pub(crate) struct CountingHost {
        pub doc: Document,
        pub queries: Cell<usize>,
        pub record_reads: Cell<usize>,
        /// Which layers the queries named, in order.
        pub layers: RefCell<Vec<String>>,
        /// Answer no query: the plugin's per-entity path is then the only one.
        pub no_query: bool,
    }

    impl CountingHost {
        pub fn new() -> Self {
            Self { doc: Document::new(), queries: Cell::new(0), record_reads: Cell::new(0), layers: RefCell::new(Vec::new()), no_query: false }
        }

        pub fn add(&mut self, entity: EntityType) {
            self.doc.add_entity(entity).expect("add entity");
        }

        pub fn requests(&self) -> usize {
            self.queries.get() + self.record_reads.get()
        }
    }

    impl HostApi for CountingHost {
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
            self.doc.add_entity(entity).expect("add entity")
        }
        fn bump_geometry(&mut self) {}
        fn read_record(&self, handle: Handle, app_name: &str) -> Option<&ExtendedDataRecord> {
            self.record_reads.set(self.record_reads.get() + 1);
            self.doc.get_entity(handle)?.common().extended_data.get_record(app_name)
        }
        fn write_record(&mut self, _handle: Handle, _record: ExtendedDataRecord) -> bool {
            false
        }
        fn remove_record(&mut self, _handle: Handle, _app_name: &str) -> bool {
            false
        }
        fn push_undo(&mut self, _label: &str) {}
        fn set_dirty(&mut self) {}
        fn push_info(&mut self, _msg: &str) {}
        fn push_output(&mut self, _msg: &str) {}
        fn push_error(&mut self, _msg: &str) {}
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
        fn query_entities(&mut self, query: &str) -> Result<EntityPage, String> {
            self.queries.set(self.queries.get() + 1);
            if self.no_query {
                return Err("no query on this host".into());
            }
            let q: serde_json::Value = serde_json::from_str(query).map_err(|e| e.to_string())?;
            let layer = q["layer"].as_str().unwrap_or_default().to_string();
            self.layers.borrow_mut().push(layer.clone());
            let offset = q["offset"].as_u64().unwrap_or(0) as usize;
            let limit = q["limit"].as_u64().unwrap_or(10_000) as usize;
            let all: Vec<&EntityType> = self
                .doc
                .entities()
                .filter(|e| e.common().layer.eq_ignore_ascii_case(&layer))
                .filter(|e| e.common().extended_data.get_record(draw::XDATA_APP).is_some())
                .collect();
            let count = all.len() as u64;
            let entities: Vec<EntityType> = all.into_iter().skip(offset).take(limit).cloned().collect();
            let end = (offset + entities.len()) as u64;
            Ok(EntityPage { entities, count, next_offset: (end < count).then_some(end) })
        }
    }

    /// A sender that answers layer queries from `entities` (10 000 a page,
    /// as the host does) and logs every request.
    pub(crate) struct CountingSender {
        pub entities: Vec<EntityType>,
        pub log: Mutex<Vec<PluginRequest>>,
    }

    impl CountingSender {
        pub fn new(entities: Vec<EntityType>) -> Self {
            Self { entities, log: Mutex::new(Vec::new()) }
        }

        pub fn requests(&self) -> usize {
            self.log.lock().unwrap().len()
        }
    }

    impl PluginRequestSender for CountingSender {
        fn request(&self, req: PluginRequest) -> Result<PluginResponse, PluginRequestError> {
            let response = match &req {
                PluginRequest::QueryEntities { query } => {
                    let q: serde_json::Value = serde_json::from_str(query).unwrap();
                    let layer = q["layer"].as_str().unwrap_or_default();
                    let offset = q["offset"].as_u64().unwrap_or(0) as usize;
                    let limit = q["limit"].as_u64().unwrap_or(10_000) as usize;
                    let all: Vec<&EntityType> = self.entities.iter().filter(|e| e.common().layer.eq_ignore_ascii_case(layer)).collect();
                    let count = all.len() as u64;
                    let entities: Vec<EntityType> = all.into_iter().skip(offset).take(limit).cloned().collect();
                    let end = (offset + entities.len()) as u64;
                    PluginResponse::EntityPage(Ok(EntityPage { entities, count, next_offset: (end < count).then_some(end) }))
                }
                _ => PluginResponse::Ok,
            };
            self.log.lock().unwrap().push(req);
            Ok(response)
        }
    }

    fn tin() -> Tin {
        Tin {
            vertices: vec![[0.0, 0.0, 1.0], [0.0, 10.0, 2.0], [10.0, 0.0, 3.0], [10.0, 10.0, 14.0]],
            triangles: vec![[0, 1, 2], [1, 3, 2]],
        }
    }

    fn surface(name: &str, style: SurfaceStyle) -> SurfaceData {
        SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style, edits: vec![], boundaries: vec![], base: None, tin: tin() }
    }

    fn slope_analysis() -> Analysis {
        Analysis { kind: AnalysisKind::Slope, ranges: 5, breaks: None, cut_fill_colors: Default::default() }
    }

    fn corridor(name: &str) -> CorridorData {
        CorridorData {
            name: name.into(),
            alignment: "Main".into(),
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
        }
    }

    fn names(v: &[String]) -> Vec<&str> {
        v.iter().map(String::as_str).collect()
    }

    #[test]
    fn the_certain_layer_follows_the_style_lightest_first() {
        let s = surface("EG", SurfaceStyle::default());
        assert_eq!(surface_layer(&s), Some(draw::LAYER_TOPO_BNDY), "the default style draws the boundary");
        let no_boundary = SurfaceStyle { boundary: false, ..Default::default() };
        assert_eq!(surface_layer(&surface("EG", no_boundary.clone())), Some(draw::LAYER_TOPO_LBL), "labels on major contours: a text per line");
        assert_eq!(surface_layer(&surface("EG", SurfaceStyle { labels: false, ..no_boundary.clone() })), Some(draw::LAYER_TOPO_MAJOR));
        assert_eq!(
            surface_layer(&surface("EG", SurfaceStyle { labels: false, major_interval: 100.0, ..no_boundary.clone() })),
            Some(draw::LAYER_TOPO_MINOR),
            "no major level inside 1 to 14"
        );
        assert_eq!(
            surface_layer(&surface("EG", SurfaceStyle { user_contours: vec![5.0], labels: false, ..no_boundary.clone() })),
            Some(draw::LAYER_TOPO_USER),
            "a user contour replaces the major at 5"
        );
        let tris = SurfaceStyle { boundary: false, contours: false, triangles: true, ..Default::default() };
        assert_eq!(surface_layer(&surface("EG", tris)), Some(draw::LAYER_TOPO_TIN));
        let pnts = SurfaceStyle { boundary: false, contours: false, points: true, ..Default::default() };
        assert_eq!(surface_layer(&surface("EG", pnts)), Some(draw::LAYER_TOPO_PNTS));
        let analysis = SurfaceStyle { boundary: false, contours: false, analysis: Some(slope_analysis()), ..Default::default() };
        assert_eq!(surface_layer(&surface("EG", analysis.clone())), Some(draw::LAYER_TOPO_ANLS));
        assert_eq!(surface_layer(&surface("EG", SurfaceStyle { legend: Some([0.0, 0.0]), ..analysis })), Some(draw::LAYER_SURF_LEGD));
        let nothing = SurfaceStyle { boundary: false, contours: false, watersheds: true, ..Default::default() };
        assert_eq!(surface_layer(&surface("EG", nothing)), None, "watersheds may come out empty: nothing is certain");
        let mut empty = surface("EG", SurfaceStyle::default());
        empty.tin = Tin::default();
        assert_eq!(surface_layer(&empty), None, "no triangles, no drawing");
    }

    /// A drawn surface's triangles never cost a read: the boundary layer
    /// (one polyline) decides, for the drawn surface and the one that is
    /// not, in one query.
    #[test]
    fn a_large_drawn_surface_costs_one_query_and_no_record_reads() {
        let mut host = CountingHost::new();
        let eg = Tag::surface("EG");
        host.add(tagged_line(draw::LAYER_TOPO_BNDY, &eg));
        for _ in 0..20_000 {
            host.add(tagged_line(draw::LAYER_TOPO_TIN, &eg));
        }
        let surfaces = [surface("EG", SurfaceStyle::default()), surface("Other", SurfaceStyle::default())];
        let drawn = drawn_surfaces(&mut HostSource(&mut host), &surfaces).unwrap();
        assert_eq!(names(&drawn), ["EG"]);
        assert_eq!(host.queries.get(), 1, "one page of the boundary layer: {:?}", host.layers.borrow());
        assert_eq!(host.record_reads.get(), 0, "no tag is read entity by entity");
        assert_eq!(host.layers.borrow().as_slice(), [draw::LAYER_TOPO_BNDY]);
    }

    /// A surface whose style draws only triangles is looked for on the
    /// triangle layer, in the host's pages: still far from a read per line.
    #[test]
    fn a_triangles_only_surface_is_read_in_pages_not_per_line() {
        let mut host = CountingHost::new();
        let tris = SurfaceStyle { boundary: false, contours: false, triangles: true, ..Default::default() };
        let eg = Tag::surface("EG");
        for _ in 0..20_000 {
            host.add(tagged_line(draw::LAYER_TOPO_TIN, &eg));
        }
        let surfaces = [surface("EG", tris.clone()), surface("Other", tris)];
        let drawn = drawn_surfaces(&mut HostSource(&mut host), &surfaces).unwrap();
        assert_eq!(names(&drawn), ["EG"]);
        assert_eq!(host.record_reads.get(), 0);
        // `draw::next_page_limit` grows the page from 128 to 2000: 20 000
        // lines are about a dozen pages, never 20 000 requests.
        assert!(host.queries.get() <= 16, "{} queries", host.queries.get());
        assert!(host.layers.borrow().iter().all(|l| l == draw::LAYER_TOPO_TIN), "{:?}", host.layers.borrow());
    }

    /// The worker's path reads the same one layer, in one 10 000 page.
    #[test]
    fn the_sender_path_reads_the_same_layers() {
        let eg = Tag::surface("EG");
        let mut entities = vec![tagged_line(draw::LAYER_TOPO_BNDY, &eg)];
        entities.extend((0..20_000).map(|_| tagged_line(draw::LAYER_TOPO_TIN, &eg)));
        let sender = CountingSender::new(entities);
        let surfaces = [surface("EG", SurfaceStyle::default()), surface("Other", SurfaceStyle::default())];
        let drawn = drawn_surfaces(&mut SenderSource(&sender), &surfaces).unwrap();
        assert_eq!(names(&drawn), ["EG"]);
        assert_eq!(sender.requests(), 1, "{:?}", sender.log.lock().unwrap().len());
    }

    /// Nothing is read for a surface whose style has nothing certain, or
    /// when the project has no surfaces at all.
    #[test]
    fn nothing_certain_reads_nothing() {
        let mut host = CountingHost::new();
        host.add(tagged_line(draw::LAYER_TOPO_WSHD, &Tag::surface("EG")));
        let nothing = SurfaceStyle { boundary: false, contours: false, watersheds: true, ..Default::default() };
        let drawn = drawn_surfaces(&mut HostSource(&mut host), &[surface("EG", nothing)]).unwrap();
        assert!(drawn.is_empty());
        assert_eq!(host.requests(), 0);
        assert!(drawn_surfaces(&mut HostSource(&mut host), &[]).unwrap().is_empty());
        assert_eq!(host.requests(), 0);
    }

    /// Surfaces with different styles each read their own layer, and a
    /// layer is read once however many surfaces need it. A tag of another
    /// kind on the layer, or a drawn surface the project no longer has, is
    /// not a hit.
    #[test]
    fn each_style_reads_its_own_layer_once() {
        let mut host = CountingHost::new();
        host.add(tagged_line(draw::LAYER_TOPO_BNDY, &Tag::surface("eg")));
        host.add(tagged_line(draw::LAYER_TOPO_BNDY, &Tag::surface("Gone")));
        host.add(tagged_line(draw::LAYER_TOPO_BNDY, &Tag::grading("FG")));
        host.add(tagged_line(draw::LAYER_TOPO_TIN, &Tag::surface("Tri")));
        let tris = SurfaceStyle { boundary: false, contours: false, triangles: true, ..Default::default() };
        let surfaces = [
            surface("EG", SurfaceStyle::default()),
            surface("FG", SurfaceStyle::default()),
            surface("Tri", tris.clone()),
            surface("Tri2", tris),
        ];
        let drawn = drawn_surfaces(&mut HostSource(&mut host), &surfaces).unwrap();
        assert_eq!(names(&drawn), ["EG", "Tri"], "names as the project spells them, any case in the tag");
        assert_eq!(host.layers.borrow().as_slice(), [draw::LAYER_TOPO_BNDY, draw::LAYER_TOPO_TIN]);
    }

    /// A host that cannot answer the query (a mock, an older host) still
    /// finds the drawn surface, through the per-entity path on the one
    /// light layer.
    #[test]
    fn a_host_without_the_query_falls_back_to_record_reads_on_the_light_layer() {
        let mut host = CountingHost::new();
        host.no_query = true;
        let eg = Tag::surface("EG");
        host.add(tagged_line(draw::LAYER_TOPO_BNDY, &eg));
        for _ in 0..50 {
            host.add(tagged_line(draw::LAYER_TOPO_TIN, &eg));
        }
        let drawn = drawn_surfaces(&mut HostSource(&mut host), &[surface("EG", SurfaceStyle::default())]).unwrap();
        assert_eq!(names(&drawn), ["EG"]);
        assert_eq!(host.record_reads.get(), 1, "the boundary polyline only");
    }

    #[test]
    fn corridors_read_feature_lines_then_sections_only_when_needed() {
        let mut host = CountingHost::new();
        host.add(tagged_line(sview::LAYER_CORR_FEAT, &Tag::corridor("Main Road")));
        host.add(tagged_line(sview::LAYER_CORR_SECT, &Tag::corridor("Main Road")));
        host.add(tagged_line(sview::LAYER_CORR_SECT, &Tag::corridor("Short")));
        let drawn = drawn_corridors(&mut HostSource(&mut host), &[corridor("Main Road")]).unwrap();
        assert_eq!(names(&drawn), ["Main Road"]);
        assert_eq!(host.layers.borrow().as_slice(), [sview::LAYER_CORR_FEAT], "all found: the section lines are not read");

        host.layers.borrow_mut().clear();
        let drawn = drawn_corridors(&mut HostSource(&mut host), &[corridor("Main Road"), corridor("Short"), corridor("Undrawn")]).unwrap();
        assert_eq!(names(&drawn), ["Main Road", "Short"], "a one-station corridor has section lines only");
        assert_eq!(host.layers.borrow().as_slice(), [sview::LAYER_CORR_FEAT, sview::LAYER_CORR_SECT]);
    }

    #[test]
    fn corridors_with_a_style_read_own_layers_and_region_lines_only_when_needed() {
        use civil_engine::corridor_style::DisplayOverrides;
        let mut styles = CorridorStyles::default();
        styles.set_code("ETW", |c| c.layer = Some("C-CORR-FEAT-ETW".into()));
        styles.set_overrides("Bare", DisplayOverrides { sections: Some(false), ..Default::default() });
        let mut host = CountingHost::new();
        host.add(tagged_line(sview::LAYER_CORR_FEAT, &Tag::corridor("Main Road")));
        host.add(tagged_line("C-CORR-FEAT-ETW", &Tag::corridor("Edges")));
        host.add(tagged_line(crate::corrstyle::LAYER_CORR_RGN, &Tag::corridor("Bare")));
        // Region lines alone do not make a corridor with frequency lines drawn.
        host.add(tagged_line(crate::corrstyle::LAYER_CORR_RGN, &Tag::corridor("Undrawn")));
        let drawn = drawn_corridors_styled(&mut HostSource(&mut host), &[corridor("Main Road"), corridor("Edges")], &styles).unwrap();
        assert_eq!(names(&drawn), ["Main Road", "Edges"]);
        assert_eq!(host.layers.borrow().as_slice(), [sview::LAYER_CORR_FEAT, "C-CORR-FEAT-ETW"], "all found: nothing else is read");

        host.layers.borrow_mut().clear();
        let all = [corridor("Main Road"), corridor("Edges"), corridor("Bare"), corridor("Undrawn")];
        let drawn = drawn_corridors_styled(&mut HostSource(&mut host), &all, &styles).unwrap();
        assert_eq!(names(&drawn), ["Main Road", "Edges", "Bare"]);
        assert_eq!(host.layers.borrow().as_slice(), [sview::LAYER_CORR_FEAT, "C-CORR-FEAT-ETW", sview::LAYER_CORR_SECT, crate::corrstyle::LAYER_CORR_RGN]);
    }

    #[test]
    fn alignments_are_their_line_layer_only() {
        let mut host = CountingHost::new();
        host.add(tagged_line(draw::LAYER_ALIGN, &Tag::alignment("Main")));
        host.add(tagged_line(draw::LAYER_ALIGN_LBL, &Tag::alignment("Side")));
        let drawn = drawn_alignments(&mut HostSource(&mut host), &["Main".into(), "Side".into()]).unwrap();
        assert_eq!(names(&drawn), ["Main"], "a label alone is not the drawing");
        assert_eq!(host.queries.get(), 1);
    }

    fn profile(alignment: &str, name: &str) -> (String, ProfileData) {
        (alignment.into(), ProfileData { name: name.into(), alignment: alignment.into(), ..Default::default() })
    }

    #[test]
    fn profiles_are_keyed_by_alignment_and_counted_per_view() {
        let mut host = CountingHost::new();
        // Main's FG in two views (several pieces in one), Side's FG in none;
        // Side's EG in a view, and a line of a view the project forgot.
        host.add(tagged_line(crate::pview::LAYER_PROF_FG, &Tag::profile("Main view", "FG")));
        host.add(tagged_line(crate::pview::LAYER_PROF_FG, &Tag::profile("Main view", "FG")));
        host.add(tagged_line(crate::pview::LAYER_PROF_FG, &Tag::profile("Main view 2", "fg")));
        host.add(tagged_line(crate::pview::LAYER_PROF_EG, &Tag::profile("Side view", "EG")));
        host.add(tagged_line(crate::pview::LAYER_PROF_EG, &Tag::profile("Lost view", "Only")));
        host.add(tagged_line(crate::pview::LAYER_PROF_EG, &Tag::profile("Lost view", "EG")));
        let views = [ProfileView::new("Main view", "Main", [0.0, 0.0]), ProfileView::new("Main view 2", "Main", [0.0, 0.0]), ProfileView::new("Side view", "Side", [0.0, 0.0])];
        let profiles = [profile("Main", "FG"), profile("Main", "EG"), profile("Side", "FG"), profile("Side", "EG"), profile("Side", "Only")];
        let drawn = drawn_profiles(&mut HostSource(&mut host), &views, &profiles).unwrap();
        let mut got: Vec<_> = drawn.iter().map(|((a, p), n)| (a.as_str(), p.as_str(), *n)).collect();
        got.sort();
        assert_eq!(got, [("main", "fg", 2), ("side", "eg", 1), ("side", "only", 1)], "'Only' belongs to the one alignment that has it; 'EG' of a lost view is ambiguous");
        assert_eq!(host.queries.get(), 2, "one page of each profile line layer");
        assert_eq!(drawn_profiles(&mut HostSource(&mut host), &views, &[]).unwrap().len(), 0);
        assert_eq!(host.queries.get(), 2, "no profiles, no read");
    }

    #[test]
    fn read_fills_every_column_and_a_failed_read_leaves_its_column_blank() {
        let mut host = CountingHost::new();
        host.add(tagged_line(draw::LAYER_ALIGN, &Tag::alignment("Main")));
        host.add(tagged_line(draw::LAYER_TOPO_BNDY, &Tag::surface("EG")));
        host.add(tagged_line(sview::LAYER_CORR_FEAT, &Tag::corridor("Main Road")));
        host.add(tagged_line(crate::pview::LAYER_PROF_FG, &Tag::profile("Main view", "FG")));
        let views = [ProfileView::new("Main view", "Main", [0.0, 0.0])];
        let d = read(
            &mut HostSource(&mut host),
            &["Main".into()],
            &views,
            &[profile("Main", "FG")],
            &[surface("EG", SurfaceStyle::default())],
            &[corridor("Main Road")],
            &CorridorStyles::default(),
        );
        assert_eq!(names(&d.alignments), ["Main"]);
        assert_eq!(d.profile_views("main", "FG"), 1);
        assert!(d.surface("eg") && d.corridor("MAIN ROAD"));
        assert_eq!(host.queries.get(), 5, "{:?}", host.layers.borrow());

        struct Failing;
        impl TagSource for Failing {
            fn tags_on(&mut self, _layer: &str) -> Result<Vec<Tag>, String> {
                Err("closed".into())
            }
        }
        let d = read(&mut Failing, &["Main".into()], &views, &[profile("Main", "FG")], &[surface("EG", SurfaceStyle::default())], &[corridor("Main Road")], &CorridorStyles::default());
        assert_eq!(d, Drawn::default());
    }
}
