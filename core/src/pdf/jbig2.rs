//! Reads pictures in black and white packed as JBIG2 (ITU-T T.88): dots one after another, letters kept once and set where they
//! stand, patterns laid out in a grid, and corrections to any of them.

use std::collections::HashMap;
use std::rc::Rc;

use super::fax;
use super::jpx::{Arithmetic, Context};
use crate::error::{Error, Result, damaged};

/// Lines of whole bytes in which 1 is black.
#[derive(Clone, Default)]
struct Bitmap {
    width: usize,
    height: usize,
    wide: usize,
    bytes: Vec<u8>,
}

impl Bitmap {
    fn new(width: usize, height: usize) -> Result<Self> {
        const MOST_BYTES: usize = 1 << 30;
        let wide = width.div_ceil(8);
        match wide.checked_mul(height) {
            Some(size) if size <= MOST_BYTES => Ok(Self { width, height, wide, bytes: vec![0; size] }),
            _ => damaged("a JBIG2 picture of an impossible size"),
        }
    }

    fn line(&self, y: usize) -> &[u8] {
        &self.bytes[y * self.wide..][..self.wide]
    }

    /// Outside of the picture everything is white.
    fn dot(&self, x: i64, y: i64) -> usize {
        let is_inside = x >= 0 && y >= 0 && x < self.width as i64 && y < self.height as i64;
        usize::from(is_inside && self.bytes[y as usize * self.wide + x as usize / 8] << (x % 8) & 0x80 != 0)
    }

    fn blacken(&mut self, x: usize, y: usize) {
        self.bytes[y * self.wide + x / 8] |= 0x80 >> (x % 8);
    }

    /// Lays the other one over this, with its upper left corner at the place.
    fn lay(&mut self, other: &Self, (x, y): (i64, i64), how: Lay) {
        let from = x.clamp(0, self.width as i64);
        let to = (x + other.width as i64).clamp(from, self.width as i64);
        if from == to {
            return;
        }
        for line in y.max(0)..(y + other.height as i64).min(self.height as i64) {
            let own = other.line((line - y) as usize);
            for at in from / 8..=(to - 1) / 8 {
                let start = at * 8;
                let ends = (0xFF_u32 >> (from - start).clamp(0, 8)) & !(0xFF_u32 >> (to - start).clamp(0, 8));
                let ends = ends as u8;
                let new = eight(own, start - x);
                let old = &mut self.bytes[line as usize * self.wide + at as usize];
                let mixed = match how {
                    Lay::Or => *old | new,
                    Lay::And => *old & new,
                    Lay::Xor => *old ^ new,
                    Lay::Same => !(*old ^ new),
                    Lay::Replace => new,
                };
                *old = *old & !ends | mixed & ends;
            }
        }
    }

    fn part(&self, x: usize, width: usize) -> Result<Self> {
        let mut part = Self::new(width, self.height)?;
        part.lay(self, (-(x as i64), 0), Lay::Replace);
        Ok(part)
    }
}

/// The eight dots of a line from this one on.
fn eight(line: &[u8], at: i64) -> u8 {
    let byte = |index: i64| usize::try_from(index).ok().and_then(|index| line.get(index)).copied().unwrap_or(0);
    let (index, shift) = (at.div_euclid(8), at.rem_euclid(8));
    ((u16::from(byte(index)) << 8 | u16::from(byte(index + 1))) >> (8 - shift)) as u8
}

/// What becomes of the dots that lie below.
#[derive(Clone, Copy)]
enum Lay {
    Or,
    And,
    Xor,
    Same,
    Replace,
}

impl Lay {
    fn read(number: u32) -> Self {
        match number {
            0 => Self::Or,
            1 => Self::And,
            2 => Self::Xor,
            3 => Self::Same,
            _ => Self::Replace,
        }
    }
}

/// Bytes, and the bits in them.
struct Bits<'a> {
    data: &'a [u8],
    /// The next bit.
    at: usize,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    fn take(&mut self, count: u32) -> Result<u32> {
        let mut value = 0;
        for _ in 0..count {
            let Some(byte) = self.data.get(self.at / 8) else { return ends_early() };
            value = value << 1 | u32::from(byte >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        Ok(value)
    }

    fn byte(&mut self) -> Result<u32> {
        self.take(8)
    }

    fn signed(&mut self) -> Result<i64> {
        Ok(i64::from(self.take(32)? as i32))
    }

    fn size(&mut self) -> Result<usize> {
        Ok(self.take(32)? as usize)
    }

    /// The bytes that are left, from the next whole one on.
    fn rest(&mut self) -> &'a [u8] {
        self.at = self.at.next_multiple_of(8);
        self.data.get(self.at / 8..).unwrap_or_default()
    }

    fn skip(&mut self, bytes: usize) -> Result<()> {
        if bytes > self.rest().len() {
            return ends_early();
        }
        self.at += bytes * 8;
        Ok(())
    }

    fn places<const N: usize>(&mut self) -> Result<[(i64, i64); N]> {
        let mut places = [(0, 0); N];
        for (x, y) in &mut places {
            *x = i64::from(self.byte()? as u8 as i8);
            *y = i64::from(self.byte()? as u8 as i8);
        }
        Ok(places)
    }
}

fn ends_early<T>() -> Result<T> {
    damaged("a JBIG2 picture that ends early")
}

/// How a dot is foretold from those before it.
#[derive(Clone)]
struct Template {
    number: usize,
    /// Dots that may lie anywhere before this one.
    free: Vec<(i64, i64)>,
}

/// Of one template: the dots two lines above, one line above and before this one, each run by how far it reaches to the right, how
/// many it has and its place in the pattern; the places of the free dots; the pattern that tells whether a line repeats.
struct Shape {
    two: (usize, u32, u32),
    above: (usize, u32, u32),
    before: u32,
    free: &'static [u32],
    repeats: usize,
    bits: u32,
}

const SHAPES: [Shape; 4] = [
    Shape { two: (1, 3, 12), above: (2, 5, 5), before: 4, free: &[4, 10, 11, 15], repeats: 0x9B25, bits: 16 },
    Shape { two: (2, 4, 9), above: (2, 5, 4), before: 3, free: &[3], repeats: 0x0795, bits: 13 },
    Shape { two: (1, 3, 7), above: (1, 4, 3), before: 2, free: &[2], repeats: 0x00E5, bits: 10 },
    Shape { two: (0, 0, 0), above: (1, 5, 5), before: 4, free: &[4], repeats: 0x0195, bits: 10 },
];

impl Template {
    fn read(bits: &mut Bits, number: usize) -> Result<Self> {
        let free = if number == 0 { bits.places::<4>()?.to_vec() } else { bits.places::<1>()?.to_vec() };
        if free.iter().any(|&(x, y)| y > 0 || (y == 0 && x >= 0)) {
            return damaged("a JBIG2 picture that looks at dots to come");
        }
        Ok(Self { number, free })
    }

