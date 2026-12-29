//! Pictures as pages of a PDF. What a PDF can hold as it is goes in unchanged; the rest is kept without loss.

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::Path;

use crate::document::Loss;
use crate::error::{Error, Result, damaged};
use crate::kind::Kind;
use crate::page::Seen;
use crate::pdf::{Book, Id, Wanted, put_name};
use crate::photoshop::inks::Mixture;

use super::Made;
use super::ffmpeg::Progress;
use super::labels::{self, Turn};
use super::picture::Picture;
use super::{dots, jpeg, png};

/// Readers need not show longer pages.
const LONGEST: f64 = 14_400.0;
const POINTS_AN_INCH: f64 = 72.0;
/// Of a picture that does not tell its own, as Windows takes it.
const USUAL_DOTS: f64 = 96.0;

#[derive(Clone, Copy, PartialEq)]
pub enum Colours {
    Grey,
    Rgb,
    Inks,
}

impl Colours {
    /// As a PDF names them, and how many numbers a dot has.
    fn told(self) -> (&'static str, usize) {
        match self {
            Self::Grey => ("/DeviceGray", 1),
            Self::Rgb => ("/DeviceRGB", 3),
            Self::Inks => ("/DeviceCMYK", 4),
        }
    }
}

/// Dots, packed in a way that a PDF can hold.
pub struct Dots {
    pub width: usize,
    pub height: usize,
    pub colours: Colours,
    pub data: Vec<u8>,
    pub packing: Packing,
}

pub enum Packing {
    /// A whole JPEG. Some programs write its inks upside down.
    Jpeg { is_inverted: bool },
    /// Lines packed as in a PNG, with its table of colours if it has one.
    Png { depth: usize, table: Vec<u8> },
    /// Two colours, black and white if there is no table.
    Bits { table: Vec<u8> },
    /// Lines packed as in a PNG with a number for each of these inks, or with the place in a table of their shares.
    Own { depth: usize, inks: Mixture, table: Vec<u8> },
}

/// One page.
pub struct Sheet {
    pub dots: Dots,
    /// How much of each dot is there, in shades of grey.
    pub cover: Option<Dots>,
    pub profile: Option<Vec<u8>>,
    pub turn: Turn,
    /// Across and down, as the dots lie in the file.
    pub dots_an_inch: Option<[f64; 2]>,
}

/// How many pages the picture makes.
pub fn count(path: &Path, from: Kind) -> Result<usize> {
    Ok(if from == Kind::Tiff { labels::pages(from, &fs::read(path)?).len() } else { 1 })
}

pub fn convert(path: &Path, from: Kind, straighten: bool, output: &Path, progress: Progress) -> Result<Made> {
    let picture = Picture::open(path, from, Kind::Pdf)?;
    let pages: Vec<_> = (0..picture.pages()).map(|page| Wanted { at: page, page, turns: 0, straighten }).collect();
    let mut book = Book::new(BufWriter::new(File::create(output)?), pages.len())?;
    let mut last_profile = None;
    let made = draw(picture, &pages, progress, &mut |page, sheet| write(&mut book, page, sheet, &mut last_profile))?;
    book.finish()?;
    Ok(made)
}

/// Pages of a picture on their way into a book.
pub struct Drawn {
    pages: Vec<(Wanted, Sheet)>,
    made: Made,
}

impl Drawn {
    /// The slow part, which several pictures can go through at a time.
    pub fn of(path: &Path, from: Kind, wanted: &[Wanted], progress: Progress) -> Result<Self> {
        let picture = Picture::open(path, from, Kind::Pdf)?;
        let mut pages = Vec::new();
        let made = draw(picture, wanted, progress, &mut |page, sheet| {
            pages.push((*page, sheet));
            Ok(())
        })?;
        Ok(Self { pages, made })
    }

    /// Says what the pages lack.
    pub fn put(self, book: &mut Book<BufWriter<File>>) -> Result<Vec<Loss>> {
        let mut last_profile = None;
        for (page, sheet) in self.pages {
            write(book, &page, sheet, &mut last_profile)?;
        }
        Ok(self.made.told())
    }
}

