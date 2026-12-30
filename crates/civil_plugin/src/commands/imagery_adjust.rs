//! `RD_IMAGERYADJUST`: correct where an aerial picture sits, when it does
//! not line up with the survey (user, 2026-11-25). One point pair (a spot
//! on the picture, then its true place) moves it; two pairs also turn and
//! scale it; or the correction is typed. The correction is kept in the
//! picture's record (`<project>/imagery/<name>.json`, `adjust`), apart from
//! the georeference it was fetched with, so `RESET` puts it back exactly,
//! a fetch again under the same name keeps it, and the world file beside
//! the image (which the alignment editor and other programs read) is
//! written with it.

use super::*;
use crate::imagery::{Adjust, ADJUST_SCALE_RANGE};

/// What the typed line asks for.
#[derive(Debug, Clone, PartialEq)]
enum Ask {
    /// The dialog (bare command).
    Dialog,
    /// Pick the point pairs in the drawing.
    Pick,
    /// The correction as typed: absolute, about the picture's centre.
    Set { east: f64, north: f64, rotation: f64, scale: f64 },
    /// Point pairs typed: picture points, then their true places.
    Fit { from: Vec<[f64; 2]>, to: Vec<[f64; 2]> },
    Reset,
}

#[derive(Debug, Clone, PartialEq)]
struct AdjustArgs {
    name: Option<String>,
    ask: Ask,
}

const USAGE: &str = "RD_IMAGERYADJUST [name] PICK | SHIFT=e,n [ROTATE=<deg>] [SCALE=<s>] | FROM=x,y TO=x,y [FROM2=x,y TO2=x,y] | RESET";

fn pair(key: &str, v: &str) -> Result<[f64; 2], String> {
    let n: Vec<f64> = v.split(',').map(|x| x.trim().parse::<f64>()).collect::<Result<_, _>>().map_err(|_| format!("{key}={v}: give x,y"))?;
    match n.as_slice() {
        [x, y] if x.is_finite() && y.is_finite() => Ok([*x, *y]),
        _ => Err(format!("{key}={v}: give x,y")),
    }
}

fn number(key: &str, v: &str) -> Result<f64, String> {
    v.trim().parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{key}={v}: not a number"))
}

fn adjust_args(args: &str) -> Result<AdjustArgs, String> {
    let mut name = None;
    let (mut pick, mut reset) = (false, false);
    let (mut shift, mut rotate, mut scale) = (None, None, None);
    let (mut from, mut to, mut from2, mut to2) = (None, None, None, None);
    for w in args.split_whitespace() {
        match w.split_once('=') {
            Some((k, v)) => match k.to_ascii_uppercase().as_str() {
                "SHIFT" => shift = Some(pair("SHIFT", v)?),
                "ROTATE" => rotate = Some(number("ROTATE", v)?),
                "SCALE" => scale = Some(number("SCALE", v)?),
                "FROM" => from = Some(pair("FROM", v)?),
                "TO" => to = Some(pair("TO", v)?),
                "FROM2" => from2 = Some(pair("FROM2", v)?),
                "TO2" => to2 = Some(pair("TO2", v)?),
                "NAME" => name = Some(v.to_string()),
                _ => return Err(format!("'{w}': not an option. {USAGE}")),
            },
            None if w.eq_ignore_ascii_case("PICK") => pick = true,
            None if w.eq_ignore_ascii_case("RESET") => reset = true,
            None if name.is_none() => name = Some(w.to_string()),
            None => return Err(format!("'{w}': not an option. {USAGE}")),
        }
    }
    let typed = shift.is_some() || rotate.is_some() || scale.is_some();
    let fit = from.is_some() || to.is_some() || from2.is_some() || to2.is_some();
    if [pick, reset, typed, fit].iter().filter(|b| **b).count() > 1 {
        return Err(format!("one way at a time: PICK, SHIFT=/ROTATE=/SCALE=, FROM=/TO= or RESET. {USAGE}"));
    }
    let ask = if pick {
        Ask::Pick
    } else if reset {
        Ask::Reset
    } else if typed {
        let [east, north] = shift.unwrap_or([0.0, 0.0]);
        Ask::Set { east, north, rotation: rotate.unwrap_or(0.0), scale: scale.unwrap_or(1.0) }
    } else if fit {
        let (Some(f), Some(t)) = (from, to) else { return Err("FROM= and TO= go together: a point on the picture, then its true place".into()) };
        match (from2, to2) {
            (None, None) => Ask::Fit { from: vec![f], to: vec![t] },
            (Some(f2), Some(t2)) => Ask::Fit { from: vec![f, f2], to: vec![t, t2] },
            _ => return Err("FROM2= and TO2= go together".into()),
        }
    } else if name.is_none() {
        Ask::Dialog
    } else {
        return Err(format!("say how to adjust '{}': {USAGE}", name.unwrap_or_default()));
    };
    Ok(AdjustArgs { name, ask })
}

