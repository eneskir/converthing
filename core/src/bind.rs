//! Makes one PDF or comic of pages from many files, and many PDFs of the pages of one.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::thread;

use serde::Deserialize;

use crate::document::Loss;
use crate::error::{Error, Result, guarded};
use crate::illustrator;
use crate::kind::Kind;
use crate::media::{self, Drawn, Progress};
use crate::pdf::{self, About, Book, Source, Wanted, thin};
use crate::place::Part;
use crate::{comic, svg, text};

/// As many pictures are read at a time.
const HANDS: usize = 4;

/// A page of a file. A picture is a page as well.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Page {
    pub file: PathBuf,
    /// Its place in the file, from 0 on.
    pub number: usize,
    /// To the right, in quarters.
    pub turns: u8,
    /// A photographed sheet of paper is taken out of its photo. Means nothing for a page of a document.
    #[serde(default)]
    pub straighten: bool,
}

#[derive(Debug)]
pub struct Bound {
    pub output: PathBuf,
    pub bytes: u64,
    /// The layer is the name of the file when there are several.
    pub losses: Vec<Loss>,
}

/// Whether pages of such a file can go into a PDF.
pub fn has_pages(kind: Kind) -> bool {
    is_document(kind) || media::can(kind, Kind::Pdf)
}

fn is_document(kind: Kind) -> bool {
    matches!(kind, Kind::Pdf | Kind::Ai) || svg::is(kind)
}

fn kind(file: &Path) -> Result<Kind> {
    let kind = Kind::of(file)?.ok_or(Error::Unknown)?;
    if has_pages(kind) { Ok(kind) } else { Err(Error::CannotBecome { from: kind, to: Kind::Pdf }) }
}

pub fn count(file: &Path) -> Result<usize> {
    guarded(|| match kind(file)? {
        from if is_document(from) => Ok(open(file)?.0.count()),
        from => media::sheets(file, from),
    })
}

/// A picture of a page as it lies in its file.
pub fn look(file: &Path, page: usize, longest: u32) -> Result<Vec<u8>> {
    guarded(|| media::look_at(file, kind(file)?, page, longest))
}

/// A picture of a page as [`Page::straighten`] makes it, or none when that changes nothing.
pub fn look_straight(file: &Path, page: usize, longest: u32) -> Result<Option<Vec<u8>>> {
    guarded(|| media::look_straight(file, kind(file)?, page, longest))
}

/// Whether [`Page::straighten`] means something for the pages of such a file.
pub fn can_straighten(kind: Kind) -> bool {
    media::can_straighten(kind, Kind::Pdf)
}

/// The pages, and what is missing in them already.
fn open(file: &Path) -> Result<(Source, Vec<Loss>)> {
    let (data, losses) = if Kind::of(file)?.is_some_and(svg::is) {
        svg::shown(file)?
    } else {
        let data = fs::read(file)?;
        illustrator::shown(data.clone())?.unwrap_or((data, Vec::new()))
    };
    let source = Source::open(data)?;
    if source.is_excuse() { Err(Error::NoDrawing) } else { Ok((source, losses)) }
}

/// The file that pages are bound into.
#[derive(Clone, Copy)]
pub struct Goal<'a> {
    pub output: &'a Path,
    pub overwrite: bool,
    /// The most bytes it may have.
    pub limit: Option<u64>,
    /// Whether the text in its pictures can be found and copied.
    pub searchable: bool,
    /// What pages that are pictures alone say about themselves.
    pub about: Option<&'a About>,
}

/// Binds the pages into one file, in this order: a comic when its name says so, else a PDF. The files are only read.
/// An error tells the file it came from.
pub fn bind(pages: &[Page], goal: Goal, progress: Progress) -> std::result::Result<Bound, (PathBuf, Error)> {
    let mut at_fault = goal.output.to_owned();
    let bound = guarded(|| {
        make_room(pages, goal)?;
        if Kind::named(goal.output) == Some(Kind::Cbz) {
            return comic::of_pages(pages, goal, progress, &mut at_fault);
        }
        bind_here(pages, goal, progress, &mut at_fault)
    });
    bound.map_err(|error| (at_fault, error))
}

/// Nothing may stand where the result goes, unless it may be replaced. An original would go away with it.
fn make_room(pages: &[Page], Goal { output, overwrite, .. }: Goal) -> Result<()> {
    if output.exists() && (!overwrite || pages.iter().any(|page| is_same(&page.file, output))) {
        return Err(Error::OutputExists(output.display().to_string()));
    }
    output.parent().map_or(Ok(()), |folder| Ok(fs::create_dir_all(folder)?))
}

