use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::ops::ControlFlow;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::{Mutex, PoisonError};
use std::thread::{self, ScopedJoinHandle};
use std::time::SystemTime;

use serde::Deserialize;

use crate::error::{Error, Result};

use super::bright::SIDE;

/// Hears how far the work is, from 0 to 1, and says whether to go on.
pub type Progress<'a> = &'a (dyn Fn(f32) -> ControlFlow<()> + Sync);

/// A sound or a video, or only a part of it.
#[derive(Clone, Copy)]
pub struct Stretch<'a> {
    pub path: &'a Path,
    /// The second it begins with, and how many follow.
    pub span: Option<(f64, f64)>,
    /// The only one of its sound tracks that is wanted, counted from 0.
    pub sound: Option<usize>,
}

impl<'a, P: AsRef<Path> + ?Sized> From<&'a P> for Stretch<'a> {
    fn from(path: &'a P) -> Self {
        Self { path: path.as_ref(), span: None, sound: None }
    }
}

impl Stretch<'_> {
    /// Where a piece of it lies in the file.
    pub fn piece(&self, (begin, length): (f64, f64)) -> (f64, f64) {
        (self.span.map_or(0.0, |(first, _)| first) + begin, length)
    }
}

/// Has no reader of its own, only a decoder.
pub const TGA: &str = "targa";

/// A file and, where its name must not decide, how it is read.
pub struct Input<'a> {
    pub path: &'a Path,
    /// What is read in place of the file.
    pub bytes: Option<&'a [u8]>,
    pub reader: Option<&'static str>,
    /// What the bytes are if they are only values: how FFmpeg calls that, and how wide and high the picture is.
    pub raw: Option<(&'static str, usize, usize)>,
    /// The second it begins with, and how many follow.
    pub span: Option<(f64, f64)>,
    /// The only one of its sound tracks that is wanted, counted from 0.
    pub sound: Option<usize>,
    /// A picture of `bright::SIDE` dots each way that comes second, two bytes for each number. The first is a file then.
    pub cube: Option<&'a [u8]>,
}

impl<'a> Input<'a> {
    pub fn whole(path: &'a Path) -> Self {
        Self { path, bytes: None, reader: None, raw: None, span: None, sound: None, cube: None }
    }

    pub fn of(stretch: Stretch<'a>) -> Self {
        Self { span: stretch.span, sound: stretch.sound, ..Self::whole(stretch.path) }
    }

    /// Only files of this computer are read, whatever a file asks for.
    fn name(&self, command: &mut Command) {
        command.args(["-protocol_whitelist", if self.bytes.is_some() { "pipe" } else { "file" }]);
        if self.reader == Some(TGA) {
            // Its reader looks for the end of a picture and finds none, so it is told how long that is.
            let length = self
                .bytes
                .map_or_else(|| std::fs::metadata(self.path).map_or(0, |about| about.len()), |bytes| bytes.len() as u64);
            command.args(["-f", "image2pipe", "-c:v", TGA, "-frame_size", &length.to_string()]);
        } else if let Some(reader) = self.reader {
            command.args(["-f", reader]);
        }
        if let Some((dots, width, height)) = self.raw {
            command.args(["-f", "rawvideo", "-pix_fmt", dots, "-video_size", &format!("{width}x{height}")]);
        }
        // Out of a pipe it would take a TIFF in pieces, each for a picture of its own.
        if let (Some("tiff_pipe"), Some(bytes)) = (self.reader, self.bytes) {
            command.args(["-frame_size", &bytes.len().to_string()]);
        }
        if let Some((begin, length)) = self.span {
            // An AVI that is told to jump to its very beginning can miss its first picture.
            if begin > 0.0 {
                command.args(["-ss", &begin.to_string()]);
            }
            command.args(["-t", &(length + begin.min(0.0)).to_string()]);
        }
        // Older videos do not say when every picture is shown, and others must be told.
        command.args(["-fflags", "+genpts"]);
        match self.bytes {
            Some(_) => command.args(["-i", "pipe:0"]).stdin(Stdio::piped()),
            None => command.arg("-i").arg(file(self.path)),
        };
    }

    fn name_cube(&self, command: &mut Command) {
        if self.cube.is_some() {
            command.args(["-protocol_whitelist", "pipe", "-f", "rawvideo", "-pix_fmt", "rgb48le"]);
            command.args(["-video_size", &format!("{SIDE}x{SIDE}"), "-i", "pipe:0"]).stdin(Stdio::piped());
        }
    }

