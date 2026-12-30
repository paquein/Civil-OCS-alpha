// SPDX-License-Identifier: GPL-3.0-or-later
//! Base design profile generator. From an existing-ground profile it
//! builds a finished-grade profile of tangents: the fewest that drain to
//! the catch basins, as close to the ground as that allows.
//!
//! **The method is the user's own design style (2026-12-01), in `fit`**,
//! not the Python's. Priority order when the rules conflict:
//! 1. water flow: catch basins are the only design low points, and the
//!    fill that takes has no cap;
//! 2. grades: never flatter than the 0.35 % floor or steeper than the max;
//! 3. the first and last PVI are on the ground;
//! 4. fewest PVIs and long tangents, then closest to the ground; a short
//!    steep ground step is bridged, never followed;
//! 5. back of walk at or below the existing 1 m BOW profile.
//!
//! `run` (`run_design`) chains it: `input` (types, file parsing, spike
//! filter, catch basin merge), `fit` (`fit_profile`), `validate`
//! (`evaluate_bow`, `validate_design`), and writes the review text and
//! the design file. `check` (`check_design`) is the designer backwards: a
//! finished profile judged by the same rules. How far a profile is from
//! the ground is information there, not an issue (the fit above does not
//! design to the Python spec's 55 / 75 mm), and both the review and the
//! check say how many low points sit at catch basins.
//!
//! **The Python's stages stay as its port** (`profile_designer.py`, the
//! oracle; golden values from `tools/profile_design_dump.py`), each in
//! its own file and no longer part of `run_design`: `design` (anchors +
//! `design_profile`, the greedy sleeve fit), `simplify`
//! (`simplify_design`), `repair` (`repair_grades`), `tune`
//! (`tune_catch_basins`), `flow` (`enforce_flow_to_cbs`) and `declutter`
//! (`declutter`, not in the Python: collinear and crowded PVIs, which
//! `check` uses). Their floating-point steps follow the Python in the
//! same order so results match it to the last bits; stations are compared
//! exactly where the Python uses them as dict/set keys. Their known
//! departures from the Python, each for a bug its author listed in
//! `ponding_criteria_resolved.md` ("Bugs found in the greedy fit"): the
//! chain merge in `design::merge_chain` (micro-PVI clustering), the
//! `declutter` pass, `input::drop_station_spikes` (sub-centimetre survey
//! spikes), `sanity_check_ground` warning instead of refusing (user,
//! #2226), `repair::repair_grades_relaxed` and `flow::enforce_flow_split`
//! (user, 2026-11-30).

mod check;
mod declutter;
mod design;
mod fit;
mod flow;
mod input;
mod repair;
mod run;
mod simplify;
mod tune;
mod validate;

pub use check::*;
pub use declutter::*;
pub use design::*;
pub use fit::*;
pub use flow::*;
pub use input::*;
pub use repair::*;
pub use run::*;
pub use simplify::*;
pub use tune::*;
pub use validate::*;
