//! Converts what was asked, a few files at a time.

mod slides;

use std::collections::HashSet;
use std::io::ErrorKind;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::{fs, thread};

use converter::bind::{self, Bound, Page, bind};
use converter::bytes;
use converter::convert::{Goal, Job, Report, can_be_a_folder, convert, fits, stem as stem_of};
use converter::document::Loss;
use converter::error::Error;
use converter::form::{Area, Rules};
use converter::hiding::{Place, black_out};
use converter::kind::Kind;
use converter::media;
use converter::pasted::{Copied, Names as Unnamed};
use converter::recovery;
use converter::scanned::Wish as Wished;
use converter::speech::Care;
use converter::touch::Touch;
use converter::traces::Trace;
use serde::{Deserialize, Serialize};
use shell::store;

use crate::files::FOLDER;
use crate::locked::{self, Password};
use crate::start::{self, Paste};
use crate::stills::{self, Stills};
use crate::telling::can_compare;
use crate::titles::Sort;
pub use slides::{Slides, standing};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Asked {
    wishes: Vec<Wish>,
    /// What all files of the list together may weigh, and what those that are not converted now weigh.
    all_under: Option<u64>,
    taken: u64,
    /// Without one each result goes beside its original.
    folder: Option<PathBuf>,
}

impl Asked {
    /// The same for all files.
    pub fn alike(files: &[PathBuf], wish: start::Wish, folder: Option<PathBuf>) -> Self {
        let to = wish.to.map(|kind| kind.endings()[0].to_owned());
        let wish = |path: &PathBuf| Wish {
            path: path.clone(),
            to: to.clone(),
            under: wish.under,
            cut: None,
            without: Vec::new(),
            looks: Vec::new(),
            stills: None,
            still: None,
            password: None,
            subtitles: Vec::new(),
            untold: Vec::new(),
            refuses_changes: false,
            part: None,
            recovery: false,
            code: None,
            voice: None,
            sound: None,
            colours: None,
            touch: Touch::default(),
            care: None,
            reading: None,
        };
        Self { wishes: files.iter().map(wish).collect(), all_under: None, taken: 0, folder }
    }
}

/// Pages of any files, for one PDF.
#[derive(Deserialize)]
pub struct Leaves {
    pages: Vec<Page>,
    ending: BookEnding,
    /// Without its ending.
    name: String,
    /// Without one it goes beside the file of the first page.
    folder: Option<PathBuf>,
    under: Option<u64>,
    searchable: bool,
}

/// A comic has pictures alone: no text to search, and nothing that could be made lighter.
#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum BookEnding {
    Pdf,
    Cbz,
}

#[derive(Deserialize)]
struct Wish {
    path: PathBuf,
    to: Option<String>,
    under: Option<u64>,
    cut: Option<Cut>,
    #[serde(default)]
    subtitles: Vec<PathBuf>,
    /// Layers the result goes without.
    without: Vec<String>,
    /// How a sound is drawn; one result for each. Without any it is no sound that becomes a picture.
    looks: Vec<Drawing>,
    /// Of a locked file.
    password: Option<Password>,
    /// Which pictures of a video that becomes one.
    #[serde(default)]
    stills: Option<Stills>,
    /// The picture that is seen while a sound plays that becomes a video.
    still: Option<PathBuf>,
    /// What the result shall not tell.
    #[serde(default)]
    untold: Vec<Trace>,
    /// Whether marked changes that it shall not tell are refused instead of accepted.
    #[serde(default)]
    refuses_changes: bool,
    /// The seconds of a sound or a video that are wanted.
    #[serde(default)]
    part: Option<(f64, Option<f64>)>,
    /// Whether a small file goes beside the result that gives the original back with it.
    #[serde(default)]
    recovery: bool,
    /// The code that a text becomes.
    #[serde(default)]
    code: Option<Sort>,
    /// Who reads a document out.
    #[serde(default)]
    voice: Option<String>,
    /// The only sound track that is wanted, counted from 0.
    #[serde(default)]
    sound: Option<usize>,
    /// How many colours a picture keeps that is drawn over with lines.
    #[serde(default)]
    colours: Option<usize>,
    /// What is done to a picture before it becomes another file.
    #[serde(default)]
    touch: Touch,
    /// How carefully what is said is written down.
    #[serde(default)]
    care: Option<Care>,
    /// What is wished for pages that are read as pictures.
    #[serde(default)]
    reading: Option<Wished>,
}

