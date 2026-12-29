//! Pictures in black and white, packed as JBIG2 (ITU-T T.88) without a loss. Each dot is foretold from sixteen around it that are
//! known already, and an arithmetic coder writes down how surprising it was: about half of what a fax takes. Where the same letters
//! come again and again, as on a page that a program drew, each is kept once and set wherever it stands: less than a tenth.

use std::collections::HashMap;

use super::jpx::{Context, STATES};

/// The arithmetic coder of annex E.
struct Packer {
    /// The first byte is not part of it.
    out: Vec<u8>,
    code: u32,
    range: u32,
    left: u32,
}

impl Packer {
    fn new() -> Self {
        Self { out: vec![0], code: 0, range: 0x8000, left: 12 }
    }

    fn put(&mut self, context: &mut Context, bit: bool) {
        let (rare, after_likely, after_rare, changes) = STATES[usize::from(context.state)];
        let rare = u32::from(rare);
        self.range -= rare;
        let is_likely = bit == context.likely;
        if is_likely && self.range & 0x8000 != 0 {
            self.code += rare;
            return;
        }
        // The two parts change places when the rarer one has become the larger.
        if is_likely == (self.range < rare) {
            self.range = rare
        } else {
            self.code += rare
        }
        if is_likely {
            context.state = after_likely;
        } else {
            context.likely ^= changes;
            context.state = after_rare;
        }
        while self.range & 0x8000 == 0 {
            self.range <<= 1;
            self.code <<= 1;
            self.left -= 1;
            if self.left == 0 {
                self.push();
            }
        }
    }

    fn push(&mut self) {
        const CARRY: u32 = 1 << 27;
        if self.code >= CARRY && self.out.last() != Some(&0xFF) {
            let last = self.out.len() - 1;
            self.out[last] += 1;
            self.code -= CARRY;
        }
        // The byte after 0xFF keeps its first bit free, so that a carry finds room there.
        let bits = if self.out.last() == Some(&0xFF) { 7 } else { 8 };
        let below = 27 - bits;
        self.out.push((self.code >> below) as u8);
        self.code &= (1 << below) - 1;
        self.left = bits;
    }

    fn end(mut self) -> Vec<u8> {
        let most = self.code + self.range;
        self.code |= 0xFFFF;
        if self.code >= most {
            self.code -= 0x8000;
        }
        for _ in 0..2 {
            self.code <<= self.left;
            self.push();
        }
        if self.out.last() != Some(&0xFF) {
            self.out.push(0xFF);
        }
        self.out.push(0xAC);
        self.out.drain(..1);
        self.out
    }

    /// A number as annex A has it; `None` says that there is none.
    fn number(&mut self, known: &mut Number, value: Option<i64>) {
        /// How many bits follow as many ones, and the first of the numbers.
        const RANGES: [(u32, u64); 6] = [(2, 0), (4, 4), (6, 20), (8, 84), (12, 340), (32, 4436)];
        let size = value.map_or(0, i64::unsigned_abs);
        let kind = RANGES.iter().rposition(|(_, first)| size >= *first).unwrap_or(0);
        let (count, first) = RANGES[kind];
        let mut before = 1;
        let mut put = |bit: bool| {
            self.put(&mut known.0[before], bit);
            before = before << 1 | usize::from(bit);
            if before >= 512 {
                before = before & 511 | 256;
            }
        };
        put(value.is_none_or(|value| value < 0));
        (0..kind).for_each(|_| put(true));
        if kind + 1 < RANGES.len() {
            put(false);
        }
        (0..count).rev().for_each(|place| put((size - first) >> place & 1 == 1));
    }

