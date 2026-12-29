//! Settings for what plays: sound and video.

use std::cell::Cell;
use std::fs;
use std::ops::ControlFlow;
use std::path::Path;

use crate::error::{Error, Result};
use crate::kind::{Family, Kind};

use super::Made;
use super::edits;
use super::ffmpeg::{self, Input, Progress, Source, Stream, Stretch};
use super::gif::{self, Loss};
use super::screen::Screen;

/// What FFmpeg is told between the source and the result, and what the result will lack.
#[derive(Debug, Default)]
pub struct Recipe {
    pub words: Vec<String>,
    pub losses: Vec<String>,
}

impl Recipe {
    pub fn say(&mut self, words: &str) {
        self.words.extend(words.split_whitespace().map(str::to_owned));
    }

    fn lose(&mut self, what: &str) {
        if self.losses.iter().all(|loss| loss != what) {
            self.losses.push(what.to_owned());
        }
    }
}

/// How one kind of file keeps its sound or its video.
struct Track {
    /// Taken over as they are, without a loss.
    fits: &'static [&'static str],
    /// The settings for everything else.
    made: &'static str,
}

const ANY: &[&str] = &["*"];
/// FFmpeg takes tags over by itself, but drops the day of recording unless it is told.
pub const ALL_TAGS: &str = "-map_metadata 0";

pub const ONE_SOUND: &str = "only the first of its sound tracks is there";
const ONE_VIDEO: &str = "only the first of its video tracks is there";
pub const FEWER_SOUNDS: &str = "some of its sound tracks are not there";
const LESS_DEEP: &str = "each sample of its sound has 24 bits now, it had more";
const NEW_PICTURES: &str = "the video is compressed once more, because this kind of file can begin only with certain pictures";
pub const NO_SUBTITLES: &str = "subtitles are not there";
pub const FEWER_SUBTITLES: &str = "some of its subtitles are not there";
pub const NOT_BRIGHT: &str = "HDR colours became ordinary ones";
/// Its other way of searching sounds worse at almost every size.
pub const AAC: &str = "aac -aac_coder fast";
const OPUS: &str = "libopus";
const H264: &str = "libx264 -crf 20 -preset slow -pix_fmt yuv420p";

fn sound(kind: Kind) -> Option<Track> {
    let (fits, made): (&[&str], &str) = match kind {
        Kind::Mp3 => (&["mp3"], "libmp3lame -q:a 0"),
        Kind::M4a => (&["aac", "alac"], AAC),
        Kind::Aac => (&["aac"], AAC),
        Kind::Wav => (&[], "pcm_s16le"),
        Kind::Aiff => (&[], "pcm_s16be"),
        Kind::Flac => (&["flac"], "flac"),
        Kind::Ogg => (&["opus", "vorbis"], OPUS),
        Kind::Mp4 => (&["aac", "mp3"], AAC),
        Kind::Mov => (&["aac", "mp3", "alac", "pcm_s16le", "pcm_s24le"], AAC),
        Kind::Mkv => (ANY, "flac"),
        Kind::WebM => (&["opus", "vorbis"], OPUS),
        Kind::Avi => (&["mp3", "pcm_s16le"], "libmp3lame -q:a 0"),
        _ => return None,
    };
    Some(Track { fits, made })
}

fn video(kind: Kind) -> Option<Track> {
    let (fits, made): (&[&str], &str) = match kind {
        Kind::Mp4 => (&["h264"], H264),
        Kind::Mov => (&["h264", "hevc", "prores"], H264),
        Kind::Mkv => (ANY, H264),
        Kind::WebM => (&["vp8", "vp9", "av1"], "libvpx-vp9 -crf 31 -b:v 0 -deadline good -cpu-used 1 -row-mt 1 -pix_fmt yuv420p"),
        Kind::Avi => (&["mpeg4", "mjpeg"], "mpeg4 -q:v 3 -pix_fmt yuv420p"),
        _ => return None,
    };
    Some(Track { fits, made })
}

