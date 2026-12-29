//! LZMA2 in the container of `.xz` files, as some TIFFs have it. The checksums are passed over.

const MOST_STATES: usize = 12;

/// Unpacks all blocks, to no more than `most` bytes; what is damaged ends early.
pub fn unpack(data: &[u8], most: usize) -> Vec<u8> {
    let mut out = Vec::new();
    streams(data, most, &mut out);
    out
}

fn streams(data: &[u8], most: usize, out: &mut Vec<u8>) -> Option<()> {
    const MARK: &[u8] = b"\xFD7zXZ\0";
    const HEAD: usize = 12;
    let checks = [0, 4, 4, 4, 8, 8, 8, 16, 16, 16, 32, 32, 32, 64, 64, 64];
    let check = checks[usize::from(data.strip_prefix(MARK)?.get(1)? & 15)];
    let mut at = HEAD;
    // The list of all blocks begins with a zero.
    while let Some(&size) = data.get(at).filter(|&&size| size > 0) {
        let size = (usize::from(size) + 1) * 4;
        let step = filters(data.get(at + 1..at + size)?)?;
        let begin = out.len();
        let used = blocks(data.get(at + size..)?, most, out);
        // Each byte told from the one so many before.
        for at in begin + step..if step > 0 { out.len() } else { 0 } {
            out[at] = out[at].wrapping_add(out[at - step]);
        }
        at += (size + used?).next_multiple_of(4) + check;
    }
    Some(())
}

/// How far apart bytes are told from each other, 0 if they are not. Nothing if there is a filter that is not known here.
fn filters(head: &[u8]) -> Option<usize> {
    const DIFFERENCE: usize = 3;
    const LZMA2: usize = 0x21;
    let (&flags, mut rest) = head.split_first()?;
    let mut number = || {
        let (mut value, mut shift) = (0, 0);
        loop {
            let (&byte, further) = rest.split_first()?;
            rest = further;
            value |= usize::from(byte & 0x7F).checked_shl(shift)?;
            shift += 7;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
    };
    for bit in [0x40, 0x80] {
        if flags & bit != 0 {
            number()?;
        }
    }
    let mut step = 0;
    for _ in 0..=flags & 3 {
        let (kind, length) = (number()?, number()?);
        let mut own = 0;
        for _ in 0..length {
            own = number()?;
        }
        match kind {
            DIFFERENCE => step = own + 1,
            LZMA2 => (),
            _ => return None,
        }
    }
    Some(step)
}

/// How many bytes the pieces of one block took. Nothing if they are damaged.
fn blocks(data: &[u8], most: usize, out: &mut Vec<u8>) -> Option<usize> {
    let short = |at: usize| Some(usize::from(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?])));
    let mut coder = Coder::new(0)?;
    let mut begin = out.len();
    let mut at = 0;
    loop {
        let control = *data.get(at)?;
        if control == 0 {
            return Some(at + 1);
        }
        // Nothing from before counts any longer.
        if control == 1 || control >= 0xE0 {
            begin = out.len();
        }
        if control < 0x80 {
            let length = short(at + 1)? + 1;
            let bytes = data.get(at + 3..at + 3 + length).filter(|_| control < 3 && out.len() + length <= most)?;
            out.extend_from_slice(bytes);
            at += 3 + length;
            continue;
        }
        let made = (usize::from(control & 0x1F) << 16 | short(at + 1)?) + 1;
        let packed = short(at + 3)? + 1;
        let mut from = at + 5;
        match control >> 5 & 3 {
            0 => (),
            1 => coder.forget(),
            _ => {
                coder = Coder::new(*data.get(from)?)?;
                from += 1;
            }
        }
        if out.len() + made > most {
            return None;
        }
        coder.decode(data.get(from..from + packed)?, out, begin, made)?;
        at = from + packed;
    }
}

/// Bits whose likeliness is learnt.
struct Bits<'a> {
    data: &'a [u8],
    range: u32,
    code: u32,
}

