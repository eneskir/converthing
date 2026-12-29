//! Writes moving PNGs (APNG) without a loss. Of each picture only the part that changes is written, over whichever of the pictures
//! before it needs less, and what stays inside of that part is left clear where that packs better.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::mem;
use std::ops::ControlFlow;
use std::path::Path;

use flate2::write::ZlibEncoder;
use flate2::{Compression, Crc};

use crate::error::{Error, Result};
use crate::hands::beside;
use crate::lines::{CLEAR_COLOURS, COLOURS, Lines, TABLE};

use super::dots::Dots;
use super::few::Colour;
use super::ffmpeg::Input;
use super::reel;

const NONE: Colour = [0; 4];
const ALL: usize = 256;

/// Writes the pictures that FFmpeg makes of `input` with these filters, which begin and last so many seconds, to be played so
/// often, or forever with 0. `go_on` hears how many are done.
pub fn write(
    input: &Input,
    filters: &[String],
    times: &[(f64, f64)],
    plays: u32,
    output: &Path,
    go_on: &dyn Fn(usize) -> ControlFlow<()>,
) -> Result<Option<String>> {
    let mut census = Census::default();
    reel::each(input, filters, &mut |number, pam| {
        census.add(read(pam)?.bytes.as_chunks().0);
        if go_on(number / 2).is_break() { Err(Error::Stopped) } else { Ok(()) }
    })?;
    let half = census.count / 2;
    let mut movie = None;
    let complaint = reel::each(input, filters, &mut |number, pam| {
        let dots = read(pam)?;
        let movie = movie.get_or_insert_with(|| Movie::new(dots.width, dots.height, census.style(), plays));
        if (dots.width, dots.height) != (movie.width, movie.height) {
            return Err(Error::Unsupported("a moving picture that changes its size".into()));
        }
        movie.add(dots.bytes.as_chunks().0, shown(times, number));
        if go_on(half + number / 2).is_break() { Err(Error::Stopped) } else { Ok(()) }
    })?;
    fs::write(output, movie.ok_or(Error::Lacks("picture"))?.end())?;
    Ok(complaint)
}

fn read(pam: &[u8]) -> Result<Dots<'_>> {
    Dots::read(pam).filter(|dots| dots.depth == 4).ok_or(Error::Lacks("picture"))
}

/// How long a picture is seen, in whole thousandths of a second that add up to the length of all.
fn shown(times: &[(f64, f64)], number: usize) -> f64 {
    /// For one more than were counted.
    const USUAL: f64 = 0.1;
    let Some(&(begin, length)) = times.get(number) else { return USUAL };
    let end = times.get(number + 1).map_or(begin + length, |(next, _)| *next);
    let whole = |second: f64| (second * 1000.0).round();
    (whole(end) - whole(begin)).max(0.0) / 1000.0
}

fn seen(dot: Colour) -> Colour {
    if dot[3] == 0 { NONE } else { dot }
}

/// Writes pictures of our own, each with the seconds that it is seen, quickly and large: only another writer reads them.
pub struct Reel(Movie);

impl Reel {
    pub fn new(width: usize, height: usize) -> Self {
        Self(Movie { is_quick: true, ..Movie::new(width, height, Style::Clear, 1) })
    }

    pub fn add(&mut self, pam: &[u8], shown: f64) -> Result<()> {
        self.0.add(read(pam)?.bytes.as_chunks().0, shown);
        Ok(())
    }

    /// So often, or forever with 0.
    pub fn played(self, plays: u32) -> Self {
        Self(Movie { plays, ..self.0 })
    }

    pub fn finished(self) -> Vec<u8> {
        self.0.end()
    }

    pub fn end(self, output: &Path) -> Result<()> {
        Ok(fs::write(output, self.finished())?)
    }
}

/// Which colours all the pictures have together.
#[derive(Default)]
struct Census {
    count: usize,
    few: HashSet<Colour>,
    is_clear: bool,
    /// A bit for every colour there is, once there are more than a table holds.
    used: Vec<u64>,
}

