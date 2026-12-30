// SPDX-License-Identifier: GPL-3.0-or-later
//! Where reports go: CSV and HTML files in the project's `reports/`, and a
//! table drawn in the drawing on [`LAYER_REPORT_TABLE`]. The reports
//! themselves are [`civil_engine::report::Report`]s; this module only
//! writes and draws them.

use std::path::{Path, PathBuf};

use civil_engine::report::Report;
use civil_engine::report_sources::Meta;
use ocs_plugin_api::host::EntityType;

use crate::project::Project;

/// The layer report tables are drawn on.
pub const LAYER_REPORT_TABLE: &str = "C-ANNO-RPT";

/// Which files a report writes (`OUT=`): both by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    Both,
    Csv,
    Html,
}

impl Output {
    pub const ALL: [Self; 3] = [Self::Both, Self::Csv, Self::Html];

    pub fn parse(v: &str) -> Result<Self, String> {
        match v.to_ascii_lowercase().as_str() {
            "both" | "all" => Ok(Self::Both),
            "csv" => Ok(Self::Csv),
            "html" => Ok(Self::Html),
            _ => Err(format!("OUT={v}: write csv, html or both")),
        }
    }

    pub fn token(self) -> &'static str {
        match self {
            Self::Both => "both",
            Self::Csv => "csv",
            Self::Html => "html",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Both => "CSV and HTML",
            Self::Csv => "CSV only",
            Self::Html => "HTML only (printable page)",
        }
    }
}

/// The files a report wrote.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Written {
    pub csv: Option<PathBuf>,
    pub html: Option<PathBuf>,
}

impl Written {
    /// `CSV <path>, HTML <full path>` for the message.
    pub fn text(&self) -> String {
        let mut parts = Vec::new();
        if let Some(c) = &self.csv {
            parts.push(format!("CSV {}", c.display()));
        }
        if let Some(h) = &self.html {
            parts.push(format!("HTML {}", h.display()));
        }
        parts.join(", ")
    }
}

/// The report header every command uses: the project, today's date, and
/// the station format of `alignment` (the project's when none).
pub fn meta(p: &Project, alignment: Option<&str>) -> Meta {
    let mut m = Meta::new(&p.name, &civil_engine::report::today());
    m.stations = match alignment {
        Some(a) => p.label_set_for(a).station_format,
        None => p.label_set().station_format,
    };
    m
}

/// The project's `reports/` folder, made if needed.
pub fn reports_dir(p: &Project) -> Result<PathBuf, String> {
    let dir = p.dir.join("reports");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    Ok(dir)
}

/// Write `r` as `reports/<stem>.csv` and/or `.html`. A file of the other
/// kind left from an earlier run is kept. Every report the plugin writes
/// passes here, so this is where its notes name the buttons: a note comes
/// from the engine's sources as well as from the commands, and neither
/// passes `report` (`The project has no parcels (RD_PARCEL).`).
pub fn write(p: &Project, stem: &str, r: &Report, out: Output) -> Result<Written, String> {
    let named;
    let r = if r.notes.iter().any(|n| n.contains("RD_")) {
        named = Report { notes: r.notes.iter().map(|n| crate::commands::name_the_buttons(n)).collect(), ..r.clone() };
        &named
    } else {
        r
    };
    let dir = reports_dir(p)?;
    let stem = crate::project::file_stem(stem);
    let mut w = Written::default();
    let put = |path: PathBuf, text: String| -> Result<PathBuf, String> {
        civil_engine::project::write_atomic(&path, text)?;
        Ok(path)
    };
    if out != Output::Html {
        w.csv = Some(put(dir.join(format!("{stem}.csv")), r.to_csv())?);
    }
    if out != Output::Csv {
        w.html = Some(put(dir.join(format!("{stem}.html")), r.to_html())?);
    }
    Ok(w)
}

/// The HTML page of an older report's CSV, written beside it
/// (`<name>.html` next to `<name>.csv`); the CSV itself is untouched.
/// Returns the page's path.
pub fn html_beside(csv_path: &Path, csv: &str, title: &str, project: &str) -> Result<PathBuf, String> {
    let r = Report::from_csv(title, csv).header("Project", project).header("Date", civil_engine::report::today());
    let path = csv_path.with_extension("html");
    civil_engine::history::write(&path, r.to_html()).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    Ok(path)
}

