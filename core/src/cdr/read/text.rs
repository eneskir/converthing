//! Lines of text, from the letters and the styles that stand beside an object.

use std::collections::HashMap;

use serde_json::Value;

use crate::cdr::UNITS_PER_POINT;
use crate::cdr::read::look::Paint;
use crate::cdr::read::tree::{Node, i32_at, leaves, u16_at, u32_at};
use crate::cdr::read::{Reader, Record, argument};
use crate::fonts::{Font, Shelf};
use crate::matrix::{Bounds, Matrix};
use crate::vector::{Color, Item, Mix, Segment, Spacing, TextLine, Typeface};

const OLD_TEXT: &str = "text left out: this old CorelDRAW version stores it in a way that is not known yet";
const NO_FONT: &str = "letter spacing may be off: the font of the text is not on this computer";
const AS_CURVES: &str = "text with an outline or a gradient written as curves";
const DECORATED: &str = "line under, over or through text left out";

/// What Windows writes for Western letters, from 128 to 159.
const WESTERN: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”',
    '•', '–', '\u{2014}', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

pub fn narrow(bytes: &[u8]) -> String {
    let letter = |byte: &u8| match byte {
        0x80..=0x9f => WESTERN[usize::from(byte - 0x80)],
        byte => char::from(*byte),
    };
    bytes.iter().map(letter).collect()
}

/// The first version that says in words how text looks. Those before it have a table of styles.
pub const JSON: u32 = 1600;

/// A stretch of letters that look the same.
struct Run {
    letters: usize,
    look: Look,
}

#[derive(Clone)]
struct Look {
    face: Typeface,
    /// In file units.
    size: f64,
    /// None for the fill of the whole object.
    color: Option<Color>,
    /// Whether its paint is a gradient, of which `color` is the first one.
    is_ramp: bool,
    is_decorated: bool,
}

/// How paragraphs stand.
#[derive(Clone)]
struct Manner {
    /// 0 is left, 0.5 the middle, 1 right.
    side: f64,
    pitch: Pitch,
    spacing: Spacing,
}

/// From line to line.
#[derive(Clone, Copy)]
enum Pitch {
    /// In heights of the letters in the font.
    OfHeight(f64),
    /// In file units.
    Told(f64),
    /// In text sizes.
    OfSize(f64),
}

/// Letters that stand in one manner. They can fill several lines.
struct Paragraph {
    letters: Vec<char>,
    runs: Vec<Run>,
    manner: Manner,
}

/// Numbers stand in quotes.
fn number(value: &Value) -> Option<f64> {
    value.as_str().and_then(|text| text.trim().parse().ok()).or_else(|| value.as_f64())
}

/// A colour in words: its model, its palette and its parts.
fn color(text: &str) -> Option<Color> {
    let mut words = text.split(',');
    let model = words.next()?;
    let parts: Vec<f64> = words.skip(1).map_while(|word| word.trim().parse().ok()).collect();
    let part = |index: usize, whole: f64| Some((parts.get(index)? / whole).clamp(0.0, 1.0));
    let inks = |whole: f64| Some(Color::Cmyk([part(0, whole)?, part(1, whole)?, part(2, whole)?, part(3, whole)?]));
    match model {
        "CMYK" => inks(100.0),
        "CMYK100" | "CMYK255" => inks(255.0),
        "RGB255" | "RGB" => Some(Color::Rgb([part(0, 255.0)?, part(1, 255.0)?, part(2, 255.0)?])),
        "GRAY255" | "GRAY" => Some(Color::Gray(part(0, 255.0)?)),
        _ => None,
    }
}

/// How a paragraph looks where no letter says otherwise.
#[derive(Clone)]
pub struct Style {
    look: Look,
    manner: Manner,
}

/// What a file takes for the look of text that has none.
fn usual() -> Look {
    let face = Typeface { family: "Arial".into(), weight: 400, italic: false };
    Look { face, size: 24.0 * UNITS_PER_POINT, color: None, is_ramp: false, is_decorated: false }
}