const HALF: u16 = 1024;

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Option<Self> {
        let (head, data) = data.split_at_checked(5)?;
        Some(Self { data, range: u32::MAX, code: u32::from_be_bytes([head[1], head[2], head[3], head[4]]) })
    }

    /// What is missing counts as zeros; the length of the picture ends it.
    fn fill(&mut self) {
        if self.range < 1 << 24 {
            let next = self.data.split_off_first().copied().unwrap_or_default();
            self.range <<= 8;
            self.code = self.code << 8 | u32::from(next);
        }
    }

    fn bit(&mut self, likely: &mut u16) -> usize {
        let bound = (self.range >> 11) * u32::from(*likely);
        let bit = self.code >= bound;
        if bit {
            *likely -= *likely >> 5;
            self.range -= bound;
            self.code -= bound;
        } else {
            *likely += (2048 - *likely) >> 5;
            self.range = bound;
        }
        self.fill();
        usize::from(bit)
    }

    /// The highest bit first.
    fn tree(&mut self, likely: &mut [u16], bits: u32) -> usize {
        let place = (0..bits).fold(1, |place, _| place << 1 | self.bit(&mut likely[place]));
        place - (1 << bits)
    }

    /// The lowest bit first; the first of `likely` is not used.
    fn tree_from_below(&mut self, likely: &mut [u16], bits: u32) -> usize {
        let mut place = 1;
        (0..bits).fold(0, |value, at| {
            let bit = self.bit(&mut likely[place]);
            place = place << 1 | bit;
            value | bit << at
        })
    }

    fn even(&mut self, bits: u32) -> usize {
        (0..bits).fold(0, |value, _| {
            self.range >>= 1;
            let bit = self.code >= self.range;
            if bit {
                self.code -= self.range;
            }
            self.fill();
            value << 1 | usize::from(bit)
        })
    }
}

struct Lengths {
    choices: [u16; 2],
    short: [[u16; 8]; 16],
    middle: [[u16; 8]; 16],
    long: [u16; 256],
}

impl Lengths {
    fn new() -> Self {
        Self { choices: [HALF; 2], short: [[HALF; 8]; 16], middle: [[HALF; 8]; 16], long: [HALF; 256] }
    }

    fn read(&mut self, bits: &mut Bits, place: usize) -> usize {
        if bits.bit(&mut self.choices[0]) == 0 {
            2 + bits.tree(&mut self.short[place], 3)
        } else if bits.bit(&mut self.choices[1]) == 0 {
            10 + bits.tree(&mut self.middle[place], 3)
        } else {
            18 + bits.tree(&mut self.long, 8)
        }
    }
}

struct Coder {
    /// How many bits of the byte before, of the place among the bytes, and of the place for matches count.
    before: u32,
    literal_place: u32,
    place: u32,
    state: usize,
    distances: [usize; 4],
    is_match: [[u16; 16]; MOST_STATES],
    is_again: [u16; MOST_STATES],
    /// Whether it is another one than the last, than the one before that, and than the third.
    is_other: [[u16; MOST_STATES]; 3],
    is_long: [[u16; 16]; MOST_STATES],
    slots: [[u16; 64]; 4],
    near: [u16; 128],
    low: [u16; 16],
    lengths: Lengths,
    lengths_again: Lengths,
    literals: Vec<[u16; 0x300]>,
}

impl Coder {
    /// By the byte that tells how many bits count.
    fn new(told: u8) -> Option<Self> {
        let (rest, before) = (u32::from(told) / 9, u32::from(told) % 9);
        let (place, literal_place) = (rest / 5, rest % 5);
        (place <= 4 && before + literal_place <= 4).then(|| Self {
            before,
            literal_place,
            place,
            state: 0,
            distances: [0; 4],
            is_match: [[HALF; 16]; MOST_STATES],
            is_again: [HALF; MOST_STATES],
            is_other: [[HALF; MOST_STATES]; 3],
            is_long: [[HALF; 16]; MOST_STATES],
            slots: [[HALF; 64]; 4],
            near: [HALF; 128],
            low: [HALF; 16],
            lengths: Lengths::new(),
            lengths_again: Lengths::new(),
            literals: vec![[HALF; 0x300]; 1 << (before + literal_place)],
        })
    }

