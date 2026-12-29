//! Reads ZIP archives held in memory, and writes new ones entry by entry.

use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom, Write};

use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};

use crate::error::{Error, Result, damaged};

const LOCAL_ENTRY: &[u8; 4] = b"PK\x03\x04";
const LISTED_ENTRY: &[u8; 4] = b"PK\x01\x02";
const END: &[u8; 4] = b"PK\x05\x06";
const LARGE_END: &[u8; 4] = b"PK\x06\x06";
const LARGE_END_PLACE: &[u8; 4] = b"PK\x06\x07";
const STORED: u16 = 0;
const DEFLATED: u16 = 8;
const VERSION_NEEDED: u16 = 20;
const NAMES_ARE_UTF8: u16 = 1 << 11;
/// 1 January 1980, so equal input gives equal files.
const DATE: u16 = 1 << 5 | 1;

pub struct Archive {
    bytes: Vec<u8>,
    entries: Vec<(String, Entry)>,
    /// By the name in small letters: programs do not agree on capitals.
    places: HashMap<String, usize>,
}

struct Entry {
    method: u16,
    is_locked: bool,
    packed: u64,
    unpacked: u64,
    offset: u64,
}

fn number<const N: usize>(bytes: &[u8], at: usize) -> Result<u64> {
    let Some(part) = at.checked_add(N).and_then(|end| bytes.get(at..end)) else { return damaged("the archive ends early") };
    Ok(part.iter().rev().fold(0, |number, &byte| number << 8 | u64::from(byte)))
}

fn place(number: u64) -> usize {
    usize::try_from(number).unwrap_or(usize::MAX)
}

impl Archive {
    pub fn open(bytes: Vec<u8>) -> Result<Self> {
        const END_LENGTH: usize = 22;
        let tail = bytes.len().saturating_sub(usize::from(u16::MAX) + END_LENGTH);
        let Some(end) = bytes[tail..].windows(4).rposition(|mark| mark == END) else {
            return damaged("this is not a ZIP archive, or its end is missing");
        };
        let end = tail + end;
        let (mut count, mut at) = (number::<2>(&bytes, end + 10)?, number::<4>(&bytes, end + 16)?);
        if let Some(large) = end.checked_sub(20).filter(|&large| bytes[large..].starts_with(LARGE_END_PLACE)) {
            let large = place(number::<8>(&bytes, large + 8)?);
            if bytes.get(large..).is_some_and(|rest| rest.starts_with(LARGE_END)) {
                (count, at) = (number::<8>(&bytes, large + 32)?, number::<8>(&bytes, large + 48)?);
            }
        }
        let (mut at, mut entries, mut places) = (place(at), Vec::new(), HashMap::new());
        for _ in 0..count {
            if !bytes.get(at..).is_some_and(|rest| rest.starts_with(LISTED_ENTRY)) {
                return damaged("the archive directory is broken");
            }
            let [name_length, more_length, note_length] = [28, 30, 32].map(|from| number::<2>(&bytes, at + from).map(place));
            let (name_length, more_length) = (name_length?, more_length?);
            let begin = at + 46;
            let Some(name) = bytes.get(begin..begin + name_length) else { return damaged("the archive ends early") };
            let name = String::from_utf8_lossy(name).replace('\\', "/");
            let more = bytes.get(begin + name_length..begin + name_length + more_length).unwrap_or_default();
            let mut entry = Entry {
                method: number::<2>(&bytes, at + 10)? as u16,
                is_locked: number::<2>(&bytes, at + 8)? & 1 == 1,
                packed: number::<4>(&bytes, at + 20)?,
                unpacked: number::<4>(&bytes, at + 24)?,
                offset: number::<4>(&bytes, at + 42)?,
            };
            entry.enlarge(more);
            places.insert(name.trim_start_matches('/').to_lowercase(), entries.len());
            entries.push((name, entry));
            at = begin + name_length + more_length + note_length?;
        }
        Ok(Self { bytes, entries, places })
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(name, _)| name.as_str())
    }

    /// How long all of it is once unpacked, as the directory says. What is read has to have the length told there.
    pub fn unpacked(&self) -> u64 {
        self.entries.iter().fold(0, |sum, (_, entry)| sum.saturating_add(entry.unpacked))
    }

    pub fn has(&self, name: &str) -> bool {
        self.find(name).is_some()
    }

    fn find(&self, name: &str) -> Option<&Entry> {
        self.places.get(&name.trim_start_matches('/').to_lowercase()).map(|&place| &self.entries[place].1)
    }

    /// Unpacks an entry that has no more bytes than `limit`.
    pub fn read(&self, name: &str, limit: u64) -> Result<Vec<u8>> {
        let Some(entry) = self.find(name) else { return damaged(format!("{name} is missing")) };
        if entry.is_locked {
            return Err(Error::LockedDocument);
        }
        if entry.unpacked > limit {
            return damaged(format!("{name} is larger than it can be"));
        }
        let at = place(entry.offset);
        if !self.bytes.get(at..).is_some_and(|rest| rest.starts_with(LOCAL_ENTRY)) {
            return damaged(format!("{name} is not where the directory says"));
        }
        let begin = at + 30 + place(number::<2>(&self.bytes, at + 26)?) + place(number::<2>(&self.bytes, at + 28)?);
        let packed = begin.checked_add(place(entry.packed)).and_then(|end| self.bytes.get(begin..end));
        let Some(packed) = packed else { return damaged(format!("{name} ends early")) };
        let bytes = match entry.method {
            STORED => packed.to_vec(),
            DEFLATED => {
                let mut bytes = Vec::new();
                if DeflateDecoder::new(packed).take(entry.unpacked + 1).read_to_end(&mut bytes).is_err() {
                    return damaged(format!("{name} cannot be unpacked"));
                }
                bytes
            }
            other => return Err(Error::Unsupported(format!("ZIP method {other}"))),
        };
        if bytes.len() as u64 == entry.unpacked { Ok(bytes) } else { damaged(format!("{name} has the wrong length")) }
    }
}

