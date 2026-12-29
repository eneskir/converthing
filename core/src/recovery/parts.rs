//! Which parts of one file lie in others: a list of pieces to copy, and the bytes between them.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use crate::error::{Error, Result};

use super::Sink;

/// So many bytes are held at once, of so many places.
const PAGE: usize = 1 << 18;
const PAGES: usize = 8;

/// The files that parts are copied from, as if they followed each other.
pub struct Base {
    files: Vec<(File, u64)>,
    length: u64,
    pages: Vec<(u64, Vec<u8>)>,
}

impl Base {
    pub fn of(first: &Path, second: Option<&Path>) -> Result<Self> {
        let files = [Some(first), second].into_iter().flatten().map(|path| {
            let file = File::open(path)?;
            let length = file.metadata()?.len();
            Ok((file, length))
        });
        let files = files.collect::<io::Result<Vec<_>>>()?;
        Ok(Self { length: files.iter().map(|(_, length)| length).sum(), files, pages: Vec::new() })
    }

    /// What lies here, as far as it is held; nothing behind the end.
    fn at(&mut self, place: u64) -> io::Result<&[u8]> {
        if place >= self.length {
            return Ok(&[]);
        }
        let number = place / PAGE as u64;
        let held = match self.pages.iter().position(|(one, _)| *one == number) {
            Some(held) => held,
            None => {
                let mut page = if self.pages.len() < PAGES { Vec::new() } else { self.pages.remove(0).1 };
                self.read(number * PAGE as u64, &mut page)?;
                self.pages.push((number, page));
                self.pages.len() - 1
            }
        };
        let page = &self.pages[held].1;
        Ok(page.get((place % PAGE as u64) as usize..).unwrap_or_default())
    }

    fn read(&mut self, mut place: u64, page: &mut Vec<u8>) -> io::Result<()> {
        page.clear();
        for (file, length) in &mut self.files {
            if place < *length && page.len() < PAGE {
                file.seek(SeekFrom::Start(place))?;
                file.take((PAGE - page.len()) as u64).read_to_end(page)?;
                place = 0;
            } else {
                place = place.saturating_sub(*length);
            }
        }
        Ok(())
    }

    /// How many bytes from here on are the same as these.
    fn same(&mut self, mut place: u64, mut wanted: &[u8]) -> io::Result<usize> {
        let mut all = 0;
        while !wanted.is_empty() {
            let here = self.at(place)?;
            let length = here.len().min(wanted.len());
            let same = if here[..length] == wanted[..length] {
                length
            } else {
                here.iter().zip(wanted).take_while(|(one, other)| one == other).count()
            };
            all += same;
            if same < length || length == 0 {
                break;
            }
            place += same as u64;
            wanted = &wanted[same..];
        }
        Ok(all)
    }
}

/// Finds a block by its sum. Of several that are alike the first one counts.
struct Table {
    block: usize,
    /// The number of a block, counted from 1.
    places: Vec<u32>,
}

const FACTOR: u64 = 0x9e37_79b9_7f4a_7c15 | 1;

impl Table {
    fn of(base: &mut Base) -> io::Result<Self> {
        /// More blocks than these would take too much memory, so they get larger.
        const MOST: u64 = 1 << 23;
        let block = (base.length / MOST).max(32).next_power_of_two();
        let count = base.length / block;
        let mut table = Self { block: block as usize, places: vec![0; (count * 2 + 16).next_power_of_two() as usize] };
        for number in 0..count {
            let here = base.at(number * block)?;
            // A block lies in one page, since both are powers of two.
            let sum = sum_of(here.get(..table.block).unwrap_or_default());
            let place = table.place(sum);
            if table.places[place] == 0 {
                table.places[place] = number as u32 + 1;
            }
        }
        Ok(table)
    }

    fn place(&self, sum: u64) -> usize {
        ((sum ^ sum >> 29).wrapping_mul(FACTOR) >> 20) as usize & (self.places.len() - 1)
    }

    fn look(&self, sum: u64) -> Option<u64> {
        let number = self.places[self.place(sum)];
        (number > 0).then(|| u64::from(number - 1) * self.block as u64)
    }
}

fn sum_of(block: &[u8]) -> u64 {
    block.iter().fold(0, |sum: u64, &byte| sum.wrapping_mul(FACTOR).wrapping_add(u64::from(byte) + 1))
}

