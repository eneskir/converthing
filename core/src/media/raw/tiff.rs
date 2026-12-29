//! TIFF files in every way their numbers are laid out and packed.

use std::path::Path;

use crate::hands::beside;
use crate::kind::Kind;
use crate::pdf::{fax, filter, jpeg, jpx};
use crate::photoshop::packed::add_up;
use crate::zstd;

use super::super::ffmpeg::{self, Input};
use super::super::labels::{self, Order};
use super::luv::{self, Way};
use super::reading::{Form, Part, Reading};
use super::{Hue, MOST_CHANNELS, MOST_DOTS, Mix, Stored, lzma};

/// The numbers that a TIFF has for the ways its parts are packed.
mod packed {
    pub const PLAIN: usize = 1;
    pub const FAX: std::ops::RangeInclusive<usize> = 2..=4;
    pub const LZW: usize = 5;
    pub const OLD_JPEG: usize = 6;
    pub const JPEG: usize = 7;
    pub const ZIP: usize = 8;
    pub const OLD_ZIP: usize = 32946;
    pub const RUNS: usize = 32773;
    pub const LUV: usize = 34676;
    pub const SHORT_LUV: usize = 34677;
    pub const JPEG_2000: usize = 34712;
    /// Written by scanners of slides, where the colours stand apart from the light, and where they do not.
    pub const APART_JPEG_2000: usize = 33003;
    pub const PLAIN_JPEG_2000: usize = 33005;
    pub const LZMA: usize = 34925;
    pub const ZSTD: usize = 50000;
    pub const WEBP: usize = 50001;
}

/// The numbers for kinds of colours.
mod kind {
    pub const WHITE_IS_0: usize = 0;
    pub const TABLE: usize = 3;
    pub const MASK: usize = 4;
    pub const INKS: usize = 5;
    /// How light, how blue and how red.
    pub const LIGHT_AND_COLOUR: usize = 6;
    pub const LAB: usize = 8;
    pub const BRIGHT: usize = 32844;
    pub const LUV: usize = 32845;
}

type Table = Vec<[u8; 3]>;

