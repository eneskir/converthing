//! The heads of RAR 5 and later.

use parcel::{Aes, Password, Refused, Secret, Sha256, What, stretched};

use super::{Lock, Member, Members, NEW_MARK, Packing, Sums, Volumes, odd_head, opened, sum_of, word};
use crate::error::{Error, Result, damaged};
use crate::packed::pieces::{Joined, refused};

const MAIN: u64 = 1;
const FILE: u64 = 2;
const LOCK: u64 = 4;
const END: u64 = 5;
const SALT: usize = 16;

/// Reads what heads are written in. None at the end.
#[derive(Clone, Copy)]
struct Words<'a>(&'a [u8]);

impl<'a> Words<'a> {
    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        Some(taken)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    /// Seven bits in each byte, the lowest first.
    fn number(&mut self) -> Option<u64> {
        let mut number = 0;
        for shift in (0..64).step_by(7) {
            let byte = self.take(1)?[0];
            number |= u64::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Some(number);
            }
        }
        None
    }

    fn length(&mut self) -> Option<usize> {
        self.number()?.try_into().ok()
    }
}

/// What a password becomes with one salt.
#[derive(Clone)]
struct Keys {
    kind: (u8, [u8; SALT]),
    key: Secret,
    of_sums: Secret,
    check: [u8; 8],
}

struct Locksmith<'a> {
    password: &'a Password,
    made: Vec<Keys>,
}

impl Locksmith<'_> {
    /// `check` is what the archive says of the right password; not every one does.
    fn keys(&mut self, times: u8, salt: [u8; SALT], check: Option<[u8; 12]>) -> Result<Keys> {
        /// What RAR refuses, too: it would take minutes.
        const MOST_TIMES: u8 = 24;
        const MOST: usize = 16;
        if times > MOST_TIMES {
            return Err(Error::Unsupported("the cipher of this archive".into()));
        }
        let known = self.made.iter().find(|keys| keys.kind == (times, salt)).cloned();
        let keys = match known {
            Some(keys) => keys,
            None => {
                let keys = self.made_of(times, salt).map_err(refused)?;
                self.made.truncate(MOST - 1);
                self.made.insert(0, keys.clone());
                keys
            }
        };
        let told = check.map(|check| check.split_at(8).0 == keys.check && is_whole(&check).unwrap_or(true));
        // A check that is damaged itself says nothing.
        let says_nothing = check.is_some_and(|check| !is_whole(&check).unwrap_or(true));
        if told == Some(false) && !says_nothing { Err(Error::WrongPassword) } else { Ok(keys) }
    }

    fn made_of(&self, times: u8, salt: [u8; SALT]) -> std::result::Result<Keys, Refused> {
        // Only so many letters count.
        const MOST: usize = 127;
        let words: String = self.password.words().chars().take(MOST).collect();
        let password = Password::new(words);
        let after = |more: u64| stretched(password.words().as_bytes(), &salt, (1 << times) + more);
        let mut check = [0; 8];
        after(32)?.0.iter().enumerate().for_each(|(at, byte)| check[at % 8] ^= byte);
        Ok(Keys { kind: (times, salt), key: after(0)?, of_sums: after(16)?, check })
    }
}

/// Whether the check of a password has the sum it says.
fn is_whole(check: &[u8; 12]) -> std::result::Result<bool, Refused> {
    let mut sum = Sha256::new()?;
    sum.add(&check[..8])?;
    Ok(sum.told()?[..4] == check[8..])
}

/// A head without its sum and length, and where what belongs to it begins. None at the end of the part.
fn head(joined: &Joined, at: u64, key: Option<&Secret>) -> Result<Option<(Vec<u8>, u64)>> {
    const LARGEST: usize = 1 << 21;
    const SUM: usize = 4;
    let (lock, at) = match key {
        Some(key) => match joined.take(at, Aes::BLOCK)?.try_into() {
            Ok(before) => (Some(Lock { key: key.clone(), before }), at + Aes::BLOCK as u64),
            Err(_) => return Ok(None),
        },
        None => (None, at),
    };
    let read = |length| match &lock {
        Some(lock) => opened(joined.take(at, usize::next_multiple_of(length, Aes::BLOCK))?, lock),
        None => Ok(joined.take(at, length)?),
    };
    let first = read(Aes::BLOCK)?;
    if first.len() <= SUM {
        return Ok(None);
    }
    let mut words = Words(&first[SUM..]);
    let Some(length) = words.length().filter(|&length| length <= LARGEST) else { return odd_head() };
    let start = first.len() - words.0.len();
    let mut head = read(start + length)?;
    let is_right = head.len() >= start + length && word(&head, 0) == Some(sum_of(&head[SUM..start + length]));
    if !is_right {
        return odd_head();
    }
    head.truncate(start + length);
    let end = if lock.is_some() { head.len().next_multiple_of(Aes::BLOCK) } else { head.len() };
    Ok(Some((head.split_off(start), at + end as u64)))
}

