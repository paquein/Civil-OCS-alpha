// SPDX-License-Identifier: GPL-3.0-or-later
//! Gradually varied flow in a prismatic channel (Chow ch. 9-10).
//!
//! - Profile classes from the slope and the normal and critical depths:
//!   M1-M3 (mild, yn > yc), S1-S3 (steep, yn < yc), C1/C3 (critical),
//!   H2/H3 (horizontal), A2/A3 (adverse) (Chow §9-3).
//! - Direct step: depths are given, the distance between two of them is
//!   `Δx = (E2 − E1) / (S0 − S̄f)` (Chow §10-2).
//! - Standard step: stations are given; each depth solves the energy
//!   equation. [`PrismaticReach::profile`] builds the cross-section list
//!   and runs the general [`standard_step`] solver, upstream from a
//!   subcritical control and downstream from a supercritical one.
//!
//! Stations increase downstream; the bed falls by S0 per unit station.

use super::flow::{critical_depth, energy_of, friction_slope, froude_of, normal_depth, velocity};
use super::section::{FlowSection, Section};
use super::steady::{standard_step, Boundary, FlowRegime, FrictionAverage, SteadyRun, XsNode};
use super::{invalid, HydError, HydResult, Units};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlopeClass {
    Mild,
    Steep,
    Critical,
    Horizontal,
    Adverse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileType {
    M1,
    M2,
    M3,
    S1,
    S2,
    S3,
    C1,
    C3,
    H2,
    H3,
    A2,
    A3,
    /// The depth is the normal depth.
    Uniform,
    /// The depth is the critical depth.
    CriticalDepth,
}

/// Relative tolerance for "equal" depths in classification.
const EQ_TOL: f64 = 1e-6;

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= EQ_TOL * b.abs().max(1e-9)
}

/// Slope class from S0 and the depths (`yn` is `None` for S0 <= 0).
pub fn slope_class(s0: f64, yn: Option<f64>, yc: f64) -> SlopeClass {
    if s0 < 0.0 {
        return SlopeClass::Adverse;
    }
    match yn {
        None => SlopeClass::Horizontal,
        Some(_) if s0 == 0.0 => SlopeClass::Horizontal,
        Some(yn) if (yn - yc).abs() <= 1e-4 * yc => SlopeClass::Critical,
        Some(yn) if yn > yc => SlopeClass::Mild,
        Some(_) => SlopeClass::Steep,
    }
}

/// Profile type of depth `y`.
pub fn classify_profile(s0: f64, yn: Option<f64>, yc: f64, y: f64) -> ProfileType {
    use ProfileType::*;
    let class = slope_class(s0, yn, yc);
    if let (Some(yn), true) = (yn, s0 > 0.0) {
        if near(y, yn) {
            return Uniform;
        }
    }
    if near(y, yc) {
        return CriticalDepth;
    }
    match class {
        SlopeClass::Mild => {
            let yn = yn.unwrap_or(yc);
            if y > yn {
                M1
            } else if y > yc {
                M2
            } else {
                M3
            }
        }
        SlopeClass::Steep => {
            let yn = yn.unwrap_or(yc);
            if y > yc {
                S1
            } else if y > yn {
                S2
            } else {
                S3
            }
        }
        SlopeClass::Critical => {
            if y > yc {
                C1
            } else {
                C3
            }
        }
        SlopeClass::Horizontal => {
            if y > yc {
                H2
            } else {
                H3
            }
        }
        SlopeClass::Adverse => {
            if y > yc {
                A2
            } else {
                A3
            }
        }
    }
}

/// One computed point of a water surface profile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProfilePoint {
    pub station: f64,
    pub depth: f64,
    pub bed: f64,
    pub ws: f64,
    /// Specific energy y + αV²/2g.
    pub energy: f64,
    pub egl: f64,
    pub velocity: f64,
    pub froude: f64,
    pub friction_slope: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Upstream,
    Downstream,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GvfProfile {
    pub kind: ProfileType,
    pub slope: SlopeClass,
    pub direction: Direction,
    /// Ascending station.
    pub points: Vec<ProfilePoint>,
    /// Some section had no root on the regime's branch and took critical
    /// depth (the profile ran into critical depth: a jump or a fall).
    pub reached_critical: bool,
}

/// A prismatic channel carrying a constant flow.
#[derive(Debug, Clone)]
pub struct PrismaticReach {
    /// Any section; [`PrismaticReach::profile`] copies it to every station.
    pub section: Section,
    pub q: f64,
    pub s0: f64,
    /// Bed elevation at station 0.
    pub datum: f64,
    pub friction: FrictionAverage,
    pub units: Units,
}

impl PrismaticReach {
    pub fn new(section: Section, q: f64, s0: f64) -> Self {
        PrismaticReach {
            section,
            q,
            s0,
            datum: 0.0,
            friction: FrictionAverage::default(),
            units: Units::si(),
        }
    }

    pub fn bed(&self, station: f64) -> f64 {
        self.datum - self.s0 * station
    }

    /// Lowest normal depth, `None` on horizontal and adverse slopes.
    pub fn normal_depth(&self) -> HydResult<Option<f64>> {
        if self.s0 <= 0.0 {
            return Ok(None);
        }
        Ok(Some(normal_depth(&self.section, self.q, self.s0, &self.units)?.depth()))
    }

