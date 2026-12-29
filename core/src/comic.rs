//! Comics: archives of pictures that are pages, as PDF, and a PDF or pages of many files as such an archive.

use std::cmp::Ordering;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::bind::{self, Bound, Goal, Page};
use crate::document::Loss;
use crate::error::{Error, Result};
use crate::kind::{Family, Kind};
use crate::media::{self, Pages, Progress};
use crate::packed::{self, Packed, Password};
use crate::pdf::{About, Source, about, is_from_right, photo};
use crate::place::Part;
use crate::svg;
use crate::xml::{Element, escaped, text_of};

/// Beside the pages; readers of comics know it.
const TOLD: &str = "ComicInfo.xml";
const REST: &str = "what is not a picture is not in it";

pub fn is(kind: Kind) -> bool {
    matches!(kind, Kind::Cbz | Kind::Cbr | Kind::Cb7 | Kind::Cbt)
}

pub fn can(from: Kind, to: Kind) -> bool {
    to == Kind::Pdf && from.family() == Family::Archive && !matches!(from, Kind::Gzip | Kind::Bzip2 | Kind::Xz)
        || (from, to) == (Kind::Pdf, Kind::Cbz)
}

/// Whether this very archive can become a book of pictures.
pub fn suits(input: &Path, from: Kind) -> bool {
    is(from) || from == Kind::Pdf || packed::begins_with(input, from, is_picture_name)
}

fn is_picture_name(name: &str) -> bool {
    let kind = Kind::named(Path::new(name));
    !is_hidden(name) && kind.is_some_and(|kind| kind.family() == Family::Picture && bind::has_pages(kind))
}

/// What programs leave behind for themselves.
fn is_hidden(name: &str) -> bool {
    let is = |part: &str| part.starts_with('.') || part == "__MACOSX" || part.eq_ignore_ascii_case("thumbs.db");
    name.split(std::path::is_separator).any(is)
}

pub fn convert(input: &Path, from: Kind, password: Option<&Password>, output: &Path, progress: Progress) -> Result<Vec<Loss>> {
    if from == Kind::Pdf { pack(input, output, progress) } else { bound(input, from, password, output, progress) }
}

fn bound(input: &Path, from: Kind, password: Option<&Password>, output: &Path, progress: Progress) -> Result<Vec<Loss>> {
    const UNPACKING: f32 = 0.3;
    let room = Part::folder(&output.with_extension("pages"))?;
    Packed::open(input, from, password)?.unpack(&room.0, "", None, &|done| progress(done * UNPACKING))?;
    let mut files = Vec::new();
    gather(&room.0, &room.0, &mut files)?;
    files.sort_by(|(one, _), (other, _)| in_order(one, other));
    let is_told = |name: &str| name.rsplit('/').next().is_some_and(|name| name.eq_ignore_ascii_case(TOLD));
    let told = files.iter().find(|(name, _)| is_told(name)).and_then(|(_, file)| fs::read(file).ok());
    let about = told.and_then(|told| Element::read(&text_of(&told)).ok()).map(|told| about_of(&told)).unwrap_or_default();
    files.retain(|(name, _)| !is_hidden(name) && !is_told(name));
    let all = files.len();
    let pages: Vec<Page> = files
        .into_iter()
        .filter(|(_, file)| is_picture(file))
        .map(|(_, file)| Page { file, number: 0, turns: 0, straighten: false })
        .collect();
    if pages.is_empty() {
        return Err(Error::Lacks("picture"));
    }
    let goal = Goal { output, overwrite: true, limit: None, searchable: false, about: Some(&about) };
    let bound = bind::bind(&pages, goal, &|done| progress(UNPACKING + done * (1.0 - UNPACKING))).map_err(|(_, error)| error)?;
    let mut losses: Vec<Loss> = Vec::new();
    for Loss { what, .. } in bound.losses {
        // Whose loss it is says little when there are hundreds of pages.
        if !losses.iter().any(|loss| loss.what == what) {
            losses.push(Loss { layer: String::new(), what });
        }
    }
    if pages.len() < all {
        losses.push(Loss { layer: String::new(), what: REST.into() });
    }
    Ok(losses)
}

/// What such a comic tells of itself.
fn about_of(told: &Element) -> About {
    let value = |name: &str| {
        let value = told.child(name)?.text().trim().to_owned();
        Some(value).filter(|value| !value.is_empty() && value != "-1")
    };
    let volume = value("Volume").map(|volume| format!("Vol. {volume}"));
    let number = value("Number").map(|number| format!("#{number}"));
    let series: Vec<_> = value("Series").into_iter().chain(volume).chain(number).collect();
    let series = Some(series.join(" ")).filter(|series| !series.is_empty());
    let title = series.into_iter().chain(value("Title")).collect::<Vec<_>>().join(": ");
    let pages = told.child("Pages").into_iter().flat_map(Element::children);
    let parts = pages.filter_map(|page| {
        let name = page.get("Bookmark").map(str::trim).filter(|name| !name.is_empty())?;
        Some((page.get("Image")?.trim().parse().ok()?, name.to_owned()))
    });
    About {
        title,
        author: value("Writer").or_else(|| value("Penciller")).unwrap_or_default(),
        is_from_right: value("Manga").as_deref() == Some("YesAndRightToLeft"),
        parts: parts.collect(),
    }
}

