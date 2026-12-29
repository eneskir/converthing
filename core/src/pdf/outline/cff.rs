//! Outlines of a font in Adobe's compact format, with Type 2 charstrings.

use std::collections::HashMap;
use std::ops::Range;

use crate::matrix::Matrix;
use crate::pdf::outline::pen::Pen;
use crate::pdf::outline::{STANDARD_NAMES, standard_glyph};
use crate::vector::Segment;

/// Where the parts of a list lie.
type List = Vec<Range<usize>>;

/// The routines and the scale of a part, its usual width, and the one from which the others count.
type Part = (List, Matrix, [f64; 2]);

pub struct Cff {
    data: Vec<u8>,
    glyphs: List,
    shared: List,
    /// For each part of the font its own routines and its scale. Most fonts have one part.
    parts: Vec<Part>,
    part_of: Vec<u8>,
    /// For each glyph its name's number, or its number in a font for large scripts.
    pub numbers: Vec<u16>,
    names: List,
    /// Whether the numbers are those of a large script.
    pub is_large: bool,
    codes: HashMap<u8, u32>,
}

impl Cff {
    pub fn read(data: Vec<u8>) -> Option<Self> {
        let (_, at) = list(&data, usize::from(*data.get(2)?))?;
        let (tops, at) = list(&data, at)?;
        let (names, at) = list(&data, at)?;
        let (shared, _) = list(&data, at)?;
        let top = settings(data.get(tops.first()?.clone())?);
        let place = |key: u16| top.get(&key).and_then(|values| values.first()).map(|value| *value as usize);
        let (glyphs, _) = list(&data, place(CHARSTRINGS)?)?;
        let is_large = top.contains_key(&LARGE_SCRIPT);
        let own_matrix = matrix(&top);
        let part = |settings: &HashMap<u16, Vec<f64>>| {
            let own = match settings.get(&PRIVATE).map(Vec::as_slice) {
                Some([size, start]) => {
                    let (size, start) = (*size as usize, *start as usize);
                    let private = self::settings(data.get(start..start.checked_add(size)?)?);
                    let routines = private.get(&ROUTINES).and_then(|values| values.first());
                    let routines = routines.and_then(|at| list(&data, start + *at as usize)).map(|(own, _)| own);
                    let width = |key: u16| private.get(&key).and_then(|values| values.first()).copied().unwrap_or(0.0);
                    (routines.unwrap_or_default(), [width(USUAL_WIDTH), width(NOMINAL_WIDTH)])
                }
                _ => (List::new(), [0.0; 2]),
            };
            Some(own)
        };
        let usual = Matrix([0.001, 0.0, 0.0, 0.001, 0.0, 0.0]);
        let (parts, part_of) = if is_large {
            let mut parts = Vec::new();
            for range in list(&data, place(PARTS)?)?.0 {
                let settings = settings(data.get(range)?);
                let scale = match (matrix(&settings), own_matrix) {
                    (Some(part), Some(whole)) => part.then(whole),
                    (one, other) => one.or(other).unwrap_or(usual),
                };
                let (routines, widths) = part(&settings)?;
                parts.push((routines, scale, widths));
            }
            (parts, part_choice(&data, place(PART_CHOICE)?, glyphs.len())?)
        } else {
            let (routines, widths) = part(&top)?;
            (vec![(routines, own_matrix.unwrap_or(usual), widths)], Vec::new())
        };
        let numbers = charset(&data, place(CHARSET).unwrap_or(0), glyphs.len())?;
        let codes = match place(ENCODING).unwrap_or(0) {
            0 | 1 => standard_codes(&numbers),
            at => own_codes(&data, at).unwrap_or_default(),
        };
        Some(Self { data, glyphs, shared, parts, part_of, numbers, names, is_large, codes })
    }

    pub fn glyph_of_code(&self, code: u8) -> Option<u32> {
        self.codes.get(&code).copied()
    }

