//! What the dots of a Data Matrix code say.

use super::super::mending;
use super::super::told::{Letters, Told, mended, read_bytes};
use super::shape::{Dot, Size};

/// Reads a code from how dark each dot seems, above zero for dark ones, and further from it the surer it is.
pub fn told(seen: &[f32], size: &Size) -> Option<Told> {
    let mut words = vec![(0_u8, f32::MAX); size.data + size.mending];
    for (dot, &dark) in size.dots().into_iter().zip(seen) {
        if let Dot::Bit(byte, bit) = dot {
            let (word, sure) = &mut words[byte];
            *word |= u8::from(dark > 0.0) << (7 - bit);
            *sure = sure.min(dark.abs());
        }
    }
    let mut data = vec![0; size.data];
    for block in 0..size.blocks {
        let own: Vec<_> = words.iter().skip(block).step_by(size.blocks).copied().collect();
        let whole = mended(&own, size.mending / size.blocks, &mending::MATRIX)?;
        for (place, byte) in data.iter_mut().skip(block).step_by(size.blocks).zip(whole) {
            *place = byte;
        }
    }
    text(&data)
}

fn text(data: &[u8]) -> Option<Told> {
    /// Parts the fields of a parcel or a medicine.
    const FIELD: u8 = 0x1D;
    let mut told = Told { text: String::new(), part: None };
    let mut letters = Letters::Found;
    // Bytes that follow each other are read together, as a letter may lie in several.
    let mut bytes: Vec<u8> = Vec::new();
    let (mut at, mut more) = (0, 0);
    let mut is_parcel = false;
    while let Some(&word) = data.get(at) {
        at += 1;
        match word {
            1..=128 => bytes.push(word - 1 + std::mem::take(&mut more)),
            129 => break,
            130..=229 => bytes.extend(format!("{:02}", word - 130).into_bytes()),
            230 => at = threes(data, at, Set::Capital, &mut bytes)?,
            238 => at = threes(data, at, Set::Trade, &mut bytes)?,
            239 => at = threes(data, at, Set::Small, &mut bytes)?,
            231 => {
                let plain = |at: usize| Some(data.get(at)?.wrapping_sub((149 * (at + 1) % 255 + 1) as u8));
                let first = usize::from(plain(at)?);
                at += 1;
                let count = match first {
                    0 => data.len() - at,
                    1..=249 => first,
                    _ => {
                        at += 1;
                        (first - 249) * 250 + usize::from(plain(at - 1)?)
                    }
                };
                for place in at..at + count {
                    bytes.push(plain(place)?);
                }
                at += count;
            }
            // In front it only says that there are such fields.
            232 if !(bytes.is_empty() && told.text.is_empty()) => bytes.push(FIELD),
            232 | 234 => {}
            233 => {
                let &[place, one, other] = data.get(at..at + 3)? else { return None };
                at += 3;
                let count = 17_u8.checked_sub(place & 15).filter(|count| (2..=16).contains(count))?;
                told.part = Some((place >> 4, count, one ^ other));
            }
            235 => more = 128,
            236 | 237 => {
                bytes.extend(b"[)>\x1E0");
                bytes.extend([if word == 236 { b'5' } else { b'6' }, FIELD]);
                is_parcel = true;
            }
            240 => at = fours(data, at, &mut bytes),
            241 => {
                told.text += &read_bytes(&std::mem::take(&mut bytes), letters);
                let first = u32::from(*data.get(at)?);
                at += if first < 128 {
                    1
                } else if first < 192 {
                    2
                } else {
                    3
                };
                letters = Letters::of(first.checked_sub(1)?);
            }
            _ => return None,
        }
    }
    if is_parcel {
        bytes.extend(b"\x1E\x04");
    }
    told.text += &read_bytes(&bytes, letters);
    (!told.text.is_empty()).then_some(told)
}

#[derive(Clone, Copy, PartialEq)]
enum Set {
    Capital,
    Small,
    Trade,
}