/// Only later parts have one.
fn number_of_part(mut main: Words) -> Option<u64> {
    const HAS_NUMBER: u64 = 2;
    if main.number()? & HAS_NUMBER != 0 { main.number() } else { None }
}

pub fn is_later_part(start: &[u8]) -> bool {
    const SUM: usize = 4;
    let told = start.get(NEW_MARK.len() + SUM..).and_then(|rest| {
        let mut words = Words(rest);
        let length = words.length()?;
        Head::of(words.take(length)?).map(|head| head.kind == LOCK || head.kind == MAIN && number_of_part(head.words).is_some())
    });
    told.unwrap_or(false)
}

/// All files, and whether the archive showed that the password is right.
pub fn members(volumes: &mut Volumes, password: Option<&Password>) -> Result<(Members, bool)> {
    let mut members = Members::default();
    let mut locksmith = password.map(|password| Locksmith { password, made: Vec::new() });
    let (mut start, mut is_proven) = (0, false);
    loop {
        if volumes.joined.take(start, NEW_MARK.len())? != NEW_MARK {
            return damaged("one of its parts is no RAR");
        }
        let (mut at, mut key) = (start + NEW_MARK.len() as u64, None);
        let has_next = loop {
            let (head, after) = match head(&volumes.joined, at, key.as_ref()) {
                Ok(Some(found)) => found,
                // Every part has an end that says so. Without it nobody knows how many files are gone.
                Ok(None) => return damaged("it ends too early"),
                Err(Error::Damaged(_)) if key.is_some() && !is_proven => return Err(Error::WrongPassword),
                Err(error) => return Err(error),
            };
            is_proven |= key.is_some();
            let Some(Head { kind, words, extra, data, goes_on, is_cut }) = Head::of(&head) else { return odd_head() };
            match kind {
                LOCK => {
                    let Some(Told { times, salt, check, .. }) = Told::of_heads(words) else {
                        return Err(Error::Unsupported("the cipher of this archive".into()));
                    };
                    let Some(locksmith) = &mut locksmith else { return Err(Error::LockedArchive) };
                    key = Some(locksmith.keys(times, salt, check)?.key);
                }
                FILE => {
                    let Some((mut member, told)) = file(words, extra) else { return odd_head() };
                    member.pieces.push((after, data));
                    if let Some(told) = told.filter(|_| member.what == What::File && member.copy_of.is_none()) {
                        let Some(locksmith) = &mut locksmith else { return Err(Error::LockedArchive) };
                        let keys = locksmith.keys(told.times, told.salt, told.check)?;
                        is_proven |= told.check.is_some();
                        member.lock = Some(Lock { key: keys.key, before: told.before });
                        member.sums.key = Some(keys.of_sums).filter(|_| told.has_locked_sums);
                    }
                    members.add(member, goes_on, is_cut)?;
                }
                END => break { words }.number().is_some_and(|flags| flags & 1 != 0),
                MAIN if start == 0 && number_of_part(words).is_some() => {
                    volumes.lacks_first()?;
                    return damaged("it is a later part of another archive");
                }
                _ => {}
            }
            at = after.saturating_add(data);
            if at > volumes.joined.length() {
                return damaged("it ends too early");
            }
        };
        if !members.is_cut && !has_next {
            return Ok((members, is_proven));
        }
        start = volumes.turn()?;
    }
}

struct Head<'a> {
    kind: u64,
    words: Words<'a>,
    /// Notes behind the rest, each with its length and kind.
    extra: Words<'a>,
    /// So many bytes behind it belong to it.
    data: u64,
    goes_on: bool,
    is_cut: bool,
}

impl<'a> Head<'a> {
    fn of(head: &'a [u8]) -> Option<Self> {
        let mut words = Words(head);
        let (kind, flags) = (words.number()?, words.number()?);
        let extra = if flags & 0x1 != 0 { words.length()? } else { 0 };
        let data = if flags & 0x2 != 0 { words.number()? } else { 0 };
        let (words, extra) = words.0.split_at_checked(words.0.len().checked_sub(extra)?)?;
        let (goes_on, is_cut) = (flags & 0x8 != 0, flags & 0x10 != 0);
        Some(Self { kind, words: Words(words), extra: Words(extra), data, goes_on, is_cut })
    }
}

