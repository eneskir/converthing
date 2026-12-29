//! QR codes, Data Matrix codes and bar codes: a text or a link becomes one, and those in a picture are read.

mod across;
mod bars;
mod clear;
mod code;
mod drawn;
mod find;
mod matrix;
mod mending;
mod shape;
mod told;

pub use find::hide;
use find::{codes, cover, joined};
pub use shape::Level;

use std::fs;
use std::path::Path;

use crate::document::Loss;
use crate::error::{Error, Result};
use crate::kind::Kind;
use crate::reader::Grey;
use crate::sheet::{Ink, Letters, Mark, Page, Sheet};
use crate::vector::{Point, Segment};
use crate::{charset, media};

use shape::Square;

/// What a text becomes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Code {
    /// So much of it may be lost.
    Qr(Level),
    /// The small square on goods and medicines.
    Matrix,
    /// As on goods for their numbers, else as on parcels.
    Bars,
}

/// Light dots around a code, without which it may not be found.
const EDGE: usize = 4;

/// No QR code holds more.
const MOST_LETTERS: usize = 2953;

/// Whether a file of this kind says something that a code can hold, or shows codes.
pub fn can(from: Kind, to: Kind) -> bool {
    match from {
        // The card of a person or a day in the calendar too, and any other text by its letters.
        Kind::Txt
        | Kind::Url
        | Kind::Vcf
        | Kind::Ics
        | Kind::Csv
        | Kind::Tsv
        | Kind::Html
        | Kind::Json
        | Kind::Xml
        | Kind::Yaml
        | Kind::Md => {
            matches!(to, Kind::Svg | Kind::Png | Kind::Pdf)
        }
        _ => media::is_picture(from) && matches!(to, Kind::Txt | Kind::Url),
    }
}

/// Whether a text file is short enough for this code, and has only letters that it knows.
pub fn fits(input: &Path, from: Kind, code: Code) -> bool {
    let is_short = || fs::metadata(input).is_ok_and(|about| about.len() <= MOST_LETTERS as u64);
    if !matches!(from, Kind::Txt | Kind::Vcf | Kind::Ics) || !is_short() {
        return false;
    }
    let Ok(bytes) = fs::read(input) else { return false };
    let text = charset::read(&bytes, None).text;
    match code {
        Code::Qr(_) => !text.trim().is_empty(),
        Code::Matrix => !text.trim().is_empty() && matrix::of(text.trim()).is_some(),
        Code::Bars => bars::of(&text).is_some(),
    }
}

/// Writes what `input` says as a code, or what the codes in it say.
pub fn convert(input: &Path, (from, to): (Kind, Kind), code: Code, output: &Path) -> Result<Vec<Loss>> {
    if media::is_picture(from) {
        let texts = in_picture(input, from)?;
        fs::write(output, if to == Kind::Url { link_file(&texts)? } else { (texts.join("\n") + "\n").replace('\n', "\r\n") })?;
        return Ok(Vec::new());
    }
    /// No code holds more.
    const LARGEST: u64 = 1 << 16;
    let too_long = || Error::Unsupported("more than 2,953 letters in a QR code".into());
    if fs::metadata(input)?.len() > LARGEST {
        return Err(too_long());
    }
    let text = charset::read(&fs::read(input)?, None).text;
    let text = if from == Kind::Url { link(&text).ok_or(Error::Lacks("link"))? } else { text.trim() };
    if text.is_empty() {
        return Err(Error::Lacks("text"));
    }
    let code = match code {
        Code::Qr(level) => code::of(text, level).or_else(|| code::of(text, Level::L)).ok_or_else(too_long)?,
        Code::Matrix => {
            matrix::of(text).ok_or_else(|| Error::Unsupported("more letters than a Data Matrix code holds".into()))?
        }
        Code::Bars => {
            let bars = bars::of(text)
                .ok_or_else(|| Error::Unsupported("more than 80 letters, or letters beyond a to z, in a bar code".into()))?;
            fs::write(output, drawn::write(&bars, to)?)?;
            let what =
                "the last digit does not fit a product number, so it became a shipping barcode that shop checkouts cannot read";
            return Ok(bars::is_mistyped(text).then(|| Loss { layer: String::new(), what: what.into() }).into_iter().collect());
        }
    };
    fs::write(
        output,
        match to {
            Kind::Svg => svg(&code).into_bytes(),
            Kind::Pdf => pdf(&code)?,
            _ => png(&code)?,
        },
    )?;
    Ok(Vec::new())
}

/// What the codes in a picture say.
pub fn in_picture(input: &Path, from: Kind) -> Result<Vec<String>> {
    const LONGEST: usize = 3600;
    let mut texts = Vec::new();
    let mut leaves = media::Leaves::of(input, from);
    for page in 0..media::sheets(input, from)? {
        texts.extend(said(&leaves.grey(page, LONGEST)?));
    }
    if texts.is_empty() { Err(Error::Lacks("QR code, Data Matrix code or bar code")) } else { Ok(texts) }
}