/// The settings for text subtitles; the others are pictures and need a file that carries them.
fn subtitles(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::Mp4 | Kind::Mov => Some("mov_text"),
        Kind::Mkv => Some("srt"),
        Kind::WebM => Some("webvtt"),
        _ => None,
    }
}

/// Moves the table of contents to the front, so that a website can play the file while it still arrives.
/// FFmpeg writes the file a second time for it.
pub const PLAYS_AT_ONCE: &str = "-movflags +faststart";

pub fn shape(kind: Kind) -> Option<&'static str> {
    Some(match kind {
        Kind::Mp3 => "-id3v2_version 3 -f mp3",
        Kind::M4a => "-f ipod",
        Kind::Aac => "-f adts",
        Kind::Wav => "-f wav",
        Kind::Aiff => "-write_id3v2 1 -f aiff",
        Kind::Flac => "-f flac",
        Kind::Ogg => "-f ogg",
        Kind::Mp4 => "-f mp4",
        Kind::Mov => "-f mov",
        Kind::Mkv => "-f matroska",
        Kind::WebM => "-f webm",
        Kind::Avi => "-f avi",
        _ => return None,
    })
}

pub fn can(from: Kind, to: Kind) -> bool {
    let moves = from.family() == Family::Video || from == Kind::Gif;
    match to.family() {
        _ if from == to => false,
        Family::Sound => matches!(from.family(), Family::Sound | Family::Video) && sound(to).is_some(),
        Family::Video => moves && video(to).is_some(),
        _ => to == Kind::Gif && from.family() == Family::Video,
    }
}

/// Whether a part of a sound or a video can become this kind, its own too.
pub fn can_cut(from: Kind, to: Kind) -> bool {
    can(from, to) || from == to && shape(to).is_some()
}

/// What a part of a sound or a video becomes if nobody says it: the same again where that can be written.
pub fn cut_as(from: Kind) -> Kind {
    match from.family() {
        _ if shape(from).is_some() => from,
        Family::Video => Kind::Mp4,
        _ => Kind::M4a,
    }
}

pub fn convert<'a>(stretch: impl Into<Stretch<'a>>, from: Kind, to: Kind, output: &Path, progress: Progress) -> Result<Made> {
    let stretch @ Stretch { path, .. } = stretch.into();
    let mut input = Input::of(stretch);
    let source = ffmpeg::probe(&input)?;
    if to == Kind::Gif {
        let cube = source.video().map(|stream| Screen::of(stream).cube_of_all(stretch, &source)).transpose()?.flatten();
        input.cube = cube.as_deref();
        return moving_picture(&input, &source, Moving::default(), output, progress);
    }
    let cut = stretch.span.map(|span| Cut::of(path, &source, (from, to), span)).transpose()?;
    let mut recipe = recipe(&source, to, cut.as_ref())?;
    // Where the video is only copied, the second writing would be most of the work.
    const LARGE: u64 = 256 * 1024 * 1024;
    let pictures = source.video().zip(video(to));
    let copied = pictures.as_ref().is_some_and(|(stream, track)| from == to || fits(track, stream));
    let made = pictures.filter(|_| !copied).map(|(stream, _)| Screen::of_a_player(stream).cube_of_all(stretch, &source));
    let cube = made.transpose()?.flatten();
    input.cube = cube.as_deref();
    if matches!(to, Kind::Mp4 | Kind::M4a) && !(copied && fs::metadata(path)?.len() > LARGE) {
        recipe.say(PLAYS_AT_ONCE);
    }
    let seconds = source.seconds();
    if let (Some((begin, length)), Some(cut)) = (&mut input.span, &cut) {
        *length += cut.more;
        if let Some(key) = &cut.key {
            // It is read from a little earlier, and all is left out up to the picture that it begins with.
            let earlier = (*begin - AHEAD).max(0.0);
            recipe.say(&format!("-ss {:.6}", (key.second - key.lead.max(HAIR)).max(0.0) - earlier));
            if key.lead > 0.0 {
                let tracks = [("v:0", 1), ("a", source.sounds().count()), ("s", source.subtitles().count())];
                for (which, _) in tracks.into_iter().filter(|&(_, count)| count > 0) {
                    recipe.say(&format!(r"-bsf:{which} noise=drop=lt(pts*tb\,{:.6})", key.lead - HAIR));
                }
                recipe.say(&format!("-output_ts_offset -{:.6}", key.lead));
            }
            *length += *begin - earlier;
            *begin = earlier;
        }
    }
    let complaint = ffmpeg::run(&input, &recipe.words, Some(output), seconds, progress)?;
    let mut losses = recipe.losses;
    if let Some(cut) = cut {
        if let Some(seconds) = seconds.filter(|_| cut.has_list) {
            edits::end_after(output, seconds)?;
        }
        losses.extend(cut.unseen.map(|seconds| {
            if seconds < 0.1 {
                return "less than a tenth of a second before its beginning stays in the file, though players do not show it"
                    .into();
            }
            format!("{seconds:.1} seconds before its beginning stay in the file, though players do not show them")
        }));
    }
    Ok(Made { losses, complaint, ..Made::default() })
}

