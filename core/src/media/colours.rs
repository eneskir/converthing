//! What the numbers of a picture look like on a screen, and inks as a PDF holds them.

use std::borrow::Cow;

use crate::hands::{beside, fill};
use crate::lines::{InPdf, Lines};
use crate::photoshop::inks::Inks;
use crate::profile::{self, Profile, Screen};

use super::labels::Turn;
use super::paper::{Colours, Dots, Packing};
use super::raw::{Hue, Raw};

/// How the numbers of a line become those of a screen.
enum Look<'a> {
    AsTheyAre,
    /// For every grey.
    Greys(Vec<u16>),
    /// For numbers of one byte.
    Quick(Screen<'a>),
    Fine(&'a Profile),
    Lab,
    /// For every grey the light of all inks that follow it.
    Table(Vec<[u8; 3]>),
    Mixed(Mixed<'a>),
}

/// Inks of its own over other colours, if there are any.
struct Mixed<'a> {
    inks: &'a Inks,
    /// Those colours as a picture without dots, how they look, and which ink gives each of their numbers.
    below: Option<(Raw, Box<Look<'a>>, Vec<Option<usize>>)>,
}

impl<'a> Look<'a> {
    fn of(raw: &'a Raw, own: Option<&'a Profile>) -> Self {
        match (&raw.inks, raw.hue) {
            (Some(inks), Hue::Own(_)) => Self::Mixed(Mixed::of(inks, raw, own)),
            (Some(inks), _) if raw.bytes == 1 => Self::Table(table_of(inks)),
            _ => Self::plain(raw, own),
        }
    }

    fn plain(raw: &Raw, own: Option<&'a Profile>) -> Self {
        let own = own.filter(|own| own.numbers() == raw.hue.numbers());
        match (raw.hue, own) {
            (Hue::Lab, _) => Self::Lab,
            (Hue::Inks, own) => Self::with(own.unwrap_or_else(|| Profile::coated()), raw),
            (Hue::Grey, Some(own)) if !raw.is_black_or_white => {
                let most = if raw.bytes == 1 { 255 } else { u16::MAX };
                let seen = |number| own.seen(&[light(raw, f32::from(number) / f32::from(most))])[1];
                Self::Greys((0..=most).map(|number| (seen(number) * f32::from(most)).round() as u16).collect())
            }
            (Hue::Lights, Some(own)) => Self::with(own, raw),
            _ => Self::AsTheyAre,
        }
    }

    fn with(profile: &'a Profile, raw: &Raw) -> Self {
        if raw.bytes == 1 { Self::Quick(Screen::new(profile)) } else { Self::Fine(profile) }
    }

    fn line<'b>(&self, raw: &Raw, line: &'b [u8]) -> Cow<'b, [u8]> {
        let numbers = line.chunks_exact(raw.bytes).map(|number| number.iter().fold(0, |all, &byte| all << 8 | u16::from(byte)));
        let most = if raw.bytes == 1 { 255.0 } else { 65535.0 };
        let put = |to: &mut Vec<u8>, number: u16| to.extend_from_slice(&number.to_be_bytes()[2 - raw.bytes..]);
        let dots = |seen: &dyn Fn([f32; 4]) -> [f32; 3]| {
            let mut to = Vec::with_capacity(line.len());
            for dot in line.chunks_exact(raw.hue.numbers() * raw.bytes) {
                let mut held = [0.0; 4];
                for (number, bytes) in held.iter_mut().zip(dot.chunks_exact(raw.bytes)) {
                    *number = f32::from(bytes.iter().fold(0, |all, &byte| all << 8 | u16::from(byte)));
                }
                seen(held).iter().for_each(|light| put(&mut to, (light * most).round() as u16));
            }
            Cow::Owned(to)
        };
        match self {
            Self::AsTheyAre => Cow::Borrowed(line),
            Self::Greys(greys) => {
                let mut to = Vec::with_capacity(line.len());
                numbers.for_each(|number| put(&mut to, greys[usize::from(number)]));
                Cow::Owned(to)
            }
            Self::Quick(screen) => Cow::Owned(screen.show(line)),
            Self::Fine(profile) => dots(&|dot| profile.seen(&dot.map(|number| light(raw, number / most))[..raw.hue.numbers()])),
            Self::Table(table) => Cow::Owned(line.iter().flat_map(|&grey| table[usize::from(grey)]).collect()),
            Self::Mixed(mixed) => Cow::Owned(mixed.line(raw, line)),
            Self::Lab => {
                let step = if raw.bytes == 1 { 1.0 } else { 256.0 };
                dots(&|[light, red, yellow, _]| {
                    profile::of_lab([light / most * 100.0, red / step - 128.0, yellow / step - 128.0])
                })
            }
        }
    }
}

impl<'a> Mixed<'a> {
    fn of(inks: &'a Inks, raw: &Raw, own: Option<&'a Profile>) -> Self {
        let below = inks.below().map(|(hue, places)| {
            let below = Raw { hue, inks: None, dots: Vec::new(), cover: None, ..*raw };
            let look = Look::plain(&below, own);
            (below, Box::new(look), places)
        });
        Self { inks, below }
    }

