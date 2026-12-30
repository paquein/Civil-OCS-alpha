// SPDX-License-Identifier: LGPL-2.1-or-later
// Part of the TIN surface module; see mod.rs.

use super::*;

/// A surface label (Civil 3D's Add Surface Labels), stored by plan
/// position; its value is recomputed from the surface whenever it is drawn.
/// Points are [northing, easting].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum SurfaceLabel {
    /// Spot elevation.
    Spot { at: [f64; 2] },
    /// One-point slope: the slope of the triangle there, downhill.
    Slope { at: [f64; 2] },
    /// Two-point slope: the average grade from `from` to `to`.
    Slope2 { from: [f64; 2], to: [f64; 2] },
}

/// How a stored surface was made, so it can be rebuilt (Civil 3D's
/// surface definition).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Definition {
    /// From the project's points: these groups (`"*"` for all), with
    /// breaklines (polylines of 3D points) and the build filters.
    Points {
        groups: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        breaklines: Vec<Breakline>,
        /// Contours (Civil 3D's contour data), added like breaklines.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        contours: Vec<ContourData>,
        /// Drawing objects (Civil 3D's Add Drawing Objects): their points
        /// join the data like the point groups'.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        objects: Vec<DrawingObjects>,
        #[serde(rename = "maxLength")]
        max_length: f64,
        #[serde(rename = "maxAngle")]
        max_angle: f64,
    },
    /// A finished triangulation, e.g. from a LandXML `Surface`.
    Tin,
    /// A corridor surface (Civil 3D's corridor surface, one per link code;
    /// Q5), rebuilt with the corridor. `code` names the link code it follows
    /// (None: the top, the link code `TOP`); see
    /// [`crate::corridor::code_surface`].
    Corridor {
        corridor: String,
        /// None: the top surface, as every corridor surface was before codes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
        /// The link codes its outer boundary follows (Civil 3D's corridor
        /// surface boundary from a code pair); None: the outermost links.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        boundary: Option<crate::corridor::CorridorBoundary>,
        /// Civil 3D's overhang correction; None: the surface as it was
        /// built before the option (overhangs and all).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        overhang: Option<crate::corridor::OverhangCorrection>,
    },
    /// A grading (RD_PAD): pad top and slopes to its ground surface;
    /// rebuilt with it.
    Grading { grading: String },
    /// A DEM grid (Civil 3D's grid surface): each cell two triangles,
    /// rebuilt from the grid kept here.
    Grid { grid: GridData },
    /// Civil 3D's grid volume surface: on each node, `comparison`'s
    /// elevation minus `base`'s ([`GridData::volume`]). A rebuild samples
    /// both surfaces again.
    GridVolume { base: String, comparison: String, grid: GridData },
    /// Civil 3D's TIN volume surface: the overlay of `base`'s and
    /// `comparison`'s triangles, each vertex's elevation the comparison's
    /// minus the base's ([`tin_volume_surface`]); the TIN is kept with the
    /// surface. A rebuild overlays both surfaces again.
    TinVolume { base: String, comparison: String },
}

impl Definition {
    /// The grid a `Grid` or `GridVolume` surface is built from.
    pub fn grid(&self) -> Option<&GridData> {
        match self {
            Definition::Grid { grid } | Definition::GridVolume { grid, .. } => Some(grid),
            _ => None,
        }
    }

    /// The (base, comparison) surfaces a volume surface (`GridVolume` or
    /// `TinVolume`) is built from.
    pub fn volume_sources(&self) -> Option<(&str, &str)> {
        match self {
            Definition::GridVolume { base, comparison, .. } | Definition::TinVolume { base, comparison } => Some((base, comparison)),
            _ => None,
        }
    }

    /// The same, to rename them.
    pub fn volume_sources_mut(&mut self) -> Option<[&mut String; 2]> {
        match self {
            Definition::GridVolume { base, comparison, .. } | Definition::TinVolume { base, comparison } => Some([base, comparison]),
            _ => None,
        }
    }

    /// Whether this is a volume surface (its elevations are depths:
    /// comparison minus base).
    pub fn is_volume(&self) -> bool {
        self.volume_sources().is_some()
    }

    /// Refuses comparing a surface with itself and a volume surface that
    /// is one of its own sources (names ignore case).
    fn check_volume_names(name: &str, base: &str, comparison: &str) -> Result<()> {
        if base.eq_ignore_ascii_case(comparison) {
            return err(format!("The base and comparison surfaces are both '{base}'; compare two different surfaces"));
        }
        if let Some(own) = [base, comparison].into_iter().find(|s| s.eq_ignore_ascii_case(name)) {
            return err(format!("Volume surface '{name}' can't be its own source ('{own}')"));
        }
        Ok(())
    }

