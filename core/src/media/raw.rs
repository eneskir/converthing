//! The dots of TIFF and Photoshop files in every kind of colours, and of JPEGs with inks. FFmpeg mixes up the tiles of a TIFF,
//! takes a selection for see-through places, leaves the white in half clear dots and knows neither Lab nor fractions.

mod luv;
mod lzma;
mod reading;
mod tiff;

use std::sync::atomic::{AtomicBool, Ordering};

use crate::hands::fill;
use crate::kind::Kind;
use crate::pdf::jpeg;
use crate::photoshop::inks::Inks;
use crate::photoshop::packed::Packed;
use crate::profile::{self, Profile};

use super::colours;
use super::labels;
use super::paper::{Colours, Dots, Packing};
use reading::{Form, Part, Reading};

/// Above it the computer would run out of memory.
const MOST_DOTS: usize = 1 << 28;
const MOST_CHANNELS: usize = 64;

/// What the numbers of a dot are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hue {
    Grey,
    /// Red, green and blue.
    Lights,
    /// How light, how far from green to red and from blue to yellow; the last two have their zero in the middle.
    Lab,
    /// Cyan, magenta, yellow and black.
    Inks,
    /// So many inks that the file names, or colours below such inks; then the highest number is no light too.
    Own(usize),
}

impl Hue {
    pub fn numbers(self) -> usize {
        match self {
            Self::Grey => 1,
            Self::Lights | Self::Lab => 3,
            Self::Inks => 4,
            Self::Own(count) => count,
        }
    }
}

/// Dots in rows from the top.
#[derive(Debug)]
pub struct Raw {
    pub width: usize,
    pub height: usize,
    /// Of each number, the higher one first.
    pub bytes: usize,
    pub hue: Hue,
    /// What inks its own numbers stand for, or those that a picture of one number is printed with.
    pub inks: Option<Inks>,
    /// The numbers of each dot; the highest is all light, or all ink.
    pub dots: Vec<u8>,
    /// How much of each dot is there, in as many bytes.
    pub cover: Option<Vec<u8>>,
    pub is_black_or_white: bool,
    /// Its colours came from a table, so there are few.
    pub has_table: bool,
    /// The file holds fractions of light. Here they follow the curve of a screen, which leaves the dark ones their steps.
    pub was_light: bool,
    /// Some light was brighter than white.
    pub is_too_bright: bool,
    /// The file ends before the picture does.
    pub is_cut: bool,
}

/// What the colour of a half clear dot was mixed with.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mix {
    Nothing,
    /// Black, or bare paper.
    Dark,
    White,
}

/// The numbers as a file holds them, the higher byte first.
struct Stored {
    width: usize,
    height: usize,
    bytes: usize,
    hue: Hue,
    inks: Option<Inks>,
    /// Those of the colours come first.
    channels: usize,
    /// All of one colour stand together, and not all of one dot.
    is_planar: bool,
    /// The highest number is no light, or no ink.
    is_inverted: bool,
    /// The channel that tells how much of a dot is there.
    cover: Option<(usize, Mix)>,
    is_black_or_white: bool,
    was_light: bool,
    is_too_bright: bool,
    is_cut: bool,
    data: Vec<u8>,
}

impl Raw {
    /// Nothing if it is packed in a way that hardly any program uses, or if FFmpeg reads its kind right.
    pub fn read(kind: Kind, data: &[u8]) -> Option<Self> {
        let (stored, table) = match kind {
            Kind::Jpeg => (Stored::from_jpeg(data)?, None),
            Kind::Tiff => Stored::from_tiff(data)?,
            Kind::Psd => Stored::from_photoshop(data)?,
            _ => return None,
        };
        let mut raw = match table {
            Some(table) => stored.sorted().with_table(&table),
            None => stored.sorted(),
        };
        if kind == Kind::Psd {
            raw.learn_inks(data);
        }
        Some(raw)
    }

