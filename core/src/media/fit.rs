//! Makes a file fit a number of bytes: never more, and as close as it gets.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::form::{Area, Cut, Rules};
use crate::kind::{Family, Kind};
use crate::pdf;

use super::budget::{self, Clip, Plan, TooLong};
use super::ffmpeg::{self, Input, Progress, Source, Stream, Stretch};
use super::picture::{self, Picture, Shape, Take};
use super::playing::{self, Moving};
use super::screen::Screen;
use super::{Made, few, film, labels, standing};

/// What a file becomes when only its size is told.
pub fn usual(from: Kind) -> Option<Kind> {
    match from {
        Kind::Pdf
        | Kind::Jpeg
        | Kind::Png
        | Kind::WebP
        | Kind::Avif
        | Kind::Gif
        | Kind::Mp3
        | Kind::M4a
        | Kind::Aac
        | Kind::Ogg => Some(from),
        _ => [Kind::Jpeg, Kind::Mp4, Kind::Mp3].into_iter().find(|&to| can(from, to) && to.family() == from.family()),
    }
}

pub fn can(from: Kind, to: Kind) -> bool {
    match to {
        Kind::Pdf => from == to || picture::can(from, to),
        Kind::Jpeg | Kind::Png | Kind::WebP | Kind::Avif => from == to || picture::can(from, to) || film::can(from, to),
        Kind::Gif => from == to || picture::can(from, to) || playing::can(from, to),
        Kind::Mp4 | Kind::Mov | Kind::Mkv | Kind::WebM | Kind::Avi => from.family() == Family::Video || standing::can(from, to),
        Kind::Mp3 | Kind::M4a | Kind::Aac | Kind::Ogg => from == to || playing::can(from, to),
        _ => false,
    }
}

/// What each file may weigh when all of them together may weigh `all`. Small files stay whole; a large one gets a
/// share that grows with the root of its size, so that a long video is not crushed and a photo beside it is not either.
pub fn shares(all: u64, sizes: &[u64]) -> Vec<u64> {
    const STEPS: usize = 60;
    let share = |weight: f64| sizes.iter().map(move |&size| (size as f64).min(weight * (size as f64).sqrt()));
    if sizes.iter().sum::<u64>() <= all {
        return sizes.to_vec();
    }
    let (mut low, mut high) = (0.0, sizes.iter().max().map_or(0.0, |&size| (size as f64).sqrt()));
    for _ in 0..STEPS {
        let middle = (low + high) / 2.0;
        if share(middle).sum::<f64>() <= all as f64 { low = middle } else { high = middle }
    }
    share(low).map(|bytes| bytes as u64).collect()
}

pub fn convert<'a>(
    stretch: impl Into<Stretch<'a>>,
    from: Kind,
    to: Kind,
    limit: u64,
    output: &Path,
    progress: Progress,
) -> Result<Made> {
    let stretch @ Stretch { path, span, .. } = stretch.into();
    let small = fs::metadata(path)?.len() as f64 * share_of(stretch)? <= limit as f64;
    if small && from == to && span.is_none() && stretch.sound.is_none() {
        // Not `fs::copy`, which wants the output for itself alone.
        io::copy(&mut File::open(path)?, &mut File::create(output)?)?;
        return Ok(Made::default());
    }
    if to == Kind::Pdf {
        return document(path, from, limit, output, progress);
    }
    if to == Kind::Gif && from.family() == Family::Video {
        return moving(stretch, limit, output, progress);
    }
    if to.family() == Family::Picture {
        return photo(path, from, to, limit, output, progress);
    }
    if standing::can(from, to) {
        return standing::convert(stretch, to, None, Some(limit), output, progress);
    }
    if small {
        let made = playing::convert(stretch, from, to, output, progress)?;
        if fs::metadata(output)?.len() <= limit {
            return Ok(made);
        }
    }
    match to.family() {
        Family::Video => video(stretch, to, limit, output, progress),
        _ => sound(stretch, to, limit, output, progress),
    }
}

/// How much of the file lies in this part of it, from 0 to 1.
pub fn share_of(stretch: Stretch) -> Result<f64> {
    let Some((_, length)) = stretch.span else { return Ok(1.0) };
    Ok(ffmpeg::probe(&Input::whole(stretch.path))?.seconds().map_or(1.0, |all| (length / all).min(1.0)))
}

fn document(path: &Path, from: Kind, limit: u64, output: &Path, progress: Progress) -> Result<Made> {
    let folder = Folder::beside(output)?;
    let whole = folder.0.join("whole");
    let mut made = Made::default();
    if from != Kind::Pdf {
        made = picture::convert(path, from, Kind::Pdf, &whole, progress)?;
    }
    let source = pdf::Source::open(fs::read(if from == Kind::Pdf { path } else { &whole })?)?;
    let mut out = BufWriter::new(File::create(output)?);
    made.losses.extend(pdf::thin(&source, limit, &mut out, progress)?);
    out.flush()?;
    Ok(made)
}

