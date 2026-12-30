// SPDX-License-Identifier: GPL-3.0-or-later
//! Profile spec check results (`RD_PROFSPECCHECK`): the issues of a
//! design profile, kept with the project (`profile-issues/<alignment>.json`)
//! and drawn on profile views of its alignment as numbered yellow circles
//! at each problem, and as a table (No. | Station | Issue) where the user
//! put it. Both go on `C-PROF-ISSUE`: the markers are part of the view's
//! drawing (redrawn with it), the table carries its own `PISSUE` tag.
//! Beside each circle a short text label with a leader says what is wrong
//! ("2: Grade 9 % > 8 % max"), on `C-PROF-ISSUE-TXT` so the text can be
//! turned off and the numbers kept. [`summary`] is the one-line readout.

use civil_engine::alignment::Alignment;
use civil_engine::names::find_stored;
use civil_engine::profile::ProfileData;
use ocs_plugin_api::host::codec::entities::{Circle, Line, Text, TextHorizontalAlignment, TextVerticalAlignment};
use ocs_plugin_api::host::codec::types::{Color, Vector3};
use ocs_plugin_api::host::EntityType;
use serde::{Deserialize, Serialize};

use crate::pview::{Frame, ProfileView};

/// Numbered issue markers of a profile spec check, and its table.
pub const LAYER_PROF_ISSUE: &str = "C-PROF-ISSUE";
/// The short text label and leader of each issue marker.
pub const LAYER_PROF_ISSUE_TXT: &str = "C-PROF-ISSUE-TXT";
/// Yellow (ACI 2), set on each marker entity so it shows whatever the
/// layer's colour is.
pub const ISSUE_COLOR: i16 = 2;

/// One issue as the check found it, in displayed stations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueRow {
    pub number: usize,
    pub station: f64,
    /// The end of a range (a tangent, a run of samples).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<f64>,
    pub note: String,
    /// A target rather than a hard rule (the designer's "review" items).
    #[serde(default)]
    pub review: bool,
    /// The rule it breaks, in a word or two ("grade", "ponding"), as the
    /// readout counts by it. Empty in a check stored before labels existed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rule: String,
    /// The issue in a few words, for its label on the view. Empty in an
    /// old check: the label then carries the note.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub short: String,
}

impl IssueRow {
    /// The station column of the report and the messages: a point, or
    /// `from - to`, in the default station format.
    pub fn station_text(&self) -> String {
        self.station_text_in(crate::draw::StationFormat::default())
    }

    /// The station column in the alignment's format (the drawn table).
    pub fn station_text_in(&self, fmt: crate::draw::StationFormat) -> String {
        match self.to {
            Some(t) => format!("{} - {}", fmt.format(self.station), fmt.format(t)),
            None => fmt.format(self.station),
        }
    }

    /// The label drawn beside the marker: "2: Grade 9 % > 8 % max".
    pub fn label_text(&self) -> String {
        let what = if self.short.is_empty() { self.note.trim_end_matches(" (review)") } else { &self.short };
        format!("{}: {what}{}", self.number, if self.review { " (review)" } else { "" })
    }

    /// Where the marker goes: the middle of a range.
    pub fn marker_station(&self) -> f64 {
        self.to.map_or(self.station, |t| (self.station + t) / 2.0)
    }
}

/// The last check of one profile: what was checked against, its issues
/// and where its table is drawn (if it was).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueRecord {
    pub alignment: String,
    pub profile: String,
    /// What it was checked against, for the table title and report
    /// ("EG, 2 catch basins, BOW").
    #[serde(default)]
    pub against: String,
    pub issues: Vec<IssueRow>,
    /// Upper-left corner of the drawn table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<[f64; 2]>,
}

impl IssueRecord {
    /// The table's tag name: "alignment/profile".
    pub fn key(&self) -> String {
        format!("{}/{}", self.alignment, self.profile)
    }

    /// Whether it can be drawn: names filled in and finite numbers.
    pub fn drawable(&self) -> bool {
        !self.alignment.is_empty()
            && !self.profile.is_empty()
            && self.issues.iter().all(|i| i.station.is_finite() && i.to.is_none_or(f64::is_finite))
            && self.table.is_none_or(|t| t.iter().all(|x| x.is_finite()))
    }
}