    /// A `GridVolume` definition for surface `name`: `base_tin` and
    /// `comparison_tin` (the surfaces `base` and `comparison`) sampled on
    /// a `dx` × `dy` grid. Refuses comparing a surface with itself and a
    /// volume surface that is one of its own sources (names ignore case).
    pub fn grid_volume(name: &str, base: &str, comparison: &str, base_tin: &Tin, comparison_tin: &Tin, dx: f64, dy: f64) -> Result<Self> {
        Self::check_volume_names(name, base, comparison)?;
        let grid = GridData::volume(base_tin, comparison_tin, dx, dy)?;
        Ok(Definition::GridVolume { base: base.to_owned(), comparison: comparison.to_owned(), grid })
    }
}

/// How contour lines are coloured (RD_SURFSTYLE CONTOURCOLOR).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContourColor {
    /// The contour layer's colour.
    #[default]
    Layer,
    /// The elevation analysis range's colour at the contour's elevation.
    Range,
}

/// How a surface is drawn, like a Civil 3D surface style. Civil 3D's
/// metric default and Road both use 1 m minor and 5 m major contours.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SurfaceStyle {
    pub minor_interval: f64,
    pub major_interval: f64,
    pub contours: bool,
    pub triangles: bool,
    /// A point entity at each TIN vertex (RD_SURFSTYLE POINTS).
    pub points: bool,
    pub boundary: bool,
    /// Elevation labels on major contours.
    pub labels: bool,
    /// Elevation banding: fill each analysis range's clipped pieces with
    /// solid hatches instead of colouring whole triangles (RD_SURFSTYLE
    /// BANDS=on; only for an elevation analysis).
    pub bands: bool,
    /// Contour colour: the layer's, or the elevation analysis range's at
    /// the contour's elevation (RD_SURFSTYLE CONTOURCOLOR=range; only for
    /// an elevation analysis).
    pub contour_color: ContourColor,
    /// User-defined contours (Civil 3D's user contours): extra elevations
    /// drawn on their own layer whether regular contours are on or not
    /// (RD_SURFSTYLE USERCONTOURS); finite, sorted, no duplicates.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub user_contours: Vec<f64>,
    /// One downhill arrow per triangle at its centroid (RD_SURFSTYLE
    /// SLOPEARROWS); none on flat triangles.
    pub slope_arrows: bool,
    /// Length of those arrows in metres (RD_SURFSTYLE ARROWLEN); finite, > 0.
    pub arrow_length: f64,
    /// Watershed divides and outlets (RD_SURFSTYLE WATERSHEDS).
    pub watersheds: bool,
    /// Depth labels on a grid over a volume surface (RD_SURFSTYLE
    /// DEPTHLABELS): `C0.35` in cut, `F0.20` in fill. Only a volume
    /// surface draws them.
    pub depth_labels: bool,
    /// Their grid step in metres (RD_SURFSTYLE DEPTHGRID); `None` picks
    /// one from the surface's extent. Finite, > 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depth_grid: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub analysis: Option<Analysis>,
    /// Upper-left corner (northing, easting) of the drawn analysis legend
    /// table (RD_SURFLEGEND); drawn only while there is an analysis.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legend: Option<[f64; 2]>,
}

impl Default for SurfaceStyle {
    fn default() -> Self {
        Self {
            minor_interval: 1.0,
            major_interval: 5.0,
            contours: true,
            triangles: false,
            points: false,
            boundary: true,
            labels: true,
            bands: false,
            contour_color: ContourColor::Layer,
            user_contours: Vec::new(),
            slope_arrows: false,
            arrow_length: 5.0,
            watersheds: false,
            depth_labels: false,
            depth_grid: None,
            analysis: None,
            legend: None,
        }
    }
}

/// A surface as stored in the project (`surface/<name>.json`). A `Grid` or `GridVolume`
/// surface with no boundaries or edits is stored without its TIN, which
/// is built from the grid again on load (a 4M node TIN is hundreds of MB).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(try_from = "StoredSurface")]
pub struct SurfaceData {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desc: Option<String>,
    pub definition: Definition,
    #[serde(default)]
    pub style: SurfaceStyle,
    /// Edits in the order made, replayed after every rebuild (Civil 3D's
    /// surface definition edits). `tin` already has them applied.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<SurfaceEdit>,
    /// Boundaries in the order added, applied after the data and before
    /// the edits on every build (Civil 3D's default build order).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boundaries: Vec<Boundary>,
    /// For a surface with nothing to rebuild from (a `Tin` definition) that
    /// has boundaries: the TIN before boundaries and edits, so they can be
    /// re-applied to it rather than to an already clipped one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<Tin>,
    pub tin: Tin,
}

impl SurfaceData {
    /// Whether the TIN is left out of the file: rebuilt from the grid alone.
    fn tin_from_grid(&self) -> bool {
        self.definition.grid().is_some() && self.boundaries.is_empty() && self.edits.is_empty()
    }
}

/// `SurfaceData` as written: the same fields, `tin` left out when the grid
/// gives it.
#[derive(Serialize)]
struct StoredSurfaceRef<'a> {
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    desc: &'a Option<String>,
    definition: &'a Definition,
    style: &'a SurfaceStyle,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    edits: &'a [SurfaceEdit],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    boundaries: &'a [Boundary],
    #[serde(skip_serializing_if = "Option::is_none")]
    base: &'a Option<Tin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tin: Option<&'a Tin>,
}

