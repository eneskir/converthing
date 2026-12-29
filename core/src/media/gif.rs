//! Writes GIFs. Each picture gets the 256 colours that say it best, and only what changes since the one before is written.

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::ops::ControlFlow;
use std::path::Path;
use std::{iter, mem};

use crate::error::{Error, Result};

use super::dots::Dots;
use super::few::{Colour, Counts, painted};
use super::ffmpeg::Input;
use super::reel;
use crate::hands::beside;

/// What may be lost so that there are fewer bytes.
#[derive(Clone, Copy)]
pub struct Loss {
    /// Where a dot changes by so much or less, what was there before stays.
    pub unseen: u8,
    /// Whether a few dots get few colours. Each colour takes three bytes, in every picture anew.
    pub is_tight: bool,
}

/// Writes the pictures that FFmpeg makes of `input` with these filters. `shown` tells for how many hundredths of a second each
/// is seen, if at all; `plays` how often all of it is played, or 0 for forever. `go_on` hears how many pictures and bytes there
/// are by now.
pub fn write(
    input: &Input,
    filters: &[String],
    shown: impl Fn(usize) -> Option<u32>,
    (loss, plays): (Loss, u32),
    output: &Path,
    go_on: impl Fn(usize, u64) -> ControlFlow<()>,
) -> Result<Option<String>> {
    let mut movie = None;
    let complaint = reel::each(input, filters, &mut |number, pam| {
        let dots = Dots::read(pam).ok_or(Error::Lacks("picture"))?;
        if let Some(time) = shown(number) {
            if movie.is_none() {
                let side = |side: usize| u16::try_from(side).map_err(|_| Error::Unsupported("a GIF this large".into()));
                let out = BufWriter::new(File::create(output)?);
                movie = Some(Movie::new(out, side(dots.width)?, side(dots.height)?, loss, plays)?);
            }
            if let Some(movie) = &mut movie {
                movie.add(dots.bytes.as_chunks().0, time)?;
            }
        }
        let bytes = movie.as_ref().map_or(0, |movie| movie.bytes);
        if go_on(number + 1, bytes).is_break() { Err(Error::Stopped) } else { Ok(()) }
    })?;
    movie.ok_or(Error::Lacks("picture"))?.end()?;
    Ok(complaint)
}

/// Takes one picture after another. Each waits for the next, which decides how it goes away.
struct Movie<W> {
    out: W,
    width: usize,
    height: usize,
    loss: Loss,
    plays: u32,
    /// Of the pictures that are written.
    bytes: u64,
    moves: bool,
    /// Nothing is there yet, or the picture before went.
    is_empty: bool,
    /// What is there by now, as it was wanted when it was painted. A still picture does not need it.
    there: Vec<Colour>,
    waiting: Option<(Vec<Colour>, u32)>,
    ready: Vec<Picture>,
}

struct Picture {
    dots: Vec<Colour>,
    /// In hundredths of a second.
    shown: u32,
    /// The dots that are painted; where the others are, what was there before stays.
    changes: Vec<bool>,
    /// Whether the next one begins with nothing there.
    goes: bool,
    /// Programs do not agree on what is beside a picture that comes first.
    is_whole: bool,
}

/// A dot is there or not.
const HALF: u8 = 128;
const ALL: usize = 256;

impl<W: Write> Movie<W> {
    fn new(mut out: W, width: u16, height: u16, loss: Loss, plays: u32) -> Result<Self> {
        out.write_all(b"GIF89a")?;
        out.write_all(&[width.to_le_bytes(), height.to_le_bytes()].concat())?;
        out.write_all(&[0x70, 0, 0])?;
        let (width, height) = (usize::from(width), usize::from(height));
        Ok(Self {
            out,
            width,
            height,
            loss,
            plays,
            bytes: 0,
            moves: false,
            is_empty: true,
            there: Vec::new(),
            waiting: None,
            ready: Vec::new(),
        })
    }