const ROUNDS: usize = 6;
/// What a smaller picture aims at, since it takes more bytes for each dot.
const ROOM: f64 = 0.92;

/// First the quality goes down as far as nobody minds, then the picture gets smaller.
fn photo(path: &Path, from: Kind, to: Kind, limit: u64, output: &Path, progress: Progress) -> Result<Made> {
    let mut picture = Picture::open(path, from, to)?;
    picture.drop_notes_over(limit / 20);
    let qualities = picture::qualities(to);
    if to == Kind::Gif {
        return match best(&picture, qualities, Shape::Whole, limit, output, progress)? {
            Err(bytes) => smaller(&picture, &qualities[1..], share(limit, bytes) * ROOM, limit, output, progress),
            Ok(made) => Ok(made),
        };
    }
    if to != Kind::Png || picture.moves() {
        return in_steps(&picture, to, limit, output, progress);
    }
    let (all, few) = qualities.split_at(1);
    let bytes = match best(&picture, all, Shape::Whole, limit, output, progress)? {
        Ok(made) => return Ok(made),
        Err(bytes) => bytes,
    };
    // Photos look best with fewer dots, drawings with fewer colours. What is nearest to the picture stays.
    let folder = Folder::beside(output)?;
    let mut nearest = Nearest::of(path, from)?;
    let tried = folder.0.join("few");
    let made = picture.write(Take { quality: few[0], shape: Shape::Whole }, &tried, progress)?;
    let few_bytes = fs::metadata(&tried)?.len();
    let off = nearest.far(&tried, to)?;
    // Each with how far from the picture it is at least.
    let mut ways = vec![(nearest.far_through(share(limit, bytes))?, Way::Smaller)];
    if few_bytes <= limit {
        nearest.best = Some((off, tried, made));
    } else {
        nearest.least = few_bytes;
        ways.push((off, Way::Fewer));
        ways.push((off.max(nearest.far_through(share(limit, few_bytes))?), Way::SmallerAndFewer));
    }
    ways.sort_by(|(one, _), (other, _)| one.total_cmp(other));
    for (at_least, way) in ways {
        if nearest.best.as_ref().is_some_and(|&(far, ..)| far <= at_least) {
            break;
        }
        let tried = folder.0.join(format!("{way:?}"));
        let made = match way {
            Way::Smaller => smaller(&picture, all, share(limit, bytes) * ROOM, limit, &tried, progress),
            Way::Fewer => best(&picture, &few[1..], Shape::Whole, limit, &tried, progress)?.map_err(Error::TooSmall),
            Way::SmallerAndFewer => smaller(&picture, &few[..1], share(limit, few_bytes) * ROOM, limit, &tried, progress),
        };
        match made {
            Err(Error::TooSmall(bytes)) => nearest.least = nearest.least.min(bytes),
            made => nearest.take(made?, tried, to)?,
        }
    }
    let (_, tried, made) = nearest.best.ok_or(Error::TooSmall(nearest.least))?;
    fs::copy(tried, output)?;
    Ok(made)
}

/// First the quality goes down, then the size.
pub fn in_steps(picture: &Picture, to: Kind, limit: u64, output: &Path, progress: Progress) -> Result<Made> {
    let qualities = picture::qualities(to);
    let qualities = if to == Kind::Png { &qualities[..1] } else { qualities };
    smaller(picture, qualities, 1.0, limit, output, progress)
}

#[derive(Debug)]
enum Way {
    Smaller,
    Fewer,
    SmallerAndFewer,
}

