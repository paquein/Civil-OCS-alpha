// SPDX-License-Identifier: GPL-3.0-or-later
//! Superelevation: lanes rotating about the centreline through horizontal
//! curves, like Civil 3D's Calculate Superelevation. Road has no such feature,
//! so this module is written from the AASHTO Green Book (2011, metric).
//!
//! The Method 5 choice and the normal-crown/reverse-crown bands follow the
//! VB6 superelevation app written by FP (the user's father), credited here;
//! the formula itself is the published AASHTO one from the Iowa DOT
//! spreadsheet.
//!
//! Stations here are internal (continuous) stations. Cross slopes are in
//! percent, signed: negative slopes down away from the centreline.
//!
//! Design e follows AASHTO **Method 5**: the two-piece friction parabola in
//! 1/R with the running speed, from the Iowa DOT spreadsheet (AASHTO 2018
//! Eq. 3-8..3-21, K 127), `f_max` from the older AASHTO metric side-friction table (the user's VB
//! standard tables; AASHTO 2011/2018 Table 3-7 is higher at 70 km/h and below)
//! and `V_r` from the AASHTO metric running-speed table. This matches the
//! VB program's 50 standard tables (`Example Files/extract.zip`): a design e
//! below 1.5% leaves the curve at normal crown (NC), 1.5% to 2.5% takes the
//! roadway only to reverse crown (RC, applying the normal crown rate), and
//! 2.5% and up is full superelevation. A radius below Rmin gets e_max and a
//! warning. The formula before Method 5, `e_max · (2r − r²)` with
//! `r = Rmin/R`, is kept private to tell an old `SuperFile` what a rebuild
//! changes.
//! - Runoff Lr = w · n · e / Δ (AASHTO eq. 3-23, without the b_w factor);
//!   runout Lt = Lr · nc / e.
//! - A simple curve has `runoff_on_tangent` of Lr before the PC (after the
//!   PT). A spiral end takes the spiral as the runoff: level crown at TS,
//!   full super at SC, and the runout before it at the same gradient.

use serde::{Deserialize, Serialize};

use crate::alignment::{Alignment, Element, Rotation, Side};

/// Axis the lanes rotate about. Only the centreline for now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PivotMethod {
    #[default]
    CenterLine,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SuperelevationSettings {
    pub design_speed_kmh: f64,
    /// Maximum superelevation rate, percent.
    pub e_max: f64,
    /// Normal crown, percent; lanes slope down and away from the centreline.
    pub normal_crown: f64,
    /// Width of one lane, metres (for the runoff length).
    pub lane_width: f64,
    /// Lanes rotated on each side.
    pub lanes_rotated: u32,
    /// Share of the runoff on the tangent for a simple curve.
    pub runoff_on_tangent: f64,
    pub rotation: PivotMethod,
    /// Maximum algebraic difference (%) between a lane and its shoulder on
    /// the high side (shoulder rollover; AASHTO's common limit is 8%).
    pub max_rollover: f64,
}

impl Default for SuperelevationSettings {
    fn default() -> Self {
        Self {
            design_speed_kmh: 80.0,
            e_max: 6.0,
            normal_crown: 2.0,
            lane_width: 3.6,
            lanes_rotated: 1,
            runoff_on_tangent: 2.0 / 3.0,
            rotation: PivotMethod::CenterLine,
            max_rollover: 8.0,
        }
    }
}

/// Superelevation of one curve (a run of curves and spirals turning the same
/// way between tangents). Critical stations are internal and non-decreasing
/// in field order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CurveSuper {
    /// PC or TS.
    pub start: f64,
    /// PT or ST.
    pub end: f64,
    /// The way the curve turns.
    pub side: Side,
    /// Smallest radius in the curve.
    pub radius: f64,
    /// Design superelevation, percent.
    pub e_design: f64,
    pub begin_normal_crown: f64,
    pub level_crown: f64,
    pub reverse_crown: f64,
    pub begin_full_super: f64,
    pub end_full_super: f64,
    pub reverse_crown_out: f64,
    pub level_crown_out: f64,
    pub end_normal_crown: f64,
    /// The entry runs off as one ramp from 0 to full Se (the balance's direct
    /// rotation, `RDE`), not crown → level crown → reverse crown. Plain
    /// curves, and old saved ones, leave it false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub direct_entry: bool,
    /// The exit runs off as one ramp from full Se to 0 (`RDS`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub direct_exit: bool,
    /// Which values are hand overrides: the 8 critical stations, then e.
    #[serde(skip, default)]
    pub overridden: [bool; 9],
}

/// `skip_serializing_if` for the direct-entry/exit flags: a plain curve keeps
/// the JSON it had before they existed.
fn is_false(b: &bool) -> bool {
    !*b
}

impl CurveSuper {
    /// The 8 critical stations, in order (begin normal crown … end normal crown).
    pub fn stations(&self) -> [f64; 8] {
        [
            self.begin_normal_crown,
            self.level_crown,
            self.reverse_crown,
            self.begin_full_super,
            self.end_full_super,
            self.reverse_crown_out,
            self.level_crown_out,
            self.end_normal_crown,
        ]
    }

    pub fn stations_mut(&mut self) -> [&mut f64; 8] {
        [
            &mut self.begin_normal_crown,
            &mut self.level_crown,
            &mut self.reverse_crown,
            &mut self.begin_full_super,
            &mut self.end_full_super,
            &mut self.reverse_crown_out,
            &mut self.level_crown_out,
            &mut self.end_normal_crown,
        ]
    }
}

/// Names of the critical stations, in `CurveSuper::stations` order.
pub const STATION_NAMES: [&str; 8] =
    ["Begin normal crown", "Level crown", "Reverse crown", "Begin full super", "End full super", "Reverse crown out", "Level crown out", "End normal crown"];

/// Hand overrides of one curve's superelevation (Civil 3D's Superelevation
/// Tabular Editor): critical stations (internal) and design e (percent).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CurveOverride {
    /// Internal station of the curve's PC or TS when the override was made;
    /// it matches the curve starting within `OVERRIDE_MATCH` of it.
    pub curve_start: f64,
    #[serde(default)]
    pub stations: [Option<f64>; 8],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e_design: Option<f64>,
}

/// How far (m) a curve's start may move and keep its override.
pub const OVERRIDE_MATCH: f64 = 0.5;

impl CurveOverride {
    pub fn is_empty(&self) -> bool {
        self.e_design.is_none() && self.stations.iter().all(Option::is_none)
    }
}

/// Which design e formula a [`SuperFile`] was written under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SuperFormula {
    #[serde(rename = "method5")]
    Method5,
}

/// `super/<alignment>.json`: the settings, and hand overrides. With no
/// overrides, no formula marker and no balance it is saved as the bare settings object,
/// as before overrides and the marker existed, and such files load.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SuperFile {
    pub settings: SuperelevationSettings,
    pub overrides: Vec<CurveOverride>,
    /// The design e formula the file was written under. Files saved before
    /// Method 5 have none: their first rebuild says what changes and then
    /// records it (see [`method5_changes`]).
    pub formula: Option<SuperFormula>,
    /// The rows come from the whole-alignment balance
    /// ([`crate::balance::calculate_balanced`]), not the plain per-curve
    /// calculation. Off by default; files without the field load as off.
    pub balance: bool,
    /// What the user decided about the balance (see [`BalancePlan`]). Empty
    /// for a file that never had any: such a file balances as before.
    pub plan: BalancePlan,
}

