//! The pictures of a document, each once in the file however often it is shown.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::ops::ControlFlow;
use std::path::Path;

use super::super::picture::Picture;
use super::super::{Block, Document, Shown, Source, What};
use super::{Area, FOOT, Setter, TOP};
use crate::error::{Error, Result};
use crate::kind::Kind;
use crate::matrix::Bounds;
use crate::media::{self, Progress};
use crate::pdf::{Id, Writer, form_of_page};
use crate::place::Part;

const UNSEEN: &str = "pictures that could not be read are not in it";

#[derive(Default)]
pub struct Pictures {
    /// By their numbers in the document, with the area that each covers in points.
    ready: Vec<Option<(Id, Bounds)>>,
    pub losses: Vec<String>,
}

impl Pictures {
    pub fn read<W: Write>(document: &Document, output: &Path, writer: &mut Writer<W>, progress: Progress) -> Result<Self> {
        let source = |what: &What| match what {
            What::Picture(Shown { source: Source::Inside(at), .. }) => Some(*at),
            _ => None,
        };
        let used: BTreeSet<usize> =
            document.all_blocks().flat_map(Block::words).filter_map(|piece| source(&piece.what)).collect();
        let mut pictures = Self { ready: vec![None; document.pictures.len()], losses: Vec::new() };
        for (done, at) in used.iter().enumerate() {
            if progress(done as f32 / used.len() as f32).is_break() {
                return Err(Error::Stopped);
            }
            let Some(picture) = document.pictures.get(*at) else { continue };
            let page = as_page(picture, output).ok();
            let form = page.map_or(Ok(None), |page| form_of_page(writer, page))?;
            if form.is_none() && pictures.losses.is_empty() {
                pictures.losses.push(UNSEEN.to_owned());
            }
            pictures.ready[*at] = form;
        }
        Ok(pictures)
    }

    pub fn get(&self, at: usize) -> Option<(Id, Bounds)> {
        self.ready.get(at).copied().flatten()
    }
}

/// The picture as a PDF of one page, made beside the result.
pub fn as_page(picture: &Picture, output: &Path) -> Result<Vec<u8>> {
    let from = Part::of(&output.with_added_extension(picture.ending()))?;
    let to = Part::of(&output.with_added_extension("page"))?;
    fs::write(&from.0, &picture.bytes)?;
    media::convert(&from.0, picture.kind, Kind::Pdf, media::Bounds::None, &to.0, &|_| ControlFlow::Continue(()))?;
    Ok(fs::read(&to.0)?)
}

impl Setter<'_> {
    /// How large a picture is shown, in points: never larger than the page has room for.
    pub fn size_of(&self, at: usize, shown: &Shown, area: Area) -> Option<(f64, f64)> {
        const POINTS_A_DOT: f64 = 0.75;
        /// For the head of a table or words beside it.
        const LEFT: f64 = 60.0;
        let (_, bounds) = self.pictures.get(at)?;
        let own = (bounds.right - bounds.left, bounds.top - bounds.bottom);
        let (width, height) = match shown.size {
            (Some(width), Some(height)) => (width * POINTS_A_DOT, height * POINTS_A_DOT),
            (Some(width), None) => (width * POINTS_A_DOT, width * POINTS_A_DOT * own.1 / own.0),
            (None, Some(height)) => (height * POINTS_A_DOT * own.0 / own.1, height * POINTS_A_DOT),
            (None, None) => own,
        };
        let share = (area.width() / width).min((FOOT - TOP - LEFT) / height).min(1.0);
        Some((width * share, height * share)).filter(|(width, height)| *width > 0.0 && *height > 0.0)
    }
}
