// SPDX-License-Identifier: GPL-3.0-or-later
//! The Report Creator: user report templates. A [`Template`] names a data
//! source and its parameters ([`sources`]), the columns (a field or an
//! expression, [`expr`]), filters, sort keys, a group-by with subtotals
//! and grand totals; [`run`] turns it and the source's rows into a
//! [`Report`], which writes CSV, HTML or a drawn table like every other
//! report.
//!
//! Templates live in the project, one JSON file each:
//!
//! ```text
//! <project>/reports/templates/<name>.json
//! ```

pub mod expr;
pub mod sources;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::report::{Agg, Cell, Column, Report};
use crate::report_sources::Meta;
use expr::Expr;
use sources::{find_name, Format, Params, RowSet, SourceKind};

/// The template file version this build writes.
pub const VERSION: u32 = 1;

/// Rows the window's live preview shows.
pub const PREVIEW_ROWS: usize = 200;

/// What a column shows: a source field, or an expression of fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColValue {
    Field(String),
    Expr(String),
}

/// One column of a template.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColumnDef {
    pub header: String,
    #[serde(flatten)]
    pub value: ColValue,
    /// How it reads; a field's own format when absent (an expression:
    /// number).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<Format>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decimals: Option<u8>,
    /// The unit in the heading (`m`, `m²`); a field's own when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Totalled in subtotals and the grand total, and how.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<Agg>,
}

impl ColumnDef {
    pub fn field(header: &str, field: &str) -> Self {
        Self { header: header.to_owned(), value: ColValue::Field(field.to_owned()), format: None, decimals: None, unit: None, total: None }
    }

    pub fn expr(header: &str, expr: &str) -> Self {
        Self { header: header.to_owned(), value: ColValue::Expr(expr.to_owned()), format: None, decimals: None, unit: None, total: None }
    }

    pub fn with_format(mut self, f: Format, decimals: Option<u8>) -> Self {
        self.format = Some(f);
        self.decimals = decimals;
        self
    }

    pub fn with_total(mut self, agg: Agg) -> Self {
        self.total = Some(agg);
        self
    }

    pub fn with_unit(mut self, unit: &str) -> Self {
        self.unit = Some(unit.to_owned());
        self
    }
}

/// How a filter compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FilterOp {
    #[default]
    #[serde(rename = "=")]
    Eq,
    #[serde(rename = "!=")]
    Ne,
    #[serde(rename = "<")]
    Lt,
    #[serde(rename = "<=")]
    Le,
    #[serde(rename = ">")]
    Gt,
    #[serde(rename = ">=")]
    Ge,
    #[serde(rename = "contains")]
    Contains,
    #[serde(rename = "starts with")]
    StartsWith,
    #[serde(rename = "is empty")]
    IsEmpty,
    #[serde(rename = "is not empty")]
    NotEmpty,
}

impl FilterOp {
    pub const ALL: [FilterOp; 10] = [FilterOp::Eq, FilterOp::Ne, FilterOp::Lt, FilterOp::Le, FilterOp::Gt, FilterOp::Ge, FilterOp::Contains, FilterOp::StartsWith, FilterOp::IsEmpty, FilterOp::NotEmpty];

