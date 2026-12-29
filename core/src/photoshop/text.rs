//! Text layers as text. Photoshop keeps the letters with their looks, but not where it set each line, so the lines are set
//! once more here. They are only taken where they look like the dots that Photoshop drew of them.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::fonts::words::Words;
use crate::fonts::{self, Font};
use crate::matrix::{Bounds, Matrix};
use crate::pdf::object::{Object as Entry, Parser};
use crate::vector::{Color, Mix, Segment, Spacing, TextLine, Typeface};

use super::Layer;
use super::cursor::Cursor;
use super::descriptor::Object;
use super::drawing::Paper;
use super::sheet::{MOST, Stuff};

/// Fonts that were asked for, also those that are not there.
#[derive(Default)]
pub struct Fonts(HashMap<String, Option<Font>>);

impl Fonts {
    fn bring(&mut self, names: impl Iterator<Item = String>) {
        let new: HashSet<String> = names.filter(|name| !self.0.contains_key(name)).collect();
        let mut found = fonts::find(&new);
        self.0.extend(new.into_iter().map(|name| (name.clone(), found.remove(&name))));
    }

    fn of(&self, name: &str) -> Option<&Font> {
        self.0.get(name)?.as_ref()
    }
}

/// Why a text stays a picture.
#[derive(Debug, PartialEq)]
pub enum Not {
    /// It is set in a way that is not followed here.
    Followed,
    /// Its font is not on this computer.
    Found,
}

/// How letters look.
#[derive(Clone, Debug, PartialEq)]
struct Look {
    font: String,
    size: f64,
    /// How much wider and higher the letters are than the font has them.
    stretch: (f64, f64),
    /// Room after each letter in text sizes.
    tracking: f64,
    rise: f64,
    /// From line to line, if it does not follow from the size.
    leading: Option<f64>,
    is_kerned: bool,
    /// All letters are shown as capitals.
    is_raised: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Manner {
    /// 0 to the left, 1 to the right, 2 to the middle; from 3 on both sides, with the last line as the first three, then as
    /// long as the others.
    side: u8,
    first: f64,
    indents: (f64, f64),
    before: f64,
    after: f64,
    /// From line to line in text sizes.
    leading: f64,
}

/// What Photoshop does not write into a file: whether lines may end at hyphens, whether capitals keep the dot of an i, as in
/// Turkish, and whether a line that barely fits its box goes on in the next one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Way {
    has_dots: bool,
    ends_at_hyphens: bool,
    is_narrow: bool,
}

/// A text layer as the file tells it, in dots, y downwards.
#[derive(Clone, Debug, PartialEq)]
pub struct Story {
    place: Matrix,
    /// Its box, if it does not begin at a point.
    room: Option<(f64, f64)>,
    letters: Vec<char>,
    looks: Vec<(usize, Look)>,
    manners: Vec<(usize, Manner)>,
    way: Way,
}

/// Letters of one look on one line.
struct Piece {
    letters: Range<usize>,
    x: f64,
    y: f64,
    length: f64,
}

fn get<'e>(entry: &'e Entry, path: &[&str]) -> Option<&'e Entry> {
    path.iter().try_fold(entry, |entry, step| match entry {
        Entry::Array(items) => items.get(step.parse::<usize>().ok()?),
        entry => entry.dict()?.get(*step),
    })
}

/// Values that each count for so many letters, with where they end.
fn runs<'e>(entry: &'e Entry, name: &str, inside: &[&str]) -> Vec<(usize, &'e Entry)> {
    let list = |part: &str| get(entry, &["EngineDict", name, part]).and_then(Entry::array).unwrap_or_default();
    let mut end = 0;
    let counts = list("RunLengthArray").iter().map(|count| count.number().unwrap_or(0.0).max(0.0) as usize);
    let runs = list("RunArray").iter().zip(counts).filter_map(|(run, count)| {
        end = count.saturating_add(end);
        Some((end, get(run, inside)?))
    });
    runs.collect()
}