    /// With the first free dot there, and the others where they usually are.
    fn usual(number: usize, first: (i64, i64)) -> Self {
        let free = [first, (-3, -1), (2, -2), (-2, -2)];
        Self { number, free: free[..SHAPES[number].free.len()].to_vec() }
    }

    fn contexts(&self) -> Vec<Context> {
        vec![Context::default(); 1 << SHAPES[self.number].bits]
    }

    /// Dots one after another; also says whether they break off. What is missing is white, and so is what `skip` covers.
    fn dots(
        &self,
        coder: &mut Arithmetic,
        contexts: &mut [Context],
        (width, height): (usize, usize),
        can_repeat: bool,
        skip: Option<&Bitmap>,
    ) -> Result<(Bitmap, bool)> {
        /// No free dot lies further away.
        const EDGE: usize = 128;
        let shape = &SHAPES[self.number];
        let mut picture = Bitmap::new(width, height)?;
        let deepest = self.free.iter().map(|&(_, y)| -y as usize).max().unwrap_or(0).max(2);
        // The last lines with a byte for each dot, one after another in a ring.
        let (ring, wide) = (deepest + 1, width + 2 * EDGE);
        let mut lines = vec![0_u8; ring * wide];
        let start = |y: usize| (y % ring) * wide + EDGE;
        let mut repeats = false;
        for y in deepest..height + deepest {
            let now = start(y);
            if coder.is_spent() {
                return Ok((picture, true));
            }
            repeats ^= can_repeat && coder.bit(&mut contexts[shape.repeats]);
            let (two, above) = (start(y - 2), start(y - 1));
            if repeats {
                lines.copy_within(above..above + width, now);
            } else {
                let free: Vec<_> = (self.free.iter().zip(shape.free))
                    .map(|(&(x, up), place)| (start((y as i64 + up) as usize).wrapping_add_signed(x as isize), *place))
                    .collect();
                let run = |(ahead, count, place): (usize, u32, u32)| (ahead, (1_usize << count) - 1, place);
                let (of_two, of_above) = (run(shape.two), run(shape.above));
                let first = |line: usize, (ahead, _, _): (usize, usize, u32)| {
                    (0..ahead).fold(0, |bits, x| bits << 1 | usize::from(lines[line + x]))
                };
                let (mut upper, mut lower, mut before) = (first(two, of_two), first(above, of_above), 0);
                for x in 0..width {
                    upper = (upper << 1 | usize::from(lines[two + x + of_two.0])) & of_two.1;
                    lower = (lower << 1 | usize::from(lines[above + x + of_above.0])) & of_above.1;
                    let known = upper << of_two.2 | lower << of_above.2 | before;
                    let pattern = free.iter().fold(known, |bits, &(from, place)| bits | usize::from(lines[from + x]) << place);
                    let is_skipped = skip.is_some_and(|skip| skip.dot(x as i64, (y - deepest) as i64) == 1);
                    let is_black = !is_skipped && coder.bit(&mut contexts[pattern]);
                    lines[now + x] = u8::from(is_black);
                    before = (before << 1 | usize::from(is_black)) & ((1 << shape.before) - 1);
                }
            }
            let packed = &mut picture.bytes[(y - deepest) * picture.wide..][..picture.wide];
            for (byte, dots) in packed.iter_mut().zip(lines[now..now + width].chunks(8)) {
                *byte = dots.iter().enumerate().fold(0, |bits, (place, dot)| bits | dot << (7 - place));
            }
        }
        Ok((picture, false))
    }
}

/// How a dot is foretold from those before it and from an earlier picture of the same.
struct Correction {
    is_short: bool,
    free: [(i64, i64); 2],
}

impl Correction {
    fn read(bits: &mut Bits, is_short: bool) -> Result<Self> {
        Ok(Self { is_short, free: if is_short { [(0, 0); 2] } else { bits.places()? } })
    }

    fn contexts() -> Vec<Context> {
        vec![Context::default(); 1 << 13]
    }

    /// `moved` says how far to the right and down the earlier picture lies.
    fn correct(
        &self,
        coder: &mut Arithmetic,
        contexts: &mut [Context],
        (width, height): (usize, usize),
        (earlier, moved): (&Bitmap, (i64, i64)),
        can_repeat: bool,
    ) -> Result<Bitmap> {
        const NOW: [(i64, i64); 3] = [(-1, 0), (1, -1), (0, -1)];
        const EARLIER: [(i64, i64); 8] = [(1, 1), (0, 1), (-1, 1), (1, 0), (0, 0), (-1, 0), (1, -1), (0, -1)];
        const NOW_SHORT: [(i64, i64); 4] = [(-1, 0), (1, -1), (0, -1), (-1, -1)];
        const EARLIER_SHORT: [(i64, i64); 6] = [(1, 1), (0, 1), (1, 0), (0, 0), (-1, 0), (0, -1)];
        let (now, before): (Vec<_>, Vec<_>) = if self.is_short {
            (NOW_SHORT.to_vec(), EARLIER_SHORT.to_vec())
        } else {
            ([&NOW[..], &self.free[..1]].concat(), [&EARLIER[..], &self.free[1..]].concat())
        };
        // Only the dot in the middle of the earlier picture is black.
        let repeats_at = now.len() + before.iter().position(|place| *place == (0, 0)).unwrap_or(0);
        let mut picture = Bitmap::new(width, height)?;
        let mut repeats = false;
        for y in 0..height {
            if coder.is_spent() {
                return ends_early();
            }
            repeats ^= can_repeat && coder.bit(&mut contexts[1 << repeats_at]);
            for x in 0..width {
                let (across, down) = (x as i64, y as i64);
                let (own, up) = (across - moved.0, down - moved.1);
                if repeats {
                    let around = (-1..2).flat_map(|up| (-1..2).map(move |own| (own, up)));
                    let black: usize = around.map(|(right, below)| earlier.dot(own + right, up + below)).sum();
                    if black.is_multiple_of(9) {
                        if black > 0 {
                            picture.blacken(x, y);
                        }
                        continue;
                    }
                }
                let of_now = now.iter().map(|(right, below)| picture.dot(across + right, down + below));
                let of_before = before.iter().map(|(right, below)| earlier.dot(own + right, up + below));
                let pattern = of_now.chain(of_before).enumerate().fold(0, |bits, (place, dot)| bits | dot << place);
                if coder.bit(&mut contexts[pattern]) {
                    picture.blacken(x, y);
                }
            }
        }
        Ok(picture)
    }
}

/// Codes of whole bits, the shorter ones first and otherwise in the order in which they are told.
struct Codes {
    /// Of each length: the first code, and the places of its codes in `sorted`.
    lengths: Vec<(u64, std::ops::Range<usize>)>,
    sorted: Vec<usize>,
}