/// What several files become together.
struct One<'a> {
    /// Of its parts, in their order.
    files: &'a [&'a Path],
    /// Without its ending; with nothing left of it that of the first file.
    name: &'a str,
    folder: Option<&'a Path>,
    ending: &'a str,
}

/// What is kept of a picture, and how large that becomes.
#[derive(Deserialize)]
struct Cut {
    area: Area,
    size: (u32, u32),
    /// Those of a form it was made for.
    rules: Option<String>,
}

#[derive(Deserialize)]
struct Drawing {
    look: media::Look,
    /// Stands behind the name of the file, when there are more than one.
    name: String,
}

/// A second result of the same file.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Also {
    output: PathBuf,
    bytes: u64,
}

/// What became of the wish at `place`.
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(tag = "is", rename_all = "camelCase")]
pub enum News {
    Working {
        place: usize,
        done: f32,
    },
    /// `layers`: how many names of layers the original has. `bytes`: of all results together, without the file that gives the
    /// original back.
    Done {
        place: usize,
        output: PathBuf,
        also: Option<Also>,
        recovery: Option<Also>,
        /// Whether the result can be laid on the original to see what differs.
        #[serde(rename = "canCompare")]
        can_compare: bool,
        bytes: u64,
        layers: usize,
        losses: Vec<Loss>,
    },
    Failed {
        place: usize,
        why: Why,
    },
    Stopped {
        place: usize,
    },
}

impl News {
    pub fn place(&self) -> usize {
        match self {
            Self::Working { place, .. } | Self::Done { place, .. } | Self::Failed { place, .. } | Self::Stopped { place } => {
                *place
            }
        }
    }
}

/// Why a file was not converted: a word that the page knows, and what belongs to it.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Why {
    word: &'static str,
    bytes: Option<u64>,
    detail: String,
}

impl Why {
    /// Whether the same may succeed at another time.
    pub fn may_pass(&self) -> bool {
        matches!(self.word, "disk" | "noRoom" | "noMemory" | "nameTaken")
    }

