//! Unpacks what RAR 5 and later packed: codes for single bytes and for copies of earlier ones, in blocks that say how long
//! they are.

use std::io::Read;

use super::bits::{Bits, Codes, Fault, Result, lengths};
use super::window::{Undo, Window};

const MAIN: usize = 306;
const FAR: usize = 64;
/// Since version 7 copies come from even farther away.
const FARTHER: usize = 80;
const FAR_ENDS: usize = 16;
const REPEATED: usize = 44;
const ALL: usize = MAIN + FARTHER + FAR_ENDS + REPEATED;

struct Tables {
    main: Codes,
    far: Codes,
    far_ends: Codes,
    repeated: Codes,
}

pub struct Unpacker {
    pub window: Window,
    bits: Bits,
    tables: Option<Box<Tables>>,
    /// Counted in bits, where the block ends; none before the first one.
    end: Option<u64>,
    is_last: bool,
    /// The last four distances, the newest first.
    distances: [u64; 4],
    last_length: usize,
    reaches_farther: bool,
    has_ended: bool,
}

impl Unpacker {
    /// Nothing is copied from farther away than `reach`.
    pub fn new(reach: u64) -> Result<Self> {
        Ok(Self {
            window: Window::new(reach)?,
            bits: Bits::new(Box::new(std::io::empty())),
            tables: None,
            end: None,
            is_last: false,
            distances: [0; 4],
            last_length: 0,
            reaches_farther: false,
            has_ended: true,
        })
    }

    /// Another file begins, which can go on from the one before.
    pub fn begin(&mut self, source: Box<dyn Read + Send>, reaches_farther: bool, goes_on: bool) {
        self.window.begin(goes_on);
        self.bits = Bits::new(source);
        self.reaches_farther = reaches_farther;
        (self.end, self.is_last, self.has_ended) = (None, false, false);
        if !goes_on {
            self.tables = None;
            self.distances = [0; 4];
            self.last_length = 0;
        }
    }

    /// 0 at the end of the file. No more than `most` bytes are ever unpacked, but a few.
    pub fn read(&mut self, into: &mut [u8], most: u64) -> Result<usize> {
        loop {
            while !self.has_ended && !self.window.is_full() {
                if self.window.unpacked() > most {
                    return Err(Fault::Odd("a file is longer than it says"));
                }
                if self.end.is_none_or(|end| self.bits.taken() >= end) { self.turn()? } else { self.read_codes()? }
            }
            let length = self.window.give(into)?;
            if length > 0 {
                return Ok(length);
            }
            if self.has_ended {
                return if self.window.has_open_filter() { Err(Fault::Odd("a filter waits for more bytes")) } else { Ok(0) };
            }
        }
    }

    /// Reads the head of the next block.
    fn turn(&mut self) -> Result<()> {
        const HAS_TABLES: u32 = 0x80;
        const IS_LAST: u32 = 0x40;
        const CHECK: u32 = 0x5A;
        if self.is_last {
            self.has_ended = true;
            return Ok(());
        }
        let bits = &mut self.bits;
        bits.align()?;
        let [flags, told] = [bits.take(8)?, bits.take(8)?];
        let (mut length, mut check) = (0u64, CHECK ^ flags);
        let count = (flags >> 3 & 3) + 1;
        for at in 0..count {
            let byte = bits.take(8)?;
            check ^= byte;
            length |= u64::from(byte) << (8 * at);
        }
        if check != told || count > 3 || length == 0 {
            return Err(Fault::Odd("the head of a block is not right"));
        }
        self.end = Some(bits.taken() + (length - 1) * 8 + u64::from(flags & 7) + 1);
        self.is_last = flags & IS_LAST != 0;
        if flags & HAS_TABLES != 0 {
            let far = if self.reaches_farther { FARTHER } else { FAR };
            let mut all = [0; ALL];
            let all = &mut all[..ALL - FARTHER + far];
            lengths(bits, all, false)?;
            let (main, rest) = all.split_at(MAIN);
            let (far, rest) = rest.split_at(far);
            let (far_ends, repeated) = rest.split_at(FAR_ENDS);
            self.tables = Some(Box::new(Tables {
                main: Codes::new(main)?,
                far: Codes::new(far)?,
                far_ends: Codes::new(far_ends)?,
                repeated: Codes::new(repeated)?,
            }));
        }
        Ok(())
    }