/// The picture named, or the only one; `None` names none of several.
fn find(p: &Project, name: Option<&str>) -> Result<Sidecar, String> {
    let all = Sidecar::list(&p.dir);
    match name {
        Some(n) => all
            .into_iter()
            .find(|s| s.name.eq_ignore_ascii_case(n) || img::safe_name(&s.name).eq_ignore_ascii_case(&img::safe_name(n)))
            .ok_or_else(|| format!("no imagery '{n}' in the project (RD_IMAGERY LIST shows them)")),
        None => match all.len() {
            0 => Err("no imagery in this project. RD_IMAGERY fetches some.".into()),
            1 => Ok(all.into_iter().next().expect("one")),
            _ => Err(format!("the project has {} pictures: name the one to adjust ({})", all.len(), all.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", "))),
        },
    }
}

/// `RD_IMAGERYADJUST`: see the module docs and `docs/HELP.md`.
pub fn imagery_adjust(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let a = adjust_args(args)?;
        let p = project::current(host)?;
        match a.ask {
            Ask::Dialog => {
                let all = Sidecar::list(&p.dir);
                if all.is_empty() {
                    return Err("no imagery in this project. RD_IMAGERY fetches some.".into());
                }
                host.start_interactive(crate::commands::polished(Box::new(AdjustDialog::new(all))));
                Ok(())
            }
            Ask::Pick => {
                let s = find(&p, a.name.as_deref())?;
                host.start_interactive(crate::commands::polished(Box::new(PairPick::new(&s.name))));
                Ok(())
            }
            ask => {
                let mut s = find(&p, a.name.as_deref())?;
                let now = s.adjust.unwrap_or(Adjust::none(s.centre()));
                let next = match ask {
                    Ask::Reset => None,
                    Ask::Set { east, north, rotation, scale } => {
                        let n = Adjust { east, north, rotation, scale, pivot: now.pivot };
                        n.check()?;
                        Some(n)
                    }
                    Ask::Fit { from, to } => Some(now.fit(&from, &to)?),
                    Ask::Dialog | Ask::Pick => unreachable!("handled above"),
                };
                s.adjust = next.filter(|n| !n.is_none());
                apply(host, &p, &s)
            }
        }
    });
}

/// Save the record and the world file, then redraw the picture.
fn apply(host: &mut dyn HostApi, p: &Project, s: &Sidecar) -> Result<(), String> {
    s.save(&p.dir)?;
    s.write_world(&p.dir)?;
    insert_picture(host, p, s, "RD_IMAGERYADJUST")?;
    host.push_info(&say_the_buttons(&match &s.adjust {
        Some(a) => format!("Civil-OCS: imagery '{}' {} (from where it was fetched). To put it back, type RD_IMAGERYADJUST {} RESET.", s.name, a.describe(), s.name),
        None => format!("Civil-OCS: imagery '{}' is back where it was fetched.", s.name),
    }));
    Ok(())
}

/// The typed line for point pairs.
fn fit_line(name: &str, pts: &[[f64; 2]]) -> String {
    let xy = |p: [f64; 2]| format!("{:.4},{:.4}", p[0], p[1]);
    let mut line = format!("RD_IMAGERYADJUST {name} FROM={} TO={}", xy(pts[0]), xy(pts[1]));
    if pts.len() == 4 {
        line.push_str(&format!(" FROM2={} TO2={}", xy(pts[2]), xy(pts[3])));
    }
    line
}