impl Codes {
    /// Of the lengths, where 0 stands for no code.
    fn new(lengths: &[u32]) -> Self {
        let longest = lengths.iter().max().copied().unwrap_or(0);
        let (mut sorted, mut all, mut code) = (Vec::new(), Vec::new(), 0_u64);
        for length in 1..=longest {
            let from = sorted.len();
            sorted.extend(lengths.iter().enumerate().filter(|(_, own)| **own == length).map(|(index, _)| index));
            code = code.wrapping_mul(2);
            all.push((code, from..sorted.len()));
            code = code.wrapping_add((sorted.len() - from) as u64);
        }
        Self { lengths: all, sorted }
    }

    fn take(&self, bits: &mut Bits) -> Result<usize> {
        let mut code = 0_u64;
        for (first, places) in &self.lengths {
            code = code << 1 | u64::from(bits.take(1)?);
            if let Some(index) = code.checked_sub(*first).filter(|index| *index < places.len() as u64) {
                return Ok(self.sorted[places.start + index as usize]);
            }
        }
        damaged("a JBIG2 picture with a code that means nothing")
    }
}

/// What a code of a table stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Meaning {
    /// The first of as many numbers as so many bits tell apart.
    From(i64, u32),
    /// The last of all numbers below.
    Down(i64),
    /// There is no number.
    None,
}

/// A number is told by a code, and by bits that say which of the numbers with this code it is.
struct Table {
    codes: Codes,
    meanings: Vec<Meaning>,
}

impl Table {
    /// The length of each code beside its meaning.
    fn new(lines: &[(u32, Meaning)]) -> Self {
        let lengths: Vec<_> = lines.iter().map(|line| line.0).collect();
        Self { codes: Codes::new(&lengths), meanings: lines.iter().map(|line| line.1).collect() }
    }

    /// One of the fifteen that everybody knows.
    fn known(number: usize) -> Self {
        Self::new(&known(number))
    }

    fn read(body: &[u8]) -> Result<Self> {
        const MOST: usize = 1 << 16;
        let mut bits = Bits::new(body);
        let flags = bits.byte()?;
        let (of_length, of_range) = ((flags >> 1 & 7) + 1, (flags >> 4 & 7) + 1);
        let (lowest, highest) = (bits.signed()?, bits.signed()?);
        let mut lines = Vec::new();
        let mut low = lowest;
        while low < highest {
            let (length, range) = (bits.take(of_length)?, bits.take(of_range)?);
            if range > 32 || lines.len() > MOST {
                return damaged("a JBIG2 picture with a table that cannot be");
            }
            lines.push((length, Meaning::From(low, range)));
            low += 1 << range;
        }
        lines.push((bits.take(of_length)?, Meaning::Down(lowest - 1)));
        lines.push((bits.take(of_length)?, Meaning::From(highest, 32)));
        if flags & 1 == 1 {
            lines.push((bits.take(of_length)?, Meaning::None));
        }
        Ok(Self::new(&lines))
    }

    fn take(&self, bits: &mut Bits) -> Result<Option<i64>> {
        Ok(match self.meanings[self.codes.take(bits)?] {
            Meaning::From(low, range) => Some(low + i64::from(bits.take(range)?)),
            Meaning::Down(high) => Some(high - i64::from(bits.take(32)?)),
            Meaning::None => None,
        })
    }
}

