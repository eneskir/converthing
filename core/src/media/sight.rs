//! What can be seen of a file before anything is done with it.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::aside;
use crate::body;
use crate::error::{Error, Result};
use crate::illustrator;
use crate::kind::{Family, Kind};
use crate::page::{Paper, Size};
use crate::svg;
use crate::tune;

use super::bars;
use super::camera;
use super::ffmpeg::{self, Input, Progress, Source, Stream, Stretch};
use super::labels::Labels;
use super::picture::{self, Picture};
use super::score::{self, Look};
use super::screen::Screen;

/// Width and height as it is shown, how long it plays, its sound tracks, and whether it has subtitles.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Measures {
    pub size: Option<(u32, u32)>,
    pub seconds: Option<f64>,
    pub sounds: Vec<Heard>,
    pub has_subtitles: bool,
}

/// What a file tells of one of its sound tracks.
#[derive(Clone, Debug, PartialEq)]
pub struct Heard {
    /// Such as `eng`; empty when nobody can tell.
    pub language: String,
    /// How its maker called it.
    pub title: String,
    pub channels: u32,
}

pub fn measure(path: &Path, kind: Kind) -> Result<Measures> {
    if kind == Kind::Raw {
        return Ok(Measures { size: Some(camera::size(path)?), ..Measures::default() });
    }
    if picture::can_read(kind) {
        return Ok(Measures { size: Some(Picture::open(path, kind, Kind::WebP)?.size()?), ..Measures::default() });
    }
    if svg::is(kind) {
        return Ok(Measures { size: Some(svg::measure(path)?), ..Measures::default() });
    }
    if kind == Kind::Midi {
        return Ok(Measures { seconds: Some(tune::seconds(path)?), ..Measures::default() });
    }
    if !matches!(kind.family(), Family::Video | Family::Sound) {
        return Ok(Measures::default());
    }
    Ok(playing_measures(&ffmpeg::probe(&Input::whole(path))?, kind))
}

/// What the window shows of a file.
#[derive(Debug, Default)]
pub struct Sight {
    pub measures: Measures,
    /// As WebP.
    pub picture: Option<Vec<u8>>,
}

const WRITER: &str = "-map [o] -frames:v 1 -c:v libwebp -quality 82 -f webp pipe:1";
/// Tells how large the whole picture is while the small one is made of it.
const RULER: &str = "-map [whole] -frames:v 1 -f framecrc pipe:2";

/// The measures of a file and a picture whose sides are at most `longest`: the picture itself, a moment of a video, the
/// cover of a song, the first page of a document.
pub fn look(path: &Path, kind: Kind, longest: u32) -> Result<Sight> {
    if kind == Kind::Raw {
        // The camera kept a picture beside it, which is there at once.
        let (size, beside) = camera::seen(path, Kind::WebP)?;
        let beside = beside.and_then(|picture| small(&picture, longest).ok());
        let (_, made) = beside.map_or_else(|| small(&Picture::open(path, kind, Kind::WebP)?, longest), Ok)?;
        return Ok(Sight { measures: Measures { size: Some(size), ..Measures::default() }, picture: Some(made) });
    }
    if picture::can_read(kind) {
        let (size, made) = small(&Picture::open(path, kind, Kind::WebP)?, longest)?;
        return Ok(Sight { measures: Measures { size: Some(size), ..Measures::default() }, picture: Some(made) });
    }
    if matches!(kind, Kind::Pdf | Kind::Ai | Kind::Eps) || svg::is(kind) {
        return Ok(Sight { picture: first_page(path, longest), measures: measure(path, kind)? });
    }
    if body::is(kind) {
        let drawn = body::draw(path, kind, longest as usize).ok();
        return Ok(Sight { picture: drawn.and_then(|(png, _)| as_webp(path, &png)), measures: Measures::default() });
    }
    if kind == Kind::Midi {
        return Ok(Sight { measures: measure(path, kind)?, picture: None });
    }
    if !matches!(kind.family(), Family::Video | Family::Sound) {
        return Ok(Sight::default());
    }
    let whole = Input::whole(path);
    let source = ffmpeg::probe(&whole)?;
    let measures = playing_measures(&source, kind);
    let take = |input: &Input, inlet: &str| {
        let filter = format!("{inlet},{}[o]", smaller(longest));
        let words: Vec<_> = ["-filter_complex", &filter].into_iter().chain(WRITER.split(' ')).collect();
        // A video that shows nothing at this moment still has its measures.
        ffmpeg::take(input, &words).ok().map(|(made, _)| made)
    };
    let picture = if kind.family() == Family::Sound {
        source.cover().and_then(|cover| take(&whole, &format!("[0:{}]null", cover.index)))
    } else {
        // Many videos begin in black.
        const LATEST: f64 = 10.0;
        let begin = source.seconds().map_or(0.0, |seconds| (seconds / 10.0).min(LATEST));
        source.video().and_then(|stream| {
            let screen = Screen::of(stream);
            let cube = screen.cube(path.into(), &[begin]).ok()?;
            let moment = Input { span: Some((begin, 1.0)), cube: cube.as_deref(), ..Input::whole(path) };
            take(&moment, &screen.inlet(""))
        })
    };
    Ok(Sight { measures, picture })
}

