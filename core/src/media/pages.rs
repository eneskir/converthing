//! The pages of a PDF or an Illustrator file as pictures.

use std::fs;
use std::ops::ControlFlow;
use std::panic::resume_unwind;
use std::path::Path;
use std::thread::{self, ScopedJoinHandle};

use crate::document::Loss;
use crate::error::{Error, Result};
use crate::kind::Kind;
use crate::page::{Paper, Size};
use crate::pdf::{self, Source};

use super::ffmpeg::Progress;
use super::picture::{self, Picture};

/// As fine as print shops ask for.
const FINE: u32 = 300;
/// The largest icon in dots. Drawn in this size it is sharper than made smaller.
const ICON: u32 = 256;

pub fn can(from: Kind, to: Kind) -> bool {
    let is_picture = matches!(to, Kind::Jpeg | Kind::Png | Kind::WebP | Kind::Avif | Kind::Tiff);
    matches!(from, Kind::Pdf | Kind::Ai) && (is_picture || to == Kind::Ico)
}

pub struct Pages {
    paper: Paper,
    from: Kind,
    count: u32,
}

impl Pages {
    pub fn open(path: &Path, from: Kind) -> Result<Self> {
        // Windows would draw the excuse.
        if from == Kind::Ai && Source::open(fs::read(path)?).is_ok_and(|source| source.is_excuse()) {
            return Err(Error::NoDrawing);
        }
        let paper = match Paper::open(path) {
            // Windows has many words for that.
            Err(_) if pdf::is_locked(fs::read(path)?) => return Err(Error::Locked),
            paper => paper?,
        };
        let count = paper.pages();
        Ok(Self { paper, from, count })
    }

    pub fn count(&self) -> u32 {
        self.count
    }

    /// Draws the first page to `output`.
    pub fn write_first(&self, to: Kind, output: &Path, progress: Progress) -> Result<Vec<Loss>> {
        let mut losses = self.write(0, usual(to), to, output, progress)?;
        if self.count > 1 {
            losses.push("only the first page is there".into());
        }
        Ok(told(losses))
    }

    /// Draws every page into `folder`, each named after its number.
    pub fn write_all(&self, to: Kind, folder: &Path, name: &str, progress: Progress) -> Result<Vec<Loss>> {
        let mut losses = Vec::new();
        let mut add = |more: Vec<String>| {
            for loss in more {
                if !losses.contains(&loss) {
                    losses.push(loss);
                }
            }
        };
        // Windows draws with few hands, so a page is written while the next one is drawn.
        thread::scope(|scope| {
            let mut writing: Option<ScopedJoinHandle<Result<Vec<String>>>> = None;
            for number in 0..self.count {
                if progress(number as f32 / self.count as f32).is_break() {
                    return Err(Error::Stopped);
                }
                let output = folder.join(format!("{name}-{}.{}", number + 1, to.endings()[0]));
                let (picture, more) = self.drawn(number, usual(to), to)?;
                if let Some(before) = writing.take() {
                    add(joined(before)?);
                }
                add(more);
                writing = Some(scope.spawn(move || saved(&picture, to, &output)));
            }
            writing.map_or(Ok(()), |last| joined(last).map(&mut add))
        })?;
        Ok(told(losses))
    }

    /// With a `longest` side in dots instead of the usual fineness.
    pub fn write_page(
        &self,
        number: u32,
        longest: Option<u32>,
        to: Kind,
        output: &Path,
        progress: Progress,
    ) -> Result<Vec<Loss>> {
        let size = longest.map_or(usual(to), Size::Longest);
        Ok(told(self.write(number, size, to, output, progress)?))
    }

    fn write(&self, number: u32, size: Size, to: Kind, output: &Path, progress: Progress) -> Result<Vec<String>> {
        let (picture, mut losses) = self.drawn(number, size, to)?;
        if progress(0.5) == ControlFlow::Break(()) {
            return Err(Error::Stopped);
        }
        losses.extend(saved(&picture, to, output)?);
        Ok(losses)
    }

    fn drawn(&self, number: u32, size: Size, to: Kind) -> Result<(Picture<'_>, Vec<String>)> {
        // A drawing may be meant for any ground; a page of text is not.
        let has_ground = self.from == Kind::Pdf || to == Kind::Jpeg;
        let drawn = self.paper.draw(number, size, has_ground)?;
        let dots = drawn.dots_an_inch.round() as u32;
        let mut losses = Vec::new();
        if self.from == Kind::Ai {
            losses.push("its layers became one picture".into());
        }
        if dots < FINE && matches!(size, Size::DotsAnInch(_)) {
            losses.push(format!("the page is very large, so it is drawn with {dots} dots an inch"));
        }
        Ok((Picture::drawn(drawn.data, to, dots)?, losses))
    }
}

fn usual(to: Kind) -> Size {
    if to == Kind::Ico { Size::Longest(ICON) } else { Size::DotsAnInch(FINE) }
}

fn saved(picture: &Picture, to: Kind, output: &Path) -> Result<Vec<String>> {
    Ok(picture::convert_whole(picture, to, output, &|_| ControlFlow::Continue(()))?.losses)
}

fn joined<T>(hand: ScopedJoinHandle<T>) -> T {
    hand.join().unwrap_or_else(|stop| resume_unwind(stop))
}

fn told(losses: Vec<String>) -> Vec<Loss> {
    losses.into_iter().map(|what| Loss { layer: String::new(), what }).collect()
}
