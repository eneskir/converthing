//! The fonts that a document is set in: one for each look of its letters, and others for letters that these do not have.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{self, Write};

use super::super::is_wide;
use super::small::small;
use crate::fonts::{self, Font, Program};
use crate::pdf::{Id, Writer, deflated, put_name, put_string};

/// How letters are drawn, whatever their size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Role {
    pub is_bold: bool,
    pub is_slanted: bool,
    pub is_code: bool,
}

/// Upright, bold, slanted, and both, as PostScript calls them.
type Family = [&'static str; 4];

const PALATINO: Family =
    ["PalatinoLinotype-Roman", "PalatinoLinotype-Bold", "PalatinoLinotype-Italic", "PalatinoLinotype-BoldItalic"];
const CAMBRIA: Family = ["Cambria", "Cambria-Bold", "Cambria-Italic", "Cambria-BoldItalic"];
const TIMES: Family = ["TimesNewRomanPSMT", "TimesNewRomanPS-BoldMT", "TimesNewRomanPS-ItalicMT", "TimesNewRomanPS-BoldItalicMT"];
const SEGOE: Family = ["SegoeUI", "SegoeUI-Bold", "SegoeUI-Italic", "SegoeUI-BoldItalic"];
const CONSOLAS: Family = ["Consolas", "Consolas-Bold", "Consolas-Italic", "Consolas-BoldItalic"];
const COURIER: Family = ["CourierNewPSMT", "CourierNewPS-BoldMT", "CourierNewPS-ItalicMT", "CourierNewPS-BoldItalicMT"];
const YAHEI: Family = both("MicrosoftYaHei", "MicrosoftYaHei-Bold");
const JHENGHEI: Family = both("MicrosoftJhengHeiRegular", "MicrosoftJhengHeiBold");
const YU: Family = both("YuGothic-Medium", "YuGothic-Bold");
const MALGUN: Family = both("MalgunGothic", "MalgunGothicBold");
const SIGNS: Family = both("SegoeUISymbol", "SegoeUISymbol");

const fn both(plain: &'static str, bold: &'static str) -> Family {
    [plain, bold, plain, bold]
}

/// For scripts that the fonts for text do not have.
const OTHERS: [(char, char, Family); 12] = [
    ('\u{0590}', '\u{08FF}', TIMES),
    ('\u{0900}', '\u{0DFF}', both("NirmalaUI", "NirmalaUI-Bold")),
    ('\u{0E00}', '\u{0EFF}', both("LeelawadeeUI", "LeelawadeeUI-Bold")),
    ('\u{0F00}', '\u{0FFF}', both("Microsoft Himalaya", "Microsoft Himalaya")),
    ('\u{1000}', '\u{109F}', both("MyanmarText", "MyanmarText-Bold")),
    ('\u{10A0}', '\u{10FF}', both("Sylfaen", "Sylfaen")),
    ('\u{1200}', '\u{139F}', both("Ebrima", "Ebrima-Bold")),
    ('\u{13A0}', '\u{167F}', both("Gadugi", "Gadugi-Bold")),
    ('\u{1780}', '\u{17FF}', both("LeelawadeeUI", "LeelawadeeUI-Bold")),
    ('\u{1800}', '\u{18AF}', both("MongolianBaiti", "MongolianBaiti")),
    ('\u{2D30}', '\u{2D7F}', both("Ebrima", "Ebrima-Bold")),
    ('\u{FB1D}', '\u{FEFC}', TIMES),
];

impl Role {
    fn style(self) -> usize {
        usize::from(self.is_bold) + 2 * usize::from(self.is_slanted)
    }

    fn families(self) -> &'static [Family] {
        if self.is_code { &[CONSOLAS, COURIER] } else { &[PALATINO, CAMBRIA, TIMES, SEGOE] }
    }
}

/// Which signs of East Asia a document has: the same letter looks different in each country.
#[derive(Clone, Copy, PartialEq)]
enum East {
    Simple,
    Traditional,
    Japanese,
    Korean,
}

