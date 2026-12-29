//! Subtitles: every kind of them is read into the same cues, and written from these.

mod ass;
mod frames;
mod markup;
mod mend;
mod painted;
mod plain;
mod simple;
mod srt;
mod time;
mod timed;
pub(crate) mod tongue;
pub mod tracks;
mod vtt;

use std::fs;
use std::path::Path;

use crate::charset::{self, Letters};
use crate::document::Loss;
use crate::error::{Error, Result};
use crate::kind::{Family, Kind};
use crate::media;

use time::Time;

/// All that is shown, in the order in which it begins.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Subtitles {
    pub cues: Vec<Cue>,
    /// How many pictures a second the video has, if the file counts in them.
    pub rate: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cue {
    pub begin: Time,
    pub end: Time,
    pub spans: Vec<Span>,
    pub place: Place,
    /// Who speaks.
    pub voice: String,
}

/// Text that looks the same. Lines end with a line feed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub look: Look,
    /// When it lights up, if later than the rest.
    pub lights: Option<Time>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// White, as players show subtitles, when none is told.
    pub colour: Option<[u8; 3]>,
}

/// Where the text stands: like the digits of a keyboard, 2 is the middle of the bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub zone: u8,
    /// The point where that corner, side or middle of the text lies, in parts of the picture from its top left.
    pub at: Option<(f64, f64)>,
}

impl Default for Place {
    fn default() -> Self {
        Self { zone: 2, at: None }
    }
}

impl Place {
    /// The one of the nine that is nearest to the point.
    fn nearest(self) -> u8 {
        let Some((x, y)) = self.at else { return self.zone };
        let third = |part: f64| if part < 0.35 { 0 } else { 1 + u8::from(part > 0.65) };
        [7, 4, 1][usize::from(third(y))] + third(x)
    }
}

impl Cue {
    pub fn text(&self) -> String {
        self.spans.iter().map(|span| span.text.as_str()).collect()
    }

    fn is_empty(&self) -> bool {
        self.spans.iter().all(|span| span.text.trim().is_empty())
    }

    /// Text that looks like what came before goes on with it.
    fn push(&mut self, text: &str, look: Look, lights: Option<Time>) {
        match self.spans.last_mut() {
            _ if text.is_empty() => {}
            Some(last) if last.look == look && last.lights == lights => last.text += text,
            _ => self.spans.push(Span { text: text.to_owned(), look, lights }),
        }
    }

    /// Without the empty lines and the spaces around it.
    fn trim(&mut self) {
        while let Some(first) = self.spans.first_mut() {
            first.text = first.text.trim_start().to_owned();
            if !first.text.is_empty() {
                break;
            }
            self.spans.remove(0);
        }
        while let Some(last) = self.spans.last_mut() {
            last.text = last.text.trim_end().to_owned();
            if !last.text.is_empty() {
                break;
            }
            self.spans.pop();
        }
    }

    /// Its lines, each with its spans.
    fn lines(&self) -> Vec<Vec<Span>> {
        let mut lines = vec![Vec::new()];
        for span in &self.spans {
            for (number, piece) in span.text.split('\n').enumerate() {
                if number > 0 {
                    lines.push(Vec::new());
                }
                if let Some(line) = lines.last_mut().filter(|_| !piece.is_empty()) {
                    line.push(Span { text: piece.to_owned(), ..span.clone() });
                }
            }
        }
        lines
    }
}

/// What the result does not have, each thing once.
#[derive(Debug, Default)]
struct Lost(Vec<String>);

impl Lost {
    fn add(&mut self, what: impl Into<String>) {
        let what = what.into();
        if !self.0.contains(&what) {
            self.0.push(what);
        }
    }

    fn add_if(&mut self, is_lost: bool, what: &str) {
        if is_lost {
            self.add(what);
        }
    }
}