/// How a file treats a curve or a pair the user made no choice about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BalanceMode {
    /// Every curve is balanced and every clashing pair is fixed by the VB's
    /// rules (`BALANCE=on`; files saved before choices existed).
    #[default]
    #[serde(rename = "auto")]
    Auto,
    /// The file reproduces what the user chose: a curve without a
    /// [`CurveChoice`] stays plain, a clashing pair without a [`PairChoice`]
    /// stays unresolved (its balanced rows overlap, with a warning).
    #[serde(rename = "manual")]
    Manual,
}

impl BalanceMode {
    fn is_auto(&self) -> bool {
        *self == BalanceMode::Auto
    }
}

/// A curve the user balanced. In [`BalanceMode::Manual`] its presence is
/// what makes the curve balanced; in `Auto` it only pins the percents it
/// sets. A percent is "outside the curve" (balance grid cols 11/14); absent
/// = the VB's search.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CurveChoice {
    /// The curve's PC/TS (internal station) when chosen; matched like an
    /// override, within [`OVERRIDE_MATCH`].
    pub curve_start: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pct_in: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pct_out: Option<f64>,
}

/// What the user decided for a clashing pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PairFix {
    /// Opposite directions: [`crate::balance::direct_rotation`].
    #[serde(rename = "direct_rotation")]
    DirectRotation,
    /// Same direction: [`crate::balance::fix_same_direction`].
    #[serde(rename = "share_tangent")]
    ShareTangent,
    /// Both curves keep their plain rows.
    #[serde(rename = "leave")]
    Leave,
}

/// A decision about the pair of neighbouring curves starting at
/// `first_start` and `second_start`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairChoice {
    pub first_start: f64,
    pub second_start: f64,
    pub fix: PairFix,
    /// `DirectRotation` only: rotate even when the overlap is below
    /// `direct_overlap_min`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub forced: bool,
}

/// Everything a file stores about the balance besides the on/off flag:
/// decisions, never results (the stations are recomputed). All fields are
/// optional in the JSON and skipped when empty.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BalancePlan {
    /// The VB's literals when the user changed them; `None` = defaults. Its
    /// `crown` is ignored: the crown is always `settings.normal_crown`.
    pub settings: Option<crate::balance::BalanceSettings>,
    /// Cut the runoffs to whole metres, as the VB does. Off when absent.
    pub whole_metre: bool,
    /// The VB's "reduce runoff" percent (`Command10`), for every curve.
    pub reduce_pct: Option<f64>,
    pub mode: BalanceMode,
    pub curves: Vec<CurveChoice>,
    pub pairs: Vec<PairChoice>,
}

impl BalancePlan {
    pub fn is_empty(&self) -> bool {
        *self == BalancePlan::default()
    }

    /// How many decisions it holds (curves and pairs).
    pub fn choices(&self) -> usize {
        self.curves.len() + self.pairs.len()
    }
}

