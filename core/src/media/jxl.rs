//! Reads JPEG XL, which FFmpeg does not know here, and hands it on as a PNG without a loss.

use std::io::Write;
use std::thread;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use jxl::api::{
    AlphaMode, Endianness, Event, ExtraChannel, JxlBasicInfo, JxlBitDepth, JxlColorEncoding, JxlColorProfile, JxlColorType,
    JxlDataFormat, JxlDecoder, JxlDecoderOptions, JxlOutputBuffer, JxlParallelRunner, JxlParallelRunnerFun, JxlPixelFormat,
    JxlPrimaries, JxlTransferFunction, JxlWhitePoint, ProfileLevel,
};

use crate::error::{Error, Result, guarded};
use crate::font::brotli;
use crate::hands::beside;
use crate::kind::Kind;
use crate::lines::{CLEAR_COLOURS, CLEAR_GREY, COLOURS, GREY};
use crate::profile::Profile;

use super::apng::Reel;
use super::colours;
use super::dots::Dots;
use super::labels::{self, EXIF, Labels, Turn};
use super::picture::TOO_BRIGHT;
use super::raw::{Hue, Raw};

/// Above it the computer would run out of memory.
const MOST_NUMBERS: usize = 1 << 30;
/// The same for the picture that comes out.
const MOST_BYTES: usize = 3 << 29;
/// Where the first part of a PNG ends.
const PNG_HEAD: usize = 33;
const CUT: &str = "parts of the file could not be read: it ends before the picture does";
const FOR_PRINT: &str = "print colours (CMYK) became screen colours";

/// A picture as a PNG, or as a moving one.
pub struct Found {
    pub png: Vec<u8>,
    pub losses: Vec<&'static str>,
}

pub fn read(data: &[u8]) -> Result<Found> {
    guarded(|| Reading::begin(data)?.finish(data))
}

/// Shares the work among the processor's cores.
struct Hands;

impl JxlParallelRunner for Hands {
    fn run(&mut self, count: usize, work: &JxlParallelRunnerFun<'_>) -> jxl::error::Result<()> {
        beside(count, work).into_iter().collect()
    }

    fn num_threads(&self) -> usize {
        thread::available_parallelism().map_or(1, usize::from)
    }
}

fn wrong(error: jxl::error::Error) -> Error {
    Error::Damaged(error.to_string())
}

/// How the numbers come out of the reader.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    Byte,
    Two,
    Fraction,
}

impl Form {
    fn told(self) -> JxlDataFormat {
        match self {
            Self::Byte => JxlDataFormat::U8 { bit_depth: 8 },
            Self::Two => JxlDataFormat::U16 { endianness: Endianness::BigEndian, bit_depth: 16 },
            Self::Fraction => JxlDataFormat::F32 { endianness: Endianness::LittleEndian },
        }
    }

    fn bytes(self) -> usize {
        match self {
            Self::Byte => 1,
            Self::Two => 2,
            Self::Fraction => 4,
        }
    }

    /// One or two bytes for each number, the higher one first, and whether any was more than a screen has.
    fn settled(self, numbers: Vec<u8>) -> (Vec<u8>, bool) {
        /// No eye sees less.
        const MORE: f32 = 1.004;
        if self != Self::Fraction {
            return (numbers, false);
        }
        let numbers = || numbers.as_chunks().0.iter().map(|&number| f32::from_le_bytes(number));
        let two = numbers().flat_map(|number| ((number.clamp(0.0, 1.0) * 65535.0).round() as u16).to_be_bytes());
        (two.collect(), numbers().any(|number| number > MORE))
    }
}

/// Room for numbers. It begins where four bytes can be written at once.
struct Room {
    bytes: Vec<u8>,
    begin: usize,
    row: usize,
}

impl Room {
    const STEP: usize = 4;

    fn new(row: usize, rows: usize) -> Result<Self> {
        let length = row.checked_mul(rows).and_then(|length| length.checked_add(Self::STEP)).ok_or(Error::NoMemory)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(length).map_err(|_| Error::NoMemory)?;
        bytes.resize(length, 0);
        let begin = bytes.as_ptr().align_offset(Self::STEP).min(Self::STEP);
        Ok(Self { bytes, begin, row })
    }

    fn buffer(&mut self) -> JxlOutputBuffer<'_> {
        let length = self.bytes.len() - Self::STEP;
        JxlOutputBuffer::new(&mut self.bytes[self.begin..][..length], length / self.row, self.row)
    }

    fn end(mut self) -> Vec<u8> {
        let length = self.bytes.len() - Self::STEP;
        self.bytes.drain(..self.begin);
        self.bytes.truncate(length);
        self.bytes
    }
}

struct Reading {
    decoder: JxlDecoder,
    /// How far the file has been read.
    from: usize,
    info: JxlBasicInfo,
    hue: Hue,
    form: Form,
    has_cover: bool,
    profile: Option<Vec<u8>>,
    /// What a PNG says of light that is brighter than white.
    lights: Option<[u8; 4]>,
    /// Whether the file ends before all of its pictures came.
    is_cut: bool,
}