/// What the archive says of a cipher.
struct Told {
    times: u8,
    salt: [u8; SALT],
    before: [u8; Aes::BLOCK],
    check: Option<[u8; 12]>,
    has_locked_sums: bool,
}

impl Told {
    const AES: u64 = 0;

    fn of_heads(mut words: Words) -> Option<Self> {
        let (kind, flags) = (words.number()?, words.number()?);
        let (times, salt) = (words.array::<1>()?[0], words.array()?);
        let check = if flags & 1 != 0 { Some(words.array()?) } else { None };
        (kind == Self::AES).then_some(Self { times, salt, before: [0; Aes::BLOCK], check, has_locked_sums: false })
    }

    fn of_file(mut words: Words) -> Option<Self> {
        let (kind, flags) = (words.number()?, words.number()?);
        let (times, salt, before) = (words.array::<1>()?[0], words.array()?, words.array()?);
        let check = if flags & 1 != 0 { Some(words.array()?) } else { None };
        (kind == Self::AES).then_some(Self { times, salt, before, check, has_locked_sums: flags & 2 != 0 })
    }
}

fn file(mut words: Words, mut extra: Words) -> Option<(Member, Option<Told>)> {
    const IS_FOLDER: u64 = 1;
    const HAS_TIME: u64 = 2;
    const HAS_SUM: u64 = 4;
    const HAS_NO_SIZE: u64 = 8;
    let flags = words.number()?;
    let is = |flag| flags & flag != 0;
    let (size, _rights) = (words.number()?, words.number()?);
    let mut changed = if is(HAS_TIME) { Some(u32::from_le_bytes(words.array()?).into()) } else { None };
    let short = if is(HAS_SUM) { Some(u32::from_le_bytes(words.array()?)) } else { None };
    let (packing, _host) = (words.number()?, words.number()?);
    let length = words.length()?;
    let name = String::from_utf8_lossy(words.take(length)?).into_owned();

    let mut what = if is(IS_FOLDER) { What::Folder } else { What::File };
    let (mut told, mut long, mut copy_of) = (None, None, None);
    while !extra.0.is_empty() {
        const LOCK: u64 = 1;
        const SUM: u64 = 2;
        const TIME: u64 = 3;
        const OTHER: u64 = 5;
        let length = extra.length()?;
        let mut note = Words(extra.take(length)?);
        match note.number()? {
            // Without it the file would come out locked.
            LOCK => told = Some(Told::of_file(note)?),
            SUM if note.number()? == 0 => long = note.array(),
            TIME => changed = time(note).or(changed),
            OTHER => {
                // Another name of a file, and a file that was there twice: the bytes are in the archive once.
                const SAME: [u64; 2] = [4, 5];
                let (kind, _flags, length) = (note.number()?, note.number()?, note.length()?);
                if SAME.contains(&kind) {
                    copy_of = Some(String::from_utf8_lossy(note.take(length)?).into_owned());
                } else {
                    what = What::Link;
                }
            }
            _ => {}
        }
    }
    let member = Member {
        name,
        what,
        size: Some(size).filter(|_| !is(HAS_NO_SIZE)),
        changed,
        packing: how(packing),
        goes_on: packing & 0x40 != 0,
        pieces: Vec::new(),
        lock: None,
        sums: Sums { short, long, key: None },
        copy_of,
    };
    Some((member, told))
}

fn time(mut note: Words) -> Option<i64> {
    const IS_UNIX: u64 = 1;
    const IS_CHANGED: u64 = 2;
    const TICKS: u64 = 10_000_000;
    const FROM_1601_TO_1970: i64 = 11_644_473_600;
    let flags = note.number()?;
    if flags & IS_CHANGED == 0 {
        return None;
    }
    if flags & IS_UNIX != 0 {
        return Some(u32::from_le_bytes(note.array()?).into());
    }
    Some((u64::from_le_bytes(note.array()?) / TICKS) as i64 - FROM_1601_TO_1970)
}

/// How it is packed: the version, the method, and from how far away it copies.
fn how(told: u64) -> Packing {
    const LEAST: u64 = 1 << 17;
    let (version, method) = (told & 0x3F, told >> 7 & 7);
    let part = told >> 15 & 0x1F;
    match version {
        _ if method == 0 => Packing::None,
        0 => Packing::Five { reach: LEAST << (told >> 10 & 0xF), reaches_farther: false },
        1 => {
            // Between two sizes there are 32 steps.
            let reach = LEAST << (told >> 10 & 0x1F);
            Packing::Five { reach: reach + reach / 32 * part, reaches_farther: told & 0x10_0000 == 0 }
        }
        _ => Packing::Unknown,
    }
}
