// SPDX-License-Identifier: GPL-3.0-or-later
//! The shared report engine (Civil 3D's Toolbox reports): a [`Report`] is a
//! title, header lines (project, object, date), typed columns, rows in
//! optional groups with subtotals, and grand totals. It writes itself as
//! CSV (the plugin's conventions: a header row, plain numbers, never
//! `-0.000`), as one self-contained printable HTML page, and as the header
//! and rows of a table drawn in the drawing.
//!
//! Every report the plugin writes goes through here, and the Report Creator
//! builds its user reports the same way: a column says how its values read
//! ([`ColKind`]), so the same numbers come out alike in all three outputs.

use serde::{Deserialize, Serialize};

use crate::format::{format_bearing, format_dms, StationFormat};

/// How a column's values are written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ColKind {
    /// Text as given.
    Text,
    /// A whole number (counts, point numbers).
    Int,
    /// A number with `decimals` decimals and an optional unit (`m`, `m²`,
    /// `m³`), shown in the column heading.
    Number {
        decimals: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
    },
    /// A displayed station in the report's [`StationFormat`], with its own
    /// decimals when given.
    Station {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        decimals: Option<u8>,
    },
    /// A grade or slope given as a fraction (0.025), written in percent
    /// (`2.500`); the heading says `%`.
    Grade { decimals: u8 },
    /// An azimuth in radians (from north, clockwise), written as a quadrant
    /// bearing.
    Bearing,
    /// An angle in degrees, written as `d°mm'ss.s"`.
    Angle,
}

impl ColKind {
    /// A number in metres, 3 decimals.
    pub fn metres() -> Self {
        Self::Number { decimals: 3, unit: Some("m".into()) }
    }
    pub fn num(decimals: u8, unit: &str) -> Self {
        Self::Number { decimals, unit: (!unit.is_empty()).then(|| unit.to_owned()) }
    }
    pub fn station() -> Self {
        Self::Station { decimals: None }
    }
    pub fn numeric(&self) -> bool {
        !matches!(self, Self::Text | Self::Bearing | Self::Angle)
    }
    fn unit(&self) -> Option<&str> {
        match self {
            Self::Number { unit, .. } => unit.as_deref(),
            Self::Grade { .. } => Some("%"),
            _ => None,
        }
    }
}

/// How a total row takes a column up: added (the default), its smallest
/// or largest value, the average, or how many rows have a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Agg {
    #[default]
    Sum,
    Min,
    Max,
    Avg,
    Count,
}

impl Agg {
    pub const ALL: [Agg; 5] = [Agg::Sum, Agg::Min, Agg::Max, Agg::Avg, Agg::Count];

    pub fn label(self) -> &'static str {
        match self {
            Agg::Sum => "sum",
            Agg::Min => "min",
            Agg::Max => "max",
            Agg::Avg => "avg",
            Agg::Count => "count",
        }
    }

    /// The aggregate of `values` (the column's numbers); `cells` is how many
    /// cells are not empty, text too. `None` when there is nothing to take.
    pub fn of(self, values: &[f64], cells: usize) -> Option<f64> {
        match self {
            Agg::Sum => Some(values.iter().sum()),
            Agg::Min => values.iter().copied().reduce(f64::min),
            Agg::Max => values.iter().copied().reduce(f64::max),
            Agg::Avg => (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64),
            Agg::Count => Some(cells as f64),
        }
    }
}

/// One column: its heading, how it reads, and whether subtotals and the
/// grand total take it up, and how ([`Agg`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Column {
    pub name: String,
    #[serde(flatten)]
    pub kind: ColKind,
    #[serde(default)]
    pub total: bool,
    #[serde(default, skip_serializing_if = "is_sum")]
    pub agg: Agg,
}

fn is_sum(a: &Agg) -> bool {
    *a == Agg::Sum
}

impl Column {
    /// The heading with its unit: `Offset (m)`.
    pub fn heading(&self) -> String {
        match self.kind.unit() {
            Some(u) => format!("{} ({u})", self.name),
            None => self.name.clone(),
        }
    }
}