fn at<T>(runs: &[(usize, T)], letter: usize) -> Option<&T> {
    runs.get(runs.partition_point(|(end, _)| *end <= letter)).or(runs.last()).map(|(_, value)| value)
}

fn text(entry: &Entry) -> Option<Vec<u16>> {
    let wide = entry.string()?.strip_prefix(b"\xFE\xFF")?;
    Some(wide.chunks_exact(2).map(|pair| u16::from_be_bytes([pair[0], pair[1]])).collect())
}

/// The same with returns inside texts as escapes: a PDF, whose rules Photoshop follows here in all else, reads others as
/// line feeds.
fn with_returns(told: &[u8]) -> Vec<u8> {
    let (mut kept, mut is_inside, mut is_escaped) = (Vec::with_capacity(told.len()), false, false);
    for byte in told {
        match byte {
            b'\r' if is_inside => kept.extend(b"\\015"),
            byte => kept.push(*byte),
        }
        if !is_escaped {
            is_inside = if is_inside { *byte != b')' } else { *byte == b'(' };
        }
        is_escaped = is_inside && !is_escaped && *byte == b'\\';
    }
    kept
}

impl Look {
    fn read(whole: &Entry, own: &Entry) -> Option<Self> {
        let index = get(whole, &["ResourceDict", "TheNormalStyleSheet"]).and_then(Entry::number).unwrap_or(0.0) as usize;
        let usual = get(whole, &["ResourceDict", "StyleSheetSet", &index.to_string(), "StyleSheetData"]);
        let get_ = |name: &str| get(own, &[name]).or_else(|| get(usual?, &[name]));
        let number = |name: &str, usual: f64| get_(name).and_then(Entry::number).unwrap_or(usual);
        let is = |name: &str, usual: bool| if let Some(Entry::Bool(is)) = get_(name) { *is } else { usual };
        let caps = number("FontCaps", 0.0) as u8;
        let is_plain = !is("FauxBold", false)
            && !is("FauxItalic", false)
            && !is("Underline", false)
            && !is("Strikethrough", false)
            && !is("StrokeFlag", false)
            && is("FillFlag", true)
            && number("FontBaseline", 0.0) == 0.0
            && number("Tsume", 0.0) == 0.0
            && number("Kerning", 0.0) == 0.0
            && caps != 1;
        let font = get(whole, &["ResourceDict", "FontSet", &(number("Font", 0.0) as usize).to_string(), "Name"])?;
        Some(Self {
            font: String::from_utf16(&text(font)?).ok()?,
            size: number("FontSize", 12.0),
            stretch: (number("HorizontalScale", 1.0), number("VerticalScale", 1.0)),
            tracking: number("Tracking", 0.0) / 1000.0,
            rise: number("BaselineShift", 0.0),
            leading: (!is("AutoLeading", true)).then(|| number("Leading", 0.0)),
            is_kerned: is("AutoKerning", true),
            is_raised: caps == 2,
        })
        .filter(|look| is_plain && look.size > 0.0 && look.stretch.0 > 0.0 && look.stretch.1 > 0.0)
    }
}

impl Manner {
    fn read(whole: &Entry, own: &Entry) -> Self {
        let index = get(own, &["DefaultStyleSheet"]).and_then(Entry::number).unwrap_or(0.0) as usize;
        let usual = get(whole, &["ResourceDict", "ParagraphSheetSet", &index.to_string(), "Properties"]);
        let number = |name: &str, other: f64| {
            let entry = get(own, &["Properties", name]).or_else(|| get(usual?, &[name]));
            entry.and_then(Entry::number).unwrap_or(other)
        };
        Self {
            side: number("Justification", 0.0) as u8,
            first: number("FirstLineIndent", 0.0),
            indents: (number("StartIndent", 0.0), number("EndIndent", 0.0)),
            before: number("SpaceBefore", 0.0),
            after: number("SpaceAfter", 0.0),
            leading: number("AutoLeading", 1.2),
        }
    }
}

