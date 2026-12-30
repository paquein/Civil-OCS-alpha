// SPDX-License-Identifier: GPL-3.0-or-later
//! The calculator's files and outputs: saved calculations in the project's
//! `hydraulics/calcs/<name>.json`, the report (CSV and a printable HTML
//! page with the section drawing and the chart as inline SVG), the copied
//! text, an irregular section sampled from a project cross section, and
//! the one-row summary the Report Creator's `Hydraulic calcs` source lists.

use std::path::{Path, PathBuf};

use super::calc::{compute, Calc, CalcKind, Chart, Drawing, Output, Style, XsSource};
use crate::report::{fixed, html_escape, Cell, ColKind, Report};

// ── Files ───────────────────────────────────────────────────────────────

/// `<project>/hydraulics/calcs`.
pub fn calcs_dir(project: &Path) -> PathBuf {
    project.join("hydraulics").join("calcs")
}

fn calc_path(project: &Path, name: &str) -> PathBuf {
    calcs_dir(project).join(format!("{}.json", crate::names::file_stem(name.trim())))
}

/// The saved calculations' names (file stems), sorted ignoring case.
pub fn calc_names(project: &Path) -> Vec<String> {
    let mut out: Vec<String> = crate::names::sorted_paths(&calcs_dir(project))
        .into_iter()
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| p.file_stem()?.to_str().map(str::to_owned))
        .collect();
    out.sort_by_key(|n| n.to_lowercase());
    out
}

/// A name a calculation file can take: not empty, and the same after the
/// file-name clean-up (so it reads back as typed).
pub fn check_calc_name(name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("Give the calculation a name".into());
    }
    if crate::names::file_stem(n) != n {
        return Err(format!("'{n}': a calculation name may hold {}", crate::names::STEM_RULE));
    }
    Ok(n.to_owned())
}

