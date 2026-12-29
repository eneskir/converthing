//! Pictures in black and white packed as a fax machine sends them (ITU-T T.4 and T.6).

use crate::error::{Result, damaged};

pub struct Settings {
    /// Below 0 every line is told from the one above, at 0 none, above 0 some.
    pub k: i32,
    pub columns: usize,
    /// 0 when the file does not say.
    pub rows: usize,
    pub starts_at_bytes: bool,
    pub black_is_1: bool,
}

/// Codes for runs of 0 to 63 pixels, then for 64, 128 and so on to 1728.
const WHITE: &str = "00110101 000111 0111 1000 1011 1100 1110 1111 10011 10100 00111 01000 001000 000011 110100 110101 101010 \
    101011 0100111 0001100 0001000 0010111 0000011 0000100 0101000 0101011 0010011 0100100 0011000 00000010 00000011 00011010 \
    00011011 00010010 00010011 00010100 00010101 00010110 00010111 00101000 00101001 00101010 00101011 00101100 00101101 00000100 \
    00000101 00001010 00001011 01010010 01010011 01010100 01010101 00100100 00100101 01011000 01011001 01011010 01011011 01001010 \
    01001011 00110010 00110011 00110100 11011 10010 010111 0110111 00110110 00110111 01100100 01100101 01101000 01100111 011001100 \
    011001101 011010010 011010011 011010100 011010101 011010110 011010111 011011000 011011001 011011010 011011011 010011000 \
    010011001 010011010 011000 010011011";
const BLACK: &str = "0000110111 010 11 10 011 0011 0010 00011 000101 000100 0000100 0000101 0000111 00000100 00000111 000011000 \
    0000010111 0000011000 0000001000 00001100111 00001101000 00001101100 00000110111 00000101000 00000010111 00000011000 \
    000011001010 000011001011 000011001100 000011001101 000001101000 000001101001 000001101010 000001101011 000011010010 \
    000011010011 000011010100 000011010101 000011010110 000011010111 000001101100 000001101101 000011011010 000011011011 \
    000001010100 000001010101 000001010110 000001010111 000001100100 000001100101 000001010010 000001010011 000000100100 \
    000000110111 000000111000 000000100111 000000101000 000001011000 000001011001 000000101011 000000101100 000001011010 \
    000001100110 000001100111 0000001111 000011001000 000011001001 000001011011 000000110011 000000110100 000000110101 \
    0000001101100 0000001101101 0000001001010 0000001001011 0000001001100 0000001001101 0000001110010 0000001110011 0000001110100 \
    0000001110101 0000001110110 0000001110111 0000001010010 0000001010011 0000001010100 0000001010101 0000001011010 0000001011011 \
    0000001100100 0000001100101";
/// Codes for 1792, 1856 and so on to 2560, for both colours.
const LONG: &str = "00000001000 00000001100 00000001101 000000010010 000000010011 000000010100 000000010101 000000010110 000000010111 \
    000000011100 000000011101 000000011110 000000011111";
/// How a change of colour is told from the line above: by its distance from the change there, by two runs, or not at all.
const MODES: [(&str, Mode); 9] = [
    ("1", Mode::Near(0)),
    ("011", Mode::Near(1)),
    ("000011", Mode::Near(2)),
    ("0000011", Mode::Near(3)),
    ("010", Mode::Near(-1)),
    ("000010", Mode::Near(-2)),
    ("0000010", Mode::Near(-3)),
    ("001", Mode::Runs),
    ("0001", Mode::Pass),
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Near(isize),
    Runs,
    Pass,
}

/// The longest code.
const LONGEST: usize = 13;

/// What each group of bits starts with: the length of the code and its meaning.
struct Codes<T>(Vec<Option<(usize, T)>>);

