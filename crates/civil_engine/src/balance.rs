// SPDX-License-Identifier: GPL-3.0-or-later
//! Runoff/runout balance per curve, ported from the VB6 superelevation app
//! (`Superelevation Manager/sdskreppi.zip`, form `balance`, handlers
//! `Command1`-`Command6` and `Command20`, plus `ana1` `Command1`/`Command7`).
//! Not from Road. The VB source was written by FP and is ported to
//! GPL-3.0 with permission.
//!
//! For each curve the VB stores a runoff (`Roff`), a runout (`Rout`) and a
//! percentage at each end. The percentage is the **share of the runoff that
//! lies outside the curve** (on the tangent), so the transition starts at
//! `PC − Roff·p/100 − Rout`. The search (`Command3`) raises `p` from 66.66 in
//! steps of 1 until the part of the curve at full Se passes 33.33 % of its
//! length, or 90 is passed, then keeps the last value tried.
//!
//! Two curves whose transitions overlap are fixed by pair: same direction
//! (`Command8`/`Command14`, [`fix_same_direction`]) or opposite directions
//! (`Command13`, [`direct_rotation`]).
//!
//! Engine only. Simple curves only: a curve with spirals is refused, not
//! guessed. Se is taken as given by [`balance`]; [`balance_alignment`] reads
//! each curve's rate from [`superelevation::applied_e`], the same one
//! `superelevation::calculate` applies. Nothing else here touches
//! `RD_SUPERELEV`, corridors or saved files. Differences from the VB are
//! listed in `docs/vb6-port-plan.md`. Oracle: `tools/balance_vb.py`.

use serde::{Deserialize, Serialize};

/// The VB's literals, as settings. The VB has no stated rule for them
/// (balance:1698, 1701, 1407; plan "Defaults").
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BalanceSettings {
    /// Normal crown, percent (`Text8`, balance:729). One setting everywhere.
    pub crown: f64,
    /// Search start, percent of runoff outside the curve (66.66, balance:1698).
    pub pct_min: f64,
    /// Search limit (90, balance:1701).
    pub pct_max: f64,
    /// Search step. The VB's `For` steps by 1 (balance:1389).
    pub pct_step: f64,
    /// The search stops once the part at full Se is above this percent of
    /// the curve length (33.33, balance:1407).
    pub full_share_min: f64,
    /// Smallest overlap, metres, for which opposite curves rotate directly
    /// (15, a literal at balance:1102 although the comment at :1086 calls it
    /// a variable).
    pub direct_overlap_min: f64,
    /// Scale the second curve's runoff by `(Se − crown)/Se` twice in the
    /// same-direction fix, as the VB does when the curves no longer overlap
    /// (balance:1574, 1599). Default false: once.
    pub scale_second_twice: bool,
}

impl Default for BalanceSettings {
    fn default() -> Self {
        BalanceSettings { crown: 2.0, pct_min: 66.66, pct_max: 90.0, pct_step: 1.0, full_share_min: 33.33,
            direct_overlap_min: 15.0,
            scale_second_twice: false,
        }
    }
}

/// How a curve end is joined to its neighbour once the pair is fixed
/// (grid cols 24/25 "RDE"/"RDS"/"CI").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RotationCode {
    /// Same direction: the crown is kept between the curves (`CI`).
    Ci,
    /// Direct rotation, entry end of the second curve (`RDE`).
    Rde,
    /// Direct rotation, exit end of the first curve (`RDS`).
    Rds,
}

/// Which way a curve turns. The pair fixes only act on the right pairing:
/// same direction for [`fix_same_direction`], opposite for [`direct_rotation`]
/// (the VB compares `sen1` with `sen2`, balance:1103, 1173, 1528).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CurveDirection {
    Left,
    Right,
}

/// One curve as the balance reads it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BalanceCurve {
    /// Turning direction (balance `sen`).
    pub dir: CurveDirection,
    /// PC (internal station).
    pub pc: f64,
    /// PT (internal station).
    pub pt: f64,
    /// Design Se, percent, as given. 0 or less means no transition.
    pub se: f64,
    /// Runoff length "Roff PROY" (col 7), metres.
    pub runoff: f64,
    /// The curve has spirals. Refused: the VB ignores them (PC = PI − ST).
    pub spiral: bool,
}

/// Why the balance could not be computed.
#[derive(Debug, Clone, PartialEq)]
pub enum BalanceError {
    NotFinite(&'static str),
    Invalid(&'static str),
    /// Curve `usize` (0-based) has spirals.
    Spiral(usize),
    /// Curve `usize` starts before the previous one ends, or ends before it starts.
    Order(usize),
}

impl std::fmt::Display for BalanceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BalanceError::NotFinite(n) => write!(f, "balance: {n} is not a finite number"),
            BalanceError::Invalid(n) => write!(f, "balance: {n}"),
            BalanceError::Spiral(i) => {
                write!(f, "balance: curve {} has spirals; the balance covers simple curves only", i + 1)
            }
            BalanceError::Order(i) => write!(f, "balance: curve {} overlaps the previous one or has no length", i + 1),
        }
    }
}

impl std::error::Error for BalanceError {}

fn finite(v: f64, name: &'static str) -> Result<(), BalanceError> {
    if v.is_finite() { Ok(()) } else { Err(BalanceError::NotFinite(name)) }
}

fn check_settings(s: &BalanceSettings) -> Result<(), BalanceError> {
    finite(s.crown, "crown")?;
    finite(s.pct_min, "search start")?;
    finite(s.pct_max, "search limit")?;
    finite(s.pct_step, "search step")?;
    finite(s.full_share_min, "full-Se share")?;
    if s.crown <= 0.0 {
        return Err(BalanceError::Invalid("crown must be above zero"));
    }
    if s.pct_min < 0.0 || s.pct_max > 100.0 || s.pct_min > s.pct_max {
        return Err(BalanceError::Invalid("search range must satisfy 0 <= start <= limit <= 100"));
    }
    if s.pct_step <= 0.0 {
        return Err(BalanceError::Invalid("search step must be above zero"));
    }
    finite(s.direct_overlap_min, "direct-rotation overlap")?;
    if s.direct_overlap_min < 0.0 {
        return Err(BalanceError::Invalid("direct-rotation overlap must not be negative"));
    }
    if !(0.0..=100.0).contains(&s.full_share_min) {
        return Err(BalanceError::Invalid("full-Se share must be between 0 and 100"));
    }
    Ok(())
}

/// VB `Format(x, "#00.00")`: round half away from zero to 0.01.
fn fmt2(x: f64) -> f64 {
    (x.abs() * 100.0 + 0.5).floor().copysign(x) / 100.0
}

/// Runoff `Lr = adj·w·n·Se/Δ` (ana1:991). With `whole_metre` it is cut to
/// whole metres with `Int` (ana1:993), so it can fall up to 1 m below the
/// AASHTO value (open question 7; the VB always does this).
pub fn runoff_length(
    adjustment: f64,
    semi_width: f64,
    lanes_rotated: f64,
    se: f64,
    max_gradient: f64,
    whole_metre: bool,
) -> Result<f64, BalanceError> {
    for (v, n) in [(adjustment, "adjustment"), (semi_width, "width"), (lanes_rotated, "lanes"), (se, "Se"), (max_gradient, "gradient")] {
        finite(v, n)?;
    }
    if max_gradient <= 0.0 {
        return Err(BalanceError::Invalid("maximum relative gradient must be above zero"));
    }
    let lr = adjustment * semi_width * lanes_rotated * se / max_gradient;
    Ok(if whole_metre { lr.floor() } else { lr })
}

/// The balance of one curve (balance grid cols 9-19).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CurveBalance {
    /// Turning direction, copied from the input curve.
    pub dir: CurveDirection,
    pub pc: f64,
    pub pt: f64,
    pub se: f64,
    /// Entry runout, runoff and percent outside the curve (cols 9-11).
    pub rout_in: f64,
    pub roff_in: f64,
    pub pct_in: f64,
    /// Exit runout, runoff and percent (cols 12-14).
    pub rout_out: f64,
    pub roff_out: f64,
    pub pct_out: f64,
    /// Runoff lying inside the curve, both ends (col 15, `l`).
    pub inside: f64,
    /// Curve length at full Se (col 16, `l1`).
    pub full_length: f64,
    /// Percent of the curve at full Se (col 17).
    pub full_share: f64,
    /// The search ended with the share above the limit. False: it ran out of
    /// range and kept the last percent tried.
    pub share_reached: bool,
    /// Start of the transition (col 18, `it`).
    pub begin: f64,
    /// End of the transition (col 19, `ft`).
    pub finish: f64,
    /// This curve's transition starts before the previous one ends (col 20 "prob").
    pub clash_in: bool,
    /// This curve's transition ends after the next one starts (col 21 "prob").
    pub clash_out: bool,
    /// Set by a pair fix at the entry end (col 24).
    #[serde(default)]
    pub code_in: Option<RotationCode>,
    /// Set by a pair fix at the exit end (col 25).
    #[serde(default)]
    pub code_out: Option<RotationCode>,
}

impl CurveBalance {
    /// `Command2` + `Command5`: recompute `inside`, `full_length`, `full_share`,
    /// `begin` and `finish` from the stored percentages (balance:1308-1315, 1458-1460).
    pub fn set_percentages(&mut self, pct_in: f64, pct_out: f64) {
        self.pct_in = pct_in;
        self.pct_out = pct_out;
        self.refresh();
    }

    fn refresh(&mut self) {
        let lc = self.pt - self.pc;
        // balance:1308 / 1404
        self.inside = self.roff_in + self.roff_out - self.pct_in * self.roff_in / 100.0 - self.pct_out * self.roff_out / 100.0;
        self.full_length = lc - self.inside; // :1309
        self.full_share = (lc - self.inside) / lc * 100.0; // :1310
        self.begin = self.pc - self.roff_in * self.pct_in / 100.0 - self.rout_in; // :1458
        self.finish = self.pt + self.roff_out * self.pct_out / 100.0 + self.rout_out; // :1460
    }

    /// The eight critical stations in `superelevation::CurveSuper::stations`
    /// order (balance:1335-1340, `Command20`): begin normal crown, level
    /// crown, reverse crown, begin full, end full, reverse out, level out,
    /// end normal crown. The outside lane takes `Rout` to reach level and
    /// `Rout` more to reach the reverse crown.
    pub fn stations(&self) -> [f64; 8] {
        let (it, ft) = (self.begin, self.finish);
        [
            it,
            it + self.rout_in,
            it + 2.0 * self.rout_in,
            it + self.rout_in + self.roff_in,
            ft - self.rout_out - self.roff_out,
            ft - 2.0 * self.rout_out,
            ft - self.rout_out,
            ft,
        ]
    }
}

/// The slope of the two lanes at one station (percent; see [`lane_slopes`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LaneSlopes {
    /// The lane on the outside of the curve: crown -> level -> reverse crown -> full Se.
    pub outside: f64,
    /// The lane on the inside: the crown until the reverse crown, then to -Se.
    pub inside: f64,
}

/// Lane slopes of a balanced curve at station `x` (percent, signed as
/// `superelevation::cross_slopes`: the outside lane is `-crown` before the
/// transition and `+Se` in full, the inside lane `-crown` and `-Se`).
/// `None` outside `begin..=finish`, or when the curve has no Se.
///
/// This is balance1 `Command12`'s rule (balance1:1779-1808), `bb` = -`crown`:
/// X1..X2 outside `bb -> -bb`, X2..X4 `-bb -> Se`, X4..X5 `Se`, X5..X7
/// `Se -> -bb`, X7..X8 `-bb -> bb`; inside `bb` except X2..X4 `bb -> -Se`,
/// X4..X5 `-Se`, X5..X7 `-Se -> bb`. Where the VB reads the code in grid col
/// 24 for the whole curve, each end here follows its own code: `Rde` makes
/// the entry one ramp `0 -> Se` over X1..X4 (balance1:1797-1801) and `Rds`
/// the exit one ramp `Se -> 0` over X5..X8 (balance1:1810-1815). `Ci` is the
/// plain shape: the crown is kept between the curves, because the runout is
/// 0 (the VB's `Else` also sends a `CI` code down the `Rds` branch, which
/// looks like an oversight; not copied).
pub fn lane_slopes(b: &CurveBalance, crown: f64, x: f64) -> Option<LaneSlopes> {
    if b.se <= 0.0 || !(x >= b.begin && x <= b.finish) {
        return None;
    }
    let (e, bb) = (b.se, -crown);
    let x1 = b.begin;
    let x2 = x1 + 2.0 * b.rout_in;
    let x4 = x1 + b.rout_in + b.roff_in;
    let x8 = b.finish;
    let x7 = x8 - 2.0 * b.rout_out;
    let x5 = x8 - b.rout_out - b.roff_out;
    let mut out: Vec<(f64, f64)> = Vec::with_capacity(6);
    let mut ins: Vec<(f64, f64)> = Vec::with_capacity(6);
    if b.code_in == Some(RotationCode::Rde) {
        out.extend([(x1, 0.0), (x4, e)]);
        ins.extend([(x1, 0.0), (x4, -e)]);
    } else {
        out.extend([(x1, bb), (x2, -bb), (x4, e)]);
        ins.extend([(x1, bb), (x2, bb), (x4, -e)]);
    }
    if b.code_out == Some(RotationCode::Rds) {
        out.extend([(x5, e), (x8, 0.0)]);
        ins.extend([(x5, -e), (x8, 0.0)]);
    } else {
        out.extend([(x5, e), (x7, -bb), (x8, bb)]);
        ins.extend([(x5, -e), (x7, bb), (x8, bb)]);
    }
    Some(LaneSlopes { outside: along(&out, x)?, inside: along(&ins, x)? })
}