/// One cell's value.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Empty,
    Text(String),
    Num(f64),
}

impl From<&str> for Cell {
    fn from(s: &str) -> Self {
        Cell::Text(s.to_owned())
    }
}
impl From<String> for Cell {
    fn from(s: String) -> Self {
        Cell::Text(s)
    }
}
impl From<f64> for Cell {
    fn from(v: f64) -> Self {
        if v.is_finite() { Cell::Num(v) } else { Cell::Empty }
    }
}
impl From<Option<f64>> for Cell {
    fn from(v: Option<f64>) -> Self {
        v.map_or(Cell::Empty, Cell::from)
    }
}
impl From<usize> for Cell {
    fn from(v: usize) -> Self {
        Cell::Num(v as f64)
    }
}
impl From<u32> for Cell {
    fn from(v: u32) -> Self {
        Cell::Num(f64::from(v))
    }
}

/// A run of rows under one group heading (a station, a curve, an
/// alignment); a report with no group breaks has one unnamed group.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Group {
    pub name: Option<String>,
    pub rows: Vec<Vec<Cell>>,
}

/// A whole report. Build it with [`Report::new`], [`Report::header`],
/// [`Report::col`], [`Report::group`] and [`Report::row`].
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub title: String,
    /// (label, value) lines above the table: Project, Alignment, Date…
    pub header: Vec<(String, String)>,
    /// How station columns read (the alignment's `STAFORMAT=`).
    pub station_format: StationFormat,
    pub columns: Vec<Column>,
    pub groups: Vec<Group>,
    /// Subtotal rows after each named group (for the columns marked total).
    pub subtotals: bool,
    /// A grand total row at the end (for the columns marked total).
    pub totals: bool,
    /// Lines under the table (warnings, legends).
    pub notes: Vec<String>,
}

/// One written line of [`Report::lines`]: what kind of row it is, and its
/// cells as text.
#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    /// A group heading.
    Group(String),
    Row(Vec<String>),
    Subtotal(Vec<String>),
    Total(Vec<String>),
}

/// A number with `decimals` decimals, never `-0.000`.
pub fn fixed(v: f64, decimals: u8) -> String {
    let s = format!("{:.*}", usize::from(decimals), v + 0.0);
    if s.starts_with('-') && s[1..].chars().all(|c| c == '0' || c == '.') { s[1..].to_owned() } else { s }
}

/// One CSV field, quoted when it holds a comma, a quote or a line break.
pub fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_owned() }
}

/// Text escaped for HTML.
pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Today's date (UTC) as `YYYY-MM-DD`, for a report's Date line.
pub fn today() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    civil_date(secs / 86_400)
}