/// Of each table of annex B: where the numbers begin; for each code its length and how many bits follow; the length of the code for
/// what lies below, for what lies above, and for no number; 0 where there is none.
type Known = (i64, &'static str, [u32; 3]);

const KNOWN: [Known; 15] = [
    (0, "1+4 2+8 3+16", [0, 3, 0]),
    (0, "1+0 2+0 3+0 4+3 5+6", [0, 6, 6]),
    (-256, "8+8 1+0 2+0 3+0 4+3 5+6", [8, 7, 6]),
    (1, "1+0 2+0 3+0 4+3 5+6", [0, 5, 0]),
    (-255, "7+8 1+0 2+0 3+0 4+3 5+6", [7, 6, 0]),
    (-2048, "5+10 4+9 4+8 4+7 5+6 5+5 4+5 2+7 3+7 3+8 4+9 4+10", [6, 6, 0]),
    (-1024, "4+9 3+8 4+7 5+6 5+5 4+5 4+5 5+5 5+6 4+7 3+8 3+9 3+10", [5, 5, 0]),
    (-15, "8+3 9+1 8+1 9+0 7+0 4+0 2+1 5+0 6+0 3+4 6+1 4+4 4+5 5+6 5+7 6+7 7+8 6+10", [9, 9, 2]),
    (-31, "8+4 9+2 8+2 9+1 7+1 4+1 3+1 3+1 5+1 6+1 3+5 6+2 4+5 4+6 5+7 5+8 6+8 7+9 6+11", [9, 9, 2]),
    (-21, "7+4 8+0 7+0 5+0 2+2 5+0 6+0 7+0 8+0 2+6 5+5 6+5 6+6 6+7 6+8 6+9 6+10 7+11", [8, 8, 2]),
    (1, "1+0 2+1 4+0 4+1 5+1 5+2 6+2 7+2 7+3 7+4 7+5 7+6", [0, 7, 0]),
    (1, "1+0 2+0 3+1 5+0 5+1 6+1 7+0 7+1 7+2 7+3 7+4 8+5", [0, 8, 0]),
    (1, "1+0 3+0 4+0 5+0 4+1 3+3 6+1 6+2 6+3 6+4 6+5 7+6", [0, 7, 0]),
    (-2, "3+0 3+0 1+0 3+0 3+0", [0, 0, 0]),
    (-24, "7+4 6+2 5+1 4+0 3+0 1+0 3+0 4+0 5+1 6+2 7+4", [7, 7, 0]),
];

/// The lines of the table with this number, counted from 1.
fn known(number: usize) -> Vec<(u32, Meaning)> {
    let (first, codes, [below, above, none]) = KNOWN[number - 1];
    let mut low = first;
    let mut lines = Vec::new();
    for (length, range) in codes.split(' ').filter_map(|code| code.split_once('+')) {
        let [length, range] = [length, range].map(|part| part.parse().unwrap_or(0));
        lines.push((length, Meaning::From(low, range)));
        low += 1 << range;
    }
    lines.extend([(below, Meaning::Down(first - 1)), (above, Meaning::From(low, 32)), (none, Meaning::None)]);
    lines
}

/// The numbers that letters and their places are told by.
#[derive(Clone, Copy)]
enum Number {
    /// From one row of letters down to the next.
    Down,
    /// From the start of one row to that of the next.
    Start,
    /// From one letter to the next.
    Step,
    /// How far a letter lies below its row.
    Below,
    IsCorrected,
    Wider,
    Higher,
    Right,
    Lower,
    /// Bytes of a correction.
    Size,
    /// From one height of letters to the next.
    Height,
    /// From one width to the next.
    Width,
    /// Letters that are given on, or not.
    Run,
    /// Letters that one is made of.
    Parts,
    /// Bytes of all letters of a height.
    Together,
}

const NUMBERS: usize = Number::Together as usize + 1;

/// Where the numbers come from.
enum Source<'a> {
    Arithmetic { coder: Arithmetic<'a>, numbers: Vec<Vec<Context>>, letters: Vec<Context>, bits: u32 },
    Tables { bits: Bits<'a>, tables: [Option<Rc<Table>>; NUMBERS], letters: Codes },
}

impl<'a> Source<'a> {
    /// `bits` tell the letters apart.
    fn arithmetic(data: &'a [u8], bits: u32) -> Self {
        let numbers = vec![vec![Context::default(); 512]; NUMBERS];
        Self::Arithmetic { coder: Arithmetic::new(data), numbers, letters: vec![Context::default(); 1 << bits], bits }
    }

    fn number(&mut self, what: Number) -> Result<Option<i64>> {
        match self {
            Self::Arithmetic { coder, numbers, .. } => {
                if coder.is_spent() {
                    return ends_early();
                }
                Ok(number(coder, &mut numbers[what as usize]))
            }
            Self::Tables { bits, tables, .. } => match &tables[what as usize] {
                Some(table) => table.take(bits),
                None => damaged("a JBIG2 picture without the table for its numbers"),
            },
        }
    }

    /// Where a number has to be.
    fn some(&mut self, what: Number) -> Result<i64> {
        self.number(what)?.map_or_else(ends_early, Ok)
    }

    fn letter(&mut self) -> Result<usize> {
        match self {
            Self::Arithmetic { coder, letters, bits, .. } => {
                let mut code = 1;
                for _ in 0..*bits {
                    code = code << 1 | usize::from(coder.bit(&mut letters[code]));
                }
                Ok(code - (1 << *bits))
            }
            Self::Tables { bits, letters, .. } => letters.take(bits),
        }
    }

    fn corrected(
        &mut self,
        how: &Correction,
        contexts: &mut [Context],
        size: (usize, usize),
        earlier: (&Bitmap, (i64, i64)),
    ) -> Result<Rc<Bitmap>> {
        if let Self::Arithmetic { coder, .. } = self {
            return how.correct(coder, contexts, size, earlier, false).map(Rc::new);
        }
        let bytes = self.some(Number::Size)?;
        let Self::Tables { bits, .. } = self else { return ends_early() };
        let made = how.correct(&mut Arithmetic::new(bits.rest()), contexts, size, earlier, false)?;
        bits.skip(usize::try_from(bytes).unwrap_or(0))?;
        Ok(Rc::new(made))
    }
}

/// Annex A. Nothing where there is no number.
fn number(coder: &mut Arithmetic, contexts: &mut [Context]) -> Option<i64> {
    /// How many bits follow as many ones, and the first of the numbers.
    const RANGES: [(u32, i64); 6] = [(2, 0), (4, 4), (6, 20), (8, 84), (12, 340), (32, 4436)];
    let mut before = 1;
    let mut bit = || {
        let bit = coder.bit(&mut contexts[before]);
        before = if before < 256 { before << 1 | usize::from(bit) } else { (before << 1 | usize::from(bit)) & 511 | 256 };
        bit
    };
    let is_negative = bit();
    let range = (0..RANGES.len() - 1).find(|_| !bit()).unwrap_or(RANGES.len() - 1);
    let (count, first) = RANGES[range];
    let value = first + (0..count).fold(0, |value, _| value << 1 | i64::from(bit()));
    match (is_negative, value) {
        (true, 0) => None,
        (true, _) => Some(-value),
        _ => Some(value),
    }
}

/// How many bits tell so many things apart.
fn bits_for(count: usize) -> u32 {
    count.next_power_of_two().trailing_zeros()
}

/// How letters are set.
struct Setting {
    size: (usize, usize),
    letters: usize,
    /// The rows are so many lines high, as a power of two.
    row: u32,
    is_right: bool,
    is_bottom: bool,
    /// The rows run down.
    is_turned: bool,
    is_black: bool,
    how: Lay,
    apart: i64,
    correction: Option<Correction>,
}

impl Setting {
    fn set(&self, source: &mut Source, contexts: &mut [Context], letters: &[Rc<Bitmap>]) -> Result<Bitmap> {
        let mut picture = Bitmap::new(self.size.0, self.size.1)?;
        if self.is_black {
            picture.bytes.fill(0xFF);
        }
        let mut row = -(source.some(Number::Down)? << self.row);
        let (mut start, mut set) = (0, 0);
        while set < self.letters {
            row += source.some(Number::Down)? << self.row;
            start += source.some(Number::Start)?;
            let mut at = start;
            loop {
                let below = if self.row == 0 { 0 } else { source.below(self.row)? };
                let number = source.letter()?;
                let Some(letter) = letters.get(number) else { return damaged("a JBIG2 picture with a letter that is not there") };
                let mut letter = letter.clone();
                if let Some(correction) = &self.correction
                    && source.is_corrected()?
                {
                    let mut told = [0; 4];
                    for (value, what) in told.iter_mut().zip([Number::Wider, Number::Higher, Number::Right, Number::Lower]) {
                        *value = source.some(what)?;
                    }
                    let [wider, higher, right, lower] = told;
                    let grown = |size: usize, more: i64| usize::try_from(size as i64 + more).or_else(|_| ends_early());
                    let size = (grown(letter.width, wider)?, grown(letter.height, higher)?);
                    let moved = ((wider >> 1) + right, (higher >> 1) + lower);
                    letter = source.corrected(correction, contexts, size, (&letter, moved))?;
                }
                let (width, height) = (letter.width as i64, letter.height as i64);
                // A letter moves the next one on by its size, before or after it is set.
                let (length, is_before) = if self.is_turned { (height, self.is_bottom) } else { (width, self.is_right) };
                if is_before {
                    at += length - 1;
                }
                let (x, y) = if self.is_turned { (row + below, at) } else { (at, row + below) };
                let place = (if self.is_right { x - width + 1 } else { x }, if self.is_bottom { y - height + 1 } else { y });
                picture.lay(&letter, place, self.how);
                if !is_before {
                    at += length - 1;
                }
                set += 1;
                // The end of the row is told after the last letter too.
                match source.number(Number::Step)? {
                    Some(step) if set < self.letters => at += step + self.apart,
                    _ => break,
                }
            }
        }
        Ok(picture)
    }
}

impl Source<'_> {
    fn below(&mut self, row: u32) -> Result<i64> {
        match self {
            Self::Tables { bits, .. } => bits.take(row).map(i64::from),
            Self::Arithmetic { .. } => self.some(Number::Below),
        }
    }

    fn is_corrected(&mut self) -> Result<bool> {
        match self {
            Self::Tables { bits, .. } => Ok(bits.take(1)? == 1),
            Self::Arithmetic { .. } => Ok(self.some(Number::IsCorrected)? != 0),
        }
    }
}

/// What a part of the file leaves for later ones.
enum Kept {
    Letters { given: Vec<Rc<Bitmap>>, contexts: Option<(Vec<Context>, Vec<Context>)> },
    Patterns(Vec<Rc<Bitmap>>),
    Table(Rc<Table>),
    Picture(Bitmap),
}

struct Part<'a> {
    number: u32,
    kind: u8,
    needs: Vec<u32>,
    body: &'a [u8],
    /// The length was not known when it was written, so the number of lines stands at the end.
    is_open: bool,
}