/// One row of the events table: a station and the slope of the left and right
/// lane there (percent, signed like [`lane_slopes`]; raw, not rounded).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CurveEvent {
    pub station: f64,
    pub left: f64,
    pub right: f64,
}

/// The events table as CSV (`curve,station,left,right`, one line per event,
/// curve numbered from 1). `station` maps an internal station to the one the
/// user sees (station equations); stations and slopes (percent) print with
/// three decimals, a `.` separator and `\n` line ends.
pub fn events_csv(rows: &[(usize, CurveEvent)], station: impl Fn(f64) -> f64) -> String {
    let mut out = String::from("curve,station,left,right\n");
    for (k, e) in rows {
        out.push_str(&format!("{k},{:.3},{:.3},{:.3}\n", station(e.station), e.left, e.right));
    }
    out
}

/// The events of one balanced curve, `graftran` `Command2` ("TABLA DE EVENTOS
/// POR ESTAC", graftran:1573-1901): the stations where a lane slope changes
/// and the slopes there, in nine layouts by the entry and exit codes
/// (graftran:1610-1621): `CN1` plain (1623-1656), `CN2` `Rde`+plain
/// (1660-1688), `CN3` plain+`Rds` (1690-1720), `CN4` `Rde`+`Rds` (1723-1747),
/// `CN5` plain+`Ci` (1751-1776), `CN6` `Ci`+plain (1778-1802), `CN7` `Ci`+`Ci`
/// (1806-1826), `CN8` `Rde`+`Ci` (1832-1854), `CN9` `Ci`+`Rds` (1858-1881).
/// The stations are A = begin, b = A + Rout_in, c = b + Rout_in,
/// D = A + Rout_in + Roff_in, E = H - Roff_out - Rout_out, f = H - 2 Rout_out,
/// G = H - Rout_out, H = finish (graftran:1601-1606). A right curve's left
/// lane is the outside one; a left curve mirrors it.
///
/// The VB writes the crown as a literal 2 (graftran:1631-1655); `crown` takes
/// its place, so the table agrees with [`lane_slopes`] given the same crown.
/// A direct-rotation entry puts b at `crown * Roff_in / Se` after A (the VB's
/// `2 * Roff / Se`, graftran:1668), and a direct-rotation exit puts G at
/// `(Se - crown) * Roff_out / Se` after E (graftran:1705). Where the VB
/// handles none of the nine combinations (for example no runout and no code)
/// the list is empty, like the VB's skipped curve; so it is for a curve with
/// no Se.
///
/// **Deliberate divergence from the VB.** For a RIGHT curve, `CN2` (`Rde`
/// in, plain out, graftran:1668-1676) prints D, E, f, G and H with the LEFT
/// curve's signs (`SEI = -se`, `SED = se`, f -2/2, G -2/0): a copy-paste from
/// the left branch, which would bank the road the wrong way. This port
/// mirrors the right curve like every other layout (D = left `+Se`, right
/// `-Se`), and agrees with [`lane_slopes`]. See `docs/vb6-port-notes.md`
/// section 6.
pub fn curve_events(b: &CurveBalance, crown: f64) -> Vec<CurveEvent> {
    use RotationCode::{Ci, Rde, Rds};
    if b.se <= 0.0 {
        return Vec::new();
    }
    let (e, c) = (b.se, crown);
    let (a, h) = (b.begin, b.finish);
    let sb = a + b.rout_in;
    let sc = sb + b.rout_in;
    let d = a + b.rout_in + b.roff_in;
    let g = h - b.rout_out;
    let f = g - b.rout_out;
    let ee = h - b.roff_out - b.rout_out;
    let sb_rde = c * b.roff_in / e + a;
    let g_rds = (e - c) * b.roff_out / e + ee;
    // (station, outside lane, inside lane); a right curve's left lane is the outside one.
    let ev: Vec<(f64, f64, f64)> = match (b.code_in, b.code_out) {
        (None, None) if b.rout_in > 0.0 && b.rout_out > 0.0 => vec![
            (a, -c, -c), (sb, 0.0, -c), (sc, c, -c), (d, e, -e), (ee, e, -e), (f, c, -c), (g, 0.0, -c), (h, -c, -c),
        ],
        (Some(Rde), None) if b.rout_out > 0.0 => vec![
            (a, 0.0, 0.0), (sb_rde, c, -c), (d, e, -e), (ee, e, -e), (f, c, -c), (g, 0.0, -c), (h, -c, -c),
        ],
        (None, Some(Rds)) if b.rout_in > 0.0 => vec![
            (a, -c, -c), (sb, 0.0, -c), (sc, c, -c), (d, e, -e), (ee, e, -e), (g_rds, c, -c), (h, 0.0, 0.0),
        ],
        (Some(Rde), Some(Rds)) => vec![(a, 0.0, 0.0), (sb_rde, c, -c), (d, e, -e), (ee, e, -e), (g_rds, c, -c), (h, 0.0, 0.0)],
        (None, Some(Ci)) if b.rout_in > 0.0 => {
            vec![(a, -c, -c), (sb, 0.0, -c), (sc, c, -c), (d, e, -e), (ee, e, -e), (h, c, -c)]
        }
        (Some(Ci), None) if b.rout_out > 0.0 => {
            vec![(a, c, -c), (d, e, -e), (ee, e, -e), (f, c, -c), (g, 0.0, -c), (h, -c, -c)]
        }
        (Some(Ci), Some(Ci)) => vec![(a, c, -c), (d, e, -e), (ee, e, -e), (h, c, -c)],
        (Some(Rde), Some(Ci)) => vec![(a, 0.0, 0.0), (sb_rde, c, -c), (d, e, -e), (ee, e, -e), (h, c, -c)],
        (Some(Ci), Some(Rds)) => vec![(a, c, -c), (d, e, -e), (ee, e, -e), (g_rds, c, -c), (h, 0.0, 0.0)],
        _ => Vec::new(),
    };
    ev.into_iter()
        .map(|(station, out, inn)| match b.dir {
            CurveDirection::Right => CurveEvent { station, left: out, right: inn },
            CurveDirection::Left => CurveEvent { station, left: inn, right: out },
        })
        .collect()
}

/// Piecewise-linear value at `x`; zero-width steps are skipped.
fn along(pts: &[(f64, f64)], x: f64) -> Option<f64> {
    pts.windows(2)
        .find(|w| w[1].0 > w[0].0 && w[0].0 <= x && x <= w[1].0)
        .map(|w| w[0].1 + (w[1].1 - w[0].1) * (x - w[0].0) / (w[1].0 - w[0].0))
        .or_else(|| pts.iter().find(|p| p.0 == x).map(|p| p.1))
}

/// Tangent between two curves (ana1 `Command1`, :735-749).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TangentCheck {
    /// Next PC minus this PT (ana1:745).
    pub gap: f64,
    /// `0.6·Roff₁ + 0.6·Roff₂ + Rout₁ + Rout₂` (ana1:744).
    pub minimum: f64,
    /// `gap >= minimum` (the VB flags "no" when `gap < minimum`, ana1:749).
    pub ok: bool,
}

/// The balance of a run of curves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Balance {
    pub curves: Vec<CurveBalance>,
    /// One per neighbouring pair: `tangents[i]` is between curve `i` and `i + 1`.
    pub tangents: Vec<TangentCheck>,
}

/// Whether the runoff reduction ([`BalanceChoices::reduce_pct`], the VB's
/// `Command10`) happens before the percent search. The VB reduces the table
/// it already balanced and does not search again (balance:766-775), so
/// `false`; `true` would search on the reduced runoff so the 33.33 % rule
/// still holds. The one place to switch it (a user question, SPEC §9 Q4).
const REDUCE_BEFORE_SEARCH: bool = false;

/// What the user decided about one curve (see
/// [`crate::superelevation::CurveChoice`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CurveSel {
    /// Balanced at all. Always true in auto mode; in manual mode only a
    /// curve with a choice.
    pub balanced: bool,
    /// Typed percents outside the curve; the search runs for the others.
    pub pct_in: Option<f64>,
    pub pct_out: Option<f64>,
}

/// What the user decided about a clashing pair.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PairSel {
    /// `forced` rotates below `direct_overlap_min` too.
    DirectRotation { forced: bool },
    ShareTangent,
    Leave,
}

/// The decisions a balance takes besides its settings, by curve index.
/// `Default` is "automatic everywhere", which is [`balance_and_fix`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BalanceChoices {
    /// Manual mode: a curve without a `CurveSel` stays plain and a clashing
    /// pair without a `PairSel` stays unresolved.
    pub manual: bool,
    /// By curve index; missing entries are "no choice".
    pub curves: Vec<Option<CurveSel>>,
    /// By index of the pair's first curve.
    pub pairs: Vec<Option<PairSel>>,
    /// Reduce every runoff by this percent after balancing (None = no).
    pub reduce_pct: Option<f64>,
}

impl BalanceChoices {
    fn curve(&self, i: usize) -> CurveSel {
        match self.curves.get(i).copied().flatten() {
            Some(c) => c,
            None => CurveSel { balanced: !self.manual, pct_in: None, pct_out: None },
        }
    }

    fn pair(&self, i: usize) -> Option<PairSel> {
        self.pairs.get(i).copied().flatten()
    }
}

/// `Command10`: runoffs times `(100 − p)/100`, runouts recomputed with the
/// crown setting (the VB hard-codes 2.5 there, balance:773).
fn reduce_runoff(b: &mut CurveBalance, pct: f64, s: &BalanceSettings) {
    if b.se <= 0.0 {
        return;
    }
    let k = (100.0 - pct) / 100.0;
    b.roff_in = fmt2(b.roff_in * k);
    b.roff_out = fmt2(b.roff_out * k);
    b.rout_in = fmt2(b.roff_in * s.crown / b.se);
    b.rout_out = fmt2(b.roff_out * s.crown / b.se);
    b.refresh();
}

/// One curve (`Command1` then `Command3`).
fn balance_curve(c: &BalanceCurve, s: &BalanceSettings, sel: &CurveSel, reduce: Option<f64>) -> CurveBalance {
    let mut b = CurveBalance {
        dir: c.dir,
        pc: c.pc,
        pt: c.pt,
        se: c.se,
        rout_in: 0.0,
        roff_in: 0.0,
        pct_in: 0.0,
        rout_out: 0.0,
        roff_out: 0.0,
        pct_out: 0.0,
        inside: 0.0,
        full_length: 0.0,
        full_share: 0.0,
        share_reached: true,
        begin: c.pc,
        finish: c.pt,
        clash_in: false,
        clash_out: false,
        code_in: None,
        code_out: None,
    };
    if c.se <= 0.0 {
        // balance:741, 747, 1390: no transition; the percentages stay empty.
        b.full_length = c.pt - c.pc;
        b.full_share = 100.0;
        return b;
    }
    let rout = fmt2(c.runoff * s.crown / c.se); // balance:742 (Format "#00.00")
    b.rout_in = rout;
    b.rout_out = rout;
    b.roff_in = c.runoff;
    b.roff_out = c.runoff;
    if let Some(r) = reduce.filter(|_| REDUCE_BEFORE_SEARCH) {
        reduce_runoff(&mut b, r, s);
    }
    if let (Some(pi), Some(po)) = (sel.pct_in, sel.pct_out) {
        // Both ends typed: nothing to search (the user's numbers stay even if
        // they fail the share rule).
        b.set_percentages(pi, po);
        b.share_reached = b.full_share > s.full_share_min;
    } else {
        // balance:750-755, 1389-1407. `For i = Text1 To Text10` steps from the
        // start. A typed end is held while the other end searches.
        let mut p = s.pct_min;
        b.share_reached = false;
        let mut last = p;
        while p <= s.pct_max {
            last = p;
            b.set_percentages(sel.pct_in.unwrap_or(p), sel.pct_out.unwrap_or(p));
            if b.full_share > s.full_share_min {
                b.share_reached = true;
                break;
            }
            p += s.pct_step;
        }
        b.set_percentages(sel.pct_in.unwrap_or(last), sel.pct_out.unwrap_or(last));
    }
    if let Some(r) = reduce.filter(|_| !REDUCE_BEFORE_SEARCH) {
        reduce_runoff(&mut b, r, s);
    }
    b
}

/// Balance every curve, then check tangents and clashes between all
/// neighbours. Curves must be in station order. All pairs are checked; the VB
/// skips curve 1's exit (balance:1473) and the last curve's entry.
pub fn balance(curves: &[BalanceCurve], s: &BalanceSettings) -> Result<Balance, BalanceError> {
    balance_with(curves, s, &[], None)
}

/// [`balance`] with decisions: `sels[i]` for curve `i` (missing = automatic)
/// and a runoff reduction percent.
fn balance_with(curves: &[BalanceCurve], s: &BalanceSettings, sels: &[CurveSel], reduce: Option<f64>) -> Result<Balance, BalanceError> {
    check_settings(s)?;
    let mut prev_pt = f64::NEG_INFINITY;
    for (i, c) in curves.iter().enumerate() {
        finite(c.pc, "PC")?;
        finite(c.pt, "PT")?;
        finite(c.se, "Se")?;
        finite(c.runoff, "runoff")?;
        if c.spiral {
            return Err(BalanceError::Spiral(i));
        }
        if c.pt <= c.pc || c.pc < prev_pt {
            return Err(BalanceError::Order(i));
        }
        if c.runoff < 0.0 {
            return Err(BalanceError::Invalid("runoff must not be negative"));
        }
        prev_pt = c.pt;
    }
    let auto = CurveSel { balanced: true, pct_in: None, pct_out: None };
    let mut out: Vec<CurveBalance> =
        curves.iter().enumerate().map(|(i, c)| balance_curve(c, s, sels.get(i).unwrap_or(&auto), reduce)).collect();
    // Command6, balance:1486-1487, for every pair.
    for i in 1..out.len() {
        if out[i].begin < out[i - 1].finish {
            out[i].clash_in = true;
        }
        if out[i - 1].finish > out[i].begin {
            out[i - 1].clash_out = true;
        }
    }
    let tangents = out
        .windows(2)
        .map(|w| {
            let gap = w[1].pc - w[0].pt;
            let minimum = 0.6 * w[0].roff_in + 0.6 * w[1].roff_in + w[0].rout_in + w[1].rout_in;
            TangentCheck { gap, minimum, ok: gap >= minimum }
        })
        .collect();
    Ok(Balance { curves: out, tangents })
}

