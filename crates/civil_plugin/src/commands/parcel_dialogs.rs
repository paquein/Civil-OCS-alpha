// SPDX-License-Identifier: GPL-3.0-or-later
//! The bare `RD_PARCEL`, `RD_PARCELSUB` and `RD_PARCELREPORT` page dialogs.
//! Each builds the typed line, checks it the way the command would (the
//! same option readers, and a dry run of the layout or right of way on the
//! project's data), and dispatches it; a refusal reopens the page with the
//! message and the values as given. `RD_PARCEL`'s polyline and segment
//! methods select their objects after OK (the dialog owns the pick: the
//! host opens no dialog after a pick).

use super::*;
use civil_engine::alignment::{Alignment, AlignmentData};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use std::collections::HashMap;

type Values = HashMap<String, DialogValue>;

fn text(v: &Values, id: &str) -> String {
    match v.get(id) {
        Some(DialogValue::Text(t)) => t.trim().to_owned(),
        Some(DialogValue::Number(x)) => x.to_string(),
        _ => String::new(),
    }
}

fn choice(v: &Values, id: &str, len: usize, old: usize) -> usize {
    match v.get(id) {
        Some(DialogValue::Choice { index, .. }) if *index < len => *index,
        _ => old,
    }
}

fn tick(v: &Values, id: &str) -> bool {
    matches!(v.get(id), Some(DialogValue::Bool(true)))
}

/// A name the typed line carries (`_` for a space): single spaces between
/// words, no `_`, `=` or `#`.
pub(super) fn carry(what: &str, name: &str) -> Result<String, String> {
    let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if words != name || name.contains(['_', '=', '#']) {
        return Err(format!("{what} '{name}': the typed line can't carry it (single spaces between words, no _, = or #)"));
    }
    Ok(name.replace(' ', "_"))
}

/// One value the typed line carries as a single word.
fn word(what: &str, v: &str) -> Result<String, String> {
    if v.split_whitespace().count() > 1 || v.contains(['=', '#']) {
        return Err(format!("{what} '{v}': one value, no spaces"));
    }
    Ok(v.to_owned())
}

fn tx(id: &str, label: &str, default: &str) -> DialogControl {
    DialogControl::Text { id: id.into(), label: label.into(), default: default.into() }
}

fn ch(id: &str, label: &str, options: Vec<String>, default_index: usize) -> DialogControl {
    DialogControl::Choice { id: id.into(), label: label.into(), options, default_index }
}

fn info(text: String) -> DialogControl {
    DialogControl::InfoText { text, align_h: None }
}

fn named_aligns(p: &Project) -> Vec<(String, AlignmentData)> {
    p.alignments().into_iter().filter_map(|d| d.name.clone().map(|n| (n, d))).collect()
}

/// `RD_PARCEL`'s arguments as `Opts`.
fn opts_of(line: &str, cmd: &str, keys: &[&str]) -> Result<Opts, String> {
    Opts::parse(line.strip_prefix(cmd).unwrap_or(line).trim(), cmd, keys)
}

// ── RD_PARCEL ───────────────────────────────────────────────────────────

pub(super) const METHODS: [&str; 3] = [
    "From closed polylines or circles (select them after OK)",
    "From lines, arcs and polylines that enclose regions (select them after OK)",
    "Right of way along an alignment",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    Form,
    Pick,
    Done,
}

/// `RD_PARCEL`'s dialog. Page 1: the method, the site (or a new one), the
/// name, use and description. Page 2 (right of way): the alignment, the
/// widths and the station range. The selecting methods take the objects
/// after page 1's OK; Enter makes the parcels.
pub(super) struct ParcelDialog {
    pub(super) page: usize,
    pub(super) method: usize,
    pub(super) sites: Vec<String>,
    /// Index into `sites`; `sites.len()` is a new site.
    pub(super) site: usize,
    pub(super) new_site: String,
    pub(super) name: String,
    /// The name last suggested (`Lot <n>`, or `ROW <n>` for a right of
    /// way): left as it is, the parcel is named by its number as before.
    suggested: String,
    /// Each site's next parcel number.
    next: Vec<u32>,
    pub(super) use_: String,
    pub(super) desc: String,
    aligns: Vec<(String, AlignmentData)>,
    pub(super) align: usize,
    pub(super) left: String,
    pub(super) right: String,
    pub(super) from: String,
    pub(super) to: String,
    pub(super) error: Option<String>,
    pub(super) stage: Stage,
    pub(super) picked: Vec<Handle>,
    /// The options after the handles (page 1's).
    pub(super) rest: String,
}