impl Census {
    fn add(&mut self, dots: &[Colour]) {
        self.count += 1;
        let mut last = None;
        for &dot in dots {
            if last == Some(dot) {
                continue;
            }
            last = Some(dot);
            self.is_clear |= dot[3] < u8::MAX;
            if self.few.len() <= ALL {
                self.few.insert(seen(dot));
                if self.few.len() > ALL {
                    self.used = vec![0; 1 << 18];
                    self.few.iter().for_each(|&dot| mark(&mut self.used, dot));
                }
            } else {
                mark(&mut self.used, dot);
            }
        }
    }

    fn style(&self) -> Style {
        if self.few.len() > ALL {
            if self.is_clear {
                return Style::Clear;
            }
            let free = self.used.iter().position(|&colours| colours != u64::MAX);
            let key = free.map(|at| (at as u32) << 6 | self.used[at].trailing_ones());
            return Style::Colours(key.map(|key| [(key >> 16) as u8, (key >> 8) as u8, key as u8]));
        }
        let mut table: Vec<_> = self.few.iter().copied().collect();
        if self.count > 1 && !self.few.contains(&NONE) && table.len() < ALL {
            table.push(NONE);
        }
        // Those that are not whole come first, and others in the order of their light.
        table.sort_unstable_by_key(|&[red, green, blue, seen]| {
            (seen, 299 * u32::from(red) + 587 * u32::from(green) + 114 * u32::from(blue), red, green)
        });
        Style::Table(table)
    }
}

fn mark(used: &mut [u64], [red, green, blue, _]: Colour) {
    let place = u32::from(red) << 16 | u32::from(green) << 8 | u32::from(blue);
    used[(place >> 6) as usize] |= 1 << (place & 63);
}

/// How a dot is told, the same in all pictures.
enum Style {
    Table(Vec<Colour>),
    /// Red, green and blue; one colour that no picture has stands for a clear dot.
    Colours(Option<[u8; 3]>),
    /// Red, green, blue and how much can be seen.
    Clear,
}

impl Style {
    fn bits(&self) -> usize {
        match self {
            Self::Table(table) => match table.len() {
                0..=2 => 1,
                3..=4 => 2,
                5..=16 => 4,
                _ => 8,
            },
            _ => 8,
        }
    }

    fn can_be_clear(&self) -> bool {
        match self {
            Self::Table(table) => table.first() == Some(&NONE),
            Self::Colours(key) => key.is_some(),
            Self::Clear => true,
        }
    }

    fn quickly(dots: &[Colour], width: usize) -> Vec<u8> {
        const FROM_ABOVE: u8 = 2;
        let mut told = Vec::with_capacity(dots.len() * 4 + dots.len() / width);
        let nothing = vec![NONE; width];
        let mut above = &nothing[..];
        for line in dots.chunks_exact(width) {
            told.push(FROM_ABOVE);
            told.extend(line.as_flattened().iter().zip(above.as_flattened()).map(|(dot, above)| dot.wrapping_sub(*above)));
            above = line;
        }
        let mut packed = ZlibEncoder::new(Vec::new(), Compression::fast());
        // Nothing can go wrong on the way into memory.
        packed.write_all(&told).and_then(|()| packed.finish()).unwrap_or_default()
    }

    fn packed(&self, dots: &[Colour], width: usize) -> Vec<u8> {
        let lines = |colours, step: usize, bytes| Lines { colours, bits: 8, wide: width * step, step, bytes, table: Vec::new() };
        let lines = match self {
            Self::Colours(key) => {
                let key = key.unwrap_or_default();
                let told = |dot: &Colour| if dot[3] == 0 { key } else { [dot[0], dot[1], dot[2]] };
                lines(COLOURS, 3, dots.iter().flat_map(told).collect())
            }
            Self::Clear => lines(CLEAR_COLOURS, 4, dots.as_flattened().to_vec()),
            Self::Table(table) => {
                let bits = self.bits();
                let places: HashMap<Colour, u8> = table.iter().copied().zip(0..=u8::MAX).collect();
                let wide = (width * bits).div_ceil(8);
                let mut bytes = Vec::with_capacity(wide * (dots.len() / width));
                let mut last = (NONE, places.get(&NONE).copied().unwrap_or(0));
                for line in dots.chunks_exact(width) {
                    for some in line.chunks(8 / bits) {
                        let mut byte = 0;
                        for (at, &dot) in some.iter().enumerate() {
                            if last.0 != dot {
                                last = (dot, places.get(&dot).copied().unwrap_or(0));
                            }
                            byte |= last.1 << (8 - bits * (at + 1));
                        }
                        bytes.push(byte);
                    }
                }
                Lines { colours: TABLE, bits, wide, step: 1, bytes, table: Vec::new() }
            }
        };
        lines.packed()
    }
}

