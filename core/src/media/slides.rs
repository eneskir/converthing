//! Several pictures one after the other, as a video, with a sound if there is one, or as a moving picture.

use std::path::{Path, PathBuf};

use crate::document::Loss;
use crate::error::{Error, Result};
use crate::hands::beside;
use crate::kind::{Family, Kind};
use crate::tune;

use super::apng::Reel;
use super::ffmpeg::{self, Input, Progress};
use super::fit::{self, Folder};
use super::picture::{self, Picture};
use super::playing::{self, Recipe};
use super::screen::Screen;
use super::{Made, standing};

/// A picture and how many seconds it is seen, if that is not the same for all.
#[derive(Clone, Debug, PartialEq)]
pub struct Slide {
    pub file: PathBuf,
    pub seconds: Option<f64>,
}

/// What stands beside the pictures.
#[derive(Clone, Copy, Default)]
pub struct Show<'a> {
    /// How many seconds each picture is seen that does not say it by itself. Without it they share the length of the sound, or
    /// get what is usual.
    pub each: Option<f64>,
    pub sound: Option<&'a Path>,
    /// The most bytes it may have.
    pub limit: Option<u64>,
}

/// Whether pictures can become such a file.
pub fn can(to: Kind) -> bool {
    standing::is_video(to) || picture::moves_in(to)
}

/// At the same time so many pictures are read.
const HANDS: usize = 4;

/// An error tells the picture it came from, if it came from one.
pub fn write(
    slides: &[Slide],
    show: Show,
    to: Kind,
    output: &Path,
    at_fault: &mut Option<PathBuf>,
    progress: Progress,
) -> Result<Vec<Loss>> {
    const READING: f32 = 0.4;
    let folder = Folder::beside(output)?;
    let is_video = to.family() == Family::Video;
    let played = show.sound.map(tune::heard).transpose()?.flatten();
    let sound = played
        .as_ref()
        .map(|part| part.0.as_path())
        .or(show.sound)
        .map(|path| Ok::<_, Error>((path, ffmpeg::probe(&Input::whole(path))?)))
        .transpose()?;
    let length = sound.as_ref().and_then(|(_, sound)| sound.seconds()).filter(|_| is_video);
    let times = times(slides, show.each, length, is_video);
    if let (true, [slide], Some((path, _))) = (is_video, slides, &sound)
        && length.is_some_and(|length| times[0] <= length)
    {
        *at_fault = Some(slide.file.clone());
        return Ok(told(standing::convert(path.into(), to, Some(&slide.file), show.limit, output, progress)?));
    }

    let of_reading = |done: usize| progress(done as f32 / slides.len() as f32 * READING);
    let mut sizes = Vec::new();
    for some in slides.chunks(HANDS) {
        let of_one = |at: usize| open(&some[at].file).and_then(|picture| Ok((picture.size()?, picture.is_packed_with_loss())));
        for (slide, size) in some.iter().zip(beside(some.len(), of_one)) {
            *at_fault = Some(slide.file.clone());
            sizes.push(size?);
        }
        if of_reading(sizes.len() / 2).is_break() {
            return Err(Error::Stopped);
        }
    }
    let was_exact = sizes.iter().all(|(_, is_lossy)| !is_lossy);
    let sizes: Vec<_> = sizes.into_iter().map(|(size, _)| size).collect();
    let canvas = canvas(&sizes, is_video);
    let is_smaller = |&(width, height): &(u32, u32)| width > canvas.0 + 1 || height > canvas.1 + 1;

    let mut losses = Vec::new();
    let mut reel = Reel::new(canvas.0 as usize, canvas.1 as usize);
    for (part, some) in slides.chunks(HANDS).enumerate() {
        if of_reading((slides.len() + part * HANDS) / 2).is_break() {
            return Err(Error::Stopped);
        }
        let laid = beside(some.len(), |at| open(&some[at].file)?.laid(canvas, !is_video));
        for (at, (slide, laid)) in some.iter().zip(laid).enumerate() {
            *at_fault = Some(slide.file.clone());
            let (pam, made) = laid?;
            reel.add(&pam, times[part * HANDS + at])?;
            let name = slide.file.file_name().unwrap_or_default().to_string_lossy().into_owned();
            losses.extend(made.told().into_iter().map(|loss| Loss { layer: name.clone(), ..loss }));
        }
    }
    *at_fault = None;
    let pictures = folder.0.join("pictures");
    reel.end(&pictures)?;
    if sizes.iter().any(is_smaller) {
        let what = format!("the picture is smaller now: {} x {} dots", canvas.0, canvas.1);
        losses.push(Loss { layer: String::new(), what });
    }

    let rest = |done: f32| progress(READING + done * (1.0 - READING));
    let made = if is_video {
        let whole = folder.0.join("whole");
        let all = times.iter().sum::<f64>();
        let sound = sound.as_ref().map(|(path, source)| (*path, source));
        let mut made = video(&pictures, sound, all, to, if show.limit.is_some() { &whole } else { output }, &rest)?;
        if let Some(limit) = show.limit {
            made.add(fit::convert(&whole, to, to, limit, output, &rest)?);
        }
        made
    } else {
        let mut made = match show.limit {
            Some(limit) => fit::convert(&pictures, Kind::Png, to, limit, output, &rest)?,
            None => {
                let mut picture = Picture::open(&pictures, Kind::Png, to)?;
                if !was_exact {
                    picture.may_lose();
                }
                picture::convert_whole(&picture, to, output, &rest)?
            }
        };
        if sound.is_some() {
            made.losses.push("a moving picture has no sound".into());
        }
        made
    };
    losses.extend(told(made));
    Ok(losses)
}