    /// Finds colours of inks that the file only names.
    fn learn_inks(&mut self, data: &[u8]) {
        /// Dots along a side of the part that a dot of the small picture shows.
        const LOOKS: usize = 3;
        const SMALL: f32 = 160.0;
        let Some(mut inks) = self.inks.take() else { return };
        let (numbers, greys) = (self.hue.numbers(), if inks.is_duotone() { inks.shares_of_greys() } else { Vec::new() });
        let step = self.width.max(self.height) as f32 / SMALL / LOOKS as f32;
        inks.learn(data, |across, down| {
            let mut shares = vec![0.0; inks_of(&greys, numbers)];
            for look in 0..LOOKS * LOOKS {
                let near = |place: f32, all: usize, look: usize| {
                    ((place * all as f32 + (look as f32 - 1.0) * step).max(0.0) as usize).min(all - 1)
                };
                let at = near(down, self.height, look / LOOKS) * self.width + near(across, self.width, look % LOOKS);
                let dot = &self.dots[at * numbers * self.bytes..][..numbers * self.bytes];
                let part = 1.0 / (LOOKS * LOOKS) as f32;
                if greys.is_empty() {
                    let dot = dot.iter().step_by(self.bytes).map(|&byte| f32::from(byte) / 255.0);
                    shares.iter_mut().zip(dot).for_each(|(share, number)| *share += number * part);
                } else {
                    let dot = &greys[usize::from(dot[0]) * shares.len()..];
                    shares.iter_mut().zip(dot).for_each(|(share, number)| *share += number * part);
                }
            }
            shares
        });
        self.inks = Some(inks);
    }

    /// Of a PAM file.
    pub fn from_pam(pam: &[u8]) -> Option<Self> {
        let (dots, bytes) = super::dots::Dots::fine(pam)?;
        let hue = if dots.depth < 3 { Hue::Grey } else { Hue::Lights };
        let stored = Stored {
            width: dots.width,
            height: dots.height,
            bytes,
            hue,
            inks: None,
            channels: dots.depth,
            is_planar: false,
            is_inverted: false,
            cover: (dots.depth > hue.numbers()).then_some((hue.numbers(), Mix::Nothing)),
            is_black_or_white: false,
            was_light: false,
            is_too_bright: false,
            is_cut: false,
            data: dots.bytes.to_vec(),
        };
        Some(stored.sorted())
    }

    /// As a screen shows it.
    pub fn shown(&self, own: Option<&Profile>) -> Option<Self> {
        let shown = Self::from_pam(&colours::on_screen(self, own, labels::Turn::default()))?;
        Some(Self { is_cut: self.is_cut, ..shown })
    }

    /// One line of dots in these inks, with two bytes for each number.
    pub fn of_inks(inks: Inks, width: usize, dots: Vec<u8>) -> Self {
        Self {
            width,
            height: 1,
            bytes: 2,
            hue: Hue::Own(inks.list.len()),
            inks: Some(inks),
            dots,
            cover: None,
            is_black_or_white: false,
            has_table: false,
            was_light: false,
            is_too_bright: false,
            is_cut: false,
        }
    }

    pub fn longest(&self) -> u32 {
        u32::try_from(self.width.max(self.height)).unwrap_or(u32::MAX)
    }

    /// Red, green and blue in place of the numbers of a table.
    fn with_table(self, table: &[[u8; 3]]) -> Self {
        let colour = |number: &[u8]| {
            let place = number.iter().fold(0, |place, &byte| place << 8 | usize::from(byte));
            table.get(place).copied().unwrap_or_default()
        };
        let bytes = self.bytes;
        let mut dots = vec![0; self.dots.len() / bytes * 3];
        fill(&mut dots, self.width * 3, |y, row| {
            row.chunks_exact_mut(3)
                .zip(self.dots[y * self.width * bytes..].chunks_exact(bytes))
                .for_each(|(dot, number)| dot.copy_from_slice(&colour(number)));
        });
        let cover = self.cover.map(|cover| cover.into_iter().step_by(bytes).collect());
        Self { hue: Hue::Lights, bytes: 1, dots, cover, has_table: true, is_black_or_white: false, ..self }
    }
}

/// How many inks a dot has: those that follow its one grey, or one for each number.
fn inks_of(greys: &[f32], numbers: usize) -> usize {
    if greys.is_empty() { numbers } else { greys.len() / 256 }
}