    fn read_codes(&mut self) -> Result<()> {
        const FILTER: usize = 256;
        const AGAIN: usize = 257;
        let Self { tables: Some(tables), end: Some(end), bits, window, distances, .. } = self else {
            return Err(Fault::Odd("a block has no codes"));
        };
        while bits.taken() < *end && !window.is_full() {
            let (distance, length) = match tables.main.read(bits)? {
                code @ 0..FILTER => {
                    window.put(code as u8);
                    continue;
                }
                FILTER => {
                    add_filter(bits, window)?;
                    continue;
                }
                AGAIN => (distances[0], self.last_length),
                code @ 258..262 => {
                    distances[..=code - 258].rotate_right(1);
                    let code = tables.repeated.read(bits)?;
                    (distances[0], length(bits, code)?)
                }
                code => {
                    let length = length(bits, code - 262)?;
                    let distance = distance(bits, tables)?;
                    distances.rotate_right(1);
                    distances[0] = distance;
                    let more = [0x100, 0x2000, 0x4_0000].iter().filter(|&&far| distance > far).count();
                    (distance, length + more)
                }
            };
            self.last_length = length;
            if length > 0 {
                window.copy(distance, length)?;
            }
        }
        Ok(())
    }
}

fn length(bits: &mut Bits, code: usize) -> Result<usize> {
    if code < 8 {
        return Ok(code + 2);
    }
    let more = code as u32 / 4 - 1;
    Ok(((4 | code & 3) << more) + 2 + bits.take(more)? as usize)
}

fn distance(bits: &mut Bits, tables: &Tables) -> Result<u64> {
    let code = tables.far.read(bits)? as u64;
    if code < 4 {
        return Ok(code + 1);
    }
    let more = code as u32 / 2 - 1;
    let least = ((2 | code & 1) << more) + 1;
    if more < 4 {
        return Ok(least + u64::from(bits.take(more)?));
    }
    // The last four bits have codes of their own. In between can be more than are read at once.
    let high = more - 4;
    let highest = u64::from(bits.take(high.saturating_sub(16))?) << high.min(16);
    let between = highest | u64::from(bits.take(high.min(16))?);
    Ok(least + (between << 4) + tables.far_ends.read(bits)? as u64)
}

fn add_filter(bits: &mut Bits, window: &mut Window) -> Result<()> {
    let mut number = || {
        let count = bits.take(2)? + 1;
        (0..count).try_fold(0, |number, at| Ok::<_, Fault>(number | bits.take(8)? << (8 * at)))
    };
    let [start, length]: [u32; 2] = [number()?, number()?];
    let undo = match bits.take(3)? {
        0 => Undo::Delta { channels: bits.take(5)? as usize + 1 },
        1 => Undo::Calls { and_jumps: false, wraps: true },
        2 => Undo::Calls { and_jumps: true, wraps: true },
        3 => Undo::ArmCalls,
        _ => return Err(Fault::Unknown("a filter of this RAR")),
    };
    window.filter(start.into(), length as usize, undo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packed::rar::four;

    /// Bytes that mean nothing, always the same ones.
    pub fn noise(seed: u32, length: usize) -> Vec<u8> {
        let mut state = seed;
        let mut next = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        };
        (0..length).map(|_| next()).collect()
    }

    #[test]
    fn bytes_without_a_meaning_do_no_harm() {
        const MOST: u64 = 1 << 16;
        let mut block = vec![0; 1 << 16];
        for seed in 0..400 {
            let source = || Box::new(std::io::Cursor::new(noise(seed, 3000)));
            let mut four = four::Unpacker::new().unwrap();
            four.begin(source(), MOST, false);
            while four.read(&mut block).is_ok_and(|length| length > 0) {}
            four.begin(source(), MOST, true);
            while four.read(&mut block).is_ok_and(|length| length > 0) {}

            // The head of the block is made to fit, or nothing behind it would be read.
            let mut packed = noise(seed, 3000);
            packed[0] |= 0xC0;
            packed[0] = packed[0] & !0x18 | 0x08;
            packed[1] = 0x5A ^ packed[0] ^ packed[2] ^ packed[3];
            let mut five = Unpacker::new(1 << 18).unwrap();
            five.begin(Box::new(std::io::Cursor::new(packed)), seed % 2 == 0, false);
            while five.read(&mut block, MOST).is_ok_and(|length| length > 0) {}
        }
    }
}