/// The parts one after another; also says whether the last one breaks off.
fn parts(data: &[u8]) -> (Vec<Part<'_>>, bool) {
    let mut bits = Bits::new(data);
    let mut parts = Vec::new();
    while !bits.rest().is_empty() {
        match part(&mut bits) {
            Ok(part) => parts.push(part),
            Err(_) => return (parts, true),
        }
    }
    (parts, false)
}

fn part<'a>(bits: &mut Bits<'a>) -> Result<Part<'a>> {
    const MANY: u32 = 7;
    const OPEN: usize = 0xFFFF_FFFF;
    let number = bits.take(32)?;
    let flags = bits.byte()?;
    let mut count = bits.take(3)?;
    if count == MANY {
        count = bits.take(29)?;
        bits.skip((count as usize + 1).div_ceil(8))?;
    } else {
        bits.take(5)?;
    }
    let of_number = if number <= 1 << 8 {
        8
    } else if number <= 1 << 16 {
        16
    } else {
        32
    };
    let needs = (0..count).map(|_| bits.take(of_number)).collect::<Result<_>>()?;
    bits.take(if flags & 0x40 != 0 { 32 } else { 8 })?;
    let length = bits.size()?;
    let rest = bits.rest();
    let is_open = length == OPEN;
    let length = if is_open { open_length(rest)? } else { length.min(rest.len()) };
    let body = &rest[..length];
    bits.skip(length)?;
    Ok(Part { number, kind: (flags & 0x3F) as u8, needs, body, is_open })
}

/// Of dots whose length was not known: they end with a mark, and the number of lines follows.
fn open_length(rest: &[u8]) -> Result<usize> {
    const HEAD: usize = 18;
    let Some(flags) = rest.get(HEAD - 1) else { return ends_early() };
    let mark = if flags & 1 == 1 { [0, 0] } else { [0xFF, 0xAC] };
    let found = rest[HEAD..].windows(2).position(|pair| pair == mark);
    found.map(|at| HEAD + at + 6).filter(|length| *length <= rest.len()).map_or_else(ends_early, Ok)
}

/// Where a picture lies on the page.
struct Region {
    size: (usize, usize),
    place: (i64, i64),
    how: Lay,
}

impl Region {
    fn read(bits: &mut Bits) -> Result<Self> {
        let size = (bits.size()?, bits.size()?);
        let place = (bits.signed()?, bits.signed()?);
        Ok(Self { size, place, how: Lay::read(bits.byte()? & 7) })
    }
}

struct Page {
    picture: Bitmap,
    is_black: bool,
    /// The height was not known when it was written.
    grows: bool,
}

#[derive(Default)]
struct Reader {
    page: Option<Page>,
    kept: HashMap<u32, Kept>,
    is_cut: bool,
}

impl Reader {
    fn take(&mut self, part: &Part) -> Result<()> {
        const LETTERS: u8 = 0;
        const PATTERNS: u8 = 16;
        const PAGE: u8 = 48;
        const TABLE: u8 = 53;
        let mut bits = Bits::new(part.body);
        let made = match part.kind {
            LETTERS => self.letters(part, &mut bits)?,
            PATTERNS => patterns(&mut bits)?,
            TABLE => Kept::Table(Rc::new(Table::read(part.body)?)),
            PAGE => return self.begin_page(&mut bits),
            // Four kinds of pictures: each kept for later, or laid on the page with or without a loss.
            4..=7 | 20..=23 | 36..=39 | 40..=43 => {
                let mut region = Region::read(&mut bits)?;
                let picture = match part.kind {
                    4..=7 => self.text(part, &mut bits, &region)?,
                    20..=23 => self.halftone(part, &mut bits, &region)?,
                    36..=39 => self.dots(part, &mut bits, &mut region)?,
                    _ => self.correction(part, &mut bits, &region)?,
                };
                if !part.kind.is_multiple_of(4) {
                    return self.lay(&picture, &region);
                }
                Kept::Picture(picture)
            }
            // The end of a stripe, of the page or of the file, and notes.
            _ => return Ok(()),
        };
        self.kept.insert(part.number, made);
        Ok(())
    }

    fn begin_page(&mut self, bits: &mut Bits) -> Result<()> {
        const UNKNOWN: usize = 0xFFFF_FFFF;
        let (width, height) = (bits.size()?, bits.size()?);
        bits.skip(8)?;
        let is_black = bits.byte()? & 4 != 0;
        let grows = height == UNKNOWN;
        let mut picture = Bitmap::new(width, if grows { 0 } else { height })?;
        if is_black {
            picture.bytes.fill(0xFF);
        }
        self.page.get_or_insert(Page { picture, is_black, grows });
        Ok(())
    }

    fn lay(&mut self, picture: &Bitmap, region: &Region) -> Result<()> {
        let Some(page) = &mut self.page else { return damaged("a JBIG2 picture without a page") };
        let end = usize::try_from(region.place.1 + picture.height as i64).unwrap_or(0);
        if page.grows && end > page.picture.height {
            let mut larger = Bitmap::new(page.picture.width, end)?;
            if page.is_black {
                larger.bytes.fill(0xFF);
            }
            larger.lay(&page.picture, (0, 0), Lay::Replace);
            page.picture = larger;
        }
        page.picture.lay(picture, region.place, region.how);
        Ok(())
    }

    fn dots(&mut self, part: &Part, bits: &mut Bits, region: &mut Region) -> Result<Bitmap> {
        let flags = bits.byte()?;
        if part.is_open {
            let lines = part.body.last_chunk().map_or(0, |lines| u32::from_be_bytes(*lines));
            region.size.1 = region.size.1.min(lines as usize);
        }
        if flags & 1 == 1 {
            let (picture, is_cut, _) = as_fax(bits.rest(), region.size)?;
            self.is_cut |= is_cut;
            return Ok(picture);
        }
        if flags & 0x10 != 0 {
            return Err(Error::Unsupported("a JBIG2 picture with twelve free dots".into()));
        }
        let template = Template::read(bits, (flags >> 1 & 3) as usize)?;
        let mut coder = Arithmetic::new(bits.rest());
        let (picture, is_cut) = template.dots(&mut coder, &mut template.contexts(), region.size, flags & 8 != 0, None)?;
        self.is_cut |= is_cut;
        Ok(picture)
    }

