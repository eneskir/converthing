//! 7z archives with a password. The library of Windows opens none, so it gets the same archive without its cipher: what is
//! closed is opened on the way, and the list of what lies where is written anew.

use std::io;
use std::sync::Arc;

use flate2::Crc;
use parcel::{Aes, Password, Reader, Refused, Secret, Sha256};

use super::pieces::{Chain, Joined, Opened, Range, refused};
use crate::error::{Error, Result, damaged};

const MARK: &[u8; 6] = b"7z\xBC\xAF\x27\x1C";
const START: u64 = 32;
/// The list of a million files needs less.
const LARGEST_LIST: u64 = 1 << 28;

const END: u8 = 0;
const LIST: u8 = 1;
const PROPERTIES: u8 = 2;
const MORE_STREAMS: u8 = 3;
const STREAMS: u8 = 4;
const FILES: u8 = 5;
const PACKED: u8 = 6;
const UNPACKED: u8 = 7;
const PARTS: u8 = 8;
const SIZES: u8 = 9;
const SUMS: u8 = 10;
const FOLDERS: u8 = 11;
const SIZES_OF_FOLDERS: u8 = 12;
const COUNTS: u8 = 13;
const PACKED_LIST: u8 = 23;

/// How long the whole archive is, as its first bytes say. A part that is missing at the end makes it shorter.
pub fn length(joined: &Joined) -> Option<u64> {
    let start = Start::of(joined).ok()?;
    START.checked_add(start.offset)?.checked_add(start.length)
}

struct Start {
    offset: u64,
    length: u64,
    sum: u32,
}

impl Start {
    fn of(joined: &Joined) -> Result<Self> {
        let bytes = joined.take(0, START as usize)?;
        let mut told = Words(bytes.get(12..).unwrap_or_default());
        let known = bytes.starts_with(MARK).then(|| Some(Self { offset: told.long()?, length: told.long()?, sum: told.word()? }));
        known.flatten().ok_or_else(|| Error::Damaged("it ends too early".into()))
    }
}

/// Reads what a list is written in. None at its end.
struct Words<'a>(&'a [u8]);

