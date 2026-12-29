//! A sound as a picture, and a picture as a sound.

use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::thread;

use serde::Deserialize;

use crate::error::{Error, Result};
use crate::kind::{Family, Kind};
use crate::place::Part;

use super::ffmpeg::{self, Input, Progress, Stretch};
use super::fourier::{Fourier, SPAN, TONES, Tone};
use super::grain::Kept;
use super::hearing::{Score, hear};
use super::picture::{self, Picture, Shape};
use super::{Dot, Made, fit, grain, playing};

pub(super) const RATE: u32 = 44_100;
pub(super) const WIDE: usize = 1920;
const HIGH: usize = 1080;
/// At the lower edge of a map: how long the sound is, in squares that also survive a JPG.
const NOTE: usize = 8;
pub(super) const ROWS: usize = HIGH - NOTE;
/// From the loudest tone down to what nobody hears beside it, in decibels.
pub(super) const DEPTH: f32 = 90.0;
/// Higher tones are heard by few people, and kept by few files.
const HIGHEST: f32 = 20_000.0;

const DOTS_AN_INCH: u32 = 96;

const GROUND: Dot = [12, 10, 14];
/// From silence to the loudest tone. The three parts of the colour only grow, so their sum tells how loud it was.
const COLOURS: [(f32, Dot); 5] =
    [(0.0, GROUND), (0.3, [96, 24, 40]), (0.6, [244, 100, 42]), (0.85, [255, 225, 77]), (1.0, [255, 250, 235])];
const MARK: Dot = [54, 18, 28];
const WAVE: Dot = [255, 225, 77];
const BEHIND: Dot = [18, 18, 18];

pub const NOT_INSIDE_PICTURE: &str = "the sound itself is too large to be kept inside this picture";
pub const NOT_INSIDE_SOUND: &str =
    "the picture itself is too large to be kept inside this sound: a similar one can be made from it";
pub const ONLY_SIMILAR: &str = "the sound was read from the picture alone, so it is only similar";
pub const SMALL_SOUND: &str = "the sound comes from the small copy in the grain of the picture, so a little of it is missing";
pub const SMALL_PICTURE: &str = "the picture is the small copy that the sound held";
pub const TOO_LONG: &str =
    "the sound was read from the picture alone and is long for it, so speech in it can hardly be understood";
/// With more seconds in one line, a column holds more than a syllable (measured: 1 minute 0.23, 3 minutes 0.51).
const CLEAR: f64 = 90.0;
/// How many seconds a picture is heard that is no map of a sound.
const LONGEST: f64 = 60.0;
/// The kinds of sound that keep every bit.
const WHOLE: [Kind; 3] = [Kind::Wav, Kind::Flac, Kind::Aiff];

/// How a sound is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Look {
    /// Every tone at its height, the brighter the louder.
    #[default]
    Map,
    /// How loud it is from moment to moment.
    Wave,
}

pub fn can(from: Kind, to: Kind) -> bool {
    match (from.family(), to.family()) {
        (Family::Sound, _) => matches!(to, Kind::Png | Kind::Jpeg | Kind::WebP),
        (_, Family::Sound) => {
            picture::can_read(from) && playing::can(Kind::Wav, to) || picture::can_read(from) && to == Kind::Wav
        }
        _ => false,
    }
}

pub fn convert(path: &Path, from: Kind, to: Kind, look: Look, output: &Path, progress: Progress) -> Result<Made> {
    if from.family() == Family::Sound {
        draw(path, from, to, look, output, progress)
    } else {
        play(path, from, to, output, progress)
    }
}

/// The picture that a sound becomes, or only the top of a high one, as a PNG, and what was wrong with the sound.
pub fn painted(stretch: Stretch, look: Look, is_top: bool, progress: Progress) -> Result<(Vec<u8>, Option<String>)> {
    let (sheet, complaint) = Sound::open(stretch, progress)?.sheet(look, progress)?;
    Ok((sheet.png(is_top)?, complaint))
}