/// A video as a GIF. What nobody sees goes first, then it gets smaller: that costs the least of how it looks for each byte.
fn moving(stretch: Stretch, limit: u64, output: &Path, progress: Progress) -> Result<Made> {
    const TRIES: usize = 8;
    /// Below this fewer pictures a second look better than still smaller ones.
    const SMALL: u32 = 64;
    /// A larger one takes fewer bytes for each dot, so on the way up hardly any room has to be left.
    const UP: f64 = 0.99;
    const FEWER: u32 = 8;
    const LEAST: u32 = 32;
    let mut input = Input::of(stretch);
    let source = ffmpeg::probe(&input)?;
    let usual = Moving { most: limit, ..Moving::default() };
    let stream = source.video().ok_or(Error::Lacks("video"))?;
    let widest = usual.widest.min(stream.width);
    let cube = Screen::of(stream).cube_of_all(stretch, &source)?;
    input.cube = cube.as_deref();
    let folder = Folder::beside(output)?;
    let mut begun = 0.0;
    let mut attempt = |how: Moving| -> Result<std::result::Result<Made, u64>> {
        let tried = folder.0.join("gif");
        // Each takes half of what is left of the way.
        let rest = (1.0 - begun) / 2.0;
        let made = playing::moving_picture(&input, &source, how, &tried, &|done| progress(begun + rest * done));
        begun += rest;
        let made = match made {
            Err(Error::TooSmall(bytes)) => return Ok(Err(bytes)),
            made => made?,
        };
        let bytes = fs::metadata(&tried)?.len();
        if bytes > limit {
            return Ok(Err(bytes));
        }
        fs::rename(&tried, output)?;
        Ok(Ok(made))
    };

    let mut how = usual;
    if let Ok(made) = attempt(how)? {
        return Ok(made);
    }
    how.loss.unseen = 3;
    let mut bytes = match attempt(how)? {
        Ok(made) => return Ok(made),
        Err(bytes) => bytes,
    };
    let (mut best, mut least) = (None::<(Moving, Made)>, bytes);
    // The smallest that did not fit, with as many pictures a second.
    let mut missed = u32::MAX;
    how.widest = widest;
    how.loss.is_tight = true;
    for tried in 0..TRIES {
        let before = how;
        if let Some((fits, _)) = &best {
            how.widest = (f64::from(fits.widest) * share(limit, bytes) * UP) as u32;
            if how.widest >= missed {
                how.widest = (fits.widest + missed) / 2;
            }
            if how.widest <= fits.widest + fits.widest / 32 {
                break;
            }
        } else {
            // Each miss says that the bytes fall more slowly than the dots.
            how.widest = (f64::from(how.widest) * share(limit, bytes) * ROOM.powi(tried as i32 + 1)) as u32;
            if how.widest < SMALL && how.each_second > FEWER {
                how = Moving { each_second: FEWER, widest: how.widest * 4 / 3, ..how };
                missed = u32::MAX;
            }
            how.widest = if tried + 1 < TRIES { how.widest.max(LEAST) } else { LEAST };
            if (how.widest, how.each_second) == (before.widest, before.each_second) {
                break;
            }
        }
        match attempt(how)? {
            Ok(made) => {
                bytes = fs::metadata(output)?.len();
                best = Some((how, made));
            }
            Err(more) => {
                missed = how.widest;
                if best.is_none() {
                    bytes = more;
                    least = least.min(more);
                }
            }
        }
    }
    let (_, mut made) = best.ok_or(Error::TooSmall(least))?;
    let (width, height) = size(output)?;
    made.losses.push(format!("the picture is smaller now: {width} x {height} dots"));
    Ok(made)
}

/// Which of several results looks most like the picture, all of them shown as large as it, or as so many dots.
struct Nearest<'a> {
    picture: Picture<'a>,
    size: (usize, usize),
    dots: Vec<[u8; 3]>,
    best: Option<(f32, PathBuf, Made)>,
    /// What the smallest of those took that did not fit.
    least: u64,
}

impl<'a> Nearest<'a> {
    fn of(path: &'a Path, from: Kind) -> Result<Self> {
        const MOST: f64 = 24e6;
        // As for a BMP: what is clear counts as black.
        let picture = Picture::open(path, from, Kind::Bmp)?;
        let (width, height) = picture.size()?;
        let share = (MOST / (f64::from(width) * f64::from(height))).sqrt().min(1.0);
        let [width, height] = [width, height].map(|side| (f64::from(side) * share).ceil() as usize);
        let dots = picture.dots(Shape::Whole, width, height)?;
        Ok(Self { picture, size: (width, height), dots, best: None, least: u64::MAX })
    }

    fn far(&self, tried: &Path, to: Kind) -> Result<f32> {
        let tried = Picture::open(tried, to, Kind::Bmp)?;
        Ok(few::apart(&self.dots, &tried.dots(Shape::Whole, self.size.0, self.size.1)?, self.size.0))
    }

    /// What is lost by getting smaller alone.
    fn far_through(&self, scale: f64) -> Result<f32> {
        Ok(few::apart(&self.dots, &self.picture.dots(Shape::Smaller(scale), self.size.0, self.size.1)?, self.size.0))
    }

    fn take(&mut self, made: Made, tried: PathBuf, to: Kind) -> Result<()> {
        let far = self.far(&tried, to)?;
        if self.best.as_ref().is_none_or(|(before, ..)| far < *before) {
            self.best = Some((far, tried, made));
        }
        Ok(())
    }
}

/// How large a picture may be in each way that took so many bytes, if each dot went on taking the same.
fn share(limit: u64, bytes: u64) -> f64 {
    (limit as f64 / bytes as f64).sqrt()
}