impl<'a> Words<'a> {
    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        Some(taken)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|byte| byte[0])
    }

    fn word(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn long(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    /// The ones at the top of the first byte say how many bytes follow; what is left of it are the highest bits.
    fn number(&mut self) -> Option<u64> {
        let first = self.byte()?;
        let more = first.leading_ones();
        let low = self.take(more as usize)?.iter().rev().fold(0, |number, &byte| number << 8 | u64::from(byte));
        let high = u64::from(first) & (0x7F >> more);
        Some(if more < 8 { high << (8 * more) | low } else { low })
    }

    /// A number of things that each take some room here, so there are not more than bytes.
    fn count(&mut self) -> Option<usize> {
        usize::try_from(self.number()?).ok().filter(|&count| count <= self.0.len())
    }

    fn numbers(&mut self, count: usize) -> Option<Vec<u64>> {
        (0..count).map(|_| self.number()).collect()
    }

    fn bits(&mut self, count: usize) -> Option<Vec<bool>> {
        let bytes = self.take(count.div_ceil(8))?;
        Some((0..count).map(|at| bytes[at / 8] & 0x80 >> (at % 8) != 0).collect())
    }

    fn sums(&mut self, count: usize) -> Option<Vec<Option<u32>>> {
        let known = if self.byte()? != 0 { vec![true; count] } else { self.bits(count)? };
        known.into_iter().map(|is_known| if is_known { self.word().map(Some) } else { Some(None) }).collect()
    }
}

fn number(mut value: u64) -> Vec<u8> {
    // The longest way to write it is always allowed.
    let mut bytes = vec![0xFF];
    if value < 0x80 {
        bytes[0] = value as u8;
        return bytes;
    }
    for _ in 0..8 {
        bytes.push(value as u8);
        value >>= 8;
    }
    bytes
}

fn sums(sums: &[Option<u32>]) -> Vec<u8> {
    let mut bytes = vec![0];
    bytes.extend(
        sums.chunks(8)
            .map(|eight| eight.iter().enumerate().fold(0, |byte, (at, sum)| byte | u8::from(sum.is_some()) << (7 - at))),
    );
    bytes.extend(sums.iter().flatten().flat_map(|sum| sum.to_le_bytes()));
    bytes
}

/// One step of unpacking.
#[derive(Clone)]
struct Coder {
    method: Vec<u8>,
    ins: usize,
    outs: usize,
    properties: Option<Vec<u8>>,
}

impl Coder {
    const AES: &[u8] = &[0x06, 0xF1, 0x07, 0x01];
    const COPY: &[u8] = &[0];

    fn is_aes(&self) -> bool {
        self.method == Self::AES
    }
}

/// Files that were packed together, and the steps that unpack them.
#[derive(Clone)]
struct Folder {
    coders: Vec<Coder>,
    /// Which way into a coder comes out of which other one.
    binds: Vec<(usize, usize)>,
    /// The ways in that come from the file.
    from_file: Vec<usize>,
    /// Of each way out.
    sizes: Vec<u64>,
    sum: Option<u32>,
    /// Lengths of all its files but the last.
    parts: Vec<u64>,
    count: usize,
    part_sums: Vec<Option<u32>>,
}

/// Where packed bytes lie. A closed piece has its key, what its first block hangs on, and how much of it counts.
#[derive(Clone)]
struct Packed {
    at: u64,
    length: u64,
    lock: Option<(Secret, [u8; Aes::BLOCK], u64)>,
}

#[derive(Default)]
struct Streams {
    packed: Vec<Packed>,
    folders: Vec<Folder>,
}

fn folder(words: &mut Words) -> Option<Folder> {
    const MOST: usize = 32;
    let count = words.count().filter(|count| (1..=MOST).contains(count))?;
    let mut coders = Vec::new();
    for _ in 0..count {
        let first = words.byte()?;
        let method = words.take(usize::from(first & 0xF))?.to_vec();
        let ways = if first & 0x10 != 0 { [words.count()?, words.count()?] } else { [1, 1] };
        let properties = if first & 0x20 != 0 {
            let length = words.count()?;
            Some(words.take(length)?.to_vec())
        } else {
            None
        };
        let [ins, outs] = ways;
        coders.push(Coder { method, ins, outs, properties });
    }
    let sum = |ways: fn(&Coder) -> usize| Some(coders.iter().map(ways).sum()).filter(|sum| *sum <= MOST);
    let (ins, outs) = (sum(|coder| coder.ins)?, sum(|coder| coder.outs)?);
    let binds = (1..outs).map(|_| Some((words.count()?, words.count()?))).collect::<Option<Vec<_>>>()?;
    let from_file = match ins.checked_sub(binds.len())? {
        1 => vec![(0..ins).find(|way| binds.iter().all(|(to, _)| to != way))?],
        several => (0..several).map(|_| words.count()).collect::<Option<_>>()?,
    };
    let is_right = binds.iter().all(|&(to, from)| to < ins && from < outs) && from_file.iter().all(|&way| way < ins);
    is_right.then(|| Folder {
        coders,
        binds,
        from_file,
        sizes: Vec::new(),
        sum: None,
        parts: Vec::new(),
        count: 1,
        part_sums: Vec::new(),
    })
}

fn streams(words: &mut Words) -> Option<Streams> {
    let (mut at, mut lengths, mut folders) = (START, Vec::new(), Vec::new());
    loop {
        match words.byte()? {
            END => break,
            PACKED => {
                at = at.checked_add(words.number()?)?;
                let count = words.count()?;
                loop {
                    match words.byte()? {
                        END => break,
                        SIZES => lengths = words.numbers(count)?,
                        SUMS => _ = words.sums(count)?,
                        _ => return None,
                    }
                }
            }
            UNPACKED => {
                loop {
                    match words.byte()? {
                        END => break,
                        FOLDERS => {
                            let count = words.count()?;
                            // They can stand in a stream of their own, which nobody writes.
                            if words.byte()? != 0 {
                                return None;
                            }
                            folders = (0..count).map(|_| folder(words)).collect::<Option<_>>()?;
                        }
                        SIZES_OF_FOLDERS => {
                            for folder in &mut folders {
                                folder.sizes = words.numbers(folder.coders.iter().map(|coder| coder.outs).sum())?;
                            }
                        }
                        SUMS => {
                            let sums = words.sums(folders.len())?;
                            folders.iter_mut().zip(sums).for_each(|(folder, sum)| folder.sum = sum);
                        }
                        _ => return None,
                    }
                }
                folders.iter_mut().for_each(|folder| folder.part_sums = vec![folder.sum]);
            }
            PARTS => parts(words, &mut folders)?,
            _ => return None,
        }
    }
    let mut packed = Vec::new();
    for length in lengths {
        packed.push(Packed { at, length, lock: None });
        at = at.checked_add(length)?;
    }
    let is_whole = folders.iter().map(|folder| folder.from_file.len()).sum::<usize>() == packed.len();
    (is_whole && folders.iter().all(|folder| !folder.sizes.is_empty())).then_some(Streams { packed, folders })
}

/// How each folder is cut into files.
fn parts(words: &mut Words, folders: &mut [Folder]) -> Option<()> {
    let mut kind = words.byte()?;
    if kind == COUNTS {
        for folder in folders.iter_mut() {
            folder.count = usize::try_from(words.number()?).ok()?;
        }
        kind = words.byte()?;
    }
    // A file of no bytes is in no folder, so each of these has at least a length that is told.
    if folders.iter().map(|folder| folder.count.saturating_sub(1)).try_fold(0usize, usize::checked_add)? > words.0.len() {
        return None;
    }
    if kind == SIZES {
        for folder in folders.iter_mut() {
            folder.parts = words.numbers(folder.count.saturating_sub(1))?;
        }
        kind = words.byte()?;
    }
    // A folder with a sum and a single file has told that of the file.
    let is_told = |folder: &Folder| folder.count == 1 && folder.sum.is_some();
    folders.iter_mut().filter(|folder| !is_told(folder)).for_each(|folder| folder.part_sums = vec![None; folder.count]);
    while kind != END {
        if kind != SUMS {
            return None;
        }
        let untold = folders.iter_mut().filter(|folder| !is_told(folder)).flat_map(|folder| &mut folder.part_sums);
        let mut untold: Vec<_> = untold.collect();
        let sums = words.sums(untold.len())?;
        untold.iter_mut().zip(sums).for_each(|(place, sum)| **place = sum);
        kind = words.byte()?;
    }
    Some(())
}

/// Makes keys, and remembers them: they take a while, and most folders have the same.
struct Keys<'a> {
    password: &'a Password,
    made: Vec<(Vec<u8>, Secret)>,
}