pub fn smaller(longest: u32) -> String {
    format!("scale='min({longest},iw)':'min({longest},ih)':force_original_aspect_ratio=decrease")
}

/// How large the picture is, and a smaller one of it.
fn small(picture: &Picture, longest: u32) -> Result<((u32, u32), Vec<u8>)> {
    let filter = format!("{},split[whole][part];[part]{}[o]", picture.inlet(), smaller(longest));
    let words: Vec<_> = ["-filter_complex", &filter].into_iter().chain(WRITER.split(' ')).chain(RULER.split(' ')).collect();
    let (made, told) = ffmpeg::take(&picture.input(), &words)?;
    let labels = Labels { profile: picture.profile().cloned(), ..Labels::default() };
    Ok((picture::dimensions(&told)?, labels.write(Kind::WebP, &made).unwrap_or(made)))
}

/// The picture that a sound becomes, or the top of a high one, as WebP. Its sides are at most `longest`.
pub fn look_drawn<'a>(stretch: impl Into<Stretch<'a>>, look: Look, longest: u32, progress: Progress) -> Result<Vec<u8>> {
    let stretch = stretch.into();
    let played = tune::heard(stretch.path)?;
    let stretch = Stretch { path: played.as_ref().map_or(stretch.path, |part| &part.0), ..stretch };
    let (png, _) = score::painted(stretch, look, true, progress)?;
    Ok(small(&Picture::drawn(png, Kind::WebP, 96)?, longest)?.1)
}

/// What is seen while a sound plays that becomes a video and gets no picture, as WebP: its cover, or how loud it is.
pub fn look_standing(path: &Path, kind: Kind, longest: u32) -> Result<Vec<u8>> {
    match look(path, kind, longest)?.picture {
        Some(cover) => Ok(cover),
        None => {
            let played = tune::heard(path)?;
            let path = played.as_ref().map_or(path, |part| &part.0);
            Ok(small(&Picture::of_dots(bars::draw(&Input::whole(path))?, Kind::WebP), longest)?.1)
        }
    }
}

/// A picture of one page of a document or a picture, as PNG or WebP. Its sides are at most `longest`.
pub fn look_at(path: &Path, kind: Kind, page: usize, longest: u32) -> Result<Vec<u8>> {
    if matches!(kind, Kind::Pdf | Kind::Ai) || svg::is(kind) {
        let page = u32::try_from(page).map_err(|_| Error::Lacks("page of that number"))?;
        return with_paper(path, |paper| Ok(paper.draw(page, Size::Longest(longest), true)?.data));
    }
    Ok(small(&page_of(path, kind, page)?, longest)?.1)
}

/// The same for a photographed sheet of paper as it lies in a PDF once it is straight. None when it stays as it is.
pub fn look_straight(path: &Path, kind: Kind, page: usize, longest: u32) -> Result<Option<Vec<u8>>> {
    if !picture::can_read(kind) {
        return Ok(None);
    }
    let mut picture = page_of(path, kind, page)?;
    picture.straighten()?;
    if picture.is_straightened() { Ok(Some(small(&picture, longest)?.1)) } else { Ok(None) }
}