impl Entry {
    /// Numbers that do not fit into 32 bits stand apart from the others.
    fn enlarge(&mut self, mut more: &[u8]) {
        const LARGE: u64 = 1;
        while let (Ok(id), Ok(length)) = (number::<2>(more, 0), number::<2>(more, 2)) {
            let end = more.len().min(4 + place(length));
            if id == LARGE {
                let mut numbers = more[4..end].chunks_exact(8).filter_map(|part| number::<8>(part, 0).ok());
                for size in [&mut self.unpacked, &mut self.packed, &mut self.offset] {
                    if *size == u64::from(u32::MAX) {
                        *size = numbers.next().unwrap_or(*size);
                    }
                }
            }
            more = &more[end..];
        }
    }
}

/// Writes an archive. Equal input gives equal bytes.
pub struct Writer<W> {
    out: W,
    at: u64,
    directory: Vec<u8>,
    count: u16,
}

impl<W: Write + Seek> Writer<W> {
    pub fn new(out: W) -> Self {
        Self { out, at: 0, directory: Vec::new(), count: 0 }
    }

    /// Adds an entry as it is, for programs that look into the archive without unpacking it.
    pub fn store(&mut self, name: &str, bytes: &[u8]) -> Result<()> {
        let mut sum = Crc::new();
        sum.update(bytes);
        let entry = head(name, STORED, sum.sum(), [bytes.len() as u64; 2])?;
        self.out.write_all(LOCAL_ENTRY)?;
        self.out.write_all(&entry)?;
        self.out.write_all(name.as_bytes())?;
        self.out.write_all(bytes)?;
        self.list(name, &entry, bytes.len() as u64)
    }

