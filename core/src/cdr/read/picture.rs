//! The dots of the pictures in a CorelDRAW file.

use crate::cdr::read::tree::u32_at;
use crate::vector::{Image, Pixels};

/// Places in the record count from here.
const START: usize = 8;

/// The rows of one block, from the top and without what fills them up.
struct Block<'b> {
    model: u32,
    width: usize,
    height: usize,
    bits: usize,
    rows: Vec<&'b [u8]>,
    /// The colours that dots of a few bits name.
    table: &'b [u8],
}

const RGB: u32 = 1;
const CMYK: u32 = 3;

impl<'b> Block<'b> {
    fn read(bytes: &'b [u8], at: usize) -> Option<Self> {
        const HEAD: usize = 78;
        const LARGEST: usize = 1 << 31;
        let block = bytes.get(at..)?;
        if !block.starts_with(b"RI") {
            return None;
        }
        let number = |at: usize| u32_at(block, at).map(|value| value as usize);
        let (dots, width, height, bits, row) = (number(10)?, number(22)?, number(26)?, number(34)?, number(38)?);
        if width == 0 || height == 0 || width.checked_mul(height)? > LARGEST || row < (width.checked_mul(bits)?).div_ceil(8) {
            return None;
        }
        let rows: Vec<&[u8]> = block.get(dots..)?.get(..row.checked_mul(height)?)?.chunks_exact(row).rev().collect();
        Some(Self { model: u32_at(block, 14)?, width, height, bits, rows, table: block.get(HEAD..dots).unwrap_or_default() })
    }

    fn pixels(&self) -> Option<Pixels> {
        let grey = |light: u8| [light; 3];
        let lights = |dot: &dyn Fn(&[u8], usize) -> [u8; 3]| {
            let across = |row: &'b [u8]| (0..self.width).flat_map(move |x| dot(row, x));
            Pixels::Rgb(self.rows.iter().flat_map(|row| across(row).collect::<Vec<_>>()).collect())
        };
        Some(match (self.model, self.bits) {
            (CMYK, 32) => Pixels::Cmyk(self.rows.iter().flat_map(|row| &row[..4 * self.width]).copied().collect()),
            (RGB, 24) | (_, 24) => lights(&|row, x| [row[3 * x + 2], row[3 * x + 1], row[3 * x]]),
            (_, 32) => lights(&|row, x| [row[4 * x + 2], row[4 * x + 1], row[4 * x]]),
            (_, 8) => match self.colors(256) {
                Some(colors) => lights(&|row, x| colors[usize::from(row[x])]),
                None => lights(&|row, x| grey(row[x])),
            },
            (_, 4) => {
                let colors = self.colors(16)?;
                lights(&|row, x| colors[usize::from(row[x / 2] >> (4 * (1 - x % 2)) & 15)])
            }
            (_, 1) => {
                let colors = self.colors(2).unwrap_or_else(|| vec![[255; 3], [0; 3]]);
                lights(&|row, x| colors[usize::from(row[x / 8] >> (7 - x % 8) & 1)])
            }
            _ => return None,
        })
    }

    /// Blue comes first. None if there is no table.
    fn colors(&self, count: usize) -> Option<Vec<[u8; 3]>> {
        /// How many there are, in front of them.
        const HEAD: usize = 4;
        let told = usize::from(u16::from_le_bytes([*self.table.get(2)?, *self.table.get(3)?]));
        let there = if told == 0 { count } else { told.min(count) };
        let table = self.table.get(HEAD..)?;
        let mut colors: Vec<_> = table.chunks_exact(3).take(there).map(|color| [color[2], color[1], color[0]]).collect();
        if colors.len() < there {
            return None;
        }
        colors.resize(count, [0; 3]);
        Some(colors)
    }
}

pub fn image(bytes: &[u8]) -> Option<Image> {
    let place = |at: usize| u32_at(bytes, at).map(|place| place as usize);
    let block = Block::read(bytes, place(20)?.checked_add(START)?)?;
    let alpha = place(24)?.checked_add(START).filter(|at| *at > START).and_then(|at| Block::read(bytes, at));
    // How solid the dots are has to stand for each of them.
    let alpha = alpha.filter(|alpha| (alpha.width, alpha.height) == (block.width, block.height));
    let alpha = alpha.and_then(|alpha| match alpha.bits {
        8 => Some(alpha.rows.iter().flat_map(|row| &row[..alpha.width]).copied().collect()),
        1 => Some(alpha.rows.iter().flat_map(|row| (0..alpha.width).map(|x| (row[x / 8] >> (7 - x % 8) & 1) * 255)).collect()),
        _ => None,
    });
    let pixels = block.pixels()?;
    Some(Image { width: u32::try_from(block.width).ok()?, height: u32::try_from(block.height).ok()?, pixels, alpha })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cdr::bitmap::record;

    #[test]
    fn what_we_write_comes_back() {
        let rgb = Image { width: 1, height: 2, pixels: Pixels::Rgb(vec![1, 2, 3, 4, 5, 6]), alpha: Some(vec![10, 20]) };
        let cmyk = Image { width: 2, height: 1, pixels: Pixels::Cmyk((1..=8).collect()), alpha: None };
        for picture in [rgb, cmyk] {
            let mut bytes = Vec::new();
            record(7, &picture, &mut bytes).unwrap();
            assert_eq!(image(&bytes), Some(picture));
        }
    }
}