/// With several qualities they fill what room there is, with only one the size does.
fn smaller(picture: &Picture, qualities: &[u32], mut scale: f64, limit: u64, output: &Path, progress: Progress) -> Result<Made> {
    const FULL: f64 = 0.96;
    let mut least = u64::MAX;
    let write = |scale: f64, output: &Path| {
        let shape = if scale < 1.0 { Shape::Smaller(scale) } else { Shape::Whole };
        best(picture, qualities, shape, limit, output, progress)
    };
    for _ in 0..ROUNDS {
        match write(scale, output)? {
            Ok(mut made) => {
                let bytes = fs::metadata(output)?.len();
                if qualities.len() == 1 && scale < 1.0 && (bytes as f64) < limit as f64 * FULL {
                    let larger = output.with_added_extension("larger");
                    if let Ok(better) = write((scale * share(limit, bytes) * FULL.sqrt()).min(1.0), &larger)? {
                        fs::rename(&larger, output)?;
                        made = better;
                    } else {
                        fs::remove_file(&larger)?;
                    }
                }
                let ((width, height), whole) = (size(output)?, picture.size()?);
                if (width, height) != whole {
                    made.losses.push(format!("the picture is smaller now: {width} x {height} dots"));
                }
                return Ok(made);
            }
            Err(bytes) => least = bytes,
        }
        scale *= share(limit, least) * ROOM;
    }
    Err(Error::TooSmall(least))
}

/// The kind a form gets when nobody says which. Of a photo a JPG is always the lightest.
pub fn for_a_form(from: Kind, wanted: Option<Kind>, rules: &Rules) -> Option<Kind> {
    let takes = |kind: Kind| rules.kinds.is_empty() || rules.kinds.contains(&kind);
    let usual = [Kind::Jpeg, Kind::Png];
    let mut kinds = wanted.as_ref().map_or(&usual[..], std::slice::from_ref).iter().copied();
    kinds.find(|&kind| takes(kind) && picture::can_resize(from, kind))
}

/// Writes a picture that keeps every rule of a form, or none at all. Of the photo `area` is used, or what the rules leave of it.
pub fn form(
    path: &Path,
    (from, to): (Kind, Kind),
    (rules, area): (&Rules, Option<Area>),
    output: &Path,
    progress: Progress,
) -> Result<Made> {
    let mut picture = Picture::open(path, from, to)?;
    if let Some(area) = area {
        picture.keep(area)?;
    }
    if !rules.keeps_notes {
        picture.ready_for_a_form(rules.dots_an_inch);
    }
    let whole = picture.size()?;
    let limit = rules.bytes.most.unwrap_or(u64::MAX);
    let qualities = [picture::qualities(to), picture::rougher(to)].concat();
    let mut smaller = 1.0;
    let mut cut = rules.cut(whole, smaller);
    let mut least = u64::MAX;
    for _ in 0..ROUNDS {
        match best(&picture, &qualities, Shape::Cut(cut), limit, output, progress)? {
            Ok(mut made) => {
                if let Some(filled) = rules.bytes.least.and_then(|least| labels::filled(to, &fs::read(output).ok()?, least)) {
                    fs::write(output, filled)?;
                }
                let answers = rules.answers(size(output)?, fs::metadata(output)?.len(), Kind::of(output)?);
                if let Some((rule, _)) = answers.into_iter().find(|(_, kept)| !kept) {
                    return Err(Error::FormUnmet(rule));
                }
                made.losses.extend(changes(whole, cut));
                return Ok(made);
            }
            Err(bytes) => least = bytes,
        }
        smaller = f64::from(cut.scaled.0) / f64::from(whole.0) * share(limit, least) * ROOM;
        let next = rules.cut(whole, smaller);
        if next == cut {
            break;
        }
        cut = next;
    }
    Err(Error::TooSmall(least))
}

fn changes((width, height): (u32, u32), Cut { scaled, kept }: Cut) -> Vec<String> {
    /// What only rounding takes away is not told.
    const TOLD: u32 = 100;
    let mut losses = Vec::new();
    if (scaled.0 - kept.0) * TOLD > scaled.0 {
        losses.push(format!("{} % of its width was cut off, half on each side", percent(scaled.0 - kept.0, scaled.0)));
    }
    if (scaled.1 - kept.1) * TOLD > scaled.1 {
        losses.push(format!("{} % of its height was cut off, most of it below", percent(scaled.1 - kept.1, scaled.1)));
    }
    if scaled.0 > width || scaled.1 > height {
        losses.push(format!("it was enlarged and can look soft: it had {width} x {height} dots"));
    }
    losses
}

fn percent(part: u32, whole: u32) -> f64 {
    (f64::from(part) / f64::from(whole) * 100.0).ceil()
}