    /// Shows this picture for so many hundredths of a second.
    fn add(&mut self, dots: &[Colour], shown: u32) -> Result<()> {
        let Some((before, time)) = &mut self.waiting else {
            self.waiting = Some((held(dots)?, shown));
            return Ok(());
        };
        if before == dots {
            *time += shown;
            return Ok(());
        }
        let goes = before.iter().zip(dots).any(|(before, after)| before[3] >= HALF && after[3] < HALF);
        if !mem::replace(&mut self.moves, true) {
            self.there = vec![[0; 4]; dots.len()];
            // How often it is played again; without a word it is played once.
            if self.plays != 1 {
                let again = (self.plays.saturating_sub(1).min(u32::from(u16::MAX)) as u16).to_le_bytes();
                self.out.write_all(b"\x21\xFF\x0BNETSCAPE2.0\x03\x01")?;
                self.out.write_all(&[again[0], again[1], 0])?;
            }
        }
        if let Some((before, time)) = self.waiting.replace((held(dots)?, shown)) {
            self.compare(before, time, goes)?;
        }
        Ok(())
    }

    fn end(mut self) -> Result<()> {
        if let Some((dots, shown)) = self.waiting.take() {
            self.compare(dots, shown, false)?;
        }
        self.write()?;
        self.out.write_all(&[0x3B])?;
        Ok(self.out.flush()?)
    }

    fn compare(&mut self, dots: Vec<Colour>, shown: u32, goes: bool) -> Result<()> {
        /// So many pictures are made beside each other, or as many as have so many dots.
        const HANDS: usize = 8;
        const DOTS: usize = 1 << 25;
        let is_same = |now: &Colour, before: &Colour| (0..3).all(|part| now[part].abs_diff(before[part]) <= self.loss.unseen);
        let there = self.there.iter().chain(iter::repeat(&[0; 4]));
        let changes = |(now, there): (&Colour, &Colour)| now[3] >= HALF && (there[3] < HALF || !is_same(now, there));
        let changes: Vec<bool> = dots.iter().zip(there).map(changes).collect();
        if goes {
            self.there.fill([0; 4]);
        } else {
            let changed = self.there.iter_mut().zip(&dots).zip(&changes).filter(|(_, changes)| **changes);
            changed.for_each(|((there, now), _)| *there = *now);
        }
        let many = (self.ready.len() + 1) * dots.len() >= DOTS;
        let is_whole = goes || mem::replace(&mut self.is_empty, goes);
        self.ready.push(Picture { dots, shown, changes, goes, is_whole });
        if many || self.ready.len() == HANDS { self.write() } else { Ok(()) }
    }

    fn write(&mut self) -> Result<()> {
        for block in beside(self.ready.len(), |number| self.ready[number].block(self.width, self.height, self.loss.is_tight)) {
            self.out.write_all(&block)?;
            self.bytes += block.len() as u64;
        }
        self.ready.clear();
        Ok(())
    }
}

/// A copy, if there is room for it in memory.
fn held(dots: &[Colour]) -> Result<Vec<Colour>> {
    let mut held = Vec::new();
    held.try_reserve_exact(dots.len()).map_err(|_| Error::NoMemory)?;
    held.extend_from_slice(dots);
    Ok(held)
}