/// Same-direction fix for neighbours `a` then `b` (`Command8`/`Command14`,
/// balance:1519-1609, 1163-1244): keeps the crown between them. It needs
/// `a.clash_out` (the VB's "prob" in col 21) and curves turning the same way
/// (balance:1528, 1173), and returns `Ok(false)` without them. Both runouts go to zero, each runoff shrinks to the part from Se down
/// to the crown, `Roff·(Se − crown)/Se`, and if the shortened transitions
/// still overlap the distance between the two full-Se points is split in
/// proportion to the old runoffs and the percentages are recomputed so the
/// part inside each curve stays as it was. Codes `CI` go on the ends changed.
///
/// Differences from the VB: crown is `s.crown`, not 2.5 (balance:1546, 1573);
/// the second runoff is scaled once unless `s.scale_second_twice`; a Se at or
/// below the crown gives a runoff of 0, not a negative length; a curve with
/// Se <= 0 leaves its end alone and the overlap test treats it as ending
/// where the curve does (the VB reads stale variables there); two curves
/// whose full-Se points meet or cross are refused (the VB divides by it).
pub fn fix_same_direction(a: &mut CurveBalance, b: &mut CurveBalance, s: &BalanceSettings) -> Result<bool, BalanceError> {
    check_settings(s)?;
    if !a.clash_out || a.dir != b.dir {
        return Ok(false);
    }
    // The VB zeroes the runouts first (balance:1534, 1562) and keeps them unused.
    a.rout_out = 0.0;
    b.rout_in = 0.0;
    // Curve 1 (balance:1536-1554). With Se <= 0 the VB jumps to label 33.
    let (mut e1, mut e11, mut r1old, mut p1old) = (a.pt, a.pt, 0.0, 0.0);
    if a.se > 0.0 {
        r1old = a.roff_out;
        p1old = a.pct_out;
        let roff = r1old * (a.se - s.crown).max(0.0) / a.se; // :1546-1547
        e1 = a.pt - r1old * (100.0 - p1old) / 100.0; // :1549
        e11 = a.pt + roff * p1old / 100.0; // :1551
        a.roff_out = fmt2(roff); // :1552
        a.code_out = Some(RotationCode::Ci); // :1554
    }
    // Curve 2 (balance:1559-1602). With Se <= 0 the VB jumps to label 34.
    if b.se > 0.0 {
        let r2old = b.roff_in;
        let p2old = b.pct_in;
        let ase = (b.se - s.crown).max(0.0); // :1573
        let mut roff = r2old * ase / b.se; // :1574
        b.roff_in = fmt2(roff); // :1575
        let e2 = b.pc + r2old * (100.0 - p2old) / 100.0; // :1576
        let e22 = b.pc - r2old * p2old / 100.0; // :1577
        let d1 = r1old + r2old; // :1580
        let d2 = e2 - e1; // :1581
        if e22 < e11 {
            // :1585-1597, still overlapping.
            if a.se <= 0.0 || d1 <= 0.0 || d2 <= 0.0 {
                return Err(BalanceError::Invalid("the two curves reach full superelevation too close together to share the distance"));
            }
            let x1 = r1old * d2 / d1;
            let x2 = d2 - x1;
            if x1 <= 0.0 || x2 <= 0.0 {
                return Err(BalanceError::Invalid("the two curves reach full superelevation too close together to share the distance"));
            }
            let pa = (x1 - r1old * (100.0 - p1old) / 100.0) / x1 * 100.0;
            let pb = (x2 - r2old * (100.0 - p2old) / 100.0) / x2 * 100.0;
            b.roff_in = fmt2(x2);
            b.pct_in = fmt2(pb);
            a.roff_out = fmt2(x1);
            a.pct_out = fmt2(pa);
        } else {
            if s.scale_second_twice {
                roff = roff * ase / b.se; // :1599
            }
            b.roff_in = fmt2(roff); // :1600
        }
        b.code_in = Some(RotationCode::Ci); // :1602
    }
    // `Command2` (balance:1609, 1244).
    a.refresh();
    b.refresh();
    Ok(true)
}

/// Direct rotation for opposite-direction neighbours `a` then `b`
/// (`Command13`, balance:1089-1147): the lane turns straight from `+Se₁` to
/// `−Se₂`. It needs `a.clash_out`, curves turning opposite ways (balance:1103) and
/// an overlap `a.finish − b.begin` of at least `s.direct_overlap_min`, else `Ok(false)`. Both runouts go to zero, the
/// distance between the two full-Se points is split in proportion to
/// `Se₁ : Se₂` (`Roff₁ = Se₁·dist/(Se₁+Se₂)`), the percentages are recomputed
/// so the part inside each curve stays, and the ends are coded `RDS`/`RDE`.
///
/// As in the VB, `a.finish` and `b.begin` take the values computed here from
/// the unrounded runoffs; a later [`CurveBalance::set_percentages`] works from
/// the rounded cells and may move them by under 0.01. A curve with Se <= 0 is
/// left alone (`Ok(false)`); full-Se points that meet or cross are refused.
pub fn direct_rotation(a: &mut CurveBalance, b: &mut CurveBalance, s: &BalanceSettings) -> Result<bool, BalanceError> {
    check_settings(s)?;
    if !a.clash_out || a.dir == b.dir || a.finish - b.begin < s.direct_overlap_min || a.se <= 0.0 || b.se <= 0.0 {
        return Ok(false);
    }
    let fs1 = a.pt - (100.0 - a.pct_out) * a.roff_out / 100.0; // :1120
    let fs2 = b.pc + (100.0 - b.pct_in) * b.roff_in / 100.0; // :1121
    let dist = fs2 - fs1; // :1122
    if dist <= 0.0 {
        return Err(BalanceError::Invalid("the two curves reach full superelevation too close together to rotate directly"));
    }
    let roffc1 = a.se * dist / (a.se + b.se); // :1124
    let roffc2 = dist - roffc1; // :1125
    let proffc1 = 100.0 - (a.pt - fs1) / roffc1 * 100.0; // :1126
    let proffc2 = 100.0 - (fs2 - b.pc) / roffc2 * 100.0; // :1127
    b.rout_in = 0.0;
    b.roff_in = fmt2(roffc2);
    b.pct_in = fmt2(proffc2);
    a.rout_out = 0.0;
    a.roff_out = fmt2(roffc1);
    a.pct_out = fmt2(proffc1);
    a.code_out = Some(RotationCode::Rds); // :1140
    b.code_in = Some(RotationCode::Rde); // :1142
    a.refresh();
    b.refresh();
    b.begin = fmt2(b.pc - roffc2 * proffc2 / 100.0); // :1132-1133
    a.finish = fmt2(a.pt + roffc1 * proffc1 / 100.0); // :1138-1139
    Ok(true)
}

/// Overlap left after a fix that still counts as meeting (rounded cells), metres.
const CLASH_TOL: f64 = 0.01;

/// What happened to one clashing pair of neighbours.
#[derive(Debug, Clone, PartialEq)]
pub enum PairOutcome {
    /// The transitions do not overlap; nothing to fix.
    NoClash,
    /// Fixed by [`fix_same_direction`].
    FixedSameDirection,
    /// Fixed by [`direct_rotation`].
    FixedDirectRotation,
    /// They clash but the VB's rules leave the pair alone (overlap under the
    /// direct-rotation minimum, a curve without Se). Results are unchanged.
    Skipped,
    /// They clash and the fix cannot be done (full-Se points meet or cross);
    /// results are unchanged. The text says why.
    Refused(String),
}

/// A pair of neighbouring balanced curves.
#[derive(Debug, Clone, PartialEq)]
pub struct PairResult {
    /// Indices into [`AlignmentBalance::curves`]; `second == first + 1`.
    pub first: usize,
    pub second: usize,
    /// Computed before any fix (it uses the full runoff and runout).
    pub tangent: TangentCheck,
    /// How far the first transition runs past the start of the second, before
    /// any fix (the pair clashes above 0; negative is a gap), metres.
    pub overlap: f64,
    pub outcome: PairOutcome,
}

/// One curve of an alignment after the balance.
#[derive(Debug, Clone, PartialEq)]
pub enum CurveStatus {
    Balanced(CurveBalance),
    /// The curve has spirals: not balanced, left to the engine's own stations.
    /// It forms no pair with its neighbours.
    Spiral,
}

/// The balance of a whole alignment, fixes applied.
#[derive(Debug, Clone, PartialEq)]
pub struct AlignmentBalance {
    /// One per input curve, in order.
    pub curves: Vec<CurveStatus>,
    /// One per pair of neighbouring balanced curves (a spiral curve breaks the chain).
    pub pairs: Vec<PairResult>,
}

/// Balance a run of curves, then fix each clashing neighbour pair: same
/// direction by [`fix_same_direction`], opposite by [`direct_rotation`].
/// Curves with `spiral` set are not balanced and split the run. The clash
/// flags and tangents are those after the fixes / before them respectively.
pub fn balance_and_fix(curves: &[BalanceCurve], s: &BalanceSettings) -> Result<AlignmentBalance, BalanceError> {
    balance_and_fix_with(curves, s, &BalanceChoices::default())
}

/// [`balance_and_fix`] with the user's decisions. In manual mode a curve
/// without a choice is left out like a spiral curve (not balanced, no pairs
/// with its neighbours); a clashing pair without a choice is left as
/// balanced (`Skipped`: the caller knows it was unresolved). A `Leave` pair
/// is also `Skipped`. A chosen fix that does not apply is `Skipped` (the rule
/// said no) or `Refused` (it cannot be done), as an automatic one would be.
pub fn balance_and_fix_with(curves: &[BalanceCurve], s: &BalanceSettings, ch: &BalanceChoices) -> Result<AlignmentBalance, BalanceError> {
    check_settings(s)?;
    let skipped = |i: usize| curves[i].spiral || !ch.curve(i).balanced;
    let mut status: Vec<CurveStatus> = Vec::with_capacity(curves.len());
    let mut pairs: Vec<PairResult> = Vec::new();
    let mut i = 0;
    while i < curves.len() {
        if skipped(i) {
            status.push(CurveStatus::Spiral);
            i += 1;
            continue;
        }
        let mut j = i;
        while j < curves.len() && !skipped(j) {
            j += 1;
        }
        let sels: Vec<CurveSel> = (i..j).map(|k| ch.curve(k)).collect();
        // Order errors name the curve by its place in the whole list.
        let Balance { curves: mut run, tangents } = balance_with(&curves[i..j], s, &sels, ch.reduce_pct).map_err(|e| match e {
            BalanceError::Order(k) => BalanceError::Order(k + i),
            e => e,
        })?;
        let mut outcomes = Vec::with_capacity(run.len().saturating_sub(1));
        let mut overlaps = Vec::with_capacity(run.len().saturating_sub(1));
        for k in 0..run.len().saturating_sub(1) {
            let (left, right) = run.split_at_mut(k + 1);
            let (a, b) = (&mut left[k], &mut right[0]);
            overlaps.push(a.finish - b.begin);
            let o = if !a.clash_out {
                PairOutcome::NoClash
            } else {
                let same = a.dir == b.dir;
                // A refused fix may have moved the curves before it failed: put them back.
                let saved = (*a, *b);
                let sel = ch.pair(i + k);
                let r = match sel {
                    Some(PairSel::Leave) => Ok(false),
                    // A choice for the other kind of pair never reaches here
                    // (`resolve_plan` drops it); treat it as no choice.
                    Some(PairSel::DirectRotation { forced }) if !same => direct_rotation(a, b, &BalanceSettings { direct_overlap_min: if forced { 0.0 } else { s.direct_overlap_min }, ..*s }),
                    Some(PairSel::ShareTangent) if same => fix_same_direction(a, b, s),
                    _ if ch.manual => Ok(false),
                    _ if same => fix_same_direction(a, b, s),
                    _ => direct_rotation(a, b, s),
                };
                match r {
                    Ok(true) if same => PairOutcome::FixedSameDirection,
                    Ok(true) => PairOutcome::FixedDirectRotation,
                    Ok(false) => PairOutcome::Skipped,
                    Err(e) => {
                        (*a, *b) = saved;
                        PairOutcome::Refused(e.to_string())
                    }
                }
            };
            outcomes.push(o);
        }
        // Clashes again, now the transitions have moved. Fixed ends meet only to the
        // rounding of the displayed cells (percents, stations), so 0.01 m is no clash.
        for c in run.iter_mut() {
            c.clash_in = false;
            c.clash_out = false;
        }
        for k in 1..run.len() {
            if run[k].begin < run[k - 1].finish - CLASH_TOL {
                run[k].clash_in = true;
                run[k - 1].clash_out = true;
            }
        }
        for (k, ((tangent, outcome), overlap)) in tangents.into_iter().zip(outcomes).zip(overlaps).enumerate() {
            pairs.push(PairResult { first: i + k, second: i + k + 1, tangent, overlap, outcome });
        }
        status.extend(run.into_iter().map(CurveStatus::Balanced));
        i = j;
    }
    Ok(AlignmentBalance { curves: status, pairs })
}

