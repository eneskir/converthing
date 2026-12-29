//! What news agencies and Photoshop write beside a picture: records of numbered lines, inside numbered pieces.

use crate::media::labels::number;
use crate::pdf::digest::md5;

use super::{Sweep, Trace, exif, xmp};

const MARK: u8 = 0x1C;

/// The lines without what goes, or nothing when all of them stay.
pub(super) fn swept(data: &[u8], sweep: &mut Sweep) -> Option<Vec<u8>> {
    const HEAD: usize = 5;
    const TOLD: u8 = 2;
    let (mut out, mut from) = (Vec::with_capacity(data.len()), 0);
    let (mut is_changed, mut has_words) = (false, false);
    while data.get(from) == Some(&MARK) {
        let &[_, record, line, high, low] = data.get(from..from + HEAD)?.first_chunk()?;
        let length = usize::from(high) << 8 | usize::from(low);
        // Longer lines say how long their length is; none of those that a person fills in is as long.
        let end = from.checked_add(HEAD + length).filter(|&end| high & 0x80 == 0 && end <= data.len())?;
        let goes = record == TOLD && {
            let said = String::from_utf8_lossy(&data[from + HEAD..end]);
            trace_of(line).is_some_and(|trace| sweep.meets(trace, said.trim()))
        };
        if goes {
            is_changed = true;
        } else {
            has_words |= record == TOLD && line != 0;
            out.extend_from_slice(&data[from..end]);
        }
        from = end;
    }
    is_changed.then(|| if has_words { out } else { Vec::new() })
}

fn trace_of(line: u8) -> Option<Trace> {
    Some(match line {
        5 | 105 => Trace::Title,
        15 | 20 | 25 => Trace::Keywords,
        26 | 27 | 90 | 92 | 95 | 100 | 101 => Trace::Place,
        55 | 60 | 62 | 63 => Trace::Date,
        65 | 70 => Trace::Program,
        80 | 85 | 118 | 122 => Trace::Author,
        110 | 115 | 116 => Trace::Copyright,
        40 | 103 | 120 => Trace::Caption,
        _ => return None,
    })
}

/// The pieces of Photoshop without what goes, or nothing when all of them stay.
pub(super) fn pieces_swept(data: &[u8], sweep: &mut Sweep) -> Option<Vec<u8>> {
    const LINES: usize = 1028;
    const MARKED: usize = 1034;
    const ADDRESS: usize = 1035;
    const PREVIEWS: [usize; 2] = [1033, 1036];
    const CAMERA: usize = 1058;
    const PACKET: usize = 1060;
    const DIGEST: usize = 1061;
    let (mut out, mut from) = (Vec::with_capacity(data.len()), 0);
    let mut is_changed = false;
    let mut lines = None;
    let mut digest = None;
    while data.get(from..)?.starts_with(b"8BIM") {
        let name = number(data, from + 4, 2)?;
        let label = usize::from(*data.get(from + 6)?) + 1;
        let body = from + 6 + label + label % 2;
        let length = number(data, body, 4)?;
        let piece = data.get(body + 4..body.checked_add(4 + length)?)?;
        let new = match name {
            LINES => swept(piece, sweep),
            // The mark that something is protected, and the address of whoever owns it.
            MARKED if piece.iter().any(|&byte| byte != 0) => sweep.meets(Trace::Copyright, "").then(Vec::new),
            ADDRESS => sweep.meets(Trace::Copyright, &String::from_utf8_lossy(piece)).then(Vec::new),
            name if PREVIEWS.contains(&name) => {
                // Behind a head of 28 bytes. That of the camera is the one that programs leave behind.
                sweep.preview = sweep.preview.take().or_else(|| Some(piece.get(28..)?.to_vec()));
                sweep.meets(Trace::Preview, "").then(Vec::new)
            }
            CAMERA | PACKET => {
                let mut whole = piece.to_vec();
                if name == CAMERA {
                    exif::sweep(&mut whole, false, sweep);
                } else {
                    xmp::sweep(&mut whole, sweep);
                }
                (whole != piece).then_some(whole)
            }
            _ => None,
        };
        is_changed |= new.is_some();
        let piece = new.as_deref().unwrap_or(piece);
        if name == LINES {
            lines = Some(piece.to_vec());
        }
        if !piece.is_empty() || new.is_none() {
            if name == DIGEST && piece.len() == 16 {
                digest = Some(out.len() + body - from + 4);
            }
            out.extend_from_slice(&data[from..body]);
            out.extend((piece.len() as u32).to_be_bytes());
            out.extend_from_slice(piece);
            out.resize(out.len() + piece.len() % 2, 0);
        }
        from = (body + 4 + length + length % 2).min(data.len());
    }
    // Programs compare the lines with their digest, and trust the older of two notes when it is wrong.
    if let (Some(lines), Some(at)) = (lines, digest) {
        out[at..at + 16].copy_from_slice(&md5(&lines));
    }
    is_changed.then_some(out)
}