impl Picture {
    fn block(&self, width: usize, height: usize, is_tight: bool) -> Vec<u8> {
        /// So many dots share a colour then, but some colours there have to be.
        const SHARE: usize = 16;
        const LEAST: usize = 16;
        let [left, top, right, below] = if self.is_whole { [0, 0, width, height] } else { self.edges(width) };
        let part = || (top..below).flat_map(|y| y * width + left..y * width + right);
        // The table grows by doubling, so the last places would be paid for and stay empty.
        let few = || (part().filter(|&at| self.changes[at]).count() / SHARE).clamp(LEAST, ALL);
        let most = if is_tight { 1 << few().ilog2() } else { ALL };
        let has_clear = part().any(|at| !self.changes[at]);
        let (table, places) = self.colours(width, height, most - usize::from(has_clear));
        let clear = if has_clear { table.len() as u8 } else { 0 };
        let places: Vec<u8> = part().map(|at| if self.changes[at] { places[at] } else { clear }).collect();

        let bits = (table.len() + usize::from(has_clear)).next_power_of_two().ilog2().max(1);
        let mut block = vec![0x21, 0xF9, 4, if self.goes { 0b1000 } else { 0b0100 } | u8::from(has_clear)];
        block.extend((self.shown.min(u32::from(u16::MAX)) as u16).to_le_bytes());
        block.extend([clear, 0, 0x2C]);
        block.extend([left, top, right - left, below - top].iter().flat_map(|&side| (side as u16).to_le_bytes()));
        block.push(0x80 | (bits - 1) as u8);
        let end = block.len() + (3 << bits);
        block.extend(table.iter().flatten());
        block.resize(end, 0);
        let bits = bits.max(2);
        block.push(bits as u8);
        for piece in packed(&places, bits).chunks(255) {
            block.push(piece.len() as u8);
            block.extend(piece);
        }
        block.push(0);
        block
    }

    /// The table of colours, and the place in it of each dot that is painted.
    fn colours(&self, width: usize, height: usize, most: usize) -> (Vec<[u8; 3]>, Vec<u8>) {
        let dot = |at: usize| self.changes[at].then(|| [self.dots[at][0], self.dots[at][1], self.dots[at][2]]);
        let mut few = HashSet::new();
        let mut last = None;
        for colour in (0..self.dots.len()).filter_map(dot) {
            if last != Some(colour) {
                few.insert(colour);
                last = Some(colour);
            }
            if few.len() > most {
                break;
            }
        }
        if few.len() <= most {
            let mut table: Vec<_> = few.into_iter().collect();
            table.sort_unstable();
            let place = |colour: [u8; 3]| table.binary_search(&colour).unwrap_or_default() as u8;
            let places = (0..self.dots.len()).map(|at| dot(at).map_or(0, place)).collect();
            return (table, places);
        }
        let whole = |[red, green, blue]: [u8; 3]| [red, green, blue, u8::MAX];
        let mut counts = Counts::default();
        (0..self.dots.len()).filter_map(dot).for_each(|colour| counts.add(whole(colour)));
        let best = counts.best(most);
        let places = painted(&best, (width, height), |at| dot(at).map(whole));
        (best.into_iter().map(|[red, green, blue, _]| [red, green, blue]).collect(), places)
    }

    /// The smallest part that holds everything that changes, at least one dot.
    fn edges(&self, width: usize) -> [usize; 4] {
        let mut edges = [width, usize::MAX, 0, 0];
        for (y, line) in self.changes.chunks_exact(width).enumerate() {
            let Some(first) = line.iter().position(|&changes| changes) else { continue };
            let last = line.iter().rposition(|&changes| changes).unwrap_or(first);
            edges = [edges[0].min(first), edges[1].min(y), edges[2].max(last + 1), y + 1];
        }
        if edges[2] == 0 { [0, 0, 1, 1] } else { edges }
    }
}

