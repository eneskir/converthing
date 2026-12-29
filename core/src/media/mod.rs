//! Sound, video and pictures, through FFmpeg.

mod apart;
mod apng;
mod bars;
mod bright;
mod budget;
mod camera;
mod camera_notes;
mod colours;
pub(crate) mod dots;
mod edits;
mod few;
mod ffmpeg;
mod film;
mod fit;
mod fourier;
mod gif;
mod grain;
mod halves;
mod hearing;
pub(crate) mod jpeg;
mod jxl;
pub(crate) mod labels;
mod lit;
mod moment;
mod pages;
mod paper;
mod picture;
mod playing;
pub mod png;
pub(crate) mod raw;
mod reel;
mod score;
mod screen;
mod sheet;
mod sight;
mod slides;
mod standing;
pub(crate) mod titles;
mod unpacked;
mod whole;

use std::ffi::OsString;
use std::path::Path;

use crate::document::Loss;
use crate::error::{Error, Result};
use crate::form::{Area, Rules};
use crate::kind::{Family, Kind};
use crate::reader::Grey;
use crate::touch::Touch;
use crate::tune;

pub use apart::{Apart, STRONGER, Side, apart, can_compare};
pub(crate) use few::{Colour, Counts};
pub(crate) use ffmpeg::Packet;
pub use ffmpeg::{Progress, Stretch};
pub use film::{Film, Frames, can as can_be_still, read_part, read_time};
pub use fit::{can as can_fit, for_a_form, shares, size, usual as usual_when_small};
pub use pages::{Pages, can as can_be_drawn};
pub use paper::{Drawn, count as sheets, put_seen};
pub use playing::cut_as;
pub(crate) use png::of_dots as png_of;
pub use score::{Look, NOT_INSIDE_PICTURE, NOT_INSIDE_SOUND, SMALL_PICTURE, SMALL_SOUND, in_grain, kept, without_grain};
pub use slides::{Show, Slide, can as can_show, write as show};
pub(crate) use unpacked::{Raw, raw_of, write_raw};
/// The dots of a picture: how wide and high it is, and red, green, blue and how solid each one is, at most `longest` along a
/// side.
pub fn colours_of(bytes: &[u8], kind: Kind, longest: u32) -> Result<(usize, usize, Vec<u8>)> {
    let size = format!("scale='min({longest},iw)':'min({longest},ih)':force_original_aspect_ratio=decrease");
    let filter = format!("[0:v:0]{size},format=rgba[o]");
    let words = ["-filter_complex", &filter, "-map", "[o]", "-frames:v", "1", "-c:v", "pam", "-f", "image2pipe", "pipe:1"];
    let (pam, _) = ffmpeg::take(&picture::in_memory(bytes, kind), &words)?;
    let dots = dots::Dots::read(&pam).filter(|dots| dots.depth == 4).ok_or(Error::Lacks("picture"))?;
    Ok((dots.width, dots.height, dots.bytes.to_vec()))
}

/// The dots of a picture and the room that they take on paper, in points.
pub struct Dotted {
    pub width: usize,
    pub height: usize,
    /// Red, green, blue and how solid.
    pub bytes: Vec<u8>,
    pub size: (f64, f64),
}

pub fn can_be_traced(from: Kind) -> bool {
    picture::can_read(from)
}

/// The dots of a picture as it is seen.
pub fn dotted(path: &Path, from: Kind) -> Result<Dotted> {
    picture::Picture::open(path, from, Kind::Png)?.dotted()
}

/// A JPEG in memory in shades of grey, its sides at most `longest`.
pub fn grey_in(jpeg: &[u8], longest: usize) -> Result<Grey> {
    picture::grey_in(jpeg, longest)
}

/// A page of a picture in shades of grey, its sides at most `longest`.
pub fn grey(picture: &Path, from: Kind, page: usize, longest: usize) -> Result<Grey> {
    Leaves::of(picture, from).grey(page, longest)
}

/// The pages of a picture, which is opened once for all of them.
pub struct Leaves<'a> {
    path: &'a Path,
    from: Kind,
    open: Option<(picture::Picture<'a>, usize)>,
}

impl<'a> Leaves<'a> {
    pub fn of(path: &'a Path, from: Kind) -> Self {
        Self { path, from, open: None }
    }

    /// In shades of grey, its sides at most `longest`.
    pub fn grey(&mut self, page: usize, longest: usize) -> Result<Grey> {
        let (mut picture, at) = match self.open.take() {
            Some(open) => open,
            None => (picture::Picture::open(self.path, self.from, Kind::Jpeg)?, 0),
        };
        if page != at {
            picture.turn_page(page)?;
        }
        let grey = picture.grey(longest);
        self.open = Some((picture, page));
        grey
    }
}

pub use sight::{Heard, Measures, Sight, look, look_at, look_drawn, look_standing, look_straight, measure, put_away, with_paper};

/// What came of a file: what the result lacks, and what FFmpeg complained about.
#[derive(Default)]
struct Made {
    losses: Vec<String>,
    /// What single layers of a design file lack.
    of_layers: Vec<Loss>,
    complaint: Option<String>,
}