    pub fn name(&self, glyph: usize) -> Option<&str> {
        let number = usize::from(*self.numbers.get(glyph)?);
        if let Some(name) = STANDARD_NAMES.split(' ').nth(number).filter(|_| number < SMALL_NAMES) {
            return Some(name);
        }
        const ALL_STANDARD: usize = 391;
        std::str::from_utf8(self.data.get(self.names.get(number.checked_sub(ALL_STANDARD)?)?.clone())?).ok()
    }

    pub fn count(&self) -> usize {
        self.glyphs.len()
    }

    /// In parts of the text size.
    pub fn path(&self, glyph: u32) -> Option<Vec<Segment>> {
        let part = self.part_of.get(glyph as usize).copied().unwrap_or(0);
        let (own, scale, _) = self.parts.get(usize::from(part))?;
        let mut run = Run::new(self, own);
        run.glyph(glyph)?;
        run.pen.close();
        Some(super::moved(&run.pen.path, *scale))
    }

    /// In parts of the text size.
    pub fn width(&self, glyph: u32) -> Option<f64> {
        let part = self.part_of.get(glyph as usize).copied().unwrap_or(0);
        let (own, scale, [usual, nominal]) = self.parts.get(usize::from(part))?;
        let mut run = Run::new(self, own);
        run.glyph(glyph)?;
        Some(run.width.map_or(*usual, |more| nominal + more) * scale.0[0])
    }
}

/// How many of the standard names are written out in `STANDARD_NAMES`; the others are small capitals and the like.
const SMALL_NAMES: usize = 229;
const CHARSET: u16 = 15;
const ENCODING: u16 = 16;
const CHARSTRINGS: u16 = 17;
const PRIVATE: u16 = 18;
const ROUTINES: u16 = 19;
const USUAL_WIDTH: u16 = 20;
const NOMINAL_WIDTH: u16 = 21;
/// Settings of two bytes start with 12.
const LONG: u16 = 12 << 8;
const MATRIX: u16 = LONG | 7;
const LARGE_SCRIPT: u16 = LONG | 30;
const PARTS: u16 = LONG | 36;
const PART_CHOICE: u16 = LONG | 37;

struct Run<'a> {
    font: &'a Cff,
    own: &'a List,
    pen: Pen,
    stack: Vec<f64>,
    hints: usize,
    has_width: bool,
    width: Option<f64>,
    steps: usize,
}

impl<'a> Run<'a> {
    fn new(font: &'a Cff, own: &'a List) -> Self {
        Self { font, own, pen: Pen::default(), stack: Vec::new(), hints: 0, has_width: false, width: None, steps: 0 }
    }

    fn glyph(&mut self, glyph: u32) -> Option<()> {
        let code = self.font.glyphs.get(glyph as usize)?.clone();
        self.code(code, 0).map(|_| ())
    }

    /// The first operator may carry the glyph's width before what it needs.
    fn drop_width(&mut self, has_extra: bool) {
        if !self.has_width && has_extra {
            self.width = Some(self.stack.remove(0));
        }
        self.has_width = true;
    }

    fn count_hints(&mut self) {
        self.drop_width(self.stack.len() % 2 == 1);
        self.hints += self.stack.len() / 2;
        self.stack.clear();
    }