impl ParcelDialog {
    pub(super) fn new(p: &Project) -> Self {
        let all = parcel::sites(&p.dir);
        let next: Vec<u32> = all.iter().map(|s| s.next_number()).collect();
        let sites: Vec<String> = all.into_iter().map(|s| s.name).collect();
        let new_site = (1..).map(|k| format!("Site {k}")).find(|n| !sites.iter().any(|s| s.eq_ignore_ascii_case(n))).expect("a free name");
        let name = Self::suggest(0, 0, &next);
        Self {
            page: 1,
            method: 0,
            site: 0,
            sites,
            new_site,
            suggested: name.clone(),
            next,
            name,
            use_: String::new(),
            desc: String::new(),
            aligns: named_aligns(p),
            align: 0,
            left: "10".into(),
            right: "10".into(),
            from: String::new(),
            to: String::new(),
            error: None,
            stage: Stage::Form,
            picked: Vec::new(),
            rest: String::new(),
        }
    }

    /// The name a parcel gets with none given: `Lot <n>` (`ROW <n>` for a
    /// right of way), `n` the site's next number (1 in a new site).
    fn suggest(method: usize, site: usize, next: &[u32]) -> String {
        format!("{} {}", if method == 2 { "ROW" } else { "Lot" }, next.get(site).copied().unwrap_or(1))
    }

    pub(super) fn dialog(&self) -> DialogDef {
        let pages = if self.method == 2 { 2 } else { 1 };
        let mut d = DialogDef::new("Create Parcels").width(560.0);
        d = d.with_control(info(format!("Page {} of {pages}: {}.", self.page, if self.page == 1 { "method and site" } else { "right of way" })));
        if let Some(e) = &self.error {
            d = d.with_control(info(format!("Not applied: {e}")));
        }
        if self.page == 1 {
            let mut sites = self.sites.clone();
            sites.push("New site".into());
            d.with_control(ch("method", "Make parcels:", METHODS.iter().map(|s| s.to_string()).collect(), self.method))
                .with_control(ch("site", "Site:", sites, self.site))
                .with_control(tx("newsite", "New site name:", &self.new_site))
                .with_control(tx("name", "Parcel name (one polyline or the right of way):", &self.name))
                .with_control(tx("use", "Use (blank: none, or Right of way):", &self.use_))
                .with_control(tx("desc", "Description:", &self.desc))
                .submit_label("Next")
        } else {
            d.with_control(ch("align", "Alignment:", self.aligns.iter().map(|(n, _)| n.clone()).collect(), self.align))
                .with_control(DialogControl::row(vec![tx("left", "Left (m):", &self.left), tx("right", "Right (m):", &self.right)]))
                .with_control(DialogControl::row(vec![tx("from", "From station (blank: start):", &self.from), tx("to", "To station (blank: end):", &self.to)]))
                .with_control(DialogControl::Checkbox { id: "back".into(), label: "Back to page 1 instead".into(), default: false })
                .submit_label("Create")
        }
    }

    fn site_name(&self) -> String {
        self.sites.get(self.site).cloned().unwrap_or_else(|| self.new_site.clone())
    }

    /// Page 1's options (site, name, use, description) for the line.
    fn common(&self) -> Result<String, String> {
        let mut w = vec![format!("SITE={}", carry("Site", &self.site_name())?)];
        for (k, what, v) in [("NAME", "Name", &self.name), ("USE", "Use", &self.use_), ("DESC", "Description", &self.desc)] {
            // The suggested name left as it is: the parcel is named by its
            // number, as with a blank name (and several polylines each get
            // their own).
            if !v.is_empty() && !(k == "NAME" && *v == self.suggested) {
                w.push(format!("{k}={}", carry(what, v)?));
            }
        }
        Ok(w.join(" "))
    }