/// The balance of a stored alignment: its curves in order (the engine's
/// grouping, `superelevation::groups`), each with the design Se of the
/// superelevation settings and a runoff of `Lane·lanes·e/Δ`, then
/// [`balance_and_fix`]. `whole_metre` cuts the runoff to whole metres as the VB
/// does ([`runoff_length`]).
///
/// The crown is `sup.normal_crown` (it replaces `bal.crown`, one crown
/// everywhere). Each curve's rate is [`superelevation::applied_e`], the one
/// `superelevation::calculate` applies: a curve that stays at normal crown has
/// no transition, and one at reverse crown runs off at the normal crown rate.
/// A curve with an entry or exit spiral is
/// [`CurveStatus::Spiral`]. A compound curve of one side counts as one curve;
/// stations are internal. Nothing is saved or drawn.
pub fn balance_alignment(
    a: &crate::alignment::Alignment,
    sup: &crate::superelevation::SuperelevationSettings,
    bal: &BalanceSettings,
    whole_metre: bool,
) -> Result<AlignmentBalance, BalanceError> {
    balance_alignment_with(a, sup, bal, whole_metre, &BalanceChoices::default())
}

/// [`balance_alignment`] with the user's decisions ([`resolve_plan`] makes
/// them from a file).
pub fn balance_alignment_with(
    a: &crate::alignment::Alignment,
    sup: &crate::superelevation::SuperelevationSettings,
    bal: &BalanceSettings,
    whole_metre: bool,
    ch: &BalanceChoices,
) -> Result<AlignmentBalance, BalanceError> {
    use crate::alignment::Side;
    use crate::superelevation as se;
    let s = BalanceSettings { crown: sup.normal_crown, ..*bal };
    let delta = se::max_relative_gradient(sup.design_speed_kmh);
    let mut input = Vec::new();
    for g in se::groups(a) {
        let (e, runoff) = match se::applied_e(sup, g.radius) {
            Some(e) => (e, runoff_length(1.0, sup.lane_width, f64::from(sup.lanes_rotated), e, delta, whole_metre)?),
            None => (0.0, 0.0),
        };
        input.push(BalanceCurve {
            dir: if g.side == Side::Left { CurveDirection::Left } else { CurveDirection::Right },
            pc: g.start,
            pt: g.end,
            se: e,
            runoff,
            spiral: g.spiral_in.is_some() || g.spiral_out.is_some(),
        });
    }
    balance_and_fix_with(&input, &s, ch)
}
/// A plan's decisions turned into curve and pair indices.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedPlan {
    pub choices: BalanceChoices,
    /// Why a choice was not applied; one line each.
    pub warnings: Vec<String>,
    /// Indices into `plan.curves` / `plan.pairs` of the choices that match
    /// nothing (the curve moved, was removed, or the pair is no longer
    /// neighbours of the right kind). They stay in the file; the user
    /// discards them.
    pub orphan_curves: Vec<usize>,
    pub orphan_pairs: Vec<usize>,
}

/// Match a plan's station keys to the alignment's curves (`info`, in the
/// engine's grouping): each choice goes to the curve starting within
/// [`crate::superelevation::OVERRIDE_MATCH`] of its key, one choice per
/// curve. Nothing is dropped silently: whatever cannot be applied is listed
/// in `warnings` and the `orphan_*` indices.
pub fn resolve_plan(a: &crate::alignment::Alignment, info: &[CurveInfo], plan: &crate::superelevation::BalancePlan) -> ResolvedPlan {
    use crate::superelevation::{PairFix, OVERRIDE_MATCH};
    let show = |x: f64| sta(a.internal_to_station(x));
    let at = |x: f64| info.iter().position(|c| (c.start - x).abs() <= OVERRIDE_MATCH);
    let manual = plan.mode == crate::superelevation::BalanceMode::Manual;
    let mut out = ResolvedPlan {
        choices: BalanceChoices { manual, curves: vec![None; info.len()], pairs: vec![None; info.len()], reduce_pct: None },
        warnings: Vec::new(),
        orphan_curves: Vec::new(),
        orphan_pairs: Vec::new(),
    };
    match plan.reduce_pct {
        Some(p) if p > 0.0 && p < 100.0 => out.choices.reduce_pct = Some(p),
        Some(p) if p == 0.0 => {}
        Some(p) => out.warnings.push(format!("runoff reduction of {p}% is not between 0 and 100; ignored")),
        None => {}
    }
    for (n, c) in plan.curves.iter().enumerate() {
        let Some(i) = at(c.curve_start) else {
            out.warnings.push(format!("balance choice for the curve at {} no longer matches a curve; not applied (kept in the file)", show(c.curve_start)));
            out.orphan_curves.push(n);
            continue;
        };
        if out.choices.curves[i].is_some() {
            out.warnings.push(format!("second balance choice for the curve at {}; not applied (kept in the file)", show(info[i].start)));
            out.orphan_curves.push(n);
            continue;
        }
        let ok = |name: &str, v: Option<f64>, w: &mut Vec<String>| match v {
            Some(x) if x.is_finite() && (0.0..=100.0).contains(&x) => Some(x),
            Some(x) => {
                w.push(format!("curve at {}: typed {name} percent {x} is not between 0 and 100; the search is used", show(info[i].start)));
                None
            }
            None => None,
        };
        let pct_in = ok("entry", c.pct_in, &mut out.warnings);
        let pct_out = ok("exit", c.pct_out, &mut out.warnings);
        out.choices.curves[i] = Some(CurveSel { balanced: true, pct_in, pct_out });
    }
    for (n, c) in plan.pairs.iter().enumerate() {
        let (f, g) = (show(c.first_start), show(c.second_start));
        let (Some(i), Some(j)) = (at(c.first_start), at(c.second_start)) else {
            out.warnings.push(format!("balance choice for the curves at {f} and {g}: a curve no longer matches; not applied (kept in the file)"));
            out.orphan_pairs.push(n);
            continue;
        };
        if j != i + 1 {
            out.warnings.push(format!("balance choice for the curves at {f} and {g}: they are not neighbours any more; not applied (kept in the file)"));
            out.orphan_pairs.push(n);
            continue;
        }
        if out.choices.pairs[i].is_some() {
            out.warnings.push(format!("second balance choice for the curves at {f} and {g}; not applied (kept in the file)"));
            out.orphan_pairs.push(n);
            continue;
        }
        let same = info[i].left == info[j].left;
        let sel = match c.fix {
            PairFix::Leave => PairSel::Leave,
            PairFix::DirectRotation if !same => PairSel::DirectRotation { forced: c.forced },
            PairFix::ShareTangent if same => PairSel::ShareTangent,
            PairFix::DirectRotation => {
                out.warnings.push(format!("curves at {f} and {g} turn the same way now; direct rotation not applied (kept in the file)"));
                out.orphan_pairs.push(n);
                continue;
            }
            PairFix::ShareTangent => {
                out.warnings.push(format!("curves at {f} and {g} turn opposite ways now; sharing the tangent not applied (kept in the file)"));
                out.orphan_pairs.push(n);
                continue;
            }
        };
        if manual && (out.choices.curves[i].is_none() || out.choices.curves[j].is_none()) && sel != PairSel::Leave {
            out.warnings.push(format!("balance choice for the curves at {f} and {g}: both curves must be balanced; not applied (kept in the file)"));
            out.orphan_pairs.push(n);
            continue;
        }
        out.choices.pairs[i] = Some(sel);
    }
    out
}

/// What [`plain_fallbacks`] found.
pub struct PlainFallbacks {
    /// The balance result.
    pub balance: AlignmentBalance,
    /// Each curve's info, in order.
    pub info: Vec<CurveInfo>,
    /// Per curve: `None` when balanced, else why its row stays plain.
    pub fallback: Vec<Option<String>>,
    /// The notes [`calculate_balanced`] reports.
    pub notes: Vec<String>,
    /// The file's decisions as applied; its orphans are what the user can discard.
    pub plan: ResolvedPlan,
    /// Pairs (`balance.pairs` indices) that clash and nothing has fixed: in
    /// manual mode, with no choice or a chosen fix that did not apply. Their
    /// curves keep their balanced rows, which overlap.
    pub unresolved: Vec<usize>,
}

/// Which curves the project's balanced rows leave plain, and why
/// ([`calculate_balanced`]'s rule, for a read-only view). `Err` when the
/// balance itself fails (then every row is plain).
pub fn plain_fallbacks(
    a: &crate::alignment::Alignment,
    sup: &crate::superelevation::SuperelevationSettings,
) -> Result<PlainFallbacks, String> {
    plain_fallbacks_file(a, &crate::superelevation::SuperFile { settings: sup.clone(), balance: true, ..Default::default() })
}

/// [`plain_fallbacks`] for a file: its balance settings, whole-metre flag,
/// runoff reduction and choices. The one route every consumer takes (the
/// corridor, the drawing, the window), so they cannot disagree.
///
/// Auto mode keeps the rule above: a clash the rules leave alone or refuse
/// makes both curves plain. Manual mode reproduces the user's choices: a curve
/// without a choice is plain, a `Leave` pair is plain, and a clash nothing
/// fixed (no choice, or a chosen fix that did not apply) keeps both balanced
/// rows with a warning, so "Balance this curve" is never undone by a clash
/// the user has not yet resolved.
pub fn plain_fallbacks_file(a: &crate::alignment::Alignment, f: &crate::superelevation::SuperFile) -> Result<PlainFallbacks, String> {
    use crate::superelevation::BalanceMode;
    let info = alignment_curve_info(a);
    let st = |x: f64| a.internal_to_station(x);
    let plan = resolve_plan(a, &info, &f.plan);
    let manual = f.plan.mode == BalanceMode::Manual;
    let bal = balance_alignment_with(a, &f.settings, &f.plan.settings.unwrap_or_default(), f.plan.whole_metre, &plan.choices).map_err(|e| e.to_string())?;
    // Curves that fall back to the plain row, and why.
    let mut fallback: Vec<Option<String>> = vec![None; bal.curves.len()];
    let mut notes: Vec<String> = plan.warnings.clone();
    let spiral: Vec<bool> = crate::superelevation::groups(a).iter().map(|g| g.spiral_in.is_some() || g.spiral_out.is_some()).collect();
    let mut unchosen = 0;
    for (i, c) in bal.curves.iter().enumerate() {
        if matches!(c, CurveStatus::Spiral) {
            if spiral.get(i).copied().unwrap_or(false) {
                fallback[i] = Some("it has a spiral".to_string());
                notes.push(format!("curve at {}: has a spiral, which the balance does not shape; plain row kept", sta(st(info[i].start))));
            } else {
                fallback[i] = Some("it is not balanced in this file".to_string());
                unchosen += 1;
            }
        }
    }
    if unchosen > 0 {
        notes.push(format!("{} {} not balanced in this file (manual balance); plain rows kept", crate::format::plural(unchosen, "curve"), crate::format::one_or(unchosen, "is", "are")));
    }
    let mut unresolved = Vec::new();
    for (n, p) in bal.pairs.iter().enumerate() {
        let sel = plan.choices.pair(p.first);
        if sel.is_some() && matches!(p.outcome, PairOutcome::NoClash) {
            notes.push(format!(
                "curves at {} and {} no longer clash; the saved choice is kept, not applied",
                sta(st(info[p.first].start)),
                sta(st(info[p.second].start))
            ));
        }
        if let (Some(PairSel::DirectRotation { forced: true }), PairOutcome::FixedDirectRotation) = (sel, &p.outcome) {
            let min = f.plan.settings.unwrap_or_default().direct_overlap_min;
            if p.overlap < min {
                notes.push(format!(
                    "curves at {} and {}: direct rotation forced at {:.2} m overlap (the VB rotates at {min} m or more)",
                    sta(st(info[p.first].start)),
                    sta(st(info[p.second].start)),
                    p.overlap
                ));
            }
        }
        let why = match &p.outcome {
            PairOutcome::Refused(r) => r.clone(),
            PairOutcome::Skipped => match sel {
                Some(PairSel::Leave) => "left plain by choice".to_string(),
                Some(_) => "the chosen fix did not apply (the balance rules leave the pair alone)".to_string(),
                None => "the balance rules leave the pair alone".to_string(),
            },
            _ => continue,
        };
        let (s1, s2) = (st(info[p.first].start), st(info[p.second].start));
        if manual && sel != Some(PairSel::Leave) {
            // The user's balanced rows stay; the clash is listed.
            unresolved.push(n);
            notes.push(format!("curves at {} and {}: transitions overlap and the pair is not resolved ({why}); balanced rows kept", sta(s1), sta(s2)));
            continue;
        }
        for k in [p.first, p.second] {
            fallback[k] = Some(why.clone());
        }
        notes.push(format!("curves at {} and {}: not balanced ({why}); plain rows kept", sta(s1), sta(s2)));
    }
    // A fixed pair shaped each curve for the other: if one of them went plain,
    // the other cannot keep its fix. Spread the fallback along fixed pairs.
    loop {
        let mut changed = false;
        for p in &bal.pairs {
            if !matches!(p.outcome, PairOutcome::FixedSameDirection | PairOutcome::FixedDirectRotation) {
                continue;
            }
            let (f, g) = (p.first, p.second);
            let from = match (fallback[f].is_some(), fallback[g].is_some()) {
                (true, false) => Some((f, g)),
                (false, true) => Some((g, f)),
                _ => None,
            };
            if let Some((src, dst)) = from {
                fallback[dst] = Some("its fixed neighbour stays plain".to_string());
                changed = true;
                notes.push(format!(
                    "curve at {}: its fixed neighbour at {} stays plain, so this one does too; plain row kept",
                    sta(st(info[dst].start)),
                    sta(st(info[src].start))
                ));
            }
        }
        if !changed {
            break;
        }
    }
    Ok(PlainFallbacks { balance: bal, info, fallback, notes, plan, unresolved })
}