/// Writes the first of the qualities, best first, that stays within `limit`; or tells what the poorest one weighs.
fn best(
    picture: &Picture,
    qualities: &[u32],
    shape: Shape,
    limit: u64,
    output: &Path,
    progress: Progress,
) -> Result<std::result::Result<Made, u64>> {
    let write = |place: usize| -> Result<(Made, u64)> {
        let made = picture.write(Take { quality: qualities[place], shape }, output, progress)?;
        Ok((made, fs::metadata(output)?.len()))
    };
    let (mut made, bytes) = write(0)?;
    if bytes <= limit {
        return Ok(Ok(made));
    }
    let (mut good, mut poor) = (1, qualities.len() - 1);
    if poor == 0 {
        return Ok(Err(bytes));
    }
    let bytes;
    (made, bytes) = write(poor)?;
    if bytes > limit {
        return Ok(Err(bytes));
    }
    let mut kept = None;
    while good < poor {
        let middle = (good + poor) / 2;
        if kept.is_none() {
            kept = Some(fs::read(output)?);
        }
        let (next, bytes) = write(middle)?;
        if bytes <= limit {
            (made, poor, kept) = (next, middle, None);
        } else {
            good = middle + 1;
        }
    }
    // The last try was too large, so the one before it takes its place again.
    if let Some(kept) = kept {
        fs::write(output, kept)?;
    }
    Ok(Ok(made))
}

/// Width and height of a finished picture.
pub fn size(file: &Path) -> Result<(u32, u32)> {
    let source = ffmpeg::probe(&Input::whole(file))?;
    source.video().map(|stream| (stream.width, stream.height)).ok_or(Error::Broken)
}

pub const AIM: f64 = 0.99;

fn video(stretch: Stretch, to: Kind, limit: u64, output: &Path, progress: Progress) -> Result<Made> {
    const CLOSE: f64 = 0.97;
    const THIRSTIEST: f64 = 12.0;
    const PIECE: f64 = 60.0;
    /// Where on the way each try begins and ends. Most need one, few need three.
    const WAY: [(f32, f32); 3] = [(0.0, 0.8), (0.8, 0.95), (0.95, 1.0)];
    /// The writers of a WebM and an AVI follow what they are told only roughly, but need to look at the video only once.
    const LONG_WAY: [(f32, f32); 5] = [(0.0, 0.5), (0.5, 0.65), (0.65, 0.8), (0.8, 0.9), (0.9, 1.0)];
    let mut input = Input::of(stretch);
    let source = ffmpeg::probe(&input)?;
    let stream = source.video().ok_or(Error::Lacks("video"))?;
    let screen = Screen::of_a_player(stream);
    let cube = screen.cube_of_all(stretch, &source)?;
    input.cube = cube.as_deref();
    let clip = clip(&source, stream).ok_or(Error::Lacks("length"))?;
    let folder = Folder::beside(output)?;
    let hardness = hardness(stretch, stream, &clip, &folder.0.join("sample"))?;
    let titles = Titles::of(stretch, &source, to, limit, &folder.0)?;
    let aim = ((limit as f64 * AIM) as u64).saturating_sub(titles.bytes);
    let mut thirst = thirst(to);
    // An AVI at its poorest, or how large it would be, told by a piece of this many seconds.
    let poorest = |plan: &Plan, seconds: f64| {
        let span = (seconds < clip.seconds).then(|| stretch.piece(((clip.seconds - seconds) / 2.0, seconds))).or(stretch.span);
        let words = passes(&source, &screen, (&clip, plan), &titles, to, &folder.0.join("pass"), POOREST);
        let input = Input { span, cube: cube.as_deref(), ..Input::of(stretch) };
        let result = folder.0.join("poorest");
        let complaint = ffmpeg::run(&input, &words, Some(&result), None, &|_| progress(0.5))?;
        let share = (clip.seconds / seconds).max(1.0);
        Ok::<_, Error>(((fs::metadata(&result)?.len() as f64 * share) as u64, complaint))
    };
    let planned = |thirst| match budget::plan(&clip, aim, Some(hardness), thirst) {
        Ok(plan) => Ok(plan),
        Err(TooLong { least }) if to != Kind::Avi => Err(Error::TooSmall(least + titles.bytes)),
        // Its writer can need more than that; how much more depends on the pictures.
        Err(TooLong { least }) => {
            let smallest = budget::plan(&clip, least + least / 10, Some(hardness), f64::INFINITY);
            let bytes = smallest.map_or(Ok(0), |plan| poorest(&plan, PIECE).map(|(bytes, _)| bytes))?;
            Err(Error::TooSmall(least.max(bytes + bytes / if clip.seconds > PIECE { 5 } else { 50 })))
        }
    };
    let mut plan = planned(thirst)?;
    let mut best: Option<(u64, Plan, Option<String>)> = None;
    let kept = folder.0.join("best");
    let is_rough = matches!(to, Kind::WebM | Kind::Avi);
    let mut sizes = Vec::new();
    let mut looked = None;
    'tries: for &(start, end) in if is_rough { &LONG_WAY[..] } else { &WAY[..] } {
        let tried = folder.0.join("try");
        let mut twice = |plan: &Plan| {
            let shown = Some((plan.width, plan.height, plan.rate));
            let has_looked = is_rough && looked == shown;
            looked = shown;
            let mut complaint = None;
            for pass in if has_looked { 2..=2 } else { 1..=2 } {
                let words = passes(&source, &screen, (&clip, plan), &titles, to, &folder.0.join("pass"), pass);
                let half = (end - start) / 2.0;
                let begun = start + half * (pass - 1) as f32;
                let result = (pass == 2).then_some(tried.as_path());
                complaint = ffmpeg::run(&input, &words, result, Some(clip.seconds), &|done| progress(begun + half * done))?;
            }
            Ok(complaint)
        };
        let complaint = loop {
            match twice(&plan) {
                // The writer of an AVI gives up where the bits do not do for so many dots at its poorest.
                Err(Error::Damaged(_)) if to == Kind::Avi => {
                    let before = plan;
                    while plan == before && thirst.is_finite() {
                        thirst = if thirst < THIRSTIEST { thirst * 1.2 } else { f64::INFINITY };
                        plan = planned(thirst)?;
                    }
                    if plan == before {
                        break 'tries;
                    }
                }
                done => break done?,
            }
        };
        let bytes = fs::metadata(&tried)?.len();
        if bytes <= limit && best.as_ref().is_none_or(|(most, ..)| bytes > *most) {
            fs::rename(&tried, &kept)?;
            best = Some((bytes, plan, complaint));
        }
        if bytes <= limit && bytes as f64 >= limit as f64 * CLOSE {
            break;
        }
        let bytes = bytes.saturating_sub(titles.bytes);
        sizes.push((plan.video_kbps, bytes));
        plan = if is_rough { plan.between(clip.seconds, &sizes, aim) } else { plan.corrected(clip.seconds, bytes, aim) };
    }
    if best.is_none() && to == Kind::Avi {
        // It gives up while its poorest pictures still have room.
        let (bytes, complaint) = poorest(&plan, clip.seconds)?;
        if bytes > limit {
            return Err(Error::TooSmall(bytes + bytes / 50));
        }
        fs::rename(folder.0.join("poorest"), &kept)?;
        best = Some((bytes, plan, complaint));
    }
    let (_, plan, complaint) = best.ok_or(Error::TooSmall(limit + limit / 10))?;
    fs::rename(&kept, output)?;
    Ok(Made { losses: given_up(&source, &screen, (&clip, &plan), &titles), complaint, ..Made::default() })
}

