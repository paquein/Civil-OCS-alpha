// SPDX-License-Identifier: GPL-3.0-or-later
//! A minimal, read-only ZIP reader for `.pkt` files.
//!
//! A `.pkt` is a ZIP holding an `.xaml` workflow, a small `.atc` tool
//! definition and a compiled `.dll`. The importer reads the two XML entries
//! **into memory** and never touches the rest: the DLL is never decompressed
//! into the workspace, written to disk, loaded or run (composer plan, PKT
//! import; leader #1530 allows the `.atc`, which is plain data).
//!
//! Only what those entries need is supported: the central directory, stored
//! and deflated entries, no encryption and no ZIP64. Anything else is
//! refused with a message rather than guessed. Every read is capped, so a
//! malicious archive cannot make the importer allocate without bound.

use std::io::Read;

use flate2::read::DeflateDecoder;

use crate::{err, Result};

/// The most any one entry may unpack to. The XML parts of a PKT are tens of
/// kilobytes; this is generous and keeps a decompression bomb from growing
/// the process without bound.
pub(crate) const MAX_ENTRY_BYTES: usize = 16 * 1024 * 1024;

/// The most a whole `.pkt` may be. The real files are under 100 kB.
pub(crate) const MAX_FILE_BYTES: usize = 64 * 1024 * 1024;

const EOCD: u32 = 0x0605_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const LOCAL: u32 = 0x0403_4b50;

/// One entry of the central directory, with the bytes it was found in.
struct Entry {
    name: String,
    method: u16,
    compressed: usize,
    uncompressed: usize,
    local: usize,
}

/// The central directory of one ZIP file.
pub(crate) struct Zip<'a> {
    bytes: &'a [u8],
    entries: Vec<Entry>,
}

impl<'a> Zip<'a> {
    /// Read the central directory. A file that is not a ZIP, a ZIP64
    /// archive, a multi-disk archive, or an archive whose directory runs
    /// outside the file is refused.
    pub fn new(bytes: &'a [u8]) -> Result<Self> {
        if bytes.len() > MAX_FILE_BYTES {
            return err(format!("the file is {} bytes; the most a PKT may be is {MAX_FILE_BYTES}", bytes.len()));
        }
        if bytes.len() < 22 {
            return err("the file is too small to be a ZIP");
        }
        let eocd = find_eocd(bytes)?;
        let total = u16_at(bytes, eocd + 10)?;
        let disk = u16_at(bytes, eocd + 4)?;
        let cd_disk = u16_at(bytes, eocd + 6)?;
        let cd_size = u32_at(bytes, eocd + 12)? as usize;
        let cd_at = u32_at(bytes, eocd + 16)? as usize;
        if disk != 0 || cd_disk != 0 {
            return err("the PKT is a multi-disk ZIP, which is not supported");
        }
        if total == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_at == 0xFFFF_FFFF {
            return err("the PKT is a ZIP64 archive, which is not supported");
        }
        if cd_at.checked_add(cd_size).is_none_or(|end| end > bytes.len()) {
            return err("the PKT's central directory runs past the end of the file");
        }
        let mut entries = Vec::with_capacity(usize::from(total));
        let mut at = cd_at;
        for _ in 0..total {
            if u32_at(bytes, at)? != CENTRAL {
                return err("the PKT's central directory is damaged");
            }
            let flags = u16_at(bytes, at + 8)?;
            let method = u16_at(bytes, at + 10)?;
            let compressed = u32_at(bytes, at + 20)? as usize;
            let uncompressed = u32_at(bytes, at + 24)? as usize;
            let name_len = u16_at(bytes, at + 28)? as usize;
            let extra_len = u16_at(bytes, at + 30)? as usize;
            let comment_len = u16_at(bytes, at + 32)? as usize;
            let local = u32_at(bytes, at + 42)? as usize;
            let name_at = at + 46;
            let name_end = name_at.checked_add(name_len).ok_or_else(|| crate::Error("the PKT's central directory is damaged".into()))?;
            if name_end > bytes.len() {
                return err("the PKT's central directory runs past the end of the file");
            }
            let name = match std::str::from_utf8(&bytes[name_at..name_end]) {
                Ok(name) => name.to_owned(),
                Err(_) => return err("the PKT has an entry name that is not UTF-8"),
            };
            if flags & 0x0001 != 0 {
                return err(format!("the PKT entry '{name}' is encrypted, which is not supported"));
            }
            if compressed == 0xFFFF_FFFF || uncompressed == 0xFFFF_FFFF || local == 0xFFFF_FFFF {
                return err("the PKT is a ZIP64 archive, which is not supported");
            }
            entries.push(Entry { name, method, compressed, uncompressed, local });
            at = name_end
                .checked_add(extra_len)
                .and_then(|v| v.checked_add(comment_len))
                .ok_or_else(|| crate::Error("the PKT's central directory is damaged".into()))?;
            if at > bytes.len() {
                return err("the PKT's central directory runs past the end of the file");
            }
        }
        Ok(Self { bytes, entries })
    }