fn yellow_text(s: String, at: (f64, f64), h: f64) -> EntityType {
    let p = Vector3::new(at.0, at.1, 0.0);
    let mut t = Text::with_value(s, p).with_height(h);
    t.horizontal_alignment = TextHorizontalAlignment::Center;
    t.vertical_alignment = TextVerticalAlignment::Middle;
    t.alignment_point = Some(p);
    t.common.layer = LAYER_PROF_ISSUE.into();
    t.common.color = Color::from_index(ISSUE_COLOR);
    EntityType::Text(t)
}

/// Radius of a numbered circle: the number fits with a little room.
pub fn marker_radius(number: usize, h: f64) -> f64 {
    (0.9 * h).max(crate::plabel::width(&number.to_string(), h) / 2.0 + 0.3 * h)
}

/// A circle marker's centre for issue `i` of `record` in view `v`:
/// drawing x at the issue's station, y so the circle sits on the design
/// line, stacked above earlier markers at the same spot. `None` when the
/// profile has no elevation there or the station is outside the view.
pub fn marker_centres(v: &ProfileView, a: &Alignment, frame: &Frame, profile: &civil_engine::profile::Profile, record: &IssueRecord, h: f64) -> Vec<(usize, (f64, f64), f64)> {
    let mut out: Vec<(usize, (f64, f64), f64)> = Vec::new();
    for i in &record.issues {
        let sta = a.station_to_internal(i.marker_station());
        if sta < frame.sta0 - 1e-6 || sta > frame.sta1 + 1e-6 {
            continue;
        }
        let Some(z) = profile.elevation_at(sta) else { continue };
        let (x, y) = frame.xy(v, sta, z);
        let r = marker_radius(i.number, h);
        // Stack over a marker already placed within a diameter of this x.
        let top = out.iter().filter(|(_, c, rr)| (c.0 - x).abs() < r + rr).map(|(_, c, rr)| c.1 + rr).fold(y, f64::max);
        let cy = if top > y { top + 0.2 * h + r } else { y + r };
        out.push((i.number, (x, cy), r));
    }
    out
}

/// The markers of every record on view `v`: a yellow circle with the
/// issue number inside at each problem's station on the design line.
pub fn issue_markers(v: &ProfileView, a: &Alignment, profiles: &[ProfileData], records: &[IssueRecord], h: f64) -> Vec<EntityType> {
    let frame = Frame::new(a, profiles, v);
    let names: Vec<&str> = profiles.iter().map(|p| p.name.as_str()).collect();
    let mut out = Vec::new();
    // Labels are placed over all the view's markers at once, so those of
    // two checked profiles keep clear of each other too.
    let mut labels: Vec<(Vec<(usize, (f64, f64), f64)>, Vec<String>)> = Vec::new();
    for rec in records {
        let Some(i) = find_stored(&names, &rec.profile) else { continue };
        let Ok(prof) = profiles[i].profile() else { continue };
        let centres = marker_centres(v, a, &frame, &prof, rec, h);
        let texts: Vec<String> = centres.iter().filter_map(|(n, ..)| rec.issues.iter().find(|i| i.number == *n)).map(IssueRow::label_text).collect();
        labels.push((centres.clone(), texts));
        for (number, (x, y), r) in centres {
            let mut c = Circle::from_center_radius(Vector3::new(x, y, 0.0), r);
            c.common.layer = LAYER_PROF_ISSUE.into();
            c.common.color = Color::from_index(ISSUE_COLOR);
            out.push(EntityType::Circle(c));
            out.push(yellow_text(number.to_string(), (x, y), h));
        }
    }
    let markers: Vec<_> = labels.iter().flat_map(|(m, _)| m.iter().copied()).collect();
    let texts: Vec<String> = labels.into_iter().flat_map(|(_, t)| t).collect();
    out.extend(label_entities(&place_labels(&markers, &texts, h), h));
    out
}

/// One placed label: its text, the left-middle point of the text, and the
/// leader from the circle's edge to just before the text.
#[derive(Debug, Clone, PartialEq)]
pub struct LabelPlace {
    pub number: usize,
    pub text: String,
    pub at: (f64, f64),
    pub leader: [(f64, f64); 2],
}