impl Reading {
    fn begin(data: &[u8]) -> Result<Self> {
        let mut options = JxlDecoderOptions::default();
        options.alpha_mode = AlphaMode::Unpremultiplied;
        options.max_profile_level = ProfileLevel::Main10;
        options.sample_limit = Some(MOST_NUMBERS);
        let mut decoder = JxlDecoder::new(options);
        let mut rest = data;
        while decoder.basic_info().is_none() {
            if let Event::NeedMoreInput { .. } = decoder.process(&mut rest, None, Some(&mut Hands)).map_err(wrong)? {
                return Err(Error::Lacks("picture"));
            }
        }
        let info = decoder.basic_info().ok_or(Error::Broken)?.clone();
        let own = decoder.embedded_color_profile().ok_or(Error::Broken)?;
        let place = |wanted: ExtraChannel| info.extra_channels.iter().position(|channel| channel.ec_type == wanted);
        let is_for_print = own.is_cmyk() && place(ExtraChannel::Black).is_some();
        let (hue, color_type) = match own.channels() {
            1 => (Hue::Grey, JxlColorType::Grayscale),
            _ if is_for_print => (Hue::Inks, JxlColorType::Cmyk),
            _ => (Hue::Lights, JxlColorType::Rgb),
        };
        let form = match info.bit_depth {
            JxlBitDepth::Int { bits_per_sample: ..=8 } => Form::Byte,
            JxlBitDepth::Int { .. } => Form::Two,
            JxlBitDepth::Float { .. } => Form::Fraction,
        };
        let cover = place(ExtraChannel::Alpha);
        let needed = [info.size.1, hue.numbers() + usize::from(cover.is_some()), form.bytes()];
        let needed = needed.into_iter().try_fold(info.size.0, |all, part| all.checked_mul(part));
        needed.filter(|needed| *needed <= MOST_BYTES).ok_or(Error::NoMemory)?;
        let extra_channel_format = (0..info.extra_channels.len()).map(|at| (Some(at) == cover).then(|| form.told())).collect();
        let format = JxlPixelFormat { color_type, color_data_format: Some(form.told()), extra_channel_format };
        decoder.set_pixel_format(format).map_err(wrong)?;
        let shown = decoder.output_color_profile().ok_or(Error::Broken)?;
        let lights = lights(shown);
        let needs_none = lights.is_some() || is_ordinary(shown);
        let profile = if needs_none { None } else { shown.try_as_icc().map(|profile| profile.into_owned()) };
        Ok(Self {
            decoder,
            from: data.len() - rest.len(),
            info,
            hue,
            form,
            has_cover: cover.is_some(),
            profile,
            lights,
            is_cut: false,
        })
    }

    fn finish(mut self, data: &[u8]) -> Result<Found> {
        let mut losses = Vec::new();
        let mut own = None;
        if self.hue == Hue::Inks {
            losses.push(FOR_PRINT);
            own = self.profile.take().as_deref().and_then(Profile::read);
        }
        let mut rest = data.get(self.from..).unwrap_or_default();
        let (mut first, mut reel) = (None, None);
        while let Some((raw, seconds, is_last)) = self.next(&mut rest)? {
            losses.extend(raw.is_too_bright.then_some(TOO_BRIGHT));
            self.is_cut |= raw.is_cut;
            let pam = colours::on_screen(&raw, own.as_ref(), Turn::default());
            if let Some(animation) = self.info.animation.as_ref().filter(|_| first.is_some() || !is_last) {
                let (width, height) = self.info.size;
                reel.get_or_insert_with(|| Reel::new(width, height).played(animation.num_loops)).add(&clear(&pam)?, seconds)?;
            }
            first.get_or_insert(pam);
            if is_last {
                break;
            }
        }
        losses.dedup();
        losses.extend(self.is_cut.then_some(CUT));
        losses.extend((reel.is_some() && self.form != Form::Byte).then_some("colours with more than 8 bits written with 8"));
        let mut png = match reel {
            Some(reel) => reel.finished(),
            None => still(&first.ok_or(Error::Lacks("picture"))?)?,
        };
        if let Some(lights) = self.lights {
            let rest = png.split_off(PNG_HEAD.min(png.len()));
            labels::add_png_chunk(&mut png, b"cICP", &lights);
            png.extend(rest);
        }
        let labels = Labels { profile: self.profile, camera: camera(data).and_then(labels::upright), dots_an_inch: None };
        Ok(Found { png: labels.write(Kind::Png, &png).ok_or(Error::Broken)?, losses })
    }

