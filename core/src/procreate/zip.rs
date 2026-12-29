//! Reads ZIP archives held in memory: stored and deflated entries, no ZIP64, no encryption.

use std::collections::HashMap;
use std::io::Read;

use flate2::read::DeflateDecoder;

use crate::error::{Error, Result, damaged};

const END_OF_DIRECTORY: &[u8] = b"PK\x05\x06";
const DIRECTORY_ENTRY: &[u8] = b"PK\x01\x02";
const LOCAL_ENTRY: &[u8] = b"PK\x03\x04";
const LONGEST_COMMENT: usize = u16::MAX as usize;

pub struct Archive {
    bytes: Vec<u8>,
    entries: HashMap<String, Entry>,
}

struct Entry {
    method: u16,
    packed: usize,
    unpacked: usize,
    offset: usize,
}

fn u16_at(bytes: &[u8], at: usize) -> Result<usize> {
    match bytes.get(at..at + 2) {
        Some(b) => Ok(u16::from_le_bytes([b[0], b[1]]) as usize),
        None => damaged("the archive ends early"),
    }
}

fn u32_at(bytes: &[u8], at: usize) -> Result<usize> {
    match bytes.get(at..at + 4) {
        Some(b) => Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize),
        None => damaged("the archive ends early"),
    }
}

impl Archive {
    pub fn open(bytes: Vec<u8>) -> Result<Self> {
        let tail = bytes.len().saturating_sub(LONGEST_COMMENT + 22);
        let Some(end) = bytes[tail..].windows(4).rposition(|w| w == END_OF_DIRECTORY) else {
            return damaged("this is not a ZIP archive, or its end is missing");
        };
        let end = tail + end;
        let count = u16_at(&bytes, end + 10)?;
        let mut at = u32_at(&bytes, end + 16)?;
        if count == u16::MAX as usize || at == u32::MAX as usize {
            return Err(Error::Unsupported("archives over 4 GB".into()));
        }
        let mut entries = HashMap::with_capacity(count);
        for _ in 0..count {
            if bytes.get(at..at + 4) != Some(DIRECTORY_ENTRY) {
                return damaged("the archive directory is broken");
            }
            let name_length = u16_at(&bytes, at + 28)?;
            let Some(name) = bytes.get(at + 46..at + 46 + name_length) else {
                return damaged("the archive ends early");
            };
            let entry = Entry {
                method: u16_at(&bytes, at + 10)? as u16,
                packed: u32_at(&bytes, at + 20)?,
                unpacked: u32_at(&bytes, at + 24)?,
                offset: u32_at(&bytes, at + 42)?,
            };
            entries.insert(String::from_utf8_lossy(name).into_owned(), entry);
            at += 46 + name_length + u16_at(&bytes, at + 30)? + u16_at(&bytes, at + 32)?;
        }
        Ok(Self { bytes, entries })
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    /// `limit` stops a small entry from unpacking into more memory than it can need.
    pub fn read(&self, name: &str, limit: usize) -> Result<Vec<u8>> {
        let Some(entry) = self.entries.get(name) else {
            return damaged(format!("{name} is missing"));
        };
        if entry.unpacked > limit {
            return damaged(format!("{name} is larger than it can be"));
        }
        if self.bytes.get(entry.offset..entry.offset + 4) != Some(LOCAL_ENTRY) {
            return damaged(format!("{name} is not where the directory says"));
        }
        let start = entry.offset + 30 + u16_at(&self.bytes, entry.offset + 26)? + u16_at(&self.bytes, entry.offset + 28)?;
        let Some(packed) = self.bytes.get(start..start + entry.packed) else {
            return damaged(format!("{name} ends early"));
        };
        let mut out = Vec::with_capacity(entry.unpacked);
        match entry.method {
            0 => out.extend_from_slice(packed),
            8 => {
                let read = DeflateDecoder::new(packed).take(entry.unpacked as u64 + 1).read_to_end(&mut out);
                if read.is_err() {
                    return damaged(format!("{name} cannot be unpacked"));
                }
            }
            other => return Err(Error::Unsupported(format!("ZIP method {other}"))),
        }
        if out.len() != entry.unpacked {
            return damaged(format!("{name} has the wrong length"));
        }
        Ok(out)
    }
}
