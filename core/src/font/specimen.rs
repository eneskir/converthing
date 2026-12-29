//! A sheet that shows a font: its alphabet, a sentence in several sizes, and every letter that it has.

use crate::error::Result;
use crate::matrix::Bounds;
use crate::sheet::{Ink, Letters, Mark, Page, Sheet};
use crate::vector::Point;

use super::Face;
use super::face::{FAMILY, WHOLE};

/// A sheet of A4, in points.
const WIDTH: f64 = 595.0;
const HEIGHT: f64 = 842.0;
const MARGIN: f64 = 42.0;
const ROOM: f64 = WIDTH - 2.0 * MARGIN;
const FAINT: f32 = 0.42;

const ALPHABET: [&str; 4] =
    ["ABCDEFGHIJKLMNOPQRSTUVWXYZ", "abcdefghijklmnopqrstuvwxyz", "0123456789 .,:;!?&@#%()[]{}*+-=/“”‘’€$£", "ÇĞİÖŞÜ çğıöşü"];
const SENTENCES: [(&str, &[f64]); 2] = [
    ("The quick brown fox jumps over the lazy dog", &[40.0, 28.0, 20.0, 14.0, 10.0]),
    ("Pijamalı hasta yağız şoföre çabucak güvendi", &[20.0, 14.0, 10.0]),
];

/// The sheet on one page that is as high as it takes or on pages of A4, and how many letters did not find room.
pub fn of(face: &Face, name: &str, is_one: bool) -> Result<(Sheet, usize)> {
    let most = if is_one { 500 } else { 5000 };
    let mut show = Show { face, letters: Letters::of_windows()?, pages: Vec::new(), marks: Vec::new(), at: MARGIN, is_one };
    let name = face.name(WHOLE).or_else(|| face.name(FAMILY)).unwrap_or_else(|| name.to_owned());
    let glyphs = face.letters();
    let drawn: Vec<_> = glyphs
        .into_iter()
        .filter_map(|(letter, glyph)| Some((letter, glyph, face.path(glyph).filter(|path| !path.is_empty())?)))
        .collect();
    show.title(&name);
    show.small(MARGIN, 8.0, &format!("{} letters", drawn.len()));
    show.at += 22.0;
    for line in ALPHABET {
        if show.has(line) {
            show.wrapped(line, 24.0);
        }
    }
    if ALPHABET.iter().any(|line| show.has(line)) {
        show.at += 14.0;
    }
    for (sentence, sizes) in SENTENCES {
        if show.has(sentence) {
            for &size in sizes {
                show.own(show.whole_words(sentence, size), size);
            }
            show.at += 10.0;
        }
    }
    show.at += 10.0;
    show.all(&drawn[..drawn.len().min(most)]);
    show.end_page();
    let left = drawn.len().saturating_sub(most);
    Ok((Sheet { letters: show.letters, pages: show.pages }, left))
}

type Drawn = (u32, u32, Vec<crate::vector::Segment>);

struct Show<'a> {
    face: &'a Face,
    letters: Letters,
    pages: Vec<Page>,
    marks: Vec<Mark>,
    at: f64,
    is_one: bool,
}

