//! The model that guesses each byte from those before it: PPMd, variant H, by Dmitry Shkarin, who gave it to the public.
//!
//! All it knows lies in one block of memory of a fixed size. When that is full it begins anew, so both sides have to give
//! out its room in exactly the same order.

use super::bits::{Bits, Fault, Result};

const UNIT: u32 = 12;
const LARGEST_FREQUENCY: u32 = 124;
const PERIOD: u32 = 7;
const WHOLE: u32 = 1 << 14;
const SIZES: usize = 38;
const MOST_ORDER: usize = 64;

/// Where one of its parts lies in the memory; 0 for none.
type Place = u32;

/// Says how often what was guessed did not come, for contexts that are alike.
#[derive(Clone, Copy, Default)]
struct Missed {
    sum: u16,
    shift: u8,
    count: u8,
}

impl Missed {
    fn learn(&mut self) {
        if u32::from(self.shift) < PERIOD {
            self.count = self.count.wrapping_sub(1);
            if self.count == 0 {
                self.sum = self.sum.wrapping_shl(1);
                self.count = 3u8.wrapping_shl(self.shift.into());
                self.shift += 1;
            }
        }
    }
}

/// Reads numbers whose likely values take less room.
pub trait Numbers {
    /// Where in `whole` the next one lies.
    fn at(&mut self, whole: u32) -> Result<u32>;
    /// Goes on behind the one that has this part of the whole that was asked for last.
    fn pass(&mut self, start: u32, length: u32) -> Result<()>;
    /// Whether it lies in the first `part` of `WHOLE`, and goes on behind it.
    fn is_in(&mut self, part: u32) -> Result<bool>;
}

pub struct Coder {
    low: u32,
    code: u32,
    range: u32,
}

impl Coder {
    pub fn new(bits: &mut Bits) -> Result<Self> {
        Ok(Self { low: 0, code: bits.take(32)?, range: u32::MAX })
    }

    pub fn on<'a>(&'a mut self, bits: &'a mut Bits) -> impl Numbers + 'a {
        On { coder: self, bits }
    }
}

struct On<'a> {
    coder: &'a mut Coder,
    bits: &'a mut Bits,
}

impl Numbers for On<'_> {
    fn at(&mut self, whole: u32) -> Result<u32> {
        let coder = &mut self.coder;
        const ODD: Fault = Fault::Odd("its numbers do not fit together");
        coder.range = coder.range.checked_div(whole).ok_or(ODD)?;
        coder.code.wrapping_sub(coder.low).checked_div(coder.range).ok_or(ODD)
    }

    fn pass(&mut self, start: u32, length: u32) -> Result<()> {
        const TOP: u32 = 1 << 24;
        const LEAST: u32 = 1 << 15;
        let coder = &mut self.coder;
        coder.low = coder.low.wrapping_add(start.wrapping_mul(coder.range));
        coder.range = coder.range.wrapping_mul(length);
        loop {
            if coder.low ^ coder.low.wrapping_add(coder.range) >= TOP {
                if coder.range >= LEAST {
                    return Ok(());
                }
                coder.range = coder.low.wrapping_neg() & (LEAST - 1);
            }
            coder.code = coder.code << 8 | self.bits.take(8)?;
            coder.range <<= 8;
            coder.low <<= 8;
        }
    }

    fn is_in(&mut self, part: u32) -> Result<bool> {
        let is_in = self.at(WHOLE)? < part;
        if is_in {
            self.pass(0, part)?
        } else {
            self.pass(part, WHOLE - part)?
        }
        Ok(is_in)
    }
}

/// How the memory is given out: pieces of 38 sizes, each with a list of free ones.
struct Room {
    bytes: Vec<u8>,
    free: [Place; SIZES],
    /// Units in a piece of each size, and the smallest size for so many units, less one.
    units: [u32; SIZES],
    sizes: [u8; 128],
    /// Bytes that were seen lie at the beginning, and grow towards the units.
    text: Place,
    units_start: Place,
    low: Place,
    high: Place,
    glue_in: u32,
}

impl Room {
    /// 0 stands for no place.
    const START: Place = 4;

