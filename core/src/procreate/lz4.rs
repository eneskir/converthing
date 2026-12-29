//! LZ4 in Apple's framing: `bv41` (packed) and `bv4-` (raw) blocks, closed by `bv4$`.
//! A block may refer back into the blocks before it.

use crate::error::{Result, damaged};

pub fn unpack(source: &[u8], length: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(length);
    let mut rest = source;
    loop {
        let Some((kind, after)) = rest.split_at_checked(4) else {
            return damaged("a tile ends early");
        };
        match kind {
            b"bv4$" => break,
            b"bv41" => {
                let (unpacked, after) = u32_le(after)?;
                let (packed, after) = u32_le(after)?;
                let Some((block, after)) = after.split_at_checked(packed) else {
                    return damaged("a tile ends early");
                };
                let end = out.len() + unpacked;
                if end > length {
                    return damaged("a tile is larger than it can be");
                }
                unpack_block(block, &mut out, end)?;
                rest = after;
            }
            b"bv4-" => {
                let (raw, after) = u32_le(after)?;
                let Some((block, after)) = after.split_at_checked(raw) else {
                    return damaged("a tile ends early");
                };
                out.extend_from_slice(block);
                rest = after;
            }
            _ => return damaged("a tile has an unknown LZ4 block"),
        }
    }
    if out.len() != length {
        return damaged("a tile has the wrong size");
    }
    Ok(out)
}

fn u32_le(bytes: &[u8]) -> Result<(usize, &[u8])> {
    match bytes.split_first_chunk::<4>() {
        Some((value, rest)) => Ok((u32::from_le_bytes(*value) as usize, rest)),
        None => damaged("a tile ends early"),
    }
}

fn unpack_block(block: &[u8], out: &mut Vec<u8>, end: usize) -> Result<()> {
    let mut input = Input { bytes: block, at: 0 };
    while input.at < block.len() {
        let token = input.byte()?;
        let literals = input.length(token >> 4)?;
        let Some(bytes) = block.get(input.at..input.at + literals) else {
            return damaged("a tile ends early");
        };
        if out.len() + literals > end {
            return damaged("a tile is larger than it can be");
        }
        out.extend_from_slice(bytes);
        input.at += literals;
        if input.at == block.len() {
            break;
        }
        let distance = input.byte()? as usize | (input.byte()? as usize) << 8;
        let length = input.length(token & 15)? + 4;
        if out.len() + length > end {
            return damaged("a tile is larger than it can be");
        }
        copy_back(out, distance, length)?;
    }
    if out.len() != end {
        return damaged("a tile has the wrong size");
    }
    Ok(())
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

    fn length(&mut self, short: u8) -> Result<usize> {
        let mut length = short as usize;
        if short == 15 {
            loop {
                let more = self.byte()?;
                length += more as usize;
                if more != 255 {
                    break;
                }
            }
        }
        Ok(length)
    }
}

/// Repeats `length` bytes from `distance` bytes before the end; the two ranges may overlap.
pub fn copy_back(out: &mut Vec<u8>, distance: usize, length: usize) -> Result<()> {
    if distance == 0 || distance > out.len() {
        return damaged("a tile points before its start");
    }
    let start = out.len() - distance;
    if distance >= length {
        out.extend_from_within(start..start + length);
    } else {
        for i in start..start + length {
            out.push(out[i]);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn framed(unpacked: u32, block: &[u8]) -> Vec<u8> {
        let mut out = b"bv41".to_vec();
        out.extend(unpacked.to_le_bytes());
        out.extend((block.len() as u32).to_le_bytes());
        out.extend(block);
        out
    }

    #[test]
    fn repeats_and_reaches_into_the_block_before() {
        let mut source = framed(9, &[0x11, b'a', 1, 0, 0x30, b'x', b'y', b'z']);
        source.extend(framed(7, &[0x00, 9, 0, 0x30, b'1', b'2', b'3']));
        source.extend(b"bv4-\x02\x00\x00\x00!?");
        source.extend(b"bv4$");
        assert_eq!(unpack(&source, 18).unwrap(), b"aaaaaaxyzaaaa123!?");
    }

    #[test]
    fn refuses_damaged_tiles() {
        assert!(unpack(b"bv41", 4).is_err());
        assert!(unpack(b"nope", 4).is_err());
        assert!(unpack(b"bv4$", 4).is_err());
        let before_start = [framed(5, &[0x10, b'a', 9, 0]), b"bv4$".to_vec()].concat();
        assert!(unpack(&before_start, 5).is_err());
        let too_long = [framed(5, &[0x50, 1, 2, 3, 4, 5]), b"bv4$".to_vec()].concat();
        assert!(unpack(&too_long, 4).is_err());
    }
}
