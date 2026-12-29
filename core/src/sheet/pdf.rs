//! A sheet as a PDF: colours in their own numbers, inks of their own by name, and text that can be searched and edited.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::io;

use crate::error::Result;
use crate::font::Face;
use crate::palette::Colour;
use crate::pdf::{Id, Writer, deflated, put_name};
use crate::vector::{Point, Segment};

use super::{Ink, Mark, Run, Sheet};

pub fn write(sheet: &Sheet) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut writer = Writer::new(&mut bytes)?;
    let mut fonts = BTreeMap::new();
    for (at, used) in sheet.used().iter().enumerate().filter(|(_, used)| !used.is_empty()) {
        if let Some(face) = sheet.letters.face(at)
            && face.may_travel()
            && let Some(id) = font(&mut writer, face, used)?
        {
            fonts.insert(at, id);
        }
    }
    let mut inks = Inks::default();
    let parent = writer.reserve();
    let mut pages = Vec::new();
    let mut waiting = Vec::new();
    for page in &sheet.pages {
        let mut out = String::new();
        for mark in &page.marks {
            put(sheet, mark, page.height, &fonts, &mut inks, &mut out);
        }
        let content = writer.stream("/Filter/FlateDecode", &deflated(out.as_bytes()))?;
        let id = writer.reserve();
        waiting.push((id, content, page.width, page.height));
        pages.push(format!("{id} 0 R"));
    }
    let resources = {
        let fonts: String = fonts.iter().map(|(at, id)| format!("/F{at} {id} 0 R")).collect();
        let mut body = format!("<</Font<<{fonts}>>/ColorSpace<<").into_bytes();
        body.extend(&inks.told);
        body.extend(b">>>>");
        writer.object(body)?
    };
    for (id, content, width, height) in waiting {
        let told = format!(
            "<</Type/Page/Parent {parent} 0 R/MediaBox[0 0 {} {}]/Resources {resources} 0 R/Contents {content} 0 R>>",
            round(width),
            round(height)
        );
        writer.fill(id, told)?;
    }
    writer.fill(parent, format!("<</Type/Pages/Count {}/Kids[{}]>>", pages.len(), pages.join(" ")))?;
    let catalog = writer.object(format!("<</Type/Catalog/Pages {parent} 0 R>>"))?;
    writer.finish(catalog, None)?;
    Ok(bytes)
}

fn round(number: f64) -> f64 {
    (number * 1000.0).round() / 1000.0 + 0.0
}

/// The colour spaces that inks of their own and Lab need, each once.
#[derive(Default)]
struct Inks {
    names: HashMap<String, usize>,
    told: Vec<u8>,
    has_lab: bool,
}

const LAB: &str = "[/Lab<</WhitePoint[0.9642 1 0.8249]/Range[-128 127 -128 127]>>]";

impl Inks {
    /// The words that make a colour the one to fill with.
    fn chosen(&mut self, Ink(colour, name): &Ink) -> String {
        let list = |parts: &[f32]| parts.iter().map(|part| round(f64::from(*part)).to_string()).collect::<Vec<_>>().join(" ");
        let (space, clear, full) = match colour {
            Colour::Rgb(lights) => ("/DeviceRGB", "1 1 1", list(lights)),
            Colour::Cmyk(inks) => ("/DeviceCMYK", "0 0 0 0", list(inks)),
            Colour::Lab(lab) => (LAB, "100 0 0", list(lab)),
            Colour::Grey(light) => ("/DeviceGray", "1", list(&[*light])),
        };
        let Some(name) = name else {
            return match colour {
                Colour::Rgb(_) => format!("{full} rg\n"),
                Colour::Cmyk(_) => format!("{full} k\n"),
                Colour::Grey(_) => format!("{full} g\n"),
                Colour::Lab(_) => {
                    if !std::mem::replace(&mut self.has_lab, true) {
                        self.told.extend(format!("/Lab{LAB}").into_bytes());
                    }
                    format!("/Lab cs {full} sc\n")
                }
            };
        };
        let next = self.names.len();
        // Two inks of one name are one ink, unless they look different.
        let place = *self.names.entry(format!("{name}\0{full}")).or_insert(next);
        if place == next {
            self.told.extend(format!("/S{place}[/Separation").into_bytes());
            put_name(name, &mut self.told);
            let how = format!("{space}<</FunctionType 2/Domain[0 1]/C0[{clear}]/C1[{full}]/N 1>>]");
            self.told.extend(how.into_bytes());
        }
        format!("/S{place} cs 1 sc\n")
    }
}

