// SPDX-License-Identifier: GPL-3.0-only
//! Workflow pass, batch 8, "One station format" (A7, B16).
//!
//! Every station a message, a list or a panel row shows goes through
//! `civil_engine::format::format_station`: `1+096.678`, never the bare
//! `1096.678`. The test walks the road job on an alignment that starts at
//! station 1+000 and keeps every other number of the job (coordinates,
//! lengths, elevations) under 1000, so a bare four-digit number with
//! decimals in anything the job says can only be a station.

use super::dialogs_hunt::dispatch;
use super::profiles_hunt::{with_config, with_no_project, TestHost};
use crate::draw::Tag;
use crate::project::tests::temp_project;
use ocs_plugin_api::host::codec::entities::Line;
use ocs_plugin_api::host::codec::types::Vector3;
use ocs_plugin_api::host::{EntityType, HostApi};
use std::path::{Path, PathBuf};

/// The bare stations in `text`: four digits, a point and decimals
/// (`1096.678`, `1096.68`) that no `+` leads into, so `1+096.678` and
/// `11+096.678` are not one. A typed option echoed back (`FROM=1096.5`)
/// is the user's own text and is left out.
fn bare_stations(text: &str) -> Vec<String> {
    let b = text.as_bytes();
    let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    let mut found = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !digit(i) {
            i += 1;
            continue;
        }
        let start = i;
        while digit(i) {
            i += 1;
        }
        let whole = i - start;
        if b.get(i) != Some(&b'.') || !digit(i + 1) {
            continue;
        }
        i += 1;
        while digit(i) {
            i += 1;
        }
        let before = start.checked_sub(1).map(|k| b[k]);
        let led = matches!(before, Some(b'+' | b'.' | b'=' | b':' | b'/' | b'_'));
        // A volume or an area is no station: `8988.0 m³`.
        let unit = text[i..].starts_with(" m\u{b3}") || text[i..].starts_with(" m\u{b2}");
        if whole == 4 && !led && !unit {
            found.push(text[start..i].to_string());
        }
    }
    found
}

#[test]
fn the_scan_tells_a_bare_station_from_a_formatted_one() {
    assert_eq!(bare_stations("Curve 3: PC 1+096.678, warning: curve at 1096.678: radius 9.000 m"), ["1096.678"]);
    assert_eq!(bare_stations("stations 3000.000 to 3141.24"), ["3000.000", "3141.24"]);
    assert!(bare_stations("11+096.678, 0+100.000, 999.999 m, 12345.678, 1096 m, FROM=1096.500, AT=1096.5:12.000, fill 8988.0 m\u{b3}").is_empty());
}

/// A square of survey points, 50 m apart, 10 m high, under the road.
fn survey_csv(dir: &Path) -> PathBuf {
    let mut text = String::new();
    let mut n = 0;
    for i in -2..=9 {
        for j in -2..=9 {
            n += 1;
            text += &format!("{n},{},{},10.0,GR\n", f64::from(i) * 50.0, f64::from(j) * 50.0);
        }
    }
    let file = dir.join("survey.csv");
    std::fs::write(&file, text).unwrap();
    file
}

