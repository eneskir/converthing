//! Text to a QR code, as small as it can be.

use std::collections::HashMap;
use std::sync::LazyLock;

use crate::charset::Charset;

use super::mending;
use super::shape::{self, Level, Square, VERSIONS};

/// How a piece of the text is written down.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Digits,
    Signs,
    Bytes,
    Kanji,
}

const MODES: [Mode; 4] = [Mode::Digits, Mode::Signs, Mode::Bytes, Mode::Kanji];
pub const SIGNS: &[u8; 45] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";

impl Mode {
    fn told(self) -> u32 {
        [1, 2, 4, 8][self as usize]
    }

    /// How many bits say the length of a piece.
    fn length_bits(self, version: usize) -> usize {
        let class = length_class(version);
        [[10, 12, 14], [9, 11, 13], [8, 16, 16], [8, 10, 12]][self as usize][class]
    }

    /// What a letter takes, in sixths of a bit.
    fn cost(self, letter: char) -> Option<usize> {
        match self {
            Self::Digits => letter.is_ascii_digit().then_some(20),
            Self::Signs => sign(letter).map(|_| 33),
            Self::Bytes => Some(letter.len_utf8() * 48),
            Self::Kanji => kanji(letter).map(|_| 78),
        }
    }
}

/// Lengths take more bits in larger codes, in three steps.
fn length_class(version: usize) -> usize {
    usize::from(version > 9) + usize::from(version > 26)
}

fn sign(letter: char) -> Option<u32> {
    SIGNS.iter().position(|&sign| char::from(sign) == letter).map(|at| at as u32)
}

/// The numbers of Japanese letters in thirteen bits.
static KANJI: LazyLock<HashMap<char, u32>> = LazyLock::new(|| {
    let numbers = (0..1 << 13).rev().map(|number| (number, joined(number)));
    let letter = |bytes: u16| Charset::JAPANESE.read(&bytes.to_be_bytes()).0.chars().next();
    // Where a letter stands twice, the first place is the usual one.
    numbers
        .filter_map(|(number, bytes)| Some((letter(bytes).filter(|&letter| letter != char::REPLACEMENT_CHARACTER)?, number)))
        .collect()
});

/// The two bytes of Shift JIS that such a number stands for.
pub fn joined(number: u32) -> u16 {
    let joined = ((number / 0xC0) << 8) | (number % 0xC0);
    (joined + if joined < 0x1F00 { 0x8140 } else { 0xC140 }) as u16
}

fn kanji(letter: char) -> Option<u32> {
    KANJI.get(&letter).copied()
}

#[derive(Default)]
struct Bits(Vec<bool>);

impl Bits {
    fn put(&mut self, value: u32, count: usize) {
        self.0.extend((0..count).rev().map(|bit| value >> bit & 1 == 1));
    }
}

/// The text in the pieces that take the fewest bits together.
fn pieces(letters: &[char], version: usize) -> Vec<(Mode, Vec<char>)> {
    const MANY: usize = usize::MAX / 2;
    let whole = |sixths: usize| sixths.div_ceil(6) * 6;
    let heads = MODES.map(|mode| (4 + mode.length_bits(version)) * 6);
    let mut costs = heads;
    // For each letter and each mode it may end in, the mode that it was written in.
    let mut ways: Vec<[usize; 4]> = Vec::with_capacity(letters.len());
    for &letter in letters {
        let mut next = [MANY; 4];
        let mut way = [0, 1, 2, 3];
        for (at, mode) in MODES.iter().enumerate() {
            if let Some(cost) = mode.cost(letter) {
                next[at] = costs[at].saturating_add(cost).min(MANY);
            }
        }
        let before = next;
        for (to, head) in heads.iter().enumerate() {
            for (from, &cost) in before.iter().enumerate() {
                let cost = whole(cost) + head;
                if cost < next[to] {
                    (next[to], way[to]) = (cost, from);
                }
            }
        }
        costs = next;
        ways.push(way);
    }
    let mut mode = (0..4).min_by_key(|&at| costs[at]).unwrap_or(2);
    let mut modes = vec![0; letters.len()];
    for (at, way) in ways.iter().enumerate().rev() {
        mode = way[mode];
        modes[at] = mode;
    }
    let mut pieces: Vec<(Mode, Vec<char>)> = Vec::new();
    for (&letter, mode) in letters.iter().zip(modes) {
        match pieces.last_mut().filter(|(last, _)| *last == MODES[mode]) {
            Some((_, piece)) => piece.push(letter),
            None => pieces.push((MODES[mode], vec![letter])),
        }
    }
    pieces
}

