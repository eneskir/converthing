//! Fonts: what holds their tables, and the packed kinds of them for websites.

pub(crate) mod brotli;
mod face;
mod specimen;
mod woff;
mod woff2;

use std::fs;
use std::path::Path;

pub use face::{FAMILY, FOR_POSTSCRIPT, Face, STYLE, WHOLE_FAMILY, WHOLE_STYLE, name_in};

use crate::document::Loss;
use crate::error::{Error, Result, damaged};
use crate::kind::Kind;

/// More is no font.
const MOST: u64 = 1 << 28;

pub fn is(kind: Kind) -> bool {
    matches!(kind, Kind::Ttf | Kind::Otf | Kind::Woff | Kind::Woff2)
}

pub fn can(from: Kind, to: Kind) -> bool {
    is(from) && matches!(to, Kind::Pdf | Kind::Png)
        || matches!(
            (from, to),
            (Kind::Ttf | Kind::Otf | Kind::Woff2, Kind::Woff) | (Kind::Woff | Kind::Woff2, Kind::Ttf | Kind::Otf)
        )
}

/// A table of a font: what it is called, and what is in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub name: [u8; 4],
    pub data: Vec<u8>,
}

/// All that a font file has, in the order in which it stands there.
#[derive(Clone, Debug, PartialEq)]
pub struct Font {
    /// Which outlines it has: 1.0 or `true` for those of TrueType, `OTTO` for the others.
    pub flavour: [u8; 4],
    pub tables: Vec<Table>,
}

/// What a packed file holds.
pub struct Found {
    font: Font,
    /// Notes on who made it and what it may be used for.
    has_notes: bool,
    /// So many fonts are in the file; `font` is the first.
    count: usize,
}

pub fn number(data: &[u8], at: usize) -> Option<usize> {
    data.get(at..at.checked_add(2)?).map(|two| usize::from(two[0]) << 8 | usize::from(two[1]))
}

pub fn long(data: &[u8], at: usize) -> Option<usize> {
    data.get(at..at.checked_add(4)?).map(|four| four.iter().fold(0, |all, &byte| all << 8 | usize::from(byte)))
}

/// The sum of all its numbers of four bytes.
pub fn sum(data: &[u8]) -> u32 {
    let four = |bytes: &[u8]| {
        let mut four = [0; 4];
        four[..bytes.len()].copy_from_slice(bytes);
        u32::from_be_bytes(four)
    };
    data.chunks(4).map(four).fold(0, u32::wrapping_add)
}

/// Where the first table of a font has the number that makes its own sum right.
const OWN_SUM: std::ops::Range<usize> = 8..12;
const WHOLE: u32 = 0xB1B0_AFBA;
const HEAD: usize = 12;
const ENTRY: usize = 16;

impl Font {
    /// The font, or the first of several that share tables, and how many there are.
    pub fn read(data: &[u8]) -> Result<(Self, usize)> {
        let (start, fonts) = match data.get(..4) {
            Some(b"ttcf") => (long(data, 12).ok_or_else(broken)?, long(data, 8).unwrap_or(1)),
            _ => (0, 1),
        };
        Ok((Self::at(data, start)?, fonts))
    }

    /// The font whose index begins there. The places of its tables count from the start of the file.
    pub fn at(data: &[u8], start: usize) -> Result<Self> {
        let flavour = data.get(start..start.saturating_add(4)).and_then(|four| four.try_into().ok()).ok_or_else(broken)?;
        let count = number(data, start + 4).ok_or_else(broken)?;
        let mut places = Vec::new();
        for at in (0..count).map(|number| start + HEAD + number * ENTRY) {
            let entry = data.get(at..at + ENTRY).ok_or_else(broken)?;
            let (from, length) = (long(entry, 8).unwrap_or(0), long(entry, 12).unwrap_or(0));
            let table = data.get(from..from.saturating_add(length)).ok_or_else(broken)?;
            places.push((from, Table { name: [entry[0], entry[1], entry[2], entry[3]], data: table.to_vec() }));
        }
        places.sort_by_key(|(from, _)| *from);
        let font = Self { flavour, tables: places.into_iter().map(|(_, table)| table).collect() };
        if font.table(b"head").is_none_or(|head| head.len() < 54) || font.table(b"maxp").is_none() {
            return damaged("the font lacks tables that every font has");
        }
        Ok(font)
    }

    pub fn table(&self, name: &[u8; 4]) -> Option<&[u8]> {
        self.tables.iter().find(|table| table.name == *name).map(|table| table.data.as_slice())
    }

    pub fn kind(&self) -> Kind {
        if self.flavour == *b"OTTO" { Kind::Otf } else { Kind::Ttf }
    }