    /// The next picture, how many seconds it is seen, and whether it is the last.
    fn next(&mut self, rest: &mut &[u8]) -> Result<Option<(Raw, f64, bool)>> {
        loop {
            match self.decoder.process(rest, None, Some(&mut Hands)).map_err(wrong)? {
                Event::FrameHeader => break,
                Event::Complete => return Ok(None),
                Event::NeedMoreInput { .. } => {
                    self.is_cut = true;
                    return Ok(None);
                }
                _ => {}
            }
        }
        let seconds = self.decoder.frame_header().and_then(|header| header.duration).unwrap_or(0.0) / 1000.0;
        let (width, height) = self.info.size;
        let bytes = self.form.bytes();
        let mut rooms = vec![Room::new(width * self.hue.numbers() * bytes, height)?];
        if self.has_cover {
            rooms.push(Room::new(width * bytes, height)?);
        }
        let mut buffers: Vec<_> = rooms.iter_mut().map(Room::buffer).collect();
        let (is_last, is_cut) = loop {
            match self.decoder.process(rest, Some(&mut buffers), Some(&mut Hands)).map_err(wrong)? {
                Event::FrameComplete { has_more_frames } => break (!has_more_frames, false),
                Event::NeedMoreInput { .. } => {
                    self.decoder.flush_pixels(&mut buffers, Some(&mut Hands)).map_err(wrong)?;
                    break (true, true);
                }
                _ => {}
            }
        };
        drop(buffers);
        let mut settled = rooms.into_iter().map(|room| self.form.settled(room.end()));
        let (mut dots, is_too_bright) = settled.next().unwrap_or_default();
        if self.hue == Hue::Inks {
            // Here the highest number is bare paper.
            dots.iter_mut().for_each(|byte| *byte = !*byte);
        }
        let raw = Raw {
            width,
            height,
            bytes: bytes.min(2),
            hue: self.hue,
            inks: None,
            dots,
            cover: settled.next().map(|(cover, _)| cover),
            is_black_or_white: false,
            has_table: false,
            was_light: false,
            is_too_bright,
            is_cut,
        };
        Ok(Some((raw, seconds, is_last)))
    }
}

/// Whether every screen shows these colours without a profile.
fn is_ordinary(profile: &JxlColorProfile) -> bool {
    [false, true]
        .into_iter()
        .any(|is_grey| profile.same_color_encoding(&JxlColorProfile::Simple(JxlColorEncoding::srgb(is_grey))))
}

fn lights(profile: &JxlColorProfile) -> Option<[u8; 4]> {
    let steps = match profile.transfer_function()? {
        JxlTransferFunction::PQ => 16,
        JxlTransferFunction::HLG => 18,
        _ => return None,
    };
    let JxlColorProfile::Simple(JxlColorEncoding::RgbColorSpace { primaries, white_point, .. }) = profile else { return None };
    let colours = match (primaries, white_point) {
        (JxlPrimaries::SRGB, JxlWhitePoint::D65) => 1,
        (JxlPrimaries::BT2100, JxlWhitePoint::D65) => 9,
        (JxlPrimaries::P3, JxlWhitePoint::D65) => 12,
        _ => return None,
    };
    Some([colours, steps, 0, 1])
}

/// What the camera wrote down.
fn camera(data: &[u8]) -> Option<Vec<u8>> {
    const MOST: usize = 16 << 20;
    const NAME: &[u8] = b"Exif";
    let whole = labels::boxes(data).find_map(|(name, body)| match name {
        NAME => Some(body.to_vec()),
        b"brob" => brotli::unpack(body.strip_prefix(NAME)?, MOST),
        _ => None,
    })?;
    let notes = whole.get(labels::number(&whole, 0, 4)?.checked_add(4)?..)?;
    Some(notes.strip_prefix(EXIF).unwrap_or(notes).to_vec())
}

/// The same dots with one byte for each number, and with how solid each is.
fn clear(pam: &[u8]) -> Result<Vec<u8>> {
    let (dots, bytes) = Dots::fine(pam).ok_or(Error::Broken)?;
    let (width, height) = (dots.width, dots.height);
    let head = format!("P7\nWIDTH {width}\nHEIGHT {height}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n");
    let mut out = head.into_bytes();
    for dot in dots.bytes.chunks_exact(dots.depth * bytes) {
        let number = |at: usize| dot[at * bytes];
        out.extend(if dots.depth < 3 { [number(0); 3] } else { [number(0), number(1), number(2)] });
        out.push(if dots.depth % 2 == 0 { number(dots.depth - 1) } else { u8::MAX });
    }
    Ok(out)
}

fn still(pam: &[u8]) -> Result<Vec<u8>> {
    let (dots, bytes) = Dots::fine(pam).ok_or(Error::Broken)?;
    let colours = [GREY, CLEAR_GREY, COLOURS, CLEAR_COLOURS][dots.depth.clamp(1, 4) - 1];
    let size = [dots.width, dots.height].map(|side| (side as u32).to_be_bytes()).concat();
    let mut packer = ZlibEncoder::new(Vec::new(), Compression::fast());
    for line in dots.bytes.chunks_exact(dots.width * dots.depth * bytes) {
        packer.write_all(&[0])?;
        packer.write_all(line)?;
    }
    let mut png = b"\x89PNG\r\n\x1A\n".to_vec();
    labels::add_png_chunk(&mut png, b"IHDR", &[&size[..], &[bytes as u8 * 8, colours, 0, 0, 0]].concat());
    labels::add_png_chunk(&mut png, b"IDAT", &packer.finish()?);
    labels::add_png_chunk(&mut png, b"IEND", &[]);
    Ok(png)
}
