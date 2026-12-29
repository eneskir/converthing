//! ZIP archives whose list of files says in which part each of them begins. The list is written anew, as if they were one
//! file.

use std::path::Path;
use std::sync::Arc;

use super::pieces::{Chain, Joined, Range};
use crate::error::{Result, damaged};

const END: &[u8] = b"PK\x05\x06";
const END_LENGTH: usize = 22;
const PLACE_OF_LARGE_END: &[u8] = b"PK\x06\x07";
const PLACE_LENGTH: usize = 20;
const LARGE_END: &[u8] = b"PK\x06\x06";
const LARGE_END_LENGTH: usize = 56;
const ENTRY: &[u8] = b"PK\x01\x02";
const ENTRY_LENGTH: usize = 46;
/// What stands in a field whose number is too large for it.
const ELSEWHERE: u32 = u32::MAX;
/// The list of a million files needs less.
const LARGEST_LIST: u64 = 1 << 28;

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn half(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn long(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// The end of the archive, which says how many parts come before this one.
pub struct End {
    bytes: Vec<u8>,
    at: usize,
}

impl End {
    /// None when the last part is not whole, or no such archive.
    pub fn of(last: &Joined) -> Result<Option<Self>> {
        let length = (usize::from(u16::MAX) + END_LENGTH + PLACE_LENGTH) as u64;
        let bytes = last.take(last.length().saturating_sub(length), length as usize)?;
        let at = bytes.windows(END_LENGTH).rposition(|window| window.starts_with(END));
        Ok(at.map(|at| Self { bytes, at }))
    }

    pub fn parts_before(&self) -> usize {
        let place = self.place_of_large_end();
        let large = place.and_then(|place| word(place, 16)).map(|parts| parts.saturating_sub(1) as usize);
        large.or(half(&self.bytes, self.at + 4).map(usize::from)).unwrap_or(0)
    }

    fn place_of_large_end(&self) -> Option<&[u8]> {
        let place = &self.bytes[self.at.checked_sub(PLACE_LENGTH)?..self.at];
        Some(place).filter(|place| place.starts_with(PLACE_OF_LARGE_END))
    }

    /// Whether the list should have so many files. Without the large end only the lowest 16 bits of the number are known.
    fn has_count(&self, joined: &Joined, starts: &[u64], count: u64) -> Option<bool> {
        if self.place_of_large_end().is_some() {
            return Some(long(&self.large_end(joined, starts)?, 32)? == count);
        }
        Some(half(&self.bytes[self.at..], 10)? == count as u16)
    }

    fn large_end(&self, joined: &Joined, starts: &[u64]) -> Option<Vec<u8>> {
        let place = self.place_of_large_end()?;
        let at = starts.get(word(place, 4)? as usize)?.checked_add(long(place, 8)?)?;
        joined.take(at, LARGE_END_LENGTH).ok().filter(|end| end.starts_with(LARGE_END))
    }

    /// Where the list lies, in the part of this number, and how long it is.
    fn list(&self, joined: &Joined, starts: &[u64]) -> Option<(u64, u64)> {
        if self.place_of_large_end().is_some() {
            let end = self.large_end(joined, starts)?;
            return Some((starts.get(word(&end, 20)? as usize)?.checked_add(long(&end, 48)?)?, long(&end, 40)?));
        }
        let end = &self.bytes[self.at..];
        Some((starts.get(usize::from(half(end, 6)?))? + u64::from(word(end, 16)?), word(end, 12)?.into()))
    }
}

/// How many parts come before a file that is the last one.
pub fn count_before(last: &Path) -> usize {
    let mut joined = Joined::new();
    let end = joined.add(last).ok().and_then(|_| End::of(&joined).ok().flatten());
    end.as_ref().map_or(0, End::parts_before)
}

/// The parts as one archive.
pub fn whole(joined: &Arc<Joined>, end: &End) -> Result<Chain> {
    let starts: Vec<_> = joined.starts().collect();
    let Some((at, length)) = end
        .list(joined, &starts)
        .filter(|(at, length)| *length <= LARGEST_LIST && at.checked_add(*length).is_some_and(|end| end <= joined.length()))
    else {
        return damaged("the list of its files is not where it should be");
    };
    let list = joined.take(at, length as usize)?;
    let read = anew(&list, &starts).filter(|(_, count)| end.has_count(joined, &starts, *count) == Some(true));
    let Some((list, count)) = read else { return damaged("the list of its files cannot be read") };
    let mut chain = Chain::default();
    chain.add(Range::new(joined, 0, at), at);
    let end = ending(at, list.len() as u64, count);
    chain.hold(list);
    chain.hold(end);
    Ok(chain)
}

/// Refuses an archive in one piece whose list breaks off before all the files that its end tells: the library of Windows
/// would leave the others out without a word. A list that is not where it should be is left to the library, which then
/// goes from file to file.
pub fn check_list(joined: &Joined) -> Result<()> {
    let Some(end) = End::of(joined)? else { return Ok(()) };
    let place = end.list(joined, &[0]).filter(|(at, length)| *length <= LARGEST_LIST && *at < joined.length());
    let Some((at, length)) = place else { return Ok(()) };
    let list = joined.take(at, length as usize)?;
    if !list.starts_with(ENTRY) {
        return Ok(());
    }
    let is_whole = count(&list).is_some_and(|count| end.has_count(joined, &[0], count) == Some(true));
    if is_whole { Ok(()) } else { damaged("the list of its files breaks off") }
}

fn count(mut list: &[u8]) -> Option<u64> {
    let mut count = 0;
    while list.starts_with(ENTRY) {
        let [name, extra, note] = [28, 30, 32].map(|at| half(list, at).map_or(0, usize::from));
        list = list.get(ENTRY_LENGTH + name + extra + note..)?;
        count += 1;
    }
    Some(count)
}

/// The list with places that count from the beginning of the first part, and how many files it has.
fn anew(mut list: &[u8], starts: &[u64]) -> Option<(Vec<u8>, u64)> {
    const LARGE: u16 = 1;
    let (mut made, mut count) = (Vec::with_capacity(list.len()), 0);
    while list.starts_with(ENTRY) {
        let (entry, rest) = list.split_at_checked(ENTRY_LENGTH)?;
        let [name, extra, note] = [28, 30, 32].map(|at| half(entry, at).map_or(0, usize::from));
        let (name, rest) = rest.split_at_checked(name)?;
        let (mut extra, rest) = rest.split_at_checked(extra)?;
        let (note, rest) = rest.split_at_checked(note)?;
        list = rest;

        let (mut large, mut others) = (&[][..], Vec::new());
        while let (Some(kind), Some(length)) = (half(extra, 0), half(extra, 2)) {
            let (field, rest) = extra.split_at_checked(4 + usize::from(length))?;
            if kind == LARGE {
                large = &field[4..]
            } else {
                others.extend(field)
            }
            extra = rest;
        }
        // Only the numbers that do not fit in the entry stand here, always in this order.
        let mut told = Vec::new();
        let mut number = |at| -> Option<u64> {
            let small = word(entry, at)?;
            if small != ELSEWHERE {
                return Some(small.into());
            }
            let number = long(large, 0)?;
            large = &large[8..];
            Some(number)
        };
        for at in [24, 20] {
            let number = number(at)?;
            if word(entry, at)? == ELSEWHERE {
                told.extend(number.to_le_bytes());
            }
        }
        let offset = number(42)?;
        let part = match half(entry, 34)? {
            u16::MAX => word(large, 0)? as usize,
            part => part.into(),
        };
        told.extend(starts.get(part)?.checked_add(offset)?.to_le_bytes());
        others.extend([LARGE.to_le_bytes(), (told.len() as u16).to_le_bytes()].concat());
        others.extend(told);

        let start = made.len();
        made.extend(entry);
        made[start + 30..start + 32].copy_from_slice(&u16::try_from(others.len()).ok()?.to_le_bytes());
        made[start + 34..start + 36].fill(0);
        made[start + 42..start + 46].copy_from_slice(&ELSEWHERE.to_le_bytes());
        made.extend([name, &others, note].concat());
        count += 1;
    }
    Some((made, count))
}

fn ending(at: u64, length: u64, count: u64) -> Vec<u8> {
    const VERSION: u16 = 45;
    let mut end = LARGE_END.to_vec();
    end.extend((LARGE_END_LENGTH as u64 - 12).to_le_bytes());
    end.extend([VERSION, VERSION].map(u16::to_le_bytes).concat());
    end.extend([0; 8]);
    end.extend([count, count, length, at].map(u64::to_le_bytes).concat());
    end.extend(PLACE_OF_LARGE_END);
    end.extend([0; 4]);
    end.extend((at + length).to_le_bytes());
    end.extend(1u32.to_le_bytes());
    end.extend(END);
    end.extend([0; 4]);
    end.extend([u16::MAX; 2].map(u16::to_le_bytes).concat());
    end.extend([ELSEWHERE; 2].map(u32::to_le_bytes).concat());
    end.extend([0; 2]);
    end
}