impl Made {
    /// What came of another part of the same work.
    fn add(&mut self, other: Self) {
        let new = other.losses.into_iter().filter(|loss| !self.losses.contains(loss)).collect::<Vec<_>>();
        self.losses.extend(new);
        self.of_layers.extend(other.of_layers);
        self.complaint = self.complaint.take().or(other.complaint);
    }

    fn told(self) -> Vec<Loss> {
        let damage = self.complaint.map(|words| format!("parts of the file could not be read: {words}"));
        let of_all = self.losses.into_iter().chain(damage).map(|what| Loss { layer: String::new(), what });
        of_all.chain(self.of_layers).collect()
    }
}

/// How many pictures a second a video has.
pub fn rate(video: &Path) -> Option<f64> {
    ffmpeg::probe(&ffmpeg::Input::whole(video)).ok()?.video()?.rate()
}

/// The width and single dots of a picture, each with how much of it can be seen, at most `longest` along a side.
pub(crate) fn sample(path: &Path, from: Kind, longest: usize) -> Result<(usize, Vec<[u8; 4]>)> {
    // As for a kind that has no room for a profile, so that the colours are those of a screen.
    picture::Picture::open(path, from, Kind::Bmp)?.sample(longest)
}

pub fn is_picture(kind: Kind) -> bool {
    picture::can_read(kind)
}

/// Writes the picture as a PNG without its background, or larger. Says what else is not as it was.
pub(crate) fn touch(
    path: &Path,
    from: Kind,
    touch: Touch,
    output: &Path,
    is_last: bool,
    progress: Progress,
) -> Result<Vec<Loss>> {
    picture::touch(path, from, touch, output, is_last, progress).map(Made::told)
}

/// The picture without its background, as a PNG at most this long.
pub(crate) fn cleared(path: &Path, from: Kind, longest: u32) -> Result<Vec<u8>> {
    picture::cleared(path, from, longest)
}

/// The colours of these dots alone, three parts for each, as large as this whatever their own shape is. What can be seen
/// through is white.
pub(crate) fn drawn_as(dots: dots::Dots, is_clear: bool, size: (usize, usize)) -> Result<Vec<u8>> {
    picture::drawn_as(dots, is_clear, size)
}

/// A PNG of colours, three parts for each dot, which is written fast.
pub(crate) fn quick_png(colours: &[u8], size: (usize, usize)) -> Result<Vec<u8>> {
    picture::quick_png(colours, size)
}

/// The colours of a PNG, three parts for each dot, at this size.
pub(crate) fn colours_in(path: &Path, size: (usize, usize)) -> Result<Vec<u8>> {
    picture::colours_in(path, size)
}

pub fn can_straighten(from: Kind, to: Kind) -> bool {
    picture::can_straighten(from, to)
}

/// Whether it can be cut and get another size on the way.
pub fn can_resize(from: Kind, to: Kind) -> bool {
    picture::can_resize(from, to)
}

pub fn can(from: Kind, to: Kind) -> bool {
    picture::can(from, to) || playing::can(from, to) || score::can(from, to) || standing::can(from, to)
}

/// Whether a part of a sound or a video can become this kind, one of so many bytes at most if there is a limit.
pub fn can_cut(from: Kind, to: Kind, is_limited: bool) -> bool {
    let plays = matches!(from.family(), Family::Sound | Family::Video);
    let is_drawn = score::can(from, to);
    let is_able = if is_limited {
        !is_drawn && can_fit(from, to)
    } else {
        is_drawn || playing::can_cut(from, to) || standing::can(from, to)
    };
    plays && is_able && (is_drawn || to == Kind::Gif || to.family() != Family::Picture)
}

/// The second a part begins with, and how many follow: to the end of the file unless it ends before that.
pub fn span(path: &Path, (begin, end): (f64, Option<f64>)) -> Result<(f64, f64)> {
    let all = if Kind::of(path)? == Some(Kind::Midi) {
        Some(tune::seconds(path)?)
    } else {
        ffmpeg::probe(&ffmpeg::Input::whole(path))?.seconds()
    };
    let all = all.filter(|&all| all > 0.0).ok_or(Error::Lacks("length"))?;
    let end = end.map_or(all, |end| end.min(all));
    if begin < end { Ok((begin, end - begin)) } else { Err(Error::NotSoLong(film::clock(all, true))) }
}

/// Writes the sound as a WAV file with one channel and `rate` values of 16 bits a second.
pub fn for_ears(stretch: Stretch, rate: usize, output: &Path, progress: Progress) -> Result<()> {
    let input = ffmpeg::Input::of(stretch);
    let source = ffmpeg::probe(&input)?;
    let sound = source.sounds().next().ok_or(Error::Lacks("sound"))?.index;
    let recipe = [format!("-map 0:{sound} -ac 1 -ar {rate} -c:a pcm_s16le -map_metadata -1 -f wav")];
    let recipe: Vec<&str> = recipe.iter().flat_map(|words| words.split(' ')).collect();
    let seconds = stretch.span.map(|(_, length)| length).or(source.seconds());
    ffmpeg::run(&input, &recipe, Some(output), seconds, progress)?;
    Ok(())
}

