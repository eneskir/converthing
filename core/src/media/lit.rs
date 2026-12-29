//! Pictures that hold light instead of the numbers of a screen: OpenEXR, Radiance and PFM.

use super::bright;
use super::ffmpeg::{self, Input};
use super::raw::{Hue, Raw};
use crate::error::{Error, Result};
use crate::kind::Kind;

pub fn is(kind: Kind) -> bool {
    matches!(kind, Kind::Exr | Kind::Hdr)
}

/// How the numbers of such a picture stand in what FFmpeg hands over: a plane for each part, green first.
struct Planes {
    count: usize,
    bytes: usize,
    is_large_first: bool,
    has_cover: bool,
}

impl Planes {
    fn of(name: &str) -> Option<Self> {
        let (count, rest) = [("gbrapf", 4), ("gbrpf", 3), ("grayf", 1)]
            .iter()
            .find_map(|(start, count)| Some((*count, name.strip_prefix(start)?)))?;
        let bytes = if rest.starts_with("16") { 2 } else { 4 };
        Some(Self { count, bytes, is_large_first: rest.ends_with("be"), has_cover: count == 4 })
    }

    fn number(&self, light: &[u8], plane: usize, at: usize, dots: usize) -> f32 {
        let place = (plane.min(self.count - 1) * dots + at) * self.bytes;
        let mut bytes = [0; 4];
        bytes[..self.bytes].copy_from_slice(&light[place..place + self.bytes]);
        if self.is_large_first {
            bytes[..self.bytes].reverse();
        }
        let number = if self.bytes == 2 { half(u16::from_le_bytes([bytes[0], bytes[1]])) } else { f32::from_le_bytes(bytes) };
        if number.is_finite() {
            number
        } else if number == f32::INFINITY {
            f32::MAX
        } else {
            0.0
        }
    }
}

/// A fraction of two bytes.
fn half(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let (power, rest) = (i32::from(bits >> 10 & 31), f32::from(bits & 1023) / 1024.0);
    sign * match power {
        0 => rest * 2f32.powi(-14),
        31 if rest == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        _ => (1.0 + rest) * 2f32.powi(power - 15),
    }
}

/// The picture in the colours of a screen, and what is wrong with the file.
pub fn read(input: &Input) -> Result<(Raw, Option<String>)> {
    const USUAL: &str = "gbrapf32le";
    let source = ffmpeg::probe(input)?;
    let stream = source.video().ok_or(Error::Lacks("picture"))?;
    let (width, height) = (stream.width as usize, stream.height as usize);
    let own = Planes::of(&stream.pix_fmt).map(|planes| (planes, &stream.pix_fmt[..]));
    let (planes, name) = own.or_else(|| Some((Planes::of(USUAL)?, USUAL))).ok_or(Error::Lacks("picture"))?;
    let (light, told) = ffmpeg::take(input, &["-map", "0:v:0", "-frames:v", "1", "-pix_fmt", name, "-f", "rawvideo", "pipe:1"])?;
    let dots = width * height;
    if dots == 0 || light.len() < dots * planes.count * planes.bytes {
        return Err(Error::Damaged("it ends before the picture does".into()));
    }
    let number = |plane: usize, at: usize| planes.number(&light, plane, at, dots);
    // What can be seen through is mixed with black already.
    let cover = |at: usize| if planes.has_cover { number(3, at).clamp(0.0, 1.0) } else { 1.0 };
    let part = |at: usize| {
        let cover = cover(at);
        let share = if cover > 0.0 { 1.0 / cover } else { 1.0 };
        [2, 0, 1].map(|plane| number(plane, at) * share)
    };
    let (shown, is_too_bright) = bright::of_light(part, (width, height));
    let covers: Vec<u8> = if planes.has_cover {
        (0..dots).flat_map(|at| ((cover(at) * 65535.0).round() as u16).to_be_bytes()).collect()
    } else {
        Vec::new()
    };
    let raw = Raw {
        width,
        height,
        bytes: 2,
        hue: Hue::Lights,
        inks: None,
        dots: shown,
        cover: planes.has_cover.then_some(covers).filter(|covers| covers.iter().any(|&byte| byte != 0xFF)),
        is_black_or_white: false,
        has_table: false,
        was_light: true,
        is_too_bright,
        is_cut: false,
    };
    Ok((raw, ffmpeg::reason(&told)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fraction_of_two_bytes_is_read() {
        for (bits, number) in
            [(0x3C00, 1.0), (0x3800, 0.5), (0xC000, -2.0), (0x7BFF, 65504.0), (0, 0.0), (0x0001, 5.960_464_5e-8)]
        {
            assert_eq!(half(bits), number);
        }
        assert_eq!(half(0x7C00), f32::INFINITY);
    }

    #[test]
    fn planes_are_known_by_the_name_of_their_numbers() {
        let light: Vec<u8> = [0.25f32, 0.5, 1.0].iter().flat_map(|part| part.to_le_bytes()).collect();
        let planes = Planes::of("gbrpf32le").unwrap();
        assert_eq!([0, 1, 2].map(|plane| planes.number(&light, plane, 0, 1)), [0.25, 0.5, 1.0]);
        // Greys are the same in all parts.
        let planes = Planes::of("grayf32le").unwrap();
        assert_eq!(planes.number(&light, 2, 1, 3), 0.5);
        assert!(Planes::of("rgb48le").is_none());
    }
}
