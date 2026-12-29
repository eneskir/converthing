//! How Photoshop packs the lines of a channel, in the layers as in the finished picture behind them.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::hands::fill;
use crate::pdf::filter;

/// Lines with the way they are packed in front.
pub struct Packed<'a> {
    pub data: &'a [u8],
    /// Bytes in a line.
    pub line: usize,
    /// Bits of a number.
    pub bits: usize,
    pub rows: usize,
    /// So many lengths of lines stand in front of them, also when fewer lines are wanted.
    pub listed: usize,
    pub is_large: bool,
}

impl Packed<'_> {
    /// All lines, with `missing` where the file ends too early, and whether it does. Nothing if the way is not known.
    pub fn open(&self, missing: u8) -> Option<(Vec<u8>, bool)> {
        let Self { line, rows, .. } = *self;
        let length = line.checked_mul(rows)?;
        let [high, low, packed @ ..] = self.data else { return Some((vec![missing; length], length > 0)) };
        let whole = |mut lines: Vec<u8>| {
            let is_cut = lines.len() < length;
            lines.resize(length, missing);
            (lines, is_cut)
        };
        match (*high, *low) {
            (0, 0) => Some(whole(packed[..packed.len().min(length)].to_vec())),
            (0, 1) => Some(self.runs(packed, missing)),
            (0, 2) => Some(whole(filter::inflate(packed).unwrap_or_default())),
            (0, 3) => {
                let (mut lines, is_cut) = whole(filter::inflate(packed).unwrap_or_default());
                let way = if self.bits == 32 { 3 } else { 2 };
                fill(&mut lines, line, |_, line| add_up(line, way, 1, self.bits / 8));
                Some((lines, is_cut))
            }
            _ => None,
        }
    }

    fn runs(&self, packed: &[u8], missing: u8) -> (Vec<u8>, bool) {
        let size = if self.is_large { 4 } else { 2 };
        let mut from = self.listed * size;
        let mut places = Vec::with_capacity(self.rows);
        for row in 0..self.rows {
            let length = packed.get(row * size..(row + 1) * size).unwrap_or_default();
            let length = length.iter().fold(0, |length, &byte| length << 8 | usize::from(byte));
            places.push((from, length));
            from += length;
        }
        let is_cut = AtomicBool::new(false);
        let mut lines = vec![missing; self.line * self.rows];
        fill(&mut lines, self.line, |row, line| {
            let (from, length) = places[row];
            let unpacked = filter::run_length(packed.get(from..from + length).unwrap_or_default());
            let length = unpacked.len().min(line.len());
            line[..length].copy_from_slice(&unpacked[..length]);
            is_cut.fetch_or(length < line.len(), Ordering::Relaxed);
        });
        (lines, is_cut.into_inner())
    }
}

/// Sums up a line in which each number is told from the same one of the dot before. With `way` 3 the numbers are fractions,
/// and their highest bytes stand together, then the next ones.
pub fn add_up(line: &mut [u8], way: usize, samples: usize, bytes: usize) {
    if way == 3 {
        for at in samples..line.len() {
            line[at] = line[at].wrapping_add(line[at - samples]);
        }
        let apart = line.to_vec();
        let count = line.len() / bytes;
        for (at, byte) in line.iter_mut().enumerate() {
            *byte = apart[at % bytes * count + at / bytes];
        }
        return;
    }
    let step = samples * bytes;
    match bytes {
        1 => (step..line.len()).for_each(|at| line[at] = line[at].wrapping_add(line[at - step])),
        2 | 4 | 8 => {
            for at in (step..line.len()).step_by(bytes) {
                let number = |at: usize| line[at..at + bytes].iter().fold(0_u64, |all, &byte| all << 8 | u64::from(byte));
                let sum = number(at).wrapping_add(number(at - step)).to_be_bytes();
                line[at..at + bytes].copy_from_slice(&sum[8 - bytes..]);
            }
        }
        _ => (),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_opened_in_every_way() {
        let open = |data: &[u8], bits: usize| {
            Packed { data, line: 2 * bits / 8, bits, rows: 2, listed: 2, is_large: false }.open(9).unwrap()
        };
        assert_eq!(open(&[0, 0, 1, 2, 3, 4], 8), (vec![1, 2, 3, 4], false));
        assert_eq!(open(&[0, 0, 1, 2, 3], 8), (vec![1, 2, 3, 9], true));
        assert_eq!(open(&[0, 1, 0, 2, 0, 3, 255, 7, 1, 5, 6], 8), (vec![7, 7, 5, 6], false));
        assert_eq!(open(&[0, 1, 0, 2, 0, 90, 255, 7], 8), (vec![7, 7, 9, 9], true));
        assert_eq!(open(&[], 8), (vec![9; 4], true));
        let told = Packed { data: &[0, 7, 1], line: 1, bits: 8, rows: 1, listed: 1, is_large: false }.open(0);
        assert!(told.is_none());
    }

    #[test]
    fn numbers_told_from_the_one_before_are_summed_up() {
        let mut line = [1, 1, 255, 3];
        add_up(&mut line, 2, 1, 1);
        assert_eq!(line, [1, 2, 1, 4]);
        let mut line = [0, 255, 0, 1];
        add_up(&mut line, 2, 1, 2);
        assert_eq!(line, [0, 255, 1, 0]);
        let mut line = [63, 0, 65, 0, 0, 0, 0, 0];
        add_up(&mut line, 3, 1, 4);
        assert_eq!(line, [63, 128, 128, 128, 63, 128, 128, 128]);
    }
}