impl Story {
    pub fn read(layer: &Layer) -> Option<Self> {
        const MOST_LETTERS: usize = 100_000;
        let mut from = Cursor::new(layer.tag(b"TySh")?);
        from.take(2)?;
        let mut place = [0.0; 6];
        for number in &mut place {
            *number = from.fraction()?;
        }
        from.take(6)?;
        let about = Object::read(&mut from)?;
        from.take(6)?;
        let bent = Object::read(&mut from)?;
        if about.word("Ornt") != Some("Hrzn") || bent.word("warpStyle").is_some_and(|style| style != "warpNone") {
            return None;
        }
        let whole = Parser::content(&with_returns(about.bytes("EngineData")?)).object()?;
        let units = text(get(&whole, &["EngineDict", "Editor", "Text"])?)?;
        // One number for each letter, as the lengths of the runs count them.
        let letters: Vec<char> = units.iter().map(|unit| char::from_u32((*unit).into())).collect::<Option<_>>()?;
        if letters.len() > MOST_LETTERS || letters.iter().any(|letter| is_joined(*letter)) {
            return None;
        }
        let looks = runs(&whole, "StyleRun", &["StyleSheet", "StyleSheetData"]);
        let looks = looks.into_iter().map(|(end, own)| Some((end, Look::read(&whole, own)?))).collect::<Option<_>>()?;
        let manners = runs(&whole, "ParagraphRun", &["ParagraphSheet"]);
        let manners = manners.into_iter().map(|(end, own)| (end, Manner::read(&whole, own))).collect();
        let shape = get(&whole, &["EngineDict", "Rendered", "Shapes", "Children", "0", "Cookie", "Photoshop"]);
        let side = |index| get(shape?, &["BoxBounds", index]).and_then(Entry::number);
        let mut place = Matrix(place);
        let room = match (side("0"), side("1"), side("2"), side("3")) {
            (Some(left), Some(top), Some(right), Some(bottom)) => {
                place = Matrix([1.0, 0.0, 0.0, 1.0, left, top]).then(place);
                Some((right - left, bottom - top))
            }
            _ => None,
        };
        Some(Self { place, room, letters, looks, manners, way: Way::default() })
    }

    /// The same text in each way in which Photoshop may have set it.
    pub fn ways(self) -> impl Iterator<Item = Self> {
        let is_raised = self.looks.iter().any(|(_, look)| look.is_raised);
        let has_box = self.room.is_some();
        let has_hyphen = has_box && self.letters.contains(&'-');
        (0..8)
            .map(|way| Way { is_narrow: way & 4 != 0, has_dots: way & 2 != 0, ends_at_hyphens: way & 1 != 0 })
            .filter(move |way| {
                (is_raised || !way.has_dots) && (has_hyphen || !way.ends_at_hyphens) && (has_box || !way.is_narrow)
            })
            .map(move |way| Self { way, ..self.clone() })
    }

    /// Where the letters of a line end that begins there, and how long it is without the spaces at its end.
    fn line(&self, start: usize, end: usize, room: f64, steps: &[f64]) -> (usize, f64) {
        /// A line may be longer than its box by what nobody sees.
        const OVER: f64 = 0.01;
        const NARROW: f64 = 0.997;
        let room = if self.way.is_narrow { room * NARROW } else { room };
        let (mut length, mut shown, mut last) = (0.0, 0.0, None);
        for (at, step) in steps.iter().enumerate().take(end).skip(start) {
            length += step;
            if self.letters[at] == ' ' {
                last = Some((at + 1, shown));
                continue;
            }
            if length > room + OVER {
                if let Some(last) = last {
                    return last;
                }
                if at > start {
                    return (at, shown);
                }
            }
            shown = length;
            if self.letters[at] == '-' && self.way.ends_at_hyphens {
                last = Some((at + 1, shown));
            }
        }
        (end, shown)
    }