    /// Runs a charstring or a routine; says whether the glyph ended in it.
    fn code(&mut self, range: Range<usize>, depth: usize) -> Option<bool> {
        const DEEPEST: usize = 10;
        const MOST_STEPS: usize = 200_000;
        const MOST_HELD: usize = 513;
        if depth > DEEPEST {
            return None;
        }
        let code = self.font.data.get(range)?;
        let mut at = 0;
        while let Some(&byte) = code.get(at) {
            at += 1;
            self.steps += 1;
            if self.steps > MOST_STEPS || self.stack.len() > MOST_HELD {
                return None;
            }
            let next = |shift: usize| code.get(at + shift).map(|byte| f64::from(*byte));
            match byte {
                28 => {
                    self.stack.push(f64::from(i16::from_be_bytes([*code.get(at)?, *code.get(at + 1)?])));
                    at += 2;
                }
                32..=246 => self.stack.push(f64::from(byte) - 139.0),
                247..=250 => {
                    self.stack.push((f64::from(byte) - 247.0) * 256.0 + next(0)? + 108.0);
                    at += 1;
                }
                251..=254 => {
                    self.stack.push(-(f64::from(byte) - 251.0) * 256.0 - next(0)? - 108.0);
                    at += 1;
                }
                255 => {
                    let bytes = code.get(at..at + 4)?.try_into().ok()?;
                    self.stack.push(f64::from(i32::from_be_bytes(bytes)) / 65536.0);
                    at += 4;
                }
                1 | 3 | 18 | 23 => self.count_hints(),
                19 | 20 => {
                    self.count_hints();
                    at += self.hints.div_ceil(8);
                }
                10 | 29 => {
                    let routines = if byte == 10 { self.own } else { &self.font.shared };
                    let bias = match routines.len() {
                        0..1240 => 107,
                        1240..33900 => 1131,
                        _ => 32768,
                    };
                    let number = self.stack.pop()? as i64 + bias;
                    let routine = routines.get(usize::try_from(number).ok()?)?.clone();
                    if self.code(routine, depth + 1)? {
                        return Some(true);
                    }
                }
                11 => return Some(false),
                14 => {
                    self.drop_width(matches!(self.stack.len(), 1 | 5));
                    if let [x, y, base, accent] = self.stack[..] {
                        self.accented(x, y, base, accent, depth)?;
                    }
                    return Some(true);
                }
                12 => {
                    let second = *code.get(at)?;
                    at += 1;
                    self.flex(second)?;
                    self.stack.clear();
                }
                _ => {
                    self.draw(byte)?;
                    self.stack.clear();
                }
            }
        }
        Some(false)
    }

    /// A letter made of two others, by their places in the standard encoding.
    fn accented(&mut self, x: f64, y: f64, base: f64, accent: f64, depth: usize) -> Option<()> {
        self.stack.clear();
        for (code, x, y) in [(base, 0.0, 0.0), (accent, x, y)] {
            let number = standard_glyph(code as u8)?;
            let glyph = self.font.numbers.iter().position(|other| *other == number)?;
            self.pen.close();
            (self.pen.x, self.pen.y, self.has_width, self.hints) = (x, y, false, 0);
            self.code(self.font.glyphs.get(glyph)?.clone(), depth + 5)?;
            self.stack.clear();
        }
        Some(())
    }

    fn draw(&mut self, byte: u8) -> Option<()> {
        match byte {
            21 => self.drop_width(self.stack.len() > 2),
            4 | 22 => self.drop_width(self.stack.len() > 1),
            _ => {}
        }
        let held = std::mem::take(&mut self.stack);
        let pen = &mut self.pen;
        match (byte, &held[..]) {
            (21, [x, y]) => pen.start(*x, *y),
            (22, [x]) => pen.start(*x, 0.0),
            (4, [y]) => pen.start(0.0, *y),
            (5, steps) => steps.chunks_exact(2).for_each(|step| pen.line(step[0], step[1])),
            // Lines along the axes in turn.
            (6 | 7, steps) => {
                for (index, step) in steps.iter().enumerate() {
                    let is_across = (index % 2 == 0) == (byte == 6);
                    pen.line(if is_across { *step } else { 0.0 }, if is_across { 0.0 } else { *step });
                }
            }
            (8, steps) => curves(pen, steps),
            (24, [steps @ .., x, y]) => {
                curves(pen, steps);
                pen.line(*x, *y);
            }
            (25, steps) => {
                let (lines, curve) = steps.split_at(steps.len().checked_sub(6)?);
                lines.chunks_exact(2).for_each(|step| pen.line(step[0], step[1]));
                curves(pen, curve);
            }
            // Curves that start and end along one axis; the first may start a little beside it.
            (26 | 27, steps) => {
                let (mut aside, steps) = if steps.len() % 4 == 1 { (steps[0], &steps[1..]) } else { (0.0, steps) };
                for step in steps.chunks_exact(4) {
                    pen.curve(if byte == 26 {
                        [aside, step[0], step[1], step[2], 0.0, step[3]]
                    } else {
                        [step[0], aside, step[1], step[2], step[3], 0.0]
                    });
                    aside = 0.0;
                }
            }
            // Curves that start along one axis and end along the other, in turn; the last may end beside it.
            (30 | 31, steps) => {
                let last = if steps.len() % 4 == 1 { *steps.last()? } else { 0.0 };
                let count = steps.len() / 4;
                for (index, step) in steps.chunks_exact(4).enumerate() {
                    let aside = if index + 1 == count { last } else { 0.0 };
                    pen.curve(if (index % 2 == 0) == (byte == 31) {
                        [step[0], 0.0, step[1], step[2], aside, step[3]]
                    } else {
                        [0.0, step[0], step[1], step[2], step[3], aside]
                    });
                }
            }
            _ => return None,
        }
        Some(())
    }