    pub fn label(self) -> &'static str {
        match self {
            FilterOp::Eq => "=",
            FilterOp::Ne => "!=",
            FilterOp::Lt => "<",
            FilterOp::Le => "<=",
            FilterOp::Gt => ">",
            FilterOp::Ge => ">=",
            FilterOp::Contains => "contains",
            FilterOp::StartsWith => "starts with",
            FilterOp::IsEmpty => "is empty",
            FilterOp::NotEmpty => "is not empty",
        }
    }

    /// Whether it takes a value.
    pub fn has_value(self) -> bool {
        !matches!(self, FilterOp::IsEmpty | FilterOp::NotEmpty)
    }

    /// Whether `cell` passes against `value` (typed text).
    pub fn test(self, cell: &Cell, value: &str) -> bool {
        use std::cmp::Ordering;
        let empty = matches!(cell, Cell::Empty) || matches!(cell, Cell::Text(t) if t.is_empty());
        let text = expr::text_of(cell).to_lowercase();
        let want = value.trim();
        let typed = match want.parse::<f64>() {
            Ok(v) => Cell::Num(v),
            Err(_) => Cell::Text(want.to_owned()),
        };
        let o = || expr::compare(cell, &typed);
        let eq = || match (cell, &typed) {
            (Cell::Num(x), Cell::Num(y)) => (x - y).abs() <= 1e-9 * x.abs().max(1.0),
            _ => text == want.to_lowercase(),
        };
        match self {
            FilterOp::IsEmpty => empty,
            FilterOp::NotEmpty => !empty,
            _ if empty => matches!(self, FilterOp::Ne) && !want.is_empty() || (matches!(self, FilterOp::Eq) && want.is_empty()),
            FilterOp::Eq => eq(),
            FilterOp::Ne => !eq(),
            FilterOp::Lt => o() == Ordering::Less,
            FilterOp::Le => o() != Ordering::Greater,
            FilterOp::Gt => o() == Ordering::Greater,
            FilterOp::Ge => o() != Ordering::Less,
            FilterOp::Contains => text.contains(&want.to_lowercase()),
            FilterOp::StartsWith => text.starts_with(&want.to_lowercase()),
        }
    }
}

/// `field op value`: rows pass when every filter holds (AND). `field` is
/// a source field or a column header.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Filter {
    pub field: String,
    pub op: FilterOp,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
}

/// One sort key: a source field or a column header, up or down.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SortKey {
    pub field: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub desc: bool,
}

/// A user report template.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Template {
    pub version: u32,
    pub title: String,
    pub source: SourceKind,
    #[serde(default)]
    pub params: Params,
    pub columns: Vec<ColumnDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<Filter>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sort: Vec<SortKey>,
    /// A source field or column header whose value starts each group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_by: Option<String>,
    /// Subtotal rows after each group (the columns with a total).
    #[serde(default)]
    pub subtotals: bool,
    /// A grand total row (the columns with a total).
    #[serde(default)]
    pub totals: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl Template {
    /// A template on `source` with no columns yet.
    pub fn new(title: &str, source: SourceKind) -> Self {
        Self { version: VERSION, title: title.to_owned(), source, params: Params::default(), columns: Vec::new(), filters: Vec::new(), sort: Vec::new(), group_by: None, subtotals: false, totals: false, notes: Vec::new() }
    }

    /// One column per field of the source as it reads before any data.
    pub fn with_all_fields(mut self) -> Self {
        self.columns = sources::fields_of(self.source).iter().map(|f| ColumnDef::field(&f.name, &f.name)).collect();
        self
    }

    pub fn to_json(&self) -> String {
        let mut s = serde_json::to_string_pretty(self).expect("a template serializes");
        s.push('\n');
        s
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let t: Template = serde_json::from_str(text).map_err(|e| format!("not a report template: {e}"))?;
        if t.version > VERSION {
            return Err(format!("template version {} is newer than this build reads ({VERSION}); update Civil-OCS", t.version));
        }
        Ok(t)
    }
}

/// A problem a run found, tied to the column, filter or key it is in.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub place: Place,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Column(usize),
    Filter(usize),
    Sort(usize),
    Group,
}

impl Problem {
    /// The problem with the column header, filter or key it is in.
    pub fn text(&self, t: &Template) -> String {
        match self.place {
            Place::Column(k) => format!("column {} '{}': {}", k + 1, t.columns.get(k).map_or("", |c| c.header.as_str()), self.message),
            Place::Filter(k) => format!("filter {}: {}", k + 1, self.message),
            Place::Sort(k) => format!("sort key {}: {}", k + 1, self.message),
            Place::Group => format!("group by: {}", self.message),
        }
    }
}