    /// Sets the letters in lines, the first of them `lower` than its font tells.
    fn set(&self, fonts: &Fonts, lower: f64) -> Option<Vec<Piece>> {
        const RETURN: char = '\r';
        const BREAK: char = '\u{3}';
        let mut steps = Vec::with_capacity(self.letters.len());
        for (index, letter) in self.letters.iter().enumerate() {
            let look = at(&self.looks, index)?;
            let font = fonts.of(&look.font)?;
            if matches!(*letter, RETURN | BREAK) {
                steps.push(0.0);
                continue;
            }
            let glyph = font.glyph(look.shown(*letter, self.way))?;
            let next = self.letters.get(index + 1).filter(|_| look.is_kerned && at(&self.looks, index + 1) == Some(look));
            let next = next.and_then(|next| font.glyph(look.shown(*next, self.way)));
            let more = next.map_or(0.0, |next| font.between(glyph, next));
            steps.push((font.width(glyph) + more + look.tracking) * look.size * look.stretch.0);
        }
        let mut pieces = Vec::new();
        let (mut start, mut y, mut is_first, mut after) = (0, 0.0, true, 0.0);
        while start < self.letters.len() {
            let manner = *at(&self.manners, start)?;
            let end = (start..self.letters.len()).find(|at| self.letters[*at] == RETURN).unwrap_or(self.letters.len());
            let (mut from, mut stop) = (start, start);
            loop {
                let is_begin = from == start;
                if stop <= from {
                    stop = (from..end).find(|at| self.letters[*at] == BREAK).unwrap_or(end);
                }
                let left = if self.room.is_some() { manner.indents.0 + if is_begin { manner.first } else { 0.0 } } else { 0.0 };
                let room = self.room.map_or(f64::INFINITY, |(width, _)| width - left - manner.indents.1);
                let (to, length) = self.line(from, stop, room, &steps);
                // Empty lines are as high as the letter that ends them.
                let looks = (from..to.max(from + 1)).filter_map(|letter| at(&self.looks, letter));
                let down = looks.clone().map(|look| look.leading.unwrap_or(look.size * look.stretch.1 * manner.leading));
                let down = down.fold(0.0, f64::max);
                if !is_first {
                    y += down + if is_begin { manner.before + after } else { 0.0 };
                } else if self.room.is_some() {
                    let high = looks.filter_map(|look| Some(fonts.of(&look.font)?.rise() * look.size * look.stretch.1));
                    y += lower + high.fold(0.0, f64::max);
                }
                is_first = false;
                if self.room.is_some_and(|(_, height)| y > height) {
                    return Some(pieces);
                }
                let spaces = self.letters[from..to].iter().collect::<String>().trim_end().matches(' ').count();
                let is_full = self.room.is_some() && manner.side >= 3 && (to < stop || manner.side > 5) && spaces > 0;
                let more = if is_full { (room - length) / spaces as f64 } else { 0.0 };
                let length = length + more * spaces as f64;
                let part = match manner.side {
                    1 | 4 => 1.0,
                    2 | 5 => 0.5,
                    _ => 0.0,
                };
                let whole = if self.room.is_some() { room } else { 0.0 };
                let x = left + if more > 0.0 { 0.0 } else { (whole - length) * part };
                self.pieces(from..to, (x, y), more, &steps, &mut pieces);
                from = if to < end && self.letters[to] == BREAK { to + 1 } else { to };
                if to == end {
                    break;
                }
            }
            after = manner.after;
            start = end + 1;
        }
        Some(pieces)
    }

