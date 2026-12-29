//! RAR archives of version 3 and later, alone or in several parts, and with a password. The library of Windows knows only
//! some of them and gets others wrong, so this reads them all.

mod bits;
mod blake;
mod five;
mod four;
mod guess;
mod new;
mod old;
mod window;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use flate2::Crc;
use parcel::{Aes, Entry, Password, Secret, What, keyed_sum};

use super::parts::Parts;
use super::pieces::{Chain, Joined, Opened, Range, refused};
use crate::error::{Error, Result, damaged};
use bits::Fault;
use blake::Blake;

const MARK: &[u8] = b"Rar!\x1a\x07\0";
const NEW_MARK: &[u8] = b"Rar!\x1a\x07\x01\0";

impl From<Fault> for Error {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Unread(error) => error.into(),
            Fault::Odd(why) => Self::Damaged(why.into()),
            Fault::Unknown(what) => Self::Unsupported(what.into()),
            Fault::NoMemory => Self::NoMemory,
        }
    }
}

/// How the bytes of a file are packed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Packing {
    None,
    Four,
    Five { reach: u64, reaches_farther: bool },
    Unknown,
}

/// The cipher of a file.
#[derive(Clone)]
struct Lock {
    key: Secret,
    /// What the first block hangs on.
    before: [u8; Aes::BLOCK],
}

/// What the archive says of the bytes of a file.
#[derive(Clone, Default)]
struct Sums {
    short: Option<u32>,
    long: Option<[u8; 32]>,
    /// The sums of a locked file tell nothing without this.
    key: Option<Secret>,
}

impl Sums {
    fn are(&self, short: u32, long: Option<[u8; 32]>) -> Result<bool> {
        let (mut short, mut long) = (short, long);
        if let Some(Secret(key)) = &self.key {
            let sum = keyed_sum(key, &short.to_le_bytes()).map_err(refused)?;
            short = sum.chunks_exact(4).fold(0, |all, word| all ^ u32::from_le_bytes([word[0], word[1], word[2], word[3]]));
            long = long.map(|long| keyed_sum(key, &long)).transpose().map_err(refused)?;
        }
        Ok(self.short.is_none_or(|told| told == short) && (self.long.is_none() || self.long == long))
    }
}

/// A file or folder, with all its pieces.
struct Member {
    name: String,
    what: What,
    size: Option<u64>,
    changed: Option<i64>,
    packing: Packing,
    /// Whether it was packed as if it stood behind the one before.
    goes_on: bool,
    /// Where they begin and how long they are.
    pieces: Vec<(u64, u64)>,
    lock: Option<Lock>,
    sums: Sums,
    /// The name of another file with the same bytes, which has them alone.
    copy_of: Option<String>,
}

/// Whether the file says that it is a part, and not the first one. Nothing else in it tells when its heads are locked.
pub fn is_later_part(path: &Path) -> bool {
    const LONGEST: usize = 512;
    let mut joined = Joined::new();
    let Ok(head) = joined.add(path).and_then(|_| joined.take(0, LONGEST)) else { return false };
    if head.starts_with(NEW_MARK) { new::is_later_part(&head) } else { head.starts_with(MARK) && old::is_later_part(&head) }
}

impl Member {
    /// Folders and files that are not packed stand between those that go on from each other.
    fn is_packed(&self) -> bool {
        self.what == What::File && self.copy_of.is_none() && self.packing != Packing::None
    }
}

/// The parts as they are found: each says itself whether there is another.
struct Volumes {
    joined: Joined,
    parts: Option<Parts>,
    count: usize,
}

impl Volumes {
    fn next_path(&self) -> Option<PathBuf> {
        self.parts.as_ref().map(|parts| parts.part(self.count))
    }

    /// The first part, when it should be there and is not.
    fn lacks_first(&self) -> Result<()> {
        let first = self.parts.as_ref().map(|parts| parts.part(0)).filter(|path| !path.is_file());
        first.map_or(Ok(()), |path| Err(super::missing(&path)))
    }

    /// Where the next one begins.
    fn turn(&mut self) -> Result<u64> {
        let Some(path) = self.next_path() else { return damaged("it ends too early") };
        if !path.is_file() {
            return Err(super::missing(&path));
        }
        self.count += 1;
        Ok(self.joined.add(&path)?)
    }
}

/// The pieces of files that were cut at the end of a part.
#[derive(Default)]
struct Members {
    all: Vec<Member>,
    is_cut: bool,
}