/// A run: the report, every problem found (a column with one is empty),
/// and the row counts before and after the filters.
#[derive(Debug, Clone)]
pub struct Ran {
    pub report: Report,
    pub problems: Vec<Problem>,
    pub source_rows: usize,
}

impl Ran {
    /// The problems as one message, or `Ok` when there are none.
    pub fn check(&self, t: &Template) -> Result<(), String> {
        if self.problems.is_empty() {
            return Ok(());
        }
        Err(self.problems.iter().map(|p| p.text(t)).collect::<Vec<_>>().join("; "))
    }
}

/// How column `k` reads: its format, decimals and unit, from the column
/// or else the field it shows.
fn column_kind(c: &ColumnDef, field: Option<&sources::Field>) -> crate::report::ColKind {
    let format = c.format.or(field.map(|f| f.format)).unwrap_or(Format::Number);
    let decimals = c.decimals.or(field.filter(|f| f.format == format).map(|f| f.decimals)).unwrap_or(match format {
        Format::Station => 2,
        _ => 3,
    });
    let unit = c.unit.clone().or_else(|| field.filter(|f| f.format == format).and_then(|f| f.unit.clone()));
    format.kind(decimals, unit.as_deref().filter(|u| !u.is_empty()))
}

/// One row's lookup: source fields first, then the column headers
/// computed so far.
fn lookup<'a>(set: &'a RowSet, row: &'a [Cell], headers: &'a [String], cols: &'a [Cell]) -> impl Fn(&str) -> Option<Cell> + 'a {
    move |name: &str| {
        if let Some(i) = set.field(name) {
            return Some(row[i].clone());
        }
        find_name(&headers[..cols.len()], name).map(|k| cols[k].clone())
    }
}

