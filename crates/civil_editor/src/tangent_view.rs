// SPDX-License-Identifier: GPL-3.0-only
//! The Rebuild as Tangent preview's state, without a window: the engine's
//! rebuild and corner report, the imported and rebuilt geometry as plan
//! strokes, the per-corner rule choices, and the save as a new alignment or
//! over the original. The window in [`crate::app`] draws this and forwards
//! its buttons; everything here is testable without one.

use civil_engine::alignment::warnings::{geometry_warnings, GeometryWarning};
use civil_engine::alignment::tangent_rebuild::{rebuild_as_tangent, BackToBack, TangentRebuild};
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::history::{self, Recorded};
use civil_engine::project::Project;
use civil_engine::save_review::SaveApplied;
use civil_engine::view::{element_strokes, ElementStroke};

/// The save's label in the project's version history.
pub const HISTORY_LABEL: &str = "Rebuild as Tangent";

/// One corner as the preview's table lists it. The engine sorts the report
/// by the chosen rule's shift, largest first; `index` keeps the station
/// order the switch is keyed by.
#[derive(Debug, Clone, PartialEq)]
pub struct CornerRow {
    /// 0-based corner index in station order.
    pub index: usize,
    /// The imported curve radii, `a/b/c`.
    pub old_radii: String,
    /// The one-curve rule's radii and shift, when it can build here.
    pub one_curve: Option<(String, f64)>,
    /// The kept-curves rule's radii and shift, when it can build here.
    pub kept_curves: Option<(String, f64)>,
    /// The rule this rebuild used.
    pub choice: BackToBack,
    /// Why the requested rule was not used, when it wasn't.
    pub note: Option<String>,
    /// The other rule, when the corner is back-to-back and both build.
    pub switch: Option<BackToBack>,
}

impl CornerRow {
    /// One monospace table row: number, old radii, each rule's radii and
    /// shift, then the rule used.
    pub fn text(&self) -> String {
        let rule = |value: &Option<(String, f64)>| {
            value.as_ref().map_or_else(|| "-".to_owned(), |(radii, shift)| format!("{radii} / {shift:.4} m"))
        };
        format!(
            "{:>3}  {:<27}  {:>29}  {:>31}  {:<11}",
            self.index + 1,
            self.old_radii,
            rule(&self.one_curve),
            rule(&self.kept_curves),
            rule_label(self.choice),
        )
    }
}

/// The table's column headings, padded like [`CornerRow::text`].
pub fn header() -> String {
    format!(
        "{:>3}  {:<27}  {:>29}  {:>31}  {:<11}",
        "#", "Old radii", "One curve: R / shift", "Kept curves: R / shift", "Rule"
    )
}

/// The table's name for a rule.
pub fn rule_label(rule: BackToBack) -> &'static str {
    match rule {
        BackToBack::OneCurve => "one curve",
        BackToBack::TwoCurves => "kept curves",
    }
}

/// A Rebuild as Tangent preview: the rebuild, the geometries it replaces and
/// produces, the rule chosen at each corner, and how to save it.
#[derive(Debug, Clone, PartialEq)]
pub struct Preview {
    /// The alignment's name as stored.
    original: String,
    /// The imported alignment the rebuild was made from.
    data: AlignmentData,
    /// One rule per corner, indexed in station order like
    /// [`TangentRebuild::corners`]' `index`.
    choices: Vec<BackToBack>,
    rebuild: TangentRebuild,
    old_strokes: Vec<ElementStroke>,
    new_strokes: Vec<ElementStroke>,
    /// What is odd about the rebuilt geometry; warns only.
    warnings: Vec<GeometryWarning>,
    /// The name to save the rebuild as, when not replacing.
    pub new_name: String,
    /// Save over the original alignment instead of a new one.
    pub replace: bool,
    /// Why the last save attempt did not write.
    pub error: Option<String>,
}