fn page_of(path: &Path, kind: Kind, page: usize) -> Result<Picture<'_>> {
    let mut picture = Picture::open(path, kind, Kind::WebP)?;
    if page >= picture.pages() {
        return Err(Error::Lacks("page of that number"));
    }
    if page > 0 {
        picture.turn_page(page)?;
    }
    Ok(picture)
}

/// A document that is open, and until when it may be asked for its next page.
struct Waiting {
    path: PathBuf,
    /// How long the file was, and when it was changed last.
    of: (u64, SystemTime),
    paper: Paper,
    since: Instant,
}

static WAITING: Mutex<Vec<Waiting>> = Mutex::new(Vec::new());

fn waiting() -> MutexGuard<'static, Vec<Waiting>> {
    WAITING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Closes the documents that wait for their next page, as an open one could not be moved.
pub fn put_away() {
    let all = std::mem::take(&mut *waiting());
    drop(all);
}

/// The document as it waits, or anew. It waits again afterwards, but not for long.
fn with_waiting<T>(path: &Path, act: impl FnOnce(&Paper) -> Result<T>) -> Result<T> {
    const LONGEST: Duration = Duration::from_secs(1);
    const MOST: usize = 4;
    let about = fs::metadata(path)?;
    let of = (about.len(), about.modified()?);
    let known = {
        let mut all = waiting();
        let place = all.iter().position(|one| one.path == path && one.of == of);
        place.map(|at| all.swap_remove(at).paper)
    };
    let paper = match known {
        Some(paper) => paper,
        None => Paper::open(path)?,
    };
    let done = act(&paper)?;
    let mut all = waiting();
    let is_first = all.is_empty();
    if all.len() < MOST {
        all.push(Waiting { path: path.to_owned(), of, paper, since: Instant::now() });
    }
    drop(all);
    if is_first {
        thread::spawn(|| {
            loop {
                thread::sleep(LONGEST / 4);
                let mut all = waiting();
                let old: Vec<_> = all.extract_if(.., |one| one.since.elapsed() > LONGEST).collect();
                let is_empty = all.is_empty();
                drop(all);
                drop(old);
                if is_empty {
                    break;
                }
            }
        });
    }
    Ok(done)
}

/// Opens the pages, or those that show what only Illustrator's own data holds.
pub fn with_paper<T>(path: &Path, act: impl FnOnce(&Paper) -> Result<T>) -> Result<T> {
    let place = std::env::temp_dir().join(format!("converthing-look-{}.pdf", std::process::id()));
    let stand_in = if Kind::of(path)?.is_some_and(svg::is) {
        Some(svg::stand_in(path, &place)?)
    } else {
        illustrator::stand_in(path, &place)?
    };
    match stand_in {
        Some((part, _)) => act(&Paper::open(&part.0)?),
        // The window asks for page after page.
        None if aside::is_wanted() => with_waiting(path, act),
        None => act(&Paper::open(path)?),
    }
}

/// Nothing when it is locked or cannot be drawn: the file may still be converted.
fn first_page(path: &Path, longest: u32) -> Option<Vec<u8>> {
    let page = with_paper(path, |paper| Ok(paper.draw(0, Size::Longest(longest), true)?.data)).ok()?;
    as_webp(path, &page)
}

fn as_webp(path: &Path, png: &[u8]) -> Option<Vec<u8>> {
    let input = Input { reader: Some("png_pipe"), bytes: Some(png), ..Input::whole(path) };
    let words: Vec<_> = ["-filter_complex", "[0:0]null[o]"].into_iter().chain(WRITER.split(' ')).collect();
    ffmpeg::take(&input, &words).ok().map(|(made, _)| made)
}

fn playing_measures(source: &Source, kind: Kind) -> Measures {
    let size = source.video().filter(|_| kind.family() == Family::Video).map(|stream| stream.upright());
    let heard = |stream: &Stream| Heard {
        language: Some(stream.tag("language")).filter(|&language| language != "und").unwrap_or_default().to_owned(),
        title: stream.tag("title").to_owned(),
        channels: stream.channels,
    };
    Measures {
        size,
        seconds: source.seconds(),
        sounds: source.sounds().map(heard).collect(),
        has_subtitles: source.subtitles().next().is_some(),
    }
}
