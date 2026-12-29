//! What was unpacked last, from which later bytes are copied, and the filters that undo what was done to it before packing.

use std::collections::VecDeque;

use super::bits::{Fault, Result};

/// What was done to a piece so that it packs tighter.
#[derive(Clone, Debug, PartialEq)]
pub enum Undo {
    /// The bytes of each channel stand together, and each is told as the difference to the one before.
    Delta { channels: usize },
    /// The targets of calls in programs for Intel processors, and those of jumps too.
    Calls { and_jumps: bool, wraps: bool },
    /// The same for ARM.
    ArmCalls,
    /// The dots of a picture with three bytes each, told as the difference to what those around them let expect.
    Picture { row: usize, first: usize },
    /// Sound, told as the difference to what the samples before let expect.
    Sound { channels: usize },
}

struct Filter {
    /// Counted as `Window::position` counts.
    start: u64,
    length: usize,
    undo: Undo,
}

pub struct Window {
    ring: Vec<u8>,
    /// How many bytes were ever put in.
    position: u64,
    /// How many of them were handed on.
    told: u64,
    /// Where the file begins that is being unpacked.
    file: u64,
    filters: VecDeque<Filter>,
    ready: Vec<u8>,
    ready_at: usize,
}

impl Window {
    /// The longest piece a filter can have. Nothing may be overwritten before it was handed on.
    const LARGEST_FILTER: usize = 1 << 22;
    const LEAST: u64 = 1 << 23;
    /// So much is unpacked before it is handed on.
    const STEP: u64 = 1 << 17;

    /// Nothing is copied from farther away than `reach`.
    pub fn new(reach: u64) -> Result<Self> {
        let length = usize::try_from(reach.max(Self::LEAST).checked_next_power_of_two().ok_or(Fault::NoMemory)?);
        let length = length.map_err(|_| Fault::NoMemory)?;
        // Asked for first, as a file can name any size.
        Vec::<u8>::new().try_reserve_exact(length).map_err(|_| Fault::NoMemory)?;
        let (filters, ready) = (VecDeque::new(), Vec::new());
        Ok(Self { ring: vec![0; length], position: 0, told: 0, file: 0, filters, ready, ready_at: 0 })
    }

    pub fn holds(&self, reach: u64) -> bool {
        self.ring.len() as u64 >= reach
    }

    /// Another file begins, which can go on from the bytes of the one before.
    pub fn begin(&mut self, goes_on: bool) {
        if !goes_on {
            self.position = 0;
        }
        (self.told, self.file) = (self.position, self.position);
        self.filters.clear();
        self.ready.clear();
        self.ready_at = 0;
    }

    /// So many bytes of the file were unpacked.
    pub fn unpacked(&self) -> u64 {
        self.position - self.file
    }

    /// Takes back what was put in behind so many bytes of the file.
    pub fn shorten(&mut self, unpacked: u64) {
        self.position = self.position.min(self.file + unpacked);
    }

    fn place(&self, position: u64) -> usize {
        position as usize & (self.ring.len() - 1)
    }

    #[inline]
    pub fn put(&mut self, byte: u8) {
        let at = self.place(self.position);
        self.ring[at] = byte;
        self.position += 1;
    }

    #[inline]
    pub fn copy(&mut self, distance: u64, length: usize) -> Result<()> {
        if distance == 0 || distance > self.position || distance > self.ring.len() as u64 {
            return Err(Fault::Odd("it copies from before its beginning"));
        }
        let (from, to) = (self.place(self.position - distance), self.place(self.position));
        self.position += length as u64;
        if from.max(to) + length <= self.ring.len() && distance >= length as u64 {
            self.ring.copy_within(from..from + length, to);
            return Ok(());
        }
        let mask = self.ring.len() - 1;
        for step in 0..length {
            self.ring[(to + step) & mask] = self.ring[(from + step) & mask];
        }
        Ok(())
    }