    fn correction(&self, part: &Part, bits: &mut Bits, region: &Region) -> Result<Bitmap> {
        let flags = bits.byte()?;
        let how = Correction::read(bits, flags & 1 == 1)?;
        let earlier = part.needs.iter().find_map(|number| match self.kept.get(number) {
            Some(Kept::Picture(picture)) => Some(picture),
            _ => None,
        });
        // Without an earlier picture it corrects what lies on the page.
        let mut below = Bitmap::new(region.size.0, region.size.1)?;
        let earlier = match (earlier, &self.page) {
            (Some(earlier), _) => earlier,
            (None, Some(page)) => {
                below.lay(&page.picture, (-region.place.0, -region.place.1), Lay::Replace);
                &below
            }
            _ => return damaged("a JBIG2 picture that corrects nothing"),
        };
        let mut coder = Arithmetic::new(bits.rest());
        how.correct(&mut coder, &mut Correction::contexts(), region.size, (earlier, (0, 0)), flags & 2 != 0)
    }

    /// The letters that earlier parts give this one, and the tables it brings along.
    fn needed(&self, part: &Part) -> (Vec<Rc<Bitmap>>, impl Iterator<Item = Rc<Table>>) {
        let kept: Vec<_> = part.needs.iter().filter_map(|number| self.kept.get(number)).collect();
        let letters = kept.iter().filter_map(|kept| if let Kept::Letters { given, .. } = kept { Some(given) } else { None });
        let letters = letters.flatten().cloned().collect();
        let tables: Vec<_> =
            kept.iter().filter_map(|kept| if let Kept::Table(table) = kept { Some(table.clone()) } else { None }).collect();
        (letters, tables.into_iter())
    }

    fn text(&self, part: &Part, bits: &mut Bits, region: &Region) -> Result<Bitmap> {
        use Number::{Down, Higher, Lower, Right, Size, Start, Step, Wider};
        /// The entry for a table that comes with the file.
        const OWN: u32 = 3;
        let flags = bits.take(16)?;
        let has_tables = flags & 1 == 1;
        let chosen = if has_tables { bits.take(16)? } else { 0 };
        let corrects = flags & 2 != 0;
        let correction = corrects.then(|| Correction::read(bits, flags >> 15 == 1)).transpose()?;
        let corner = flags >> 4 & 3;
        let setting = Setting {
            size: region.size,
            letters: bits.size()?,
            row: flags >> 2 & 3,
            is_right: corner >= 2,
            is_bottom: corner % 2 == 0,
            is_turned: flags & 0x40 != 0,
            how: Lay::read(flags >> 7 & 3),
            is_black: flags & 0x200 != 0,
            // Five bits with a sign.
            apart: i64::from(((flags >> 10 & 0x1F) as i32) << 27 >> 27),
            correction,
        };
        let (letters, mut own) = self.needed(part);
        let mut source = if has_tables {
            let mut tables = [const { None }; NUMBERS];
            let kinds: [(Number, u32, &[usize]); 8] = [
                (Start, 0, &[6, 7]),
                (Step, 2, &[8, 9, 10]),
                (Down, 4, &[11, 12, 13]),
                (Wider, 6, &[14, 15]),
                (Higher, 8, &[14, 15]),
                (Right, 10, &[14, 15]),
                (Lower, 12, &[14, 15]),
                (Size, 14, &[1]),
            ];
            for (what, at, usual) in kinds {
                let choice = if matches!(what, Size) { (chosen >> at & 1) * OWN } else { chosen >> at & 3 };
                tables[what as usize] = table(choice, usual, &mut own)?;
            }
            let codes = codes_of_letters(bits, letters.len())?;
            bits.rest();
            Source::Tables { bits: Bits { data: bits.data, at: bits.at }, tables, letters: codes }
        } else {
            Source::arithmetic(bits.rest(), bits_for(letters.len()))
        };
        setting.set(&mut source, &mut Correction::contexts(), &letters)
    }

    fn letters(&self, part: &Part, bits: &mut Bits) -> Result<Kept> {
        use Number::{Down, Height, Higher, Lower, Parts, Right, Run, Size, Start, Step, Together, Wider, Width};
        const OWN: u32 = 3;
        let flags = bits.take(16)?;
        let (has_tables, has_parts) = (flags & 1 == 1, flags & 2 != 0);
        let template = (flags >> 10 & 3) as usize;
        let template = if has_tables { Template::usual(template, (3, -1)) } else { Template::read(bits, template)? };
        let correction = if has_parts { Some(Correction::read(bits, flags & 0x1000 != 0)?) } else { None };
        let (given, new) = (bits.size()?, bits.size()?);
        let (mut letters, mut own) = self.needed(part);
        let known = letters.len();
        let all = known.saturating_add(new);
        let of_letter = bits_for(all.min(1 << 30));
        let mut source = if has_tables {
            let mut tables = [const { None }; NUMBERS];
            let choice = |at: u32, count: u32| if count == 2 { flags >> at & 3 } else { (flags >> at & 1) * OWN };
            for (what, choice, usual) in [
                (Height, choice(2, 2), &[4, 5][..]),
                (Width, choice(4, 2), &[2, 3]),
                (Together, choice(6, 1), &[1]),
                (Parts, choice(7, 1), &[1]),
                (Run, 0, &[1]),
                (Start, 0, &[6]),
                (Step, 0, &[8]),
                (Down, 0, &[11]),
                (Wider, 0, &[15]),
                (Higher, 0, &[15]),
                (Right, 0, &[15]),
                (Lower, 0, &[15]),
                (Size, 0, &[1]),
            ] {
                tables[what as usize] = table(choice, usual, &mut own)?;
            }
            // Only letters made of others are told by their numbers, all with codes of the same length.
            let codes = if has_parts && all < 1 << 24 { Codes::new(&vec![of_letter.max(1); all]) } else { Codes::new(&[]) };
            bits.rest();
            Source::Tables { bits: Bits { data: bits.data, at: bits.at }, tables, letters: codes }
        } else {
            Source::arithmetic(bits.rest(), of_letter.min(24))
        };

        let before = part.needs.iter().rev().find_map(|number| match self.kept.get(number) {
            Some(Kept::Letters { contexts, .. }) => contexts.clone(),
            _ => None,
        });
        let goes_on = flags & 0x100 != 0;
        let (mut contexts, mut of_corrections) =
            before.filter(|_| goes_on).unwrap_or_else(|| (template.contexts(), Correction::contexts()));
        if contexts.len() != template.contexts().len() {
            return damaged("a JBIG2 picture that goes on from another kind");
        }

        let mut height = 0;
        while letters.len() < all {
            height += source.some(Height)?;
            let high = usize::try_from(height).or_else(|_| ends_early())?;
            let (mut width, mut widths) = (0, Vec::new());
            while let Some(wider) = source.number(Width)? {
                width += wider;
                if letters.len() + widths.len() >= all {
                    return damaged("a JBIG2 picture with more letters than it says");
                }
                let size = (usize::try_from(width).or_else(|_| ends_early())?, high);
                let letter = match (&correction, &mut source) {
                    (Some(correction), source) => made_of(source, correction, &mut of_corrections, &letters, size)?,
                    (None, Source::Arithmetic { coder, .. }) => {
                        let (letter, is_cut) = template.dots(coder, &mut contexts, size, false, None)?;
                        if is_cut {
                            return ends_early();
                        }
                        Rc::new(letter)
                    }
                    (None, Source::Tables { .. }) => {
                        widths.push(size.0);
                        continue;
                    }
                };
                letters.push(letter);
            }
            if !widths.is_empty() {
                let bytes = source.some(Together)?;
                let Source::Tables { bits, .. } = &mut source else { return ends_early() };
                let together = letters_of_a_height(bits, bytes as usize, (widths.iter().sum(), high))?;
                let mut from = 0;
                for width in widths {
                    letters.push(Rc::new(together.part(from, width)?));
                    from += width;
                }
            }
        }

        let mut chosen = Vec::new();
        let (mut at, mut is_given) = (0, false);
        while at < letters.len() {
            let run = usize::try_from(source.some(Run)?).ok().filter(|run| *run <= letters.len() - at);
            let Some(run) = run else { return damaged("a JBIG2 picture that gives on letters it does not have") };
            if is_given {
                chosen.extend_from_slice(&letters[at..at + run]);
            }
            at += run;
            is_given = !is_given;
        }
        if chosen.len() != given {
            return damaged("a JBIG2 picture that gives on other letters than it says");
        }
        Ok(Kept::Letters { given: chosen, contexts: (flags & 0x200 != 0).then_some((contexts, of_corrections)) })
    }