    /// Lines of whole bytes in which 1 is black.
    fn dots(&mut self, contexts: &mut [Context], width: usize, lines: &[u8]) {
        let wide = width.div_ceil(8);
        // The shortcut for lines that are like the one above stays unused: Windows reads what follows such a line wrong.
        let none = vec![0; wide];
        // What the last byte of a line has beside the picture counts as white.
        let dot = |line: &[u8], x: usize| usize::from(x < width && line[x / 8] << (x % 8) & 0x80 != 0);
        let (mut two, mut above) = (&none[..], &none[..]);
        for now in lines.chunks_exact(wide.max(1)) {
            let mut of_two = dot(two, 0) << 1 | dot(two, 1);
            let mut of_above = dot(above, 0) << 2 | dot(above, 1) << 1 | dot(above, 2);
            let mut before = 0;
            for x in 0..width {
                of_two = (of_two << 1 | dot(two, x + 2)) & 0x1F;
                of_above = (of_above << 1 | dot(above, x + 3)) & 0x7F;
                let bit = dot(now, x);
                self.put(&mut contexts[of_two << 11 | of_above << 4 | before], bit == 1);
                before = (before << 1 | bit) & 0xF;
            }
            (two, above) = (above, now);
        }
    }
}

/// What is known of the bits of one kind of number.
struct Number(Vec<Context>);

impl Number {
    fn new() -> Self {
        Self(vec![Context::default(); 512])
    }
}

fn fresh() -> Vec<Context> {
    vec![Context::default(); 1 << 16]
}

/// Where the four dots lie that could lie elsewhere.
const FREE: [u8; 8] = [3, -1_i8 as u8, -3_i8 as u8, -1_i8 as u8, 2, -2_i8 as u8, -2_i8 as u8, -2_i8 as u8];

/// The parts of a file one after another.
struct Parts(Vec<u8>, u32);

impl Parts {
    fn new(width: usize, height: usize) -> Self {
        const PAGE: u8 = 48;
        let mut parts = Self(Vec::new(), 0);
        parts.push(PAGE, None, &[&size(width, height)[..], &[0; 8], &[1, 0, 0]].concat());
        parts
    }

    /// Gives its number; `needs` is that of an earlier one.
    fn push(&mut self, kind: u8, needs: Option<u8>, body: &[u8]) -> u8 {
        let Self(out, count) = self;
        out.extend(count.to_be_bytes());
        out.push(kind);
        match needs {
            Some(number) => out.extend([1 << 5, number]),
            None => out.push(0),
        }
        out.push(1);
        out.extend((body.len() as u32).to_be_bytes());
        out.extend_from_slice(body);
        *count += 1;
        (*count - 1) as u8
    }

    /// Lines of the whole width, the first of them so far down.
    fn dots(&mut self, width: usize, top: usize, lines: &[u8]) {
        const WITHOUT_LOSS: u8 = 39;
        let height = lines.len() / width.div_ceil(8).max(1);
        let mut packer = Packer::new();
        packer.dots(&mut fresh(), width, lines);
        self.push(WITHOUT_LOSS, None, &[&region((width, height), top)[..], &[0], &FREE, &packer.end()].concat());
    }
}

fn size(width: usize, height: usize) -> Vec<u8> {
    [(width as u32).to_be_bytes(), (height as u32).to_be_bytes()].concat()
}

fn region((width, height): (usize, usize), top: usize) -> Vec<u8> {
    [&size(width, height)[..], &size(0, top), &[0]].concat()
}

/// Packs lines of whole bytes in which 1 is black, as a stream of a PDF holds them.
pub fn pack(width: usize, height: usize, lines: &[u8]) -> Vec<u8> {
    let mut whole = Parts::new(width, height);
    whole.dots(width, 0, &lines[..width.div_ceil(8) * height]);
    match by_letters(width, height, lines) {
        Some(letters) if letters.len() < whole.0.len() => letters,
        _ => whole.0,
    }
}

/// Black dots beside each other: the line, the first dot, and the one after the last.
type Run = [u32; 3];

/// Black dots that hang together.
struct Mark {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    /// Counted from its corner.
    runs: Vec<Run>,
}

