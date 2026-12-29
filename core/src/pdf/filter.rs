//! The stream filters a PDF may use for anything but pictures.

use std::io::Read;

use flate2::read::{DeflateDecoder, ZlibDecoder};

use crate::error::{Error, Result, damaged};

/// Above every real page or picture; it stops a small file from unpacking without end.
const MAX_LENGTH: u64 = 1 << 30;

pub struct Predictor {
    pub kind: usize,
    pub colors: usize,
    pub bits: usize,
    pub columns: usize,
}

/// A stream cut short keeps what could be read, as other readers do.
pub fn inflate(data: &[u8]) -> Result<Vec<u8>> {
    /// From here on it is looked first how long it gets: a list that grows by itself takes up to three times its bytes.
    const LARGE: u64 = 1 << 26;
    let mut out = Vec::new();
    let mut reader = ZlibDecoder::new(data).take(MAX_LENGTH);
    let mut failed = reader.by_ref().take(LARGE).read_to_end(&mut out).is_err();
    if !failed && out.len() as u64 == LARGE {
        out.reserve_exact(length(ZlibDecoder::new(data).take(MAX_LENGTH)).saturating_sub(out.len()));
        failed = reader.read_to_end(&mut out).is_err();
    }
    if failed && out.is_empty() && data.len() > 2 {
        // Some programs write a wrong header in front of good data.
        let _ = DeflateDecoder::new(&data[2..]).take(MAX_LENGTH).read_to_end(&mut out);
    }
    if out.len() as u64 == MAX_LENGTH {
        return Err(Error::Unsupported("a stream over 1 GB".into()));
    }
    if failed && out.is_empty() { damaged("a compressed stream cannot be read") } else { Ok(out) }
}

/// How many bytes come out, up to the first damage.
fn length(mut reader: impl Read) -> usize {
    let (mut part, mut length) = ([0; 1 << 14], 0);
    while let Ok(count @ 1..) = reader.read(&mut part) {
        length += count;
    }
    length
}

pub fn lzw(data: &[u8], early_change: bool) -> Vec<u8> {
    const CLEAR: usize = 256;
    const END: usize = 257;
    let early = usize::from(early_change);
    let mut out: Vec<u8> = Vec::new();
    // Each entry is a run of bytes already in `out`.
    let mut table: Vec<(usize, usize)> = Vec::new();
    let mut previous: Option<(usize, usize)> = None;
    let (mut width, mut held, mut bits) = (9, 0_u32, 0);
    for byte in data {
        held = held << 8 | u32::from(*byte);
        bits += 8;
        if bits < width {
            continue;
        }
        bits -= width;
        let code = (held >> bits) as usize & ((1 << width) - 1);
        let start = out.len();
        match code {
            CLEAR => {
                table.clear();
                previous = None;
                width = 9;
                continue;
            }
            END => break,
            0..=255 => out.push(code as u8),
            _ => {
                let run = match (table.get(code - 258), previous) {
                    (Some((from, length)), _) => *from..from + length,
                    // The code being defined right now: the previous run and its first byte again.
                    (None, Some((from, length))) if code - 258 == table.len() => from..from + length + 1,
                    _ => break,
                };
                if (out.len() + run.len()) as u64 > MAX_LENGTH {
                    break;
                }
                for at in run {
                    out.push(out[at]);
                }
            }
        }
        if let Some((from, length)) = previous
            && table.len() < 4096 - 258
        {
            table.push((from, length + 1));
        }
        previous = Some((start, out.len() - start));
        width = match table.len() + 258 + early {
            0..512 => 9,
            512..1024 => 10,
            1024..2048 => 11,
            _ => 12,
        };
    }
    out
}

pub fn ascii_hex(data: &[u8]) -> Vec<u8> {
    let digits: Vec<_> =
        data.iter().take_while(|byte| **byte != b'>').filter_map(|byte| char::from(*byte).to_digit(16)).collect();
    digits.chunks(2).map(|pair| (pair[0] << 4 | pair.get(1).unwrap_or(&0)) as u8).collect()
}