    /// Splits a line where its look changes.
    fn pieces(&self, line: Range<usize>, (mut x, y): (f64, f64), more: f64, steps: &[f64], pieces: &mut Vec<Piece>) {
        let mut start = line.start;
        while start < line.end {
            let look = at(&self.looks, start);
            let end = (start..line.end).find(|letter| at(&self.looks, *letter) != look).unwrap_or(line.end);
            let step = |letter: usize| steps[letter] + if self.letters[letter] == ' ' { more } else { 0.0 };
            // Spaces outside have no look.
            let is_shown = |letter: &usize| self.letters[*letter] != ' ';
            if let (Some(first), Some(last)) = ((start..end).find(is_shown), (start..end).rfind(is_shown)) {
                let before: f64 = (start..first).map(step).sum();
                pieces.push(Piece { letters: first..last + 1, x: x + before, y, length: (first..last).map(step).sum() });
            }
            x += (start..end).map(step).sum::<f64>();
            start = end;
        }
    }

    /// The lines of the text on the page, with the curves of their letters, in the colours that the layer has there.
    pub fn lines(&self, fonts: &mut Fonts, paper: Paper, stuff: &Stuff, mix: Mix) -> Result<Vec<Set>, Not> {
        fonts.bring(self.looks.iter().map(|(_, look)| look.font.clone()));
        if self.looks.iter().any(|(_, look)| fonts.of(&look.font).is_none()) {
            return Err(Not::Found);
        }
        /// Less than this is how two programs draw the same edge.
        const CLOSE: f64 = 0.1;
        let sets = self.sets(fonts, 0.0, (paper, stuff, mix)).ok_or(Not::Followed)?;
        // Which of its heights Photoshop takes from a font for the first line of a box depends on the font.
        let lower = if self.room.is_some() { self.lower(&sets, paper, stuff) } else { None };
        match lower.filter(|lower| lower.abs() > CLOSE) {
            Some(lower) => self.sets(fonts, lower, (paper, stuff, mix)).ok_or(Not::Followed),
            None => Ok(sets),
        }
    }

    /// How much lower the dots of the layer begin than these lines, in the text's own measure.
    fn lower(&self, sets: &[Set], paper: Paper, stuff: &Stuff) -> Option<f64> {
        let back = paper.matrix().inverse()?.then(self.place.inverse()?);
        let wide = stuff.place.width();
        /// Less than this can come from how a program draws edges.
        const SEEN: f32 = 0.05;
        let mut rows = stuff.cover.chunks(wide.max(1)).map(|row| row.iter().copied().fold(0.0, f32::max)).enumerate();
        // A row that is covered in part tells where in it the letters begin.
        let (row, solid) = rows.find(|(_, solid)| *solid > SEEN)?;
        let shown = row as f64 + 1.0 - f64::from(solid);
        let to_text = self.place.inverse()?;
        let first = to_text.apply(f64::from(stuff.place.left), f64::from(stuff.place.top) + shown).y;
        let tops = sets.iter().filter_map(|set| Bounds::of_path(set.outline())).map(|area| back.apply(area.left, area.top).y);
        let Matrix([_, leaning, turned, ..]) = self.place;
        let is_upright = leaning.abs() < 1e-6 && turned.abs() < 1e-6;
        tops.reduce(f64::min).filter(|_| is_upright).map(|top| first - top)
    }

