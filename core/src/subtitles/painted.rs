//! Subtitles that are pictures, as discs have them: unpacked here, and read by their letters.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;

use crate::error::{Error, Result};
use crate::layout::{self, Piece};
use crate::media::{Packet, Progress};
use crate::reader::{Grey, Reader};

use super::time::Time;
use super::{Cue, Look, Place};

/// Larger ones are damaged.
const MOST_DOTS: usize = 1 << 24;

/// One picture and when it is there. Its letters are dark on white.
pub struct Painted {
    pub begin: Time,
    pub end: Option<Time>,
    dots: Grey,
    /// Its middle, in parts of the picture of the video from the top.
    middle: f64,
}

/// A dot before it is known what is letter and what is edge.
#[derive(Clone, Copy, Default, PartialEq)]
struct Dot {
    light: u8,
    /// How much it covers what is behind it.
    cover: u8,
}

struct Canvas {
    width: usize,
    height: usize,
    dots: Vec<Dot>,
}

impl Canvas {
    fn new(width: usize, height: usize) -> Option<Self> {
        let is_fine = width > 0 && height > 0 && width.checked_mul(height).is_some_and(|dots| dots <= MOST_DOTS);
        is_fine.then(|| Self { width, height, dots: vec![Dot::default(); width * height] })
    }

    /// Without the empty rows and columns around it, and where that lies.
    fn cropped(&self) -> Option<(usize, usize, Self)> {
        let is_seen = |x: usize, y: usize| self.dots[y * self.width + x].cover > 0;
        let top = (0..self.height).find(|&y| (0..self.width).any(|x| is_seen(x, y)))?;
        let bottom = (0..self.height).rfind(|&y| (0..self.width).any(|x| is_seen(x, y)))?;
        let left = (0..self.width).find(|&x| (top..=bottom).any(|y| is_seen(x, y)))?;
        let right = (0..self.width).rfind(|&x| (top..=bottom).any(|y| is_seen(x, y)))?;
        let rows = (top..=bottom).flat_map(|y| &self.dots[y * self.width + left..=y * self.width + right]);
        Some((left, top, Self { width: right - left + 1, height: bottom - top + 1, dots: rows.copied().collect() }))
    }

    /// Dark letters on white, whatever colours the letters, their edges and a box behind them have.
    fn letters(&self) -> Grey {
        const SEEN: u8 = 128;
        let Self { width, height, dots } = self;
        // What touches the outside is the edge or the box; the letters lie within it.
        let (mut inner, mut outer) = (Vec::new(), Vec::new());
        for (at, dot) in dots.iter().enumerate().filter(|(_, dot)| dot.cover >= SEEN) {
            let (x, y) = (at % width, at / width);
            let is_open = |x: usize, y: usize| dots[y * width + x].cover < SEEN;
            let is_outer = x == 0
                || y == 0
                || x + 1 == *width
                || y + 1 == *height
                || is_open(x - 1, y)
                || is_open(x + 1, y)
                || is_open(x, y - 1)
                || is_open(x, y + 1);
            if is_outer { outer.push(dot.light) } else { inner.push(dot.light) }
        }
        let middle = |lights: &[u8]| lights.iter().map(|&light| f64::from(light)).sum::<f64>() / lights.len().max(1) as f64;
        let edge = middle(&outer);
        inner.sort_unstable();
        let part = |share: f64| f64::from(inner.get((inner.len() as f64 * share) as usize).copied().unwrap_or(edge as u8));
        // Of all that is inside, the letters are what differs most from the edge.
        let (dark, light) = (part(0.05), part(0.95));
        let ink = if light - edge >= edge - dark { light } else { dark };
        let is_plain = (ink - edge).abs() < 40.0;
        let shade = |dot: &Dot| {
            let cover = f64::from(dot.cover) / 255.0;
            let ink = if is_plain { 1.0 } else { ((f64::from(dot.light) - edge) / (ink - edge)).clamp(0.0, 1.0) };
            (255.0 - 255.0 * cover * ink).round() as u8
        };
        Grey { width: *width, height: *height, dots: dots.iter().map(shade).collect() }
    }