/// The same for a reader of comics. None when there is nothing to tell.
fn told_of(about: &About) -> Option<String> {
    let value = |name: &str, value: &str| {
        if value.is_empty() { String::new() } else { format!("  <{name}>{}</{name}>\n", escaped(value)) }
    };
    let part = |(page, name): &(usize, String)| format!("    <Page Image=\"{page}\" Bookmark=\"{}\"/>\n", escaped(name));
    let parts: Vec<_> = about.parts.iter().map(part).collect();
    let inside = value("Title", &about.title)
        + &value("Writer", &about.author)
        + if about.is_from_right { "  <Manga>YesAndRightToLeft</Manga>\n" } else { "" }
        + &if about.parts.is_empty() { String::new() } else { format!("  <Pages>\n{}  </Pages>\n", parts.concat()) };
    (!inside.is_empty()).then(|| format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<ComicInfo>\n{inside}</ComicInfo>\n"))
}

fn is_picture(file: &Path) -> bool {
    Kind::of(file).ok().flatten().is_some_and(|kind| kind.family() == Family::Picture && bind::has_pages(kind))
}

/// Every file below a folder, with its name from there.
fn gather(top: &Path, folder: &Path, files: &mut Vec<(String, PathBuf)>) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_dir() {
            gather(top, &path, files)?;
        } else {
            let name = path.strip_prefix(top).unwrap_or(&path).to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
            files.push((name, path));
        }
    }
    Ok(())
}

/// As people count: page 2 comes before page 10. What lies in a folder comes behind the pages beside that folder.
fn in_order(one: &str, other: &str) -> Ordering {
    let folders = |name: &str| name.rsplit_once('/').map_or(String::new(), |(folders, _)| folders.to_lowercase());
    let by_folder = by_numbers(&folders(one), &folders(other));
    by_folder.then_with(|| by_numbers(&one.to_lowercase(), &other.to_lowercase())).then_with(|| one.cmp(other))
}

fn by_numbers(mut one: &str, mut other: &str) -> Ordering {
    let digits = |text: &str| text.len() - text.trim_start_matches(|sign: char| sign.is_ascii_digit()).len();
    loop {
        let (Some(first), Some(second)) = (one.chars().next(), other.chars().next()) else {
            return one.len().cmp(&other.len());
        };
        let (here, there) = (digits(one), digits(other));
        if here > 0 && there > 0 {
            let (number, second) = (one[..here].trim_start_matches('0'), other[..there].trim_start_matches('0'));
            match number.len().cmp(&second.len()).then_with(|| number.cmp(second)) {
                Ordering::Equal => (one, other) = (&one[here..], &other[there..]),
                order => return order,
            }
        } else if first == second {
            (one, other) = (&one[first.len_utf8()..], &other[second.len_utf8()..]);
        } else {
            return first.cmp(&second);
        }
    }
}

/// What a page is that can go in just as its file is. A JPEG may ask to be turned or have the colours of print.
fn ready(page: &Page) -> Result<Option<Kind>> {
    let kind = Kind::of(&page.file)?.filter(|kind| matches!(kind, Kind::Png | Kind::WebP));
    let Some(kind) = kind.filter(|_| page.turns.is_multiple_of(4) && !page.straighten) else { return Ok(None) };
    Ok((media::sheets(&page.file, kind)? == 1).then_some(kind))
}

