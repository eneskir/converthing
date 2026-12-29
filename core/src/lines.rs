//! The dots of a picture, line by line, packed as small as they get without a loss: with a table of the colours where there are
//! few, and each part prepared in the way that packs best. A PNG holds them, and a PDF does.

use std::collections::HashMap;
use std::io::Write;

use flate2::Compression;
use flate2::write::DeflateEncoder;

use crate::deflate;
use crate::hands::beside;
use crate::pdf::black_and_white;

pub const GREY: u8 = 0;
pub const COLOURS: u8 = 2;
pub const TABLE: u8 = 3;
pub const CLEAR_GREY: u8 = 4;
pub const CLEAR_COLOURS: u8 = 6;

pub const BLACK_AND_WHITE: [[u8; 4]; 2] = [[0, 0, 0, 255], [255; 4]];

/// The lines of a picture as a PNG keeps them, before they are prepared.
pub struct Lines {
    pub colours: u8,
    /// Of each value.
    pub bits: usize,
    /// Bytes of a line, and back to the dot on the left.
    pub wide: usize,
    pub step: usize,
    pub bytes: Vec<u8>,
    /// Red, green, blue and how much can be seen of each.
    pub table: Vec<[u8; 4]>,
}

/// Packed as a PDF holds it: as JBIG2, or in lines as in a PNG.
pub struct InPdf {
    /// Of each value.
    pub bits: usize,
    pub is_jbig2: bool,
    pub data: Vec<u8>,
}

impl Lines {
    /// Dots of any colours, a byte for each value.
    pub fn of_values(width: usize, step: usize, bytes: Vec<u8>) -> Self {
        let colours = if step == 3 { COLOURS } else { GREY };
        Self { colours, bits: 8, wide: width * step, step, bytes, table: Vec::new() }
    }

    /// With a table of the two, if there is nothing between black and white.
    pub fn black_or_white(self, width: usize) -> Self {
        let is_grey = self.colours == GREY && self.bits == 8 && self.step == 1;
        if is_grey && self.bytes.iter().all(|&light| matches!(light, 0 | 255)) {
            return self.with_table(width, BLACK_AND_WHITE.to_vec(), false, false);
        }
        self
    }

    /// With a single bit whichever is smaller: what a program drew may repeat itself, and what was scanned never does.
    pub fn in_a_pdf(self, width: usize, height: usize) -> InPdf {
        let bits = self.bits;
        let dark = (bits == 1).then(|| self.bytes.iter().map(|byte| !byte).collect::<Vec<u8>>());
        let as_jbig2 = dark.map(|dark| black_and_white(width, height, &dark));
        let data = self.packed();
        match as_jbig2.filter(|as_jbig2| as_jbig2.len() < data.len()) {
            Some(data) => InPdf { bits, is_jbig2: true, data },
            None => InPdf { bits, is_jbig2: false, data },
        }
    }

    pub fn can_be_clear(&self) -> bool {
        matches!(self.colours, CLEAR_GREY | CLEAR_COLOURS)
    }

    /// The same dots without what they do not need.
    pub fn simpler(self, width: usize, is_labelled: bool) -> Self {
        /// So many colours are smaller as a table even if all of them are grey.
        const FEW: usize = 16;
        if self.bits < 8 {
            return self;
        }
        let size = self.bits / 8;
        let has_colours = matches!(self.colours, COLOURS | CLEAR_COLOURS);
        let can_be_clear = self.can_be_clear();
        let dots = || self.bytes.chunks_exact(self.step);
        let is_clear = can_be_clear && dots().any(|dot| dot[self.step - size..].iter().any(|&seen| seen < 255));
        let is_grey = |dot: &[u8]| dot[..size] == dot[size..2 * size] && dot[..size] == dot[2 * size..3 * size];
        let is_coloured = has_colours && dots().any(|dot| !is_grey(dot));
        let table = if size == 1 { self.table_of(has_colours, can_be_clear) } else { None };
        if let Some(table) = table.filter(|table| is_coloured || is_clear || table.len() <= FEW) {
            return self.with_table(width, table, has_colours, can_be_clear);
        }
        let keeps_colours = has_colours && (is_coloured || is_labelled);
        if keeps_colours == has_colours && is_clear == can_be_clear {
            return self;
        }
        let shown = if keeps_colours { 3 * size } else { size };
        let seen = if is_clear { self.step - size } else { self.step };
        let step = shown + self.step - seen;
        let bytes = dots().flat_map(|dot| dot[..shown].iter().chain(&dot[seen..])).copied().collect();
        let colours = match (keeps_colours, is_clear) {
            (true, true) => CLEAR_COLOURS,
            (true, false) => COLOURS,
            (false, true) => CLEAR_GREY,
            (false, false) => GREY,
        };
        Self { colours, bits: self.bits, wide: width * step, step, bytes, table: Vec::new() }
    }