/// The table of styles: a list for each side of a look, and then the styles, which name one entry of each list.
pub fn styles(
    bytes: &[u8],
    version: u32,
    fonts: &HashMap<u32, String>,
    paints: &HashMap<u32, Paint>,
) -> Option<HashMap<u32, Style>> {
    const MOST: u32 = 100_000;
    /// Bytes of the lines through and under text, and of the lists that say nothing about the look.
    const LINES: usize = 152;
    let fill_length = if version < 1300 { 12 } else { 60 };
    let (font_length, font_at) = if version < 1000 { (44, 16) } else { (60, 24) };
    let mut at = 4;
    let mut entries = |length: usize| -> Option<HashMap<u32, &[u8]>> {
        let count = u32_at(bytes, at).filter(|count| *count <= MOST)? as usize;
        let list = bytes.get(at + 4..(at + 4).checked_add(count * length)?)?;
        at += 4 + list.len();
        Some(list.chunks_exact(length).filter_map(|entry| Some((u32_at(entry, 0)?, entry))).collect())
    };
    let fills = entries(fill_length)?;
    let _outlines = entries(12)?;
    let faces = entries(font_length)?;
    let sides = entries(12)?;
    let spacings = entries(52)?;
    let _lines = entries(LINES)?;
    // Tab stops, bullets, indents, hyphens and drop caps. How long one of theirs is differs, so only a table without them is
    // read to its end.
    for _ in 0..5 {
        entries(1).filter(HashMap::is_empty)?;
    }
    let _more = entries(12)?;

    let mut found: HashMap<u32, Style> = HashMap::new();
    for _ in 0..u32_at(bytes, 0)?.min(MOST) {
        let [depth, id, parent] = [0, 4, 8].map(|place| u32_at(bytes, at + place));
        let letters = u32_at(bytes, at + 20)? as usize;
        let refs = (at + 24).checked_add(letters.checked_mul(if version < 1200 { 1 } else { 2 })?)?;
        let entry = |index: usize| u32_at(bytes, refs + 4 * index);
        let is_whole = depth? > 1;
        at = refs
            + 4 * if depth? > 2 {
                12
            } else if is_whole {
                7
            } else {
                2
            };
        let own = Style { look: usual(), manner: Manner { side: 0.0, pitch: Pitch::OfHeight(1.0), spacing: Spacing::USUAL } };
        let mut style = found.get(&parent?).cloned().unwrap_or(own);
        if let Some(fill) = entry(0).and_then(|id| fills.get(&id)) {
            style.look.set_paint(u32_at(fill, 8).and_then(|id| paints.get(&id)));
        }
        if let Some(face) = entry(2).filter(|_| is_whole).and_then(|id| faces.get(&id)) {
            style.look.set_font(fonts, u32_at(face, font_at));
            style.look.set_size(i32_at(face, font_at + 12));
            style.look.set_weight(u32_at(face, font_length - 12));
        }
        if let Some(side) = entry(3).filter(|_| is_whole).and_then(|id| sides.get(&id)) {
            style.manner.side = side_of(u32_at(side, 8)?);
        }
        if let Some(spacing) = entry(4).filter(|_| is_whole).and_then(|id| spacings.get(&id)) {
            let part = |index: usize| i32_at(spacing, 4 * index).map(|value| f64::from(value) / 1e6);
            style.manner.spacing = Spacing { letters: part(3)?, words: part(5)? };
            style.manner.pitch = pitch(u32_at(spacing, 16)?, part(6).filter(|pitch| *pitch > 0.0));
        }
        found.insert(id?, style);
    }
    Some(found)
}

fn side_of(code: u32) -> f64 {
    match code {
        2 => 0.5,
        3 => 1.0,
        _ => 0.0,
    }
}

/// `pitch` in millionths of what the method counts in.
fn pitch(method: u32, pitch: Option<f64>) -> Pitch {
    match (method, pitch) {
        (1, Some(pitch)) => Pitch::Told(pitch * 1e6),
        (2, Some(pitch)) => Pitch::OfSize(pitch),
        (_, pitch) => Pitch::OfHeight(pitch.unwrap_or(1.0)),
    }
}

impl Look {
    fn set_font(&mut self, fonts: &HashMap<u32, String>, id: Option<u32>) {
        if let Some(family) = id.and_then(|id| fonts.get(&id)).filter(|family| !family.is_empty()) {
            self.face.family.clone_from(family);
        }
    }

    fn set_paint(&mut self, paint: Option<&Paint>) {
        self.color = paint.and_then(Paint::color);
        self.is_ramp = paint.is_some_and(|paint| paint.fountain().is_some());
    }

    fn set_size(&mut self, size: Option<i32>) {
        if let Some(size) = size.filter(|size| *size > 0) {
            self.size = size.into();
        }
    }