    fn new(length: usize) -> Result<Self> {
        // Asked for first, as a file can name any size. What is not used costs nothing.
        let length = length + (Self::START + UNIT) as usize;
        Vec::<u8>::new().try_reserve_exact(length).map_err(|_| Fault::NoMemory)?;
        let (mut units, mut sizes, mut count) = ([0; SIZES], [0; 128], 0);
        for (size, units) in units.iter_mut().enumerate() {
            let step = if size >= 12 { 4 } else { size / 4 + 1 };
            sizes[count..count + step].fill(size as u8);
            count += step;
            *units = count as u32;
        }
        Ok(Self { bytes: vec![0; length], free: [0; SIZES], units, sizes, text: 0, units_start: 0, low: 0, high: 0, glue_in: 0 })
    }

    fn length(&self) -> u32 {
        self.bytes.len() as u32 - Self::START - UNIT
    }

    fn begin(&mut self) {
        self.free = [0; SIZES];
        self.text = Self::START;
        self.high = self.text + self.length();
        self.low = self.high - self.length() / 8 / UNIT * 7 * UNIT;
        self.units_start = self.low;
        self.glue_in = 0;
    }

    fn byte(&self, at: Place) -> u8 {
        self.bytes[at as usize]
    }

    fn set_byte(&mut self, at: Place, byte: u8) {
        self.bytes[at as usize] = byte;
    }

    fn half(&self, at: Place) -> u16 {
        let at = at as usize;
        u16::from_le_bytes([self.bytes[at], self.bytes[at + 1]])
    }