impl East {
    fn of(language: &str, letters: &HashSet<(Role, char)>) -> Self {
        let language = language.to_ascii_lowercase();
        let has = |from: char, to: char| letters.iter().any(|(_, letter)| (from..=to).contains(letter));
        if language.starts_with("ja") {
            Self::Japanese
        } else if language.starts_with("ko") {
            Self::Korean
        } else if ["zh-tw", "zh-hk", "zh-mo", "zh-hant"].iter().any(|start| language.starts_with(start)) {
            Self::Traditional
        } else if language.starts_with("zh") {
            Self::Simple
        } else if has('\u{3041}', '\u{30FE}') {
            Self::Japanese
        } else if has('\u{AC00}', '\u{D7A3}') {
            Self::Korean
        } else {
            Self::Simple
        }
    }

    fn families(self) -> [Family; 4] {
        match self {
            Self::Simple => [YAHEI, JHENGHEI, YU, MALGUN],
            Self::Traditional => [JHENGHEI, YAHEI, YU, MALGUN],
            Self::Japanese => [YU, YAHEI, JHENGHEI, MALGUN],
            Self::Korean => [MALGUN, YAHEI, YU, JHENGHEI],
        }
    }
}

/// The letters that one glyph stands for: a ligature has up to three.
pub type Letters = [char; 3];

struct Face {
    name: &'static str,
    font: Font,
    numbers: HashMap<(u32, Letters), u16>,
    /// The glyphs in use by their numbers, from 1 on.
    used: Vec<(u32, Letters)>,
    id: Option<Id>,
}

/// A glyph of one of the fonts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub face: u8,
    pub glyph: u32,
}

pub struct Cast {
    faces: Vec<Face>,
    /// The first font for letters of each role.
    first: HashMap<Role, u8>,
    known: HashMap<(Role, char), Glyph>,
    pub lacks: bool,
}

/// The families that may have a letter, the best first.
fn families(role: Role, letter: char, east: East) -> Vec<Family> {
    let own = role.families();
    let of_script = OTHERS.iter().find(|(from, to, _)| (*from..=*to).contains(&letter)).map(|(.., family)| *family);
    let mut all: Vec<Family> = Vec::new();
    all.extend(of_script);
    if is_wide(letter) || ('\u{3000}'..='\u{303F}').contains(&letter) {
        all.extend(east.families());
    }
    all.extend(own);
    all.push(SIGNS);
    all.extend([CAMBRIA, SEGOE, YAHEI]);
    all.push(both("SegoeUIHistoric", "SegoeUIHistoric"));
    let mut seen = HashSet::new();
    all.retain(|family| seen.insert(family[0]));
    all
}

impl Cast {
    /// Finds fonts for all of these letters.
    pub fn new(letters: &HashSet<(Role, char)>, language: &str) -> Self {
        let mut cast = Self { faces: Vec::new(), first: HashMap::new(), known: HashMap::new(), lacks: false };
        let east = East::of(language, letters);
        let roles: BTreeSet<_> = letters.iter().map(|(role, _)| (role.is_code, role.is_slanted, role.is_bold)).collect();
        let roles = roles.into_iter().map(|(is_code, is_slanted, is_bold)| Role { is_bold, is_slanted, is_code });
        let roles: Vec<Role> = roles.collect();
        cast.load(roles.iter().map(|role| role.families()[0][role.style()]).collect());
        if roles.iter().any(|role| cast.place(role.families()[0][role.style()]).is_none()) {
            cast.load(roles.iter().flat_map(|role| role.families().iter().map(|family| family[role.style()])).collect());
        }
        for role in roles {
            let first = role.families().iter().find_map(|family| cast.place(family[role.style()]));
            cast.first.insert(role, first.unwrap_or(0));
        }
        let mut open: Vec<_> = letters.iter().map(|&(role, letter)| (role, letter, families(role, letter, east))).collect();
        open.sort_by_key(|(role, letter, _)| (*letter, role.is_code, role.style()));
        open.retain(|(role, letter, families)| !cast.know(*role, *letter, families, 1));
        // The fonts of the next step are only looked for when they are needed: some of them are large.
        for step in 1..=usize::from(u8::MAX) {
            if open.is_empty() || open.iter().all(|(.., families)| families.len() < step) {
                break;
            }
            let next = open.iter().filter_map(|(role, _, families)| Some(families.get(step - 1)?[role.style()])).collect();
            cast.load(next);
            open.retain(|(role, letter, families)| !cast.know(*role, *letter, families, step));
        }
        cast.lacks = open.iter().any(|(_, letter, _)| !letter.is_whitespace());
        cast
    }

