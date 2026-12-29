//! The fonts of this computer, by the name that files call them, and the parts of them that a PDF file takes along.

mod pairs;
mod variable;
pub mod words;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::env;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::font::{self, FAMILY, FOR_POSTSCRIPT, Face, STYLE, WHOLE_FAMILY, WHOLE_STYLE, long, name_in, number as short};
use crate::matrix::Bounds;
use pairs::Pairs;
use variable::Variable;

/// More than the largest font for Chinese.
const MOST_BYTES: u64 = 1 << 27;
const USUAL_WIDTH: usize = 5;
/// The first mark stands for letters that lean, the tenth for those that were only pushed over.
const SLANTED: usize = 0x201;

pub struct Font {
    face: Face,
    pub family: String,
    /// Its PostScript name, by which programs of designers ask for it.
    pub script: String,
    /// The numbers by which a font for large scripts calls its glyphs.
    numbers: Option<Vec<u16>>,
    pairs: Pairs,
}

/// What a PDF file takes along of a font.
pub enum Program {
    TrueType(Vec<u8>),
    Compact(Vec<u8>),
}

/// The nine widths that fonts tell, in percent.
const WIDTHS: [f64; 9] = [50.0, 62.5, 75.0, 87.5, 100.0, 112.5, 125.0, 150.0, 200.0];

/// All fonts of this computer, to be found by the names that people call them.
pub struct Shelf {
    places: Vec<(PathBuf, Named)>,
}

impl Shelf {
    pub fn new() -> Self {
        let places = files().into_iter().flat_map(|path| {
            let named = names_in(&path).unwrap_or_default();
            named.into_iter().map(move |named| (path.clone(), named))
        });
        Self { places: places.collect() }
    }

    /// The font of a family that is nearest to what is wanted. The name may be that of one font too.
    /// `wide` is in percent of the usual width.
    pub fn find(&self, name: &str, weight: u16, wide: f64, is_slanted: bool) -> Option<Font> {
        let name = name.trim().to_lowercase();
        let of_family = self.places.iter().filter(|(_, named)| named.families.contains(&name));
        // Heavy ones look for heavier ones first, light ones for lighter ones.
        let far = |named: &Named| {
            let own = named.variable.as_ref().map_or(named.weight, |variable| variable.nearest(weight));
            let is_beyond = if weight > 500 { own < weight } else { own > weight };
            let own_width = named.variable.as_ref().and_then(|variable| variable.nearest_width(wide));
            let own_width = own_width.unwrap_or(WIDTHS[named.wide - 1]);
            (
                (own_width - wide).abs().round() as u32,
                named.is_slanted != is_slanted,
                own.abs_diff(weight) + if is_beyond { 50 } else { 0 },
            )
        };
        let nearest = of_family.min_by_key(|(_, named)| far(named));
        let (path, named) =
            nearest.or_else(|| self.places.iter().find(|(_, named)| named.name.to_lowercase() == name || named.whole == name))?;
        let place = named.variable.as_ref().map(|variable| (variable, variable.of(weight, wide)));
        Font::open(path, named.start, place.as_ref().map(|(variable, place)| (*variable, &place[..])))
    }
}

/// The fonts of these PostScript names, as far as they are installed.
pub fn find(names: &HashSet<String>) -> HashMap<String, Font> {
    let mut found = HashMap::new();
    let mut variables = Vec::new();
    for path in files() {
        if names.is_empty() || found.len() == names.len() {
            break;
        }
        for Named { name, start, variable, .. } in names_in(&path).unwrap_or_default() {
            if names.contains(&name)
                && !found.contains_key(&name)
                && let Some(font) = Font::open(&path, start, None)
            {
                found.insert(name, font);
            }
            variables.extend(variable.map(|variable| (path.clone(), start, variable)));
        }
    }
    // A font of its own goes before the same out of a font for all weights.
    for name in names {
        if found.contains_key(name) {
            continue;
        }
        let places = variables.iter().filter_map(|variable| Some((variable, variable.2.place_of(name)?)));
        let mut fonts = places.filter_map(|((path, start, variable), place)| Font::open(path, *start, Some((variable, &place))));
        if let Some(font) = fonts.next() {
            found.insert(name.clone(), font);
        }
    }
    found
}