/// Of the sound at `path`, what fits into so many bytes: itself, or as good a copy as there is room for.
fn fitting(path: &Path, from: Kind, seconds: f64, room: usize, small: &Path, progress: Progress) -> Result<Option<Kept>> {
    /// With more, nobody hears a difference.
    const BEST: f64 = 192_000.0;
    /// With less, the picture alone tells more.
    const LEAST: f64 = 8_000.0;
    if fs::metadata(path)?.len() <= room as u64 {
        return Ok(Some(Kept { kind: from, is_copy: false, bytes: fs::read(path)? }));
    }
    // The kind of file takes a little beside the sound.
    for part in [0.97, 0.9, 0.75] {
        let rate = (room as f64 * 8.0 * part / seconds).min(BEST);
        if rate < LEAST {
            break;
        }
        let words = format!(
            "-map 0:a:0 -c:a libopus -b:a {rate:.0} -vbr off -af asetpts=PTS-STARTPTS,aformat=channel_layouts=stereo|mono -f ogg"
        );
        let words: Vec<_> = words.split(' ').collect();
        ffmpeg::run(&Input::whole(path), &words, Some(small), None, progress)?;
        if fs::metadata(small)?.len() <= room as u64 {
            return Ok(Some(Kept { kind: Kind::Ogg, is_copy: true, bytes: fs::read(small)? }));
        }
    }
    Ok(None)
}

impl Sheet {
    fn png(&self, is_top: bool) -> Result<Vec<u8>> {
        let input = Input { bytes: Some(&self.bytes), reader: Some("ppm_pipe"), ..Input::whole(Path::new("")) };
        let part = if is_top { format!("crop=iw:'min(ih,{HIGH})':0:0") } else { "null".to_owned() };
        let (png, _) = ffmpeg::take(&input, &["-vf", &part, "-frames:v", "1", "-c:v", "png", "-f", "image2pipe", "pipe:1"])?;
        Ok(png)
    }

    /// All but the note at the lower edge.
    fn grain(&mut self) -> &mut [Dot] {
        let dots = self.dots();
        let end = dots.len() - NOTE * WIDE;
        &mut dots[..end]
    }
}

fn draw(path: &Path, from: Kind, to: Kind, look: Look, output: &Path, progress: Progress) -> Result<Made> {
    let sound = Sound::open(path.into(), progress)?;
    let small = Part::of(&output.parent().ok_or(Error::Broken)?.join("small"))?;
    let is_over = AtomicBool::new(false);
    let until_over = |_| if is_over.load(Relaxed) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) };
    let (sound, small, copying) = (&sound, &small.0, &until_over);
    let (drawn, kept) = thread::scope(|scope| {
        // The others change every dot a little.
        let copy = (to == Kind::Png).then(|| {
            let room = grain::room((sound.high(look) - NOTE) * WIDE * 3);
            scope.spawn(move || fitting(path, from, sound.seconds(), room, small, copying))
        });
        let drawn = sound.sheet(look, progress);
        is_over.store(drawn.is_err(), Relaxed);
        (drawn, copy.map(|copy| copy.join().expect("a copy never panics")))
    });
    let (mut sheet, complaint) = drawn?;
    if let Some(kept) = kept.transpose()?.flatten() {
        grain::put(sheet.grain().as_flattened_mut(), &kept);
    }
    let mut made = picture::convert_whole(&Picture::drawn(sheet.png(false)?, to, DOTS_AN_INCH)?, to, output, progress)?;
    made.complaint = made.complaint.or(complaint);
    Ok(made)
}

/// One sound track, as numbers.
struct Sound<'a> {
    input: Input<'a>,
    samples: u64,
    loudest: f32,
}

impl<'a> Sound<'a> {
    fn open(stretch: Stretch<'a>, progress: Progress) -> Result<Self> {
        let mut sound = Self { input: Input::of(stretch), samples: 0, loudest: 0.0 };
        let (mut samples, mut loudest) = (0, 0.0_f32);
        sound.read(&mut |part| {
            samples += part.len() as u64;
            loudest = part.iter().fold(loudest, |loudest, sample| loudest.max(sample.abs()));
            progress(0.0)
        })?;
        if samples == 0 {
            return Err(Error::Lacks("sound"));
        }
        (sound.samples, sound.loudest) = (samples, loudest);
        Ok(sound)
    }

    fn read(&self, each: &mut dyn FnMut(&[f32]) -> ControlFlow<()>) -> Result<Option<String>> {
        read(&self.input, each)
    }

    fn seconds(&self) -> f64 {
        self.samples as f64 / f64::from(RATE)
    }

    fn high(&self, look: Look) -> usize {
        match look {
            Look::Map => Lines::of(hundredths_of(self.seconds())).high,
            Look::Wave => HIGH,
        }
    }