/// The subtitles that go along where a video has to fit.
struct Titles {
    kept: Vec<playing::Kept>,
    /// What they take of the file.
    bytes: u64,
}

impl Titles {
    /// Those that such a file can hold and that take little of the room, the first ones first.
    fn of(stretch: Stretch, source: &Source, to: Kind, limit: u64, folder: &Path) -> Result<Self> {
        const SHARE: f64 = 0.05;
        let mut made = Self { kept: Vec::new(), bytes: 0 };
        let (all, _) = playing::titles(source, to);
        if all.is_empty() {
            return Ok(made);
        }
        let (whole, one) = (folder.join("titles"), folder.join("title"));
        let shape = playing::shape(to).unwrap_or_default();
        let run = |input: &Input, words: &str, output: &Path| {
            let words: Vec<_> = words.split_whitespace().collect();
            ffmpeg::run(input, &words, Some(output), None, &|_| ControlFlow::Continue(()))
        };
        // They are read out of the video once, and weighed on their own then.
        run(&Input::of(stretch), &format!("{} {shape}", playing::with_titles(&all)), &whole)?;
        for (place, title) in all.into_iter().enumerate() {
            // One without a word in this part is no file.
            let Ok(_) = run(&Input::whole(&whole), &format!("-map 0:{place} -c copy {shape}"), &one) else { continue };
            let bytes = fs::metadata(&one)?.len();
            if (made.bytes + bytes) as f64 <= limit as f64 * SHARE {
                made.bytes += bytes;
                made.kept.push(title);
            }
        }
        Ok(made)
    }
}

fn clip(source: &Source, stream: &Stream) -> Option<Clip> {
    let seconds = source.seconds().filter(|&seconds| seconds > 0.0)?;
    let (width, height) = stream.upright();
    let sounds = source.sounds().count() as u32;
    let moments = if stream.is_woven() { 2.0 } else { 1.0 };
    (width > 0 && height > 0).then_some(Clip { seconds, width, height, rate: stream.rate()? * moments, sounds })
}

/// How many bits a good copy takes for each dot of each picture, from a few short pieces.
fn hardness(stretch: Stretch, stream: &Stream, clip: &Clip, sample: &Path) -> Result<f64> {
    const PIECE: f64 = 2.0;
    const PLACES: [f64; 3] = [0.2, 0.5, 0.8];
    let whole = vec![(0.0, clip.seconds)];
    let pieces = PLACES.iter().map(|place| (clip.seconds * place - PIECE / 2.0, PIECE)).collect();
    let pieces: Vec<_> = if clip.seconds < PIECE * PLACES.len() as f64 { whole } else { pieces };
    let (mut bits, mut seconds) = (0.0, 0.0);
    for piece in pieces {
        let input = Input { span: Some(stretch.piece(piece)), ..Input::of(stretch) };
        let words = format!("-map 0:{} -an -c:v libx264 -preset veryfast -crf 23 -pix_fmt yuv420p -f mp4", stream.index);
        let words: Vec<_> = words.split(' ').collect();
        ffmpeg::run(&input, &words, Some(sample), None, &|_| ControlFlow::Continue(()))?;
        bits += fs::metadata(sample)?.len() as f64 * 8.0;
        seconds += piece.1;
    }
    Ok(bits / (f64::from(clip.width) * f64::from(clip.height) * clip.rate * seconds))
}