    /// Adds an entry that `write` fills.
    pub fn pack(&mut self, name: &str, write: impl FnOnce(&mut Packer<'_, W>) -> Result<()>) -> Result<()> {
        self.out.write_all(LOCAL_ENTRY)?;
        self.out.write_all(&head(name, DEFLATED, 0, [0; 2])?)?;
        self.out.write_all(name.as_bytes())?;
        let (sum, length, unpacked) = {
            let packed = DeflateEncoder::new(&mut self.out, Compression::default());
            let mut packer = Packer { packed, sum: Crc::new(), length: 0 };
            write(&mut packer)?;
            packer.packed.try_finish()?;
            (packer.sum.sum(), packer.packed.total_out(), packer.length)
        };
        // Now it is known what the head of the entry has to say.
        let entry = head(name, DEFLATED, sum, [length, unpacked])?;
        self.out.seek(SeekFrom::Start(self.at + 4))?;
        self.out.write_all(&entry)?;
        self.out.seek(SeekFrom::End(0))?;
        self.list(name, &entry, length)
    }

    pub fn pack_all(&mut self, name: &str, bytes: &[u8]) -> Result<()> {
        self.pack(name, |entry| Ok(entry.write_all(bytes)?))
    }

    fn list(&mut self, name: &str, entry: &[u8], packed: u64) -> Result<()> {
        self.directory.extend(LISTED_ENTRY);
        self.directory.extend(VERSION_NEEDED.to_le_bytes());
        self.directory.extend(entry);
        self.directory.extend([0; 10]);
        self.directory.extend(size(self.at)?.to_le_bytes());
        self.directory.extend(name.as_bytes());
        self.count = self.count.checked_add(1).ok_or_else(too_large)?;
        self.at += (LOCAL_ENTRY.len() + entry.len() + name.len()) as u64 + packed;
        Ok(())
    }

    pub fn finish(mut self) -> Result<W> {
        let mut end = self.directory;
        let length = size(end.len() as u64)?;
        end.extend(END);
        end.extend([0; 4]);
        end.extend([self.count, self.count].into_iter().flat_map(u16::to_le_bytes));
        end.extend([length, size(self.at)?].into_iter().flat_map(u32::to_le_bytes));
        end.extend([0; 2]);
        self.out.write_all(&end)?;
        self.out.flush()?;
        Ok(self.out)
    }
}

/// What stands both before an entry and in the directory; the lengths are the packed and the unpacked one.
fn head(name: &str, method: u16, sum: u32, lengths: [u64; 2]) -> Result<Vec<u8>> {
    let mut head: Vec<u8> = [VERSION_NEEDED, NAMES_ARE_UTF8, method, 0, DATE].into_iter().flat_map(u16::to_le_bytes).collect();
    head.extend(sum.to_le_bytes());
    for length in lengths {
        head.extend(size(length)?.to_le_bytes());
    }
    head.extend((name.len() as u16).to_le_bytes());
    head.extend([0; 2]);
    Ok(head)
}

/// The bytes of one entry on their way into the archive.
pub struct Packer<'a, W: Write> {
    packed: DeflateEncoder<&'a mut W>,
    sum: Crc,
    length: u64,
}

impl<W: Write> Write for Packer<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let length = self.packed.write(bytes)?;
        self.sum.update(&bytes[..length]);
        self.length += length as u64;
        Ok(length)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.packed.flush()
    }
}

fn too_large() -> Error {
    Error::Unsupported("documents over 4 GB".into())
}

fn size(length: u64) -> Result<u32> {
    u32::try_from(length).map_err(|_| too_large())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn written() -> Vec<u8> {
        let mut writer = Writer::new(Cursor::new(Vec::new()));
        writer.store("mimetype", b"a/b").unwrap();
        writer.pack_all("Folder/ş.xml", &b"<a/>".repeat(5000)).unwrap();
        writer.pack_all("empty", b"").unwrap();
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn what_goes_in_comes_out() {
        let archive = Archive::open(written()).unwrap();
        assert_eq!(archive.names().collect::<Vec<_>>(), ["mimetype", "Folder/ş.xml", "empty"]);
        assert_eq!(archive.read("mimetype", 10).unwrap(), b"a/b");
        assert_eq!(archive.read("/folder/Ş.xml", 1 << 20).unwrap(), b"<a/>".repeat(5000));
        assert_eq!(archive.read("empty", 0).unwrap(), b"");
        assert!(archive.read("Folder/ş.xml", 100).is_err() && archive.read("none", 100).is_err());
        assert_eq!(written(), written());
    }

    #[test]
    fn cut_and_changed_archives_are_refused_and_never_crash_it() {
        let whole = written();
        // The last two bytes only say that there is no note.
        for length in 0..whole.len() - 2 {
            assert!(Archive::open(whole[..length].to_vec()).is_err());
        }
        for at in 0..whole.len() {
            let mut other = whole.clone();
            other[at] ^= 0xFF;
            if let Ok(archive) = Archive::open(other) {
                let names: Vec<_> = archive.names().map(str::to_owned).collect();
                names.iter().for_each(|name| drop(archive.read(name, 1 << 20)));
            }
        }
    }
}