/// The entities of `r` drawn as a table with its upper-left corner at
/// `origin` (drawing x, y), text height `h`, on [`LAYER_REPORT_TABLE`].
pub fn table_entities(r: &Report, origin: [f64; 2], h: f64) -> Vec<EntityType> {
    let (heads, rows) = r.table_rows();
    let heads: Vec<&str> = heads.iter().map(String::as_str).collect();
    let object = r.header.iter().find(|(k, _)| k != "Project" && k != "Date").map(|(_, v)| format!(" — {v}")).unwrap_or_default();
    crate::geotable::layout_on(&format!("{}{object}", r.title), &heads, &rows, origin, h, LAYER_REPORT_TABLE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::report::{Cell, ColKind};

    #[test]
    fn writes_csv_and_html_and_draws() {
        let p = crate::project::tests::temp_project("rptout");
        let mut r = Report::new("Demo").header("Alignment", "L1").col("Station", ColKind::station()).col("Z", ColKind::metres());
        r.row(vec![Cell::Num(10.0), Cell::Num(-0.0001)]);
        let w = write(&p, "L1_Demo", &r, Output::Both).unwrap();
        assert_eq!(std::fs::read_to_string(w.csv.as_ref().unwrap()).unwrap(), "Station,Z (m)\n0+010.00,0.000\n");
        assert!(std::fs::read_to_string(w.html.as_ref().unwrap()).unwrap().contains("<td class=\"n\">0+010.00</td>"));
        assert!(w.text().contains("HTML ") && w.text().contains("L1_Demo.html"));
        let only = write(&p, "L1_Only", &r, Output::Html).unwrap();
        assert!(only.csv.is_none() && only.html.is_some());
        let ents = table_entities(&r, [0.0, 0.0], 2.0);
        assert!(ents.iter().all(|e| e.common().layer == LAYER_REPORT_TABLE));
        let texts: Vec<String> = ents.iter().filter_map(|e| match e { EntityType::Text(t) => Some(t.value.clone()), _ => None }).collect();
        assert_eq!(texts, ["Demo — L1", "Station", "Z (m)", "0+010.00", "0.000"]);
        assert_eq!(Output::parse("HTML"), Ok(Output::Html));
        assert!(Output::parse("pdf").is_err());
    }

    /// A note names the button, whoever wrote it: the engine's sources
    /// name a command, and a note does not pass `report`.
    #[test]
    fn a_written_report_names_the_button_in_its_notes() {
        let p = crate::project::tests::temp_project("rptout-notes");
        let mut r = Report::new("Demo").col("Z", ColKind::metres());
        r.notes = vec!["The project has no parcels (RD_PARCEL).".into(), "Type RD_PARCEL AREA=500 for lots of 500 m².".into()];
        let w = write(&p, "Notes", &r, Output::Both).unwrap();
        let path = civil_ribbon::place_of_line("RD_PARCEL").unwrap().full_path();
        // The page writes `&` as an entity.
        for (file, path) in [(w.csv.unwrap(), path.clone()), (w.html.unwrap(), path.replace('&', "&amp;"))] {
            let text = std::fs::read_to_string(file).unwrap();
            assert!(text.contains(&format!("The project has no parcels ({path}).")) && !text.contains("(RD_PARCEL)"), "{text}");
            assert!(text.contains("RD_PARCEL AREA=500"), "a line to type stays: {text}");
        }
        assert_eq!(r.notes[0], "The project has no parcels (RD_PARCEL).", "the report itself is not changed");
    }

    #[test]
    fn html_beside_keeps_the_csv() {
        let p = crate::project::tests::temp_project("rptout-beside");
        let dir = reports_dir(&p).unwrap();
        let csv = dir.join("A_PI.csv");
        std::fs::write(&csv, "PI,Station\n1,0+000.000\n").unwrap();
        let h = html_beside(&csv, "PI,Station\n1,0+000.000\n", "PI Report", "Demo").unwrap();
        assert_eq!(h, dir.join("A_PI.html"));
        let text = std::fs::read_to_string(h).unwrap();
        assert!(text.contains("<th>PI</th><th>Station</th>") && text.contains("<td>0+000.000</td>"));
        assert_eq!(std::fs::read_to_string(csv).unwrap(), "PI,Station\n1,0+000.000\n");
    }
}
