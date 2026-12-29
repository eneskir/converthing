//! A font as far as letters are set and drawn with it here.

use std::collections::{BTreeMap, BTreeSet};

use crate::pdf::{Cff, TrueType};
use crate::vector::Segment;

use super::{Font, number};

pub struct Face {
    font: Font,
    outlines: TrueType,
    curves: Option<Cff>,
}

/// What a font tells of its measures, in parts of the text size.
#[derive(Clone, Copy, Debug)]
pub struct Measures {
    pub high: f64,
    pub low: f64,
    /// Left, bottom, right and top of all letters together.
    pub around: [f64; 4],
}

/// Numbers of names, as the standard gives them.
pub const FAMILY: usize = 1;
pub const STYLE: usize = 2;
pub const WHOLE: usize = 4;
pub const FOR_POSTSCRIPT: usize = 6;
/// The family with all its weights.
pub const WHOLE_FAMILY: usize = 16;
pub const WHOLE_STYLE: usize = 17;

impl Face {
    pub fn of(font: Font) -> Option<Self> {
        let outlines = TrueType::read(font.written())?;
        let curves = match font.table(b"CFF ") {
            Some(table) => Some(Cff::read(table.to_vec())?),
            None => None,
        };
        (curves.is_some() || font.table(b"glyf").is_some()).then_some(Self { font, outlines, curves })
    }

    /// The glyphs of all letters, by the numbers of Unicode. Fonts of symbols have places of their own there.
    pub fn letters(&self) -> BTreeMap<u32, u32> {
        let all = self.outlines.letters().into_iter().flatten();
        all.filter(|(_, glyph)| **glyph != 0).map(|(letter, glyph)| (*letter, *glyph)).collect()
    }

    pub fn glyph(&self, letter: char) -> Option<u32> {
        let own = u32::from(letter);
        let map = self.outlines.letters()?;
        map.get(&own).copied().filter(|glyph| *glyph != 0)
    }

    /// In parts of the text size.
    pub fn path(&self, glyph: u32) -> Option<Vec<Segment>> {
        match &self.curves {
            Some(curves) => curves.path(glyph),
            None => self.outlines.path(glyph),
        }
    }

    /// In parts of the text size.
    pub fn width(&self, glyph: u32) -> f64 {
        let wide = || number(self.font.table(b"hhea")?, 34)?.checked_sub(1);
        let width = || number(self.font.table(b"hmtx")?, wide()?.min(glyph as usize) * 4);
        width().map_or(0.0, |width| width as f64 / self.outlines.units())
    }

    pub fn measures(&self) -> Measures {
        let signed = |table: &[u8; 4], at: usize| {
            let value = self.font.table(table).and_then(|table| number(table, at)).unwrap_or(0);
            f64::from(value as u16 as i16) / self.outlines.units()
        };
        let around = [36, 38, 40, 42].map(|at| signed(b"head", at));
        Measures { high: signed(b"hhea", 4), low: signed(b"hhea", 6), around }
    }

    /// Whether its makers let files take it along.
    pub fn may_travel(&self) -> bool {
        const FORBIDDEN: usize = 2;
        self.table(b"OS/2").and_then(|table| number(table, 8)).is_none_or(|kind| kind & 15 != FORBIDDEN)
    }

    pub fn table(&self, name: &[u8; 4]) -> Option<&[u8]> {
        self.font.table(name)
    }

    /// Those of a font that is not of TrueType.
    pub fn curves(&self) -> Option<&Cff> {
        self.curves.as_ref()
    }

    pub fn units(&self) -> f64 {
        self.outlines.units()
    }

    /// One of the names that it has for itself, in English if there is a choice.
    pub fn name(&self, wanted: usize) -> Option<String> {
        name_in(self.table(b"name")?, wanted)
    }