/// Makes a page of these dots alone: as they are, or as a JPG where they are a photo and would weigh too much.
pub fn put_seen(book: &mut Book<BufWriter<File>>, at: usize, seen: Seen) -> Result<()> {
    const LIGHT: usize = 700_000;
    const QUALITY: u32 = 92;
    let Seen { width, height, dots, dots_an_inch } = seen;
    let is_grey = dots.iter().all(|[red, green, blue]| red == green && green == blue);
    let bytes: Vec<u8> = if is_grey { dots.iter().map(|dot| dot[0]).collect() } else { dots.into_flattened() };
    let depth = if is_grey { 1 } else { 3 };
    let png = png::quick(width, depth, &bytes, dots_an_inch).ok_or(Error::Broken)?;
    let exact = png::for_a_pdf(&png, false, false).ok_or(Error::Broken)?;
    let photo =
        if exact.data.len() > LIGHT { jpeg::write(dots::Dots { width, height, depth, bytes: &bytes }, QUALITY) } else { None };
    let dots = match photo.filter(|photo| photo.len() * 2 < exact.data.len()) {
        Some(data) => {
            let colours = if is_grey { Colours::Grey } else { Colours::Rgb };
            Dots { width, height, colours, data, packing: Packing::Jpeg { is_inverted: false } }
        }
        None => exact,
    };
    let sheet = Sheet { dots, cover: None, profile: None, turn: Turn::default(), dots_an_inch: Some([dots_an_inch; 2]) };
    write(book, &Wanted { at, page: at, turns: 0, straighten: false }, sheet, &mut None)
}

fn draw(
    mut picture: Picture,
    pages: &[Wanted],
    progress: Progress,
    put: &mut dyn FnMut(&Wanted, Sheet) -> Result<()>,
) -> Result<Made> {
    let (mut made, mut open) = (Made::default(), 0);
    for (done, page) in pages.iter().enumerate() {
        if progress(done as f32 / pages.len() as f32).is_break() {
            return Err(Error::Stopped);
        }
        if page.page >= picture.pages() {
            return Err(Error::Lacks("page of that number"));
        }
        if page.page != open {
            picture.turn_page(page.page)?;
            open = page.page;
        }
        picture.lay_back();
        let missed = if page.straighten { picture.straighten()? } else { None };
        let (sheet, mut of_page) = picture.sheet(progress)?;
        of_page.losses.extend(missed.map(str::to_owned));
        put(page, sheet)?;
        for loss in of_page.losses {
            if !made.losses.contains(&loss) {
                made.losses.push(loss);
            }
        }
        for loss in of_page.of_layers {
            if !made.of_layers.contains(&loss) {
                made.of_layers.push(loss);
            }
        }
        made.complaint = made.complaint.or(of_page.complaint);
    }
    Ok(made)
}

/// `last_profile` is the one of the page before; the pages of one scan share it.
fn write(book: &mut Book<BufWriter<File>>, page: &Wanted, sheet: Sheet, last_profile: &mut Option<(Vec<u8>, Id)>) -> Result<()> {
    let Book { writer, tree, pages, .. } = book;
    let Sheet { dots, cover, profile, turn, dots_an_inch } = sheet;
    let (plain, channels) = dots.colours.told();
    let space = match profile {
        None => plain.to_owned(),
        Some(profile) => {
            let known = last_profile.as_ref().filter(|(last, _)| *last == profile).map(|(_, id)| *id);
            let id = known.map_or_else(|| writer.stream(format!("/N {channels}"), &profile), Ok)?;
            *last_profile = Some((profile, id));
            format!("[/ICCBased {id} 0 R]")
        }
    };
    let space = match &dots.packing {
        Packing::Own { inks, .. } => {
            let Mixture { names, steps, is_for_print } = inks;
            let (space, made) = if *is_for_print { (space, 4) } else { ("/DeviceRGB".to_owned(), 3) };
            let (domain, range) = ("0 1 ".repeat(names.len()), "0 1 ".repeat(made));
            let id = writer.stream(format!("/FunctionType 4/Domain[{domain}]/Range[{range}]"), steps.as_bytes())?;
            let mut told = Vec::new();
            names.iter().for_each(|name| put_name(name, &mut told));
            let told = String::from_utf8_lossy(&told);
            if names.len() == 1 {
                format!("[/Separation{told}{space} {id} 0 R]")
            } else {
                format!("[/DeviceN[{told}]{space} {id} 0 R]")
            }
        }
        _ => space,
    };
    let mut told = entries(&dots, &space);
    if let Some(cover) = cover {
        let id = writer.stream(entries(&cover, cover.colours.told().0), &cover.data)?;
        told += &format!("/SMask {id} 0 R");
    }
    let image = writer.stream(&told, &dots.data)?;

    let (width, height) = size([dots.width, dots.height], dots_an_inch);
    let (width, height) = if turn.lies() { (height, width) } else { (width, height) };
    let place = turn.matrix(width, height).map(short).join(" ");
    let content = writer.stream("", format!("q {place} cm /P Do Q").as_bytes())?;
    let (width, height) = (short(width), short(height));
    let resources = format!("/Resources<</XObject<</P {image} 0 R>>>>");
    let turned = if page.turns.is_multiple_of(4) { String::new() } else { format!("/Rotate {}", u32::from(page.turns % 4) * 90) };
    let body =
        format!("<</Type/Page/Parent {tree} 0 R/MediaBox[0 0 {width} {height}]{turned}{resources}/Contents {content} 0 R>>");
    Ok(writer.fill(pages[page.at], body)?)
}