/// The bits of these pieces, unless one is too long for the version.
fn bits(pieces: &[(Mode, Vec<char>)], version: usize) -> Option<Vec<bool>> {
    let mut bits = Bits::default();
    for (mode, letters) in pieces {
        let count = if *mode == Mode::Bytes { letters.iter().map(|letter| letter.len_utf8()).sum() } else { letters.len() };
        let room = mode.length_bits(version);
        if count >> room > 0 {
            return None;
        }
        bits.put(mode.told(), 4);
        bits.put(count as u32, room);
        match mode {
            Mode::Digits => {
                for some in letters.chunks(3) {
                    bits.put(
                        some.iter().fold(0, |number, digit| number * 10 + digit.to_digit(10).unwrap_or(0)),
                        some.len() * 3 + 1,
                    );
                }
            }
            Mode::Signs => {
                for some in letters.chunks(2) {
                    let number = some.iter().fold(0, |number, &letter| number * 45 + sign(letter).unwrap_or(0));
                    bits.put(number, some.len() * 5 + 1);
                }
            }
            Mode::Bytes => letters.iter().collect::<String>().bytes().for_each(|byte| bits.put(byte.into(), 8)),
            Mode::Kanji => letters.iter().for_each(|&letter| bits.put(kanji(letter).unwrap_or(0), 13)),
        }
    }
    Some(bits.0)
}

/// The smallest code of the text with this level at least, or `None` if it is too long for any.
pub fn of(text: &str, least: Level) -> Option<Square<bool>> {
    let letters: Vec<char> = text.chars().collect();
    let mut taken: Option<(usize, Vec<bool>)> = None;
    for version in VERSIONS {
        let bits = match taken.take() {
            Some((class, bits)) if class == length_class(version) => bits,
            _ => match bits(&pieces(&letters, version), version) {
                Some(bits) => bits,
                None => continue,
            },
        };
        let fits = |level: Level| bits.len() <= shape::room(version, level).1 * 8;
        // Where a stronger level costs no room, it is taken.
        if let Some(level) = Level::ALL.into_iter().rev().find(|&level| level >= least && fits(level)) {
            return Some(drawn(&words(bits, version, level), version, level, None));
        }
        taken = Some((length_class(version), bits));
    }
    None
}

/// The bytes of the data and those that mend them, in the order in which they are drawn.
fn words(mut bits: Vec<bool>, version: usize, level: Level) -> Vec<u8> {
    let (all, room) = shape::room(version, level);
    bits.resize((bits.len() + 4).min(room * 8).next_multiple_of(8), false);
    let mut data: Vec<u8> = bits.chunks(8).map(|byte| byte.iter().fold(0, |value, &bit| value << 1 | u8::from(bit))).collect();
    data.extend([0xEC, 0x11].into_iter().cycle().take(room - data.len()));
    let (_, count) = shape::blocks(version, level);
    let mut rest = &data[..];
    let mut blocks = Vec::new();
    for length in shape::lengths(version, level) {
        let (block, after) = rest.split_at(length);
        rest = after;
        blocks.push((block, mending::QR.of(block, count)));
    }
    let longest = blocks.last().map_or(0, |(block, _)| block.len());
    let mut words = Vec::with_capacity(all);
    for at in 0..longest {
        words.extend(blocks.iter().filter_map(|(block, _)| block.get(at)));
    }
    for at in 0..count {
        words.extend(blocks.iter().map(|(_, mending)| mending[at]));
    }
    words
}

/// With the mask that makes it easiest to read, unless one is named.
fn drawn(words: &[u8], version: usize, level: Level, mask: Option<u32>) -> Square<bool> {
    let fixed = shape::fixed(version);
    let path = shape::path(&fixed);
    let bits = words.iter().flat_map(|word| (0..8).rev().map(move |bit| word >> bit & 1 == 1)).chain(std::iter::repeat(false));
    let mut plain = Square { side: fixed.side, dots: fixed.dots.iter().map(|dot| dot.unwrap_or(false)).collect() };
    for (&(x, y), bit) in path.iter().zip(bits) {
        plain.set(x, y, bit);
    }
    if version >= 7 {
        let told = shape::version_bits(version);
        let moved = |at: usize| if at < 6 { at } else { at + fixed.side - 17 };
        for (bit, places) in shape::told_version().enumerate() {
            for (x, y) in places {
                plain.set(moved(x), moved(y), told >> bit & 1 == 1);
            }
        }
    }
    let masked = |mask: u32| {
        let mut code = plain.clone();
        for &(x, y) in path.iter().filter(|&&(x, y)| shape::turns(mask, x, y)) {
            code.set(x, y, !code.get(x, y));
        }
        let told = shape::format(level, mask);
        for (bit, places) in shape::told_format(fixed.side).enumerate() {
            for (x, y) in places {
                code.set(x, y, told >> bit & 1 == 1);
            }
        }
        code
    };
    match mask {
        Some(mask) => masked(mask),
        None => (0..8).map(masked).min_by_key(penalty).unwrap_or(plain),
    }
}