    /// A bit for each weight, upright and slanted in turn.
    fn set_weight(&mut self, code: Option<u32>) {
        if let Some(code) = code.filter(|code| *code > 0) {
            let place = code.trailing_zeros();
            self.face.weight = (place as u16 / 2 + 1).min(9) * 100;
            self.face.italic = place % 2 == 1;
        }
    }

    /// What the words change of it.
    fn changed(&self, words: &Value) -> Self {
        let mut look = self.clone();
        let character = &words["character"];
        let latin = &character["latin"];
        if let Some(family) = latin["font"].as_str().filter(|family| !family.is_empty()) {
            family.clone_into(&mut look.face.family);
        }
        if let Some(size) = number(&latin["size"]).filter(|size| *size > 0.0) {
            look.size = size;
        }
        look.set_weight(number(&latin["weight"]).map(|weight| weight as u32));
        if let Some(slant) = number(&latin["italic"]) {
            look.face.italic = slant != 0.0;
        }
        if let Some(found) = character["fill"]["primaryColor"].as_str().and_then(color) {
            look.color = Some(found);
            look.is_ramp = number(&character["fill"]["type"]).is_some_and(|kind| kind > 1.0);
        }
        let is_on = |name: &str| number(&latin[name]).map(|value| value != 0.0);
        let lines = ["underline", "strikeout", "overline"].map(is_on);
        if lines.iter().any(Option::is_some) {
            look.is_decorated = lines.contains(&Some(true));
        }
        look
    }
}

impl Manner {
    fn of(words: &Value) -> Self {
        let paragraph = &words["paragraph"];
        let part = |name: &str| number(&paragraph[name]).map(|value| value / 1e6);
        let side = side_of(number(&paragraph["justify"]).unwrap_or(0.0) as u32);
        let told = part("beforeParaSpacing").or_else(|| part("interLineSpacing")).filter(|pitch| *pitch > 0.0);
        let spacing =
            Spacing { letters: part("interCharSpacing").unwrap_or(0.0), words: part("interWordSpacing").unwrap_or(1.0) };
        let pitch = pitch(number(&paragraph["spacingMethod"]).unwrap_or(0.0) as u32, told);
        Self { side, pitch, spacing }
    }
}

/// Words in curly brackets with their length in front, and where they end. Version 16 has two bytes for each letter.
fn words(bytes: &[u8], from: usize) -> Option<(Value, usize)> {
    /// What can stand before them.
    const FAR: usize = 256;
    (from..from.checked_add(FAR)?).find_map(|at| {
        let length = u32_at(bytes, at)? as usize;
        let start = at + 4;
        if bytes.get(start..)?.starts_with(b"{\0") {
            let end = start.checked_add(length.checked_mul(2)?)?;
            let units: Vec<_> =
                bytes.get(start..end)?.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
            return Some((serde_json::from_str(&String::from_utf16_lossy(&units)).ok()?, end));
        }
        let end = start.checked_add(length)?;
        let text = bytes.get(start..end).filter(|text| text.starts_with(b"{"))?;
        Some((serde_json::from_slice(text).ok()?, end))
    })
}

/// The record of text that version 16 brought.
fn story(bytes: &[u8]) -> Option<Vec<Paragraph>> {
    const PARAGRAPHS: usize = 109;
    const MOST: u32 = 100_000;
    let usual = usual();
    let (mut at, mut paragraphs) = (PARAGRAPHS + 4, Vec::new());
    for _ in 0..u32_at(bytes, PARAGRAPHS)?.clamp(1, MOST) {
        let (paragraph, end) = paragraph(bytes, at, &usual)?;
        paragraphs.push(paragraph);
        at = end;
    }
    Some(paragraphs)
}

/// The paragraph from a place on, and where it ends.
fn paragraph(bytes: &[u8], from: usize, usual: &Look) -> Option<(Paragraph, usize)> {
    const MOST: u32 = 100_000;
    let (style, mut at) = words(bytes, from)?;
    let base = usual.changed(&style);
    let count = u32_at(bytes, at).filter(|count| *count <= MOST)?;
    at += 4;
    let mut runs = Vec::new();
    for _ in 0..count {
        let letters = usize::from(u16_at(bytes, at)?);
        let (change, end) = words(bytes, at + 6)?;
        runs.push(Run { letters, look: base.changed(&change) });
        at = end;
    }
    if runs.is_empty() {
        runs.push(Run { letters: 1, look: base });
    }
    let (letters, owners, at) = letters(bytes, at)?;
    Some((Paragraph { letters, runs: by_letter(runs, &owners), manner: Manner::of(&style) }, at))
}