impl Serialize for SurfaceData {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        StoredSurfaceRef {
            name: &self.name,
            desc: &self.desc,
            definition: &self.definition,
            style: &self.style,
            edits: &self.edits,
            boundaries: &self.boundaries,
            base: &self.base,
            tin: (!self.tin_from_grid()).then_some(&self.tin),
        }
        .serialize(s)
    }
}

/// `SurfaceData` as read: `tin` may be missing for a grid surface.
#[derive(Deserialize)]
struct StoredSurface {
    name: String,
    #[serde(default)]
    desc: Option<String>,
    definition: Definition,
    #[serde(default)]
    style: SurfaceStyle,
    #[serde(default)]
    edits: Vec<SurfaceEdit>,
    #[serde(default)]
    boundaries: Vec<Boundary>,
    #[serde(default)]
    base: Option<Tin>,
    #[serde(default)]
    tin: Option<Tin>,
}

impl TryFrom<StoredSurface> for SurfaceData {
    type Error = String;
    fn try_from(s: StoredSurface) -> std::result::Result<Self, String> {
        let tin = match (s.tin, &s.definition) {
            (Some(t), _) => t,
            (None, Definition::Grid { grid } | Definition::GridVolume { grid, .. }) => grid.to_tin().map_err(|e| format!("surface '{}': {e}", s.name))?,
            (None, _) => return Err("missing field `tin`".into()),
        };
        // A damaged file can name a vertex that isn't there (or hold a
        // coordinate that isn't finite); refuse it here so no draw, query
        // or volume can panic on it.
        tin.check().map_err(|e| format!("surface '{}': {e}", s.name))?;
        if let Some(base) = &s.base {
            base.check().map_err(|e| format!("surface '{}': base TIN: {e}", s.name))?;
        }
        Ok(Self { name: s.name, desc: s.desc, definition: s.definition, style: s.style, edits: s.edits, boundaries: s.boundaries, base: s.base, tin })
    }
}