fn told(made: Made) -> Vec<Loss> {
    made.told()
}

fn open(file: &Path) -> Result<Picture<'_>> {
    let from = Kind::of(file)?.ok_or(Error::Unknown)?;
    if !picture::can_read(from) {
        return Err(Error::NoSlide(from));
    }
    Picture::open(file, from, Kind::Bmp)
}

/// How long each picture is seen. The last one waits for the end of the sound.
fn times(slides: &[Slide], each: Option<f64>, sound: Option<f64>, is_video: bool) -> Vec<f64> {
    const LEAST: f64 = 0.01;
    let usual = if is_video { 3.0 } else { 0.5 };
    let own: f64 = slides.iter().filter_map(|slide| slide.seconds).sum();
    let others = slides.iter().filter(|slide| slide.seconds.is_none()).count();
    let share = sound.map(|sound| (sound - own) / others as f64).filter(|share| share.is_finite() && *share > LEAST);
    let each = each.or(share).unwrap_or(usual);
    let mut times: Vec<_> = slides.iter().map(|slide| slide.seconds.unwrap_or(each).max(LEAST)).collect();
    let all: f64 = times.iter().sum();
    if let (Some(last), Some(sound)) = (times.last_mut(), sound.filter(|&sound| sound > all)) {
        *last += sound - all;
    }
    times
}

/// The size that all pictures get: of the shape that leaves the least empty beside them, and so large that none gets smaller,
/// within bounds.
fn canvas(sizes: &[(u32, u32)], is_video: bool) -> (u32, u32) {
    const LONGEST: f64 = 1280.0;
    let shape = |&(width, height): &(u32, u32)| f64::from(width.max(1)) / f64::from(height.max(1));
    let filled = |one: &(u32, u32)| {
        let share = |other| (shape(one) / shape(other)).min(shape(other) / shape(one));
        sizes.iter().map(share).sum::<f64>()
    };
    let best = sizes.iter().fold(None, |best: Option<(&(u32, u32), f64)>, one| {
        let filled = filled(one);
        if best.is_some_and(|(_, most)| filled <= most + 1e-9) { best } else { Some((one, filled)) }
    });
    let Some((&(width, height), _)) = best else { return (2, 2) };
    let needed =
        |&(wide, high): &(u32, u32)| (f64::from(wide) / f64::from(width.max(1))).max(f64::from(high) / f64::from(height.max(1)));
    let scale = sizes.iter().map(needed).fold(1.0, f64::max);
    let [width, height] = [width, height].map(|side| (f64::from(side) * scale).round().clamp(1.0, 1e6));
    if is_video {
        return standing::canvas((width as u32, height as u32));
    }
    let share = (LONGEST / width.max(height)).min(1.0);
    ((width * share).round().max(1.0) as u32, (height * share).round().max(1.0) as u32)
}

/// How many pictures a second a video needs so that each of these times is kept.
fn rate(times: &[f64]) -> f64 {
    const USUAL: [f64; 6] = [25.0, 30.0, 24.0, 50.0, 60.0, 100.0];
    const NEAR: f64 = 0.02;
    let is_whole = |rate: f64| {
        let mut end = 0.0;
        times.iter().all(|time| {
            end += time * rate;
            (end - end.round()).abs() < NEAR
        })
    };
    let last_cut = times.len().saturating_sub(1);
    let short = times[..last_cut].iter().copied().fold(1.0, f64::min);
    USUAL.into_iter().find(|&rate| is_whole(rate)).unwrap_or(if short < 0.1 { 60.0 } else { 30.0 })
}