/// Pages of many files as pictures in one archive, in this order. A picture that needs no change stays the very same.
pub fn of_pages(pages: &[Page], goal: Goal, progress: Progress, at_fault: &mut PathBuf) -> Result<Bound> {
    const BINDING: f32 = 0.4;
    const DRAWING: f32 = 0.95;
    let room = Part::folder(&goal.output.with_extension("pages"))?;
    let digits = pages.len().to_string().len().max(3);
    let (mut files, mut others) = (Vec::new(), Vec::new());
    for (at, page) in pages.iter().enumerate() {
        *at_fault = page.file.clone();
        if let Some(kind) = ready(page)? {
            files.push((format!("{:0digits$}.{}", at + 1, kind.endings()[0]), page.file.clone()));
        } else {
            others.push((format!("{:0digits$}.jpg", at + 1), page));
        }
    }
    let mut losses: Vec<Loss> = Vec::new();
    if !others.is_empty() {
        let book = room.0.join("book.pdf");
        let wanted: Vec<_> = others.iter().map(|(_, page)| (*page).clone()).collect();
        let bound = Goal { output: &book, overwrite: true, limit: None, searchable: false, about: None };
        losses = bind::bind(&wanted, bound, &|done| progress(done * BINDING))
            .map_err(|(file, error)| {
                *at_fault = file;
                error
            })?
            .losses;
        let sheets = Pages::open(&book, Kind::Pdf)?;
        let source = Source::open(fs::read(&book)?).ok();
        for (number, (name, page)) in others.into_iter().enumerate() {
            *at_fault = page.file.clone();
            let here = |done: f32| progress(BINDING + (number as f32 + done) / wanted.len() as f32 * (DRAWING - BINDING));
            if here(0.0).is_break() {
                return Err(Error::Stopped);
            }
            let path = room.0.join(&name);
            if let Some(photo) = source.as_ref().and_then(|source| photo(source, number)) {
                fs::write(&path, photo)?;
            } else {
                // A picture is drawn as large as it is, so that turning it takes nothing away.
                let kind = Kind::of(&page.file)?.filter(|&kind| kind.family() == Family::Picture && !svg::is(kind));
                let sides = kind.and_then(|kind| media::measure(&page.file, kind).ok()?.size);
                let longest = sides.map(|(width, height)| width.max(height));
                losses.extend(sheets.write_page(number as u32, longest, Kind::Jpeg, &path, &here)?);
            }
            files.push((name, path));
        }
    }
    *at_fault = goal.output.to_owned();
    files.sort();
    let part = Part::of(goal.output)?;
    packed::pack(&files, &part.0, &|done| progress(DRAWING + done * (1.0 - DRAWING)))?;
    let bytes = part.length()?;
    part.finish(goal.output, goal.overwrite)?;
    let mut told: Vec<Loss> = Vec::new();
    for loss in losses {
        if !told.contains(&loss) {
            told.push(loss);
        }
    }
    Ok(Bound { output: goal.output.to_owned(), bytes, losses: told })
}

/// The pages of a PDF as pictures in an archive. A page that is a photo stays the very same photo.
fn pack(input: &Path, output: &Path, progress: Progress) -> Result<Vec<Loss>> {
    const DRAWING: f32 = 0.95;
    let pages = Pages::open(input, Kind::Pdf)?;
    let source = Source::open(fs::read(input)?).ok();
    let room = Part::folder(&output.with_extension("pages"))?;
    let (mut losses, mut files) = (Vec::<Loss>::new(), Vec::new());
    let digits = pages.count().to_string().len().max(3);
    for number in 0..pages.count() {
        let of_page = |done: f32| progress((number as f32 + done) / pages.count() as f32 * DRAWING);
        if of_page(0.0).is_break() {
            return Err(Error::Stopped);
        }
        let name = format!("{:0digits$}.jpg", number + 1);
        let path = room.0.join(&name);
        if let Some(photo) = source.as_ref().and_then(|source| photo(source, number as usize)) {
            fs::write(&path, photo)?;
        } else {
            for loss in pages.write_page(number, None, Kind::Jpeg, &path, &of_page)? {
                if !losses.contains(&loss) {
                    losses.push(loss);
                }
            }
        }
        files.push((name, path));
    }
    if let Some(told) = source.as_ref().and_then(|source| {
        let [title, author, _] = about(source);
        told_of(&About { title, author, is_from_right: is_from_right(source), parts: source.parts() })
    }) {
        let path = room.0.join(TOLD);
        fs::write(&path, told)?;
        files.push((TOLD.into(), path));
    }
    packed::pack(&files, output, &|done| progress(DRAWING + done * (1.0 - DRAWING)))?;
    Ok(losses)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_comic_tells_goes_into_the_book_and_back() {
        let of = |inside: &str| about_of(&Element::read(&format!("<ComicInfo>{inside}</ComicInfo>")).unwrap());
        let whole =
            of("<Title>The &amp; end</Title><Series>River</Series><Number>3</Number><Volume>-1</Volume><Writer>A. Mill</Writer>\
             <Manga>YesAndRightToLeft</Manga><Pages><Page Image=\"0\"/><Page Image=\"4\" Bookmark=\"Two\"/></Pages>");
        assert_eq!((whole.title.as_str(), whole.author.as_str(), whole.is_from_right), ("River #3: The & end", "A. Mill", true));
        assert_eq!(whole.parts, [(4, "Two".to_owned())]);
        let told = told_of(&whole).unwrap();
        assert_eq!(about_of(&Element::read(&told).unwrap()), whole);
        assert_eq!((of("<Manga>Yes</Manga>"), told_of(&About::default())), (About::default(), None));
    }

    #[test]
    fn pages_come_as_people_count_them() {
        let wanted = [
            "cover.jpg",
            "page 9.jpg",
            "page 009a.jpg",
            "Page 10.jpg",
            "a 2/1.png",
            "a 2/0002.png",
            "a 2/x.png",
            "a 10/x.png",
            "b/1.jpg",
        ];
        let mut names = wanted;
        names.reverse();
        names.sort_by(|one, other| in_order(one, other));
        assert_eq!(names, wanted);
    }

    #[test]
    fn what_programs_leave_behind_is_no_page() {
        assert!(is_hidden("__MACOSX/._1.jpg") && is_hidden("a/Thumbs.db") && is_hidden(".DS_Store") && !is_hidden("a.b/1.jpg"));
        assert!(is_picture_name("a/1.JPG") && !is_picture_name("ComicInfo.xml") && !is_picture_name("a.pdf"));
    }
}