impl Stored {
    pub fn from_tiff(data: &[u8]) -> Option<(Self, Option<Table>)> {
        const CYAN_TO_BLACK: usize = 1;
        let order = Order::of(data)?;
        let values = |name| labels::tiff_values(&order, data, name);
        let one = |name, usual| values(name).and_then(|values| values.first().copied()).unwrap_or(usual);
        let (width, height, mut channels) = (one(256, 0), one(257, 0), one(277, 1));
        let is_planar = one(284, 1) == 2 && channels > 1;
        let (packing, difference) = (one(259, 1), one(317, 1));
        let kind = one(262, 1);
        let bits = values(258).unwrap_or_else(|| vec![1]);
        let luv = match (packing, kind) {
            (packed::LUV, kind::BRIGHT) => Some(Way::Bright),
            (packed::LUV, kind::LUV) => Some(Way::Fine),
            (packed::SHORT_LUV, kind::LUV) => Some(Way::Short),
            _ => None,
        };
        let sampling = values(530).filter(|sampling| sampling.len() == 2).unwrap_or_else(|| vec![2, 2]);
        let apart = match packing {
            _ if kind != kind::LIGHT_AND_COLOUR => None,
            // Their own readers put the colours together.
            packed::JPEG | packed::OLD_JPEG | packed::WEBP | packed::JPEG_2000 | packed::APART_JPEG_2000 => None,
            _ if channels == 3 && bits.iter().all(|&bits| bits == 8) && !is_planar => {
                let (across, down) = (sampling[0], sampling[1]);
                Some(
                    Apart::of(&order, data, (across, down))
                        .filter(|_| [across, down].iter().all(|step| matches!(step, 1 | 2 | 4)))?,
                )
            }
            _ => return None,
        };
        let hue = match kind {
            0 | 1 | kind::TABLE | kind::MASK | kind::BRIGHT => Hue::Grey,
            2 | kind::LUV => Hue::Lights,
            kind::INKS if one(332, CYAN_TO_BLACK) == CYAN_TO_BLACK => Hue::Inks,
            kind::INKS => Hue::Own(labels::own_inks(Kind::Tiff, data)?.list.len()),
            // Such a JPEG 2000 says so by itself.
            kind::LIGHT_AND_COLOUR if !is_planar => Hue::Lights,
            kind::LAB | 9 => Hue::Lab,
            _ => return None,
        };
        let is_even = bits.iter().all(|&other| other == bits[0]);
        let uneven = if is_even { Vec::new() } else { bits.clone() };
        let mut bits = bits.iter().copied().max()?;
        let mut form = match (one(339, 1), bits) {
            (1 | 4, 1..=16) => Form::Whole,
            (1 | 4, 17..=32 | 64) if kind != kind::TABLE => Form::Whole,
            (2, 8 | 16 | 24 | 32 | 64) if hue != Hue::Lab && kind != kind::TABLE => Form::Signed,
            (3, 16 | 24 | 32 | 64) if hue != Hue::Lab && kind != kind::TABLE => Form::Fraction,
            _ if luv.is_some() => Form::Fraction,
            _ => return None,
        };
        if let Some(way) = luv {
            (form, bits, channels) = (Form::Fraction, 32, way.numbers());
        }
        let fits = width.checked_mul(height).is_some_and(|dots| (1..=MOST_DOTS).contains(&dots))
            && (hue.numbers()..=MOST_CHANNELS).contains(&channels);
        let has_odd_bits = !is_even && (is_planar || uneven.len() != channels || difference != 1);
        if has_odd_bits || !fits || !(1..=3).contains(&difference) || difference == 3 && form != Form::Fraction {
            return None;
        }
        if packing == packed::OLD_JPEG {
            return Some((Self::from_old_jpeg(&order, data, (width, height), hue)?, None));
        }

        let tiles = values(322).zip(values(323)).map(|(across, down)| (across[0], down[0]));
        let (wide, high) = tiles.unwrap_or((width, one(278, height).min(height)));
        if wide == 0 || high == 0 || wide.checked_mul(high)? > MOST_DOTS {
            return None;
        }
        let places = values(324).or_else(|| values(273))?;
        let lengths = values(325).or_else(|| values(279));
        let (across, down) = (width.div_ceil(wide), height.div_ceil(high));
        let samples = if is_planar { 1 } else { channels };
        let parts = Parts {
            packing,
            difference: if luv.is_some() { 1 } else { difference },
            tables: values(347),
            is_little: order.is_little(),
            is_backwards: one(266, 1) == 2 && !matches!(packing, packed::JPEG | packed::JPEG_2000 | packed::WEBP),
            fax: one(292, 0),
            are_colours_apart: kind == kind::LIGHT_AND_COLOUR,
            apart,
            luv,
            wide,
            samples,
            bits,
            dot: if is_even { samples * bits } else { uneven.iter().sum() },
        };
        let count = across.checked_mul(down)?.checked_mul(if is_planar { channels } else { 1 })?;
        let high_of = |number: usize| if tiles.is_some() { high } else { high.min(height - number % down * high) };
        let of_part = |number: usize| {
            let packed = places.get(number).and_then(|&from| data.get(from..))?;
            // Some old files do not say how long their parts are.
            let length = lengths.as_ref().map_or(Some(packed.len()), |lengths| lengths.get(number).copied())?;
            Some(&packed[..length.min(packed.len())])
        };
        let unpacked: Vec<Part> = if packing == packed::WEBP {
            let packed: Vec<_> = (0..count).map(|number| (of_part(number).unwrap_or_default(), high_of(number))).collect();
            parts.of_webps(&packed)?
        } else {
            let parts = beside(count, |number| {
                let packed = of_part(number);
                // Some programs leave out parts in which there is nothing.
                let is_left_out = packed.is_some_and(<[u8]>::is_empty);
                let (part, is_nothing) = parts.unpack(packed.unwrap_or_default(), high_of(number))?;
                Some((Part { is_cut: part.is_cut && !is_left_out, ..part }, is_nothing && !is_left_out))
            });
            let parts = parts.into_iter().collect::<Option<Vec<_>>>()?;
            // Not one dot could be read, and an empty picture would only look as if it had worked.
            if parts.iter().any(|(_, is_nothing)| *is_nothing)
                && parts.iter().all(|(part, is_nothing)| *is_nothing || part.data.is_empty())
            {
                return None;
            }
            parts.into_iter().map(|(part, _)| part).collect()
        };
        let reading = Reading { uneven, ..Reading::of(&unpacked, form, bits, hue, kind == kind::TABLE) };
        let bytes = reading.bytes();
        let step = samples * bytes;

        let is_cut = unpacked.iter().any(|part| part.is_cut);
        let line = parts.line();
        let (mut dots, is_too_bright) = {
            let mut dots = vec![0; width.checked_mul(height)?.checked_mul(channels)?.checked_mul(bytes)?];
            let read: Vec<(Vec<u8>, bool)> = if reading.is_done() {
                unpacked.into_iter().map(|part| (part.data, false)).collect()
            } else {
                beside(count, |number| {
                    let lines = unpacked[number].data.chunks_exact(line);
                    let mut read = Vec::with_capacity(lines.len() * wide * step);
                    let plane = number / (across * down);
                    let is_bright =
                        lines.fold(false, |is, line| reading.line(line, (plane, samples), wide * samples, &mut read) | is);
                    (read, is_bright)
                })
            };
            for (number, (part, _)) in read.iter().enumerate() {
                let (plane, place) = (number / (across * down), number % (across * down));
                let (left, top) = (place % across * wide, place / across * high);
                let length = wide.min(width - left) * step;
                for (y, line) in (top..height).zip(part.chunks_exact(wide * step)) {
                    let to = ((plane * height + y) * width + left) * step;
                    dots[to..to + length].copy_from_slice(&line[..length]);
                }
            }
            (dots, read.iter().any(|(_, is_bright)| *is_bright))
        };

        let colours = hue.numbers();
        let cover = match values(338) {
            Some(extra) => extra.iter().position(|kind| matches!(kind, 1 | 2)).map(|at| (colours + at, extra[at] == 1)),
            // Not told, but what else could it be.
            None if !matches!(hue, Hue::Inks | Hue::Own(_)) && channels == colours + 1 => Some((colours, false)),
            None => None,
        };
        let cover = cover.filter(|(at, _)| *at < channels);
        if kind == kind::LAB {
            let ways = |channel| (1..3).contains(&channel);
            signs_off(&mut dots, bytes, |number| ways(if is_planar { number / (width * height) } else { number % channels }));
        }
        let table = if kind == kind::TABLE { Some(table_of(&values(320)?)?) } else { None };
        let stored = Self {
            width,
            height,
            bytes,
            hue,
            inks: if let Hue::Own(_) = hue { labels::own_inks(Kind::Tiff, data) } else { None },
            channels,
            is_planar,
            is_inverted: kind == kind::WHITE_IS_0,
            cover: cover.map(|(at, is_mixed)| (at, if is_mixed && kind != kind::TABLE { Mix::Dark } else { Mix::Nothing })),
            is_black_or_white: bits == 1 && kind < 2 && channels == 1,
            was_light: reading.is_light,
            is_too_bright,
            is_cut,
            data: dots,
        };
        Some((stored, table))
    }