/// Every mark that is there more than once is kept once. Nothing if that is not worth it.
fn by_letters(width: usize, height: usize, lines: &[u8]) -> Option<Vec<u8>> {
    const LETTERS: u8 = 0;
    const SET: u8 = 7;
    let marks = marks(width, lines)?;
    let mut counts: HashMap<&[Run], usize> = HashMap::new();
    marks.iter().for_each(|mark| *counts.entry(&mark.runs).or_default() += 1);
    let (often, once): (Vec<&Mark>, Vec<&Mark>) = marks.iter().partition(|mark| counts[&mark.runs[..]] > 1);
    let runs = |marks: &[&Mark]| marks.iter().map(|mark| mark.runs.len()).sum::<usize>();
    // What was scanned is never twice the same, but for its dust.
    if runs(&often) < runs(&once) {
        return None;
    }
    let mut letters = often.clone();
    letters.sort_by(|one, other| (one.height, one.width, &one.runs).cmp(&(other.height, other.width, &other.runs)));
    letters.dedup_by(|one, other| one.runs == other.runs);
    // PDFium reads no more.
    if letters.len() >= 1 << 16 {
        return None;
    }
    let places: HashMap<&[Run], usize> = letters.iter().enumerate().map(|(place, mark)| (&mark.runs[..], place)).collect();

    let mut parts = Parts::new(width, height);
    let count = (letters.len() as u32).to_be_bytes();
    let given = parts.push(LETTERS, None, &[&[0, 0], &FREE[..], &count, &count, &kept(&letters)].concat());

    // The rows are told by the feet of the letters, as most stand on one line.
    const FOOT_LEFT: [u8; 2] = [0, 0];
    let mut set: Vec<_> =
        often.iter().map(|mark| (mark.top + mark.height - 1, mark.left, mark.width, places[&mark.runs[..]])).collect();
    set.sort_unstable();
    let count = (set.len() as u32).to_be_bytes();
    let rows = rows(&set, letters.len());
    parts.push(SET, Some(given), &[&region((width, height), 0)[..], &FOOT_LEFT, &count, &rows].concat());

    if let (Some(top), Some(end)) = (once.iter().map(|mark| mark.top).min(), once.iter().map(|mark| mark.top + mark.height).max())
    {
        let wide = width.div_ceil(8);
        let mut rest = vec![0; wide * (end - top) as usize];
        for mark in once {
            draw(&mut rest, wide, &mark.runs, (mark.left, mark.top - top));
        }
        parts.dots(width, top as usize, &rest);
    }
    Some(parts.0)
}

/// Letters by their height and then their width.
fn kept(letters: &[&Mark]) -> Vec<u8> {
    let mut packer = Packer::new();
    let mut contexts = fresh();
    let [mut heights, mut widths, mut given] = [(); 3].map(|()| Number::new());
    let mut height = 0;
    for row in letters.chunk_by(|one, other| one.height == other.height) {
        packer.number(&mut heights, Some(i64::from(row[0].height) - height));
        height = i64::from(row[0].height);
        let mut width = 0;
        for letter in row {
            packer.number(&mut widths, Some(i64::from(letter.width) - width));
            width = i64::from(letter.width);
            let wide = letter.width.div_ceil(8) as usize;
            let mut lines = vec![0; wide * letter.height as usize];
            draw(&mut lines, wide, &letter.runs, (0, 0));
            packer.dots(&mut contexts, letter.width as usize, &lines);
        }
        packer.number(&mut widths, None);
    }
    // None of them is held back.
    packer.number(&mut given, Some(0));
    packer.number(&mut given, Some(letters.len() as i64));
    packer.end()
}

/// The foot, the left edge, the width and the number of each letter, in this order.
fn rows(set: &[(u32, u32, u32, usize)], letters: usize) -> Vec<u8> {
    let mut packer = Packer::new();
    let bits = letters.next_power_of_two().trailing_zeros();
    let mut numbers = vec![Context::default(); 1 << bits];
    let [mut downs, mut starts, mut steps] = [(); 3].map(|()| Number::new());
    packer.number(&mut downs, Some(0));
    let (mut foot, mut start) = (0, 0);
    for row in set.chunk_by(|one, other| one.0 == other.0) {
        packer.number(&mut downs, Some(i64::from(row[0].0) - foot));
        foot = i64::from(row[0].0);
        let mut end = None;
        for &(_, left, width, number) in row {
            let left = i64::from(left);
            match end {
                None => {
                    packer.number(&mut starts, Some(left - start));
                    start = left;
                }
                Some(end) => packer.number(&mut steps, Some(left - end)),
            }
            end = Some(left + i64::from(width) - 1);
            let mut before = 1;
            for place in (0..bits).rev() {
                let bit = number >> place & 1;
                packer.put(&mut numbers[before], bit == 1);
                before = before << 1 | bit;
            }
        }
        packer.number(&mut steps, None);
    }
    packer.end()
}

