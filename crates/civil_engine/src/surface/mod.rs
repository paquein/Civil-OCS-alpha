// SPDX-License-Identifier: LGPL-2.1-or-later
//! TIN surfaces: Delaunay triangulation of points with elevations, Road's
//! edge-length and angle filters, elevation at a point, contours and the
//! outer boundary. Road builds its terrain with scipy's Delaunay (the
//! oracle for the tests); we use the `spade` crate, which also does
//! constrained triangulation for breaklines.
//! Ported from Road `freecad/road/objects/terrain.py` and
//! `functions/terrain_functions.py` (© Hakan Seven).
//!
//! Difference from Road: Road computes the filtered triangle list and then
//! keeps every triangle, so its `MaxLength` and `MaxAngle` have no effect.
//! Here they remove triangles, like Civil 3D's maximum triangle length.

use serde::{Deserialize, Serialize};
use spade::{ConstrainedDelaunayTriangulation, Point2, Triangulation};

use crate::{err, Point, Result};

mod tin;
mod data;
mod analysis;
mod boundary;
mod contours;
mod tin_edit;
mod sample;
mod volume;
mod create_points;
mod natural;
mod kriging;
mod flat;
mod lines;
mod watershed;
mod water_drop;
mod objects;
mod dem;
mod grid;
mod depth_labels;

pub use tin::*;
pub use data::*;
pub use analysis::*;
pub use boundary::*;
pub use contours::*;
pub use sample::*;
pub use volume::*;
pub use create_points::*;
pub use natural::*;
pub use kriging::*;
pub use flat::*;
pub use lines::*;
pub use watershed::*;
pub use water_drop::*;
pub use objects::*;
pub use dem::*;
pub use grid::*;
pub use depth_labels::*;

/// Road's defaults: 500 m and 180° (no filtering).
pub const DEFAULT_MAX_LENGTH: f64 = 500.0;
pub const DEFAULT_MAX_ANGLE: f64 = 180.0;

/// FreeCAD's `LaplaceSmoothing` default step (Road's Smooth Terrain).
pub const SMOOTH_LAMBDA: f64 = 0.6307;
/// Upper limit for smoothing passes.
pub const MAX_SMOOTH_ITERATIONS: u32 = 100;
