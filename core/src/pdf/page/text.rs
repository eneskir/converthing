//! The text of a page: pieces that stand on one line become one text again.

use std::ops::Range;
use std::rc::Rc;

use super::{Letters, MAX_FORMS, Paint, Painter, Word, cutting};
use crate::matrix::{Bounds, Matrix};
use crate::pdf::font::{Drawn, Font, Glyph};
use crate::pdf::object::Object;
use crate::pdf::order::{self, Way};
use crate::pdf::outline::moved;
use crate::vector::{self, Blend, Fill, FillRule, Item, Point, Segment, Shape, Spacing, TextLine};

const INVISIBLE: i32 = 3;

/// Letters on one line as they are seen from left to right.
pub(super) struct Line {
    text: TextLine,
    /// Where the next letter would stand, on the page.
    end: Point,
    /// Without the place, so letters of one line compare equal.
    direction: [f64; 4],
    /// Which way its letters are read; signs and digits alone do not say.
    way: Option<Way>,
    room: Room,
}

/// Extra room in a line of text, in parts of the text size.
#[derive(Default)]
struct Room {
    /// The width of the font's space.
    space: Option<f64>,
    after_letters: Vec<f64>,
    /// All that the page adds from the letter before a space to the letter after it.
    at_spaces: Vec<f64>,
    /// What the page adds after the last letter, apart from moves.
    at_end: f64,
}

/// About the space of the common sans faces, in parts of the text size.
const USUAL_SPACE: f64 = 0.278;

fn mean(parts: &[f64]) -> f64 {
    parts.iter().sum::<f64>() / parts.len().max(1) as f64
}

impl Room {
    /// CorelDRAW holds one value for all letters of a line and one for all spaces. It adds no room beside a space, so all
    /// of that goes into the space.
    fn spacing(&self, text: &str, space: f64) -> Spacing {
        let letters = mean(&self.after_letters);
        let text = text.trim_end_matches(' ');
        let spaces = text.matches(' ').count();
        let rows = text.split(|letter| letter != ' ').filter(|row| !row.is_empty()).count();
        let beside = self.at_spaces.iter().take(spaces).sum::<f64>();
        Spacing { letters: letters / space, words: 1.0 + beside / rows.max(1) as f64 / space }
    }

    /// Takes the first `count` letters away, all of them spaces. Gives their length.
    fn without_front(&mut self, count: usize, space: f64) -> f64 {
        self.after_letters.drain(..count);
        space * count as f64 + self.at_spaces.drain(..count).sum::<f64>()
    }

    fn varies(&self) -> bool {
        const VISIBLE: f64 = 0.01;
        let varies = |parts: &[f64]| {
            let ends = parts.iter().fold((f64::MAX, f64::MIN), |(least, most), part| (least.min(*part), most.max(*part)));
            ends.1 - ends.0 > VISIBLE
        };
        varies(&self.after_letters)
    }
}

impl Line {
    fn new(text: TextLine, room: Room) -> Self {
        let [a, b, c, d, ..] = text.matrix;
        let end = Matrix(text.matrix).apply(text.width, 0.0);
        let way = text.text.chars().find_map(order::way_of);
        Self { text, end, direction: [a, b, c, d], way, room }
    }

    /// Whether both can be one text, wherever they stand.
    fn is_like(&self, other: &Self) -> bool {
        const SAME: f64 = 1e-3;
        let (one, two) = (&self.text, &other.text);
        one.face == two.face
            && one.color == two.color
            && one.overprint == two.overprint
            && one.mix == two.mix
            && (one.size - two.size).abs() < SAME * two.size
            && self.direction.iter().zip(other.direction).all(|(a, b)| (a - b).abs() < SAME * a.abs().max(1.0))
    }

    fn needs_space(&self, next: &Self, ahead: f64) -> bool {
        const LEAST_SPACE: f64 = 0.15;
        ahead > LEAST_SPACE && !self.text.text.ends_with(' ') && !next.text.text.starts_with(' ')
    }

