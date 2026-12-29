//! Unpacks what RAR 3 and 4 packed: codes for single bytes and for copies of earlier ones, or a model that guesses each
//! byte from those before it.

use std::io::Read;

use flate2::Crc;

use super::bits::{Bits, Codes, Fault, Result, lengths};
use super::guess::{Coder, Model};
use super::window::{Undo, Window};

/// Nothing is copied from farther away.
const REACH: u64 = 1 << 22;

const MAIN: usize = 299;
const FAR: usize = 60;
const FAR_ENDS: usize = 17;
const REPEATED: usize = 28;

/// The least length for each code, and how many bits tell the rest.
const LENGTHS: [(u16, u8); 28] = [
    (0, 0),
    (1, 0),
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 0),
    (7, 0),
    (8, 1),
    (10, 1),
    (12, 1),
    (14, 1),
    (16, 2),
    (20, 2),
    (24, 2),
    (28, 2),
    (32, 3),
    (40, 3),
    (48, 3),
    (56, 3),
    (64, 4),
    (80, 4),
    (96, 4),
    (112, 4),
    (128, 5),
    (160, 5),
    (192, 5),
    (224, 5),
];
const NEAR: [(u8, u8); 8] = [(0, 2), (4, 2), (8, 3), (16, 4), (32, 5), (64, 6), (128, 6), (192, 6)];

/// The least distance for this code, and how many bits tell the rest.
fn distance(code: usize) -> (u32, u32) {
    match code {
        0..4 => (code as u32, 0),
        4..36 => {
            let bits = code as u32 / 2 - 1;
            ((2 | code as u32 & 1) << bits, bits)
        }
        36..48 => ((code as u32 - 32) << 16, 16),
        _ => ((code as u32 - 44) << 18, 18),
    }
}

struct Tables {
    main: Codes,
    far: Codes,
    far_ends: Codes,
    repeated: Codes,
}

enum Block {
    Codes(Box<Tables>),
    Guesses(Coder),
}

/// A filter that the archive brought with it. The same few are in all archives.
struct Program {
    undo: fn([u32; 7]) -> Undo,
    /// How long its last piece was.
    length: u32,
}

pub struct Unpacker {
    pub window: Window,
    bits: Bits,
    /// None when a new one begins.
    block: Option<Block>,
    lengths: [u8; MAIN + FAR + FAR_ENDS + REPEATED],
    model: Option<Box<Model>>,
    /// The byte of the model behind which something else than a byte follows.
    mark: u8,
    /// The last four distances, the newest first.
    distances: [u32; 4],
    last_length: u32,
    last_end: u32,
    ends_repeated: u32,
    programs: Vec<Program>,
    last_program: usize,
    size: u64,
    has_ended: bool,
}

impl Unpacker {
    const USUAL_MARK: u8 = 2;

    pub fn new() -> Result<Self> {
        Ok(Self {
            window: Window::new(REACH)?,
            bits: Bits::new(Box::new(std::io::empty())),
            block: None,
            lengths: [0; MAIN + FAR + FAR_ENDS + REPEATED],
            model: None,
            mark: Self::USUAL_MARK,
            distances: [0; 4],
            last_length: 0,
            last_end: 0,
            ends_repeated: 0,
            programs: Vec::new(),
            last_program: 0,
            size: 0,
            has_ended: true,
        })
    }

    /// Another file of `size` bytes begins, which can go on from the one before.
    pub fn begin(&mut self, source: Box<dyn Read + Send>, size: u64, goes_on: bool) {
        self.window.begin(goes_on);
        self.bits = Bits::new(source);
        (self.size, self.has_ended) = (size, size == 0);
        if !goes_on {
            self.block = None;
            self.lengths.fill(0);
            self.model = None;
            self.mark = Self::USUAL_MARK;
            self.distances = [0; 4];
            (self.last_length, self.last_end, self.ends_repeated) = (0, 0, 0);
            self.programs.clear();
            self.last_program = 0;
        }
    }