    fn flex(&mut self, second: u8) -> Option<()> {
        let pen = &mut self.pen;
        match (second, &self.stack[..]) {
            // Dots of old fonts need nothing.
            (0, _) => {}
            (34, &[x1, x2, y2, x3, x4, x5, x6]) => {
                pen.curve([x1, 0.0, x2, y2, x3, 0.0]);
                pen.curve([x4, 0.0, x5, -y2, x6, 0.0]);
            }
            (35, steps) if steps.len() == 13 => curves(pen, &steps[..12]),
            (36, &[x1, y1, x2, y2, x3, x4, x5, y5, x6]) => {
                pen.curve([x1, y1, x2, y2, x3, 0.0]);
                pen.curve([x4, 0.0, x5, y5, x6, -(y1 + y2 + y5)]);
            }
            (37, &[x1, y1, x2, y2, x3, y3, x4, y4, x5, y5, last]) => {
                let (x, y) = (x1 + x2 + x3 + x4 + x5, y1 + y2 + y3 + y4 + y5);
                pen.curve([x1, y1, x2, y2, x3, y3]);
                let (x6, y6) = if x.abs() > y.abs() { (last, -y) } else { (-x, last) };
                pen.curve([x4, y4, x5, y5, x6, y6]);
            }
            _ => return None,
        }
        Some(())
    }
}

fn curves(pen: &mut Pen, steps: &[f64]) {
    for step in steps.chunks_exact(6) {
        if let Ok(step) = step.try_into() {
            pen.curve(step);
        }
    }
}

fn number(data: &[u8], at: usize, size: usize) -> Option<usize> {
    Some(data.get(at..at.checked_add(size)?)?.iter().fold(0, |value, byte| value << 8 | usize::from(*byte)))
}

/// The ranges of a list, and where the data after it starts.
fn list(data: &[u8], at: usize) -> Option<(List, usize)> {
    let count = number(data, at, 2)?;
    if count == 0 {
        return Some((List::new(), at + 2));
    }
    let size = number(data, at + 2, 1).filter(|size| (1..=4).contains(size))?;
    let base = at + 2 + (count + 1) * size;
    let place = |index: usize| number(data, at + 3 + index * size, size).map(|place| base + place);
    let ends = (0..=count).map(place).collect::<Option<Vec<_>>>()?;
    let ranges = ends.windows(2).map(|pair| pair[0]..pair[1].max(pair[0])).collect();
    Some((ranges, *ends.last()?))
}

