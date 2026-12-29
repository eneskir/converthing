//! A sound as a video: one picture stands still while it plays. The sound stays as it is where the kind can hold it.

use std::fs;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::kind::{Family, Kind};

use super::Made;
use super::apng::Reel;
use super::bars;
use super::ffmpeg::{self, Input, Progress, Source, Stretch};
use super::fit::{self, Folder};
use super::picture::{self, Picture};
use super::playing::{self, ONE_SOUND, Recipe};
use super::screen::Screen;

/// Pictures a second. Fewer than ten confuse some players.
const RATE: u32 = 10;

pub fn can(from: Kind, to: Kind) -> bool {
    from.family() == Family::Sound && is_video(to)
}

pub fn is_video(to: Kind) -> bool {
    to.family() == Family::Video && playing::shape(to).is_some()
}

/// How the pictures are written: the first one well, and the others, which are the same, in a few bytes each. No picture waits
/// for a later one, so that the video can end anywhere.
fn writer(kind: Kind, coarser: u32, seconds: f64) -> String {
    match kind {
        Kind::WebM => {
            let crf = 24 + coarser * 3 / 2;
            // Six times as fast for a third more bytes, which a long piece hardly notices.
            let pace = if seconds > USUAL.piece { "realtime -cpu-used 8" } else { "good -cpu-used 2" };
            format!("libvpx-vp9 -crf {crf} -b:v 0 -deadline {pace} -row-mt 1 -auto-alt-ref 0 -lag-in-frames 0")
        }
        // Without weighing its choices it writes the same picture again and again.
        Kind::Avi => format!("mpeg4 -q:v {} -mbd rd -bf 0 -sc_threshold 1000000000", 2 + coarser / 2),
        // What decides by itself how many bits a picture gets goes on spending them on pictures that say nothing new.
        _ => format!("libx264 -preset slow -tune stillimage -qp {} -bf 0 -sc_threshold 0", 17 + coarser),
    }
}

/// How the picture stands there.
#[derive(Clone, Copy)]
struct Stand {
    coarser: u32,
    /// After so many seconds the picture comes anew. A player that is sent to a moment has to read all since then.
    piece: f64,
    /// Its sides are divided by this.
    smaller: u32,
}

const USUAL: Stand = Stand { coarser: 0, piece: 60.0, smaller: 1 };
/// What the picture gives up for the sound where both have to fit a size, one after the other.
const STANDS: [Stand; 4] = [
    USUAL,
    Stand { piece: 600.0, ..USUAL },
    Stand { coarser: 10, piece: 600.0, smaller: 1 },
    Stand { coarser: 14, piece: 600.0, smaller: 2 },
];

/// How the sound is written beside the picture.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Voice {
    /// As without a limit: most often it stays as it is.
    Usual,
    /// So many thousand bits a second.
    Rate(u32),
}

/// The best voice for so many bytes.
fn voice(room: f64, seconds: f64, own: u64) -> Option<Voice> {
    if own as f64 <= room {
        return Some(Voice::Usual);
    }
    fit::RATES.into_iter().find(|&rate| bytes_of(rate, seconds) <= room).map(Voice::Rate)
}

/// Whether the sound would hardly gain from a picture that gives up more. The best is what it could have beside none.
fn is_enough(voice: Voice, best: Option<Voice>) -> bool {
    /// With so many thousand bits a second nobody misses much of a sound.
    const GOOD: u32 = 128;
    match (voice, best) {
        (Voice::Rate(rate), Some(Voice::Rate(best))) => rate >= GOOD || rate * 4 >= best * 3,
        (Voice::Rate(rate), _) => rate >= GOOD,
        (Voice::Usual, _) => true,
    }
}

fn bytes_of(rate: u32, seconds: f64) -> f64 {
    f64::from(rate) * 1000.0 * seconds / 8.0
}

/// What a file of this kind takes for each second to say where its parts are.
fn wrapping(kind: Kind) -> f64 {
    match kind {
        Kind::Avi => 1200.0,
        Kind::Mkv | Kind::WebM => 550.0,
        _ => 260.0,
    }
}