    /// All its colours if a table can hold them, the clear ones first.
    pub fn table_of(&self, has_colours: bool, can_be_clear: bool) -> Option<Vec<[u8; 4]>> {
        const MOST: usize = 256;
        let mut table = HashMap::new();
        let mut last = None;
        for dot in self.bytes.chunks_exact(self.step) {
            if last == Some(dot) {
                continue;
            }
            last = Some(dot);
            table.insert(full(dot, has_colours, can_be_clear), ());
            if table.len() > MOST {
                return None;
            }
        }
        let mut table: Vec<_> = table.into_keys().collect();
        table.sort_unstable_by_key(|&[red, green, blue, seen]| {
            (seen, 299 * u32::from(red) + 587 * u32::from(green) + 114 * u32::from(blue), red, green)
        });
        Some(table)
    }

    pub fn with_table(&self, width: usize, table: Vec<[u8; 4]>, has_colours: bool, can_be_clear: bool) -> Self {
        let bits = match table.len() {
            0..=2 => 1,
            3..=4 => 2,
            5..=16 => 4,
            _ => 8,
        };
        let places: HashMap<_, _> = table.iter().zip(0..=u8::MAX).map(|(colour, place)| (*colour, place)).collect();
        let mut last = ([0; 4], None);
        let mut bytes = Vec::with_capacity((width * bits).div_ceil(8) * (self.bytes.len() / self.wide));
        for line in self.bytes.chunks_exact(self.wide) {
            for dots in line.chunks(self.step * 8 / bits) {
                let mut byte = 0;
                for (dot, at) in dots.chunks_exact(self.step).zip(1..) {
                    let colour = full(dot, has_colours, can_be_clear);
                    let place = match last {
                        (same, Some(place)) if same == colour => place,
                        _ => places[&colour],
                    };
                    last = (colour, Some(place));
                    byte |= place << (8 - bits * at);
                }
                bytes.push(byte);
            }
        }
        Self { colours: TABLE, bits, wide: (width * bits).div_ceil(8), step: 1, bytes, table }
    }

    /// Prepared and packed, in parts beside each other.
    pub fn packed(self) -> Vec<u8> {
        /// Bytes of a part.
        const PART: usize = 1 << 20;
        let is_large = self.bytes.len() >= deflate::LARGE;
        let count = self.bytes.len() / self.wide;
        let share = (PART / self.wide).max(1);
        let prepared = beside(count.div_ceil(share), |number| {
            let (from, to) = (number * share, ((number + 1) * share).min(count));
            let tried = if is_large { self.tried(from, to) } else { vec![(from, to)] };
            let weigh = |&way: &Way| tried.iter().map(|&(from, to)| quickly(&self.prepared(from, to, way))).sum::<usize>();
            let way = Way::ALL.into_iter().min_by_key(weigh).unwrap_or(Way::Plain);
            self.prepared(from, to, way)
        });
        drop(self);
        let lines = prepared.concat();
        drop(prepared);
        deflate::zlib(&lines)
    }

    /// The lines that tell which way is best for all of these: some near the beginning and some near the end.
    fn tried(&self, from: usize, to: usize) -> Vec<(usize, usize)> {
        const TRIED: usize = 160 << 10;
        let some = (TRIED / self.wide).max(1);
        let spare = (to - from).saturating_sub(2 * some);
        let two = [(from + spare / 4, from + spare / 4 + some), (to - spare / 4 - some, to - spare / 4)];
        if spare == 0 { vec![(from, to)] } else { two.into() }
    }