impl Members {
    /// Another piece, of a new file unless it goes on from the part before.
    fn add(&mut self, member: Member, goes_on: bool, is_cut: bool) -> Result<()> {
        if goes_on != self.is_cut {
            return damaged("its parts do not fit together");
        }
        self.is_cut = is_cut;
        if let Some(last) = self.all.last_mut().filter(|_| goes_on) {
            last.pieces.extend(member.pieces);
            // Only the last piece says something of the whole file.
            last.sums = Sums { key: last.sums.key.take(), ..member.sums };
        } else {
            self.all.push(member);
        }
        Ok(())
    }
}

/// The file that is read now.
struct Now {
    index: usize,
    /// Bytes that are not packed, and how many are left.
    plain: Option<(Box<dyn Read + Send>, u64)>,
    /// Reads the file that this one repeats.
    copied: Option<Box<Reader>>,
    short: Crc,
    long: Option<Blake>,
    length: u64,
    has_ended: bool,
}

/// Reads the files one after the other.
pub struct Reader {
    joined: Arc<Joined>,
    members: Rc<[Member]>,
    next: usize,
    now: Option<Now>,
    four: Option<Box<four::Unpacker>>,
    five: Option<Box<five::Unpacker>>,
    /// Whether the archive itself showed that the password is right.
    is_proven: bool,
}

impl Reader {
    /// `joined` holds the first part, or all when they were cut anywhere.
    pub fn open(joined: Joined, parts: Option<Parts>, password: Option<&Password>) -> Result<Self> {
        let mut volumes = Volumes { joined, parts, count: 1 };
        let mark = volumes.joined.take(0, NEW_MARK.len())?;
        let (members, is_proven) =
            if mark == NEW_MARK { new::members(&mut volumes, password)? } else { old::members(&mut volumes, password)? };
        if members.is_cut {
            return damaged("it ends too early");
        }
        Ok(Self::of(Arc::new(volumes.joined), members.all.into(), 0, is_proven))
    }

    fn of(joined: Arc<Joined>, members: Rc<[Member]>, next: usize, is_proven: bool) -> Self {
        Self { joined, members, next, now: None, four: None, five: None, is_proven }
    }

    pub fn length(&self) -> u64 {
        self.joined.length()
    }

    /// Whether only the bytes of a file can show that the password is right.
    pub fn needs_trial(&self) -> bool {
        !self.is_proven && self.members.iter().any(|member| member.lock.is_some())
    }

    /// Whether the file that was read last is locked and nothing but its own bytes shows if the password is right.
    pub fn is_doubtful(&self) -> bool {
        !self.is_proven && self.now.as_ref().is_some_and(|now| self.members[now.index].lock.is_some())
    }

    pub fn turn(&mut self) -> Result<Option<Entry>> {
        let index = self.next;
        let rest = self.members.get(index..).unwrap_or_default();
        if rest.iter().find(|member| member.is_packed()).is_some_and(|member| member.goes_on) {
            // What was not asked for has to be unpacked all the same.
            let mut block = vec![0; 1 << 16];
            while self.unpack(&mut block)? > 0 {}
        }
        let members = self.members.clone();
        let Some(member) = members.get(index) else {
            self.now = None;
            return Ok(None);
        };
        self.next += 1;
        let copied = member.copy_of.as_ref().map(|name| self.copied(name, index)).transpose()?;
        let (short, long) = (Crc::new(), member.sums.long.map(|_| Blake::new()));
        let mut now = Now { index, plain: None, copied, short, long, length: 0, has_ended: member.what != What::File };
        if now.copied.is_none() && !now.has_ended {
            now.plain = self.begin(index)?;
        }
        self.now = Some(now);
        let Member { name, what, size, changed, .. } = member;
        Ok(Some(Entry { name: name.clone(), what: *what, size: *size, changed: *changed }))
    }

    /// Reads the last file of this name before the one with this number.
    fn copied(&self, name: &str, before: usize) -> Result<Box<Self>> {
        let is_it = |member: &Member| member.copy_of.is_none() && member.name == name;
        let Some(index) = self.members[..before].iter().rposition(is_it) else {
            return damaged("a file repeats one that is not there");
        };
        let is_first = |&at: &usize| self.members[at].is_packed() && !self.members[at].goes_on;
        let start = if self.members[index].is_packed() { (0..=index).rev().find(is_first).unwrap_or(0) } else { index };
        let mut reader = Self::of(self.joined.clone(), self.members.clone(), start, self.is_proven);
        for _ in start..=index {
            reader.turn()?;
        }
        Ok(Box::new(reader))
    }

