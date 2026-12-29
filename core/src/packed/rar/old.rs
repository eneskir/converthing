//! The heads of RAR 3 and 4.

use parcel::{Aes, Password, Refused, Secret, Sha1, What, from_old_letters, from_wall_clock};

use super::{Lock, MARK, Member, Members, Packing, Sums, Volumes, half, odd_head, opened, sum_of, word};
use crate::error::{Error, Result, damaged};
use crate::packed::pieces::{Joined, refused};

const MAIN: u8 = 0x73;
const FILE: u8 = 0x74;
const MORE: u8 = 0x7A;
const END: u8 = 0x7B;
const FIRST: usize = 7;
const SALT: usize = 8;

/// Makes keys, and remembers the last ones: each takes a quarter of a million sums.
struct Keys<'a> {
    password: &'a Password,
    made: Vec<(Vec<u8>, Lock)>,
}

impl Keys<'_> {
    fn of(&mut self, salt: &[u8]) -> Result<Lock> {
        const MOST: usize = 16;
        if let Some((_, lock)) = self.made.iter().find(|(made, _)| made == salt) {
            return Ok(lock.clone());
        }
        let lock = lock(self.password, salt).map_err(refused)?;
        self.made.truncate(MOST - 1);
        self.made.insert(0, (salt.to_vec(), lock.clone()));
        Ok(lock)
    }
}

/// The sum over password and salt again and again, each time with its number. On the way it gives what the first block
/// hangs on.
fn lock(password: &Password, salt: &[u8]) -> std::result::Result<Lock, Refused> {
    const TIMES: u32 = 1 << 18;
    const PART: u32 = TIMES / Aes::BLOCK as u32;
    let mut words = Secret([&password.wide().0, salt].concat());
    let (mut hash, mut before) = (Sha1::new()?, [0; Aes::BLOCK]);
    let mut block = Secret(Vec::with_capacity((words.0.len() + 3) * PART as usize));
    for time in 0..TIMES {
        let hashed = time as usize * (words.0.len() + 3);
        block.0.extend(&words.0);
        block.0.extend(&time.to_le_bytes()[..3]);
        spoil(&mut words.0, hashed);
        if time % PART == 0 || time == TIMES - 1 {
            hash.add(&block.0)?;
            block.0.clear();
        }
        if time % PART == 0 {
            before[(time / PART) as usize] = hash.so_far()?[19];
        }
    }
    let key = hash.so_far()?[..Aes::BLOCK].chunks_exact(4).flat_map(|word| word.iter().rev().copied()).collect();
    Ok(Lock { key: Secret(key), before })
}