    pub fn of(error: &Error) -> Self {
        let (word, bytes) = match error {
            Error::Unknown => ("unknown", None),
            Error::CannotBecome { .. } | Error::CannotFit { .. } | Error::Undecided(_) | Error::NoOffer(_) => ("noWay", None),
            Error::NoStill(_) | Error::StandsStill(_) | Error::NoSlide(_) | Error::NoShow => ("noWay", None),
            Error::NotForAForm(_) => ("notForAForm", None),
            Error::NotCopied(_) => ("notCopied", None),
            Error::NothingLeft | Error::NoLayer(_) => ("nothingLeft", None),
            Error::FormUnmet(_) => ("formUnmet", None),
            Error::TooSmall(least) => ("tooSmall", Some(bytes::enough(*least))),
            Error::MissingPart(_) => ("missingPart", None),
            Error::OutputExists(_) => ("nameTaken", None),
            Error::Io(error) if error.kind() == ErrorKind::StorageFull => ("noRoom", None),
            Error::Io(_) => ("disk", None),
            Error::NoMemory => ("noMemory", None),
            Error::Locked => ("locked", None),
            Error::Restricted => ("restricted", None),
            Error::LockedArchive => ("lockedArchive", None),
            Error::WrongPassword => ("wrongPassword", None),
            Error::MissingArchivePart(_) => ("missingArchivePart", None),
            Error::UnsureRar(_) => ("unsureRar", None),
            Error::LockedDocument => ("lockedDocument", None),
            Error::NoOffice(_) => ("noOffice", None),
            Error::NotByOffice(_) => ("notByOffice", None),
            Error::Signed => ("signed", None),
            Error::CannotClean(_) | Error::NotClean => ("notCleaned", None),
            Error::EditingStays => ("editingStays", None),
            Error::NoPart(_) => ("noPart", None),
            Error::NotSoLong(_) => ("notSoLong", None),
            Error::NoPartner(_) => ("noPartner", None),
            Error::NoDrawing => ("noDrawing", None),
            Error::OnlyIllustrator => ("onlyIllustrator", None),
            Error::OnlyForPrint => ("onlyForPrint", None),
            Error::NoFinishedPicture => ("noPicture", None),
            Error::Lacks("text") => ("noText", None),
            Error::Lacks("table") => ("noTable", None),
            Error::Lacks("sound") => ("noSound", None),
            Error::Lacks("video") => ("noVideo", None),
            Error::Lacks("speech") => ("noSpeech", None),
            Error::Lacks("subject") => ("noSubject", None),
            Error::Lacks("subtitle") => ("noSubtitle", None),
            Error::Lacks("colour") => ("noColour", None),
            Error::Lacks("link") => ("noLink", None),
            Error::Lacks("picture") => ("noPictures", None),
            Error::Lacks("drawing") => ("noShapes", None),
            Error::Lacks("place") => ("noPlaces", None),
            Error::Lacks("file" | "packed file") => ("noFiles", None),
            Error::Lacks("day" | "name and address") => ("noEntries", None),
            Error::Broken => ("broken", None),
            Error::OtherOutlines(_) => ("otherOutlines", None),
            Error::NoReader => ("noReader", None),
            Error::NoVoice(_) | Error::OtherVoices(_) => ("noVoice", None),
            Error::Unsupported(_) => ("notYet", None),
            _ => ("damaged", None),
        };
        Self { word, bytes, detail: error.to_string() }
    }
}

impl From<&store::Error> for Why {
    fn from(error: &store::Error) -> Self {
        match error {
            store::Error::Convert(error) => Self::of(error),
            store::Error::Io(error) if error.kind() == ErrorKind::StorageFull => {
                Self { word: "noRoom", bytes: None, detail: error.to_string() }
            }
            other => Self { word: "disk", bytes: None, detail: other.to_string() },
        }
    }
}

#[derive(Default)]
pub struct Desk {
    is_stopping: AtomicBool,
    /// Held as long as files are converted.
    work: Mutex<()>,
}

const HANDS: usize = 3;

impl Desk {
    pub fn stop(&self) {
        self.is_stopping.store(true, Ordering::Relaxed);
    }

    /// Returns when nothing is converted any more, and nothing half made is left.
    pub fn stop_and_wait(&self) {
        self.stop();
        drop(self.work.lock().unwrap_or_else(PoisonError::into_inner));
    }

    /// Tells how each wish goes on, and returns how each of them ended.
    pub fn convert(&self, asked: &Asked, tell: &(impl Fn(News) + Sync)) -> Vec<News> {
        let _work = self.work.lock().unwrap_or_else(PoisonError::into_inner);
        self.is_stopping.store(false, Ordering::Relaxed);
        let names = Names::default();
        let ends = Mutex::new(Vec::new());
        let weight = AtomicU64::new(asked.taken);
        let all = |tasks: &[(usize, Option<u64>)]| {
            share_out(tasks.len(), |task| {
                let (place, limit) = tasks[task];
                let news = self.one(&asked.wishes[place], limit, place, asked.folder.as_deref(), &names, tell);
                if let News::Done { bytes, .. } = news {
                    weight.fetch_add(bytes, Ordering::Relaxed);
                }
                ends.lock().unwrap_or_else(PoisonError::into_inner).push(news.clone());
                tell(news);
            });
        };
        if let Some(all_under) = asked.all_under {
            self.convert_together(asked, all_under, &weight, all);
        } else {
            all(&asked.wishes.iter().enumerate().map(|(place, wish)| (place, wish.under)).collect::<Vec<_>>());
        }
        ends.into_inner().unwrap_or_else(PoisonError::into_inner)
    }

