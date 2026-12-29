//! Writes a JPG so that it takes as few bytes as it can for how good it looks. Every value is weighed: how many bits it
//! costs against how far the picture gets from what it was.

use std::array;
use std::cmp::Reverse;
use std::f32::consts::PI;
use std::iter;
use std::sync::LazyLock;

use super::dots::{Dots, light_and_colours};
use super::halves::{self, Halves};
use crate::hands::beside;

/// From here on the colours are as sharp as the light. Below, half their size with finer steps looks better for its bytes
/// (measured: a sixth less for the same light, and the same for the same colours).
const SHARP: u32 = 84;
/// How many bits a fault as large as a step is worth, and how strong the waves are among which it counts half.
const WORTH: f32 = 19.0;
const BUSY: f32 = 5000.0;

const SIDE: usize = 8;
const SIZE: usize = SIDE * SIDE;

/// Where each value of a block stands, from the slowest wave to the fastest.
const ORDER: [usize; SIZE] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42,
    49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// The steps of the standard (ITU T.81, K.1), for the light and for the colours.
const TABLES: [[u16; SIZE]; 2] = [
    [
        16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29, 51, 87,
        80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113, 92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92,
        95, 98, 112, 100, 103, 99,
    ],
    [
        17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99, 47, 66, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99,
    ],
];

fn steps(table: usize, quality: u32) -> [u16; SIZE] {
    let quality = quality.clamp(1, 100);
    let scale = if quality < 50 { 5000 / quality } else { 200 - 2 * quality };
    TABLES[table].map(|step| ((u32::from(step) * scale + 50) / 100).clamp(1, 255) as u16)
}

/// One of light and colours.
struct Part {
    /// Blocks of it beside and above each other in one unit.
    across: usize,
    down: usize,
    steps: [f32; SIZE],
    /// Of its codes.
    codes: usize,
}

/// What a row of units became.
struct Row {
    /// The first value of each block.
    levels: Vec<i16>,
    /// How many tokens each block has.
    lengths: Vec<u8>,
    tokens: Vec<Token>,
}

/// So many zeros and then a value: what is coded, and the bits of the value as they are.
#[derive(Clone, Copy)]
struct Token {
    symbol: u8,
    bits: u16,
}

/// In place of the zeros at the end.
const NOTHING_MORE: u8 = 0;
const SIXTEEN_ZEROS: u8 = 0xF0;

/// How many bits each symbol takes.
type Costs = [f32; 256];

/// `quality` goes from 1 to 100, as every program counts it. Nothing if no JPG can be so large.
pub fn write(dots: Dots, quality: u32) -> Option<Vec<u8>> {
    written(dots, quality, true)
}

/// The same for dots that are not of red, green and blue, such as printing inks: each value by itself.
pub fn write_each(dots: Dots, quality: u32) -> Option<Vec<u8>> {
    written(dots, quality, false)
}

