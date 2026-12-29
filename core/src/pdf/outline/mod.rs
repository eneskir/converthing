//! The outlines of the letters in a font that the file brings along.

use std::collections::HashMap;

use crate::matrix::Matrix;
use crate::pdf::file::File;
use crate::pdf::font::glyph_letters;
use crate::pdf::object::{Dict, Object};
use crate::pdf::outline::truetype::{MACINTOSH, SYMBOLS, UNICODE, UNICODE_BMP};
use crate::vector::Segment;

mod cff;
mod pen;
mod truetype;
mod type1;

pub use cff::Cff;
pub use truetype::TrueType;
pub use type1::Type1;

enum Program {
    TrueType(TrueType),
    Cff(Cff),
    Type1(Type1),
}

/// How the codes of the text lead to glyphs.
enum Order {
    /// The code is the glyph.
    Same,
    /// Two bytes for each code.
    Listed(Vec<u8>),
    /// By the numbers of a large script.
    Numbered(HashMap<u16, u32>),
    /// By name, by letter, or as the font itself says.
    Named { names: HashMap<String, u32>, letters: HashMap<String, u32> },
}

pub struct Outlines {
    program: Program,
    order: Order,
}

/// What the file says about a code.
pub struct Code<'a> {
    pub number: u32,
    /// The glyph's name, when the page's encoding gives one.
    pub name: Option<&'a str>,
    pub letters: Option<&'a str>,
    /// Whether the letters come from the encoding and not from a guess.
    pub is_encoded: bool,
}

impl Outlines {
    /// `None` when the file holds no outlines, or none that are read here.
    pub fn read(file: &File, descriptor: &Dict, composite: Option<(&Dict, &Dict)>) -> Option<Self> {
        let key = ["FontFile", "FontFile2", "FontFile3"].into_iter().find(|key| descriptor.contains_key(*key))?;
        let Object::Stream(stream) = file.entry(descriptor, key) else { return None };
        let data = file.unpack_stream(&stream).ok()?;
        let program = match data.first_chunk()? {
            b"OTTO" | b"true" | [0, 1, 0, 0] => {
                let font = TrueType::read(data)?;
                match font.table(b"CFF ").map(<[u8]>::to_vec) {
                    Some(table) => Program::Cff(Cff::read(table)?),
                    None => Program::TrueType(font),
                }
            }
            [b'%', b'!', ..] | [0x80, 1, ..] => Program::Type1(Type1::read(&without_marks(&data))?),
            [1, 0, ..] => Program::Cff(Cff::read(data)?),
            _ => return None,
        };
        let order = match (composite, &program) {
            (Some((outer, inner)), _) => {
                // Other orders need tables that no file brings along.
                file.entry(outer, "Encoding").name().filter(|name| name.starts_with("Identity"))?;
                match (file.entry(inner, "CIDToGIDMap"), &program) {
                    (Object::Stream(list), _) => Order::Listed(file.unpack_stream(&list).ok()?),
                    (_, Program::Cff(font)) if font.is_large => {
                        Order::Numbered((0..).zip(&font.numbers).map(|(glyph, number)| (*number, glyph)).collect())
                    }
                    _ => Order::Same,
                }
            }
            (None, program) => {
                let names: HashMap<String, u32> = match program {
                    Program::Cff(font) => {
                        let glyphs = (0..font.count()).filter_map(|glyph| Some((font.name(glyph)?.to_owned(), glyph as u32)));
                        glyphs.collect()
                    }
                    Program::Type1(font) => (0..).zip(&font.glyphs).map(|(glyph, (name, _))| (name.clone(), glyph)).collect(),
                    Program::TrueType(_) => HashMap::new(),
                };
                // A glyph for special use, such as `a.alt`, does not stand for the letter.
                let plain = names.iter().filter(|(name, _)| !name.contains('.'));
                let letters = plain.filter_map(|(name, glyph)| Some((glyph_letters(name)?, *glyph))).collect();
                Order::Named { names, letters }
            }
        };
        Some(Self { program, order })
    }

    /// In parts of the text size. `None` when the font does not have the glyph.
    pub fn path(&self, code: &Code) -> Option<Vec<Segment>> {
        let glyph = self.glyph(code)?;
        match &self.program {
            Program::TrueType(font) => font.path(glyph),
            Program::Cff(font) => font.path(glyph),
            Program::Type1(font) => font.path(glyph),
        }
    }

    fn glyph(&self, code: &Code) -> Option<u32> {
        let (names, letters) = match &self.order {
            Order::Same => return Some(code.number),
            Order::Listed(list) => {
                let pair = list.get(code.number as usize * 2..)?.first_chunk()?;
                return Some(u32::from(u16::from_be_bytes(*pair)));
            }
            Order::Numbered(glyphs) => return glyphs.get(&(code.number as u16)).copied(),
            Order::Named { names, letters } => (names, letters),
        };
        let byte = code.number as u8;
        let by_letter = || letters.get(code.letters?).copied();
        let own = || match &self.program {
            Program::Cff(font) => font.glyph_of_code(byte),
            Program::Type1(font) => names.get(font.codes.get(&byte)?).copied(),
            Program::TrueType(font) => true_type_glyph(font, code),
        };
        let named = code.name.and_then(|name| names.get(name).copied());
        if code.is_encoded { named.or_else(by_letter).or_else(own) } else { named.or_else(own).or_else(by_letter) }
    }
}