    fn halftone(&mut self, part: &Part, bits: &mut Bits, region: &Region) -> Result<Bitmap> {
        const MOST_CELLS: usize = 1 << 28;
        let patterns = part.needs.iter().find_map(|number| match self.kept.get(number) {
            Some(Kept::Patterns(patterns)) => Some(patterns),
            _ => None,
        });
        let Some((patterns, first)) = patterns.and_then(|patterns| Some((patterns, patterns.first()?))) else {
            return damaged("a JBIG2 picture without its patterns");
        };
        let flags = bits.byte()?;
        let (across, down) = (bits.size()?, bits.size()?);
        let (left, top) = (bits.signed()?, bits.signed()?);
        let (right, below) = (i64::from(bits.take(16)?), i64::from(bits.take(16)?));
        if across.checked_mul(down).is_none_or(|cells| cells > MOST_CELLS) {
            return damaged("a JBIG2 picture of an impossible size");
        }
        let place = |x: usize, y: usize| {
            let (x, y) = (x as i64, y as i64);
            ((left + y * below + x * right) >> 8, (top + y * right - x * below) >> 8)
        };
        let mut skip = None;
        if flags & 8 != 0 {
            let mut unseen = Bitmap::new(across, down)?;
            for y in 0..down {
                for x in 0..across {
                    let (at, line) = place(x, y);
                    let is_seen = at + first.width as i64 > 0
                        && at < region.size.0 as i64
                        && line + first.height as i64 > 0
                        && line < region.size.1 as i64;
                    if !is_seen {
                        unseen.blacken(x, y);
                    }
                }
            }
            skip = Some(unseen);
        }

        let number = (flags >> 1 & 3) as usize;
        let template = Template::usual(number, (if number <= 1 { 3 } else { 2 }, -1));
        let mut contexts = template.contexts();
        let mut rest = bits.rest();
        let mut coder = Arithmetic::new(rest);
        // The numbers of the patterns come as a picture for each bit, the highest first; each tells how it differs from the last.
        let mut numbers = vec![0_u32; across * down];
        for _ in 0..bits_for(patterns.len()) {
            let (plane, is_cut) = if flags & 1 == 1 {
                let (plane, is_cut, used) = as_fax(rest, (across, down))?;
                rest = &rest[used..];
                (plane, is_cut)
            } else {
                template.dots(&mut coder, &mut contexts, (across, down), false, skip.as_ref())?
            };
            self.is_cut |= is_cut;
            for (index, number) in numbers.iter_mut().enumerate() {
                let bit = plane.dot((index % across) as i64, (index / across) as i64) as u32;
                *number = *number << 1 | (*number & 1 ^ bit);
            }
        }
        let mut picture = Bitmap::new(region.size.0, region.size.1)?;
        if flags & 0x80 != 0 {
            picture.bytes.fill(0xFF);
        }
        for (index, number) in numbers.into_iter().enumerate() {
            let pattern = &patterns[(number as usize).min(patterns.len() - 1)];
            picture.lay(pattern, place(index % across, index / across), Lay::read(flags >> 4 & 7));
        }
        Ok(picture)
    }
}

fn table(choice: u32, usual: &[usize], own: &mut impl Iterator<Item = Rc<Table>>) -> Result<Option<Rc<Table>>> {
    match usual.get(choice as usize) {
        Some(number) => Ok(Some(Rc::new(Table::known(*number)))),
        None => own.next().map_or_else(|| damaged("a JBIG2 picture without the table it names"), |table| Ok(Some(table))),
    }
}

/// The lengths of the codes for the letters are themselves told by codes.
fn codes_of_letters(bits: &mut Bits, letters: usize) -> Result<Codes> {
    let lengths = (0..35).map(|_| bits.take(4)).collect::<Result<Vec<_>>>()?;
    let runs = Codes::new(&lengths);
    let mut lengths: Vec<u32> = Vec::new();
    while lengths.len() < letters {
        let (length, count) = match runs.take(bits)? {
            32 => match lengths.last() {
                Some(last) => (*last, bits.take(2)? + 3),
                None => return damaged("a JBIG2 picture that repeats nothing"),
            },
            33 => (0, bits.take(3)? + 3),
            34 => (0, bits.take(7)? + 11),
            length => (length as u32, 1),
        };
        lengths.extend((0..count).map(|_| length));
    }
    lengths.truncate(letters);
    Ok(Codes::new(&lengths))
}

/// A letter made of others: a single one with corrections, or several set beside each other.
fn made_of(
    source: &mut Source,
    correction: &Correction,
    contexts: &mut [Context],
    letters: &[Rc<Bitmap>],
    size: (usize, usize),
) -> Result<Rc<Bitmap>> {
    let parts = source.some(Number::Parts)?;
    if parts == 1 {
        let number = source.letter()?;
        let moved = (source.some(Number::Right)?, source.some(Number::Lower)?);
        let Some(letter) = letters.get(number) else { return damaged("a JBIG2 picture with a letter that is not there") };
        return source.corrected(correction, contexts, size, (letter, moved));
    }
    let setting = Setting {
        size,
        letters: usize::try_from(parts).or_else(|_| ends_early())?,
        row: 0,
        is_right: false,
        is_bottom: false,
        is_turned: false,
        is_black: false,
        how: Lay::Or,
        apart: 0,
        correction: Some(Correction { is_short: correction.is_short, free: correction.free }),
    };
    setting.set(source, contexts, letters).map(Rc::new)
}

