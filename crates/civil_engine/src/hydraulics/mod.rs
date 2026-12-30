// SPDX-License-Identifier: GPL-3.0-or-later
//! Open-channel hydraulics (phase H1): the headless engine behind the
//! HCanales-style calculator (H2), HEC-RAS-style steady profiles on cross
//! sections (H3), pipe networks (H4) and culverts/weirs (H5).
//!
//! Not from Road. Formulas follow Chow, *Open-Channel Hydraulics* (1959),
//! Villón, *Hidráulica de canales* (HCanales), and the HEC-RAS Hydraulic
//! Reference Manual (conveyance subdivision, friction slope averages,
//! standard step, mixed regime). See `docs/hydraulics.md`.
//!
//! Units: SI by default ([`Units::si`]: g = 9.81 m/s², Manning k = 1).
//! [`Units::us`] (g = 32.2 ft/s², k = 1.49) exists so the tests can run
//! Chow's examples in their own units.
//!
//! Depths `y` are measured from the lowest point of a section (its
//! [`FlowSection::invert`]). An irregular section also answers by water
//! surface elevation ([`IrregularSection::props_at_ws`]).

pub mod calc;
pub mod catalog;
pub mod calc_out;
pub mod culvert;
pub mod design;
pub mod flow;
pub mod gvf;
pub mod interference;
pub mod interference_out;
pub mod pipecalc;
pub mod pipe_out;
pub mod pipenet;
pub mod rational;
pub mod river;
pub mod river_out;
pub mod sanitary;
pub mod section;
mod solve;
pub mod steady;
pub mod transition;
pub mod utility_view;
pub mod water;
pub mod water_out;
pub mod waternet;
pub mod weir;

pub use design::*;
pub use flow::*;
pub use gvf::*;
pub use section::*;
pub use steady::*;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_gvf;
#[cfg(test)]
mod tests_calc;
#[cfg(test)]
mod tests_river;
#[cfg(test)]
mod tests_pipes;
#[cfg(test)]
mod tests_h5;
#[cfg(test)]
mod tests_hunt;
#[cfg(test)]
mod tests_utility;
#[cfg(test)]
mod tests_water;
#[cfg(test)]
mod tests_interference;

/// Gravity and the Manning unit factor (`V = k/n · R^(2/3) · S^(1/2)`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Units {
    pub g: f64,
    pub kn: f64,
}

impl Units {
    /// SI: g = 9.81 m/s², k = 1.
    pub const fn si() -> Self {
        Units { g: 9.81, kn: 1.0 }
    }
    /// US customary: g = 32.2 ft/s², k = 1.49 (Chow's examples).
    pub const fn us() -> Self {
        Units { g: 32.2, kn: 1.49 }
    }
    /// SI with another gravity.
    pub const fn with_g(g: f64) -> Self {
        Units { g, kn: 1.0 }
    }
}

impl Default for Units {
    fn default() -> Self {
        Units::si()
    }
}

/// Why a hydraulic computation has no answer.
#[derive(Debug, Clone, PartialEq)]
pub enum HydError {
    /// Bad input (negative width, n <= 0, unsorted stations, ...).
    Invalid(String),
    /// A closed section cannot carry the flow in open-channel flow:
    /// `q_max` is its largest free-surface discharge (circular: at ~0.938 D).
    AboveCapacity { q_max: f64 },
    /// The equation has no root (e.g. energy below the minimum).
    NoSolution(String),
}

impl std::fmt::Display for HydError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HydError::Invalid(s) => write!(f, "invalid input: {s}"),
            HydError::AboveCapacity { q_max } => write!(
                f,
                "flow above the section's free-surface capacity ({q_max:.4})"
            ),
            HydError::NoSolution(s) => write!(f, "no solution: {s}"),
        }
    }
}

impl std::error::Error for HydError {}

pub type HydResult<T> = Result<T, HydError>;

pub(crate) fn invalid<T>(msg: impl Into<String>) -> HydResult<T> {
    Err(HydError::Invalid(msg.into()))
}
