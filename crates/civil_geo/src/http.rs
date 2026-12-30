// SPDX-License-Identifier: GPL-3.0-or-later
//! HTTP range requests with `ureq` (blocking, rustls). Nothing here runs
//! in tests; [`crate::source::MemorySource`] stands in for it.

use crate::source::RangeSource;
use std::io;
use std::time::Duration;

/// A URL read by HTTP `Range` requests. The server must answer `206
/// Partial Content` (every object store and web server does for static
/// files); a `200` with the whole body is accepted but slow.
pub struct HttpSource {
    url: String,
    agent: ureq::Agent,
    /// The most bytes one request may return (a guard against a server
    /// ignoring the range on a huge file).
    pub max_response: u64,
}

impl HttpSource {
    pub fn new(url: &str) -> Self {
        Self::with_timeout(url, Duration::from_secs(60))
    }

    pub fn with_timeout(url: &str, timeout: Duration) -> Self {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(timeout))
            .user_agent("civil-ocs/0.1 (civil_geo)")
            .build();
        HttpSource { url: url.to_string(), agent: ureq::Agent::new_with_config(config), max_response: 256 * 1024 * 1024 }
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// `GET` the whole resource (small files such as STAC JSON or a PNG
    /// tile). Errors name the URL and status.
    pub fn get_all(agent: &ureq::Agent, url: &str, max: u64) -> io::Result<Vec<u8>> {
        let mut resp = agent.get(url).call().map_err(|e| io::Error::other(format!("{url}: {e}")))?;
        let status = resp.status().as_u16();
        if status != 200 {
            return Err(io::Error::other(format!("{url}: HTTP {status}")));
        }
        resp.body_mut().with_config().limit(max).read_to_vec().map_err(|e| io::Error::other(format!("{url}: {e}")))
    }

    /// A plain agent for one-off requests ([`HttpSource::get_all`]).
    pub fn agent(timeout: Duration) -> ureq::Agent {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(timeout))
            .user_agent("civil-ocs/0.1 (civil_geo)")
            .build();
        ureq::Agent::new_with_config(config)
    }
}

impl RangeSource for HttpSource {
    fn read_range(&mut self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        if len == 0 {
            return Ok(Vec::new());
        }
        let end = offset + len as u64 - 1;
        let mut resp = self
            .agent
            .get(&self.url)
            .header("Range", &format!("bytes={offset}-{end}"))
            .call()
            .map_err(|e| io::Error::other(format!("{}: {e}", self.url)))?;
        match resp.status().as_u16() {
            206 => resp
                .body_mut()
                .with_config()
                .limit(self.max_response)
                .read_to_vec()
                .map_err(|e| io::Error::other(format!("{}: {e}", self.url))),
            // Whole body: the server ignores ranges. Cut out what was asked.
            200 => {
                let all = resp
                    .body_mut()
                    .with_config()
                    .limit(self.max_response)
                    .read_to_vec()
                    .map_err(|e| io::Error::other(format!("{}: {e}", self.url)))?;
                let start = (offset as usize).min(all.len());
                let stop = start.saturating_add(len).min(all.len());
                Ok(all[start..stop].to_vec())
            }
            // Range not satisfiable: past the end.
            416 => Ok(Vec::new()),
            s => Err(io::Error::other(format!("{}: HTTP {s} for bytes {offset}-{end}", self.url))),
        }
    }

    fn describe(&self) -> String {
        self.url.clone()
    }
}