/// Takes one picture after another. Each waits for the next, which decides whether it stays.
struct Movie {
    width: usize,
    height: usize,
    style: Style,
    is_quick: bool,
    plays: u32,
    waiting: Option<(Vec<Colour>, f64)>,
    /// What is there before the one that waits.
    there: Vec<Colour>,
    ready: Vec<Picture>,
    written: Vec<Written>,
}

struct Picture {
    /// Left, top, width and height of the part that changes.
    part: [usize; 4],
    dots: Vec<Colour>,
    /// Which of them were there before already.
    same: Vec<bool>,
    /// Whether every other one covers what is below it.
    covers: bool,
    shown: f64,
    /// Whether what was there before it comes back after it.
    goes: bool,
}

struct Written {
    part: [usize; 4],
    data: Vec<u8>,
    shown: f64,
    goes: bool,
    is_over: bool,
}

impl Movie {
    fn new(width: usize, height: usize, style: Style, plays: u32) -> Self {
        let there = Vec::new();
        Self { width, height, style, is_quick: false, plays, waiting: None, there, ready: Vec::new(), written: Vec::new() }
    }

    fn add(&mut self, dots: &[Colour], shown: f64) {
        let dots: Vec<_> = dots.iter().copied().map(seen).collect();
        let Some((now, time)) = &mut self.waiting else {
            self.there = vec![NONE; dots.len()];
            self.waiting = Some((dots, shown));
            return;
        };
        if *now == dots {
            *time += shown;
            return;
        }
        // What a small thing covers for a moment need not be told again.
        let is_first = self.ready.is_empty() && self.written.is_empty();
        let count = |before: &[Colour]| before.iter().zip(&dots).filter(|(before, dot)| before != dot).count();
        let goes = !is_first && count(&self.there) < count(now);
        if let Some((now, time)) = self.waiting.replace((dots, shown)) {
            self.compare(now, time, goes);
        }
    }

    fn compare(&mut self, now: Vec<Colour>, shown: f64, goes: bool) {
        const HANDS: usize = 8;
        let is_first = self.ready.is_empty() && self.written.is_empty();
        let same: Vec<bool> = self.there.iter().zip(&now).map(|(before, dot)| before == dot && !is_first).collect();
        let part = if is_first { [0, 0, self.width, self.height] } else { edges(&same, self.width) };
        let [left, top, wide, high] = part;
        let places = || (top..top + high).flat_map(|y| y * self.width + left..y * self.width + left + wide);
        let covers = places().all(|at| same[at] || now[at][3] == u8::MAX || self.there[at][3] == 0);
        let picture = Picture {
            part,
            dots: places().map(|at| now[at]).collect(),
            same: places().map(|at| same[at]).collect(),
            covers,
            shown,
            goes,
        };
        self.ready.push(picture);
        if !goes {
            self.there = now;
        }
        if self.ready.len() == HANDS {
            self.pack();
        }
    }

    fn pack(&mut self) {
        let ready = mem::take(&mut self.ready);
        self.written.extend(beside(ready.len(), |number| ready[number].packed(&self.style, self.is_quick)));
    }