    /// The name that a PDF gives it.
    pub fn short_name(&self) -> String {
        let name = self.name(FOR_POSTSCRIPT).unwrap_or_default();
        let name: String = name.chars().filter(|sign| sign.is_ascii_alphanumeric() || *sign == '-').collect();
        if name.is_empty() { "Font".into() } else { name }
    }

    /// The font with these glyphs alone, each at its old number. Only those of TrueType can be cut so.
    pub fn part(&self, glyphs: &BTreeSet<u32>) -> Option<Vec<u8>> {
        const KEPT: [&[u8; 4]; 6] = [b"cvt ", b"fpgm", b"head", b"hhea", b"maxp", b"prep"];
        if self.curves.is_some() {
            return None;
        }
        let mut wanted: BTreeSet<u32> = glyphs.iter().copied().chain([0]).collect();
        let mut waiting: Vec<u32> = wanted.iter().copied().collect();
        while let Some(glyph) = waiting.pop() {
            let parts = self.outlines.parts_of(glyph);
            waiting.extend(parts.into_iter().filter(|part| wanted.insert(*part)));
        }
        let count = *wanted.last()? as usize + 1;
        let (mut outlines, mut places) = (Vec::new(), Vec::new());
        for glyph in 0..count {
            places.extend((outlines.len() as u32).to_be_bytes());
            if wanted.contains(&(glyph as u32)) {
                outlines.extend(self.outlines.data_of(glyph).unwrap_or_default());
                outlines.resize(outlines.len().next_multiple_of(4), 0);
            }
        }
        places.extend((outlines.len() as u32).to_be_bytes());
        let wide = number(self.font.table(b"hhea")?, 34)?.min(count);
        let widths = self.font.table(b"hmtx")?.get(..wide * 4 + (count - wide) * 2)?.to_vec();
        let mut tables: Vec<_> = self.font.tables.iter().filter(|table| KEPT.contains(&&table.name)).cloned().collect();
        for table in &mut tables {
            let (at, value) = match &table.name {
                b"head" => (50, 1),
                b"hhea" => (34, wide as u16),
                b"maxp" => (4, count as u16),
                _ => continue,
            };
            table.data.get_mut(at..at + 2)?.copy_from_slice(&value.to_be_bytes());
        }
        for (name, data) in [(b"glyf", outlines), (b"hmtx", widths), (b"loca", places)] {
            tables.push(super::Table { name: *name, data });
        }
        let mut font = Font { flavour: [0, 1, 0, 0], tables };
        font.balance();
        Some(font.written())
    }
}

/// The name of this number in a table of names, in English if there is a choice.
pub fn name_in(table: &[u8], wanted: usize) -> Option<String> {
    const WINDOWS: usize = 3;
    const MACINTOSH: usize = 1;
    const ENGLISH: usize = 0x409;
    let (count, texts) = (number(table, 2)?, number(table, 4)?);
    let mut best: Option<(usize, String)> = None;
    for at in (0..count).map(|name| 6 + name * 12) {
        let part = |place: usize| number(table, at + place * 2);
        let (Some(platform), Some(encoding), Some(language), Some(name), Some(length), Some(place)) =
            (part(0), part(1), part(2), part(3), part(4), part(5))
        else {
            break;
        };
        let Some(text) = table.get(texts + place..).and_then(|rest| rest.get(..length)) else { continue };
        let (rank, text) = match platform {
            _ if name != wanted => continue,
            WINDOWS | 0 => {
                let letters: Vec<_> = text.chunks_exact(2).map(|two| u16::from_be_bytes([two[0], two[1]])).collect();
                (if language == ENGLISH { 3 } else { 1 }, String::from_utf16_lossy(&letters))
            }
            MACINTOSH if encoding == 0 && text.is_ascii() => (2, String::from_utf8_lossy(text).into_owned()),
            _ => continue,
        };
        if !text.trim().is_empty() && best.as_ref().is_none_or(|(before, _)| rank > *before) {
            best = Some((rank, text.trim().to_owned()));
        }
    }
    best.map(|(_, text)| text)
}