/// The runs as the letters take them. A run counts the end of its paragraph too, wherever that belongs, so the counts alone
/// do not tell where the next one begins. Letters of no run go to the last.
fn by_letter(mut runs: Vec<Run>, owners: &[usize]) -> Vec<Run> {
    let mut left: Vec<_> = runs.iter().map(|run| run.letters).collect();
    let fits = owners.iter().all(|owner| {
        let left = left.get_mut(*owner).filter(|left| **left > 0);
        left.map(|left| *left -= 1).is_some()
    });
    if owners.is_empty() || !fits {
        let told: usize = runs.iter().map(|run| run.letters).sum();
        if let Some(last) = runs.last_mut() {
            last.letters += owners.len().saturating_sub(told);
        }
        return runs;
    }
    owners.chunk_by(|a, b| a == b).map(|part| Run { letters: part.len(), look: runs[part[0]].look.clone() }).collect()
}

/// The letters from a place on, with eight bytes for each one before them, the number of the run of each, and where they end.
fn letters(bytes: &[u8], at: usize) -> Option<(Vec<char>, Vec<usize>, usize)> {
    let count = u32_at(bytes, at)? as usize;
    let kinds = bytes.get(at + 4..(at + 4).checked_add(count.checked_mul(8)?)?)?;
    let (mut at, mut letters) = (at + 8 + kinds.len(), Vec::new());
    let owners = kinds.chunks_exact(8).map(|kind| usize::from(u16::from_le_bytes([kind[2], kind[3]]) / 2)).collect();
    let mut wide = Vec::new();
    for kind in kinds.chunks_exact(8) {
        if kind[0] & 1 == 0 {
            letters.extend(narrow(&[*bytes.get(at)?]).chars());
            at += 1;
        } else {
            wide.push(u16_at(bytes, at)?);
            at += 2;
            // Letters beyond the first 65,536 take two places. The second keeps the count of letters right.
            match char::decode_utf16(wide.iter().copied()).collect::<Result<Vec<_>, _>>() {
                Ok(found) => letters.extend(found),
                Err(_) if wide.len() < 2 => {
                    letters.push('\0');
                    continue;
                }
                Err(_) => letters.push('\u{fffd}'),
            }
            wide.clear();
        }
    }
    // A zero ends it.
    Some((letters, owners, at + 1))
}

/// A record of text from before version 16, and what it refers to.
struct Old<'r> {
    bytes: &'r [u8],
    styles: &'r HashMap<u32, Style>,
    paints: &'r HashMap<u32, Paint>,
    fonts: &'r HashMap<u32, String>,
    version: u32,
}

impl Old<'_> {
    /// What stands before the paragraphs differs from version to version and is longer for text in frames. They are where
    /// their styles are known and their letters go on to the end of the record.
    fn story(&self) -> Option<Vec<Paragraph>> {
        const FIRST: usize = 32;
        const LAST: usize = 512;
        const MOST: u32 = 100_000;
        (FIRST..LAST.min(self.bytes.len())).find_map(|start| {
            let count = u32_at(self.bytes, start).filter(|count| (1..=MOST).contains(count))?;
            let (mut at, mut paragraphs) = (start + 4, Vec::new());
            for _ in 0..count {
                let (paragraph, end) = self.paragraph(at)?;
                paragraphs.push(paragraph);
                at = end;
            }
            (at == self.bytes.len()).then_some(paragraphs)
        })
    }

    fn paragraph(&self, from: usize) -> Option<(Paragraph, usize)> {
        const MOST: u32 = 100_000;
        let style = self.styles.get(&u32_at(self.bytes, from)?)?;
        let count = u32_at(self.bytes, from + 6).filter(|count| (1..=MOST).contains(count))?;
        let (mut at, mut runs) = (from + 10, Vec::new());
        for _ in 0..count {
            let (run, end) = self.run(at, &style.look)?;
            runs.push(run);
            at = end;
        }
        let (letters, owners, end) = letters(self.bytes, at)?;
        Some((Paragraph { letters, runs: by_letter(runs, &owners), manner: style.manner.clone() }, end))
    }

    /// How many letters, a bit for each thing that differs from the style, and what it is instead.
    fn run(&self, from: usize, look: &Look) -> Option<(Run, usize)> {
        const LANGUAGE: u8 = 8;
        const KNOWN: u8 = LANGUAGE;
        let letters = u16_at(self.bytes, from)?.into();
        let [first, second] = [2, 3].map(|place| self.bytes.get(from + place).copied());
        let (first, second) = (first?, second?);
        let (mut at, mut look) = (from + 4, look.clone());
        let mut next = |length: usize| {
            at += length;
            at - length
        };
        for bit in (0..8).filter(|bit| first & (1 << bit) != 0) {
            let place = next(4);
            let value = u32_at(self.bytes, place)?;
            match bit {
                0 => look.set_font(self.fonts, Some(value)),
                1 => look.set_weight(Some(value)),
                2 => look.set_size(Some(value.cast_signed())),
                6 => {
                    look.set_paint(self.paints.get(&value));
                    // How the fill lies on the letters.
                    next(48);
                }
                _ => {}
            }
        }
        if second & !KNOWN != 0 {
            return None;
        }
        if second & LANGUAGE != 0 {
            let place = next(4);
            next((u32_at(self.bytes, place)? as usize).checked_mul(if self.version < 1200 { 1 } else { 2 })?);
        }
        Some((Run { letters, look }, at))
    }
}

