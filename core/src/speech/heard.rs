//! Writes down what is said in a sound or a video. The words are found by whisper.cpp, a program that stands with its models
//! in the folder `speech` beside this one and needs no network.

use std::fs;
use std::io::{self, BufRead, BufReader};
use std::ops::ControlFlow;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::document::Loss;
use crate::error::{Error, Result};
use crate::kind::{Family, Kind};
use crate::media::{self, Progress, Stretch};
use crate::place::Part;
use crate::subtitles::{self, Cue, Span, Subtitles};

/// How well it listens. More care takes longer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Care {
    Fast,
    #[default]
    Accurate,
    VeryAccurate,
}

impl Care {
    pub const ALL: [Self; 3] = [Self::Fast, Self::Accurate, Self::VeryAccurate];

    fn model(self) -> &'static str {
        match self {
            Self::Fast => "ggml-small-q5_1.bin",
            Self::Accurate => "ggml-large-v3-turbo-q5_0.bin",
            Self::VeryAccurate => "ggml-large-v3-q5_0.bin",
        }
    }

    /// Whether its model is here.
    pub fn is_here(self) -> bool {
        room().join(self.model()).is_file()
    }
}

const PROGRAM: &str = "whisper-cli.exe";
/// Finds where somebody speaks. Without it words are made up out of tones and noise.
const FINDER: &str = "ggml-silero-v6.2.0.bin";
/// It hears so many values a second.
const RATE: usize = 16_000;
/// A hundredth of the loudest that a sound can be.
const SILENT: u16 = 330;
const UNSURE: &str = "written down from the sound, so words may be wrong";

/// Whether what is said in it can be written down.
pub fn can(from: Kind, to: Kind) -> bool {
    from != Kind::Midi && matches!(from.family(), Family::Sound | Family::Video) && (subtitles::is(to) || to == Kind::Txt)
}

fn room() -> PathBuf {
    let beside = || Some(std::env::current_exe().ok()?.parent()?.join("speech"));
    std::env::var_os("CONVERTHING_SPEECH").map(PathBuf::from).or_else(beside).unwrap_or_default()
}

/// Writes what is said in `sound` as subtitles, or as a text in paragraphs.
pub fn write_down(
    sound: Stretch,
    to: Kind,
    care: Care,
    rate: Option<f64>,
    output: &Path,
    progress: Progress,
) -> Result<Vec<Loss>> {
    const TAKEN: f32 = 0.05;
    let parts = [PROGRAM, care.model(), FINDER].map(|name| room().join(name));
    if !parts.iter().all(|part| part.is_file()) {
        return Err(Error::MissingPart("the part that writes speech down"));
    }
    let folder = Part::folder(&output.with_added_extension("speech"))?;
    let wave = folder.0.join("speech.wav");
    media::for_ears(sound, RATE, &wave, &|done| progress(done * TAKEN))?;
    listen(&parts, &folder.0, &|done| progress(TAKEN + done * (1.0 - TAKEN)))?;
    let told: Told =
        serde_json::from_str(&String::from_utf8_lossy(&fs::read(folder.0.join("speech.json"))?)).map_err(|_| Error::Broken)?;
    let loud = loudness(&fs::read(&wave)?);
    let mut said = heard(told.transcription, &loud);
    for piece in &mut said {
        piece.offsets = without_silence(piece.offsets, &loud);
    }
    if said.is_empty() {
        return Err(Error::Lacks("speech"));
    }
    let (text, lost) = if to == Kind::Txt {
        (subtitles::finished(&paragraphs(&said), to), Vec::new())
    } else {
        subtitles::written(&Subtitles { cues: said.iter().map(cue).collect(), rate: None }, to, rate)
    };
    fs::write(output, text)?;
    Ok(std::iter::once(UNSURE.to_owned()).chain(lost).map(|what| Loss { layer: String::new(), what }).collect())
}

