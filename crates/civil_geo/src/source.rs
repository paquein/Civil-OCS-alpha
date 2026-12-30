// SPDX-License-Identifier: GPL-3.0-or-later
//! Where a GeoTIFF's bytes come from.
//!
//! The `tiff` decoder wants `Read + Seek`. A local file gives that
//! directly. A Cloud Optimized GeoTIFF on a server is read through
//! [`RangeSource`] (one HTTP range request per call) behind
//! [`CachedReader`], which keeps fetched blocks and so turns the decoder's
//! many small reads into few requests. [`TiffSource::prefetch`] lets the
//! GeoTIFF reader fetch exactly the tiles a window needs in as few
//! requests as possible before decoding them.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom};

/// Random access to a byte source by range. Tests use [`MemorySource`];
/// the real one is [`crate::http::HttpSource`].
pub trait RangeSource {
    /// Bytes `offset..offset + len`. Fewer come back only at the end of
    /// the source; an empty vector means `offset` is at or past the end.
    fn read_range(&mut self, offset: u64, len: usize) -> io::Result<Vec<u8>>;

    /// For error messages: the URL or path.
    fn describe(&self) -> String;
}

/// Bytes in memory, counting the requests made of them (for tests).
#[derive(Debug, Clone, Default)]
pub struct MemorySource {
    pub bytes: Vec<u8>,
    /// Every `(offset, len)` asked for, in order.
    pub requests: Vec<(u64, usize)>,
}

impl MemorySource {
    pub fn new(bytes: Vec<u8>) -> Self {
        MemorySource { bytes, requests: Vec::new() }
    }

    /// Bytes fetched over all requests.
    pub fn bytes_fetched(&self) -> usize {
        self.requests.iter().map(|r| r.1).sum()
    }
}

impl RangeSource for MemorySource {
    fn read_range(&mut self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        self.requests.push((offset, len));
        let start = (offset as usize).min(self.bytes.len());
        let end = start.saturating_add(len).min(self.bytes.len());
        Ok(self.bytes[start..end].to_vec())
    }

    fn describe(&self) -> String {
        format!("{} bytes in memory", self.bytes.len())
    }
}

/// `Read + Seek` for the TIFF decoder, plus a hint to fetch byte ranges
/// ahead of time. Local and in-memory sources ignore the hint.
pub trait TiffSource: Read + Seek {
    /// `(offset, len)` ranges that are about to be read.
    fn prefetch(&mut self, _ranges: &[(u64, u64)]) -> io::Result<()> {
        Ok(())
    }

    fn describe(&self) -> String {
        "reader".into()
    }
}

impl TiffSource for File {}
impl TiffSource for BufReader<File> {}
impl TiffSource for Cursor<Vec<u8>> {}
impl TiffSource for Cursor<&[u8]> {}

/// Default block size of a [`CachedReader`]: 64 KiB keeps a COG header
/// (usually under that) to one request.
pub const DEFAULT_BLOCK_SIZE: usize = 64 * 1024;
/// Gaps between wanted ranges smaller than this are fetched along rather
/// than split into two requests.
pub const MERGE_GAP: u64 = 128 * 1024;

/// A [`RangeSource`] made `Read + Seek` through a block cache.
pub struct CachedReader<S: RangeSource> {
    src: S,
    block: usize,
    blocks: BTreeMap<u64, Vec<u8>>,
    pos: u64,
    /// Known total length, once a short read showed the end.
    len: Option<u64>,
}

impl<S: RangeSource> CachedReader<S> {
    pub fn new(src: S) -> Self {
        Self::with_block_size(src, DEFAULT_BLOCK_SIZE)
    }

    pub fn with_block_size(src: S, block: usize) -> Self {
        CachedReader { src, block: block.max(1), blocks: BTreeMap::new(), pos: 0, len: None }
    }

    pub fn source(&self) -> &S {
        &self.src
    }

    pub fn source_mut(&mut self) -> &mut S {
        &mut self.src
    }

    /// Bytes held in the cache.
    pub fn cached_bytes(&self) -> usize {
        self.blocks.values().map(Vec::len).sum()
    }

    /// Fetch blocks `first..=last` (block indices) that are not cached,
    /// each run of missing blocks in one request.
    fn fetch_blocks(&mut self, first: u64, last: u64) -> io::Result<()> {
        let mut i = first;
        while i <= last {
            if self.blocks.contains_key(&i) {
                i += 1;
                continue;
            }
            let run_start = i;
            while i <= last && !self.blocks.contains_key(&i) {
                i += 1;
            }
            let run_end = i; // exclusive
            if let Some(len) = self.len {
                if run_start * self.block as u64 >= len {
                    break;
                }
            }
            let offset = run_start * self.block as u64;
            let want = ((run_end - run_start) as usize).saturating_mul(self.block);
            let got = self.src.read_range(offset, want)?;
            if got.len() < want {
                self.len = Some(offset + got.len() as u64);
            }
            for (k, chunk) in got.chunks(self.block).enumerate() {
                self.blocks.insert(run_start + k as u64, chunk.to_vec());
            }
            if got.len() < want {
                break;
            }
        }
        Ok(())
    }