/// How many bits the pictures of this kind take for each that H.264 takes, before a smaller size looks better. Measured with
/// VMAF at every size: VP9 keeps a large picture whole with very few, and MPEG-4 is best at the largest size that it can write.
fn thirst(kind: Kind) -> f64 {
    match kind {
        Kind::WebM => 0.3,
        Kind::Avi => 0.9,
        _ => 1.0,
    }
}

/// How the pictures and the sound are written in two passes.
fn writers(kind: Kind) -> (&'static str, &'static str) {
    match kind {
        Kind::WebM => (
            "libvpx-vp9 -deadline good -cpu-used 1 -row-mt 1 -auto-alt-ref 1 -lag-in-frames 25 -g 240",
            "libopus -af aformat=channel_layouts=stereo|mono",
        ),
        Kind::Avi => ("mpeg4 -mbd rd -trellis 2 -cmp 2 -subcmp 2 -bf 2 -g 300", "libmp3lame"),
        _ => ("libx264 -preset slow", playing::AAC),
    }
}

/// In place of the two passes: one with the fewest bits that MPEG-4 can take.
const POOREST: u32 = 0;

/// What FFmpeg is told for one of the two passes: the first only looks, the second writes.
fn passes(
    source: &Source,
    screen: &Screen,
    (clip, plan): (&Clip, &Plan),
    titles: &Titles,
    to: Kind,
    log: &Path,
    pass: u32,
) -> Vec<OsString> {
    let mut filter = format!(",scale={}:{}", plan.width, plan.height);
    if plan.rate != clip.rate {
        filter += &format!(",fps={}", plan.rate);
    }
    filter += &screen.marks(to);
    let mut words: Vec<_> = screen.words(&filter).into_iter().map(OsString::from).collect();
    words.extend(["-passlogfile".into(), log.into()]);
    let mut say = |text: &str| words.extend(text.split_whitespace().map(OsString::from));
    let (writer, of_sound) = writers(to);
    let bits = if pass == POOREST { "-q:v 31".into() } else { format!("-b:v {}k -pass {pass}", plan.video_kbps) };
    say(&format!("-c:v {writer} {bits} -pix_fmt yuv420p"));
    if plan.steady {
        say(&format!("-maxrate {}k -bufsize {}k", plan.video_kbps * 3 / 2, plan.video_kbps * 3));
    }
    if pass != 1 {
        if plan.sounds > 0 {
            say(&format!("-c:a {of_sound} -b:a {}k", plan.sound_kbps));
        }
        for (place, sound) in source.sounds().take(plan.sounds as usize).enumerate() {
            say(&format!("-map 0:{} -ac:a:{place} {}", sound.index, plan.channels.min(sound.channels.max(1))));
        }
        say(&playing::with_titles(&titles.kept));
        say(playing::ALL_TAGS);
        say(playing::shape(to).unwrap_or_default());
        if to == Kind::Mp4 {
            say(playing::PLAYS_AT_ONCE);
        }
    }
    words
}

fn given_up(source: &Source, screen: &Screen, (clip, plan): (&Clip, &Plan), titles: &Titles) -> Vec<String> {
    let mut losses = Vec::new();
    if plan.width.abs_diff(clip.width) > 1 || plan.height.abs_diff(clip.height) > 1 {
        losses.push(format!("the video is {} x {} now, it was {} x {}", plan.width, plan.height, clip.width, clip.height));
    }
    if plan.rate != clip.rate {
        losses.push(format!("it shows {:.0} pictures a second, it had {:.0}", plan.rate, clip.rate));
    }
    if source.sounds().take(plan.sounds as usize).any(|sound| sound.channels > plan.channels) {
        losses.push(if plan.channels == 1 { "its sound is mono now".into() } else { "its sound is stereo now".into() });
    }
    match clip.sounds > plan.sounds {
        true if plan.sounds == 1 => losses.push(playing::ONE_SOUND.into()),
        true => losses.push(playing::FEWER_SOUNDS.into()),
        false => {}
    }
    match source.subtitles().count() > titles.kept.len() {
        true if titles.kept.is_empty() => losses.push(playing::NO_SUBTITLES.into()),
        true => losses.push(playing::FEWER_SUBTITLES.into()),
        false => {}
    }
    if screen.is_bright() {
        losses.push(playing::NOT_BRIGHT.into());
    }
    losses
}