    /// Every entry's name, in the directory's order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|e| e.name.as_str())
    }

    /// The one entry whose name ends with `suffix`, ignoring case. A file
    /// with none or several is refused: the importer must not pick one.
    pub fn one_ending(&self, suffix: &str) -> Result<&str> {
        let want = suffix.to_lowercase();
        let hits: Vec<&str> = self.names().filter(|n| n.to_lowercase().ends_with(&want)).collect();
        match hits.as_slice() {
            [one] => Ok(one),
            [] => err(format!("the PKT holds no '{suffix}' entry")),
            many => err(format!("the PKT holds {} '{suffix}' entries: {}", many.len(), many.join(", "))),
        }
    }

    /// Read one entry into memory. Stored and deflated entries are
    /// supported; every other compression method, and an entry that unpacks
    /// past [`MAX_ENTRY_BYTES`] or to a different size than the directory
    /// says, is refused.
    pub fn read(&self, name: &str) -> Result<Vec<u8>> {
        let entry = self
            .entries
            .iter()
            .find(|e| e.name == name)
            .ok_or_else(|| crate::Error(format!("the PKT has no entry '{name}'")))?;
        if entry.uncompressed > MAX_ENTRY_BYTES {
            return err(format!(
                "the PKT entry '{name}' unpacks to {} bytes; the most is {MAX_ENTRY_BYTES}",
                entry.uncompressed
            ));
        }
        let head = entry.local;
        if u32_at(self.bytes, head)? != LOCAL {
            return err(format!("the PKT entry '{name}' has a damaged local header"));
        }
        let name_len = u16_at(self.bytes, head + 26)? as usize;
        let extra_len = u16_at(self.bytes, head + 28)? as usize;
        let data_at = head
            .checked_add(30)
            .and_then(|v| v.checked_add(name_len))
            .and_then(|v| v.checked_add(extra_len))
            .ok_or_else(|| crate::Error(format!("the PKT entry '{name}' has a damaged local header")))?;
        let data_end = data_at
            .checked_add(entry.compressed)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| crate::Error(format!("the PKT entry '{name}' runs past the end of the file")))?;
        let data = &self.bytes[data_at..data_end];
        let out = match entry.method {
            0 => data.to_vec(),
            8 => {
                let mut out = Vec::with_capacity(entry.uncompressed.min(MAX_ENTRY_BYTES));
                let mut decoder = DeflateDecoder::new(data).take((MAX_ENTRY_BYTES + 1) as u64);
                decoder
                    .read_to_end(&mut out)
                    .map_err(|e| crate::Error(format!("the PKT entry '{name}' does not decompress: {e}")))?;
                out
            }
            other => {
                return err(format!(
                    "the PKT entry '{name}' uses compression method {other}; only stored and deflated entries are supported"
                ))
            }
        };
        if out.len() > MAX_ENTRY_BYTES {
            return err(format!("the PKT entry '{name}' unpacks to more than {MAX_ENTRY_BYTES} bytes"));
        }
        if entry.uncompressed != 0 && out.len() != entry.uncompressed {
            return err(format!(
                "the PKT entry '{name}' unpacks to {} bytes but its directory says {}",
                out.len(),
                entry.uncompressed
            ));
        }
        Ok(out)
    }
}

/// The offset of the end-of-central-directory record. It sits at the end of
/// the file, after an optional comment of at most 65,535 bytes.
fn find_eocd(bytes: &[u8]) -> Result<usize> {
    let least = bytes.len().saturating_sub(22 + 65_535);
    let mut at = bytes.len() - 22;
    loop {
        if u32_at(bytes, at)? == EOCD {
            let comment = u16_at(bytes, at + 20)? as usize;
            if at + 22 + comment == bytes.len() {
                return Ok(at);
            }
        }
        if at == least {
            return err("the file is not a ZIP (no end-of-central-directory record)");
        }
        at -= 1;
    }
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u16> {
    let slice = bytes
        .get(at..at + 2)
        .ok_or_else(|| crate::Error("the PKT ends before its directory does".into()))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32> {
    let slice = bytes
        .get(at..at + 4)
        .ok_or_else(|| crate::Error("the PKT ends before its directory does".into()))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::zip;

    #[test]
    fn stored_and_deflated_entries_read_back() {
        let bytes = zip(&[("a.xaml", b"<hello/>", true), ("b.dll", b"MZ\x00\x01", false)]);
        let zip = Zip::new(&bytes).unwrap();
        assert_eq!(zip.one_ending(".xaml").unwrap(), "a.xaml");
        assert_eq!(zip.one_ending(".XAML").unwrap(), "a.xaml");
        assert_eq!(zip.read("a.xaml").unwrap(), b"<hello/>");
        assert_eq!(zip.read("b.dll").unwrap(), b"MZ\x00\x01");
    }

    #[test]
    fn finding_none_or_two_entries_is_refused() {
        let bytes = zip(&[("one.xaml", b"1", false), ("two.xaml", b"2", false)]);
        let zip = Zip::new(&bytes).unwrap();
        assert!(zip.one_ending(".atc").is_err());
        assert!(zip.one_ending(".xaml").is_err());
        assert!(zip.read("missing").is_err());
    }

    #[test]
    fn a_file_that_is_not_a_zip_is_refused() {
        assert!(Zip::new(b"not a zip at all, not even close").is_err());
        assert!(Zip::new(b"").is_err());
        assert!(Zip::new(&[0u8; 100]).is_err());
    }

    #[test]
    fn an_entry_that_unpacks_to_the_wrong_size_is_refused() {
        let mut bytes = zip(&[("big.xml", b"hello", false)]);
        // Cut the directory's compressed size by one: four bytes are then
        // read where the directory says the entry unpacks to five.
        let central = bytes.windows(4).position(|w| w == CENTRAL.to_le_bytes()).unwrap();
        bytes[central + 20] = 4;
        let zip = Zip::new(&bytes).unwrap();
        assert!(zip.read("big.xml").is_err());
    }
}