impl Preview {
    /// Build the preview for `data`. A refusal (a spiral, no reference
    /// lines) is returned as its reason and opens nothing.
    pub fn open(project: &Project, data: &AlignmentData) -> Result<Self, String> {
        let original = data.name.clone().unwrap_or_else(|| "Alignment".to_owned());
        let (rebuild, new) = build(data)?;
        let old = Alignment::new(data).map_err(|e| e.to_string())?;
        let new_name = free_name(project, &original);
        // Start from the rules the engine used, by corner in station order.
        let mut choices = vec![BackToBack::OneCurve; rebuild.corners.len()];
        for c in &rebuild.corners {
            choices[c.index] = c.choice;
        }
        Ok(Self {
            original,
            data: data.clone(),
            choices,
            rebuild,
            old_strokes: element_strokes(&old),
            new_strokes: element_strokes(&new),
            warnings: geometry_warnings(&new),
            new_name,
            replace: false,
            error: None,
        })
    }

    /// The rebuilt geometry's warnings, by station.
    pub fn warnings(&self) -> &[GeometryWarning] {
        &self.warnings
    }

    pub fn original_name(&self) -> &str {
        &self.original
    }

    pub fn old_strokes(&self) -> &[ElementStroke] {
        &self.old_strokes
    }

    pub fn new_strokes(&self) -> &[ElementStroke] {
        &self.new_strokes
    }

    /// How many corners the rebuild has.
    pub fn corner_count(&self) -> usize {
        self.rebuild.corners.len()
    }

    /// The largest shift over the alignment, in metres.
    pub fn largest_shift(&self) -> f64 {
        self.rebuild.largest_shift
    }

    /// Whether the imported alignment has station equations or design
    /// speeds, which describe the old geometry and are not carried into the
    /// rebuild. The preview says so rather than dropping them silently.
    pub fn drops_old_settings(&self) -> bool {
        !self.data.sta_equations.is_empty() || !self.data.design_speeds.is_empty()
    }

    /// The station-order number (1-based, as the table shows it) of the
    /// corner with the largest shift.
    pub fn largest_corner(&self) -> usize {
        self.rebuild.corners.first().map_or(1, |c| c.index + 1)
    }

    /// The table rows, largest shift first as the engine reports them.
    pub fn rows(&self) -> Vec<CornerRow> {
        self.rebuild
            .corners
            .iter()
            .map(|c| {
                let switch = (c.old_radii.len() > 1 && c.one_curve_radii.is_some() && c.kept_curve_radii.is_some())
                    .then_some(match c.choice {
                        BackToBack::OneCurve => BackToBack::TwoCurves,
                        BackToBack::TwoCurves => BackToBack::OneCurve,
                    });
                CornerRow {
                    index: c.index,
                    old_radii: radii(&c.old_radii),
                    one_curve: c.one_curve_radii.as_deref().zip(c.shift_one_curve).map(|(r, s)| (radii(r), s)),
                    kept_curves: c.kept_curve_radii.as_deref().zip(c.shift_kept_curves).map(|(r, s)| (radii(r), s)),
                    choice: c.choice,
                    note: c.note.clone(),
                    switch,
                }
            })
            .collect()
    }

    /// Rebuild with `choice` at corner `corner` (station order). On a
    /// refusal the previous choices and geometry are kept.
    pub fn set_choice(&mut self, corner: usize, choice: BackToBack) -> Result<(), String> {
        let Some(previous) = self.choices.get(corner).copied() else {
            return Err(format!("The rebuild has no corner {}", corner + 1));
        };
        if previous == choice {
            return Ok(());
        }
        self.choices[corner] = choice;
        match self.rebuild_now() {
            Ok(()) => Ok(()),
            Err(message) => {
                self.choices[corner] = previous;
                Err(message)
            }
        }
    }

    /// Rebuild from the current choices and refresh the new geometry.
    fn rebuild_now(&mut self) -> Result<(), String> {
        let rebuild = rebuild_as_tangent(&self.data, &self.choices).map_err(|e| e.to_string())?;
        let alignment = Alignment::new(&rebuild.data).map_err(|e| e.to_string())?;
        self.new_strokes = element_strokes(&alignment);
        self.warnings = geometry_warnings(&alignment);
        self.rebuild = rebuild;
        Ok(())
    }