fn video(
    pictures: &Path,
    sound: Option<(&Path, &ffmpeg::Source)>,
    seconds: f64,
    to: Kind,
    output: &Path,
    progress: Progress,
) -> Result<Made> {
    let input = Input { reader: Some("apng"), ..Input::whole(pictures) };
    let times: Vec<_> = ffmpeg::times(&input, 0)?.into_iter().map(|(_, length)| length).collect();
    let source = ffmpeg::probe(&input)?;
    let screen = Screen::of_a_player(source.video().ok_or(Error::Broken)?);
    let mut made = Made::default();
    let mut recipe = Recipe::default();
    let sound = sound.and_then(|(path, source)| {
        let stream = source.sounds().next()?;
        if source.sounds().count() > 1 {
            made.losses.push(playing::ONE_SOUND.into());
        }
        Some((path, stream))
    });
    let mut words = sound.map_or(Vec::new(), |(path, _)| ffmpeg::also(path, &[]));
    words.extend(screen.words(&format!(",fps={}{}", rate(&times), screen.marks(to))).map(Into::into));
    recipe.say(match to {
        Kind::WebM => "-c:v libvpx-vp9 -crf 24 -b:v 0 -deadline good -cpu-used 2 -row-mt 1 -pix_fmt yuv420p",
        Kind::Avi => "-c:v mpeg4 -q:v 2 -pix_fmt yuv420p",
        _ => "-c:v libx264 -preset slow -tune stillimage -crf 18 -pix_fmt yuv420p",
    });
    if let Some((_, stream)) = sound {
        playing::add_sound(stream, (1, 0), to, &mut recipe);
        recipe.say(&playing::tags(stream, 1));
    }
    recipe.say(playing::shape(to).ok_or(Error::Broken)?);
    if to == Kind::Mp4 {
        recipe.say(playing::PLAYS_AT_ONCE);
    }
    words.extend(recipe.words.into_iter().map(Into::into));
    made.complaint = ffmpeg::run(&input, &words, Some(output), Some(seconds), progress)?;
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slides(times: &[Option<f64>]) -> Vec<Slide> {
        times.iter().map(|&seconds| Slide { file: PathBuf::new(), seconds }).collect()
    }

    #[test]
    fn times_are_those_that_were_asked_for() {
        let some = slides(&[None, Some(1.5), None]);
        assert_eq!(times(&some, Some(2.0), None, true), [2.0, 1.5, 2.0]);
        assert_eq!(times(&some, None, None, true), [3.0, 1.5, 3.0]);
        assert_eq!(times(&some, None, None, false), [0.5, 1.5, 0.5]);
        assert_eq!(times(&some, None, Some(11.5), true), [5.0, 1.5, 5.0]);
        // The last one stays until the sound ends, and a short sound ends before the pictures do.
        assert_eq!(times(&some, Some(2.0), Some(10.0), true), [2.0, 1.5, 6.5]);
        assert_eq!(times(&some, Some(2.0), Some(1.0), true), [2.0, 1.5, 2.0]);
        assert_eq!(times(&slides(&[Some(4.0)]), None, Some(1.0), true), [4.0]);
        assert!(times(&[], None, Some(1.0), true).is_empty());
    }

    #[test]
    fn the_canvas_suits_most_of_the_pictures() {
        assert_eq!(canvas(&[(640, 480); 3], false), (640, 480));
        assert_eq!(canvas(&[(33, 21); 3], false), (33, 21));
        assert_eq!(canvas(&[(1080, 1920), (1920, 1080), (1920, 1080)], true), (1920, 1080));
        assert_eq!(canvas(&[(4000, 3000), (400, 300)], false), (1280, 960));
        // No picture gets smaller for another one.
        assert_eq!(canvas(&[(400, 300), (400, 300), (300, 600)], false), (800, 600));
        assert_eq!(canvas(&[], false), (2, 2));
        assert_eq!(canvas(&[(0, 0)], true), (640, 640));
    }

    #[test]
    fn the_rate_keeps_every_time() {
        assert_eq!(rate(&[3.0, 3.0]), 25.0);
        assert_eq!(rate(&[0.5, 0.5, 0.5]), 30.0);
        assert_eq!(rate(&[1.0 / 24.0; 48]), 24.0);
        assert_eq!(rate(&[0.02, 0.02]), 50.0);
        assert_eq!(rate(&[0.123, 5.0]), 30.0);
        assert_eq!(rate(&[0.0123; 5]), 60.0);
    }
}