    /// Take a page; `Ok(None)`: go to the next page or the pick, `Ok(Some)`:
    /// the line to dispatch.
    pub(super) fn take(&mut self, v: &Values) -> Result<Option<String>, String> {
        if self.page == 1 {
            self.method = choice(v, "method", METHODS.len(), self.method);
            self.site = choice(v, "site", self.sites.len() + 1, self.site);
            self.new_site = text(v, "newsite");
            self.name = text(v, "name");
            // The suggestion left as it was follows the method and the site.
            let fresh = Self::suggest(self.method, self.site, &self.next);
            if self.name == self.suggested {
                self.name = fresh.clone();
            }
            self.suggested = fresh;
            self.use_ = text(v, "use");
            self.desc = text(v, "desc");
            if self.site == self.sites.len() {
                if self.new_site.is_empty() {
                    return Err("Give the new site a name".into());
                }
                if self.sites.iter().any(|s| s.eq_ignore_ascii_case(&self.new_site)) {
                    return Err(format!("Site '{}' already exists: pick it in the list", self.new_site));
                }
            }
            let common = self.common()?;
            if self.method == 2 {
                if self.aligns.is_empty() {
                    return Err("The project has no alignments for a right of way (make one with RD_ALIGNLAYOUT)".into());
                }
                self.page = 2;
                return Ok(None);
            }
            self.rest = common;
            return Ok(None);
        }
        self.align = choice(v, "align", self.aligns.len(), self.align);
        self.left = text(v, "left");
        self.right = text(v, "right");
        self.from = text(v, "from");
        self.to = text(v, "to");
        let (an, data) = self.aligns.get(self.align).ok_or("pick an alignment")?;
        let mut line = format!("RD_PARCEL ROW ALIGN={} LEFT={} RIGHT={}", carry("Alignment", an)?, word("Left", &self.left)?, word("Right", &self.right)?);
        for (k, what, val) in [("FROM", "From station", &self.from), ("TO", "To station", &self.to)] {
            if !val.is_empty() {
                line.push_str(&format!(" {k}={}", word(what, val)?));
            }
        }
        line.push(' ');
        line.push_str(&self.common()?);
        // The command's own checks on the line, then the band itself.
        let o = opts_of(&line, "RD_PARCEL", &["POLY", "SEGMENTS", "ALIGN", "LEFT", "RIGHT", "WIDTH", "FROM", "TO", "SITE", "NAME", "USE", "DESC"])?;
        let a = Alignment::new(data).map_err(|e| format!("{an}: {e}"))?;
        row_spec(&o, &a)?;
        Ok(Some(line))
    }

    /// The line Enter dispatches once the objects are selected.
    pub(super) fn pick_line(&self) -> String {
        let list: Vec<String> = self.picked.iter().map(|h| format!("{:X}", u64::from(*h))).collect();
        format!("RD_PARCEL {}={} {}", if self.method == 0 { "POLY" } else { "SEGMENTS" }, list.join(","), self.rest)
    }
}