impl Keys<'_> {
    /// Of what the coder says of its cipher.
    fn of(&mut self, properties: &[u8]) -> Result<(Secret, [u8; Aes::BLOCK])> {
        /// What 7-Zip refuses, too: it would take minutes.
        const MOST_TIMES: u8 = 24;
        const PLAIN: u8 = 0x3F;
        let odd = || Error::Unsupported("the cipher of this archive".into());
        let mut words = Words(properties);
        let first = words.byte().ok_or_else(odd)?;
        let times = first & 0x3F;
        let (mut salt, mut before) = (usize::from(first >> 7), usize::from(first >> 6 & 1));
        if first & 0xC0 != 0 {
            let second = words.byte().ok_or_else(odd)?;
            (salt, before) = (salt + usize::from(second >> 4), before + usize::from(second & 0xF));
        }
        let (Some(salt), Some(given)) = (words.take(salt), words.take(before)) else { return Err(odd()) };
        let mut before = [0; Aes::BLOCK];
        before[..given.len()].copy_from_slice(given);
        let kind = [&[times][..], salt].concat();
        if let Some((_, key)) = self.made.iter().find(|(made, _)| *made == kind) {
            return Ok((key.clone(), before));
        }
        let key = match times {
            PLAIN => {
                let mut key = Secret([salt, &self.password.wide().0].concat());
                key.0.resize(32, 0);
                key
            }
            ..=MOST_TIMES => stretched(salt, &self.password.wide(), 1 << times).map_err(refused)?,
            _ => return Err(odd()),
        };
        self.made.push((kind, key.clone()));
        Ok((key, before))
    }
}

/// The sum over the password so many times, each time with its number.
fn stretched(salt: &[u8], password: &Secret, times: u64) -> std::result::Result<Secret, Refused> {
    const AT_ONCE: u64 = 1 << 10;
    let mut hash = Sha256::new()?;
    for from in (0..times).step_by(AT_ONCE as usize) {
        let mut block = Secret(Vec::with_capacity((salt.len() + password.0.len() + 8) * AT_ONCE as usize));
        for time in from..times.min(from + AT_ONCE) {
            block.0.extend(salt);
            block.0.extend(&password.0);
            block.0.extend(time.to_le_bytes());
        }
        hash.add(&block.0)?;
    }
    Ok(Secret(hash.told()?.to_vec()))
}

impl Folder {
    fn is_locked(&self) -> bool {
        self.coders.iter().any(Coder::is_aes)
    }