    /// The filter works on bytes that begin so far behind the last one, and may not be unpacked yet.
    pub fn filter(&mut self, ahead: u64, length: usize, undo: Undo) -> Result<()> {
        const MOST: usize = 1 << 13;
        let start = self.position + ahead;
        let is_in_order = self.filters.back().is_none_or(|last| {
            let is_same = last.start == start && last.length == length;
            is_same || start >= last.start + last.length as u64
        });
        if length > Self::LARGEST_FILTER || self.filters.len() >= MOST || !is_in_order || start < self.told {
            return Err(Fault::Odd("its filters do not fit together"));
        }
        self.filters.push_back(Filter { start, length, undo });
        Ok(())
    }

    /// Whether enough was unpacked to hand it on. A filter needs its whole piece.
    pub fn is_full(&self) -> bool {
        match self.filters.front() {
            Some(filter) if filter.start <= self.told => self.position >= filter.start + filter.length as u64,
            _ => self.position >= self.told + Self::STEP,
        }
    }

    /// Hands on what is unpacked and needs no filter any more; 0 when there is none.
    pub fn give(&mut self, into: &mut [u8]) -> Result<usize> {
        loop {
            let ready = &self.ready[self.ready_at..];
            if !ready.is_empty() {
                let length = ready.len().min(into.len());
                into[..length].copy_from_slice(&ready[..length]);
                self.ready_at += length;
                return Ok(length);
            }
            let until = self.filters.front().map_or(self.position, |filter| filter.start.min(self.position));
            if until > self.told {
                let at = self.place(self.told);
                let length = ((until - self.told) as usize).min(into.len()).min(self.ring.len() - at);
                into[..length].copy_from_slice(&self.ring[at..at + length]);
                self.told += length as u64;
                return Ok(length);
            }
            let Some(Filter { start, length, .. }) = self.filters.front() else { return Ok(0) };
            let (start, length) = (*start, *length);
            if self.position < start + length as u64 {
                return Ok(0);
            }
            let at = self.place(start);
            let first = length.min(self.ring.len() - at);
            self.ready.clear();
            self.ready.extend(&self.ring[at..at + first]);
            self.ready.extend(&self.ring[..length - first]);
            self.ready_at = 0;
            while let Some(filter) = self.filters.pop_front_if(|filter| filter.start == start && filter.length == length) {
                filter.undo.run(&mut self.ready, start - self.file)?;
            }
            self.told = start + length as u64;
        }
    }

    /// Whether a filter waits for bytes that never came.
    pub fn has_open_filter(&self) -> bool {
        self.filters.iter().any(|filter| filter.length > 0)
    }
}

impl Undo {
    /// The piece begins `at` so many bytes behind the beginning of its file.
    fn run(&self, piece: &mut Vec<u8>, at: u64) -> Result<()> {
        let odd = Err(Fault::Odd("a filter cannot work like this"));
        match *self {
            Self::Delta { channels } => {
                if channels == 0 {
                    return odd;
                }
                *piece = by_channel(piece, channels, || {
                    let mut last = 0u8;
                    move |told| {
                        last = last.wrapping_sub(told);
                        last
                    }
                });
            }
            Self::Calls { and_jumps, wraps } => calls(piece, at, and_jumps, wraps),
            Self::ArmCalls => arm_calls(piece, at),
            Self::Picture { row, first } => {
                if row < 3 || first > 2 {
                    return odd;
                }
                *piece = picture(piece, row, first);
            }
            Self::Sound { channels } => {
                if channels == 0 {
                    return odd;
                }
                *piece = by_channel(piece, channels, || {
                    let mut sound = Sound::default();
                    move |told| sound.next(told)
                });
            }
        }
        Ok(())
    }
}

