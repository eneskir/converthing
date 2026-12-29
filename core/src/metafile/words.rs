//! Letters, set where the drawing says that each one stands.

use std::collections::HashMap;
use std::fmt::Write;
use std::rc::Rc;

use super::bytes::Bytes;
use super::draw::{LETTERS_AS_AREA, Painter, closed, corners, short, told};
use super::state::{Brush, Font};
use crate::charset::Charset;
use crate::fonts::{Font as Face, Shelf};
use crate::matrix::{Bounds, Matrix};
use crate::vector::Point;
use crate::xml::{escaped, quoted};

const SYMBOLS: u8 = 2;
/// Where fonts of signs keep them.
const SIGNS: u32 = 0xF000;

type Key = (String, u16, bool);

/// The fonts that were asked for.
#[derive(Default)]
pub struct Letters {
    shelf: Option<Shelf>,
    known: HashMap<Key, Option<Rc<Face>>>,
    /// Which letter each number in a font stands for.
    names: HashMap<Key, Rc<HashMap<u32, char>>>,
}

impl Letters {
    fn find(&mut self, font: &Font) -> Option<Rc<Face>> {
        let key = (font.family.clone(), font.weight, font.is_italic);
        let shelf = self.shelf.get_or_insert_with(Shelf::new);
        self.known.entry(key).or_insert_with(|| shelf.find(&font.family, font.weight, 100.0, font.is_italic).map(Rc::new)).clone()
    }
}

/// How far a line reaches above and below its foot, in parts of the size, as Windows takes it.
fn reach(face: Option<&Face>) -> (f64, f64) {
    const USUAL: (f64, f64) = (0.905, 0.212);
    let Some(face) = face else { return USUAL };
    let number = |at: usize| {
        let two = face.face().table(b"OS/2")?.get(at..at + 2)?;
        Some(f64::from(u16::from_be_bytes([two[0], two[1]])) / face.face().units())
    };
    number(74).zip(number(76)).filter(|(up, down)| up + down > 0.1).unwrap_or(USUAL)
}

pub struct Line {
    pub at: Point,
    pub letters: Vec<char>,
    /// How far it is from each letter to the next one, in the numbers of the drawing; empty when nobody says.
    pub steps: Vec<f64>,
    /// How far all of it reaches, when that is all that is known.
    pub length: Option<f64>,
    /// What is filled behind it, and what it is cut to.
    pub ground: Option<[f64; 4]>,
    pub frame: Option<[f64; 4]>,
}

/// The letters of a text in the letters of a country, and the steps that belong to them.
pub fn read(text: &[u8], charset: u8, steps: Vec<f64>) -> (Vec<char>, Vec<f64>, Option<f64>) {
    if charset == SYMBOLS {
        return (text.iter().filter_map(|byte| char::from_u32(SIGNS + u32::from(*byte))).collect(), steps, None);
    }
    let name = match charset {
        77 => "macintosh",
        128 => "shift_jis",
        129 | 130 => "euc-kr",
        134 => "gbk",
        136 => "big5",
        161 => "windows-1253",
        162 => "windows-1254",
        163 => "windows-1258",
        177 => "windows-1255",
        178 => "windows-1256",
        186 => "windows-1257",
        204 => "windows-1251",
        222 => "windows-874",
        238 => "windows-1250",
        _ => "windows-1252",
    };
    let letters: Vec<char> = match Charset::named(name) {
        Some(charset) => charset.read(text).0.chars().collect(),
        None => text.iter().map(|byte| char::from(*byte)).collect(),
    };
    // Some letters are two bytes, and the steps are those of bytes.
    if letters.len() == text.len() || steps.is_empty() {
        return (letters, steps, None);
    }
    (letters, Vec::new(), Some(steps.iter().sum()))
}

/// The same of letters in pairs of bytes.
pub fn read_wide(text: Bytes, count: usize, charset: u8, steps: Vec<f64>) -> (Vec<char>, Vec<f64>) {
    let units: Vec<u16> = (0..count).map_while(|at| text.u16(at * 2)).collect();
    let mut at = 0;
    let (mut letters, mut own) = (Vec::new(), Vec::new());
    for letter in char::decode_utf16(units.iter().copied()) {
        let letter = letter.unwrap_or(char::REPLACEMENT_CHARACTER);
        let is_sign = charset == SYMBOLS && (0x20..0x100).contains(&u32::from(letter));
        letters.push(if is_sign { char::from_u32(SIGNS + u32::from(letter)).unwrap_or(letter) } else { letter });
        let next = at + letter.len_utf16();
        own.extend(steps.get(at..next).map(|parts| parts.iter().sum::<f64>()));
        at = next;
    }
    if own.len() < letters.len() {
        own.clear();
    }
    (letters, own)
}

