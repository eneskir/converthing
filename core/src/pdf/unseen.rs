//! Text that nobody sees, laid over the picture it was read from, so that it can be found and copied.

use std::fmt::Write as _;
use std::io::{self, Write};

use crate::pdf::write::{Id, Writer, deflated};

/// A word where it stands on the page, in the units of the page.
#[derive(Debug, PartialEq)]
pub struct Unseen {
    pub text: String,
    /// The lower left corner of its box, and what leads from there to the right and to the upper corner.
    pub corner: (f64, f64),
    pub along: (f64, f64),
    pub up: (f64, f64),
}

/// How far letters reach below their line, in parts of their size.
const BELOW: f64 = 0.2;

/// Page content that writes the words in `font`.
pub fn content(words: &[Unseen], font: &str) -> Vec<u8> {
    let mut told = format!("q BT/{font} 1 Tf 3 Tr\n");
    for Unseen { text, corner, along, up } in words {
        let units: Vec<_> = text.encode_utf16().collect();
        // Every letter is half as wide as it is high; the matrix makes the word as long as in the picture.
        let share = 2.0 / units.len().max(1) as f64;
        let start = (corner.0 + up.0 * BELOW, corner.1 + up.1 * BELOW);
        for number in [along.0 * share, along.1 * share, up.0, up.1, start.0, start.1] {
            let _ = write!(told, "{} ", (number * 1e3).round() / 1e3 + 0.0);
        }
        told += "Tm<";
        units.iter().for_each(|unit| _ = write!(told, "{unit:04X}"));
        told += ">Tj\n";
    }
    told += "ET Q\n";
    told.into_bytes()
}

/// A font whose only letter is empty. Its codes are Unicode.
pub fn font<W: Write>(writer: &mut Writer<W>) -> io::Result<Id> {
    const NAME: &str = "/BaseFont/AAAAAA+Unseen";
    let file = file();
    let program = writer.stream(format!("/Filter/FlateDecode/Length1 {}", file.len()), &deflated(&file))?;
    let about = format!(
        "<</Type/FontDescriptor/FontName/AAAAAA+Unseen/Flags 4/FontBBox[0 -200 500 800]/ItalicAngle 0/Ascent 800/Descent -200/CapHeight 800/StemV 80/FontFile2 {program} 0 R>>"
    );
    let about = writer.object(about)?;
    let glyphs = writer.stream("/Filter/FlateDecode", &deflated(&[0; 1 << 17]))?;
    let inner = format!(
        "<</Type/Font/Subtype/CIDFontType2{NAME}/CIDSystemInfo<</Registry(Adobe)/Ordering(Identity)/Supplement 0>>/FontDescriptor {about} 0 R/DW 500/CIDToGIDMap {glyphs} 0 R>>"
    );
    let inner = writer.object(inner)?;
    let letters = writer.stream("/Filter/FlateDecode", &deflated(letters().as_bytes()))?;
    writer.object(format!(
        "<</Type/Font/Subtype/Type0{NAME}/Encoding/Identity-H/DescendantFonts[{inner} 0 R]/ToUnicode {letters} 0 R>>"
    ))
}

/// Says that every code stands for the letter of the same number.
fn letters() -> String {
    let mut map = String::from(
        "/CIDInit/ProcSet findresource begin 12 dict begin begincmap/CIDSystemInfo<</Registry(Adobe)/Ordering(UCS)/Supplement 0>>def/CMapName/Adobe-Identity-UCS def/CMapType 2 def\n1 begincodespacerange<0000><FFFF>endcodespacerange\n",
    );
    // A range may not reach over the first byte, and no more than 100 may stand together.
    for block in (0..=0xFF).collect::<Vec<u32>>().chunks(100) {
        let _ = writeln!(map, "{} beginbfrange", block.len());
        block.iter().for_each(|high| _ = writeln!(map, "<{high:02X}00><{high:02X}FF><{high:02X}00>"));
        map += "endbfrange\n";
    }
    map + "endcmap CMapName currentdict/CMap defineresource pop end end"
}

/// The smallest TrueType file that readers take.
fn file() -> Vec<u8> {
    let words = |numbers: &[u16]| numbers.iter().flat_map(|number| number.to_be_bytes()).collect::<Vec<u8>>();
    // In 1000 units: 500 wide, from 200 below the line to 800 above it.
    let (below, never) = (200u16.wrapping_neg(), [0u16; 4]);
    let head = [1, 0, 1, 0, 0, 0, 0x5F0F, 0x3CF5, 0, 1000];
    let head = [&head[..], &never, &never, &[0, below, 500, 800, 0, 8, 2, 0, 0]].concat();
    let hhea = [1, 0, 800, below, 0, 500, 0, 0, 500, 1, 0, 0, 0, 0, 0, 0, 0, 1];
    let maxp = [1, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0];
    let tables = [
        (*b"glyf", vec![0; 4]),
        (*b"head", words(&head)),
        (*b"hhea", words(&hhea)),
        (*b"hmtx", words(&[500, 0])),
        (*b"loca", words(&[0, 0])),
        (*b"maxp", words(&maxp)),
    ];
    let mut file = words(&[1, 0, tables.len() as u16, 64, 2, 32]);
    let mut at = file.len() + tables.len() * 16;
    for (name, table) in &tables {
        let sum = |bytes: &[u8]| {
            let parts = bytes
                .chunks(4)
                .map(|part| part.iter().chain(&[0; 3]).take(4).fold(0u32, |sum, byte| sum << 8 | u32::from(*byte)));
            parts.fold(0u32, u32::wrapping_add)
        };
        file.extend(name);
        [sum(table), at as u32, table.len() as u32].iter().for_each(|number| file.extend(number.to_be_bytes()));
        at += table.len().next_multiple_of(4);
    }
    for (_, table) in tables {
        file.extend(&table);
        file.resize(file.len().next_multiple_of(4), 0);
    }
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_as_long_as_in_the_picture() {
        let word = Unseen { text: "Ağ".into(), corner: (10.0, 20.0), along: (30.0, 0.0), up: (0.0, 10.0) };
        let told = String::from_utf8(content(&[word], "F")).unwrap();
        assert_eq!(told, "q BT/F 1 Tf 3 Tr\n30 0 0 10 10 22 Tm<0041011F>Tj\nET Q\n");
    }
}
