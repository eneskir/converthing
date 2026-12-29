//! Whether a picture is all there, for the kinds of which FFmpeg says nothing when their end is missing.

use crate::kind::Kind;

/// Whether the file ends before the picture does.
pub fn is_cut(from: Kind, data: &[u8]) -> bool {
    match from {
        Kind::Qoi => is_cut_qoi(data).unwrap_or(true),
        // The same ending can mean another kind of light, which FFmpeg watches.
        Kind::Exr => is_cut_exr(data).unwrap_or(true),
        _ => false,
    }
}

fn is_cut_qoi(data: &[u8]) -> Option<bool> {
    let number = |at: usize| Some(u64::from(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?)));
    let count = number(4)? * number(8)?;
    let (mut at, mut dots) = (14, 0);
    while dots < count {
        let (length, more) = match *data.get(at)? {
            0xFE => (4, 1),
            0xFF => (5, 1),
            byte if byte >> 6 == 2 => (2, 1),
            byte if byte >> 6 == 3 => (1, u64::from(byte & 0x3F) + 1),
            _ => (1, 1),
        };
        at += length;
        dots += more;
    }
    Some(at > data.len())
}

/// Behind the names of its parts it says where each block lies.
fn is_cut_exr(data: &[u8]) -> Option<bool> {
    const TILES: u32 = 0x200;
    const DEEP: u32 = 0x800;
    const PARTS: u32 = 0x1000;
    let number = |at: usize| Some(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?));
    let after_name = |at: usize| Some(at + data.get(at..)?.iter().position(|&byte| byte == 0)? + 1);
    let flags = number(4)?;
    let mut at = 8;
    loop {
        let behind = after_name(at)?;
        if behind > at + 1 {
            let size = after_name(behind)?;
            at = size.checked_add(4)?.checked_add(number(size)? as usize)?;
            continue;
        }
        at = behind;
        // Several pictures have a head each, and an empty one ends them.
        if flags & PARTS == 0 {
            break;
        }
        if *data.get(at)? == 0 {
            at += 1;
            break;
        }
    }
    // The table ends where the first block begins.
    let (mut first, mut last) = (u64::MAX, 0);
    while (at as u64) < first {
        let place = u64::from_le_bytes(data.get(at..at.checked_add(8)?)?.try_into().ok()?);
        if place >= data.len() as u64 || place <= at as u64 {
            return Some(true);
        }
        (first, last) = (first.min(place), last.max(place));
        at += 8;
    }
    if flags & (PARTS | DEEP) != 0 {
        return Some(false);
    }
    let before = if flags & TILES == 0 { 4 } else { 16 };
    let size = number(usize::try_from(last).ok()? + before)?;
    Some(last + before as u64 + 4 + u64::from(size) > data.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_end_is_noticed() {
        let mut qoi = b"qoif".to_vec();
        qoi.extend([0, 0, 0, 4, 0, 0, 0, 2, 3, 0]);
        // One dot, one near it, and six that are the same.
        qoi.extend([0xFE, 9, 9, 9, 0x6A, 0xC5]);
        assert!(!is_cut(Kind::Qoi, &qoi) && is_cut(Kind::Qoi, &qoi[..19]) && is_cut(Kind::Qoi, &qoi[..12]));
        assert!(!is_cut(Kind::Png, &[]));
    }

    #[test]
    fn a_missing_block_is_noticed() {
        let mut exr = vec![0x76, 0x2F, 0x31, 0x01, 2, 0, 0, 0];
        exr.extend(b"lineOrder\0lineOrder\0\x01\0\0\0\0\0");
        let first = exr.len() as u64 + 16;
        exr.extend(first.to_le_bytes());
        exr.extend((first + 11).to_le_bytes());
        for line in 0..2u32 {
            exr.extend(line.to_le_bytes());
            exr.extend([3, 0, 0, 0, 7, 7, 7]);
        }
        assert!(!is_cut(Kind::Exr, &exr));
        assert!((5..exr.len()).all(|length| is_cut(Kind::Exr, &exr[..length])));
    }
}