fn written(dots: Dots, quality: u32, is_mixed: bool) -> Option<Vec<u8>> {
    let is_sharp = quality >= SHARP || !is_mixed;
    let is_grey = dots.depth == 1;
    if [dots.width, dots.height].into_iter().any(|side| side == 0 || side > usize::from(u16::MAX)) {
        return None;
    }
    let steps = [steps(0, quality), steps(usize::from(is_sharp), quality)];
    let fold = if is_sharp || is_grey { 1 } else { 2 };
    let mut parts = vec![Part { across: fold, down: fold, steps: steps[0].map(f32::from), codes: 0 }];
    if !is_grey {
        let (more, table) = if is_mixed { (2, 1) } else { (dots.depth - 1, 0) };
        parts.extend((0..more).map(|_| Part { across: 1, down: 1, steps: steps[table].map(f32::from), codes: table }));
    }
    let unit = SIDE * fold;
    let (across, down) = (dots.width.div_ceil(unit), dots.height.div_ceil(unit));
    let halves = (fold == 2).then(|| halves::of(dots));
    let row = |number: usize, costs: &[Costs; 2]| {
        let planes = match &halves {
            Some(halves) => halves_of_row(halves, across, number),
            None => planes_of_row(dots, parts.len(), across, number, is_mixed),
        };
        row_of(&planes, &parts, across, costs)
    };

    // Some of the rows tell what the codes will be like.
    const SAMPLES: usize = 24;
    const ROUNDS: usize = 2;
    let mut costs = [[6.0; 256]; 2];
    for _ in 0..ROUNDS {
        let some: Vec<_> = (0..down).step_by(down.div_ceil(SAMPLES)).collect();
        let rows = beside(some.len(), |at| row(some[at], &costs));
        let counts = count(&rows, &parts);
        costs = [1, 3].map(|table| {
            let codes = Codes::of(&counts[table]);
            let all: f32 = counts[table].iter().map(|&count| count as f32).sum::<f32>().max(1.0);
            let mut costs = [0.0; 256];
            for (symbol, cost) in costs.iter_mut().enumerate() {
                *cost = if codes.lengths[symbol] > 0 { f32::from(codes.lengths[symbol]) } else { all.log2().clamp(8.0, 16.0) };
            }
            costs
        });
    }
    let rows = beside(down, |number| row(number, &costs));
    let counts = count(&rows, &parts);
    let codes = counts.map(|count| Codes::of(&count));
    let mut file = head(dots, &parts, &steps, &codes, is_mixed);
    let mut bits = Bits { file: &mut file, held: 0, count: 0 };
    let mut levels = vec![0; parts.len()];
    for row in &rows {
        let mut tokens = row.tokens.iter();
        for ((&level, &length), part) in row.levels.iter().zip(&row.lengths).zip(cycle(&parts)) {
            let far = level - levels[part];
            levels[part] = level;
            let (size, value) = apart(far);
            let table = parts[part].codes;
            codes[table * 2].write(size, &mut bits);
            bits.push(u32::from(value), u32::from(size));
            for token in tokens.by_ref().take(usize::from(length)) {
                codes[table * 2 + 1].write(token.symbol, &mut bits);
                bits.push(u32::from(token.bits), u32::from(token.symbol & 15));
            }
        }
    }
    bits.finish();
    file.extend([0xFF, 0xD9]);
    Some(file)
}

/// The number of the part that each block of a unit belongs to, again and again.
fn cycle(parts: &[Part]) -> impl Iterator<Item = usize> + '_ {
    iter::repeat_with(move || parts.iter().enumerate().flat_map(|(number, part)| iter::repeat_n(number, part.across * part.down)))
        .flatten()
}

type Block = [f32; SIZE];

/// Light and colours of a row of units, or each value by itself, all in full size. Where the picture ends, its last dots go on.
fn planes_of_row(dots: Dots, parts: usize, across: usize, number: usize, is_mixed: bool) -> Vec<Vec<f32>> {
    let wide = across * SIDE;
    let mut planes = vec![vec![0.0; wide * SIDE]; parts];
    for (y, x) in (0..SIDE).flat_map(|y| (0..wide).map(move |x| (y, x))) {
        let mut put = |part: usize, value: f32| planes[part][y * wide + x] = value;
        if is_mixed {
            let split = light_and_colours(dots.colours(x, number * SIDE + y));
            (0..parts).for_each(|part| put(part, split[part]));
        } else {
            dots.values(x, number * SIDE + y).iter().enumerate().for_each(|(part, value)| put(part, f32::from(*value) - 128.0));
        }
    }
    planes
}