/// Days since 1970-01-01 as `YYYY-MM-DD` (Howard Hinnant's civil_from_days).
pub fn civil_date(days: u64) -> String {
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

impl Report {
    pub fn new(title: &str) -> Self {
        Self {
            title: title.to_owned(),
            header: Vec::new(),
            station_format: StationFormat::default(),
            columns: Vec::new(),
            groups: Vec::new(),
            subtotals: false,
            totals: false,
            notes: Vec::new(),
        }
    }

    pub fn header(mut self, label: &str, value: impl Into<String>) -> Self {
        self.header.push((label.to_owned(), value.into()));
        self
    }

    pub fn stations(mut self, f: StationFormat) -> Self {
        self.station_format = f;
        self
    }

    pub fn col(mut self, name: &str, kind: ColKind) -> Self {
        self.columns.push(Column { name: name.to_owned(), kind, total: false, agg: Agg::Sum });
        self
    }

    /// A column the subtotals and grand total add up (and turns them on).
    pub fn col_total(mut self, name: &str, kind: ColKind) -> Self {
        self.columns.push(Column { name: name.to_owned(), kind, total: true, agg: Agg::Sum });
        self.totals = true;
        self
    }

    /// Start a new named group; the rows after it belong to it.
    pub fn group(&mut self, name: impl Into<String>) {
        self.groups.push(Group { name: Some(name.into()), rows: Vec::new() });
    }

    /// Add a row (cells in column order; a short row is padded empty).
    pub fn row(&mut self, mut cells: Vec<Cell>) {
        cells.resize(self.columns.len(), Cell::Empty);
        if self.groups.is_empty() {
            self.groups.push(Group::default());
        }
        self.groups.last_mut().expect("pushed above").rows.push(cells);
    }

    pub fn note(&mut self, text: impl Into<String>) {
        self.notes.push(text.into());
    }

    /// Number of data rows over all groups.
    pub fn len(&self) -> usize {
        self.groups.iter().map(|g| g.rows.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// One cell written as its column reads.
    pub fn cell_text(&self, col: usize, c: &Cell) -> String {
        let v = match c {
            Cell::Empty => return String::new(),
            Cell::Text(t) => return t.clone(),
            Cell::Num(v) => *v,
        };
        match &self.columns[col].kind {
            ColKind::Text => fixed(v, 3),
            ColKind::Int => format!("{}", v.round() as i64),
            ColKind::Number { decimals, .. } => fixed(v, *decimals),
            ColKind::Station { decimals } => match decimals {
                Some(d) => self.station_format.with_decimals(*d).format(v),
                None => self.station_format.format(v),
            },
            ColKind::Grade { decimals } => fixed(v * 100.0, *decimals),
            ColKind::Bearing => format_bearing(v),
            ColKind::Angle => format_dms(v),
        }
    }

    /// Each column's aggregate over `rows` (`None`: not totalled, or
    /// nothing to take).
    fn sums<'a>(&self, rows: impl Iterator<Item = &'a Vec<Cell>>) -> Vec<Option<f64>> {
        let n = self.columns.len();
        let (mut vals, mut cells): (Vec<Vec<f64>>, Vec<usize>) = (vec![Vec::new(); n], vec![0; n]);
        for r in rows {
            for (k, c) in r.iter().enumerate().take(n) {
                match c {
                    Cell::Num(v) => {
                        vals[k].push(*v);
                        cells[k] += 1;
                    }
                    Cell::Text(t) if !t.is_empty() => cells[k] += 1,
                    _ => {}
                }
            }
        }
        self.columns.iter().enumerate().map(|(k, c)| if c.total { c.agg.of(&vals[k], cells[k]) } else { None }).collect()
    }

    fn total_row(&self, label: &str, sums: &[Option<f64>]) -> Vec<String> {
        let mut out: Vec<String> = self
            .columns
            .iter()
            .enumerate()
            .map(|(k, c)| match sums[k] {
                Some(v) if c.total && c.agg == Agg::Count => format!("{}", v.round() as i64),
                Some(v) if c.total && c.kind.numeric() => self.cell_text(k, &Cell::Num(v)),
                _ => String::new(),
            })
            .collect();
        if let Some(first) = out.first_mut() {
            if first.is_empty() {
                *first = label.to_owned();
            }
        }
        out
    }

    /// The report as written lines, in order: group headings, rows,
    /// subtotals and the grand total.
    pub fn lines(&self) -> Vec<Line> {
        let mut out = Vec::new();
        let any_total = self.columns.iter().any(|c| c.total);
        for g in &self.groups {
            if let Some(n) = &g.name {
                out.push(Line::Group(n.clone()));
            }
            for r in &g.rows {
                out.push(Line::Row(r.iter().enumerate().map(|(k, c)| self.cell_text(k, c)).collect()));
            }
            if self.subtotals && any_total && g.name.is_some() && !g.rows.is_empty() {
                let label = format!("Subtotal {}", g.name.as_deref().unwrap_or(""));
                out.push(Line::Subtotal(self.total_row(&label, &self.sums(g.rows.iter()))));
            }
        }
        if self.totals && any_total && !self.is_empty() {
            out.push(Line::Total(self.total_row("Total", &self.sums(self.groups.iter().flat_map(|g| g.rows.iter())))));
        }
        out
    }

    /// The column headings with their units.
    pub fn headings(&self) -> Vec<String> {
        self.columns.iter().map(Column::heading).collect()
    }

    /// The `Status` header of a report of saved results that are out of
    /// date (`OUT OF DATE: the surface or the network changed since; …`):
    /// the pipe, water, river and conflict reports set it. The HTML page
    /// shows every header; the CSV and the command's result line have no
    /// header block, so they say this one in words ([`Report::to_csv`], the
    /// plugin's `RD_RPT…`). Hunt 3: only the HTML said it.
    pub fn status(&self) -> Option<&str> {
        self.header.iter().find(|(label, _)| label == "Status").map(|(_, value)| value.as_str())
    }

    /// CSV: the headings, then the rows; a group heading is not written
    /// (its key is a column), subtotal and total rows are, labelled in their
    /// first cell. Notes follow after a blank line, one quoted line each,
    /// the `Status` header ([`Report::status`]) first.
    pub fn to_csv(&self) -> String {
        let mut out = self.headings().iter().map(|h| csv_field(h)).collect::<Vec<_>>().join(",");
        out.push('\n');
        for l in self.lines() {
            let cells = match l {
                Line::Group(_) => continue,
                Line::Row(c) | Line::Subtotal(c) | Line::Total(c) => c,
            };
            out.push_str(&cells.iter().map(|c| csv_field(c)).collect::<Vec<_>>().join(","));
            out.push('\n');
        }
        let status = self.status().map(|s| format!("Status: {s}"));
        if status.is_some() || !self.notes.is_empty() {
            out.push('\n');
            for n in status.iter().chain(&self.notes) {
                out.push_str(&format!("\"{}\"\n", n.replace('"', "\"\"")));
            }
        }
        out
    }

    /// The headings and rows of a table drawn in the drawing: a group
    /// heading is a row with its name in the first cell.
    pub fn table_rows(&self) -> (Vec<String>, Vec<Vec<String>>) {
        let n = self.columns.len();
        let rows = self
            .lines()
            .into_iter()
            .map(|l| match l {
                Line::Group(g) => {
                    let mut r = vec![String::new(); n];
                    if let Some(f) = r.first_mut() {
                        *f = g;
                    }
                    r
                }
                Line::Row(c) | Line::Subtotal(c) | Line::Total(c) => c,
            })
            .collect();
        (self.headings(), rows)
    }

    /// One self-contained printable HTML page: no scripts, no external
    /// files, a light print style (headings repeat on each printed page).
    pub fn to_html(&self) -> String {
        let e = html_escape;
        let mut h = String::new();
        h.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
        h.push_str(&format!("<title>{}</title>\n", e(&self.title)));
        h.push_str(STYLE);
        h.push_str("</head>\n<body>\n");
        // The header band: the report's name over its header lines.
        h.push_str("<header class=\"band\">\n<p class=\"brand\">Civil-OCS</p>\n");
        h.push_str(&format!("<h1>{}</h1>\n", e(&self.title)));
        if !self.header.is_empty() {
            h.push_str("<table class=\"meta\">\n");
            for (k, v) in &self.header {
                h.push_str(&format!("<tr><th>{}</th><td>{}</td></tr>\n", e(k), e(v)));
            }
            h.push_str("</table>\n");
        }
        h.push_str("</header>\n");
        let n = self.columns.len().max(1);
        h.push_str("<table class=\"data\">\n<thead><tr>");
        for c in &self.columns {
            let class = if c.kind.numeric() { " class=\"n\"" } else { "" };
            h.push_str(&format!("<th{class}>{}</th>", e(&c.heading())));
        }
        h.push_str("</tr></thead>\n<tbody>\n");
        let cells = |h: &mut String, class: &str, row: &[String]| {
            h.push_str(&format!("<tr{class}>"));
            for (k, v) in row.iter().enumerate() {
                let num = self.columns.get(k).is_some_and(|c| c.kind.numeric());
                h.push_str(&format!("<td{}>{}</td>", if num { " class=\"n\"" } else { "" }, e(v)));
            }
            h.push_str("</tr>\n");
        };
        let lines = self.lines();
        if lines.is_empty() {
            h.push_str(&format!("<tr><td colspan=\"{n}\" class=\"none\">No rows.</td></tr>\n"));
        }
        for l in lines {
            match l {
                Line::Group(g) => h.push_str(&format!("<tr class=\"group\"><th colspan=\"{n}\">{}</th></tr>\n", e(&g))),
                Line::Row(c) => cells(&mut h, "", &c),
                Line::Subtotal(c) => cells(&mut h, " class=\"sub\"", &c),
                Line::Total(c) => cells(&mut h, " class=\"total\"", &c),
            }
        }
        h.push_str("</tbody>\n</table>\n");
        for note in &self.notes {
            h.push_str(&format!("<p class=\"note\">{}</p>\n", e(note)));
        }
        h.push_str("<p class=\"foot\">Civil-OCS report</p>\n</body>\n</html>\n");
        h
    }

    /// A report of text columns read from a CSV text (the older reports'
    /// files, for their HTML page). Quoted fields are read as CSV quotes
    /// them; a blank line starts a new unnamed group, and a later block's
    /// first line becomes a group heading when its width differs (a CSV of
    /// several tables, like the Elements report with its design checks).
    pub fn from_csv(title: &str, csv: &str) -> Self {
        let mut r = Report::new(title);
        let records = parse_csv(csv);
        let mut blocks: Vec<Vec<Vec<String>>> = vec![Vec::new()];
        for rec in records {
            if rec.len() == 1 && rec[0].is_empty() {
                if !blocks.last().is_some_and(|b| b.is_empty()) {
                    blocks.push(Vec::new());
                }
                continue;
            }
            blocks.last_mut().expect("one block").push(rec);
        }
        blocks.retain(|b| !b.is_empty());
        let mut blocks = blocks.into_iter();
        let Some(first) = blocks.next() else { return r };
        let mut first = first.into_iter();
        let heads = first.next().unwrap_or_default();
        let width = heads.len();
        for h in &heads {
            r.columns.push(Column { name: h.clone(), kind: ColKind::Text, total: false, agg: Agg::Sum });
        }
        for rec in first {
            r.row(rec.into_iter().map(Cell::Text).collect());
        }
        for b in blocks {
            let mut it = b.into_iter();
            let Some(head) = it.next() else { continue };
            r.group(head.join("  ·  "));
            if head.len() > width {
                for h in &head[width..] {
                    r.columns.push(Column { name: String::new(), kind: ColKind::Text, total: false, agg: Agg::Sum });
                    let _ = h;
                }
            }
            for rec in it {
                let mut rec: Vec<Cell> = rec.into_iter().map(Cell::Text).collect();
                while rec.len() > r.columns.len() {
                    r.columns.push(Column { name: String::new(), kind: ColKind::Text, total: false, agg: Agg::Sum });
                }
                rec.resize(r.columns.len(), Cell::Empty);
                r.groups.last_mut().expect("group above").rows.push(rec);
            }
        }
        let n = r.columns.len();
        for g in &mut r.groups {
            for row in &mut g.rows {
                row.resize(n, Cell::Empty);
            }
        }
        r
    }
}

/// CSV records as the plugin writes them: commas, `"` quotes with `""`
/// inside, `\n` line ends. A blank line is a record of one empty field.
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    parse_csv_with(text, ',')
}

/// [`parse_csv`] with another field separator. A user's file (Excel on
/// Windows) may start with a UTF-8 byte order mark, which is dropped, and
/// end its lines with `\r\n`, also inside a quoted field (read as `\n`).
pub fn parse_csv_with(text: &str, sep: char) -> Vec<Vec<String>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = Vec::new();
    let (mut rec, mut field, mut quoted, mut any) = (Vec::new(), String::new(), false, false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        any = true;
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                '\r' if chars.peek() == Some(&'\n') => {}
                c => field.push(c),
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            c if c == sep => rec.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                rec.push(std::mem::take(&mut field));
                out.push(std::mem::take(&mut rec));
                any = false;
            }
            c => field.push(c),
        }
    }
    if any {
        rec.push(field);
        out.push(rec);
    }
    out
}