/// Codes for longer and longer rows of dots that were there before. When there is no code left it begins anew.
fn packed(places: &[u8], bits: u32) -> Vec<u8> {
    const LONGEST: u32 = 12;
    const SLOTS: usize = 1 << 14;
    const EMPTY: (u32, u32) = (u32::MAX, 0);
    let (clear, end) = (1 << bits, (1 << bits) + 1);
    let mut codes = Codes::default();
    let mut slots = vec![EMPTY; SLOTS];
    let (mut size, mut next) = (bits + 1, end + 1);
    codes.put(clear, size);
    let mut row = None;
    for &place in places {
        let Some(before) = row else {
            row = Some(u32::from(place));
            continue;
        };
        let longer = (before << 8) | u32::from(place);
        let mut slot = (longer.wrapping_mul(0x9E37_79B1) >> 18) as usize;
        while slots[slot] != EMPTY && slots[slot].0 != longer {
            slot = (slot + 1) % SLOTS;
        }
        if slots[slot] != EMPTY {
            row = Some(slots[slot].1);
            continue;
        }
        codes.put(before, size);
        row = Some(u32::from(place));
        if next < 1 << LONGEST {
            slots[slot] = (longer, next);
            // The one who reads it knows each code one later.
            size += u32::from(next == 1 << size);
            next += 1;
        } else {
            codes.put(clear, size);
            slots.fill(EMPTY);
            (size, next) = (bits + 1, end + 1);
        }
    }
    if let Some(row) = row {
        codes.put(row, size);
        size += u32::from(next == 1 << size && size < LONGEST);
    }
    codes.put(end, size);
    codes.bytes.push(codes.held as u8);
    codes.bytes
}

#[derive(Default)]
struct Codes {
    bytes: Vec<u8>,
    held: u32,
    count: u32,
}

impl Codes {
    fn put(&mut self, code: u32, size: u32) {
        self.held |= code << self.count;
        self.count += size;
        while self.count >= 8 {
            self.bytes.push(self.held as u8);
            self.held >>= 8;
            self.count -= 8;
        }
    }
}