    /// Whether the letter stands in the first families, which are loaded already.
    fn know(&mut self, role: Role, letter: char, families: &[Family], step: usize) -> bool {
        let first = self.first.get(&role).copied().filter(|_| step == 1 && !is_wide(letter));
        let others = families.iter().take(step).filter_map(|family| self.place(family[role.style()]));
        let find = |face: u8| {
            let glyph = self.faces.get(usize::from(face))?.font.glyph(letter)?;
            Some(Glyph { face, glyph })
        };
        let found = first.into_iter().chain(others).find_map(find);
        found.is_some_and(|glyph| {
            self.known.insert((role, letter), glyph);
            true
        })
    }

    fn place(&self, name: &str) -> Option<u8> {
        self.faces.iter().position(|face| face.name == name).map(|place| place as u8)
    }

    fn load(&mut self, names: BTreeSet<&'static str>) {
        let names: Vec<_> = names.into_iter().filter(|name| self.place(name).is_none()).collect();
        let mut found = fonts::find(&names.iter().map(|name| (*name).to_owned()).collect());
        for name in names {
            let font = found
                .remove(name)
                .filter(|font| font.may_travel() && matches!(font.program(&BTreeSet::new()), Some(Program::TrueType(_))));
            if let Some(font) = font.filter(|_| self.faces.len() < usize::from(u8::MAX)) {
                self.faces.push(Face { name, font, numbers: HashMap::new(), used: Vec::new(), id: None });
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.faces.is_empty()
    }

    /// The empty box of a font stands for letters that no font has.
    pub fn glyph(&self, role: Role, letter: char) -> Glyph {
        let missing = || Glyph { face: self.first.get(&role).copied().unwrap_or(0), glyph: 0 };
        self.known.get(&(role, letter)).copied().unwrap_or_else(missing)
    }

    /// Another letter in the font of this glyph.
    pub fn beside(&self, glyph: Glyph, letter: char) -> Option<Glyph> {
        let found = self.faces.get(usize::from(glyph.face))?.font.glyph(letter)?;
        Some(Glyph { glyph: found, ..glyph })
    }

    /// In parts of the text size.
    pub fn width(&self, glyph: Glyph) -> f64 {
        self.faces.get(usize::from(glyph.face)).map_or(0.0, |face| face.font.width(glyph.glyph))
    }

    pub fn between(&self, left: Glyph, right: Glyph) -> f64 {
        if left.face != right.face {
            return 0.0;
        }
        self.faces.get(usize::from(left.face)).map_or(0.0, |face| face.font.between(left.glyph, right.glyph))
    }

    /// The number by which contents call the glyph.
    pub fn number(&mut self, glyph: Glyph, letters: Letters) -> u16 {
        let Some(face) = self.faces.get_mut(usize::from(glyph.face)) else { return 0 };
        let key = (glyph.glyph, letters);
        if let Some(number) = face.numbers.get(&key) {
            return *number;
        }
        let Ok(number) = u16::try_from(face.used.len() + 1) else { return 0 };
        face.used.push(key);
        face.numbers.insert(key, number);
        number
    }

    pub fn id<W: Write>(&mut self, face: u8, writer: &mut Writer<W>) -> Id {
        *self.faces[usize::from(face)].id.get_or_insert_with(|| writer.reserve())
    }

    /// Writes the fonts with the glyphs that are used.
    pub fn write<W: Write>(&self, writer: &mut Writer<W>) -> io::Result<()> {
        for face in &self.faces {
            if let Some(id) = face.id {
                face.write(id, writer)?;
            }
        }
        Ok(())
    }
}

impl Face {
    fn program(&self) -> Option<Vec<u8>> {
        let glyphs: Vec<u32> = self.used.iter().map(|(glyph, _)| *glyph).collect();
        match self.font.program(&glyphs.iter().copied().collect())? {
            Program::TrueType(whole) => small(&whole, &glyphs),
            Program::Compact(_) => None,
        }
    }

    fn write<W: Write>(&self, id: Id, writer: &mut Writer<W>) -> io::Result<()> {
        let program = match self.program() {
            Some(data) => {
                let entries = format!("/Length1 {}/Filter/FlateDecode", data.len());
                format!("/FontFile2 {} 0 R", writer.stream(entries, &deflated(&data))?)
            }
            None => String::new(),
        };
        let mut name = Vec::new();
        put_name(&format!("CONVRT+{}", self.name.replace(' ', "")), &mut name);
        let mut family = format!("/FontWeight {}/FontFamily", self.font.weight()).into_bytes();
        put_string(self.font.family.as_bytes(), &mut family);
        let is_slanted = self.name.contains("Italic");
        let is_even = [CONSOLAS, COURIER].iter().flatten().any(|name| *name == self.name);
        // One width for all, letters that are not in the usual list, and whether they lean.
        let marks = usize::from(is_even) + 4 + if is_slanted { 64 } else { 0 };
        let (above, below) = self.font.reach();
        let descriptor = format!(
            "/Flags {marks}/ItalicAngle {}/FontBBox[-500 {below:.0} 1500 {above:.0}]/Ascent {above:.0}/Descent {below:.0}\
             /CapHeight 700/StemV 80{program}>>",
            if is_slanted { -12 } else { 0 },
            above = above * 1000.0,
            below = below * 1000.0,
        );
        let descriptor =
            writer.object([b"<</Type/FontDescriptor/FontName", &name[..], &family, descriptor.as_bytes()].concat())?;
        let width = |(glyph, _): &(u32, Letters)| super::short(self.font.width(*glyph) * 1000.0);
        let widths: Vec<String> = self.used.iter().map(width).collect();
        let rest = format!(
            "/Subtype/CIDFontType2/CIDToGIDMap/Identity/CIDSystemInfo<</Registry(Adobe)/Ordering(Identity)/Supplement 0>>\
             /FontDescriptor {descriptor} 0 R/DW 1000/W[1[{}]]>>",
            widths.join(" ")
        );
        let inner = writer.object([b"<</Type/Font/BaseFont", &name[..], rest.as_bytes()].concat())?;
        let letters = writer.stream("/Filter/FlateDecode", &deflated(self.letters().as_bytes()))?;
        let rest = format!("/Subtype/Type0/Encoding/Identity-H/DescendantFonts[{inner} 0 R]/ToUnicode {letters} 0 R>>");
        writer.fill(id, [b"<</Type/Font/BaseFont", &name[..], rest.as_bytes()].concat())
    }

    /// Tells which letters the numbers in the contents stand for.
    fn letters(&self) -> String {
        const MOST: usize = 100;
        let mut out = "/CIDInit/ProcSet findresource begin 12 dict begin begincmap/CMapName/Letters def/CMapType 2 def\n\
             1 begincodespacerange<0000><FFFF>endcodespacerange\n"
            .to_owned();
        let known: Vec<_> = (1..).zip(&self.used).collect();
        for some in known.chunks(MOST) {
            out += &format!("{} beginbfchar\n", some.len());
            for (number, (_, letters)) in some {
                let letters: String = letters.iter().filter(|letter| **letter != '\0').collect();
                let units: String = letters.encode_utf16().map(|unit| format!("{unit:04X}")).collect();
                out += &format!("<{number:04X}><{units}>\n");
            }
            out += "endbfchar\n";
        }
        out + "endcmap CMapName currentdict/CMap defineresource pop end end"
    }
}