    fn feed(&self, mouth: Option<ChildStdin>) -> Result<()> {
        mouth.zip(self.bytes.or(self.cube)).map_or(Ok(()), |(mouth, bytes)| pour(mouth, bytes))
    }
}

/// A reader that closes the pipe has read enough. After any other end it has only a part, and could take that for all.
fn pour(mut mouth: impl Write, bytes: &[u8]) -> Result<()> {
    /// Windows needs memory of its own for as much as is written at once.
    const AT_ONCE: usize = 1 << 20;
    /// What it says when it has none.
    const NO_RESOURCES: i32 = 1450;
    for part in bytes.chunks(AT_ONCE) {
        match mouth.write_all(part) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => break,
            Err(error) if error.kind() == io::ErrorKind::OutOfMemory || error.raw_os_error() == Some(NO_RESOURCES) => {
                return Err(Error::NoMemory);
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

/// How the feeding ended, once the reader has.
fn fed(feeding: ScopedJoinHandle<Result<()>>) -> Result<()> {
    feeding.join().unwrap_or(Err(Error::Broken))
}

#[derive(Debug, Default, Deserialize)]
pub struct Source {
    #[serde(default)]
    pub streams: Vec<Stream>,
    #[serde(default)]
    stream_groups: Vec<Group>,
    #[serde(default)]
    format: Format,
}

#[derive(Debug, Default, Deserialize)]
struct Format {
    duration: Option<String>,
    start_time: Option<String>,
    format_name: Option<String>,
}

/// Streams that are parts of one whole.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Group {
    index: usize,
    #[serde(rename = "type")]
    kind: String,
    disposition: Disposition,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Stream {
    pub index: usize,
    pub width: u32,
    pub height: u32,
    codec_type: String,
    #[serde(rename = "codec_name")]
    pub codec: String,
    codec_tag_string: String,
    pub pix_fmt: String,
    pub color_transfer: String,
    pub color_primaries: String,
    pub color_space: String,
    field_order: String,
    duration: String,
    nb_frames: String,
    has_b_frames: u32,
    pub channels: u32,
    bits_per_raw_sample: String,
    sample_fmt: String,
    avg_frame_rate: String,
    r_frame_rate: String,
    pub disposition: Disposition,
    side_data_list: Vec<SideData>,
    tags: HashMap<String, String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct SideData {
    rotation: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Disposition {
    pub default: u8,
    attached_pic: u8,
    pub forced: u8,
    pub hearing_impaired: u8,
    pub comment: u8,
}

impl Source {
    pub fn seconds(&self) -> Option<f64> {
        self.format.duration.as_ref()?.parse().ok()
    }

    /// Whether FFmpeg has to guess when the pictures of this stream are shown, and says so too late: an AVI does not tell that
    /// they lie in another order.
    pub fn is_late(&self, stream: &Stream) -> bool {
        self.format.format_name.as_deref() == Some("avi") && stream.has_b_frames > 0
    }

    /// FFmpeg jumps so many seconds before the moment that it is told, in files that name pictures by when they are read and
    /// have some that are read before they are shown.
    pub fn jumps_early(&self) -> f64 {
        let is_told_by_showing = self.format.format_name.as_deref().is_some_and(|name| name.starts_with("mov,"));
        let is_mixed = self.streams.iter().any(|stream| stream.has_b_frames > 0);
        if is_mixed && !is_told_by_showing { 3.0 / 23.0 } else { 0.0 }
    }

    /// The time that the file tells for its first moment, in seconds.
    pub fn begins(&self) -> f64 {
        self.format.start_time.as_ref().and_then(|time| time.parse().ok()).unwrap_or(0.0)
    }

    /// When the first of its streams begins, in thousandths of a second.
    pub fn begin(&self) -> i64 {
        self.format.start_time.as_deref().map_or(0, thousandths)
    }

    /// All that a player shows or lets sound, covers too.
    pub fn playable(&self) -> impl Iterator<Item = &Stream> {
        let is_one = |stream: &&Stream| ["video", "audio", "subtitle"].contains(&stream.codec_type.as_str());
        self.streams.iter().filter(is_one).filter(|stream| !stream.codec.is_empty())
    }

    pub fn has_fonts(&self) -> bool {
        self.of("attachment").any(|stream| matches!(stream.codec.as_str(), "ttf" | "otf"))
    }

    /// Whether there is more than plays: where a camera was, say. The names of chapters and the time of day are written anew.
    pub fn has_data(&self) -> bool {
        let is_known = |stream: &Stream| matches!(stream.codec_tag_string.as_str(), "text" | "tmcd");
        self.streams.iter().any(|stream| stream.codec_type == "data" && !is_known(stream))
    }

    fn of<'a>(&'a self, kind: &'static str) -> impl Iterator<Item = &'a Stream> {
        self.streams.iter().filter(move |stream| stream.codec_type == kind && !stream.codec.is_empty())
    }

    pub fn videos(&self) -> impl Iterator<Item = &Stream> {
        self.of("video").filter(|stream| stream.disposition.attached_pic == 0)
    }

    pub fn video(&self) -> Option<&Stream> {
        self.videos().next()
    }

    /// The group whose tiles make up the picture, as phones cut theirs.
    pub fn grid(&self) -> Option<usize> {
        let grids = || self.stream_groups.iter().filter(|group| group.kind == "Tile Grid");
        grids().find(|group| group.disposition.default == 1).or(grids().next()).map(|group| group.index)
    }

    pub fn cover(&self) -> Option<&Stream> {
        self.of("video").find(|stream| stream.disposition.attached_pic == 1)
    }

    pub fn sounds(&self) -> impl Iterator<Item = &Stream> {
        self.of("audio")
    }

    pub fn subtitles(&self) -> impl Iterator<Item = &Stream> {
        self.of("subtitle")
    }
}

fn thousandths(seconds: &str) -> i64 {
    seconds.parse::<f64>().map_or(0, |seconds| (seconds * 1000.0).round() as i64)
}

impl Stream {
    pub fn tag(&self, name: &str) -> &str {
        self.tags.iter().find(|(own, _)| own.eq_ignore_ascii_case(name)).map_or("", |(_, value)| value)
    }

    /// How many pictures are read before the first one is shown, since they lie in another order.
    pub fn waits(&self) -> u32 {
        self.has_b_frames
    }

    /// Width and height as it is shown.
    pub fn upright(&self) -> (u32, u32) {
        let lies = self.side_data_list.iter().any(|data| data.rotation.abs() % 180.0 == 90.0);
        if lies { (self.height, self.width) } else { (self.width, self.height) }
    }

    pub fn seconds(&self) -> Option<f64> {
        self.duration.parse().ok()
    }

    /// How many pictures it has, if the file tells.
    pub fn count(&self) -> usize {
        self.nb_frames.parse().unwrap_or(0)
    }

    /// Whether it says that the lines of two moments lie in each picture.
    pub fn is_woven(&self) -> bool {
        matches!(self.field_order.as_str(), "tt" | "bb" | "tb" | "bt")
    }

    /// Whether it keeps red, green and blue as they are.
    pub fn is_drawn(&self) -> bool {
        self.pix_fmt == "pal8" || ["rgb", "bgr", "gbr"].iter().any(|order| self.pix_fmt.contains(order))
    }

    /// Whether it keeps lightness and colours apart, and nobody wrote down how.
    pub fn is_unmarked(&self) -> bool {
        !self.is_drawn() && matches!(self.color_space.as_str(), "" | "unknown")
    }

    /// Pictures a second.
    pub fn rate(&self) -> Option<f64> {
        let read = |text: &str| {
            let (whole, part) = text.split_once('/')?;
            Some(whole.parse::<f64>().ok()? / part.parse::<f64>().ok()?).filter(|&rate| rate > 0.0 && rate < 1000.0)
        };
        read(&self.avg_frame_rate).or_else(|| read(&self.r_frame_rate))
    }

    /// Whether it is a sound of single bits, millions of them every second.
    pub fn is_dsd(&self) -> bool {
        self.codec.starts_with("dsd_")
    }

    /// The plain numbers that hold each of its samples whole, as FFmpeg calls them.
    pub fn numbers(&self) -> &'static str {
        let is = |start: &str| self.codec.starts_with(start);
        match self.bits_per_raw_sample.parse::<u32>() {
            _ if !self.is_deep_sound() => "s16",
            _ if self.is_dsd() => "s24",
            _ if is("pcm_f64") => "f64",
            _ if is("pcm_f32") => "f32",
            _ if is("pcm_s32") || is("pcm_u32") => "s32",
            Ok(25..) if self.sample_fmt.starts_with("s32") => "s32",
            _ => "s24",
        }
    }

    pub fn is_deep_sound(&self) -> bool {
        self.is_dsd()
            || self.bits_per_raw_sample.parse().is_ok_and(|bits: u32| bits > 16)
            || self.sample_fmt.starts_with("s32")
            || self.codec.starts_with("pcm_") && !self.sample_fmt.starts_with("s16") && !self.sample_fmt.starts_with("u8")
    }
}

fn program(name: &'static str) -> Command {
    const NO_WINDOW: u32 = 0x0800_0000;
    let mut command = Command::new(name);
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(NO_WINDOW);
    command
}

/// The usual way is quick and rough: of a photo whose colours are half its size it makes one nearly twice as far from what it
/// was (measured: 7.9 against 4.4).
const EXACT: &str = "sws_flags=lanczos+accurate_rnd+full_chroma_int+full_chroma_inp;";

fn say<W: AsRef<OsStr>>(command: &mut Command, words: &[W]) {
    let mut is_filter = false;
    for word in words.iter().map(AsRef::as_ref) {
        if is_filter {
            let mut filter = OsString::from(EXACT);
            filter.push(word);
            command.arg(filter);
        } else {
            command.arg(word);
        }
        is_filter = word == "-filter_complex" || word == "-vf";
    }
}

fn start(mut command: Command) -> Result<Child> {
    let child = command.spawn().map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => Error::MissingPart("FFmpeg"),
        _ => error.into(),
    })?;
    tether::tie(&child)?;
    Ok(child)
}

fn finish(command: Command, input: &Input) -> Result<Output> {
    let mut child = start(command)?;
    let mouth = child.stdin.take();
    thread::scope(|scope| {
        let feeding = scope.spawn(|| input.feed(mouth));
        let run = child.wait_with_output()?;
        fed(feeding)?;
        if run.status.success() { Ok(run) } else { Err(fault(&run.stderr)) }
    })
}

/// Words for one more file beside the first; `how` stands before its name.
pub fn also(path: &Path, how: &[&str]) -> Vec<OsString> {
    let words = ["-protocol_whitelist", "file"].iter().chain(how).chain(&["-i"]);
    words.map(OsString::from).chain([file(path)]).collect()
}

/// The path as FFmpeg takes it: never as an address or an option.
pub fn file(path: &Path) -> OsString {
    let mut name = OsString::from("file:");
    name.push(path);
    name
}

/// What the last files said of themselves, as long as nobody changes them.
static TOLD: Mutex<Vec<(Known, Vec<u8>)>> = Mutex::new(Vec::new());

/// A file, how it is read, how long it is and when it was changed.
type Known = (PathBuf, Option<&'static str>, u64, SystemTime);

fn known(input: &Input) -> Option<Known> {
    let is_file = input.bytes.is_none() && input.raw.is_none();
    let about = is_file.then(|| std::fs::metadata(input.path).ok())??;
    Some((input.path.to_owned(), input.reader, about.len(), about.modified().ok()?))
}

fn told(input: &Input) -> Result<Vec<u8>> {
    const MOST: usize = 4;
    let known = known(input);
    let all = || TOLD.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, told)) = all().iter().find(|(one, _)| Some(one) == known.as_ref()) {
        return Ok(told.clone());
    }
    let mut command = program("ffprobe");
    command.args(["-v", "error", "-show_streams", "-show_stream_groups", "-show_format", "-of", "json"]);
    Input { span: None, ..*input }.name(&mut command);
    let told = finish(command, input)?.stdout;
    if let Some(known) = known {
        let mut all = all();
        all.truncate(MOST - 1);
        all.insert(0, (known, told.clone()));
    }
    Ok(told)
}

/// Of a part of a file it tells how long that is.
pub fn probe(input: &Input) -> Result<Source> {
    let mut source: Source = serde_json::from_slice(&told(input)?).map_err(|error| Error::Damaged(error.to_string()))?;
    if let Some(sound) = input.sound {
        let wanted = source.sounds().nth(sound).ok_or(Error::Lacks("such sound track"))?.index;
        source.streams.retain(|stream| stream.codec_type != "audio" || stream.index == wanted);
    }
    if let Some((begin, length)) = input.span {
        let length = source.seconds().map_or(length, |all| length.min(all - begin));
        source.format.duration = Some(length.to_string());
    }
    Ok(source)
}

/// What a stream has for one moment.
#[derive(Clone, Debug)]
pub struct Packet {
    /// In thousandths of a second.
    pub begin: i64,
    pub end: Option<i64>,
    pub bytes: Vec<u8>,
}

/// How a stream describes itself, and all its packets.
pub fn packets(input: &Input, stream: usize) -> Result<(Vec<u8>, Vec<Packet>)> {
    /// Longer ones only say that nobody knows.
    const LONGEST: i64 = 24 * 3600 * 1000;
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Told {
        packets: Vec<One>,
        streams: Vec<One>,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct One {
        pts_time: Option<String>,
        duration_time: Option<String>,
        data: String,
        extradata: String,
    }
    let mut command = program("ffprobe");
    command.args(["-v", "error", "-select_streams", &stream.to_string(), "-show_data", "-of", "json", "-show_entries"]);
    command.arg("stream=extradata:packet=pts_time,duration_time,data");
    input.name(&mut command);
    let run = finish(command, input)?;
    let told: Told = serde_json::from_slice(&run.stdout).map_err(|error| Error::Damaged(error.to_string()))?;
    let packet = |one: &One| {
        let begin = thousandths(one.pts_time.as_deref()?);
        let length = one.duration_time.as_deref().map(thousandths).filter(|length| (1..LONGEST).contains(length));
        Some(Packet { begin, end: length.map(|length| begin + length), bytes: dumped(&one.data) })
    };
    let head = told.streams.first().map(|one| dumped(&one.extradata)).unwrap_or_default();
    Ok((head, told.packets.iter().filter_map(packet).collect()))
}

/// Bytes as FFmpeg prints them: `00000010: 0000 ab01  ..`, sixteen in a line, and beside them what they look like.
fn dumped(text: &str) -> Vec<u8> {
    const DIGITS: usize = 40;
    let lines = text.lines().filter_map(|line| line.split_once(": "));
    let bytes = lines.flat_map(|(_, line)| {
        let digits: Vec<_> = line.bytes().take(DIGITS).filter_map(|sign| (sign as char).to_digit(16)).collect();
        digits.chunks_exact(2).map(|two| (two[0] << 4 | two[1]) as u8).collect::<Vec<_>>()
    });
    bytes.collect()
}

/// When each picture of a stream begins and how long it is shown, in seconds.
pub fn times(input: &Input, stream: usize) -> Result<Vec<(f64, f64)>> {
    /// As programs show one that does not tell it.
    const USUAL: f64 = 0.1;
    const HAIR: f64 = 1e-4;
    let mut command = program("ffprobe");
    command.args(["-v", "error", "-select_streams", &stream.to_string(), "-show_entries", "frame=pts_time,duration_time"]);
    command.args(["-of", "csv=p=0"]);
    // The reader begins at a picture before the part that needs no other.
    let part = match input.span {
        Some((begin, length)) => {
            let from = probe(&Input { span: None, ..*input })?.begins() + begin.max(0.0);
            let to = from + length + begin.min(0.0);
            let start = if begin > 0.0 { format!("{from:.6}") } else { String::new() };
            command.args(["-read_intervals", &format!("{start}%{to:.6}")]);
            Some((from, to))
        }
        None => None,
    };
    Input { span: None, ..*input }.name(&mut command);
    let run = finish(command, input)?;
    let mut end = 0.0;
    let time = |line: &str| {
        let mut parts = line.split(',').map(|part| part.trim().parse::<f64>().ok());
        let begin = parts.next().flatten().unwrap_or(end);
        let length = parts.next().flatten().unwrap_or(USUAL);
        end = begin + length;
        (begin, length)
    };
    let times = String::from_utf8_lossy(&run.stdout).lines().filter(|line| !line.is_empty()).map(time).collect::<Vec<_>>();
    let Some((from, to)) = part else { return Ok(times) };
    let inside = times.into_iter().filter(|(begin, _)| (from - HAIR..to - HAIR).contains(begin));
    Ok(inside.map(|(begin, length)| (begin - from, length.min(to - begin))).collect())
}

/// When the pictures of a stream begin that lie between these two moments, as the file counts its time, and the last ones
/// before them. Nothing where the file does not tell.
pub fn moments(path: &Path, stream: usize, (from, to): (f64, f64), is_late: bool) -> Result<Vec<f64>> {
    let input = Input::whole(path);
    let mut command = program("ffprobe");
    command.args(["-v", "error", "-select_streams", &stream.to_string(), "-show_entries", "packet=pts_time,dts_time,flags"]);
    // Told to jump to its very beginning, an AVI can miss its first pictures here too.
    let from = if from > 0.0 { format!("{from:.6}") } else { String::new() };
    command.args(["-read_intervals", &format!("{from}%{to:.6}"), "-of", "csv=p=0"]);
    input.name(&mut command);
    let run = finish(command, &input)?;
    let told = String::from_utf8_lossy(&run.stdout);
    let packets =
        told.lines().filter_map(|line| line.split_once(',')).filter_map(|(shown, rest)| Some((shown, rest.split_once(',')?)));
    let packets: Vec<_> = packets.filter(|(_, (_, flags))| !flags.contains('D')).collect();
    // Where it is only guessed when they are shown, the times they are read at follow each other as the pictures do.
    let tell_all = !is_late && packets.iter().all(|(shown, _)| shown.parse::<f64>().is_ok());
    let time = |&(shown, (read, _)): &(&str, (&str, &str))| if tell_all { shown } else { read }.parse().ok();
    let mut moments: Vec<f64> = packets.iter().filter_map(time).collect();
    moments.sort_by(f64::total_cmp);
    Ok(moments)
}

/// Where a reader that is sent to each of these seconds begins, as the file counts its time: at a picture that needs no other.
/// Nothing where the file does not tell all of them.
pub fn entries(path: &Path, stream: usize, seconds: &[f64]) -> Result<Vec<f64>> {
    let input = Input::whole(path);
    let mut command = program("ffprobe");
    command.args(["-v", "error", "-select_streams", &stream.to_string(), "-show_entries", "packet=pts_time,dts_time,flags"]);
    let places: Vec<_> = seconds.iter().map(|second| format!("{:.6}%+#1", second.max(0.0))).collect();
    command.args(["-read_intervals", &places.join(","), "-of", "csv=p=0"]);
    input.name(&mut command);
    let run = finish(command, &input)?;
    let told = String::from_utf8_lossy(&run.stdout);
    let entry = |line: &str| {
        let mut parts = line.split(',');
        let (shown, read, flags) = (parts.next()?, parts.next()?, parts.next()?);
        flags.contains('K').then(|| shown.parse().or_else(|_| read.parse()).ok())?
    };
    let entries: Vec<_> = told.lines().filter(|line| !line.is_empty()).map(entry).collect();
    Ok(if entries.len() == seconds.len() { entries.into_iter().collect::<Option<_>>().unwrap_or_default() } else { Vec::new() })
}

/// What FFmpeg prints when it only looks at a file.
pub fn ask(input: &Input, words: &[&str]) -> Result<String> {
    take(input, words).map(|(told, _)| String::from_utf8_lossy(&told).into_owned())
}

/// What FFmpeg writes when it is told to write it to `pipe:1`, and what to `pipe:2`, where its complaints go too.
pub fn take(input: &Input, words: &[&str]) -> Result<(Vec<u8>, String)> {
    let mut command = program("ffmpeg");
    command.args(["-v", "error", "-nostdin"]);
    input.name(&mut command);
    input.name_cube(&mut command);
    say(&mut command, words);
    let run = finish(command, input)?;
    Ok((run.stdout, String::from_utf8_lossy(&run.stderr).into_owned()))
}

/// Hands over what the recipe writes to `pipe:1` while it still comes, and returns what FFmpeg complained about.
pub fn stream(input: &Input, words: &[&str], each: &mut dyn FnMut(&[u8]) -> ControlFlow<()>) -> Result<Option<String>> {
    let mut command = program("ffmpeg");
    command.args(["-v", "error", "-nostdin"]);
    input.name(&mut command);
    input.name_cube(&mut command);
    say(&mut command, words);
    let mut child = start(command)?;
    let (mouth, told, mut complaints) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    thread::scope(|scope| {
        let feeding = scope.spawn(|| input.feed(mouth));
        let complaints = scope.spawn(move || {
            let mut text = Vec::new();
            complaints.as_mut().map(|pipe| pipe.read_to_end(&mut text));
            text
        });
        let mut told = told.ok_or(Error::Broken)?;
        let mut block = vec![0; 1 << 16];
        loop {
            let length = told.read(&mut block)?;
            if length == 0 {
                break;
            }
            if each(&block[..length]).is_break() {
                child.kill()?;
                child.wait()?;
                return Err(Error::Stopped);
            }
        }
        let status = child.wait()?;
        let complaints = complaints.join().unwrap_or_default();
        fed(feeding)?;
        if status.success() { Ok(reason(&String::from_utf8_lossy(&complaints))) } else { Err(fault(&complaints)) }
    })
}

/// Runs one conversion and gives back what FFmpeg complained about on the way. Without an `output` it only looks.
pub fn run<W: AsRef<OsStr>>(
    input: &Input,
    recipe: &[W],
    output: Option<&Path>,
    seconds: Option<f64>,
    progress: Progress,
) -> Result<Option<String>> {
    let mut command = working(input, recipe);
    match output {
        // Some writers keep all to themselves while they only look.
        Some(path) => command.args(["-abort_on", "empty_output"]).arg(file(path)),
        None => command.args(["-f", "null", "-"]),
    };
    watch(command, input, seconds, progress)
}

/// Writes pictures of red, green and blue as a Matroska film without losses.
pub fn film(
    (width, height): (usize, usize),
    rate: usize,
    count: usize,
    draw: &(dyn Fn(usize) -> Vec<u8> + Sync),
    output: &Path,
    progress: Progress,
) -> Result<()> {
    let mut command = program("ffmpeg");
    command.args(["-v", "error", "-y", "-protocol_whitelist", "pipe", "-f", "rawvideo", "-pix_fmt", "rgb24"]);
    command.args(["-video_size", &format!("{width}x{height}"), "-framerate", &rate.to_string(), "-i", "pipe:0"]);
    command.args(["-c:v", "ffv1", "-level", "3", "-pix_fmt", "bgr0", "-f", "matroska"]).arg(file(output)).stdin(Stdio::piped());
    let mut child = start(command)?;
    let (mouth, mut complaints) = (child.stdin.take(), child.stderr.take());
    thread::scope(|scope| {
        let complaints = scope.spawn(move || {
            let mut text = Vec::new();
            complaints.as_mut().map(|pipe| pipe.read_to_end(&mut text));
            text
        });
        let mut mouth = mouth.ok_or(Error::Broken)?;
        for at in 0..count {
            if progress(at as f32 / count as f32).is_break() {
                child.kill()?;
                child.wait()?;
                return Err(Error::Stopped);
            }
            pour(&mut mouth, &draw(at))?;
        }
        drop(mouth);
        let status = child.wait()?;
        if status.success() { Ok(()) } else { Err(fault(&complaints.join().unwrap_or_default())) }
    })
}

/// Writes several files in one go. The recipe names them, and it is no fault if one stays empty.
pub fn split<W: AsRef<OsStr>>(input: &Input, recipe: &[W], seconds: Option<f64>, progress: Progress) -> Result<Option<String>> {
    watch(working(input, recipe), input, seconds, progress)
}

fn working<W: AsRef<OsStr>>(input: &Input, recipe: &[W]) -> Command {
    let mut command = program("ffmpeg");
    command.args(["-v", "error", "-nostdin", "-y", "-progress", "pipe:1", "-stats_period", "0.2"]);
    input.name(&mut command);
    input.name_cube(&mut command);
    say(&mut command, recipe);
    command
}

fn watch(command: Command, input: &Input, seconds: Option<f64>, progress: Progress) -> Result<Option<String>> {
    let mut child = start(command)?;
    let (mouth, told, mut complaints) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    thread::scope(|scope| {
        let feeding = scope.spawn(|| input.feed(mouth));
        let complaints = scope.spawn(move || {
            let mut text = Vec::new();
            complaints.as_mut().map(|pipe| pipe.read_to_end(&mut text));
            text
        });
        for line in told.into_iter().flat_map(|pipe| BufReader::new(pipe).lines()) {
            let Some(done) = share(&line?, seconds) else { continue };
            if progress(done).is_break() {
                child.kill()?;
                child.wait()?;
                return Err(Error::Stopped);
            }
        }
        let status = child.wait()?;
        let complaints = complaints.join().unwrap_or_default();
        fed(feeding)?;
        match (status.success(), complaints.is_empty()) {
            (true, true) => Ok(None),
            (true, false) => Ok(reason(&String::from_utf8_lossy(&complaints))),
            (false, _) => Err(fault(&complaints)),
        }
    })
}

fn share(line: &str, seconds: Option<f64>) -> Option<f32> {
    let done: f64 = line.strip_prefix("out_time_us=")?.parse().unwrap_or(0.0);
    Some(seconds.map_or(0.0, |all| (done / 1e6 / all).clamp(0.0, 1.0)) as f32)
}

/// The file is to blame unless FFmpeg says that no memory or no room on the disk was left; that is seldom its last word.
fn fault(complaints: &[u8]) -> Error {
    let text = String::from_utf8_lossy(complaints);
    if text.contains("No space left on device") {
        return Error::Io(io::ErrorKind::StorageFull.into());
    }
    let is_short = ["Cannot allocate memory", "alloc of size", "Out of memory"].iter().any(|word| text.contains(word));
    let told = || reason(&text).unwrap_or_else(|| "FFmpeg could not read it".into());
    if is_short { Error::NoMemory } else { Error::Damaged(told()) }
}

/// The last thing FFmpeg said, without the addresses it puts before it.
pub fn reason(complaints: &str) -> Option<String> {
    let line = complaints.lines().map(str::trim).rfind(|line| !line.is_empty())?;
    Some(line.rsplit_once("] ").map_or(line, |(_, words)| words).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_share_follows_the_time_and_stays_within_bounds() {
        assert_eq!(share("out_time_us=1500000", Some(3.0)), Some(0.5));
        assert_eq!(share("out_time_us=9000000", Some(3.0)), Some(1.0));
        assert_eq!(share("out_time_us=N/A", Some(3.0)), Some(0.0));
        assert_eq!(share("out_time_us=1500000", None), Some(0.0));
        assert_eq!(share("speed=1x", Some(3.0)), None);
    }

    #[test]
    fn printed_bytes_are_read_back() {
        let text = "\n00000000: 000a 616c 6c20 7965 6c6c 6f77 3a20 6162  ..all yellow: ab\n00000010: 63                                       c\n";
        assert_eq!(dumped(text), b"\0\x0aall yellow: abc");
        assert!(dumped("").is_empty());
    }

    #[test]
    fn a_file_is_not_to_blame_when_memory_or_the_disk_runs_out() {
        let short = b"[vf#0:0 @ 0001] Terminating thread with return code -12 (Cannot allocate memory)\n[out#0 @ 0002] Nothing was written\n";
        assert!(matches!(fault(short), Error::NoMemory));
        let full = b"[out#0/mp4 @ 0001] Error writing trailer: No space left on device\nConversion failed!\n";
        assert!(matches!(fault(full), Error::Io(error) if error.kind() == io::ErrorKind::StorageFull));
        assert!(matches!(fault(b"[mov @ 0001] moov atom not found\n"), Error::Damaged(_)));
    }

    #[test]
    fn a_reader_that_got_only_a_part_is_noticed() {
        struct Mouth {
            room: usize,
            end: i32,
        }
        impl Write for Mouth {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                let taken = bytes.len().min(self.room);
                self.room -= taken;
                if taken == 0 { Err(io::Error::from_raw_os_error(self.end)) } else { Ok(taken) }
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let pour_until = |room, code| pour(Mouth { room, end: code }, &vec![7; 3 << 20]);
        const CLOSED: i32 = 109;
        const CLOSING: i32 = 232;
        const DENIED: i32 = 5;
        assert!(pour_until(3 << 20, DENIED).is_ok());
        assert!(pour_until(5000, CLOSED).is_ok());
        assert!(pour_until(5000, CLOSING).is_ok());
        assert!(matches!(pour_until(2 << 20, 1450), Err(Error::NoMemory)));
        assert!(matches!(pour_until(0, 8), Err(Error::NoMemory)));
        assert!(matches!(pour_until(5000, DENIED), Err(Error::Io(_))));
    }

    #[test]
    fn a_reason_is_the_last_line_without_its_address() {
        assert_eq!(reason("[mov @ 000001] moov atom not found\r\n\r\n").as_deref(), Some("moov atom not found"));
        assert_eq!(reason("\r\n"), None);
    }
}