fn bind_here(pages: &[Page], goal: Goal, progress: Progress, at_fault: &mut PathBuf) -> Result<Bound> {
    let Goal { output, overwrite, limit, searchable, about } = goal;
    // How long the steps take beside each other: binding, reading, making it lighter.
    let steps = [3.0, if searchable { 12.0 } else { 0.0 }, if limit.is_some() { 7.0 } else { 0.0 }];
    let of_step = |step: usize, part: f32| {
        let before: f32 = steps[..step].iter().sum();
        progress((before + part * steps[step]) / steps.iter().sum::<f32>())
    };
    let mut files: Vec<&Path> = Vec::new();
    let mut seen = HashSet::new();
    files.extend(pages.iter().map(|page| page.file.as_path()).filter(|file| seen.insert(*file)));
    let part = Part::of(output)?;
    let mut book = Book::new(BufWriter::new(File::create(&part.0)?), pages.len())?;
    let documents = files.iter().filter(|file| kind(file).is_ok_and(is_document));
    let protected = documents.filter_map(|file| Some((*file, pdf::protection(fs::read(file).ok()?)?)));
    let (protected, protections): (Vec<_>, Vec<_>) = protected.unzip();
    book.protect(&protections);
    if let Some(about) = about {
        book.tell(about)?;
    }
    let (mut losses, mut done) = (Vec::new(), 0);
    let mut lost = |file: &Path, lost: Vec<Loss>| {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        losses.extend(lost.into_iter().map(|Loss { layer, what }| match (files.len(), layer.is_empty()) {
            (1, _) => Loss { layer, what },
            (_, true) => Loss { layer: name.clone().into_owned(), what },
            (_, false) => Loss { layer: format!("{name}/{layer}"), what },
        }));
    };
    for file in protected.into_iter().filter(|_| files.len() > 1) {
        lost(file, vec![Loss { layer: String::new(), what: "its protection holds for the whole PDF now".into() }]);
    }
    let mut waiting = &files[..];
    while let Some(file) = waiting.first() {
        *at_fault = file.to_path_buf();
        let of_all = |part: f32| of_step(0, (done as f32 + part) / pages.len() as f32);
        if of_all(0.0).is_break() {
            return Err(Error::Stopped);
        }
        let from = kind(file)?;
        if is_document(from) {
            let wanted = wanted(pages, file);
            let of_file = |part: f32| of_all(part * wanted.len() as f32);
            let of_all = |what| Loss { layer: String::new(), what };
            let (source, missing) = open(file)?;
            let taken = book.take(&source, &wanted, files.len() == 1, &of_file)?;
            lost(file, missing.into_iter().chain(taken.into_iter().map(of_all)).collect());
            done += wanted.len();
            waiting = &waiting[1..];
            continue;
        }
        let run = waiting.iter().take(HANDS).take_while(|file| kind(file).is_ok_and(|kind| !is_document(kind))).count();
        let of_run = |_| of_all(0.0);
        let draw = |file: &Path| Drawn::of(file, kind(file)?, &wanted(pages, file), &of_run);
        let drawn: Vec<_> = thread::scope(|scope| {
            let hands: Vec<_> = waiting[..run].iter().map(|file| scope.spawn(|| draw(file))).collect();
            hands.into_iter().map(|hand| hand.join().unwrap_or(Err(Error::Broken))).collect()
        });
        for (file, drawn) in waiting[..run].iter().zip(drawn) {
            *at_fault = file.to_path_buf();
            lost(file, drawn?.put(&mut book)?);
            done += wanted(pages, file).len();
        }
        waiting = &waiting[run..];
    }
    *at_fault = output.to_owned();
    losses.extend(book.finish()?.into_iter().map(|what| Loss { layer: String::new(), what }));
    let mut part = part;
    if searchable {
        let read = Part::of(output)?;
        let (is_written, lost) = text::add_text(&part.0, &read.0, None, &|done| of_step(1, done))?;
        losses.extend(lost);
        if is_written {
            part = read;
        }
    }
    if let Some(limit) = limit.filter(|limit| part.length().is_ok_and(|bytes| bytes > *limit)) {
        let light = Part::of(output)?;
        let mut out = BufWriter::new(File::create(&light.0)?);
        let lost = thin(&Source::open(fs::read(&part.0)?)?, limit, &mut out, &|done| of_step(2, done))?;
        out.flush()?;
        drop(out);
        losses.extend(lost.into_iter().map(|what| Loss { layer: String::new(), what }));
        part = light;
    }
    let bytes = part.length()?;
    part.finish(output, overwrite)?;
    Ok(Bound { output: output.to_owned(), bytes, losses })
}

fn wanted(pages: &[Page], file: &Path) -> Vec<Wanted> {
    let of_file = pages.iter().enumerate().filter(|(_, page)| page.file == file);
    of_file.map(|(at, page)| Wanted { at, page: page.number, turns: page.turns, straighten: page.straighten }).collect()
}

pub(crate) fn is_same(a: &Path, b: &Path) -> bool {
    let plain = |path: &Path| fs::canonicalize(path).ok();
    plain(a).is_some_and(|a| Some(a) == plain(b))
}

/// Writes each of the `pieces`, which are lists of places in the file, into a folder of the file's name.
pub fn split(file: &Path, pieces: &[Vec<usize>], folder: &Path, overwrite: bool, progress: Progress) -> Result<Bound> {
    guarded(|| {
        if !is_document(kind(file)?) {
            return Err(Error::Lacks("page to split off"));
        }
        let (source, mut losses) = open(file)?;
        let name = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let output = folder.join(&name);
        if output.exists() && !overwrite {
            return Err(Error::OutputExists(output.display().to_string()));
        }
        fs::create_dir_all(folder)?;
        let part = Part::folder(&output)?;
        for (number, piece) in pieces.iter().enumerate() {
            if progress(number as f32 / pieces.len() as f32).is_break() {
                return Err(Error::Stopped);
            }
            let out = File::create(part.0.join(format!("{name}-{}.pdf", number + 1)))?;
            let mut book = Book::new(BufWriter::new(out), piece.len())?;
            let wanted: Vec<_> =
                piece.iter().enumerate().map(|(at, &page)| Wanted { at, page, turns: 0, straighten: false }).collect();
            for what in book.take(&source, &wanted, true, &|_| ControlFlow::Continue(()))? {
                if !losses.iter().any(|loss| loss.what == what) {
                    losses.push(Loss { layer: String::new(), what });
                }
            }
            book.finish()?;
        }
        let bytes = part.length()?;
        part.finish(&output, overwrite)?;
        Ok(Bound { output, bytes, losses })
    })
}