/// For how many hundredths of a second each of these pictures is shown, which begin at these seconds and last so long. One that
/// follows too fast gets nothing: programs would show it for a tenth of a second.
pub fn schedule(times: &[(f64, f64)]) -> Vec<Option<u32>> {
    const SHORTEST: u32 = 2;
    let hundredths = |seconds: f64| (seconds * 100.0).round().max(0.0) as u32;
    let mut shown = vec![None; times.len()];
    let mut end = times.last().map_or(0, |(begin, length)| hundredths(begin + length));
    let mut kept: Vec<(usize, u32)> = Vec::new();
    for (number, (begin, _)) in times.iter().enumerate() {
        let begin = hundredths(*begin);
        if kept.last().is_none_or(|(_, before)| begin >= before + SHORTEST) {
            kept.push((number, begin));
        }
    }
    for (number, begin) in kept.into_iter().rev() {
        shown[number] = Some(end.saturating_sub(begin).max(SHORTEST));
        end = begin;
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unpacks the codes as a program that shows them does.
    fn unpacked(bytes: &[u8], bits: u32) -> Vec<u8> {
        let (clear, end) = (1_usize << bits, (1_usize << bits) + 1);
        let (mut held, mut count, mut size) = (0_u32, 0, bits + 1);
        let mut rows: Vec<Vec<u8>> = Vec::new();
        let mut before: Option<Vec<u8>> = None;
        let mut places = Vec::new();
        for &byte in bytes {
            held |= u32::from(byte) << count;
            count += 8;
            while count >= size {
                let code = (held & ((1 << size) - 1)) as usize;
                held >>= size;
                count -= size;
                if code == end {
                    return places;
                }
                if code == clear {
                    rows = (0..clear + 2).map(|place| vec![place as u8]).collect();
                    (size, before) = (bits + 1, None);
                    continue;
                }
                let mut row = rows.get(code).or(before.as_ref()).unwrap().clone();
                if code == rows.len() {
                    row.push(row[0]);
                }
                places.extend(&row);
                if let Some(mut before) = before.filter(|_| rows.len() < 4096) {
                    before.push(row[0]);
                    rows.push(before);
                    size += u32::from(rows.len() == 1 << size && size < 12);
                }
                before = Some(row);
            }
        }
        panic!("no end");
    }

    #[test]
    fn codes_come_back_however_many_there_are() {
        let mut noise = 7_u32;
        for (bits, count) in [(2, 0), (2, 1), (2, 700), (3, 5000), (8, 3), (8, 255), (8, 60_000)] {
            let mut next = || {
                noise = noise.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (noise >> 16) % (1 << bits)
            };
            let places: Vec<u8> = (0..count).map(|_| next() as u8).collect();
            assert_eq!(unpacked(&packed(&places, bits), bits), places, "{bits} bits, {count} dots");
            assert_eq!(unpacked(&packed(&vec![1; count], bits), bits), vec![1; count]);
        }
    }

    #[test]
    fn only_what_changes_is_written_and_what_goes_is_cleared() {
        let (red, blue, none) = ([200, 0, 0, 255], [0, 0, 200, 255], [0; 4]);
        let written = |pictures: &[[Colour; 6]]| {
            let mut out = Vec::new();
            let mut movie = Movie::new(&mut out, 3, 2, Loss { unseen: 1, is_tight: false }, 0).unwrap();
            pictures.iter().for_each(|dots| movie.add(dots, 5).unwrap());
            movie.end().unwrap();
            out
        };
        // How it goes away and whether some of it is clear, how long it is there, where it is and how large.
        let parts = |gif: &[u8]| -> Vec<Vec<u8>> {
            let begins = gif.windows(3).enumerate().filter(|(_, bytes)| *bytes == [0x21, 0xF9, 4]);
            begins.map(|(at, _)| [&gif[at + 3..at + 6], &gif[at + 9..at + 17]].concat()).collect()
        };
        let still = written(&[[red; 6]]);
        assert!(!still.windows(8).any(|words| words == b"NETSCAPE"));
        assert_eq!(parts(&still), [[4, 5, 0, 0, 0, 0, 0, 3, 0, 2, 0]]);
        let moved = written(&[[red; 6], [red; 6], [red, red, red, red, blue, red]]);
        assert_eq!(parts(&moved), [[4, 10, 0, 0, 0, 0, 0, 3, 0, 2, 0], [4, 5, 0, 1, 0, 1, 0, 1, 0, 1, 0]]);
        let half = written(&[[none, red, red, none, red, red]]);
        assert_eq!(parts(&half), [[5, 5, 0, 0, 0, 0, 0, 3, 0, 2, 0]]);
        let gone = written(&[[red; 6], [none, blue, blue, none, blue, blue]]);
        assert_eq!(parts(&gone), [[8, 5, 0, 0, 0, 0, 0, 3, 0, 2, 0], [5, 5, 0, 0, 0, 0, 0, 3, 0, 2, 0]]);
    }

    #[test]
    fn a_few_dots_get_few_colours_only_where_every_byte_counts() {
        let dots: Vec<Colour> = (0..40 * 16_u32).map(|at| [at as u8, (at / 4) as u8, (at / 16) as u8, 255]).collect();
        // The table's size stands in the byte before it.
        let [usual, tight] = [false, true].map(|is_tight| {
            let mut out = Vec::new();
            let mut movie = Movie::new(&mut out, 40, 16, Loss { unseen: 1, is_tight }, 0).unwrap();
            movie.add(&dots, 5).unwrap();
            movie.end().unwrap();
            (2 << (out[30] & 7), out.len())
        });
        assert!(usual.0 >= 128 && tight.0 == 32, "{usual:?} {tight:?}");
        assert!(tight.1 * 2 < usual.1, "{usual:?} {tight:?}");
    }

    #[test]
    fn pictures_that_follow_too_fast_are_left_out_and_the_time_stays() {
        assert_eq!(schedule(&[(0.0, 0.12), (0.12, 0.03), (0.15, 0.5)]), [Some(12), Some(3), Some(50)]);
        let fast: Vec<_> = (0..120).map(|number| (f64::from(number) / 120.0, 1.0 / 120.0)).collect();
        let shown = schedule(&fast);
        assert_eq!(shown.iter().flatten().sum::<u32>(), 100);
        assert!(shown.iter().flatten().all(|&shown| shown >= 2));
        assert_eq!(schedule(&[]), []);
    }
}