    /// One JPEG for the whole picture, as TIFFs had it before anybody agreed on how; or its tables here and its lines in parts.
    fn from_old_jpeg(order: &Order, data: &[u8], (width, height): (usize, usize), hue: Hue) -> Option<Self> {
        const START: &[u8] = &[0xFF, 0xD8];
        let values = |name| labels::tiff_values(order, data, name);
        let one = |name| values(name).and_then(|values| values.first().copied());
        let whole = one(513).and_then(|from| data.get(from..)).filter(|rest| rest.starts_with(START));
        let parts = values(273)?.into_iter().zip(values(279).unwrap_or_default());
        let parts: Vec<&[u8]> = parts.map(|(from, length)| data.get(from..)?.get(..length)).collect::<Option<_>>()?;
        let read = |jpeg: &[u8]| {
            let jpeg = jpeg::decode(jpeg, Some(hue == Hue::Lights)).ok()?;
            (jpeg.width == width).then_some(jpeg)
        };
        let jpeg = whole.and_then(read).filter(|jpeg| !jpeg.is_cut).or_else(|| {
            // Only what comes before the lines stands there.
            let head = whole.and_then(|whole| whole.get(..one(514)?));
            read(&[head?, &parts.concat()].concat())
        });
        let (pixels, is_cut) = match jpeg {
            Some(jpeg) => (jpeg.pixels, jpeg.is_cut),
            None => {
                let high = one(278).unwrap_or(height).min(height);
                let mut pixels = Vec::new();
                for (at, part) in parts.iter().enumerate() {
                    let high = high.min(height.checked_sub(at * high)?);
                    let head = old_head(order, data, (width, high), hue.numbers())?;
                    pixels.extend(read(&[&head, *part].concat())?.pixels);
                }
                (pixels, false)
            }
        };
        let mut pixels = pixels;
        let length = width * height * hue.numbers();
        let is_cut = is_cut || pixels.len() < length;
        pixels.resize(length, 0);
        Some(Self {
            width,
            height,
            bytes: 1,
            hue,
            inks: None,
            channels: hue.numbers(),
            is_planar: false,
            is_inverted: false,
            cover: None,
            is_black_or_white: false,
            was_light: false,
            is_too_bright: false,
            is_cut,
            data: pixels,
        })
    }
}