    /// Makes files of what was copied, each by the name of what it is made of.
    pub fn paste(&self, copied: &Copied, paste: &Paste, tell: &(impl Fn(News) + Sync)) {
        let _work = self.work.lock().unwrap_or_else(PoisonError::into_inner);
        self.is_stopping.store(false, Ordering::Relaxed);
        let is_stopping = || self.is_stopping.load(Ordering::Relaxed);
        share_out(copied.sources(names(paste)).len(), |place| {
            if is_stopping() {
                return tell(News::Stopped { place });
            }
            tell(News::Working { place, done: 0.0 });
            let progress = |done: f32| {
                tell(News::Working { place, done });
                if is_stopping() { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
            };
            tell(match copied.paste(place, paste.to, &paste.folder, names(paste), &progress) {
                Ok(report) => together(place, vec![report]),
                Err(Error::Stopped) => News::Stopped { place },
                Err(error) => News::Failed { place, why: Why::of(&error) },
            });
        });
    }

    /// The place of a failure is that of the first page of the file at fault, or none when it is the PDF itself.
    pub fn bind(&self, asked: &Leaves, tell: &(impl Fn(News) + Sync)) -> News {
        let Leaves { pages, ending, name, folder, under, searchable } = asked;
        let is_pdf = *ending == BookEnding::Pdf;
        let files: Vec<_> = pages.iter().map(|page| page.file.as_path()).collect();
        let one = One { files: &files, name, folder: folder.as_deref(), ending: if is_pdf { "pdf" } else { "cbz" } };
        self.make_one(&one, tell, |output, progress| {
            let (limit, searchable) = (under.filter(|_| is_pdf), is_pdf && *searchable);
            let goal = bind::Goal { output, overwrite: false, limit, searchable, about: None };
            bind(pages, goal, progress)
        })
    }

    /// Makes a PDF of the pages of one file in which these places are black.
    pub fn hide(&self, path: &Path, places: &[Place], name: &str, folder: Option<&Path>, tell: &(impl Fn(News) + Sync)) -> News {
        let one = One { files: &[path], name, folder, ending: "pdf" };
        self.make_one(&one, tell, |output, progress| {
            black_out(path, places, output, false, progress).map_err(|error| (path.to_owned(), error))
        })
    }

    /// The place of a failure is that of the first part of the file at fault, or none when it is the result itself.
    fn make_one(
        &self,
        &One { files, name, folder, ending }: &One,
        tell: &(impl Fn(News) + Sync),
        make: impl FnOnce(&Path, media::Progress) -> Result<Bound, (PathBuf, Error)>,
    ) -> News {
        let _work = self.work.lock().unwrap_or_else(PoisonError::into_inner);
        self.is_stopping.store(false, Ordering::Relaxed);
        let first = files.first().copied().unwrap_or(Path::new(""));
        let folder = folder.or(first.parent()).unwrap_or(Path::new("."));
        let name = Some(allowed(name)).filter(|name| !name.is_empty());
        let name = name.unwrap_or_else(|| first.file_stem().unwrap_or_default().to_string_lossy().into_owned());
        let output = free_file(folder, &name, ending);
        let progress = |done: f32| {
            tell(News::Working { place: 0, done });
            if self.is_stopping.load(Ordering::Relaxed) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
        };
        match make(&output, &progress) {
            Ok(made) => News::Done {
                place: 0,
                output: made.output,
                also: None,
                recovery: None,
                can_compare: false,
                bytes: made.bytes,
                layers: 0,
                losses: made.losses,
            },
            Err((_, Error::Stopped)) => News::Stopped { place: 0 },
            Err((file, error)) => {
                let place = files.iter().position(|&one| one == file).unwrap_or(files.len());
                News::Failed { place, why: Why::of(&error) }
            }
        }
    }

    fn convert_together(&self, asked: &Asked, all_under: u64, weight: &AtomicU64, all: impl Fn(&[(usize, Option<u64>)])) {
        // What cannot be fitted goes first, so that the others share exactly what it leaves.
        let (fitted, rigid): (Vec<_>, Vec<_>) = (0..asked.wishes.len()).partition(|&place| can_be_fitted(&asked.wishes[place]));
        all(&rigid.into_iter().map(|place| (place, None)).collect::<Vec<_>>());
        let left = all_under.saturating_sub(weight.load(Ordering::Relaxed));
        let sizes: Vec<_> =
            fitted.iter().map(|&place| fs::metadata(&asked.wishes[place].path).map_or(0, |data| data.len())).collect();
        let limits = media::shares(left, &sizes).into_iter().map(|share| Some(share.max(1)));
        all(&fitted.into_iter().zip(limits).collect::<Vec<_>>());
    }

    fn one(
        &self,
        wish: &Wish,
        limit: Option<u64>,
        place: usize,
        folder: Option<&Path>,
        names: &Names,
        tell: &(impl Fn(News) + Sync),
    ) -> News {
        let is_stopping = || self.is_stopping.load(Ordering::Relaxed);
        if is_stopping() {
            return News::Stopped { place };
        }
        tell(News::Working { place, done: 0.0 });
        if let Ok((original, _)) = recovery::names(&wish.path) {
            return give_back(&wish.path, &original, place, folder);
        }
        let kind = wish.to.as_deref().and_then(Kind::ending);
        let mut goal = Goal {
            kind,
            limit,
            form: wish.cut.as_ref().map(|cut| Rules::exactly(cut.rules.as_deref(), cut.size, limit, kind)),
            area: wish.cut.as_ref().map(|cut| cut.area),
            unpack: wish.to.as_deref() == Some(FOLDER),
            without: wish.without.clone(),
            picture: wish.still.clone(),
            subtitles: wish.subtitles.clone(),
            untold: wish.untold.clone(),
            refuses_changes: wish.refuses_changes,
            part: wish.part,
            recovery: wish.recovery,
            code: wish.code.map(Into::into),
            voice: wish.voice.clone(),
            sound: wish.sound,
            colours: wish.colours,
            touch: wish.touch,
            care: wish.care,
            reading: wish.reading.clone().unwrap_or_default(),
            ..Goal::default()
        };
        if let Some(password) = &wish.password {
            locked::give(password, &mut goal);
        }
        let folder = folder.or(wish.path.parent()).unwrap_or(Path::new("."));
        let from = Kind::of(&wish.path).ok().flatten();
        let shape = match from.zip(goal.kind) {
            _ if goal.unpack => Shape::Unpacked,
            Some((from, to)) if can_be_a_folder(from, to) => Shape::Pages,
            _ if wish.stills.is_some_and(Stills::can_be_a_folder) => Shape::Pages,
            _ => Shape::File,
        };
        let usual = Drawing { look: media::Look::default(), name: String::new() };
        let drawings = if wish.looks.is_empty() { std::slice::from_ref(&usual) } else { &wish.looks };
        let mut made: Vec<Report> = Vec::new();
        for (number, Drawing { look, name }) in drawings.iter().enumerate() {
            goal.look = *look;
            let stem = Some(allowed(name)).filter(|name| !name.is_empty());
            let stem = stem.map_or_else(|| stem_of(&wish.path), |name| format!("{} ({name})", stem_of(&wish.path)));
            let name = names.free(stem, &wish.path, folder, goal.kind, shape);
            let progress = |done: f32| {
                tell(News::Working { place, done: (number as f32 + done) / drawings.len() as f32 });
                if is_stopping() { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
            };
            let job = Job { input: wish.path.clone(), name };
            let done = match wish.stills {
                Some(stills) => stills::convert(stills, &job, folder, &goal, &progress),
                None => convert(&job, folder, false, &goal, &progress),
            };
            match done {
                Ok(report) => made.push(report),
                Err(error) => {
                    // Half of what was asked for is not left behind.
                    let helpers = made.iter().filter_map(|report| report.recovery.as_ref().map(|(path, _)| path));
                    made.iter().map(|report| &report.output).chain(helpers).for_each(|file| drop(fs::remove_file(file)));
                    return if matches!(error, Error::Stopped) {
                        News::Stopped { place }
                    } else {
                        News::Failed { place, why: Why::of(&error) }
                    };
                }
            }
        }
        let can_compare = made.first().is_some_and(|report| can_compare(&wish.path, &report.output));
        match together(place, made) {
            News::Done { place, output, also, recovery, bytes, layers, losses, .. } => {
                News::Done { place, output, also, recovery, can_compare, bytes, layers, losses }
            }
            other => other,
        }
    }
}

pub fn names(paste: &Paste) -> Unnamed<'_> {
    Unnamed { picture: &paste.named, text: &paste.named }
}

/// Does the work of each number below `count`, a few at a time.
fn share_out(count: usize, work: impl Fn(usize) + Sync) {
    let next = AtomicUsize::new(0);
    let hand = || {
        while let Some(number) = Some(next.fetch_add(1, Ordering::Relaxed)).filter(|&number| number < count) {
            work(number);
        }
    };
    thread::scope(|scope| (0..HANDS.min(count)).for_each(|_| drop(scope.spawn(hand))));
}

/// The original that such a small file belongs to, beside it if no folder was chosen.
fn give_back(file: &Path, original: &str, place: usize, folder: Option<&Path>) -> News {
    let folder = folder.or(file.parent()).unwrap_or(Path::new("."));
    let text = |part: Option<&std::ffi::OsStr>| part.unwrap_or_default().to_string_lossy().into_owned();
    let original = Path::new(original);
    let output = free_file(folder, &text(original.file_stem()), &text(original.extension()));
    match recovery::restore(file, None, &output).and_then(|()| Ok(fs::metadata(&output)?.len())) {
        Ok(bytes) => {
            News::Done { place, output, also: None, recovery: None, can_compare: false, bytes, layers: 0, losses: Vec::new() }
        }
        Err(error) => News::Failed { place, why: Why::of(&error) },
    }
}

fn together(place: usize, made: Vec<Report>) -> News {
    let bytes = made.iter().map(|report| report.bytes_after).sum();
    let mut made = made.into_iter();
    let Some(Report { output, layers, recovery, mut losses, .. }) = made.next() else { return News::Stopped { place } };
    let also = made.next().map(|report| {
        losses.extend(report.losses.into_iter().filter(|loss| !losses.contains(loss)).collect::<Vec<_>>());
        Also { output: report.output, bytes: report.bytes_after }
    });
    let recovery = recovery.map(|(output, bytes)| Also { output, bytes });
    News::Done { place, output, also, recovery, can_compare: false, bytes, layers, losses }
}

fn can_be_fitted(wish: &Wish) -> bool {
    Kind::of(&wish.path).ok().flatten().is_some_and(|kind| fits(kind).next().is_some() || media::usual_when_small(kind).is_some())
}

/// The names of the results that are under way, so that no two of them, and no file that is there, get the same one.
#[derive(Default)]
struct Names(Mutex<HashSet<PathBuf>>);

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    File,
    /// A file, or a folder with one for each page.
    Pages,
    /// Has the whole name for itself, be it a folder or the single file that was in the archive.
    Unpacked,
}