/// All letters of one height beside each other, as a fax or, when they have no bytes, as they are.
fn letters_of_a_height(bits: &mut Bits, bytes: usize, (width, height): (usize, usize)) -> Result<Bitmap> {
    let rest = bits.rest();
    if bytes > 0 {
        let Some(own) = rest.get(..bytes) else { return ends_early() };
        let (picture, is_cut, _) = as_fax(own, (width, height))?;
        bits.skip(bytes)?;
        return if is_cut { ends_early() } else { Ok(picture) };
    }
    let mut picture = Bitmap::new(width, height)?;
    let size = picture.bytes.len();
    bits.skip(size)?;
    picture.bytes.copy_from_slice(&rest[..size]);
    Ok(picture)
}

fn patterns(bits: &mut Bits) -> Result<Kept> {
    const MOST: usize = 1 << 20;
    let flags = bits.byte()?;
    let (width, height) = (bits.byte()? as usize, bits.byte()? as usize);
    let count = bits.size()?.saturating_add(1);
    if width == 0 || height == 0 || count > MOST {
        return damaged("a JBIG2 picture with patterns that cannot be");
    }
    let size = (count * width, height);
    let (all, is_cut) = if flags & 1 == 1 {
        let (all, is_cut, _) = as_fax(bits.rest(), size)?;
        (all, is_cut)
    } else {
        let template = Template::usual((flags >> 1 & 3) as usize, (-(width as i64), 0));
        template.dots(&mut Arithmetic::new(bits.rest()), &mut template.contexts(), size, false, None)?
    };
    if is_cut {
        return ends_early();
    }
    Ok(Kept::Patterns((0..count).map(|index| all.part(index * width, width).map(Rc::new)).collect::<Result<_>>()?))
}

/// Also says whether it breaks off, and how many bytes it took.
fn as_fax(data: &[u8], (width, height): (usize, usize)) -> Result<(Bitmap, bool, usize)> {
    let mut picture = Bitmap::new(width, height)?;
    if picture.bytes.is_empty() {
        return Ok((picture, false, 0));
    }
    let (bytes, is_cut, used) = fax::lines_from_above(data, (width, height))?;
    picture.bytes = bytes;
    Ok((picture, is_cut, used))
}

/// The dots of a picture of this size with one bit for each, black being 0 as a PDF has it, and whether something is missing. `shared`
/// is what several pictures of the file have in common.
pub fn decode(data: &[u8], shared: &[u8], (width, height): (usize, usize)) -> Result<(Vec<u8>, bool)> {
    let mut reader = Reader::default();
    let mut unread: Option<Error> = None;
    for data in [shared, data] {
        let (parts, is_cut) = parts(data);
        reader.is_cut |= is_cut;
        for part in parts {
            match reader.take(&part) {
                Ok(()) => (),
                Err(error @ Error::Unsupported(_)) => return Err(error),
                // The others may still be there.
                Err(error) => unread = Some(error),
            }
        }
    }
    let Some(page) = reader.page else { return damaged("a JBIG2 picture without a page") };
    let is_cut = reader.is_cut || unread.is_some();
    if let Some(error) = unread.filter(|_| page.picture.bytes.iter().all(|byte| *byte == 0)) {
        return Err(error);
    }
    let mut picture = Bitmap::new(width, height)?;
    picture.lay(&page.picture, (0, 0), Lay::Replace);
    picture.bytes.iter_mut().for_each(|byte| *byte = !*byte);
    Ok((picture.bytes, is_cut))
}

#[cfg(test)]
mod tests {
    use super::super::jbig2_write::pack;
    use super::*;

    #[test]
    fn the_known_tables_have_a_code_for_every_number() {
        for number in 1..=KNOWN.len() {
            let lines = known(number);
            let used: u64 = lines.iter().filter(|(length, _)| *length > 0).map(|(length, _)| 1 << (32 - length)).sum();
            assert_eq!(used, 1 << 32, "table {number}");
        }
        assert_eq!(known(1)[2..4], [(3, Meaning::From(272, 16)), (0, Meaning::Down(-1))]);
        assert_eq!(known(8)[19], (9, Meaning::From(1670, 32)));
        assert_eq!(known(10)[19], (8, Meaning::From(4166, 32)));
    }

    #[test]
    fn what_was_packed_comes_back() {
        for width in 1..40 {
            let wide = usize::div_ceil(width, 8);
            let lines: Vec<u8> = (0..wide * 30).map(|at| ((at * at * 31) >> 3) as u8 ^ 0x5A).collect();
            let (made, is_cut) = decode(&pack(width, 30, &lines), &[], (width, 30)).unwrap();
            let seen = |line: &[u8], x: usize| line[x / 8] >> (7 - x % 8) & 1;
            let is_same = |(one, other): (&[u8], &[u8])| (0..width).all(|x| seen(one, x) != seen(other, x));
            assert!(!is_cut && lines.chunks(wide).zip(made.chunks(wide)).all(is_same), "{width}");
        }
    }

    #[test]
    fn letters_that_come_again_are_kept_once() {
        const WIDE: usize = 100;
        let mut lines = vec![0; WIDE * 600];
        let mut chance = 7_u32;
        let mut next = || {
            chance = chance.wrapping_mul(1_103_515_245).wrapping_add(12345);
            chance >> 16
        };
        // Every line of a letter begins at its left edge, so that its dots hang together.
        let letters: Vec<[u8; 14]> = (0..9).map(|_| [0xFF_u8; 14].map(|full| full << (1 + next() % 7))).collect();
        for (row, column) in (0..30).flat_map(|row| (0..WIDE).map(move |column| (row, column))) {
            for (y, byte) in letters[next() as usize % 9].iter().enumerate() {
                lines[(row * 20 + y) * WIDE + column] = *byte;
            }
        }
        // One that is there only once, and dots beside the picture.
        lines[599 * WIDE + 3] = 0b0110_1000;
        lines[599 * WIDE + 99] = 0b0000_0111;
        let packed = pack(795, 600, &lines);
        assert!(packed.len() < 2000, "{}", packed.len());
        let (made, is_cut) = decode(&packed, &[], (795, 600)).unwrap();
        let is_same = |(place, (one, other)): (usize, (&u8, &u8))| {
            (one ^ !other) & if place % WIDE == 99 { 0b1110_0000 } else { 0xFF } == 0
        };
        assert!(!is_cut && made.iter().zip(&lines).enumerate().all(is_same));
    }

    #[test]
    fn a_letter_is_laid_where_it_belongs() {
        let mut letter = Bitmap::new(11, 2).unwrap();
        letter.bytes.fill(0xFF);
        for x in -12..30 {
            let mut page = Bitmap::new(21, 4).unwrap();
            page.lay(&letter, (x, 1), Lay::Xor);
            for (y, at) in (0..4).flat_map(|y| (0..21).map(move |at| (y, at))) {
                assert_eq!(page.dot(at, y) == 1, (1..3).contains(&y) && (x..x + 11).contains(&at), "{x}: {at} {y}");
            }
        }
    }
}