/// The beginning of a JPEG out of tables that stand by themselves in the file.
fn old_head(order: &Order, data: &[u8], (width, height): (usize, usize), channels: usize) -> Option<Vec<u8>> {
    let values = |name| labels::tiff_values(order, data, name);
    let sampling = values(530).filter(|sampling| sampling.len() == 2).unwrap_or_else(|| vec![2, 2]);
    let mut head = vec![0xFF, 0xD8];
    let mut add = |mark: u8, body: &[u8]| {
        head.extend([0xFF, mark]);
        head.extend((body.len() as u16 + 2).to_be_bytes());
        head.extend_from_slice(body);
    };
    for (at, from) in values(519)?.into_iter().enumerate().take(4) {
        add(0xDB, &[&[at as u8], data.get(from..from.checked_add(64)?)?].concat());
    }
    for (class, name) in [(0x00, 520), (0x10, 521)] {
        for (at, from) in values(name)?.into_iter().enumerate().take(4) {
            let counts = data.get(from..from.checked_add(16)?)?;
            let length = 16 + counts.iter().map(|&count| usize::from(count)).sum::<usize>();
            add(0xC4, &[&[class | at as u8], data.get(from..from + length)?].concat());
        }
    }
    if let Some(&[restart]) = values(515).as_deref() {
        add(0xDD, &(restart as u16).to_be_bytes());
    }
    let ([h0, h1], [w0, w1]) = ((height as u16).to_be_bytes(), (width as u16).to_be_bytes());
    let mut frame = vec![8, h0, h1, w0, w1, channels as u8];
    let mut scan = vec![channels as u8];
    let last = |name: usize, at: usize| values(name).map_or(0, |all| at.min(all.len().saturating_sub(1)) as u8);
    for at in 0..channels {
        let step = if at == 0 && channels > 1 { (sampling[0] << 4 | sampling[1]) as u8 } else { 0x11 };
        frame.extend([at as u8 + 1, step, last(519, at)]);
        scan.extend([at as u8 + 1, last(520, at) << 4 | last(521, at)]);
    }
    scan.extend([0, 63, 0]);
    add(0xC0, &frame);
    add(0xDA, &scan);
    Some(head)
}

/// Numbers that go below zero, moved up until they do not.
fn signs_off(dots: &mut [u8], bytes: usize, has_sign: impl Fn(usize) -> bool) {
    dots.chunks_exact_mut(bytes).enumerate().filter(|(number, _)| has_sign(*number)).for_each(|(_, value)| value[0] ^= 0x80);
}