    /// Leaves out the steps that open what is closed: their pieces get a lock instead.
    fn unlock(&mut self, packed: &mut [Packed], keys: &mut Keys) -> Result<()> {
        let odd = || Error::Unsupported("the cipher of this archive".into());
        while let Some(index) = self.coders.iter().position(Coder::is_aes) {
            let coder = self.coders[index].clone();
            let way_in: usize = self.coders[..index].iter().map(|coder| coder.ins).sum();
            let way_out: usize = self.coders[..index].iter().map(|coder| coder.outs).sum();
            let piece = self.from_file.iter().position(|&way| way == way_in).filter(|_| coder.ins == 1 && coder.outs == 1);
            let (Some(piece), Some(&size)) = (piece, self.sizes.get(way_out)) else { return Err(odd()) };
            let packed = packed.get_mut(piece).filter(|packed| packed.lock.is_none()).ok_or_else(odd)?;
            let (key, before) = keys.of(coder.properties.as_deref().unwrap_or_default())?;
            if size > packed.length || !packed.length.is_multiple_of(Aes::BLOCK as u64) {
                return damaged("its sizes do not fit together");
            }
            packed.lock = Some((key, before, size));
            if self.coders.len() == 1 {
                self.coders[0] = Coder { method: Coder::COPY.to_vec(), ins: 1, outs: 1, properties: None };
                return Ok(());
            }
            let bind = self.binds.iter().position(|&(_, from)| from == way_out).ok_or_else(odd)?;
            self.from_file[piece] = self.binds.remove(bind).0;
            self.coders.remove(index);
            self.sizes.remove(way_out);
            let less = |way: &mut usize, gone: usize| *way -= usize::from(*way > gone);
            self.from_file.iter_mut().for_each(|way| less(way, way_in));
            for (to, from) in &mut self.binds {
                less(to, way_in);
                less(from, way_out);
            }
        }
        Ok(())
    }

    fn written(&self) -> Vec<u8> {
        let mut bytes = number(self.coders.len() as u64);
        for Coder { method, ins, outs, properties } in &self.coders {
            let is_simple = (*ins, *outs) == (1, 1);
            bytes.push(method.len() as u8 | u8::from(!is_simple) << 4 | u8::from(properties.is_some()) << 5);
            bytes.extend(method);
            if !is_simple {
                bytes.extend([number(*ins as u64), number(*outs as u64)].concat());
            }
            if let Some(properties) = properties {
                bytes.extend(number(properties.len() as u64));
                bytes.extend(properties);
            }
        }
        bytes.extend(self.binds.iter().flat_map(|&(to, from)| [number(to as u64), number(from as u64)].concat()));
        if self.from_file.len() > 1 {
            bytes.extend(self.from_file.iter().flat_map(|&way| number(way as u64)));
        }
        bytes
    }
}

impl Streams {
    fn unlock(&mut self, keys: &mut Keys) -> Result<bool> {
        let (mut packed, mut is_locked) = (&mut self.packed[..], false);
        for folder in &mut self.folders {
            let (own, rest) = packed.split_at_mut(folder.from_file.len());
            is_locked |= folder.is_locked();
            folder.unlock(own, keys)?;
            packed = rest;
        }
        Ok(is_locked)
    }

    /// The archive with these streams, none of them closed. `files` says what is in them.
    fn archive(&self, joined: &Arc<Joined>, files: &[u8]) -> io::Result<Chain> {
        let mut bodies = Chain::default();
        let (mut lengths, mut folders, mut sizes) = (Vec::new(), Vec::new(), Vec::new());
        for Packed { at, length, lock } in &self.packed {
            let closed = Range::new(joined, *at, *length);
            let length = match lock {
                Some((key, before, size)) => {
                    bodies.add(Opened::new(closed, *size, key, *before)?, *size);
                    *size
                }
                None => {
                    bodies.add(closed, *length);
                    *length
                }
            };
            lengths.extend(number(length));
        }
        for folder in &self.folders {
            folders.extend(folder.written());
            sizes.extend(folder.sizes.iter().flat_map(|&size| number(size)));
        }
        let mut list = vec![LIST];
        if !self.folders.is_empty() {
            list.extend([STREAMS, PACKED, 0]);
            list.extend(number(self.packed.len() as u64));
            list.push(SIZES);
            list.extend(lengths);
            list.extend([END, UNPACKED, FOLDERS]);
            list.extend(number(self.folders.len() as u64));
            list.push(0);
            list.extend(folders);
            list.push(SIZES_OF_FOLDERS);
            list.extend(sizes);
            list.extend([END, PARTS, COUNTS]);
            list.extend(self.folders.iter().flat_map(|folder| number(folder.count as u64)));
            list.push(SIZES);
            list.extend(self.folders.iter().flat_map(|folder| &folder.parts).flat_map(|&size| number(size)));
            list.push(SUMS);
            // The sums stand with the files alone, so none is left out here.
            list.extend(sums(&self.folders.iter().flat_map(|folder| folder.part_sums.clone()).collect::<Vec<_>>()));
            list.extend([END, END]);
        }
        list.extend(files);
        list.push(END);

        let sum = |bytes: &[u8]| sum_of(bytes).to_le_bytes();
        let place = [&bodies.length().to_le_bytes()[..], &(list.len() as u64).to_le_bytes(), &sum(&list)].concat();
        let mut whole = Chain::default();
        whole.hold([&MARK[..], &[0, 4], &sum(&place), &place].concat());
        let length = bodies.length();
        whole.add(bodies, length);
        whole.hold(list);
        Ok(whole)
    }