    /// How far after the end of this line the next one begins, in parts of the text size. `None` when it stands elsewhere.
    fn ahead(&self, next: &Self) -> Option<f64> {
        // Letters further apart than this are not one line, but columns or a table.
        const WIDEST_GAP: f64 = 1.5;
        // A gap this much wider than the line's other spaces is a tab, which one text cannot hold.
        const TAB: f64 = 0.35;
        let gap = Matrix(next.text.matrix).inverse()?.apply(self.end.x, self.end.y);
        let (ahead, up) = (-gap.x / next.text.size, -gap.y / next.text.size);
        let space = self.room.space.or(next.room.space).unwrap_or(USUAL_SPACE);
        let is_tab = self.needs_space(next, ahead) && ahead - space - mean(&self.room.at_spaces) > TAB;
        (up.abs() < 0.02 && (-0.5..WIDEST_GAP).contains(&ahead) && !is_tab).then_some(ahead)
    }

    fn joined(mut self, mut next: Self, ahead: f64) -> Self {
        let space = self.room.space.or(next.room.space);
        if self.needs_space(&next, ahead) {
            self.text.text.push(' ');
            let letters = self.room.after_letters.last().copied().unwrap_or(0.0);
            self.room.after_letters.push(letters);
            self.room.at_spaces.push(self.room.at_end + ahead - space.unwrap_or(USUAL_SPACE));
        } else if self.text.text.ends_with(' ')
            && let Some(last) = self.room.at_spaces.last_mut()
        {
            // Justified lines are often set by moves beside the spaces.
            *last += ahead;
        } else if next.text.text.starts_with(' ')
            && let Some(first) = next.room.at_spaces.first_mut()
        {
            *first += self.room.at_end + ahead;
        }
        self.room.space = space;
        self.room.at_end = next.room.at_end;
        self.room.after_letters.append(&mut next.room.after_letters);
        self.room.at_spaces.append(&mut next.room.at_spaces);
        self.text.text.push_str(&next.text.text);
        self.text.outline = self.text.outline.take().zip(next.text.outline).map(|(line, next)| [line, next].concat());
        self.text.width += ahead * next.text.size + next.text.width;
        self.way = self.way.or(next.way);
        self.end = next.end;
        self
    }
}

/// Runs of letters that are read the same way. What stands between two of them goes with the first, up to the last space.
fn runs(glyphs: &[Glyph]) -> Vec<Range<usize>> {
    let (mut runs, mut start, mut way, mut after_space) = (Vec::new(), 0, None, None);
    for (at, glyph) in glyphs.iter().enumerate() {
        let Some(own) = glyph.letters.chars().find_map(order::way_of) else {
            if glyph.letters == " " {
                after_space = Some(at + 1);
            }
            continue;
        };
        if way.is_some_and(|way| way != own) {
            let end = after_space.unwrap_or(at);
            runs.push(start..end);
            start = end;
        }
        (way, after_space) = (Some(own), None);
    }
    runs.push(start..glyphs.len());
    runs
}

/// Whether a font has another form of this letter for lines that run down: signs that turn or move to another corner.
fn stands_otherwise(letter: char) -> bool {
    const SMALL_KANA: &str = "ぁぃぅぇぉっゃゅょゎゕゖァィゥェォッャュョヮヵヶ";
    const SIGNS: &str = "、。，．：；ー〜～…‥—―－–（）()[]{}〔〕［］｛｝〈〉《》「」『』【】〖〗＜＞<>＝=";
    matches!(letter, '\u{fe10}'..='\u{fe19}' | '\u{fe30}'..='\u{fe48}') || SIGNS.contains(letter) || SMALL_KANA.contains(letter)
}

fn blend_of(item: &Item) -> Blend {
    match item {
        Item::Group(group) => group.first().map_or(Blend::Normal, blend_of),
        Item::Text(text) => text.mix.blend,
        Item::Shape(shape) => shape.mix.blend,
        Item::Clip(_) | Item::Picture(_) => Blend::Normal,
    }
}

fn set_blend(item: &mut Item, blend: Blend) {
    match item {
        Item::Group(group) => group.items.iter_mut().for_each(|item| set_blend(item, blend)),
        Item::Text(text) => text.mix.blend = blend,
        Item::Shape(shape) => shape.mix.blend = blend,
        Item::Clip(_) | Item::Picture(_) => {}
    }
}

