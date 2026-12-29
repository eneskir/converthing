//! What a text looks like as a Data Matrix code.

use super::super::mending;
use super::super::shape::Square;
use super::shape::{Dot, SIZES, SQUARES, Size};

/// How bytes are packed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// One letter or two digits in a byte.
    Plain,
    /// Three letters in two bytes: capital ones, or small ones.
    Three { is_small: bool },
    /// As they are.
    Bytes,
}

/// Leads into letters after another table, which is told as its number and one.
const TABLE: u8 = 241;
const UTF8: u8 = 26;
const PAD: u8 = 129;
const BACK: u8 = 254;
const LONG: usize = 250;

/// The smallest square that holds the text. None if there is no such.
pub fn of(text: &str) -> Option<Square<bool>> {
    let mut data = Vec::new();
    // Readers take bytes for western letters if nothing else is said.
    let western: Option<Vec<u8>> = text.chars().map(|letter| u8::try_from(u32::from(letter)).ok()).collect();
    let bytes = western.unwrap_or_else(|| {
        data.extend([TABLE, UTF8 + 1]);
        text.as_bytes().to_vec()
    });
    let ends_in_three = pack(&bytes, &mut data);
    let squares = &SIZES[..SQUARES];
    // The way back is not told where the code ends.
    if ends_in_three && squares.iter().any(|size| size.data + 1 == data.len()) {
        data.pop();
    }
    let size = squares.iter().find(|size| size.data >= data.len())?;
    Some(drawn(size, &filled(data, size.data)))
}

/// With bytes that say nothing up to its end.
fn filled(mut data: Vec<u8>, length: usize) -> Vec<u8> {
    if data.len() < length {
        data.push(PAD);
    }
    while data.len() < length {
        let value = usize::from(PAD) + 149 * (data.len() + 1) % 253 + 1;
        data.push((if value > 254 { value - 254 } else { value }) as u8);
    }
    data
}

fn drawn(size: &Size, data: &[u8]) -> Square<bool> {
    let mut bytes = data.to_vec();
    bytes.resize(size.data + size.mending, 0);
    for block in 0..size.blocks {
        let own: Vec<u8> = data.iter().skip(block).step_by(size.blocks).copied().collect();
        let places = (size.data..bytes.len()).filter(|at| at % size.blocks == block);
        for (at, byte) in places.zip(mending::MATRIX.of(&own, size.mending / size.blocks)) {
            bytes[at] = byte;
        }
    }
    let is_dark = |dot: Dot| match dot {
        Dot::Fixed(is_dark) => is_dark,
        Dot::Bit(byte, bit) => bytes[byte] >> (7 - bit) & 1 == 1,
    };
    Square { side: size.wide, dots: size.dots().into_iter().map(is_dark).collect() }
}

/// The shortest of all ways to say these bytes. Says whether it ends with the way back from three letters in two bytes.
fn pack(bytes: &[u8], data: &mut Vec<u8>) -> bool {
    // The fewest bytes that say everything up to a place, and the last step there: where it began, and how.
    let mut best: Vec<(usize, usize, Way)> = vec![(usize::MAX, 0, Way::Plain); bytes.len() + 1];
    best[0].0 = 0;
    let is_digit = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_digit);
    for from in 0..bytes.len() {
        let so_far = best[from].0;
        let mut step = |to: usize, more: usize, way: Way| {
            if so_far + more < best[to].0 {
                best[to] = (so_far + more, from, way);
            }
        };
        if is_digit(from) && is_digit(from + 1) {
            step(from + 2, 1, Way::Plain);
        }
        step(from + 1, 1 + usize::from(!bytes[from].is_ascii()), Way::Plain);
        for is_small in [false, true] {
            let mut count = 0;
            for (at, &byte) in bytes.iter().enumerate().skip(from) {
                count += values(byte, is_small).len();
                if count % 3 == 0 {
                    step(at + 1, 2 + count / 3 * 2, Way::Three { is_small });
                }
            }
        }
        for to in from + 1..=bytes.len() {
            step(to, 1 + length(to - from).len() + to - from, Way::Bytes);
        }
    }
    let mut steps = Vec::new();
    let mut to = bytes.len();
    while to > 0 {
        let (_, from, way) = best[to];
        steps.push((from, to, way));
        to = from;
    }
    let ends_in_three = steps.first().is_some_and(|(_, _, way)| matches!(way, Way::Three { .. }));
    for (from, to, way) in steps.into_iter().rev() {
        let own = &bytes[from..to];
        match way {
            Way::Plain if own.len() == 2 => data.push(130 + (own[0] - b'0') * 10 + (own[1] - b'0')),
            Way::Plain if own[0].is_ascii() => data.push(own[0] + 1),
            Way::Plain => data.extend([235, own[0] - 127]),
            Way::Three { is_small } => {
                data.push(if is_small { 239 } else { 230 });
                let values: Vec<u8> = own.iter().flat_map(|&byte| values(byte, is_small)).collect();
                for three in values.chunks_exact(3) {
                    let sum = u16::from(three[0]) * 1600 + u16::from(three[1]) * 40 + u16::from(three[2]) + 1;
                    data.extend(sum.to_be_bytes());
                }
                data.push(BACK);
            }
            Way::Bytes => {
                data.push(231);
                for byte in length(own.len()).into_iter().chain(own.iter().copied()) {
                    data.push(byte.wrapping_add((149 * (data.len() + 1) % 255 + 1) as u8));
                }
            }
        }
    }
    ends_in_three
}

/// How the number of bytes is told.
fn length(count: usize) -> Vec<u8> {
    if count < LONG { vec![count as u8] } else { vec![(count / LONG + LONG - 1) as u8, (count % LONG) as u8] }
}

/// A byte where three letters go into two bytes.
fn values(byte: u8, is_small: bool) -> Vec<u8> {
    let is_own = if is_small { byte.is_ascii_lowercase() } else { byte.is_ascii_uppercase() };
    match byte {
        128.. => [vec![1, 30], values(byte - 128, is_small)].concat(),
        b' ' => vec![3],
        b'0'..=b'9' => vec![byte - b'0' + 4],
        _ if is_own => vec![byte.to_ascii_lowercase() - b'a' + 14],
        0..=31 => vec![0, byte],
        33..=47 => vec![1, byte - 33],
        58..=64 => vec![1, byte - 58 + 15],
        91..=95 => vec![1, byte - 91 + 22],
        b'A'..=b'Z' => vec![2, byte - 64],
        _ => vec![2, byte - 96],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_of_the_standard() {
        let mut data = Vec::new();
        pack(b"123456", &mut data);
        assert_eq!(data, [142, 164, 186]);
        assert_eq!(mending::MATRIX.of(&data, 5), [114, 25, 5, 88, 102]);
        let code = of("123456").unwrap();
        let of_row = |row: &[bool]| -> String { row.iter().map(|&dot| if dot { '#' } else { '.' }).collect() };
        let rows: Vec<String> = code.dots.chunks(code.side).map(of_row).collect();
        assert_eq!((rows[0].as_str(), rows[9].as_str(), code.side), ("#.#.#.#.#.", "##########", 10));
    }

    #[test]
    fn the_shortest_way_is_taken() {
        let packed = |text: &str| {
            let mut data = Vec::new();
            pack(text.as_bytes(), &mut data);
            data.len()
        };
        assert_eq!((packed("ABCDEF"), packed("abcdefghi"), packed("0123456789"), packed("A1")), (6, 8, 5, 2));
        assert!(of(&"9".repeat(3116)).is_some() && of(&"9".repeat(3117)).is_none());
    }
}