/// Where the label of each marker goes. `markers` are [`marker_centres`]'
/// circles (number, centre, radius) and `texts` the label of each, in the
/// same order. A label starts up and to the right of its circle; while its
/// box would cover a circle or an earlier label it steps up a line, so
/// labels of close issues are staggered, never piled on each other.
pub fn place_labels(markers: &[(usize, (f64, f64), f64)], texts: &[String], h: f64) -> Vec<LabelPlace> {
    // Boxes as (x0, y0, x1, y1).
    type B = (f64, f64, f64, f64);
    let hits = |a: &B, b: &B| a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3;
    let circles: Vec<B> = markers.iter().map(|&(_, c, r)| (c.0 - r, c.1 - r, c.0 + r, c.1 + r)).collect();
    let mut placed: Vec<B> = Vec::new();
    let mut out = Vec::new();
    for (&(number, c, r), text) in markers.iter().zip(texts) {
        let w = crate::plabel::width(text, h);
        let x = c.0 + r + 1.2 * h;
        let mut y = c.1 + r + h;
        let boxed = |y: f64| (x - 0.3 * h, y - 0.7 * h, x + w + 0.3 * h, y + 0.7 * h);
        // Bounded: a view with hundreds of issues at one spot still ends.
        for _ in 0..200 {
            let b = boxed(y);
            if !circles.iter().chain(&placed).any(|o| hits(&b, o)) {
                break;
            }
            y += 1.5 * h;
        }
        placed.push(boxed(y));
        // The leader leaves the circle's edge toward the text's start.
        let end = (x - 0.3 * h, y);
        let (dx, dy) = (end.0 - c.0, end.1 - c.1);
        let d = dx.hypot(dy).max(1e-9);
        out.push(LabelPlace { number, text: text.clone(), at: (x, y), leader: [(c.0 + r * dx / d, c.1 + r * dy / d), end] });
    }
    out
}

/// The label entities of `places`: a leader line and a left-aligned
/// yellow text each, on [`LAYER_PROF_ISSUE_TXT`].
fn label_entities(places: &[LabelPlace], h: f64) -> Vec<EntityType> {
    let mut out = Vec::new();
    for l in places {
        let [a, b] = l.leader;
        let mut line = Line::from_points(Vector3::new(a.0, a.1, 0.0), Vector3::new(b.0, b.1, 0.0));
        line.common.layer = LAYER_PROF_ISSUE_TXT.into();
        line.common.color = Color::from_index(ISSUE_COLOR);
        out.push(EntityType::Line(line));
        let p = Vector3::new(l.at.0, l.at.1, 0.0);
        let mut t = Text::with_value(l.text.clone(), p).with_height(h);
        t.horizontal_alignment = TextHorizontalAlignment::Left;
        t.vertical_alignment = TextVerticalAlignment::Middle;
        t.alignment_point = Some(p);
        t.common.layer = LAYER_PROF_ISSUE_TXT.into();
        t.common.color = Color::from_index(ISSUE_COLOR);
        out.push(EntityType::Text(t));
    }
    out
}

/// The quick readout of a check, one line: how many issues must be fixed
/// and how many are only to review, each counted by rule in the order the
/// rules first appear: "5 issues: 3 to fix (2 grade, 1 ponding); 2 to
/// review (1 grade, 1 back of walk)". No issues: "No issues". (A check
/// stored before 2026-12-02 may still count "ground fit": the distance
/// from the ground is information since, not an issue.)
pub fn summary(issues: &[IssueRow]) -> String {
    if issues.is_empty() {
        return "No issues".into();
    }
    let by_rule = |review: bool| {
        let mut counts: Vec<(&str, usize)> = Vec::new();
        for i in issues.iter().filter(|i| i.review == review) {
            let rule = if i.rule.is_empty() { "other" } else { i.rule.as_str() };
            match counts.iter_mut().find(|(r, _)| *r == rule) {
                Some((_, n)) => *n += 1,
                None => counts.push((rule, 1)),
            }
        }
        let n: usize = counts.iter().map(|(_, n)| n).sum();
        let list = counts.iter().map(|(r, n)| format!("{n} {r}")).collect::<Vec<_>>().join(", ");
        (n, if n == 0 { String::new() } else { format!(" ({list})") })
    };
    let (fix, fix_list) = by_rule(false);
    let (review, review_list) = by_rule(true);
    format!("{} issue{}: {fix} to fix{fix_list}; {review} to review{review_list}", issues.len(), if issues.len() == 1 { "" } else { "s" })
}

/// The table's header and rows.
pub fn rows(record: &IssueRecord, fmt: crate::draw::StationFormat) -> (Vec<&'static str>, Vec<Vec<String>>) {
    let heads = vec!["No.", "Station", "Issue"];
    let rows = record.issues.iter().map(|i| vec![i.number.to_string(), i.station_text_in(fmt), i.note.clone()]).collect();
    (heads, rows)
}