    fn painted(&self, begin: Time, end: Option<Time>, (from_top, screen): (usize, usize)) -> Option<Painted> {
        let (_, top, cropped) = self.cropped()?;
        let middle = (from_top + top) as f64 + cropped.height as f64 / 2.0;
        Some(Painted { begin, end, dots: cropped.letters(), middle: middle / screen.max(1) as f64 })
    }
}

/// Reads numbers from the beginning of bytes, and none behind their end.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn number(&mut self, length: usize) -> Option<usize> {
        self.take(length).map(|bytes| bytes.iter().fold(0, |all, &byte| all << 8 | usize::from(byte)))
    }

    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        Some(taken)
    }
}

/// A picture of a Blu-ray disc, packed.
struct Object {
    width: usize,
    height: usize,
    packed: Vec<u8>,
}

impl Object {
    fn colours(&self) -> Option<Vec<u8>> {
        if self.width == 0 || self.width.checked_mul(self.height)? > MOST_DOTS {
            return None;
        }
        let mut colours = vec![0; self.width * self.height];
        let (mut x, mut y) = (0, 0);
        let mut bytes = Bytes(&self.packed);
        while y < self.height {
            let Some(first) = bytes.number(1) else { break };
            let (count, colour) = if first > 0 {
                (1, first)
            } else {
                let Some(flag) = bytes.number(1) else { break };
                let mut count = flag & 0x3F;
                if flag & 0x40 > 0 {
                    count = count << 8 | bytes.number(1).unwrap_or(0);
                }
                if flag == 0 {
                    (x, y) = (0, y + 1);
                    continue;
                }
                (count, if flag & 0x80 > 0 { bytes.number(1).unwrap_or(0) } else { 0 })
            };
            let end = (x + count).min(self.width);
            colours[y * self.width + x..y * self.width + end].fill(colour as u8);
            x = end;
        }
        Some(colours)
    }
}

/// What a Blu-ray disc shows at one moment.
#[derive(Default)]
struct Scene {
    height: usize,
    palette: usize,
    /// Which objects, and where they stand.
    parts: Vec<(usize, usize, usize)>,
}

/// Which pictures stand where, and in which colours.
type Shown = (Vec<(usize, usize, usize)>, Vec<Dot>);

/// The pictures of a Blu-ray disc, out of a SUP file.
pub fn of_disc(file: &[u8]) -> Vec<Painted> {
    let mut bytes = Bytes(file);
    let mut palettes: HashMap<usize, HashMap<usize, Dot>> = HashMap::new();
    let mut objects: HashMap<usize, Object> = HashMap::new();
    let mut scene = Scene::default();
    let mut painted: Vec<Painted> = Vec::new();
    // What stands there now, to know it again: fades and jumps repeat it.
    let mut shown: Option<Shown> = None;
    let mut is_new = false;
    while let Some(place) = bytes.0.windows(2).position(|two| two == b"PG") {
        bytes.0 = &bytes.0[place + 2..];
        let Some(ticks) = bytes.number(4) else { break };
        let time = (ticks as Time + 45) / 90;
        let (Some(_), Some(kind), Some(length)) = (bytes.number(4), bytes.number(1), bytes.number(2)) else { break };
        let Some(body) = bytes.take(length) else { break };
        let mut body = Bytes(body);
        match kind {
            0x16 => {
                let Some((begun, is_start)) = begun(&mut body) else { continue };
                scene = begun;
                if is_start {
                    palettes.clear();
                    objects.clear();
                    is_new = true;
                }
            }
            0x14 => {
                let Some(name) = body.number(1) else { continue };
                body.number(1);
                let palette = palettes.entry(name).or_default();
                while let Some(&[colour, light, _, _, cover]) = body.take(5) {
                    let light = ((f64::from(light) - 16.0) * 255.0 / 219.0).clamp(0.0, 255.0) as u8;
                    palette.insert(usize::from(colour), Dot { light, cover });
                }
            }
            0x15 => {
                let (Some(name), Some(_), Some(flag)) = (body.number(2), body.number(1), body.number(1)) else { continue };
                is_new = true;
                if flag & 0x80 > 0 {
                    let (Some(_), Some(width), Some(height)) = (body.number(3), body.number(2), body.number(2)) else { continue };
                    objects.insert(name, Object { width, height, packed: body.0.to_vec() });
                } else if let Some(object) = objects.get_mut(&name) {
                    object.packed.extend(body.0);
                }
            }
            0x80 => {
                let canvas = composed(&scene, &palettes, &objects);
                let is_same = canvas.as_ref().zip(shown.as_ref()).is_some_and(|((_, canvas), (parts, dots))| {
                    *parts == scene.parts
                        && (!is_new || canvas.dots.iter().zip(dots).all(|(one, other)| one.light == other.light))
                });
                is_new = false;
                let last = painted.last_mut().filter(|last| last.end.is_none());
                if let (true, Some((top, canvas)), Some((_, dots))) = (is_same, &canvas, &mut shown) {
                    let cover = |dots: &[Dot]| dots.iter().map(|dot| u64::from(dot.cover)).sum::<u64>();
                    // While it fades in, its last look is the clearest.
                    if cover(&canvas.dots) > cover(dots)
                        && let Some((last, clear)) = last.zip(canvas.painted(time, None, (*top, scene.height)))
                    {
                        (last.dots, last.middle) = (clear.dots, clear.middle);
                        dots.clone_from(&canvas.dots);
                    }
                    continue;
                }
                if let Some(last) = last {
                    last.end = Some(time);
                }
                shown = canvas.and_then(|(top, canvas)| {
                    painted.push(canvas.painted(time, None, (top, scene.height))?);
                    Some((scene.parts.clone(), canvas.dots))
                });
            }
            _ => {}
        }
    }
    painted
}