/// The same with the colours in half the size.
fn halves_of_row(halves: &Halves, across: usize, number: usize) -> Vec<Vec<f32>> {
    let plane = |values: &[f32], width: usize, fold: usize| -> Vec<f32> {
        let (wide, high) = (across * SIDE * fold, SIDE * fold);
        let height = values.len() / width;
        let lines = (0..high).map(|y| &values[(number * high + y).min(height - 1) * width..][..width]);
        lines.flat_map(|line| (0..wide).map(|x| line[x.min(width - 1)])).collect()
    };
    let [blue, red] = &halves.colours;
    vec![plane(&halves.light, halves.width, 2), plane(blue, halves.width / 2, 1), plane(red, halves.width / 2, 1)]
}

fn row_of(planes: &[Vec<f32>], parts: &[Part], across: usize, costs: &[Costs; 2]) -> Row {
    let blocks: usize = across * parts.iter().map(|part| part.across * part.down).sum::<usize>();
    let mut row = Row { levels: Vec::with_capacity(blocks), lengths: Vec::with_capacity(blocks), tokens: Vec::new() };
    for at in 0..across {
        for (part, plane) in parts.iter().zip(planes) {
            let wide = across * part.across * SIDE;
            for (y, x) in (0..part.down).flat_map(|y| (0..part.across).map(move |x| (y, x))) {
                let from = y * SIDE * wide + (at * part.across + x) * SIDE;
                let mut block = [0.0; SIZE];
                for (line, block) in block.chunks_exact_mut(SIDE).enumerate() {
                    block.copy_from_slice(&plane[from + line * wide..][..SIDE]);
                }
                let before = row.tokens.len();
                row.levels.push(choose(&waves(&block), &part.steps, &costs[part.codes], &mut row.tokens));
                row.lengths.push((row.tokens.len() - before) as u8);
            }
        }
    }
    row
}

/// How strong each wave is in the block.
fn waves(block: &Block) -> Block {
    static WAVES: LazyLock<Block> = LazyLock::new(|| {
        array::from_fn(|at| {
            let (wave, dot) = ((at / SIDE) as f32, (at % SIDE) as f32);
            let scale = if at < SIDE { 0.125_f32.sqrt() } else { 0.5 };
            scale * ((2.0 * dot + 1.0) * wave * PI / 16.0).cos()
        })
    });
    let waves = &*WAVES;
    let once = |from: &Block| {
        // Turned over at the same time, so that the second round is the same as the first.
        let mut to = [0.0; SIZE];
        for (line, dots) in from.as_chunks::<SIDE>().0.iter().enumerate() {
            for (wave, factors) in waves.as_chunks::<SIDE>().0.iter().enumerate() {
                to[wave * SIDE + line] = dots.iter().zip(factors).map(|(dot, factor)| dot * factor).sum();
            }
        }
        to
    };
    once(&once(block))
}