/// How a part of a sound or a video is taken out of it.
struct Cut {
    /// The part stays the kind it is of, so every track can stay as it is.
    is_same: bool,
    /// The result has a list of what players show, so that its pictures can begin earlier and end later.
    has_list: bool,
    /// The video has to be written anew to begin with the picture it should.
    is_new: bool,
    /// The video is copied from this picture on. FFmpeg could jump to an earlier one.
    key: Option<Key>,
    /// So many seconds more are read, for pictures that are shown before others and come after them.
    more: f64,
    /// So many seconds before the beginning go along, since the first pictures are made of those.
    unseen: Option<f64>,
}

/// A picture that a file can be entered at.
struct Key {
    /// When it is shown.
    second: f64,
    /// It is read at most so much earlier than it is shown, and nothing else that can be entered at lies in between. What is
    /// seen, heard and said in that time has to go.
    lead: f64,
}

/// So many seconds before a picture are read to be sure to come to it.
const AHEAD: f64 = 10.0;

/// Times in files are rounded by less than this.
const HAIR: f64 = 0.0006;

impl Cut {
    fn of(path: &Path, source: &Source, (from, to): (Kind, Kind), (begin, _): (f64, f64)) -> Result<Self> {
        let is_same = from == to;
        let has_list = matches!(to, Kind::Mp4 | Kind::Mov | Kind::M4a);
        let mut cut = Self { is_same, has_list, is_new: false, key: None, more: 0.0, unseen: None };
        let Some((stream, track)) = source.video().zip(video(to)) else { return Ok(cut) };
        if !(is_same || fits(&track, stream)) {
            cut.has_list = false;
            return Ok(cut);
        }
        let picture = 1.0 / stream.rate().unwrap_or(25.0);
        let moment = source.begins() + begin;
        // Where the file does not tell, nobody can say that it begins there.
        let before = |moment: f64| -> Result<f64> {
            let entry = ffmpeg::entries(path, stream.index, &[moment])?.first().copied();
            Ok(entry.map_or(f64::INFINITY, |entry| moment - entry))
        };
        let early = source.jumps_early();
        let first = before(moment)?;
        if first > picture / 2.0 {
            cut.is_new = !has_list;
            let unseen = if has_list && early > 0.0 { early + before(moment - early)? } else { first };
            cut.unseen = Some(unseen).filter(|unseen| has_list && unseen.is_finite());
        } else if begin > 0.0 && (early > 0.0 || !has_list) {
            let waits = stream.waits();
            // Some files tell one picture less than they wait for.
            let lead = if waits > 0 { picture * (f64::from(waits) + 1.5) } else { 0.0 };
            let second = begin - first;
            cut.key = Some(Key { second, lead: lead.min(second) });
        }
        if has_list {
            cut.more = (picture * 20.0).min(1.0);
        }
        Ok(cut)
    }
}