/// Reads the channels one behind the other and puts them between each other. `undo` makes what undoes one channel.
fn by_channel<F: FnMut(u8) -> u8>(piece: &[u8], channels: usize, undo: impl Fn() -> F) -> Vec<u8> {
    let (mut made, mut from) = (vec![0; piece.len()], piece.iter());
    for channel in 0..channels.min(piece.len()) {
        let mut undo = undo();
        for at in (channel..piece.len()).step_by(channels) {
            made[at] = undo(*from.next().unwrap_or(&0));
        }
    }
    made
}

fn word(bytes: &[u8]) -> u32 {
    bytes.first_chunk().copied().map_or(0, u32::from_le_bytes)
}

/// Targets that were counted from the beginning of the file count from the call again.
fn calls(piece: &mut [u8], at: u64, and_jumps: bool, wraps: bool) {
    const SPAN: u32 = 1 << 24;
    let mut place = 0;
    while place + 4 < piece.len() {
        let is_call = piece[place] == 0xE8 || and_jumps && piece[place] == 0xE9;
        place += 1;
        if !is_call {
            continue;
        }
        let here = (at as u32).wrapping_add(place as u32);
        let here = if wraps { here % SPAN } else { here };
        let target = word(&piece[place..]);
        let meant = if target < SPAN {
            target.wrapping_sub(here)
        } else if target >= 1 << 31 && target.wrapping_add(here) < 1 << 31 {
            target.wrapping_add(SPAN)
        } else {
            target
        };
        piece[place..place + 4].copy_from_slice(&meant.to_le_bytes());
        place += 4;
    }
}

fn arm_calls(piece: &mut [u8], at: u64) {
    const ALWAYS_CALL: u8 = 0xEB;
    for (index, order) in piece.chunks_exact_mut(4).enumerate() {
        if order[3] == ALWAYS_CALL {
            let here = ((at + index as u64 * 4) / 4) as u32;
            let target = (word(order) & 0xFF_FFFF).wrapping_sub(here);
            order[..3].copy_from_slice(&target.to_le_bytes()[..3]);
        }
    }
}

/// Of the dots to the left, above, and above that, the one is expected that is nearest to where the three lead.
fn picture(piece: &[u8], row: usize, first: usize) -> Vec<u8> {
    let mut made = vec![0u8; piece.len()];
    let mut from = piece.iter();
    for channel in 0..3 {
        let mut left = 0u8;
        for at in (channel..piece.len()).step_by(3) {
            let expected = match at.checked_sub(row) {
                Some(corner) => {
                    let (corner, above) = (i32::from(made[corner]), i32::from(made[corner + 3]));
                    let before = i32::from(left);
                    let lead = before + above - corner;
                    [before, above, corner].into_iter().min_by_key(|dot| (lead - dot).abs()).unwrap_or(0) as u8
                }
                None => left,
            };
            left = expected.wrapping_sub(*from.next().unwrap_or(&0));
            made[at] = left;
        }
    }
    // Red and blue were told as the difference to green.
    for at in (first..piece.len().saturating_sub(2)).step_by(3) {
        let green = made[at + 1];
        made[at] = made[at].wrapping_add(green);
        made[at + 2] = made[at + 2].wrapping_add(green);
    }
    made
}

/// What one channel of a sound is expected to do next. The weights follow whichever guess was the best one lately.
#[derive(Default)]
struct Sound {
    weights: [i32; 3],
    steps: [i32; 3],
    last_step: i32,
    last: u8,
    errors: [u32; 7],
    count: u32,
}

impl Sound {
    const LOOKS_BACK: u32 = 32;