/// The rows a file with `balance` on uses: [`balance_alignment`] with the
/// default [`BalanceSettings`], as [`curve_supers`] rows, in place of
/// [`superelevation::calculate`]'s. Per curve, the plain `calculate` row is
/// kept (and a warning says which and why) for a curve with spirals (the
/// balance does not shape them) and for both curves of a clashing pair the
/// balance refused or left alone. If the balance itself fails, every row is
/// the plain one. Balanced rows are clamped to the alignment like plain ones.
/// Overrides are applied by the caller.
pub fn calculate_balanced(
    a: &crate::alignment::Alignment,
    sup: &crate::superelevation::SuperelevationSettings,
) -> (Vec<crate::superelevation::CurveSuper>, Vec<String>) {
    calculate_balanced_file(a, &crate::superelevation::SuperFile { settings: sup.clone(), balance: true, ..Default::default() })
}

/// [`calculate_balanced`] for a file: the balance settings, whole-metre flag,
/// reduction and choices it holds ([`plain_fallbacks_file`]). Overrides are
/// still applied by the caller.
pub fn calculate_balanced_file(
    a: &crate::alignment::Alignment,
    f: &crate::superelevation::SuperFile,
) -> (Vec<crate::superelevation::CurveSuper>, Vec<String>) {
    use crate::superelevation as se;
    let (plain, plain_warnings) = se::calculate(a, &f.settings);
    let st = |x: f64| a.internal_to_station(x);
    let PlainFallbacks { balance: bal, info, fallback, notes, .. } = match plain_fallbacks_file(a, f) {
        Ok(x) => x,
        Err(e) => {
            let mut w = plain_warnings;
            w.push(format!("balance not applied ({e}); plain rows kept"));
            return (plain, w);
        }
    };
    let (lo, hi) = (a.internal_start(), a.internal_start() + a.length);
    let tag = |i: usize| sta(st(info[i].start));
    // Plain warnings about a pair or a curve that is still plain stay; the
    // others describe rows that are replaced. Balanced rows get theirs below.
    let plain_pair = |w: &str| {
        (1..info.len()).any(|k| fallback[k - 1].is_some() && fallback[k].is_some() && w.contains(&format!("curves at {} and {}:", tag(k - 1), tag(k))))
    };
    let plain_curve = |w: &str| (0..info.len()).any(|k| fallback[k].is_some() && w.starts_with(&format!("curve at {}:", tag(k))));
    let mut warnings: Vec<String> = plain_warnings
        .into_iter()
        .filter(|w| {
            if w.contains("transitions overlap") {
                plain_pair(w)
            } else if w.contains("run off the alignment") {
                plain_curve(w)
            } else {
                true
            }
        })
        .collect();
    warnings.extend(notes);
    // Index in `info` of each row, to check neighbours on the final rows.
    let mut rows = Vec::new();
    let mut idx: Vec<usize> = Vec::new();
    for (i, (status, inf)) in bal.curves.iter().zip(&info).enumerate() {
        if fallback[i].is_some() {
            let before = rows.len();
            rows.extend(plain.iter().find(|c| (c.start - inf.start).abs() < 1e-6).cloned());
            if rows.len() > before {
                idx.push(i);
            }
            continue;
        }
        let one = AlignmentBalance { curves: vec![status.clone()], pairs: Vec::new() };
        for mut c in curve_supers(&one, std::slice::from_ref(inf)) {
            if c.begin_normal_crown < lo - 1e-9 || c.end_normal_crown > hi + 1e-9 {
                warnings.push(format!("curve at {}: superelevation transitions run off the alignment", sta(st(c.start))));
                for x in c.stations_mut() {
                    *x = x.clamp(lo, hi);
                }
            }
            // As the plain rows do: a curve too short for its runoffs meets in
            // the middle (the sums of two runoffs can exceed it, and then the
            // stations would run backwards).
            if c.begin_full_super > c.end_full_super {
                warnings.push(format!("curve at {}: too short to reach full superelevation", sta(st(c.start))));
                let mid = (c.begin_full_super + c.end_full_super) / 2.0;
                let [a0, a1, a2, a3, b0, b1, b2, b3] = c.stations_mut();
                for x in [a0, a1, a2, a3] {
                    *x = x.min(mid);
                }
                for x in [b0, b1, b2, b3] {
                    *x = x.max(mid);
                }
            }
            rows.push(c);
            idx.push(i);
        }
    }
    // Overlaps between neighbouring final rows where a balanced one is involved.
    for k in 1..rows.len() {
        if (fallback[idx[k - 1]].is_none() || fallback[idx[k]].is_none()) && rows[k - 1].end_normal_crown > rows[k].begin_normal_crown + 1e-9 {
            warnings.push(format!("curves at {} and {}: superelevation transitions overlap", sta(st(rows[k - 1].start)), sta(st(rows[k].start))));
        }
    }
    let mut seen = std::collections::HashSet::new();
    warnings.retain(|w| seen.insert(w.clone()));
    (rows, warnings)
}

/// A curve as [`balance_alignment`] lists it, for a read-only table: where it
/// starts and ends (internal stations), its radius and its side.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CurveInfo {
    pub start: f64,
    pub end: f64,
    pub radius: f64,
    pub left: bool,
}

/// One [`CurveInfo`] per curve of [`balance_alignment`], in the same order
/// (the engine's own grouping).
pub fn alignment_curve_info(a: &crate::alignment::Alignment) -> Vec<CurveInfo> {
    crate::superelevation::groups(a)
        .iter()
        .map(|g| CurveInfo {
            start: g.start,
            end: g.end,
            radius: g.radius,
            left: g.side == crate::alignment::Side::Left,
        })
        .collect()
}

/// The balanced curves as [`superelevation::CurveSuper`] rows, for
/// [`superelevation::cross_slopes`]: the eight critical stations of
/// [`CurveBalance::stations`] and the end shapes, with the applied Se. `info`
/// is the alignment's [`CurveInfo`] list (one per `balance.curves` entry, in
/// the engine's grouping) for the radius.
///
/// A curve at normal crown (Se 0) is left out, as
/// [`superelevation::calculate`] leaves it out, and so is a spiral curve,
/// which the balance does not shape. `RDE`/`RDS` set
/// [`superelevation::CurveSuper::direct_entry`]/`direct_exit`: one ramp from
/// or to 0 (the direct rotation). `CI` keeps the plain shape (the crown is
/// held, as its runout is 0).
pub fn curve_supers(bal: &AlignmentBalance, info: &[CurveInfo]) -> Vec<crate::superelevation::CurveSuper> {
    use crate::alignment::Side;
    use crate::superelevation::CurveSuper;
    bal.curves
        .iter()
        .zip(info)
        .filter_map(|(status, info)| {
            let CurveStatus::Balanced(b) = status else { return None };
            if b.se <= 0.0 {
                return None;
            }
            let [
                begin_normal_crown,
                level_crown,
                reverse_crown,
                begin_full_super,
                end_full_super,
                reverse_crown_out,
                level_crown_out,
                end_normal_crown,
            ] = b.stations();
            Some(CurveSuper {
                start: b.pc,
                end: b.pt,
                side: if b.dir == CurveDirection::Left { Side::Left } else { Side::Right },
                radius: info.radius,
                e_design: b.se,
                begin_normal_crown,
                level_crown,
                reverse_crown,
                begin_full_super,
                end_full_super,
                reverse_crown_out,
                level_crown_out,
                end_normal_crown,
                direct_entry: b.code_in == Some(RotationCode::Rde),
                direct_exit: b.code_out == Some(RotationCode::Rds),
                overridden: [false; 9],
            })
        })
        .collect()
}

use crate::superelevation::sta;

#[cfg(test)]
mod tests {
    use super::*;