/// A part of a line in one look, measured from the start of the line.
struct Piece<'s> {
    text: String,
    look: &'s Look,
    font: Option<usize>,
    from: f64,
    width: f64,
    /// Where each glyph stands, from the start of the piece.
    glyphs: Vec<(u32, f64)>,
}

/// Width of a letter for which there is no font, in text sizes.
const GUESSED: f64 = 0.55;
const GUESSED_SPACE: f64 = 0.28;

fn measured(text: &str, font: Option<&Font>, size: f64, spacing: Spacing) -> (f64, Vec<(u32, f64)>) {
    let space = font.and_then(|font| Some(font.width(font.glyph(' ')?))).unwrap_or(GUESSED_SPACE);
    let (mut across, mut glyphs, mut last) = (0.0, Vec::new(), None);
    for letter in text.chars() {
        let glyph = font.and_then(|font| font.glyph(letter));
        if letter == ' ' {
            across += space * spacing.words;
            last = None;
            continue;
        }
        if let (Some(font), Some(before), Some(glyph)) = (font, last, glyph) {
            across += font.between(before, glyph);
        }
        if last.is_some() {
            across += spacing.letters * space;
        }
        let width = font.zip(glyph).map_or(GUESSED, |(font, glyph)| font.width(glyph));
        if let Some(glyph) = glyph {
            glyphs.push((glyph, across * size));
        }
        last = Some(glyph.unwrap_or(0));
        across += width;
    }
    (across * size, glyphs)
}

