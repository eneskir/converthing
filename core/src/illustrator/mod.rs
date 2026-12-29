//! Reads the drawings that Illustrator keeps in its own words.

mod art;
mod document;
mod lay;
mod letters;
mod old;
mod own;
mod read;
mod scan;
mod text;
mod words;

use std::fs;
use std::path::Path;

use crate::document::{Loss, times};
use crate::error::{Error, Result};
use crate::pdf;
use crate::place::Part;
use crate::postscript;

pub use own::read;
pub use words::whole;

/// A PDF for a PostScript drawing, or for a file whose pages show nothing while Illustrator's own data holds the drawing, and
/// what is missing in it.
pub fn shown(file: Vec<u8>) -> Result<Option<(Vec<u8>, Vec<Loss>)>> {
    if words::is_postscript(&file) {
        // Illustrator's own data has the layers, which a program for printers does not know.
        if words::is_known(&file)
            && let Ok(Some(drawn)) = as_pdf(file.clone())
        {
            return Ok(Some(drawn));
        }
        return postscript::as_pdf(&file).map(Some);
    }
    // What is wrong with a file that cannot be read is told by those who need it.
    if !pdf::is_kept_back(file.clone()).unwrap_or(false) {
        return Ok(None);
    }
    as_pdf(pdf::private_data(file)?.unwrap_or_default())
}

/// The same as a file beside `output`.
pub fn stand_in(input: &Path, output: &Path) -> Result<Option<(Part, Vec<Loss>)>> {
    let Some((file, losses)) = shown(fs::read(input)?)? else { return Ok(None) };
    if let Some(folder) = output.parent() {
        fs::create_dir_all(folder)?;
    }
    let part = Part::of(output)?;
    fs::write(&part.0, file)?;
    Ok(Some((part, losses)))
}

/// The drawing as a PDF file, the form that every other way takes, and what is missing there. None if nothing was drawn.
pub fn as_pdf(private: Vec<u8>) -> Result<Option<(Vec<u8>, Vec<Loss>)>> {
    written(private, false)
}

fn written(private: Vec<u8>, is_hasty: bool) -> Result<Option<(Vec<u8>, Vec<Loss>)>> {
    let (words, is_cut) = whole(private).map_err(|_| Error::OnlyIllustrator)?;
    let drawing = read::read(&words);
    if drawing.items.is_empty() && drawing.losses.is_empty() {
        return if drawing.is_whole { Ok(None) } else { Err(Error::OnlyIllustrator) };
    }
    let is_cut = is_cut || !drawing.is_whole;
    let (file, laid) = lay::lay(&drawing, is_hasty)?;
    let mut losses: Vec<Loss> = Vec::new();
    let mut counts: Vec<((String, String), usize)> = Vec::new();
    let read = drawing.losses.into_iter().map(|(layer, what)| (layer, what.to_owned()));
    for lost in read.chain(laid) {
        match counts.iter_mut().find(|(known, _)| *known == lost) {
            Some((_, count)) => *count += 1,
            None => counts.push((lost, 1)),
        }
    }
    if is_cut {
        losses.push(Loss { layer: String::new(), what: "the end of the drawing is missing: its data breaks off".to_owned() });
    }
    losses.extend(counts.into_iter().map(|((layer, what), count)| Loss { layer, what: times(&what, count) }));
    Ok(Some((file, losses)))
}