    /// Save the rebuild: as a new alignment named `new_name`, or over the
    /// original when `replace` is set. Nothing is written on a refusal.
    pub fn save(&self, project: &Project) -> Result<Saved, String> {
        let (target, replaced) = if self.replace {
            (self.original.clone(), true)
        } else {
            let name = self.new_name.trim();
            if name.is_empty() {
                return Err("Type a name for the new alignment.".to_owned());
            }
            if name.eq_ignore_ascii_case(&self.original) {
                return Err(format!(
                    "'{name}' is this alignment's name; tick Replace to overwrite it, or type another name."
                ));
            }
            if project.alignment(name).is_ok() || project.alignment_path(name).exists() {
                return Err(format!("An alignment named '{name}' already exists; type another name."));
            }
            (name.to_owned(), false)
        };
        let mut data = self.rebuild.data.clone();
        data.name = Some(target.clone());
        let recorded = history::apply(project, &target, &data, HISTORY_LABEL)?;
        Ok(Saved { name: target, replaced, recorded })
    }
}

/// What [`Preview::save`] wrote.
#[derive(Debug)]
pub struct Saved {
    /// The name saved.
    pub name: String,
    /// Whether it replaced the original (as opposed to a new alignment).
    pub replaced: bool,
    pub recorded: Recorded<SaveApplied>,
}

/// Why a Rebuild as Tangent preview would not open for `data`, if it
/// wouldn't: the same checks [`Preview::open`] makes, without a project.
pub fn refusal(data: &AlignmentData) -> Option<String> {
    build(data).err()
}

/// The rebuild a preview starts from, with its geometry checked. The error
/// is the user-facing reason no preview can open.
fn build(data: &AlignmentData) -> Result<(TangentRebuild, Alignment), String> {
    let rebuild = rebuild_as_tangent(data, &[]).map_err(|e| e.to_string())?;
    let new = Alignment::new(&rebuild.data).map_err(|e| e.to_string())?;
    Ok((rebuild, new))
}

/// `radii` as the table shows them: three decimals, joined with `/`.
fn radii(values: &[f64]) -> String {
    if values.is_empty() {
        return "-".to_owned();
    }
    values.iter().map(|r| format!("{r:.3}")).collect::<Vec<_>>().join("/")
}

/// A free name for the rebuild, `<original> (Tangent)` or the first free
/// `<original> (Tangent N)`.
pub fn free_name(project: &Project, original: &str) -> String {
    // Stored names may carry a trailing space (imported files do); it would
    // become a double space before "(Tangent)".
    let original = original.trim();
    let first = format!("{original} (Tangent)");
    if free(project, &first) {
        return first;
    }
    for n in 2..1000 {
        let candidate = format!("{original} (Tangent {n})");
        if free(project, &candidate) {
            return candidate;
        }
    }
    first
}