impl SurfaceData {
    /// Build (or rebuild) from points, following a `Points` definition, or
    /// from the grid of a `Grid` or `GridVolume` one (as stored: a volume
    /// surface's sources are sampled again by [`Definition::grid_volume`]).
    /// Points without an elevation are left out. Breakline vertices join
    /// the points (Civil 3D adds them to the surface too).
    pub fn build(name: &str, definition: Definition, store: &crate::points::PointStore) -> Result<(Self, BuildReport, usize)> {
        if let Some(grid) = definition.grid() {
            let tin = grid.to_tin()?;
            return Ok((Self { name: name.to_string(), desc: None, definition, style: SurfaceStyle::default(), edits: Vec::new(), boundaries: Vec::new(), base: None, tin }, BuildReport::default(), 0));
        }
        if let Definition::TinVolume { base, comparison } = &definition {
            return err(format!("Surface '{name}' is the TIN volume '{base}' → '{comparison}'; it is rebuilt from those two surfaces, not from points"));
        }
        let Definition::Points { groups, breaklines, contours, objects, max_length, max_angle } = &definition else {
            return err("Only surfaces made from points can be rebuilt");
        };
        // A breakline that cannot constrain anything is a mistake in the
        // definition: say so instead of silently dropping it.
        for bl in breaklines {
            let points = bl.points();
            if points.len() < 2 {
                return err(format!("A {} breakline needs at least 2 vertices", bl.kind_name()));
            }
            if let Some(v) = points.iter().find(|v| !v.iter().all(|c| c.is_finite())) {
                return err(format!("A {} breakline has a point that is not finite: {v:?}", bl.kind_name()));
            }
        }
        let mut chosen: Vec<&crate::points::CogoPoint> = Vec::new();
        for g in groups {
            for p in store.select_stored(Some(g))? {
                if !chosen.iter().any(|q| q.number == p.number) {
                    chosen.push(p);
                }
            }
        }
        let no_z = chosen.iter().filter(|p| p.elevation.is_none()).count();
        let mut pts: Vec<(Point, f64)> = chosen.iter().filter_map(|p| Some((p.point(), p.elevation?))).collect();
        let mut lines = Vec::new();
        // Drawing objects' points are data; kept face and mesh edges are
        // constraints like breaklines.
        for o in objects {
            let start = pts.len();
            pts.extend(o.points.iter().map(|v| (Point::new(v[0], v[1]), v[2])));
            for &[a, b] in &o.edges {
                let (a, b) = (a as usize, b as usize);
                if a >= o.points.len() || b >= o.points.len() {
                    return err(format!("Drawing objects ({}): an edge names a point that isn't there", o.kind));
                }
                lines.push(vec![start + a, start + b]);
            }
        }
        // Standard and wall breaklines are data; proximity ones take their
        // z from the nearest data point, so they come after all the data.
        let push_line = |pts: &mut Vec<(Point, f64)>, lines: &mut Vec<Vec<usize>>, line: &[[f64; 3]]| {
            let start = pts.len();
            pts.extend(line.iter().map(|v| (Point::new(v[0], v[1]), v[2])));
            lines.push((start..pts.len()).collect());
        };
        for bl in breaklines {
            match bl {
                Breakline::Standard(line) | Breakline::Feature(super::boundary::FeatureBreakline { points: line, .. }) => push_line(&mut pts, &mut lines, line),
                Breakline::Typed(TypedBreakline { kind: BreaklineKind::Wall { height, side }, points }) => {
                    let (top, bottom) = wall_lines(points, *height, *side)?;
                    push_line(&mut pts, &mut lines, &top);
                    push_line(&mut pts, &mut lines, &bottom);
                }
                Breakline::Typed(_) => {}
            }
        }
        // Contour vertices become points and their segments constraints, as
        // Civil 3D does; remember which contour each vertex came from.
        let mut on_contour: std::collections::HashMap<(u64, u64), usize> = std::collections::HashMap::new();
        for (ci, c) in contours.iter().enumerate() {
            let v = c.vertices();
            let start = pts.len();
            for q in &v {
                on_contour.entry((q[0].to_bits(), q[1].to_bits())).or_insert(ci);
            }
            pts.extend(v.iter().map(|q| (Point::new(q[0], q[1]), q[2])));
            lines.push((start..pts.len()).collect());
        }
        let data = pts.len();
        for bl in breaklines {
            if let Breakline::Typed(TypedBreakline { kind: BreaklineKind::Proximity, points }) = bl {
                let line = proximity_line(points, &pts[..data])?;
                push_line(&mut pts, &mut lines, &line);
            }
        }
        let (mut tin, mut report) = Tin::build(&pts, &lines, *max_length, *max_angle)?;
        if !contours.is_empty() {
            // Vertex of the TIN → its contour, and the constrained edges.
            let key = |n: f64, e: f64| (n.to_bits(), e.to_bits());
            let index: std::collections::HashMap<(u64, u64), u32> = tin.vertices.iter().enumerate().map(|(i, v)| (key(v[0], v[1]), i as u32)).collect();
            let contour_of: Vec<Option<usize>> = tin.vertices.iter().map(|v| on_contour.get(&key(v[0], v[1])).copied()).collect();
            let mut fixed = std::collections::HashSet::new();
            for line in &lines {
                for w in line.windows(2) {
                    let (a, b) = (pts[w[0]].0, pts[w[1]].0);
                    if let (Some(&i), Some(&j)) = (index.get(&key(a.n, a.e)), index.get(&key(b.n, b.e))) {
                        fixed.insert((i.min(j), i.max(j)));
                    }
                }
            }
            let (swapped, left) = tin.swap_flat(&contour_of, &fixed);
            report.flat_swapped = swapped;
            report.flat = left;
        }
        // Non-destructive breaklines: edges along the line, shape unchanged.
        for bl in breaklines {
            if let Breakline::Typed(TypedBreakline { kind: BreaklineKind::NonDestructive, points }) = bl {
                tin.cut_along_open(&points.iter().map(|v| Point::new(v[0], v[1])).collect::<Vec<_>>());
            }
        }
        Ok((Self { name: name.to_owned(), desc: None, definition, style: SurfaceStyle::default(), edits: Vec::new(), boundaries: Vec::new(), base: None, tin }, report, no_z))
    }

    /// The point groups a surface is built from (`"*"` is all points);
    /// an error naming what it is built from when that isn't points.
    pub fn point_groups(&self) -> Result<&[String]> {
        match &self.definition {
            Definition::Points { groups, .. } => Ok(groups),
            Definition::Tin => err(format!("Surface '{}' was imported as a TIN; it has no point groups", self.name)),
            Definition::Corridor { corridor, code, .. } => {
                let what = match code {
                    Some(code) => format!("a surface of corridor '{corridor}' on link code '{code}'"),
                    None => format!("the top of corridor '{corridor}'"),
                };
                err(format!("Surface '{}' is {what}; it has no point groups", self.name))
            }
            Definition::Grading { grading } => err(format!("Surface '{}' is grading '{grading}'; it has no point groups", self.name)),
            Definition::Grid { .. } => err(format!("Surface '{}' is a DEM grid; it has no point groups", self.name)),
            Definition::GridVolume { base, comparison, .. } => err(format!("Surface '{}' is the grid volume '{base}' → '{comparison}'; it has no point groups", self.name)),
            Definition::TinVolume { base, comparison } => err(format!("Surface '{}' is the TIN volume '{base}' → '{comparison}'; it has no point groups", self.name)),
        }
    }

    /// Civil 3D's TIN volume surface `name`: `base_tin` and
    /// `comparison_tin` (the surfaces `base` and `comparison`) overlaid
    /// exactly ([`tin_volume_surface`]), with a `TinVolume` definition and
    /// the default style. Refuses comparing a surface with itself, a volume
    /// surface that is one of its own sources (names ignore case) and two
    /// surfaces that don't overlap.
    pub fn tin_volume(name: &str, base: &str, comparison: &str, base_tin: &Tin, comparison_tin: &Tin) -> Result<Self> {
        Definition::check_volume_names(name, base, comparison)?;
        let tin = tin_volume_surface(base_tin, comparison_tin)?;
        let definition = Definition::TinVolume { base: base.to_owned(), comparison: comparison.to_owned() };
        Ok(Self { name: name.to_string(), desc: None, definition, style: SurfaceStyle::default(), edits: Vec::new(), boundaries: Vec::new(), base: None, tin })
    }