    fn end(mut self) -> Vec<u8> {
        if let Some((now, shown)) = self.waiting.take() {
            self.compare(now, shown, false);
        }
        self.pack();
        let mut out = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];
        let size = [self.width, self.height].map(|side| (side as u32).to_be_bytes()).concat();
        let colours = match self.style {
            Style::Table(_) => TABLE,
            Style::Colours(_) => COLOURS,
            Style::Clear => CLEAR_COLOURS,
        };
        put(&mut out, b"IHDR", &[&size[..], &[self.style.bits() as u8, colours, 0, 0, 0]].concat());
        // A single picture has to tell the next writer how long it is seen.
        let moves = self.written.len() > 1 || self.is_quick;
        if moves {
            let count = self.written.len() as u32;
            put(&mut out, b"acTL", &[count.to_be_bytes(), self.plays.to_be_bytes()].concat());
        }
        match &self.style {
            Style::Table(table) => {
                put(&mut out, b"PLTE", &table.iter().flat_map(|colour| &colour[..3]).copied().collect::<Vec<_>>());
                let clear: Vec<u8> = table.iter().map(|colour| colour[3]).take_while(|&seen| seen < u8::MAX).collect();
                if !clear.is_empty() {
                    put(&mut out, b"tRNS", &clear);
                }
            }
            Style::Colours(Some(key)) if moves => {
                put(&mut out, b"tRNS", &key.iter().flat_map(|&part| [0, part]).collect::<Vec<_>>());
            }
            _ => {}
        }
        let mut order = 0_u32;
        for (number, Written { part, data, shown, goes, is_over }) in self.written.iter().enumerate() {
            if moves {
                let [left, top, wide, high] = part.map(|side| (side as u32).to_be_bytes());
                let head = [&order.to_be_bytes()[..], &wide, &high, &left, &top, &delay(*shown)].concat();
                put(&mut out, b"fcTL", &[&head[..], &[if *goes { 2 } else { 0 }, u8::from(*is_over)]].concat());
                order += 1;
            }
            if number == 0 {
                put(&mut out, b"IDAT", data);
            } else {
                put(&mut out, b"fdAT", &[&order.to_be_bytes()[..], data].concat());
                order += 1;
            }
        }
        put(&mut out, b"IEND", &[]);
        out
    }
}

/// Seconds as a fraction of two short numbers: in hundredths if that is exact, else as finely as there is room.
fn delay(shown: f64) -> [u8; 4] {
    const NEAR: f64 = 1e-4;
    let told = |unit: u16| (shown * f64::from(unit)).round();
    let is_exact = (told(100) / 100.0 - shown).abs() < NEAR;
    let units = if is_exact { [100, 100, 1] } else { [1000, 100, 1] };
    let unit = units.into_iter().find(|&unit| told(unit) <= f64::from(u16::MAX)).unwrap_or(1);
    let [high, low] = (told(unit).min(f64::from(u16::MAX)) as u16).to_be_bytes();
    let [unit_high, unit_low] = unit.to_be_bytes();
    [high, low, unit_high, unit_low]
}

fn put(out: &mut Vec<u8>, name: &[u8; 4], body: &[u8]) {
    out.extend((body.len() as u32).to_be_bytes());
    out.extend_from_slice(name);
    out.extend_from_slice(body);
    let mut sum = Crc::new();
    sum.update(name);
    sum.update(body);
    out.extend(sum.sum().to_be_bytes());
}

/// The smallest part that holds everything that changes, at least one dot, as its left, top, width and height.
fn edges(same: &[bool], width: usize) -> [usize; 4] {
    let mut edges = [width, usize::MAX, 0, 0];
    for (y, line) in same.chunks_exact(width).enumerate() {
        let Some(first) = line.iter().position(|same| !same) else { continue };
        let last = line.iter().rposition(|same| !same).unwrap_or(first);
        edges = [edges[0].min(first), edges[1].min(y), edges[2].max(last + 1), y + 1];
    }
    let [left, top, right, below] = edges;
    if right == 0 { [0, 0, 1, 1] } else { [left, top, right - left, below - top] }
}

impl Picture {
    fn packed(&self, style: &Style, is_quick: bool) -> Written {
        if is_quick {
            let data = Style::quickly(&self.dots, self.part[2]);
            return Written { part: self.part, data, shown: self.shown, goes: self.goes, is_over: false };
        }
        let whole = style.packed(&self.dots, self.part[2]);
        let is_same = self.same.iter().any(|&same| same);
        let over = (is_same && self.covers && style.can_be_clear()).then(|| {
            let clear = |(dot, same): (&Colour, &bool)| if *same { NONE } else { *dot };
            style.packed(&self.dots.iter().zip(&self.same).map(clear).collect::<Vec<_>>(), self.part[2])
        });
        let over = over.filter(|over| over.len() < whole.len());
        let is_over = over.is_some();
        let data = over.unwrap_or(whole);
        Written { part: self.part, data, shown: self.shown, goes: self.goes, is_over }
    }
}