/// How loud a sound is from its beginning to its end, from 0 to 1.
pub fn loudness(path: &Path) -> Result<Vec<f32>> {
    let played = tune::heard(path)?;
    bars::heard(&ffmpeg::Input::whole(played.as_ref().map_or(path, |part| &part.0))).map(Vec::from)
}

/// Whether a sound becomes a video of one picture.
pub fn can_stand(from: Kind, to: Kind) -> bool {
    standing::can(from, to)
}

/// Whether a sound becomes a picture, or a picture a sound.
pub fn crosses(from: Kind, to: Kind) -> bool {
    score::can(from, to)
}

/// Red, green and blue.
type Dot = [u8; 3];

/// What the result has to keep to.
#[derive(Clone, Copy)]
pub enum Bounds<'a> {
    None,
    /// The most bytes it may have.
    Bytes(u64),
    Form(&'a Rules, Option<Area>),
    /// A sheet of paper that was photographed becomes the whole picture.
    Straight,
    /// How a sound is drawn.
    Drawn(Look),
    /// The picture that a sound gets when it becomes a video, and the most bytes it may have.
    Under(&'a Path, Option<u64>),
}

/// Writes pictures of red, green and blue as a film without losses, each as soon as it is drawn.
pub fn film_of(
    size: (usize, usize),
    rate: usize,
    count: usize,
    draw: &(dyn Fn(usize) -> Vec<u8> + Sync),
    output: &Path,
    progress: Progress,
) -> Result<()> {
    ffmpeg::film(size, rate, count, draw, output, progress)
}

/// Gives a sound the title and the chapters that `labels` tells as FFmpeg writes them down, and a JPEG or PNG as its cover. It
/// becomes a Matroska sound.
pub fn label(sound: &Path, labels: &Path, cover: Option<&Path>, output: &Path) -> Result<()> {
    let mut recipe = ffmpeg::also(labels, &["-f", "ffmetadata"]);
    let words = ["-map", "0:a", "-map_metadata", "1", "-map_chapters", "1", "-c", "copy"];
    recipe.extend(words.map(OsString::from));
    if let Some(cover) = cover {
        let is_png = cover.extension().is_some_and(|ending| ending == "png");
        let (kind, name) = if is_png { ("image/png", "cover.png") } else { ("image/jpeg", "cover.jpg") };
        recipe.extend([OsString::from("-attach"), ffmpeg::file(cover)]);
        recipe.extend(
            [format!("-metadata:s:t:0 mimetype={kind}"), format!("-metadata:s:t:0 filename={name}")]
                .iter()
                .flat_map(|words| words.split(' ').map(OsString::from)),
        );
    }
    recipe.extend(["-f", "matroska"].map(OsString::from));
    ffmpeg::run(&ffmpeg::Input::whole(sound), &recipe, Some(output), None, &|_| std::ops::ControlFlow::Continue(()))?;
    Ok(())
}

/// Writes `input`, a file of the kind `from`, as a `to` file. The caller names `output`, so its ending says nothing.
pub fn convert<'a>(
    stretch: impl Into<Stretch<'a>>,
    from: Kind,
    to: Kind,
    bounds: Bounds,
    output: &Path,
    progress: Progress,
) -> Result<Vec<Loss>> {
    let stretch @ Stretch { path: input, .. } = stretch.into();
    let made = match bounds {
        Bounds::Bytes(limit) => fit::convert(stretch, from, to, limit, output, progress)?,
        Bounds::Form(rules, area) => fit::form(input, (from, to), (rules, area), output, progress)?,
        Bounds::Straight => picture::straighten(input, from, to, output, progress)?,
        // A drawing was made a picture of this kind before it came here.
        _ if picture::can(from, to) || from == to && stretch.span.is_none() && picture::can_resize(from, to) => {
            picture::convert(input, from, to, output, progress)?
        }
        Bounds::Drawn(look) if score::can(from, to) && (stretch.span.is_some() || stretch.sound.is_some()) => {
            /// How much of the work it is to take the part out.
            const CUTTING: f32 = 0.2;
            // As it is, where that can be: the picture keeps the sound.
            let own = if playing::can_cut(from, from) { from } else { Kind::Wav };
            let folder = fit::Folder::beside(output)?;
            let part = folder.0.join("part");
            let mut made = playing::convert(stretch, from, own, &part, &|done| progress(done * CUTTING))?;
            made.add(score::convert(&part, own, to, look, output, &|done| progress(CUTTING + done * (1.0 - CUTTING)))?);
            made
        }
        Bounds::Drawn(look) if score::can(from, to) => score::convert(input, from, to, look, output, progress)?,
        Bounds::Under(picture, limit) if standing::can(from, to) => {
            standing::convert(stretch, to, Some(picture), limit, output, progress)?
        }
        _ if standing::can(from, to) => standing::convert(stretch, to, None, None, output, progress)?,
        _ => playing::convert(stretch, from, to, output, progress)?,
    };
    if Kind::of(output)? != Some(to) {
        return Err(Error::Broken);
    }
    Ok(made.told())
}