impl Painter<'_> {
    pub(super) fn font(&mut self, object: &Object) -> Rc<Font> {
        let read = |object: &Object| Rc::new(Font::read(self.file, &self.file.dict(Some(object))));
        match object {
            Object::Reference(number) => self.fonts.entry(*number).or_insert_with(|| read(object)).clone(),
            _ => read(object),
        }
    }

    pub(super) fn next_line(&mut self, x: f64, y: f64) {
        self.line_matrix = Matrix([1.0, 0.0, 0.0, 1.0, x, y]).then(self.line_matrix);
        self.text_matrix = self.line_matrix;
    }

    fn go_on(&mut self, x: f64, y: f64) {
        self.text_matrix = Matrix([1.0, 0.0, 0.0, 1.0, x, y]).then(self.text_matrix);
    }

    /// The room between the letters of an array that most of them share, in parts of the text size. What differs from it
    /// is kerning, which CorelDRAW takes from the font.
    pub(super) fn tracking(&self, parts: &[Object]) -> f64 {
        const FEWEST_GAPS: usize = 3;
        let Some(font) = &self.state.text.font else { return 0.0 };
        let (mut gaps, mut open) = (Vec::new(), None);
        for part in parts {
            if let Some(bytes) = part.string() {
                let count = font.glyphs(bytes).len();
                if count > 0 {
                    gaps.extend(open);
                    gaps.extend(std::iter::repeat_n(0.0, count - 1));
                    open = Some(0.0);
                }
            } else if let Some(gap) = &mut open {
                *gap -= part.number().unwrap_or(0.0) / 1000.0;
            }
        }
        gaps.sort_by(f64::total_cmp);
        if gaps.len() < FEWEST_GAPS { 0.0 } else { gaps[gaps.len() / 2] }
    }

    /// Paints a piece of text, or moves by a number between two pieces.
    pub(super) fn show(&mut self, part: &Object, tracking: f64) {
        let (font, size) = (self.state.text.font.clone(), self.state.text.size);
        let Some(bytes) = part.string() else {
            let back = part.number().unwrap_or(0.0) / 1000.0 * size;
            let runs_down = font.is_some_and(|font| font.is_vertical);
            return if runs_down { self.go_on(0.0, -back) } else { self.go_on(-back * self.state.text.stretch, 0.0) };
        };
        let Some(font) = font else { return self.lose("text without a font left out") };
        let glyphs = font.glyphs(bytes);
        if glyphs.is_empty() || size == 0.0 {
            return;
        }
        if let Some(drawn) = font.drawn.as_ref().filter(|_| self.reading.is_none()) {
            return self.show_drawn(drawn, &glyphs);
        }
        if font.is_vertical {
            return self.show_down(&font, &glyphs);
        }
        let glyphs: Vec<_> = glyphs.into_iter().map(|glyph| Glyph { letters: order::seen(&glyph.letters), ..glyph }).collect();
        if self.reading.is_some() {
            return self.show_across(&font, &glyphs, tracking);
        }
        for run in runs(&glyphs) {
            self.show_across(&font, &glyphs[run], tracking);
        }
    }

    /// From the units of the text to the page.
    fn letter_matrix(&self) -> Matrix {
        let text = &self.state.text;
        Matrix([text.stretch, 0.0, 0.0, 1.0, 0.0, text.rise]).then(self.text_matrix).then(self.state.matrix)
    }

    fn show_across(&mut self, font: &Font, glyphs: &[Glyph], tracking: f64) {
        let text = self.state.text.clone();
        let mut letters = String::new();
        let mut unknown = 0;
        let mut advance = 0.0;
        let after = text.letter_space / text.size;
        let mut room = Room { space: font.space, at_end: after, ..Room::default() };
        let mut places = Vec::with_capacity(glyphs.len());
        let mut ends = Vec::new();
        let has_ends = self.reading.as_ref().is_some_and(|reading| reading.look.is_some());
        for glyph in glyphs {
            unknown += usize::from(glyph.letters.is_empty());
            let before = if letters.is_empty() || letters.ends_with(' ') { 0.0 } else { after };
            letters.push_str(if glyph.letters.is_empty() { "\u{fffd}" } else { &glyph.letters });
            let word_space = if glyph.is_space { text.word_space } else { 0.0 };
            places.push((advance, 0.0));
            advance += glyph.width * text.size + text.letter_space + word_space;
            if has_ends {
                ends.resize(letters.chars().count(), advance - text.letter_space);
            }
            room.after_letters.push(after + tracking);
            if glyph.letters == " " {
                room.at_spaces.push(before + word_space / text.size + after);
            }
        }
        let start = self.letter_matrix();
        self.go_on(advance * text.stretch, 0.0);
        if self.reading.is_some() {
            let read = order::turned(&letters);
            if read != letters {
                ends.clear();
            }
            return self.note(read, start, (advance, ends), unknown);
        }
        let outline = self.outlines(font, glyphs, &places, start).map(|paths| paths.concat());
        if self.is_finished(outline.as_ref(), unknown) {
            return;
        }
        let is_outlined = text.mode & 3 == 1;
        let Some(color) = self.color(is_outlined) else { return };
        // A size below zero turns the letters over; the matrix can say that and a text size cannot.
        let turn = text.size.signum();
        let start = Matrix([turn, 0.0, 0.0, turn, 0.0, 0.0]).then(start);
        let size = text.size.abs();
        let piece = TextLine {
            text: letters,
            face: font.face.clone(),
            size,
            color,
            overprint: self.overprints(is_outlined),
            mix: self.mix(is_outlined),
            matrix: start.0,
            width: advance * turn,
            ascent: font.ascent * size,
            descent: font.descent * size,
            spacing: Spacing::USUAL,
            outline,
        };
        self.add_text(piece, room);
    }

    /// Letters below each other. A line of CorelDRAW runs across, so each letter becomes a text of its own.
    fn show_down(&mut self, font: &Font, glyphs: &[Glyph]) {
        self.end_line();
        let text = self.state.text.clone();
        let (mut letters, mut places, mut unknown, mut down) = (String::new(), Vec::new(), 0, 0.0);
        for glyph in glyphs {
            unknown += usize::from(glyph.letters.is_empty());
            letters.push_str(if glyph.letters.is_empty() { "\u{fffd}" } else { &glyph.letters });
            let fall = font.fall(glyph);
            places.push((-fall.x * text.size, down - fall.y * text.size));
            down += fall.step * text.size + text.letter_space + if glyph.is_space { text.word_space } else { 0.0 };
        }
        let start = self.letter_matrix();
        self.go_on(0.0, down);
        if self.reading.is_some() {
            // The baseline of such a line, seen with the head on the side, lies left of its middle.
            const BASELINE: f64 = -0.28;
            let turned = Matrix([0.0, -1.0, 1.0, 0.0, BASELINE * text.size, 0.0]).then(start);
            return self.note(letters, turned, (-down, Vec::new()), unknown);
        }
        let paths = self.outlines(font, glyphs, &places, start);
        let outline = paths.as_ref().map(|paths| paths.concat());
        if self.is_finished(outline.as_ref(), unknown) {
            return;
        }
        let is_outlined = text.mode & 3 == 1;
        let Some(color) = self.color(is_outlined) else { return };
        self.lose("text that runs down the page written as single letters");
        let (overprint, mix) = (self.overprints(is_outlined), self.mix(is_outlined));
        let (turn, size) = (text.size.signum(), text.size.abs());
        let mut paths = paths.unwrap_or_default().into_iter();
        let mut items = Vec::new();
        for (glyph, (x, y)) in glyphs.iter().zip(places) {
            let outline = paths.next();
            if glyph.letters.trim().is_empty() {
                continue;
            }
            if let Some(path) = outline.clone().filter(|_| glyph.letters.chars().all(stands_otherwise)) {
                self.lose("signs in text that runs down the page written as curves");
                let fill = Some(Fill { paint: vector::Paint::Color(color), rule: FillRule::NonZero, overprint });
                items.push(Item::Shape(Shape { path, fill, stroke: None, mix, name: None }));
                continue;
            }
            items.push(Item::Text(TextLine {
                text: glyph.letters.clone(),
                face: font.face.clone(),
                size,
                color,
                overprint,
                mix,
                matrix: Matrix([turn, 0.0, 0.0, turn, x, y]).then(start).0,
                width: glyph.width * size,
                ascent: font.ascent * size,
                descent: font.descent * size,
                spacing: Spacing::USUAL,
                outline,
            }));
        }
        let item = match items.len() {
            0 | 1 => items.pop(),
            _ => Some(Item::Group(vector::Group { name: Some(letters.trim().into()), items, ..vector::Group::default() })),
        };
        if let Some(item) = item {
            self.put_text(item);
        }
    }

    /// Keeps a piece of text for whoever reads the page.
    fn note(&mut self, text: String, matrix: Matrix, (width, ends): (f64, Vec<f64>), unknown: usize) {
        let is_out = self.layer.as_ref().is_some_and(|(number, _)| self.hidden.contains(number));
        let (size, is_seen) = (self.state.text.size, self.state.text.mode != INVISIBLE);
        let (font, is_outlined) = (self.state.text.font.clone(), self.state.text.mode & 3 == 2);
        let colour = self.color(self.state.text.mode & 3 == 1);
        if let Some(reading) = self.reading.as_mut().filter(|reading| reading.hidden == 0 && !is_out) {
            let (tag, is_outside) = reading.look.as_ref().map(super::Look::tag).unwrap_or_default();
            let word = Word { text, matrix, width, size, is_seen, unknown, font, is_outlined, colour, ends, tag, is_outside };
            reading.words.push(word);
        }
    }

    /// Curves for the whole piece, or none when the font lacks one of its glyphs.
    fn outlines(&self, font: &Font, glyphs: &[Glyph], places: &[(f64, f64)], start: Matrix) -> Option<Vec<Vec<Segment>>> {
        let size = self.state.text.size;
        let curves = glyphs.iter().zip(places).map(|(glyph, (x, y))| {
            let path = font.outline(glyph.code).or_else(|| (glyph.letters == " ").then(Vec::new))?;
            Some(moved(&path, Matrix([size, 0.0, 0.0, size, *x, *y]).then(start)))
        });
        curves.collect()
    }

    /// Lets letters clip, leaves out what cannot be seen and writes as curves what no text can hold. Says whether that was
    /// all there is to do.
    fn is_finished(&mut self, outline: Option<&Vec<Segment>>, unknown: usize) -> bool {
        const CLIPS: i32 = 4;
        let whole_mode = self.state.text.mode;
        let mode = whole_mode & 3;
        if whole_mode & CLIPS != 0 {
            match outline {
                Some(path) => self.text_clip.extend(path),
                None => self.lose("clipping by text left out: the file does not bring its font along"),
            }
        }
        if mode == INVISIBLE {
            if whole_mode == INVISIBLE {
                self.lose("invisible text left out");
            }
            return true;
        }
        if let Some(path) = outline {
            let why = match self.state.fill.paint {
                // Whoever asks for curves loses nothing by getting them.
                _ if self.text_as_curves || mode == 1 => None,
                Paint::Shading(_) => Some("text with a gradient written as curves"),
                Paint::Tiles(_) => Some("text with a pattern written as curves"),
                _ => (unknown > 0).then_some("letters the file does not name written as curves"),
            };
            if self.text_as_curves || why.is_some() {
                self.end_line();
                let letters = Letters { path: Vec::new(), is_filled: mode != 1, is_outlined: mode != 0, why };
                self.curves.get_or_insert(letters).path.extend(path);
                return true;
            }
        } else if self.text_as_curves {
            self.lose("text left as text: the file does not bring its font along");
        }
        if mode != 0 {
            self.lose("text outline written as a plain fill");
        }
        if unknown > 0 {
            self.lose("letters the file does not name written as \u{fffd}");
        }
        false
    }

    /// Letters that are pieces of content are painted like any other content.
    fn show_drawn(&mut self, drawn: &Drawn, glyphs: &[Glyph]) {
        self.end_line();
        let text = self.state.text.clone();
        let is_seen = text.mode != INVISIBLE && self.forms < MAX_FORMS;
        self.lose(if is_seen { "letters that the file draws itself written as objects" } else { "invisible text left out" });
        let around = std::mem::take(&mut self.items);
        for glyph in glyphs {
            let place = Matrix([text.size * text.stretch, 0.0, 0.0, text.size, 0.0, text.rise]);
            if let Some(letter) = drawn.letters.get(&glyph.code).filter(|_| is_seen)
                && let Ok(content) = self.file.unpack_stream(letter)
            {
                let outside = self.state.clone();
                self.state.matrix = drawn.matrix.then(place).then(self.text_matrix).then(outside.matrix);
                self.form(letter, &content, &drawn.resources);
                self.state = outside;
            }
            let word_space = if glyph.is_space { text.word_space } else { 0.0 };
            self.go_on((glyph.width * text.size + text.letter_space + word_space) * text.stretch, 0.0);
        }
        let inside = std::mem::replace(&mut self.items, around);
        self.put_back(inside, true);
    }

    fn add_text(&mut self, piece: TextLine, room: Room) {
        let piece = Line::new(piece, room);
        let Some(line) = self.line.take() else {
            self.line = Some(piece);
            return;
        };
        let ways = [line.way, piece.way];
        let is_like = line.is_like(&piece);
        let after = if is_like { line.ahead(&piece) } else { None };
        // Text that is read from right to left often comes that way too.
        let before = if is_like && ways.contains(&Some(Way::ToLeft)) { piece.ahead(&line) } else { None };
        let comes_before = before.is_some_and(|before| after.is_none_or(|after| before.abs() < after.abs()));
        let ahead = if comes_before { before } else { after };
        let is_mixed = matches!(ways, [Some(one), Some(two)] if one != two);
        match ahead {
            Some(ahead) if !is_mixed => {
                self.line = Some(if comes_before { piece.joined(line, ahead) } else { line.joined(piece, ahead) });
            }
            _ => {
                if ahead.is_some() {
                    self.lose("line with writing in both directions written as a text for each");
                }
                self.line = Some(line);
                self.end_line();
                self.line = Some(piece);
            }
        }
    }

    pub(super) fn end_line(&mut self) {
        const VISIBLE: f64 = 0.05;
        let Some(Line { mut text, mut room, way, .. }) = self.line.take() else { return };
        if text.text.trim().is_empty() {
            return;
        }
        let space = room.space.unwrap_or(USUAL_SPACE);
        // A space in front has a letter on one side only, so its width would not fit the line's one value.
        let front = text.text.len() - text.text.trim_start_matches(' ').len();
        let start = room.without_front(front, space) * text.size;
        text.text.drain(..front);
        text.matrix = Matrix([1.0, 0.0, 0.0, 1.0, start, 0.0]).then(Matrix(text.matrix)).0;
        text.width -= start;
        text.spacing = room.spacing(&text.text, space);
        if way == Some(Way::ToLeft) {
            text.text = order::turned(text.text.trim_end());
        }
        let is_unusual = text.spacing.letters.abs() > VISIBLE || (text.spacing.words - 1.0).abs() > VISIBLE;
        if is_unusual && room.space.is_none() {
            self.lose("letter spacing may be off: the file does not tell the width of the font's space");
        }
        if room.varies() {
            self.lose("letter spacing that changes inside a line written as one value");
        }
        self.put_text(Item::Text(text));
    }

    /// Adds finished text, as the clipping paths and the mask show it.
    fn put_text(&mut self, mut item: Item) {
        let Some(bounds) = Bounds::of_item(&item) else { return };
        let Some(clips) = cutting(self.state.clip.clone(), bounds) else { return };
        let area = clips.iter().fold(bounds, |area, clip| area.common(clip.bounds));
        let blend = blend_of(&item);
        if self.state.mask.is_some() {
            set_blend(&mut item, Blend::Normal);
        }
        if let Some(mut items) = self.masked(vec![item], blend, area) {
            // One that a mask covers has it already.
            let is_veiled = |item: &Item| matches!(item, Item::Group(group) if group.is_one());
            items.iter_mut().filter(|item| !is_veiled(item)).for_each(|item| set_blend(item, blend));
            self.slot(&clips).append(&mut items);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_part_where_reading_turns() {
        let parted = |line: &str| {
            let glyph = |letter: char| Glyph { code: 0, letters: letter.into(), width: 0.5, is_space: false };
            let glyphs: Vec<_> = line.chars().map(glyph).collect();
            let of = |run: Range<usize>| glyphs[run].iter().map(|glyph| &glyph.letters[..]).collect::<String>();
            runs(&glyphs).into_iter().map(of).collect::<Vec<_>>()
        };
        assert_eq!(parted("plain (text), 12"), ["plain (text), 12"]);
        assert_eq!(parted("by םולש, 12 (abc)"), ["by ", "םולש, 12 ", "(abc)"]);
        assert_eq!(parted("12 םולש"), ["12 םולש"]);
        assert_eq!(parted("aםb"), ["a", "ם", "b"]);
    }
}