const NOT_READ: &str = "lines that belong to no subtitle were left out";
const FONTS: &str = "fonts, sizes, outlines and backgrounds are not there";
const LOOKS: &str = "bold, italic and underlined text became plain";
const STRUCK: &str = "lines through the words are not there";
const COLOURS: &str = "colours are not there";
const PLACES: &str = "all text stands at the bottom, also what stood elsewhere";
const NINE: &str = "places on the picture became the nearest of nine";
const VOICES: &str = "the names of the speakers are not there";
const NOTES: &str = "notes that no player shows are not there";
const HUNDREDTHS: &str = "times are kept to a hundredth of a second";
const LIGHTS: &str = "words that lit up one after the other are there from the beginning";

/// What gets lost in a kind that has nothing but words.
fn tell_plain(cues: &[Cue], lost: &mut Lost) {
    let spans = || cues.iter().flat_map(|cue| &cue.spans);
    lost.add_if(spans().any(|span| Look { colour: None, ..span.look } != Look::default()), LOOKS);
    lost.add_if(spans().any(|span| span.look.colour.is_some()), COLOURS);
    lost.add_if(spans().any(|span| span.lights.is_some()), LIGHTS);
    lost.add_if(cues.iter().any(|cue| cue.place.nearest() != 2), PLACES);
}

pub fn is(kind: Kind) -> bool {
    matches!(kind, Kind::Srt | Kind::Vtt | Kind::Ass | Kind::Sub | Kind::Sbv)
}

/// Its own kind is one of them: letters in an old encoding, wrong numbers and wrong times are set right.
pub fn can(from: Kind, to: Kind) -> bool {
    is(from) && (is(to) || to == Kind::Txt)
}

/// The kind of subtitles that a text begins with, in whatever encoding it is. `is_named` says that its name promises some.
pub fn kind_of(head: &[u8], is_named: bool) -> Option<Kind> {
    let text = charset::opened(head);
    let lines: Vec<_> = text.lines().map(str::trim).filter(|line| !line.is_empty()).take(40).collect();
    let first = *lines.first()?;
    let any = |test: &dyn Fn(&str) -> bool| lines.iter().any(|line| test(line));
    // The first line may be damaged, and one line like these may stand in any text.
    let enough = if is_named { 1 } else { 2 };
    let starts = |test: &dyn Fn(&str) -> bool| test(first) || lines.iter().filter(|line| test(line)).count() >= enough;
    let is_heading =
        |line: &str| ["[INFORMATION]", "[END INFORMATION]", "[SUBTITLE]"].iter().any(|own| line.eq_ignore_ascii_case(own));
    Some(match () {
        () if first == "WEBVTT" || first.starts_with("WEBVTT ") || first.starts_with("WEBVTT\t") => Kind::Vtt,
        () if first.eq_ignore_ascii_case("[Script Info]") || any(&|line| line.starts_with("Dialogue:")) => Kind::Ass,
        () if any(&srt::is_timing) => Kind::Srt,
        () if starts(&frames::is_line) || any(&is_heading) => Kind::Sub,
        () if starts(&simple::is_timing) => {
            return lines.iter().find(|line| simple::is_timing(line)).and_then(|line| simple::kind(line));
        }
        () => return None,
    })
}

/// Writes `input`, a file of the kind `from`, as a `to` file. `rate` is how many pictures a second the video has, if anybody
/// knows.
pub fn convert(input: &Path, (from, to): (Kind, Kind), rate: Option<f64>, output: &Path) -> Result<Vec<Loss>> {
    const MOST: u64 = 1 << 28;
    if fs::metadata(input)?.len() > MOST {
        return Err(Error::Unsupported("subtitles of that size".into()));
    }
    let mut lost = Lost::default();
    let decoded = charset::read(&fs::read(input)?, None);
    let text = if from == to && matches!(to, Kind::Ass | Kind::Vtt) {
        // Both hold more than is read of them here.
        only_letters(&decoded, to)
    } else {
        let is_counted = from == Kind::Sub || to == Kind::Sub;
        let rate = rate.or_else(|| is_counted.then(|| rate_beside(input)).flatten());
        let subtitles = read(&decoded.text, from, rate, &mut lost)?;
        write(&subtitles, to, rate, &mut lost)
    };
    decoded.losses().for_each(|what| lost.add(what));
    fs::write(output, text)?;
    Ok(lost.0.into_iter().map(|what| Loss { layer: String::new(), what }).collect())
}