    /// The dots of its picture, and what was wrong with it.
    fn sheet(&self, look: Look, progress: Progress) -> Result<(Sheet, Option<String>)> {
        match look {
            Look::Map => self.map(progress),
            Look::Wave => self.wave(progress),
        }
    }

    fn told(&self, done: u64, progress: Progress) -> ControlFlow<()> {
        progress(done as f32 / self.samples as f32 * 0.9)
    }

    fn wave(&self, progress: Progress) -> Result<(Sheet, Option<String>)> {
        const HEIGHT: f32 = 0.9;
        let mut edges = vec![(0.0_f32, 0.0_f32); WIDE];
        let mut at = 0;
        let complaint = self.read(&mut |part| {
            for &sample in part {
                let column = (u128::from(at) * WIDE as u128 / u128::from(self.samples)) as usize;
                let edge = &mut edges[column.min(WIDE - 1)];
                *edge = (edge.0.min(sample), edge.1.max(sample));
                at += 1;
            }
            self.told(at, progress)
        })?;
        let mut sheet = Sheet::new(HIGH, BEHIND);
        let dots = sheet.dots();
        let middle = HIGH as f32 / 2.0;
        let scale = middle * HEIGHT / self.loudest.max(f32::MIN_POSITIVE);
        for (column, (low, high)) in edges.into_iter().enumerate() {
            // Silence is a line of two dots.
            let (top, bottom) = ((middle - high * scale - 1.0) as usize, (middle - low * scale + 1.0) as usize);
            for row in top..bottom.min(HIGH) {
                dots[row * WIDE + column] = WAVE;
            }
        }
        Ok((sheet, complaint))
    }

    fn map(&self, progress: Progress) -> Result<(Sheet, Option<String>)> {
        let fourier = Fourier::new();
        let hundredths = hundredths_of(self.seconds());
        let mut columns = Columns::new(Lines::of(hundredths));
        let count = columns.lines.columns();
        let step = self.samples as f64 / count as f64;
        // A column of a long sound is made of several moments, so that none of it goes unseen.
        let moments = (step / (SPAN / 2) as f64).ceil().max(1.0) as usize;
        let begins = |number: usize| ((number as f64 + 0.5) / moments as f64 * step) as i64 - (SPAN / 2) as i64;
        let mut held = vec![0.0; SPAN / 2];
        // Of the first sample that is held, counted from the beginning of the sound.
        let mut first = -((SPAN / 2) as i64);
        let mut next = 0;
        let mut tones = [vec![Tone::default(); TONES], vec![Tone::default(); TONES]];
        let mut take = |held: &mut Vec<f32>, first: &mut i64| {
            while next < count * moments {
                let pair = [begins(next), begins((next + 1).min(count * moments - 1))].map(|begin| (begin - *first) as usize);
                if pair[1] + SPAN > held.len() {
                    break;
                }
                let [one, other] = &mut tones;
                fourier.apart(pair.map(|begin| &held[begin..begin + SPAN]), [one, other]);
                for (tones, number) in tones.iter().zip(next..count * moments) {
                    columns.add(number / moments, tones);
                }
                next += 2;
            }
            let done = (begins(next) - *first).clamp(0, held.len() as i64);
            if done > (SPAN * 8) as i64 {
                held.drain(..done as usize);
                *first += done;
            }
        };
        let complaint = self.read(&mut |part| {
            held.extend_from_slice(part);
            take(&mut held, &mut first);
            self.told((first + held.len() as i64).max(0) as u64, progress)
        })?;
        held.resize(held.len() + 2 * SPAN, 0.0);
        take(&mut held, &mut first);
        let mut sheet = columns.draw();
        write_note(sheet.dots(), hundredths);
        Ok((sheet, complaint))
    }
}

/// Hands over a sound part by part, `RATE` numbers for each second, and returns what was wrong with it.
pub fn read(input: &Input, each: &mut dyn FnMut(&[f32]) -> ControlFlow<()>) -> Result<Option<String>> {
    const WORDS: &str = "-map 0:a:0 -ac 1 -ar 44100 -c:a pcm_f32le -f f32le pipe:1";
    let words: Vec<_> = WORDS.split(' ').collect();
    let (mut bytes, mut samples) = (Vec::new(), Vec::new());
    ffmpeg::stream(input, &words, &mut |part| {
        bytes.extend_from_slice(part);
        let (whole, rest) = bytes.as_chunks::<4>();
        samples.clear();
        // Damaged files hold numbers that are none.
        samples.extend(
            whole.iter().map(|&sample| Some(f32::from_le_bytes(sample)).filter(|sample| sample.is_finite()).unwrap_or(0.0)),
        );
        let left = rest.len();
        bytes.drain(..bytes.len() - left);
        each(&samples)
    })
}