    /// Add point groups to a points surface's definition (Road's Add
    /// Cluster, Civil 3D's Definition › Point Groups › Add). `"*"` is all
    /// points. Refuses an unknown group (listing the project's groups), a
    /// group the surface already has, and anything on a surface that
    /// already uses all points. Nothing changes on an error. Rebuild after.
    pub fn add_point_groups(&mut self, add: &[String], store: &crate::points::PointStore) -> Result<()> {
        let mut groups = self.point_groups()?.to_vec();
        for g in add {
            let g = g.trim();
            let canon = if g == "*" {
                "*".to_owned()
            } else {
                match store.group(g) {
                    Some(pg) => pg.name.clone(),
                    None => {
                        let known: Vec<&str> = store.groups.iter().map(|g| g.name.as_str()).collect();
                        return err(match known.is_empty() {
                            true => format!("no point group named '{g}' (the project has none; * is all points)"),
                            false => format!("no point group named '{g}' (groups: {}; * is all points)", known.join(", ")),
                        });
                    }
                }
            };
            if groups.iter().any(|x| x.eq_ignore_ascii_case(&canon)) {
                return err(format!("surface '{}' already has {}", self.name, group_text(&canon)));
            }
            if groups.iter().any(|x| x == "*") {
                return err(format!("surface '{}' already uses all points (*); remove * first to build it from groups", self.name));
            }
            groups.push(canon);
        }
        if let Definition::Points { groups: g, .. } = &mut self.definition {
            *g = groups;
        }
        Ok(())
    }

    /// Take a point group off a points surface's definition; returns its
    /// stored name. The last group can't go (a surface needs points).
    pub fn remove_point_group(&mut self, name: &str) -> Result<String> {
        let groups = self.point_groups()?;
        let Some(i) = groups.iter().position(|x| x.eq_ignore_ascii_case(name.trim())) else {
            return err(format!("surface '{}' has no group '{}' (it has: {})", self.name, name.trim(), groups.iter().map(|g| group_text(g)).collect::<Vec<_>>().join(", ")));
        };
        if groups.len() == 1 {
            return err(format!("{} is the only point group of surface '{}'; add another before removing it", group_text(&groups[0]), self.name));
        }
        let Definition::Points { groups, .. } = &mut self.definition else { unreachable!() };
        Ok(groups.remove(i))
    }

    /// Build a points surface again from `store` with its current
    /// definition, keeping its description, style, boundaries and edits
    /// (as `RD_SURFREBUILD`). Returns the new surface, the build report,
    /// the points left out for having no elevation, and warnings.
    pub fn rebuilt(&self, store: &crate::points::PointStore) -> Result<(Self, BuildReport, usize, Vec<String>)> {
        self.rebuilt_with(store, &no_surfaces)
    }

    /// As `rebuilt`, with `surfaces` giving the TINs that paste edits name.
    pub fn rebuilt_with(&self, store: &crate::points::PointStore, surfaces: SurfaceLookup) -> Result<(Self, BuildReport, usize, Vec<String>)> {
        let (mut s, rep, no_z) = Self::build(&self.name, self.definition.clone(), store)?;
        s.desc = self.desc.clone();
        s.style = self.style.clone();
        let warnings = s.finish_with(self.boundaries.clone(), self.edits.clone(), surfaces)?;
        Ok((s, rep, no_z, warnings))
    }

    /// Apply an edit and remember it.
    pub fn edit(&mut self, e: SurfaceEdit) -> Result<()> {
        self.edit_with(e, &no_surfaces)
    }

    /// As `edit`, with `surfaces` giving the TIN a paste edit names.
    pub fn edit_with(&mut self, e: SurfaceEdit, surfaces: SurfaceLookup) -> Result<()> {
        self.apply_edit(&e, surfaces)?;
        self.edits.push(e);
        Ok(())
    }

    /// Apply an edit to the TIN; a simplify, natural smooth or added line keeps the
    /// vertices and edges on this surface's breaklines and contours.
    fn apply_edit(&mut self, e: &SurfaceEdit, surfaces: SurfaceLookup) -> Result<()> {
        match e {
            SurfaceEdit::Simplify { max_dz, keep, region } => {
                let lines = self.constraint_lines();
                self.tin.simplify(*max_dz, *keep, region.as_deref(), &lines).map(|_| ())
            }
            SurfaceEdit::NaturalSmooth { method, region } => {
                let lines = self.constraint_lines();
                self.tin.smooth_natural(*method, region.as_deref(), &lines).map(|_| ())
            }
            SurfaceEdit::KrigeSmooth { method, region, variogram } => {
                let lines = self.constraint_lines();
                self.tin.smooth_krige(*method, region.as_deref(), &lines, variogram).map(|_| ())
            }
            SurfaceEdit::MinimizeFlat { .. } => self.minimize_flat(e).map(|_| ()),
            SurfaceEdit::AddLine { a, b } => {
                let lines = self.constraint_lines();
                self.tin.add_line(Point::new(a[0], a[1]), Point::new(b[0], b[1]), &lines).map(|_| ())
            }
            _ => self.tin.apply_with(e, surfaces),
        }
    }