#[cfg(test)]
mod tests {
    use super::super::labels::png_chunks;
    use super::*;

    const RED: Colour = [200, 0, 0, 255];
    const BLUE: Colour = [0, 0, 200, 255];

    fn written(pictures: &[Vec<Colour>], width: usize) -> Vec<u8> {
        let mut census = Census::default();
        pictures.iter().for_each(|dots| census.add(dots));
        let mut movie = Movie::new(width, pictures[0].len() / width, census.style(), 0);
        pictures.iter().for_each(|dots| movie.add(dots, 0.05));
        movie.end()
    }

    /// Width, height, left, top, how long it is seen, how it goes and how it comes of each picture.
    fn parts(png: &[u8]) -> Vec<[u32; 8]> {
        let four = |body: &[u8], at: usize| u32::from_be_bytes(body[at..at + 4].try_into().unwrap());
        let two = |body: &[u8], at: usize| u32::from(u16::from_be_bytes([body[at], body[at + 1]]));
        let heads = png_chunks(png).filter(|(name, _)| *name == b"fcTL").map(|(_, body)| body);
        heads
            .map(|body| {
                let [a, b, c, d] = [4, 8, 12, 16].map(|at| four(body, at));
                [a, b, c, d, two(body, 20), two(body, 22), body[24].into(), body[25].into()]
            })
            .collect()
    }

    #[test]
    fn only_what_changes_is_written() {
        let whole = vec![RED; 12];
        let mut dot = whole.clone();
        dot[6] = BLUE;
        let png = written(&[whole.clone(), whole.clone(), dot], 4);
        assert_eq!(parts(&png), [[4, 3, 0, 0, 10, 100, 0, 0], [1, 1, 2, 1, 5, 100, 0, 0]]);
        let still = written(&[whole], 4);
        assert!(parts(&still).is_empty() && !still.windows(4).any(|name| name == b"acTL"));
    }

    #[test]
    fn what_was_covered_for_a_moment_comes_back() {
        let ground: Vec<Colour> = (0..64).map(|at| [at, 0, 0, 255]).collect();
        let with = |from: usize, dots: usize| {
            let mut picture = ground.clone();
            picture[from..from + dots].fill(BLUE);
            picture
        };
        let png = written(&[ground.clone(), with(0, 8), with(8, 8), with(16, 8)], 8);
        // Each says that what was below it comes back.
        assert_eq!(parts(&png).iter().map(|part| part[6]).collect::<Vec<_>>(), [0, 2, 2, 0]);
        assert_eq!(parts(&png)[2][..4], [8, 1, 0, 1]);
    }

    #[test]
    fn the_colours_decide_how_dots_are_told() {
        let style = |pictures: &[Vec<Colour>]| {
            let mut census = Census::default();
            pictures.iter().for_each(|dots| census.add(dots));
            census.style()
        };
        let many = |seen: u8| (0..1000_u32).map(|at| [at as u8, (at >> 8) as u8, 0, seen]).collect::<Vec<Colour>>();
        assert!(matches!(style(&[vec![RED], vec![BLUE]]), Style::Table(table) if table == [NONE, BLUE, RED]));
        assert!(matches!(style(&[many(255), many(255)]), Style::Colours(Some([0, 0, 1]))));
        assert!(matches!(style(&[many(100)]), Style::Clear));
    }

    #[test]
    fn times_are_told_exactly_where_there_is_room() {
        let told = |shown: f64| {
            let [a, b, c, d] = delay(shown);
            (u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d]))
        };
        assert_eq!([0.05, 0.033, 100.007, 700.0, 1e9].map(told), [(5, 100), (33, 1000), (10001, 100), (700, 1), (u16::MAX, 1)]);
        let times: Vec<_> = (0..30).map(|number| (f64::from(number) / 30.0, 1.0 / 30.0)).collect();
        let all: f64 = (0..30).map(|number| shown(&times, number)).sum();
        assert!((all - 1.0).abs() < 1e-9);
        assert_eq!(shown(&times, 99), 0.1);
    }
}