impl Painter {
    /// The letters of which only the numbers in the font are told.
    pub fn letters_of(&mut self, glyphs: Vec<u16>) -> Option<Vec<char>> {
        let font = Rc::clone(&self.now.font);
        let face = self.letters.find(&font)?;
        let key = (font.family.clone(), font.weight, font.is_italic);
        let names = self.letters.names.entry(key).or_insert_with(|| {
            let mut names = HashMap::new();
            for letter in (0x20..0xFFFF).filter_map(char::from_u32) {
                if let Some(glyph) = face.glyph(letter).filter(|glyph| *glyph != 0) {
                    names.entry(glyph).or_insert(letter);
                }
            }
            Rc::new(names)
        });
        glyphs.into_iter().map(|glyph| names.get(&u32::from(glyph)).copied()).collect()
    }

    pub fn text(&mut self, line: Line) {
        const ON_FROM_HERE: u32 = 1;
        /// How far a letter may stand from where it belongs, in parts of the size.
        const OFF: f64 = 0.04;
        const USUAL_SIZE: f64 = 16.0;
        let Line { at, letters, steps, length, ground, frame } = line;
        self.unmask();
        let place = self.place();
        let on_page = |area: [f64; 4]| corners(area).map(|point| place.apply(point.x, point.y));
        if let Some(area) = ground {
            let before = std::mem::replace(&mut self.now.brush, Brush::Solid(self.now.ground));
            self.shape(closed(&corners(area)), true, false);
            self.now.brush = before;
        }
        if letters.is_empty() {
            return;
        }
        if self.is_telling_a_path() {
            return self.lose(LETTERS_AS_AREA);
        }
        let font = Rc::clone(&self.now.font);
        let face = self.letters.find(&font);
        let (up, down) = reach(face.as_deref());
        let mapped = self.now.mapped(self.dots);
        let size = match font.height {
            0.0 => USUAL_SIZE / mapped.scale().max(1e-9),
            height if height < 0.0 => -height,
            height => height / (up + down),
        };
        let own = |letter: char| {
            let width = face.as_ref().and_then(|face| Some(face.width(face.glyph(letter)?)));
            width.unwrap_or(0.5) * size
        };
        let widths: Vec<f64> = letters.iter().map(|letter| own(*letter) + self.now.letter_room).collect();
        let natural: f64 = widths.iter().sum();
        let steps = if steps.len() == letters.len() { steps } else { Vec::new() };
        let length = length.unwrap_or(if steps.is_empty() { natural } else { steps.iter().sum() });
        let start = match self.now.align & 6 {
            2 => -length,
            6 => -length / 2.0,
            _ => 0.0,
        };
        let foot = match self.now.align & 24 {
            0 => up * size,
            8 => -down * size,
            _ => 0.0,
        };
        // Letters stand upright, also where the numbers of a drawing grow upwards.
        let flip = Matrix([mapped.0[0].signum(), 0.0, 0.0, mapped.0[3].signum(), 0.0, 0.0]);
        let (sin, cos) = (-(font.turn / 10.0)).to_radians().sin_cos();
        let turn = Matrix([cos, sin, -sin, cos, 0.0, 0.0]).then(flip).then(Matrix([1.0, 0.0, 0.0, 1.0, at.x, at.y]));
        if self.now.align & ON_FROM_HERE != 0 {
            self.now.at = turn.apply(length, 0.0);
        }
        let whole = turn.then(place);
        let area = corners([start, foot - up * size, start + length, foot + down * size]);
        let area = area.map(|point| whole.apply(point.x, point.y));
        let bounds = Bounds::around(area);
        // Behind letters on a clear page nobody sees the white.
        let is_seen = |known: Bounds| bounds.is_some_and(|bounds| known.touches(bounds));
        if self.now.has_ground && ground.is_none() && (self.now.ground != [255; 3] || self.reached.is_some_and(is_seen)) {
            let words = format!("<path d=\"{}\" fill=\"{}\"/>", outline(&area), tone(self.now.ground));
            self.put_with(words, bounds, self.now.cuts.clone());
        }

        let mut look =
            format!("font-family=\"{}\" font-size=\"{}\" fill=\"{}\"", quoted(&font.family), exact(size), tone(self.now.ink));
        if font.weight != 400 {
            _ = write!(look, " font-weight=\"{}\"", font.weight);
        }
        if font.is_italic {
            look += " font-style=\"italic\"";
        }
        let lines: Vec<&str> = [(font.is_underlined, "underline"), (font.is_struck, "line-through")]
            .iter()
            .filter(|(is, _)| *is)
            .map(|(_, name)| *name)
            .collect();
        if !lines.is_empty() {
            _ = write!(look, " text-decoration=\"{}\"", lines.join(" "));
        }
        let stretch = if font.width == 0.0 { "" } else { " lengthAdjust=\"spacingAndGlyphs\"" };
        let is_even = steps.is_empty() || font.width != 0.0 || is_shared(&steps, &widths, OFF * size);
        let text: String = letters.iter().map(|letter| if letter.is_control() { ' ' } else { *letter }).collect();
        let inside = if is_even {
            if (length - natural).abs() > 0.002 * size * letters.len() as f64 && length > 0.0 {
                _ = write!(look, " textLength=\"{}\"{stretch}", exact(length));
            }
            escaped(&text).into_owned()
        } else {
            words_of(&text, &steps, &widths, start, OFF * size)
        };
        let words = format!(
            "<text xml:space=\"preserve\" style=\"white-space:pre;font-kerning:none\" transform=\"{}\" x=\"{}\" y=\"{}\" {look}>{inside}</text>",
            told(whole),
            exact(start),
            exact(foot)
        );
        let mut cuts = self.now.cuts.clone();
        if let Some(frame) = frame {
            let before = self.now.cuts.clone();
            self.cut_to(&[frame], place, false);
            // One that holds all of the letters cuts nothing.
            let holds = Bounds::around(on_page(frame)).zip(bounds).is_some_and(|(frame, own)| frame.contains(own));
            let with = std::mem::replace(&mut self.now.cuts, before);
            if !holds {
                cuts = with;
            }
        }
        self.put_with(words, bounds, cuts);
    }
}

