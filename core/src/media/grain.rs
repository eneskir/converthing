//! Keeps something in the grain of a picture or a sound: the lowest bits of its colours or samples, which nobody sees or
//! hears. So it is still there when a program saves it again without a loss and leaves out what it does not know.

use flate2::Crc;

use crate::kind::Kind;

/// What is kept.
#[derive(Debug, PartialEq)]
pub struct Kept {
    pub kind: Kind,
    /// Whether it says less than what was there first.
    pub is_copy: bool,
    pub bytes: Vec<u8>,
}

/// Then: how many bits of each colour it takes, the ending of what is kept, its length and its sum.
const MARK: [u8; 4] = *b"cnVt";
const HEAD: usize = MARK.len() + 1 + 8 + 4 + 4;
/// Beside how many bits it takes: that it is a copy.
const COPY: u8 = 0x80;
/// The head takes one bit of each colour, and so does what follows if that is enough.
const HEAD_COLOURS: usize = HEAD * 8;
/// With three, evenly coloured places would begin to look grainy.
const DEEPEST: usize = 2;

/// How many bytes so many colours can keep.
pub fn room(colours: usize) -> usize {
    colours.saturating_sub(HEAD_COLOURS) * DEEPEST / 8
}

/// Whether it had room.
pub fn put(colours: &mut [u8], Kept { kind, is_copy, bytes }: &Kept) -> bool {
    let Some(free) = colours.len().checked_sub(HEAD_COLOURS) else { return false };
    let Some(depth) = (1..=DEEPEST).find(|depth| bytes.len() * 8 <= free * depth) else { return false };
    let mut ending = kind.endings()[0].as_bytes().to_vec();
    ending.resize(8, b' ');
    let mut sum = Crc::new();
    sum.update(bytes);
    let length = (bytes.len() as u32).to_le_bytes();
    let head = [&MARK[..], &[depth as u8 | if *is_copy { COPY } else { 0 }], &ending, &length, &sum.sum().to_le_bytes()].concat();
    let (first, rest) = colours.split_at_mut(HEAD_COLOURS);
    write(first, 1, &head);
    write(rest, depth, bytes);
    true
}

/// What they keep, if nothing of it was changed.
pub fn take(colours: &[u8]) -> Option<Kept> {
    let (first, rest) = colours.split_at_checked(HEAD_COLOURS)?;
    let head = read(first, 1, HEAD);
    let (mark, head) = head.split_first_chunk::<4>()?;
    let (&[what], head) = head.split_first_chunk::<1>()?;
    let (ending, head) = head.split_first_chunk::<8>()?;
    let (&length, sum) = head.split_first_chunk::<4>()?;
    let (depth, length) = (usize::from(what & !COPY), u32::from_le_bytes(length) as usize);
    if *mark != MARK || !(1..=DEEPEST).contains(&depth) || length > rest.len() * depth / 8 {
        return None;
    }
    let kind = Kind::ending(std::str::from_utf8(ending).ok()?.trim_end())?;
    let bytes = read(rest, depth, length);
    let mut here = Crc::new();
    here.update(&bytes);
    (sum == here.sum().to_le_bytes()).then_some(Kept { kind, is_copy: what & COPY != 0, bytes })
}

fn write(colours: &mut [u8], depth: usize, bytes: &[u8]) {
    let mask = (1 << depth) - 1;
    for (colours, byte) in colours.chunks_mut(8 / depth).zip(bytes) {
        for (at, colour) in colours.iter_mut().enumerate() {
            *colour = *colour & !mask | byte >> (at * depth) & mask;
        }
    }
}

fn read(colours: &[u8], depth: usize, length: usize) -> Vec<u8> {
    let mask = (1 << depth) - 1;
    let byte = |colours: &[u8]| colours.iter().enumerate().fold(0, |byte, (at, colour)| byte | (colour & mask) << (at * depth));
    colours.chunks(8 / depth).take(length).map(byte).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_in_comes_out_and_nobody_sees_it() {
        let colours: Vec<u8> = (0..12_000_u32).map(|at| (at / 3) as u8).collect();
        for (length, most) in [(0, 1), (1000, 1), (room(colours.len()), 3)] {
            let bytes = (0..length).map(|at| (at * 7 % 251) as u8).collect();
            let kept = Kept { kind: Kind::Mp3, is_copy: length > 1000, bytes };
            let mut other = colours.clone();
            assert!(put(&mut other, &kept));
            assert_eq!(take(&other), Some(kept));
            let furthest = colours.iter().zip(&other).map(|(one, other)| one.abs_diff(*other)).max();
            assert!(furthest <= Some(most), "{length}: {furthest:?}");
        }
        let of = |length| Kept { kind: Kind::Mp3, is_copy: false, bytes: vec![1; length] };
        assert!(!put(&mut colours.clone(), &of(room(colours.len()) + 1)));
        assert!(!put(&mut colours[..30].to_vec(), &of(0)));
    }

    #[test]
    fn a_changed_or_a_strange_picture_keeps_nothing() {
        let mut colours = vec![120; 12_000];
        assert_eq!(take(&colours), None);
        assert_eq!(take(&colours[..15]), None);
        put(&mut colours, &Kept { kind: Kind::Wav, is_copy: false, bytes: vec![7; 900] });
        for at in [0, 67, 181, 301, 4501] {
            let mut other = colours.clone();
            other[at] ^= 1;
            assert_eq!(take(&other), None, "{at}");
        }
        colours[11_999] ^= 1;
        assert!(take(&colours).is_some());
    }
}