/// How many pictures a second the video has that lies beside the file and is called like it, as players open the two together.
fn rate_beside(input: &Path) -> Option<f64> {
    let name = input.file_stem()?.to_str()?.to_lowercase();
    // `film.tr.sub` belongs to `film.mkv`.
    let short = name.rsplit_once('.').filter(|(_, language)| language.len() <= 3).map_or(name.as_str(), |(short, _)| short);
    let entries = fs::read_dir(input.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(Path::new("."))).ok()?;
    let is_video = |path: &Path| {
        let stem = path.file_stem().and_then(|stem| stem.to_str()).map(str::to_lowercase);
        Kind::named(path).is_some_and(|kind| kind.family() == Family::Video)
            && stem.is_some_and(|stem| stem == name || stem == short)
    };
    let video = entries.flatten().map(|entry| entry.path()).find(|path| is_video(path))?;
    media::rate(&video)
}

fn only_letters(decoded: &Letters, to: Kind) -> String {
    let lines = time::lines(&decoded.text).join("\n");
    if to == Kind::Ass { finished(&lines, to) } else { lines + "\n" }
}

fn read(text: &str, from: Kind, rate: Option<f64>, lost: &mut Lost) -> Result<Subtitles> {
    let mut subtitles = match from {
        Kind::Srt => srt::read(text, lost),
        Kind::Vtt => vtt::read(text, lost),
        Kind::Ass => ass::read(text, lost),
        Kind::Sub if frames::is_in(text) => frames::read(text, rate, lost),
        _ => simple::read(text, lost),
    };
    mend::mend(&mut subtitles, lost);
    if subtitles.cues.is_empty() { Err(Error::Lacks("subtitle")) } else { Ok(subtitles) }
}

/// Subtitles as a file, and what it lacks.
pub fn written(subtitles: &Subtitles, to: Kind, rate: Option<f64>) -> (String, Vec<String>) {
    let mut lost = Lost::default();
    (write(subtitles, to, rate, &mut lost), lost.0)
}

fn write(subtitles: &Subtitles, to: Kind, rate: Option<f64>, lost: &mut Lost) -> String {
    let text = match to {
        Kind::Srt => srt::write(subtitles, lost),
        Kind::Vtt => vtt::write(subtitles, lost),
        Kind::Ass => ass::write(subtitles, lost),
        Kind::Sub => match subtitles.rate.or(rate) {
            Some(rate) => frames::write(subtitles, rate, lost),
            // Its times are right for every video, and frames only for one that is known.
            None => simple::write_viewer(subtitles, lost),
        },
        Kind::Sbv => simple::write_sbv(subtitles, lost),
        _ => plain::write(subtitles, lost),
    };
    finished(&text, to)
}

/// With the ends of lines that programs for this kind write, and the mark by which they know UTF-8.
pub fn finished(text: &str, to: Kind) -> String {
    let is_marked = matches!(to, Kind::Srt | Kind::Sub) && !text.is_ascii() || to == Kind::Ass;
    let mark = if is_marked { "\u{FEFF}" } else { "" };
    let text = text.trim_end_matches('\n');
    let is_unix = matches!(to, Kind::Vtt | Kind::Sbv);
    // Most programs leave an empty line below the last subtitle too, and some old players need it.
    let end = if to == Kind::Srt { "\n\n" } else { "\n" };
    let text = if is_unix { format!("{text}{end}") } else { format!("{text}{end}").replace('\n', "\r\n") };
    format!("{mark}{text}")
}