/// A picture as wide as every one here, as a PPM.
struct Sheet {
    bytes: Vec<u8>,
    head: usize,
}

impl Sheet {
    fn new(high: usize, ground: Dot) -> Self {
        let mut bytes = format!("P6\n{WIDE} {high}\n255\n").into_bytes();
        let head = bytes.len();
        bytes.extend(ground.iter().cycle().take(WIDE * high * 3));
        Self { bytes, head }
    }

    fn dots(&mut self) -> &mut [Dot] {
        self.bytes[self.head..].as_chunks_mut().0
    }
}

/// How a map is laid out: a line for every minute, under each other as in written music. A sound of a minute fills it
/// alone, and with more than four lines the picture gets higher.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lines {
    count: usize,
    /// From the top of one line to the top of the next.
    pitch: usize,
    /// Of each line.
    pub rows: usize,
    high: usize,
}

impl Lines {
    /// So low a line still tells nearly as much as a whole picture (measured: 0.31 and 0.30 for a minute of speech).
    const LOWEST: usize = ROWS / 4;
    const GAP: usize = 8;
    /// A WebP is at most 16383 dots high.
    const MOST: usize = 61;

    pub fn of(hundredths: u64) -> Self {
        let count = (hundredths.div_ceil(60 * 100) as usize).clamp(1, Self::MOST);
        let pitch = (ROWS / count).max(Self::LOWEST);
        Self { count, pitch, rows: if count == 1 { ROWS } else { pitch - Self::GAP }, high: (count * pitch + NOTE).max(HIGH) }
    }

    pub fn columns(self) -> usize {
        self.count * WIDE
    }

    /// Where the dot of a column and a row lies. The lowest row is the lowest tone.
    pub fn place(self, column: usize, row: usize) -> usize {
        (column / WIDE * self.pitch + self.rows - 1 - row) * WIDE + column % WIDE
    }
}

/// The tones of a sound, column by column. Only what the rows show of them is held, since a long sound has many.
struct Columns {
    lines: Lines,
    edges: Vec<Edges>,
    at: usize,
    power: Vec<f32>,
    /// In hundredths of a decibel.
    levels: Vec<i16>,
    loudest: f32,
}

impl Columns {
    /// Nothing that could be heard is this quiet.
    const SILENCE: f32 = 1e-10;

    fn new(lines: Lines) -> Self {
        Self {
            lines,
            edges: edges(lines.rows),
            at: 0,
            power: vec![0.0; TONES],
            levels: Vec::with_capacity(lines.columns() * lines.rows),
            loudest: Self::SILENCE,
        }
    }

    fn add(&mut self, column: usize, tones: &[Tone]) {
        while self.at < column {
            self.close();
        }
        self.power.iter_mut().zip(tones).for_each(|(sum, tone)| *sum += tone.re * tone.re + tone.im * tone.im);
    }

    fn close(&mut self) {
        for power in &mut self.power {
            self.loudest = self.loudest.max(*power);
            // Far below the silence, so that nothing at all stays dark.
            *power = 10.0 * power.max(Self::SILENCE * 1e-10).log10();
        }
        let power = &self.power;
        self.levels.extend(self.edges.iter().map(|edges| (strongest(power, edges) * 100.0) as i16));
        self.power.fill(0.0);
        self.at += 1;
    }

    fn draw(mut self) -> Sheet {
        while self.at < self.lines.columns() {
            self.close();
        }
        let loudest = 10.0 * self.loudest.log10();
        let mut sheet = Sheet::new(self.lines.high, GROUND);
        let dots = sheet.dots();
        for (column, levels) in self.levels.chunks_exact(self.lines.rows).enumerate() {
            for (row, &level) in levels.iter().enumerate() {
                let loud = ((f32::from(level) / 100.0 - loudest) / DEPTH + 1.0).clamp(0.0, 1.0);
                dots[self.lines.place(column, row)] = colour(loud);
            }
        }
        sheet
    }
}

/// Where the lower edge, the middle and the upper edge of a row lie among the tones.
pub(super) type Edges = [f32; 3];