    fn block_of(&self, offset: u64) -> u64 {
        offset / self.block as u64
    }
}

impl<S: RangeSource> Read for CachedReader<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if let Some(len) = self.len {
            if self.pos >= len {
                return Ok(0);
            }
        }
        let end = self.pos + buf.len() as u64;
        let (first, last) = (self.block_of(self.pos), self.block_of(end - 1));
        self.fetch_blocks(first, last)?;
        let mut done = 0;
        let mut pos = self.pos;
        while done < buf.len() {
            let b = self.block_of(pos);
            let Some(block) = self.blocks.get(&b) else { break };
            let within = (pos - b * self.block as u64) as usize;
            if within >= block.len() {
                break;
            }
            let n = (block.len() - within).min(buf.len() - done);
            buf[done..done + n].copy_from_slice(&block[within..within + n]);
            done += n;
            pos += n as u64;
        }
        self.pos = pos;
        Ok(done)
    }
}

impl<S: RangeSource> Seek for CachedReader<S> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let new = match pos {
            SeekFrom::Start(p) => p as i128,
            SeekFrom::Current(d) => self.pos as i128 + d as i128,
            SeekFrom::End(d) => {
                let len = match self.len {
                    Some(l) => l,
                    None => return Err(io::Error::new(io::ErrorKind::Unsupported, "length of a range source is unknown")),
                };
                len as i128 + d as i128
            }
        };
        if new < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before start"));
        }
        self.pos = new as u64;
        Ok(self.pos)
    }
}

impl<S: RangeSource> TiffSource for CachedReader<S> {
    /// Fetch the blocks covering each range, merging ranges closer than
    /// [`MERGE_GAP`] into one request.
    fn prefetch(&mut self, ranges: &[(u64, u64)]) -> io::Result<()> {
        let mut spans: Vec<(u64, u64)> = ranges
            .iter()
            .filter(|r| r.1 > 0)
            .map(|&(off, len)| (self.block_of(off), self.block_of(off + len - 1)))
            .collect();
        spans.sort_unstable();
        let gap_blocks = MERGE_GAP / self.block as u64;
        let mut merged: Vec<(u64, u64)> = Vec::new();
        for (a, b) in spans {
            match merged.last_mut() {
                Some(last) if a <= last.1 + 1 + gap_blocks => last.1 = last.1.max(b),
                _ => merged.push((a, b)),
            }
        }
        for (a, b) in merged {
            self.fetch_blocks(a, b)?;
        }
        Ok(())
    }

    fn describe(&self) -> String {
        self.src.describe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn reads_through_blocks_and_caches() {
        let data = bytes(1000);
        let mut r = CachedReader::with_block_size(MemorySource::new(data.clone()), 100);
        let mut buf = [0u8; 150];
        r.seek(SeekFrom::Start(250)).unwrap();
        r.read_exact(&mut buf).unwrap();
        assert_eq!(&buf[..], &data[250..400]);
        // One request for the run of two blocks.
        assert_eq!(r.source().requests, vec![(200, 200)]);
        // Re-reading inside those blocks makes no request.
        r.seek(SeekFrom::Start(300)).unwrap();
        r.read_exact(&mut buf[..50]).unwrap();
        assert_eq!(r.source().requests.len(), 1);
        // A read spanning a cached and an uncached block fetches only the missing one.
        r.seek(SeekFrom::Start(390)).unwrap();
        r.read_exact(&mut buf[..20]).unwrap();
        assert_eq!(&buf[..20], &data[390..410]);
        assert_eq!(r.source().requests, vec![(200, 200), (400, 100)]);
    }

    #[test]
    fn end_of_source() {
        let data = bytes(250);
        let mut r = CachedReader::with_block_size(MemorySource::new(data.clone()), 100);
        r.seek(SeekFrom::Start(230)).unwrap();
        let mut buf = vec![0u8; 100];
        let n = r.read(&mut buf).unwrap();
        assert_eq!(n, 20);
        assert_eq!(&buf[..20], &data[230..]);
        assert_eq!(r.read(&mut buf).unwrap(), 0);
        assert_eq!(r.seek(SeekFrom::End(-10)).unwrap(), 240);
        r.seek(SeekFrom::Start(1000)).unwrap();
        assert_eq!(r.read(&mut buf).unwrap(), 0);
    }

    #[test]
    fn prefetch_merges_near_ranges() {
        let data = bytes(2_000_000);
        let mut r = CachedReader::with_block_size(MemorySource::new(data.clone()), 1000);
        // Two tiles 10 KiB apart (under MERGE_GAP) and one far away.
        r.prefetch(&[(5000, 2000), (17_000, 500), (1_500_000, 10)]).unwrap();
        assert_eq!(r.source().requests, vec![(5000, 13_000), (1_500_000, 1000)]);
        r.seek(SeekFrom::Start(17_100)).unwrap();
        let mut b = [0u8; 4];
        r.read_exact(&mut b).unwrap();
        assert_eq!(&b, &data[17_100..17_104]);
        assert_eq!(r.source().requests.len(), 2);
        assert_eq!(r.cached_bytes(), 14_000);
    }
}