/// The picture is `shown`, or the cover of the sound, or one of how loud it is from beginning to end. With a limit nearly all of
/// it goes to the sound, since a picture that stands still takes little.
pub fn convert(
    stretch: Stretch,
    to: Kind,
    shown: Option<&Path>,
    limit: Option<u64>,
    output: &Path,
    progress: Progress,
) -> Result<Made> {
    let path = stretch.path;
    let input = Input::of(stretch);
    let source = ffmpeg::probe(&input)?;
    let sound = source.sounds().next().ok_or(Error::Lacks("sound"))?;
    let seconds = source.seconds().filter(|&seconds| seconds > 0.0).ok_or(Error::Lacks("length"))?;
    let folder = Folder::beside(output)?;
    let mut made = Made::default();
    let own = if shown.is_none() { cover(path, &source, &folder) } else { None };
    let picture = match shown.map(Path::to_owned).or(own) {
        Some(picture) => picture,
        None => {
            let file = folder.0.join("bars");
            let bars = Picture::of_dots(bars::draw(&input)?, Kind::Bmp);
            picture::convert_whole(&bars, Kind::Bmp, &file, &|_| ControlFlow::Continue(()))?;
            file
        }
    };
    if shown.is_some() && source.cover().is_some() {
        made.losses.push("the cover picture is not there".into());
    }
    let from = Kind::of(&picture)?.filter(|&kind| picture::can_read(kind)).ok_or(Error::Lacks("picture"))?;
    let opened = Picture::open(&picture, from, Kind::Bmp)?;
    let size = canvas(opened.size()?);
    if source.sounds().count() > 1 {
        made.losses.push(ONE_SOUND.into());
    }

    let piece = folder.0.join("piece");
    // Writes the picture, and says how many bytes it takes for the whole length.
    let stand = |how: Stand| -> Result<(f64, Made, (u32, u32))> {
        let even = |side: u32| (side / how.smaller).next_multiple_of(2);
        let size = (even(size.0), even(size.1));
        let (pam, laid) = opened.laid(size, false)?;
        let length = seconds.min(how.piece);
        stand(&pam, size, (length, how.coarser), to, &folder.0.join("still"), &piece)?;
        Ok((fs::metadata(&piece)?.len() as f64 * seconds / length, laid, size))
    };
    let speak = |voice: Voice| -> Result<Option<String>> {
        let mut words = ffmpeg::also(&piece, &["-stream_loop", "-1", "-t", &seconds.to_string()]);
        let mut recipe = Recipe::default();
        recipe.say("-map 1:v:0 -c:v copy");
        match voice {
            Voice::Usual => playing::add_sound(sound, (0, 0), to, &mut recipe),
            Voice::Rate(rate) => recipe.say(&fit::sound_at(sound, rate, to)),
        }
        recipe.say(&playing::tags(sound, 0));
        recipe.say(playing::shape(to).ok_or(Error::Broken)?);
        if to == Kind::Mp4 {
            recipe.say(playing::PLAYS_AT_ONCE);
        }
        words.extend(recipe.words.into_iter().map(Into::into));
        ffmpeg::run(&input, &words, Some(output), Some(seconds), progress)
    };
    let Some(limit) = limit else {
        made.add(stand(USUAL)?.1);
        let complaint = speak(Voice::Usual)?;
        made.complaint = made.complaint.or(complaint);
        return Ok(made);
    };

    let own = (fs::metadata(path)?.len() as f64 * fit::share_of(stretch)?) as u64;
    let all = limit as f64 * fit::AIM - fit::WRAPPING - wrapping(to) * seconds;
    let best = voice(all, seconds, own);
    let mut chosen = None;
    let mut least = 0.0;
    // In a short sound the picture does not come anew.
    for how in STANDS.into_iter().filter(|how| how.coarser > 0 || how.piece <= USUAL.piece || seconds > USUAL.piece) {
        let (weight, laid, seen) = stand(how)?;
        let voice = voice(all - weight, seconds, own);
        least = weight + bytes_of(fit::RATES[fit::RATES.len() - 1], seconds);
        chosen = voice.map(|voice| (voice, laid, seen));
        if voice.is_some_and(|voice| is_enough(voice, best)) {
            break;
        }
    }
    let least = Error::TooSmall(((least + wrapping(to) * seconds + fit::WRAPPING) / fit::AIM).ceil() as u64 + 1);
    let Some((first, laid, seen)) = chosen else { return Err(least) };
    made.add(laid);
    if seen != size {
        made.losses.push(format!("the video is {} x {} now, it was {} x {}", seen.0, seen.1, size.0, size.1));
    }
    let below = |rate: &u32| if let Voice::Rate(first) = first { *rate <= first } else { bytes_of(*rate, seconds) <= all };
    let usual = Some(Voice::Usual).filter(|usual| *usual == first);
    for voice in usual.into_iter().chain(fit::RATES.into_iter().filter(below).map(Voice::Rate)) {
        let complaint = speak(voice)?;
        if fs::metadata(output)?.len() <= limit {
            made.complaint = made.complaint.or(complaint);
            if let Voice::Rate(rate) = voice {
                made.losses.extend(fit::lost_at(sound, rate));
            }
            return Ok(made);
        }
    }
    Err(least)
}