/// Whether each letter stands where it would if the room that is over were shared among them.
fn is_shared(steps: &[f64], widths: &[f64], off: f64) -> bool {
    let share = (steps.iter().sum::<f64>() - widths.iter().sum::<f64>()) / (steps.len().max(2) - 1) as f64;
    let (mut told, mut own) = (0.0_f64, 0.0);
    steps.iter().zip(widths).all(|(step, width)| {
        let is_near = (told - own).abs() <= off;
        told += step;
        own += width + share;
        is_near
    })
}

/// Each word where it begins, and each letter of one that is set in no usual way.
fn words_of(text: &str, steps: &[f64], widths: &[f64], start: f64, off: f64) -> String {
    let mut out = String::new();
    let letters: Vec<char> = text.chars().collect();
    let mut x = start;
    let mut at = 0;
    while at < letters.len() {
        let has_blanks = letters[at..].iter().take_while(|letter| **letter != ' ').count();
        let middle = at + has_blanks;
        let end = middle + letters[middle..].iter().take_while(|letter| **letter == ' ').count();
        let [word, blanks] = [&letters[at..middle], &letters[middle..end]].map(|part| part.iter().collect::<String>());
        let (steps, widths) = (&steps[at..end], &widths[at..end]);
        let told: f64 = steps[..has_blanks].iter().sum();
        let mut places = exact(x);
        let mut length = String::new();
        if !is_shared(&steps[..has_blanks], &widths[..has_blanks], off) {
            let mut at = x;
            for step in &steps[..has_blanks.max(1) - 1] {
                at += step;
                places = places + " " + &exact(at);
            }
        } else if has_blanks > 1 && (told - widths[..has_blanks].iter().sum::<f64>()).abs() > off {
            length = format!(" textLength=\"{}\"", exact(told));
        }
        _ = write!(out, "<tspan x=\"{places}\"{length}>{}</tspan>{}", escaped(&word), escaped(&blanks));
        x += steps.iter().sum::<f64>();
        at = end;
    }
    out
}

fn tone([red, green, blue]: [u8; 3]) -> String {
    format!("#{red:02x}{green:02x}{blue:02x}")
}

fn outline(points: &[Point; 4]) -> String {
    let all: Vec<String> = points.iter().map(|point| format!("{} {}", short(point.x), short(point.y))).collect();
    format!("M{}Z", all.join("L"))
}

/// Numbers of a drawing may be tiny ones that are made large later.
fn exact(number: f64) -> String {
    if number.is_finite() { format!("{}", (number * 1e7).round() / 1e7) } else { "0".to_owned() }
}
