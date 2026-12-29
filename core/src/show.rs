//! Several pictures, and a sound if there is one, become one video or one moving picture.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

use crate::bind::Bound;
use crate::error::{Error, Result, guarded};
use crate::kind::Kind;
use crate::media::{self, Progress};
pub use crate::media::{Show, Slide};
use crate::place::Part;

/// Writes them in this order into `output`, whose name says what it becomes. The files are only read. An error tells the file
/// it came from.
pub fn show(
    slides: &[Slide],
    show: Show,
    output: &Path,
    overwrite: bool,
    progress: Progress,
) -> std::result::Result<Bound, (PathBuf, Error)> {
    let mut at_fault = None;
    let shown = guarded(|| {
        let to = Kind::named(output).filter(|&kind| media::can_show(kind)).ok_or(Error::NoShow)?;
        let is_original =
            || slides.iter().any(|slide| is_same(&slide.file, output)) || show.sound.is_some_and(|sound| is_same(sound, output));
        if output.exists() && (!overwrite || is_original()) {
            return Err(Error::OutputExists(output.display().to_string()));
        }
        if slides.is_empty() {
            return Err(Error::Lacks("picture"));
        }
        if let Some(folder) = output.parent() {
            fs::create_dir_all(folder)?;
        }
        let part = Part::of(output)?;
        let losses = media::show(slides, show, to, &part.0, &mut at_fault, progress)?;
        if Kind::of(&part.0)? != Some(to) {
            return Err(Error::Broken);
        }
        let bytes = part.length()?;
        part.finish(output, overwrite)?;
        Ok(Bound { output: output.to_owned(), bytes, losses })
    });
    shown.map_err(|error| (at_fault.unwrap_or_else(|| output.to_owned()), error))
}

fn is_same(a: &Path, b: &Path) -> bool {
    let plain = |path: &Path| fs::canonicalize(path).ok();
    plain(a).is_some_and(|a| Some(a) == plain(b))
}

/// The pictures in a folder, in the order of their names; `2` comes before `10`.
pub fn pictures_in(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_file() && Kind::of(&path).unwrap_or(None).is_some_and(media::is_picture) {
            files.push(path);
        }
    }
    files.sort_by(|one, other| in_order(&name(one), &name(other)));
    Ok(files)
}

fn name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().to_lowercase()
}

fn in_order(one: &str, other: &str) -> Ordering {
    let number = |text: &str| text.len() - text.trim_start_matches(|sign: char| sign.is_ascii_digit()).len();
    let (mut one, mut other) = (one, other);
    loop {
        let (Some(a), Some(b)) = (one.chars().next(), other.chars().next()) else { return one.len().cmp(&other.len()) };
        let digits = (number(one), number(other));
        let (order, steps) = if digits.0 > 0 && digits.1 > 0 {
            let plain = |text: &'_ str, digits: usize| text[..digits].trim_start_matches('0').to_owned();
            let (a, b) = (plain(one, digits.0), plain(other, digits.1));
            (a.len().cmp(&b.len()).then_with(|| a.cmp(&b)), digits)
        } else {
            (a.cmp(&b), (a.len_utf8(), b.len_utf8()))
        };
        if order.is_ne() {
            return order;
        }
        (one, other) = (&one[steps.0..], &other[steps.1..]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_put_in_order_as_people_count() {
        let mut names = vec!["b1", "a10", "a2", "a", "a02b", "ä3", "a2b", ""];
        names.sort_by(|one, other| in_order(one, other));
        assert_eq!(names, ["", "a", "a2", "a02b", "a2b", "a10", "b1", "ä3"]);
    }
}