/// The pair picks: a spot on the picture, its true place, and once more
/// (Enter after the first pair: move only). Dispatches the typed form.
struct PairPick {
    name: String,
    pts: Vec<[f64; 2]>,
}

impl PairPick {
    fn new(name: &str) -> Self {
        Self { name: name.to_string(), pts: Vec::new() }
    }

    fn prompt_for(name: &str, n: usize) -> String {
        match n {
            0 => format!("RD_IMAGERYADJUST  '{name}' step 1 of 2: click a feature ON THE PICTURE (a building corner, a manhole):"),
            1 => "RD_IMAGERYADJUST  Step 2 of 2: click where that same feature REALLY is (snap to your survey); the picture slides by that much:".into(),
            2 => "RD_IMAGERYADJUST  Moved. Enter to finish, or to also fix turn and size: click a 2nd feature ON THE PICTURE, far from the 1st:".into(),
            _ => "RD_IMAGERYADJUST  Click where that 2nd feature REALLY is:".into(),
        }
    }

    fn point(&mut self, pt: [f64; 3]) -> CommandStep {
        self.pts.push([pt[0], pt[1]]);
        if self.pts.len() == 4 { CommandStep::Dispatch(fit_line(&self.name, &self.pts)) } else { CommandStep::NeedPoint }
    }

    fn enter(&mut self) -> CommandStep {
        match self.pts.len() {
            2 | 3 => {
                self.pts.truncate(2);
                CommandStep::Dispatch(fit_line(&self.name, &self.pts))
            }
            _ => CommandStep::Done,
        }
    }

    /// A line from the picture spot to the cursor while its true place is asked.
    fn preview(&self, pt: [f64; 3]) -> Vec<PreviewWire> {
        match self.pts.len() {
            1 | 3 => {
                let a = self.pts[self.pts.len() - 1];
                vec![PreviewWire::new(vec![[a[0], a[1], 0.0], pt])]
            }
            _ => Vec::new(),
        }
    }
}

impl InteractiveCommand for PairPick {
    fn prompt(&self) -> String {
        Self::prompt_for(&self.name, self.pts.len())
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        self.preview(pt)
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        self.point(pt)
    }
    fn on_enter(&mut self) -> CommandStep {
        self.enter()
    }
}

/// The bare `RD_IMAGERYADJUST` dialog: which picture and its correction.
/// Adjust applies the typed numbers (user: "I put east 1 and it still
/// makes me do it on screen"). Ticking "Click points" takes the point pairs
/// in this same command instead, so no dispatched line starts a pick;
/// ticking Reset puts the picture back.
struct AdjustDialog {
    pictures: Vec<Sidecar>,
    picture: usize,
    pick: bool,
    reset: bool,
    east: f64,
    north: f64,
    rotation: f64,
    scale: f64,
    error: Option<String>,
    picking: Option<PairPick>,
    closed: bool,
}

impl AdjustDialog {
    fn new(pictures: Vec<Sidecar>) -> Self {
        let mut d = Self {
            pictures,
            picture: 0,
            pick: false,
            reset: false,
            east: 0.0,
            north: 0.0,
            rotation: 0.0,
            scale: 1.0,
            error: None,
            picking: None,
            closed: false,
        };
        d.fill();
        d
    }

    /// The typed fields from the chosen picture's correction.
    fn fill(&mut self) {
        let a = self.pictures[self.picture].adjust.unwrap_or(Adjust::none([0.0, 0.0]));
        (self.east, self.north, self.rotation, self.scale) = (a.east, a.north, a.rotation, a.scale);
    }