pub fn ascii_85(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut group: Vec<u32> = Vec::new();
    let mut flush = |group: &mut Vec<u32>| {
        let count = group.len();
        if count < 2 {
            return;
        }
        group.resize(5, 84);
        let value = group.iter().fold(0_u32, |sum, digit| sum.wrapping_mul(85).wrapping_add(*digit));
        out.extend_from_slice(&value.to_be_bytes()[..count - 1]);
        group.clear();
    };
    for byte in data {
        match byte {
            b'~' => break,
            b'z' if group.is_empty() => {
                group.resize(5, 0);
                flush(&mut group);
            }
            b'!'..=b'u' => {
                group.push(u32::from(byte - b'!'));
                if group.len() == 5 {
                    flush(&mut group);
                }
            }
            _ => {}
        }
    }
    flush(&mut group);
    out
}

pub fn run_length(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = data;
    while let Some((length, after)) = rest.split_first() {
        match usize::from(*length) {
            128 => break,
            count @ 0..128 => {
                let count = (count + 1).min(after.len());
                out.extend_from_slice(&after[..count]);
                rest = &after[count..];
            }
            count => {
                let Some((byte, after)) = after.split_first() else { break };
                out.resize(out.len() + 257 - count, *byte);
                rest = after;
            }
        }
    }
    out
}

impl Predictor {
    pub fn undo(&self, data: Vec<u8>) -> Result<Vec<u8>> {
        const TIFF: usize = 2;
        let row_bits = self.columns.checked_mul(self.colors).and_then(|samples| samples.checked_mul(self.bits));
        let Some(row) = row_bits.map(|bits| bits.div_ceil(8)).filter(|row| *row > 0) else {
            return damaged("a predictor has no columns");
        };
        // No row is longer than all there is.
        let row = row.min(data.len().max(1));
        let step = self.colors.saturating_mul(self.bits).div_ceil(8);
        match self.kind {
            0 | 1 => Ok(data),
            TIFF if self.bits == 8 => {
                let mut data = data;
                for line in data.chunks_mut(row) {
                    for at in step..line.len() {
                        line[at] = line[at].wrapping_add(line[at - step]);
                    }
                }
                Ok(data)
            }
            TIFF => Err(Error::Unsupported("a TIFF predictor for other than 8 bits".into())),
            _ => Ok(undo_png(&data, row, step)),
        }
    }
}

fn undo_png(data: &[u8], row: usize, step: usize) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(data.len());
    let mut above = vec![0; row];
    for line in data.chunks(row + 1) {
        let (kind, line) = (line[0], &line[1..]);
        let start = out.len();
        for (at, byte) in line.iter().enumerate() {
            let left = if at >= step { out[start + at - step] } else { 0 };
            let up = above[at];
            let corner = if at >= step { above[at - step] } else { 0 };
            let guess = match kind {
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => paeth(left, up, corner),
                _ => 0,
            };
            out.push(byte.wrapping_add(guess));
        }
        above[..line.len()].copy_from_slice(&out[start..]);
    }
    out
}

fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let guess = i16::from(left) + i16::from(up) - i16::from(corner);
    // The first of the nearest wins, so the order matters.
    [left, up, corner].into_iter().min_by_key(|byte| (guess - i16::from(*byte)).abs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lzw_sample_of_the_standard() {
        let packed = [0x80, 0x0b, 0x60, 0x50, 0x22, 0x0c, 0x0c, 0x85, 0x01];
        assert_eq!(lzw(&packed, true), [45, 45, 45, 45, 45, 65, 45, 45, 45, 66]);
    }

    #[test]
    fn text_filters() {
        assert_eq!(ascii_85(b"87cURD]i,\"Ebo80~>"), b"Hello World!");
        assert_eq!(ascii_85(b"z~>"), [0; 4]);
        assert_eq!(ascii_hex(b"48 656C6c6F2>"), b"Hello ");
        assert_eq!(run_length(&[2, 1, 2, 3, 254, 9, 128, 7]), [1, 2, 3, 9, 9, 9]);
    }

    #[test]
    fn png_rows() {
        let rows = [1, 1, 1, 1, 2, 1, 1, 1];
        let predictor = Predictor { kind: 15, colors: 1, bits: 8, columns: 3 };
        assert_eq!(predictor.undo(rows.to_vec()).unwrap(), [1, 2, 3, 2, 3, 4]);
    }
}