/// Run template `t` on the source rows `set`: columns, filters, sort,
/// groups and totals, into a report with `m`'s header and station format.
/// `limit` stops after that many rows (the preview); problems are
/// collected, never fatal.
pub fn run(t: &Template, set: &RowSet, m: &Meta, limit: Option<usize>) -> Ran {
    let mut problems = Vec::new();
    let headers: Vec<String> = t.columns.iter().map(|c| c.header.clone()).collect();
    // Parse once; a column that does not parse is empty.
    enum Plan {
        Field(usize),
        Expr(Expr),
        Broken,
    }
    let known = |name: &str, upto: usize| set.field(name).is_some() || find_name(&headers[..upto], name).is_some();
    let plans: Vec<Plan> = t
        .columns
        .iter()
        .enumerate()
        .map(|(k, c)| match &c.value {
            ColValue::Field(f) => match set.field(f) {
                Some(i) => Plan::Field(i),
                None => {
                    problems.push(Problem { place: Place::Column(k), message: format!("no field '{f}' in {} ({})", t.source.label(), set.fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ")) });
                    Plan::Broken
                }
            },
            ColValue::Expr(src) => match expr::parse(src) {
                Ok(e) => match e.fields().into_iter().find(|n| !known(n, k)) {
                    Some(n) => {
                        problems.push(Problem { place: Place::Column(k), message: format!("no field or earlier column '{n}'") });
                        Plan::Broken
                    }
                    None => Plan::Expr(e),
                },
                Err(e) => {
                    problems.push(Problem { place: Place::Column(k), message: e });
                    Plan::Broken
                }
            },
        })
        .collect();
    let all = t.columns.len();
    for (k, f) in t.filters.iter().enumerate() {
        if !known(&f.field, all) {
            problems.push(Problem { place: Place::Filter(k), message: format!("no field or column '{}'", f.field) });
        }
    }
    for (k, s) in t.sort.iter().enumerate() {
        if !known(&s.field, all) {
            problems.push(Problem { place: Place::Sort(k), message: format!("no field or column '{}'", s.field) });
        }
    }
    let group = t.group_by.as_deref().map(str::trim).filter(|g| !g.is_empty());
    if let Some(g) = group {
        if !known(g, all) {
            problems.push(Problem { place: Place::Group, message: format!("no field or column '{g}'") });
        }
    }

    // Columns, then filters on fields and columns.
    let mut eval_errors: Vec<Option<String>> = vec![None; all];
    let mut rows: Vec<(Vec<Cell>, Vec<Cell>)> = Vec::new();
    for src in &set.rows {
        let mut cols: Vec<Cell> = Vec::with_capacity(all);
        for (k, p) in plans.iter().enumerate() {
            let v = match p {
                Plan::Field(i) => src[*i].clone(),
                Plan::Broken => Cell::Empty,
                Plan::Expr(e) => match e.eval(&lookup(set, src, &headers, &cols)) {
                    Ok(v) => v,
                    Err(msg) => {
                        eval_errors[k].get_or_insert(msg);
                        Cell::Empty
                    }
                },
            };
            cols.push(v);
        }
        let get = lookup(set, src, &headers, &cols);
        let pass = t.filters.iter().all(|f| get(&f.field).is_none_or(|c| f.op.test(&c, &f.value)));
        drop(get);
        if pass {
            rows.push((src.clone(), cols));
        }
    }
    for (k, e) in eval_errors.into_iter().enumerate() {
        if let Some(msg) = e {
            problems.push(Problem { place: Place::Column(k), message: msg });
        }
    }

    // Sort (stable, several keys), then gather each group in order of
    // first appearance.
    let key = |r: &(Vec<Cell>, Vec<Cell>), name: &str| lookup(set, &r.0, &headers, &r.1)(name).unwrap_or(Cell::Empty);
    if !t.sort.is_empty() {
        rows.sort_by(|a, b| {
            for s in &t.sort {
                let o = expr::compare(&key(a, &s.field), &key(b, &s.field));
                let o = if s.desc { o.reverse() } else { o };
                if o != std::cmp::Ordering::Equal {
                    return o;
                }
            }
            std::cmp::Ordering::Equal
        });
    }
    if let Some(n) = limit {
        rows.truncate(n);
    }

    // The report.
    let mut r = Report::new(&t.title);
    r.station_format = m.stations;
    r.header.push(("Project".into(), m.project.clone()));
    r.header.push(("Source".into(), t.source.label().to_owned()));
    r.header.extend(set.header.iter().filter(|(_, v)| !v.is_empty()).cloned());
    r.header.push(("Date".into(), m.date.clone()));
    for (k, c) in t.columns.iter().enumerate() {
        let field = match &plans[k] {
            Plan::Field(i) => set.fields.get(*i),
            _ => None,
        };
        r.columns.push(Column { name: c.header.clone(), kind: column_kind(c, field), total: c.total.is_some(), agg: c.total.unwrap_or_default() });
    }
    r.subtotals = t.subtotals;
    r.totals = t.totals;
    match group {
        Some(g) => {
            // Group headings read as the column (or else the field) shows
            // the value.
            let shown = Report {
                columns: match (find_name(&headers, g), set.field(g)) {
                    (Some(k), _) => vec![r.columns[k].clone()],
                    (None, Some(i)) => {
                        let f = &set.fields[i];
                        vec![Column { name: String::new(), kind: f.format.kind(f.decimals, None), total: false, agg: Agg::Sum }]
                    }
                    (None, None) => vec![Column { name: String::new(), kind: crate::report::ColKind::Text, total: false, agg: Agg::Sum }],
                },
                station_format: m.stations,
                ..Report::new("")
            };
            let gname = |row: &(Vec<Cell>, Vec<Cell>)| shown.cell_text(0, &key(row, g));
            let mut order: Vec<String> = Vec::new();
            let mut buckets: Vec<Vec<Vec<Cell>>> = Vec::new();
            for row in &rows {
                let n = gname(row);
                match order.iter().position(|o| *o == n) {
                    Some(i) => buckets[i].push(row.1.clone()),
                    None => {
                        order.push(n);
                        buckets.push(vec![row.1.clone()]);
                    }
                }
            }
            let label = match (find_name(&headers, g), set.field(g)) {
                (Some(k), _) => headers[k].clone(),
                (None, Some(i)) => set.fields[i].name.clone(),
                (None, None) => g.to_owned(),
            };
            for (n, b) in order.into_iter().zip(buckets) {
                r.group(format!("{label}: {}", if n.is_empty() { "(none)" } else { &n }));
                for row in b {
                    r.row(row);
                }
            }
        }
        None => {
            for row in rows {
                r.row(row.1);
            }
        }
    }
    r.notes.extend(set.notes.iter().cloned());
    r.notes.extend(t.notes.iter().cloned());
    Ran { report: r, problems, source_rows: set.rows.len() }
}

// ── Template files ──────────────────────────────────────────────────────

/// `<project>/reports/templates`.
pub fn templates_dir(project: &Path) -> PathBuf {
    project.join("reports").join("templates")
}

/// The template file of `name` in `dir`.
pub fn template_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{}.json", crate::names::file_stem(name.trim())))
}

/// The project's template names (file stems), sorted ignoring case.
pub fn template_names(project: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(templates_dir(project))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            (p.extension().is_some_and(|x| x == "json") && p.is_file()).then(|| p.file_stem()?.to_str().map(str::to_owned)).flatten()
        })
        .collect();
    out.sort_by_key(|n| n.to_lowercase());
    out
}