#[derive(Deserialize)]
struct Told {
    transcription: Vec<Piece>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Piece {
    offsets: Offsets,
    /// Begins with a space where a word begins, in languages that have such.
    text: String,
}

/// In thousandths of a second.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
struct Offsets {
    from: i64,
    to: i64,
}

/// Lets the program write `speech.json` beside `speech.wav`. It gets their bare names, as it knows only the letters of the
/// language of Windows.
fn listen([program, model, finder]: &[PathBuf; 3], folder: &Path, progress: Progress) -> Result<()> {
    const HIDDEN_AND_BEHIND: u32 = 0x0800_0000 | 0x0000_4000;
    const PAUSE: Duration = Duration::from_millis(100);
    const LONGEST: &str = "84";
    let hands = thread::available_parallelism().map_or(2, |all| all.get() / 2).clamp(1, 8);
    let mut command = Command::new(program);
    command.arg("-m").arg(model).args(["-f", "speech.wav", "-of", "speech", "-oj", "-l", "auto", "-pp"]);
    command.args(["--vad", "-vm"]).arg(finder);
    // Each half minute is heard for itself: a mistake would else be said again and again.
    command.args(["-mc", "0", "-ml", LONGEST, "-sow", "-t", &hands.to_string()]);
    command.current_dir(folder).creation_flags(HIDDEN_AND_BEHIND);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => Error::MissingPart("the part that writes speech down"),
        _ => error.into(),
    })?;
    tether::tie(&child)?;
    let complaints = child.stderr.take();
    let hundredths = AtomicU32::new(0);
    thread::scope(|scope| {
        scope.spawn(|| {
            for line in complaints.into_iter().flat_map(|pipe| BufReader::new(pipe).split(b'\n')).map_while(io::Result::ok) {
                if let Some(done) = share(&String::from_utf8_lossy(&line)) {
                    hundredths.store(done, Ordering::Relaxed);
                }
            }
        });
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if progress(hundredths.load(Ordering::Relaxed) as f32 / 100.0) == ControlFlow::Break(()) {
                child.kill()?;
                child.wait()?;
                return Err(Error::Stopped);
            }
            thread::sleep(PAUSE);
        };
        if status.success() { Ok(()) } else { Err(Error::Broken) }
    })
}

fn share(line: &str) -> Option<u32> {
    let (_, told) = line.split_once("progress =")?;
    told.trim().trim_end_matches('%').parse().ok().map(|done: u32| done.min(100))
}

/// The loudest value in each tenth of a second of a WAV file with values of 16 bits.
fn loudness(wave: &[u8]) -> Vec<u16> {
    let begin = wave.windows(4).position(|name| name == b"data").map_or(wave.len(), |at| (at + 8).min(wave.len()));
    let values: Vec<u16> = wave[begin..].as_chunks::<2>().0.iter().map(|two| i16::from_le_bytes(*two).unsigned_abs()).collect();
    values.chunks(RATE / 10).map(|tenth| tenth.iter().copied().max().unwrap_or(0)).collect()
}

/// Without what the program says where nothing is to be heard: it makes up words in silence, and describes noises in brackets.
fn heard(pieces: Vec<Piece>, loud: &[u16]) -> Vec<Piece> {
    let is_loud = |Offsets { from, to }: Offsets| {
        let at = |time: i64| (time.max(0) / 100) as usize;
        let end = (at(to) + 1).min(loud.len());
        loud.get(at(from).min(end)..end).is_some_and(|part| part.iter().any(|&value| value > SILENT))
    };
    let is_said = |text: &str| {
        let text = text.trim();
        let is_noise =
            [('[', ']'), ('(', ')'), ('*', '*')].iter().any(|&(open, close)| text.starts_with(open) && text.ends_with(close));
        !is_noise && text.chars().any(char::is_alphanumeric)
    };
    pieces.into_iter().filter(|piece| is_said(&piece.text) && is_loud(piece.offsets)).collect()
}

/// The program counts the silence around a sentence to it. What is much louder than the quiet parts of the sound is speech.
fn without_silence(offsets: Offsets, loud: &[u16]) -> Offsets {
    const TENTH: i64 = 100;
    /// Words go on a little longer than they are loud.
    const REST: i64 = 300;
    let mut sorted = loud.to_vec();
    sorted.sort_unstable();
    let (Some(&quiet), Some(&loudest)) = (sorted.get(sorted.len() / 10), sorted.last()) else { return offsets };
    let least = (quiet.saturating_mul(3)).min(loudest / 4).max(SILENT);
    let from = (offsets.from.max(0) / TENTH) as usize;
    let to = ((offsets.to.max(0) / TENTH) as usize + 1).min(loud.len());
    let Some(part) = loud.get(from.min(to)..to) else { return offsets };
    match (part.iter().position(|&value| value > least), part.iter().rposition(|&value| value > least)) {
        (Some(first), Some(last)) => {
            let at = |tenth: usize| (from + tenth) as i64 * TENTH;
            let begin = offsets.from.max(at(first) - TENTH);
            Offsets { from: begin, to: offsets.to.min(at(last + 1) + REST).max(begin + 1) }
        }
        _ => offsets,
    }
}