/// Finds the values that cost the least, bits and faults together, and adds their tokens. Gives the first value.
fn choose(waves: &Block, steps: &[f32; SIZE], costs: &Costs, tokens: &mut Vec<Token>) -> i16 {
    /// One place, and the best way to have a value there that is not zero.
    #[derive(Clone, Copy)]
    struct Stop {
        place: u8,
        before: u8,
        value: i16,
        cost: f32,
    }
    let level = (waves[0] / steps[0]).round() as i16;
    let energy = waves[1..].iter().map(|wave| wave * wave).sum::<f32>() / (SIZE - 1) as f32;
    // A fault hides where much is going on.
    let weight = WORTH / (1.0 + energy / BUSY);

    let mut stops = [Stop { place: 0, before: 0, value: 0, cost: 0.0 }; SIZE];
    let mut count = 1;
    // What it costs to leave out all up to a place.
    let mut left_out = [0.0_f32; SIZE + 1];
    for place in 1..SIZE {
        let exact = waves[ORDER[place]] / steps[ORDER[place]];
        let size = exact.abs();
        left_out[place + 1] = left_out[place] + weight * size * size;
        let most = size.round() as i16;
        if most == 0 {
            continue;
        }
        let mut best = Stop { place: place as u8, before: 0, value: 0, cost: f32::INFINITY };
        let longest = 16 - (most as u16).leading_zeros();
        for length in 1..=longest {
            // The largest value of each length is the nearest to this one.
            let value = if length == longest { most } else { (1 << length) - 1 };
            let far = size - f32::from(value);
            let here = weight * far * far + length as f32;
            for (number, stop) in stops[..count].iter().enumerate() {
                let zeros = place - usize::from(stop.place) - 1;
                let between = left_out[place] - left_out[usize::from(stop.place) + 1];
                let code = costs[(zeros % 16) << 4 | length as usize] + (zeros / 16) as f32 * costs[usize::from(SIXTEEN_ZEROS)];
                let cost = stop.cost + between + code + here;
                if cost < best.cost {
                    best = Stop { before: number as u8, value, cost, ..best };
                }
            }
        }
        if exact < 0.0 {
            best.value = -best.value;
        }
        stops[count] = best;
        count += 1;
    }
    let whole = |stop: &Stop| {
        let place = usize::from(stop.place);
        stop.cost + left_out[SIZE] - left_out[place + 1] + if place < SIZE - 1 { costs[usize::from(NOTHING_MORE)] } else { 0.0 }
    };
    let mut at = (0..count).min_by(|&one, &other| whole(&stops[one]).total_cmp(&whole(&stops[other]))).unwrap_or(0);
    let is_full = usize::from(stops[at].place) == SIZE - 1;
    let from = tokens.len();
    if !is_full {
        tokens.push(Token { symbol: NOTHING_MORE, bits: 0 });
    }
    while at > 0 {
        let stop = stops[at];
        let zeros = stop.place - stops[usize::from(stop.before)].place - 1;
        let (size, bits) = apart(stop.value);
        tokens.push(Token { symbol: (zeros % 16) << 4 | size, bits });
        tokens.extend((0..zeros / 16).map(|_| Token { symbol: SIXTEEN_ZEROS, bits: 0 }));
        at = usize::from(stop.before);
    }
    tokens[from..].reverse();
    level
}

/// How many bits a value has, and these bits as a JPG has them.
fn apart(value: i16) -> (u8, u16) {
    let size = 16 - value.unsigned_abs().leading_zeros();
    let bits = if value < 0 { (value - 1) as u16 & ((1_u32 << size) - 1) as u16 } else { value as u16 };
    (size as u8, bits)
}

type Counts = [u32; 256];

/// How often each symbol comes: first values and others of the light, and the same of the colours.
fn count(rows: &[Row], parts: &[Part]) -> [Counts; 4] {
    let mut counts = [[0; 256]; 4];
    let mut levels = vec![0; parts.len()];
    for row in rows {
        let mut tokens = row.tokens.iter();
        for ((&level, &length), part) in row.levels.iter().zip(&row.lengths).zip(cycle(parts)) {
            let table = parts[part].codes * 2;
            counts[table][usize::from(apart(level - levels[part]).0)] += 1;
            levels[part] = level;
            for token in tokens.by_ref().take(usize::from(length)) {
                counts[table + 1][usize::from(token.symbol)] += 1;
            }
        }
    }
    counts
}

/// The shortest code for symbols that come so often.
struct Codes {
    /// How many codes there are of each length.
    counts: [u8; 16],
    symbols: Vec<u8>,
    codes: [u16; 256],
    lengths: [u8; 256],
}