pub(super) fn edges(rows: usize) -> Vec<Edges> {
    let tone = |row: f32| (tone_of(row, rows) * SPAN as f32 / RATE as f32).clamp(0.0, (TONES - 1) as f32);
    (0..rows).map(|row| [-0.5, 0.0, 0.5].map(|part| tone(row as f32 + part))).collect()
}

/// What a row shows of the tones.
pub(super) fn strongest(tones: &[f32], &[low, middle, high]: &Edges) -> f32 {
    let inside = low.ceil() as usize..=high.floor() as usize;
    tones[inside].iter().copied().fold(between(tones, middle), f32::max)
}

/// The ear tells low tones apart better than high ones, and so do the rows.
fn tone_of(row: f32, rows: usize) -> f32 {
    700.0 * ((row / (rows - 1) as f32 * (1.0 + HIGHEST / 700.0).ln()).exp() - 1.0)
}

pub(super) fn row_of(tone: f32, rows: usize) -> f32 {
    (1.0 + tone / 700.0).ln() / (1.0 + HIGHEST / 700.0).ln() * (rows - 1) as f32
}

pub(super) fn between(values: &[f32], at: f32) -> f32 {
    let low = (at as usize).min(values.len() - 1);
    let high = (low + 1).min(values.len() - 1);
    values[low] + (values[high] - values[low]) * (at - low as f32)
}

fn colour(loud: f32) -> Dot {
    let next = COLOURS.iter().position(|(at, _)| *at >= loud).unwrap_or(COLOURS.len() - 1).max(1);
    let ((low, from), (high, to)) = (COLOURS[next - 1], COLOURS[next]);
    let part = ((loud - low) / (high - low)).clamp(0.0, 1.0);
    [0, 1, 2].map(|of| (f32::from(from[of]) + (f32::from(to[of]) - f32::from(from[of])) * part).round() as u8)
}

fn light(dot: Dot) -> f32 {
    dot.into_iter().map(f32::from).sum()
}

fn loud_of(light_here: f32) -> f32 {
    let next = COLOURS.iter().position(|(_, dot)| light(*dot) >= light_here).unwrap_or(COLOURS.len() - 1).max(1);
    let ((low, from), (high, to)) = (COLOURS[next - 1], COLOURS[next]);
    low + (high - low) * ((light_here - light(from)) / (light(to) - light(from))).clamp(0.0, 1.0)
}

/// So that no other picture is taken for a map.
const SIGN: u64 = 0b1011_0010_1110_0101;
const SQUARES: usize = 48;

fn check(hundredths: u64) -> u64 {
    [16, 8, 0].iter().fold(0x5a, |sum, shift| (sum * 31 + (hundredths >> shift & 0xff)) & 0xff)
}

fn hundredths_of(seconds: f64) -> u64 {
    ((seconds * 100.0).round() as u64).clamp(1, (1 << 24) - 1)
}

fn write_note(dots: &mut [Dot], hundredths: u64) {
    let note = SIGN << 32 | hundredths << 8 | check(hundredths);
    for (at, dot) in dots.rchunks_exact_mut(NOTE * WIDE).take(1).flatten().enumerate() {
        let square = at % WIDE * SQUARES / WIDE;
        *dot = if note >> (SQUARES - 1 - square) & 1 == 1 { MARK } else { GROUND };
    }
}

/// How many hundredths of a second the sound of a map has. None for any other picture.
fn read_note(dots: &[Dot]) -> Option<u64> {
    const SIDE: usize = WIDE / SQUARES;
    let dots = dots.rchunks_exact(NOTE * WIDE).next()?;
    let lights: Vec<f32> = (0..SQUARES)
        .map(|square| {
            let rows = 2..NOTE - 2;
            let inside = rows.flat_map(|row| &dots[row * WIDE + square * SIDE + SIDE / 4..][..SIDE / 2]);
            inside.map(|dot| light(*dot)).sum::<f32>() / ((NOTE - 4) * SIDE / 2) as f32
        })
        .collect();
    let (dark, bright) = lights.iter().fold((f32::MAX, f32::MIN), |(dark, bright), &light| (dark.min(light), bright.max(light)));
    let note = lights.iter().fold(0, |note, &light| note << 1 | u64::from(light > (dark + bright) / 2.0));
    let hundredths = note >> 8 & 0xff_ffff;
    (note >> 32 == SIGN && note & 0xff == check(hundredths) && hundredths > 0).then_some(hundredths)
}