/// The calculation `name` (case ignored, `_` as a space), with its real name.
pub fn load_calc(project: &Path, name: &str) -> Result<(String, Calc), String> {
    let names = calc_names(project);
    let i = crate::names::find_named(&names, name.trim()).ok_or_else(|| {
        if names.is_empty() {
            format!("No hydraulics calculation '{}': the project has none saved yet (RD_HYDROCALC makes them)", name.trim())
        } else {
            format!("No hydraulics calculation '{}' ({})", name.trim(), names.join(", "))
        }
    })?;
    let path = calc_path(project, &names[i]);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let c = Calc::from_json(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((names[i].clone(), c))
}

/// Write `c` as calculation `name` (replacing its own file).
pub fn save_calc(project: &Path, name: &str, c: &Calc) -> Result<PathBuf, String> {
    let n = check_calc_name(name)?;
    let dir = calcs_dir(project);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    let path = calc_path(project, &n);
    crate::project::write_atomic(&path, c.to_json())?;
    Ok(path)
}

/// Move calculation `name` to `hydraulics/calcs/deleted/`.
pub fn delete_calc(project: &Path, name: &str) -> Result<PathBuf, String> {
    let bin = calcs_dir(project).join("deleted");
    std::fs::create_dir_all(&bin).map_err(|e| format!("Cannot create {}: {e}", bin.display()))?;
    let src = calc_path(project, name);
    let dst = bin.join(src.file_name().unwrap_or_default());
    crate::history::rename(&src, &dst).map_err(|e| format!("Cannot move {}: {e}", src.display()))?;
    Ok(dst)
}

/// `base`, or `base 2`, `base 3`… whichever no calculation has.
pub fn free_calc_name(project: &Path, base: &str) -> String {
    let names = calc_names(project);
    let taken = |n: &str| names.iter().any(|x| x.eq_ignore_ascii_case(n));
    if !taken(base) {
        return base.to_owned();
    }
    (2..).map(|k| format!("{base} {k}")).find(|n| !taken(n)).expect("a free name")
}

// ── A project cross section ─────────────────────────────────────────────

/// A displayed station as `0+000.00`.
pub fn station_text(s: f64) -> String {
    crate::format::format_station(s, 2)
}

/// The ground along a project sample line, as an irregular section's
/// (offset, elevation) points: the line of group `xs.group` on alignment
/// `xs.alignment` nearest `xs.station`, cut on surface `xs.surface`.
/// Returns the points and the line's real station. Where the surface has
/// gaps under the line, the longest run is taken.
pub fn sample_cross_section(p: &crate::project::Project, xs: &XsSource) -> Result<(Vec<[f64; 2]>, f64), String> {
    let data = p.alignment(&xs.alignment)?;
    let a = crate::alignment::Alignment::new(&data).map_err(|e| format!("{}: {e}", xs.alignment))?;
    let real = data.name.clone().unwrap_or_default();
    let groups = p.sample_groups(&real);
    let names: Vec<&str> = groups.iter().map(|g| g.name.as_str()).collect();
    let g = crate::names::find_named(&names, &xs.group)
        .map(|i| &groups[i])
        .ok_or_else(|| format!("'{real}' has no sample line group '{}' ({})", xs.group, if names.is_empty() { "none: RD_SAMPLELINES makes them".into() } else { names.join(", ") }))?;
    let lines = g.lines(&a).map_err(|e| e.to_string())?;
    let line = lines
        .iter()
        .min_by(|x, y| (x.station - xs.station).abs().total_cmp(&(y.station - xs.station).abs()))
        .ok_or_else(|| format!("Sample line group '{}' has no lines", g.name))?;
    let surfaces = p.surfaces();
    let snames: Vec<&str> = surfaces.iter().map(|s| s.name.as_str()).collect();
    let si = crate::names::find_named(&snames, &xs.surface).ok_or_else(|| format!("No surface '{}' in the project ({})", xs.surface, snames.join(", ")))?;
    let idx = crate::surface::TinIndex::new(&surfaces[si].tin);
    let runs = line.section(&idx);
    let run = runs.into_iter().max_by_key(|r| r.len()).filter(|r| r.len() >= 3).ok_or_else(|| {
        format!("Surface '{}' does not cover the sample line at {} (fewer than three points)", surfaces[si].name, station_text(line.station))
    })?;
    Ok((run.into_iter().map(|(o, z)| [o, z]).collect(), line.station))
}

// ── Text, report, SVG ───────────────────────────────────────────────────

/// The input lines of a calculation: (label, value, unit).
pub fn input_lines(c: &Calc) -> Vec<(String, String, String)> {
    let mut v = vec![("Calculation".to_owned(), c.kind.label().to_owned(), String::new())];
    match c.kind {
        CalcKind::Design => v.push(("Design".into(), c.design.label().into(), String::new())),
        CalcKind::Gvf => v.push(("Method".into(), c.method.label().into(), String::new())),
        CalcKind::Transition => v.push(("Transition type".into(), c.transition.label().into(), String::new())),
        CalcKind::Culvert => v.push(("Inlet".into(), c.inlet.label().into(), String::new())),
        CalcKind::Weir => {
            v.push(("Weir".into(), c.weir_kind.label().into(), String::new()));
            v.push(("Computes".into(), c.weir_mode.label().into(), String::new()));
        }
        _ => {}
    }
    v.push(("Section".into(), c.section_text(), String::new()));
    for i in c.inputs() {
        let text = match c.get(i) {
            Some(x) => super::calc::trim_num(x),
            None => format!("({})", i.blank_hint()),
        };
        v.push((c.input_label(i).to_owned(), text, i.unit().to_owned()));
    }
    v
}

/// The calculation and its results as tab-separated text (Copy results).
pub fn results_text(name: &str, c: &Calc, out: &Result<Output, String>) -> String {
    let mut s = format!("Hydraulics calculation\t{name}\n");
    for (l, v, u) in input_lines(c) {
        s.push_str(&format!("{l}\t{v}\t{u}\n"));
    }
    s.push('\n');
    match out {
        Ok(o) => {
            for r in &o.rows {
                s.push_str(&format!("{} {}\t{}\t{}\n", r.label, r.symbol, r.text(), r.unit));
            }
            if let Some(t) = &o.table {
                s.push('\n');
                s.push_str(&t.columns.iter().map(|c| if c.1.is_empty() { c.0.clone() } else { format!("{} ({})", c.0, c.1) }).collect::<Vec<_>>().join("\t"));
                s.push('\n');
                for row in &t.rows {
                    s.push_str(&row.iter().zip(&t.columns).map(|(v, c)| fixed(*v, c.2)).collect::<Vec<_>>().join("\t"));
                    s.push('\n');
                }
            }
            for n in &o.notes {
                s.push_str(&format!("{n}\n"));
            }
        }
        Err(e) => s.push_str(&format!("No result: {e}\n")),
    }
    s
}

/// The report: the inputs and the results as Item, Symbol, Value, Unit.
pub fn report(project: &str, name: &str, c: &Calc, out: &Output) -> Report {
    let mut r = Report::new(&format!("Hydraulics - {name}"))
        .header("Project", project)
        .header("Calculation", c.kind.label())
        .header("Section", c.section_text())
        .header("Date", crate::report::today())
        .col("Item", ColKind::Text)
        .col("Symbol", ColKind::Text)
        .col("Value", ColKind::Text)
        .col("Unit", ColKind::Text);
    r.group("Inputs");
    for (l, v, u) in input_lines(c) {
        r.row(vec![l.into(), Cell::Empty, v.into(), u.into()]);
    }
    r.group("Results");
    for row in &out.rows {
        r.row(vec![row.label.clone().into(), row.symbol.clone().into(), row.text().into(), row.unit.clone().into()]);
    }
    for n in &out.notes {
        r.note(n.clone());
    }
    if !c.notes.trim().is_empty() {
        r.note(c.notes.trim().to_owned());
    }
    r
}

/// The GVF profile as its own report (its own columns).
pub fn table_report(name: &str, out: &Output) -> Option<Report> {
    let t = out.table.as_ref()?;
    let mut r = Report::new(&format!("Hydraulics - {name} - profile"));
    for (h, u, d) in &t.columns {
        r = r.col(h, ColKind::num(*d, u));
    }
    for row in &t.rows {
        r.row(row.iter().map(|v| Cell::from(*v)).collect());
    }
    Some(r)
}

/// The CSV file: the report, then the profile table after a blank line.
pub fn to_csv(project: &str, name: &str, c: &Calc, out: &Output) -> String {
    let mut s = report(project, name, c, out).to_csv();
    if let Some(t) = table_report(name, out) {
        s.push('\n');
        s.push_str(&t.to_csv());
    }
    s
}

/// The HTML page: the report, the section drawing and the chart as inline
/// SVG, then the profile table.
pub fn to_html(project: &str, name: &str, c: &Calc, out: &Output) -> String {
    let mut h = report(project, name, c, out).to_html();
    let mut extra = String::new();
    if let Some(d) = &out.drawing {
        extra.push_str("<h2>Section</h2>\n");
        extra.push_str(&section_svg(d));
    }
    if let Some(ch) = &out.chart {
        extra.push_str(&format!("<h2>{}</h2>\n", html_escape(&ch.title)));
        extra.push_str(&chart_svg(ch));
    }
    if let Some(t) = table_report(name, out) {
        let page = t.to_html();
        if let Some(start) = page.find("<table class=\"data\">") {
            if let Some(len) = page[start..].find("</table>") {
                extra.push_str("<h2>Profile</h2>\n");
                extra.push_str(&page[start..start + len + "</table>".len()]);
                extra.push('\n');
            }
        }
    }
    match h.find("<p class=\"foot\">") {
        Some(at) => h.insert_str(at, &extra),
        None => h.push_str(&extra),
    }
    h
}

/// Plot frame: maps data (x, y) into an SVG box, y up.
struct Frame {
    b: [f64; 4],
    x0: f64,
    y0: f64,
    w: f64,
    h: f64,
}

impl Frame {
    fn new(mut b: [f64; 4], x0: f64, y0: f64, w: f64, h: f64, equal: bool) -> Self {
        if b[1] - b[0] < 1e-9 {
            b[0] -= 0.5;
            b[1] += 0.5;
        }
        if b[3] - b[2] < 1e-9 {
            b[2] -= 0.5;
            b[3] += 0.5;
        }
        let (px, py) = ((b[1] - b[0]) * 0.05, (b[3] - b[2]) * 0.05);
        let mut b = [b[0] - px, b[1] + px, b[2] - py, b[3] + py];
        if equal {
            // One scale both ways, centred.
            let s = ((b[1] - b[0]) / w).max((b[3] - b[2]) / h);
            let (cx, cy) = ((b[0] + b[1]) / 2.0, (b[2] + b[3]) / 2.0);
            b = [cx - s * w / 2.0, cx + s * w / 2.0, cy - s * h / 2.0, cy + s * h / 2.0];
        }
        Frame { b, x0, y0, w, h }
    }
    fn x(&self, x: f64) -> f64 {
        self.x0 + (x - self.b[0]) / (self.b[1] - self.b[0]) * self.w
    }
    fn y(&self, y: f64) -> f64 {
        self.y0 + self.h - (y - self.b[2]) / (self.b[3] - self.b[2]) * self.h
    }
    fn pts(&self, p: &[[f64; 2]]) -> String {
        p.iter().map(|q| format!("{:.1},{:.1}", self.x(q[0]), self.y(q[1]))).collect::<Vec<_>>().join(" ")
    }
}

/// Colours of the series, in order (water blue first).
const COLORS: [&str; 6] = ["#1f6fb2", "#c0392b", "#2e8b57", "#8e44ad", "#d35400", "#555555"];

/// The section drawing as SVG: the outline, the water shaded, the water
/// line, and each depth line labelled.
pub fn section_svg(d: &Drawing) -> String {
    let (w, h) = (480.0, 260.0);
    let mut b = [f64::INFINITY, f64::NEG_INFINITY, 0.0_f64, f64::NEG_INFINITY];
    for p in &d.outline {
        b = [b[0].min(p[0]), b[1].max(p[0]), b[2].min(p[1]), b[3].max(p[1])];
    }
    if !b[0].is_finite() {
        return String::new();
    }
    let f = Frame::new(b, 50.0, 10.0, w - 70.0, h - 30.0, true);
    let mut s = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" font-family=\"sans-serif\" font-size=\"11\">\n");
    if let Some(y) = d.water {
        for run in d.wet_runs(y) {
            let mut poly = run.clone();
            poly.extend(run.iter().rev().map(|p| [p[0], y]));
            s.push_str(&format!("<polygon points=\"{}\" fill=\"#9cc9ee\" stroke=\"none\"/>\n", f.pts(&poly)));
        }
        for [a, bx] in d.water_lines(y) {
            s.push_str(&format!("<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"#1f6fb2\" stroke-width=\"1.5\"/>\n", f.x(a), f.y(y), f.x(bx), f.y(y)));
        }
    }
    s.push_str(&format!("<polyline points=\"{}\" fill=\"none\" stroke=\"#333\" stroke-width=\"2\"/>\n", f.pts(&d.outline)));
    for (k, (name, y)) in d.marks.iter().enumerate() {
        let c = COLORS[(k + 1) % COLORS.len()];
        let (xa, xb) = (f.x(b[0]), f.x(b[1]));
        s.push_str(&format!(
            "<line x1=\"{xa:.1}\" y1=\"{yy:.1}\" x2=\"{xb:.1}\" y2=\"{yy:.1}\" stroke=\"{c}\" stroke-dasharray=\"5,3\"/>\n<text x=\"{tx:.1}\" y=\"{ty:.1}\" fill=\"{c}\" text-anchor=\"end\">{n} = {v}</text>\n",
            yy = f.y(*y),
            tx = f.x0 - 4.0,
            ty = f.y(*y) - 2.0,
            n = html_escape(name),
            v = fixed(*y, 3),
        ));
    }
    s.push_str("</svg>\n");
    s
}

/// A chart as SVG: axes with end values, the series, a legend.
pub fn chart_svg(ch: &Chart) -> String {
    let (w, h) = (520.0, 300.0);
    let Some(b) = ch.bounds() else { return String::new() };
    let f = Frame::new(b, 60.0, 12.0, w - 180.0, h - 50.0, false);
    let mut s = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" font-family=\"sans-serif\" font-size=\"11\">\n");
    let (l, r, t, bo) = (f.x0, f.x0 + f.w, f.y0, f.y0 + f.h);
    s.push_str(&format!("<rect x=\"{l}\" y=\"{t}\" width=\"{}\" height=\"{}\" fill=\"none\" stroke=\"#999\"/>\n", f.w, f.h));
    s.push_str(&format!("<text x=\"{l}\" y=\"{:.1}\">{}</text><text x=\"{r}\" y=\"{:.1}\" text-anchor=\"end\">{}</text>\n", bo + 14.0, fixed(f.b[0], 2), bo + 14.0, fixed(f.b[1], 2)));
    s.push_str(&format!("<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\">{}</text><text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\">{}</text>\n", l - 4.0, bo, fixed(f.b[2], 2), l - 4.0, t + 10.0, fixed(f.b[3], 2)));
    s.push_str(&format!("<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\">{}</text>\n", (l + r) / 2.0, bo + 30.0, html_escape(&ch.x_label)));
    s.push_str(&format!("<text x=\"14\" y=\"{:.1}\" transform=\"rotate(-90 14 {:.1})\" text-anchor=\"middle\">{}</text>\n", (t + bo) / 2.0, (t + bo) / 2.0, html_escape(&ch.y_label)));
    for (k, se) in ch.series.iter().enumerate() {
        let c = COLORS[k % COLORS.len()];
        match se.style {
            Style::Line => s.push_str(&format!("<polyline points=\"{}\" fill=\"none\" stroke=\"{c}\" stroke-width=\"2\"/>\n", f.pts(&se.points))),
            Style::Dashed => s.push_str(&format!("<polyline points=\"{}\" fill=\"none\" stroke=\"{c}\" stroke-dasharray=\"5,3\"/>\n", f.pts(&se.points))),
            Style::Points => {
                for p in &se.points {
                    s.push_str(&format!("<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"4\" fill=\"{c}\"/>\n", f.x(p[0]), f.y(p[1])));
                }
            }
        }
        let ly = t + 14.0 + 16.0 * k as f64;
        s.push_str(&format!("<line x1=\"{:.1}\" y1=\"{ly:.1}\" x2=\"{:.1}\" y2=\"{ly:.1}\" stroke=\"{c}\" stroke-width=\"3\"/><text x=\"{:.1}\" y=\"{:.1}\">{}</text>\n", r + 10.0, r + 28.0, r + 32.0, ly + 4.0, html_escape(&se.name)));
    }
    s.push_str("</svg>\n");
    s
}

// ── The Report Creator source ───────────────────────────────────────────

/// One saved calculation's summary for the `Hydraulic calcs` source: its
/// name, the calculation, and the main results (or why there are none).
#[derive(Debug, Clone, PartialEq)]
pub struct CalcSummary {
    pub name: String,
    pub calc: Option<Calc>,
    pub out: Result<Output, String>,
}

/// Every saved calculation of the project, computed.
pub fn summaries(project: &Path) -> Vec<CalcSummary> {
    calc_names(project)
        .into_iter()
        .map(|n| match load_calc(project, &n) {
            Ok((real, c)) => {
                let out = compute(&c);
                CalcSummary { name: real, calc: Some(c), out }
            }
            Err(e) => CalcSummary { name: n, calc: None, out: Err(e) },
        })
        .collect()
}

/// The depth a calculation is about: yn, yc, the design or given depth,
/// y2 for a jump, the control depth for a profile.
pub fn main_depth(c: &Calc, o: &Output) -> Option<f64> {
    let key = match c.kind {
        CalcKind::NormalDepth => "yn",
        CalcKind::CriticalDepth => "yc",
        CalcKind::Jump => "y2",
        CalcKind::Transition => "y1",
        CalcKind::Weir => "H",
        _ => "y",
    };
    o.value(key)
}