fn cue(piece: &Piece) -> Cue {
    let Offsets { from, to } = piece.offsets;
    let text = in_lines(piece.text.trim());
    Cue { begin: from, end: to.max(from + 1), spans: vec![Span { text, ..Span::default() }], ..Cue::default() }
}

/// In two lines of about the same length, if one would be too long to read at a glance.
fn in_lines(text: &str) -> String {
    const LONGEST: usize = 42;
    let count = text.chars().count();
    if count <= LONGEST {
        return text.to_owned();
    }
    let spaces = text.char_indices().enumerate().filter(|(_, (_, sign))| *sign == ' ');
    match spaces.min_by_key(|(at, _)| at.abs_diff(count / 2)) {
        Some((_, (at, _))) => format!("{}\n{}", &text[..at], &text[at + 1..]),
        None => text.to_owned(),
    }
}

/// A new paragraph begins after a pause, and after a sentence when the last one is long.
fn paragraphs(pieces: &[Piece]) -> String {
    const PAUSE: i64 = 2000;
    const LONG: usize = 600;
    let mut all: Vec<String> = Vec::new();
    let mut end = i64::MIN / 2;
    for Piece { offsets, text } in pieces {
        let is_over =
            |last: &String| last.chars().count() > LONG && last.trim_end().ends_with(['.', '!', '?', '…', '。', '！', '？']);
        match all.last_mut() {
            Some(last) if offsets.from - end < PAUSE && !is_over(last) => last.push_str(text),
            _ => all.push(text.trim_start().to_owned()),
        }
        end = offsets.to;
    }
    all.iter().map(|text| text.trim_end()).collect::<Vec<_>>().join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(from: i64, to: i64, text: &str) -> Piece {
        Piece { offsets: Offsets { from, to }, text: text.into() }
    }

    #[test]
    fn words_in_silence_and_noises_are_left_out() {
        let loud = [vec![9000; 20], vec![12; 20]].concat();
        let pieces = vec![piece(0, 1500, " Hello."), piece(100, 900, " [music]"), piece(2200, 3900, " Thanks for watching!")];
        assert_eq!(heard(pieces, &loud), [piece(0, 1500, " Hello.")]);
    }

    #[test]
    fn silence_around_words_is_not_theirs() {
        let loud = [vec![20; 40], vec![9000; 20], vec![20; 20]].concat();
        assert_eq!(without_silence(Offsets { from: 0, to: 8000 }, &loud), Offsets { from: 3900, to: 6300 });
        assert_eq!(without_silence(Offsets { from: 0, to: 3000 }, &loud), Offsets { from: 0, to: 3000 });
    }

    #[test]
    fn pieces_go_on_until_somebody_pauses() {
        let pieces = [piece(0, 900, " One and"), piece(900, 1800, " two."), piece(5000, 6000, " Three.")];
        assert_eq!(paragraphs(&pieces), "One and two.\n\nThree.");
    }

    #[test]
    fn long_lines_are_cut_in_the_middle() {
        assert_eq!(in_lines("short"), "short");
        assert_eq!(
            in_lines("the paper soaks up too much ink, so we should lighten it"),
            "the paper soaks up too much\nink, so we should lighten it"
        );
    }

    #[test]
    fn the_share_is_read_from_its_line() {
        assert_eq!(share("whisper_print_progress_callback: progress =  35%\r"), Some(35));
        assert_eq!(share("whisper_model_load: n_vocab = 51866"), None);
    }

    #[test]
    fn the_loudest_of_each_tenth_is_found() {
        let mut wave = b"RIFF....WAVEfmt data\0\0\0\0".to_vec();
        wave.extend([0i16; 1600].iter().chain(&[-500i16; 1600]).flat_map(|value| value.to_le_bytes()));
        assert_eq!(loudness(&wave), [0, 500]);
    }
}