    fn next(&mut self, told: u8) -> u8 {
        self.steps = [self.last_step, self.last_step - self.steps[0], self.steps[1]];
        let sum: i32 = self.weights.iter().zip(self.steps).map(|(weight, step)| weight * step).sum();
        let expected = (8 * i32::from(self.last) + sum) >> 3;
        let made = (expected as u8).wrapping_sub(told);
        let error = i32::from(told as i8) << 3;
        self.errors[0] += error.unsigned_abs();
        for (pair, step) in self.errors[1..].chunks_exact_mut(2).zip(self.steps) {
            pair[0] += (error - step).unsigned_abs();
            pair[1] += (error + step).unsigned_abs();
        }
        self.last_step = i32::from(made.wrapping_sub(self.last) as i8);
        self.last = made;
        if self.count.is_multiple_of(Self::LOOKS_BACK) {
            let best = (0..self.errors.len()).min_by_key(|&at| self.errors[at]).unwrap_or(0);
            self.errors = [0; 7];
            if let Some(at) = best.checked_sub(1) {
                let weight = &mut self.weights[at / 2];
                match at % 2 {
                    0 if *weight >= -16 => *weight -= 1,
                    1 if *weight < 16 => *weight += 1,
                    _ => {}
                }
            }
        }
        self.count = self.count.wrapping_add(1);
        made
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(window: &mut Window) -> Vec<u8> {
        let (mut all, mut block) = (Vec::new(), [0; 1000]);
        loop {
            match window.give(&mut block).unwrap() {
                0 => return all,
                length => all.extend(&block[..length]),
            }
        }
    }

    #[test]
    fn copies_can_run_over_themselves_and_over_the_end_of_the_memory() {
        let mut window = Window::new(1).unwrap();
        window.begin(false);
        assert!(window.copy(1, 3).is_err());
        b"abc".iter().for_each(|byte| window.put(*byte));
        window.copy(2, 5).unwrap();
        assert_eq!(all(&mut window), b"abcbcbcb");
        let mut wanted = 0;
        while wanted < Window::LEAST + 5000 {
            window.copy(8, 4096).unwrap();
            wanted += 4096;
            assert!(all(&mut window).chunks(8).all(|part| part == b"abcbcbcb"));
        }
        window.begin(false);
        assert!(window.copy(1, 1).is_err(), "nothing of the file before is left");
    }

    #[test]
    fn a_filter_waits_for_its_whole_piece() {
        let mut window = Window::new(1).unwrap();
        window.begin(false);
        window.filter(1, 4, Undo::Delta { channels: 2 }).unwrap();
        window.filter(1, 4, Undo::Delta { channels: 1 }).unwrap();
        assert!(window.filter(3, 9, Undo::ArmCalls).is_err(), "it begins inside another one");
        b"x\x01\x01\x01".iter().for_each(|byte| window.put(*byte));
        assert_eq!(all(&mut window), b"x");
        assert!(window.has_open_filter());
        b"\x01yz".iter().for_each(|byte| window.put(*byte));
        // Two channels of 255 and 254 each, and then differences once more.
        assert_eq!(all(&mut window), [&[1, 2, 4, 6][..], b"yz"].concat());
        assert!(!window.has_open_filter());
    }

    #[test]
    fn a_picture_is_led_by_the_dots_around_it() {
        // Two rows of two dots. Green begins with 10 and is 20 more in the second row; red and blue follow it.
        let made = picture(&[0, 0, 0, 0, 246, 0, 236, 0, 0, 0, 0, 0], 9, 0);
        assert_eq!(made, [[10; 6], [30; 6]].concat());
    }

    #[test]
    fn odd_settings_of_filters_are_refused() {
        for undo in [Undo::Delta { channels: 0 }, Undo::Picture { row: 2, first: 0 }, Undo::Sound { channels: 0 }] {
            assert!(undo.run(&mut vec![0; 9], 0).is_err(), "{undo:?}");
        }
        for undo in [
            Undo::Delta { channels: 1 << 30 },
            Undo::Picture { row: 1 << 30, first: 2 },
            Undo::Sound { channels: 40 },
            Undo::Calls { and_jumps: true, wraps: true },
            Undo::ArmCalls,
        ] {
            for length in 0..12 {
                undo.run(&mut vec![0xE8; length], u64::MAX - 20).unwrap();
            }
        }
    }
}
