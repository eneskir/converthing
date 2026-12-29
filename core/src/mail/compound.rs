//! Files that hold folders and streams of their own, as older programs of Microsoft write them (MS-CFB).

use crate::error::{Error, Result};

const NONE: u32 = 0xFFFF_FFFF;
/// Numbers from here on are marks, not places.
const LAST: u32 = 0xFFFF_FFFA;

#[derive(Debug)]
struct Entry {
    name: String,
    is_stream: bool,
    left: u32,
    right: u32,
    first_child: u32,
    start: u32,
    size: u64,
}

pub struct Compound<'a> {
    bytes: &'a [u8],
    sector: usize,
    /// For each sector the one that follows it.
    next: Vec<u32>,
    small_next: Vec<u32>,
    /// Streams below this size lie in small sectors inside another stream.
    small_below: u64,
    small: Vec<u8>,
    entries: Vec<Entry>,
}

fn damaged<T>(what: &str) -> Result<T> {
    Err(Error::Damaged(what.into()))
}

fn number(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn numbers(bytes: &[u8]) -> impl Iterator<Item = u32> {
    bytes.as_chunks::<4>().0.iter().map(|four| u32::from_le_bytes(*four))
}

impl<'a> Compound<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self> {
        const HEAD: usize = 512;
        const FIRST_LISTS: std::ops::Range<usize> = 76..HEAD;
        if bytes.len() < HEAD {
            return damaged("its beginning is missing");
        }
        let shift = bytes[30];
        if !matches!(shift, 9 | 12) {
            return damaged("its parts have a size that no program writes");
        }
        let at = |place: usize| number(bytes, place).unwrap_or(NONE);
        let mut file = Self {
            bytes,
            sector: 1 << shift,
            next: Vec::new(),
            small_next: Vec::new(),
            small_below: u64::from(at(56)),
            small: Vec::new(),
            entries: Vec::new(),
        };
        // The lists of what follows what, whose places stand in the head and go on in sectors of their own.
        let mut lists: Vec<u32> = numbers(&bytes[FIRST_LISTS]).collect();
        let mut more = at(68);
        let most = bytes.len() / file.sector + 1;
        for _ in 0..most {
            let Some(part) = file.part(more).filter(|_| more < LAST) else { break };
            let (places, last) = part.split_at(part.len() - 4);
            lists.extend(numbers(places));
            more = number(last, 0).unwrap_or(NONE);
        }
        for list in lists.into_iter().filter(|&list| list < LAST).take(most) {
            let Some(part) = file.part(list) else { break };
            file.next.extend(numbers(part));
        }
        let directory = file.chain(at(48), u64::MAX);
        file.entries = directory.chunks_exact(128).map(entry).collect();
        file.small_next = numbers(&file.chain(at(60), u64::MAX)).collect();
        let Some(root) = file.entries.first() else { return damaged("the list of what is in it is missing") };
        file.small = file.chain(root.start, root.size);
        Ok(file)
    }

    /// The bytes of a sector. The last one can be cut.
    fn part(&self, number: u32) -> Option<&'a [u8]> {
        let begin = (number as usize).checked_add(1)?.checked_mul(self.sector)?;
        self.bytes.get(begin..(begin + self.sector).min(self.bytes.len())).filter(|part| part.len() > 4)
    }

    /// What lies in the sectors from this one on.
    fn chain(&self, mut at: u32, size: u64) -> Vec<u8> {
        let mut out = Vec::new();
        // One that runs in circles ends with the file.
        while at < LAST && (out.len() as u64) < size && out.len() <= self.bytes.len() {
            let Some(part) = self.part(at) else { break };
            out.extend(part);
            at = self.next.get(at as usize).copied().unwrap_or(NONE);
        }
        out.truncate(usize::try_from(size).unwrap_or(usize::MAX));
        out
    }

    fn small_chain(&self, mut at: u32, size: u64) -> Vec<u8> {
        const SMALL: usize = 64;
        let mut out = Vec::new();
        while at < LAST && (out.len() as u64) < size && out.len() <= self.small.len() {
            let Some(part) = (at as usize).checked_mul(SMALL).and_then(|begin| self.small.get(begin..)) else { break };
            out.extend(&part[..part.len().min(SMALL)]);
            at = self.small_next.get(at as usize).copied().unwrap_or(NONE);
        }
        out.truncate(usize::try_from(size).unwrap_or(usize::MAX));
        out
    }

    /// What a folder holds, by number; the outermost folder is 0.
    pub fn inside(&self, folder: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut waiting = vec![self.entries.get(folder).map_or(NONE, |entry| entry.first_child)];
        while let Some(at) = waiting.pop() {
            let Some(entry) = self.entries.get(at as usize) else { continue };
            // Each is there once, so more than all of them are a circle.
            if out.len() >= self.entries.len() {
                break;
            }
            out.push(at as usize);
            waiting.extend([entry.right, entry.left]);
        }
        out
    }

    pub fn name(&self, entry: usize) -> &str {
        &self.entries[entry].name
    }

    pub fn bytes(&self, entry: usize) -> Vec<u8> {
        let Entry { is_stream, start, size, .. } = self.entries[entry];
        match () {
            () if !is_stream => Vec::new(),
            () if size < self.small_below => self.small_chain(start, size),
            () => self.chain(start, size),
        }
    }
}

fn entry(bytes: &[u8]) -> Entry {
    let at = |place: usize| number(bytes, place).unwrap_or(NONE);
    let length = usize::from(u16::from_le_bytes([bytes[64], bytes[65]])).clamp(2, 64) - 2;
    let letters: Vec<u16> = bytes[..length].as_chunks::<2>().0.iter().map(|two| u16::from_le_bytes(*two)).collect();
    Entry {
        name: String::from_utf16_lossy(&letters),
        is_stream: bytes[66] == 2,
        left: at(68),
        right: at(72),
        first_child: at(76),
        start: at(116),
        // Old programs leave the higher half as it was.
        size: u64::from(at(120)),
    }
}