    fn set_half(&mut self, at: Place, value: u16) {
        self.bytes[at as usize..at as usize + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn word(&self, at: Place) -> u32 {
        self.bytes[at as usize..].first_chunk().copied().map_or(0, u32::from_le_bytes)
    }

    fn set_word(&mut self, at: Place, value: u32) {
        self.bytes[at as usize..at as usize + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn copy(&mut self, from: Place, to: Place, length: u32) {
        self.bytes.copy_within(from as usize..(from + length) as usize, to as usize);
    }

    fn size_for(&self, units: u32) -> usize {
        self.sizes[units as usize - 1].into()
    }

    fn give_back(&mut self, piece: Place, size: usize) {
        self.set_word(piece, self.free[size]);
        self.free[size] = piece;
    }

    fn take_free(&mut self, size: usize) -> Place {
        let piece = self.free[size];
        self.free[size] = self.word(piece);
        piece
    }

    /// Gives back what is left of so many units when no size has as many.
    fn give_back_units(&mut self, piece: Place, units: u32) {
        let mut size = self.size_for(units);
        if self.units[size] != units {
            size -= 1;
            let first = self.units[size];
            self.give_back(piece + first * UNIT, (units - first - 1) as usize);
        }
        self.give_back(piece, size);
    }

    fn split(&mut self, piece: Place, from: usize, to: usize) {
        self.give_back_units(piece + self.units[to] * UNIT, self.units[from] - self.units[to]);
    }

    /// Joins free pieces that lie beside each other.
    fn glue(&mut self) {
        // While that happens a free piece begins with 0, which no used one does, and then its units, the next and the one before.
        const UNITS: u32 = 2;
        const NEXT: u32 = 4;
        const BEFORE: u32 = 8;
        const MOST_UNITS: u32 = 0x1_0000;
        const LARGEST: u32 = 128;
        let head = Self::START + self.length();
        self.glue_in = 255;
        let mut last = head;
        for size in 0..SIZES {
            let mut next = std::mem::take(&mut self.free[size]);
            while next != 0 {
                self.set_word(next + NEXT, last);
                self.set_word(last + BEFORE, next);
                last = next;
                next = self.word(last);
                self.set_half(last, 0);
                self.set_half(last + UNITS, self.units[size] as u16);
            }
        }
        self.set_half(head, 1);
        self.set_word(head + NEXT, last);
        self.set_word(last + BEFORE, head);
        if self.low != self.high {
            self.set_half(self.low, 1);
        }
        let mut piece = last;
        while piece != head {
            let mut units = u32::from(self.half(piece + UNITS));
            loop {
                let beside = piece + units * UNIT;
                units += u32::from(self.half(beside + UNITS));
                if self.half(beside) != 0 || units >= MOST_UNITS {
                    break;
                }
                let (before, next) = (self.word(beside + BEFORE), self.word(beside + NEXT));
                self.set_word(before + NEXT, next);
                self.set_word(next + BEFORE, before);
                self.set_half(piece + UNITS, units as u16);
            }
            piece = self.word(piece + NEXT);
        }
        let mut piece = self.word(head + NEXT);
        while piece != head {
            let next = self.word(piece + NEXT);
            let mut units = u32::from(self.half(piece + UNITS));
            while units > LARGEST {
                self.give_back(piece, SIZES - 1);
                piece += LARGEST * UNIT;
                units -= LARGEST;
            }
            self.give_back_units(piece, units);
            piece = next;
        }
    }

    /// None when the memory is full.
    fn take_rare(&mut self, size: usize) -> Option<Place> {
        if self.glue_in == 0 {
            self.glue();
            if self.free[size] != 0 {
                return Some(self.take_free(size));
            }
        }
        let Some(larger) = (size + 1..SIZES).find(|&larger| self.free[larger] != 0) else {
            let length = self.units[size] * UNIT;
            self.glue_in = self.glue_in.wrapping_sub(1);
            if self.units_start - self.text <= length {
                return None;
            }
            self.units_start -= length;
            return Some(self.units_start);
        };
        let piece = self.take_free(larger);
        self.split(piece, larger, size);
        Some(piece)
    }

    fn take(&mut self, size: usize) -> Option<Place> {
        if self.free[size] != 0 {
            return Some(self.take_free(size));
        }
        let length = self.units[size] * UNIT;
        if length <= self.high - self.low {
            self.low += length;
            return Some(self.low - length);
        }
        self.take_rare(size)
    }

    fn take_context(&mut self) -> Option<Place> {
        if self.high != self.low {
            self.high -= UNIT;
            Some(self.high)
        } else if self.free[0] != 0 {
            Some(self.take_free(0))
        } else {
            self.take_rare(0)
        }
    }

    fn shrink(&mut self, piece: Place, from: u32, to: u32) -> Place {
        let (old, new) = (self.size_for(from), self.size_for(to));
        if old == new {
            return piece;
        }
        if self.free[new] != 0 {
            let other = self.take_free(new);
            self.copy(piece, other, to * UNIT);
            self.give_back(piece, old);
            return other;
        }
        self.split(piece, old, new);
        piece
    }
}

/// What came after some bytes, and how often.
#[derive(Clone, Copy)]
struct State {
    byte: u8,
    frequency: u8,
    /// The context after this byte, or where it lies in the text while there is none.
    next: Place,
}

const STATE: u32 = 6;

impl Room {
    fn state(&self, at: Place) -> State {
        State { byte: self.byte(at), frequency: self.byte(at + 1), next: self.word(at + 2) }
    }

    fn set_state(&mut self, at: Place, state: State) {
        self.set_byte(at, state.byte);
        self.set_byte(at + 1, state.frequency);
        self.set_word(at + 2, state.next);
    }

    fn frequency(&self, state: Place) -> u32 {
        self.byte(state + 1).into()
    }

    fn set_frequency(&mut self, state: Place, frequency: u32) {
        self.set_byte(state + 1, frequency as u8);
    }

    fn next(&self, state: Place) -> Place {
        self.word(state + 2)
    }

    fn set_next(&mut self, state: Place, next: Place) {
        self.set_word(state + 2, next);
    }

    fn swap(&mut self, one: Place, other: Place) {
        let (first, second) = (self.state(one), self.state(other));
        self.set_state(one, second);
        self.set_state(other, first);
    }

    // A context has the number of its states, the sum of their frequencies, where they lie, and the context without its
    // first byte. A single state stands in the place of the sum and the list.
    fn count(&self, context: Place) -> u32 {
        self.half(context).into()
    }

    fn set_count(&mut self, context: Place, count: u32) {
        self.set_half(context, count as u16);
    }

    fn sum(&self, context: Place) -> u32 {
        self.half(context + 2).into()
    }

    fn set_sum(&mut self, context: Place, sum: u32) {
        self.set_half(context + 2, sum as u16);
    }

    fn only(context: Place) -> Place {
        context + 2
    }

    fn states(&self, context: Place) -> Place {
        self.word(context + 4)
    }

    fn set_states(&mut self, context: Place, states: Place) {
        self.set_word(context + 4, states);
    }

    fn shorter(&self, context: Place) -> Place {
        self.word(context + 8)
    }

    fn set_shorter(&mut self, context: Place, shorter: Place) {
        self.set_word(context + 8, shorter);
    }

    /// The state of this byte, which the context has.
    fn state_of(&self, context: Place, byte: u8) -> Place {
        if self.count(context) == 1 {
            return Self::only(context);
        }
        let mut state = self.states(context);
        while self.byte(state) != byte {
            state += STATE;
        }
        state
    }
}

pub struct Model {
    room: Room,
    context: Place,
    /// The one with the most bytes.
    longest: Place,
    /// The state that was read last.
    found: Place,
    order: u32,
    order_fall: u32,
    escape: u32,
    was_guessed: u32,
    run: i32,
    first_run: i32,
    is_high: u32,
    /// For contexts with a single state: how sure that one is.
    single: Vec<[u16; 64]>,
    missed: [[Missed; 16]; 25],
    group_of_missed: [u8; 256],
    group_of_count: [u8; 256],
}

/// Letters and what is above them.
fn is_high(byte: u8) -> u32 {
    if byte >= 0x40 { 8 } else { 0 }
}

impl Model {
    pub fn new(length: usize) -> Result<Self> {
        let mut group_of_missed = [0; 256];
        let (mut group, mut left) = (3u8, 1);
        for (at, place) in group_of_missed.iter_mut().enumerate() {
            if at < 3 {
                *place = at as u8;
                continue;
            }
            *place = group;
            left -= 1;
            if left == 0 {
                group += 1;
                left = i32::from(group) - 2;
            }
        }
        let group_of_count = std::array::from_fn(|at| match at {
            0 => 0,
            1 => 2,
            2..11 => 4,
            _ => 6,
        });
        Ok(Self {
            room: Room::new(length)?,
            context: 0,
            longest: 0,
            found: 0,
            order: 0,
            order_fall: 0,
            escape: 0,
            was_guessed: 0,
            run: 0,
            first_run: 0,
            is_high: 0,
            single: vec![[0; 64]; 128],
            missed: [[Missed::default(); 16]; 25],
            group_of_missed,
            group_of_count,
        })
    }

    pub fn room(&self) -> usize {
        self.room.length() as usize
    }

    /// Forgets everything. It looks at most at so many bytes before each.
    pub fn begin(&mut self, order: usize) -> Result<()> {
        if !(2..=MOST_ORDER).contains(&order) {
            return Err(Fault::Odd("its model is too long"));
        }
        self.order = order as u32;
        self.restart();
        Ok(())
    }

    fn restart(&mut self) {
        const FIRST: [u16; 8] = [0x3CDD, 0x1F3F, 0x59BF, 0x48F3, 0x64A1, 0x5ABC, 0x6632, 0x6051];
        let room = &mut self.room;
        room.begin();
        self.order_fall = self.order;
        self.first_run = -(self.order.min(12) as i32) - 1;
        self.run = self.first_run;
        self.was_guessed = 0;

        room.high -= UNIT;
        self.context = room.high;
        self.longest = self.context;
        self.found = room.low;
        room.low += 256 / 2 * UNIT;
        room.set_shorter(self.context, 0);
        room.set_count(self.context, 256);
        room.set_sum(self.context, 257);
        room.set_states(self.context, self.found);
        for byte in 0..=255 {
            room.set_state(self.found + u32::from(byte) * STATE, State { byte, frequency: 1, next: 0 });
        }
        for (frequency, row) in self.single.iter_mut().enumerate() {
            for (at, sure) in row.iter_mut().enumerate() {
                *sure = WHOLE as u16 - FIRST[at % 8] / (frequency as u16 + 2);
            }
        }
        for (group, row) in self.missed.iter_mut().enumerate() {
            let shift = PERIOD as u8 - 4;
            row.fill(Missed { sum: (5 * group as u16 + 10) << shift, shift, count: 4 });
        }
    }

    /// Gives every context on the way down that lacks one a context for the byte that was found.
    fn grow(&mut self, skips_first: bool) -> Option<Place> {
        let room = &mut self.room;
        let found = room.state(self.found);
        let (mut context, mut waiting, mut count) = (self.context, [0; MOST_ORDER + 1], 0);
        if !skips_first {
            waiting[count] = self.found;
            count += 1;
        }
        while room.shorter(context) != 0 {
            context = room.shorter(context);
            let state = room.state_of(context, found.byte);
            if room.next(state) != found.next {
                context = room.next(state);
                if count == 0 {
                    return Some(context);
                }
                break;
            }
            waiting[count] = state;
            count += 1;
        }
        let byte = room.byte(found.next);
        let state = room.state_of(context, byte);
        let mut frequency = room.frequency(state);
        if room.count(context) != 1 {
            let own = frequency - 1;
            let others = room.sum(context) - room.count(context) - own;
            frequency =
                1 + if 2 * own <= others { u32::from(5 * own > others) } else { (2 * own + 3 * others - 1) / (2 * others) };
        }
        let state = State { byte, frequency: frequency as u8, next: found.next + 1 };
        for &before in waiting[..count].iter().rev() {
            let made = room.take_context()?;
            room.set_count(made, 1);
            room.set_state(Room::only(made), state);
            room.set_shorter(made, context);
            room.set_next(before, made);
            context = made;
        }
        Some(context)
    }

    fn learn(&mut self) {
        if self.learned().is_none() {
            self.restart();
        }
    }

    /// None when the memory is full.
    fn learned(&mut self) -> Option<()> {
        let room = &mut self.room;
        let found = room.state(self.found);
        let shorter = room.shorter(self.context);
        if u32::from(found.frequency) < LARGEST_FREQUENCY / 4 && shorter != 0 {
            let mut state = room.state_of(shorter, found.byte);
            if room.count(shorter) == 1 {
                if room.frequency(state) < 32 {
                    room.set_frequency(state, room.frequency(state) + 1);
                }
            } else {
                if state != room.states(shorter) && room.frequency(state) >= room.frequency(state - STATE) {
                    room.swap(state, state - STATE);
                    state -= STATE;
                }
                if room.frequency(state) < LARGEST_FREQUENCY - 9 {
                    room.set_frequency(state, room.frequency(state) + 2);
                    room.set_sum(shorter, room.sum(shorter) + 2);
                }
            }
        }
        if self.order_fall == 0 {
            self.context = self.grow(true)?;
            self.longest = self.context;
            self.room.set_next(self.found, self.context);
            return Some(());
        }
        room.set_byte(room.text, found.byte);
        room.text += 1;
        let mut new = room.text;
        if room.text >= room.units_start {
            return None;
        }
        let mut next = found.next;
        if next == 0 {
            room.set_next(self.found, new);
            next = self.context;
        } else {
            // It lies in the text while there is no context.
            if next <= new {
                next = self.grow(false)?;
            }
            self.order_fall -= 1;
            if self.order_fall == 0 {
                new = next;
                self.room.text -= u32::from(self.longest != self.context);
            }
        }

        let room = &mut self.room;
        let found_frequency = room.frequency(self.found);
        let count = room.count(self.context);
        let others = room.sum(self.context).wrapping_sub(count).wrapping_sub(found_frequency.wrapping_sub(1));
        let mut context = self.longest;
        while context != self.context {
            let own = room.count(context);
            if own == 1 {
                let list = room.take(0)?;
                let mut state = room.state(Room::only(context));
                let frequency = u32::from(state.frequency);
                let frequency = if frequency < LARGEST_FREQUENCY / 4 - 1 { frequency * 2 } else { LARGEST_FREQUENCY - 4 };
                state.frequency = frequency as u8;
                room.set_state(list, state);
                room.set_states(context, list);
                room.set_sum(context, frequency + self.escape + u32::from(count > 3));
            } else {
                if own.is_multiple_of(2) {
                    let units = own / 2;
                    let size = room.size_for(units);
                    if size != room.size_for(units + 1) {
                        let (list, old) = (room.take(size + 1)?, room.states(context));
                        room.copy(old, list, units * UNIT);
                        room.give_back(old, size);
                        room.set_states(context, list);
                    }
                }
                let sum = room.sum(context);
                let more = u32::from(2 * own < count) + 2 * u32::from(4 * own <= count && sum <= 8 * own);
                room.set_sum(context, sum + more);
            }
            let sum = room.sum(context);
            let part = 2 * found_frequency * (sum + 6);
            let whole = others.wrapping_add(sum);
            let (frequency, more) = if part < 6 * whole {
                (1 + u32::from(part > whole) + u32::from(part >= 4 * whole), 3)
            } else {
                let frequency = 4 + [9, 12, 15].iter().map(|times| u32::from(part >= times * whole)).sum::<u32>();
                (frequency, frequency)
            };
            room.set_sum(context, sum + more);
            let state = room.states(context) + own * STATE;
            room.set_state(state, State { byte: found.byte, frequency: frequency as u8, next: new });
            room.set_count(context, own + 1);
            context = room.shorter(context);
        }
        self.context = next;
        self.longest = next;
        Some(())
    }

    /// Halves the frequencies, so that what came lately counts more.
    fn rescale(&mut self) {
        let room = &mut self.room;
        let (context, first) = (self.context, room.states(self.context));
        let found = room.state(self.found);
        room.copy(first, first + STATE, self.found - first);
        room.set_state(first, found);
        let more = u32::from(self.order_fall != 0);
        let count = room.count(context);
        let mut escape = room.sum(context).wrapping_sub(room.frequency(first));
        room.set_frequency(first, (room.frequency(first) + 4 + more) >> 1);
        let mut sum = room.frequency(first);
        for at in 1..count {
            let mut state = first + at * STATE;
            escape = escape.wrapping_sub(room.frequency(state));
            room.set_frequency(state, (room.frequency(state) + more) >> 1);
            sum += room.frequency(state);
            let moved = room.state(state);
            while state != first && moved.frequency > room.byte(state - STATE + 1) {
                room.set_state(state, room.state(state - STATE));
                state -= STATE;
            }
            room.set_state(state, moved);
        }
        let gone = (0..count).rev().take_while(|at| room.frequency(first + at * STATE) == 0).count() as u32;
        if gone > 0 {
            escape = escape.wrapping_add(gone);
            let left = count - gone;
            room.set_count(context, left);
            let units = count.div_ceil(2);
            if left == 1 {
                let mut state = room.state(first);
                loop {
                    state.frequency -= state.frequency >> 1;
                    escape >>= 1;
                    if escape <= 1 {
                        break;
                    }
                }
                room.give_back(first, room.size_for(units));
                self.found = Room::only(context);
                room.set_state(self.found, state);
                return;
            }
            if units != left.div_ceil(2) {
                let list = room.shrink(first, units, left.div_ceil(2));
                room.set_states(context, list);
            }
        }
        room.set_sum(context, sum.wrapping_add(escape).wrapping_sub(escape >> 1));
        self.found = room.states(context);
    }

    fn go_on(&mut self) {
        let next = self.room.next(self.found);
        if self.order_fall == 0 && next > self.room.text {
            self.context = next;
            self.longest = next;
        } else {
            self.learn();
        }
    }

    /// The state that was found counts for more from now on.
    fn count_found(&mut self) {
        let frequency = self.room.frequency(self.found) + 4;
        self.room.set_frequency(self.found, frequency);
        self.room.set_sum(self.context, self.room.sum(self.context) + 4);
    }

    pub fn read(&mut self, numbers: &mut impl Numbers) -> Result<u8> {
        const ODD: Fault = Fault::Odd("its numbers do not fit together");
        // Bytes that did not come in a longer context cannot come in a shorter one.
        let mut is_out = [false; 256];
        let count = self.room.count(self.context);
        if count == 1 {
            const SURE: [u8; 16] = [25, 14, 9, 7, 5, 5, 4, 4, 4, 3, 3, 3, 2, 2, 2, 2];
            let state = Room::only(self.context);
            let byte = self.room.byte(state);
            self.is_high = is_high(self.room.byte(self.found));
            let shorter = self.room.count(self.room.shorter(self.context));
            let column = self.was_guessed
                + u32::from(self.group_of_count[shorter as usize - 1])
                + self.is_high
                + 2 * is_high(byte)
                + ((self.run >> 26) & 0x20) as u32;
            let row = self.room.frequency(state) as usize - 1;
            let sure = u32::from(self.single[row][column as usize]);
            let mean = (sure + (1 << (PERIOD - 2))) >> PERIOD;
            if numbers.is_in(sure)? {
                self.single[row][column as usize] = (sure + (1 << PERIOD) - mean) as u16;
                self.found = state;
                let frequency = self.room.frequency(state);
                self.room.set_frequency(state, frequency + u32::from(frequency < 128));
                self.was_guessed = 1;
                self.run += 1;
                self.go_on();
                return Ok(byte);
            }
            let sure = sure - mean;
            self.single[row][column as usize] = sure as u16;
            self.escape = SURE[sure as usize >> 10].into();
            is_out[usize::from(byte)] = true;
            self.was_guessed = 0;
        } else {
            let (first, sum) = (self.room.states(self.context), self.room.sum(self.context));
            let at = numbers.at(sum)?;
            let mut end = 0;
            for index in 0..count {
                let state = first + index * STATE;
                let frequency = self.room.frequency(state);
                end += frequency;
                if at >= end {
                    continue;
                }
                numbers.pass(end - frequency, frequency)?;
                self.found = state;
                let byte = self.room.byte(state);
                if index == 0 {
                    self.was_guessed = u32::from(2 * frequency > sum);
                    self.run += self.was_guessed as i32;
                    self.count_found();
                } else {
                    self.was_guessed = 0;
                    self.count_found();
                    if self.room.frequency(state) > self.room.frequency(state - STATE) {
                        self.room.swap(state, state - STATE);
                        self.found = state - STATE;
                    }
                }
                if self.room.frequency(self.found) > LARGEST_FREQUENCY {
                    self.rescale();
                }
                self.go_on();
                return Ok(byte);
            }
            if at >= sum {
                return Err(ODD);
            }
            self.was_guessed = 0;
            self.is_high = is_high(self.room.byte(self.found));
            numbers.pass(end, sum - end)?;
            (0..count).for_each(|index| is_out[usize::from(self.room.byte(first + index * STATE))] = true);
        }
        loop {
            let out = self.room.count(self.context);
            while self.room.count(self.context) == out {
                self.order_fall += 1;
                self.context = self.room.shorter(self.context);
                if self.context == 0 {
                    return Err(Fault::Odd("its model ends too early"));
                }
            }
            let (first, count) = (self.room.states(self.context), self.room.count(self.context));
            let left = (0..count).map(|index| first + index * STATE);
            let left: Vec<_> = left.filter(|&state| !is_out[usize::from(self.room.byte(state))]).collect();
            let known: u32 = left.iter().map(|&state| self.room.frequency(state)).sum();
            let (missed, escape) = self.missed(out);
            let whole = escape + known;
            let at = numbers.at(whole)?;
            if at < known {
                let mut end = 0;
                for &state in &left {
                    let frequency = self.room.frequency(state);
                    end += frequency;
                    if at >= end {
                        continue;
                    }
                    numbers.pass(end - frequency, frequency)?;
                    if let Some((group, column)) = missed {
                        self.missed[group][column].learn();
                    }
                    self.found = state;
                    let byte = self.room.byte(state);
                    self.count_found();
                    if self.room.frequency(state) > LARGEST_FREQUENCY {
                        self.rescale();
                    }
                    self.run = self.first_run;
                    self.learn();
                    return Ok(byte);
                }
            }
            if at >= whole {
                return Err(ODD);
            }
            numbers.pass(known, escape)?;
            if let Some((group, column)) = missed {
                let missed = &mut self.missed[group][column];
                missed.sum = missed.sum.wrapping_add(whole as u16);
            }
            left.iter().for_each(|&state| is_out[usize::from(self.room.byte(state))] = true);
        }
    }

    /// How likely it is that the next byte is none of those left in this context.
    fn missed(&mut self, out: u32) -> (Option<(usize, usize)>, u32) {
        let room = &self.room;
        let (count, sum) = (room.count(self.context), room.sum(self.context));
        if count == 256 {
            return (None, 1);
        }
        let left = count - out;
        let group = usize::from(self.group_of_missed[left as usize - 1]);
        let more = room.count(room.shorter(self.context)) - count;
        let column = u32::from(left < more) + 2 * u32::from(sum < 11 * count) + 4 * u32::from(out > left) + self.is_high;
        let missed = &mut self.missed[group][column as usize];
        let mean = missed.sum >> missed.shift;
        missed.sum = missed.sum.wrapping_sub(mean);
        (Some((group, column as usize)), u32::from(mean.max(1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The numbers of 7z, whose makers use the same model.
    struct Seven {
        code: u32,
        range: u32,
        bits: Bits,
    }

    impl Seven {
        fn new(bytes: Vec<u8>) -> Self {
            let mut bits = Bits::new(Box::new(std::io::Cursor::new(bytes)));
            assert_eq!(bits.take(8).unwrap(), 0);
            Self { code: bits.take(32).unwrap(), range: u32::MAX, bits }
        }

        fn fill(&mut self) -> Result<()> {
            while self.range < 1 << 24 {
                self.code = self.code << 8 | self.bits.take(8)?;
                self.range <<= 8;
            }
            Ok(())
        }
    }

    impl Numbers for Seven {
        fn at(&mut self, whole: u32) -> Result<u32> {
            self.range /= whole;
            Ok(self.code / self.range)
        }

        fn pass(&mut self, start: u32, length: u32) -> Result<()> {
            self.code -= start * self.range;
            self.range *= length;
            self.fill()
        }

        fn is_in(&mut self, part: u32) -> Result<bool> {
            let end = self.range / WHOLE * part;
            let is_in = self.code < end;
            if is_in {
                self.range = end;
            } else {
                self.code -= end;
                self.range -= end;
            }
            self.fill()?;
            Ok(is_in)
        }
    }

    fn sum_of(packed: Vec<u8>, length: usize, order: usize, room: usize) -> u32 {
        let (mut model, mut seven, mut sum) = (Model::new(room).unwrap(), Seven::new(packed), flate2::Crc::new());
        model.begin(order).unwrap();
        for _ in 0..length {
            sum.update(&[model.read(&mut seven).unwrap()]);
        }
        sum.sum()
    }

    #[test]
    fn it_guesses_like_the_model_of_7z() {
        // Made up words three times, every byte once and one byte many times, packed by the library of Windows.
        const PACKED: &str = concat!(
            "0074f74d512dbca2b7124d8209b41f6c9e4305bab5bcd2a217cae4665a69e7808df88cdb203d6b9fa7fbec0e7383e283ccf547b4c370ea",
            "30e66efec0bb4524dd33edc063fdb29d12ff0b7bd870c5d42e599f7e9a41d2877ec178e487c6e986850ff6df6fd0f08cc507998c9fc609",
            "e090db3900ec3c4d04995ab67224a519ee5691a7d00a980e04043e3d2b949f4b83aec71204c416a0d3ce81528c4b716ee9f8c7803e5dde",
            "b060611e5545f763a80ed6f364ef64d8283157c765d7bb359dc0b851f6d3ad6fff6fb394e612000000000000000000000004367d6f747e",
            "3a98316e84b696ac6d7d78f10b8bd95751be51475edc07f885aadc2100ee670fea177f47ad543a15b3ac0566e293a16801d724602f541a",
            "21e90b08d9dd31a22dff210cefbf483e6062790f3e82f391fffc07e4dbd3ba1cd428faebac164f14e7f103c8af6580ffb545528cd7aa94",
            "0171243c4ca9a41fa961c1f693c76cb0ce9c1129cc438e8c30ac412b0284e9367ddbd065a6419dee412b6565dd8543d616a94b9f676aaa",
            "ca8c0a70aacfabfe0837b77c7c29e61c33cd15c71d1ec2a3e99e3b91d3ee4f4edf41bba794d5b631e2b5e79fef3bf54aca5e79e7749a3f",
            "8b26bdae4c6950b3507d8697c6946d2ab540b0aef7a69b5198e63f0437d4c0c36d0c4fe9f4b6d007b57b46081c67a748dd063058e98406",
            "28ce5f2819ae61416c93d4054da490a9dc6d6351f1013033228a5874ee483811bfc7ac7c17ad3efd985bf8116a0b6d49739509485ab95b",
            "c451fa00",
        );
        let packed = PACKED.as_bytes().chunks(2).map(|pair| std::str::from_utf8(pair).unwrap());
        let packed = packed.map(|pair| u8::from_str_radix(pair, 16).unwrap()).collect();
        assert_eq!(sum_of(packed, 1574, 6, 1 << 24), 0xC5C0_E486);
    }

    #[test]
    fn numbers_without_a_meaning_do_no_harm() {
        let mut state = 7u32;
        let mut next = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        };
        for order in [2, 5, 16, 64] {
            let bytes: Vec<_> = (0..300_000).map(|_| next()).collect();
            let mut bits = Bits::new(Box::new(std::io::Cursor::new(bytes)));
            let mut coder = Coder::new(&mut bits).unwrap();
            let mut model = Model::new(1 << 20).unwrap();
            model.begin(order).unwrap();
            for _ in 0..200_000 {
                if model.read(&mut coder.on(&mut bits)).is_err() {
                    break;
                }
            }
        }
    }
}