impl InteractiveCommand for ParcelDialog {
    /// The suggested parcel name follows the method and the site chosen in
    /// the open dialog (`Lot <n>` of that site, `ROW <n>` for a right of
    /// way), until it is typed over.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.stage != Stage::Form || self.page != 1 || !super::dialog_rules::is_list_change(&event, &["method", "site"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let v = super::dialog_rules::event_values(&event);
        let fresh = Self::suggest(choice(&v, "method", METHODS.len(), self.method), choice(&v, "site", self.sites.len() + 1, self.site), &self.next);
        let old = std::mem::replace(&mut self.suggested, fresh.clone());
        super::dialog_rules::set_values(super::dialog_rules::follow_name(&event, "name", &old, fresh, &mut self.name).unwrap_or_default())
    }
    fn prompt(&self) -> String {
        match (self.stage, &self.error) {
            (Stage::Pick, _) => format!(
                "RD_PARCEL  Select {} ({} picked), Enter to make the parcels:",
                if self.method == 0 { "closed polylines or circles" } else { "lines, arcs and polylines" },
                self.picked.len()
            ),
            (Stage::Form, Some(e)) => format!("RD_PARCEL  {e}. Fix the values:"),
            (Stage::Form, None) => "RD_PARCEL  Create parcels:".into(),
            (Stage::Done, _) => String::new(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            Stage::Form => CommandStep::NeedPoint,
            Stage::Done => CommandStep::Done,
            Stage::Pick if self.picked.is_empty() => CommandStep::Cancel,
            Stage::Pick => {
                self.stage = Stage::Done;
                CommandStep::Dispatch(self.pick_line())
            }
        }
    }
    fn is_selection_gathering(&self) -> bool {
        self.stage == Stage::Pick
    }
    fn accepts_drag_selection(&self) -> bool {
        self.stage == Stage::Pick
    }
    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        if self.stage == Stage::Pick {
            self.picked = handles;
        }
        CommandStep::NeedPoint
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == Stage::Form).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = Stage::Done;
            return CommandStep::Done;
        };
        if self.page == 2 && tick(&values, "back") {
            self.page = 1;
            self.error = None;
            return CommandStep::NeedPoint;
        }
        let page = self.page;
        match self.take(&values) {
            Ok(Some(line)) => {
                self.stage = Stage::Done;
                self.error = None;
                CommandStep::Dispatch(line)
            }
            Ok(None) => {
                self.error = None;
                if page == 1 && self.method != 2 {
                    self.stage = Stage::Pick;
                }
                CommandStep::NeedPoint
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

// ── RD_PARCELSUB ────────────────────────────────────────────────────────

/// Add `K=value` to the line when the value is given.
fn put(w: &mut Vec<String>, k: &str, what: &str, val: &str) -> Result<(), String> {
    if !val.is_empty() {
        w.push(format!("{k}={}", word(what, val)?));
    }
    Ok(())
}

pub(super) const SUB_METHODS: [&str; 4] = [
    "Slide line, square or at an angle to the frontage",
    "Slide line at a bearing",
    "Swing line from a pivot point",
    "Free-form line across the parcel",
];
const REMAINDERS: [(&str, &str); 3] = [("LAST", "Add it to the last lot"), ("NEW", "Make it a lot of its own"), ("EVEN", "Share it out evenly")];

/// `RD_PARCELSUB`'s dialog. Page 1: the lot and the method; page 2 the
/// method's values. OK runs a dry layout on the project's data and
/// dispatches the typed line.
pub(super) struct SubDialog {
    pub(super) page: usize,
    sites: Vec<Site>,
    /// (site index, parcel number, label).
    pub(super) lots: Vec<(usize, u32, String)>,
    aligns: Vec<(String, AlignmentData)>,
    pub(super) lot: usize,
    pub(super) method: usize,
    pub(super) area: String,
    pub(super) min_area: String,
    pub(super) frontage: String,
    pub(super) setback: String,
    pub(super) auto: bool,
    pub(super) remainder: usize,
    pub(super) angle: String,
    pub(super) bearing: String,
    pub(super) pivot: String,
    pub(super) a: String,
    pub(super) b: String,
    /// 0: the site's right of way; i: aligns[i - 1].
    pub(super) along: usize,
    pub(super) use_: String,
    pub(super) error: Option<String>,
    pub(super) closed: bool,
}

impl SubDialog {
    /// `None` when the project has no lots.
    pub(super) fn new(p: &Project) -> Option<Self> {
        let sites = parcel::sites(&p.dir);
        let mut lots = Vec::new();
        for (k, s) in sites.iter().enumerate() {
            for sh in s.shapes().into_iter().filter(|x| x.parcel.kind == Kind::Lot) {
                lots.push((k, sh.parcel.number, format!("{} · {} ({:.2} m²)", s.name, sh.parcel.display_name(), sh.area)));
            }
        }
        lots.sort_by(|x, y| (x.0, x.1).cmp(&(y.0, y.1)));
        (!lots.is_empty()).then(|| Self {
            page: 1,
            sites,
            lots,
            aligns: named_aligns(p),
            lot: 0,
            method: 0,
            area: String::new(),
            min_area: String::new(),
            frontage: String::new(),
            setback: String::new(),
            auto: true,
            remainder: 0,
            angle: "90".into(),
            bearing: String::new(),
            pivot: String::new(),
            a: String::new(),
            b: String::new(),
            along: 0,
            use_: String::new(),
            error: None,
            closed: false,
        })
    }

    pub(super) fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Subdivide a Parcel").width(600.0);
        d = d.with_control(info(format!("Page {} of 2: {}.", self.page, if self.page == 1 { "the lot and the method" } else { SUB_METHODS[self.method] })));
        if let Some(e) = &self.error {
            d = d.with_control(info(format!("Not applied: {e}")));
        }
        if self.page == 1 {
            return d
                .with_control(ch("lot", "Parcel:", self.lots.iter().map(|l| l.2.clone()).collect(), self.lot))
                .with_control(ch("method", "Method:", SUB_METHODS.iter().map(|s| s.to_string()).collect(), self.method))
                .submit_label("Next");
        }
        if self.method == 3 {
            d = d
                .with_control(info("The line runs through A across the parcel, towards B or at the bearing (N45-30-15E or an azimuth in degrees).".into()))
                .with_control(tx("a", "A (x,y):", &self.a))
                .with_control(DialogControl::row(vec![tx("b", "B (x,y):", &self.b), tx("bearing", "or bearing:", &self.bearing)]));
        } else {
            d = d
                .with_control(DialogControl::row(vec![tx("area", "Lot area (m²):", &self.area), tx("minarea", "Minimum area (m², blank: none):", &self.min_area)]))
                .with_control(DialogControl::row(vec![tx("frontage", "Minimum frontage (m, blank: none):", &self.frontage), tx("setback", "at setback (m):", &self.setback)]))
                .with_control(DialogControl::Checkbox { id: "auto".into(), label: "Lot after lot (automatic layout); off: one lot and the rest".into(), default: self.auto })
                .with_control(ch("remainder", "What is left over:", REMAINDERS.iter().map(|r| r.1.to_string()).collect(), self.remainder));
            d = match self.method {
                0 => d.with_control(tx("angle", "Angle to the frontage (degrees, 1 to 179):", &self.angle)),
                1 => d.with_control(tx("bearing", "Bearing (N45-30-15E or an azimuth in degrees):", &self.bearing)),
                _ => d.with_control(tx("pivot", "Pivot point (x,y):", &self.pivot)),
            };
            let mut along = vec!["The site's right of way".to_owned()];
            along.extend(self.aligns.iter().map(|(n, _)| format!("Alignment '{n}'")));
            d = d.with_control(ch("along", "Frontage along:", along, self.along));
        }
        d.with_control(tx("use", "Use of the new lots (blank: as the parcel):", &self.use_))
            .with_control(DialogControl::Checkbox { id: "back".into(), label: "Back to page 1 instead".into(), default: false })
            .submit_label("Subdivide")
    }

    /// Take a page; `Ok(None)`: next page, `Ok(Some)`: the line to dispatch.
    pub(super) fn take(&mut self, v: &Values) -> Result<Option<String>, String> {
        if self.page == 1 {
            self.lot = choice(v, "lot", self.lots.len(), self.lot);
            self.method = choice(v, "method", SUB_METHODS.len(), self.method);
            self.page = 2;
            return Ok(None);
        }
        let (si, n, _) = self.lots[self.lot].clone();
        let site = &self.sites[si];
        let mut w = vec!["RD_PARCELSUB".to_owned()];
        if self.method == 3 {
            self.a = text(v, "a");
            self.b = text(v, "b");
            self.bearing = text(v, "bearing");
            put(&mut w, "A", "A", &self.a)?;
            if !self.b.is_empty() && !self.bearing.is_empty() {
                return Err("Give B or the bearing, not both".into());
            }
            put(&mut w, "B", "B", &self.b)?;
            put(&mut w, "BEARING", "Bearing", &self.bearing)?;
        } else {
            self.area = text(v, "area");
            self.min_area = text(v, "minarea");
            self.frontage = text(v, "frontage");
            self.setback = text(v, "setback");
            self.auto = tick(v, "auto");
            self.remainder = choice(v, "remainder", REMAINDERS.len(), self.remainder);
            self.along = choice(v, "along", self.aligns.len() + 1, self.along);
            put(&mut w, "AREA", "Lot area", &self.area)?;
            put(&mut w, "MINAREA", "Minimum area", &self.min_area)?;
            put(&mut w, "FRONTAGE", "Minimum frontage", &self.frontage)?;
            put(&mut w, "SETBACK", "Setback", &self.setback)?;
            w.push(format!("REMAINDER={}", REMAINDERS[self.remainder].0));
            match self.method {
                0 => {
                    self.angle = text(v, "angle");
                    put(&mut w, "ANGLE", "Angle", &self.angle)?;
                }
                1 => {
                    self.bearing = text(v, "bearing");
                    if self.bearing.is_empty() {
                        return Err("Give the bearing".into());
                    }
                    put(&mut w, "BEARING", "Bearing", &self.bearing)?;
                }
                _ => {
                    self.pivot = text(v, "pivot");
                    if self.pivot.is_empty() {
                        return Err("Give the pivot point (x,y)".into());
                    }
                    put(&mut w, "PIVOT", "Pivot", &self.pivot)?;
                }
            }
            if self.along > 0 {
                let an = carry("Alignment", &self.aligns[self.along - 1].0)?;
                w.push(format!("ALIGN={an}"));
            }
            if self.auto {
                w.push("AUTO".into());
            }
        }
        self.use_ = text(v, "use");
        if !self.use_.is_empty() {
            w.push(format!("USE={}", carry("Use", &self.use_)?));
        }
        w.push(format!("PARCEL={n}"));
        w.push(format!("SITE={}", carry("Site", &site.name)?));
        w.insert(1, ["SLIDE", "SLIDE", "SWING", "FREE"][self.method].to_owned());
        let line = w.join(" ");
        // The command's checks and a dry run of the cut on the stored site.
        let o = opts_of(&line, "RD_PARCELSUB", &["PARCEL", "SITE", "AREA", "MINAREA", "FRONTAGE", "SETBACK", "BEARING", "ANGLE", "PIVOT", "REMAINDER", "ALIGN", "A", "B", "USE"])?;
        let shape = site.shape(n).ok_or_else(|| format!("Parcel {n} is not closed."))?;
        match sub_spec(&o)? {
            SubSpec::Free { a, d } => {
                layout::free_cut(&shape.ring, a, d)?;
            }
            SubSpec::Layout { method, rules } => {
                let front = match self.along {
                    0 => {
                        let rows = site.row_rings();
                        parcel::frontage(&shape.ring, &|s| parcel::on_rows(&rows, s))
                    }
                    i => {
                        let (an, data) = &self.aligns[i - 1];
                        parcel::frontage_on_alignment(&Alignment::new(data).map_err(|e| format!("{an}: {e}"))?, &shape.ring)
                    }
                };
                let plan = layout::layout(&shape.ring, &front, method, &rules)?;
                if plan.cuts.is_empty() {
                    return Err(format!("Parcel {n} ({:.2} m²) holds only one lot of {} m² by these rules; nothing to cut", shape.area, rules.area));
                }
            }
        }
        Ok(Some(line))
    }
}

impl InteractiveCommand for SubDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_PARCELSUB  {e}. Fix the values:"),
            None => "RD_PARCELSUB  Subdivide a parcel:".into(),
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
        if self.page == 2 && tick(&values, "back") {
            self.page = 1;
            self.error = None;
            return CommandStep::NeedPoint;
        }
        match self.take(&values) {
            Ok(Some(line)) => {
                self.closed = true;
                self.error = None;
                CommandStep::Dispatch(line)
            }
            Ok(None) => {
                self.error = None;
                CommandStep::NeedPoint
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

// ── RD_PARCELREPORT ─────────────────────────────────────────────────────

pub(super) const REPORT_KINDS: [(&str, &str); 4] = [("*", "All three"), ("AREA", "Parcel areas"), ("MAPCHECK", "Map check (inverse)"), ("LEGAL", "Legal description")];

/// `RD_PARCELREPORT`'s dialog (one page): which report, site, parcel,
/// language, station alignment and output.
pub(super) struct ReportDialog {
    sites: Vec<Site>,
    aligns: Vec<String>,
    pub(super) kind: usize,
    /// 0: all sites; i: sites[i - 1].
    pub(super) site: usize,
    pub(super) parcel: String,
    pub(super) lang: usize,
    pub(super) align: usize,
    pub(super) out: usize,
    pub(super) error: Option<String>,
    pub(super) closed: bool,
}

impl ReportDialog {
    pub(super) fn new(p: &Project) -> Option<Self> {
        let sites = parcel::sites(&p.dir);
        (!sites.is_empty()).then(|| Self {
            sites,
            aligns: named_aligns(p).into_iter().map(|a| a.0).collect(),
            kind: 0,
            site: 0,
            parcel: String::new(),
            lang: 0,
            align: 0,
            out: 0,
            error: None,
            closed: false,
        })
    }

    pub(super) fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Parcel Reports").width(520.0);
        if let Some(e) = &self.error {
            d = d.with_control(info(format!("Not applied: {e}")));
        }
        let mut sites = vec!["All sites".to_owned()];
        sites.extend(self.sites.iter().map(|s| s.name.clone()));
        let mut aligns = vec!["None".to_owned()];
        aligns.extend(self.aligns.iter().cloned());
        d.with_control(info("Writes the reports to reports/ in the project (CSV and a printable page; the legal description also as .txt).".into()))
            .with_control(ch("kind", "Report:", REPORT_KINDS.iter().map(|k| k.1.to_string()).collect(), self.kind))
            .with_control(ch("site", "Site:", sites, self.site))
            .with_control(tx("parcel", "Parcel (number or name; blank: all):", &self.parcel))
            .with_control(ch("lang", "Legal description language:", vec!["English".into(), "Español".into()], self.lang))
            .with_control(ch("align", "Frontage stations along (area report):", aligns, self.align))
            .with_control(ch("out", "Write:", Output::ALL.iter().map(|o| o.label().to_owned()).collect(), self.out))
            .submit_label("Report")
    }

    pub(super) fn take(&mut self, v: &Values) -> Result<String, String> {
        self.kind = choice(v, "kind", REPORT_KINDS.len(), self.kind);
        self.site = choice(v, "site", self.sites.len() + 1, self.site);
        self.parcel = text(v, "parcel");
        self.lang = choice(v, "lang", 2, self.lang);
        self.align = choice(v, "align", self.aligns.len() + 1, self.align);
        self.out = choice(v, "out", Output::ALL.len(), self.out);
        let mut w = vec!["RD_PARCELREPORT".to_owned(), REPORT_KINDS[self.kind].0.to_owned()];
        if self.site > 0 {
            w.push(format!("SITE={}", carry("Site", &self.sites[self.site - 1].name)?));
        }
        if !self.parcel.is_empty() {
            let site = match self.site {
                0 if self.sites.len() == 1 => &self.sites[0],
                0 => return Err("Pick the parcel's site".into()),
                i => &self.sites[i - 1],
            };
            let n = site.find(&self.parcel)?;
            w.push(format!("PARCEL={n}"));
        }
        w.push(format!("LANG={}", ["en", "es"][self.lang]));
        if self.align > 0 {
            w.push(format!("ALIGN={}", carry("Alignment", &self.aligns[self.align - 1])?));
        }
        w.push(format!("OUT={}", Output::ALL[self.out].token()));
        let line = w.join(" ");
        opts_of(&line, "RD_PARCELREPORT", &["SITE", "PARCEL", "LANG", "ALIGN", "OUT"])?;
        Ok(line)
    }
}

impl InteractiveCommand for ReportDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_PARCELREPORT  {e}. Fix the values:"),
            None => "RD_PARCELREPORT  Parcel reports:".into(),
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
#[path = "parcel_dialogs_tests.rs"]
mod tests;