    /// Some of the lines, each told as the difference to what is beside it if that is the better way.
    fn prepared(&self, from: usize, to: usize, way: Way) -> Vec<u8> {
        let mut prepared = Vec::with_capacity((to - from) * (self.wide + 1));
        let none = vec![0; self.wide];
        let mut tries: [Vec<u8>; 5] = Default::default();
        for number in from..to {
            let line = &self.bytes[number * self.wide..][..self.wide];
            let above = if number == 0 { &none } else { &self.bytes[(number - 1) * self.wide..][..self.wide] };
            if matches!(way, Way::Plain) {
                prepared.push(0);
                prepared.extend_from_slice(line);
                continue;
            }
            if let Way::Always(kind) = way {
                prepared.push(kind as u8);
                differences(kind, line, above, self.step, &mut tries[0]);
                prepared.extend_from_slice(&tries[0]);
                continue;
            }
            for (kind, told) in tries.iter_mut().enumerate() {
                differences(kind, line, above, self.step, told);
            }
            let costs = tries.each_ref().map(|told| way.cost(told));
            let best = (0..tries.len()).min_by(|&one, &other| costs[one].total_cmp(&costs[other])).unwrap_or(0);
            prepared.push(best as u8);
            prepared.extend_from_slice(&tries[best]);
        }
        prepared
    }
}

/// Red, green, blue and how much of it can be seen.
pub fn full(dot: &[u8], has_colours: bool, can_be_clear: bool) -> [u8; 4] {
    let [red, green, blue] = if has_colours { [dot[0], dot[1], dot[2]] } else { [dot[0]; 3] };
    [red, green, blue, if can_be_clear { dot[dot.len() - 1] } else { 255 }]
}

/// How it is chosen what a line is told as.
#[derive(Clone, Copy)]
enum Way {
    /// Always as it is, which is best where the same shapes come back.
    Plain,
    /// With the smallest differences.
    Smallest,
    /// With the differences that take the fewest bits.
    Plainest,
    /// Always this of the five.
    Always(usize),
}

impl Way {
    const ALL: [Self; 7] =
        [Self::Plain, Self::Smallest, Self::Plainest, Self::Always(1), Self::Always(2), Self::Always(3), Self::Always(4)];

    fn cost(self, told: &[u8]) -> f32 {
        if let Self::Smallest = self {
            return told.iter().map(|&byte| u32::from(byte.cast_signed().unsigned_abs())).sum::<u32>() as f32;
        }
        let mut counts = [0_u32; 256];
        for &byte in told {
            counts[usize::from(byte)] += 1;
        }
        let all = told.len() as f32;
        counts.iter().filter(|&&count| count > 0).map(|&count| count as f32 * (all / count as f32).log2()).sum()
    }
}

/// The five kinds that a PNG knows: as it is, to the left, to above, to the middle of both, to the likeliest of three.
fn differences(kind: usize, line: &[u8], above: &[u8], step: usize, told: &mut Vec<u8>) {
    told.clear();
    let step = step.min(line.len());
    let (first, rest) = line.split_at(step);
    let around = rest.iter().zip(line).zip(above[step..].iter().zip(above));
    let half = |one: u8, other: u8| u8::midpoint(one, other);
    match kind {
        0 => told.extend_from_slice(line),
        1 => {
            told.extend_from_slice(first);
            told.extend(rest.iter().zip(line).map(|(byte, left)| byte.wrapping_sub(*left)));
        }
        2 => told.extend(line.iter().zip(above).map(|(byte, above)| byte.wrapping_sub(*above))),
        3 => {
            told.extend(first.iter().zip(above).map(|(byte, above)| byte.wrapping_sub(above / 2)));
            told.extend(around.map(|((byte, left), (above, _))| byte.wrapping_sub(half(*left, *above))));
        }
        _ => {
            told.extend(first.iter().zip(above).map(|(byte, above)| byte.wrapping_sub(*above)));
            told.extend(around.map(|((byte, left), (above, across))| byte.wrapping_sub(likeliest(*left, *above, *across))));
        }
    }
}

pub fn likeliest(left: u8, above: u8, across: u8) -> u8 {
    let [one, other, corner] = [left, above, across].map(i16::from);
    let (far_left, far_above, far_across) = ((other - corner).abs(), (one - corner).abs(), (one + other - 2 * corner).abs());
    if far_left <= far_above && far_left <= far_across {
        left
    } else if far_above <= far_across {
        above
    } else {
        across
    }
}

/// How many bytes it is packed, near enough to compare.
fn quickly(bytes: &[u8]) -> usize {
    let mut packer = DeflateEncoder::new(Vec::new(), Compression::default());
    let packed = packer.write_all(bytes).and_then(|()| packer.finish());
    packed.map_or(usize::MAX, |packed| packed.len())
}