/// Reads what a scene consists of, and whether nothing before it counts any more.
fn begun(body: &mut Bytes) -> Option<(Scene, bool)> {
    body.number(2)?;
    let height = body.number(2)?;
    body.number(3)?;
    let state = body.number(1)?;
    body.number(1)?;
    let palette = body.number(1)?;
    let count = body.number(1)?;
    let mut parts = Vec::new();
    for _ in 0..count {
        let name = body.number(2)?;
        body.number(1)?;
        let is_cut = body.number(1)? & 0x80 > 0;
        parts.push((name, body.number(2)?, body.number(2)?));
        if is_cut {
            body.number(8)?;
        }
    }
    Some((Scene { height, palette, parts }, state & 0x80 > 0))
}

/// All objects of a scene on one canvas, and how far below the top edge it begins.
fn composed(
    scene: &Scene,
    palettes: &HashMap<usize, HashMap<usize, Dot>>,
    objects: &HashMap<usize, Object>,
) -> Option<(usize, Canvas)> {
    let palette = palettes.get(&scene.palette)?;
    let parts: Vec<_> = scene.parts.iter().filter_map(|(name, x, y)| Some((objects.get(name)?, *x, *y))).collect();
    let left = parts.iter().map(|(_, x, _)| *x).min()?;
    let top = parts.iter().map(|(_, _, y)| *y).min()?;
    let right = parts.iter().map(|(object, x, _)| x + object.width).max()?;
    let bottom = parts.iter().map(|(object, _, y)| y + object.height).max()?;
    let mut canvas = Canvas::new(right - left, bottom - top)?;
    for (object, x, y) in parts {
        let colours = object.colours()?;
        for (row, colours) in colours.chunks_exact(object.width).enumerate() {
            let from = (y - top + row) * canvas.width + x - left;
            for (dot, colour) in canvas.dots[from..from + object.width].iter_mut().zip(colours) {
                let new = palette.get(&usize::from(*colour)).copied().unwrap_or_default();
                if new.cover > 0 {
                    *dot = new;
                }
            }
        }
    }
    Some((top, canvas))
}

/// The pictures of a DVD. `head` says how large the video is and what colours there are, if anybody noted it.
pub fn of_dvd(packets: &[Packet], head: &[u8], height: usize) -> Vec<Painted> {
    let head = String::from_utf8_lossy(head);
    let line = |name: &str| head.lines().find_map(|line| line.trim().strip_prefix(name));
    let height = line("size:").and_then(|size| size.split_once('x')?.1.trim().parse().ok()).unwrap_or(height);
    let palette: Vec<u8> = line("palette:")
        .map(|colours| colours.split(',').filter_map(|colour| u32::from_str_radix(colour.trim(), 16).ok()).map(light).collect())
        .unwrap_or_default();
    packets.iter().filter_map(|packet| picture(packet, &palette, height)).collect()
}