fn draw(lines: &mut [u8], wide: usize, runs: &[Run], (left, top): (u32, u32)) {
    for &[y, from, to] in runs {
        let line = &mut lines[(top + y) as usize * wide..][..wide];
        (left + from..left + to).for_each(|x| line[x as usize / 8] |= 0x80 >> (x % 8));
    }
}

/// Nothing if there are so many that they are no letters.
fn marks(width: usize, lines: &[u8]) -> Option<Vec<Mark>> {
    const MOST: usize = 1 << 20;
    let mut runs: Vec<Run> = Vec::new();
    // Of each run an earlier one that it hangs together with, or itself.
    let mut before: Vec<u32> = Vec::new();
    fn first(before: &mut [u32], mut run: u32) -> u32 {
        while before[run as usize] != run {
            before[run as usize] = before[before[run as usize] as usize];
            run = before[run as usize];
        }
        run
    }
    let mut above = 0..0;
    for (y, line) in lines.chunks_exact(width.div_ceil(8).max(1)).enumerate() {
        let begun = runs.len();
        let mut next = above.start;
        let mut x = 0;
        while let Some(from) = black_from(line, x, width) {
            let to = white_from(line, from, width);
            let (number, run) = (runs.len() as u32, [y as u32, from as u32, to as u32]);
            runs.push(run);
            before.push(number);
            // Corners that touch count too.
            while next < above.end && runs[next][2] < run[1] {
                next += 1;
            }
            let mut other = next;
            while other < above.end && runs[other][1] <= run[2] {
                let (one, two) = (first(&mut before, number), first(&mut before, other as u32));
                before[one.max(two) as usize] = one.min(two);
                other += 1;
            }
            x = to;
        }
        if runs.len() > MOST {
            return None;
        }
        above = begun..runs.len();
    }
    let mut order: Vec<(u32, u32)> = (0..runs.len() as u32).map(|run| (first(&mut before, run), run)).collect();
    order.sort_unstable();
    let together = order.chunk_by(|one, other| one.0 == other.0).map(|own| {
        let own = || own.iter().map(|&(_, run)| runs[run as usize]);
        let least = |of: fn(Run) -> u32| own().map(of).min().unwrap_or(0);
        let most = |of: fn(Run) -> u32| own().map(of).max().unwrap_or(0);
        let (left, top) = (least(|run| run[1]), least(|run| run[0]));
        let (right, end) = (most(|run| run[2]), most(|run| run[0]) + 1);
        let runs = own().map(|[y, from, to]| [y - top, from - left, to - left]).collect();
        Mark { left, top, width: right - left, height: end - top, runs }
    });
    Some(together.collect())
}

/// The first black dot from this one on.
fn black_from(line: &[u8], x: usize, width: usize) -> Option<usize> {
    if x >= width {
        return None;
    }
    let ahead = line[x / 8] << (x % 8);
    let found = if ahead != 0 {
        x + ahead.leading_zeros() as usize
    } else {
        let byte = x / 8 + 1 + line[x / 8 + 1..].iter().position(|byte| *byte != 0)?;
        byte * 8 + line[byte].leading_zeros() as usize
    };
    (found < width).then_some(found)
}

/// The first white dot after this one, or the end of the line.
fn white_from(line: &[u8], x: usize, width: usize) -> usize {
    (x + 1..width).find(|x| line[x / 8] << (x % 8) & 0x80 == 0).unwrap_or(width)
}
