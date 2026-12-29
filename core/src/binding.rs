//! `bind` and `split`: pages of many files into one PDF, and one PDF into many.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use converter::bind::{Bound, Goal, Page, bind, count, split};
use converter::bytes;
use converter::error::Error;

use super::{show, weight};

/// Binds pages of PDF, AI and picture files into one PDF, where text, layers and links stay what they are, or as pictures
/// into one comic
#[derive(Parser)]
#[command(name = "converter bind")]
struct Bind {
    /// The PDF to make, or the comic when it ends in .cbz
    output: PathBuf,
    /// Files in their order. Some pages only: `book.pdf:1-3,7`, `book.pdf:5-` or, backwards, `book.pdf:9-1`.
    /// Turned to the right: `scan.pdf@90`, `scan.pdf:2@180`
    #[arg(required = true)]
    pages: Vec<PathBuf>,
    /// The most it may weigh, such as `10MB`; pictures get lighter for it
    #[arg(long, value_name = "SIZE", value_parser = weight)]
    under: Option<u64>,
    /// Take photographed sheets of paper out of their photos, straight and upright
    #[arg(long)]
    straighten: bool,
    /// Lay the text of scans and photos unseen over them, so that it can be found and copied
    #[arg(long)]
    searchable: bool,
    /// Replace a file of that name
    #[arg(long)]
    overwrite: bool,
}

/// Splits a PDF into many, in a folder of its name.
#[derive(Parser)]
#[command(name = "converter split")]
struct Split {
    input: PathBuf,
    /// The folder for the folder
    output: PathBuf,
    /// The pages of one part, such as `1-3`; may be given more than once. Without it every page is a part
    #[arg(long, value_name = "PAGES")]
    part: Vec<String>,
    /// Replace files of the same names
    #[arg(long)]
    overwrite: bool,
}

/// Does the work if the first word asks for it.
pub fn asked(words: &[OsString]) -> Option<ExitCode> {
    let rest = words.get(1..)?;
    let done = match words.get(1)?.to_str()? {
        "bind" => bound(Bind::parse_from(rest)),
        "split" => parted(Split::parse_from(rest)),
        _ => return None,
    };
    Some(tell(done))
}

/// Says what was made, or what was wrong.
pub fn tell(done: Done) -> ExitCode {
    match done {
        Ok(Bound { output, bytes, losses }) => {
            let lost = if losses.is_empty() { "nothing lost".into() } else { format!("{} losses", losses.len()) };
            println!("{}: done, {lost}; {}", output.display(), bytes::told(bytes));
            losses.iter().for_each(|loss| {
                println!("  {}: {}", if loss.layer.is_empty() { "document" } else { &loss.layer }, loss.what);
            });
            ExitCode::SUCCESS
        }
        Err((file, why)) => {
            eprintln!("{}: not done, {why}", file.display());
            ExitCode::FAILURE
        }
    }
}

pub type Done = Result<Bound, (PathBuf, String)>;

fn bound(Bind { output, pages, under, straighten, searchable, overwrite }: Bind) -> Done {
    if output.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("cbz")) && (under.is_some() || searchable) {
        return Err((output, "--under and --searchable are for a PDF".into()));
    }
    let mut all = Vec::new();
    for asked in pages {
        let (file, list, turns) = parts(&asked).map_err(|why| (asked.clone(), why))?;
        let told = |error: Error| (file.clone(), error.to_string());
        let count = count(&file).map_err(told)?;
        let numbers = list.map_or_else(|| Some((0..count).collect()), |list| places(&list, count));
        let numbers = numbers.ok_or_else(|| (asked.clone(), format!("these pages are not there, it has {count}")))?;
        all.extend(numbers.into_iter().map(|number| Page { file: file.clone(), number, turns, straighten }));
    }
    bind(&all, Goal { output: &output, overwrite, limit: under, searchable, about: None }, &show)
        .map_err(|(file, error)| (file, error.to_string()))
}

fn parted(Split { input, output, part, overwrite }: Split) -> Done {
    let told = |error: Error| (input.clone(), error.to_string());
    let count = count(&input).map_err(told)?;
    let parts = if part.is_empty() {
        (0..count).map(|page| vec![page]).collect()
    } else {
        let read = |list: &String| {
            places(list, count).ok_or_else(|| (input.clone(), format!("pages {list} are not there, it has {count}")))
        };
        part.iter().map(read).collect::<Result<Vec<_>, _>>()?
    };
    split(&input, &parts, &output, overwrite, &show).map_err(told)
}