fn light(colour: u32) -> u8 {
    let [_, r, g, b] = colour.to_be_bytes().map(f64::from);
    (0.299 * r + 0.587 * g + 0.114 * b) as u8
}

fn picture(packet: &Packet, palette: &[u8], screen: usize) -> Option<Painted> {
    let bytes = &packet.bytes;
    let at = |place: usize| Bytes(bytes.get(place..)?).number(2);
    let mut control = at(2)?;
    let (mut begin, mut end) = (None, None);
    let (mut colours, mut covers) = ([0, 1, 2, 3], [0, 15, 15, 15]);
    let (mut area, mut fields) = (None, None);
    loop {
        // In 1024 parts of a second at 90000.
        let time = packet.begin + (at(control)? * 1024 / 90) as Time;
        let next = at(control + 2)?;
        let mut body = Bytes(bytes.get(control + 4..)?);
        while let Some(command) = body.number(1) {
            match command {
                0 | 1 => begin = begin.or(Some(time)),
                2 => end = Some(time),
                3 | 4 => {
                    let four = body.number(2)?;
                    let four = [four & 15, four >> 4 & 15, four >> 8 & 15, four >> 12 & 15];
                    // Some fade in: what covers most is what they come to.
                    if command == 3 {
                        colours = four;
                    } else if begin.is_none() || four.iter().sum::<usize>() > covers.iter().sum::<usize>() {
                        covers = four;
                    }
                }
                5 => {
                    let (across, down) = (body.number(3)?, body.number(3)?);
                    area = Some((across >> 12, across & 0xFFF, down >> 12, down & 0xFFF));
                }
                6 => fields = Some((body.number(2)?, body.number(2)?)),
                7 => {
                    let length = body.number(2)?;
                    body.take(length.checked_sub(2)?)?;
                }
                _ => break,
            }
        }
        if next <= control {
            break;
        }
        control = next;
    }
    let ((left, right, top, bottom), (even, odd)) = (area?, fields?);
    let mut canvas = Canvas::new((right + 1).checked_sub(left)?, (bottom + 1).checked_sub(top)?)?;
    let mut numbers = vec![0; canvas.dots.len()];
    for (field, from) in [even, odd].into_iter().enumerate() {
        unpack(bytes.get(from..)?, &mut numbers, canvas.width, field);
    }
    let covers = covers.map(|cover| (cover * 17) as u8);
    let lights = match palette.len() {
        16.. => colours.map(|colour| palette[colour]),
        _ => guessed(&numbers, canvas.width, covers),
    };
    for (dot, number) in canvas.dots.iter_mut().zip(numbers) {
        *dot = Dot { light: lights[number], cover: covers[number] };
    }
    let end = end.or(packet.end).filter(|&end| end > packet.begin);
    canvas.painted(begin.unwrap_or(packet.begin), end, (top, screen))
}

/// Reads half a byte after the other.
struct Halves<'a> {
    bytes: &'a [u8],
    place: usize,
}

impl Halves<'_> {
    fn next(&mut self) -> Option<usize> {
        let byte = self.bytes.get(self.place / 2)?;
        self.place += 1;
        Some(usize::from(if self.place % 2 == 1 { byte >> 4 } else { byte & 15 }))
    }

    /// How often a colour comes, and which.
    fn run(&mut self) -> Option<(usize, usize)> {
        let mut code = self.next()?;
        for least in [4, 16, 64] {
            if code >= least {
                break;
            }
            code = code << 4 | self.next()?;
        }
        // One without a number goes to the end of the row.
        Some((if code < 4 { usize::MAX } else { code >> 2 }, code & 3))
    }
}

/// Every second row, in runs of one of four colours.
fn unpack(packed: &[u8], numbers: &mut [usize], width: usize, first: usize) {
    let mut halves = Halves { bytes: packed, place: 0 };
    for row in numbers.chunks_exact_mut(width).skip(first).step_by(2) {
        let mut x = 0;
        while x < width {
            let Some((count, colour)) = halves.run() else { return };
            let end = x + count.min(width - x);
            row[x..end].fill(colour);
            x = end;
        }
        // Each row begins with a whole byte.
        halves.place = halves.place.next_multiple_of(2);
    }
}

