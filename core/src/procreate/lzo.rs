//! LZO1X, written from the stream description in the Linux kernel documentation
//! (<https://docs.kernel.org/staging/lzo.html>).

use super::lz4::copy_back;
use crate::error::{Result, damaged};

/// What the instruction before left behind; it changes the meaning of instructions 0 to 15.
#[derive(Clone, Copy)]
enum After {
    Match { literals: usize },
    LongLiteral,
}

pub fn unpack(source: &[u8], length: usize) -> Result<Vec<u8>> {
    let mut input = Input { bytes: source, at: 0 };
    let mut out = Vec::with_capacity(length);
    let mut state = After::Match { literals: 0 };

    if let Some(&first) = source.first()
        && first > 17
    {
        input.at = 1;
        let literals = first as usize - 17;
        input.copy(&mut out, literals, length)?;
        state = if literals < 4 { After::Match { literals } } else { After::LongLiteral };
    }

    loop {
        let code = input.byte()? as usize;
        let (distance, count, literals) = match code {
            0..16 => match state {
                After::Match { literals: 0 } => {
                    let run = 3 + input.length(code, 15)?;
                    input.copy(&mut out, run, length)?;
                    state = After::LongLiteral;
                    continue;
                }
                After::Match { .. } => (((input.byte()? as usize) << 2) + (code >> 2) + 1, 2, code & 3),
                After::LongLiteral => (((input.byte()? as usize) << 2) + (code >> 2) + 2049, 3, code & 3),
            },
            16..32 => {
                let count = 2 + input.length(code & 7, 7)?;
                let word = input.word()?;
                let distance = 16384 + ((code & 8) << 11) + (word >> 2);
                if distance == 16384 {
                    break;
                }
                (distance, count, word & 3)
            }
            32..64 => {
                let count = 2 + input.length(code & 31, 31)?;
                let word = input.word()?;
                ((word >> 2) + 1, count, word & 3)
            }
            64..128 => (((input.byte()? as usize) << 3) + ((code >> 2) & 7) + 1, 3 + ((code >> 5) & 1), code & 3),
            _ => (((input.byte()? as usize) << 3) + ((code >> 2) & 7) + 1, 5 + ((code >> 5) & 3), code & 3),
        };
        if out.len() + count > length {
            return damaged("a tile is larger than it can be");
        }
        copy_back(&mut out, distance, count)?;
        input.copy(&mut out, literals, length)?;
        state = After::Match { literals };
    }
    if out.len() != length {
        return damaged("a tile has the wrong size");
    }
    Ok(out)
}

struct Input<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Input<'_> {
    fn byte(&mut self) -> Result<u8> {
        let Some(&byte) = self.bytes.get(self.at) else {
            return damaged("a tile ends early");
        };
        self.at += 1;
        Ok(byte)
    }

    fn word(&mut self) -> Result<usize> {
        Ok(self.byte()? as usize | (self.byte()? as usize) << 8)
    }

    /// A zero in the instruction means the length goes on: every zero byte adds 255.
    fn length(&mut self, short: usize, base: usize) -> Result<usize> {
        if short != 0 {
            return Ok(short);
        }
        let mut length = base;
        loop {
            match self.byte()? {
                0 => length += 255,
                last => return Ok(length + last as usize),
            }
        }
    }

    fn copy(&mut self, out: &mut Vec<u8>, count: usize, limit: usize) -> Result<()> {
        let Some(bytes) = self.bytes.get(self.at..self.at + count) else {
            return damaged("a tile ends early");
        };
        if out.len() + count > limit {
            return damaged("a tile is larger than it can be");
        }
        out.extend_from_slice(bytes);
        self.at += count;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const END: [u8; 3] = [0x11, 0, 0];

    #[test]
    fn follows_literals_and_matches() {
        let source = [&[17 + 4, b'a', b'b', b'c', b'd'][..], &[0x40 | (3 << 2) | 1, 0, b'!'], &END].concat();
        assert_eq!(unpack(&source, 8).unwrap(), b"abcdabc!");
        let long = [&[0x00, 1][..], &[7; 19], &[0x20, 1, 0, 0], &END].concat();
        assert_eq!(unpack(&long, 19 + 34).unwrap(), vec![7; 53]);
    }

    #[test]
    fn refuses_damaged_tiles() {
        assert!(unpack(&[], 4).is_err());
        assert!(unpack(&[17 + 4, 1, 2], 4).is_err());
        assert!(unpack(&END, 4).is_err());
        assert!(unpack(&[17 + 4, 1, 2, 3, 4, 0x4c, 9, 0x11, 0, 0], 7).is_err());
    }
}