/// The file, its pages if only some are asked for, and quarters to turn them. A file of that very name comes first.
/// What stands behind a file that is there has to make sense; anything else may be a part of a name.
fn parts(asked: &Path) -> Result<(PathBuf, Option<String>, u8), String> {
    let (false, Some(text)) = (asked.exists(), asked.to_str()) else { return Ok((asked.to_owned(), None, 0)) };
    let is_file = |text: &str| Path::new(text).is_file();
    let (text, turns) = match text.rsplit_once('@') {
        Some((rest, angle)) => match angle.parse::<i32>() {
            Ok(angle) if angle % 90 == 0 => (rest, (angle.rem_euclid(360) / 90) as u8),
            _ if is_file(rest) || rest.rsplit_once(':').is_some_and(|(file, _)| is_file(file)) => {
                return Err(format!("pages turn by 90, 180 or 270 degrees, not by \"{angle}\""));
            }
            _ => (text, 0),
        },
        None => (text, 0),
    };
    let is_list = |list: &str| !list.is_empty() && list.bytes().all(|byte| byte.is_ascii_digit() || b",-".contains(&byte));
    match text.rsplit_once(':') {
        Some((file, list)) if is_list(list) => Ok((file.into(), Some(list.into()), turns)),
        Some((file, list)) if is_file(file) => Err(format!("pages are asked for as 1-3,7 or 5-, not as \"{list}\"")),
        _ => Ok((text.into(), None, turns)),
    }
}

/// `1-3,7,5-` as places from 0 on.
fn places(list: &str, count: usize) -> Option<Vec<usize>> {
    let mut places = Vec::new();
    for piece in list.split(',') {
        let number = |text: &str| text.parse().ok().filter(|number| (1..=count).contains(number)).map(|number: usize| number - 1);
        let (first, last) = match piece.split_once('-') {
            Some((first, "")) => (number(first)?, count - 1),
            Some((first, last)) => (number(first)?, number(last)?),
            None => (number(piece)?, number(piece)?),
        };
        if first <= last { places.extend(first..=last) } else { places.extend((last..=first).rev()) }
    }
    Some(places)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_of_pages_are_read() {
        assert_eq!(places("1-3,7,5-", 7), Some(vec![0, 1, 2, 6, 4, 5, 6]));
        assert_eq!(places("3-1", 3), Some(vec![2, 1, 0]));
        for wrong in ["0", "8", "1-8", "-3", "1,,2", "a", ""] {
            assert_eq!(places(wrong, 7), None, "{wrong}");
        }
    }

    #[test]
    fn a_file_may_stand_with_its_pages() {
        let read = |text: &str| {
            let (file, list, turns) = parts(Path::new(text)).unwrap();
            (file.to_str().unwrap().to_owned(), list, turns)
        };
        assert_eq!(read("C:/none/a.pdf"), ("C:/none/a.pdf".into(), None, 0));
        assert_eq!(read("C:/none/a.pdf:2-"), ("C:/none/a.pdf".into(), Some("2-".into()), 0));
        assert_eq!(read("a.pdf:1,3@270"), ("a.pdf".into(), Some("1,3".into()), 3));
        assert_eq!(read("a.pdf@90"), ("a.pdf".into(), None, 1));
        assert_eq!(read("a.pdf@-90"), ("a.pdf".into(), None, 3));
        // No such file, so that is its name.
        assert_eq!(read("a.pdf@45"), ("a.pdf@45".into(), None, 0));
        assert_eq!(read("cut @2x.pdf"), ("cut @2x.pdf".into(), None, 0));
    }

    #[test]
    fn what_makes_no_sense_behind_a_file_is_told() {
        let there = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
        for (behind, told) in [
            ("@45", "\"45\""),
            (":1-3@45", "\"45\""),
            ("@left", "\"left\""),
            (":1-b", "\"1-b\""),
            (":", "\"\""),
            (":x@90", "\"x\""),
        ] {
            let why = parts(Path::new(&format!("{there}{behind}"))).unwrap_err();
            assert!(why.ends_with(told), "{why}");
        }
    }
}