/// Writes how `original` is made of parts of the base. False as soon as more than `most` bytes would have to be held.
pub fn write(base: &mut Base, original: &Path, output: &mut impl Write, most: u64) -> Result<bool> {
    /// So much of the original is looked at in one go.
    const AHEAD: usize = 1 << 22;
    let table = Table::of(base)?;
    let block = table.block;
    let gone = (1..block).fold(1_u64, |power, _| power.wrapping_mul(FACTOR));
    let mut file = File::open(original)?;
    let (mut data, mut is_whole) = (Vec::new(), false);
    // Up to `done` all is said; `at` is where a part is looked for.
    let (mut done, mut at) = (0, 0);
    let mut sum = None;
    let (mut held, mut last) = (0, 0_u64);
    loop {
        if data.len() < at + block && !is_whole {
            data.drain(..done);
            at -= done;
            done = 0;
            let before = data.len();
            Read::by_ref(&mut file).take(AHEAD as u64).read_to_end(&mut data)?;
            is_whole = data.len() == before;
            continue;
        }
        let Some(here) = data.get(at..at + block) else { break };
        let now = *sum.get_or_insert_with(|| sum_of(here));
        // First where the last part would go on, had there been nothing between.
        let next = last + (at - done) as u64;
        let mut found = None;
        for place in [Some(next), table.look(now)].into_iter().flatten() {
            if base.same(place, here)? == block {
                found = Some(place);
                break;
            }
        }
        let Some(mut place) = found else {
            if let Some(&after) = data.get(at + block) {
                let first = (u64::from(data[at]) + 1).wrapping_mul(gone);
                sum = Some(now.wrapping_sub(first).wrapping_mul(FACTOR).wrapping_add(u64::from(after) + 1));
            } else {
                sum = None;
            }
            at += 1;
            if at - done >= AHEAD {
                held += (at - done) as u64;
                if held > most {
                    return Ok(false);
                }
                say(output, &data[done..at], 0, 0)?;
                // With nothing copied, the next part goes on from the same place.
                (done, last) = (at, last + (AHEAD as u64));
            }
            continue;
        };
        while at > done && place > 0 && base.at(place - 1)?.first() == Some(&data[at - 1]) {
            at -= 1;
            place -= 1;
        }
        held += (at - done) as u64;
        if held > most {
            return Ok(false);
        }
        let begin = place;
        let (from, to) = (done, at);
        let mut length = 0;
        // What is said already can go, so a part may be longer than what is held.
        let between = data[from..to].to_vec();
        loop {
            let same = base.same(place, &data[at..])?;
            (length, place, at) = (length + same as u64, place + same as u64, at + same);
            if at < data.len() || is_whole {
                break;
            }
            data.clear();
            at = 0;
            Read::by_ref(&mut file).take(AHEAD as u64).read_to_end(&mut data)?;
            is_whole = data.is_empty();
        }
        say(output, &between, begin, length)?;
        (done, last, sum) = (at, place, None);
    }
    held += (data.len() - done) as u64;
    say(output, &data[done..], 0, 0)?;
    Ok(held <= most)
}

fn say(output: &mut impl Write, between: &[u8], place: u64, length: u64) -> io::Result<()> {
    for number in [between.len() as u64, place, length] {
        write_number(output, number)?;
    }
    output.write_all(between)
}

/// Hands over the original, `bytes` long, made of the base and what was written.
pub fn join(base: &mut Base, parts: &mut impl Read, bytes: u64, tell: Sink) -> Result<()> {
    let damaged = || Error::Damaged("the recovery file is not whole".into());
    let mut left = bytes;
    while left > 0 {
        let mut numbers = [0; 3];
        for number in &mut numbers {
            *number = read_number(parts)?.ok_or_else(damaged)?;
        }
        let [between, mut place, mut length] = numbers;
        if between == 0 && length == 0 || between.checked_add(length).is_none_or(|all| all > left) {
            return Err(damaged());
        }
        left -= between + length;
        let mut rest = between;
        let mut block = vec![0; 1 << 16];
        while rest > 0 {
            let here = block.len().min(usize::try_from(rest).unwrap_or(usize::MAX));
            parts.read_exact(&mut block[..here]).map_err(|_| damaged())?;
            tell(&block[..here])?;
            rest -= here as u64;
        }
        while length > 0 {
            let here = base.at(place)?;
            let here = &here[..here.len().min(usize::try_from(length).unwrap_or(usize::MAX))];
            if here.is_empty() {
                return Err(damaged());
            }
            tell(here)?;
            let copied = here.len() as u64;
            (place, length) = (place + copied, length - copied);
        }
    }
    Ok(())
}