/// The colours of a TIFF: all red, all green, all blue.
fn table_of(values: &[usize]) -> Option<Table> {
    let count = values.len() / 3;
    // Some programs write bytes where the kind asks for twice as much.
    let is_fine = values.iter().any(|&value| value > 255);
    let part = |at: usize| if is_fine { ((values[at] * 255 + 32767) / 65535) as u8 } else { values[at] as u8 };
    (count > 0).then(|| (0..count).map(|at| [part(at), part(count + at), part(2 * count + at)]).collect())
}

/// Colours apart from the light: some dots share theirs, and stand together with it.
struct Apart {
    /// How many dots across and down.
    sampling: (usize, usize),
    /// How much red, green and blue make up the light.
    shares: [f64; 3],
    /// The numbers of black and white, and those of no colour and the strongest.
    ends: [f64; 6],
}

impl Apart {
    fn of(order: &Order, data: &[u8], sampling: (usize, usize)) -> Option<Self> {
        let told = |name| labels::tiff_fractions(order, data, name);
        let shares = told(529).and_then(|told| <[f64; 3]>::try_from(told).ok()).unwrap_or([0.299, 0.587, 0.114]);
        let ends = told(532).and_then(|told| <[f64; 6]>::try_from(told).ok());
        let ends = ends.unwrap_or([0.0, 255.0, 128.0, 255.0, 128.0, 255.0]);
        let is_right = shares[1] > 0.0 && ends.chunks(2).all(|ends| ends[1] > ends[0]);
        is_right.then_some(Self { sampling, shares, ends })
    }

    /// Bytes for these many dots.
    fn length(&self, wide: usize, high: usize) -> usize {
        let (across, down) = self.sampling;
        wide.div_ceil(across) * high.div_ceil(down) * (across * down + 2)
    }

    /// Red, green and blue, line by line.
    fn together(&self, data: &[u8], wide: usize, high: usize) -> Vec<u8> {
        let (across, down) = self.sampling;
        let unit = across * down + 2;
        let [red, green, blue] = self.shares;
        let number =
            |byte: u8, at: usize, most: f64| (f64::from(byte) - self.ends[at]) * most / (self.ends[at + 1] - self.ends[at]);
        let mut out = vec![0; wide * high * 3];
        for (y, line) in out.chunks_exact_mut(wide * 3).enumerate() {
            let units = &data[y / down * wide.div_ceil(across) * unit..];
            for (x, dot) in line.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                let unit = &units[x / across * unit..][..unit];
                let light = number(unit[y % down * across + x % across], 0, 255.0);
                let (blueness, redness) = (number(unit[unit.len() - 2], 2, 127.0), number(unit[unit.len() - 1], 4, 127.0));
                let r = light + redness * (2.0 - 2.0 * red);
                let b = light + blueness * (2.0 - 2.0 * blue);
                let g = (light - red * r - blue * b) / green;
                *dot = [r, g, b].map(|part| part.round().clamp(0.0, 255.0) as u8);
            }
        }
        out
    }
}

/// How the parts of a TIFF are packed.
struct Parts {
    packing: usize,
    /// 1 if the numbers stand there as they are, 2 if each is told from the one before, 3 for fractions told that way.
    difference: usize,
    /// What the JPEGs of all parts have in common.
    tables: Option<Vec<usize>>,
    is_little: bool,
    /// The lowest bit of each byte comes first.
    is_backwards: bool,
    /// The options of a fax.
    fax: usize,
    are_colours_apart: bool,
    /// They are, and nothing but this program puts them together.
    apart: Option<Apart>,
    luv: Option<Way>,
    /// Dots in a line, numbers of a dot that stand together, bits of a number, and bits of a dot.
    wide: usize,
    samples: usize,
    bits: usize,
    dot: usize,
}

impl Parts {
    /// Bytes of a line once it is unpacked.
    fn line(&self) -> usize {
        (self.wide * self.dot).div_ceil(8)
    }