    /// Apply a `SurfaceEdit::MinimizeFlat` to the TIN, with this surface's
    /// breaklines and contours (not recorded; `edit` does that).
    pub fn minimize_flat(&mut self, e: &SurfaceEdit) -> Result<FlatReport> {
        let SurfaceEdit::MinimizeFlat { fill_gaps, swap_edges, flat_tris, flat_edges } = *e else {
            return err("not a minimize-flat-areas edit");
        };
        let lines = self.constraint_lines();
        let contours: Vec<Vec<[f64; 3]>> = match &self.definition {
            Definition::Points { contours, .. } => contours.iter().map(|c| c.vertices()).collect(),
            _ => Vec::new(),
        };
        self.tin.minimize_flat(FlatOptions { fill_gaps, swap_edges, flat_tris, flat_edges }, &lines, &contours)
    }

    /// The definition's breaklines (a wall's top and foot) and contours, in
    /// plan: the lines a simplify must not remove vertices from.
    pub fn constraint_lines(&self) -> Vec<Vec<Point>> {
        let Definition::Points { breaklines, contours, .. } = &self.definition else {
            return Vec::new();
        };
        let plan = |l: &[[f64; 3]]| l.iter().map(|v| Point::new(v[0], v[1])).collect::<Vec<_>>();
        let mut out = Vec::new();
        for bl in breaklines {
            match bl {
                Breakline::Standard(line) | Breakline::Feature(super::boundary::FeatureBreakline { points: line, .. }) => out.push(plan(line)),
                Breakline::Typed(TypedBreakline { kind: BreaklineKind::Wall { height, side }, points }) => {
                    out.push(plan(points));
                    if let Ok((_, foot)) = wall_lines(points, *height, *side) {
                        out.push(plan(&foot));
                    }
                }
                Breakline::Typed(TypedBreakline { points, .. }) => out.push(plan(points)),
            }
        }
        out.extend(contours.iter().map(|c| plan(&c.vertices())));
        out
    }

    /// The surfaces this one pastes, as its edits name them, in order.
    pub fn pasted(&self) -> Vec<&str> {
        self.edits.iter().filter_map(|e| match e {
            SurfaceEdit::Paste { surface } => Some(surface.as_str()),
            _ => None,
        }).collect()
    }

    /// With `self.tin` freshly built from the data: apply `boundaries`, then
    /// replay `edits`, and keep both. A `Tin` definition with boundaries
    /// keeps its unclipped TIN in `base`. Returns warnings (several outer
    /// boundaries, edits dropped); fails when no triangle is left.
    pub fn finish(&mut self, boundaries: Vec<Boundary>, edits: Vec<SurfaceEdit>) -> Result<Vec<String>> {
        self.finish_with(boundaries, edits, &no_surfaces)
    }

    /// As `finish`, with `surfaces` giving the TINs that paste edits name.
    pub fn finish_with(&mut self, boundaries: Vec<Boundary>, edits: Vec<SurfaceEdit>, surfaces: SurfaceLookup) -> Result<Vec<String>> {
        self.base = (self.definition == Definition::Tin && !boundaries.is_empty()).then(|| self.tin.clone());
        let mut warnings = self.tin.apply_boundaries(&boundaries)?;
        self.boundaries = boundaries;
        self.edits.clear();
        warnings.extend(self.replay_with(edits, surfaces));
        Ok(warnings)
    }

    /// The TIN to re-apply boundaries and edits to, for a surface with
    /// nothing to rebuild from: its `base`, or its TIN if it has neither
    /// boundaries nor edits. `None` for an imported TIN that was edited
    /// before it had a base.
    pub fn base_tin(&self) -> Option<Tin> {
        match &self.base {
            Some(b) => Some(b.clone()),
            None => (self.edits.is_empty() && self.boundaries.is_empty()).then(|| self.tin.clone()),
        }
    }

    /// Replay `edits` on a freshly built TIN; edits that no longer apply
    /// are dropped and described in the returned warnings.
    pub fn replay(&mut self, edits: Vec<SurfaceEdit>) -> Vec<String> {
        self.replay_with(edits, &no_surfaces)
    }

    /// As `replay`, with `surfaces` giving the TINs that paste edits name.
    pub fn replay_with(&mut self, edits: Vec<SurfaceEdit>, surfaces: SurfaceLookup) -> Vec<String> {
        let mut warnings = Vec::new();
        for e in edits {
            match self.apply_edit(&e, surfaces) {
                Ok(()) => self.edits.push(e),
                Err(err) => warnings.push(format!("{e}: {err}, dropped")),
            }
        }
        warnings
    }
}