/// The settings for a video that stays as it was but has to be written anew: hardly to be told from the first, and with all
/// its colours.
fn again(stream: &Stream, to: Kind) -> String {
    let dots = if stream.pix_fmt.is_empty() { "yuv420p" } else { &stream.pix_fmt };
    let writer = match stream.codec.as_str() {
        "hevc" => "libx265 -crf 14 -preset medium -x265-params log-level=none",
        "vp8" | "vp9" | "av1" => "libvpx-vp9 -crf 15 -b:v 0 -deadline good -cpu-used 1 -row-mt 1",
        "mpeg4" if to == Kind::Avi => "mpeg4 -q:v 2",
        "h264" => "libx264 -crf 14 -preset slow",
        _ => {
            return if to == Kind::Avi {
                "mpeg4 -q:v 2 -pix_fmt yuv420p".into()
            } else {
                "libx264 -crf 14 -preset slow -pix_fmt yuv420p".into()
            };
        }
    };
    format!("{writer} -pix_fmt {dots}")
}

/// Every track is copied, whatever it is packed with.
pub fn as_it_is(source: &Source, to: Kind) -> Result<Recipe> {
    let mut recipe = Recipe::default();
    if source.video().is_none() {
        return Err(Error::Lacks("video"));
    }
    recipe.say(ALL_TAGS);
    recipe.say("-c copy");
    let mut kept = 0;
    for stream in source.playable() {
        recipe.say(&format!("-map 0:{}", stream.index));
        if source.subtitles().any(|title| title.index == stream.index) {
            recipe.say(&format!("-c:s:{kept} copy"));
            kept += 1;
        }
    }
    if to == Kind::Mkv {
        recipe.say("-map 0:t?");
    }
    Ok(recipe)
}

fn recipe(source: &Source, to: Kind, cut: Option<&Cut>) -> Result<Recipe> {
    let mut recipe = match (to.family(), cut) {
        (Family::Sound, None) => only_sound(source, to, None, true)?,
        (Family::Sound, Some(cut)) => {
            let mut recipe = only_sound(source, to, None, true)?;
            // Without a loss either way, and only a new one begins with the very moment.
            match source.sounds().next() {
                Some(stream) if cut.is_same && stream.codec.starts_with("pcm_") => recipe.say(&format!("-c:a {}", stream.codec)),
                _ if to == Kind::Flac => recipe.say("-c:a flac"),
                _ => {}
            }
            recipe
        }
        (_, Some(cut)) if cut.is_same => as_it_is(source, to)?,
        _ => whole(source, to)?,
    };
    if let Some(cut) = cut {
        if let Some(stream) = source.video().filter(|_| cut.is_new) {
            recipe.say(&format!("-c:v:0 {}", again(stream, to)));
            recipe.lose(NEW_PICTURES);
        }
        if !cut.has_list {
            recipe.say("-copypriorss:a 0 -copypriorss:s 0");
        }
    }
    recipe.say(shape(to).ok_or(Error::Broken)?);
    Ok(recipe)
}

/// The settings for the sound alone; `sized` are other ones than usual for how many bits it takes.
pub fn only_sound(source: &Source, to: Kind, sized: Option<&str>, with_cover: bool) -> Result<Recipe> {
    let mut recipe = Recipe::default();
    let stream = source.sounds().next().ok_or(Error::Lacks("sound"))?;
    if source.sounds().count() > 1 {
        recipe.lose(ONE_SOUND);
    }
    match sized {
        Some(sized) => {
            let track = sound(to).ok_or(Error::Broken)?;
            let encoder = if track.made == AAC { AAC } else { track.made.split(' ').next().unwrap_or_default() };
            recipe.say(&format!("-map 0:{} -c:a {encoder} {sized} -filter:a {}", stream.index, steps(&track, to)));
        }
        None => add_sound(stream, (0, 0), to, &mut recipe),
    }
    recipe.say(&tags(stream, 0));
    match source.cover() {
        Some(cover) if with_cover && matches!(to, Kind::Mp3 | Kind::M4a | Kind::Flac) => {
            recipe.say(&format!("-map 0:{} -c:v copy -disposition:v:0 attached_pic", cover.index));
        }
        Some(_) => recipe.lose("the cover picture is not there"),
        None => {}
    }
    Ok(recipe)
}