    /// Whole lines, the higher byte of each number first, and whether nothing could be read.
    /// Nothing at all if it is packed in a way that is not known here.
    fn unpack(&self, packed: &[u8], high: usize) -> Option<(Part, bool)> {
        let line = self.line();
        let length = self.apart.as_ref().map_or(line * high, |apart| apart.length(self.wide, high));
        let turned: Vec<u8>;
        let packed = if self.is_backwards {
            turned = packed.iter().map(|byte| byte.reverse_bits()).collect();
            &turned
        } else {
            packed
        };
        let mut is_sorted = self.difference == 3;
        let mut data = match self.packing {
            packed::PLAIN => packed[..packed.len().min(length)].to_vec(),
            kind if packed::FAX.contains(&kind) && self.bits == 1 && self.samples == 1 => {
                let k = match kind {
                    4 => -1,
                    3 => (self.fax & 1) as i32,
                    _ => 0,
                };
                let starts_at_bytes = kind == 2 || kind == 3 && self.fax & 4 != 0;
                let settings = fax::Settings { k, columns: self.wide, rows: high, starts_at_bytes, black_is_1: true };
                fax::decode(packed, &settings).map(|(data, _)| data).unwrap_or_default()
            }
            packed::LZW if packed.first() == Some(&0) && packed.get(1).is_some_and(|byte| byte & 1 == 1) => {
                old_lzw(packed, length)
            }
            packed::LZW => filter::lzw(packed, true),
            packed::JPEG if self.bits == 8 => self.of_jpeg(packed).unwrap_or_default(),
            packed::ZIP | packed::OLD_ZIP => filter::inflate(packed).unwrap_or_default(),
            packed::RUNS => filter::run_length(packed),
            packed::LZMA => lzma::unpack(packed, length),
            packed::ZSTD => zstd::unpack(packed, length.max(1)).map(|(data, _)| data).unwrap_or_default(),
            packed::JPEG_2000 | packed::APART_JPEG_2000 | packed::PLAIN_JPEG_2000 if matches!(self.bits, 8 | 16) => {
                is_sorted = true;
                if packed.is_empty() { Vec::new() } else { self.of_jpeg_2000(packed)? }
            }
            _ => {
                is_sorted = true;
                luv::unpack(packed, self.luv?, self.wide, high)
            }
        };
        let is_cut = data.len() < length;
        let is_nothing = data.is_empty();
        data.resize(length, 0);
        if let Some(apart) = &self.apart {
            return Some((Part { data: apart.together(&data, self.wide, high), is_cut }, is_nothing));
        }
        if self.is_little && self.bits >= 16 && self.bits.is_multiple_of(8) && !is_sorted {
            data.chunks_exact_mut(self.bits / 8).for_each(<[u8]>::reverse);
        }
        if self.difference > 1 {
            data.chunks_exact_mut(line).for_each(|line| add_up(line, self.difference, self.samples, self.bits / 8));
        }
        Some((Part { data, is_cut }, is_nothing))
    }

    fn of_jpeg(&self, packed: &[u8]) -> Option<Vec<u8>> {
        // Each part begins and ends as a JPEG of its own, and the tables do too.
        let tables: Vec<u8> = self.tables.iter().flatten().map(|&byte| byte as u8).collect();
        let whole = if tables.len() > 4 { [&tables[..tables.len() - 2], packed.get(2..)?].concat() } else { packed.to_vec() };
        let jpeg = jpeg::decode(&whole, Some(self.are_colours_apart)).ok()?;
        let is_right = jpeg.width == self.wide && jpeg.pixels.len() == jpeg.width * jpeg.height * self.samples;
        is_right.then_some(jpeg.pixels)
    }

    /// Nothing if it is of a kind that is not read here.
    fn of_jpeg_2000(&self, packed: &[u8]) -> Option<Vec<u8>> {
        let picture = jpx::decode(packed, None).ok()?;
        let channels: Vec<_> = picture.colors.iter().chain(&picture.opacity).collect();
        if picture.width != self.wide || channels.len() != self.samples {
            return None;
        }
        let bytes = self.bits / 8;
        let most = u64::from(u32::MAX >> (32 - self.bits));
        let mut data = vec![0; picture.width * picture.height * self.samples * bytes];
        for (at, channel) in channels.iter().enumerate() {
            let highest = u64::from(channel.most());
            let places = data.chunks_exact_mut(bytes).skip(at).step_by(self.samples);
            for (to, &number) in places.zip(&channel.samples) {
                let number = (u64::from(number) * most + highest / 2) / highest;
                to.copy_from_slice(&(number as u16).to_be_bytes()[2 - bytes..]);
            }
        }
        // The file inside may say it too, and then they are together already.
        let is_apart = self.packing == packed::APART_JPEG_2000 || self.are_colours_apart && packed.starts_with(&[0xFF, 0x4F]);
        if is_apart && self.samples == 3 && self.bits == 8 {
            let apart = Apart { sampling: (1, 1), shares: [0.299, 0.587, 0.114], ends: [0.0, 255.0, 128.0, 255.0, 128.0, 255.0] };
            data = apart.together(&data, picture.width, picture.height);
        }
        Some(data)
    }