/// Names of the surfaces built from points that a point change touches:
/// those whose groups (or all points, `"*"`) hold one of the `changed`
/// numbers before or after, or whose groups' members differ between
/// `before` and `after` (a point moved in or out of a group, or a group's
/// rule changed). They aren't rebuilt: Civil 3D marks them out of date.
pub fn surfaces_using(before: &crate::points::PointStore, after: &crate::points::PointStore, changed: &[u32], surfaces: &[SurfaceData]) -> Vec<String> {
    let members = |store: &crate::points::PointStore, g: &str| -> Vec<u32> {
        if g == "*" {
            store.points.iter().map(|p| p.number).collect()
        } else {
            store.members_stored(g).unwrap_or_default()
        }
    };
    surfaces
        .iter()
        .filter(|s| match &s.definition {
            Definition::Points { groups, .. } => groups.iter().any(|g| {
                let (b, a) = (members(before, g), members(after, g));
                b != a || changed.iter().any(|n| b.contains(n) || a.contains(n))
            }),
            _ => false,
        })
        .map(|s| s.name.clone())
        .collect()
}

/// The TIN of the surface with a name (as it is now), for paste edits.
pub type SurfaceLookup<'a> = &'a dyn Fn(&str) -> Option<Tin>;

/// A lookup that knows no surfaces: a paste edit then fails.
pub fn no_surfaces(_: &str) -> Option<Tin> {
    None
}

/// Whether pasting `from` into `target` would make a loop: `from` is
/// `target`, or `from` pastes (through any chain of pastes) `target`.
/// `surfaces` are the project's surfaces.
pub fn paste_loop(target: &str, from: &str, surfaces: &[SurfaceData]) -> bool {
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let mut todo = vec![from.to_owned()];
    let mut seen: Vec<String> = Vec::new();
    while let Some(n) = todo.pop() {
        if same(&n, target) {
            return true;
        }
        if seen.iter().any(|s| same(s, &n)) {
            continue;
        }
        if let Some(s) = surfaces.iter().find(|s| same(&s.name, &n)) {
            todo.extend(s.pasted().into_iter().map(str::to_owned));
        }
        seen.push(n);
    }
    false
}

/// A point group as the user reads it: `*` is all points.
pub fn group_text(g: &str) -> String {
    if g == "*" { "all points (*)".into() } else { format!("group '{g}'") }
}

/// One edit to a TIN, by plan position (northing, easting) so it survives
/// rebuilds that renumber the vertices.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum SurfaceEdit {
    /// Insert a vertex inside the surface; the triangles round it are made
    /// Delaunay again.
    AddPoint { n: f64, e: f64, z: f64 },
    /// Remove the vertex nearest (n, e) in the triangle holding it, and fill
    /// the hole (left open when the vertex is on the boundary).
    DeletePoint { n: f64, e: f64 },
    /// Flip the edge nearest (n, e) in the triangle holding it to the
    /// quadrilateral's other diagonal.
    SwapEdge { n: f64, e: f64 },
    /// Remove the edge nearest (n, e) in the triangle holding it, with the
    /// triangles on both sides (Civil 3D's Delete Line).
    DeleteLine { n: f64, e: f64 },
    /// Smooth the elevations of the whole surface (Road's Smooth Terrain,
    /// Z only): see [`Tin::smooth`].
    Smooth { iterations: u32, lambda: f64 },
    /// Raise (or lower, `dz` < 0) the whole surface (Civil 3D's Raise/Lower
    /// Surface).
    Raise { dz: f64 },
    /// Set the elevation of the vertex nearest (n, e), which must be within
    /// [`SET_ELEV_REACH`] in plan (Civil 3D's Modify Point, elevation).
    SetElev { n: f64, e: f64, z: f64 },
    /// Remove every vertex inside the polygon (even-odd rule), each as
    /// `DeletePoint` does (Civil 3D's Delete Points, crossing polygon).
    DeleteInPolygon { poly: Vec<Point> },
    /// Paste another surface (by name) over this one: see [`Tin::paste`].
    /// The other surface's TIN is looked up when the edit is applied, as it
    /// is then.
    Paste { surface: String },
    /// Civil 3D's Simplify Surface (point removal): see [`Tin::simplify`].
    /// Vertices on the definition's breaklines and contours are kept.
    Simplify {
        #[serde(rename = "maxDz")]
        max_dz: f64,
        /// Stop when this percentage of the points (in `region`) is left.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep: Option<f64>,
        /// Only points inside this polygon may go.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region: Option<Vec<Point>>,
    },
    /// Civil 3D's Smooth Surface (natural neighbour): see
    /// [`Tin::smooth_natural`]. Breakline and contour edges are kept.
    NaturalSmooth {
        method: SmoothMethod,
        /// Only add points inside this polygon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region: Option<Vec<Point>>,
    },
    /// Civil 3D's Smooth Surface (kriging): see [`Tin::smooth_krige`].
    /// Breakline and contour edges are kept. The variogram is fitted to
    /// the surface's points each time the edit is applied; `variogram`
    /// holds only what the user fixed.
    KrigeSmooth {
        method: SmoothMethod,
        /// Only add points inside this polygon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region: Option<Vec<Point>>,
        #[serde(default, skip_serializing_if = "KrigeOptions::is_auto")]
        variogram: KrigeOptions,
    },
    /// Civil 3D's Minimize Flat Areas: see [`Tin::minimize_flat`].
    /// Breakline and contour edges are kept.
    MinimizeFlat {
        /// Join open-contour ends this far apart (m) or closer.
        #[serde(rename = "fillGaps", default, skip_serializing_if = "Option::is_none")]
        fill_gaps: Option<f64>,
        #[serde(rename = "swapEdges")]
        swap_edges: bool,
        #[serde(rename = "flatTris")]
        flat_tris: bool,
        #[serde(rename = "flatEdges")]
        flat_edges: bool,
    },
    /// Civil 3D's Add Line: make the line between the surface points
    /// nearest `a` and `b` (each within [`ADD_LINE_SNAP`], as [n, e]) an
    /// edge: see [`Tin::add_line`]. Breakline and contour edges are kept.
    AddLine { a: [f64; 2], b: [f64; 2] },
    /// Civil 3D's Delete Line, crossing polygon: remove every triangle with
    /// an edge inside or crossing the polygon, each as `DeleteLine` does.
    DeleteLinesInPolygon { poly: Vec<Point> },
}

