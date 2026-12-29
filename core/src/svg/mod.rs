//! Reads SVG drawings, and others by way of them, and writes them.

mod effects;
mod filter;
mod label;
mod lay;
mod paint;
mod shape;
mod style;
mod words;
mod write;

use std::fs;
use std::io::Read;
use std::path::Path;

use flate2::read::GzDecoder;

use crate::document::Loss;
use crate::error::{Error, Result, damaged};
use crate::kind::Kind;
use crate::page::{Paper, Size};
use crate::place::Part;
use crate::vector::{Drawing, layer_path};
use crate::xml::{Element, text_of};
use crate::{dwg, dxf, metafile};
use lay::Laid;
use style::Tree;

/// Whether files of this kind are read here.
pub fn is(kind: Kind) -> bool {
    matches!(kind, Kind::Svg | Kind::Dxf | Kind::Dwg | Kind::Emf | Kind::Wmf)
}

/// The text of a drawing, which may be packed or of another kind, and what is missing in it.
fn text(bytes: Vec<u8>) -> Result<(String, Vec<String>)> {
    const LARGEST: u64 = 1 << 30;
    if dwg::is_one(&bytes) {
        let (bytes, mut losses) = dwg::as_dxf(&bytes)?;
        let (text, mut told) = dxf::as_svg(&bytes)?;
        told.retain(|loss| !losses.contains(loss));
        losses.extend(told);
        return Ok((text, losses));
    }
    if dxf::is_one(&bytes) {
        return dxf::as_svg(&bytes);
    }
    let is_metafile = |bytes: &[u8]| metafile::is_emf(bytes) || metafile::is_wmf(bytes);
    if is_metafile(&bytes) {
        return metafile::as_svg(&bytes);
    }
    if !bytes.starts_with(&[0x1F, 0x8B]) {
        return Ok((text_of(&bytes), Vec::new()));
    }
    let mut out = Vec::new();
    GzDecoder::new(&bytes[..]).take(LARGEST).read_to_end(&mut out)?;
    if is_metafile(&out) { metafile::as_svg(&out) } else { Ok((text_of(&out), Vec::new())) }
}

/// The drawing as a PDF of one page. Pictures are looked for in `beside`; files for a moment are made at `scratch`.
fn laid(text: &str, beside: &Path, scratch: &Path, depth: usize) -> Result<Laid> {
    const DEEPEST: usize = 6;
    let root = Element::read(text)?;
    if !root.is("svg") {
        return damaged("it is no SVG drawing");
    }
    if depth > DEEPEST {
        return Err(Error::Lacks("drawing"));
    }
    Ok(lay::lay(&Tree::new(&root), beside, scratch, depth)?)
}

/// Each page as a drawing of its own in the folder `output`, or the first one as the file `output`.
pub fn write_all(drawing: &Drawing, kind: Kind, name: &str, output: &Path, is_folder: bool) -> Result<Vec<Loss>> {
    let has_many = drawing.pages.len() > 1;
    let mut losses = Vec::new();
    for (at, page) in drawing.pages.iter().enumerate().take(if is_folder { usize::MAX } else { 1 }) {
        let named = |layer: &str| layer_path(has_many, at, layer);
        let (text, mut told) =
            if kind.is_of_lines() { dxf::write(page, named) } else { write::write(page, &drawing.title, named) };
        let file = if is_folder { output.join(format!("{name}-{}.{}", at + 1, kind.endings()[0])) } else { output.to_owned() };
        if kind == Kind::Dwg {
            let (bytes, more) = dwg::as_dwg(text.as_bytes())?;
            told.extend(self::told(more));
            fs::write(file, bytes)?;
        } else {
            fs::write(file, text)?;
        }
        losses.extend(told.into_iter().filter(|loss| !loss.layer.is_empty() || !losses.contains(loss)).collect::<Vec<_>>());
    }
    if drawing.pages.is_empty() { Err(Error::NoDrawing) } else { Ok(losses) }
}

/// A drawing of another kind as an SVG.
pub fn as_svg(input: &Path, output: &Path) -> Result<Vec<Loss>> {
    let (text, losses) = text(fs::read(input)?)?;
    fs::write(output, text)?;
    Ok(told(losses))
}

/// The drawing as a PDF of its own.
pub fn as_pdf(input: &Path, output: &Path) -> Result<Vec<Loss>> {
    let Laid { file, losses } = read(input, output)?;
    fs::write(output, file)?;
    Ok(told(losses))
}

/// The same as bytes. Files for a moment are made in the folder for such.
pub fn shown(input: &Path) -> Result<(Vec<u8>, Vec<Loss>)> {
    let scratch = std::env::temp_dir().join(format!("converthing-svg-{}", std::process::id()));
    let Laid { file, losses } = read(input, &scratch)?;
    Ok((file, told(losses)))
}

fn read(input: &Path, scratch: &Path) -> Result<Laid> {
    let (text, losses) = text(fs::read(input)?)?;
    let laid = laid(&text, input.parent().unwrap_or(Path::new("")), scratch, 0)?;
    Ok(Laid { losses: losses.into_iter().chain(laid.losses).collect(), ..laid })
}

fn told(losses: Vec<String>) -> Vec<Loss> {
    losses.into_iter().map(|what| Loss { layer: String::new(), what }).collect()
}

/// Width and height in dots, as the drawing tells them.
pub fn measure(input: &Path) -> Result<(u32, u32)> {
    let (text, _) = text(fs::read(input)?)?;
    let root = Element::read(&text)?;
    let ((width, height), _) = lay::size(&Tree::new(&root));
    Ok((width.round().max(1.0) as u32, height.round().max(1.0) as u32))
}

/// The drawing as a picture on a clear ground: `pages` is its PDF. One of few dots gets a whole multiple of them.
pub fn draw(input: &Path, pages: &Path, output: &Path) -> Result<Vec<Loss>> {
    const FINE: u32 = 2000;
    const LONGEST: u32 = 16_000;
    let (width, height) = measure(input)?;
    let longest = width.max(height);
    let longest = longest.saturating_mul(FINE.div_ceil(longest)).min(LONGEST);
    let paper = Paper::open(pages)?;
    fs::write(output, paper.draw(0, Size::Longest(longest), false)?.data)?;
    Ok(told(if paper.pages() > 1 { vec!["only the first page is there".into()] } else { Vec::new() }))
}

/// The drawing as a PDF beside `output`, the form that every other way takes, and what is missing there.
pub fn stand_in(input: &Path, output: &Path) -> Result<(Part, Vec<Loss>)> {
    let Laid { file, losses } = read(input, output)?;
    if let Some(folder) = output.parent() {
        fs::create_dir_all(folder)?;
    }
    let part = Part::of(output)?;
    fs::write(&part.0, file)?;
    Ok((part, told(losses)))
}
