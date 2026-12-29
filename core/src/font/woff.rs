//! WOFF: the tables of a font, each packed for itself.

use std::io::Read;

use flate2::read::ZlibDecoder;

use crate::deflate;
use crate::error::{Error, Result, damaged};

use super::{Font, Found, Table, broken, long, number, table_sum};

const HEAD: usize = 44;
const ENTRY: usize = 20;
/// All tables together, unpacked. More is a trap.
const MOST: usize = 1 << 28;

pub fn write(font: &Font) -> Vec<u8> {
    let mut entries = Vec::new();
    let mut body = Vec::new();
    let start = HEAD + font.tables.len() * ENTRY;
    for Table { name, data } in &font.tables {
        let small = deflate::zlib(data);
        // What does not get smaller stays as it is, and its lengths tell it.
        let kept = if small.len() < data.len() { &small } else { data };
        entries.push((*name, [start + body.len(), kept.len(), data.len(), table_sum(name, data) as usize]));
        body.extend(kept);
        body.resize(body.len().next_multiple_of(4), 0);
    }
    entries.sort_by_key(|(name, _)| *name);
    let mut out = b"wOFF".to_vec();
    let put = |out: &mut Vec<u8>, number: usize| out.extend((number as u32).to_be_bytes());
    out.extend(font.flavour);
    put(&mut out, start + body.len());
    out.extend((font.tables.len() as u16).to_be_bytes());
    out.extend([0, 0]);
    put(&mut out, font.written().len());
    out.extend(version(font));
    [0; 5].iter().for_each(|&nothing| put(&mut out, nothing));
    for (name, numbers) in entries {
        out.extend(name);
        numbers.iter().for_each(|&number| put(&mut out, number));
    }
    out.extend(body);
    out
}

/// Of the font, as it tells it: 2.137 as 2 and 137.
fn version(font: &Font) -> [u8; 4] {
    let told = font.table(b"head").and_then(|head| long(head, 4)).unwrap_or(0);
    let thousandths = ((told & 0xFFFF) * 1000 + 0x8000) >> 16;
    let [a, b] = ((told >> 16) as u16).to_be_bytes();
    let [c, d] = (thousandths as u16).to_be_bytes();
    [a, b, c, d]
}

pub fn read(data: &[u8]) -> Result<Found> {
    let flavour = data.get(4..8).and_then(|four| four.try_into().ok()).ok_or_else(broken)?;
    let count = number(data, 12).ok_or_else(broken)?;
    let has_notes = [28, 40].iter().any(|&at| long(data, at).is_some_and(|length| length > 0));
    let mut tables = Vec::new();
    let mut whole = 0_usize;
    for at in (0..count).map(|number| HEAD + number * ENTRY) {
        let entry = data.get(at..at + ENTRY).ok_or_else(broken)?;
        let [from, small, length] = [4, 8, 12].map(|at| long(entry, at).unwrap_or(0));
        let kept = data.get(from..from.saturating_add(small)).ok_or_else(broken)?;
        whole = whole.saturating_add(length);
        if whole > MOST {
            return Err(Error::Unsupported("fonts of that size".into()));
        }
        let table = if small < length {
            let mut table = Vec::new();
            let read = ZlibDecoder::new(kept).take(length as u64 + 1).read_to_end(&mut table);
            if read.is_err() || table.len() != length {
                return damaged("a table of the font cannot be unpacked");
            }
            table
        } else {
            kept.to_vec()
        };
        tables.push((from, Table { name: [entry[0], entry[1], entry[2], entry[3]], data: table }));
    }
    // The order in which they lie here is that of the font that was packed.
    tables.sort_by_key(|(from, _)| *from);
    let font = Font { flavour, tables: tables.into_iter().map(|(_, table)| table).collect() };
    // Whatever else is wrong shows when it is read like any other.
    Font::read(&font.written()).map(|(font, count)| Found { font, has_notes, count })
}

#[cfg(test)]
mod tests {
    use super::super::tests::sample;
    use super::*;

    #[test]
    fn a_font_comes_back_byte_for_byte() {
        let font = sample();
        let file = write(&font);
        assert!(file.len() < font.written().len());
        assert_eq!(long(&file, 8), Some(file.len()));
        let back = read(&file).unwrap();
        assert_eq!(back.font.written(), font.written());
        assert!(!back.has_notes);
    }

    #[test]
    fn damaged_files_do_no_harm() {
        let file = write(&sample());
        for at in 0..file.len() {
            let _ = read(&file[..at]);
            for byte in [0, 0x7F, 0xFF] {
                let mut damaged = file.clone();
                damaged[at] = byte;
                let _ = read(&damaged);
            }
        }
    }
}