    fn sets(&self, fonts: &Fonts, lower: f64, (paper, stuff, mix): (Paper, &Stuff, Mix)) -> Option<Vec<Set>> {
        let mut lines = Vec::new();
        for Piece { letters, x, y, length } in self.set(fonts, lower)? {
            let look = at(&self.looks, letters.start)?;
            let font = fonts.of(&look.font)?;
            let to_dots = Matrix([1.0, 0.0, 0.0, -1.0, x, y - look.rise]).then(self.place);
            let Matrix([a, b, c, d, e, f]) = to_dots.then(paper.matrix());
            let (size, high) = (look.size * look.stretch.1, c.hypot(d));
            if high <= 0.0 {
                return None;
            }
            let text: String = self.letters[letters].iter().map(|letter| look.shown(*letter, self.way)).collect();
            let space = font.glyph(' ').map_or(0.25, |glyph| font.width(glyph)).max(0.01);
            let (up, down) = font.reach();
            let size = size * high;
            let wide = look.stretch.0 / look.stretch.1;
            let mut line = TextLine {
                text,
                face: Typeface {
                    family: font.family.clone(),
                    weight: (font.weight().clamp(100, 900) as u16).next_multiple_of(100),
                    italic: font.is_slanted(),
                },
                size,
                color: Color::Gray(0.0),
                overprint: false,
                mix,
                // How far the letters are drawn out is in the matrix, as not every format has a place of its own for it.
                matrix: [a * wide / high, b * wide / high, c / high, d / high, e, f],
                width: 0.0,
                ascent: up * size,
                descent: down.abs() * size,
                spacing: Spacing { letters: look.tracking / space, words: 1.0 },
                outline: None,
            };
            let own = |line: &TextLine| -> f64 {
                Words::of(line, font).glyphs.iter().map(|(glyph, _, more)| font.width(*glyph) + more).sum()
            };
            // All that a line has beyond its letters goes into its spaces.
            let last = line.text.chars().last().and_then(|letter| font.glyph(letter)).map_or(0.0, |glyph| font.width(glyph));
            let length = length / (look.size * look.stretch.0) + last;
            let spaces = line.text.split(' ').filter(|word| !word.is_empty()).count().saturating_sub(1);
            if spaces > 0 {
                line.spacing.words += (length - own(&line)) / spaces as f64 / space;
            }
            line.width = own(&line) * size;
            line.outline = Some(Words::of(&line, font).outline(&line, font));
            let dot = dot_of(&line, paper, stuff)?;
            lines.push(Set { line, dot });
        }
        Some(lines)
    }
}

/// A line, and the numbers of its colour in the picture.
pub struct Set {
    pub line: TextLine,
    pub dot: [f32; MOST],
}

impl Set {
    pub fn outline(&self) -> &[Segment] {
        self.line.outline.as_deref().unwrap_or_default()
    }
}

impl Look {
    fn shown(&self, letter: char, way: Way) -> char {
        if letter == 'i' && self.is_raised && way.has_dots {
            return '\u{130}';
        }
        let mut capitals = letter.to_uppercase();
        match (capitals.next(), capitals.next()) {
            (Some(capital), None) if self.is_raised => capital,
            _ => letter,
        }
    }
}

/// Letters that change with those beside them, which a font tells in tables that are not read here.
fn is_joined(letter: char) -> bool {
    matches!(u32::from(letter), 0x300..=0x36F | 0x590..=0x109F | 0x1780..=0x18AF | 0xD800..=0xDFFF | 0xFB1D..=0xFEFC)
}