    /// As the standard lays it out: the index by name, and behind it the tables in their order.
    pub fn written(&self) -> Vec<u8> {
        let count = self.tables.len();
        let steps = count.max(1).ilog2();
        let range = 16 << steps;
        let mut out = self.flavour.to_vec();
        for number in [count, range, steps as usize, (count * 16).saturating_sub(range)] {
            out.extend((number as u16).to_be_bytes());
        }
        let mut at = HEAD + count * ENTRY;
        let mut entries = Vec::new();
        for Table { name, data } in &self.tables {
            entries.push((*name, [table_sum(name, data), at as u32, data.len() as u32]));
            at += data.len().next_multiple_of(4);
        }
        entries.sort_by_key(|(name, _)| *name);
        for (name, numbers) in entries {
            out.extend(name);
            numbers.iter().for_each(|number| out.extend(number.to_be_bytes()));
        }
        for table in &self.tables {
            out.extend(&table.data);
            out.resize(out.len().next_multiple_of(4), 0);
        }
        out
    }

    /// Sets the number right that makes the sum of the whole file one that is known. Tells whether it was wrong.
    pub fn balance(&mut self) -> bool {
        let Some(head) = self.tables.iter_mut().find(|table| table.name == *b"head") else { return false };
        let told: [u8; 4] = std::array::from_fn(|at| head.data[OWN_SUM][at]);
        head.data[OWN_SUM].fill(0);
        let right = WHOLE.wrapping_sub(sum(&self.written())).to_be_bytes();
        if let Some(head) = self.tables.iter_mut().find(|table| table.name == *b"head") {
            head.data[OWN_SUM].copy_from_slice(&right);
        }
        told != right
    }
}

/// The one table that has a sum in it is counted without that.
fn table_sum(name: &[u8; 4], data: &[u8]) -> u32 {
    if name == b"head" && data.len() >= OWN_SUM.end { sum(data).wrapping_sub(sum(&data[OWN_SUM])) } else { sum(data) }
}

fn broken() -> Error {
    Error::Damaged("the font ends too early".into())
}

const SIGNED: &str = "the signature of the font is not there, as it held for the file as it was";
const NOTES: &str = "the notes that the file has beside the font are not there";

/// Dots of a picture for each point of its sheet.
const FINE: f64 = 3.0;

/// Writes `input`, a font of the kind `from`, as a `to` file.
pub fn convert(input: &Path, (from, to): (Kind, Kind), output: &Path) -> Result<Vec<Loss>> {
    if fs::metadata(input)?.len() > MOST {
        return Err(Error::Unsupported("fonts of that size".into()));
    }
    let data = fs::read(input)?;
    let mut losses = Vec::new();
    let Found { mut font, has_notes, count } = match from {
        Kind::Woff => woff::read(&data)?,
        Kind::Woff2 => woff2::read(&data)?,
        _ => {
            let (font, count) = Font::read(&data)?;
            Found { font, has_notes: false, count }
        }
    };
    if count > 1 {
        losses.push(format!("only the first of the {count} fonts in the file is there"));
    }
    if has_notes {
        losses.push(NOTES.into());
    }
    if matches!(to, Kind::Pdf | Kind::Png) {
        let face = Face::of(font).ok_or_else(|| Error::Unsupported("fonts whose letters are no outlines".into()))?;
        let name = input.file_stem().unwrap_or_default().to_string_lossy();
        let (sheet, left) = specimen::of(&face, &name, to == Kind::Png)?;
        if left > 0 {
            losses.push(format!("{left} of its letters did not find room"));
        }
        // What only a packed file has belongs to no sheet.
        losses.retain(|what| what != NOTES);
        fs::write(output, if to == Kind::Png { sheet.png(FINE)? } else { sheet.pdf()? })?;
        return Ok(losses.into_iter().map(|what| Loss { layer: String::new(), what }).collect());
    }
    // A font whose sum was right stays as it is, byte for byte.
    if font.balance() && font.tables.iter().any(|table| table.name == *b"DSIG") {
        font.tables.retain(|table| table.name != *b"DSIG");
        font.balance();
        losses.push(SIGNED.into());
    }
    let made = match to {
        Kind::Woff => woff::write(&font),
        _ if font.kind() == to => font.written(),
        _ => return Err(Error::OtherOutlines(font.kind())),
    };
    fs::write(output, made)?;
    Ok(losses.into_iter().map(|what| Loss { layer: String::new(), what }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tables that say nothing, but as a font has them.
    pub fn sample() -> Font {
        let table = |name: &[u8; 4], data: Vec<u8>| Table { name: *name, data };
        let mut font = Font {
            flavour: [0, 1, 0, 0],
            tables: vec![
                table(b"head", (0..54).collect()),
                table(b"maxp", vec![0, 1, 0, 0, 0, 3]),
                table(b"zero", vec![0; 4001]),
                table(b"cmap", (0..200).map(|at| (at * at) as u8).collect()),
            ],
        };
        font.balance();
        font
    }

    #[test]
    fn a_font_is_written_as_the_standard_says() {
        let mut font = sample();
        let file = font.written();
        assert_eq!(sum(&file), WHOLE);
        assert_eq!(file[4..12], [0, 4, 0, 64, 0, 2, 0, 0]);
        let names: Vec<_> = (0..4).map(|at| &file[12 + at * 16..16 + at * 16]).collect();
        assert_eq!(names, [b"cmap", b"head", b"maxp", b"zero"]);
        assert_eq!(Font::read(&file).unwrap(), (font.clone(), 1));
        assert!(!font.balance());
        for length in 0..file.len() - 3 {
            assert!(Font::read(&file[..length]).is_err(), "{length}");
        }
    }
}