fn files() -> Vec<PathBuf> {
    let place = |variable: &str, rest: &str| env::var_os(variable).map(|folder| Path::new(&folder).join(rest));
    let folders = [place("WINDIR", "Fonts"), place("LOCALAPPDATA", "Microsoft/Windows/Fonts")];
    let is_font = |path: &PathBuf| {
        let ending = path.extension().unwrap_or_default().to_ascii_lowercase();
        ["ttf", "otf", "ttc", "otc"].iter().any(|known| ending == *known)
    };
    let inside = folders.into_iter().flatten().filter_map(|folder| fs::read_dir(folder).ok());
    let mut files: Vec<_> = inside.flatten().filter_map(|entry| Some(entry.ok()?.path())).filter(is_font).collect();
    files.sort();
    files
}

fn part(file: &mut File, at: usize, length: usize) -> Option<Vec<u8>> {
    const MOST: usize = 1 << 20;
    let mut bytes = vec![0; length.min(MOST)];
    file.seek(SeekFrom::Start(at as u64)).ok()?;
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

/// A font in a file.
struct Named {
    /// Its PostScript name.
    name: String,
    /// Where it begins.
    start: usize,
    variable: Option<Variable>,
    /// In small letters, as all names below.
    families: Vec<String>,
    /// Of the family and the style together.
    whole: String,
    weight: u16,
    /// From 1 for the narrowest to 9.
    wide: usize,
    is_slanted: bool,
}

fn names_in(path: &Path) -> Option<Vec<Named>> {
    const MOST_FONTS: usize = 64;
    let mut file = File::open(path).ok()?;
    let head = part(&mut file, 0, 12)?;
    let starts = if head.starts_with(b"ttcf") {
        let list = part(&mut file, 12, long(&head, 8)?.min(MOST_FONTS) * 4)?;
        (0..list.len() / 4).filter_map(|index| long(&list, index * 4)).collect()
    } else {
        vec![0]
    };
    let mut named = |start: usize| {
        let count = short(&part(&mut file, start, 12)?, 4)?;
        let tables = part(&mut file, start + 12, count * 16)?;
        let mut table = |name: &[u8]| {
            let table = tables.chunks_exact(16).find(|table| table.starts_with(name))?;
            part(&mut file, long(table, 8)?, long(table, 12)?)
        };
        let names = table(b"name")?;
        let variable = table(b"fvar").and_then(|table| Variable::read(&table, &names));
        let looks = table(b"OS/2").unwrap_or_default();
        let weight = short(&looks, 4).filter(|weight| (1..=1000).contains(weight)).unwrap_or(400) as u16;
        let is_slanted = short(&looks, 62).is_some_and(|marks| marks & SLANTED != 0);
        let small = |number: usize| name_in(&names, number).map(|name| name.to_lowercase());
        Some(Named {
            name: name_in(&names, FOR_POSTSCRIPT)?,
            start,
            variable,
            families: [WHOLE_FAMILY, FAMILY].into_iter().filter_map(small).collect(),
            whole: small(4).unwrap_or_default(),
            weight,
            wide: short(&looks, 6).filter(|wide| (1..=9).contains(wide)).unwrap_or(USUAL_WIDTH),
            is_slanted,
        })
    };
    Some(starts.into_iter().filter_map(&mut named).collect())
}

/// The family as the pages of an Illustrator file call it: the whole one, unless the short one calls the face the same.
fn family_of(names: &[u8]) -> Option<String> {
    let is_in_both = name_in(names, STYLE).is_some_and(|style| name_in(names, WHOLE_STYLE) == Some(style));
    let whole = if is_in_both { None } else { name_in(names, WHOLE_FAMILY) };
    whole.or_else(|| name_in(names, FAMILY))
}

impl Font {
    fn open(path: &Path, start: usize, place: Option<(&Variable, &[f64])>) -> Option<Self> {
        if fs::metadata(path).ok()?.len() > MOST_BYTES {
            return None;
        }
        Self::read(&fs::read(path).ok()?, start, place)
    }

    /// The font that begins there, and of a variable font what it is at this place.
    fn read(data: &[u8], start: usize, place: Option<(&Variable, &[f64])>) -> Option<Self> {
        let mut font = font::Font::at(data, start).ok()?;
        if let Some((variable, place)) = place {
            variable::fix(&mut font.tables, variable, place)?;
        }
        let font = Self::of(font)?;
        let name = place.and_then(|(variable, place)| variable.name_of(place));
        Some(Self { script: name.unwrap_or(font.script.clone()), ..font })
    }

    /// A font that a file brings along.
    pub fn brought(data: &[u8]) -> Option<Self> {
        Self::of(font::Font::read(data).ok()?.0)
    }

    fn of(font: font::Font) -> Option<Self> {
        let face = Face::of(font)?;
        let family = family_of(face.table(b"name")?)?;
        let numbers = face.curves().filter(|curves| curves.is_large).map(|curves| curves.numbers.clone());
        let pairs = face.table(b"GPOS").map(Pairs::read).unwrap_or_default();
        let script = name_in(face.table(b"name")?, FOR_POSTSCRIPT).unwrap_or_default();
        Some(Self { face, family, script, numbers, pairs })
    }

    pub fn face(&self) -> &Face {
        &self.face
    }

    pub fn may_travel(&self) -> bool {
        self.face.may_travel()
    }

    pub fn glyph(&self, letter: char) -> Option<u32> {
        self.face.glyph(letter)
    }

    /// How many glyphs it has.
    pub fn count(&self) -> usize {
        self.face.table(b"maxp").and_then(|table| short(table, 4)).unwrap_or(0)
    }

    /// In parts of the text size.
    pub fn width(&self, glyph: u32) -> f64 {
        self.face.width(glyph)
    }

    /// What its maker adds between two glyphs, in parts of the text size.
    pub fn between(&self, left: u32, right: u32) -> f64 {
        let table = self.face.table(b"GPOS").unwrap_or_default();
        f64::from(self.pairs.between(table, left as usize, right as usize)) / self.face.units()
    }

    /// The number by which contents call the glyph.
    pub fn number(&self, glyph: u32) -> u32 {
        match &self.numbers {
            Some(numbers) => numbers.get(glyph as usize).map_or(0, |number| u32::from(*number)),
            None => glyph,
        }
    }

    /// How far letters reach above and below the line, in parts of the text size.
    pub fn reach(&self) -> (f64, f64) {
        let measures = self.face.measures();
        (measures.high, measures.low)
    }

    pub fn weight(&self) -> usize {
        self.face.table(b"OS/2").and_then(|table| short(table, 4)).unwrap_or(400)
    }

    /// How high a small letter with a stem is, from which programs of Adobe hang the first line of a box.
    pub fn rise(&self) -> f64 {
        let stem = self.glyph('d').and_then(|glyph| self.face.path(glyph)).and_then(|path| Bounds::of_path(&path));
        stem.map_or(self.reach().0, |area| area.top)
    }

    pub fn is_slanted(&self) -> bool {
        self.face.table(b"OS/2").and_then(|table| short(table, 62)).is_some_and(|marks| marks & SLANTED != 0)
    }

    /// The font with the outlines of these glyphs only.
    pub fn program(&self, glyphs: &BTreeSet<u32>) -> Option<Program> {
        match self.face.table(b"CFF ") {
            Some(table) => Some(Program::Compact(table.to_vec())),
            None => self.face.part(glyphs).map(Program::TrueType),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::TrueType;

    #[test]
    fn a_family_is_called_as_on_the_pages() {
        let names = |texts: &[(usize, &str)]| {
            let (mut heads, mut letters) = (Vec::new(), Vec::new());
            for (number, text) in texts {
                let text: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
                let head = [3, 1, 0x409, *number, text.len(), letters.len()];
                heads.extend(head.iter().flat_map(|part| (*part as u16).to_be_bytes()));
                letters.extend(text);
            }
            let begin = [0, texts.len(), 6 + heads.len()].into_iter().flat_map(|part| (part as u16).to_be_bytes());
            begin.chain(heads.clone()).chain(letters).collect::<Vec<u8>>()
        };
        let light = names(&[(1, "Sans Light"), (2, "Regular"), (16, "Sans"), (17, "Light")]);
        let bold = names(&[(1, "Short Sans"), (2, "Bold"), (16, "Sans with a long name"), (17, "Bold")]);
        let plain = names(&[(1, "Sans"), (2, "Regular")]);
        assert_eq!([light, bold, plain].map(|names| family_of(&names).unwrap()), ["Sans", "Short Sans", "Sans"]);
    }

    #[test]
    fn a_font_keeps_the_glyphs_that_are_used() {
        let names = HashSet::from(["ArialMT".to_owned(), "NoSuchFont".to_owned()]);
        let fonts = find(&names);
        assert_eq!(fonts.len(), 1);
        let font = &fonts["ArialMT"];
        assert_eq!(font.family, "Arial");
        // Put together from two others.
        let glyph = font.glyph('Ä').unwrap();
        assert!((font.width(glyph) - 0.667).abs() < 0.001);
        let Some(Program::TrueType(small)) = font.program(&BTreeSet::from([glyph])) else { panic!("no outlines") };
        let small = TrueType::read(small).unwrap();
        assert_eq!(small.path(glyph), font.face.path(glyph));
        assert!(small.path(font.glyph('g').unwrap()).is_none_or(|path| path.is_empty()));
    }

    #[test]
    fn a_font_for_all_weights_has_the_outlines_of_the_named_one() {
        let bold = "Bahnschrift-BoldCondensed".to_owned();
        let fonts = find(&HashSet::from([bold.clone(), "Bahnschrift".to_owned(), "Bahnschrift-Heavy".to_owned()]));
        assert_eq!(fonts.len(), 2);
        let (usual, font) = (&fonts["Bahnschrift"], &fonts[&bold]);
        assert_eq!((usual.weight(), font.weight()), (400, 700));
        // As the tools of font makers cut it out: width, left, bottom, right, top.
        for (letter, known) in [('A', [906, 19, 0, 887, 1454]), ('g', [824, 77, -422, 725, 1055]), ('Ä', [906, 19, 0, 887, 1819])]
        {
            let glyph = font.glyph(letter).unwrap();
            let box_around = crate::matrix::Bounds::of_path(&font.face.path(glyph).unwrap()).unwrap();
            let found = [box_around.left, box_around.bottom, box_around.right, box_around.top].map(|side| side * 2048.0);
            let found = [font.width(glyph) * 2048.0, found[0], found[1], found[2], found[3]];
            assert!(found.iter().zip(known).all(|(found, known)| (found - f64::from(known)).abs() <= 1.0), "{letter}: {found:?}");
            assert_ne!(font.face.path(glyph), usual.face.path(glyph));
        }
        assert!(matches!(font.program(&BTreeSet::from([font.glyph('Ä').unwrap()])), Some(Program::TrueType(_))));
    }

    #[test]
    fn broken_fonts_do_no_harm() {
        let tables = [(*b"head", vec![0; 54]), (*b"name", vec![0xFF; 40])].map(|(name, data)| font::Table { name, data });
        let mut data = font::Font { flavour: [0, 1, 0, 0], tables: tables.into() }.written();
        for end in 0..data.len() {
            Font::read(&data[..end], 0, None);
        }
        data[20..28].fill(0xFF);
        assert!(Font::read(&data, 0, None).is_none());
    }
}
