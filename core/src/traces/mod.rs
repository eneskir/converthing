//! What a file tells beside what it shows: where a photo was taken, who wrote a text, what an AI was asked for.
//! One walk over a file does both: it notes what is there, and what is not wanted goes. All that is left stays as it was.

mod boxes;
mod cutting;
mod exif;
mod iptc;
mod matroska;
mod office;
mod paged;
mod picture;
mod playing;
mod preview;
mod tags;
mod words;
mod xmp;

pub use exif::without_preview;

use std::fs;
use std::io::Cursor;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::inside;
use crate::kind::Kind;
use crate::media;
use crate::parts;
use crate::pdf::write::Writer;
use crate::place::Part;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Group {
    /// Who, where and when.
    Personal,
    /// How it was made, and with what.
    Making,
    /// What somebody may miss: never swept away with the rest.
    Content,
}

macro_rules! traces {
    ($($trace:ident $group:ident $name:literal)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub enum Trace { $($trace),* }

        impl Trace {
            pub const ALL: &[Self] = &[$(Self::$trace),*];

            pub fn group(self) -> Group {
                match self { $(Self::$trace => Group::$group),* }
            }

            /// As it is written on a command line.
            pub fn name(self) -> &'static str {
                match self { $(Self::$trace => $name),* }
            }
        }
    };
}

traces! {
    Place Personal "place"
    Date Personal "date"
    Author Personal "author"
    Faces Personal "faces"
    Serial Personal "serial"
    Folders Personal "folders"
    Camera Making "camera"
    Program Making "program"
    AiLabel Making "ai-label"
    Prompt Making "prompt"
    Generation Making "generation"
    Credentials Making "credentials"
    Signature Making "signature"
    History Making "history"
    Versions Making "versions"
    Preview Making "preview"
    Copyright Content "copyright"
    Title Content "title"
    Artist Content "artist"
    Album Content "album"
    Music Content "music"
    Lyrics Content "lyrics"
    Cover Content "cover"
    Chapters Content "chapters"
    Caption Content "caption"
    Keywords Content "keywords"
    Rating Content "rating"
    Depth Content "depth"
    Attachments Content "attachments"
    Original Content "original"
    Comments Content "comments"
    Changes Content "changes"
    Notes Content "notes"
    Hidden Content "hidden"
    Editing Content "editing"
    Other Content "other"
}

/// How a file that this program put inside another one is marked.
const INSIDE: &str = "converthing";
const NO_ORIGINAL: &str = "The original inside it went too, as it tells the same";
const BROKEN_SIGNATURE: &str = "The signature of its content credentials does not hold any more";

impl Trace {
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|trace| trace.name() == name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Found {
    pub trace: Trace,
    /// What it says, for a person to read.
    pub value: String,
}

/// What a walk over a file has met, and what it takes away.
#[derive(Default)]
struct Sweep<'a> {
    taken: Option<String>,
    unwanted: &'a [Trace],
    /// The small picture in the notes.
    preview: Option<Vec<u8>>,
    found: Vec<(Trace, Vec<String>)>,
    /// How far up and how far across, where they are told one after the other.
    halves: Vec<String>,
    /// A signed record stays in the file.
    is_signed: bool,
    /// Something that is not wanted may be in a part that cannot be changed.
    is_stuck: bool,
    /// Another program keeps something in it that only that program can read.
    is_kept_back: bool,
}

/// What becomes of a text.
#[derive(Debug, PartialEq)]
enum Fate {
    Stays,
    Goes,
    Becomes(String),
}

