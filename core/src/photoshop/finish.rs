//! Puts the picture that Photoshop was told to leave out into a file, made of the layers, so that it is read like any other.

use crate::document::Loss;
use crate::error::{Error, Result};
use crate::hands::fill;
use crate::kind::Kind;
use crate::media::labels;
use crate::media::raw::{self, Hue};
use crate::profile;

use super::Photo;
use super::compose::compose;
use super::cursor::Cursor;
use super::packed::Packed;

/// A file with the finished picture in place of the layers, and which layers could not be drawn as Photoshop does.
pub fn finish(data: &[u8]) -> Result<(Vec<u8>, Vec<Loss>)> {
    const HEADER: usize = 26;
    let photo = Photo::read(data)?;
    if photo.layers.is_empty() {
        return Err(Error::NoFinishedPicture);
    }
    let (sheet, losses) = compose(&photo)?;
    let numbers = photo.hue.numbers();
    let step = numbers + 1;
    let is_clear = sheet.dots.iter().skip(numbers).step_by(step).any(|solid| *solid < 1.0 - 0.5 / 255.0);

    let mut from = Cursor::new(data);
    let notes = (|| {
        from.take(HEADER)?;
        let table = from.count()?;
        from.take(table)?;
        let resources = from.count()?;
        from.take(resources)?;
        data.get(HEADER..HEADER + 4 + table + 4 + resources)
    })();
    // Selections and inks of its own stand only here, also in a file without the finished picture.
    let further = further_channels(data, &photo).unwrap_or_default();
    let line = photo.width * (photo.bits / 8);
    let channels = numbers + usize::from(is_clear) + further.len() / (line * photo.height);
    let mut made = [&data[..12], &(channels as u16).to_be_bytes(), &data[14..HEADER], notes.ok_or(Error::Broken)?].concat();
    note_that_it_is_there(&mut made[HEADER..]);
    // A list of layers that is empty, but whose count below zero says that the first channel past the colours is the cover.
    let wide = if data[5] == 2 { 8 } else { 4 };
    let length = |length: u64| length.to_be_bytes()[8 - wide..].to_vec();
    let list = if is_clear { [length(wide as u64 + 2), length(2), (-1_i16).to_be_bytes().to_vec()].concat() } else { length(0) };
    made.extend(list);
    made.extend([0, 0]);

    let bytes = photo.bits / 8;
    let begin = made.len();
    let size = line.checked_mul(photo.height * (numbers + usize::from(is_clear))).ok_or(Error::NoMemory)?;
    made.try_reserve_exact(size + further.len()).map_err(|_| Error::NoMemory)?;
    made.resize(begin + size, 0);
    fill(&mut made[begin..], line, |row, to| {
        let (channel, y) = (row / photo.height, row % photo.height);
        let dots = &sheet.dots[y * photo.width * step..][..photo.width * step];
        for (to, dot) in to.chunks_exact_mut(bytes).zip(dots.chunks_exact(step)) {
            let solid = dot[numbers];
            let number = if channel == numbers { solid } else { on_white(&photo, dot[channel], solid, channel) };
            match bytes {
                1 => to[0] = (number * 255.0 + 0.5) as u8,
                2 => to.copy_from_slice(&((number * 65535.0 + 0.5) as u16).to_be_bytes()),
                _ => to.copy_from_slice(&number.to_be_bytes()),
            }
        }
    });
    made.extend(further);
    Ok((made, losses))
}

/// The channels behind those of the colours, and behind the one that tells what can be seen through.
fn further_channels(data: &[u8], photo: &Photo) -> Option<Vec<u8>> {
    labels::own_inks(Kind::Psd, data).filter(|inks| !inks.is_duotone())?;
    let count = labels::number(data, 12, 2)?;
    let (layers, at) = raw::layers(data)?;
    let first = photo.hue.numbers() + usize::from(raw::has_clear_places(layers, photo.is_large));
    let line = photo.width * (photo.bits / 8);
    let rows = photo.height.checked_mul(count)?;
    let packed = Packed { data: data.get(at..)?, line, bits: photo.bits, rows, listed: rows, is_large: photo.is_large };
    let (lines, _) = packed.open(255)?;
    lines.get(first * photo.height * line..).map(<[u8]>::to_vec)
}

/// Photoshop mixes the colour of half clear dots with white.
fn on_white(photo: &Photo, own: f32, solid: f32, channel: usize) -> f32 {
    let white = if photo.hue == Hue::Lab && channel > 0 { 128.0 / 255.0 } else { 1.0 };
    if photo.bits == 32 {
        if solid >= 1.0 { own } else { profile::light(profile::on_screen(own) * solid + white * (1.0 - solid)) }
    } else {
        own * solid + white * (1.0 - solid)
    }
}

/// In the resources, behind the table of colours.
fn note_that_it_is_there(notes: &mut [u8]) {
    const VERSION: [u8; 2] = 1057_u16.to_be_bytes();
    let head = [&b"8BIM"[..], &VERSION, &[0, 0]].concat();
    if let Some(at) = notes.windows(head.len()).position(|bytes| bytes == head)
        && let Some(is_there) = notes.get_mut(at + head.len() + 4 + 4)
    {
        *is_there = 1;
    }
}