/// The template `name` (exact, case ignored, `_` as a space), with its
/// real name.
pub fn load_template(project: &Path, name: &str) -> Result<(String, Template), String> {
    let names = template_names(project);
    let i = find_name(&names, name).ok_or_else(|| {
        if names.is_empty() {
            format!("No report template '{name}': the project has none yet (RD_REPORTCREATE makes them)")
        } else {
            format!("No report template '{name}' ({})", names.join(", "))
        }
    })?;
    let path = template_path(&templates_dir(project), &names[i]);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let t = Template::from_json(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((names[i].clone(), t))
}

/// What a report template names by its name, for a rename to follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Named {
    Alignment,
    Surface,
    Corridor,
}

/// The parameters of `t` that name a `what`: `params.alignment`,
/// `.surface` or `.corridor`, and `params.object` when the template's
/// source reads an object of that kind.
fn named_params(t: &mut Template, what: Named) -> Vec<&mut Option<String>> {
    use sources::ObjectKind;
    let object = t.source.object();
    let p = &mut t.params;
    match what {
        Named::Alignment if object == ObjectKind::Alignment => vec![&mut p.alignment, &mut p.object],
        Named::Alignment => vec![&mut p.alignment],
        Named::Corridor if object == ObjectKind::Corridor => vec![&mut p.corridor, &mut p.object],
        Named::Corridor => vec![&mut p.corridor],
        Named::Surface => vec![&mut p.surface],
    }
}

/// The project's templates that name the `what` called `old` (as typed:
/// case ignored, `_` for a space), each with `new` in its place. Nothing is
/// written; a template that can't be read is left out.
pub fn templates_renamed(project: &Path, what: Named, old: &str, new: &str) -> Vec<(String, Template)> {
    let is = |n: &str| n.trim().eq_ignore_ascii_case(old) || n.trim().replace('_', " ").eq_ignore_ascii_case(old);
    let mut out = Vec::new();
    for name in template_names(project) {
        let Ok((real, mut t)) = load_template(project, &name) else { continue };
        let mut hit = false;
        for field in named_params(&mut t, what) {
            if field.as_deref().is_some_and(is) {
                *field = Some(new.to_owned());
                hit = true;
            }
        }
        if hit {
            out.push((real, t));
        }
    }
    out
}