fn short(number: f64) -> String {
    ((number * 1e4).round() / 1e4 + 0.0).to_string()
}

/// In points. A picture that does not say how large it is and would need more than A3 gets as much of an A4 as its shape
/// can fill. One that is very tall gets the width of an A4, else nobody could read it.
pub(super) fn size(dots: [usize; 2], dots_an_inch: Option<[f64; 2]>) -> (f64, f64) {
    const A3_LONG: f64 = 420.0 / 25.4;
    const A4: [f64; 2] = [210.0 / 25.4, 297.0 / 25.4];
    const TALL: usize = 2;
    let dots_an_inch = dots_an_inch.unwrap_or_else(|| {
        let [width, height] = dots.map(|dots| dots as f64);
        let (long, short) = (width.max(height), width.min(height));
        if long / USUAL_DOTS <= A3_LONG {
            return [USUAL_DOTS; 2];
        }
        [if dots[1] > dots[0] * TALL { width / A4[0] } else { (long / A4[1]).max(short / A4[0]) }; 2]
    });
    let [width, height] = [0, 1].map(|side| dots[side] as f64 / dots_an_inch[side] * POINTS_AN_INCH);
    let scale = (LONGEST / width.max(height)).min(1.0);
    (width * scale, height * scale)
}

fn in_letters(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn entries(dots: &Dots, space: &str) -> String {
    let Dots { width, height, colours, .. } = dots;
    let head = format!("/Type/XObject/Subtype/Image/Width {width}/Height {height}");
    let with_table = |table: &[u8]| {
        if table.is_empty() {
            return (space.to_owned(), colours.told().1);
        }
        (format!("[/Indexed {space} {} <{}>]", table.len() / 3 - 1, in_letters(table)), 1)
    };
    match &dots.packing {
        Packing::Jpeg { is_inverted } => {
            let decode = if *is_inverted { "/Decode[1 0 1 0 1 0 1 0]" } else { "" };
            format!("{head}/BitsPerComponent 8/ColorSpace {space}{decode}/Filter/DCTDecode")
        }
        Packing::Png { depth, table } => {
            let (space, channels) = with_table(table);
            let lines = format!("/Predictor 15/Colors {channels}/BitsPerComponent {depth}/Columns {width}");
            format!("{head}/BitsPerComponent {depth}/ColorSpace {space}/Filter/FlateDecode/DecodeParms<<{lines}>>")
        }
        Packing::Own { depth, inks, table } => {
            let (space, channels) = match table.len() / inks.names.len() {
                0 => (space.to_owned(), inks.names.len()),
                count => (format!("[/Indexed {space} {} <{}>]", count - 1, in_letters(table)), 1),
            };
            let lines = format!("/Predictor 15/Colors {channels}/BitsPerComponent {depth}/Columns {width}");
            format!("{head}/BitsPerComponent {depth}/ColorSpace {space}/Filter/FlateDecode/DecodeParms<<{lines}>>")
        }
        Packing::Bits { table } => {
            format!("{head}/BitsPerComponent 1/ColorSpace {}/Filter/JBIG2Decode", with_table(table).0)
        }
    }
}

/// Takes the packed lines out of a PNG without see-through places.
pub fn from_png(png: &[u8]) -> Result<Dots> {
    labels::png_for_a_pdf(png).map_or_else(|| damaged("the picture could not be read"), Ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_as_large_as_the_picture_says() {
        assert_eq!(size([600, 300], Some([300.0, 300.0])), (144.0, 72.0));
        assert_eq!(size([1728, 1100], Some([204.0, 98.0])), (1728.0 / 204.0 * 72.0, 1100.0 / 98.0 * 72.0));
        assert_eq!(size([96, 48], None), (72.0, 36.0));
        let near = |dots, (width, height): (f64, f64)| {
            let (across, down) = size(dots, None);
            (across - width).abs() < 0.1 && (down - height).abs() < 0.1
        };
        assert!(near([4032, 3024], (793.7, 595.3)) && near([3024, 4032], (595.3, 793.7)));
        assert!(near([4000, 1000], (841.9, 210.5)) && near([1080, 10_800], (595.3, 5952.8)));
        assert_eq!(size([40_000, 20_000], Some([72.0, 72.0])), (LONGEST, LONGEST / 2.0));
    }

    #[test]
    fn numbers_are_short() {
        assert_eq!([72.0, 0.75, 1.0 / 3.0, -0.0].map(short), ["72", "0.75", "0.3333", "0"]);
    }
}