/// Settings with the numbers before each.
fn settings(data: &[u8]) -> HashMap<u16, Vec<f64>> {
    let mut found = HashMap::new();
    let mut held = Vec::new();
    let mut at = 0;
    while let Some(&byte) = data.get(at) {
        at += 1;
        let value = |shift: usize| data.get(at + shift).copied().unwrap_or(0);
        match byte {
            0..=21 => {
                let mut key = u16::from(byte);
                if byte == 12 {
                    key = LONG | u16::from(value(0));
                    at += 1;
                }
                found.insert(key, std::mem::take(&mut held));
            }
            28 => {
                held.push(f64::from(i16::from_be_bytes([value(0), value(1)])));
                at += 2;
            }
            29 => {
                held.push(f64::from(i32::from_be_bytes([value(0), value(1), value(2), value(3)])));
                at += 4;
            }
            30 => {
                // A decimal number, a digit in each half byte.
                let mut text = String::new();
                'digits: while let Some(&pair) = data.get(at) {
                    at += 1;
                    for digit in [pair >> 4, pair & 15] {
                        match digit {
                            0..=9 => text.push(char::from(b'0' + digit)),
                            10 => text.push('.'),
                            11 => text.push('E'),
                            12 => text.push_str("E-"),
                            14 => text.push('-'),
                            _ => break 'digits,
                        }
                    }
                }
                held.push(text.parse().unwrap_or(0.0));
            }
            32..=246 => held.push(f64::from(byte) - 139.0),
            247..=250 => {
                held.push((f64::from(byte) - 247.0) * 256.0 + f64::from(value(0)) + 108.0);
                at += 1;
            }
            251..=254 => {
                held.push(-(f64::from(byte) - 251.0) * 256.0 - f64::from(value(0)) - 108.0);
                at += 1;
            }
            _ => {}
        }
    }
    found
}

fn matrix(settings: &HashMap<u16, Vec<f64>>) -> Option<Matrix> {
    settings.get(&MATRIX)?.clone().try_into().ok().map(Matrix)
}

fn charset(data: &[u8], at: usize, count: usize) -> Option<Vec<u16>> {
    // The three standard sets; the two for small capitals are not known here.
    if at <= 2 {
        return Some((0..count).map(|number| if at == 0 { number as u16 } else { u16::MAX }).collect());
    }
    let mut numbers = vec![0];
    let kind = number(data, at, 1)?;
    let mut at = at + 1;
    while numbers.len() < count {
        let first = number(data, at, 2)?;
        at += 2;
        let left = match kind {
            0 => 0,
            1 | 2 => {
                at += kind;
                number(data, at - kind, kind)?
            }
            _ => return None,
        };
        numbers.extend((first..=first + left).take(count - numbers.len()).map(|number| number as u16));
    }
    Some(numbers)
}

fn part_choice(data: &[u8], at: usize, count: usize) -> Option<Vec<u8>> {
    if number(data, at, 1)? == 0 {
        return data.get(at + 1..at + 1 + count).map(<[u8]>::to_vec);
    }
    let mut parts = vec![0; count];
    for range in (0..number(data, at + 1, 2)?).map(|index| at + 3 + index * 3) {
        let (first, part, end) = (number(data, range, 2)?, number(data, range + 2, 1)?, number(data, range + 3, 2)?);
        parts.get_mut(first..end.min(count))?.fill(part as u8);
    }
    Some(parts)
}

fn standard_codes(numbers: &[u16]) -> HashMap<u8, u32> {
    let glyph = |code: u8| {
        let number = standard_glyph(code)?;
        Some((code, numbers.iter().position(|other| *other == number)? as u32))
    };
    (0..=255).filter_map(glyph).collect()
}

fn own_codes(data: &[u8], at: usize) -> Option<HashMap<u8, u32>> {
    let (kind, count) = (number(data, at, 1)? & 0x7f, number(data, at + 1, 1)?);
    let mut codes = HashMap::new();
    let mut glyph = 1;
    for index in 0..count {
        let (first, left) = match kind {
            0 => (number(data, at + 2 + index, 1)?, 0),
            _ => (number(data, at + 2 + index * 2, 1)?, number(data, at + 3 + index * 2, 1)?),
        };
        for code in first..=first + left {
            codes.insert(code as u8, glyph);
            glyph += 1;
        }
    }
    Some(codes)
}