    /// One folder without the others.
    fn alone(&self, index: usize) -> Self {
        let before = self.folders[..index].iter().map(|folder| folder.from_file.len()).sum();
        let folder = self.folders[index].clone();
        Self { packed: self.packed.iter().skip(before).take(folder.from_file.len()).cloned().collect(), folders: vec![folder] }
    }

    /// The bytes of the only file in the only folder.
    fn only(&self, joined: &Arc<Joined>) -> Result<Vec<u8>> {
        let mut reader = Reader::open(self.archive(joined, &names(1))?, false, None)?;
        let (mut bytes, mut block) = (Vec::new(), vec![0; 1 << 16]);
        reader.turn()?;
        loop {
            match reader.read(&mut block)? {
                0 => return Ok(bytes),
                length => bytes.extend(&block[..length]),
            }
            if bytes.len() as u64 > LARGEST_LIST {
                return damaged("the list of its files is too long");
            }
        }
    }
}

fn sum_of(bytes: &[u8]) -> u32 {
    let mut sum = Crc::new();
    sum.update(bytes);
    sum.sum()
}

fn odd_list() -> Error {
    Error::Damaged("the list of its files cannot be read".into())
}

/// An archive without its cipher.
pub struct Unlocked {
    pub whole: Chain,
    /// The first files that were locked, alone, to try the password on.
    pub trial: Option<Chain>,
}

/// None when the archive is not locked.
pub fn unlocked(joined: &Arc<Joined>, password: &Password) -> Result<Option<Unlocked>> {
    let start = Start::of(joined)?;
    if start.length > LARGEST_LIST {
        return damaged("the list of its files is too long");
    }
    let mut list = joined.take(START.saturating_add(start.offset), start.length as usize)?;
    if sum_of(&list) != start.sum {
        return Err(odd_list());
    }
    let mut keys = Keys { password, made: Vec::new() };
    let (mut has_closed_list, mut layers) = (false, 0);
    while list.first() == Some(&PACKED_LIST) {
        /// One is usual.
        const MOST_LAYERS: usize = 4;
        layers += 1;
        if layers > MOST_LAYERS {
            return Err(odd_list());
        }
        let mut packed = streams(&mut Words(&list[1..])).ok_or_else(odd_list)?;
        let is_closed = packed.unlock(&mut keys)?;
        // The list is packed with a sum, so a wrong password shows here.
        list = packed.only(joined).map_err(|error| match error {
            Error::Damaged(_) if is_closed => Error::WrongPassword,
            other => other,
        })?;
        has_closed_list |= is_closed;
    }
    let (mut found, files) = read(&list).ok_or_else(odd_list)?;
    let locked = found.folders.iter().position(Folder::is_locked);
    if !found.unlock(&mut keys)? && !has_closed_list {
        return Ok(None);
    }
    let trial = locked.map(|index| found.alone(index).archive(joined, &names(found.folders[index].count))).transpose()?;
    Ok(Some(Unlocked { whole: found.archive(joined, &files)?, trial }))
}

/// What lies where, and what is said of the files, which stays as it is.
fn read(list: &[u8]) -> Option<(Streams, Vec<u8>)> {
    let mut words = Words(list.strip_suffix(&[END])?);
    let mut found = Streams::default();
    let mut kind = words.byte().filter(|&kind| kind == LIST).and_then(|_| words.byte())?;
    if kind == PROPERTIES {
        while words.byte()? != END {
            let length = words.count()?;
            words.take(length)?;
        }
        kind = words.byte()?;
    }
    if kind == MORE_STREAMS {
        streams(&mut words)?;
        kind = words.byte()?;
    }
    if kind == STREAMS {
        found = streams(&mut words)?;
        kind = words.byte().unwrap_or(END);
    }
    let files = if kind == FILES { [&[FILES], words.0].concat() } else { Vec::new() };
    Some((found, files))
}

/// Says of so many files only that they have names.
fn names(count: usize) -> Vec<u8> {
    const NAMES: u8 = 0x11;
    let names = [b'a', 0, 0, 0].repeat(count);
    [&[FILES][..], &number(count as u64), &[NAMES], &number(names.len() as u64 + 1), &[0], &names, &[END]].concat()
}