/// Three letters in two bytes. Returns where that ends.
fn threes(data: &[u8], mut at: usize, set: Set, bytes: &mut Vec<u8>) -> Option<usize> {
    let (mut shift, mut more) = (None, 0);
    while let (Some(&one), Some(&other)) = (data.get(at), data.get(at + 1)) {
        if one == 254 {
            break;
        }
        at += 2;
        let sum = (u16::from(one) << 8 | u16::from(other)).checked_sub(1)?;
        for value in [sum / 1600, sum / 40 % 40, sum % 40].map(|value| value as u8) {
            let byte = match (shift.take(), value) {
                (None, 0..=2) if set != Set::Trade => {
                    shift = Some(value);
                    continue;
                }
                (None, 0..=2) => b"\r*>"[usize::from(value)],
                (None, 3) => b' ',
                (None, 4..=13) => value - 4 + b'0',
                (None, 14..=39) => value - 14 + if set == Set::Small { b'a' } else { b'A' },
                (Some(0), 0..=31) => value,
                (Some(1), 0..=14) => value + 33,
                (Some(1), 15..=21) => value - 15 + 58,
                (Some(1), 22..=26) => value - 22 + 91,
                (Some(1), 27) => 0x1D,
                (Some(1), 30) => {
                    more = 128;
                    continue;
                }
                (Some(2), 1..=26) if set == Set::Small => value + 64,
                (Some(2), 0..=31) => value + 96,
                _ => return None,
            };
            bytes.push(byte + std::mem::take(&mut more));
        }
    }
    Some(if data.get(at) == Some(&254) { at + 1 } else { at })
}

/// Four letters in three bytes. Returns where that ends.
fn fours(data: &[u8], mut at: usize, bytes: &mut Vec<u8>) -> usize {
    const BACK: u8 = 31;
    while let Some(&[one, other, third]) = data.get(at..at + 3) {
        let values = [one >> 2, (one & 3) << 4 | other >> 4, (other & 15) << 2 | third >> 6, third & 63];
        for (place, value) in values.into_iter().enumerate() {
            if value == BACK {
                return at + (place + 1).min(3);
            }
            bytes.push(if value & 32 == 0 { value | 64 } else { value });
        }
        at += 3;
    }
    at
}

#[cfg(test)]
mod tests {
    use super::super::shape::{SIZES, SQUARES};
    use super::super::write::of;
    use super::*;

    fn read(text: &str) -> (usize, Option<String>) {
        let code = of(text).unwrap();
        let size = SIZES[..SQUARES].iter().find(|size| size.wide == code.side).unwrap();
        let seen: Vec<f32> = code.dots.iter().map(|&dot| if dot { 1.0 } else { -1.0 }).collect();
        (code.side, told(&seen, size).map(|told| told.text))
    }

    #[test]
    fn every_length_is_read_back() {
        let mut sides = std::collections::HashSet::new();
        for text in ["HTTPS://EXAMPLE.COM/A1", "kırmızı 点 ", "0123456789", "Kilo #42; {~}`[]^_ ", "a\tB\u{7f}"] {
            for length in (1..60).chain((60..700).step_by(23)) {
                let text: String = text.chars().cycle().take(length).collect();
                let (side, found) = read(&text);
                assert_eq!(found.as_deref(), Some(&text[..]), "{side}");
                sides.insert(side);
            }
        }
        assert_eq!(read(&"7".repeat(3116)), (144, Some("7".repeat(3116))));
        assert_eq!(read("Café crème à la française").1.as_deref(), Some("Café crème à la française"));
        assert!(sides.len() > 18, "{sides:?}");
    }

    #[test]
    fn what_others_write_is_read() {
        let said = |data: &[u8]| text(data).map(|told| told.text);
        // Four letters in three bytes.
        assert_eq!(said(&[240, 0b0000_0100, 0b0010_0000, 0b1101_1111, 50, 129]).as_deref(), Some("ABC1"));
        // The fields of a medicine, and a parcel.
        assert_eq!(said(&[232, 131, 132, 232, 151, 129]).as_deref(), Some("0102\u{1D}21"));
        assert_eq!(said(&[236, 66, 129]).as_deref(), Some("[)>\u{1E}05\u{1D}A\u{1E}\u{4}"));
        assert_eq!(text(&[233, 0x1F, 3, 5, 66]).unwrap().part, Some((1, 2, 6)));
        assert_eq!(said(&[238, 89, 233, 254, 66, 129]).as_deref(), Some("ABCA"));
        assert!(said(&[255]).is_none() && said(&[129]).is_none());
    }
}
