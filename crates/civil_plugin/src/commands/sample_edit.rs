//! `RD_SLEDIT`: edit a saved sample line group (Civil 3D's Sample Line
//! Group Properties). The dialog shows one group's settings; OK dispatches
//! the `RD_SAMPLELINES NAME=…` line that applies them, so the checks, the
//! redraw and the section view refresh are that command's own.

use super::*;
use civil_engine::section::SampleLines;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// The editable fields: `RD_SAMPLELINES` options in dialog order (`ADD`
/// is the whole list of hand-added stations here, not the ones to add).
const KEYS: [&str; 8] = ["LEFT", "RIGHT", "INCT", "INCC", "INCS", "FROM", "TO", "ADD"];
const LABELS: [&str; 8] = [
    "Left swath width (m):",
    "Right swath width (m):",
    "Increment on tangents (m):",
    "Increment on curves (m):",
    "Increment on spirals (m):",
    "From station:",
    "To station:",
    "Stations added by hand:",
];

fn fields(g: &SampleLines) -> [String; 8] {
    let n = |x: f64| x.to_string();
    let st = |s: Option<f64>| s.map(n).unwrap_or_default();
    let extra = g.extra.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(",");
    [n(g.left), n(g.right), n(g.inc_tangent), n(g.inc_curve), n(g.inc_spiral), st(g.start), st(g.end), extra]
}

/// `RD_SLEDIT [group]`: bare, a group list (skipped with one group), then
/// the group's settings. A typed group name (or `alignment/group`) opens
/// that group's settings directly.
pub fn sample_line_edit(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let mut groups = Vec::new();
        for d in p.alignments() {
            let Ok(a) = Alignment::new(&d) else { continue };
            let Some(name) = a.name.clone() else { continue };
            for g in p.sample_groups(&name) {
                groups.push((a.clone(), g));
            }
        }
        if groups.is_empty() {
            return Err(Need::SampleLines.line());
        }
        let mut d = SampleEditDialog::new(groups);
        let want = args.trim();
        if !want.is_empty() {
            let i = d.find(want).ok_or_else(|| format!("No sample line group '{want}' (groups: {})", d.labels().join(", ")))?;
            d.open(i);
        } else {
            let selected = crate::panels::selected(host, &p);
            if let Some(i) = selected.sample_group.and_then(|g| d.find(&g)) {
                // The group whose sample lines or section views are selected.
                d.open(i);
            } else if let Some(road) = selected.alignment.filter(|a| !d.groups.iter().any(|(on, _)| on.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(a)))) {
                // The selection names a road with no group (batch 5: a
                // button that does not apply to the selected object says
                // so, with the button, as Edit Corridor does). Listing the
                // other roads' groups here would open one of another road.
                return needs(host, "RD_SAMPLELINES", &format!("'{road}' has no sample line group yet. Create one"));
            }
        }
        host.start_interactive(crate::commands::polished(Box::new(d)));
        Ok(())
    });
}

struct SampleEditDialog {
    /// Every group with its alignment.
    groups: Vec<(Alignment, SampleLines)>,
    /// The group being edited; `None` on the list page.
    group: Option<usize>,
    values: [String; 8],
    geom: bool,
    error: Option<String>,
    closed: bool,
}

impl SampleEditDialog {
    fn new(groups: Vec<(Alignment, SampleLines)>) -> Self {
        let mut d = Self { groups, group: None, values: Default::default(), geom: true, error: None, closed: false };
        if d.groups.len() == 1 {
            d.open(0);
        }
        d
    }

    fn label(&self, i: usize) -> String {
        let (a, g) = &self.groups[i];
        format!("{} / {}", a.name.as_deref().unwrap_or_default(), g.name)
    }

    fn labels(&self) -> Vec<String> {
        (0..self.groups.len()).map(|i| self.label(i)).collect()
    }

    /// A typed `group` or `alignment/group`, as `RD_SAMPLELINES NAME=`
    /// finds a group (case and `_` for a space ignored).
    fn find(&self, want: &str) -> Option<usize> {
        let (align, name) = match want.split_once('/') {
            Some((a, n)) => (Some(a.trim()), n.trim()),
            None => (None, want),
        };
        let cands: Vec<usize> = (0..self.groups.len())
            .filter(|&i| align.is_none_or(|a| find_named(&[self.groups[i].0.name.as_deref().unwrap_or_default()], a).is_some()))
            .collect();
        let names: Vec<&str> = cands.iter().map(|&i| self.groups[i].1.name.as_str()).collect();
        find_named(&names, name).map(|k| cands[k])
    }