/// What the codes in a picture say.
pub fn said(grey: &Grey) -> Vec<String> {
    let (mut small, places): (Vec<_>, Vec<_>) = matrix::codes(grey, false).into_iter().unzip();
    // Its dots look like parts of the other codes, and searching among them takes long.
    let mut covered = None;
    for ends in places {
        cover(covered.get_or_insert_with(|| grey.clone()), ends);
    }
    let grey = covered.as_ref().unwrap_or(grey);
    let squares = codes(grey);
    if small.is_empty() && squares.is_empty() {
        small.extend(matrix::codes(grey, true).into_iter().map(|(told, _)| told));
    }
    let squares = squares.into_iter().map(|told| told.text);
    // A sign that parts the fields of a parcel cannot be written.
    let plain = |text: String| text.replace(|sign: char| sign.is_control() && !"\r\n\t".contains(sign), " ");
    let small = joined(small).into_iter().map(|told| told.text);
    squares.chain(small.chain(across::bars_in(grey)).map(plain)).collect()
}

/// The address in a file that Windows opens as a link.
fn link(text: &str) -> Option<&str> {
    let mut lines = text.lines().map(str::trim).skip_while(|line| !line.eq_ignore_ascii_case("[InternetShortcut]")).skip(1);
    lines.by_ref().take_while(|line| !line.starts_with('[')).find_map(|line| {
        let (name, value) = line.split_once('=')?;
        name.trim().eq_ignore_ascii_case("url").then_some(value.trim()).filter(|value| !value.is_empty())
    })
}

fn link_file(texts: &[String]) -> Result<String> {
    let is_link = |text: &&String| {
        let (name, rest) = text.split_once(':').unwrap_or_default();
        let is_web = name.eq_ignore_ascii_case("http") || name.eq_ignore_ascii_case("https");
        is_web && rest.starts_with("//") && !text.contains(char::is_control)
    };
    let link = texts.iter().find(is_link).ok_or(Error::Lacks("link"))?;
    Ok(format!("[InternetShortcut]\r\nURL={link}\r\n"))
}

/// The edges of the dark parts, each part whole and without seams. Around holes they run the other way.
fn outlines(code: &Square<bool>) -> Vec<Vec<(usize, usize)>> {
    let side = code.side as isize;
    let is_dark = |x: isize, y: isize| (0..side).contains(&x) && (0..side).contains(&y) && code.get(x as usize, y as usize);
    // Whether the edge that leaves a corner this way (right, down, left, up) has dark on its right hand alone.
    let is_edge = |(x, y): (isize, isize), way: usize| {
        let sides = [((x, y), (x, y - 1)), ((x - 1, y), (x, y)), ((x - 1, y - 1), (x - 1, y)), ((x, y - 1), (x - 1, y - 1))];
        let (inner, outer) = sides[way];
        is_dark(inner.0, inner.1) && !is_dark(outer.0, outer.1)
    };
    let mut used = std::collections::HashSet::new();
    let mut outlines = Vec::new();
    for y in 0..=side {
        for x in 0..=side {
            if !is_edge((x, y), 0) || used.contains(&(x, y, 0)) {
                continue;
            }
            let (mut at, mut way) = ((x, y), 0);
            let mut outline = Vec::new();
            while used.insert((at.0, at.1, way)) {
                let (right, down) = [(1, 0), (0, 1), (-1, 0), (0, -1)][way];
                at = (at.0 + right, at.1 + down);
                // Parts that only touch at a corner stay apart.
                let next = [way + 1, way, way + 3].map(|way| way % 4).into_iter().find(|&way| is_edge(at, way)).unwrap_or(way);
                if next != way {
                    outline.push((at.0 as usize, at.1 as usize));
                }
                way = next;
            }
            outlines.push(outline);
        }
    }
    outlines
}

fn svg(code: &Square<bool>) -> String {
    /// So that it is seen at a good size where nothing else is told.
    const DOT: usize = 10;
    let side = code.side + 2 * EDGE;
    let mut path = String::new();
    for outline in outlines(code) {
        let (mut x, mut y) = outline[outline.len() - 1];
        path += &format!("M{} {}", x + EDGE, y + EDGE);
        for &(right, down) in &outline[..outline.len() - 1] {
            path += &if down == y { format!("H{}", right + EDGE) } else { format!("V{}", down + EDGE) };
            (x, y) = (right, down);
        }
        debug_assert!(x == outline[outline.len() - 1].0 || y == outline[outline.len() - 1].1);
        path.push('Z');
    }
    let size = side * DOT;
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{size}\" height=\"{size}\" viewBox=\"0 0 {side} {side}\">\n  \
         <rect width=\"{side}\" height=\"{side}\" fill=\"#fff\"/>\n  <path d=\"{path}\"/>\n</svg>\n"
    )
}

