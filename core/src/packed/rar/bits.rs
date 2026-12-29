//! Reads packed bytes bit by bit, the highest first, and the codes that are written in them.

use std::io::{self, Read};

/// What is wrong with packed bytes.
#[derive(Debug)]
pub enum Fault {
    Unread(io::Error),
    /// They cannot have been written like this.
    Odd(&'static str),
    Unknown(&'static str),
    NoMemory,
}

pub type Result<T> = std::result::Result<T, Fault>;

impl From<io::Error> for Fault {
    fn from(error: io::Error) -> Self {
        Self::Unread(error)
    }
}

pub struct Bits {
    source: Box<dyn Read + Send>,
    block: Vec<u8>,
    at: usize,
    /// The next bits, from the top down.
    next: u64,
    count: u32,
    /// So many bits were taken since the beginning.
    taken: u64,
    /// So many bits that are not there stand among the next ones.
    behind: u32,
}

impl Bits {
    const BLOCK: usize = 1 << 16;

    pub fn new(source: Box<dyn Read + Send>) -> Self {
        Self { source, block: Vec::new(), at: 0, next: 0, count: 0, taken: 0, behind: 0 }
    }

    fn byte(&mut self) -> io::Result<Option<u8>> {
        if self.at == self.block.len() {
            self.block.resize(Self::BLOCK, 0);
            let length = loop {
                match self.source.read(&mut self.block) {
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    read => break read?,
                }
            };
            self.block.truncate(length);
            self.at = 0;
        }
        self.at += 1;
        Ok(self.block.get(self.at - 1).copied().or_else(|| {
            self.at -= 1;
            None
        }))
    }

    #[cold]
    fn fill(&mut self) -> Result<()> {
        while self.count <= 56 {
            let byte = self.byte()?;
            // The last code may be looked for in more bits than it has.
            self.behind += if byte.is_none() { 8 } else { 0 };
            self.next |= u64::from(byte.unwrap_or(0)) << (56 - self.count);
            self.count += 8;
        }
        if self.behind > self.count { Err(Fault::Odd("it ends too early")) } else { Ok(()) }
    }

    /// The next bits, which stay: at most 32.
    #[inline]
    pub fn look(&mut self, count: u32) -> Result<u32> {
        if self.count < count {
            self.fill()?;
        }
        Ok((self.next >> 32 >> (32 - count)) as u32)
    }

    /// Only of bits that were looked at.
    #[inline]
    pub fn pass(&mut self, count: u32) {
        self.next <<= count;
        self.count -= count;
        self.taken += u64::from(count);
    }

    #[inline]
    pub fn take(&mut self, count: u32) -> Result<u32> {
        let bits = self.look(count)?;
        self.pass(count);
        Ok(bits)
    }

    pub fn flag(&mut self) -> Result<bool> {
        Ok(self.take(1)? != 0)
    }

    pub fn taken(&self) -> u64 {
        self.taken
    }

    /// Goes to the beginning of the next byte.
    pub fn align(&mut self) -> Result<()> {
        let odd = (self.taken.next_multiple_of(8) - self.taken) as u32;
        self.take(odd).map(|_| ())
    }
}

/// Codes of up to 15 bits: the short ones come first, and those of the same length stand in the order of their meanings.
#[derive(Clone)]
pub struct Codes {
    /// Of each length, the first bits behind its last code.
    ends: [u32; Self::LONGEST + 1],
    /// Where the meanings of each length begin, less what its first code is.
    shifts: [i32; Self::LONGEST + 1],
    meanings: Vec<u16>,
    /// The meaning and length of every code that is not longer than this many bits, by what the next bits are.
    quick: Vec<(u16, u8)>,
}

impl Codes {
    pub const LONGEST: usize = 15;
    const QUICK: u32 = 10;

    /// From the length of the code for each meaning; nothing means 0.
    pub fn new(lengths: &[u8]) -> Result<Self> {
        if lengths.iter().any(|&length| usize::from(length) > Self::LONGEST) {
            return Err(Fault::Odd("a code is too long"));
        }
        let mut codes = Self {
            ends: [0; Self::LONGEST + 1],
            shifts: [0; Self::LONGEST + 1],
            meanings: Vec::with_capacity(lengths.len()),
            quick: vec![(0, 0); 1 << Self::QUICK],
        };
        let mut code = 0u32;
        for length in 1..=Self::LONGEST {
            code <<= 1;
            codes.shifts[length] = codes.meanings.len() as i32 - code as i32;
            let same = lengths.iter().enumerate().filter(|(_, other)| usize::from(**other) == length);
            for (meaning, _) in same {
                codes.meanings.push(meaning as u16);
                let free = Self::QUICK as i32 - length as i32;
                if free >= 0 && code < 1 << length {
                    let first = (code << free) as usize;
                    codes.quick[first..first + (1 << free)].fill((meaning as u16, length as u8));
                }
                code += 1;
            }
            if code > 1 << length {
                return Err(Fault::Odd("there are too many codes"));
            }
            codes.ends[length] = code << (Self::LONGEST - length);
        }
        Ok(codes)
    }

    #[inline]
    pub fn read(&self, bits: &mut Bits) -> Result<usize> {
        let next = bits.look(Self::LONGEST as u32)?;
        let (meaning, length) = self.quick[(next >> (Self::LONGEST as u32 - Self::QUICK)) as usize];
        if length > 0 {
            bits.pass(length.into());
            return Ok(meaning.into());
        }
        for length in Self::QUICK as usize + 1..=Self::LONGEST {
            if next < self.ends[length] {
                bits.pass(length as u32);
                let at = (next >> (Self::LONGEST - length)) as i32 + self.shifts[length];
                return self.meanings.get(at as usize).map(|&meaning| meaning.into()).ok_or(Fault::Odd("a code has no meaning"));
            }
        }
        Err(Fault::Odd("a code has no meaning"))
    }
}

/// Fills the lengths of codes, which are packed themselves. A length can count from what it was before.
pub fn lengths(bits: &mut Bits, into: &mut [u8], counts_from_before: bool) -> Result<()> {
    const ALL_ONES: u32 = 15;
    let mut of_lengths = [0; 20];
    let mut at = 0;
    while at < of_lengths.len() {
        let length = bits.take(4)?;
        let zeros = if length == ALL_ONES { bits.take(4)? } else { 0 };
        if zeros > 0 {
            at += zeros as usize + 2;
        } else {
            of_lengths[at] = length as u8;
            at += 1;
        }
    }
    let codes = Codes::new(&of_lengths)?;
    let mut at = 0;
    while at < into.len() {
        let meaning = codes.read(bits)?;
        if meaning < 16 {
            into[at] = if counts_from_before { (into[at] + meaning as u8) & 15 } else { meaning as u8 };
            at += 1;
            continue;
        }
        let count = if meaning % 2 == 0 { bits.take(3)? + 3 } else { bits.take(7)? + 11 };
        let same = match (meaning, at) {
            (18.., _) => 0,
            (_, 0) => return Err(Fault::Odd("a length repeats none")),
            _ => into[at - 1],
        };
        let end = (at + count as usize).min(into.len());
        into[at..end].fill(same);
        at = end;
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Written as zeros and ones; spaces only help the eye.
    pub fn written(text: &str) -> Vec<u8> {
        let bits: Vec<_> = text.bytes().filter(|sign| *sign != b' ').map(|sign| sign - b'0').collect();
        bits.chunks(8).map(|byte| byte.iter().enumerate().fold(0, |all, (at, bit)| all | bit << (7 - at))).collect()
    }

    fn bits(text: &str) -> Bits {
        Bits::new(Box::new(io::Cursor::new(written(text))))
    }

    #[test]
    fn bits_come_from_the_top_and_end_with_the_bytes() {
        let mut bits = bits("101 0110 1 00000001 11111111");
        assert_eq!([bits.take(3).unwrap(), bits.take(4).unwrap()], [5, 6]);
        bits.align().unwrap();
        assert_eq!((bits.taken(), bits.look(8).unwrap(), bits.take(0).unwrap()), (8, 1, 0));
        assert_eq!(bits.take(16).unwrap(), 0x1FF);
        assert!((0..20).any(|_| bits.take(8).is_err()));
    }

    #[test]
    fn short_and_long_codes_have_their_meanings() {
        let mut lengths = vec![0u8; 20];
        // 0, 10, 110 and so on, and two codes of the longest kind.
        (0..15).for_each(|at| lengths[at] = at as u8 + 1);
        lengths[17] = 15;
        let codes = Codes::new(&lengths).unwrap();
        for (text, meaning) in
            [("0", 0), ("10", 1), ("1111111110", 9), ("11111111110", 10), ("111111111111110", 14), ("111111111111111", 17)]
        {
            assert_eq!(codes.read(&mut bits(text)).unwrap(), meaning, "{text}");
        }
        assert!(Codes::new(&[1, 1, 1]).is_err());
        assert!(Codes::new(&[0, 2]).unwrap().read(&mut bits("11")).is_err());
        assert!(Codes::new(&[0; 4]).unwrap().read(&mut bits("0")).is_err());
    }

    #[test]
    fn lengths_of_codes_are_unpacked() {
        // Meanings 1, 16, 18 and 19 have codes of two bits, the others none.
        let text = format!("0000 0010 1111 1100 0010 0000 0010 0010 {}", "00 01 010 00 10 001 11 0000001");
        let mut made = [7; 23];
        lengths(&mut bits(&text), &mut made, false).unwrap();
        assert_eq!(made[..7], [1, 1, 1, 1, 1, 1, 1]);
        assert_eq!(made[7..], [0; 16]);
        let mut made = [15, 3, 9];
        lengths(&mut bits(&text), &mut made[..1], true).unwrap();
        assert_eq!(made, [0, 3, 9]);
    }
}