/// A rename follows the report templates: every template that names the
/// `what` called `old` is rewritten with `new` (a renamed alignment,
/// surface or corridor would otherwise leave its templates reading
/// nothing). The names of the templates rewritten.
pub fn rename_in_templates(project: &Path, what: Named, old: &str, new: &str) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    for (name, t) in templates_renamed(project, what, old, new) {
        save_template(project, &name, &t)?;
        names.push(name);
    }
    Ok(names)
}

/// Every template file of the project: what a version-history entry of a
/// rename keeps, so a Restore puts the old name back in them too.
pub fn template_files(project: &Path) -> Vec<PathBuf> {
    let dir = templates_dir(project);
    template_names(project).iter().map(|n| template_path(&dir, n)).collect()
}

/// A name a template file can take: not empty, and the same after the
/// file-name clean-up (so it reads back as typed).
pub fn check_name(name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("Give the template a name".into());
    }
    if crate::names::file_stem(n) != n {
        return Err(format!("'{n}': a template name may hold {}", crate::names::STEM_RULE));
    }
    Ok(n.to_owned())
}

/// Write `t` as template `name` (replacing that template's own file).
pub fn save_template(project: &Path, name: &str, t: &Template) -> Result<PathBuf, String> {
    let n = check_name(name)?;
    let dir = templates_dir(project);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    let path = template_path(&dir, &n);
    crate::project::write_atomic(&path, t.to_json())?;
    Ok(path)
}

/// Refuse a name another template has (case ignored).
pub fn name_free(project: &Path, name: &str) -> Result<(), String> {
    if template_names(project).iter().any(|n| n.eq_ignore_ascii_case(name.trim())) {
        return Err(format!("A template named '{}' already exists", name.trim()));
    }
    Ok(())
}

/// Rename template `from` to `to`.
pub fn rename_template(project: &Path, from: &str, to: &str) -> Result<PathBuf, String> {
    let to = check_name(to)?;
    let dir = templates_dir(project);
    if !from.eq_ignore_ascii_case(&to) {
        name_free(project, &to)?;
    }
    let (src, dst) = (template_path(&dir, from), template_path(&dir, &to));
    crate::history::rename(&src, &dst).map_err(|e| format!("Cannot rename {}: {e}", src.display()))?;
    Ok(dst)
}

/// Move template `name` to `reports/templates/deleted/` (a later delete of
/// the same name replaces the one there). Returns where it went.
pub fn delete_template(project: &Path, name: &str) -> Result<PathBuf, String> {
    let dir = templates_dir(project);
    let bin = dir.join("deleted");
    std::fs::create_dir_all(&bin).map_err(|e| format!("Cannot create {}: {e}", bin.display()))?;
    let src = template_path(&dir, name);
    let dst = template_path(&bin, name);
    crate::history::rename(&src, &dst).map_err(|e| format!("Cannot move {}: {e}", src.display()))?;
    Ok(dst)
}

/// A free name from `base`: `base`, `base 2`, `base 3`…
pub fn free_name(project: &Path, base: &str) -> String {
    let names = template_names(project);
    let taken = |n: &str| names.iter().any(|x| x.eq_ignore_ascii_case(n));
    if !taken(base) {
        return base.to_owned();
    }
    (2..).map(|k| format!("{base} {k}")).find(|n| !taken(n)).expect("a free name")
}