impl Stored {
    fn from_jpeg(data: &[u8]) -> Option<Self> {
        if !labels::is_for_print(Kind::Jpeg, data) {
            return None;
        }
        let Dots { colours: Colours::Inks, packing: Packing::Jpeg { is_inverted }, .. } = labels::jpeg_for_a_pdf(data)? else {
            return None;
        };
        let jpeg = jpeg::decode(data, None).ok()?;
        let (width, height) = (jpeg.width, jpeg.height);
        let has_inks = jpeg.pixels.len() == width * height * Hue::Inks.numbers();
        has_inks.then_some(Self {
            width,
            height,
            bytes: 1,
            hue: Hue::Inks,
            inks: None,
            channels: Hue::Inks.numbers(),
            is_planar: false,
            is_inverted,
            cover: None,
            is_black_or_white: false,
            was_light: false,
            is_too_bright: false,
            is_cut: jpeg.is_cut,
            data: jpeg.pixels,
        })
    }

    /// The picture of all layers together that Photoshop puts at the end.
    fn from_photoshop(data: &[u8]) -> Option<(Self, Option<Vec<[u8; 3]>>)> {
        let number = |from: usize, length: usize| labels::number(data, from, length);
        let is_large = number(4, 2)? == 2;
        let (channels, height, width) = (number(12, 2)?, number(14, 4)?, number(18, 4)?);
        let (bits, kind) = (number(22, 2)?, number(24, 2)?);
        let hue = match kind {
            // Black and white, grey, with a table, and grey for a few inks together.
            0 | 1 | 2 | 8 => Hue::Grey,
            3 => Hue::Lights,
            4 => Hue::Inks,
            // Channels of any kind.
            7 => Hue::Own(channels),
            9 => Hue::Lab,
            _ => return None,
        };
        let inks = Inks::of_photoshop(data);
        let own = inks.as_ref().filter(|inks| !inks.is_duotone());
        let form = if bits == 32 { Form::Fraction } else { Form::Whole };
        let fits = width.checked_mul(height).is_some_and(|dots| (1..=MOST_DOTS).contains(&dots))
            && (hue.numbers()..=MOST_CHANNELS).contains(&channels);
        if !matches!((kind, bits), (0, 1) | (1.., 8 | 16) | (1 | 3, 32)) || !fits {
            return None;
        }
        let (layers, at) = layers(data)?;
        let has_cover = channels > hue.numbers() && has_clear_places(layers, is_large);
        let cover = has_cover.then(|| hue.numbers());
        let (hue, planes) = match own {
            Some(own) => (Hue::Own(own.list.len()), own.list.iter().map(|ink| ink.channel).chain(cover).collect::<Vec<_>>()),
            None => (hue, (0..hue.numbers()).chain(cover).collect()),
        };
        let kept = planes.len();
        let line = (width * bits).div_ceil(8);
        let last = planes.iter().max()? + 1;
        let rows = height * last;
        // What is missing becomes white.
        let missing = if kind == 0 { 0 } else { 255 };

        let packed = Packed { data: data.get(at..)?, line, bits, rows, listed: height * channels, is_large };
        let (lines, is_cut) = packed.open(missing)?;
        let part = Part { data: lines, is_cut };
        let part = [part];
        let reading = Reading::of(&part, form, bits, hue, kind == 2);
        let [Part { data: part, is_cut }] = part;
        let is_too_bright = AtomicBool::new(false);
        let numbers = if reading.is_done() {
            part
        } else {
            let wide = width * reading.bytes();
            let mut numbers = vec![0; wide * rows];
            fill(&mut numbers, wide, |row, to| {
                let mut read = Vec::with_capacity(wide);
                let is_bright = reading.line(&part[row * line..][..line], (row / height, 1), width, &mut read);
                to.copy_from_slice(&read);
                is_too_bright.fetch_or(is_bright, Ordering::Relaxed);
            });
            numbers
        };
        let numbers = if last > kept || !planes.is_sorted() {
            let size = numbers.len() / last;
            planes.iter().flat_map(|plane| &numbers[plane * size..][..size]).copied().collect()
        } else {
            numbers
        };
        let table = if kind == 2 {
            let table = data.get(30..30 + 768).filter(|_| number(26, 4) == Some(768))?;
            Some((0..256).map(|at| [table[at], table[256 + at], table[512 + at]]).collect())
        } else {
            None
        };
        let stored = Self {
            width,
            height,
            bytes: reading.bytes(),
            hue,
            channels: kept,
            is_planar: true,
            is_inverted: matches!(kind, 0 | 4) || own.is_some(),
            cover: has_cover.then_some((hue.numbers(), if kind == 2 { Mix::Nothing } else { Mix::White })),
            inks,
            is_black_or_white: kind == 0,
            was_light: reading.is_light,
            is_too_bright: is_too_bright.into_inner(),
            is_cut,
            data: numbers,
        };
        Some((stored, table))
    }