    fn dialog(&self) -> DialogDef {
        let s = &self.pictures[self.picture];
        let now = match &s.adjust {
            Some(a) => format!("Now: {}.", a.describe()),
            None => "Now: where it was fetched (no correction).".into(),
        };
        let mut d = DialogDef::new("Adjust Picture Position").width(520.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not adjusted: {e}"), align_h: None });
        }
        d.with_control(DialogControl::Choice { id: "picture".into(), label: "Picture:".into(), options: self.pictures.iter().map(|s| s.name.clone()).collect(), default_index: self.picture })
        .with_control(DialogControl::InfoText { text: now, align_h: None })
        .with_control(DialogControl::Number { id: "east".into(), label: "Move east (m, from where it was fetched)".into(), default: self.east, min: None, max: None, step: Some(0.01) })
        .with_control(DialogControl::Number { id: "north".into(), label: "Move north (m)".into(), default: self.north, min: None, max: None, step: Some(0.01) })
        .with_control(DialogControl::Number { id: "rotation".into(), label: "Turn (°, counter-clockwise)".into(), default: self.rotation, min: Some(-180.0), max: Some(180.0), step: Some(0.001) })
        .with_control(DialogControl::Number { id: "scale".into(), label: "Scale (1 = as fetched)".into(), default: self.scale, min: Some(ADJUST_SCALE_RANGE.0), max: Some(ADJUST_SCALE_RANGE.1), step: Some(0.0001) })
        .with_control(DialogControl::Checkbox {
            id: "pick".into(),
            label: "Instead, click it into place: a feature on the picture, then where it really is (the numbers above are not used)".into(),
            default: self.pick,
        })
        .with_control(DialogControl::Checkbox { id: "reset".into(), label: "Reset: put it back where it was fetched".into(), default: self.reset })
        .submit_label("Adjust")
    }

    /// Keep the values; the line to dispatch, `None` for a pick, or why not.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<Option<String>, String> {
        let was = self.picture;
        if let Some(DialogValue::Choice { index, .. }) = values.get("picture") {
            self.picture = (*index).min(self.pictures.len() - 1);
        }
        if let Some(DialogValue::Bool(b)) = values.get("pick") {
            self.pick = *b;
        }
        if let Some(DialogValue::Bool(b)) = values.get("reset") {
            self.reset = *b;
        }
        for (id, field) in [("east", &mut self.east), ("north", &mut self.north), ("rotation", &mut self.rotation), ("scale", &mut self.scale)] {
            match values.get(id) {
                Some(DialogValue::Number(x)) => *field = *x,
                Some(DialogValue::Text(t)) => *field = number(id, t)?,
                _ => {}
            }
        }
        let name = self.pictures[self.picture].name.clone();
        match (self.reset, self.pick) {
            (true, true) => Err("tick Reset or Click into place, not both".into()),
            (true, false) => Ok(Some(format!("RD_IMAGERYADJUST {name} RESET"))),
            (false, true) => Ok(None),
            (false, false) => {
                if self.picture != was {
                    // Another picture chosen: its own values, to look at first.
                    self.fill();
                    return Err(format!("'{name}' chosen: its correction is in the fields; change them and press Adjust"));
                }
                let (east, north, rotation, scale) = (self.east, self.north, self.rotation, self.scale);
                Adjust { east, north, rotation, scale, pivot: [0.0, 0.0] }.check()?;
                Ok(Some(format!("RD_IMAGERYADJUST {name} SHIFT={east},{north} ROTATE={rotation} SCALE={scale}")))
            }
        }
    }
}