fn true_type_glyph(font: &TrueType, code: &Code) -> Option<u32> {
    let letter = || {
        let mut letters = code.letters?.chars();
        letters.next().filter(|_| letters.next().is_none()).map(u32::from)
    };
    let find = |map: (u16, u16), code: u32| font.glyph_of(map.0, map.1, code);
    let by_letter = || letter().and_then(|letter| find(UNICODE, letter).or_else(|| find(UNICODE_BMP, letter)));
    let own = || {
        let symbol = find(SYMBOLS, code.number).or_else(|| find(SYMBOLS, 0xf000 + code.number));
        // Some fonts keep their symbols in the list for Unicode, at the same places.
        symbol.or_else(|| find(MACINTOSH, code.number)).or_else(|| find(UNICODE, 0xf000 + code.number))
    };
    if code.is_encoded { by_letter().or_else(own) } else { own().or_else(by_letter) }
}

/// Fonts from Windows come in pieces, each with a mark and its length in front.
fn without_marks(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = data;
    while let [0x80, 1 | 2, a, b, c, d, after @ ..] = rest {
        let length = (u32::from_le_bytes([*a, *b, *c, *d]) as usize).min(after.len());
        out.extend(&after[..length]);
        rest = &after[length..];
    }
    if out.is_empty() { data.to_vec() } else { out }
}

pub fn moved(path: &[Segment], matrix: Matrix) -> Vec<Segment> {
    let moved = |point: crate::vector::Point| matrix.apply(point.x, point.y);
    let segment = |segment: &Segment| match *segment {
        Segment::Move(point) => Segment::Move(moved(point)),
        Segment::Line(point) => Segment::Line(moved(point)),
        Segment::Curve(first, second, end) => Segment::Curve(moved(first), moved(second), moved(end)),
        Segment::Close => Segment::Close,
    };
    path.iter().map(segment).collect()
}

/// The letter at a code of Adobe's standard encoding.
pub fn standard_letter(code: u8) -> Option<String> {
    glyph_letters(STANDARD_NAMES.split(' ').nth(standard_glyph(code)?.into())?)
}

/// The name of the glyph at a code of the same encoding.
pub fn standard_name(code: u8) -> Option<&'static str> {
    STANDARD_NAMES.split(' ').nth(standard_glyph(code)?.into())
}

/// The place in `STANDARD_NAMES` of the glyph that Adobe's standard encoding has at a code.
fn standard_glyph(code: u8) -> Option<u16> {
    let code = u16::from(code);
    Some(match code {
        32..=126 => code - 31,
        161..=175 => code - 65,
        177..=180 => code - 66,
        182..=189 => code - 67,
        191 => 123,
        193..=200 => code - 69,
        202..=203 => code - 70,
        205..=208 => code - 71,
        225 => 138,
        227 => 139,
        232..=235 => code - 92,
        241 => 144,
        245 => 145,
        248..=251 => code - 102,
        _ => return None,
    })
}

const STANDARD_NAMES: &str = ".notdef space exclam quotedbl numbersign dollar percent ampersand quoteright parenleft \
parenright asterisk plus comma hyphen period slash zero one two three four five six seven eight nine colon semicolon less \
equal greater question at A B C D E F G H I J K L M N O P Q R S T U V W X Y Z bracketleft backslash bracketright \
asciicircum underscore quoteleft a b c d e f g h i j k l m n o p q r s t u v w x y z braceleft bar braceright asciitilde \
exclamdown cent sterling fraction yen florin section currency quotesingle quotedblleft guillemotleft guilsinglleft \
guilsinglright fi fl endash dagger daggerdbl periodcentered paragraph bullet quotesinglbase quotedblbase quotedblright \
guillemotright ellipsis perthousand questiondown grave acute circumflex tilde macron breve dotaccent dieresis ring cedilla \
hungarumlaut ogonek caron emdash AE ordfeminine Lslash Oslash OE ordmasculine ae dotlessi lslash oslash oe germandbls \
onesuperior logicalnot mu trademark Eth onehalf plusminus Thorn onequarter divide brokenbar degree thorn threequarters \
twosuperior registered minus eth multiply threesuperior copyright Aacute Acircumflex Adieresis Agrave Aring Atilde Ccedilla \
Eacute Ecircumflex Edieresis Egrave Iacute Icircumflex Idieresis Igrave Ntilde Oacute Ocircumflex Odieresis Ograve Otilde \
Scaron Uacute Ucircumflex Udieresis Ugrave Yacute Ydieresis Zcaron aacute acircumflex adieresis agrave aring atilde ccedilla \
eacute ecircumflex edieresis egrave iacute icircumflex idieresis igrave ntilde oacute ocircumflex odieresis ograve otilde \
scaron uacute ucircumflex udieresis ugrave yacute ydieresis zcaron";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_names() {
        let names: Vec<_> = STANDARD_NAMES.split(' ').collect();
        assert_eq!(names.len(), 229);
        for (code, name) in [
            (b'A', "A"),
            (b'z', "z"),
            (0xa1, "exclamdown"),
            (0xb4, "periodcentered"),
            (0xbd, "perthousand"),
            (0xcf, "caron"),
            (0xeb, "ordmasculine"),
            (0xf5, "dotlessi"),
            (0xfb, "germandbls"),
        ] {
            assert_eq!(names[usize::from(standard_glyph(code).unwrap())], name);
        }
    }
}