/// Done-when of batch 8 (A7): the road job on a road that starts at 1+000.
/// What every step, list, check, inquiry and refusal says, the files the
/// reports write for reading, and the Civil Properties rows of each object
/// hold no bare station.
#[test]
fn nothing_the_road_job_says_holds_a_bare_station() {
    let p = temp_project("stations-road-job");
    let mut host = TestHost::new();
    with_no_project(p.dir.parent().unwrap(), || dispatch(&mut host, "RD_PROJECT P"));
    let csv = survey_csv(&p.dir);
    let line = host.add_entity(EntityType::Line(Line::from_points(Vector3::new(600.0, 0.0, 0.0), Vector3::new(600.0, 200.0, 0.0))));

    // The job, by the lines its dialogs and picks dispatch.
    let job: Vec<(&str, String)> = vec![
        ("RD_POINTIMPORT", csv.display().to_string()),
        ("RD_SURFCREATE", "EG".into()),
        ("RD_ALIGNLAYOUT", "NAME=Main S=1000 AT=0,0;0,300;300,300 R=200".into()),
        ("RD_ALIGNDEFINE", format!("#{:X}@600,0 Second", u64::from(line))),
        ("RD_ALIGNSTATION", "Second S=2000".into()),
        ("RD_ALIGNSPEED", "Main 1000=50".into()),
        ("RD_ALIGNCHECK", "Main".into()),
        ("RD_PROFILESURF", "SURF=EG Main".into()),
        ("RD_PROFILEVIEW", "AT=100:900 NAME=V1 Main".into()),
        ("RD_PVI", "PTS=1000:11/1250:13/1500:12 NAME=FG L=60 V1".into()),
        ("RD_SUPERELEV", "Main".into()),
        ("RD_CORRIDOR", "PROFILE=FG ASSEMBLY=Road SURF=EG FREQ=25 Main".into()),
        ("RD_CORRIDORSURF", "Main".into()),
        ("RD_SAMPLELINES", "INC=25 NAME=SL Main".into()),
        ("RD_SECTIONVIEWS", "AT=100:-900 GROUP=SL Main".into()),
        ("RD_VOLUMES", "GROUP=SL CORRIDOR=Main SURF=EG Main".into()),
        ("RD_QUANTITIES", "GROUP=SL CORRIDOR=Main Main".into()),
        ("RD_VOLUMETABLE", "GROUP=SL CORRIDOR=Main SURF=EG AT=0:-500 Main".into()),
        ("RD_MASSHAUL", "GROUP=SL AT=100,-700 NAME=MH Main".into()),
        ("RD_VIEWFRAMES", "SCALE=1:500 SHEET=A3 TEMPLATE=plan-profile NAME=VF Main".into()),
    ];
    // What a user then asks, edits and gets refused, on that road.
    let after: Vec<(&str, &str)> = vec![
        ("RD_ALIGNLIST", ""),
        ("RD_PROFILELIST", ""),
        ("RD_PROFILELIST", "Main"),
        ("RD_ALIGNINQ", "Main AT=50,310"),
        ("RD_ALIGNCHECK", "Main"),
        ("RD_ALIGNREPORT", "Main"),
        ("RD_PROFCHECK", "FG ALIGN=Main MAXGRADE=0.5"),
        ("RD_PROFSPECCHECK", "FG ALIGN=Main"),
        ("RD_PROFREPORT", "FG ALIGN=Main STEP=50"),
        ("RD_SIGHTDIST", "Main FG REQUIRED=900 STEP=50"),
        ("RD_SIGHTDIST", "Main FG FROM=1100 TO=1050"),
        ("RD_SUPERELEV", "Main SPEED=120"),
        ("RD_SUPERVIEW", "Main AT=100:-300"),
        ("RD_PVIINSERT", "V1 NAME=FG AT=1100:11.5"),
        ("RD_PVIINSERT", "V1 NAME=FG AT=1100:11.5"),
        ("RD_PVIINSERT", "V1 NAME=FG AT=5000:11.5"),
        ("RD_PVIMOVE", "V1 NAME=FG FROM=1100 AT=1120:11.6"),
        ("RD_PVIMOVE", "V1 NAME=FG FROM=1120 AT=1400:11.6"),
        ("RD_PVICURVE", "FG ALIGN=Main STA=1250 L=400"),
        ("RD_PVICURVE", "FG ALIGN=Main STA=1250 L=80"),
        ("RD_PVIDELETE", "V1 NAME=FG AT=1120"),
        ("RD_PVIDELETE", "V1 NAME=FG AT=1333"),
        ("RD_PROFRAISE", "FG DZ=0.1 ALIGN=Main FROM=1000 TO=1300"),
        ("RD_PROFRAISE", "FG DZ=0.1 ALIGN=Main FROM=4100 TO=4200"),
        ("RD_PROFELEMENTS", "FG ALIGN=Main"),
        ("RD_CORRREGION", "Main LIST"),
        ("RD_CORRREGION", "Main ADD FROM=1100 TO=1200 ASSEMBLY=Road"),
        ("RD_CORRREGION", "Main SPLIT AT=1150"),
        ("RD_CORRREGION", "Main SPLIT AT=1150"),
        ("RD_CORRREGION", "Main ADD FROM=1120 TO=1180 ASSEMBLY=Road"),
        ("RD_CORRREGION", "Main MOVE AT=1150 TO=1160"),
        ("RD_CORRREGION", "Main MOVE AT=1160 TO=4000"),
        ("RD_CORRREGION", "Main LIST"),
        ("RD_CORREDGE", "Main LIST"),
        ("RD_SECTIONREPORT", "Main GROUP=SL"),
        ("RD_SAMPLELINES", "INC=25 NAME=SL2 FROM=1100 TO=1200 Main"),
        ("RD_SAMPLELINES", "INC=25 NAME=SL3 FROM=4100 TO=4200 Main"),
        ("RD_STAKEOUT", "Main PROFILE=FG"),
        ("RD_PVI", "PTS=900:11/1250:13 NAME=FG2 V1"),
        ("RD_ALIGNSPLIT", "Main AT=1000"),
        ("RD_ALIGNSPLIT", "Main AT=4000"),
        ("RD_ALIGNSTATION", "Main EQ=1300:2300"),
        ("RD_ALIGNSTATION", "Main"),
        ("RD_ALIGNLIST", ""),
        ("RD_ALIGNSTATION", "Main DEL=1"),
        ("RD_PIINSERT", "Main AT=0,150"),
        ("RD_REBUILD", ""),
        ("RD_ALIGNSPLIT", "Main AT=1100"),
        ("RD_ALIGNLIST", ""),
    ];

    let mut said: Vec<(String, String)> = Vec::new();
    let run = |host: &mut TestHost, said: &mut Vec<(String, String)>, line: String| {
        host.infos.clear();
        host.errors.clear();
        with_config(&p, || dispatch(host, &line));
        for text in host.infos.iter().chain(&host.errors) {
            said.push((line.clone(), text.clone()));
        }
        host.errors.is_empty()
    };
    for (cmd, args) in &job {
        if *cmd == "RD_CORRIDOR" {
            crate::project::tests::save_road_copy(&p, "Road", 0.5);
        }
        assert!(run(&mut host, &mut said, format!("{cmd} {args}")), "{cmd} {args}: {:?}", host.errors);
        // The panel reads each object as the job stands, before the edits
        // below move or split anything.
        if *cmd == "RD_VIEWFRAMES" {
            let p = crate::project::Project::open(p.dir.parent().unwrap(), "P").unwrap();
            let tags = [Tag::alignment("Main"), Tag::alignment("Second"), Tag::profile_view("V1"), Tag::profile("V1", "FG"), Tag::corridor("Main"), Tag::sample_lines("Main", "SL"), Tag::section_views("Main", "SL")];
            for tag in &tags {
                let data = crate::panels::selection_data(&p, tag);
                assert!(data.is_some(), "{tag:?} is in the project");
                for row in crate::panels::properties_rows(Some("P"), Some(tag), data.as_ref()) {
                    said.push((format!("Civil Properties, {} '{}'", tag.kind, tag.name), row.join(" | ")));
                }
            }
        }
    }
    let mut refused = 0;
    for (cmd, args) in &after {
        if !run(&mut host, &mut said, format!("{cmd} {args}").trim().to_string()) {
            refused += 1;
        }
    }
    // The reports written for reading (text and CSV), as they stand.
    let mut files = vec![p.dir.clone()];
    while let Some(dir) = files.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            let report = path.components().any(|c| c.as_os_str() == "reports") && path.extension().is_some_and(|x| x == "txt");
            if path.is_dir() {
                files.push(path);
            } else if report {
                said.push((format!("file {}", path.strip_prefix(&p.dir).unwrap().display()), std::fs::read_to_string(&path).unwrap_or_default()));
            }
        }
    }

    if let Ok(out) = std::env::var("B8_SAID") {
        let text: String = said.iter().map(|(line, text)| format!("[{line}] {text}\n")).collect();
        std::fs::write(out, text).unwrap();
    }
    assert!(said.len() > 250, "only {} lines said: the walk lost them", said.len());
    assert!((5..=20).contains(&refused), "{refused} of the lines after the job were refused: the refusals are part of what is read, and most lines must run");
    let with_plus = said.iter().filter(|(_, t)| t.contains("1+")).count();
    assert!(with_plus > 60, "only {with_plus} lines show a station of the road: the walk is not saying stations");
    let bare: Vec<String> = said.iter().flat_map(|(line, text)| bare_stations(text).into_iter().map(move |s| format!("[{line}] {s} in: {text}"))).collect();
    assert!(bare.is_empty(), "{} bare stations in what the road job says:\n{}", bare.len(), bare.join("\n"));
}