impl InteractiveCommand for AdjustDialog {
    fn prompt(&self) -> String {
        match &self.picking {
            Some(p) => p.prompt(),
            None => match &self.error {
                Some(e) => format!("RD_IMAGERYADJUST  {e}. Fix the values:"),
                None => "RD_IMAGERYADJUST  Adjust picture position:".into(),
            },
        }
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        self.picking.as_ref().map(|p| p.preview(pt)).unwrap_or_default()
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match &mut self.picking {
            Some(p) => p.point(pt),
            None => CommandStep::NeedPoint,
        }
    }
    fn on_enter(&mut self) -> CommandStep {
        match &mut self.picking {
            Some(p) => p.enter(),
            None if self.closed => CommandStep::Done,
            None => CommandStep::NeedPoint,
        }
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
            Ok(None) => {
                self.closed = true;
                self.error = None;
                self.picking = Some(PairPick::new(&self.pictures[self.picture].name));
                CommandStep::NeedPoint
            }
            Ok(Some(line)) => {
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
    use crate::commands::profiles_hunt::{with_config, TestHost};
    use std::collections::HashMap;

    fn close(a: [f64; 2], b: [f64; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6
    }

    #[test]
    fn typed_forms() {
        assert_eq!(adjust_args("").unwrap().ask, Ask::Dialog);
        assert_eq!(adjust_args("site PICK").unwrap(), AdjustArgs { name: Some("site".into()), ask: Ask::Pick });
        assert_eq!(adjust_args("site reset").unwrap().ask, Ask::Reset);
        assert_eq!(adjust_args("SHIFT=1.5,-2 ROTATE=0.1").unwrap().ask, Ask::Set { east: 1.5, north: -2.0, rotation: 0.1, scale: 1.0 });
        assert_eq!(adjust_args("s FROM=1,2 TO=3,4").unwrap().ask, Ask::Fit { from: vec![[1.0, 2.0]], to: vec![[3.0, 4.0]] });
        assert!(adjust_args("s FROM=1,2").unwrap_err().contains("go together"));
        assert!(adjust_args("s FROM=1,2 TO=3,4 FROM2=5,6").unwrap_err().contains("FROM2="));
        assert!(adjust_args("s PICK RESET").unwrap_err().contains("one way at a time"));
        assert!(adjust_args("s SHIFT=1").unwrap_err().contains("x,y"));
        assert!(adjust_args("s").unwrap_err().contains("say how"));
        assert!(adjust_args("s WHAT=1").unwrap_err().contains("not an option"));
    }

    #[test]
    fn one_pair_moves_and_two_pairs_turn_and_scale() {
        let none = Adjust::none([500.0, 500.0]);
        let moved = none.fit(&[[10.0, 10.0]], &[[11.5, 9.0]]).unwrap();
        assert!(close([moved.east, moved.north], [1.5, -1.0]) && moved.rotation == 0.0 && moved.scale == 1.0);
        // Known similarity: turn 90° about the origin, scale 1.01, move (100, 200).
        let truth = |p: [f64; 2]| [100.0 - 1.01 * p[1], 200.0 + 1.01 * p[0]];
        let (p1, p2) = ([0.0, 0.0], [50.0, 20.0]);
        let fit = none.fit(&[p1, p2], &[truth(p1), truth(p2)]).unwrap();
        assert!((fit.rotation - 90.0).abs() < 1e-9 && (fit.scale - 1.01).abs() < 1e-12, "{fit:?}");
        for p in [[3.0, 4.0], [500.0, 500.0], [-20.0, 7.5]] {
            assert!(close(fit.apply(p), truth(p)), "{p:?}");
        }
        // A second fit on the drawn picture composes with the first.
        let again = fit.fit(&[fit.apply([0.0, 0.0])], &[[truth([0.0, 0.0])[0] + 2.0, truth([0.0, 0.0])[1]]]).unwrap();
        for p in [[3.0, 4.0], [80.0, -1.0]] {
            let t = truth(p);
            assert!(close(again.apply(p), [t[0] + 2.0, t[1]]));
        }
        // Mis-clicks are refused.
        assert!(none.fit(&[[0.0, 0.0], [0.2, 0.0]], &[[0.0, 0.0], [10.0, 0.0]]).unwrap_err().contains("apart"));
        assert!(none.fit(&[[0.0, 0.0], [10.0, 0.0]], &[[0.0, 0.0], [100.0, 0.0]]).unwrap_err().contains("scale"));
    }

    #[test]
    fn the_world_file_carries_the_correction() {
        let s = Sidecar {
            name: "a".into(),
            image: "a.png".into(),
            source: "s2".into(),
            source_label: String::new(),
            url_template: String::new(),
            attribution: String::new(),
            licence: String::new(),
            fetched: String::new(),
            epsg: 3776,
            extent: [1000.0, 2000.0, 1100.0, 2050.0],
            res: 0.5,
            width: 200,
            height: 100,
            zoom: 18,
            tiles: 1,
            resampling: "bilinear".into(),
            adjust: Some(Adjust { east: 2.0, north: -1.0, rotation: 90.0, scale: 1.0, pivot: [1000.0, 2050.0] }),
        };
        let t = s.placed_transform();
        // The top-left corner is the pivot: only moved. A row runs north now.
        assert!(close([t.x0, t.y0], [1002.0, 2049.0]));
        assert!(close([t.dx, t.ry], [0.0, 0.5]) && close([t.rx, t.dy], [0.5, 0.0]));
        let none = Sidecar { adjust: None, ..s };
        assert_eq!(none.placed_transform(), none.fetched_transform());
    }

    /// A project with one picture file and its record.
    fn picture_project() -> Project {
        let p = crate::project::tests::temp_project("imagery-adjust");
        let dir = Sidecar::dir(&p.dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("site.png"), civil_geo::rgb::RgbImage::new(4, 2).encode_png().unwrap()).unwrap();
        let s = Sidecar {
            name: "site".into(),
            image: "site.png".into(),
            source: "s2".into(),
            source_label: "Sentinel".into(),
            url_template: String::new(),
            attribution: "EOX".into(),
            licence: String::new(),
            fetched: String::new(),
            epsg: 3776,
            extent: [0.0, 0.0, 40.0, 20.0],
            res: 10.0,
            width: 4,
            height: 2,
            zoom: 12,
            tiles: 1,
            resampling: "bilinear".into(),
            adjust: None,
        };
        s.save(&p.dir).unwrap();
        s.write_world(&p.dir).unwrap();
        p
    }

    fn drawn_image(host: &TestHost) -> RasterImage {
        host.doc.entities().find_map(|e| if let EntityType::RasterImage(r) = e { Some(r.clone()) } else { None }).expect("an image drawn")
    }

    #[test]
    fn typed_fit_and_reset_save_redraw_and_rewrite_the_world_file() {
        let p = picture_project();
        let mut host = TestHost::new();
        with_config(&p, || {
            imagery_adjust(&mut host, "FROM=0,0 TO=1.5,-2");
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            let s = Sidecar::load(&p.dir, "site").unwrap();
            let a = s.adjust.expect("a correction saved");
            assert!(close([a.east, a.north], [1.5, -2.0]));
            let r = drawn_image(&host);
            assert!(close([r.insertion_point.x, r.insertion_point.y], [1.5, -2.0]));
            assert!(close([r.u_vector.x, r.u_vector.y], [10.0, 0.0]));
            let w = civil_geo::worldfile::WorldFile::read(&Sidecar::dir(&p.dir).join("site.pgw")).unwrap();
            assert!(close([w.x_center, w.y_center], [6.5, 13.0]), "{w:?}");
            assert!(host.infos.iter().any(|l| l.contains("moved 1.500 m E, -2.000 m N")));

            imagery_adjust(&mut host, "site SHIFT=0,0 ROTATE=90");
            let r = drawn_image(&host);
            assert!(close([r.u_vector.x, r.u_vector.y], [0.0, 10.0]) && close([r.v_vector.x, r.v_vector.y], [-10.0, 0.0]));

            imagery_adjust(&mut host, "site RESET");
            assert_eq!(Sidecar::load(&p.dir, "site").unwrap().adjust, None);
            let w = civil_geo::worldfile::WorldFile::read(&Sidecar::dir(&p.dir).join("site.pgw")).unwrap();
            assert!(close([w.x_center, w.y_center], [5.0, 15.0]));
            assert_eq!(host.doc.entities().filter(|e| matches!(e, EntityType::RasterImage(_))).count(), 1);
        });
    }

    #[test]
    fn picks_take_one_or_two_pairs_and_dispatch_the_typed_form() {
        let mut p = PairPick::new("site");
        assert!(matches!(p.enter(), CommandStep::Done));
        let mut p = PairPick::new("site");
        assert!(matches!(p.point([0.0, 0.0, 0.0]), CommandStep::NeedPoint));
        assert_eq!(p.preview([1.0, 1.0, 0.0]).len(), 1);
        assert!(matches!(p.point([1.0, 2.0, 0.0]), CommandStep::NeedPoint));
        assert!(p.prompt().contains("Enter to finish"));
        let CommandStep::Dispatch(line) = p.enter() else { panic!("a line") };
        assert_eq!(line, "RD_IMAGERYADJUST site FROM=0.0000,0.0000 TO=1.0000,2.0000");
        let mut p = PairPick::new("site");
        for pt in [[0.0, 0.0], [1.0, 0.0], [100.0, 0.0]] {
            p.point([pt[0], pt[1], 0.0]);
        }
        let CommandStep::Dispatch(line) = p.point([101.0, 0.5, 0.0]) else { panic!("a line") };
        assert!(line.ends_with("FROM2=100.0000,0.0000 TO2=101.0000,0.5000"), "{line}");
        assert!(adjust_args(line.trim_start_matches("RD_IMAGERYADJUST")).is_ok());
    }

    fn sidecar(name: &str, adjust: Option<Adjust>) -> Sidecar {
        Sidecar {
            name: name.into(),
            image: format!("{name}.png"),
            source: "s2".into(),
            source_label: String::new(),
            url_template: String::new(),
            attribution: String::new(),
            licence: String::new(),
            fetched: String::new(),
            epsg: 3776,
            extent: [0.0, 0.0, 10.0, 10.0],
            res: 1.0,
            width: 10,
            height: 10,
            zoom: 1,
            tiles: 1,
            resampling: String::new(),
            adjust,
        }
    }

    #[test]
    fn dialog_picks_in_the_same_command_and_types_the_rest() {
        let b = Some(Adjust { east: 1.25, north: 0.0, rotation: 0.0, scale: 1.0, pivot: [0.0, 0.0] });
        let mut d = AdjustDialog::new(vec![sidecar("a", None), sidecar("b", b)]);
        assert_eq!((d.east, d.scale), (0.0, 1.0));
        let choice = |i: usize| DialogValue::Choice { index: i, text: String::new() };
        // Pick: no line, the picks run here.
        let v: HashMap<String, DialogValue> = [("pick".to_string(), DialogValue::Bool(true))].into();
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
        assert!(d.picking.is_some() && d.modal_dialog().is_none());
        assert!(d.prompt().contains("'a'"));
        // Typed, another picture chosen: its values come first.
        let mut d = AdjustDialog::new(vec![sidecar("a", None), sidecar("b", b)]);
        let v: HashMap<String, DialogValue> = [("picture".to_string(), choice(1))].into();
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
        assert_eq!(d.east, 1.25);
        let v: HashMap<String, DialogValue> = [("picture".to_string(), choice(1)), ("rotation".to_string(), DialogValue::Number(0.5))].into();
        let CommandStep::Dispatch(line) = d.on_dialog_response(DialogResponse::Submitted(v)) else { panic!("a line") };
        assert_eq!(line, "RD_IMAGERYADJUST b SHIFT=1.25,0 ROTATE=0.5 SCALE=1");
        // A scale out of range reopens with the reason.
        let mut d = AdjustDialog::new(vec![sidecar("a", None)]);
        let v: HashMap<String, DialogValue> = [("scale".to_string(), DialogValue::Number(3.0))].into();
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap_or("").contains("scale"));
        // Just a number typed, nothing ticked: applied (the user's case).
        let mut d = AdjustDialog::new(vec![sidecar("a", None)]);
        let v: HashMap<String, DialogValue> = [("east".to_string(), DialogValue::Number(1.0))].into();
        let CommandStep::Dispatch(line) = d.on_dialog_response(DialogResponse::Submitted(v)) else { panic!("a line") };
        assert_eq!(line, "RD_IMAGERYADJUST a SHIFT=1,0 ROTATE=0 SCALE=1");
        // Reset.
        let mut d = AdjustDialog::new(vec![sidecar("a", None)]);
        let v: HashMap<String, DialogValue> = [("reset".to_string(), DialogValue::Bool(true))].into();
        let CommandStep::Dispatch(line) = d.on_dialog_response(DialogResponse::Submitted(v)) else { panic!("a line") };
        assert_eq!(line, "RD_IMAGERYADJUST a RESET");
    }
}
