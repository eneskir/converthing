//! What the dots of a QR code say.

use crate::charset::{self, Charset};

use super::code;
use super::code::SIGNS;
use super::mending::{Field, QR};
use super::shape::{self, Level, Square, VERSIONS};

/// The text of a code whose dots are all known.
#[cfg(test)]
pub fn read(code: &Square<bool>) -> Option<String> {
    let sure = Square { side: code.side, dots: code.dots.iter().map(|&dot| if dot { 1.0 } else { -1.0 }).collect() };
    told(&sure).map(|told| told.text)
}

pub struct Told {
    pub text: String,
    /// Of a text in several codes: its place, how many there are, and a number that all of them share.
    pub part: Option<(u8, u8, u8)>,
}

/// Reads a code from how dark each dot seems, above zero for dark ones, and further from it the surer it is.
pub fn told(seen: &Square<f32>) -> Option<Told> {
    let flipped =
        || Square { side: seen.side, dots: (0..seen.dots.len()).map(|at| seen.get(at / seen.side, at % seen.side)).collect() };
    upright(seen).or_else(|| upright(&flipped()))
}

fn upright(seen: &Square<f32>) -> Option<Told> {
    let version = (seen.side.checked_sub(17)? / 4).max(1);
    if !VERSIONS.contains(&version) || shape::side(version) != seen.side {
        return None;
    }
    let (level, mask) = format(seen)?;
    let path = shape::path(&shape::fixed(version));
    let bits: Vec<f32> =
        path.iter().map(|&(x, y)| if shape::turns(mask, x, y) { -seen.get(x, y) } else { seen.get(x, y) }).collect();
    let data = whole(&bits, version, level)?;
    let mut bits = Bits { bytes: &data, at: 0 };
    text(&mut bits, version)
}

/// The likeliest level and mask of all, if it is near enough.
fn format(seen: &Square<f32>) -> Option<(Level, u32)> {
    let mut sums = [0.0_f32; 15];
    for (sum, places) in sums.iter_mut().zip(shape::told_format(seen.side)) {
        *sum = places.iter().map(|&(x, y)| seen.get(x, y).clamp(-1.0, 1.0)).sum();
    }
    let near =
        |bits: u32| -> f32 { sums.iter().enumerate().map(|(bit, sum)| if bits >> bit & 1 == 1 { *sum } else { -sum }).sum() };
    let all = Level::ALL.into_iter().flat_map(|level| (0..8).map(move |mask| (level, mask)));
    let best = all.max_by(|&(one, a), &(other, b)| near(shape::format(one, a)).total_cmp(&near(shape::format(other, b))))?;
    (near(shape::format(best.0, best.1)) > 0.0).then_some(best)
}

/// The version that a code with more than 41 dots along a side tells of itself.
pub fn version(seen: &Square<f32>) -> Option<usize> {
    let moved = |at: usize| if at < 6 { at } else { at + seen.side - 17 };
    let bits: Vec<f32> = shape::told_version()
        .map(|places| places.iter().map(|&(x, y)| seen.get(moved(x), moved(y)).clamp(-1.0, 1.0)).sum())
        .collect();
    let misses = |version: usize| {
        let told = shape::version_bits(version);
        bits.iter().enumerate().filter(|&(bit, &sum)| (told >> bit & 1 == 1) != (sum > 0.0)).count()
    };
    (7..=40).min_by_key(|&version| misses(version)).filter(|&version| misses(version) <= 3)
}

/// The data after everything wrong was set right.
fn whole(bits: &[f32], version: usize, level: Level) -> Option<Vec<u8>> {
    let words: Vec<(u8, f32)> = bits
        .chunks_exact(8)
        .map(|bits| {
            let byte = bits.iter().fold(0, |byte, &bit| byte << 1 | u8::from(bit > 0.0));
            (byte, bits.iter().fold(f32::MAX, |least, bit| least.min(bit.abs())))
        })
        .collect();
    let lengths = shape::lengths(version, level);
    let (_, count) = shape::blocks(version, level);
    let mut blocks: Vec<Vec<(u8, f32)>> = vec![Vec::new(); lengths.len()];
    let mut words = words.into_iter();
    for at in 0..*lengths.last()? {
        for (block, _) in blocks.iter_mut().zip(&lengths).filter(|(_, length)| at < **length) {
            block.push(words.next()?);
        }
    }
    for _ in 0..count {
        for block in &mut blocks {
            block.push(words.next()?);
        }
    }
    let mut data = Vec::new();
    for (block, length) in blocks.iter().zip(lengths) {
        data.extend_from_slice(&mended(block, count, &QR)?[..length]);
    }
    Some(data)
}

/// First as if every byte were as sure as the others, then without the least sure ones.
pub fn mended(block: &[(u8, f32)], count: usize, field: &Field) -> Option<Vec<u8>> {
    let bytes: Vec<u8> = block.iter().map(|(byte, _)| *byte).collect();
    let mut order: Vec<usize> = (0..block.len()).collect();
    order.sort_by(|&one, &other| block[one].1.total_cmp(&block[other].1));
    // Some bytes always have to stay as a proof that the rest is right.
    let proof = if count < 14 { 3 } else { 4 };
    [0, count / 4, count / 2, count.saturating_sub(proof)].into_iter().find_map(|lost| {
        let mut bytes = bytes.clone();
        let wrong = field.mend(&mut bytes, count, &order[..lost])?;
        // Those that were left out are no longer a proof.
        (2 * wrong.saturating_sub(lost) + lost + if lost > 0 { 2 } else { 0 } <= count).then_some(bytes)
    })
}

struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn left(&self) -> usize {
        self.bytes.len() * 8 - self.at
    }

    fn take(&mut self, count: usize) -> Option<u32> {
        if self.left() < count {
            return None;
        }
        let value =
            (self.at..self.at + count).fold(0, |value, at| value << 1 | u32::from(self.bytes[at / 8] >> (7 - at % 8) & 1));
        self.at += count;
        Some(value)
    }
}

/// In which letters bytes are meant.
#[derive(Clone, Copy, PartialEq)]
pub enum Letters {
    Found,
    Utf8,
    Latin,
    Japanese,
}

impl Letters {
    /// After the number that codes have for each table of letters.
    pub fn of(number: u32) -> Self {
        match number {
            1 | 3 => Self::Latin,
            20 => Self::Japanese,
            26 => Self::Utf8,
            _ => Self::Found,
        }
    }
}

fn text(bits: &mut Bits, version: usize) -> Option<Told> {
    let class = usize::from(version > 9) + usize::from(version > 26);
    let mut told = Told { text: String::new(), part: None };
    let mut letters = Letters::Found;
    // Bytes that follow each other are read together, as a letter may lie in both.
    let mut bytes: Vec<u8> = Vec::new();
    let mut is_for_trade = false;
    loop {
        let mode = if bits.left() < 4 { 0 } else { bits.take(4)? };
        if mode != 4 {
            told.text += &read_bytes(&std::mem::take(&mut bytes), letters);
        }
        match mode {
            0 => break,
            1 => {
                let mut left = bits.take([10, 12, 14][class])? as usize;
                while left > 0 {
                    let some = left.min(3);
                    let number = bits.take(some * 3 + 1)?;
                    if number >= 10_u32.pow(some as u32) {
                        return None;
                    }
                    told.text += &format!("{number:0some$}");
                    left -= some;
                }
            }
            2 => {
                let mut left = bits.take([9, 11, 13][class])?;
                let from = told.text.len();
                while left > 0 {
                    let number = bits.take(if left > 1 { 11 } else { 6 })? as usize;
                    let signs = if left > 1 { vec![number / 45, number % 45] } else { vec![number] };
                    for sign in signs {
                        told.text.push(char::from(*SIGNS.get(sign)?));
                    }
                    left = left.saturating_sub(2);
                }
                if is_for_trade {
                    let own = told.text.split_off(from);
                    told.text += &own.replace("%%", "\u{1}").replace('%', "\u{1D}").replace('\u{1}', "%");
                }
            }
            3 => {
                let (place, last, sum) = (bits.take(4)? as u8, bits.take(4)? as u8, bits.take(8)? as u8);
                told.part = Some((place, last + 1, sum));
            }
            4 => {
                for _ in 0..bits.take([8, 16, 16][class])? {
                    bytes.push(bits.take(8)? as u8);
                }
            }
            5 => is_for_trade = true,
            9 => {
                is_for_trade = true;
                bits.take(8)?;
            }
            7 => {
                let first = bits.take(8)?;
                let number = match first {
                    0..=127 => first,
                    128..=191 => (first & 63) << 8 | bits.take(8)?,
                    _ => (first & 31) << 16 | bits.take(16)?,
                };
                letters = Letters::of(number);
            }
            8 => {
                for _ in 0..bits.take([8, 10, 12][class])? {
                    let number = bits.take(13)?;
                    told.text += &Charset::JAPANESE.read(&code::joined(number).to_be_bytes()).0;
                }
            }
            _ => return None,
        }
    }
    (!told.text.is_empty()).then_some(told)
}

pub fn read_bytes(bytes: &[u8], letters: Letters) -> String {
    match letters {
        _ if bytes.is_empty() => String::new(),
        Letters::Latin if !bytes.is_ascii() && std::str::from_utf8(bytes).is_err() => {
            bytes.iter().map(|&byte| char::from(byte)).collect()
        }
        Letters::Japanese => Charset::JAPANESE.read(bytes).0,
        Letters::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
        _ => charset::read(bytes, None).text,
    }
}

#[cfg(test)]
mod tests {
    use super::super::code;
    use super::*;

    #[test]
    fn every_size_and_level_is_read_back() {
        for version in VERSIONS {
            for level in Level::ALL {
                let length = shape::room(version, level).1 - 3;
                let text: String = "Şu bağlantı: çöl 点 https://ornek.com/a?b=c ".chars().cycle().take(length / 2).collect();
                let code = code::of(&text, level).unwrap();
                assert_eq!(read(&code).as_deref(), Some(&text[..]), "{version}");
            }
        }
    }

    #[test]
    fn a_damaged_code_is_read_as_far_as_its_level_goes() {
        let code = code::of("HTTPS://EXAMPLE.COM/1234567890", Level::H).unwrap();
        let mut hurt = code.clone();
        for y in 10..15 {
            for x in 9..16 {
                hurt.set(x, y, true);
            }
        }
        assert_eq!(read(&hurt).as_deref(), Some("HTTPS://EXAMPLE.COM/1234567890"));
        let mirrored =
            Square { side: code.side, dots: (0..code.dots.len()).map(|at| code.get(at / code.side, at % code.side)).collect() };
        assert_eq!(read(&mirrored), read(&code));
        assert!(read(&Square::new(21, true)).is_none() && read(&Square::new(22, true)).is_none());
    }
}
