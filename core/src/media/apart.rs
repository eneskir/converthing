//! What a result shows other than its original: both of them, dot by dot in the same place, and how far they are apart.

use std::path::Path;

use crate::error::{Error, Result};
use crate::form::Area;
use crate::kind::{Family, Kind};
use crate::page::Size;
use crate::svg;

use super::dots::Dots;
use super::ffmpeg;
use super::film::Film;
use super::picture::{self, Picture};
use super::sight::{smaller, with_paper};

/// A file, and what of it is looked at.
#[derive(Clone, Copy)]
pub struct Side<'a> {
    pub path: &'a Path,
    pub kind: Kind,
    /// Of a document, counted from 0.
    pub page: usize,
    /// Of a video.
    pub second: f64,
    /// The part of it that the other one is made of.
    pub area: Option<Area>,
}

/// Both as WebP without a loss, and how they differ.
pub struct Apart {
    pub before: Vec<u8>,
    pub after: Vec<u8>,
    /// How far each colour of each dot is off, so many times `STRONGER`.
    pub difference: Vec<u8>,
    /// How large the whole result is.
    pub size: (u32, u32),
    /// How far off the worst dot is, of 255.
    pub most: u8,
    /// How many of the dots are not the same, from 0 to 1.
    pub share: f64,
    /// The original has another size and was brought to that of the result.
    pub is_scaled: bool,
}

/// What is a hardly visible difference has to be seen.
pub const STRONGER: u8 = 8;
/// More dots than these are looked at a little smaller, so that they fit into the memory.
const MOST: f64 = 40e6;

pub fn can_compare(kind: Kind) -> bool {
    picture::can_read(kind) || matches!(kind, Kind::Pdf | Kind::Ai) || svg::is(kind) || kind.family() == Family::Video
}

/// Of the result `view` is looked at, and of the original the same place. The pictures are at most `longest` along a side.
pub fn apart(original: Side, result: Side, view: Option<Area>, longest: u32) -> Result<Apart> {
    let whole = Opened::of(result)?;
    let size = whole.size()?;
    let part = view.map_or(size, |view| {
        let (_, _, width, height) = view.dots(size);
        (width, height)
    });
    let scale = (MOST / (f64::from(part.0) * f64::from(part.1))).sqrt().min(1.0);
    let part = (((f64::from(part.0) * scale) as u32).max(1), ((f64::from(part.1) * scale) as u32).max(1));
    let first = Opened::of(original)?;
    let own = first.size()?;
    let own = original.area.map_or(own, |area| {
        let (_, _, width, height) = area.dots(own);
        (width, height)
    });
    let after = whole.dots([None, view], part)?;
    let before = first.dots([original.area, view], part)?;
    let (one, other) = (Dots::read(&before).ok_or(Error::Broken)?, Dots::read(&after).ok_or(Error::Broken)?);
    if (one.width, one.height) != (other.width, other.height) {
        return Err(Error::Broken);
    }
    let (difference, most, differing) = off(&one, &other);
    Ok(Apart {
        size,
        most,
        share: differing as f64 / (one.width * one.height).max(1) as f64,
        is_scaled: own != size,
        difference: shown(difference, longest)?,
        before: shown(before, longest)?,
        after: shown(after, longest)?,
    })
}

/// A PAM of how far these are apart, the worst of it, and how many dots differ.
fn off(one: &Dots, other: &Dots) -> (Vec<u8>, u8, usize) {
    let mut pam = pam((one.width, one.height)).into_bytes();
    let (mut most, mut differing) = (0, 0);
    for (first, second) in one.bytes.chunks_exact(one.depth).zip(other.bytes.chunks_exact(other.depth)) {
        let apart: [u8; 3] = std::array::from_fn(|colour| on_white(first, colour).abs_diff(on_white(second, colour)));
        let worst = apart.into_iter().max().unwrap_or(0);
        most = most.max(worst);
        differing += usize::from(worst > 0);
        pam.extend(apart.map(|value| value.saturating_mul(STRONGER)));
    }
    (pam, most, differing)
}

fn on_white(dot: &[u8], colour: usize) -> u8 {
    let value = u32::from(dot[if dot.len() < 3 { 0 } else { colour }]);
    let seen = if dot.len() == 4 { u32::from(dot[3]) } else { 255 };
    ((value * seen + 255 * (255 - seen) + 127) / 255) as u8
}

