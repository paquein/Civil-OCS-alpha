// SPDX-License-Identifier: LGPL-2.1-or-later
//! 2D point in Road's (northing, easting) frame.

use serde::de::{Deserializer, Error as _, SeqAccess, Visitor};
use serde::ser::{SerializeTuple, Serializer};
use serde::{Deserialize, Serialize};

/// A point as LandXML and Road store it: `n` is the first coordinate
/// (northing), `e` the second (easting). JSON form is `[n, e]`; a third
/// value (elevation) is accepted on input and dropped.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point {
    pub n: f64,
    pub e: f64,
}

impl Point {
    pub const fn new(n: f64, e: f64) -> Self {
        Self { n, e }
    }

    /// Point at `dist` from `self` along the frame angle `angle`.
    pub fn polar(self, angle: f64, dist: f64) -> Self {
        Self::new(self.n + dist * angle.cos(), self.e + dist * angle.sin())
    }

    /// Frame angle of the vector from `self` to `other` (`atan2(de, dn)`).
    pub fn angle_to(self, other: Self) -> f64 {
        (other.e - self.e).atan2(other.n - self.n)
    }

    pub fn distance(self, other: Self) -> f64 {
        (other.n - self.n).hypot(other.e - self.e)
    }
}

impl Serialize for Point {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut t = s.serialize_tuple(2)?;
        t.serialize_element(&self.n)?;
        t.serialize_element(&self.e)?;
        t.end()
    }
}

impl<'de> Deserialize<'de> for Point {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Point;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a list of 2 or 3 numbers")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Point, A::Error> {
                let n = seq.next_element()?.ok_or_else(|| A::Error::invalid_length(0, &self))?;
                let e = seq.next_element()?.ok_or_else(|| A::Error::invalid_length(1, &self))?;
                while seq.next_element::<f64>()?.is_some() {}
                Ok(Point { n, e })
            }
        }
        d.deserialize_seq(V)
    }
}