/// How far in plan `SurfaceEdit::SetElev` looks for a vertex (m).
pub const SET_ELEV_REACH: f64 = 1.0;

impl std::fmt::Display for SurfaceEdit {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::AddPoint { n, e, z } => write!(f, "add point N {n:.3} E {e:.3} Z {z:.3}"),
            Self::DeletePoint { n, e } => write!(f, "delete point near N {n:.3} E {e:.3}"),
            Self::SwapEdge { n, e } => write!(f, "swap edge near N {n:.3} E {e:.3}"),
            Self::DeleteLine { n, e } => write!(f, "delete line near N {n:.3} E {e:.3}"),
            Self::Smooth { iterations, lambda } => write!(f, "smooth ({}, lambda {lambda})", crate::format::plural(*iterations, "iteration")),
            Self::Raise { dz } => write!(f, "raise by {dz:+.3}"),
            Self::SetElev { n, e, z } => write!(f, "set point near N {n:.3} E {e:.3} to Z {z:.3}"),
            Self::DeleteInPolygon { poly } => write!(f, "delete points inside a {}-vertex polygon", poly.len()),
            Self::Paste { surface } => write!(f, "paste surface '{surface}'"),
            Self::Simplify { max_dz, keep, region } => {
                write!(f, "simplify (max change {max_dz:.3} m")?;
                if let Some(k) = keep {
                    write!(f, ", keep {k}% of the points")?;
                }
                if let Some(r) = region {
                    write!(f, ", inside a {}-vertex polygon", r.len())?;
                }
                write!(f, ")")
            }
            Self::NaturalSmooth { method, region } => {
                match method {
                    SmoothMethod::Grid { dx, dy } => write!(f, "smooth (natural neighbour, grid {dx} × {dy} m")?,
                    SmoothMethod::Centroids => write!(f, "smooth (natural neighbour, triangle centroids")?,
                }
                if let Some(r) = region {
                    write!(f, ", inside a {}-vertex polygon", r.len())?;
                }
                write!(f, ")")
            }
            Self::KrigeSmooth { method, region, variogram } => {
                match method {
                    SmoothMethod::Grid { dx, dy } => write!(f, "smooth (kriging, grid {dx} × {dy} m")?,
                    SmoothMethod::Centroids => write!(f, "smooth (kriging, triangle centroids")?,
                }
                if let Some(r) = region {
                    write!(f, ", inside a {}-vertex polygon", r.len())?;
                }
                match variogram.model {
                    Some(m) => write!(f, ", {} variogram", m.name())?,
                    None => write!(f, ", fitted variogram")?,
                }
                for (what, v, unit) in [("range", variogram.range, "m"), ("sill", variogram.sill, "m²"), ("nugget", variogram.nugget, "m²")] {
                    if let Some(v) = v {
                        write!(f, ", {what} {v} {unit}")?;
                    }
                }
                write!(f, ")")
            }
            Self::MinimizeFlat { fill_gaps, swap_edges, flat_tris, flat_edges } => {
                let mut parts = Vec::new();
                if let Some(g) = fill_gaps {
                    parts.push(format!("fill contour gaps up to {g} m"));
                }
                for (on, what) in [(swap_edges, "swap edges"), (flat_tris, "add points to flat triangles"), (flat_edges, "add points to flat edges")] {
                    if *on {
                        parts.push(what.to_owned());
                    }
                }
                write!(f, "minimize flat areas ({})", parts.join(", "))
            }
            Self::AddLine { a, b } => write!(f, "add line N {:.3} E {:.3} to N {:.3} E {:.3}", a[0], a[1], b[0], b[1]),
            Self::DeleteLinesInPolygon { poly } => write!(f, "delete lines inside or crossing a {}-vertex polygon", poly.len()),
        }
    }
}