impl Sweep<'_> {
    /// Notes a trace, and says whether it goes.
    fn meets(&mut self, trace: Trace, value: &str) -> bool {
        const LONGEST: usize = 400;
        let value: String = value.trim().trim_matches(char::from(0)).chars().take(LONGEST).collect();
        let place = self.found.iter().position(|(known, _)| *known == trace).unwrap_or_else(|| {
            self.found.push((trace, Vec::new()));
            self.found.len() - 1
        });
        let values = &mut self.found[place].1;
        if !value.is_empty() && !values.contains(&value) {
            values.push(value);
        }
        self.unwanted.contains(&trace)
    }

    /// The same for one that lies inside another: its value is told only if nothing else tells one.
    fn meets_within(&mut self, trace: Trace, value: &str) -> bool {
        if self.found.iter().any(|(known, _)| *known == trace) {
            self.unwanted.contains(&trace)
        } else {
            self.meets(trace, value)
        }
    }

    /// A part that cannot be read may hold anything.
    fn meets_unreadable(&mut self, what: &str) -> bool {
        self.meets(Trace::Other, what) || !self.unwanted.is_empty()
    }

    fn told(self) -> Vec<Found> {
        const MOST: usize = 6;
        let mut found = self.found;
        if let ([down, across, ..], Some((_, values))) =
            (&self.halves[..], found.iter_mut().find(|(trace, _)| *trace == Trace::Place))
        {
            let has_numbers = |value: &String| value.split(", ").all(|half| half.parse::<f64>().is_ok());
            if !values.iter().any(has_numbers) {
                values.insert(0, format!("{down}, {across}"));
            }
        }
        found.sort_by_key(|(trace, _)| *trace);
        let told = |(trace, values): (Trace, Vec<String>)| {
            // Several places, dates and texts say the same in other words.
            let has_several = matches!(
                trace,
                Trace::Place
                    | Trace::Camera
                    | Trace::Keywords
                    | Trace::Faces
                    | Trace::Attachments
                    | Trace::Author
                    | Trace::Folders
                    | Trace::Hidden
                    | Trace::Comments
                    | Trace::Notes
                    | Trace::Other
            );
            let values: Vec<_> = values.into_iter().take(if has_several { MOST } else { 1 }).collect();
            Found { trace, value: values.join(", ") }
        };
        found.into_iter().map(told).collect()
    }
}

/// Whether the traces in files of this kind can be found and taken away.
pub fn can(kind: Kind) -> bool {
    picture::can(kind) || playing::can(kind) || is_document(kind)
}

/// What a file tells.
pub fn of(path: &Path) -> Result<Vec<Found>> {
    let kind = Kind::of(path)?.ok_or(Error::Unknown)?;
    let mut told = seen(path, kind)?;
    // Another program may have saved the picture of a sound again: what it did not know is gone, but not what lies in the dots.
    if told.iter().all(|found| found.trace != Trace::Original) && media::in_grain(path, kind)?.is_some() {
        told.push(Found { trace: Trace::Original, value: String::new() });
        told.sort_by_key(|found| found.trace);
    }
    Ok(told)
}

fn seen(path: &Path, kind: Kind) -> Result<Vec<Found>> {
    if !picture::can(kind) || !media::is_picture(kind) {
        return in_a(kind, path);
    }
    let mut sweep = Sweep::default();
    picture::swept(kind, &fs::read(path)?, &mut sweep);
    let is_older = sweep.preview.take().is_some_and(|small| preview::is_older(path, kind, &small));
    let mut found = sweep.told();
    if let Some(small) = found.iter_mut().find(|found| found.trace == Trace::Preview).filter(|_| is_older) {
        small.value = preview::OLDER.to_owned();
    }
    Ok(found)
}

fn is_document(kind: Kind) -> bool {
    kind == Kind::Pdf || office::can(kind)
}

pub(crate) fn for_name(kind: Kind, path: &Path) -> Result<(Vec<Found>, Option<String>)> {
    if picture::can(kind) || kind == Kind::Raw {
        let mut sweep = Sweep::default();
        picture::swept(kind, &parts::whole(path)?, &mut sweep);
        let taken = sweep.taken.take();
        return Ok((sweep.told(), taken));
    }
    Ok((in_a(kind, path)?, None))
}

fn in_a(kind: Kind, path: &Path) -> Result<Vec<Found>> {
    if is_document(kind) {
        let mut sweep = Sweep::default();
        document(kind, parts::whole(path)?, None, &mut sweep)?;
        return Ok(sweep.told());
    }
    if playing::can(kind) { playing::read(path, kind) } else { Ok(read(kind, &fs::read(path)?)) }
}

/// Goes over a document, and writes it anew if there is an `out`.
fn document(kind: Kind, data: Vec<u8>, out: Option<&mut Vec<u8>>, sweep: &mut Sweep) -> Result<Vec<String>> {
    match out {
        _ if kind != Kind::Pdf => office::swept(data, out.map(Cursor::new), sweep),
        Some(out) => paged::swept(&data, Writer::new(out)?, sweep),
        None => paged::read(&data, sweep).map(|()| Vec::new()),
    }
}