    /// Gets the file ready to be unpacked, or gives its bytes when they are not packed.
    fn begin(&mut self, index: usize) -> Result<Option<(Box<dyn Read + Send>, u64)>> {
        let member = &self.members[index];
        let mut closed = Chain::default();
        for &(start, length) in &member.pieces {
            closed.add(Range::new(&self.joined, start, length), length);
        }
        let packed = closed.length();
        let source: Box<dyn Read + Send> = match &member.lock {
            Some(Lock { key, before }) => Box::new(Opened::new(closed, packed, key, *before)?),
            None => Box::new(closed),
        };
        match member.packing {
            Packing::None => return Ok(Some((source, member.size.unwrap_or(packed)))),
            Packing::Four => {
                if self.four.is_none() {
                    self.four = Some(Box::new(four::Unpacker::new()?));
                }
                if let Some(four) = &mut self.four {
                    four.begin(source, member.size.unwrap_or(0), member.goes_on);
                }
            }
            Packing::Five { reaches_farther, .. } => {
                let reach = if member.goes_on { 0 } else { self.reach(index) };
                if self.five.as_ref().is_none_or(|five| !five.window.holds(reach)) {
                    self.five = None;
                    self.five = Some(Box::new(five::Unpacker::new(reach)?));
                }
                if let Some(five) = &mut self.five {
                    five.begin(source, reaches_farther, member.goes_on);
                }
            }
            Packing::Unknown => return Err(Error::Unsupported("files that a RAR older than version 3 packed".into())),
        }
        Ok(None)
    }

    /// From how far away this file and those that go on from it can copy.
    fn reach(&self, index: usize) -> u64 {
        let packed = self.members[index..].iter().filter(|member| member.is_packed());
        let run = packed.enumerate().take_while(|(at, member)| *at == 0 || member.goes_on);
        let (mut farthest, mut length) = (0, 0u64);
        for (_, member) in run {
            if let Packing::Five { reach, .. } = member.packing {
                farthest = farthest.max(reach);
                length = length.saturating_add(member.size.unwrap_or(u64::MAX));
            }
        }
        farthest.min(length)
    }

    /// Bytes of the file; none at its end, when its sums were right.
    pub fn read(&mut self, into: &mut [u8]) -> Result<usize> {
        let length = self.unpack(into)?;
        let Some(now) = &mut self.now else { return Ok(0) };
        if length > 0 {
            now.short.update(&into[..length]);
            if let Some(long) = &mut now.long {
                long.add(&into[..length]);
            }
            return Ok(length);
        }
        let member = &self.members[now.index];
        // What was copied from was looked at there.
        if member.what != What::File || member.copy_of.is_some() {
            return Ok(0);
        }
        let is_whole = member.size.is_none_or(|size| size == now.length);
        let long = now.long.take().map(Blake::told);
        // Asked for once more, the end is still the end.
        let is_right = long.is_none() && member.sums.long.is_some() || member.sums.are(now.short.sum(), long)?;
        if is_whole && is_right { Ok(0) } else { damaged("a checksum is not right") }
    }

    fn unpack(&mut self, into: &mut [u8]) -> Result<usize> {
        let Some(now) = &mut self.now else { return Ok(0) };
        if now.has_ended {
            return Ok(0);
        }
        let member = &self.members[now.index];
        let length = match (&mut now.copied, &mut now.plain, member.packing) {
            (Some(other), ..) => other.read(into)?,
            (_, Some((source, left)), _) => {
                let most = (*left).min(into.len() as u64) as usize;
                let length = source.read(&mut into[..most])?;
                *left -= length as u64;
                length
            }
            (.., Packing::Five { .. }) => match &mut self.five {
                Some(five) => five.read(into, member.size.unwrap_or(u64::MAX))?,
                None => 0,
            },
            _ => match &mut self.four {
                Some(four) => four.read(into)?,
                None => 0,
            },
        };
        now.length += length as u64;
        now.has_ended = length == 0;
        Ok(length)
    }

    /// How many bytes of the archive were read so far, about.
    pub fn done(&self) -> u64 {
        let Some(now) = &self.now else { return 0 };
        let member = &self.members[now.index];
        let part = now.length as f64 / member.size.unwrap_or(0).max(now.length).max(1) as f64;
        let packed: u64 = member.pieces.iter().map(|(_, length)| length).sum();
        member.pieces.first().map_or(0, |(start, _)| start + (packed as f64 * part) as u64)
    }
}

fn half(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn sum_of(bytes: &[u8]) -> u32 {
    let mut sum = Crc::new();
    sum.update(bytes);
    sum.sum()
}

fn odd_head<T>() -> Result<T> {
    damaged("the head of a file cannot be read")
}

/// Opens blocks that hang on nothing else.
fn opened(mut blocks: Vec<u8>, Lock { key, before }: &Lock) -> Result<Vec<u8>> {
    blocks.truncate(blocks.len() / Aes::BLOCK * Aes::BLOCK);
    Aes::new(&key.0, *before).and_then(|mut aes| aes.open(&mut blocks)).map_err(refused)?;
    Ok(blocks)
}
