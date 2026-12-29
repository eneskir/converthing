//! The subtitles in videos, as FFmpeg takes them out and puts them in.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::kind::Kind;

use super::ffmpeg::{self, Input, Packet, Progress, Stream};
use super::playing::{self, PLAYS_AT_ONCE, Recipe};

/// What a video tells of one track of subtitles.
#[derive(Clone, Debug)]
pub struct Track {
    /// Its place among all tracks of the file.
    pub place: usize,
    pub codec: String,
    pub language: String,
    pub title: String,
    /// Players show it unless somebody chooses another.
    pub is_usual: bool,
    pub is_forced: bool,
    pub is_for_deaf: bool,
    pub is_comment: bool,
}

/// What there is to know of a video before its subtitles are taken out or others put in.
pub struct Film {
    pub tracks: Vec<Track>,
    pub seconds: Option<f64>,
    /// Pictures a second.
    pub rate: Option<f64>,
    pub size: (usize, usize),
    /// When it begins, in thousandths of a second: players count from there.
    pub begin: i64,
    pub has_fonts: bool,
}

pub fn film(path: &Path) -> Result<Film> {
    let source = ffmpeg::probe(&Input::whole(path))?;
    let video = source.video();
    let track = |stream: &Stream| Track {
        place: stream.index,
        codec: stream.codec.clone(),
        language: stream.tag("language").to_owned(),
        title: stream.tag("title").to_owned(),
        is_usual: stream.disposition.default == 1,
        is_forced: stream.disposition.forced == 1,
        is_for_deaf: stream.disposition.hearing_impaired == 1,
        is_comment: stream.disposition.comment == 1,
    };
    let size = video.map_or((0, 0), Stream::upright);
    Ok(Film {
        tracks: source.subtitles().map(track).collect(),
        seconds: source.seconds(),
        rate: video.and_then(Stream::rate),
        size: (size.0 as usize, size.1 as usize),
        begin: video.map_or(0, |_| source.begin()),
        has_fonts: source.has_fonts(),
    })
}

/// How a track leaves the video.
#[derive(Clone, Copy)]
pub enum Shape {
    /// As a file of its own kind.
    Srt,
    Vtt,
    Ass,
    Disc,
    /// Written anew from whatever it is.
    Told,
    /// Pictures in some other way than on discs, packed as on a DVD.
    Dvd,
}

impl Shape {
    fn words(self) -> &'static str {
        match self {
            Self::Srt => "-c copy -f srt",
            Self::Vtt => "-c copy -f webvtt",
            Self::Ass => "-c copy -f ass",
            Self::Disc => "-c copy -f sup",
            Self::Told => "-c:s ass -f ass",
            Self::Dvd => "-c:s dvdsub -f matroska",
        }
    }
}

/// Writes tracks into files of their own, all while the video is read once. Returns what FFmpeg says of damage.
pub fn take_out(
    video: &Path,
    wanted: &[(usize, Shape, PathBuf)],
    seconds: Option<f64>,
    progress: Progress,
) -> Result<Option<String>> {
    let mut words: Vec<OsString> = Vec::new();
    for (place, shape, file) in wanted {
        let own = format!("-map 0:{place} {}", shape.words());
        words.extend(own.split(' ').map(OsString::from));
        words.push(ffmpeg::file(file));
    }
    // Files of subtitles alone keep their times; those of a video count from its first picture.
    ffmpeg::split(&Input::whole(video), &words, seconds, progress)
}

/// What a track consists of: how it describes itself, and its packets.
pub fn packets(file: &Path, place: usize) -> Result<(Vec<u8>, Vec<Packet>)> {
    ffmpeg::packets(&Input::whole(file), place)
}

/// Subtitles that are ready to go into a video.
pub struct Title {
    pub file: PathBuf,
    pub language: String,
    pub title: String,
    pub is_forced: bool,
    pub is_for_deaf: bool,
}

/// Whether videos of this kind can carry subtitles that a player shows or not, as its user likes.
pub fn can_carry(kind: Kind) -> bool {
    matches!(kind, Kind::Mp4 | Kind::Mov | Kind::Mkv | Kind::WebM)
}

const DATA: &str = "what is neither picture, sound nor text in the video is not there";

/// Writes the video with these subtitles. What fits into the new file is taken over as it is, and between files of one kind
/// that is all of it.
pub fn put_in(
    video: &Path,
    (from, to): (Kind, Kind),
    titles: &[Title],
    output: &Path,
    progress: Progress,
) -> Result<Vec<String>> {
    let input = Input::whole(video);
    let source = ffmpeg::probe(&input)?;
    let Recipe { words, mut losses } = if from == to { playing::as_it_is(&source, to)? } else { playing::whole(&source, to)? };
    let mut recipe: Vec<OsString> = Vec::new();
    for title in titles {
        recipe.extend(["-protocol_whitelist", "file", "-i"].map(OsString::from));
        recipe.push(ffmpeg::file(&title.file));
    }
    let kept = words.iter().filter(|word| word.starts_with("-c:s")).count();
    recipe.extend(words.iter().map(OsString::from));
    let is_first = !source.subtitles().any(|stream| stream.disposition.default == 1);
    for (at, title) in titles.iter().enumerate() {
        let place = kept + at;
        recipe.extend(
            [format!("-map {}:0 -c:s:{place} copy", at + 1)].iter().flat_map(|words| words.split(' ')).map(OsString::from),
        );
        let marks = [(is_first && at == 0, "default"), (title.is_forced, "forced"), (title.is_for_deaf, "hearing_impaired")];
        let marks: Vec<_> = marks.into_iter().filter(|(is_so, _)| *is_so).map(|(_, mark)| mark).collect();
        let marks = if marks.is_empty() { "0".to_owned() } else { marks.join("+") };
        recipe.extend([format!("-disposition:s:{place}"), marks].map(OsString::from));
        for (name, value) in [("language", &title.language), ("title", &title.title)] {
            if !value.is_empty() {
                recipe.extend([format!("-metadata:s:s:{place}"), format!("{name}={value}")].map(OsString::from));
            }
        }
    }
    let shape = playing::shape(to).ok_or(Error::Broken)?;
    let at_once = if to == Kind::Mp4 { PLAYS_AT_ONCE } else { "" };
    recipe.extend([shape, at_once].iter().flat_map(|words| words.split_whitespace()).map(OsString::from));
    let complaint = ffmpeg::run(&input, &recipe, Some(output), source.seconds(), progress)?;
    if source.has_data() && losses.iter().all(|loss| loss != DATA) {
        losses.push(DATA.to_owned());
    }
    if Kind::of(output)? != Some(to) {
        return Err(Error::Broken);
    }
    let damage = complaint.map(|words| format!("parts of the file could not be read: {words}"));
    Ok(losses.into_iter().chain(damage).collect())
}