/// The lines of a map, how long its sound is and its dots. None for any other picture.
fn read_map(picture: &Picture) -> Result<Option<(Lines, f64, Vec<Dot>)>> {
    let (width, height) = picture.size()?;
    let lines = (f64::from(height) * WIDE as f64 / f64::from(width) - NOTE as f64) / Lines::LOWEST as f64;
    let likely = (lines.round() as usize).clamp(4, Lines::MOST) * Lines::LOWEST + NOTE;
    // Another program may have changed its shape.
    for high in if likely == HIGH { vec![HIGH] } else { vec![likely, HIGH] } {
        let dots = picture.dots(Shape::Whole, WIDE, high)?;
        if let Some(hundredths) = read_note(&dots) {
            let lines = Lines::of(hundredths);
            let dots = if lines.high == high { dots } else { picture.dots(Shape::Whole, WIDE, lines.high)? };
            return Ok(Some((lines, hundredths as f64 / 100.0, dots)));
        }
    }
    Ok(None)
}

/// Writes to `output` what lies in the grain of a picture or a sound that is as it was made here. Tells its kind, and
/// whether it is only a copy.
pub fn kept(path: &Path, from: Kind, output: &Path) -> Result<Option<(Kind, bool)>> {
    let is_sound = from.family() == Family::Sound;
    let found = if is_sound { in_samples(path, from)? } else { in_dots(path, from)? };
    let Some(Kept { kind, is_copy, bytes }) = found else { return Ok(None) };
    fs::write(output, bytes)?;
    // Whatever it says it is.
    let is_other = if is_sound { picture::can_read(kind) } else { kind.family() == Family::Sound };
    Ok((is_other && Kind::of(output)? == Some(kind)).then_some((kind, is_copy)))
}

/// What lies in the grain of a file, whatever it is, and its kind. Most files are told apart without a look at their dots.
pub fn in_grain(path: &Path, from: Kind) -> Result<Option<(Kind, Vec<u8>)>> {
    /// Twice what the longest of them takes, in case it was saved again with two channels.
    const LARGEST: u64 = 2 * 2 * (LONGEST as u64 + 1) * RATE as u64 + (1 << 20);
    let is_likely = match from {
        Kind::Png => {
            let mut head = Vec::new();
            File::open(path)?.take(24).read_to_end(&mut head)?;
            head.get(16..20) == Some(&(WIDE as u32).to_be_bytes())
        }
        Kind::Bmp | Kind::Tiff | Kind::WebP => true,
        _ => WHOLE.contains(&from) && fs::metadata(path)?.len() <= LARGEST,
    };
    if !is_likely {
        return Ok(None);
    }
    let found = if from.family() == Family::Sound { in_samples(path, from)? } else { in_dots(path, from)? };
    Ok(found.map(|kept| (kept.kind, kept.bytes)))
}

/// The same picture or sound with nothing in its grain.
pub fn without_grain(path: &Path, kind: Kind, output: &Path) -> Result<()> {
    const GRAIN: u8 = 0b11;
    let on = |_| ControlFlow::Continue(());
    if kind.family() == Family::Sound {
        let samples: Vec<i16> = first_channel(path)?.as_chunks().0.iter().map(|&sample| i16::from_le_bytes(sample)).collect();
        let samples: Vec<i16> = samples.into_iter().map(|sample| sample & !i16::from(GRAIN)).collect();
        if kind == Kind::Wav {
            return write_wave(&samples, output);
        }
        let wave = Part::of(&output.with_added_extension("wav"))?;
        write_wave(&samples, &wave.0)?;
        return playing::convert(&wave.0, Kind::Wav, kind, output, &on).map(drop);
    }
    let picture = Picture::open(path, kind, Kind::Bmp)?;
    let high = picture.size()?.1 as usize;
    let mut sheet = Sheet::new(high, GROUND);
    sheet.dots().copy_from_slice(&picture.dots(Shape::Whole, WIDE, high)?);
    sheet.grain().as_flattened_mut().iter_mut().for_each(|colour| *colour &= !GRAIN);
    let png = sheet.png(false)?;
    if kind == Kind::WebP {
        // Only one without any loss could hold it, and so the picture stays that way.
        const EXACT: &str = "-frames:v 1 -c:v libwebp -pix_fmt bgra -lossless 1 -compression_level 6 -f webp";
        let input = Input { bytes: Some(&png), reader: Some("png_pipe"), ..Input::whole(Path::new("")) };
        return ffmpeg::run(&input, &EXACT.split(' ').collect::<Vec<_>>(), Some(output), None, &on).map(drop);
    }
    picture::convert_whole(&Picture::drawn(png, kind, DOTS_AN_INCH)?, kind, output, &on).map(drop)
}