/// How hard a code is to read, by the rules of the standard.
fn penalty(code: &Square<bool>) -> usize {
    let side = code.side;
    let mut sum = 0;
    for is_across in [true, false] {
        for row in 0..side {
            let line: Vec<bool> = (0..side).map(|at| if is_across { code.get(at, row) } else { code.get(row, at) }).collect();
            sum +=
                line.chunk_by(|one, next| one == next).map(|run| if run.len() >= 5 { run.len() - 2 } else { 0 }).sum::<usize>();
            sum += 40 * like_corners(&line);
        }
    }
    for y in 0..side - 1 {
        for x in 0..side - 1 {
            let one = code.get(x, y);
            if [(x + 1, y), (x, y + 1), (x + 1, y + 1)].iter().all(|&(x, y)| code.get(x, y) == one) {
                sum += 3;
            }
        }
    }
    let dark = code.dots.iter().filter(|&&dot| dot).count();
    sum + (dark * 20).abs_diff(side * side * 10) / (side * side) * 10
}

/// How often a line looks like the middle of a large square, with four light dots before or behind it. Around the code it
/// is light.
fn like_corners(line: &[bool]) -> usize {
    const CORNER: [bool; 7] = [true, false, true, true, true, false, true];
    let is_light = |from: isize| (from..from + 4).all(|at| usize::try_from(at).ok().and_then(|at| line.get(at)) != Some(&true));
    let places = line.windows(7).enumerate().filter(|(_, some)| **some == CORNER);
    places.map(|(at, _)| usize::from(is_light(at as isize - 4)) + usize::from(is_light(at as isize + 7))).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example of the standard, in its annex.
    #[test]
    fn eight_digits_become_the_code_that_the_standard_shows() {
        let letters: Vec<char> = "01234567".chars().collect();
        let words = words(bits(&pieces(&letters, 1), 1).unwrap(), 1, Level::M);
        let expected =
            [0x10, 0x20, 0x0C, 0x56, 0x61, 0x80, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xA5, 0x24, 0xD4];
        assert_eq!(words[..19], expected);
        assert_eq!(shape::format(Level::M, 2), 0b101_1110_0111_1100);
        let code = drawn(&words, 1, Level::M, Some(2));
        assert_eq!(super::super::told::read(&code).as_deref(), Some("01234567"));
    }

    #[test]
    fn pieces_take_the_fewest_bits() {
        let modes = |text: &str| {
            let letters: Vec<char> = text.chars().collect();
            pieces(&letters, 1).into_iter().map(|(mode, piece)| (mode, piece.len())).collect::<Vec<_>>()
        };
        assert_eq!(modes("HTTPS://EXAMPLE.COM/12"), [(Mode::Signs, 22)]);
        assert_eq!(modes("abc12"), [(Mode::Bytes, 5)]);
        assert_eq!(modes("abc1234567890123"), [(Mode::Bytes, 3), (Mode::Digits, 13)]);
        assert_eq!(modes("点茗点茗"), [(Mode::Kanji, 4)]);
        assert_eq!(kanji('点'), Some(0xD9F));
        assert_eq!(kanji('茗'), Some(0x1AAA));
        assert_eq!(kanji('a'), None);
    }

    #[test]
    fn a_code_is_as_small_as_the_text_lets_it_be() {
        let side = |length: usize, level| of(&"a".repeat(length), level).map(|code| code.side);
        assert_eq!([side(14, Level::M), side(15, Level::M), side(17, Level::L)], [Some(21), Some(25), Some(21)]);
        assert_eq!([side(2953, Level::L), side(2954, Level::L), side(1273, Level::H)], [Some(177), None, Some(177)]);
        assert_eq!(of(&"1".repeat(7089), Level::L).map(|code| code.side), Some(177));
    }
}