/// RAR used the memory of the password as room for its sums: every whole block of it that did not have to wait for more
/// comes out as the last words of the sum's own schedule. This only happens to more than 28 letters.
fn spoil(words: &mut [u8], hashed: usize) {
    const BLOCK: usize = 64;
    let first = BLOCK - hashed % BLOCK;
    let Some(whole) = words.get_mut(first..) else { return };
    for block in whole.chunks_exact_mut(BLOCK) {
        let mut schedule = [0u32; 16];
        for (word, bytes) in schedule.iter_mut().zip(block.chunks_exact(4)) {
            *word = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
        for at in 16..80 {
            schedule[at % 16] =
                [13, 8, 2].iter().fold(schedule[at % 16], |all, back| all ^ schedule[(at + back) % 16]).rotate_left(1);
        }
        block.chunks_exact_mut(4).zip(schedule).for_each(|(bytes, word)| bytes.copy_from_slice(&word.to_le_bytes()));
    }
}

/// A head, and where what belongs to it begins. None at the end of the part.
fn head(joined: &Joined, at: u64, keys: Option<&mut Keys>) -> Result<Option<(Vec<u8>, u64)>> {
    let Some(keys) = keys else {
        let first = joined.take(at, FIRST)?;
        let Some(size) = half(&first, 5).map(usize::from) else { return Ok(None) };
        let head = joined.take(at, size)?;
        return if size >= FIRST && head.len() == size { Ok(Some((head, at + size as u64))) } else { odd_head() };
    };
    let salt = joined.take(at, SALT)?;
    if salt.len() < SALT {
        return Ok(None);
    }
    let (lock, at) = (keys.of(&salt)?, at + SALT as u64);
    let first = opened(joined.take(at, Aes::BLOCK)?, &lock)?;
    let Some(size) = half(&first, 5).map(usize::from).filter(|&size| size >= FIRST) else { return odd_head() };
    let filled = size.next_multiple_of(Aes::BLOCK);
    let mut head = opened(joined.take(at, filled)?, &lock)?;
    if head.len() < size {
        return odd_head();
    }
    head.truncate(size);
    Ok(Some((head, at + filled as u64)))
}

const IS_PART: u16 = 0x1;
const IS_FIRST: u16 = 0x100;

/// Before version 3 no part said whether it is the first.
pub fn is_later_part(start: &[u8]) -> bool {
    start.get(MARK.len()..).and_then(|head| half(head, 3)).is_some_and(|flags| flags & (IS_PART | IS_FIRST) == IS_PART)
}

/// All files, and whether a locked head showed that the password is right.
pub fn members(volumes: &mut Volumes, password: Option<&Password>) -> Result<(Members, bool)> {
    const HAS_DATA: u16 = 0x8000;
    const HAS_LOCKED_HEADS: u16 = 0x80;
    const HAS_NEXT: u16 = 0x1;
    let mut members = Members::default();
    let mut keys = password.map(|password| Keys { password, made: Vec::new() });
    let (mut start, mut is_proven) = (0, false);
    loop {
        if volumes.joined.take(start, MARK.len())? != MARK {
            return damaged("one of its parts is no RAR");
        }
        let mut at = start + MARK.len() as u64;
        let (mut is_part, mut are_locked, mut has_next) = (false, false, None);
        loop {
            let found = head(&volumes.joined, at, if are_locked { keys.as_mut() } else { None });
            let is_odd = |head: &[u8]| {
                // The sum of the head of a file with an old kind of note does not hold for all of it.
                const HAS_NOTE: u16 = 0x8;
                let has_note = head[2] == FILE && half(head, 3).is_some_and(|flags| flags & HAS_NOTE != 0);
                let has_sum = are_locked || !has_note && matches!(head[2], MAIN | FILE | END);
                has_sum && half(head, 0) != Some(sum_of(&head[2..]) as u16)
            };
            let (head, after) = match found {
                // Not every version wrote an end, but none stops in the middle of a head.
                Ok(None) if volumes.joined.take(at, SALT)?.iter().any(|&byte| byte != 0) => {
                    return damaged("it ends too early");
                }
                Ok(None) => break,
                Ok(Some((head, after))) if !is_odd(&head) && (0x72..=END).contains(&head[2]) => (head, after),
                Err(error @ Error::Io(_)) => return Err(error),
                _ if are_locked && !is_proven => return Err(Error::WrongPassword),
                _ => return odd_head(),
            };
            is_proven |= are_locked;
            let flags = half(&head, 3).unwrap_or(0);
            let mut data = if flags & HAS_DATA != 0 { word(&head, FIRST).map_or(0, u64::from) } else { 0 };
            match head[2] {
                MAIN => {
                    is_part = flags & IS_PART != 0;
                    if start == 0 && is_part && flags & IS_FIRST == 0 {
                        volumes.lacks_first()?;
                    }
                    are_locked = flags & HAS_LOCKED_HEADS != 0;
                    if are_locked && keys.is_none() {
                        return Err(Error::LockedArchive);
                    }
                }
                FILE => {
                    let Some(file) = File::read(&head, flags) else { return odd_head() };
                    data = file.packed;
                    let (goes_on, is_cut) = (file.goes_on, file.is_cut);
                    members.add(file.member(after, keys.as_mut())?, goes_on, is_cut)?;
                }
                MORE => data = File::read(&head, flags).map_or(data, |file| file.packed),
                END => {
                    has_next = Some(flags & HAS_NEXT != 0);
                    break;
                }
                _ => {}
            }
            at = after.saturating_add(data);
            if at > volumes.joined.length() {
                return damaged("it ends too early");
            }
        }
        // The first ones that were made in parts have no end that tells it.
        let is_there = || volumes.next_path().is_some_and(|path| path.is_file());
        if !members.is_cut && !has_next.unwrap_or_else(|| is_part && is_there()) {
            return Ok((members, is_proven));
        }
        start = volumes.turn()?;
    }
}

struct File {
    name: Vec<u8>,
    is_wide: bool,
    what: What,
    size: u64,
    packed: u64,
    sum: u32,
    changed: Option<i64>,
    version: u8,
    is_packed: bool,
    is_solid: bool,
    is_locked: bool,
    salt: Vec<u8>,
    goes_on: bool,
    is_cut: bool,
}

impl File {
    fn read(head: &[u8], flags: u16) -> Option<Self> {
        const GOES_ON: u16 = 0x1;
        const IS_CUT: u16 = 0x2;
        const IS_LOCKED: u16 = 0x4;
        const IS_SOLID: u16 = 0x10;
        const FOLDER: u16 = 0xE0;
        const IS_LARGE: u16 = 0x100;
        const IS_WIDE: u16 = 0x200;
        const HAS_SALT: u16 = 0x400;
        const HAS_TIMES: u16 = 0x1000;
        const NOT_PACKED: u8 = 0x30;
        const UNIX: u8 = 3;
        const KIND: u32 = 0xF000;
        const LINK: u32 = 0xA000;
        let is = |flag| flags & flag != 0;
        let [packed, size, sum, times, rights] = [7, 11, 16, 20, 28].map(|at| word(head, at));
        let (mut packed, mut size) = (u64::from(packed?), u64::from(size?));
        let [host, version, method] = [15, 24, 25].map(|at| head.get(at).copied());
        let mut at = 32;
        if is(IS_LARGE) {
            packed |= u64::from(word(head, at)?) << 32;
            size |= u64::from(word(head, at + 4)?) << 32;
            at += 8;
        }
        let end = at + usize::from(half(head, 26)?);
        let name = head.get(at..end)?.to_vec();
        at = end;
        let mut salt = Vec::new();
        if is(HAS_SALT) {
            salt = head.get(at..at + SALT)?.to_vec();
            at += SALT;
        }
        // The usual time counts in steps of two seconds.
        const HAS_ODD_SECOND: u16 = 0xC000;
        let more = if is(HAS_TIMES) { half(head, at).unwrap_or(0) } else { 0 };
        let is_odd_second = more & HAS_ODD_SECOND == HAS_ODD_SECOND;
        let times = times?;
        let changed = from_wall_clock((times >> 16) as u16, times as u16).map(|time| time + i64::from(is_odd_second));
        let what = match rights? & KIND {
            _ if flags & FOLDER == FOLDER => What::Folder,
            LINK if host? == UNIX => What::Link,
            _ => What::File,
        };
        Some(Self {
            name,
            is_wide: is(IS_WIDE),
            what,
            size,
            packed,
            sum: sum?,
            changed,
            version: version?,
            is_packed: method? != NOT_PACKED,
            is_solid: is(IS_SOLID),
            is_locked: is(IS_LOCKED),
            salt,
            goes_on: is(GOES_ON),
            is_cut: is(IS_CUT),
        })
    }

    fn member(self, at: u64, keys: Option<&mut Keys>) -> Result<Member> {
        /// Of the first version that packs and locks like this.
        const SINCE: u8 = 29;
        let is_known = self.version >= SINCE;
        let packing = match () {
            () if self.is_packed && is_known => Packing::Four,
            () if self.is_packed || self.is_locked && !is_known => Packing::Unknown,
            () => Packing::None,
        };
        let lock = match keys {
            _ if !self.is_locked || !is_known || self.what != What::File => None,
            Some(keys) => Some(keys.of(&self.salt)?),
            None => return Err(Error::LockedArchive),
        };
        Ok(Member {
            name: if self.is_wide { wide_name(&self.name) } else { from_old_letters(&self.name) },
            what: self.what,
            size: Some(self.size),
            changed: self.changed,
            packing,
            goes_on: self.is_solid,
            pieces: vec![(at, self.packed)],
            lock,
            sums: Sums { short: Some(self.sum), ..Sums::default() },
            copy_of: None,
        })
    }
}

/// The name once in older letters, and behind a zero what they lack: two bits for each letter say how it is written.
fn wide_name(name: &[u8]) -> String {
    const MOST: usize = 1 << 11;
    let Some(end) = name.iter().position(|&byte| byte == 0) else { return from_old_letters(name) };
    let (older, more) = (&name[..end], &name[end + 1..]);
    let mut more = more.iter().copied();
    let mut wide: Vec<u16> = Vec::new();
    let high = u16::from(more.next().unwrap_or(0)) << 8;
    let (mut ways, mut left) = (0, 0);
    while wide.len() < MOST {
        if left == 0 {
            let Some(next) = more.next() else { break };
            (ways, left) = (next, 8);
        }
        left -= 2;
        let Some(first) = more.next() else { break };
        match ways >> left & 3 {
            0 => wide.push(first.into()),
            1 => wide.push(high | u16::from(first)),
            2 => wide.push(u16::from_le_bytes([first, more.next().unwrap_or(0)])),
            _ => {
                let (count, by) = (first & 0x7F, if first & 0x80 != 0 { more.next() } else { None });
                for _ in 0..count + 2 {
                    let same = older.get(wide.len()).copied().unwrap_or(0);
                    wide.push(by.map_or(same.into(), |by| high | u16::from(same.wrapping_add(by))));
                }
            }
        }
    }
    String::from_utf16_lossy(&wide)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_put_together_from_both_ways_it_is_written() {
        assert_eq!(wide_name("ışık.txt".as_bytes()), "ışık.txt");
        // A letter below 256, one with the common upper half, one of its own, and three that are the same in both.
        let ways = 0b00_01_10_11;
        assert_eq!(wide_name(&[b"a??bcd\0\x01"[..].to_vec(), vec![ways, b'a', 0x31, 0x99, 0x8C, 1]].concat()), "aı\u{8C99}bcd");
        // Those that are the same but for a distance.
        assert_eq!(wide_name(&[b"??\0\x04"[..].to_vec(), vec![0b11_00_00_00, 0x80, 1]].concat()), "\u{440}\u{440}");
    }

    #[test]
    fn a_long_password_spoils_its_own_memory() {
        let mut words: Vec<u8> = (0..80).collect();
        let same = words.clone();
        spoil(&mut words, 0);
        assert_eq!(words, same, "all of it went through the sum's own room");
        spoil(&mut words, 60);
        assert_eq!((&words[..4], &words[68..]), (&same[..4], &same[68..]));
        assert_ne!(words[4..68], same[4..68]);
    }
}