impl SuperFile {
    /// This file with new `settings`; everything else is kept (overrides,
    /// formula, balance flag, the whole plan). The one way a settings rewrite
    /// (`RD_SUPERELEV`) builds its file, so a field added later cannot be
    /// dropped by a rerun.
    pub fn with_settings(&self, settings: SuperelevationSettings) -> SuperFile {
        SuperFile { settings, ..self.clone() }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum SuperFileRepr {
    // First: it needs a `settings` key, which bare settings never have.
    Full {
        settings: SuperelevationSettings,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        overrides: Vec<CurveOverride>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        formula: Option<SuperFormula>,
        #[serde(default, skip_serializing_if = "is_false")]
        balance: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        balance_settings: Option<crate::balance::BalanceSettings>,
        #[serde(default, skip_serializing_if = "is_false")]
        whole_metre: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        runoff_reduce_pct: Option<f64>,
        #[serde(default, skip_serializing_if = "BalanceMode::is_auto")]
        balance_mode: BalanceMode,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        curve_choices: Vec<CurveChoice>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pair_choices: Vec<PairChoice>,
    },
    Bare(SuperelevationSettings),
}

impl Serialize for SuperFile {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> std::result::Result<S::Ok, S::Error> {
        if self.overrides.is_empty() && self.formula.is_none() && !self.balance && self.plan.is_empty() {
            self.settings.serialize(ser)
        } else {
            let plan = &self.plan;
            SuperFileRepr::Full {
                settings: self.settings.clone(),
                overrides: self.overrides.clone(),
                formula: self.formula,
                balance: self.balance,
                balance_settings: plan.settings,
                whole_metre: plan.whole_metre,
                runoff_reduce_pct: plan.reduce_pct,
                balance_mode: plan.mode,
                curve_choices: plan.curves.clone(),
                pair_choices: plan.pairs.clone(),
            }
            .serialize(ser)
        }
    }
}

impl<'de> Deserialize<'de> for SuperFile {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> std::result::Result<Self, D::Error> {
        Ok(match SuperFileRepr::deserialize(de)? {
            SuperFileRepr::Full {
                settings,
                overrides,
                formula,
                balance,
                balance_settings,
                whole_metre,
                runoff_reduce_pct,
                balance_mode,
                curve_choices,
                pair_choices,
            } => SuperFile {
                settings,
                overrides,
                formula,
                balance,
                plan: BalancePlan {
                    settings: balance_settings,
                    whole_metre,
                    reduce_pct: runoff_reduce_pct,
                    mode: balance_mode,
                    curves: curve_choices,
                    pairs: pair_choices,
                },
            },
            SuperFileRepr::Bare(settings) => SuperFile { settings, ..SuperFile::default() },
        })
    }
}

/// The curve an override belongs to: the one starting within `OVERRIDE_MATCH`.
pub fn matching_curve(curves: &[CurveSuper], o: &CurveOverride) -> Option<usize> {
    curves.iter().position(|c| (c.start - o.curve_start).abs() <= OVERRIDE_MATCH)
}

/// Apply an override to a curve; refused (and the curve left as it was)
/// when its critical stations would no longer be in order. `show` writes
/// stations (displayed) for the message.
pub fn apply_override(c: &mut CurveSuper, o: &CurveOverride, show: &dyn Fn(f64) -> String) -> std::result::Result<(), String> {
    let mut n = c.clone();
    for (k, x) in n.stations_mut().into_iter().enumerate() {
        if let Some(v) = o.stations[k] {
            // NaN passes every order comparison below, so refuse it here.
            if !v.is_finite() {
                return Err(format!("curve at {}: {} is not a station", show(c.start), STATION_NAMES[k].to_lowercase()));
            }
            *x = v;
        }
    }
    if let Some(e) = o.e_design {
        if !(e.is_finite() && e > 0.0) {
            return Err(format!("curve at {}: e {e}% must be above 0", show(c.start)));
        }
        n.e_design = e;
    }
    let st = n.stations();
    for k in 0..7 {
        if st[k + 1] < st[k] - 1e-9 {
            return Err(format!(
                "curve at {}: {} {} comes before {} {}; critical stations must be in order",
                show(c.start),
                STATION_NAMES[k + 1].to_lowercase(),
                show(st[k + 1]),
                STATION_NAMES[k].to_lowercase(),
                show(st[k])
            ));
        }
    }
    for (k, v) in o.stations.iter().enumerate() {
        n.overridden[k] |= v.is_some();
    }
    n.overridden[8] |= o.e_design.is_some();
    *c = n;
    Ok(())
}

/// `calculate`, then the file's overrides. An override whose curve moved
/// away, or that no longer keeps the stations in order, is left out with a
/// warning.
pub fn calculate_file(a: &Alignment, f: &SuperFile) -> (Vec<CurveSuper>, Vec<String>) {
    if f.balance {
        let (curves, warnings) = crate::balance::calculate_balanced_file(a, f);
        return apply_overrides(a, f, curves, warnings);
    }
    let (curves, mut warnings) = calculate_with(a, &f.settings, applied_e);
    if f.plan.choices() > 0 {
        warnings.push(format!("{} {} ignored while the balance is off", crate::format::plural(f.plan.choices(), "saved balance choice"), crate::format::one_or(f.plan.choices(), "is", "are")));
    }
    apply_overrides(a, f, curves, warnings)
}

fn calculate_file_with(
    a: &Alignment,
    f: &SuperFile,
    applied: fn(&SuperelevationSettings, f64) -> Option<f64>,
) -> (Vec<CurveSuper>, Vec<String>) {
    let (curves, warnings) = calculate_with(a, &f.settings, applied);
    apply_overrides(a, f, curves, warnings)
}

fn apply_overrides(a: &Alignment, f: &SuperFile, mut curves: Vec<CurveSuper>, mut warnings: Vec<String>) -> (Vec<CurveSuper>, Vec<String>) {
    let show = |x: f64| sta(a.internal_to_station(x));
    for o in &f.overrides {
        match matching_curve(&curves, o) {
            Some(i) => {
                if let Err(e) = apply_override(&mut curves[i], o, &show) {
                    warnings.push(format!("override not applied: {e}"));
                }
            }
            None => warnings.push(format!("override for the curve at {} no longer matches a curve; dropped", show(o.curve_start))),
        }
    }
    (curves, warnings)
}

/// What a rebuild should say about a [`SuperFile`] written before the
/// formula marker: one line naming how many curves' design e changes under
/// Method 5, or `None` when the file is already marked or no rate changes.
/// Hand overrides are applied on both sides, so an overridden rate does not
/// count. The caller saves the file with [`SuperFormula::Method5`] either
/// way.
pub fn method5_changes(a: &Alignment, f: &SuperFile) -> Option<String> {
    if f.formula.is_some() {
        return None;
    }
    let (before, _) = calculate_file_with(a, f, applied_e_before_method5);
    let (after, _) = calculate_file(a, f);
    let changed = changed_curves(&before, &after);
    (changed > 0).then(|| format!("Method 5 changes the design superelevation of {}; the file now records the formula used.", crate::format::plural(changed, "curve")))
}

/// Curves whose design e differs between two calculated lists, or that only
/// one list has. The two come from the same alignment, so a curve is matched
/// by its start station.
fn changed_curves(before: &[CurveSuper], after: &[CurveSuper]) -> usize {
    let (mut i, mut j, mut changed) = (0, 0, 0);
    while i < before.len() || j < after.len() {
        match (before.get(i), after.get(j)) {
            (Some(b), Some(n)) if (b.start - n.start).abs() <= 1e-6 => {
                if (b.e_design - n.e_design).abs() > 0.0005 {
                    changed += 1;
                }
                i += 1;
                j += 1;
            }
            (Some(b), Some(n)) if b.start < n.start => {
                changed += 1;
                i += 1;
            }
            (Some(_), Some(_)) => {
                changed += 1;
                j += 1;
            }
            (Some(_), None) => {
                changed += 1;
                i += 1;
            }
            (None, Some(_)) => {
                changed += 1;
                j += 1;
            }
            (None, None) => break,
        }
    }
    changed
}

/// Overrides from an edited table: for each calculated curve (no
/// overrides) and its row (stations, e), every value more than 1 mm (or
/// 0.001%) from the calculated one is an override; equal values are not.
pub fn overrides_from_table(calculated: &[CurveSuper], rows: &[([f64; 8], f64)]) -> Vec<CurveOverride> {
    calculated
        .iter()
        .zip(rows)
        .filter_map(|(c, (st, e))| {
            let calc = c.stations();
            let mut o = CurveOverride { curve_start: c.start, ..Default::default() };
            for k in 0..8 {
                if (st[k] - calc[k]).abs() > 0.001 {
                    o.stations[k] = Some(st[k]);
                }
            }
            if (e - c.e_design).abs() > 0.001 {
                o.e_design = Some(*e);
            }
            (!o.is_empty()).then_some(o)
        })
        .collect()
}

/// Linear interpolation in a (key, value) table, clamped at the ends.
fn interpolate(table: &[(f64, f64)], x: f64) -> f64 {
    let (first, last) = (table[0], table[table.len() - 1]);
    if x <= first.0 {
        return first.1;
    }
    if x >= last.0 {
        return last.1;
    }
    let i = table.windows(2).position(|w| x <= w[1].0).unwrap_or(0);
    let ((x0, y0), (x1, y1)) = (table[i], table[i + 1]);
    y0 + (y1 - y0) * (x - x0) / (x1 - x0)
}

/// AASHTO maximum relative gradient Δ (percent) for a design speed (km/h).
pub fn max_relative_gradient(speed_kmh: f64) -> f64 {
    const T: [(f64, f64); 12] = [
        (20.0, 0.80), (30.0, 0.75), (40.0, 0.70), (50.0, 0.65), (60.0, 0.60), (70.0, 0.55),
        (80.0, 0.50), (90.0, 0.47), (100.0, 0.44), (110.0, 0.41), (120.0, 0.38), (130.0, 0.35),
    ];
    interpolate(&T, speed_kmh)
}

/// AASHTO maximum side friction factor for a design speed (km/h).
pub fn max_side_friction(speed_kmh: f64) -> f64 {
    const T: [(f64, f64); 12] = [
        (20.0, 0.18), (30.0, 0.17), (40.0, 0.17), (50.0, 0.16), (60.0, 0.15), (70.0, 0.14),
        (80.0, 0.14), (90.0, 0.13), (100.0, 0.12), (110.0, 0.11), (120.0, 0.09), (130.0, 0.08),
    ];
    interpolate(&T, speed_kmh)
}

/// AASHTO running speed (km/h) for a design speed (km/h), interpolated
/// between the table's speeds and clamped at the ends.
pub fn running_speed(speed_kmh: f64) -> f64 {
    const T: [(f64, f64); 12] = [
        (20.0, 20.0), (30.0, 30.0), (40.0, 40.0), (50.0, 47.0), (60.0, 55.0), (70.0, 63.0),
        (80.0, 70.0), (90.0, 77.0), (100.0, 85.0), (110.0, 91.0), (120.0, 98.0), (130.0, 102.0),
    ];
    interpolate(&T, speed_kmh)
}

/// Design e below this stays at normal crown: the curve is not superelevated
/// (the standard tables' NC rows).
pub const NORMAL_CROWN_DESIGN_E: f64 = 1.5;

/// Design e from this up is full superelevation. Between the two limits the
/// curve only reaches reverse crown (the tables' RC rows), at the normal
/// crown rate.
pub const FULL_SUPER_DESIGN_E: f64 = 2.5;

/// Minimum radius (m) at e_max: V² / (127 · (e_max/100 + f_max)).
pub fn min_radius(s: &SuperelevationSettings) -> f64 {
    min_radius_for(s.design_speed_kmh, s.e_max)
}

/// Minimum radius (m) for a design speed (km/h) and e_max (%).
pub fn min_radius_for(speed_kmh: f64, e_max: f64) -> f64 {
    speed_kmh * speed_kmh / (127.0 * (e_max / 100.0 + max_side_friction(speed_kmh)))
}

/// Design superelevation (percent) for a radius, before the normal-crown
/// check: AASHTO **Method 5**, the two-piece friction parabola in 1/R with
/// the running speed (Iowa DOT spreadsheet, AASHTO 2018 Eq. 3-8..3-21; K
/// 127), with the older f_max table (see the module header). A radius below Rmin gives e_max.
///
/// The formula before Method 5, `e_max · (2r − r²)` with `r = Rmin/R`, is
/// kept in [`design_e_before_method5`] only to compare an old file; swapping
/// the call below is the one line that reverts the formula.
pub fn design_e(s: &SuperelevationSettings, radius: f64) -> f64 {
    design_e_method5(s, radius)
}

fn design_e_method5(s: &SuperelevationSettings, radius: f64) -> f64 {
    const K: f64 = 127.0;
    let (vd, vr) = (s.design_speed_kmh, running_speed(s.design_speed_kmh));
    let emax = s.e_max / 100.0;
    let fmax = max_side_friction(vd);
    let usable = vd.is_finite()
        && vd > 0.0
        && fmax.is_finite()
        && fmax > 0.0
        && emax.is_finite()
        && emax > 0.0
        && radius.is_finite()
        && radius > 0.0;
    if !usable {
        return 0.0;
    }
    let rmin = vd * vd / (K * (emax + fmax));
    let rpi = vr * vr / (K * emax);
    let r = radius.max(rmin);
    let l1 = 1.0 / rpi;
    let l2 = 1.0 / rmin - l1;
    let two_pieces = l2.is_finite() && l2 > 0.0;
    if !two_pieces {
        // A design speed far above the running speed (outside 20–130 km/h):
        // there is no second piece to build. Keep a straight 1/R line.
        return emax * 100.0 * (rmin / r).min(1.0);
    }
    let hpi = emax * (vd * vd / (vr * vr) - 1.0);
    let s1 = hpi / l1;
    let s2 = (fmax - hpi) / l2;
    let mo = l1 * l2 * (s2 - s1) / (2.0 * (l1 + l2));
    let x = 1.0 / r;
    let f = if x <= l1 {
        mo * (rpi / r) * (rpi / r) + s1 * x
    } else {
        let q = (1.0 / rmin - x) / l2;
        mo * q * q + hpi + s2 * (x - l1)
    };
    (vd * vd / (K * r) - f) * 100.0
}

/// The design e formula before Method 5: `e_max · (2r − r²)` with
/// `r = Rmin/R`. Private, and used only to compare an old file on its first
/// rebuild.
fn design_e_before_method5(s: &SuperelevationSettings, radius: f64) -> f64 {
    let r = (min_radius(s) / radius).min(1.0);
    s.e_max * (2.0 * r - r * r)
}

/// The applied e before Method 5: from the normal crown up, at the design e
/// itself. Private, and used only to compare an old file.
fn applied_e_before_method5(s: &SuperelevationSettings, radius: f64) -> Option<f64> {
    apply_before_method5(design_e_before_method5(s, radius), s.normal_crown)
}

/// Runoff length (m) for a superelevation `e` (percent).
pub fn runoff_length(s: &SuperelevationSettings, e: f64) -> f64 {
    s.lane_width * f64::from(s.lanes_rotated) * e / max_relative_gradient(s.design_speed_kmh)
}

/// One curve found in the alignment, before its transitions are placed.
pub(crate) struct Group {
    pub(crate) start: f64,
    pub(crate) end: f64,
    pub(crate) side: Side,
    pub(crate) radius: f64,
    pub(crate) spiral_in: Option<f64>,
    pub(crate) spiral_out: Option<f64>,
}

fn side_of(r: Rotation) -> Side {
    // Azimuths run clockwise, so a clockwise curve turns right.
    match r {
        Rotation::Cw => Side::Right,
        Rotation::Ccw => Side::Left,
    }
}

pub(crate) fn groups(a: &Alignment) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    let mut prev_curved = false;
    for e in &a.elements {
        let s0 = a.station_to_internal(e.sta_start());
        let s1 = s0 + e.length();
        let (side, radius) = match e {
            Element::Line(_) => {
                prev_curved = false;
                continue;
            }
            Element::Curve(c) => (side_of(c.rotation), c.radius),
            Element::Spiral(sp) => (side_of(sp.rotation), sp.radius_start.min(sp.radius_end)),
        };
        let entry = matches!(e, Element::Spiral(sp) if sp.radius_start.is_infinite()).then(|| e.length());
        let exit = matches!(e, Element::Spiral(sp) if sp.radius_end.is_infinite()).then(|| e.length());
        match out.last_mut() {
            // An entry spiral always starts a new curve.
            Some(g) if prev_curved && g.side == side && entry.is_none() => {
                g.end = s1;
                g.radius = g.radius.min(radius);
                g.spiral_out = exit;
            }
            _ => out.push(Group { start: s0, end: s1, side, radius, spiral_in: entry, spiral_out: exit }),
        }
        prev_curved = true;
    }
    out
}

/// Superelevation for every curve of `a`, with warnings for curves that are
/// sharper than the minimum radius, too short, or whose transitions overlap
/// a neighbour or run off the alignment (they are clamped, not refused).
/// Warnings name curves by their displayed start station.
pub fn calculate(a: &Alignment, s: &SuperelevationSettings) -> (Vec<CurveSuper>, Vec<String>) {
    calculate_with(a, s, applied_e)
}

/// The superelevation applied to a curve of `radius`, in percent: `None` when
/// the curve stays at normal crown, otherwise the rate [`calculate`] uses.
///
/// Under Method 5 a curve whose design e is below [`NORMAL_CROWN_DESIGN_E`]
/// stays at normal crown; between that and [`FULL_SUPER_DESIGN_E`] it reaches
/// reverse crown only, running off at the normal crown rate; from
/// [`FULL_SUPER_DESIGN_E`] up it gets the design e itself, never below the
/// normal crown (which covers a crown set above 2.5%).
pub fn applied_e(s: &SuperelevationSettings, radius: f64) -> Option<f64> {
    apply_method5(design_e(s, radius), s.normal_crown)
}

/// What Method 5 does with a curve's design e: nothing below
/// [`NORMAL_CROWN_DESIGN_E`] (normal crown), the normal crown rate between
/// the two limits (reverse crown only), and the design e itself from
/// [`FULL_SUPER_DESIGN_E`] up. The last `max` keeps a curve superseding the
/// normal crown when a hand-set normal crown is above 2.5%.
fn apply_method5(design_e: f64, normal_crown: f64) -> Option<f64> {
    if design_e < NORMAL_CROWN_DESIGN_E {
        None
    } else if design_e < FULL_SUPER_DESIGN_E {
        Some(normal_crown)
    } else {
        Some(design_e.max(normal_crown))
    }
}

/// The rule before Method 5: a curve is superelevated from the normal crown
/// up, at the design e itself.
fn apply_before_method5(design_e: f64, normal_crown: f64) -> Option<f64> {
    (design_e >= normal_crown).then_some(design_e)
}

fn calculate_with(
    a: &Alignment,
    s: &SuperelevationSettings,
    applied: fn(&SuperelevationSettings, f64) -> Option<f64>,
) -> (Vec<CurveSuper>, Vec<String>) {
    let mut warnings = Vec::new();
    let nc = s.normal_crown;
    let p = s.runoff_on_tangent;
    let rmin = min_radius(s);
    let mut out: Vec<CurveSuper> = Vec::new();
    for g in groups(a) {
        let Some(e) = applied(s, g.radius) else { continue };
        if g.radius < rmin {
            warnings.push(format!(
                "curve at {}: radius {:.3} m is below the minimum {:.3} m for {} km/h at e_max {}%",
                sta(a.internal_to_station(g.start)), g.radius, rmin, s.design_speed_kmh, s.e_max
            ));
        }
        let lr = runoff_length(s, e);
        // Entry: (level crown, full super, runoff length).
        let (lc, bfs, lr_in) = match g.spiral_in {
            Some(ls) => (g.start, g.start + ls, ls),
            None => (g.start - p * lr, g.start + (1.0 - p) * lr, lr),
        };
        let (lco, efs, lr_out) = match g.spiral_out {
            Some(ls) => (g.end, g.end - ls, ls),
            None => (g.end + p * lr, g.end - (1.0 - p) * lr, lr),
        };
        let (k_in, k_out) = (lr_in * nc / e, lr_out * nc / e);
        let mut c = CurveSuper {
            start: g.start,
            end: g.end,
            side: g.side,
            radius: g.radius,
            e_design: e,
            begin_normal_crown: lc - k_in,
            level_crown: lc,
            reverse_crown: lc + k_in,
            begin_full_super: bfs,
            end_full_super: efs,
            reverse_crown_out: lco - k_out,
            level_crown_out: lco,
            end_normal_crown: lco + k_out,
            direct_entry: false,
            direct_exit: false,
            overridden: [false; 9],
        };
        if c.begin_full_super > c.end_full_super {
            warnings.push(format!("curve at {}: too short to reach full superelevation", sta(a.internal_to_station(g.start))));
            let mid = (c.begin_full_super + c.end_full_super) / 2.0;
            let [a0, a1, a2, a3, b0, b1, b2, b3] = c.stations_mut();
            for x in [a0, a1, a2, a3] {
                *x = x.min(mid);
            }
            for x in [b0, b1, b2, b3] {
                *x = x.max(mid);
            }
        }
        if let Some(prev) = out.last_mut() {
            if prev.end_normal_crown > c.begin_normal_crown {
                warnings.push(format!(
                    "curves at {} and {}: superelevation transitions overlap",
                    sta(a.internal_to_station(prev.start)),
                    sta(a.internal_to_station(c.start))
                ));
                let m = (prev.end + c.start) / 2.0;
                for x in prev.stations_mut() {
                    *x = x.min(m);
                }
                for x in c.stations_mut() {
                    *x = x.max(m);
                }
            }
        }
        out.push(c);
    }
    let (lo, hi) = (a.internal_start(), a.internal_start() + a.length);
    for c in &mut out {
        if c.begin_normal_crown < lo - 1e-9 || c.end_normal_crown > hi + 1e-9 {
            warnings.push(format!("curve at {}: superelevation transitions run off the alignment", sta(a.internal_to_station(c.start))));
            for x in c.stations_mut() {
                *x = x.clamp(lo, hi);
            }
        }
    }
    (out, warnings)
}

/// Value at `x` of a piecewise linear function through `pts` (stations
/// non-decreasing), or `None` outside it.
fn piecewise(pts: &[(f64, f64)], x: f64) -> Option<f64> {
    if x < pts[0].0 || x > pts[pts.len() - 1].0 {
        return None;
    }
    pts.windows(2).find(|w| w[0].0 <= x && x <= w[1].0 && w[1].0 > w[0].0).map(|w| {
        let ((x0, y0), (x1, y1)) = (w[0], w[1]);
        y0 + (y1 - y0) * (x - x0) / (x1 - x0)
    })
}

/// Cross slopes (left %, right %) at an internal station. Normal crown away
/// from curves; through a curve the outside lane goes −nc → 0 → +nc → +e and
/// the inside lane stays at −nc until reverse crown, then goes to −e. An end
/// marked [`CurveSuper::direct_entry`] / [`CurveSuper::direct_exit`] (the
/// balance's direct rotation) is one ramp from 0 to full Se, or from full Se
/// to 0, instead; both lanes share it.
pub fn cross_slopes(curves: &[CurveSuper], s: &SuperelevationSettings, station: f64) -> (f64, f64) {
    let nc = s.normal_crown;
    for c in curves {
        let e = c.e_design;
        let (mut outside, mut inside) = (Vec::with_capacity(9), Vec::with_capacity(7));
        if c.direct_entry {
            outside.extend([(c.begin_normal_crown, 0.0), (c.begin_full_super, e)]);
            inside.extend([(c.begin_normal_crown, 0.0), (c.begin_full_super, -e)]);
        } else {
            outside.extend([
                (c.begin_normal_crown, -nc),
                (c.level_crown, 0.0),
                (c.reverse_crown, nc),
                (c.begin_full_super, e),
            ]);
            inside.extend([(c.begin_normal_crown, -nc), (c.reverse_crown, -nc), (c.begin_full_super, -e)]);
        }
        outside.push((c.end_full_super, e));
        inside.push((c.end_full_super, -e));
        if c.direct_exit {
            outside.push((c.end_normal_crown, 0.0));
            inside.push((c.end_normal_crown, 0.0));
        } else {
            outside.extend([(c.reverse_crown_out, nc), (c.level_crown_out, 0.0), (c.end_normal_crown, -nc)]);
            inside.extend([(c.reverse_crown_out, -nc), (c.end_normal_crown, -nc)]);
        }
        if let (Some(o), Some(i)) = (piecewise(&outside, station), piecewise(&inside, station)) {
            return match c.side {
                Side::Right => (o, i),
                Side::Left => (i, o),
            };
        }
    }
    (-nc, -nc)
}

/// A station in a warning, as every message writes one: `1+096.678`
/// (workflow pass A7).
pub(crate) fn sta(displayed: f64) -> String {
    crate::format::format_station(displayed, 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alignment::build::{from_pis, Pi};
    use crate::alignment::AlignmentData;
    use crate::Point;

    fn close(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() <= tol, "{a} != {b}");
    }

    fn alignment(pis: &[Pi]) -> Alignment {
        let d = AlignmentData { coord_geom: from_pis(pis).unwrap(), ..Default::default() };
        Alignment::new(&d).unwrap()
    }

    fn pi(n: f64, e: f64, r: Option<f64>) -> Pi {
        Pi::new(Point::new(n, e), r)
    }

    /// North 500 m, then 45° to the right (`east` > 0) or left.
    fn one_curve(radius: f64, east: f64) -> Alignment {
        alignment(&[pi(0.0, 0.0, None), pi(500.0, 0.0, Some(radius)), pi(1000.0, 500.0 * east, None)])
    }

    #[test]
    fn relative_gradient_table() {
        close(max_relative_gradient(80.0), 0.50, 1e-12);
        close(max_relative_gradient(85.0), 0.485, 1e-12);
        close(max_relative_gradient(10.0), 0.80, 1e-12);
        close(max_relative_gradient(150.0), 0.35, 1e-12);
    }

    #[test]
    fn runoff_80kmh() {
        let s = SuperelevationSettings::default();
        close(runoff_length(&s, 6.0), 43.2, 1e-9);
    }

    /// Golden values from `tools/method5_check.py`'s `m5` (the Iowa DOT
    /// spreadsheet, AASHTO 2018), with the engine's f_max and running-speed
    /// tables.
    #[test]
    fn design_e_formula() {
        let s = SuperelevationSettings::default();
        // AASHTO Table 3-7: Rmin 252 m at 80 km/h, e 6%.
        close(min_radius(&s), 251.97, 0.01);
        close(design_e(&s, min_radius(&s)), 6.0, 1e-9);
        close(design_e(&s, 100.0), 6.0, 1e-9);
        for (speed, radius, e_max, want) in [
            (80.0, 500.0, 6.0, 4.786123),
            (80.0, 800.0, 6.0, 3.644025),
            (80.0, 1500.0, 6.0, 2.236873),
            (80.0, 2000.0, 6.0, 1.740524),
            (80.0, 2500.0, 6.0, 1.422597),
            (80.0, 1300.0, 6.0, 2.521485),
            (50.0, 400.0, 6.0, 3.259049),
            (30.0, 149.0, 6.0, 3.362816),
            (40.0, 100.0, 6.0, 5.169877),
            (110.0, 2000.0, 12.0, 3.154987),
            (120.0, 700.0, 8.0, 7.969760),
            (20.0, 40.0, 4.0, 2.992205),
        ] {
            let s = SuperelevationSettings { design_speed_kmh: speed, e_max, ..Default::default() };
            close(design_e(&s, radius), want, 1e-6);
        }
        // The running speed is the AASHTO metric table, interpolated.
        close(running_speed(80.0), 70.0, 1e-12);
        close(running_speed(85.0), 73.5, 1e-12);
        close(running_speed(10.0), 20.0, 1e-12);
        close(running_speed(150.0), 102.0, 1e-12);
        // A flat curve needs no superelevation: below 1.5% it stays NC.
        let a = alignment(&[pi(0.0, 0.0, None), pi(500.0, 0.0, Some(4000.0)), pi(1000.0, 50.0, None)]);
        assert!(design_e(&s, 4000.0) < NORMAL_CROWN_DESIGN_E);
        assert!(calculate(&a, &s).0.is_empty());
    }

    /// Method 5's two other bands: normal crown below 1.5%, reverse crown
    /// from 1.5 to 2.5% (the normal crown rate, with the full-super stations
    /// collapsed onto the reverse-crown ones), full super above.
    #[test]
    fn normal_and_reverse_crown_bands() {
        let s = SuperelevationSettings::default();
        // 80 km/h: R 2500 is 1.423% (NC), R 2000 is 1.741% (RC), R 1300 is
        // 2.521% (full super). Wide legs make room for the long radii.
        let nc = s.normal_crown;
        let curve = |radius: f64| alignment(&[pi(0.0, 0.0, None), pi(5000.0, 0.0, Some(radius)), pi(10000.0, 5000.0, None)]);
        assert!(calculate(&curve(2500.0), &s).0.is_empty(), "NC: no superelevation");
        let (cs, w) = calculate(&curve(2000.0), &s);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(cs.len(), 1);
        let c = &cs[0];
        close(c.e_design, nc, 1e-12);
        close(c.reverse_crown, c.begin_full_super, 1e-9);
        close(c.reverse_crown_out, c.end_full_super, 1e-9);
        let (l, r) = cross_slopes(&cs, &s, (c.start + c.end) / 2.0);
        close(l, nc, 1e-9);
        close(r, -nc, 1e-9);
        // The runout from -nc to +nc is the same length as before: w·n·nc/Δ.
        close(c.reverse_crown - c.level_crown, 14.4, 1e-9);
        close(c.begin_normal_crown, c.level_crown - 14.4, 1e-9);
        let (cs, w) = calculate(&curve(1300.0), &s);
        assert!(w.is_empty(), "{w:?}");
        close(cs[0].e_design, 2.521485, 1e-6);
        assert!(cs[0].begin_full_super < cs[0].end_full_super, "a full-super curve keeps its run");
    }

    #[test]
    fn simple_right_curve() {
        let s = SuperelevationSettings::default();
        let a = one_curve(200.0, 1.0);
        let (cs, w) = calculate(&a, &s);
        assert_eq!(cs.len(), 1);
        assert_eq!(w.len(), 1, "{w:?}"); // 200 m is below Rmin
        let c = &cs[0];
        assert_eq!(c.side, Side::Right);
        close(c.e_design, 6.0, 1e-12);
        let pc = 500.0 - 200.0 * (std::f64::consts::PI / 8.0).tan();
        let pt = pc + 200.0 * std::f64::consts::FRAC_PI_4;
        close(c.start, pc, 1e-6);
        close(c.end, pt, 1e-6);
        close(c.level_crown, pc - 28.8, 1e-6);
        close(c.begin_normal_crown, pc - 28.8 - 14.4, 1e-6);
        close(c.reverse_crown, pc - 14.4, 1e-6);
        close(c.begin_full_super, pc + 14.4, 1e-6);
        close(c.end_full_super, pt - 14.4, 1e-6);
        close(c.reverse_crown_out, pt + 14.4, 1e-6);
        close(c.level_crown_out, pt + 28.8, 1e-6);
        close(c.end_normal_crown, pt + 28.8 + 14.4, 1e-6);
        let st = [
            c.begin_normal_crown, c.level_crown, c.reverse_crown, c.begin_full_super,
            c.end_full_super, c.reverse_crown_out, c.level_crown_out, c.end_normal_crown,
        ];
        assert!(st.windows(2).all(|w| w[0] < w[1]));

        // Tangent, level crown, full super (outside = left on a right curve).
        assert_eq!(cross_slopes(&cs, &s, 100.0), (-2.0, -2.0));
        let (l, r) = cross_slopes(&cs, &s, c.level_crown);
        close(l, 0.0, 1e-9);
        close(r, -2.0, 1e-9);
        let (l, r) = cross_slopes(&cs, &s, (pc + pt) / 2.0);
        close(l, 6.0, 1e-9);
        close(r, -6.0, 1e-9);
        // Halfway from reverse crown to full super.
        let (l, r) = cross_slopes(&cs, &s, pc);
        close(l, 4.0, 1e-9);
        close(r, -4.0, 1e-9);
        assert_eq!(cross_slopes(&cs, &s, 950.0), (-2.0, -2.0));
    }

    #[test]
    fn left_curve_mirrors() {
        let s = SuperelevationSettings::default();
        let a = one_curve(400.0, -1.0);
        let (cs, w) = calculate(&a, &s);
        assert!(w.is_empty(), "{w:?}");
        let c = &cs[0];
        assert_eq!(c.side, Side::Left);
        assert!(c.e_design > 2.0 && c.e_design < 6.0);
        let (l, r) = cross_slopes(&cs, &s, (c.start + c.end) / 2.0);
        close(l, -c.e_design, 1e-9);
        close(r, c.e_design, 1e-9);
        let (l, r) = cross_slopes(&cs, &s, c.level_crown_out);
        close(l, -2.0, 1e-9);
        close(r, 0.0, 1e-9);
        // Runout is the same length whatever e is: w·n·nc/Δ.
        close(c.level_crown - c.begin_normal_crown, 14.4, 1e-9);
    }

    #[test]
    fn spiral_curve() {
        let s = SuperelevationSettings::default();
        let mut p = pi(500.0, 0.0, Some(300.0));
        p.spiral_in = 60.0;
        p.spiral_out = 60.0;
        let a = alignment(&[pi(0.0, 0.0, None), p, pi(1000.0, 500.0, None)]);
        let (cs, w) = calculate(&a, &s);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(cs.len(), 1);
        let c = &cs[0];
        let ts = a.station_to_internal(a.elements[1].sta_start());
        let st = a.station_to_internal(a.elements[3].sta_start()) + a.elements[3].length();
        close(c.start, ts, 1e-9);
        close(c.end, st, 1e-9);
        close(c.radius, 300.0, 1e-9);
        close(c.level_crown, ts, 1e-9);
        close(c.begin_full_super, ts + 60.0, 1e-9);
        close(c.end_full_super, st - 60.0, 1e-9);
        close(c.level_crown_out, st, 1e-9);
        close(c.reverse_crown, ts + 60.0 * 2.0 / c.e_design, 1e-9);
        close(c.begin_normal_crown, ts - 60.0 * 2.0 / c.e_design, 1e-9);
        let (l, r) = cross_slopes(&cs, &s, ts + 60.0);
        close(l, c.e_design, 1e-9);
        close(r, -c.e_design, 1e-9);
    }

    #[test]
    fn close_curves_warn() {
        let s = SuperelevationSettings::default();
        let a = alignment(&[
            pi(0.0, 0.0, None),
            pi(300.0, 0.0, Some(450.0)),
            pi(600.0, 300.0, Some(450.0)),
            pi(900.0, 300.0, None),
        ]);
        let (cs, w) = calculate(&a, &s);
        assert_eq!(cs.len(), 2);
        assert_eq!((cs[0].side, cs[1].side), (Side::Right, Side::Left));
        assert!(w.iter().any(|m| m.contains("overlap")), "{w:?}");
        assert!(cs[0].end_normal_crown <= cs[1].begin_normal_crown);
        for c in &cs {
            let st = [
                c.begin_normal_crown, c.level_crown, c.reverse_crown, c.begin_full_super,
                c.end_full_super, c.reverse_crown_out, c.level_crown_out, c.end_normal_crown,
            ];
            assert!(st.windows(2).all(|w| w[0] <= w[1]));
        }
        // Slopes are defined everywhere along the tangent between them.
        let mid = (cs[0].end + cs[1].start) / 2.0;
        let (l, r) = cross_slopes(&cs, &s, mid);
        assert!(l.is_finite() && r.is_finite());
    }

    #[test]
    fn settings_serde_defaults() {
        let s: SuperelevationSettings = serde_json::from_str(r#"{"design_speed_kmh": 100.0}"#).unwrap();
        assert_eq!(s.design_speed_kmh, 100.0);
        assert_eq!(s.lanes_rotated, 1);
        let c = calculate(&one_curve(400.0, 1.0), &s).0;
        let back: Vec<CurveSuper> = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn super_file_old_json_and_overrides() {
        // A settings-only file (as saved before overrides and the formula
        // marker) loads and saves unchanged, and has no marker.
        let old = serde_json::to_string(&SuperelevationSettings::default()).unwrap();
        let f: SuperFile = serde_json::from_str(&old).unwrap();
        assert_eq!((f.settings.clone(), f.overrides.len(), f.formula), (SuperelevationSettings::default(), 0, None));
        assert_eq!(serde_json::to_string(&f).unwrap(), old);
        // An empty object (all defaults) too.
        assert_eq!(serde_json::from_str::<SuperFile>("{}").unwrap().settings, SuperelevationSettings::default());
        // With overrides: settings + overrides, and back.
        let o = CurveOverride { curve_start: 500.0, stations: [None, None, None, Some(560.0), None, None, None, None], e_design: Some(5.5) };
        let g = SuperFile { settings: SuperelevationSettings { e_max: 8.0, ..Default::default() }, overrides: vec![o], formula: None, balance: false, plan: BalancePlan::default() };
        let j = serde_json::to_string(&g).unwrap();
        assert!(j.starts_with(r#"{"settings":{"#) && j.contains(r#""overrides":[{"curve_start":500.0"#), "{j}");
        assert_eq!(serde_json::from_str::<SuperFile>(&j).unwrap(), g);
        // The formula marker: written with no overrides, read back, and an
        // older build's file with no key still loads.
        let marked = SuperFile { formula: Some(SuperFormula::Method5), ..Default::default() };
        let j = serde_json::to_string(&marked).unwrap();
        assert!(j.starts_with(r#"{"settings":{"#) && j.contains(r#""formula":"method5""#), "{j}");
        assert_eq!(serde_json::from_str::<SuperFile>(&j).unwrap(), marked);
        let older = serde_json::from_str::<SuperFile>(r#"{"settings":{},"overrides":[]}"#).unwrap();
        assert_eq!(older.formula, None);
    }

    #[test]
    fn super_file_balance_switch_round_trips_and_old_files_load_off() {
        let off = SuperFile::default();
        assert!(!off.balance);
        assert!(!serde_json::to_string(&off).unwrap().contains("balance"));
        let on = SuperFile { balance: true, ..Default::default() };
        let j = serde_json::to_string(&on).unwrap();
        assert!(j.contains(r#""balance":true"#), "{j}");
        assert_eq!(serde_json::from_str::<SuperFile>(&j).unwrap(), on);
        let old = serde_json::from_str::<SuperFile>(r#"{"settings":{},"overrides":[],"formula":"method5"}"#).unwrap();
        assert!(!old.balance);
    }

    #[test]
    fn overrides_apply_clear_drop_and_order() {
        let a = one_curve(200.0, 1.0);
        let s = SuperelevationSettings::default();
        let (calc, base) = calculate(&a, &s);
        let c = calc[0].clone();
        let show = |x: f64| format!("{x:.3}");
        // Apply: BFS 5 m later, e 5.5.
        let mut o = CurveOverride { curve_start: c.start, ..Default::default() };
        o.stations[3] = Some(c.begin_full_super + 5.0);
        o.e_design = Some(5.5);
        let mut d = c.clone();
        apply_override(&mut d, &o, &show).unwrap();
        assert_eq!((d.begin_full_super, d.e_design, d.overridden[3], d.overridden[8], d.overridden[2]), (c.begin_full_super + 5.0, 5.5, true, true, false));
        assert_eq!(d.level_crown, c.level_crown, "other stations stay calculated");
        let f = SuperFile { settings: s.clone(), overrides: vec![o.clone()], formula: None, balance: false, plan: BalancePlan::default() };
        let (with, warnings) = calculate_file(&a, &f);
        assert_eq!(warnings, base, "no override warnings");
        assert_eq!(with[0], d);
        // From a table: changed cells become overrides, calculated values clear them.
        let row = |c: &CurveSuper| (c.stations(), c.e_design);
        assert_eq!(overrides_from_table(&calc, &[row(&d)]), [o.clone()]);
        assert!(overrides_from_table(&calc, &[row(&c)]).is_empty());
        let mut nearly = row(&c);
        nearly.0[0] += 0.0004;
        assert!(overrides_from_table(&calc, &[nearly]).is_empty(), "within 1 mm");
        // Out of order: BFS after EFS is refused, naming the stations.
        let mut bad = CurveOverride { curve_start: c.start, ..Default::default() };
        bad.stations[3] = Some(c.end_full_super + 1.0);
        let mut e = c.clone();
        let msg = apply_override(&mut e, &bad, &show).unwrap_err();
        assert!(msg.contains("end full super") && msg.contains("begin full super"), "{msg}");
        assert_eq!(e, c, "unchanged");
        // A curve that moved more than 0.5 m loses its override, with a warning.
        let moved = alignment(&[pi(0.0, 0.0, None), pi(520.0, 0.0, Some(200.0)), pi(1020.0, 500.0, None)]);
        let (m, warnings) = calculate_file(&moved, &f);
        assert!(!m[0].overridden.iter().any(|x| *x));
        assert_eq!(warnings.len(), base.len() + 1);
        assert!(warnings.last().unwrap().contains("no longer matches a curve; dropped"), "{warnings:?}");
    }

    /// A file written before Method 5 says once what the new formula
    /// changes; a marked file says nothing. A hand overridden rate is not a
    /// change, so a file whose curves are all overridden says nothing either.
    #[test]
    fn an_old_file_reports_what_method_5_changes() {
        let a = one_curve(400.0, 1.0);
        let s = SuperelevationSettings::default();
        let old = SuperFile { settings: s.clone(), overrides: Vec::new(), formula: None, balance: false, plan: BalancePlan::default() };
        let line = method5_changes(&a, &old).expect("the old formula gives another rate");
        assert!(line.contains("1 curve"), "{line}");
        assert!(line.contains("method") || line.contains("Method 5"), "{line}");
        // Once marked, there is nothing to say.
        let marked = SuperFile { formula: Some(SuperFormula::Method5), ..old.clone() };
        assert_eq!(method5_changes(&a, &marked), None);
        // A file whose only curve is overridden to the old formula's rate is
        // unchanged: overrides are applied on both sides.
        let (old_curves, _) = calculate_file_with(&a, &old, applied_e_before_method5);
        let mut o = CurveOverride { curve_start: old_curves[0].start, ..Default::default() };
        o.e_design = Some(old_curves[0].e_design);
        let overridden = SuperFile { settings: s, overrides: vec![o], formula: None, balance: false, plan: BalancePlan::default() };
        assert_eq!(method5_changes(&a, &overridden), None);
        // An alignment with no superelevated curve and an empty file: quiet.
        let flat = alignment(&[pi(0.0, 0.0, None), pi(5000.0, 0.0, Some(4000.0)), pi(10000.0, 5000.0, None)]);
        assert_eq!(method5_changes(&flat, &old), None);
    }

    /// The VB program's 50 standard superelevation tables (`Example Files/
    /// extract.zip`, outside the repo) match Method 5: NC rows read below
    /// 1.5%, RC rows 1.5 to 2.5%, and every numeric row is within 0.005% of
    /// the design e. Skipped when the archive is not on this machine. Only
    /// the 51 `.TXT` tables are read, into memory; nothing else in the
    /// archive is touched or run.
    #[test]
    fn the_fifty_standard_tables_match_method_5() {
        use crate::pkt::zip::Zip;
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../Example Files/extract.zip");
        if !path.is_file() {
            return;
        }
        let bytes = std::fs::read(&path).expect("the archive reads");
        let zip = Zip::new(&bytes).expect("the archive is a ZIP");
        let (mut tables, mut numeric, mut worst) = (0, 0, (0.0f64, String::new()));
        for name in zip.names() {
            let lower = name.to_lowercase();
            if !lower.contains("/tablas selevac/") || !lower.ends_with(".txt") {
                continue;
            }
            let base = name.rsplit('/').next().unwrap_or(name);
            let stem = &base[..base.len() - 4];
            let Some(rest) = stem.strip_prefix("TA-") else { continue };
            let Some((speed, e_max)) = rest.split_once('-') else { continue };
            // TA-030-04M is reference only: its e max is not two digits.
            if !e_max.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let (Ok(speed), Ok(e_max)) = (speed.parse::<f64>(), e_max.parse::<f64>()) else { continue };
            tables += 1;
            let settings = SuperelevationSettings { design_speed_kmh: speed, e_max, ..Default::default() };
            let text = String::from_utf8(zip.read(name).expect("the table reads")).expect("the table is UTF-8");
            for line in text.lines() {
                let mut parts = line.trim().split(',');
                let (Some(r), Some(value), None) = (parts.next(), parts.next(), parts.next()) else { continue };
                let Ok(radius) = r.trim().parse::<f64>() else { continue };
                let e = design_e(&settings, radius);
                match value.trim().to_ascii_lowercase().as_str() {
                    "nc" => assert!(e < NORMAL_CROWN_DESIGN_E, "{name} R {radius}: {e:.3}% should be NC"),
                    "rc" => assert!(
                        (NORMAL_CROWN_DESIGN_E..FULL_SUPER_DESIGN_E).contains(&e),
                        "{name} R {radius}: {e:.3}% should be RC"
                    ),
                    value => {
                        let Ok(want) = value.parse::<f64>() else { continue };
                        numeric += 1;
                        let gap = (e - want).abs();
                        if gap > worst.0 {
                            worst = (gap, format!("{name} R {radius}: {e:.4} vs {want}"));
                        }
                        assert!(gap <= 0.005, "{name} R {radius}: {e:.4} vs {want}");
                    }
                }
            }
        }
        assert_eq!(tables, 50, "the archive holds 50 standard tables");
        assert_eq!(numeric, 612, "the 50 tables hold 612 numeric rows");
        println!("50 standard tables: {numeric} numeric rows, worst gap {:.6}% at {}", worst.0, worst.1);
    }

    /// The balance bridge's two end-shape flags leave `calculate`'s output and
    /// a plain curve's JSON exactly as they were (and old files still read).
    #[test]
    fn calculate_output_and_plain_curve_json_are_unchanged() {
        let a = one_curve(400.0, 1.0);
        let s = SuperelevationSettings::default();
        let (cs, w) = calculate(&a, &s);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(cs.len(), 1);
        let c = &cs[0];
        // Method 5: R 400 at 80 km/h is full super, 5.324%.
        close(c.e_design, 5.324, 1e-3);
        close(c.begin_full_super - c.level_crown, runoff_length(&s, c.e_design), 1e-9);
        assert!(!c.direct_entry && !c.direct_exit);
        let json = serde_json::to_string(c).unwrap();
        assert!(!json.contains("direct_"), "{json}");
        let back: CurveSuper = serde_json::from_str(&json).unwrap();
        assert_eq!(serde_json::to_string(&back).unwrap(), json);
        // A curve saved before the flags existed reads as the plain shape.
        let old = r#"{"start":0.0,"end":10.0,"side":"Right","radius":400.0,"e_design":5.0,
            "begin_normal_crown":-20.0,"level_crown":-10.0,"reverse_crown":0.0,
            "begin_full_super":10.0,"end_full_super":20.0,"reverse_crown_out":30.0,
            "level_crown_out":40.0,"end_normal_crown":50.0}"#;
        let back: CurveSuper = serde_json::from_str(old).unwrap();
        assert!(!back.direct_entry && !back.direct_exit);
    }

    /// A direct-rotation row keeps its end shapes through a save and reload.
    /// The row is what carries them: `SuperFile` stores only the settings and
    /// overrides, and the rows are rebuilt from the alignment and balance.
    #[test]
    fn direct_flags_survive_save_and_reload() {
        let (cs, _) = calculate(&one_curve(400.0, 1.0), &SuperelevationSettings::default());
        let mut c = cs[0].clone();
        c.direct_entry = true;
        c.direct_exit = true;
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains("\"direct_entry\":true"), "{json}");
        assert!(json.contains("\"direct_exit\":true"), "{json}");
        let back: CurveSuper = serde_json::from_str(&json).unwrap();
        assert!(back.direct_entry && back.direct_exit);
        assert_eq!(back, c);
    }
}
