//! Outlines of a PostScript Type 1 font.

use std::collections::HashMap;

use crate::matrix::Matrix;
use crate::pdf::file::find;
use crate::pdf::outline::pen::Pen;
use crate::pdf::outline::{STANDARD_NAMES, standard_glyph};
use crate::vector::{Point, Segment};

pub struct Type1 {
    /// Glyphs by name, as decoded charstrings.
    pub glyphs: Vec<(String, Vec<u8>)>,
    routines: HashMap<usize, Vec<u8>>,
    matrix: Matrix,
    /// The font's own names for its codes.
    pub codes: HashMap<u8, String>,
}

impl Type1 {
    pub fn read(data: &[u8]) -> Option<Self> {
        let start = find(data, b"eexec")?;
        let (open, locked) = (&data[..start], data[start + 5..].trim_ascii_start());
        let locked = if locked.iter().take(4).all(u8::is_ascii_hexdigit) { from_hex(locked) } else { locked.to_vec() };
        const FONT_KEY: u16 = 55665;
        let inner = unlock(&locked, FONT_KEY, 4);

        let (mut glyphs, mut routines, mut spare) = (Vec::new(), HashMap::new(), 4);
        let mut words: [&[u8]; 3] = [b""; 3];
        let mut at = 0;
        while let Some((word, after)) = next_word(&inner, at) {
            at = after;
            let count = |word: &[u8]| std::str::from_utf8(word).ok().and_then(|text| text.parse::<i64>().ok());
            if words[2] == b"/lenIV" {
                spare = count(word).unwrap_or(spare);
            }
            // `dup 5 20 RD ...` is a routine, `/A 20 RD ...` a glyph; one space parts the word from the bytes.
            if (word == b"RD" || word == b"-|")
                && let Some(length) = count(words[2]).and_then(|length| usize::try_from(length).ok())
            {
                let bytes = inner.get(at + 1..(at + 1).checked_add(length)?)?;
                at += 1 + length;
                const GLYPH_KEY: u16 = 4330;
                let code = usize::try_from(spare).map_or_else(|_| bytes.to_vec(), |spare| unlock(bytes, GLYPH_KEY, spare));
                if let [b'/', name @ ..] = words[1] {
                    glyphs.push((String::from_utf8_lossy(name).into_owned(), code));
                } else if let Some(index) = count(words[1]) {
                    routines.insert(usize::try_from(index).ok()?, code);
                }
            }
            words = [words[1], words[2], word];
        }
        (!glyphs.is_empty()).then(|| Self { glyphs, routines, matrix: matrix(open), codes: codes(open) })
    }

    /// In parts of the text size.
    pub fn path(&self, glyph: u32) -> Option<Vec<Segment>> {
        let mut run = Run { font: self, pen: Pen::default(), stack: Vec::new(), passed: Vec::new(), flex: None, steps: 0 };
        run.code(&self.glyphs.get(glyph as usize)?.1, 0)?;
        run.pen.close();
        Some(super::moved(&run.pen.path, self.matrix))
    }
}

struct Run<'a> {
    font: &'a Type1,
    pen: Pen,
    stack: Vec<f64>,
    /// What routines outside the font gave back.
    passed: Vec<f64>,
    /// The points of a flat curve while they are being named by moves.
    flex: Option<Vec<Point>>,
    steps: usize,
}