fn free(project: &Project, name: &str) -> bool {
    project.alignment(name).is_err() && !project.alignment_path(name).exists()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use civil_engine::alignment::data::{CurveData, ElementData, LineData, Rotation, SpiralData};
    use civil_engine::history;
    use civil_engine::Point;

    fn p(n: f64, e: f64) -> Point {
        Point::new(n, e)
    }

    fn line(start: Point, end: Point) -> ElementData {
        ElementData::Line(LineData { name: None, desc: None, sta_start: None, start, end, length: None, dir: None })
    }

    /// A circular arc from `start` heading `dir`, turning `turn` radians in
    /// the (N, E) frame (positive is `Cw`), as the engine builds one.
    fn arc(start: Point, dir: f64, radius: f64, turn: f64) -> ElementData {
        let (rot, sign) = if turn > 0.0 { (Rotation::Cw, 1.0) } else { (Rotation::Ccw, -1.0) };
        let center = start.polar(dir + sign * std::f64::consts::FRAC_PI_2, radius);
        let (s, c) = turn.sin_cos();
        let v = Point::new(start.n - center.n, start.e - center.e);
        let end = Point::new(center.n + v.n * c - v.e * s, center.e + v.n * s + v.e * c);
        ElementData::Curve(CurveData {
            name: None,
            desc: None,
            sta_start: None,
            rot,
            start,
            center,
            end,
            pi: None,
            crv_type: None,
            length: None,
            delta: None,
            dir_start: None,
            dir_end: None,
            chord: None,
            tangent: None,
            mid_ord: None,
            external: None,
        })
    }

    fn chase(start: Point, dir: f64, radius: f64, turn: f64) -> (ElementData, Point, f64) {
        let e = arc(start, dir, radius, turn);
        let end = match &e {
            ElementData::Curve(c) => c.end,
            _ => unreachable!(),
        };
        (e, end, dir + turn)
    }

    /// A 60° R10 curve followed by a 30° R20 curve between two long lines:
    /// one back-to-back corner where both rules build.
    fn compound(name: &str) -> AlignmentData {
        let (c1, e1, d1) = chase(p(0.0, 0.0), std::f64::consts::FRAC_PI_2, 10.0, -std::f64::consts::FRAC_PI_3);
        let (c2, e2, _) = chase(e1, d1, 20.0, -std::f64::consts::FRAC_PI_6);
        AlignmentData {
            name: Some(name.into()),
            coord_geom: vec![line(p(0.0, -100.0), p(0.0, 0.0)), c1, c2, line(e2, p(e2.n + 200.0, e2.e))],
            ..Default::default()
        }
    }

    fn spiral_data() -> AlignmentData {
        let s = ElementData::Spiral(SpiralData {
            name: None,
            desc: None,
            sta_start: None,
            spi_type: None,
            rot: Rotation::Cw,
            start: p(0.0, 0.0),
            pi: p(10.0, 10.0),
            end: p(20.0, 20.0),
            length: 20.0,
            radius_start: f64::INFINITY,
            radius_end: 30.0,
            theta: None,
            total_x: None,
            total_y: None,
            tan_long: None,
            tan_short: None,
            dir_start: None,
            dir_end: None,
            constant: None,
            chord: None,
        });
        AlignmentData {
            name: Some("Spiral".into()),
            coord_geom: vec![line(p(0.0, -100.0), p(0.0, 0.0)), s, line(p(20.0, 20.0), p(20.0, 120.0))],
            ..Default::default()
        }
    }

    fn temp(tag: &str) -> Project {
        let root = civil_engine::test_support::TempDir::new(&format!("editor-tangent-{tag}"));
        Project::new("P", root.path())
    }

    fn tree(dir: &std::path::Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for entry in std::fs::read_dir(&d).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    out.push((path.clone(), std::fs::read(&path).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn the_preview_lists_both_rules_and_switches_at_a_back_to_back_corner() {
        let project = temp("rows");
        let data = compound("Main");
        let mut preview = Preview::open(&project, &data).expect("the compound corner rebuilds");
        assert_eq!(preview.corner_count(), 1);
        assert_eq!(preview.largest_corner(), 1);

        let rows = preview.rows();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.old_radii, "10.000/20.000");
        assert_eq!(row.choice, BackToBack::TwoCurves, "back-to-back curves are kept by default");
        assert_eq!(row.switch, Some(BackToBack::OneCurve));
        let (one_radii, one_shift) = row.one_curve.clone().expect("the one-curve rule builds");
        let (kept_radii, kept_shift) = row.kept_curves.clone().expect("the kept-curves rule builds");
        assert_eq!(one_radii, "10.000");
        assert_eq!(kept_radii, "10.000/20.000");
        assert!(one_shift > kept_shift, "collapsing the pair moves it: {one_shift} vs {kept_shift}");
        assert!((preview.largest_shift() - kept_shift).abs() < 1e-12);
        assert_eq!(preview.new_strokes().len(), 4, "line, two curves, line");

        // Two curves with no tangent between are warned about, and a clean
        // one-curve corner is not.
        assert!(preview.warnings().iter().any(|w| matches!(w.kind, civil_engine::alignment::warnings::WarningKind::NoTangentBetween)), "{:?}", preview.warnings());

        // The tick replaces the pair with one curve.
        preview.set_choice(0, BackToBack::OneCurve).expect("one curve builds");
        let rows = preview.rows();
        assert_eq!(rows[0].choice, BackToBack::OneCurve);
        assert_eq!(rows[0].switch, Some(BackToBack::TwoCurves));
        assert!((preview.largest_shift() - one_shift).abs() < 1e-12);
        assert_eq!(preview.new_strokes().len(), 3, "line, one curve, line");
        assert!(preview.warnings().is_empty(), "{:?}", preview.warnings());
        // The imported geometry is unchanged by the switch.
        assert!(preview.old_strokes().iter().all(|s| !s.points.is_empty()));

        // Back to the kept curves: the same numbers as the first build.
        preview.set_choice(0, BackToBack::TwoCurves).expect("the pair is kept again");
        assert_eq!(preview.rows()[0].choice, BackToBack::TwoCurves);
        assert!((preview.largest_shift() - kept_shift).abs() < 1e-12);
    }

    #[test]
    fn saving_as_a_new_alignment_leaves_the_original_byte_identical_and_records_history() {
        let project = temp("new");
        let data = compound("Main");
        project.save_alignment(&data).unwrap();
        let original_path = project.alignment_path("Main");
        let before = std::fs::read(&original_path).unwrap();

        let preview = Preview::open(&project, &data).expect("the rebuild builds");
        assert_eq!(preview.new_name, "Main (Tangent)", "a free name is offered");
        let saved = preview.save(&project).expect("the new alignment saves");
        assert_eq!(saved.name, "Main (Tangent)");
        assert!(!saved.replaced);
        assert_eq!(std::fs::read(&original_path).unwrap(), before, "the original file was rewritten");

        let written = project.alignment("Main (Tangent)").expect("the new alignment is in the project");
        assert_eq!(written.name.as_deref(), Some("Main (Tangent)"));
        // The rebuild keeps both curves, made tangent: line, two curves, line.
        assert_eq!(written.coord_geom.len(), 4);

        // The save is version history, with the new file recorded as absent
        // so a Restore would remove it.
        let saves = history::saves(&project);
        assert_eq!(saves.len(), 1);
        assert_eq!(saves[0].label, HISTORY_LABEL);
        assert!(
            saves[0].files.len() == 1 && saves[0].files[0].path.contains("Tangent") && !saves[0].files[0].existed,
            "the new file is the only one, recorded as created: {:?}",
            saves[0].files
        );
    }

    #[test]
    fn replacing_saves_over_the_original_and_records_the_previous_version() {
        let project = temp("replace");
        let data = compound("Main");
        project.save_alignment(&data).unwrap();
        let mut preview = Preview::open(&project, &data).expect("the rebuild builds");
        preview.replace = true;
        let saved = preview.save(&project).expect("the replacement saves");
        assert_eq!(saved.name, "Main");
        assert!(saved.replaced);

        let written = project.alignment("Main").expect("the alignment is still there");
        assert_eq!(written.coord_geom.len(), 4, "it now holds the tangent rebuild");
        let saves = history::saves(&project);
        assert_eq!(saves.len(), 1);
        assert_eq!(saves[0].label, HISTORY_LABEL);
        assert!(saves[0].files.iter().any(|f| f.path.ends_with("Main.json") && f.existed));
    }

    #[test]
    fn a_taken_name_is_refused_and_writes_nothing() {
        let project = temp("taken");
        let data = compound("Main");
        project.save_alignment(&data).unwrap();
        let other = compound("Taken");
        project.save_alignment(&other).unwrap();
        let before = tree(&project.dir);

        let mut preview = Preview::open(&project, &data).expect("the rebuild builds");
        preview.new_name = "Taken".into();
        let error = preview.save(&project).expect_err("the name is in use");
        assert!(error.contains("already exists"), "{error}");
        assert_eq!(tree(&project.dir), before, "the refusal wrote something");
    }

    #[test]
    fn the_original_name_needs_replace() {
        let project = temp("same-name");
        let data = compound("Main");
        project.save_alignment(&data).unwrap();
        let before = tree(&project.dir);

        let mut preview = Preview::open(&project, &data).expect("the rebuild builds");
        preview.new_name = "main".into();
        let error = preview.save(&project).expect_err("the original's name is not a new name");
        assert!(error.contains("Replace"), "{error}");
        assert_eq!(tree(&project.dir), before);
    }

    #[test]
    fn a_spiral_refusal_opens_no_preview() {
        let project = temp("spiral");
        let error = Preview::open(&project, &spiral_data()).expect_err("a spiral is refused");
        assert!(error.contains("spiral"), "{error}");
    }

    #[test]
    fn free_names_skip_names_already_in_the_project() {
        let project = temp("free-name");
        let data = compound("Main");
        project.save_alignment(&data).unwrap();
        let taken = compound("Main (Tangent)");
        project.save_alignment(&taken).unwrap();
        assert_eq!(free_name(&project, "Main"), "Main (Tangent 2)");
        assert_eq!(free_name(&project, "Other"), "Other (Tangent)");
        // An imported name's trailing space does not become a double space.
        assert_eq!(free_name(&project, "Other "), "Other (Tangent)");
    }
}