    fn line(&self, raw: &Raw, line: &[u8]) -> Vec<u8> {
        let (bytes, most) = (raw.bytes, if raw.bytes == 1 { 255.0 } else { 65535.0 });
        let step = raw.hue.numbers() * bytes;
        let number = |bytes: &[u8]| f32::from(bytes.iter().fold(0, |all, &byte| all << 8 | u16::from(byte))) / most;
        let below = self.below.as_ref().map(|(picture, look, places)| {
            // Here the highest number is all ink, and there all light.
            let turned = if picture.hue == Hue::Inks { 0 } else { 0xFF };
            let mut own = Vec::with_capacity(line.len() / step * places.len() * bytes);
            for dot in line.chunks_exact(step) {
                for place in places {
                    let number = place.map_or(&[0, 0][..bytes], |at| &dot[at * bytes..][..bytes]);
                    own.extend(number.iter().map(|byte| byte ^ turned));
                }
            }
            let seen = look.line(picture, &own).into_owned();
            if picture.hue == Hue::Grey {
                seen.chunks_exact(bytes).flat_map(|grey| [grey; 3]).flatten().copied().collect()
            } else {
                seen
            }
        });
        if let Some(below) = &below
            && !self.inks.has_own()
        {
            return below.clone();
        }
        let mut seen = Vec::with_capacity(line.len() / step * 3 * bytes);
        let mut shares = vec![0.0; raw.hue.numbers()];
        for (at, dot) in line.chunks_exact(step).enumerate() {
            shares.iter_mut().zip(dot.chunks_exact(bytes)).for_each(|(share, bytes)| *share = number(bytes));
            let paper = below.as_ref().map_or([1.0; 3], |below| {
                let dot = &below[at * 3 * bytes..];
                std::array::from_fn(|i| profile::light(number(&dot[i * bytes..][..bytes])))
            });
            for light in self.inks.over(paper, &shares) {
                let number = (profile::on_screen(light) * most).round() as u16;
                seen.extend_from_slice(&number.to_be_bytes()[2 - bytes..]);
            }
        }
        seen
    }
}

/// The colours of all greys of a duotone.
fn table_of(inks: &Inks) -> Vec<[u8; 3]> {
    let dots: Vec<u8> =
        inks.shares_of_greys().iter().flat_map(|share| ((share * 65535.0).round() as u16).to_be_bytes()).collect();
    let raw = Raw::of_inks(inks.clone(), 256, dots);
    let shown = Look::of(&raw, None).line(&raw, &raw.dots).into_owned();
    shown.chunks_exact(6).map(|dot| [dot[0], dot[2], dot[4]]).collect()
}

/// The number that stands in the file.
fn light(raw: &Raw, number: f32) -> f32 {
    if raw.was_light { profile::light(number) } else { number }
}

/// As a PAM file, upright and in the colours of a screen. Lights and greys without a profile here stay as they are.
pub fn on_screen(raw: &Raw, own: Option<&Profile>, turn: Turn) -> Vec<u8> {
    let Raw { width, height, bytes, .. } = *raw;
    let look = Look::of(raw, own);
    let colours = if raw.hue == Hue::Grey && !matches!(look, Look::Table(_)) { 1 } else { 3 };
    let (wide, high) = if turn.lies() { (height, width) } else { (width, height) };
    if raw.is_black_or_white && raw.cover.is_none() {
        return black_or_white(raw, turn, (wide, high));
    }
    let kind = [["GRAYSCALE", "GRAYSCALE_ALPHA"], ["RGB", "RGB_ALPHA"]][colours / 3][usize::from(raw.cover.is_some())];
    let most = if bytes == 1 { 255 } else { 65535 };
    let depth = colours + usize::from(raw.cover.is_some());
    let step = depth * bytes;
    let head = format!("P7\nWIDTH {wide}\nHEIGHT {high}\nDEPTH {depth}\nMAXVAL {most}\nTUPLTYPE {kind}\nENDHDR\n");
    let mut pam = vec![0; head.len() + width * height * step];
    pam[..head.len()].copy_from_slice(head.as_bytes());

    let line = width * raw.hue.numbers() * bytes;
    let show = |y: usize, row: &mut [u8]| {
        let shown = look.line(raw, &raw.dots[y * line..][..line]);
        let Some(cover) = &raw.cover else { return row.copy_from_slice(&shown) };
        let dots = shown.chunks_exact(colours * bytes).zip(cover[y * width * bytes..].chunks_exact(bytes));
        for (to, (dot, seen)) in row.chunks_exact_mut(step).zip(dots) {
            let (colours, cover) = to.split_at_mut(dot.len());
            colours.copy_from_slice(dot);
            cover.copy_from_slice(seen);
        }
    };
    let dots = &mut pam[head.len()..];
    if turn == Turn::default() {
        fill(dots, width * step, show);
        return pam;
    }
    let mut lying = vec![0; dots.len()];
    fill(&mut lying, width * step, show);
    fill(dots, wide * step, |y, row| {
        for (x, to) in row.chunks_exact_mut(step).enumerate() {
            let (x, y) = turn.source((x, y), (width, height));
            to.copy_from_slice(&lying[(y * width + x) * step..][..step]);
        }
    });
    pam
}