/// The colour of the layer where the letters are most solid.
fn dot_of(line: &TextLine, paper: Paper, stuff: &Stuff) -> Option<[f32; MOST]> {
    const STEPS: i32 = 256;
    let area = Bounds::of_path(line.outline.as_deref()?)?;
    let back = paper.matrix().inverse()?;
    let mut best = (0.0, (0, 0));
    for index in 0..STEPS * STEPS {
        let part = |step: i32| (f64::from(step) + 0.5) / f64::from(STEPS);
        let across = area.left + (area.right - area.left) * part(index % STEPS);
        let up = area.bottom + (area.top - area.bottom) * part(index / STEPS);
        let place = back.apply(across, up);
        let (x, y) = (place.x.floor() as i32, place.y.floor() as i32);
        let place = stuff.place;
        if (place.left..place.right).contains(&x) && (place.top..place.bottom).contains(&y) {
            let solid = stuff.cover[(y - place.top) as usize * place.width() + (x - place.left) as usize];
            if solid > best.0 {
                best = (solid, (x, y));
            }
        }
    }
    let mut dot = [0.0; MOST];
    let (solid, (x, y)) = best;
    stuff.paint.dot(x, y, &mut dot[..4]);
    (solid > 0.0).then_some(dot)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(size: f64) -> Look {
        Look {
            font: "Plain".into(),
            size,
            stretch: (1.0, 1.0),
            tracking: 0.0,
            rise: 0.0,
            leading: None,
            is_kerned: false,
            is_raised: false,
        }
    }

    fn story(letters: &str, looks: Vec<(usize, Look)>) -> Story {
        let way = Way { ends_at_hyphens: true, ..Way::default() };
        Story { place: Matrix::IDENTITY, room: None, letters: letters.chars().collect(), looks, manners: Vec::new(), way }
    }

    /// Where each line ends if every letter is one wide.
    fn ends(letters: &str, room: f64) -> Vec<(usize, f64)> {
        let story = story(letters, Vec::new());
        let (steps, mut ends) = (vec![1.0; story.letters.len()], vec![(0, 0.0)]);
        while let Some((from, _)) = ends.last().filter(|(from, _)| *from < story.letters.len()) {
            ends.push(story.line(*from, story.letters.len(), room, &steps));
        }
        ends.split_off(1)
    }

    #[test]
    fn a_text_is_set_in_each_way_that_changes_it() {
        let raised = |is_raised: bool| Look { is_raised, ..look(10.0) };
        let ways = |letters: &str, is_raised: bool| {
            let story = Story { room: Some((9.0, 9.0)), ..story(letters, vec![(9, raised(is_raised))]) };
            let wide = story.ways().filter(|story| !story.way.is_narrow);
            wide.map(|story| (story.way.has_dots, story.way.ends_at_hyphens)).collect::<Vec<_>>()
        };
        assert_eq!(ways("in", false), [(false, false)]);
        assert_eq!(ways("in-to", false), [(false, false), (false, true)]);
        assert_eq!(ways("in", true), [(false, false), (true, false)]);
        let of_room = |room| Story { room, ..story("in", vec![(9, raised(false))]) }.ways().count();
        assert_eq!((of_room(Some((9.0, 9.0))), of_room(None)), (2, 1));
        assert_eq!(raised(true).shown('i', Way::default()), 'I');
        assert_eq!(raised(true).shown('i', Way { has_dots: true, ..Way::default() }), '\u{130}');
    }

    #[test]
    fn lines_end_at_spaces_and_hyphens() {
        assert_eq!(ends("one two three", 7.0), [(8, 7.0), (13, 5.0)]);
        assert_eq!(ends("one two three", 6.9), [(4, 3.0), (8, 3.0), (13, 5.0)]);
        assert_eq!(ends("well-known", 6.0), [(5, 5.0), (10, 5.0)]);
    }

    #[test]
    fn a_word_longer_than_the_box_is_cut() {
        assert_eq!(ends("longest", 3.0), [(3, 3.0), (6, 3.0), (7, 1.0)]);
        assert_eq!(ends("abc", 0.5), [(1, 1.0), (2, 1.0), (3, 1.0)]);
    }

    #[test]
    fn a_line_is_split_where_its_look_changes() {
        let story = story("ab  cd ", vec![(3, look(10.0)), (7, look(20.0))]);
        let mut pieces = Vec::new();
        story.pieces(0..7, (5.0, 2.0), 0.5, &[1.0; 7], &mut pieces);
        let told: Vec<_> = pieces.iter().map(|piece| (piece.letters.clone(), piece.x, piece.y, piece.length)).collect();
        assert_eq!(told, [(0..2, 5.0, 2.0, 1.0), (4..6, 10.0, 2.0, 1.0)]);
    }

    #[test]
    fn returns_inside_texts_stay_returns() {
        let told = b"<<\r/Text (\xFE\xFF\0a\0\r\x01\r\0\\(\0\r)\r/Next (\0\\\\\0\r) >>";
        let whole = Parser::content(&with_returns(told)).object().unwrap();
        assert_eq!(text(get(&whole, &["Text"]).unwrap()).unwrap(), [0x61, 0x0D, 0x010D, 0x28, 0x0D]);
        assert_eq!(get(&whole, &["Next"]).unwrap().string().unwrap(), b"\0\\\0\r");
    }
}