/// How many thousand bits a second a sound can have, the best first.
pub const RATES: [u32; 11] = [192, 160, 128, 112, 96, 80, 64, 56, 48, 40, 32];
/// What a file takes beside its sound.
pub const WRAPPING: f64 = 4096.0;

/// How many channels a sound keeps with so many thousand bits a second.
fn channels_at(stream: &Stream, rate: u32) -> u32 {
    /// Below this, one good channel beats two poor ones.
    const STEREO: u32 = 64;
    if rate < STEREO { 1 } else { 2 }.min(stream.channels.max(1))
}

/// What FFmpeg is told of the sound of a video with so many thousand bits a second.
pub fn sound_at(stream: &Stream, rate: u32, to: Kind) -> String {
    format!("-map 0:{} -c:a {} -b:a {rate}k -ac {}", stream.index, writers(to).1, channels_at(stream, rate))
}

/// What a sound has given up.
pub fn lost_at(stream: &Stream, rate: u32) -> Vec<String> {
    /// From here down people begin to hear it.
    const HEARD: u32 = 128;
    let mut losses = Vec::new();
    if rate < HEARD {
        losses.push(format!("its sound has {rate} thousand bits a second now"));
    }
    let channels = channels_at(stream, rate);
    if channels < stream.channels {
        losses.push(if channels == 1 { "its sound is mono now".into() } else { "its sound is stereo now".into() });
    }
    losses
}

fn sound(stretch: Stretch, to: Kind, limit: u64, output: &Path, progress: Progress) -> Result<Made> {
    let input = Input::of(stretch);
    let source = ffmpeg::probe(&input)?;
    let stream = source.sounds().next().ok_or(Error::Lacks("sound"))?;
    let seconds = source.seconds().filter(|&seconds| seconds > 0.0).ok_or(Error::Lacks("length"))?;
    let needed = |rate: u32| f64::from(rate) * 1000.0 * seconds / 8.0 + WRAPPING;
    let rates = RATES.into_iter().filter(|&rate| needed(rate) <= limit as f64 * AIM);
    // The cover is the first to go: it can weigh more than the whole song may.
    for (rate, with_cover) in rates.flat_map(|rate| [(rate, true), (rate, false)]) {
        if with_cover && source.cover().is_none() {
            continue;
        }
        let settings = format!("-b:a {rate}k -ac {}", channels_at(stream, rate));
        let mut recipe = playing::only_sound(&source, to, Some(&settings), with_cover)?;
        recipe.say(playing::shape(to).unwrap_or_default());
        if to == Kind::M4a {
            recipe.say(playing::PLAYS_AT_ONCE);
        }
        let complaint = ffmpeg::run(&input, &recipe.words, Some(output), Some(seconds), progress)?;
        if fs::metadata(output)?.len() > limit {
            continue;
        }
        let mut losses = recipe.losses;
        losses.extend(lost_at(stream, rate));
        return Ok(Made { losses, complaint, ..Made::default() });
    }
    Err(Error::TooSmall((needed(RATES[RATES.len() - 1]) / AIM) as u64 + 1))
}

/// A folder for tries on the disk of the result, gone with the last of them.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn beside(output: &Path) -> Result<Self> {
        let folder = Self(output.with_added_extension("tries"));
        fs::create_dir_all(&folder.0)?;
        Ok(folder)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1_000_000;

    #[test]
    fn files_that_fit_together_stay_whole() {
        assert_eq!(shares(20 * MB, &[5 * MB, 15 * MB]), [5 * MB, 15 * MB]);
        assert_eq!(shares(MB, &[]), [0; 0]);
    }

    #[test]
    fn the_shares_never_add_up_to_more_and_use_nearly_all() {
        for sizes in [vec![100 * MB, 1000 * MB], vec![MB, 5 * MB, 1000 * MB], vec![1, 1, 50 * MB], vec![0, 40 * MB]] {
            let given = shares(20 * MB, &sizes);
            let all: u64 = given.iter().sum();
            assert!(all <= 20 * MB && all > 20 * MB - 1000, "{sizes:?} {given:?}");
            assert!(given.iter().zip(&sizes).all(|(given, size)| given <= size));
        }
    }

    #[test]
    fn a_small_photo_is_not_crushed_by_a_long_video() {
        let given = shares(20 * MB, &[2 * MB, 1000 * MB]);
        assert!(given[0] > MB / 2 && given[1] > 18 * MB, "{given:?}");
    }

    #[test]
    fn a_file_whose_size_is_told_stays_what_it_is_where_that_helps() {
        assert_eq!(usual(Kind::Png), Some(Kind::Png));
        assert_eq!(usual(Kind::Heic), Some(Kind::Jpeg));
        assert_eq!(usual(Kind::Mov), Some(Kind::Mp4));
        assert_eq!(usual(Kind::Wav), Some(Kind::Mp3));
        assert_eq!(usual(Kind::Exe), None);
    }
}