    pub fn critical_depth(&self) -> HydResult<f64> {
        critical_depth(&self.section, self.q, &self.units)
    }

    pub fn classify(&self, y: f64) -> HydResult<(SlopeClass, ProfileType)> {
        let yn = self.normal_depth()?;
        let yc = self.critical_depth()?;
        Ok((slope_class(self.s0, yn, yc), classify_profile(self.s0, yn, yc, y)))
    }

    fn point(&self, station: f64, y: f64) -> ProfilePoint {
        let u = &self.units;
        let p = self.section.props(y, u);
        let bed = self.bed(station);
        let e = energy_of(&p, self.q, u);
        ProfilePoint {
            station,
            depth: y,
            bed,
            ws: bed + y,
            energy: e,
            egl: bed + e,
            velocity: velocity(&p, self.q),
            froude: froude_of(&p, self.q, u),
            friction_slope: friction_slope(&p, self.q),
        }
    }

    /// Direct step from `y_start` at `station_start` to `y_end` in `steps`
    /// equal depth increments. Both depths must lie on the same side of
    /// critical and of normal depth. Points come in computation order.
    pub fn direct_step(&self, y_start: f64, y_end: f64, steps: usize, station_start: f64) -> HydResult<Vec<ProfilePoint>> {
        if !(y_start > 0.0 && y_end > 0.0) || steps == 0 || y_start == y_end {
            return invalid("direct step needs two different positive depths and at least one step");
        }
        let yc = self.critical_depth()?;
        if (y_start - yc) * (y_end - yc) < 0.0 {
            return invalid("direct step cannot cross critical depth");
        }
        if let Some(yn) = self.normal_depth()? {
            if (y_start - yn) * (y_end - yn) <= 0.0 {
                return invalid("direct step cannot reach or cross normal depth");
            }
        }
        let u = &self.units;
        let mut out = vec![self.point(station_start, y_start)];
        let mut x = station_start;
        let mut p1 = self.section.props(y_start, u);
        for i in 1..=steps {
            let y2 = y_start + (y_end - y_start) * i as f64 / steps as f64;
            let p2 = self.section.props(y2, u);
            let sf = self.friction.average(self.q, p1.conveyance, self.q, p2.conveyance);
            let de = energy_of(&p2, self.q, u) - energy_of(&p1, self.q, u);
            let denom = self.s0 - sf;
            if denom.abs() < 1e-15 {
                return Err(HydError::NoSolution("S0 equals the friction slope in a step".into()));
            }
            x += de / denom;
            out.push(self.point(x, y2));
            p1 = p2;
        }
        Ok(out)
    }

    /// Standard-step profile from a control depth at `station`, over
    /// `length` in steps of `dx`, upstream for a subcritical control and
    /// downstream for a supercritical one (a control at critical depth
    /// goes upstream unless the slope is steep).
    pub fn profile(&self, station: f64, y_control: f64, length: f64, dx: f64) -> HydResult<GvfProfile> {
        if !(y_control > 0.0 && length > 0.0 && dx > 0.0) {
            return invalid("control depth, length and step must be positive");
        }
        let (slope, kind) = self.classify(y_control)?;
        let yc = self.critical_depth()?;
        let up = if near(y_control, yc) {
            slope != SlopeClass::Steep
        } else {
            y_control > yc
        };
        let steps = (length / dx - 1e-9).ceil().max(1.0) as usize;
        let sign = if up { -1.0 } else { 1.0 };
        let mut stations: Vec<f64> = (0..=steps)
            .map(|k| station + sign * (k as f64 * dx).min(length))
            .collect();
        stations.sort_by(|a, b| a.total_cmp(b));
        let sec = self.section.clone();
        let nodes: Vec<XsNode> = stations
            .iter()
            .enumerate()
            .map(|(i, &x)| {
                let next = stations.get(i + 1).map_or(0.0, |&nx| nx - x);
                let mut nd = XsNode::new(x, sec.clone(), self.bed(x), self.q, next);
                nd.contraction = 0.0;
                nd.expansion = 0.0;
                nd
            })
            .collect();
        // The nodes' lowest point is the bed plus the section's own invert:
        // 0 for a prismatic shape, the real ground elevation for an
        // irregular one (a sampled cross section at 575 m was refused as
        // "known water surface is below the section's lowest point").
        let ws = self.bed(station) + sec.invert() + y_control;
        let run = SteadyRun {
            nodes,
            regime: if up { FlowRegime::Subcritical } else { FlowRegime::Supercritical },
            upstream: (!up).then_some(Boundary::KnownWs(ws)),
            downstream: up.then_some(Boundary::KnownWs(ws)),
            friction: self.friction,
            units: self.units,
        };
        let res = standard_step(&run)?;
        let reached_critical = res.nodes.iter().any(|n| n.defaulted_to_critical);
        let points = res.nodes.iter().map(|n| self.point(n.station, n.depth)).collect();
        Ok(GvfProfile {
            kind,
            slope,
            direction: if up { Direction::Upstream } else { Direction::Downstream },
            points,
            reached_critical,
        })
    }
}
