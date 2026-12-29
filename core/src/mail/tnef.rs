//! `winmail.dat` (MS-OXTNEF): what Outlook sends beside a letter, and all that others get of its text and files.

use super::Letter;
use super::outlook::{Long, Values, told};
use crate::error::{Error, Result};

pub const MARK: [u8; 4] = [0x78, 0x9F, 0x3E, 0x22];

/// Letters in letters end somewhere, whatever a hostile one says.
const DEEPEST: usize = 20;

pub fn read(bytes: &[u8]) -> Result<Letter> {
    letter(bytes, 0).ok_or(Error::Broken)
}

pub fn letter(bytes: &[u8], depth: usize) -> Option<Letter> {
    let mut rest = Bytes(bytes);
    if rest.take(4)? != MARK || depth > DEEPEST {
        return None;
    }
    rest.take(2)?;
    let (mut own, mut people, mut files) = (Told::default(), Vec::new(), Vec::<Told>::new());
    // One that ends early still has what came before.
    while let Some((id, value)) = part(&mut rest) {
        match id {
            0x9003 => own.add(&mut Bytes(value)),
            0x9004 => {
                let mut rows = Bytes(value);
                for _ in 0..rows.four().unwrap_or(0) {
                    let mut one = Told::default();
                    let before = rows.0.len();
                    one.add(&mut rows);
                    if rows.0.len() == before {
                        break;
                    }
                    people.push(one);
                }
            }
            0x9007 => own.page = Bytes(value).four(),
            0x8004 => own.usual((0x0037, 0x001E), value),
            0x800C => own.usual((0x1000, 0x001E), value),
            0x9002 => files.push(Told::default()),
            0x8010 | 0x800F | 0x9005 => {
                if files.is_empty() {
                    files.push(Told::default());
                }
                let file = files.last_mut()?;
                match id {
                    0x8010 => file.usual((0x3704, 0x001E), value),
                    0x800F => file.usual((0x3701, 0x0102), value),
                    _ => file.add(&mut Bytes(value)),
                }
            }
            _ => {}
        }
    }
    let values = |told: Told, page| Values::told(told.long, told.short, told.page.or(page));
    let page = own.page;
    let people: Vec<_> = people.into_iter().map(|one| values(one, page)).collect();
    let files: Vec<_> = files.into_iter().map(|one| values(one, page)).collect();
    Some(told(&values(own, None), &people, &files, depth))
}

/// The next part: what it is, and its bytes.
fn part<'a>(rest: &mut Bytes<'a>) -> Option<(u16, &'a [u8])> {
    rest.take(1)?;
    let id = rest.four()? as u16;
    let length = rest.four()? as usize;
    let value = rest.take(length)?;
    // Nobody but Outlook minds a wrong sum, and other programs write it wrong.
    let _ = rest.take(2);
    Some((id, value))
}

/// The values of a letter, a person or a file.
#[derive(Default)]
struct Told {
    long: Long,
    short: Vec<(u32, [u8; 8])>,
    page: Option<u32>,
}

impl Told {
    /// An older way to say the same, for when the newer one is missing.
    fn usual(&mut self, tag: (u16, u16), value: &[u8]) {
        self.long.entry(tag).or_insert_with(|| value.to_vec());
    }

    fn add(&mut self, rest: &mut Bytes) {
        let count = rest.four().unwrap_or(0);
        for _ in 0..count {
            if self.one(rest).is_none() {
                return;
            }
        }
    }

    fn one(&mut self, rest: &mut Bytes) -> Option<()> {
        const SEVERAL: u16 = 0x1000;
        let tag = rest.four()?;
        let (kind, number) = (tag as u16, (tag >> 16) as u16);
        // Such a number means something else in every file, and its name says what. None of those is needed.
        let is_named = number >= 0x8000;
        if is_named {
            rest.take(16)?;
            if rest.four()? == 0 {
                rest.take(4)?
            } else {
                rest.long()?
            };
        }
        let plain = kind & !SEVERAL;
        let is_long = matches!(plain, 0x000D | 0x001E | 0x001F | 0x0102);
        let count = if is_long || kind & SEVERAL != 0 { rest.four()? } else { 1 };
        for at in 0..count {
            if is_long {
                let value = rest.long()?;
                if at == 0 && !is_named {
                    self.long.insert((number, plain), value.to_vec());
                }
                continue;
            }
            let width = match plain {
                0x0002 | 0x0003 | 0x0004 | 0x000A | 0x000B => 4,
                0x0005 | 0x0006 | 0x0007 | 0x0014 | 0x0040 => 8,
                0x0048 => 16,
                _ => return None,
            };
            let value = rest.take(width)?;
            if at == 0 && !is_named && width <= 8 {
                let mut eight = [0; 8];
                eight[..width].copy_from_slice(value);
                self.short.push((tag, eight));
            }
        }
        Some(())
    }
}

struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (here, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(here)
    }

    fn four(&mut self) -> Option<u32> {
        self.take(4)?.try_into().ok().map(u32::from_le_bytes)
    }

    /// Bytes behind their count, filled up to a multiple of four.
    fn long(&mut self) -> Option<&'a [u8]> {
        let length = self.four()? as usize;
        let value = self.take(length)?;
        let _ = self.take(length.wrapping_neg() % 4);
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mail::Body;

    fn part(id: u32, value: &[u8]) -> Vec<u8> {
        let sum = value.iter().fold(0_u16, |sum, byte| sum.wrapping_add(u16::from(*byte)));
        let length = value.len() as u32;
        [&[1][..], &id.to_le_bytes(), &length.to_le_bytes(), value, &sum.to_le_bytes()].concat()
    }

    fn long(number: u32, kind: u32, value: &[u8]) -> Vec<u8> {
        let filled = value.len().next_multiple_of(4) - value.len();
        let tag = number << 16 | kind;
        [&tag.to_le_bytes()[..], &1_u32.to_le_bytes(), &(value.len() as u32).to_le_bytes(), value, &vec![0; filled]].concat()
    }

    fn values(all: &[Vec<u8>]) -> Vec<u8> {
        [&(all.len() as u32).to_le_bytes()[..], &all.concat()].concat()
    }

    fn letter_of(parts: &[Vec<u8>]) -> Vec<u8> {
        [&MARK[..], &[1, 0], &parts.concat()].concat()
    }

    fn wide(text: &str) -> Vec<u8> {
        text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn a_letter_has_its_text_and_every_file() {
        let named = [
            &0x8001_0003_u32.to_le_bytes()[..],
            &[7; 16],
            &1_u32.to_le_bytes(),
            &6_u32.to_le_bytes(),
            b"a\0b\0\0\0\0\0",
            &[9; 4],
        ]
        .concat();
        let own = values(&[named, long(0x0037, 0x001F, &wide("Kış")), long(0x1013, 0x0102, b"<p>Hello</p>")]);
        let inner = letter_of(&[part(0x0001_8004, b"Inside\0"), part(0x0002_800C, b"Words\0")]);
        let guid = [vec![3; 16], inner].concat();
        let whole = letter_of(&[
            part(0x0006_9007, &[0xE6, 4, 0, 0, 0, 0, 0, 0]),
            part(0x0006_9003, &own),
            part(0x0006_9002, &[0; 14]),
            part(0x0001_8010, b"old.txt\0"),
            part(0x0006_800F, b"one"),
            part(0x0006_9005, &values(&[long(0x3707, 0x001F, &wide("Şehir planı.txt"))])),
            part(0x0006_9002, &[0; 14]),
            part(0x0001_8010, b"b\xFD.bin\0"),
            part(0x0006_800F, b"two"),
            part(0x0006_9002, &[0; 14]),
            part(0x0006_9005, &values(&[long(0x3701, 0x000D, &guid)])),
        ]);
        let letter = read(&whole).unwrap();
        assert_eq!(letter.subject, "Kış");
        assert!(matches!(&letter.body, Body::Page(page) if page == "<p>Hello</p>"));
        let names: Vec<_> = letter.files.iter().map(|file| file.name.as_str()).collect();
        assert_eq!(names, ["Şehir planı.txt", "bı.bin", "Inside.eml"]);
        assert_eq!((&letter.files[0].bytes[..], &letter.files[1].bytes[..]), (&b"one"[..], &b"two"[..]));
        let inside = crate::mail::mime::read(&letter.files[2].bytes);
        assert!(matches!(&inside.body, Body::Plain(text) if text.contains("Words")));
    }

    #[test]
    fn a_broken_one_ends_and_keeps_what_was_there() {
        let whole = letter_of(&[part(0x0001_8004, b"Subject\0"), part(0x0006_9003, &values(&[long(0x1000, 0x001E, b"Words")]))]);
        for length in 0..whole.len() {
            let _ = read(&whole[..length]);
        }
        assert_eq!(read(&whole[..whole.len() - 9]).unwrap().subject, "Subject");
        let much = letter_of(&[part(0x0006_9003, &[0xFF; 40]), part(0x0006_9004, &[0xFF; 40])]);
        assert!(read(&much).unwrap().files.is_empty());
        assert!(read(b"x").is_err());
    }
}