fn pam((width, height): (usize, usize)) -> String {
    format!("P7\nWIDTH {width}\nHEIGHT {height}\nDEPTH 3\nMAXVAL 255\nTUPLTYPE RGB\nENDHDR\n")
}

fn shown(pam: Vec<u8>, longest: u32) -> Result<Vec<u8>> {
    let picture = Picture::of_dots(pam, Kind::WebP);
    let filter = format!("{},{}[o]", picture.inlet(), smaller(longest));
    let words = ["-filter_complex", &filter, "-map", "[o]", "-frames:v", "1", "-c:v", "libwebp", "-lossless", "1"];
    let words = [&words[..], &["-compression_level", "1", "-f", "webp", "pipe:1"]].concat();
    Ok(ffmpeg::take(&picture.input(), &words)?.0)
}

/// A file that is looked at more than once.
enum Opened<'a> {
    Picture(Side<'a>),
    Page(Vec<u8>),
    Film(Box<Film<'a>>, f64),
}

impl<'a> Opened<'a> {
    fn of(side: Side<'a>) -> Result<Self> {
        /// Finer than any screen, for a page has no size of its own.
        const LONGEST: u32 = 3000;
        match side.kind {
            kind if picture::can_read(kind) => Ok(Self::Picture(side)),
            kind if matches!(kind, Kind::Pdf | Kind::Ai) || svg::is(kind) => {
                let page = u32::try_from(side.page).map_err(|_| Error::Lacks("page of that number"))?;
                with_paper(side.path, |paper| Ok(paper.draw(page, Size::Longest(LONGEST), true)?.data)).map(Self::Page)
            }
            kind if kind.family() == Family::Video => Ok(Self::Film(Box::new(Film::open(side.path)?), side.second)),
            _ => Err(Error::Lacks("picture")),
        }
    }

    fn picture(&self) -> Result<Option<Picture<'a>>> {
        match self {
            Self::Picture(side) => {
                let mut picture = Picture::open(side.path, side.kind, Kind::WebP)?;
                if side.page > 0 {
                    picture.turn_page(side.page)?;
                }
                Ok(Some(picture))
            }
            Self::Page(png) => Picture::drawn(png.clone(), Kind::WebP, 96).map(Some),
            Self::Film(..) => Ok(None),
        }
    }

    fn size(&self) -> Result<(u32, u32)> {
        match (self, self.picture()?) {
            (_, Some(picture)) => picture.size(),
            (Self::Film(film, second), _) => {
                let pam = film.dots_at(*second)?;
                Dots::read(&pam).map(|dots| (dots.width as u32, dots.height as u32)).ok_or(Error::Broken)
            }
            _ => Err(Error::Broken),
        }
    }

    /// A PAM of what is left after both parts are taken, each a part of what was there before, as large as is told.
    fn dots(&self, parts: [Option<Area>; 2], size: (u32, u32)) -> Result<Vec<u8>> {
        let mut picture = match (self, self.picture()?) {
            (_, Some(picture)) => picture,
            (Self::Film(film, second), _) => Picture::of_dots(film.dots_at(*second)?, Kind::WebP),
            _ => return Err(Error::Broken),
        };
        for area in parts.into_iter().flatten() {
            picture.keep(area)?;
        }
        picture.stretched(size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_differs_is_told_and_made_stronger() {
        let of = |depth: usize, bytes: &'static [u8]| Dots { width: 2, height: 1, depth, bytes };
        let (pam, most, differing) = off(&of(3, &[10, 20, 30, 200, 0, 0]), &of(3, &[10, 20, 30, 199, 0, 40]));
        assert!(pam.ends_with(&[0, 0, 0, 8, 0, 255]));
        assert_eq!((most, differing), (40, 1));
    }

    #[test]
    fn what_can_be_seen_through_counts_as_white() {
        let clear = Dots { width: 1, height: 1, depth: 4, bytes: &[9, 9, 9, 0] };
        let white = Dots { width: 1, height: 1, depth: 3, bytes: &[255, 255, 255] };
        assert_eq!(off(&clear, &white).1, 0);
    }
}