impl Names {
    /// The name, with a number when any file in the folder has it already. The original itself is in the
    /// way only of a result with its own ending.
    fn free(&self, stem: String, original: &Path, folder: &Path, becomes: Option<Kind>, shape: Shape) -> String {
        let mut given = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let numbered = (2..).map(|number| format!("{stem} ({number})"));
        let names = std::iter::once(stem.clone()).chain(numbered);
        let is_taken = |name: &str| {
            shape != Shape::File && folder.join(name).exists()
                || shape != Shape::Unpacked
                    && Kind::ALL.iter().any(|&kind| {
                        let path = folder.join(format!("{name}.{}", kind.endings()[0]));
                        let is_free = becomes.is_some_and(|to| to != kind) && plain(&path) == plain(original);
                        !is_free && path.exists() || path.with_added_extension(recovery::ENDING).exists()
                    })
        };
        let mut free = names.filter(|name| !is_taken(name) && given.insert(folder.join(name.to_lowercase())));
        free.next().unwrap_or(stem)
    }
}

/// The name without what Windows lets no name have.
pub fn allowed(name: &str) -> String {
    let kept: String = name.chars().filter(|letter| !letter.is_control() && !r#"\/:*?"<>|"#.contains(*letter)).collect();
    kept.trim().trim_end_matches(['.', ' ']).to_owned()
}

pub fn free_file(folder: &Path, name: &str, ending: &str) -> PathBuf {
    let numbered = (2_usize..).map(|number| format!("{name} ({number})"));
    let mut paths = std::iter::once(name.to_owned()).chain(numbered).map(|name| folder.join(format!("{name}.{ending}")));
    paths.find(|path| !path.exists()).unwrap_or_default()
}

/// Windows does not tell capitals apart in names.
pub fn plain(path: &Path) -> PathBuf {
    path.to_string_lossy().to_lowercase().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pdf_gets_the_name_it_was_given_as_far_as_windows_lets_it() {
        assert_eq!(allowed(r#" a/b\c: "d"? . "#), "abc d");
        assert_eq!(allowed("Broşür 1.2"), "Broşür 1.2");
        assert_eq!(allowed("..."), "");
        let folder = std::env::temp_dir().join(format!("converthing-pdf-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        ["a.pdf", "A (2).pdf", "b.jpg"].iter().for_each(|name| fs::write(folder.join(name), "").unwrap());
        let free = |name, ending| free_file(&folder, name, ending);
        assert_eq!(
            [free("a", "pdf"), free("b", "pdf"), free("a", "mp4")],
            ["a (3).pdf", "b.pdf", "a.mp4"].map(|name| folder.join(name))
        );
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn no_two_results_get_one_name() {
        let folder = std::env::temp_dir().join(format!("converthing-names-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        for name in ["a.png", "b.png", "b.jpg", "c.png", "IMG_1.HEIC", "IMG_2.JPG"] {
            fs::write(folder.join(name), "").unwrap();
        }
        let names = Names::default();
        let free_name =
            |original: &Path, folder: &Path, becomes, shape| names.free(stem_of(original), original, folder, becomes, shape);
        let free = |original: &str, becomes| free_name(&folder.join(original), &folder, becomes, Shape::File);
        assert_eq!(free("a.png", Some(Kind::WebP)), "a");
        assert_eq!(free("a.heic", Some(Kind::WebP)), "a (2)");
        assert_eq!(free("a.png", Some(Kind::Png)), "a (3)");
        assert_eq!(free("b.png", Some(Kind::WebP)), "b (2)");
        assert_eq!(free("IMG_1.HEIC", Some(Kind::Jpeg)), "IMG_1");
        assert_eq!(free("IMG_2.JPG", Some(Kind::Jpeg)), "IMG_2 (2)");
        assert_eq!(free("IMG_2.JPG", None), "IMG_2 (3)");
        assert_eq!(free_name(Path::new("D:/elsewhere/C.mov"), &folder, Some(Kind::Mp4), Shape::File), "C (2)");
        fs::create_dir(folder.join("d")).unwrap();
        assert_eq!(free_name(Path::new("D:/elsewhere/d.pdf"), &folder, Some(Kind::Jpeg), Shape::Pages), "d (2)");
        assert_eq!(free_name(Path::new("D:/elsewhere/d.tar.gz"), &folder, None, Shape::Unpacked), "d (3)");
        assert_eq!(free_name(&folder.join("a.png"), &folder, None, Shape::Unpacked), "a (4)");
        assert_eq!(free("d.png", Some(Kind::Jpeg)), "d");
        fs::remove_dir_all(folder).unwrap();
    }
}