impl<T: Copy> Codes<T> {
    fn new<'a>(codes: impl Iterator<Item = (&'a str, T)>) -> Self {
        let mut table = vec![None; 1 << LONGEST];
        for (code, meaning) in codes {
            let open = LONGEST - code.len();
            let start = code.bytes().fold(0, |value, bit| value << 1 | usize::from(bit == b'1')) << open;
            table[start..start + (1 << open)].fill(Some((code.len(), meaning)));
        }
        Self(table)
    }

    fn take(&self, bits: &mut Bits) -> Option<T> {
        let (length, meaning) = self.0[bits.peek(LONGEST)]?;
        bits.at += length;
        (bits.at <= bits.data.len() * 8).then_some(meaning)
    }
}

fn runs(codes: &'static str) -> Codes<usize> {
    let length = |index: usize| if index < 64 { index } else { (index - 63) * 64 };
    let long = LONG.split_whitespace().enumerate().map(|(index, code)| (code, 1792 + index * 64));
    Codes::new(codes.split_whitespace().enumerate().map(|(index, code)| (code, length(index))).chain(long))
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    /// The next bits; after the end come zeros.
    fn peek(&self, count: usize) -> usize {
        let byte = |index: usize| usize::from(*self.data.get(self.at / 8 + index).unwrap_or(&0));
        let next = byte(0) << 16 | byte(1) << 8 | byte(2);
        next >> (24 - self.at % 8 - count) & ((1 << count) - 1)
    }

    fn is_at_end(&self) -> bool {
        self.at >= self.data.len() * 8
    }

    /// Steps over a mark for the end of a line, and the zeros that may fill up the line before it.
    fn take_line_end(&mut self) -> bool {
        const ZEROS: usize = 11;
        if self.peek(ZEROS) != 0 {
            return false;
        }
        while self.peek(1) == 0 {
            if self.is_at_end() {
                return false;
            }
            self.at += 1;
        }
        self.at += 1;
        true
    }
}

struct Decoder<'a> {
    bits: Bits<'a>,
    columns: usize,
    modes: Codes<Mode>,
    /// White and black.
    runs: [Codes<usize>; 2],
}

impl Decoder<'_> {
    fn run(&mut self, color: usize) -> Option<usize> {
        let mut length = 0;
        loop {
            let part = self.runs[color].take(&mut self.bits)?;
            length += part;
            if part < 64 {
                return Some(length);
            }
            if length > self.columns {
                return None;
            }
        }
    }

    /// The places where the colour changes, first to black.
    fn plain_line(&mut self) -> Option<Vec<usize>> {
        let (mut changes, mut at) = (Vec::new(), 0);
        while at < self.columns {
            at += self.run(changes.len() % 2)?;
            changes.push(at.min(self.columns));
        }
        Some(changes)
    }

    fn line_from(&mut self, above: &[usize]) -> Option<Vec<usize>> {
        let mut changes: Vec<usize> = Vec::new();
        // `next` counts the changes above up to the first one that lies to the right and goes to the other colour.
        let (mut at, mut next) = (0, 0);
        let mut is_start = true;
        while at < self.columns {
            let color = changes.len() % 2;
            if next % 2 != color {
                next = if next > 0 { next - 1 } else { 1 };
            }
            while above.get(next).is_some_and(|change| *change <= at && !(is_start && *change == 0)) {
                next += 2;
            }
            let change = |index: usize| *above.get(index).unwrap_or(&self.columns);
            let (first, second) = (change(next), change(next + 1));
            match self.modes.take(&mut self.bits)? {
                Mode::Pass => at = second,
                Mode::Near(distance) => {
                    let place = first.checked_add_signed(distance).filter(|place| *place >= at)?.min(self.columns);
                    changes.push(place);
                    at = place;
                }
                Mode::Runs => {
                    for color in [color, 1 - color] {
                        at = (at + self.run(color)?).min(self.columns);
                        changes.push(at);
                    }
                }
            }
            is_start = false;
        }
        Some(changes)
    }
}

/// The picture with one bit for each pixel, and whether it breaks off. What is missing is white.
pub fn decode(data: &[u8], settings: &Settings) -> Result<(Vec<u8>, bool)> {
    read(data, settings).map(|(picture, is_cut, _)| (picture, is_cut))
}

