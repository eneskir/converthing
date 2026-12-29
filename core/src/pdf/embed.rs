//! Writes the glyphs of a font that a PDF uses into it.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};

use crate::fonts::{Font, Program};
use crate::pdf::write::{Id, Writer, put_name, put_string};

/// The glyphs of a font that contents show.
pub struct Embedded {
    /// The font as the drawing calls it.
    pub name: String,
    /// Whether another font stands in for it.
    pub is_other: bool,
    /// How much wider the letters of the missing font are, on average.
    pub width: f64,
    /// By the number that contents use: the glyph, and what it stands for.
    used: BTreeMap<u32, (u32, String)>,
}

impl Embedded {
    pub fn new(name: String, is_other: bool) -> Self {
        Self { name, is_other, width: 1.0, used: BTreeMap::new() }
    }

    /// Notes that contents show this glyph, and how they call it.
    pub fn uses(&mut self, font: &Font, glyph: u32, letters: &str) -> u32 {
        let number = font.number(glyph);
        self.used.entry(number).or_insert_with(|| (glyph, letters.to_owned()));
        number
    }

    pub fn write<W: Write>(&self, id: Id, font: &Font, writer: &mut Writer<W>) -> io::Result<()> {
        let glyphs: BTreeSet<u32> = self.used.values().map(|(glyph, _)| *glyph).collect();
        let (kind, program, tag) = match font.program(&glyphs) {
            Some(Program::TrueType(data)) => {
                let entries = format!("/Length1 {}/Filter/FlateDecode", data.len());
                let id = writer.stream(entries, &writer.pressed(&data))?;
                ("CIDFontType2/CIDToGIDMap/Identity", format!("/FontFile2 {id} 0 R"), "CONVRT+")
            }
            Some(Program::Compact(data)) => {
                let id = writer.stream("/Subtype/CIDFontType0C/Filter/FlateDecode", &writer.pressed(&data))?;
                ("CIDFontType0", format!("/FontFile3 {id} 0 R"), "")
            }
            None => ("CIDFontType2", String::new(), ""),
        };
        let mut name = Vec::new();
        put_name(&format!("{tag}{}", self.name), &mut name);
        let mut family = Vec::new();
        if !self.is_other {
            family.extend(format!("/FontWeight {}/FontFamily", font.weight()).as_bytes());
            put_string(font.family.as_bytes(), &mut family);
        }
        let is_slanted = ["Italic", "Oblique"].iter().any(|word| self.name.contains(word));
        // Letters that are not in the usual list, and whether they lean.
        let marks = 4 + if is_slanted { 64 } else { 0 };
        let (above, below) = font.reach();
        let descriptor = format!(
            "/Flags {marks}/ItalicAngle {}/FontBBox[-500 {below:.0} 1500 {above:.0}]/Ascent {above:.0}/Descent {below:.0}\
             /CapHeight 700/StemV 80{program}>>",
            if is_slanted { -12 } else { 0 },
            above = above * 1000.0,
            below = below * 1000.0,
        );
        let descriptor =
            writer.object([b"<</Type/FontDescriptor/FontName", &name[..], &family, descriptor.as_bytes()].concat())?;
        let width =
            |(number, (glyph, _)): (&u32, &(u32, String))| format!("{number}[{:.2}]", font.width(*glyph) * self.width * 1000.0);
        let widths: String = self.used.iter().map(width).collect();
        let rest = format!(
            "/Subtype/{kind}/CIDSystemInfo<</Registry(Adobe)/Ordering(Identity)/Supplement 0>>/FontDescriptor {descriptor} 0 R\
             /DW 1000/W[{widths}]>>"
        );
        let inner = writer.object([b"<</Type/Font/BaseFont", &name[..], rest.as_bytes()].concat())?;
        let letters = writer.stream("/Filter/FlateDecode", &writer.pressed(self.letters().as_bytes()))?;
        let rest = format!("/Subtype/Type0/Encoding/Identity-H/DescendantFonts[{inner} 0 R]/ToUnicode {letters} 0 R>>");
        writer.fill(id, [b"<</Type/Font/BaseFont", &name[..], rest.as_bytes()].concat())
    }

    /// Tells which letters the numbers in the contents stand for.
    fn letters(&self) -> String {
        const MOST: usize = 100;
        let mut out = "/CIDInit/ProcSet findresource begin 12 dict begin begincmap/CMapName/Letters def/CMapType 2 def\n\
             1 begincodespacerange<0000><FFFF>endcodespacerange\n"
            .to_owned();
        let known: Vec<_> = self.used.iter().filter(|(_, (_, letters))| !letters.is_empty()).collect();
        for some in known.chunks(MOST) {
            out += &format!("{} beginbfchar\n", some.len());
            for (number, (_, letters)) in some {
                let units: String = letters.encode_utf16().map(|unit| format!("{unit:04X}")).collect();
                out += &format!("<{number:04X}><{units}>\n");
            }
            out += "endbfchar\n";
        }
        out + "endcmap CMapName currentdict/CMap defineresource pop end end"
    }
}