impl Show<'_> {
    fn end_page(&mut self) {
        let height = if self.is_one { (self.at + MARGIN).ceil() } else { HEIGHT };
        self.pages.push(Page { width: WIDTH, height, marks: std::mem::take(&mut self.marks) });
        self.at = MARGIN;
    }

    fn make_room(&mut self, height: f64) {
        if !self.is_one && self.at + height > HEIGHT - MARGIN {
            self.end_page();
        }
    }

    fn has(&self, text: &str) -> bool {
        text.chars().filter(|letter| *letter != ' ').all(|letter| self.face.glyph(letter).is_some())
    }

    fn width(&self, text: &str) -> f64 {
        text.chars().map(|letter| self.advance(letter)).sum()
    }

    /// As many words from the beginning as find room on a line.
    fn whole_words<'t>(&self, text: &'t str, size: f64) -> &'t str {
        let ends = text.match_indices(' ').map(|(at, _)| at).chain([text.len()]);
        ends.map(|end| &text[..end]).take_while(|words| self.width(words) * size <= ROOM).last().unwrap_or(text)
    }

    fn advance(&self, letter: char) -> f64 {
        const SPACE: f64 = 0.25;
        self.face.glyph(letter).map_or(SPACE, |glyph| self.face.width(glyph))
    }

    fn small(&mut self, left: f64, size: f64, text: &str) {
        self.at += size;
        self.marks.push(Mark::Text(Point { x: left, y: self.at }, size, self.letters.set(text), Ink::grey(FAINT)));
    }

    /// Letters of the font itself on one line; what does not fit goes.
    fn own(&mut self, text: &str, size: f64) {
        const LEADING: f64 = 1.25;
        self.make_room(size * LEADING);
        self.at += size;
        let mut x = MARGIN;
        for letter in text.chars() {
            let width = self.advance(letter) * size;
            if x + width > MARGIN + ROOM {
                break;
            }
            let path = self.face.glyph(letter).and_then(|glyph| self.face.path(glyph)).unwrap_or_default();
            if !path.is_empty() {
                self.marks.push(Mark::Path(Point { x, y: self.at }, size, path, Ink::BLACK));
            }
            x += width;
        }
        self.at += size * (LEADING - 1.0);
    }

    /// The same on as many lines as it takes.
    fn wrapped(&mut self, text: &str, size: f64) {
        let mut line = String::new();
        for letter in text.chars() {
            if (self.width(&line) + self.advance(letter)) * size > ROOM {
                self.own(&std::mem::take(&mut line), size);
            }
            line.push(letter);
        }
        self.own(&line, size);
    }

    fn title(&mut self, name: &str) {
        const LARGEST: f64 = 40.0;
        const PLAIN: f64 = 20.0;
        if self.has(name) {
            let size = LARGEST.min(ROOM / self.width(name).max(0.1));
            self.own(name, size);
        } else {
            for line in self.letters.lines(name, PLAIN, ROOM, 1) {
                self.at += PLAIN;
                self.marks.push(Mark::Text(Point { x: MARGIN, y: self.at }, PLAIN, self.letters.set(&line), Ink::BLACK));
            }
            self.at += 6.0;
        }
    }

    /// Every letter in a field with its number in Unicode.
    fn all(&mut self, drawn: &[Drawn]) {
        const COLUMNS: usize = 10;
        const CELL: f64 = ROOM / COLUMNS as f64;
        const SIZE: f64 = 26.0;
        const NUMBER: f64 = 5.5;
        for row in drawn.chunks(COLUMNS) {
            self.make_room(CELL);
            let top = self.at;
            for (column, (letter, glyph, path)) in row.iter().enumerate() {
                let left = MARGIN + column as f64 * CELL;
                // What stands on other letters has no width of its own.
                let own = self.face.width(*glyph);
                let middle = match Bounds::of_path(path) {
                    Some(around) if own < 0.05 || around.left < -0.5 => f64::midpoint(around.left, around.right),
                    _ => own / 2.0,
                };
                let high =
                    Bounds::of_path(path).map_or(1.0, |around| (around.right - around.left).max(around.top - around.bottom));
                let size = SIZE.min(CELL * 0.72 / high.max(0.1));
                let corner = Point { x: left + CELL / 2.0 - middle * size, y: top + 31.0 };
                self.marks.push(Mark::Path(corner, size, path.clone(), Ink::BLACK));
                let number = self.letters.set(&format!("{letter:04X}"));
                let wide: f64 = number.iter().map(|run| run.width).sum::<f64>() * NUMBER;
                let corner = Point { x: left + (CELL - wide) / 2.0, y: top + 44.0 };
                self.marks.push(Mark::Text(corner, NUMBER, number, Ink::grey(FAINT)));
            }
            self.at = top + CELL;
        }
    }
}