    /// All parts at once, each of them a file of its own, which FFmpeg reads one after another.
    fn of_webps(&self, parts: &[(&[u8], usize)]) -> Option<Vec<Part>> {
        let dots = match (self.samples, self.bits) {
            (3, 8) => "rgb24",
            (4, 8) => "rgba",
            _ => return None,
        };
        let there = || parts.iter().filter(|(part, _)| !part.is_empty());
        let mut all = Vec::new();
        for (part, _) in there() {
            all.extend_from_slice(part);
            all.resize(all.len().next_multiple_of(2), 0);
        }
        let input = Input { reader: Some("webp_pipe"), bytes: Some(&all), ..Input::whole(Path::new("")) };
        let exact = "-sws_flags accurate_rnd+full_chroma_int -autoscale 0 -fps_mode passthrough";
        let words: Vec<_> = exact.split(' ').chain(["-c:v", "rawvideo", "-pix_fmt", dots, "-f", "rawvideo", "pipe:1"]).collect();
        let read = if all.is_empty() { Vec::new() } else { ffmpeg::take(&input, &words).ok()?.0 };
        let length = |high: usize| self.line() * high;
        let mut rest = &read[..];
        let is_cut = rest.len() < there().map(|(_, high)| length(*high)).sum();
        let part = |(part, high): &(&[u8], usize)| {
            let mut data = vec![0; length(*high)];
            if !part.is_empty() {
                let (own, after) = rest.split_at(data.len().min(rest.len()));
                data[..own.len()].copy_from_slice(own);
                rest = after;
            }
            Part { data, is_cut }
        };
        Some(parts.iter().map(part).collect())
    }
}

/// An old way that the first programs had by mistake: the lowest bit comes first, and the codes grow one later.
fn old_lzw(packed: &[u8], most: usize) -> Vec<u8> {
    const CLEAR: usize = 256;
    const END: usize = 257;
    let mut out: Vec<u8> = Vec::new();
    // Where each run of the table stands in what was made, and how long it is.
    let mut table: Vec<(usize, usize)> = Vec::new();
    let mut last: Option<(usize, usize)> = None;
    let (mut held, mut has, mut wide) = (0_u32, 0, 9);
    let mut bytes = packed.iter();
    while out.len() < most {
        while has < wide {
            let Some(&byte) = bytes.next() else { return out };
            held |= u32::from(byte) << has;
            has += 8;
        }
        let code = (held & ((1 << wide) - 1)) as usize;
        (held, has) = (held >> wide, has - wide);
        let begin = out.len();
        match (code, last) {
            (CLEAR, _) => {
                table.clear();
                (last, wide) = (None, 9);
                continue;
            }
            (END, _) => break,
            (..CLEAR, _) => out.push(code as u8),
            _ => {
                let (from, length) = match (table.get(code - 258), last) {
                    (Some(run), _) => *run,
                    (None, Some((from, length))) if code - 258 == table.len() => (from, length + 1),
                    _ => break,
                };
                (from..from + length).for_each(|at| out.push(out[at]));
            }
        }
        if let Some((from, length)) = last.filter(|_| table.len() < 4096 - 258) {
            table.push((from, length + 1));
        }
        last = Some((begin, out.len() - begin));
        wide = match table.len() + 258 {
            0..512 => 9,
            512..1024 => 10,
            1024..2048 => 11,
            _ => 12,
        };
    }
    out
}