    fn forget(&mut self) {
        let told = (self.place * 5 + self.literal_place) * 9 + self.before;
        if let Some(new) = Self::new(told as u8) {
            *self = new;
        }
    }

    /// Makes `count` more bytes; those before `begin` are out of reach.
    fn decode(&mut self, data: &[u8], out: &mut Vec<u8>, begin: usize, count: usize) -> Option<()> {
        let mut bits = Bits::new(data)?;
        let end = out.len() + count;
        while out.len() < end {
            let place = (out.len() - begin) & ((1 << self.place) - 1);
            if bits.bit(&mut self.is_match[self.state][place]) == 0 {
                self.literal(&mut bits, out, begin)?;
                continue;
            }
            let length = if bits.bit(&mut self.is_again[self.state]) == 0 {
                let length = self.lengths.read(&mut bits, place);
                self.state = if self.state < 7 { 7 } else { 10 };
                self.distances = [self.distance(&mut bits, length), self.distances[0], self.distances[1], self.distances[2]];
                length
            } else {
                let which = self.again(&mut bits);
                // The last one again can be for a single byte.
                if which == 0 && bits.bit(&mut self.is_long[self.state][place]) == 0 {
                    self.state = if self.state < 7 { 9 } else { 11 };
                    1
                } else {
                    let length = self.lengths_again.read(&mut bits, place);
                    self.state = if self.state < 7 { 8 } else { 11 };
                    length
                }
            };
            let from = out.len().checked_sub(self.distances[0] + 1).filter(|&from| from >= begin)?;
            for at in from..from + length.min(end - out.len()) {
                out.push(out[at]);
            }
        }
        Some(())
    }
}

impl Coder {
    fn literal(&mut self, bits: &mut Bits, out: &mut Vec<u8>, begin: usize) -> Option<()> {
        let last = if out.len() > begin { usize::from(*out.last()?) } else { 0 };
        let place = (out.len() - begin) & ((1 << self.literal_place) - 1);
        let likely = &mut self.literals[place << self.before | last >> (8 - self.before)];
        let mut byte = 1;
        if self.state >= 7 {
            let mut other = usize::from(out[out.len().checked_sub(self.distances[0] + 1).filter(|&from| from >= begin)?]);
            while byte < 0x100 {
                let expected = other >> 7 & 1;
                other <<= 1;
                let bit = bits.bit(&mut likely[(1 + expected) << 8 | byte]);
                byte = byte << 1 | bit;
                if bit != expected {
                    break;
                }
            }
        }
        while byte < 0x100 {
            byte = byte << 1 | bits.bit(&mut likely[byte]);
        }
        out.push(byte as u8);
        self.state = self.state.saturating_sub(if self.state < 10 { 3 } else { 6 });
        Some(())
    }

    /// One of the last four distances comes to the front; says which.
    fn again(&mut self, bits: &mut Bits) -> usize {
        let [first, second, third] = &mut self.is_other;
        let which = if bits.bit(&mut first[self.state]) == 0 {
            0
        } else if bits.bit(&mut second[self.state]) == 0 {
            1
        } else {
            2 + bits.bit(&mut third[self.state])
        };
        self.distances[..=which].rotate_right(1);
        which
    }

    fn distance(&mut self, bits: &mut Bits, length: usize) -> usize {
        let slot = bits.tree(&mut self.slots[(length - 2).min(3)], 6);
        if slot < 4 {
            return slot;
        }
        let further = (slot / 2 - 1) as u32;
        let first = (2 | slot & 1) << further;
        if slot < 14 {
            first + bits.tree_from_below(&mut self.near[first - slot..], further)
        } else {
            first + (bits.even(further - 4) << 4) + bits.tree_from_below(&mut self.low, 4)
        }
    }
}