impl Codes {
    fn of(counts: &Counts) -> Self {
        const LONGEST: usize = 16;
        // One more, so that no code is all ones.
        let mut often: Vec<(u64, Vec<usize>)> = counts
            .iter()
            .enumerate()
            .filter(|&(_, &count)| count > 0)
            .map(|(symbol, &count)| (u64::from(count), vec![symbol]))
            .collect();
        often.push((0, vec![256]));
        let mut sizes = [0_usize; 257];
        while often.len() > 1 {
            often.sort_by(|one, other| other.0.cmp(&one.0).then(one.1.len().cmp(&other.1.len())));
            let (one, other) = (often.pop().expect("two at least"), often.pop().expect("two at least"));
            let both: Vec<_> = one.1.into_iter().chain(other.1).collect();
            both.iter().for_each(|&symbol| sizes[symbol] += 1);
            often.push((one.0 + other.0, both));
        }
        let mut of_length = [0_usize; 258];
        sizes.iter().filter(|&&size| size > 0).for_each(|&size| of_length[size] += 1);
        // Codes that are too long move up, two at a time (ITU T.81, K.3).
        for length in (LONGEST + 1..of_length.len()).rev() {
            while of_length[length] > 0 {
                let shorter = (1..length - 1).rev().find(|&shorter| of_length[shorter] > 0).expect("there is a shorter one");
                of_length[length] -= 2;
                of_length[length - 1] += 1;
                of_length[shorter + 1] += 2;
                of_length[shorter] -= 1;
            }
        }
        if let Some(last) = (1..=LONGEST).rev().find(|&length| of_length[length] > 0) {
            of_length[last] -= 1;
        }
        let mut symbols: Vec<usize> = (0..256).filter(|&symbol| sizes[symbol] > 0).collect();
        symbols.sort_by_key(|&symbol| (Reverse(counts[symbol]), symbol));
        let (mut codes, mut lengths) = ([0; 256], [0; 256]);
        let (mut code, mut next) = (0_u32, 0);
        for length in 1..=LONGEST {
            for &symbol in &symbols[next..next + of_length[length]] {
                (codes[symbol], lengths[symbol]) = (code as u16, length as u8);
                code += 1;
            }
            next += of_length[length];
            code <<= 1;
        }
        Self {
            counts: array::from_fn(|at| of_length[at + 1] as u8),
            symbols: symbols.into_iter().map(|symbol| symbol as u8).collect(),
            codes,
            lengths,
        }
    }

    fn write(&self, symbol: u8, bits: &mut Bits) {
        let symbol = usize::from(symbol);
        bits.push(u32::from(self.codes[symbol]), u32::from(self.lengths[symbol]));
    }
}

struct Bits<'a> {
    file: &'a mut Vec<u8>,
    held: u64,
    count: u32,
}

impl Bits<'_> {
    fn push(&mut self, bits: u32, count: u32) {
        self.held = self.held << count | u64::from(bits);
        self.count += count;
        while self.count >= 8 {
            self.count -= 8;
            let byte = (self.held >> self.count) as u8;
            self.file.push(byte);
            // This byte begins a part of the file, unless a zero follows.
            if byte == 0xFF {
                self.file.push(0);
            }
        }
    }

    fn finish(mut self) {
        self.push(0x7F, 7);
    }
}