/// Without the palette: the letters have the colour that touches the outside least.
fn guessed(numbers: &[usize], width: usize, covers: [u8; 4]) -> [u8; 4] {
    let (mut all, mut open) = ([0_u32; 4], [0_u32; 4]);
    for (at, &number) in numbers.iter().enumerate() {
        all[number] += 1;
        let beside = [at.checked_sub(1), at.checked_add(1), at.checked_sub(width), at.checked_add(width)];
        let is_open = beside.into_iter().flatten().filter_map(|at| numbers.get(at)).any(|&other| covers[other] < 128);
        open[number] += u32::from(is_open);
    }
    let share = |number: usize| f64::from(open[number]) / f64::from(all[number].max(1));
    let seen = (0..4).filter(|&number| covers[number] >= 128 && all[number] > 0);
    let letters = seen.min_by(|&one, &other| share(one).total_cmp(&share(other)));
    std::array::from_fn(|number| if Some(number) == letters { 255 } else { 0 })
}

/// Several pictures below each other are one page. Between more words a language is known better, and it takes less time.
struct Sheet {
    grey: Grey,
    /// Where each of the pictures lies: the first row and the one behind the last.
    rows: Vec<(usize, usize)>,
}

const GAP: usize = 40;

impl Sheet {
    fn of(pictures: &[Painted]) -> Self {
        let width = pictures.iter().map(|one| one.dots.width).max().unwrap_or(1) + 2 * GAP;
        let height = pictures.iter().map(|one| one.dots.height + GAP).sum::<usize>() + GAP;
        let mut dots = vec![255; width * height];
        let (mut top, mut rows) = (GAP, Vec::new());
        for Painted { dots: Grey { width: wide, height: high, dots: own }, .. } in pictures {
            for (row, own) in own.chunks_exact(*wide).enumerate() {
                let from = (top + row) * width + GAP;
                dots[from..from + wide].copy_from_slice(own);
            }
            rows.push((top, top + high));
            top += high + GAP;
        }
        Self { grey: Grey { width, height, dots }, rows }
    }

    /// The text of each picture, and whether Windows knows the language.
    fn read(&self, reader: &Reader) -> Result<Texts> {
        let text = reader.read(&self.grey)?;
        let to_sheet = text.to_picture(self.grey.width, self.grey.height);
        let mut pieces: Vec<Vec<Piece>> = vec![Vec::new(); self.rows.len()];
        for word in text.lines.into_iter().flatten() {
            let middle = to_sheet.apply((word.left + word.right) / 2.0, (word.top + word.bottom) / 2.0).y;
            let gap = GAP as f64 / 2.0;
            let is_in = |(top, bottom): &(usize, usize)| (*top as f64 - gap..*bottom as f64 + gap).contains(&middle);
            if let Some(at) = self.rows.iter().position(is_in) {
                pieces[at].push(word);
            }
        }
        let texts = pieces.into_iter().map(|pieces| {
            let dashes = self.dashes(&pieces);
            layout::text(pieces.into_iter().chain(dashes).collect())
        });
        Ok((texts.collect(), text.is_foreign))
    }

    /// The strokes before a line that show who speaks. The reader of Windows leaves many of them out.
    fn dashes(&self, words: &[Piece]) -> Vec<Piece> {
        let Grey { width, dots, .. } = &self.grey;
        let is_beside = |one: &Piece, other: &Piece| {
            one.top < (other.top + other.bottom) / 2.0 && one.bottom > (other.top + other.bottom) / 2.0
        };
        let is_first = |word: &&Piece| !words.iter().any(|other| other.left < word.left && is_beside(word, other));
        let mut found = Vec::new();
        for word in words.iter().filter(is_first).filter(|word| !word.text.starts_with(['-', '–', '—'])) {
            let high =
                words.iter().filter(|other| is_beside(word, other)).map(|other| other.bottom - other.top).fold(0.0, f64::max);
            let top = (word.top - high * 0.2).max(0.0) as usize;
            let bottom = ((word.bottom + high * 0.1) as usize).min(self.grey.height);
            let from = (word.left - high * 1.6).max(0.0) as usize;
            let to = (word.left - 1.0).max(0.0) as usize;
            let mut ink = (from..to).flat_map(|x| (top..bottom).map(move |y| (x, y))).filter(|(x, y)| dots[y * width + x] < 128);
            let Some(first) = ink.next() else { continue };
            let (mut left, mut right, mut above, mut below) = (first.0, first.0, first.1, first.1);
            for (x, y) in ink {
                (left, right, above, below) = (left.min(x), right.max(x), above.min(y), below.max(y));
            }
            let (wide, tall) = ((right - left + 1) as f64, (below - above + 1) as f64);
            let is_dash = wide > tall * 1.6 && tall < high * 0.3 && wide > high * 0.12 && wide < high * 1.3;
            if is_dash && above as f64 > word.top && (below as f64) < word.bottom - high * 0.1 {
                let (left, right) = (left as f64, right as f64);
                found.push(Piece { text: "- ".into(), left, top: word.top, right, bottom: word.bottom, of: Vec::new() });
            }
        }
        found
    }
}