/// A picture within a file of another kind, where black is 1; also says how many bytes it takes.
pub fn lines_from_above(data: &[u8], (columns, rows): (usize, usize)) -> Result<(Vec<u8>, bool, usize)> {
    let settings = Settings { k: -1, columns, rows, starts_at_bytes: false, black_is_1: true };
    let (picture, is_cut, at) = read(data, &settings)?;
    let mut bits = Bits { data, at };
    // Two marks may end it.
    if bits.take_line_end() {
        bits.take_line_end();
    }
    Ok((picture, is_cut, bits.at.div_ceil(8).min(data.len())))
}

/// Also says where the next bit lies.
fn read(data: &[u8], settings: &Settings) -> Result<(Vec<u8>, bool, usize)> {
    const MOST_COLUMNS: usize = 1 << 20;
    const MOST_BYTES: usize = 1 << 30;
    let Settings { k, columns, rows, starts_at_bytes, black_is_1 } = *settings;
    let row_length = columns.div_ceil(8);
    if columns == 0 || columns > MOST_COLUMNS || rows.saturating_mul(row_length) > MOST_BYTES {
        return damaged("a fax picture of an impossible size");
    }
    let modes = Codes::new(MODES.into_iter());
    let mut decoder = Decoder { bits: Bits { data, at: 0 }, columns, modes, runs: [runs(WHITE), runs(BLACK)] };
    // Black is 1 here until the end.
    let mut out: Vec<u8> = Vec::new();
    let mut above = Vec::new();
    let mut is_whole = true;
    while (rows == 0 || out.len() < rows * row_length) && out.len() < MOST_BYTES {
        if starts_at_bytes {
            decoder.bits.at = decoder.bits.at.next_multiple_of(8);
        }
        let mut is_plain = k == 0;
        let mut marks = 0;
        while decoder.bits.take_line_end() {
            marks += 1;
            if k > 0 {
                is_plain = decoder.bits.peek(1) == 1;
                decoder.bits.at += 1;
            }
        }
        // More than one mark ends the picture; one starts a line.
        if marks > 1 || decoder.bits.is_at_end() {
            break;
        }
        if k > 0 && marks == 0 {
            is_plain = decoder.bits.peek(1) == 1;
            decoder.bits.at += 1;
        }
        let Some(changes) = (if is_plain { decoder.plain_line() } else { decoder.line_from(&above) }) else {
            is_whole = false;
            break;
        };
        let start = out.len();
        out.resize(start + row_length, 0);
        for black in changes.chunks(2) {
            let end = *black.get(1).unwrap_or(&columns);
            for column in black[0]..end {
                out[start + column / 8] |= 0x80 >> (column % 8);
            }
        }
        above = changes;
    }
    let is_cut = !is_whole || out.len() < rows * row_length;
    out.resize(out.len().max(rows * row_length), 0);
    if !black_is_1 {
        out.iter_mut().for_each(|byte| *byte = !*byte);
    }
    Ok((out, is_cut, decoder.bits.at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_code_starts_with_another() {
        for codes in [WHITE, BLACK] {
            let all: Vec<_> = codes.split_whitespace().chain(LONG.split_whitespace()).collect();
            assert_eq!(all.len(), 64 + 27 + 13);
            for (index, code) in all.iter().enumerate() {
                assert!(all.iter().enumerate().all(|(other, longer)| other == index || !longer.starts_with(code)), "{code}");
            }
        }
    }

    #[test]
    fn a_picture_that_breaks_off_is_white_below() {
        let settings = Settings { k: -1, columns: 8, rows: 3, starts_at_bytes: false, black_is_1: true };
        // White 2, black 3, then the rest as above; the next line the same.
        assert_eq!(decode(&[0b0010_1111, 0b0111_1110, 0], &settings).unwrap(), (vec![0b0011_1000, 0b0011_1000, 0], true));
    }
}