impl Run<'_> {
    fn start(&mut self, x: f64, y: f64) {
        if self.flex.is_some() {
            self.pen.x += x;
            self.pen.y += y;
        } else {
            self.pen.start(x, y);
        }
    }

    /// Runs a charstring or a routine; says whether the glyph ended in it.
    fn code(&mut self, code: &[u8], depth: usize) -> Option<bool> {
        const DEEPEST: usize = 10;
        const MOST_STEPS: usize = 200_000;
        if depth > DEEPEST {
            return None;
        }
        let mut at = 0;
        while let Some(&byte) = code.get(at) {
            at += 1;
            self.steps += 1;
            if self.steps > MOST_STEPS || self.stack.len() > MOST_STEPS {
                return None;
            }
            match byte {
                32..=246 => self.stack.push(f64::from(byte) - 139.0),
                247..=250 => {
                    self.stack.push((f64::from(byte) - 247.0) * 256.0 + f64::from(*code.get(at)?) + 108.0);
                    at += 1;
                }
                251..=254 => {
                    self.stack.push(-(f64::from(byte) - 251.0) * 256.0 - f64::from(*code.get(at)?) - 108.0);
                    at += 1;
                }
                255 => {
                    self.stack.push(f64::from(i32::from_be_bytes(code.get(at..at + 4)?.try_into().ok()?)));
                    at += 4;
                }
                10 => {
                    let routine = self.font.routines.get(&(self.stack.pop()? as usize))?;
                    if self.code(routine, depth + 1)? {
                        return Some(true);
                    }
                }
                11 => return Some(false),
                14 => return Some(true),
                12 => {
                    let second = *code.get(at)?;
                    at += 1;
                    if self.special(second, depth)? {
                        return Some(true);
                    }
                }
                _ => {
                    self.draw(byte)?;
                    self.stack.clear();
                }
            }
        }
        Some(false)
    }

    fn draw(&mut self, byte: u8) -> Option<()> {
        let held = std::mem::take(&mut self.stack);
        match (byte, &held[..]) {
            // Hints.
            (1 | 3, _) => {}
            (13, [side, _]) => (self.pen.x, self.pen.y) = (*side, 0.0),
            (21, [x, y]) => self.start(*x, *y),
            (22, [x]) => self.start(*x, 0.0),
            (4, [y]) => self.start(0.0, *y),
            (5, [x, y]) => self.pen.line(*x, *y),
            (6, [x]) => self.pen.line(*x, 0.0),
            (7, [y]) => self.pen.line(0.0, *y),
            (8, steps) => self.pen.curve(steps.try_into().ok()?),
            (30, [y, x2, y2, x]) => self.pen.curve([0.0, *y, *x2, *y2, *x, 0.0]),
            (31, [x, x2, y2, y]) => self.pen.curve([*x, 0.0, *x2, *y2, 0.0, *y]),
            (9, _) => self.pen.close(),
            _ => return None,
        }
        Some(())
    }

    fn special(&mut self, second: u8, depth: usize) -> Option<bool> {
        match second {
            12 => {
                let (below, above) = (self.stack.pop()?, self.stack.pop()?);
                self.stack.push(above / below);
                return Some(false);
            }
            16 => {
                let (routine, count) = (self.stack.pop()?, self.stack.pop()? as usize);
                self.passed = self.stack.split_off(self.stack.len().checked_sub(count)?);
                // The first one comes back first.
                self.passed.reverse();
                match routine as i64 {
                    1 => self.flex = Some(Vec::new()),
                    2 => {
                        let (x, y) = (self.pen.x, self.pen.y);
                        self.flex.as_mut()?.push(Point { x, y });
                    }
                    0 => {
                        // The first point only names the middle.
                        if let [_, a, b, c, d, e, f] = self.flex.take()?[..] {
                            self.pen.path.extend([Segment::Curve(a, b, c), Segment::Curve(d, e, f)]);
                        }
                        // Its flatness is not given back.
                        self.passed.pop();
                    }
                    _ => {}
                }
                return Some(false);
            }
            17 => {
                self.stack.push(self.passed.pop()?);
                return Some(false);
            }
            6 => {
                let &[side, x, y, base, accent] = &self.stack[..] else { return None };
                let origin = self.pen.x;
                self.stack.clear();
                for (code, x, y) in [(base, 0.0, 0.0), (accent, origin - side + x, y)] {
                    let name = STANDARD_NAMES.split(' ').nth(usize::from(standard_glyph(code as u8)?))?;
                    let (_, code) = self.font.glyphs.iter().find(|(other, _)| other == name)?;
                    let mut part =
                        Run { font: self.font, pen: Pen::default(), stack: Vec::new(), passed: Vec::new(), flex: None, steps: 0 };
                    part.code(code, depth + 5)?;
                    part.pen.close();
                    self.pen.path.extend(super::moved(&part.pen.path, Matrix([1.0, 0.0, 0.0, 1.0, x, y])));
                }
                return Some(true);
            }
            7 => {
                let &[x, y, ..] = &self.stack[..] else { return None };
                (self.pen.x, self.pen.y) = (x, y);
            }
            // The point after a flat curve. The pen is there already; where a font says otherwise, other programs follow the pen.
            33 => {}
            // Hints.
            0..=2 => {}
            _ => return None,
        }
        self.stack.clear();
        Some(false)
    }
}

fn unlock(data: &[u8], key: u16, spare: usize) -> Vec<u8> {
    let mut key = key;
    let plain = data.iter().map(|byte| {
        let open = byte ^ (key >> 8) as u8;
        key = u16::from(*byte).wrapping_add(key).wrapping_mul(52845).wrapping_add(22719);
        open
    });
    plain.skip(spare).collect()
}

fn from_hex(text: &[u8]) -> Vec<u8> {
    let digits: Vec<_> = text.iter().filter_map(|byte| char::from(*byte).to_digit(16)).collect();
    digits.chunks_exact(2).map(|pair| (pair[0] << 4 | pair[1]) as u8).collect()
}

/// The next word from `at`, and where it ends. A slash starts a new word.
fn next_word(data: &[u8], at: usize) -> Option<(&[u8], usize)> {
    let ends = |byte: &u8| byte.is_ascii_whitespace() || b"[]{}()".contains(byte);
    let start = at + data.get(at..)?.iter().position(|byte| !ends(byte))?;
    let length = data[start + 1..].iter().position(|byte| ends(byte) || *byte == b'/').unwrap_or(data.len() - start - 1);
    Some((&data[start..=start + length], start + 1 + length))
}

fn matrix(open: &[u8]) -> Matrix {
    let numbers = || {
        let mut at = find(open, b"/FontMatrix")? + 11;
        let mut numbers = [0.0; 6];
        for number in &mut numbers {
            let (word, after) = next_word(open, at)?;
            *number = std::str::from_utf8(word).ok()?.parse().ok()?;
            at = after;
        }
        Some(Matrix(numbers))
    };
    numbers().unwrap_or(Matrix([0.001, 0.0, 0.0, 0.001, 0.0, 0.0]))
}

fn codes(open: &[u8]) -> HashMap<u8, String> {
    let mut at = find(open, b"/Encoding").map_or(open.len(), |at| at + 9);
    let mut codes = HashMap::new();
    let mut before: &[u8] = b"";
    while let Some((word, after)) = next_word(open, at) {
        if word == b"StandardEncoding" {
            let name = |code: u8| Some((code, STANDARD_NAMES.split(' ').nth(usize::from(standard_glyph(code)?))?.to_owned()));
            return (0..=255).filter_map(name).collect();
        }
        if let ([b'/', name @ ..], Some(code)) = (word, std::str::from_utf8(before).ok().and_then(|text| text.parse().ok())) {
            codes.insert(code, String::from_utf8_lossy(name).into_owned());
        }
        if word == b"def" || word == b"readonly" {
            break;
        }
        (before, at) = (word, after);
    }
    codes
}