fn put(sheet: &Sheet, mark: &Mark, high: f64, fonts: &BTreeMap<usize, Id>, inks: &mut Inks, out: &mut String) {
    match mark {
        Mark::Field([left, top, width, height], ink) => {
            *out += &inks.chosen(ink);
            let parts = [*left, high - top - height, *width, *height].map(|number| round(number).to_string());
            *out += &format!("{} re f\n", parts.join(" "));
        }
        Mark::Path(corner, size, path, ink) => {
            *out += &inks.chosen(ink);
            put_path(path, Point { x: corner.x, y: high - corner.y }, *size, out);
        }
        Mark::Text(corner, size, runs, ink) => {
            *out += &inks.chosen(ink);
            let mut x = corner.x;
            for run in runs {
                let start = Point { x, y: high - corner.y };
                if fonts.contains_key(&run.face) {
                    let codes: String = run.glyphs.iter().map(|(glyph, _)| format!("{glyph:04X}")).collect();
                    let (x, y) = (round(start.x), round(start.y));
                    let _ = writeln!(out, "BT /F{} {} Tf {x} {y} Td <{codes}> Tj ET", run.face, round(*size));
                } else {
                    put_letters(sheet, run, start, *size, out);
                }
                x += run.width * size;
            }
        }
    }
}

/// Letters of a font that may not travel, as outlines.
fn put_letters(sheet: &Sheet, run: &Run, start: Point, size: f64, out: &mut String) {
    let Some(face) = sheet.letters.face(run.face) else { return };
    let mut x = start.x;
    for (glyph, _) in &run.glyphs {
        put_path(&face.path(*glyph).unwrap_or_default(), Point { x, y: start.y }, size, out);
        x += face.width(*glyph) * size;
    }
}

fn put_path(path: &[Segment], corner: Point, size: f64, out: &mut String) {
    let told = |point: &Point| format!("{} {} ", round(corner.x + point.x * size), round(corner.y + point.y * size));
    for segment in path {
        match segment {
            Segment::Move(point) => *out += &(told(point) + "m\n"),
            Segment::Line(point) => *out += &(told(point) + "l\n"),
            Segment::Curve(first, second, end) => *out += &(told(first) + &told(second) + &told(end) + "c\n"),
            Segment::Close => *out += "h\n",
        }
    }
    if !path.is_empty() {
        *out += "f\n";
    }
}

/// The font with the letters that are used, and which letters they are.
pub fn font<W: io::Write>(writer: &mut Writer<W>, face: &Face, used: &BTreeSet<(u32, char)>) -> io::Result<Option<Id>> {
    let glyphs: BTreeSet<u32> = used.iter().map(|(glyph, _)| *glyph).collect();
    let Some(part) = face.part(&glyphs) else { return Ok(None) };
    let file = writer.stream(format!("/Filter/FlateDecode/Length1 {}", part.len()), &deflated(&part))?;
    // Six letters say that not all of the font is there.
    let mut sum = crate::pdf::hash(&part);
    let mark: String = (0..6)
        .map(|_| {
            let letter = char::from(b'A' + (sum % 26) as u8);
            sum /= 26;
            letter
        })
        .collect();
    let name = format!("{mark}+{}", face.short_name());
    let measures = face.measures();
    let whole = |part: f64| (part * 1000.0).round() as i64;
    let around = measures.around.map(|side| whole(side).to_string()).join(" ");
    let (high, low) = (whole(measures.high), whole(measures.low));
    let descriptor = writer.object(format!(
        "<</Type/FontDescriptor/FontName/{name}/Flags 4/FontBBox[{around}]/ItalicAngle 0/Ascent {high}/Descent {low}/CapHeight {}/StemV 80/FontFile2 {file} 0 R>>",
        high * 7 / 10
    ))?;
    let widths: String = glyphs.iter().map(|glyph| format!("{glyph}[{}]", whole(face.width(*glyph)))).collect();
    let inner = writer.object(format!(
        "<</Type/Font/Subtype/CIDFontType2/BaseFont/{name}/CIDSystemInfo<</Registry(Adobe)/Ordering(Identity)/Supplement 0>>/FontDescriptor {descriptor} 0 R/DW 1000/W[{widths}]/CIDToGIDMap/Identity>>"
    ))?;
    let letters = writer.stream("/Filter/FlateDecode", &deflated(letters(used).as_bytes()))?;
    let outer = format!(
        "<</Type/Font/Subtype/Type0/BaseFont/{name}/Encoding/Identity-H/DescendantFonts[{inner} 0 R]/ToUnicode {letters} 0 R>>"
    );
    writer.object(outer).map(Some)
}

/// By this a reader knows which letter a glyph is.
fn letters(used: &BTreeSet<(u32, char)>) -> String {
    const MOST: usize = 100;
    let mut out = String::from(
        "/CIDInit/ProcSet findresource begin 12 dict begin begincmap/CMapType 2 def/CMapName/Letters def\n1 begincodespacerange<0000><FFFF>endcodespacerange\n",
    );
    let of_glyph: BTreeMap<u32, char> = used.iter().copied().collect();
    let all: Vec<_> = of_glyph.into_iter().collect();
    for part in all.chunks(MOST) {
        let _ = write!(out, "{} beginbfchar", part.len());
        for (glyph, letter) in part {
            let units: String = letter.encode_utf16(&mut [0; 2]).iter().map(|unit| format!("{unit:04X}")).collect();
            let _ = write!(out, "<{glyph:04X}><{units}>");
        }
        out += "endbfchar\n";
    }
    out + "endcmap CMapName currentdict/CMap defineresource pop end end"
}