/// Writes a video of one picture that lasts so many seconds.
fn stand(
    pam: &[u8],
    (width, height): (u32, u32),
    (seconds, coarser): (f64, u32),
    to: Kind,
    still: &Path,
    output: &Path,
) -> Result<()> {
    let mut reel = Reel::new(width as usize, height as usize);
    reel.add(pam, 1.0)?;
    reel.end(still)?;
    let input = Input { reader: Some("png_pipe"), ..Input::whole(still) };
    let stream = ffmpeg::probe(&input)?;
    let screen = Screen::of_a_player(stream.video().ok_or(Error::Broken)?);
    let count = (seconds * f64::from(RATE)).ceil().max(1.0) as u32;
    // The one picture over and over again.
    let more = format!(",loop=loop=-1:size=1:start=0,setpts=N/{RATE}/TB,fps={RATE},trim=end_frame={count}{}", screen.marks(to));
    let mut words: Vec<_> = screen.words(&more).into();
    let writer =
        format!("-c:v {} -g {count} -pix_fmt yuv420p {}", writer(to, coarser, seconds), playing::shape(to).unwrap_or_default());
    words.extend(writer.split(' ').map(str::to_owned));
    ffmpeg::run(&input, &words, Some(output), None, &|_| ControlFlow::Continue(()))?;
    Ok(())
}

/// The size of the video for a picture of this size: as large as players take it everywhere, and no smaller than some of them
/// want it.
pub fn canvas((width, height): (u32, u32)) -> (u32, u32) {
    const LONG: f64 = 1920.0;
    const SHORT: f64 = 1080.0;
    const LEAST: f64 = 640.0;
    let (width, height) = (f64::from(width.max(1)), f64::from(height.max(1)));
    let most = (LONG / width.max(height)).min(SHORT / width.min(height));
    let scale = most.min((LEAST / width.max(height)).max(1.0));
    let even = |side: f64| ((side * scale / 2.0).round() as u32 * 2).max(2);
    (even(width), even(height))
}

/// Nothing if there is none, or none that can be read.
fn cover(path: &Path, source: &Source, folder: &Folder) -> Option<PathBuf> {
    let file = folder.0.join("cover");
    let words = format!("-map 0:{} -c copy -frames:v 1 -update 1 -f image2", source.cover()?.index);
    let words: Vec<_> = words.split(' ').collect();
    ffmpeg::run(&Input::whole(path), &words, Some(&file), None, &|_| ControlFlow::Continue(())).ok()?;
    let kind = Kind::of(&file).ok()??;
    let can_be_read = picture::can_read(kind) && Picture::open(&file, kind, Kind::Bmp).is_ok_and(|cover| cover.size().is_ok());
    can_be_read.then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sound_gets_all_the_room_there_is() {
        // An hour in 20 MB, and a song that fits as it is.
        assert_eq!(voice(19e6, 3600.0, 60_000_000), Some(Voice::Rate(40)));
        assert_eq!(voice(19e6, 200.0, 4_000_000), Some(Voice::Usual));
        assert_eq!(voice(19e6, 200.0, 40_000_000), Some(Voice::Rate(192)));
        assert_eq!(voice(1e6, 3600.0, 60_000_000), None);
        assert_eq!(voice(-1.0, 1.0, 0), None);
        assert!(is_enough(Voice::Rate(64), Some(Voice::Rate(80))) && !is_enough(Voice::Rate(48), Some(Voice::Rate(80))));
        assert!(is_enough(Voice::Rate(128), Some(Voice::Usual)) && !is_enough(Voice::Rate(112), Some(Voice::Usual)));
    }

    #[test]
    fn a_video_has_a_size_that_plays_everywhere() {
        assert_eq!(canvas((3000, 3000)), (1080, 1080));
        assert_eq!(canvas((4000, 3000)), (1440, 1080));
        assert_eq!(canvas((3000, 4000)), (1080, 1440));
        assert_eq!(canvas((6000, 1000)), (1920, 320));
        assert_eq!(canvas((90, 90)), (640, 640));
        assert_eq!(canvas((801, 600)), (802, 600));
        assert_eq!(canvas((0, 0)), (640, 640));
    }
}