fn clean_document(path: &Path, kind: Kind, unwanted: &[Trace]) -> Result<Vec<String>> {
    // What tells nothing of it stays as it is, with its signature.
    if in_a(kind, path)?.iter().all(|found| !unwanted.contains(&found.trace)) {
        return Ok(Vec::new());
    }
    let mut sweep = Sweep { unwanted, ..Sweep::default() };
    let mut out = Vec::new();
    let losses = document(kind, parts::whole(path)?, Some(&mut out), &mut sweep)?;
    if sweep.is_kept_back || sweep.is_stuck {
        return Err(if sweep.is_kept_back { Error::EditingStays } else { Error::NotClean });
    }
    fs::write(path, out)?;
    let is_clean = in_a(kind, path)?.iter().all(|found| !unwanted.contains(&found.trace));
    is_clean.then_some(losses).ok_or(Error::NotClean)
}

/// A document of Word as it was before the changes that are marked in it, beside the place where the result will stand.
pub(crate) fn before_changes(document: &Path, beside: &Path) -> Result<Part> {
    let mut turned = Cursor::new(Vec::new());
    office::turned_around(parts::whole(document)?, &mut turned)?;
    beside.parent().map_or(Ok(()), fs::create_dir_all)?;
    let part = Part::of(beside)?;
    fs::write(&part.0, turned.into_inner())?;
    clean_document(&part.0, Kind::Docx, &[Trace::Changes])?;
    Ok(part)
}

/// Takes these out of a file that nobody but us knows yet, and says what is lost by it.
pub fn clean(path: &Path, kind: Kind, unwanted: &[Trace]) -> Result<Vec<String>> {
    if !can(kind) {
        return Err(Error::CannotClean(kind));
    }
    if is_document(kind) {
        return clean_document(path, kind, unwanted);
    }
    let mut losses = Vec::new();
    // An original inside tells what it told before it became this one. It comes out first, and goes back only if it is as clean.
    let mut original = None;
    if !unwanted.contains(&Trace::Original)
        && let Some(found) = inside::find(path, kind)?
    {
        let beside = Part::of(path)?;
        if found.take(path, &beside.0)? {
            let tells = !can(found.kind) || in_a(found.kind, &beside.0)?.iter().any(|found| unwanted.contains(&found.trace));
            if tells {
                losses.push(NO_ORIGINAL.to_owned());
            } else {
                original = Some((beside, found.kind));
            }
        }
    }
    if let Some((own, bytes)) = media::in_grain(path, kind)? {
        let beside = Part::of(path)?;
        fs::write(&beside.0, bytes)?;
        let is_wanted = !unwanted.contains(&Trace::Original);
        let tells = !can(own) || in_a(own, &beside.0)?.iter().any(|found| unwanted.contains(&found.trace));
        if !is_wanted || tells {
            if is_wanted && !losses.iter().any(|loss| loss == NO_ORIGINAL) {
                losses.push(NO_ORIGINAL.to_owned());
            }
            media::without_grain(path, kind, &beside.0)?;
            // The notes of a PNG stay, to be looked at with all others.
            let clean = fs::read(&beside.0)?;
            let new = if kind == Kind::Png { picture::with_dots_of(&fs::read(path)?, &clean) } else { clean };
            fs::write(path, new)?;
            if media::in_grain(path, kind)?.is_some() {
                return Err(Error::NotClean);
            }
        }
    }
    let unwanted = [unwanted, &[Trace::Original]].concat();
    if playing::can(kind) {
        playing::clean(path, kind, &unwanted)?;
    } else {
        let data = fs::read(path)?;
        let left = without(kind, &data, &unwanted).ok_or(Error::NotClean)?;
        if left != data {
            fs::write(path, &left)?;
            let mut sweep = Sweep::default();
            picture::swept(kind, &left, &mut sweep);
            losses.extend(sweep.is_signed.then(|| BROKEN_SIGNATURE.to_owned()));
        }
    }
    if let Some((beside, from)) = original {
        inside::put(path, kind, &beside.0, from)?;
    }
    Ok(losses)
}

pub fn read(kind: Kind, data: &[u8]) -> Vec<Found> {
    let mut sweep = Sweep::default();
    picture::swept(kind, data, &mut sweep);
    sweep.told()
}

/// The same file without these. Nothing when it cannot be told whether they are all gone.
pub fn without(kind: Kind, data: &[u8], unwanted: &[Trace]) -> Option<Vec<u8>> {
    let mut sweep = Sweep { unwanted, ..Sweep::default() };
    let out = picture::swept(kind, data, &mut sweep).filter(|_| !sweep.is_stuck)?;
    let is_clean = read(kind, &out).iter().all(|found| !unwanted.contains(&found.trace));
    is_clean.then_some(out)
}