    /// All numbers of a dot together, their own colour in the half clear ones, and the highest is all light or all ink.
    fn sorted(self) -> Raw {
        let numbers = self.hue.numbers();
        let most: u32 = if self.bytes == 1 { 255 } else { 65535 };
        let (width, height, bytes) = (self.width, self.height, self.bytes);
        let is_sorted = self.channels == numbers && (!self.is_planar || numbers == 1) && !self.is_inverted;
        let (dots, cover) = if is_sorted {
            (self.data, None)
        } else {
            // Where the numbers of a line begin, and how far it is to the next.
            let place = |y: usize, channel: usize| {
                if self.is_planar {
                    ((channel * height + y) * width * bytes, bytes)
                } else {
                    ((y * width * self.channels + channel) * bytes, self.channels * bytes)
                }
            };
            let line = |y: usize, channel: usize, row: &mut [u8], (first, step): (usize, usize)| {
                let (from, far) = place(y, channel);
                for byte in 0..bytes {
                    let line = self.data[from + byte..].iter().step_by(far);
                    row[first + byte..].iter_mut().step_by(step).zip(line).for_each(|(to, from)| *to = *from);
                }
            };
            let number = |bytes: &[u8]| bytes.iter().fold(0, |value, &byte| value << 8 | u32::from(byte));
            let mixed = self.cover.filter(|(_, mix)| *mix != Mix::Nothing);
            // What a colour is mixed with, by its place.
            let other = |channel: usize| match (self.hue, channel, mixed) {
                (Hue::Lab, 1 | 2, _) => most.div_ceil(2),
                (Hue::Inks | Hue::Own(_), ..) | (_, _, Some((_, Mix::Dark))) => 0,
                _ => most,
            };
            let own = |number: u32, other: u32, seen: u32| {
                let (number, other, seen, most) = (f64::from(number), f64::from(other), f64::from(seen), f64::from(most));
                if self.was_light {
                    let light = |number: f64| f64::from(profile::light((number / most) as f32));
                    let own = light(other) + (light(number) - light(other)) * most / seen;
                    return (f64::from(profile::on_screen(own as f32)) * most).round() as u32;
                }
                (other + (number - other) * most / seen).round().clamp(0.0, most) as u32
            };
            let cover = self.cover.map(|(channel, _)| {
                let mut cover = vec![0; width * height * bytes];
                fill(&mut cover, width * bytes, |y, row| line(y, channel, row, (0, bytes)));
                cover
            });
            let step = numbers * bytes;
            // An ink of its own hides nothing and is not mixed with anything.
            let below = self.inks.as_ref().filter(|inks| !inks.is_duotone()).map_or(numbers, |inks| inks.count_below());
            let mut dots = vec![0; width * height * step];
            fill(&mut dots, width * step, |y, row| {
                (0..numbers).for_each(|channel| line(y, channel, row, (channel * bytes, step)));
                if self.is_inverted {
                    row.iter_mut().for_each(|byte| *byte = !*byte);
                }
                let Some(cover) = cover.as_ref().filter(|_| mixed.is_some()) else { return };
                for (dot, seen) in row.chunks_exact_mut(step).zip(cover[y * width * bytes..].chunks_exact(bytes)) {
                    let seen = number(seen);
                    if seen == most || seen == 0 {
                        continue;
                    }
                    for (channel, part) in dot.chunks_exact_mut(bytes).take(below).enumerate() {
                        let own = own(number(part), other(channel), seen);
                        part.copy_from_slice(&own.to_be_bytes()[4 - bytes..]);
                    }
                }
            });
            // Many files have a cover that hides nothing.
            let cover = cover.filter(|cover| cover.iter().any(|&seen| seen < 255));
            (dots, cover)
        };
        Raw {
            width,
            height,
            bytes,
            hue: self.hue,
            inks: self.inks,
            dots,
            cover,
            is_black_or_white: self.is_black_or_white,
            has_table: false,
            was_light: self.was_light,
            is_too_bright: self.is_too_bright,
            is_cut: self.is_cut,
        }
    }
}

