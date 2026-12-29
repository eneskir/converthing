//! What a player shows of an MP4 or a MOV: every track has a list for it, and its pictures can begin before and end after that.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::Path;

use crate::error::{Error, Result};

/// Lets every track end after so many seconds. The file keeps its length.
pub fn end_after(path: &Path, seconds: f64) -> Result<()> {
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let (place, mut index) = index(&mut file)?;
    shorten(&mut index, seconds).ok_or(Error::Broken)?;
    file.seek(SeekFrom::Start(place))?;
    file.write_all(&index)?;
    Ok(())
}

/// What is in the box `moov`, and where that begins.
fn index(file: &mut File) -> Result<(u64, Vec<u8>)> {
    let mut place = file.seek(SeekFrom::Start(0))?;
    loop {
        let mut head = [0; 8];
        file.read_exact(&mut head)?;
        let mut length = u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]));
        let mut begins = 8;
        if length == 1 {
            let mut long = [0; 8];
            file.read_exact(&mut long)?;
            length = u64::from_be_bytes(long);
            begins = 16;
        }
        if length < begins {
            return Err(Error::Broken);
        }
        if &head[4..] == b"moov" {
            let mut index = Vec::new();
            file.take(length - begins).read_to_end(&mut index)?;
            return Ok((place + begins, index));
        }
        place = file.seek(SeekFrom::Start(place + length))?;
    }
}

fn shorten(index: &mut [u8], seconds: f64) -> Option<()> {
    let all = 0..index.len();
    let movie = find(index, &all, b"mvhd").next()?;
    let is_long = index.get(movie.start)? == &1;
    let each_second = number(index, movie.start + if is_long { 20 } else { 12 }, false)?;
    // A picture that begins where the part ends is not in it any more.
    let most = (seconds * each_second as f64 + 1e-6) as u64;
    let mut longest = 0;
    for track in find(index, &all, b"trak").collect::<Vec<_>>() {
        let head = find(index, &track, b"tkhd").next()?;
        let is_long = index.get(head.start)? == &1;
        let place = head.start + if is_long { 28 } else { 20 };
        let mut length = number(index, place, is_long)?.min(most);
        let lists: Vec<_> = find(index, &track, b"edts").flat_map(|edits| find(index, &edits, b"elst")).collect();
        for list in lists {
            length = shorten_list(index, &list, most)?;
        }
        write(index, place, is_long, length)?;
        longest = longest.max(length);
    }
    write(index, movie.start + if is_long { 24 } else { 16 }, is_long, longest)
}

/// Returns how long the list is now.
fn shorten_list(index: &mut [u8], list: &Range<usize>, most: u64) -> Option<u64> {
    let is_long = index.get(list.start)? == &1;
    let count = number(index, list.start + 4, false)? as usize;
    let mut left = most;
    for entry in 0..count {
        let place = list.start + 8 + entry * if is_long { 20 } else { 12 };
        let length = number(index, place, is_long).filter(|_| place < list.end)?.min(left);
        write(index, place, is_long, length)?;
        left -= length;
    }
    Some(most - left)
}

/// The insides of the boxes of this name that lie directly in `within`.
fn find<'a>(data: &'a [u8], within: &Range<usize>, name: &'static [u8; 4]) -> impl Iterator<Item = Range<usize>> + use<'a> {
    let (mut place, end) = (within.start, within.end);
    std::iter::from_fn(move || {
        while place + 8 <= end {
            let begins = place + 8;
            let length = number(data, place, false)? as usize;
            let is_it = &data[place + 4..begins] == name;
            place = place.checked_add(length).filter(|&next| next >= begins && next <= end)?;
            if is_it {
                return Some(begins..place);
            }
        }
        None
    })
}

fn number(data: &[u8], place: usize, is_long: bool) -> Option<u64> {
    let bytes = data.get(place..place + if is_long { 8 } else { 4 })?;
    Some(bytes.iter().fold(0, |all, &byte| all << 8 | u64::from(byte)))
}

fn write(data: &mut [u8], place: usize, is_long: bool, value: u64) -> Option<()> {
    let bytes = value.to_be_bytes();
    let bytes = if is_long { &bytes[..] } else { &bytes[4..] };
    data.get_mut(place..place + bytes.len())?.copy_from_slice(bytes);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
        [&(body.len() as u32 + 8).to_be_bytes()[..], name, body].concat()
    }

    fn words(numbers: &[u32]) -> Vec<u8> {
        numbers.iter().flat_map(|number| number.to_be_bytes()).collect()
    }

    #[test]
    fn every_track_ends_with_the_part() {
        let index = |movie: u32, track: u32, edits: [u32; 2]| {
            let list = boxed(b"elst", &words(&[0, 2, edits[0], u32::MAX, 0x10000, edits[1], 400, 0x10000]));
            let track = [boxed(b"tkhd", &words(&[0, 0, 0, 1, 0, track, 0])), boxed(b"edts", &list)].concat();
            [boxed(b"mvhd", &words(&[0, 0, 0, 1000, movie, 0])), boxed(b"trak", &track)].concat()
        };
        let mut long = index(5000, 5000, [200, 4800]);
        shorten(&mut long, 3.0).unwrap();
        assert_eq!(long, index(3000, 3000, [200, 2800]));
        shorten(&mut long, 9.0).unwrap();
        assert_eq!(long, index(3000, 3000, [200, 2800]));
    }

    #[test]
    fn damaged_boxes_are_no_reason_to_break_off() {
        assert!(shorten(&mut [], 1.0).is_none());
        let mut short = boxed(b"mvhd", &[0; 6]);
        assert!(shorten(&mut short, 1.0).is_none());
        let mut endless = [0, 0, 0, 0, b'm', b'v', b'h', b'd'];
        assert!(shorten(&mut endless, 1.0).is_none());
    }
}
