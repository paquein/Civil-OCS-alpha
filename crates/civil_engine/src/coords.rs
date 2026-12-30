// SPDX-License-Identifier: LGPL-2.1-or-later
//! The project's coordinate system, as LandXML describes it. Kept and
//! passed on (import, export, `RD_COORDSYS`); coordinates are not
//! transformed between systems.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoordSystem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epsg_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ogc_wkt_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub horizontal_datum: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vertical_datum: Option<String>,
}

impl CoordSystem {
    /// Same system: same EPSG code if both have one, else same name.
    pub fn same_as(&self, o: &Self) -> bool {
        match (&self.epsg_code, &o.epsg_code) {
            (Some(a), Some(b)) => a.trim() == b.trim(),
            _ => self.name.is_some() && self.name == o.name,
        }
    }

    pub fn label(&self) -> String {
        match (&self.name, &self.epsg_code) {
            (Some(n), Some(e)) => format!("{n} (EPSG:{e})"),
            (Some(n), None) => n.clone(),
            (None, Some(e)) => format!("EPSG:{e}"),
            (None, None) => "unnamed".into(),
        }
    }
}