/// The layers of a Photoshop file, and where the picture of all of them begins.
pub fn layers(data: &[u8]) -> Option<(&[u8], usize)> {
    let number = |from: usize, length: usize| labels::number(data, from, length);
    let wide = if number(4, 2)? == 2 { 8 } else { 4 };
    let resources = 30_usize.checked_add(number(26, 4)?)?;
    let layers = resources.checked_add(4 + number(resources, 4)?)?;
    let begin = layers + wide;
    let end = begin.checked_add(number(layers, wide)?)?;
    Some((data.get(begin..end).unwrap_or_default(), end))
}

/// Whether the first channel behind the colours tells what can be seen through; else someone kept a selection there.
pub fn has_clear_places(layers: &[u8], is_large: bool) -> bool {
    let wide = if is_large { 8 } else { 4 };
    let number = |from: usize, length: usize| labels::number(layers, from, length);
    let Some(length) = number(0, wide) else { return false };
    // A number of layers below zero says so.
    if length > 0 && layers.get(wide).is_some_and(|byte| byte & 0x80 != 0) {
        return true;
    }
    // With two bytes for each number it stands behind the layers.
    let masks = wide + length;
    let mut at = masks + 4 + number(masks, 4).unwrap_or(0);
    while let Some(head) = layers.get(at..at + 12).filter(|head| head.starts_with(b"8BIM") || head.starts_with(b"8B64")) {
        if matches!(&head[4..8], b"Mtrn" | b"Mt16" | b"Mt32") {
            return true;
        }
        const LONG: [&[u8]; 5] = [b"Lr16", b"Lr32", b"Layr", b"Alph", b"LMsk"];
        let size = if wide == 8 && LONG.contains(&&head[4..8]) { 8 } else { 4 };
        let Some(length) = number(at + 8, size) else { break };
        // In them the list of layers begins at once.
        if LONG[..3].contains(&&head[4..8]) && length > 0 && layers.get(at + 8 + size).is_some_and(|byte| byte & 0x80 != 0) {
            return true;
        }
        at += 8 + size + length.next_multiple_of(4);
    }
    false
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Two dots in the ways of a TIFF; with inks, all cyan and half of all black.
    pub fn tiff(is_little: bool, bits: u16, values: &[(u16, u32)], dots: &[u8]) -> Vec<u8> {
        let short = |value: u16| if is_little { value.to_le_bytes() } else { value.to_be_bytes() };
        let long = |value: u32| if is_little { value.to_le_bytes() } else { value.to_be_bytes() };
        let mut entries =
            vec![(256, 2), (257, 1), (258, u32::from(bits)), (262, 5), (273, 8), (277, 4), (278, 1), (279, dots.len() as u32)];
        entries.retain(|(name, _)| values.iter().all(|(other, _)| other != name));
        entries.extend(values);
        entries.sort_unstable();
        let mut file = if is_little { b"II*\0".to_vec() } else { b"MM\0*".to_vec() };
        file.extend(long(8 + dots.len() as u32));
        file.extend(dots);
        file.extend(short(entries.len() as u16));
        for (name, value) in entries {
            file.extend(short(name));
            file.extend(short(4));
            file.extend(long(1));
            file.extend(long(value));
        }
        file.extend([0; 4]);
        file
    }

    pub const PLAIN: [u8; 8] = [255, 0, 0, 0, 0, 0, 0, 128];

    #[test]
    fn inks_are_read_in_every_order() {
        let read = |data: Vec<u8>| Raw::read(Kind::Tiff, &data).unwrap();
        assert_eq!(read(tiff(true, 8, &[], &PLAIN)).dots, PLAIN);
        assert_eq!(read(tiff(false, 8, &[(284, 1)], &PLAIN)).dots, PLAIN);
        let fine: Vec<u8> = PLAIN.iter().flat_map(|&byte| [7, byte]).collect();
        let wanted: Vec<u8> = PLAIN.iter().flat_map(|&byte| [byte, 7]).collect();
        assert_eq!(read(tiff(true, 16, &[], &fine)).dots, wanted);
        let runs = [250, 255];
        let part = read(tiff(true, 8, &[(259, 32773)], &runs));
        assert!(part.is_cut && part.dots == [255, 255, 255, 255, 255, 255, 255, 0]);
    }

    #[test]
    fn numbers_of_every_length_are_read() {
        let grey = |bits: u16, more: &[(u16, u32)], dots: &[u8]| {
            let values: Vec<_> = [(262, 1), (277, 1)].into_iter().chain(more.iter().copied()).collect();
            Raw::read(Kind::Tiff, &tiff(false, bits, &values, dots)).unwrap()
        };
        assert_eq!(grey(1, &[], &[0b0100_0000]).dots, [0, 255]);
        assert!(grey(1, &[], &[0b0100_0000]).is_black_or_white);
        assert_eq!(grey(4, &[], &[0x3F]).dots, [51, 255]);
        assert_eq!(grey(12, &[], &[0xFF, 0xF0, 0x01]).dots, [255, 255, 0, 16]);
        assert_eq!(grey(32, &[], &[1, 2, 3, 4, 5, 6, 7, 8]).dots, [1, 2, 5, 6]);
        assert_eq!(grey(1, &[(266, 2)], &[0b0000_0010]).dots, [0, 255]);
        assert_eq!(grey(8, &[(262, 0)], &[0, 200]).dots, [255, 55]);
        let half = [0.5_f32, 2.0].iter().flat_map(|light| light.to_be_bytes()).collect::<Vec<_>>();
        let light = grey(32, &[(339, 3)], &half);
        assert!(light.was_light && light.is_too_bright && light.dots[0] == 188 && light.dots[2..] == [255, 255], "{light:?}");
        // Measured numbers, not meant for a screen.
        let measured = [100.0_f32, 300.0].iter().flat_map(|light| light.to_be_bytes()).collect::<Vec<_>>();
        assert_eq!(grey(32, &[(339, 3)], &measured).dots, [0, 0, 255, 255]);
        assert_eq!(grey(16, &[(339, 2)], &[0xFF, 0xFF, 0, 3]).dots, [0, 0, 255, 255]);
        assert_eq!(grey(32, &[], &[0, 0, 0, 7, 0, 0, 0, 9]).dots, [0, 0, 255, 255]);
        assert_eq!(grey(64, &[], &[255; 16]).dots, [255; 4]);
    }

    #[test]
    fn half_clear_dots_get_their_own_colour_back() {
        let stored = |mix, data: &[u8]| Stored {
            width: 1,
            height: 1,
            bytes: 1,
            hue: Hue::Lights,
            inks: None,
            channels: 4,
            is_planar: true,
            is_inverted: false,
            cover: Some((3, mix)),
            is_black_or_white: false,
            was_light: false,
            is_too_bright: false,
            is_cut: false,
            data: data.to_vec(),
        };
        let read = |mix, data: &[u8]| stored(mix, data).sorted().dots;
        assert_eq!(read(Mix::Nothing, &[100, 50, 0, 51]), [100, 50, 0]);
        assert_eq!(read(Mix::Dark, &[40, 10, 0, 51]), [200, 50, 0]);
        assert_eq!(read(Mix::White, &[204, 230, 255, 51]), [0, 130, 255]);
    }

    #[test]
    fn odd_and_cut_files_break_nothing() {
        let whole = tiff(true, 8, &[], &PLAIN);
        for length in 0..whole.len() {
            Raw::read(Kind::Tiff, &whole[..length]);
        }
        for values in [&[(259, 6)][..], &[(259, 34676)], &[(259, 34712)], &[(317, 4)], &[(262, 6)], &[(258, 7), (339, 3)]] {
            assert!(Raw::read(Kind::Tiff, &tiff(true, 8, values, &PLAIN)).is_none(), "{values:?}");
        }
        assert!(Raw::read(Kind::Psd, b"8BPS").is_none());
    }
}