/// What was read out of pictures.
#[derive(Default)]
pub struct Read {
    pub cues: Vec<Cue>,
    pub is_foreign: bool,
    /// How many pictures nothing was found in.
    pub empty: usize,
}

/// What stands in each picture of a sheet, and whether the reader does not know the language.
type Texts = (Vec<String>, bool);

/// Reads the letters in the pictures, several sheets at a time.
pub fn read(pictures: &[Painted], progress: Progress) -> Result<Read> {
    const MOST: usize = 4;
    const HIGHEST: usize = 3000;
    let mut sheets: Vec<(usize, &[Painted])> = Vec::new();
    let mut rest = pictures;
    while !rest.is_empty() {
        let mut height = 0;
        let fits = |one: &&Painted| {
            height += one.dots.height + GAP;
            height < HIGHEST
        };
        let (sheet, others) = rest.split_at(rest.iter().take_while(fits).count().max(1));
        sheets.push((pictures.len() - rest.len(), sheet));
        rest = others;
    }
    let hands = thread::available_parallelism().map_or(1, |all| all.get() / 2).clamp(1, MOST).min(sheets.len().max(1));
    let next = AtomicUsize::new(0);
    let work = |tell: mpsc::Sender<Result<(usize, Texts)>>| {
        let reader = Reader::new();
        while let Some(&(at, sheet)) = sheets.get(next.fetch_add(1, Ordering::Relaxed)) {
            let read = match &reader {
                Ok(reader) => Sheet::of(sheet).read(reader).map(|read| (at, read)),
                Err(_) => Err(Error::NoReader),
            };
            if tell.send(read).is_err() {
                break;
            }
        }
    };
    let mut texts: Vec<(usize, Texts)> = Vec::new();
    thread::scope(|scope| {
        let (tell, told) = mpsc::channel();
        for tell in std::iter::repeat_n(tell, hands) {
            scope.spawn(|| work(tell));
        }
        while texts.len() < sheets.len() {
            if progress(texts.len() as f32 / sheets.len() as f32).is_break() {
                return Err(Error::Stopped);
            }
            texts.push(told.recv().map_err(|_| Error::Broken)??);
        }
        Ok(())
    })?;
    texts.sort_by_key(|(at, _)| *at);
    let is_foreign = texts.iter().filter(|(_, (_, is_foreign))| *is_foreign).count() * 2 > texts.len();
    let mut read = Read { is_foreign, ..Read::default() };
    let texts = texts.into_iter().flat_map(|(_, (texts, _))| texts);
    for (at, (picture, text)) in pictures.iter().zip(texts).enumerate() {
        let text = tidy(&text);
        if text.is_empty() {
            read.empty += 1;
            continue;
        }
        let next = pictures.get(at + 1).map(|next| next.begin);
        let end = picture.end.or(next).unwrap_or(super::mend::NO_END);
        let mut cue = Cue { begin: picture.begin, end: next.map_or(end, |next| end.min(next)), ..Cue::default() };
        cue.push(&text, Look::default(), None);
        cue.place = Place { zone: if picture.middle < 0.35 { 8 } else { 2 }, at: None };
        // Parts of a disc repeat what stands there already.
        match read.cues.last_mut().filter(|last| last.end >= cue.begin && last.text() == text) {
            Some(last) => last.end = cue.end,
            None => read.cues.push(cue),
        }
    }
    Ok(read)
}

fn tidy(text: &str) -> String {
    let lines = text.lines().map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "));
    quoted(&lines.filter(|line| !line.is_empty()).collect::<Vec<_>>().join("\n"))
}