const STYLE: &str = "<style>
:root{--ink:#161616;--ink-2:#525252;--ink-3:#8d8d8d;--line:#e0e0e0;--line-2:#c6c6c6;--band:#f4f4f4;--stripe:#fafafa;--accent:#0072c3}
*{box-sizing:border-box}
body{font-family:system-ui,-apple-system,\"Segoe UI\",Roboto,\"Liberation Sans\",Helvetica,Arial,sans-serif;font-size:10pt;line-height:1.4;color:var(--ink);background:#fff;margin:0;padding:24px 28px}
header.band{background:var(--band);border-left:4px solid var(--accent);border-radius:4px;padding:12px 16px;margin:0 0 16px}
p.brand{margin:0 0 2px;font-size:8pt;font-weight:600;letter-spacing:.08em;text-transform:uppercase;color:var(--accent)}
h1{font-size:16pt;font-weight:600;margin:0 0 6px}
h2{font-size:12pt;font-weight:600;margin:20px 0 8px;padding-bottom:4px;border-bottom:1px solid var(--line)}
table{border-collapse:collapse}
table.meta{margin:0;font-size:9pt}
table.meta th{text-align:left;font-weight:600;padding:1px 16px 1px 0;color:var(--ink-2)}
table.meta td{padding:1px 0}
table.data{width:100%;font-size:9.5pt}
table.data th,table.data td{border-bottom:1px solid var(--line);padding:4px 8px;text-align:left;white-space:nowrap}
table.data thead th{background:var(--ink);color:#fff;font-weight:600;border-bottom:0;position:sticky;top:0}
table.data tbody tr:nth-child(even) td{background:var(--stripe)}
table.data .n{text-align:right;font-variant-numeric:tabular-nums}
table.data tr.group th{background:var(--band);color:var(--ink);text-align:left;border-top:1px solid var(--line-2);padding-top:6px}
table.data tr.sub td{font-style:italic;background:var(--band);color:var(--ink-2)}
table.data tr.total td{font-weight:700;background:var(--band);border-top:2px solid var(--ink-2);border-bottom:2px solid var(--ink-2)}
td.none{color:var(--ink-3);text-align:center;padding:16px}
svg{max-width:100%;height:auto;border:1px solid var(--line);border-radius:4px}
p.note{color:var(--ink-2);margin:8px 0 0;font-size:9pt}
p.foot{color:var(--ink-3);font-size:8pt;margin-top:20px;padding-top:6px;border-top:1px solid var(--line)}
@media print{body{padding:0;font-size:9pt}header.band,table.data thead th,table.data tr.group th,table.data tr.total td,table.data tbody tr:nth-child(even) td{-webkit-print-color-adjust:exact;print-color-adjust:exact}table.data thead th{position:static}thead{display:table-header-group}tr{page-break-inside:avoid}h2{page-break-after:avoid}@page{margin:12mm}}
</style>
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_from_windows_reads_as_from_linux() {
        let unix = "a,\"b\nc\",d\n1,2,3\n";
        let want = vec![vec!["a".to_owned(), "b\nc".into(), "d".into()], vec!["1".into(), "2".into(), "3".into()]];
        assert_eq!(parse_csv(unix), want);
        // CRLF line ends (also inside the quoted field) and a byte order mark.
        assert_eq!(parse_csv(&format!("\u{feff}{}", unix.replace('\n', "\r\n"))), want);
        // No final line end.
        assert_eq!(parse_csv("a,b\r\n1,2"), vec![vec!["a".to_owned(), "b".into()], vec!["1".into(), "2".into()]]);
        // Semicolons.
        assert_eq!(parse_csv_with("a;\"x;y\"\r\n", ';'), vec![vec!["a".to_owned(), "x;y".into()]]);
    }

    fn sample() -> Report {
        let mut r = Report::new("Earthwork")
            .header("Project", "Demo")
            .header("Date", "2026-11-14")
            .col("Station", ColKind::station())
            .col("Code", ColKind::Text)
            .col_total("Area", ColKind::num(2, "m²"))
            .col("Grade", ColKind::Grade { decimals: 2 });
        r.subtotals = true;
        r.group("Left");
        r.row(vec![Cell::Num(0.0), "EOP".into(), Cell::Num(1.5), Cell::Num(-0.02)]);
        r.row(vec![Cell::Num(1020.0), "A,B".into(), Cell::Num(-0.0001), Cell::Num(0.0)]);
        r.group("Right");
        r.row(vec![Cell::Num(20.0), "x<y".into(), Cell::Num(2.0)]);
        r
    }

    #[test]
    fn csv_has_headings_rows_subtotals_and_total_without_negative_zero() {
        assert_eq!(
            sample().to_csv(),
            "Station,Code,Area (m²),Grade (%)\n\
             0+000.00,EOP,1.50,-2.00\n\
             1+020.00,\"A,B\",0.00,0.00\n\
             Subtotal Left,,1.50,\n\
             0+020.00,x<y,2.00,\n\
             Subtotal Right,,2.00,\n\
             Total,,3.50,\n"
        );
    }

    #[test]
    fn table_rows_carry_group_headings() {
        let (heads, rows) = sample().table_rows();
        assert_eq!(heads, ["Station", "Code", "Area (m²)", "Grade (%)"]);
        assert_eq!(rows[0], ["Left", "", "", ""]);
        assert_eq!(rows[1], ["0+000.00", "EOP", "1.50", "-2.00"]);
        assert_eq!(rows.len(), 8);
        assert_eq!(rows[7], ["Total", "", "3.50", ""]);
    }

    #[test]
    fn html_is_self_contained_and_escaped() {
        let h = sample().to_html();
        assert!(h.starts_with("<!DOCTYPE html>"));
        assert!(h.contains("<title>Earthwork</title>"));
        assert!(h.contains("<tr><th>Project</th><td>Demo</td></tr>"));
        assert!(h.contains("<td>x&lt;y</td>"));
        assert!(h.contains("<tr class=\"group\"><th colspan=\"4\">Left</th></tr>"));
        assert!(h.contains("<tr class=\"total\"><td class=\"n\">Total</td><td></td><td class=\"n\">3.50</td><td class=\"n\"></td></tr>"));
        assert!(!h.contains("http") && !h.contains("<script") && !h.contains("<link"));
        assert!(h.contains("@media print"));
        // One shared stylesheet: the header band over the title and header lines.
        assert!(h.contains("<header class=\"band\">") && h.contains("system-ui"));
    }

    #[test]
    fn station_bearing_and_angle_columns() {
        let mut r = Report::new("t").stations(StationFormat::parse("00+00.0").unwrap()).col("S", ColKind::Station { decimals: Some(3) }).col("B", ColKind::Bearing).col("A", ColKind::Angle).col("N", ColKind::Int);
        r.row(vec![Cell::Num(1234.5), Cell::Num(std::f64::consts::FRAC_PI_4), Cell::Num(12.5), Cell::Num(7.0)]);
        assert_eq!(r.to_csv(), "S,B,A,N\n12+34.500,\"N 45°00'00.0\"\" E\",\"12°30'00.0\"\"\",7\n");
    }

    #[test]
    fn from_csv_reads_quotes_and_blocks() {
        let r = Report::from_csv("t", "A,B\n1,\"x,\"\"y\"\"\"\n\nCheck,Where,Why\nR,0+010,small\n");
        assert_eq!(r.columns.len(), 3);
        let (heads, rows) = r.table_rows();
        assert_eq!(heads, ["A", "B", ""]);
        assert_eq!(rows, [vec!["1", "x,\"y\"", ""], vec!["Check  ·  Where  ·  Why", "", ""], vec!["R", "0+010", "small"]]);
    }

    #[test]
    fn dates() {
        assert_eq!(civil_date(0), "1970-01-01");
        assert_eq!(civil_date(20_771), "2026-11-14");
        assert_eq!(fixed(-0.0004, 3), "0.000");
        assert_eq!(fixed(-0.0005, 3), "-0.001");
    }
}