/// Seven bits in each byte, the lowest first.
fn write_number(output: &mut impl Write, mut number: u64) -> io::Result<()> {
    while number > 127 {
        output.write_all(&[number as u8 | 128])?;
        number >>= 7;
    }
    output.write_all(&[number as u8])
}

fn read_number(input: &mut impl Read) -> io::Result<Option<u64>> {
    let mut number = 0;
    for shift in (0..64).step_by(7) {
        let mut byte = [0];
        if input.read(&mut byte)? == 0 {
            return Ok(None);
        }
        number |= u64::from(byte[0] & 127) << shift;
        if byte[0] < 128 {
            return Ok(Some(number));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env::temp_dir;
    use std::fs;

    fn noise(seed: u64, length: usize) -> Vec<u8> {
        let mut state = seed | 1;
        std::iter::repeat_with(|| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .take(length)
        .collect()
    }

    /// What is written, or nothing when it is too much, and what is made of it again.
    fn there_and_back(name: &str, first: &[u8], second: &[u8], original: &[u8], most: u64) -> Option<usize> {
        let folder = temp_dir().join(format!("converthing-parts-{}-{name}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let [one, two, whole] = ["one", "two", "whole"].map(|file| folder.join(file));
        fs::write(&one, first).unwrap();
        fs::write(&two, second).unwrap();
        fs::write(&whole, original).unwrap();
        let mut base = Base::of(&one, Some(&two)).unwrap();
        let mut written = Vec::new();
        let is_written = write(&mut base, &whole, &mut written, most).unwrap();
        let mut again = Vec::new();
        if is_written {
            join(&mut base, &mut written.as_slice(), original.len() as u64, &mut |piece| {
                again.extend_from_slice(piece);
                Ok(())
            })
            .unwrap();
            assert!(again == original, "{name}");
        }
        fs::remove_dir_all(&folder).unwrap();
        is_written.then_some(written.len())
    }

    #[test]
    fn what_lies_in_another_file_is_only_pointed_at() {
        let sound = noise(3, 9_000_000);
        let original = [&noise(5, 44)[..], &sound, b"and an end"].concat();
        assert!(there_and_back("end", b"packed", &sound, &original, 1000).unwrap() < 100);
        // Lines from below to above with two bytes behind each.
        let lines: Vec<u8> = sound
            .chunks(750)
            .take(2000)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .flat_map(|line| [line, &[0, 0]].concat())
            .collect();
        assert!(there_and_back("lines", b"", &sound, &lines, 5000).unwrap() < 20_000);
        let mixed = [&sound[5_000_000..8_000_000], &noise(9, 500), &sound[..3_000_000]].concat();
        assert!(there_and_back("mixed", &sound, b"", &mixed, 1000).unwrap() < 600);
    }

    #[test]
    fn silence_and_little_files_come_back_too() {
        let silence = vec![0; 6_000_000];
        assert!(there_and_back("silence", &silence[..100_000], b"", &silence, 1000).unwrap() < 2000);
        for (name, original) in [("nothing", &b""[..]), ("one", b"x"), ("few", b"only some words")] {
            assert!(there_and_back(name, b"", b"", original, 100).is_some());
        }
    }

    #[test]
    fn what_has_nothing_in_common_is_given_up() {
        assert_eq!(there_and_back("apart", &noise(1, 100_000), b"", &noise(2, 9_000_000), 1_000_000), None);
    }

    #[test]
    fn a_damaged_list_is_told() {
        let mut base = Base { files: Vec::new(), length: 0, pages: Vec::new() };
        for list in [&b""[..], &[0, 0, 0], &[0, 0, 5], &[9, 0, 0, 1], &[255; 12]] {
            assert!(join(&mut base, &mut &*list, 5, &mut |_| Ok(())).is_err());
        }
    }
}