impl<'t> Reader<'t> {
    pub fn text(&mut self, nodes: &'t [Node], record: &Record<'t>, matrix: Matrix, told: Option<Bounds>) -> Vec<Item> {
        let bytes = leaves(nodes, b"txsm").next().map_or(&[][..], |span| self.tree.bytes(span));
        let version = self.tree.version;
        let old = Old { bytes, styles: &self.styles, paints: &self.paints, fonts: &self.fonts, version };
        let Some(story) = (if version < JSON { old.story() } else { story(bytes) }) else {
            self.lose(OLD_TEXT);
            return Vec::new();
        };
        let shelf = self.shelf.get_or_init(Shelf::new);
        // The fonts, each opened once.
        let (mut faces, mut fonts): (HashMap<&Typeface, usize>, Vec<Option<Font>>) = (HashMap::new(), Vec::new());
        for run in story.iter().flat_map(|paragraph| &paragraph.runs) {
            if !faces.contains_key(&run.look.face) {
                let Typeface { family, weight, italic } = &run.look.face;
                faces.insert(&run.look.face, fonts.len());
                fonts.push(shelf.find(family, *weight, 100.0, *italic));
            }
        }
        let place = |face: &Typeface| faces.get(face).copied().filter(|at| fonts[*at].is_some());
        let (mut lines, mut owners): (Vec<Vec<Piece>>, Vec<&Paragraph>) = (Vec::new(), Vec::new());
        let mut at = 0;
        for (paragraph, run) in story.iter().flat_map(|paragraph| paragraph.runs.iter().map(move |run| (paragraph, run))) {
            if !owners.last().is_some_and(|last| std::ptr::eq(*last, paragraph)) {
                lines.push(Vec::new());
                owners.push(paragraph);
                at = 0;
            }
            let count = paragraph.letters.len();
            let letters = &paragraph.letters[at.min(count)..(at + run.letters).min(count)];
            at += run.letters;
            for (index, part) in letters.split(|letter| matches!(letter, '\r' | '\n' | '\u{b}')).enumerate() {
                if index > 0 {
                    lines.push(Vec::new());
                    owners.push(paragraph);
                }
                let shown = part.iter().filter(|letter| **letter != '\0');
                let text: String = shown.map(|letter| if letter.is_control() { ' ' } else { *letter }).collect();
                if text.is_empty() {
                    continue;
                }
                let font = place(&run.look.face);
                let own = font.and_then(|at| fonts[at].as_ref());
                let (width, glyphs) = measured(&text, own, run.look.size, paragraph.manner.spacing);
                let from = lines.last().and_then(|line| line.last()).map_or(0.0, |piece: &Piece| piece.from + piece.width);
                lines.last_mut().expect("there is a first line").push(Piece { text, look: &run.look, font, from, width, glyphs });
            }
        }
        // How far below the first line each one lies.
        let mut depths: Vec<f64> = Vec::new();
        for owner in &owners {
            let look = owner.runs.first().map(|run| &run.look);
            let size = look.map_or(0.0, |look| look.size);
            let step = match owner.manner.pitch {
                Pitch::Told(pitch) => pitch,
                Pitch::OfSize(pitch) => pitch * size,
                Pitch::OfHeight(pitch) => {
                    let font = look.and_then(|look| fonts[place(&look.face)?].as_ref());
                    let height = font.map_or(1.15, |font| {
                        let (high, low) = font.reach();
                        high - low
                    });
                    pitch * height * size
                }
            };
            depths.push(depths.last().map_or(0.0, |depth| depth + step));
        }
        if owners.iter().all(|owner| matches!(owner.manner.pitch, Pitch::OfHeight(_))) {
            let times = fit(&lines, &fonts, matrix, told, &depths);
            depths.iter_mut().for_each(|depth| *depth *= times);
        }

        let is_drawn = record.number(argument::OUTLINE).is_some_and(|id| self.pens.contains_key(&id));
        let paint = record.number(argument::FILL).and_then(|id| self.paints.get(&id));
        let is_ramp = paint.is_some_and(|paint| paint.fountain().is_some());
        let whole = paint.and_then(Paint::color);
        let has_fill = !matches!(paint, Some(Paint::None));
        let mut items = Vec::new();
        for ((line, owner), depth) in lines.iter().zip(&owners).zip(&depths) {
            let end = line.last().map_or(0.0, |piece| piece.from + piece.width);
            let start = -owner.manner.side * end;
            for piece in line.iter().filter(|piece| !piece.text.trim().is_empty()) {
                let lies = Matrix([1.0, 0.0, 0.0, 1.0, start + piece.from, -depth]).then(matrix);
                let font = piece.font.and_then(|at| fonts[at].as_ref());
                let color = piece.look.color.or(whole).unwrap_or(Color::Cmyk([0.0, 0.0, 0.0, 1.0]));
                if piece.look.is_decorated {
                    self.lose(DECORATED);
                }
                if piece.look.is_ramp && !is_ramp {
                    self.lose("text with a gradient or pattern painted in one colour");
                }
                if let Some(font) = font.filter(|_| is_drawn || is_ramp || !has_fill) {
                    self.lose(AS_CURVES);
                    let path = outline(font, piece, lies);
                    let own = piece.look.color.filter(|_| !is_ramp && has_fill);
                    items.extend(self.painted(path, record, matrix, own));
                    continue;
                }
                if font.is_none() {
                    self.lose(NO_FONT);
                }
                let (high, low) = font.map_or((0.9, 0.25), |font| {
                    let (high, low) = font.reach();
                    (high, -low)
                });
                // Sizes are points, so the units of the file go out of the matrix.
                let points = |length: f64| length / UNITS_PER_POINT;
                let lies = Matrix([UNITS_PER_POINT, 0.0, 0.0, UNITS_PER_POINT, 0.0, 0.0]).then(lies);
                items.push(Item::Text(TextLine {
                    text: piece.text.clone(),
                    face: piece.look.face.clone(),
                    size: points(piece.look.size),
                    color,
                    overprint: false,
                    mix: Mix::SOLID,
                    matrix: lies.0,
                    width: points(piece.width),
                    ascent: points(high * piece.look.size),
                    descent: points(low * piece.look.size),
                    spacing: owner.manner.spacing,
                    outline: None,
                }));
            }
        }
        items
    }
}