/// Straight and curved marks look nearly the same, and the reader takes one for the other; both ends of a quote are of one kind.
fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut opened = None;
    for sign in text.chars() {
        match (sign, opened) {
            ('"' | '“' | '„', None) => {
                opened = Some(sign);
                out.push(sign);
            }
            ('"' | '”' | '“', Some(first)) => {
                out.truncate(out.trim_end_matches(' ').len());
                out.push(if first == '"' {
                    '"'
                } else if first == '„' && sign == '“' {
                    '“'
                } else {
                    '”'
                });
                opened = None;
            }
            _ => out.push(sign),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(ticks: u32, kind: u8, body: &[u8]) -> Vec<u8> {
        let length = (body.len() as u16).to_be_bytes();
        [&b"PG"[..], &ticks.to_be_bytes(), &[0; 4], &[kind], &length, body].concat()
    }

    /// A light square of 2 by 2 with a dark edge around it, near the top of the video.
    fn disc() -> Vec<u8> {
        let scene = |count: u8| {
            let part: &[u8] = if count > 0 { &[0, 0, 0, 0, 0, 9, 0, 4] } else { &[] };
            [&[0, 100, 0, 100, 16, 0, 0, if count > 0 { 0x80 } else { 0 }, 0, 0, count][..], part].concat()
        };
        let edge = [0, 0x84, 1, 0, 0];
        let row = [1, 2, 2, 1, 0, 0];
        let packed = [&edge[..], &row, &row, &edge].concat();
        let object = [&[0, 0, 0, 0xC0, 0, 0, 26, 0, 4, 0, 4][..], &packed].concat();
        let palette = [0, 0, 1, 16, 128, 128, 255, 2, 235, 128, 128, 255];
        [
            segment(90_000, 0x16, &scene(1)),
            segment(90_000, 0x14, &palette),
            segment(90_000, 0x15, &object),
            segment(90_000, 0x80, &[]),
            segment(180_000, 0x16, &scene(0)),
            segment(180_000, 0x80, &[]),
        ]
        .concat()
    }

    #[test]
    fn a_disc_is_unpacked() {
        let painted = of_disc(&disc());
        assert_eq!(painted.len(), 1);
        let Painted { begin, end, dots, middle } = &painted[0];
        assert_eq!((*begin, *end, dots.width, dots.height), (1000, Some(2000), 4, 4));
        assert_eq!(dots.dots, [255, 255, 255, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 255, 255, 255]);
        assert!((middle - 0.06).abs() < 1e-9);
    }

    #[test]
    fn a_dvd_is_unpacked() {
        // Two rows: 1 of colour 1, 2 of colour 2 and 1 of colour 1; then colour 1 to the end.
        let packed = [0x5A, 0x50, 0x00, 0x01];
        let control = [0, 0, 0, 34, 3, 0x32, 0x10, 4, 0xFF, 0xF0, 5, 0, 0x90, 0x0C, 0, 0x40, 0x05, 6, 0, 4, 0, 6, 1, 255];
        let stop = [0, 88, 0, 34, 2, 255];
        let mut bytes = [&[0, 0, 0, 8][..], &packed].concat();
        bytes.extend([&control[..24], &[0, 0]].concat());
        bytes.extend(stop);
        let packet = |bytes: &[u8]| Packet { begin: 5000, end: None, bytes: bytes.to_vec() };
        let mut palette = String::from("size: 720x10\npalette: 000000, 000000, ffffff");
        palette.push_str(&", 000000".repeat(13));
        let painted = of_dvd(&[packet(&bytes)], palette.as_bytes(), 0);
        assert_eq!(painted.len(), 1);
        assert_eq!((painted[0].begin, painted[0].end), (5000, Some(6001)));
        assert_eq!((painted[0].dots.width, painted[0].dots.height), (4, 2));
        for length in 0..bytes.len() {
            of_dvd(&[packet(&bytes[..length])], b"", 576);
        }
    }

    #[test]
    fn damaged_discs_do_no_harm() {
        let whole = disc();
        for at in 0..whole.len() {
            of_disc(&whole[..at]);
            for byte in [0, 0x7F, 0xFF] {
                let mut damaged = whole.clone();
                damaged[at] = byte;
                of_disc(&damaged);
            }
        }
    }
}