/// Takes over the title and the artist of a sound, which is in the file of this number.
pub fn tags(stream: &Stream, file: usize) -> String {
    // Ogg keeps them with the sound, the others with the file.
    let is_beside = matches!(stream.codec.as_str(), "opus" | "vorbis");
    if is_beside { format!("-map_metadata {file}:s:a:0") } else { format!("-map_metadata {file}") }
}

pub fn whole(source: &Source, to: Kind) -> Result<Recipe> {
    let mut recipe = Recipe::default();
    let stream = source.video().ok_or(Error::Lacks("video"))?;
    let track = video(to).ok_or(Error::Broken)?;
    recipe.say(ALL_TAGS);
    if fits(&track, stream) {
        recipe.say(&format!("-map 0:{} -c:v copy", stream.index));
        if stream.codec == "hevc" && to == Kind::Mov {
            recipe.say("-tag:v hvc1");
        }
    } else {
        let screen = Screen::of_a_player(stream);
        recipe.words.extend(screen.words(&screen.marks(to)));
        recipe.say("-c:v");
        recipe.say(track.made);
        let made = track.made.split(' ').next().unwrap_or_default();
        recipe.lose(&format!(
            "the video was compressed again, from {} to {}, so a little of it is lost",
            called(&stream.codec),
            called(made)
        ));
        if screen.is_bright() {
            recipe.lose(NOT_BRIGHT);
        }
    }
    // What is copied needs no settings of its own, so others can lie beside it.
    let is_copied = fits(&track, stream);
    for other in source.videos().skip(1) {
        if is_copied && to == Kind::Mkv && fits(&track, other) {
            recipe.say(&format!("-map 0:{}", other.index));
        } else {
            recipe.lose(ONE_VIDEO);
        }
    }
    for (place, stream) in source.sounds().enumerate() {
        add_sound(stream, (0, place), to, &mut recipe);
    }
    let (kept, are_all) = titles(source, to);
    recipe.say(&with_titles(&kept));
    if !are_all {
        recipe.lose(NO_SUBTITLES);
    }
    Ok(recipe)
}