/// The letters of a piece as curves on the page.
fn outline(font: &Font, piece: &Piece, lies: Matrix) -> Vec<Segment> {
    let size = piece.look.size;
    let letters = piece.glyphs.iter().flat_map(|(glyph, x)| {
        let on_line = Matrix([size, 0.0, 0.0, size, *x, 0.0]).then(lies);
        let path = font.face().path(*glyph).unwrap_or_default();
        path.into_iter().map(move |part| part.map(|point| on_line.apply(point.x, point.y)))
    });
    letters.collect()
}

/// How many times as far the lines lie apart, so that the ink of all of them fills the box that the file tells. A font that is
/// missing here has another height.
fn fit(lines: &[Vec<Piece>], fonts: &[Option<Font>], matrix: Matrix, told: Option<Bounds>, depths: &[f64]) -> f64 {
    const MOST_TIMES: f64 = 2.0;
    let [_, b, c, d, ..] = matrix.0;
    let inked = |line: &Vec<Piece>| line.iter().any(|piece| !piece.text.trim().is_empty());
    let last = lines.iter().rposition(inked);
    let (Some(last), Some(told)) = (last.filter(|last| *last > 0), told) else { return 1.0 };
    if b != 0.0 || c != 0.0 || d <= 0.0 {
        return 1.0;
    }
    let ink = |line: &Vec<Piece>| {
        let boxes = line.iter().map(|piece| {
            let font = fonts[piece.font?].as_ref()?;
            Bounds::of_path(&outline(font, piece, Matrix::IDENTITY))
        });
        boxes.flatten().reduce(Bounds::with)
    };
    let lowest = ink(&lines[last]).map_or(0.0, |ink| ink.bottom);
    let base = matrix.apply(0.0, 0.0).y;
    let times = (base + lowest * d - told.bottom) / (d * depths[last]);
    if (1.0 / MOST_TIMES..=MOST_TIMES).contains(&times) { times } else { 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cdr::record::{Record, utf16};

    #[test]
    fn lines_lie_as_far_apart_as_their_box_says() {
        let face = Typeface { family: "Nowhere".into(), weight: 400, italic: false };
        let look = Look { face, size: 20.0, color: None, is_ramp: false, is_decorated: false };
        let piece = || Piece { text: "A".into(), look: &look, font: None, from: 0.0, width: 10.0, glyphs: Vec::new() };
        let lines = [vec![piece()], vec![piece()], vec![piece()], Vec::new()];
        let told = |bottom| Some(Bounds { left: 0.0, bottom, right: 10.0, top: 14.0 });
        let depths = [0.0, 20.0, 40.0, 60.0];
        assert_eq!(fit(&lines, &[], Matrix::IDENTITY, told(-60.0), &depths), 1.5);
        // A box that something else made this large says nothing.
        assert_eq!(fit(&lines, &[], Matrix::IDENTITY, told(-600.0), &depths), 1.0);
        assert_eq!(fit(&lines[..1], &[], Matrix::IDENTITY, told(-60.0), &depths), 1.0);
    }

    #[test]
    fn paragraphs_of_letters_in_two_looks_and_beyond_western_ones() {
        let base = r#"{"character":{"latin":{"font":"Inter","size":"70556","weight":"4096"}},"paragraph":{"justify":"3"}}"#;
        let run = |record: Record, letters: u16, words: &str| {
            record.u16(letters).u16(0).u16(4).u32(3).bytes(&utf16("ENU")).string(words)
        };
        let record = Record::default().zeros(109).u32(2).u32(1).zeros(2).string(base).u32(2);
        let record = run(record, 2, r#"{"character":{}}"#);
        let record = run(record, 3, r#"{"character":{"fill":{"primaryColor":"CMYK,USER,0,50,100,0,100"}}}"#);
        let kinds = [(0, 0), (1, 2), (0, 2), (0, 2)];
        let record = kinds.into_iter().fold(record.u32(4), |record, (wide, run)| record.u16(wide).u16(run).zeros(4));
        let record = record.u32(5).bytes(b"K").bytes(&0x130_u16.to_le_bytes()).bytes(&[0x80, b'r', 0]);
        let other = r#"{"paragraph":{"justify":"2","spacingMethod":"2","beforeParaSpacing":"1200000"}}"#;
        let record = run(record.u32(1).zeros(2).string(other).u32(1), 2, r#"{"character":{}}"#);
        let paragraphs = story(&record.u32(1).zeros(8).u32(1).bytes(b"x").u8(0).0).unwrap();
        assert_eq!(paragraphs[1].letters, ['x']);
        assert!(matches!(paragraphs[1].manner, Manner { side: 0.5, pitch: Pitch::OfSize(1.2), .. }));
        let story = &paragraphs[0];
        assert_eq!(story.letters, ['K', 'İ', '€', 'r']);
        assert_eq!(story.runs.iter().map(|run| run.letters).collect::<Vec<_>>(), [1, 3]);
        assert_eq!(story.runs[0].look.face, Typeface { family: "Inter".into(), weight: 700, italic: false });
        assert_eq!(story.runs[1].look.color, Some(Color::Cmyk([0.0, 0.5, 1.0, 0.0])));
        assert!((story.manner.side - 1.0).abs() < 1e-9);
    }

    #[test]
    fn words_with_two_bytes_a_letter() {
        let words_of = |bytes: &[u8]| words(bytes, 0).map(|(value, end)| (value["a"].as_str().map(str::to_owned), end));
        let told = r#"{"a":"ş"}"#;
        let wide = Record::default().zeros(6).u32(told.encode_utf16().count() as u32).bytes(&utf16(told)).0;
        assert_eq!(words_of(&wide), Some((Some("ş".to_owned()), wide.len())));
        assert_eq!(words_of(&wide[..wide.len() - 1]), None);
    }

    /// Laid out as CorelDRAW 2024 saves a drawing for version 15.
    #[test]
    fn text_from_before_version_16() {
        const ENGLISH: [u16; 3] = [b'E' as u16, b'N' as u16, b'U' as u16];
        let numbers = |record: Record, numbers: &[u32]| numbers.iter().fold(record, |record, number| record.u32(*number));
        let table = numbers(Record::default(), &[1, 1, 1, 0, 6]).zeros(48);
        let table = numbers(table, &[1, 2, 0, 1, 1, 3, 0, 255, 255, 255, 0, 303, 303, 303, 70_556, 70_556, 70_556, 4096, 64, 64]);
        let table = numbers(table, &[1, 4, 0, 3]);
        let table = numbers(table, &[1, 5, 0, 0x3ff, 500_000, 0, 2_000_000, 1_200_000, 1_200_000, 0, 0, 0, 0, 0]);
        let table = numbers(table, &[1, 6, 0]).zeros(144 + 5 * 4);
        let table = numbers(table, &[1, 7, 0, 0]);
        let table = numbers(table, &[2, 9, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7]).0;
        let fonts = HashMap::from([(303, "Noto Sans".to_owned())]);
        let color = Color::Rgb([1.0, 0.0, 0.0]);
        let paints = HashMap::from([(6, Paint::Other(color)), (8, Paint::Other(Color::Gray(0.5)))]);
        let styles = styles(&table, 1500, &fonts, &paints).unwrap();

        let run = |record: Record, letters: u16, first: u8| record.u16(letters).u8(first).u8(8);
        let english = |record: Record| ENGLISH.into_iter().fold(record.u32(3), Record::u16);
        let record = Record::default().zeros(109).u32(1).u32(9).zeros(2).u32(2);
        let record = english(run(record, 2, 0));
        let record = english(run(record, 2, 0b100_0010).u32(128).u32(8).zeros(48));
        // The first run counts the end of the paragraph, so its letter is one less than it says.
        let kinds = record.u32(3).zeros(8).u16(0).u16(2).zeros(4).u16(0).u16(2).zeros(4);
        let bytes = kinds.u32(3).bytes(b"abc").u8(0).0;
        let read = |bytes: &[u8]| Old { bytes, styles: &styles, paints: &paints, fonts: &fonts, version: 1500 }.story();
        let story = read(&bytes).unwrap();
        let [paragraph] = &story[..] else { panic!("there is one paragraph") };
        assert_eq!(paragraph.letters, ['a', 'b', 'c']);
        let face = |weight, italic| Typeface { family: "Noto Sans".into(), weight, italic };
        let [bold, slanted] = &paragraph.runs[..] else { panic!("there are two runs") };
        assert_eq!((bold.letters, slanted.letters), (1, 2));
        assert_eq!((&bold.look.face, bold.look.size, bold.look.color), (&face(700, false), 70_556.0, Some(color)));
        assert_eq!((&slanted.look.face, slanted.look.color), (&face(400, true), Some(Color::Gray(0.5))));
        let Manner { side, pitch, spacing } = &paragraph.manner;
        assert_eq!((*side, *spacing), (1.0, Spacing { letters: 0.5, words: 2.0 }));
        assert!(matches!(pitch, Pitch::OfHeight(1.2)));
        assert!(read(&bytes[..bytes.len() - 2]).is_none());
    }
}