    /// 0 at the end of the file.
    pub fn read(&mut self, into: &mut [u8]) -> Result<usize> {
        loop {
            while !self.has_ended && !self.window.is_full() {
                if self.window.unpacked() < self.size { self.step()? } else { self.finish() }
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

    fn step(&mut self) -> Result<()> {
        match &self.block {
            None => self.turn(),
            Some(Block::Codes(_)) => self.read_codes(),
            Some(Block::Guesses(_)) => self.read_guesses(),
        }
    }

    /// What stands behind the last byte says how the next file begins, if that one goes on from here.
    fn finish(&mut self) {
        while !self.has_ended && self.step().is_ok() && self.window.unpacked() == self.size {}
        self.window.shorten(self.size);
        self.has_ended = true;
    }

    fn turn(&mut self) -> Result<()> {
        self.bits.align()?;
        if self.bits.flag()? {
            return self.turn_to_guesses();
        }
        (self.last_end, self.ends_repeated) = (0, 0);
        if !self.bits.flag()? {
            self.lengths.fill(0);
        }
        lengths(&mut self.bits, &mut self.lengths, true)?;
        let (main, rest) = self.lengths.split_at(MAIN);
        let (far, rest) = rest.split_at(FAR);
        let (far_ends, repeated) = rest.split_at(FAR_ENDS);
        self.block = Some(Block::Codes(Box::new(Tables {
            main: Codes::new(main)?,
            far: Codes::new(far)?,
            far_ends: Codes::new(far_ends)?,
            repeated: Codes::new(repeated)?,
        })));
        Ok(())
    }

    fn turn_to_guesses(&mut self) -> Result<()> {
        const HAS_MARK: u32 = 0x40;
        const IS_NEW: u32 = 0x20;
        let flags = self.bits.take(7)?;
        let room = if flags & IS_NEW != 0 { self.bits.take(8)? as usize + 1 } else { 0 };
        if flags & HAS_MARK != 0 {
            self.mark = self.bits.take(8)? as u8;
        }
        let coder = Coder::new(&mut self.bits)?;
        if flags & IS_NEW != 0 {
            let order = (flags & 0x1F) as usize + 1;
            let order = if order > 16 { 16 + (order - 16) * 3 } else { order };
            let model = self.model.take().filter(|model| model.room() == room << 20);
            let mut model = model.map_or_else(|| Model::new(room << 20).map(Box::new), Ok)?;
            model.begin(order)?;
            self.model = Some(model);
        }
        self.block = Some(Block::Guesses(coder));
        Ok(())
    }

    fn is_far_enough(window: &Window, size: u64) -> bool {
        window.is_full() || window.unpacked() >= size
    }

    /// At least one of them.
    fn read_codes(&mut self) -> Result<()> {
        const END: usize = 256;
        const PROGRAM: usize = 257;
        const AGAIN: usize = 258;
        let Self { block: Some(Block::Codes(tables)), bits, window, .. } = self else { return Ok(()) };
        loop {
            let code = tables.main.read(bits)?;
            let (distance, length) = match code {
                0..END => {
                    window.put(code as u8);
                    if Self::is_far_enough(window, self.size) {
                        return Ok(());
                    }
                    continue;
                }
                END => {
                    self.has_ended = !bits.flag()?;
                    if !self.has_ended || bits.flag()? {
                        self.block = None;
                    }
                    return Ok(());
                }
                PROGRAM => {
                    let first = bits.take(8)?;
                    let program = program(first, || bits.take(8))?;
                    return self.add_filter(first, program);
                }
                AGAIN => (self.distances[0], self.last_length),
                259..263 => {
                    let index = code - 259;
                    let code = tables.repeated.read(bits)?;
                    let length = length(bits, code)? + 2;
                    self.distances[..=index].rotate_right(1);
                    (self.distances[0], length)
                }
                263..271 => {
                    let (least, more) = NEAR[code - 263];
                    self.distances.rotate_right(1);
                    self.distances[0] = u32::from(least) + bits.take(more.into())? + 1;
                    (self.distances[0], 2)
                }
                _ => {
                    let mut length = length(bits, code - 271)? + 3;
                    let (least, more) = distance(tables.far.read(bits)?);
                    let rest = if more < 4 {
                        bits.take(more)?
                    } else {
                        // The last four bits have codes of their own.
                        let high = bits.take(more - 4)? << 4;
                        if self.ends_repeated > 0 {
                            self.ends_repeated -= 1;
                        } else {
                            match tables.far_ends.read(bits)? {
                                16 => self.ends_repeated = 15,
                                end => self.last_end = end as u32,
                            }
                        }
                        high + self.last_end
                    };
                    let distance = least + rest + 1;
                    length += u32::from(distance >= 0x2000) + u32::from(distance >= 0x4_0000);
                    self.distances.rotate_right(1);
                    self.distances[0] = distance;
                    (distance, length)
                }
            };
            self.last_length = length;
            if length > 0 {
                window.copy(distance.into(), length as usize)?;
            }
            if Self::is_far_enough(window, self.size) {
                return Ok(());
            }
        }
    }

    fn guess(&mut self) -> Result<u8> {
        let (Some(Block::Guesses(coder)), Some(model)) = (&mut self.block, &mut self.model) else {
            return Err(Fault::Odd("it has no model"));
        };
        model.read(&mut coder.on(&mut self.bits))
    }

    /// At least one of them.
    fn read_guesses(&mut self) -> Result<()> {
        loop {
            let byte = self.guess()?;
            if byte != self.mark {
                self.window.put(byte);
            } else {
                match self.guess()? {
                    0 => {
                        self.block = None;
                        return Ok(());
                    }
                    2 => {
                        (self.has_ended, self.block) = (true, None);
                        return Ok(());
                    }
                    3 => {
                        let first = u32::from(self.guess()?);
                        let program = program(first, || self.guess().map(u32::from))?;
                        return self.add_filter(first, program);
                    }
                    4 => {
                        let mut distance = 0;
                        for _ in 0..3 {
                            distance = distance << 8 | u64::from(self.guess()?);
                        }
                        let length = usize::from(self.guess()?) + 32;
                        self.window.copy(distance + 2, length)?;
                    }
                    5 => {
                        let length = usize::from(self.guess()?) + 4;
                        self.window.copy(1, length)?;
                    }
                    _ => self.window.put(self.mark),
                }
            }
            if Self::is_far_enough(&self.window, self.size) {
                return Ok(());
            }
        }
    }

    /// `first` says what the rest holds.
    fn add_filter(&mut self, first: u32, program: Vec<u8>) -> Result<()> {
        const NAMES_PROGRAM: u32 = 0x80;
        const IS_LATER: u32 = 0x40;
        const HAS_LENGTH: u32 = 0x20;
        const HAS_SETTINGS: u32 = 0x10;
        const LONGEST: u32 = 1 << 16;
        let bits = &mut Bits::new(Box::new(std::io::Cursor::new(program)));
        let index = match first & NAMES_PROGRAM {
            0 => self.last_program,
            _ => match number(bits)? {
                0 => {
                    self.programs.clear();
                    0
                }
                number => number as usize - 1,
            },
        };
        if index > self.programs.len() {
            return Err(Fault::Odd("it has no such filter"));
        }
        self.last_program = index;
        let start = u64::from(number(bits)?) + if first & IS_LATER != 0 { 258 } else { 0 };
        let known = self.programs.get(index);
        let length = if first & HAS_LENGTH != 0 { number(bits)? } else { known.map_or(0, |program| program.length) };
        let mut settings = [0; 7];
        if first & HAS_SETTINGS != 0 {
            let given = bits.take(7)?;
            for (_, setting) in settings.iter_mut().enumerate().filter(|(at, _)| given >> at & 1 != 0) {
                *setting = number(bits)?;
            }
        }
        if known.is_none() {
            let length = number(bits)?;
            if length == 0 || length > LONGEST {
                return Err(Fault::Odd("a filter is too long"));
            }
            let orders = (0..length).map(|_| Ok(bits.take(8)? as u8)).collect::<Result<Vec<_>>>()?;
            self.programs.push(Program { undo: known_program(&orders)?, length: 0 });
        }
        let program = &mut self.programs[index];
        program.length = length;
        let undo = (program.undo)(settings);
        self.window.filter(start, length as usize, undo)
    }
}

fn length(bits: &mut Bits, code: usize) -> Result<u32> {
    let (least, more) = *LENGTHS.get(code).ok_or(Fault::Odd("a length has no meaning"))?;
    Ok(u32::from(least) + bits.take(more.into())?)
}

/// The bytes of a filter, whose number begins in the first one.
fn program(first: u32, mut next: impl FnMut() -> Result<u32>) -> Result<Vec<u8>> {
    let length = match first & 7 {
        6 => next()? + 7,
        7 => next()? << 8 | next()?,
        few => few + 1,
    };
    (0..length).map(|_| Ok(next()? as u8)).collect()
}

/// Numbers of a filter: the first two bits say how long each is.
fn number(bits: &mut Bits) -> Result<u32> {
    Ok(match bits.take(2)? {
        0 => bits.take(4)?,
        1 => match bits.take(8)? {
            // A small one below zero.
            high @ 0..16 => 0xFFFF_FF00 | high << 4 | bits.take(4)?,
            number => number,
        },
        2 => bits.take(16)?,
        _ => bits.take(32)?,
    })
}

/// The filters are programs for a machine that only exists in RAR. It writes the same few into every archive, told apart by
/// their lengths and sums.
fn known_program(orders: &[u8]) -> Result<fn([u32; 7]) -> Undo> {
    let mut sum = Crc::new();
    sum.update(orders);
    Ok(match (orders.len(), sum.sum()) {
        (53, 0xAD57_6887) => |_| Undo::Calls { and_jumps: false, wraps: false },
        (57, 0x3CD7_E57E) => |_| Undo::Calls { and_jumps: true, wraps: false },
        (29, 0x0E06_077D) => |settings| Undo::Delta { channels: settings[0] as usize },
        (149, 0x1C2C_5DC8) => |settings| Undo::Picture { row: settings[0] as usize, first: settings[1] as usize },
        (216, 0xBC85_E701) => |settings| Undo::Sound { channels: settings[0] as usize },
        _ => return Err(Fault::Unknown("a filter of this RAR")),
    })
}