/// Only the first of two equal ones, as numbers of 16 bits.
fn first_channel(path: &Path) -> Result<Vec<u8>> {
    const WORDS: &str = "-map 0:a:0 -af pan=mono|c0=c0 -c:a pcm_s16le -f s16le pipe:1";
    Ok(ffmpeg::take(&Input::whole(path), &WORDS.split(' ').collect::<Vec<_>>())?.0)
}

fn in_samples(path: &Path, from: Kind) -> Result<Option<Kept>> {
    // No more than such a sound can have.
    if !WHOLE.contains(&from) || ffmpeg::probe(&Input::whole(path))?.seconds().is_none_or(|seconds| seconds > LONGEST + 1.0) {
        return Ok(None);
    }
    Ok(grain::take(&first_channel(path)?.into_iter().step_by(2).collect::<Vec<_>>()))
}

fn in_dots(path: &Path, from: Kind) -> Result<Option<Kept>> {
    let picture = Picture::open(path, from, Kind::Bmp)?;
    let (width, height) = picture.size()?;
    if width as usize != WIDE || (height as usize) < HIGH {
        return Ok(None);
    }
    let dots = picture.dots(Shape::Whole, WIDE, height as usize)?;
    Ok(grain::take(dots[..dots.len() - NOTE * WIDE].as_flattened()))
}

fn play(path: &Path, from: Kind, to: Kind, output: &Path, progress: Progress) -> Result<Made> {
    // For a kind that cannot be clear, so that it is known whether the picture is.
    let picture = Picture::open(path, from, Kind::Bmp)?;
    let folder = output.parent().ok_or(Error::Broken)?;
    let raw = Part::of(&folder.join("sound"))?;
    let mut losses = Vec::new();
    let map = read_map(&picture)?;
    let is_picture = map.is_none();
    let loudest = if let Some((lines, seconds, dots)) = map {
        losses.push(if seconds / lines.count as f64 > CLEAR { TOO_LONG } else { ONLY_SIMILAR }.to_owned());
        let levels: Vec<f32> = (0..=3 * 255).map(|light| loud_of(light as f32)).collect();
        let loud = |dot: Dot| levels[dot.into_iter().map(usize::from).sum::<usize>()];
        hear(&Score { lines, dots: &dots, loud: &loud }, seconds, &raw.0, progress)?
    } else {
        /// Of a picture as wide as it is high.
        const SECONDS: f64 = 8.0;
        let (width, height) = picture.size()?;
        let dots = picture.dots(Shape::Whole, WIDE, ROWS)?;
        let grey =
            |[red, green, blue]: Dot| (f32::from(red) * 0.299 + f32::from(green) * 0.587 + f32::from(blue) * 0.114) / 255.0;
        let seconds = (SECONDS * f64::from(width) / f64::from(height)).clamp(2.0, LONGEST);
        hear(&Score { lines: Lines::of(1), dots: &dots, loud: &grey }, seconds, &raw.0, progress)?
    };
    let wave = Part::of(&folder.join("sound.wav"))?;
    let target = if to == Kind::Wav { output } else { &wave.0 };
    let mut samples = loud_enough(&raw.0, loudest)?;
    if is_picture && WHOLE.contains(&to) {
        let mut lows: Vec<u8> = samples.iter().map(|&sample| sample as u8).collect();
        if let Some(kept) = picture_for(path, from, grain::room(lows.len()), folder)? {
            grain::put(&mut lows, &kept);
            samples.iter_mut().zip(lows).for_each(|(sample, low)| *sample = *sample & !0xff | i16::from(low));
        }
    }
    write_wave(&samples, target)?;
    let mut made =
        if to == Kind::Wav { Made::default() } else { playing::convert(target, Kind::Wav, to, output, &|_| progress(0.99))? };
    made.losses.extend(losses);
    Ok(made)
}