    // Golden values: tools/balance_vb.py.
    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} vs {b}");
    }

    fn c(pc: f64, pt: f64, se: f64, runoff: f64) -> BalanceCurve {
        BalanceCurve { dir: CurveDirection::Left, pc, pt, se, runoff, spiral: false }
    }

    fn one(pc: f64, pt: f64) -> CurveBalance {
        balance(&[c(pc, pt, 6.0, 90.0)], &BalanceSettings::default()).unwrap().curves[0]
    }

    #[test]
    fn runout_rule_and_rounding() {
        // Rout = Roff·crown/Se = 90·2/6 = 30 (balance:742).
        let b = one(1000.0, 1200.0);
        close(b.rout_in, 30.0);
        close(b.rout_out, 30.0);
        // Format "#00.00": 75·2/4 = 37.5 stays; 100·2/3 = 66.666.. -> 66.67.
        let r = balance(&[c(0.0, 500.0, 3.0, 100.0)], &BalanceSettings::default()).unwrap();
        close(r.curves[0].rout_in, 66.67);
    }

    #[test]
    fn first_percent_already_enough() {
        // lc 200: at 66.66 the share is 69.994 > 33.33, so the search stops at once.
        let b = one(1000.0, 1200.0);
        close(b.pct_in, 66.66);
        close(b.inside, 60.012);
        close(b.full_length, 139.988);
        close(b.full_share, 69.994);
        assert!(b.share_reached);
        close(b.begin, 910.006);
        close(b.finish, 1289.994);
    }

    #[test]
    fn search_climbs_to_the_33_rule() {
        // lc 80: 66.66, 67.66, ... share first above 33.33 at 70.66.
        let b = one(1000.0, 1080.0);
        close(b.pct_in, 70.66);
        close(b.pct_out, 70.66);
        close(b.inside, 52.812);
        close(b.full_share, 33.985);
        assert!(b.share_reached);
        close(b.begin, 906.406);
        close(b.finish, 1173.594);
    }

    #[test]
    fn search_runs_out_and_keeps_last() {
        // lc 20: never above 33.33; last value tried is 89.66 (66.66 + 23), not 90.
        let b = one(1000.0, 1020.0);
        close(b.pct_in, 89.66);
        close(b.full_share, 6.94);
        assert!(!b.share_reached);
        close(b.begin, 889.306);
    }

    #[test]
    fn zero_se_has_no_transition() {
        let b = balance(&[c(1000.0, 1200.0, 0.0, 0.0)], &BalanceSettings::default()).unwrap().curves[0];
        assert_eq!(b.stations(), [1000.0, 1000.0, 1000.0, 1000.0, 1200.0, 1200.0, 1200.0, 1200.0]);
        close(b.full_share, 100.0);
    }

    #[test]
    fn tangent_rule() {
        let r = balance(&[c(1000.0, 1200.0, 6.0, 90.0), c(1300.0, 1500.0, 5.0, 75.0), c(1560.0, 1800.0, 4.0, 60.0)], &BalanceSettings::default()).unwrap();
        // gap 100 vs 0.6·90 + 0.6·75 + 30 + 30 = 159.
        close(r.tangents[0].gap, 100.0);
        close(r.tangents[0].minimum, 159.0);
        assert!(!r.tangents[0].ok);
        close(r.tangents[1].minimum, 141.0);
        // A long tangent passes.
        let r = balance(&[c(1000.0, 1200.0, 6.0, 90.0), c(1400.0, 1600.0, 5.0, 75.0)], &BalanceSettings::default()).unwrap();
        assert!(r.tangents[0].ok);
    }

    #[test]
    fn clash_all_pairs_including_first() {
        let r = balance(&[c(1000.0, 1200.0, 6.0, 90.0), c(1300.0, 1500.0, 5.0, 75.0), c(1560.0, 1800.0, 4.0, 60.0)], &BalanceSettings::default()).unwrap();
        let cl: Vec<(bool, bool)> = r.curves.iter().map(|b| (b.clash_in, b.clash_out)).collect();
        // Curve 1 exit 1289.994 > curve 2 start 1220.005: the 1-2 clash the VB never flags on curve 1.
        assert_eq!(cl, vec![(false, true), (true, true), (true, false)]);
    }

    #[test]
    fn no_clash_when_apart() {
        let r = balance(&[c(1000.0, 1200.0, 6.0, 90.0), c(1500.0, 1700.0, 6.0, 90.0)], &BalanceSettings::default()).unwrap();
        assert!(r.curves.iter().all(|b| !b.clash_in && !b.clash_out));
    }

    #[test]
    fn eight_stations() {
        let b = one(1000.0, 1200.0);
        let s = b.stations();
        // balance:1335-1340: it, it+rout, it+2rout, it+rout+roff, ft-rout-roff, ft-2rout, ft-rout, ft.
        let want = [910.006, 940.006, 970.006, 1030.006, 1169.994, 1229.994, 1259.994, 1289.994];
        for (a, w) in s.iter().zip(want) {
            close(*a, w);
        }
    }

    #[test]
    fn set_percentages_recomputes() {
        // Command2 + Command5 with hand percentages 80 / 70, lc 200.
        let mut b = one(1000.0, 1200.0);
        b.set_percentages(80.0, 70.0);
        // inside = 90 + 90 - 0.8·90 - 0.7·90 = 45; start 1000 - 72 - 30; end 1200 + 63 + 30.
        close(b.inside, 45.0);
        close(b.full_share, 77.5);
        close(b.begin, 898.0);
        close(b.finish, 1293.0);
    }

    #[test]
    fn runoff_whole_metre_setting() {
        // 0.9·3.6·1·6/0.5 = 38.88 (ana1:991); Int cuts to 38 (ana1:993).
        close(runoff_length(0.9, 3.6, 1.0, 6.0, 0.5, true).unwrap(), 38.0);
        close(runoff_length(0.9, 3.6, 1.0, 6.0, 0.5, false).unwrap(), 38.88);
        assert!(runoff_length(0.9, 3.6, 1.0, 6.0, 0.0, true).is_err());
    }

    #[test]
    fn refusals() {
        let s = BalanceSettings::default();
        let mut sp = c(1000.0, 1200.0, 6.0, 90.0);
        sp.spiral = true;
        assert_eq!(balance(&[sp], &s), Err(BalanceError::Spiral(0)));
        assert_eq!(balance(&[c(1000.0, 1000.0, 6.0, 90.0)], &s), Err(BalanceError::Order(0)));
        assert_eq!(balance(&[c(1000.0, 1200.0, 6.0, 90.0), c(1100.0, 1300.0, 6.0, 90.0)], &s), Err(BalanceError::Order(1)));
        assert!(matches!(balance(&[c(f64::NAN, 1200.0, 6.0, 90.0)], &s), Err(BalanceError::NotFinite(_))));
        assert!(matches!(balance(&[c(1000.0, 1200.0, f64::INFINITY, 90.0)], &s), Err(BalanceError::NotFinite(_))));
        assert!(balance(&[c(1000.0, 1200.0, 6.0, -1.0)], &s).is_err());
        let bad = BalanceSettings { crown: 0.0, ..s };
        assert!(balance(&[c(1000.0, 1200.0, 6.0, 90.0)], &bad).is_err());
        let bad = BalanceSettings { pct_min: 95.0, ..s };
        assert!(balance(&[c(1000.0, 1200.0, 6.0, 90.0)], &bad).is_err());
        let bad = BalanceSettings { pct_step: 0.0, ..s };
        assert!(balance(&[c(1000.0, 1200.0, 6.0, 90.0)], &bad).is_err());
        assert!(balance(&[], &s).unwrap().curves.is_empty());
    }

    #[test]
    fn maps_onto_curve_super_stations() {
        // The eight stations fit CurveSuper's non-decreasing order for a normal curve.
        let s = one(1000.0, 1200.0).stations();
        assert!(s.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn se_below_crown_gives_reverse_crown_after_begin_full() {
        // Se 1 < crown 2: Rout = 90·2/1 = 180 > Roff, so the station order breaks (VB does the same).
        let r = balance(&[c(1000.0, 1200.0, 1.0, 90.0)], &BalanceSettings::default()).unwrap();
        let s = r.curves[0].stations();
        close(r.curves[0].rout_in, 180.0);
        assert!(s[2] > s[3], "reverse crown {} should lie after begin full {}", s[2], s[3]);
    }

    #[test]
    fn very_short_curve_begins_full_after_ending_full() {
        let r = balance(&[c(1000.0, 1010.0, 6.0, 90.0)], &BalanceSettings::default()).unwrap();
        let b = r.curves[0];
        assert!(!b.share_reached);
        let s = b.stations();
        assert!(s[3] > s[4], "begin full {} should lie after end full {}", s[3], s[4]);
    }

    // Pair fixes. Golden values: tools/balance_vb.py (same_dir, direct).
    fn pair_of(c1: BalanceCurve, c2: BalanceCurve) -> (CurveBalance, CurveBalance) {
        let b = balance(&[c1, c2], &BalanceSettings::default()).unwrap();
        (b.curves[0], b.curves[1])
    }

    fn overlapping() -> (CurveBalance, CurveBalance) {
        pair_of(c(1000.0, 1200.0, 6.0, 90.0), c(1230.0, 1450.0, 5.0, 75.0))
    }

    /// The same pair with the second curve turning the other way.
    fn opposed() -> (CurveBalance, CurveBalance) {
        let (a, mut b) = overlapping();
        b.dir = CurveDirection::Right;
        (a, b)
    }

    fn apart() -> (CurveBalance, CurveBalance) {
        pair_of(c(1000.0, 1200.0, 6.0, 90.0), c(1290.0, 1500.0, 5.0, 75.0))
    }

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-5, "{a} vs {b}");
    }

    #[test]
    fn same_direction_still_overlapping_splits_the_distance() {
        let (mut a, mut b) = overlapping();
        assert!(a.clash_out);
        assert!(fix_same_direction(&mut a, &mut b, &BalanceSettings::default()).unwrap());
        // Oracle "same overlap": the full-to-full distance is split by the old runoffs.
        assert_eq!((a.rout_out, b.rout_in), (0.0, 0.0));
        close(a.roff_out, 46.37);
        close(a.pct_out, 35.29);
        close(b.roff_in, 38.64);
        close(b.pct_in, 35.29);
        near(a.finish, 1216.363973);
        near(b.begin, 1216.363944);
        assert_eq!((a.code_out, b.code_in), (Some(RotationCode::Ci), Some(RotationCode::Ci)));
        // The twice flag changes nothing on this branch.
        let (mut a2, mut b2) = overlapping();
        let twice = BalanceSettings { scale_second_twice: true, ..BalanceSettings::default() };
        fix_same_direction(&mut a2, &mut b2, &twice).unwrap();
        assert_eq!((a2, b2), (a, b));
    }

    #[test]
    fn same_direction_apart_scales_second_runoff_once_or_twice() {
        let (mut a, mut b) = apart();
        assert!(fix_same_direction(&mut a, &mut b, &BalanceSettings::default()).unwrap());
        // Oracle "same apart once": 90·(6−2)/6 = 60, 75·(5−2)/5 = 45.
        close(a.roff_out, 60.0);
        close(a.pct_out, 66.66);
        close(b.roff_in, 45.0);
        close(b.pct_in, 66.66);
        near(a.finish, 1239.996);
        near(b.begin, 1260.003);
        assert!(a.finish < b.begin);
        // Oracle "same apart twice": the VB's 45·(5−2)/5 = 27.
        let (mut a, mut b) = apart();
        let twice = BalanceSettings { scale_second_twice: true, ..BalanceSettings::default() };
        fix_same_direction(&mut a, &mut b, &twice).unwrap();
        close(a.roff_out, 60.0);
        close(b.roff_in, 27.0);
        near(b.begin, 1272.0018);
    }

    #[test]
    fn same_direction_uses_the_crown_setting() {
        let (mut a, mut b) = apart();
        let s = BalanceSettings { crown: 2.5, ..BalanceSettings::default() };
        fix_same_direction(&mut a, &mut b, &s).unwrap();
        close(a.roff_out, 90.0 * 3.5 / 6.0); // 52.5
        close(b.roff_in, 75.0 * 2.5 / 5.0); // 37.5
    }

    #[test]
    fn same_direction_needs_a_clash() {
        let (mut a, mut b) = apart();
        a.clash_out = false;
        let before = (a, b);
        assert!(!fix_same_direction(&mut a, &mut b, &BalanceSettings::default()).unwrap());
        assert_eq!((a, b), before);
    }

    #[test]
    fn same_direction_with_se_at_or_below_zero() {
        // Second curve flat: only its runout goes to zero, no code (balance:1566).
        let (mut a, mut b) = apart();
        b.se = 0.0;
        fix_same_direction(&mut a, &mut b, &BalanceSettings::default()).unwrap();
        assert_eq!(b.rout_in, 0.0);
        assert_eq!(b.code_in, None);
        close(b.roff_in, 75.0);
        close(a.roff_out, 60.0);
        assert_eq!(a.code_out, Some(RotationCode::Ci));
        // First curve flat: its end is left alone (balance:1539), curve 2 is scaled.
        let (mut a, mut b) = apart();
        a.se = 0.0;
        fix_same_direction(&mut a, &mut b, &BalanceSettings::default()).unwrap();
        assert_eq!(a.code_out, None);
        close(a.roff_out, 90.0);
        assert_eq!(a.rout_out, 0.0);
        close(b.roff_in, 45.0);
        assert_eq!(b.code_in, Some(RotationCode::Ci));
    }

    #[test]
    fn same_direction_se_below_crown_gives_zero_runoff() {
        let (mut a, mut b) = apart();
        a.se = 1.5;
        b.se = 2.0;
        fix_same_direction(&mut a, &mut b, &BalanceSettings::default()).unwrap();
        assert_eq!((a.roff_out, b.roff_in), (0.0, 0.0));
    }

    #[test]
    fn same_direction_refuses_full_se_points_that_cross() {
        let (mut a, mut b) = pair_of(c(1000.0, 1100.0, 6.0, 90.0), c(1100.0, 1200.0, 5.0, 75.0));
        assert!(a.clash_out);
        b.pc = 1000.0; // full-Se point of curve 2 now before curve 1's
        assert!(fix_same_direction(&mut a, &mut b, &BalanceSettings::default()).is_err());
    }

    #[test]
    fn direct_rotation_meets_in_the_middle() {
        let (mut a, mut b) = opposed();
        assert!(direct_rotation(&mut a, &mut b, &BalanceSettings::default()).unwrap());
        // Oracle "direct".
        assert_eq!((a.rout_out, b.rout_in), (0.0, 0.0));
        close(a.roff_out, 46.37);
        close(a.pct_out, 35.29);
        close(b.roff_in, 38.64);
        close(b.pct_in, 35.29);
        close(a.finish, 1216.36);
        close(b.begin, 1216.36);
        assert_eq!((a.code_out, b.code_in), (Some(RotationCode::Rds), Some(RotationCode::Rde)));
        // The ramps are in the ratio of the Se values: 46.37/38.64 ≈ 6/5.
        assert!((a.roff_out / b.roff_in - 6.0 / 5.0).abs() < 0.01);
    }

    #[test]
    fn direct_rotation_overlap_edge() {
        let (a, b) = opposed();
        let overlap = a.finish - b.begin;
        // Exactly the limit applies; a hair above does not (balance:1102).
        let at = BalanceSettings { direct_overlap_min: overlap, ..BalanceSettings::default() };
        let (mut a1, mut b1) = (a, b);
        assert!(direct_rotation(&mut a1, &mut b1, &at).unwrap());
        let above = BalanceSettings { direct_overlap_min: overlap + 1e-9, ..BalanceSettings::default() };
        let (mut a2, mut b2) = (a, b);
        assert!(!direct_rotation(&mut a2, &mut b2, &above).unwrap());
        assert_eq!((a2, b2), (a, b));
        // 15 m: a pair that overlaps by under 15 m is left alone.
        let (mut a3, mut b3) = (a, b);
        b3.begin = a3.finish - 14.99;
        assert!(!direct_rotation(&mut a3, &mut b3, &BalanceSettings::default()).unwrap());
        b3.begin = a3.finish - 15.0;
        assert!(direct_rotation(&mut a3, &mut b3, &BalanceSettings::default()).unwrap());
    }

    #[test]
    fn direct_rotation_skips_flat_and_unclashed() {
        let (mut a, mut b) = opposed();
        b.se = 0.0;
        assert!(!direct_rotation(&mut a, &mut b, &BalanceSettings::default()).unwrap());
        let (mut a, mut b) = opposed();
        a.se = -1.0;
        assert!(!direct_rotation(&mut a, &mut b, &BalanceSettings::default()).unwrap());
        let (mut a, mut b) = apart();
        a.clash_out = false;
        assert!(!direct_rotation(&mut a, &mut b, &BalanceSettings::default()).unwrap());
    }

    #[test]
    fn direct_rotation_refuses_crossed_full_se_points() {
        let (mut a, mut b) = opposed();
        b.pc = 900.0;
        assert!(direct_rotation(&mut a, &mut b, &BalanceSettings::default()).is_err());
    }

    #[test]
    fn fixes_skip_the_wrong_direction() {
        let s = BalanceSettings::default();
        // Same-direction fix on an opposite pair (balance:1528, 1173).
        let (mut a, mut b) = opposed();
        let before = (a, b);
        assert!(!fix_same_direction(&mut a, &mut b, &s).unwrap());
        assert_eq!((a, b), before);
        // Direct rotation on a same-direction pair (balance:1103).
        let (mut a, mut b) = overlapping();
        let before = (a, b);
        assert!(!direct_rotation(&mut a, &mut b, &s).unwrap());
        assert_eq!((a, b), before);
        // Right-right counts as the same direction too.
        let (mut a, mut b) = overlapping();
        a.dir = CurveDirection::Right;
        b.dir = CurveDirection::Right;
        assert!(fix_same_direction(&mut a, &mut b, &s).unwrap());
    }

    // Se ratio 6:4 differs from the runoff ratio 90:100, so the two splits differ.
    fn diff_pair(second: CurveDirection) -> (CurveBalance, CurveBalance) {
        let (a, mut b) = pair_of(c(1000.0, 1200.0, 6.0, 90.0), c(1230.0, 1450.0, 4.0, 100.0));
        b.dir = second;
        (a, b)
    }

    #[test]
    fn splits_by_runoff_for_same_direction_and_by_se_for_direct() {
        let s = BalanceSettings::default();
        // Oracle "same diff": split in proportion to the old runoffs 90:100.
        let (mut a, mut b) = diff_pair(CurveDirection::Left);
        assert!(fix_same_direction(&mut a, &mut b, &s).unwrap());
        close(a.roff_out, 44.22);
        close(a.pct_out, 32.14);
        close(b.roff_in, 49.13);
        close(b.pct_in, 32.14);
        near(a.finish, 1214.212308);
        near(b.begin, 1214.209618);
        // Oracle "direct diff": split in proportion to Se 6:4.
        let (mut a, mut b) = diff_pair(CurveDirection::Right);
        assert!(direct_rotation(&mut a, &mut b, &s).unwrap());
        close(a.roff_out, 56.01);
        close(a.pct_out, 46.43);
        close(b.roff_in, 37.34);
        close(b.pct_in, 10.71);
        close(a.finish, 1226.0);
        close(b.begin, 1226.0);
    }

    #[test]
    fn unequal_percentages_on_a_zero_tangent_give_a_negative_percent() {
        // The VB's own result, pinned (plan, step 3 part 1): the first curve ends
        // at 66.66 % and the second starts at 89.66 %, with no tangent between
        // them. The shared distance is shorter than the part of the first runoff
        // that must stay inside its curve, so its percent goes negative.
        // Oracle "same touch" and "direct touch".
        let s = BalanceSettings::default();
        let (mut a, mut b) = pair_of(c(1000.0, 1100.0, 6.0, 90.0), c(1100.0, 1120.0, 6.0, 90.0));
        close(a.pct_out, 66.66);
        close(b.pct_in, 89.66);
        let (a0, b0) = (a, b);
        assert!(fix_same_direction(&mut a, &mut b, &s).unwrap());
        close(a.roff_out, 19.66);
        close(a.pct_out, -52.66);
        close(b.roff_in, 19.66);
        close(b.pct_in, 52.66);
        near(a.finish, 1089.647044);
        near(b.begin, 1089.647044);
        let (mut a, mut b) = (a0, b0);
        b.dir = CurveDirection::Right;
        assert!(direct_rotation(&mut a, &mut b, &s).unwrap());
        close(a.pct_out, -52.66);
        close(b.pct_in, 52.66);
        close(a.finish, 1089.65);
    }

    #[test]
    fn pair_settings_are_checked() {
        let (mut a, mut b) = opposed();
        let bad = BalanceSettings { direct_overlap_min: -1.0, ..BalanceSettings::default() };
        assert!(direct_rotation(&mut a, &mut b, &bad).is_err());
        assert!(fix_same_direction(&mut a, &mut b, &bad).is_err());
    }

    // ---- balance_and_fix / balance_alignment (VB6 step 5 part 0) ----

    fn cd(pc: f64, pt: f64, se: f64, runoff: f64, dir: CurveDirection) -> BalanceCurve {
        BalanceCurve { dir, pc, pt, se, runoff, spiral: false }
    }

    fn bal(st: &CurveStatus) -> &CurveBalance {
        match st {
            CurveStatus::Balanced(b) => b,
            CurveStatus::Spiral => panic!("spiral"),
        }
    }

    #[test]
    fn three_curves_both_fixes() {
        use CurveDirection::{Left, Right};
        // Oracle (tools/balance_vb.py): same_dir(pair(c1, c2)) and direct(pair(c2, c3)).
        let r = balance_and_fix(
            &[cd(1000.0, 1200.0, 6.0, 90.0, Left), cd(1300.0, 1500.0, 5.0, 75.0, Left), cd(1560.0, 1800.0, 4.0, 60.0, Right)],
            &BalanceSettings::default(),
        )
        .unwrap();
        assert_eq!(r.pairs.len(), 2);
        assert_eq!(r.pairs[0].outcome, PairOutcome::FixedSameDirection);
        assert_eq!(r.pairs[1].outcome, PairOutcome::FixedDirectRotation);
        // Tangents keep the pre-fix full runoffs: gap 100 vs 159.
        close(r.pairs[0].tangent.gap, 100.0);
        close(r.pairs[0].tangent.minimum, 159.0);
        let (c1, c2, c3) = (bal(&r.curves[0]), bal(&r.curves[1]), bal(&r.curves[2]));
        // Same direction, the non-overlap branch: roff 90·4/6 = 60 and 75·3/5 = 45, percents stay 66.66.
        close(c1.roff_out, 60.0);
        close(c1.rout_out, 0.0);
        close(c1.finish, 1239.996);
        close(c2.roff_in, 45.0);
        close(c2.begin, 1270.003);
        assert_eq!(c1.code_out, Some(RotationCode::Ci));
        assert_eq!(c2.code_in, Some(RotationCode::Ci));
        // Direct rotation of 2 and 3.
        close(c2.roff_out, 58.34);
        close(c2.pct_out, 57.14);
        close(c2.finish, 1533.33);
        close(c3.roff_in, 46.67);
        close(c3.pct_in, 57.14);
        close(c3.begin, 1533.33);
        assert_eq!(c2.code_out, Some(RotationCode::Rds));
        assert_eq!(c3.code_in, Some(RotationCode::Rde));
        // After the fixes nothing overlaps (1239.996 < 1270.003; 1533.33 meets 1533.33).
        assert!(r.curves.iter().all(|c| !bal(c).clash_in && !bal(c).clash_out));
        // The ends the fixes did not touch keep their balance.
        close(c1.begin, 910.006);
        close(c3.finish, 1869.996);
    }

    #[test]
    fn lane_slopes_on_hand_values() {
        // Single curve 1000..1200, Se 6, runoff 90, crown 2: Rout 30, begin 910.006, X2 970.006, X4 1030.006.
        let b = one(1000.0, 1200.0);
        let at = |x: f64| lane_slopes(&b, 2.0, x).map(|l| (l.outside, l.inside));
        let near = |got: Option<(f64, f64)>, want: (f64, f64)| {
            let g = got.expect("inside the transition");
            close(g.0, want.0);
            close(g.1, want.1);
        };
        near(at(910.006), (-2.0, -2.0));
        near(at(940.006), (0.0, -2.0)); // level crown halfway through the runout
        near(at(970.006), (2.0, -2.0)); // reverse crown
        near(at(1000.006), (4.0, -4.0)); // halfway up the runoff
        near(at(1030.006), (6.0, -6.0));
        near(at(1100.0), (6.0, -6.0));
        near(at(1289.994), (-2.0, -2.0));
        assert_eq!(at(900.0), None);
        assert_eq!(at(1300.0), None);
        // No Se, no transition.
        let flat = CurveBalance { se: 0.0, ..b };
        assert_eq!(lane_slopes(&flat, 2.0, 1100.0), None);
    }

    #[test]
    fn lane_slopes_of_a_fixed_pair_and_a_refused_pair() {
        use CurveDirection::{Left, Right};
        let s = BalanceSettings::default();
        // Fixed (the three-curve case): curve 1 ends with CI, runoff 60, Rout 0, finish 1239.996.
        let r = balance_and_fix(
            &[cd(1000.0, 1200.0, 6.0, 90.0, Left), cd(1300.0, 1500.0, 5.0, 75.0, Left), cd(1560.0, 1800.0, 4.0, 60.0, Right)],
            &s,
        )
        .unwrap();
        let (c1, c2, c3) = (bal(&r.curves[0]), bal(&r.curves[1]), bal(&r.curves[2]));
        let l = lane_slopes(c1, 2.0, 1209.996).unwrap(); // X5 = 1179.996, halfway down to the crown
        close(l.outside, 4.0);
        close(l.inside, -4.0);
        let l = lane_slopes(c1, 2.0, 1239.996).unwrap();
        close(l.outside, 2.0); // the crown stays reversed between same-direction curves
        close(l.inside, -2.0);
        // Direct rotation: curve 2 leaves on one ramp Se -> 0, curve 3 enters on one ramp 0 -> Se.
        assert_eq!((c2.code_out, c3.code_in), (Some(RotationCode::Rds), Some(RotationCode::Rde)));
        let x5 = c2.finish - c2.rout_out - c2.roff_out;
        let l = lane_slopes(c2, 2.0, (x5 + c2.finish) / 2.0).unwrap();
        close(l.outside, c2.se / 2.0);
        close(l.inside, -c2.se / 2.0);
        let l = lane_slopes(c2, 2.0, c2.finish).unwrap();
        close(l.outside, 0.0);
        let l = lane_slopes(c3, 2.0, c3.begin).unwrap();
        close(l.outside, 0.0);
        let x4 = c3.begin + c3.roff_in;
        close(lane_slopes(c3, 2.0, x4).unwrap().outside, c3.se);
        close(lane_slopes(c3, 2.0, (c3.begin + x4) / 2.0).unwrap().inside, -c3.se / 2.0);
        // Refused: the curves are as balanced alone. Curve 1 has no Se; curve 2 shows its plain shape.
        let c = [cd(1000.0, 1200.0, 0.0, 0.0, Left), cd(1210.0, 1400.0, 6.0, 90.0, Left)];
        let r = balance_and_fix(&c, &s).unwrap();
        assert!(matches!(r.pairs[0].outcome, PairOutcome::Refused(_)));
        assert_eq!(lane_slopes(bal(&r.curves[0]), 2.0, 1100.0), None);
        let b2 = bal(&r.curves[1]);
        close(lane_slopes(b2, 2.0, b2.begin).unwrap().outside, -2.0);
        close(lane_slopes(b2, 2.0, b2.begin + b2.rout_in + b2.roff_in).unwrap().outside, 6.0);
    }

    fn ev(b: &CurveBalance) -> Vec<(f64, f64, f64)> {
        curve_events(b, 2.0).iter().map(|e| (e.station, e.left, e.right)).collect()
    }

    #[test]
    fn events_of_a_plain_curve_on_hand_values() {
        // Left curve 1000..1200, Se 6, runoff 90, Rout 30: begin 910.006, finish 1289.994.
        let b = one(1000.0, 1200.0);
        let e = ev(&b);
        let want = [
            (910.006, -2.0, -2.0),
            (940.006, -2.0, 0.0),
            (970.006, -2.0, 2.0),
            (1030.006, -6.0, 6.0),
            (1169.994, -6.0, 6.0),
            (1229.994, -2.0, 2.0),
            (1259.994, -2.0, 0.0),
            (1289.994, -2.0, -2.0),
        ];
        assert_eq!(e.len(), want.len());
        for (g, w) in e.iter().zip(want) {
            close(g.0, w.0);
            close(g.1, w.1);
            close(g.2, w.2);
        }
        // A right curve mirrors it: the left lane is the outside one.
        let r = ev(&CurveBalance { dir: CurveDirection::Right, ..b });
        for (l, m) in e.iter().zip(&r) {
            close(l.0, m.0);
            close(l.1, m.2);
            close(l.2, m.1);
        }
        close(r[1].1, 0.0);
        close(r[1].2, -2.0);
        // No Se: no events.
        assert!(ev(&CurveBalance { se: 0.0, ..b }).is_empty());
    }

    #[test]
    fn events_csv_prints_hand_values() {
        let rows = [
            (1, CurveEvent { station: 100.0, left: -2.0, right: -2.0 }),
            (1, CurveEvent { station: 130.5, left: -2.0, right: 3.12345 }),
            (2, CurveEvent { station: 400.0, left: 0.0, right: 2.0 }),
        ];
        // The map stands for a station equation: +1000 from the internal.
        let csv = events_csv(&rows, |s| s + 1000.0);
        assert_eq!(
            csv,
            "curve,station,left,right\n1,1100.000,-2.000,-2.000\n1,1130.500,-2.000,3.123\n2,1400.000,0.000,2.000\n"
        );
        assert_eq!(events_csv(&[], |s| s), "curve,station,left,right\n");
    }

    #[test]
    fn a_right_rde_plain_curve_is_the_left_ones_mirror_not_the_vbs_copy() {
        // graftran CN2 (1668-1676) prints a right curve with the left curve's signs; we mirror.
        let b = one(1000.0, 1200.0);
        let left = CurveBalance { rout_in: 0.0, code_in: Some(RotationCode::Rde), ..b };
        let right = CurveBalance { dir: CurveDirection::Right, ..left };
        let (l, r) = (ev(&left), ev(&right));
        assert_eq!(l.len(), 7);
        assert_eq!(r.len(), 7);
        // D is the 3rd event: the left curve has left = -Se, the right curve left = +Se.
        close(l[2].1, -b.se);
        close(r[2].1, b.se);
        close(r[2].2, -b.se);
        for (x, y) in l.iter().zip(&r) {
            close(x.0, y.0);
            close(x.1, y.2);
            close(x.2, y.1);
        }
    }

    #[test]
    fn events_of_rotation_and_same_direction_ends_on_hand_values() {
        // Rout 0 at coded ends, as the pair fixes leave them. Roff 90, Se 6: a direct-rotation
        // ramp reaches the crown 2 after 2 * 90 / 6 = 30 m.
        let b = one(1000.0, 1200.0);
        let coded = |i: Option<RotationCode>, o: Option<RotationCode>| CurveBalance {
            rout_in: if i.is_some() { 0.0 } else { b.rout_in },
            rout_out: if o.is_some() { 0.0 } else { b.rout_out },
            code_in: i,
            code_out: o,
            ..b
        };
        let (a, h) = (b.begin, b.finish);
        // CN4: RDE + RDS.
        let e = ev(&coded(Some(RotationCode::Rde), Some(RotationCode::Rds)));
        assert_eq!(e.len(), 6);
        close(e[0].0, a);
        assert_eq!((e[0].1, e[0].2), (0.0, 0.0));
        close(e[1].0, a + 30.0);
        assert_eq!((e[1].1, e[1].2), (-2.0, 2.0));
        close(e[2].0, a + 90.0);
        assert_eq!((e[2].1, e[2].2), (-6.0, 6.0));
        close(e[3].0, h - 90.0);
        close(e[4].0, h - 90.0 + 4.0 * 90.0 / 6.0); // E + (Se - 2) * Roff / Se
        assert_eq!((e[4].1, e[4].2), (-2.0, 2.0));
        close(e[5].0, h);
        assert_eq!((e[5].1, e[5].2), (0.0, 0.0));
        // CN7: CI + CI keeps the reversed crown at both ends and drops the ramps' middle points.
        let e = ev(&coded(Some(RotationCode::Ci), Some(RotationCode::Ci)));
        assert_eq!(e.len(), 4);
        assert_eq!((e[0].1, e[0].2), (-2.0, 2.0));
        assert_eq!((e[3].1, e[3].2), (-2.0, 2.0));
        // CN6: CI in, plain out has f and G; CN5 is its mirror image.
        assert_eq!(ev(&coded(Some(RotationCode::Ci), None)).len(), 6);
        assert_eq!(ev(&coded(None, Some(RotationCode::Ci))).len(), 6);
        // CN8 and CN9 have five events.
        assert_eq!(ev(&coded(Some(RotationCode::Rde), Some(RotationCode::Ci))).len(), 5);
        assert_eq!(ev(&coded(Some(RotationCode::Ci), Some(RotationCode::Rds))).len(), 5);
        // CN2 and CN3 have seven; a combination the VB skips gives none.
        assert_eq!(ev(&coded(Some(RotationCode::Rde), None)).len(), 7);
        assert_eq!(ev(&coded(None, Some(RotationCode::Rds))).len(), 7);
        assert!(ev(&CurveBalance { rout_in: 0.0, ..b }).is_empty());
    }

    #[test]
    fn events_agree_with_lane_slopes_at_their_stations() {
        use CurveDirection::{Left, Right};
        let s = BalanceSettings::default();
        let agree = |b: &CurveBalance| {
            let events = curve_events(b, 2.0);
            assert!(!events.is_empty());
            for e in &events {
                let l = lane_slopes(b, 2.0, e.station).expect("event inside the transition");
                let (outside, inside) = if b.dir == Right { (e.left, e.right) } else { (e.right, e.left) };
                close(l.outside, outside);
                close(l.inside, inside);
            }
        };
        agree(&one(1000.0, 1200.0));
        // The fixed pairs of the three-curve case: CI out, CI in + RDS out, RDE in.
        let r = balance_and_fix(
            &[cd(1000.0, 1200.0, 6.0, 90.0, Left), cd(1300.0, 1500.0, 5.0, 75.0, Left), cd(1560.0, 1800.0, 4.0, 60.0, Right)],
            &s,
        )
        .unwrap();
        for st in &r.curves {
            agree(bal(st));
        }
        let (c2, c3) = (bal(&r.curves[1]), bal(&r.curves[2]));
        assert_eq!((c2.code_in, c2.code_out, c3.code_in), (Some(RotationCode::Ci), Some(RotationCode::Rds), Some(RotationCode::Rde)));
        // A refused pair leaves each curve plain; both still agree.
        let r = balance_and_fix(&[cd(1000.0, 1200.0, 6.0, 90.0, Left), cd(1210.0, 1400.0, 6.0, 90.0, Left)], &s).unwrap();
        for st in &r.curves {
            if let CurveStatus::Balanced(b) = st {
                agree(b);
            }
        }
    }

    #[test]
    fn pairs_skipped_and_refused_are_reported() {
        use CurveDirection::{Left, Right};
        let s = BalanceSettings::default();
        // Opposite directions overlapping by less than 15 m: skipped, unchanged.
        let c = [cd(1000.0, 1200.0, 6.0, 90.0, Left), cd(1370.0, 1700.0, 6.0, 90.0, Right)];
        let plain = balance(&c, &s).unwrap();
        let ov = plain.curves[0].finish - plain.curves[1].begin;
        assert!(ov > 0.0 && ov < 15.0, "{ov}");
        let r = balance_and_fix(&c, &s).unwrap();
        assert_eq!(r.pairs[0].outcome, PairOutcome::Skipped);
        assert_eq!(bal(&r.curves[0]).roff_out, plain.curves[0].roff_out);
        assert!(bal(&r.curves[0]).clash_out);
        // A refusal leaves both curves as balanced (c2's runoff was 90, it must stay 90).
        let c = [cd(1000.0, 1200.0, 0.0, 0.0, Left), cd(1210.0, 1400.0, 6.0, 90.0, Left)];
        let plain = balance(&c, &s).unwrap();
        let r = balance_and_fix(&c, &s).unwrap();
        assert!(matches!(r.pairs[0].outcome, PairOutcome::Refused(_)), "{:?}", r.pairs[0].outcome);
        assert_eq!(*bal(&r.curves[0]), plain.curves[0]);
        assert_eq!(*bal(&r.curves[1]), plain.curves[1]);
        // Apart: no clash.
        let r = balance_and_fix(&[cd(1000.0, 1200.0, 6.0, 90.0, Left), cd(1500.0, 1700.0, 6.0, 90.0, Left)], &s).unwrap();
        assert_eq!(r.pairs[0].outcome, PairOutcome::NoClash);
    }

    #[test]
    fn fixed_same_direction_pairs_do_not_report_rounding_clashes() {
        use CurveDirection::Left;
        let s = BalanceSettings::default();
        let mut fixed = 0;
        for gap in 20..140 {
            for se2 in [2.0, 2.5, 3.0, 4.0, 5.0] {
                let g = f64::from(gap);
                let c = [cd(1000.0, 1200.0, 6.0, 90.0, Left), cd(1200.0 + g, 1400.0 + g, se2, 61.0, Left)];
                let r = balance_and_fix(&c, &s).unwrap();
                if r.pairs[0].outcome == PairOutcome::FixedSameDirection {
                    fixed += 1;
                    assert!(!bal(&r.curves[0]).clash_out && !bal(&r.curves[1]).clash_in, "gap {g} se {se2}");
                }
            }
        }
        assert!(fixed > 0);
    }

    #[test]
    fn spiral_curve_breaks_the_chain() {
        use CurveDirection::Left;
        let mut sp = cd(1300.0, 1500.0, 5.0, 75.0, Left);
        sp.spiral = true;
        let r = balance_and_fix(
            &[cd(1000.0, 1200.0, 6.0, 90.0, Left), sp, cd(1560.0, 1800.0, 4.0, 60.0, Left), cd(1850.0, 2000.0, 4.0, 60.0, Left)],
            &BalanceSettings::default(),
        )
        .unwrap();
        assert_eq!(r.curves[1], CurveStatus::Spiral);
        // Only 2-3 (curves 3 and 4) form a pair; their indices are in the whole list.
        assert_eq!(r.pairs.len(), 1);
        assert_eq!((r.pairs[0].first, r.pairs[0].second), (2, 3));
        // Curve 1 is unfixed even though it would clash with the spiral curve.
        assert!(!bal(&r.curves[0]).clash_out);
        // Order errors name the curve in the whole list.
        let bad = [cd(1000.0, 1200.0, 6.0, 90.0, Left), sp, cd(1560.0, 1560.0, 4.0, 60.0, Left)];
        assert_eq!(balance_and_fix(&bad, &BalanceSettings::default()), Err(BalanceError::Order(2)));
    }

    #[test]
    fn alignment_rates_follow_calculate_in_all_method5_bands() {
        use crate::alignment::build::{from_pis, Pi};
        use crate::alignment::{Alignment, AlignmentData};
        use crate::superelevation::{self, SuperelevationSettings};
        use crate::Point;
        // Three 45° curves at 80 km/h: R 2500 is 1.42% (normal crown, no
        // transition), R 2000 is 1.74% (reverse crown at the 2% normal crown
        // rate), R 1300 is 2.52% (full super). Wide legs keep transitions apart.
        let pis = [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(4000.0, 0.0), Some(2500.0)),
            Pi::new(Point::new(8000.0, 4000.0), Some(2000.0)),
            Pi::new(Point::new(12000.0, 4000.0), Some(1300.0)),
            Pi::new(Point::new(16000.0, 8000.0), None),
        ];
        let d = AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
        let a = Alignment::new(&d).unwrap();
        let sup = SuperelevationSettings::default();
        assert_eq!(superelevation::applied_e(&sup, 2500.0), None, "NC: no transition");
        assert_eq!(superelevation::applied_e(&sup, 2000.0), Some(sup.normal_crown), "RC: the normal crown rate, not 1.74");
        let full = superelevation::applied_e(&sup, 1300.0).unwrap();
        assert!(full > superelevation::FULL_SUPER_DESIGN_E, "{full}");
        let r = balance_alignment(&a, &sup, &BalanceSettings::default(), true).unwrap();
        assert_eq!(r.curves.len(), 3);
        let se: Vec<f64> = r.curves.iter().map(|s| bal(s).se).collect();
        assert_eq!(se, [0.0, sup.normal_crown, full]);
        // calculate leaves the normal-crown curve out; its two rates are the
        // balance's two.
        let (calc, w) = superelevation::calculate(&a, &sup);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(calc.len(), 2);
        assert_eq!(calc.iter().map(|c| c.e_design).collect::<Vec<_>>(), se[1..]);
    }

    #[test]
    fn alignment_matches_hand_input() {
        use crate::alignment::build::{from_pis, Pi};
        use crate::alignment::{Alignment, AlignmentData};
        use crate::superelevation::{design_e, max_relative_gradient, SuperelevationSettings};
        use crate::Point;
        // North 500 m, right 45° on R 400, then left 45° on R 400 after a short tangent.
        let pis = [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(500.0, 0.0), Some(400.0)),
            Pi::new(Point::new(800.0, 300.0), Some(400.0)),
            Pi::new(Point::new(1300.0, 300.0), None),
        ];
        let d = AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
        let a = Alignment::new(&d).unwrap();
        let sup = SuperelevationSettings::default();
        let r = balance_alignment(&a, &sup, &BalanceSettings::default(), true).unwrap();
        assert_eq!(r.curves.len(), 2);
        let (c1, c2) = (bal(&r.curves[0]), bal(&r.curves[1]));
        assert_eq!(c1.dir, CurveDirection::Right);
        assert_eq!(c2.dir, CurveDirection::Left);
        // Hand-derived: e = design_e(R 400), runoff = floor(3.6·e/Δ).
        let e = design_e(&sup, 400.0);
        close(c1.se, e);
        let roff = (3.6 * e / max_relative_gradient(80.0)).floor();
        close(c1.roff_in, roff);
        close(c1.rout_in, fmt2(roff * 2.0 / e));
        // Same as balancing the same curves by hand.
        let hand = balance(
            &[
                BalanceCurve { dir: CurveDirection::Right, pc: c1.pc, pt: c1.pt, se: e, runoff: roff, spiral: false },
                BalanceCurve { dir: CurveDirection::Left, pc: c2.pc, pt: c2.pt, se: e, runoff: roff, spiral: false },
            ],
            &BalanceSettings::default(),
        )
        .unwrap();
        close(c1.begin, hand.curves[0].begin);
        close(r.pairs[0].tangent.gap, hand.tangents[0].gap);
        assert_eq!(r.pairs.len(), 1);
        // A different crown in the balance settings is replaced by the Se settings'.
        let r2 = balance_alignment(&a, &sup, &BalanceSettings { crown: 3.0, ..Default::default() }, true).unwrap();
        assert_eq!(r2, r);
    }

    /// [`curve_supers`] + `cross_slopes` give the same slopes as
    /// [`lane_slopes`] through every station of a plain curve and of both fix
    /// shapes (`CI` and `RDE`/`RDS`).
    #[test]
    fn super_curves_match_lane_slopes_in_every_shape() {
        use crate::superelevation::{cross_slopes, SuperelevationSettings};
        use CurveDirection::{Left, Right};
        let sup = SuperelevationSettings::default();
        let s = BalanceSettings::default();
        let cases: [(&str, Vec<BalanceCurve>, Option<PairOutcome>); 3] = [
            ("plain", vec![cd(1000.0, 1200.0, 6.0, 90.0, Left)], None),
            (
                "same direction",
                vec![cd(1000.0, 1200.0, 6.0, 90.0, Left), cd(1300.0, 1500.0, 5.0, 75.0, Left)],
                Some(PairOutcome::FixedSameDirection),
            ),
            (
                "direct rotation",
                vec![cd(1300.0, 1500.0, 5.0, 75.0, Left), cd(1560.0, 1800.0, 4.0, 60.0, Right)],
                Some(PairOutcome::FixedDirectRotation),
            ),
        ];
        for (name, input, want) in cases {
            let bal = balance_and_fix(&input, &s).unwrap();
            if let Some(want) = want {
                assert_eq!(bal.pairs[0].outcome, want, "{name}");
            }
            let info: Vec<CurveInfo> = input
                .iter()
                .map(|c| CurveInfo { start: c.pc, end: c.pt, radius: 400.0, left: c.dir == Left })
                .collect();
            let supers = curve_supers(&bal, &info);
            assert_eq!(supers.len(), input.len(), "{name}");
            // The case must exercise the shape it is named for.
            if name == "direct rotation" {
                assert!(supers[0].direct_exit && supers[1].direct_entry, "{name}: {:?}", bal.pairs[0].outcome);
            } else {
                assert!(supers.iter().all(|c| !c.direct_entry && !c.direct_exit), "{name}");
            }
            for status in &bal.curves {
                let CurveStatus::Balanced(b) = status else { panic!("{name}: spiral") };
                for i in 0..=64 {
                    let x = b.begin + (b.finish - b.begin) * f64::from(i) / 64.0;
                    let Some(slopes) = lane_slopes(b, s.crown, x) else { continue };
                    // cross_slopes returns (left, right); lane_slopes names the
                    // lanes by outside/inside.
                    let (left, right) = cross_slopes(&supers, &sup, x);
                    let (outside, inside) = if b.dir == Left { (right, left) } else { (left, right) };
                    close(outside, slopes.outside);
                    close(inside, slopes.inside);
                }
            }
        }
    }
}