fn png(code: &Square<bool>) -> Result<Vec<u8>> {
    /// Along a side, at least.
    const LEAST: usize = 1200;
    const DOTS_AN_INCH: f64 = 300.0;
    let side = code.side + 2 * EDGE;
    let dot = LEAST.div_ceil(side);
    let is_dark = |x: usize, y: usize| {
        let inside = EDGE..EDGE + code.side;
        inside.contains(&x) && inside.contains(&y) && code.get(x - EDGE, y - EDGE)
    };
    let mut dots = Vec::with_capacity((side * dot).pow(2));
    for y in 0..side {
        let row: Vec<u8> = (0..side).flat_map(|x| std::iter::repeat_n(if is_dark(x, y) { 0 } else { 255 }, dot)).collect();
        (0..dot).for_each(|_| dots.extend_from_slice(&row));
    }
    media::png_of(side * dot, 1, &dots, DOTS_AN_INCH).ok_or(Error::Broken)
}

fn pdf(code: &Square<bool>) -> Result<Vec<u8>> {
    const MILLIMETRE: f64 = 72.0 / 25.4;
    /// Along a side; and a dot is never smaller than a millimetre.
    const LEAST: f64 = 60.0;
    let count = (code.side + 2 * EDGE) as f64;
    let side = LEAST.max(count) * MILLIMETRE;
    let dot = side / count;
    let up = |(x, y): (usize, usize)| Point { x: x as f64, y: -(y as f64) };
    let mut path = Vec::new();
    for outline in outlines(code) {
        path.push(Segment::Move(up(outline[0])));
        path.extend(outline[1..].iter().map(|&place| Segment::Line(up(place))));
        path.push(Segment::Close);
    }
    let corner = Point { x: EDGE as f64 * dot, y: EDGE as f64 * dot };
    let page = Page { width: side, height: side, marks: vec![Mark::Path(corner, dot, path, Ink::BLACK)] };
    Sheet { letters: Letters::of_windows()?, pages: vec![page] }.pdf()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::Grey;

    #[test]
    fn links_are_found_in_the_files_of_windows() {
        assert_eq!(
            link("[DEFAULT]\nURL=a\n[InternetShortcut]\r\nIDList=\r\nURL=https://ornek.com/?a=b\r\n"),
            Some("https://ornek.com/?a=b")
        );
        assert_eq!(link("[InternetShortcut]\n[Other]\nURL=a"), None);
        assert!(link_file(&["javascript:alert(1)".into(), "file://a".into()]).is_err());
        assert!(link_file(&["Ad".into(), "HTTPS://ORNEK.COM".into()]).unwrap().contains("URL=HTTPS://ORNEK.COM\r\n"));
    }

    #[test]
    fn outlines_cover_the_dark_dots_and_nothing_else() {
        let code = code::of("https://ornek.com", Level::M).unwrap();
        let outlines = outlines(&code);
        for y in 0..code.side {
            for x in 0..code.side {
                // Edges to the left of the middle of a dot, those down counted against those up.
                let mut turns = 0;
                for outline in &outlines {
                    for (at, &(right, down)) in outline.iter().enumerate() {
                        let (left, top) = outline[(at + outline.len() - 1) % outline.len()];
                        if right == left && right <= x && top.min(down) <= y && top.max(down) > y {
                            turns += if down > top { 1 } else { -1 };
                        }
                    }
                }
                assert_eq!(turns != 0, code.get(x, y), "{x} {y}");
            }
        }
    }

    fn found_in_its_picture(text: &str, level: Level, dot: usize) -> Vec<String> {
        let code = code::of(text, level).unwrap();
        let side = (code.side + 2 * EDGE) * dot;
        let is_dark = |at: usize| at / dot >= EDGE && at / dot < code.side + EDGE;
        let of = |x: usize, y: usize| is_dark(x) && is_dark(y) && code.get(x / dot - EDGE, y / dot - EDGE);
        let dots = (0..side * side).map(|at| if of(at % side, at / side) { 20 } else { 240 }).collect();
        codes(&Grey { width: side, height: side, dots }).into_iter().map(|told| told.text).collect()
    }

    #[test]
    fn a_code_is_found_in_its_picture() {
        for (text, dot) in [("https://ornek.com/a", 4), ("Kırmızı 1234567890", 2), (&*"uzun-metin,".repeat(60), 3)] {
            assert_eq!(found_in_its_picture(text, Level::M, dot), [text]);
        }
        assert!(codes(&Grey { width: 300, height: 200, dots: vec![200; 60_000] }).is_empty());
    }

    /// Whatever the dots of the data are, the large squares must not be taken for others.
    #[test]
    fn small_codes_of_every_length_are_found() {
        for (length, level) in (1..=60).flat_map(|length| [(length, Level::L), (length, Level::H)]) {
            let text = &"abcdefghijklmnopqrstuvwxyz,;-_".repeat(2)[..length];
            assert_eq!(found_in_its_picture(text, level, 6), [text], "{length} {level:?}");
        }
    }
}