    fn open(&mut self, i: usize) {
        self.group = Some(i);
        self.values = fields(&self.groups[i].1);
        self.geom = self.groups[i].1.at_geometry;
        self.error = None;
    }

    fn dialog(&self) -> DialogDef {
        let Some(i) = self.group else {
            return DialogDef::new("Edit Sample Line Group")
                .width(420.0)
                .with_control(DialogControl::InfoText { text: "Choose the sample line group to edit (alignment / group).".into(), align_h: None })
                .with_control(DialogControl::Choice { id: "group".into(), label: "Group:".into(), options: self.labels(), default_index: 0 })
                .submit_label("Next");
        };
        let (a, g) = &self.groups[i];
        let lines = match g.lines(a) {
            Ok(l) => plural(l.len(), "line"),
            Err(e) => format!("not valid now: {e}"),
        };
        let mut d = DialogDef::new(format!("Sample Line Group '{}'", g.name)).width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not saved: {e}"), align_h: None });
        }
        d = d.with_control(DialogControl::InfoText {
            text: format!(
                "Alignment '{}', {lines}. Swath widths are measured from the alignment. Blank From/To: the alignment's ends. \
                 Stations added by hand: comma separated (clear one to remove it). OK saves the group, redraws its lines \
                 and refreshes its section views.",
                a.name.as_deref().unwrap_or_default()
            ),
            align_h: None,
        });
        for ((k, label), v) in KEYS.iter().zip(LABELS).zip(&self.values) {
            d = d.with_control(DialogControl::Text { id: k.to_lowercase(), label: label.into(), default: v.clone() });
            if *k == "TO" {
                d = d.with_control(DialogControl::Checkbox { id: "geom".into(), label: "Also at geometry points".into(), default: self.geom });
            }
        }
        d.submit_label("Save")
    }

    /// The `RD_SAMPLELINES` line for the edited group, or why it would be
    /// refused.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let i = self.group.expect("edit page");
        for (k, v) in KEYS.iter().zip(&mut self.values) {
            match values.get(&k.to_lowercase()) {
                Some(DialogValue::Text(t)) => *v = t.split_whitespace().collect(),
                Some(DialogValue::Number(x)) => *v = x.to_string(),
                _ => {}
            }
        }
        if let Some(DialogValue::Bool(b)) = values.get("geom") {
            self.geom = *b;
        }
        let (a, old) = &self.groups[i];
        let mut opts: Vec<(String, String)> = Vec::new();
        for (k, v) in KEYS.iter().zip(&self.values) {
            match *k {
                "ADD" => {}
                "FROM" | "TO" if v.is_empty() => opts.push((k.to_string(), "*".into())),
                _ if v.is_empty() => return Err(format!("{} is blank", LABELS[KEYS.iter().position(|x| x == k).unwrap()].trim_end_matches(':'))),
                _ => opts.push((k.to_string(), v.clone())),
            }
        }
        opts.push(("GEOM".into(), if self.geom { "YES" } else { "NO" }.into()));
        // The hand-added list: remove what was cleared, add what is new.
        let typed = self.values[7].split(',').filter(|t| !t.is_empty()).map(|t| parse_station(t).map_err(|e| format!("Stations added by hand: {e}"))).collect::<Result<Vec<f64>, _>>()?;
        let same = |x: f64, y: f64| (x - y).abs() < 1e-6;
        let del: Vec<String> = old.extra.iter().filter(|s| !typed.iter().any(|t| same(*t, **s))).map(|s| s.to_string()).collect();
        let add: Vec<String> = typed.iter().filter(|t| !old.extra.iter().any(|s| same(*s, **t))).map(|t| t.to_string()).collect();
        if !del.is_empty() {
            opts.push(("DEL".into(), del.join(",")));
        }
        if !add.is_empty() {
            opts.push(("ADD".into(), add.join(",")));
        }
        let mut g = old.clone();
        super::sections::sample_opts(&mut g, &opts)?;
        g.lines(a).map_err(|e| e.to_string())?;
        let align = a.name.clone().unwrap_or_default();
        if let Some(e) = rest_name_refusal("alignment", &align) {
            return Err(e);
        }
        // NAME= reads `_` as a space; a name with a real `_` matches exactly first.
        let name = old.name.split_whitespace().collect::<Vec<_>>().join("_");
        let mut line = vec!["RD_SAMPLELINES".to_string(), format!("NAME={name}")];
        line.extend(opts.iter().map(|(k, v)| format!("{k}={v}")));
        line.push(align);
        Ok(line.join(" "))
    }
}