fn head(dots: Dots, parts: &[Part], steps: &[[u16; SIZE]; 2], codes: &[Codes; 4], is_mixed: bool) -> Vec<u8> {
    let mut file = vec![0xFF, 0xD8];
    let mut add = |mark: u8, body: Vec<u8>| {
        file.extend([0xFF, mark]);
        file.extend((body.len() as u16 + 2).to_be_bytes());
        file.extend(body);
    };
    if is_mixed {
        add(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0".to_vec());
    } else {
        // Says that nothing was mixed; readers guess otherwise.
        add(0xEE, b"Adobe\0\x64\0\0\0\0\0".to_vec());
    }
    let tables = if parts.iter().all(|part| part.codes == 0) { 1 } else { 2 };
    let table = |number: usize| iter::once(number as u8).chain(ORDER.map(|place| steps[number][place] as u8));
    add(0xDB, (0..tables).flat_map(table).collect());
    let mut frame = vec![8];
    frame.extend((dots.height as u16).to_be_bytes());
    frame.extend((dots.width as u16).to_be_bytes());
    frame.push(parts.len() as u8);
    let number = |at: usize| at as u8 + 1;
    frame.extend(
        parts.iter().enumerate().flat_map(|(at, part)| [number(at), (part.across << 4 | part.down) as u8, part.codes as u8]),
    );
    add(0xC0, frame);
    let code =
        |at: usize| iter::once((at % 2 * 16 + at / 2) as u8).chain(codes[at].counts).chain(codes[at].symbols.iter().copied());
    add(0xC4, (0..tables * 2).flat_map(code).collect());
    let mut scan = vec![parts.len() as u8];
    scan.extend(parts.iter().enumerate().flat_map(|(at, part)| [number(at), (part.codes << 4 | part.codes) as u8]));
    scan.extend([0, 63, 0]);
    add(0xDA, scan);
    file
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::jpeg::decode;

    #[test]
    fn a_code_is_never_too_long_nor_all_ones() {
        // Each as often as the two before it together, which makes the longest codes there can be.
        let mut counts = [0; 256];
        let (mut one, mut other) = (1, 1);
        for count in &mut counts[..40] {
            *count = one;
            (one, other) = (other, one + other);
        }
        let codes = Codes::of(&counts);
        assert_eq!(codes.symbols.len(), 40);
        let room: f64 = codes.lengths.iter().filter(|&&length| length > 0).map(|&length| 0.5_f64.powi(length.into())).sum();
        assert!(room < 1.0, "{room}");
        assert!(codes.lengths[39] < codes.lengths[0]);
    }

    #[test]
    fn a_block_of_waves_keeps_its_strength() {
        let mut block = [0.0; SIZE];
        block[9] = 100.0;
        let strength = |values: &Block| values.iter().map(|value| value * value).sum::<f32>();
        assert!((strength(&waves(&block)) / strength(&block) - 1.0).abs() < 1e-4);
        assert!((waves(&[50.0; SIZE])[0] - 400.0).abs() < 0.01);
    }

    /// Slopes with an edge in them.
    fn drawn(width: usize, height: usize, depth: usize) -> Vec<u8> {
        let shade = |x: usize, y: usize, channel: usize| match channel {
            0 => x * 255 / width,
            1 => y * 255 / height,
            2 => 40 + 160 * usize::from(x > width / 2),
            _ => (x + y) * 255 / (width + height),
        };
        let dots = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
        dots.flat_map(|(x, y)| (0..depth).map(move |channel| shade(x, y, channel) as u8)).collect()
    }

    #[test]
    fn a_picture_reads_nearly_the_same_whatever_its_values_mean() {
        for (width, height, depth, is_mixed) in
            [(64, 48, 1, true), (61, 35, 3, true), (17, 9, 4, false), (1, 1, 3, true), (40, 40, 3, false)]
        {
            let bytes = drawn(width, height, depth);
            for (quality, most) in [(95, 3.0), (75, 8.0), (30, 16.0)] {
                let file = written(Dots { width, height, depth, bytes: &bytes }, quality, is_mixed).unwrap();
                let read = decode(&file, None).unwrap();
                assert_eq!((read.width, read.height, read.is_cut), (width, height, false));
                let off: f64 = read.pixels.iter().zip(&bytes).map(|(a, b)| f64::from(a.abs_diff(*b))).sum();
                let off = off / bytes.len() as f64;
                assert!(off < most, "{width} x {height}, {depth} values, quality {quality}: {off}");
            }
        }
    }

    #[test]
    fn every_size_has_a_beginning_and_an_end() {
        for (width, height, depth) in [(1, 1, 1), (3, 2, 3), (17, 9, 3), (8, 16, 1)] {
            let bytes = vec![90; width * height * depth];
            for quality in [92, 60, 5] {
                let jpg = write(Dots { width, height, depth, bytes: &bytes }, quality).unwrap();
                assert!(jpg.starts_with(&[0xFF, 0xD8, 0xFF, 0xE0]) && jpg.ends_with(&[0xFF, 0xD9]));
            }
        }
        assert!(write(Dots { width: 65_536, height: 1, depth: 1, bytes: &vec![0; 65_536] }, 92).is_none());
    }
}