/// The table's title.
pub fn title(record: &IssueRecord) -> String {
    format!("Profile Check: {} ({})", record.profile, record.alignment)
}

/// The table (No. | Station | Issue) with its upper-left corner at
/// `origin` and text height `h`, on [`LAYER_PROF_ISSUE`].
pub fn table_entities(record: &IssueRecord, origin: [f64; 2], h: f64, fmt: crate::draw::StationFormat) -> Vec<EntityType> {
    let (heads, rows) = rows(record, fmt);
    crate::geotable::layout_on(&title(record), &heads, &rows, origin, h, LAYER_PROF_ISSUE)
}

/// The report file's text: what was checked, then one line per issue.
pub fn report_text(record: &IssueRecord, params_line: &str) -> String {
    let mut t = format!("Profile check: {} on {}\nChecked against: {}\n{params_line}\n\n", record.profile, record.alignment, record.against);
    if record.issues.is_empty() {
        t.push_str("No issues: the profile meets the design spec.\n");
        return t;
    }
    t.push_str(&format!("{}\n", summary(&record.issues)));
    for i in &record.issues {
        t.push_str(&format!("{:>3}  {:<22} {}\n", i.number, i.station_text(), i.note));
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::data::AlignmentData;
    use civil_engine::profile::{Pvi, Source};
    use civil_engine::Point;

    fn align() -> Alignment {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 0.0), None)];
        Alignment::new(&AlignmentData { name: Some("Main".into()), sta_start: Some(1000.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
    }

    fn fg() -> ProfileData {
        ProfileData {
            name: "FG".into(),
            alignment: "Main".into(),
            source: Source::Layout,
            pvis: vec![Pvi::new(1000.0, 100.0), Pvi::new(1200.0, 102.0)],
            ..Default::default()
        }
    }

    fn record(issues: Vec<IssueRow>) -> IssueRecord {
        IssueRecord { alignment: "Main".into(), profile: "FG".into(), against: "EG".into(), issues, table: None }
    }

    fn row(number: usize, station: f64, to: Option<f64>) -> IssueRow {
        IssueRow { number, station, to, note: format!("issue {number}"), review: false, rule: String::new(), short: String::new() }
    }

    /// A circle and its number per issue, yellow, sitting on the design
    /// line at the issue's station (the middle of a range), sized by h.
    #[test]
    fn markers_sit_on_the_design_line_at_each_station() {
        let a = align();
        let v = ProfileView::new("V1", "Main", [500.0, 300.0]);
        let profiles = [fg()];
        let rec = record(vec![row(1, 1050.0, None), row(2, 1100.0, Some(1140.0))]);
        let ents = issue_markers(&v, &a, &profiles, &[rec], 2.0);
        // Two circles and numbers, then a leader and a label for each.
        assert_eq!(ents.len(), 8);
        let frame = Frame::new(&a, &profiles, &v);
        let (x1, y1) = frame.xy(&v, 1050.0, 100.5);
        let r1 = marker_radius(1, 2.0);
        match &ents[0] {
            EntityType::Circle(c) => {
                assert_eq!((c.center.x, c.center.y, c.radius), (x1, y1 + r1, r1));
                assert_eq!(c.common.layer, LAYER_PROF_ISSUE);
                assert_eq!(c.common.color, Color::from_index(2));
            }
            e => panic!("{e:?}"),
        }
        match &ents[1] {
            EntityType::Text(t) => {
                assert_eq!(t.value, "1");
                assert_eq!(t.height, 2.0);
                assert_eq!((t.alignment_point.unwrap().x, t.alignment_point.unwrap().y), (x1, y1 + r1));
                assert_eq!(t.common.color, Color::from_index(2));
            }
            e => panic!("{e:?}"),
        }
        // The range's marker is at its middle, 1+120.
        let (x2, y2) = frame.xy(&v, 1120.0, 101.2);
        match &ents[2] {
            EntityType::Circle(c) => assert_eq!((c.center.x, c.center.y), (x2, y2 + marker_radius(2, 2.0))),
            e => panic!("{e:?}"),
        }
    }

    /// Two issues at one station stack upward; a station outside the view
    /// or off the profile draws nothing.
    #[test]
    fn markers_stack_and_skip_what_is_off_the_view() {
        let a = align();
        let mut v = ProfileView::new("V1", "Main", [0.0, 0.0]);
        v.from = Some(1000.0);
        v.to = Some(1100.0);
        let profiles = [fg()];
        let rec = record(vec![row(1, 1050.0, None), row(2, 1050.0, None), row(3, 1150.0, None)]);
        let ents = issue_markers(&v, &a, &profiles, &[rec], 2.0);
        assert_eq!(ents.len(), 8, "the issue at 1+150 is outside the view");
        let centres: Vec<(f64, f64)> = ents
            .iter()
            .filter_map(|e| match e {
                EntityType::Circle(c) => Some((c.center.x, c.center.y)),
                _ => None,
            })
            .collect();
        assert_eq!(centres[0].0, centres[1].0);
        assert!(centres[1].1 > centres[0].1 + marker_radius(1, 2.0), "{centres:?}");
        // A record of a profile the view does not show draws nothing.
        let other = IssueRecord { profile: "Nope".into(), ..record(vec![row(1, 1050.0, None)]) };
        assert!(issue_markers(&v, &a, &profiles, &[other], 2.0).is_empty());
    }

    #[test]
    fn the_table_lists_number_station_and_note() {
        let rec = record(vec![row(1, 1050.0, None), row(2, 1100.0, Some(1140.0))]);
        let (heads, rows) = rows(&rec, crate::draw::StationFormat::default());
        assert_eq!(heads, ["No.", "Station", "Issue"]);
        assert_eq!(rows, [vec!["1".to_string(), "1+050.00".into(), "issue 1".into()], vec!["2".into(), "1+100.00 - 1+140.00".into(), "issue 2".into()]]);
        let ents = table_entities(&rec, [10.0, 20.0], 2.0, crate::draw::StationFormat::default());
        // Title + 3 × 3 cells + 4 horizontal + 4 vertical lines, on the issue layer.
        assert_eq!(ents.len(), 1 + 9 + 4 + 4);
        assert!(ents.iter().all(|e| e.common().layer == LAYER_PROF_ISSUE));
        let texts: Vec<&str> = ents
            .iter()
            .filter_map(|e| match e {
                EntityType::Text(t) => Some(t.value.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts[0], "Profile Check: FG (Main)");
        assert!(texts.contains(&"1+100.00 - 1+140.00") && texts.contains(&"issue 2"));
        let report = report_text(&rec, "Rules: x");
        assert!(report.starts_with("Profile check: FG on Main\nChecked against: EG\nRules: x\n\n2 issues: 2 to fix (2 other); 0 to review\n  1  1+050.00"), "{report}");
        assert!(report_text(&record(vec![]), "").contains("No issues"));
    }

    fn ruled(number: usize, rule: &str, short: &str, review: bool) -> IssueRow {
        IssueRow { review, rule: rule.into(), short: short.into(), ..row(number, 1000.0, None) }
    }

    /// The readout counts what must be fixed and what is only to review,
    /// each by rule in the order the rules appear.
    #[test]
    fn the_summary_counts_by_severity_and_rule() {
        assert_eq!(summary(&[]), "No issues");
        assert_eq!(summary(&[ruled(1, "grade", "", false)]), "1 issue: 1 to fix (1 grade); 0 to review");
        let issues = [
            ruled(1, "grade", "", false),
            ruled(2, "ponding", "", false),
            ruled(3, "grade", "", true),
            ruled(4, "grade", "", false),
            ruled(5, "ground fit", "", true),
        ];
        assert_eq!(summary(&issues), "5 issues: 3 to fix (2 grade, 1 ponding); 2 to review (1 grade, 1 ground fit)");
        assert_eq!(summary(&[ruled(1, "grade", "", true)]), "1 issue: 0 to fix; 1 to review (1 grade)");
        // A check stored before rules were kept still counts.
        assert_eq!(summary(&[row(1, 1000.0, None), row(2, 1000.0, None)]), "2 issues: 2 to fix (2 other); 0 to review");
    }

    /// The label is the number and the short text; a review item says so;
    /// an old record without a short text carries its note.
    #[test]
    fn the_label_is_number_and_short_text() {
        assert_eq!(ruled(2, "grade", "Grade 9 % > 8 % max", false).label_text(), "2: Grade 9 % > 8 % max");
        assert_eq!(ruled(3, "grade", "Grade 0.4 % < 0.5 % target", true).label_text(), "3: Grade 0.4 % < 0.5 % target (review)");
        assert_eq!(row(4, 1000.0, None).label_text(), "4: issue 4");
        let old = IssueRow { review: true, note: "60 mm above ground, over the 55 mm target (review)".into(), ..row(5, 1000.0, None) };
        assert_eq!(old.label_text(), "5: 60 mm above ground, over the 55 mm target (review)");
    }

    /// A label sits up and to the right of its circle with a leader from
    /// the circle's edge; labels that would overlap are staggered upward
    /// and none covers a circle.
    #[test]
    fn labels_are_led_from_the_circle_and_staggered() {
        let h = 2.0;
        let r = marker_radius(1, h);
        let texts: Vec<String> = ["1: Grade 9 % > 8 % max", "2: Low point, no CB: ponds", "3: CB with no PVI"].iter().map(|s| s.to_string()).collect();
        // Two markers 3 units apart (their labels would collide) and one far away.
        let markers = [(1, (100.0, 50.0), r), (2, (103.0, 50.0), r), (3, (400.0, 50.0), r)];
        let l = place_labels(&markers, &texts, h);
        assert_eq!(l.len(), 3);
        assert_eq!((l[0].number, l[0].text.as_str()), (1, "1: Grade 9 % > 8 % max"));
        // Alone, a label is one text height above the circle's top.
        assert_eq!(l[2].at, (400.0 + r + 1.2 * h, 50.0 + r + h));
        // The leader starts on the circle and ends just left of the text.
        for (m, p) in markers.iter().zip(&l) {
            let [a, b] = p.leader;
            assert!(((a.0 - m.1 .0).hypot(a.1 - m.1 .1) - r).abs() < 1e-9, "{p:?}");
            assert_eq!(b, (p.at.0 - 0.3 * h, p.at.1));
        }
        // Text boxes (x from the anchor, the text's width, one height tall)
        // overlap neither each other nor any circle.
        let boxes: Vec<(f64, f64, f64, f64)> = l.iter().map(|p| (p.at.0, p.at.1 - h / 2.0, p.at.0 + crate::plabel::width(&p.text, h), p.at.1 + h / 2.0)).collect();
        let hits = |a: &(f64, f64, f64, f64), b: &(f64, f64, f64, f64)| a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3;
        for i in 0..boxes.len() {
            for j in i + 1..boxes.len() {
                assert!(!hits(&boxes[i], &boxes[j]), "{:?} {:?}", l[i], l[j]);
            }
            for &(_, c, r) in &markers {
                assert!(!hits(&boxes[i], &(c.0 - r, c.1 - r, c.0 + r, c.1 + r)), "{:?}", l[i]);
            }
        }
        assert!(l[1].at.1 > l[0].at.1, "the second label steps up: {l:?}");
        // Markers stacked at one spot get one label each, stacked too.
        let stacked = [(1, (100.0, 50.0), r), (2, (100.0, 50.0 + 2.0 * r + 0.2 * h), r)];
        let s = place_labels(&stacked, &texts[..2], h);
        assert!(s[1].at.1 >= s[0].at.1 + 1.4 * h, "{s:?}");
        // Drawn: a leader and a left-aligned yellow text on the text layer.
        let ents = label_entities(&l, h);
        assert_eq!(ents.len(), 6);
        assert!(ents.iter().all(|e| e.common().layer == LAYER_PROF_ISSUE_TXT && e.common().color == Color::from_index(ISSUE_COLOR)));
        match &ents[1] {
            EntityType::Text(t) => {
                assert_eq!((t.value.as_str(), t.height), ("1: Grade 9 % > 8 % max", h));
                assert_eq!(t.horizontal_alignment, TextHorizontalAlignment::Left);
            }
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn a_record_round_trips_and_damaged_ones_are_not_drawable() {
        let mut rec = record(vec![row(1, 1050.0, None)]);
        rec.table = Some([1.0, 2.0]);
        let json = serde_json::to_string(&rec).unwrap();
        assert_eq!(serde_json::from_str::<IssueRecord>(&json).unwrap(), rec);
        assert!(rec.drawable());
        assert_eq!(rec.key(), "Main/FG");
        rec.table = Some([f64::NAN, 2.0]);
        assert!(!rec.drawable());
        assert!(!IssueRecord { profile: String::new(), ..record(vec![]) }.drawable());
    }
}