impl InteractiveCommand for SampleEditDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SLEDIT  {e}. Fix the values:"),
            None => "RD_SLEDIT  Edit sample line group:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.closed { CommandStep::Done } else { CommandStep::NeedPoint }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.closed = true;
            return CommandStep::Done;
        };
        if self.group.is_none() {
            let i = match values.get("group") {
                Some(DialogValue::Choice { index, .. }) if *index < self.groups.len() => *index,
                _ => 0,
            };
            self.open(i);
            return CommandStep::NeedPoint;
        }
        match self.take(&values) {
            Ok(line) => {
                self.closed = true;
                self.error = None;
                CommandStep::Dispatch(line)
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::common::testutil::{dispatched, line};

    fn named(n: &str, sta: f64) -> Alignment {
        let mut a = line(sta);
        a.name = Some(n.into());
        a
    }

    fn groups() -> Vec<(Alignment, SampleLines)> {
        let mut g = SampleLines::new("Main Road - SL 1", "Main Road");
        (g.inc_tangent, g.inc_curve, g.inc_spiral, g.left, g.right) = (25.0, 25.0, 25.0, 15.0, 15.0);
        g.extra = vec![112.5];
        let h = SampleLines::new("My_Group", "B");
        vec![(named("Main Road", 0.0), g), (named("B", 1000.0), h)]
    }

    fn submit(d: &mut SampleEditDialog, set: &[(&str, &str)], geom: bool) -> CommandStep {
        let mut v = std::collections::HashMap::from([("geom".to_string(), DialogValue::Bool(geom))]);
        for (k, x) in KEYS.iter().zip(d.values.clone()) {
            let x = set.iter().find(|(s, _)| s == k).map_or(x, |(_, y)| y.to_string());
            v.insert(k.to_lowercase(), DialogValue::Text(x));
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    #[test]
    fn list_page_then_the_groups_settings() {
        let mut d = SampleEditDialog::new(groups());
        assert!(d.group.is_none());
        assert_eq!(d.labels(), ["Main Road / Main Road - SL 1", "B / My_Group"]);
        let step = d.on_dialog_response(DialogResponse::Submitted(std::collections::HashMap::from([(
            "group".to_string(),
            DialogValue::Choice { index: 0, text: String::new() },
        )])));
        assert!(matches!(step, CommandStep::NeedPoint));
        assert_eq!(d.values, ["15", "15", "25", "25", "25", "", "", "112.5"].map(String::from));
        assert!(d.modal_dialog().unwrap().title.contains("Main Road - SL 1"));
        // Unchanged: the line restates the group, nothing added or removed.
        let l = dispatched(submit(&mut d, &[], true));
        assert_eq!(l, "RD_SAMPLELINES NAME=Main_Road_-_SL_1 LEFT=15 RIGHT=15 INCT=25 INCC=25 INCS=25 FROM=* TO=* GEOM=YES Main Road");
    }

    #[test]
    fn widths_and_hand_stations_change() {
        let mut d = SampleEditDialog::new(groups());
        d.open(0);
        let l = dispatched(submit(&mut d, &[("LEFT", "30"), ("RIGHT", "12.5"), ("ADD", "40, 260")], false));
        assert_eq!(l, "RD_SAMPLELINES NAME=Main_Road_-_SL_1 LEFT=30 RIGHT=12.5 INCT=25 INCC=25 INCS=25 FROM=* TO=* GEOM=NO DEL=112.5 ADD=40,260 Main Road");
    }

    #[test]
    fn bad_values_reopen_with_the_reason() {
        let mut d = SampleEditDialog::new(groups());
        d.open(0);
        assert!(matches!(submit(&mut d, &[("LEFT", "")], true), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("Left swath width (m) is blank"), "{:?}", d.error);
        assert!(matches!(submit(&mut d, &[("LEFT", "-3")], true), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("LEFT=-3"), "{:?}", d.error);
        assert!(matches!(submit(&mut d, &[("LEFT", "5"), ("FROM", "300"), ("TO", "200")], true), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("must be past FROM"), "{:?}", d.error);
        assert!(d.modal_dialog().unwrap().rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not saved"))));
    }

    #[test]
    fn typed_group_and_single_group() {
        let d = SampleEditDialog::new(groups());
        assert_eq!(d.find("my group"), Some(1));
        assert_eq!(d.find("B/My_Group"), Some(1));
        assert_eq!(d.find("main road/my_group"), None);
        let mut d = SampleEditDialog::new(groups().into_iter().skip(1).collect());
        assert_eq!(d.group, Some(0));
        // A real underscore rides as is; find_named matches it exactly.
        let l = dispatched(submit(&mut d, &[], true));
        assert!(l.starts_with("RD_SAMPLELINES NAME=My_Group LEFT=20 "), "{l}");
    }
}
