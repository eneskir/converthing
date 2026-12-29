//! The table of pictures.

use std::rc::Rc;

use crate::cdr::record::Record;
use crate::cdr::tree::{Node, list};
use crate::error::{Error, Result};
use crate::vector::{Image, Pixels};

/// Pixels per inch every picture is stored with; the object that shows it scales it.
pub const RESOLUTION: f64 = 300.0;

/// Bytes from the start of a block of pixels to its first row.
const BLOCK_HEAD: usize = 78;

pub fn table(images: &[Rc<Image>]) -> Node {
    list(b"bmpt", (1..).zip(images).map(|(id, image)| Node::Picture(id, image.clone())).collect())
}

/// Adds the record of a picture to `out`.
pub fn record(id: u32, image: &Image, out: &mut Vec<u8>) -> Result<()> {
    /// Places in the record count from here.
    const START: usize = 8;
    const FIRST_BLOCK: u32 = 32;
    const RGB: u32 = 1;
    const CMYK: u32 = 3;
    const ALPHA: u32 = 99;
    /// In millionths of a pixel per millimetre.
    const PER_MILLIMETRE: u32 = (RESOLUTION / 25.4 * 1e6) as u32;

    let size = (image.width, image.height);
    let whole = |channels: usize| BLOCK_HEAD + row_of(size, channels) * image.height as usize;
    let (model, channels, colors) = match &image.pixels {
        Pixels::Rgb(rgb) => (RGB, 3, rgb),
        Pixels::Cmyk(cmyk) => (CMYK, 4, cmyk),
    };
    let alpha = image.alpha.as_ref().map_or(0, |_| whole(1));
    let alpha_at = if alpha == 0 { 0 } else { FIRST_BLOCK + length(whole(channels))? };
    let length = length(FIRST_BLOCK as usize + whole(channels) + alpha)?;
    out.reserve(START + length as usize);
    let head = Record::default().u32(id).u32(1).u32(0x4955).u32(length).u32(0).u32(FIRST_BLOCK);
    out.extend(head.u32(alpha_at).u32(0).u32(2).u32(0xff).0);
    block(model, size, channels, PER_MILLIMETRE, colors, out)?;
    if let Some(alpha) = &image.alpha {
        block(ALPHA, size, 1, 0, alpha, out)?;
    }
    Ok(())
}

/// The bytes of a row, filled up to a multiple of 4.
fn row_of((width, _): (u32, u32), channels: usize) -> usize {
    (width as usize * channels).next_multiple_of(4)
}

/// The rows stand from the bottom, and of lights blue comes first.
fn block(model: u32, size: (u32, u32), channels: usize, resolution: u32, pixels: &[u8], out: &mut Vec<u8>) -> Result<()> {
    let (width, height) = size;
    let row = row_of(size, channels);
    let whole = length(row * height as usize)?;
    let head = Record::default().u16(0x4952).u32(length(BLOCK_HEAD + whole as usize)?).u32(0).u32(BLOCK_HEAD as u32);
    let head = head.u32(model).u32(1).u32(width).u32(height).u32(1).u32(channels as u32 * 8).u32(row as u32).u32(whole).u32(0);
    out.extend(head.u32(resolution).u32(resolution).u32(0).u32(64).zeros(12).0);
    for line in pixels.chunks_exact(width as usize * channels).rev() {
        if channels == 3 {
            out.extend(line.chunks_exact(3).flat_map(|pixel| [pixel[2], pixel[1], pixel[0]]));
        } else {
            out.extend(line);
        }
        out.extend(std::iter::repeat_n(0, row - line.len()));
    }
    Ok(())
}

fn length(bytes: usize) -> Result<u32> {
    u32::try_from(bytes).map_err(|_| Error::Unsupported("pictures over 4 GB".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_with_see_through_pixels() {
        let pixels = Pixels::Rgb(vec![1, 2, 3, 4, 5, 6]);
        let mut bytes = Vec::new();
        record(7, &Image { width: 1, height: 2, pixels, alpha: Some(vec![10, 20]) }, &mut bytes).unwrap();
        let int = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let first_row = 40 + BLOCK_HEAD;
        assert_eq!(bytes[first_row..first_row + 8], [6, 5, 4, 0, 3, 2, 1, 0]);
        let alpha = int(24) as usize + 8;
        assert_eq!(alpha, first_row + 8);
        assert_eq!(bytes[alpha..alpha + 2], *b"RI");
        assert_eq!(bytes[alpha + BLOCK_HEAD..], [20, 0, 0, 0, 10, 0, 0, 0]);
        assert_eq!(int(12) as usize, bytes.len() - 8);
    }
}