/// The example templates a project starts with (copy one to make your
/// own): (name, template).
pub fn examples() -> Vec<(&'static str, Template)> {
    use Format::*;
    let mut fg = Template::new("FG vs EG every 10 m", SourceKind::ProfileStations);
    fg.params.step = Some(10.0);
    fg.columns = vec![
        ColumnDef::field("Station", "Station"),
        ColumnDef::field("FG", "FG Elevation"),
        ColumnDef::field("EG", "EG Elevation"),
        ColumnDef::expr("Cut/Fill", "[FG Elevation] - [EG Elevation]").with_format(Number, Some(3)).with_unit("m"),
        ColumnDef::expr("Side", "if([FG Elevation] - [EG Elevation] >= 0, \"Fill\", \"Cut\")").with_format(Text, None),
        ColumnDef::field("FG Grade", "FG Grade"),
    ];
    fg.totals = true;
    fg.columns[3].total = Some(Agg::Max);
    fg.notes.push("Profiles named FG and EG; rename the fields to your profiles' names ('<profile> Elevation').".into());

    let mut near = Template::new("Points near alignment", SourceKind::Points);
    near.columns = vec![
        ColumnDef::field("Point", "Point"),
        ColumnDef::field("Station", "Station"),
        ColumnDef::field("Offset", "Offset"),
        ColumnDef::field("Elevation", "Elevation"),
        ColumnDef::field("Description", "Full Description"),
    ];
    near.filters = vec![Filter { field: "Offset".into(), op: FilterOp::Ge, value: "-20".into() }, Filter { field: "Offset".into(), op: FilterOp::Le, value: "20".into() }];
    near.sort = vec![SortKey { field: "Station".into(), desc: false }];
    near.columns[0].total = Some(Agg::Count);
    near.totals = true;
    near.notes.push("Points within 20 m of the alignment picked under Parameters (Alignment for station/offset).".into());

    let mut width = Template::new("Corridor top width", SourceKind::CorridorPoints);
    width.params.step = Some(10.0);
    width.columns = vec![
        ColumnDef::field("Station", "Station"),
        ColumnDef::field("Code", "Code"),
        ColumnDef::field("Offset", "Offset"),
        ColumnDef::expr("Distance out", "abs(Offset)").with_format(Number, Some(3)).with_unit("m"),
        ColumnDef::field("Elevation", "Elevation"),
    ];
    width.columns[3].total = Some(Agg::Max);
    width.group_by = Some("Station".into());
    width.subtotals = true;
    width.sort = vec![SortKey { field: "Station".into(), desc: false }, SortKey { field: "Offset".into(), desc: false }];
    width.notes.push("Each station's subtotal gives the widest point out from the baseline.".into());

    let mut vols = Template::new("Earthwork by station", SourceKind::SampleVolumes);
    vols.columns = vec![
        ColumnDef::field("Station", "Station"),
        ColumnDef::field("Cut Area", "Cut Area"),
        ColumnDef::field("Fill Area", "Fill Area"),
        ColumnDef::field("Cut", "Cut Volume").with_total(Agg::Sum),
        ColumnDef::field("Fill", "Fill Volume").with_total(Agg::Sum),
        ColumnDef::field("Net (fill positive)", "Cumulative Net"),
    ];
    vols.totals = true;
    vec![("Example - FG vs EG every 10 m", fg), ("Example - Points near alignment", near), ("Example - Corridor top width", width), ("Example - Earthwork by station", vols)]
}

/// Write the example templates into a project that has no templates folder
/// yet (its first visit). A file already there is never overwritten.
/// Returns the names written.
pub fn write_examples_once(project: &Path) -> Result<Vec<String>, String> {
    let dir = templates_dir(project);
    if dir.exists() {
        return Ok(Vec::new());
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    let mut out = Vec::new();
    for (name, t) in examples() {
        let path = template_path(&dir, name);
        if path.exists() {
            continue;
        }
        crate::history::write(&path, t.to_json()).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
        out.push(name.to_owned());
    }
    Ok(out)
}

/// Load template `name`'s source from the project and run it in full
/// (`Err` when the source does not load or the template has problems).
pub fn run_saved(p: &crate::project::Project, name: &str, m: &Meta) -> Result<(String, Template, Report), String> {
    let (name, t) = load_template(&p.dir, name)?;
    let set = sources::load(p, t.source, &t.params)?;
    let ran = run(&t, &set, m, None);
    ran.check(&t).map_err(|e| format!("Template '{name}': {e}"))?;
    let mut report = ran.report;
    report.header.insert(1, ("Template".into(), name.clone()));
    Ok((name, t, report))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod sources_tests;
