//! Finds the words of a drawing: from version 9 on they lie packed in a PDF file, before that they are the file.

use super::scan::{Scanner, find};
use crate::error::Result;
use crate::pdf::filter::inflate;
use crate::zstd;

/// Above every real drawing; it stops a file from unpacking without end.
const MOST: usize = 1 << 30;
/// A small file may still hold a large picture of one colour.
const MOST_OF_A_SMALL_ONE: usize = 1 << 28;
const MOST_TIMES: usize = 1000;

/// Where the PostScript of a file for DOS begins, whose head also tells of a preview.
const HEAD_FOR_DOS: [u8; 4] = [0xC5, 0xD0, 0xD3, 0xC6];

pub fn is_postscript(file: &[u8]) -> bool {
    file.starts_with(b"%!PS") || file.starts_with(&HEAD_FOR_DOS)
}

/// Whether the words are those of Illustrator, or of a program that writes as it does.
pub fn is_known(file: &[u8]) -> bool {
    [&b"%AI3_"[..], b"%AI5_", b"%AI9_PrivateDataBegin"].iter().any(|mark| find(file, 0, mark).is_some())
}

/// The text of the drawing, and whether it breaks off.
pub fn whole(private: Vec<u8>) -> Result<(Vec<u8>, bool)> {
    /// Words can be packed twice: as letters, and in one of the ways of the PDF files.
    const MOST_LAYERS: usize = 4;
    let mut words = private;
    for _ in 0..MOST_LAYERS {
        if let Some(packed) = words.strip_prefix(b"%AI24_ZStandard_Data") {
            let most = packed.len().saturating_mul(MOST_TIMES).clamp(MOST_OF_A_SMALL_ONE, MOST);
            return zstd::unpack(packed, most);
        }
        if let Some(packed) = words.strip_prefix(b"%AI12_CompressedData") {
            return Ok((inflate(packed)?, false));
        }
        match inside(&words) {
            Some(inner) => words = inner,
            None => break,
        }
    }
    Ok((words, false))
}

/// What a file for DOS or an EPS file has around the words of the drawing goes away.
fn inside(file: &[u8]) -> Option<Vec<u8>> {
    if file.starts_with(&HEAD_FOR_DOS) {
        let number = |at: usize| file.get(at..at + 4)?.try_into().ok().map(|bytes| u32::from_le_bytes(bytes) as usize);
        let (start, length) = (number(4)?, number(8)?);
        return Some(file.get(start..)?.iter().take(length).copied().collect());
    }
    // An EPS file is first for printers, and behind that for Illustrator.
    let own = find(file, 0, b"%AI9_PrivateDataBegin")?;
    let packed = find(file, own, b"%AI9_DataStream")?;
    let data = Scanner::new(file, packed).ascii_85();
    let is_packed = !data.starts_with(b"%");
    Some(if is_packed { inflate(&data).ok()? } else { data })
}