/// Of the picture at `path`, what fits into so many bytes: itself, or as good a copy as there is room for.
fn picture_for(path: &Path, from: Kind, room: usize, folder: &Path) -> Result<Option<Kept>> {
    if fs::metadata(path)?.len() <= room as u64 {
        return Ok(Some(Kept { kind: from, is_copy: false, bytes: fs::read(path)? }));
    }
    let small = Part::of(&folder.join("small"))?;
    // A picture that does not get so small is only heard.
    let made = fit::convert(path, from, Kind::WebP, room as u64, &small.0, &|_| ControlFlow::Continue(()));
    if made.is_err() || fs::metadata(&small.0)?.len() > room as u64 {
        return Ok(None);
    }
    Ok(Some(Kept { kind: Kind::WebP, is_copy: true, bytes: fs::read(&small.0)? }))
}

/// Plain numbers as samples, the loudest nearly as loud as they can be.
fn loud_enough(raw: &Path, loudest: f32) -> Result<Vec<i16>> {
    const LOUD: f32 = 0.89;
    let scale = LOUD * f32::from(i16::MAX) / loudest.max(f32::MIN_POSITIVE);
    let raw = fs::read(raw)?;
    Ok(raw.as_chunks::<4>().0.iter().map(|&sample| (f32::from_le_bytes(sample) * scale).round() as i16).collect())
}

fn write_wave(samples: &[i16], output: &Path) -> Result<()> {
    let size = u32::try_from(samples.len() * 2).ok().filter(|size| *size < u32::MAX - 36).ok_or(Error::Broken)?;
    let mut file = BufWriter::new(File::create(output)?);
    for part in [&b"RIFF"[..], &(size + 36).to_le_bytes(), b"WAVEfmt ", &16_u32.to_le_bytes(), &[1, 0, 1, 0]] {
        file.write_all(part)?;
    }
    for part in [&RATE.to_le_bytes()[..], &(RATE * 2).to_le_bytes(), &[2, 0, 16, 0], b"data", &size.to_le_bytes()] {
        file.write_all(part)?;
    }
    for sample in samples {
        file.write_all(&sample.to_le_bytes())?;
    }
    Ok(file.flush()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_tell_how_loud_it_was() {
        for step in 0..=200 {
            let loud = step as f32 / 200.0;
            assert!((loud_of(light(colour(loud))) - loud).abs() < 0.004, "{loud}");
        }
        assert!(COLOURS.is_sorted_by(|(_, one), (_, other)| (0..3).all(|part| one[part] <= other[part])));
    }

    #[test]
    fn rows_lead_to_tones_and_back() {
        for rows in [ROWS, Lines::LOWEST - Lines::GAP] {
            for row in [0.0, 1.0, 200.0, (rows - 1) as f32] {
                assert!((row_of(tone_of(row, rows), rows) - row).abs() < 0.01);
            }
            assert!((tone_of((rows - 1) as f32, rows) - HIGHEST).abs() < 1.0);
        }
    }

    #[test]
    fn a_long_sound_has_a_line_for_every_minute() {
        let shape = |seconds: f64| {
            let Lines { count, rows, high, .. } = Lines::of(hundredths_of(seconds));
            (count, rows, high)
        };
        assert_eq!(shape(60.0), (1, ROWS, HIGH));
        assert_eq!(shape(60.01), (2, 528, HIGH));
        assert_eq!(shape(240.0), (4, 260, HIGH));
        assert_eq!(shape(600.0), (10, 260, 2688));
        assert_eq!(shape(36_000.0), (61, 260, 16_356));
        for count in 1..=61 {
            let lines = Lines::of(count * 6000);
            assert!(lines.place(lines.columns() - 1, 0) < (lines.high - NOTE) * WIDE);
            assert_eq!(lines.place(0, lines.rows - 1), 0);
        }
    }

    #[test]
    fn the_length_is_read_again_and_not_in_other_pictures() {
        for hundredths in [1, 100, 21_537, 3_600_000] {
            let mut dots = vec![GROUND; WIDE * HIGH];
            write_note(&mut dots, hundredths);
            assert_eq!(read_note(&dots), Some(hundredths));
            // As a program would leave it that made it brighter and rougher.
            for (at, dot) in dots.iter_mut().enumerate() {
                *dot = dot.map(|part| part + 20 + (at * 7 % 11) as u8);
            }
            assert_eq!(read_note(&dots), Some(hundredths));
        }
        for picture in [vec![GROUND; WIDE * HIGH], vec![[255; 3]; WIDE * HIGH]] {
            assert_eq!(read_note(&picture), None);
        }
    }
}