/// A track of subtitles that goes along: its number in the file, and what writes it.
pub type Kept = (usize, &'static str);

/// The subtitles that such a file can hold, and whether these are all.
pub fn titles(source: &Source, to: Kind) -> (Vec<Kept>, bool) {
    let mut kept = Vec::new();
    for stream in source.subtitles() {
        let words = matches!(stream.codec.as_str(), "subrip" | "srt" | "ass" | "ssa" | "mov_text" | "webvtt" | "text");
        match subtitles(to) {
            Some(_) if to == Kind::Mkv && stream.codec != "mov_text" => kept.push((stream.index, "copy")),
            Some(made) if words => kept.push((stream.index, made)),
            _ => {}
        }
    }
    let are_all = kept.len() == source.subtitles().count();
    (kept, are_all)
}

pub fn with_titles(kept: &[Kept]) -> String {
    let one = |(place, (index, writer)): (usize, &Kept)| format!("-map 0:{index} -c:s:{place} {writer} ");
    kept.iter().enumerate().map(one).collect()
}

/// How people call what a video is compressed with, or what does that.
fn called(codec: &str) -> String {
    match codec {
        "h264" | "libx264" => "H.264".into(),
        "vp9" | "libvpx-vp9" => "VP9".into(),
        "mpeg4" => "MPEG-4".into(),
        "mpeg2video" => "MPEG-2".into(),
        "mpeg1video" => "MPEG-1".into(),
        "prores" => "ProRes".into(),
        "theora" => "Theora".into(),
        "mjpeg" => "Motion JPEG".into(),
        "flv1" => "Flash Video".into(),
        "rawvideo" => "plain pictures".into(),
        other => other.to_uppercase(),
    }
}

fn fits(track: &Track, stream: &Stream) -> bool {
    // Ten-bit and 4:2:2 H.264 opens in few players.
    let plain = stream.codec != "h264" || matches!(stream.pix_fmt.as_str(), "yuv420p" | "yuvj420p");
    track.fits == ANY && stream.codec != "gif" || track.fits.contains(&stream.codec.as_str()) && plain
}

/// The sound becomes the one in this place of the result; it comes from the file of this number.
pub fn add_sound(stream: &Stream, (file, place): (usize, usize), to: Kind, recipe: &mut Recipe) {
    let Some(track) = sound(to) else { return };
    recipe.say(&format!("-map {file}:{} -c:a:{place}", stream.index));
    if track.fits == ANY || track.fits.contains(&stream.codec.as_str()) {
        return recipe.say("copy");
    }
    match track.made {
        plain @ ("pcm_s16le" | "pcm_s16be") => recipe.say(&plain.replace("s16", stream.numbers())),
        made => recipe.say(&made.replace("-q:a", &format!("-q:a:{place}"))),
    }
    if track.made == "flac" && !matches!(stream.numbers(), "s16" | "s24") {
        recipe.lose(LESS_DEEP);
    }
    if matches!(track.made, AAC | OPUS) {
        recipe.say(&format!("-b:a:{place} {}k", 96 * stream.channels.clamp(1, 8)));
    }
    // Above what can be heard, single bits hold only noise.
    let quiet = if stream.is_dsd() { ",aresample=88200:filter_size=128:cutoff=0.95" } else { "" };
    recipe.say(&format!("-filter:a:{place} {}{quiet}", steps(&track, to)));
}

/// What a sound goes through before it is written.
fn steps(track: &Track, to: Kind) -> String {
    // Some decoders tell a first moment later than zero. Beside a video it counts; a sound alone would begin with a gap.
    let start = if to.family() == Family::Sound { "asetpts=PTS-STARTPTS" } else { "anull" };
    let places = if track.made == OPUS { ",aformat=channel_layouts=7.1|5.1|stereo|mono" } else { "" };
    format!("{start}{places}")
}

/// How a video becomes a GIF.
#[derive(Clone, Copy)]
pub struct Moving {
    pub widest: u32,
    pub each_second: u32,
    pub loss: Loss,
    /// It is given up as soon as it has more bytes.
    pub most: u64,
}

impl Default for Moving {
    fn default() -> Self {
        Self { widest: 640, each_second: 15, loss: Loss { unseen: 1, is_tight: false }, most: u64::MAX }
    }
}

/// With the cube of the video beside it. `Error::TooSmall` guesses how many bytes it would have taken.
pub fn moving_picture(input: &Input, source: &Source, how: Moving, output: &Path, progress: Progress) -> Result<Made> {
    let Moving { widest, each_second, loss, most } = how;
    let stream = source.video().ok_or(Error::Lacks("video"))?;
    let screen = Screen::of(stream);
    let steps = screen.inlet(&format!(",fps={each_second},scale='min({widest},iw)':-1"));
    let filters = ["-filter_complex".into(), format!("{steps},format=rgba")];
    let begins = |number: usize| (number as u32 * 100 + each_second / 2) / each_second;
    let shown = |number| Some(begins(number + 1) - begins(number));
    let all = source.seconds().map(|seconds| seconds * f64::from(each_second));
    let done = |number: usize| all.map(|all| (number as f64 / all).clamp(0.001, 1.0));
    let too_many = Cell::new(None);
    let go_on = |number: usize, bytes: u64| {
        if bytes > most {
            too_many.set(Some((bytes as f64 / done(number).unwrap_or(0.5)) as u64));
            return ControlFlow::Break(());
        }
        progress(done(number).unwrap_or(0.0) as f32)
    };
    let complaint = gif::write(input, &filters, shown, (loss, 0), output, go_on);
    if let Some(bytes) = too_many.get() {
        return Err(Error::TooSmall(bytes));
    }
    let bright = screen.is_bright().then_some(NOT_BRIGHT);
    let rate = stream.rate().map_or(each_second, |rate| each_second.min(rate.round() as u32));
    let mut losses = vec![format!("a GIF has no sound, {rate} pictures a second and at most 640 dots across")];
    losses.extend(bright.map(str::to_owned));
    Ok(Made { losses, complaint: complaint?, ..Made::default() })
}