/// FFmpeg reads a PAM of single bits wrong, but not its older form (PBM), where a bit stands for black.
fn black_or_white(raw: &Raw, turn: Turn, (wide, high): (usize, usize)) -> Vec<u8> {
    let rows = beside(high, |y| {
        let mut row = vec![0_u8; wide.div_ceil(8)];
        for x in 0..wide {
            let (from, line) = turn.source((x, y), (raw.width, raw.height));
            row[x / 8] |= u8::from(raw.dots[line * raw.width + from] == 0) << (7 - x % 8);
        }
        row
    });
    [format!("P4\n{wide} {high}\n").as_bytes(), &rows.concat()].concat()
}

/// The inks just as they are, and how much of each dot is there.
pub fn for_a_pdf(raw: Raw) -> (Dots, Option<Dots>) {
    let Raw { width, height, bytes, hue, inks, dots, cover, .. } = raw;
    let packed = |lines: Lines, colours| {
        let InPdf { bits, is_jbig2, data } = lines.in_a_pdf(width, height);
        let packing =
            if is_jbig2 { Packing::Bits { table: Vec::new() } } else { Packing::Png { depth: bits, table: Vec::new() } };
        Dots { width, height, colours, data, packing }
    };
    let of_numbers = |numbers: usize, dots| Lines { bits: bytes * 8, ..Lines::of_values(width, numbers * bytes, dots) };
    let cover = cover.map(|cover| cover.chunks_exact(bytes).map(|seen| seen[0]).collect::<Vec<u8>>());
    let cover = cover.filter(|cover| cover.iter().any(|&seen| seen < 255));
    let cover = cover.map(|cover| packed(Lines::of_values(width, 1, cover).black_or_white(width), Colours::Grey));
    let Some(inks) = inks else { return (packed(of_numbers(Hue::Inks.numbers(), dots), Colours::Inks), cover) };
    let own = |lines: Lines, table: Vec<u8>| {
        let InPdf { bits, data, .. } = lines.in_a_pdf(width, height);
        Dots { width, height, colours: Colours::Inks, data, packing: Packing::Own { depth: bits, inks: inks.mixture(), table } }
    };
    if inks.is_duotone() {
        let table = inks.shares_of_greys().iter().map(|share| (share * 255.0).round() as u8).collect();
        let greys = dots.into_iter().step_by(bytes).collect();
        return (own(Lines::of_values(width, 1, greys), table), cover);
    }
    let Some((Hue::Inks, places)) = inks.below().filter(|_| !inks.has_own()) else {
        return (own(of_numbers(hue.numbers(), dots), Vec::new()), cover);
    };
    // Only some of the usual four, or in another order.
    let mut usual = Vec::with_capacity(width * height * places.len() * bytes);
    for dot in dots.chunks_exact(hue.numbers() * bytes) {
        places.iter().for_each(|place| usual.extend(place.map_or(&[0, 0][..bytes], |at| &dot[at * bytes..][..bytes])));
    }
    (packed(of_numbers(places.len(), usual), Colours::Inks), cover)
}

#[cfg(test)]
mod tests {
    use super::super::raw::tests::{PLAIN, tiff};
    use super::*;
    use crate::kind::Kind;

    #[test]
    fn cyan_looks_like_cyan() {
        let shown = |data: Vec<u8>| on_screen(&Raw::read(Kind::Tiff, &data).unwrap(), None, Turn::default());
        let pam = shown(tiff(true, 8, &[], &PLAIN));
        let dots = &pam[pam.len() - 6..];
        assert!(dots[0] < 5 && dots[1].abs_diff(174) < 3 && dots[2].abs_diff(239) < 3, "{dots:?}");
        let fine: Vec<u8> = PLAIN.iter().flat_map(|&byte| [byte, byte]).collect();
        let pam = shown(tiff(false, 16, &[], &fine));
        assert!(pam[pam.len() - 10].abs_diff(174) < 3, "{pam:?}");
    }

    #[test]
    fn lab_and_greys_look_as_they_should() {
        let shown = |values: &[(u16, u32)], dots: &[u8]| {
            let raw = Raw::read(Kind::Tiff, &tiff(false, 8, values, dots)).unwrap();
            let pam = on_screen(&raw, None, Turn::default());
            pam[pam.len() - 2 * if raw.hue == Hue::Grey { 1 } else { 3 }..].to_vec()
        };
        // Red and a middle grey, with signs and without.
        let red = shown(&[(262, 8), (277, 3)], &[138, 81, 70, 136, 0, 0]);
        assert!(red[0] > 250 && red[1] < 8 && red[2] < 8 && red[3..].iter().all(|part| part.abs_diff(127) < 3), "{red:?}");
        assert_eq!(shown(&[(262, 9), (277, 3)], &[138, 209, 198, 136, 128, 128]), red);
        assert_eq!(shown(&[(262, 1), (277, 1)], &[7, 200]), [7, 200]);
    }
}
