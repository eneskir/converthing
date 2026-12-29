//! Fonts of a PostScript program and the text set in them, which stays text in the PDF.

use std::collections::BTreeMap;
use std::rc::Rc;

use super::machine::{Act, Done, EMPTY, Halt, Machine, RANGE, TYPE};
use super::paint::{Pen, wrong};
use super::program;
use super::value::{Key, List, Table, Text, Value, letters, look, set};
use crate::fonts::{Font, Shelf};
use crate::matrix::Matrix;
use crate::pdf::font::glyph_letters;
use crate::pdf::outline::{Type1, standard_name};
use crate::pdf::standard;
use crate::pdf::{self, Cff, Id, TrueType, number, numbers, put_name};
use crate::vector::{Point, Segment};

/// Names that no program has, for what is known of a font beyond its own words.
const NUMBER: &str = "\0number";
const BASE: &str = "\0base";
const NAMED: &str = "\0named";
const COMPACT: &str = "\0compact";
const MAP: &str = "\0map";

const USUAL: Matrix = Matrix([0.001, 0.0, 0.0, 0.001, 0.0, 0.0]);

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Outlines in Adobe's first format, spread over the program.
    First,
    /// Each glyph is drawn by the program.
    Drawn,
    TrueType,
    Compact,
    /// The file only names it.
    Named,
}

/// What was loaded of a font, to measure it and to take its outlines.
enum Loaded {
    First(Option<Type1>, usize),
    TrueType(TrueType, Vec<u8>, usize),
    Compact(Cff, Vec<u8>),
    Named(Option<Box<Font>>),
}

/// A glyph that a face of the PDF has under a code of its own.
struct Used {
    name: Rc<str>,
    /// In thousandths of the text size.
    width: f64,
    drawn: Option<Id>,
}

struct Face {
    source: usize,
    kind: Kind,
    table: Table,
    base: Matrix,
    id: Id,
    is_wide: bool,
    codes: BTreeMap<u16, Used>,
}

/// How codes of one or more bytes tell the glyphs of a large font.
#[derive(Clone, Default)]
struct Map {
    /// Length, first and last code, and the number of the first glyph.
    ranges: Vec<(usize, u32, u32, u32)>,
    spaces: Vec<(usize, u32, u32)>,
}

/// A drawn glyph: its width, and the object that draws it.
type Drawn = (f64, Option<Id>);

#[derive(Default)]
pub struct Faces {
    all: Vec<Face>,
    loaded: BTreeMap<usize, Rc<Loaded>>,
    drawn: BTreeMap<(i64, Rc<str>), Drawn>,
    shelf: Option<Shelf>,
    maps: Vec<Map>,
    map: Map,
    next: i64,
}

#[derive(Clone)]
enum What {
    Code(u8),
    Name(Rc<str>),
    /// The number of a glyph in a large font.
    Number(u32),
}

struct Letter {
    font: Table,
    matrix: Matrix,
    what: What,
    /// As the program counts it.
    code: u32,
}

/// A glyph with its place in a face of the PDF.
struct Glyph {
    face: usize,
    code: u16,
    /// From parts of the text size to the measures of the program.
    matrix: Matrix,
    width: [f64; 2],
}

#[derive(Default)]
struct Spacing {
    all: [f64; 2],
    of_code: Option<(u32, [f64; 2])>,
    own: Option<Vec<[f64; 2]>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Way {
    Show,
    Path,
    Measure,
}

struct Put {
    face: usize,
    code: u16,
    matrix: Matrix,
    at: Point,
}

/// Opens or closes bytes in the way of the first format; the first ones are of no use.
pub fn unlock(data: &[u8], key: u16, spare: usize) -> Vec<u8> {
    let mut key = key;
    let open = data.iter().map(|&byte| {
        let plain = byte ^ (key >> 8) as u8;
        key = u16::from(byte).wrapping_add(key).wrapping_mul(52845).wrapping_add(22719);
        plain
    });
    open.skip(spare).collect()
}

fn matrix_of(table: &Table) -> Option<Matrix> {
    Some(Matrix(look(table, "FontMatrix")?.row()?.try_into().ok()?))
}

fn base_of(table: &Table) -> Matrix {
    let own = look(table, BASE).and_then(|value| value.row()).and_then(|row| row.try_into().ok()).map(Matrix);
    own.filter(|matrix| matrix.inverse().is_some()).unwrap_or(USUAL)
}

fn linear(matrix: Matrix, x: f64, y: f64) -> [f64; 2] {
    let [a, b, c, d, ..] = matrix.0;
    [a * x + c * y, b * x + d * y]
}

fn count_of(table: &Table, name: &str) -> Option<usize> {
    look(table, name)?.index()
}

fn kind_of(table: &Table) -> Option<Kind> {
    if look(table, COMPACT).is_some() {
        return Some(Kind::Compact);
    }
    match (count_of(table, "FontType")?, count_of(table, "CIDFontType")) {
        (42, _) | (_, Some(2)) => Some(Kind::TrueType),
        (3, _) => Some(Kind::Drawn),
        (1, _) => {
            let has_outlines = look(table, "Private").is_some() && look(table, NAMED).is_none();
            Some(if has_outlines { Kind::First } else { Kind::Named })
        }
        _ => None,
    }
}

/// Where the glyphs of a font lie, which all sizes and encodings of it share.
fn source_of(table: &Table, kind: Kind) -> usize {
    let shared = match kind {
        Kind::First => look(table, "CharStrings"),
        Kind::TrueType => look(table, "sfnts"),
        Kind::Compact => look(table, COMPACT),
        Kind::Named | Kind::Drawn => None,
    };
    match shared {
        Some(Value::Table(shared)) => Rc::as_ptr(&shared).addr(),
        Some(Value::List(list)) => Rc::as_ptr(&list.items).addr(),
        Some(Value::Text(text)) => Rc::as_ptr(&text.bytes).addr(),
        // Numbers are small, places in memory are not.
        _ => look(table, NUMBER).and_then(|number| number.index()).unwrap_or(0),
    }
}

/// The width that a charstring of the first format begins with.
fn told_width(code: &[u8]) -> Option<f64> {
    let (mut stack, mut at): (Vec<f64>, usize) = (Vec::new(), 0);
    while let Some(&byte) = code.get(at) {
        at += 1;
        match byte {
            32..=246 => stack.push(f64::from(byte) - 139.0),
            247..=250 => {
                stack.push((f64::from(byte) - 247.0) * 256.0 + f64::from(*code.get(at)?) + 108.0);
                at += 1;
            }
            251..=254 => {
                stack.push(-(f64::from(byte) - 251.0) * 256.0 - f64::from(*code.get(at)?) - 108.0);
                at += 1;
            }
            255 => {
                stack.push(f64::from(i32::from_be_bytes(code.get(at..at + 4)?.try_into().ok()?)));
                at += 4;
            }
            13 => return stack.get(1).copied(),
            12 => {
                let second = *code.get(at)?;
                at += 1;
                match second {
                    7 => return stack.get(2).copied(),
                    12 => {
                        let (below, above) = (stack.pop()?, stack.pop()?);
                        stack.push(above / below);
                    }
                    _ => return None,
                }
            }
            _ => return None,
        }
    }
    None
}

/// The key for the glyphs of a font of the first format.
const GLYPH_KEY: u16 = 4330;

fn opened(table: &Table, name: &str) -> Option<Vec<u8>> {
    let private = look(table, "Private")?;
    let spare = look(private.table()?, "lenIV").and_then(|value| value.number()).unwrap_or(4.0);
    let Value::Text(code) = look(look(table, "CharStrings")?.table()?, name)? else { return None };
    let code = code.get();
    Some(if spare < 0.0 { code } else { unlock(&code, GLYPH_KEY, spare as usize) })
}

/// All pieces of a TrueType font, and the glyphs that came one by one.
fn joined(table: &Table) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    for part in look(table, "sfnts")?.list()?.get() {
        let Value::Text(part) = part else { return None };
        let part = part.get();
        // A piece of an odd length has one byte too much.
        data.extend(&part[..part.len() & !1]);
    }
    match look(table, "GlyphDirectory") {
        Some(directory) => program::with_glyphs(&data, &directory, count_of(table, "MetricsCount").unwrap_or(0)),
        None => Some(data),
    }
}

fn wide_of(font: &TrueType, glyph: u32) -> f64 {
    let short = |table: &[u8], at: usize| Some(f64::from(u16::from_be_bytes(table.get(at..at + 2)?.try_into().ok()?)));
    let width = || {
        let last = short(font.table(b"hhea")?, 34)? as usize;
        short(font.table(b"hmtx")?, last.checked_sub(1)?.min(glyph as usize) * 4)
    };
    width().map_or(0.0, |width| width / font.units())
}

fn name_words(name: &str) -> String {
    let mut out = Vec::new();
    put_name(name, &mut out);
    out.into_iter().map(char::from).collect()
}

/// Whether the name of a font says that it is bold or leans, and the name without that.
fn look_of(name: &str) -> (&str, bool, bool) {
    let family = name.split(['-', ',']).next().unwrap_or(name);
    let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
    (family, has(&["Bold", "Black", "Heavy"]), has(&["Italic", "Oblique"]))
}

impl Loaded {
    fn path(&self, glyph: &str, number: u32) -> Option<Vec<Segment>> {
        match self {
            Self::First(font, _) => {
                let font = font.as_ref()?;
                font.path(font.glyphs.iter().position(|(name, _)| name == glyph)? as u32)
            }
            Self::TrueType(font, ..) => font.path(number),
            Self::Compact(font, _) => font.path(number),
            Self::Named(font) => {
                let font = font.as_ref()?;
                font.face().path(font.glyph(glyph_letters(glyph)?.chars().next()?)?)
            }
        }
    }
}

impl Machine {
    fn load(&mut self, table: &Table, kind: Kind) -> Option<Rc<Loaded>> {
        let source = source_of(table, kind);
        // Some programs bring glyphs along only when they are needed.
        let count = ["CharStrings", "GlyphDirectory"]
            .map(|name| look(table, name).map_or(0, |all| all.table().map_or(0, |all| all.borrow().len())));
        let count = count[0] + count[1];
        if let Some(loaded) = self.faces.loaded.get(&source)
            && !matches!(&**loaded, Loaded::First(_, known) | Loaded::TrueType(_, _, known) if *known != count)
        {
            return Some(loaded.clone());
        }
        let loaded = match kind {
            Kind::First => Loaded::First(program::first(table, base_of(table)).and_then(|(data, _)| Type1::read(&data)), count),
            Kind::TrueType => {
                let data = joined(table)?;
                Loaded::TrueType(TrueType::read(data.clone())?, data, count)
            }
            Kind::Compact => {
                let Some(Value::Text(data)) = look(table, COMPACT) else { return None };
                Loaded::Compact(Cff::read(data.get())?, data.get())
            }
            Kind::Named => {
                let name = look(table, "FontName").and_then(|name| name.as_name()).unwrap_or_default();
                let (family, is_bold, is_slanted) = look_of(&name);
                let shelf = self.faces.shelf.get_or_insert_with(Shelf::new);
                let weight = if is_bold { 700 } else { 400 };
                let find = |name: &str| shelf.find(name, weight, 100.0, is_slanted);
                let stand_in = match family.trim_end_matches("MT").trim_end_matches("PS") {
                    "Helvetica" => "Arial",
                    "Times" => "Times New Roman",
                    "Courier" => "Courier New",
                    "Symbol" => "Times New Roman",
                    "ZapfDingbats" => "Segoe UI Symbol",
                    _ => family,
                };
                Loaded::Named(find(&name).or_else(|| find(stand_in)).or_else(|| find("Arial")).map(Box::new))
            }
            Kind::Drawn => return None,
        };
        let loaded = Rc::new(loaded);
        self.faces.loaded.insert(source, loaded.clone());
        Some(loaded)
    }

    /// The font of a name; one that the file does not bring is only named in the PDF, too.
    pub fn font_of(&mut self, key: &Value) -> Result<Value, Halt> {
        if let Some(font) = self.fonts.borrow().get(&key.key()) {
            return Ok(font.clone());
        }
        let name = key.as_name().ok_or(TYPE)?;
        let table = self.table();
        set(&table, "FontType", Value::Int(1));
        set(&table, "FontName", Value::name(&name));
        set(&table, "PaintType", Value::Int(0));
        set(&table, "FontMatrix", Value::numbers(&USUAL.0));
        set(&table, "FontBBox", Value::numbers(&[-200.0, -250.0, 1200.0, 950.0]));
        set(&table, NAMED, Value::Flag(true));
        let encoding = match standard::signs(&name) {
            // Their glyphs have names that say nothing here, so each is called by its code.
            Some(_) => Value::List(List::new((0..256).map(|code| Value::name(&format!("c{code}"))).collect(), false)),
            None => self.find("StandardEncoding").ok_or(TYPE)?,
        };
        let known = self.table();
        for list in [Some(encoding.clone()), self.find("ISOLatin1Encoding")].into_iter().flatten() {
            for name in list.list().map(List::get).unwrap_or_default() {
                known.borrow_mut().insert(name.key(), Value::Null);
            }
        }
        set(&table, "Encoding", encoding);
        set(&table, "CharStrings", Value::Table(known));
        let info = self.table();
        for (word, said) in [("FamilyName", look_of(&name).0), ("FullName", &name)] {
            set(&info, word, Value::Text(Text::new(said.into())));
        }
        set(&table, "FontInfo", Value::Table(info));
        self.stack.extend([key.clone(), Value::Table(table)]);
        self.define_font()?;
        self.pop()
    }

    pub fn define_font(&mut self) -> Done {
        let (table, key) = (self.pop_table()?, self.pop()?);
        self.faces.next += 1;
        set(&table, NUMBER, Value::Int(self.faces.next));
        if look(&table, BASE).is_none()
            && let Some(matrix) = matrix_of(&table)
        {
            set(&table, BASE, Value::numbers(&matrix.0));
        }
        self.fonts.borrow_mut().insert(key.key(), Value::Table(table.clone()));
        self.push(Value::Table(table));
        Ok(())
    }

    fn sized(&mut self, font: &Table, matrix: Matrix) -> Result<Table, Halt> {
        self.need(256)?;
        let made = self.table();
        made.borrow_mut().extend(font.borrow().iter().map(|(key, value)| (key.clone(), value.clone())));
        let own = matrix_of(font).ok_or(Halt::Fault("invalidfont"))?;
        set(&made, "FontMatrix", Value::numbers(&own.then(matrix).0));
        Ok(made)
    }

    /// Which glyphs of which fonts the bytes of a text mean.
    fn letters_of(&self, font: &Table, matrix: Matrix, bytes: &[u8], depth: usize) -> Result<Vec<Letter>, Halt> {
        const DEEPEST: usize = 5;
        const FAULT: Halt = Halt::Fault("invalidfont");
        let own = matrix_of(font).unwrap_or(Matrix::IDENTITY).then(matrix);
        if count_of(font, "FontType") != Some(0) {
            let letter = |byte: &u8| Letter { font: font.clone(), matrix: own, what: What::Code(*byte), code: u32::from(*byte) };
            return Ok(bytes.iter().map(letter).collect());
        }
        if depth > DEEPEST {
            return Err(FAULT);
        }
        let parts = look(font, "FDepVector").ok_or(FAULT)?.list().ok_or(FAULT)?.get();
        let part = |at: usize| parts.get(at).and_then(Value::table).ok_or(RANGE);
        let kind = count_of(font, "FMapType").ok_or(FAULT)?;
        let mut out = Vec::new();
        if kind == 9 {
            let map = look(font, "CMap").and_then(|map| look(map.table()?, MAP)?.index()).and_then(|at| self.faces.maps.get(at));
            let (map, font) = (map.ok_or(FAULT)?, part(0)?);
            let own = matrix_of(font).unwrap_or(Matrix::IDENTITY).then(own);
            let mut rest = bytes;
            while !rest.is_empty() {
                let (code, length, number) = map.next(rest);
                out.push(Letter { font: font.clone(), matrix: own, what: What::Number(number), code });
                rest = &rest[length.min(rest.len())..];
            }
            return Ok(out);
        }
        let choice = look(font, "Encoding").and_then(|list| list.row()).ok_or(FAULT)?;
        let mut add = |number: usize, code: u8| -> Done {
            let at = *choice.get(number).ok_or(RANGE)? as usize;
            out.extend(self.letters_of(part(at)?, own, &[code], depth + 1)?);
            Ok(())
        };
        let mark = |name: &str, usual: usize| count_of(font, name).unwrap_or(usual) as u8;
        match kind {
            2 => bytes.chunks_exact(2).try_for_each(|pair| add(pair[0].into(), pair[1]))?,
            4 => bytes.iter().try_for_each(|byte| add((byte >> 7).into(), byte & 127))?,
            5 => bytes
                .chunks_exact(2)
                .try_for_each(|pair| add(usize::from(pair[0]) << 1 | usize::from(pair[1] >> 7), pair[1] & 127))?,
            3 | 7 => {
                let (escape, mut number, mut rest) = (mark("EscChar", 255), 0, bytes.iter());
                while let Some(&byte) = rest.next() {
                    if byte != escape {
                        add(number, byte)?;
                        continue;
                    }
                    number = usize::from(*rest.next().ok_or(RANGE)?);
                    if kind == 7 && number == usize::from(escape) {
                        number = 256 + usize::from(*rest.next().ok_or(RANGE)?);
                    }
                }
            }
            6 => {
                let Some(Value::Text(ranges)) = look(font, "SubsVector") else { return Err(FAULT) };
                let ranges = ranges.get();
                let (size, ranges) = ranges.split_first().ok_or(FAULT)?;
                let size = usize::from(*size) + 1;
                let whole = |part: &[u8]| part.iter().fold(0, |all, byte| all << 8 | usize::from(*byte));
                for part in bytes.chunks_exact(size.min(4)) {
                    let (mut left, mut number) = (whole(part), 0);
                    for range in ranges.chunks_exact(size.min(4)) {
                        // A range of no length stands for a full one.
                        let length = if whole(range) == 0 { 256 } else { whole(range) };
                        if left < length {
                            break;
                        }
                        (left, number) = (left - length, number + 1);
                    }
                    add(number, left as u8)?;
                }
            }
            8 => {
                let (shift_in, shift_out, mut number) = (mark("ShiftIn", 15), mark("ShiftOut", 14), 0);
                for &byte in bytes {
                    match byte {
                        _ if byte == shift_in => number = 0,
                        _ if byte == shift_out => number = 1,
                        _ => add(number, byte)?,
                    }
                }
            }
            _ => return Err(FAULT),
        }
        Ok(out)
    }

    /// The glyph for a letter, with a code in a face of the PDF. None in a font that cannot be read.
    fn glyph(&mut self, letter: &Letter) -> Result<Option<Glyph>, Halt> {
        let table = &letter.font;
        let Some(kind) = kind_of(table) else { return Ok(None) };
        let base = match kind {
            Kind::First | Kind::Drawn => base_of(table),
            Kind::TrueType => Matrix::IDENTITY,
            Kind::Compact | Kind::Named => USUAL,
        };
        let Some(inverse) = base.inverse() else { return Ok(None) };
        let encoded = |code: u8| {
            let name = look(table, "Encoding").and_then(|list| list.list()?.at(code.into())).and_then(|name| name.as_name());
            name.unwrap_or_else(|| ".notdef".into())
        };
        let (mut name, wished) = match &letter.what {
            What::Code(code) => (encoded(*code), Some(u16::from(*code))),
            What::Name(name) => (name.clone(), None),
            What::Number(number) => (format!("n{number}").into(), None),
        };
        if kind == Kind::Drawn
            && let (What::Code(code), ".notdef") = (&letter.what, &*name)
        {
            name = format!("c{code}").into();
        }
        let matrix = inverse.then(letter.matrix);
        // What the program itself says about widths goes before what the font says.
        let told = look(table, "Metrics").and_then(|all| look(all.table()?, &name)).and_then(|told| match told.row() {
            Some(row) if row.len() == 2 => Some(row[1]),
            Some(row) => row.get(2).copied(),
            None => told.number(),
        });
        let told = told.map(|width| linear(letter.matrix, width, 0.0));
        if kind == Kind::Drawn {
            let (width, drawn) = self.drawn(table, base, &name, &letter.what)?;
            let (face, code) = self.placed(table, kind, base, name, wished, width, drawn);
            return Ok(Some(Glyph { face, code, matrix, width: told.unwrap_or(linear(matrix, width / 1000.0, 0.0)) }));
        }
        let Some(loaded) = self.load(table, kind) else { return Ok(None) };
        let of_name = || look(table, "CharStrings").and_then(|all| look(all.table()?, &name)?.index()).unwrap_or(0) as u32;
        let (glyph, width) = match &*loaded {
            Loaded::First(..) => {
                let own = |name: &str| opened(table, name).and_then(|code| told_width(&code));
                let width = own(&name).or_else(|| own(".notdef")).unwrap_or(0.0);
                (0, linear(base, width, 0.0)[0])
            }
            Loaded::TrueType(font, ..) => {
                let glyph = match &letter.what {
                    What::Number(number) => program::glyph_of(table, *number),
                    _ => of_name(),
                };
                (glyph, wide_of(font, glyph))
            }
            Loaded::Compact(font, _) => {
                let glyph = match &letter.what {
                    What::Number(number) if font.is_large => {
                        font.numbers.iter().position(|own| u32::from(*own) == *number).unwrap_or(0) as u32
                    }
                    What::Number(number) => *number,
                    _ => of_name(),
                };
                (glyph, font.width(glyph).unwrap_or(0.0))
            }
            Loaded::Named(font) => (0, self.named_width(table, &name, font.as_deref())),
        };
        let is_wide = kind == Kind::TrueType || matches!(&*loaded, Loaded::Compact(font, _) if font.is_large);
        let wished = if is_wide {
            let own = if kind == Kind::TrueType {
                glyph
            } else if let What::Number(number) = letter.what {
                number
            } else {
                glyph
            };
            Some(own as u16)
        } else {
            wished
        };
        if let (Kind::Compact, What::Number(_), Loaded::Compact(font, _), false) = (kind, &letter.what, &*loaded, is_wide) {
            name = font.name(glyph as usize).unwrap_or(".notdef").into();
        }
        let (face, code) = self.placed(table, kind, base, name, wished, width * 1000.0, None);
        Ok(Some(Glyph { face, code, matrix, width: told.unwrap_or(linear(matrix, width, 0.0)) }))
    }

    fn named_width(&self, table: &Table, name: &str, font: Option<&Font>) -> f64 {
        const GUESS: f64 = 0.55;
        let own = look(table, "FontName").and_then(|name| name.as_name()).unwrap_or_default();
        if let Some((signs, _)) = standard::signs(&own) {
            let code = name.strip_prefix('c').and_then(|code| code.parse::<u32>().ok());
            return signs.iter().find(|sign| Some(sign.0) == code).map_or(0.0, |sign| f64::from(sign.2) / 1000.0);
        }
        let Some(letter) = glyph_letters(name).and_then(|letters| letters.chars().next()) else { return 0.0 };
        let (family, is_bold, is_slanted) = look_of(&own);
        let standard = standard::width(family, is_bold, is_slanted, letter);
        standard.or_else(|| font.and_then(|font| Some(font.width(font.glyph(letter)?)))).unwrap_or(GUESS)
    }

    /// Finds a code for a glyph, the wished one if it is still free in a face of the font.
    #[allow(clippy::too_many_arguments, reason = "all of it makes up one glyph")]
    fn placed(
        &mut self,
        table: &Table,
        kind: Kind,
        base: Matrix,
        name: Rc<str>,
        wished: Option<u16>,
        width: f64,
        drawn: Option<Id>,
    ) -> (usize, u16) {
        let source = source_of(table, kind);
        let is_wide = matches!(kind, Kind::TrueType)
            || matches!(self.faces.loaded.get(&source).map(|loaded| &**loaded), Some(Loaded::Compact(font, _)) if font.is_large);
        for (at, face) in self.faces.all.iter_mut().enumerate().filter(|(_, face)| face.source == source) {
            let code = match wished {
                Some(code) => Some(code).filter(|code| is_wide || face.codes.get(code).is_none_or(|used| used.name == name)),
                None => {
                    let known = face.codes.iter().find(|(_, used)| used.name == name).map(|(code, _)| *code);
                    known.or_else(|| (33..256).find(|code| !face.codes.contains_key(code)))
                }
            };
            if let Some(code) = code {
                face.codes.entry(code).or_insert(Used { name, width, drawn });
                return (at, code);
            }
        }
        let code = wished.unwrap_or(33);
        let id = self.sheet.writer.reserve();
        let codes = BTreeMap::from([(code, Used { name, width, drawn })]);
        self.faces.all.push(Face { source, kind, table: table.clone(), base, id, is_wide, codes });
        (self.faces.all.len() - 1, code)
    }

    /// Runs the part of the program that draws a glyph, once for each.
    fn drawn(&mut self, table: &Table, base: Matrix, name: &Rc<str>, what: &What) -> Result<Drawn, Halt> {
        let number = look(table, NUMBER).and_then(|number| number.index()).unwrap_or(0) as i64;
        let key = (number, name.clone());
        if let Some(drawn) = self.faces.drawn.get(&key) {
            return Ok(*drawn);
        }
        let build = look(table, "BuildGlyph").map(|build| (build, Value::Name(name.clone(), false)));
        let by_code = || {
            let What::Code(code) = what else { return None };
            Some((look(table, "BuildChar")?, Value::Int(i64::from(*code))))
        };
        let (build, given) = build.or_else(by_code).ok_or(Halt::Fault("invalidfont"))?;
        let font = Value::Table(table.clone());
        let caught = self.catch(base.then(Matrix([1000.0, 0.0, 0.0, 1000.0, 0.0, 0.0])), false, |machine| {
            machine.stack.extend([font, given]);
            machine.run(&build)
        });
        let caught = match caught {
            Err(Halt::Fault(_)) => {
                self.sheet.miss("letters that the drawing itself cannot draw are left out");
                self.faces.drawn.insert(key, (0.0, None));
                return Ok((0.0, None));
            }
            other => other?,
        };
        let (wide, area) = caught.glyph.unwrap_or(([0.0; 2], None));
        let head = match area {
            Some(area) => format!("{} 0 {} d1\n", number_of(wide[0]), numbers(&area)),
            None => format!("{} 0 d0\n", number_of(wide[0])),
        };
        let packed = self.sheet.writer.pressed((head + &caught.words).as_bytes());
        let id = self.sheet.writer.stream("/Filter/FlateDecode", &packed).map_err(wrong)?;
        self.faces.drawn.insert(key, (wide[0], Some(id)));
        Ok((wide[0], Some(id)))
    }

    fn set_text(&mut self, letters: &[Letter], spacing: &Spacing, way: Way) -> Result<[f64; 2], Halt> {
        let mut at = if way == Way::Measure { Point { x: 0.0, y: 0.0 } } else { self.state.here()? };
        let start = at;
        let mut put = Vec::new();
        for (index, letter) in letters.iter().enumerate() {
            let glyph = self.glyph(letter)?;
            if glyph.is_none() {
                self.sheet.miss("text in a font that could not be read is left out");
            }
            if let (Some(glyph), true) = (&glyph, way != Way::Measure) {
                let matrix = glyph.matrix.then(self.state.matrix);
                let shift = linear(self.state.matrix, 0.0, 0.0);
                let page = self.state.matrix.apply(at.x, at.y);
                // A font may set its letters beside the point where they are shown.
                let beside = linear(self.state.matrix, glyph.matrix.0[4], glyph.matrix.0[5]);
                let page = Point { x: page.x + beside[0] + shift[0], y: page.y + beside[1] + shift[1] };
                put.push(Put { face: glyph.face, code: glyph.code, matrix, at: page });
                if way == Way::Path {
                    self.add_outline(letter, &put[put.len() - 1]);
                }
            }
            let mut width = glyph.map_or([0.0; 2], |glyph| glyph.width);
            if let Some(own) = &spacing.own {
                width = own.get(index).copied().ok_or(RANGE)?;
            }
            for (side, width) in width.iter_mut().enumerate() {
                *width += spacing.all[side];
                *width += spacing.of_code.filter(|(code, _)| *code == letter.code).map_or(0.0, |(_, more)| more[side]);
            }
            at = Point { x: at.x + width[0], y: at.y + width[1] };
        }
        if way != Way::Measure {
            if way == Way::Show {
                self.write_text(&put);
            }
            let end = self.state.matrix.apply(at.x, at.y);
            self.state.move_to(end);
        }
        Ok([at.x - start.x, at.y - start.y])
    }

    fn add_outline(&mut self, letter: &Letter, put: &Put) {
        let Some(kind) = kind_of(&letter.font).filter(|kind| *kind != Kind::Drawn) else { return };
        let Some(loaded) = self.load(&letter.font, kind) else { return };
        let Some(used) = self.faces.all[put.face].codes.get(&put.code) else { return };
        let number = match &*loaded {
            Loaded::Compact(font, _) if font.is_large => font.numbers.iter().position(|own| *own == put.code).unwrap_or(0) as u32,
            Loaded::Compact(font, _) => (0..font.count()).find(|glyph| font.name(*glyph) == Some(&used.name)).unwrap_or(0) as u32,
            _ => u32::from(put.code),
        };
        let Some(path) = loaded.path(&used.name, number) else { return };
        let [a, b, c, d, ..] = put.matrix.0;
        self.state.add(&pdf::moved(&path, Matrix([a, b, c, d, put.at.x, put.at.y])));
    }

    fn write_text(&mut self, put: &[Put]) {
        /// In thousandths of the text size.
        const SEEN: f64 = 0.05;
        self.sheet.settle(&self.state);
        self.sheet.use_fill(&self.state);
        let mut words = String::new();
        let mut line: Option<(&Put, Matrix, f64)> = None;
        let mut cursor = 0.0;
        for one in put {
            let [a, b, c, d, ..] = one.matrix.0;
            let size = c.hypot(d);
            let Some(inverse) = Matrix([a, b, c, d, 0.0, 0.0]).inverse().filter(|_| size > 0.0) else { continue };
            let face = &self.faces.all[one.face];
            let same = line.filter(|(first, ..)| first.face == one.face && first.matrix.0[..4] == one.matrix.0[..4]);
            let far = same.map(|(first, back, _)| back.apply(one.at.x - first.at.x, one.at.y - first.at.y));
            match far.filter(|far| far.y.abs() * 1000.0 < SEEN) {
                Some(far) => {
                    let gap = cursor - far.x * 1000.0;
                    if gap.abs() > SEEN {
                        words += &format!(">{}<", number_of(gap));
                        cursor = far.x * 1000.0;
                    }
                }
                None => {
                    if line.is_some() {
                        words += ">] TJ\n";
                    }
                    let name = self.sheet.name("Font", face.id);
                    let matrix = Matrix([a / size, b / size, c / size, d / size, one.at.x, one.at.y]);
                    words += &format!("{name} {} Tf {} Tm [<", number(size), pdf::exact(matrix));
                    line = Some((one, inverse, size));
                    cursor = 0.0;
                }
            }
            words += &if face.is_wide { format!("{:04X}", one.code) } else { format!("{:02X}", one.code) };
            cursor += face.codes.get(&one.code).map_or(0.0, |used| rounded(used.width));
        }
        if let Some((first, _, size)) = line {
            let table = &self.faces.all[first.face].table;
            let is_line = count_of(table, "PaintType") == Some(2);
            if is_line {
                let width = look(table, "StrokeWidth").and_then(|width| width.number()).unwrap_or(0.0);
                let width = linear(self.faces.all[first.face].base, width, 0.0)[0] * size;
                let pen = Pen { width, dashes: Rc::new([]), ..self.state.pen.clone() };
                // Letters of lines take their colour from the fill, which in this language is the same one.
                self.sheet.use_line(&self.state, &pen, 1.0);
            }
            let (on, off) = if is_line { ("1 Tr\n", "0 Tr\n") } else { ("", "") };
            self.sheet.put(&format!("BT\n{on}{words}>] TJ\n{off}ET\n"));
        }
    }

    fn show(&mut self, bytes: &[u8], spacing: &Spacing, way: Way) -> Result<[f64; 2], Halt> {
        let font = self.state.font.clone().ok_or(Halt::Fault("invalidfont"))?;
        let letters = self.letters_of(&font, Matrix::IDENTITY, bytes, 0)?;
        self.set_text(&letters, spacing, way)
    }

    fn show_each(&mut self, sides: fn(&[f64], usize) -> [f64; 2], step: usize) -> Done {
        let (own, text) = (self.pop()?, self.pop_text()?);
        let own = own.row().ok_or(TYPE)?;
        let own = (0..own.len() / step).map(|at| sides(&own, at * step)).collect();
        self.show(&text.get(), &Spacing { own: Some(own), ..Spacing::default() }, Way::Show).map(|_| ())
    }

    fn show_glyph(&mut self) -> Done {
        let what = self.pop()?;
        let font = self.state.font.clone().ok_or(Halt::Fault("invalidfont"))?;
        let what = match what {
            Value::Int(number) => What::Number(number as u32),
            other => What::Name(other.as_name().ok_or(TYPE)?),
        };
        let letter = Letter { matrix: matrix_of(&font).unwrap_or(USUAL), font, what, code: 0 };
        self.set_text(&[letter], &Spacing::default(), Way::Show).map(|_| ())
    }

    /// Something of the program runs between each two letters.
    fn show_between(&mut self) -> Done {
        let (text, what) = (self.pop_text()?.get(), self.pop()?);
        for (at, byte) in text.iter().enumerate() {
            self.show(&[*byte], &Spacing::default(), Way::Show)?;
            if let Some(next) = text.get(at + 1) {
                self.stack.extend([Value::Int((*byte).into()), Value::Int((*next).into())]);
                self.run(&what)?;
            }
        }
        Ok(())
    }

    fn tell_each(&mut self) -> Done {
        let (text, what) = (self.pop_text()?.get(), self.pop()?);
        let font = self.state.font.clone().ok_or(Halt::Fault("invalidfont"))?;
        for letter in self.letters_of(&font, Matrix::IDENTITY, &text, 0)? {
            let [x, y] = self.set_text(std::slice::from_ref(&letter), &Spacing::default(), Way::Measure)?;
            self.stack.extend([Value::Int(letter.code.into()), Value::Real(x), Value::Real(y)]);
            let whole = self.state.font.replace(letter.font.clone());
            let done = self.run(&what);
            self.state.font = whole;
            done?;
        }
        Ok(())
    }

    fn tell_box(&mut self, wide: [f64; 2], sides: [f64; 4]) {
        let matrix = self.state.matrix;
        let corners = [(0, 1), (2, 1), (0, 3), (2, 3)].map(|(x, y)| matrix.apply(sides[x], sides[y]));
        let least = |of: fn(&Point) -> f64| corners.iter().map(of).fold(f64::INFINITY, f64::min);
        let most = |of: fn(&Point) -> f64| corners.iter().map(of).fold(f64::NEG_INFINITY, f64::max);
        let area = [least(|p| p.x), least(|p| p.y), most(|p| p.x), most(|p| p.y)];
        self.sheet.tell_glyph(linear(matrix, wide[0], wide[1]), Some(area));
        self.state.is_masked = true;
    }

    /// A font whose glyphs stand in Adobe's compact format behind the word.
    fn take_compact(&mut self) -> Done {
        const MOST: usize = 1 << 28;
        let length = self.pop_index()?.min(MOST);
        self.pop()?;
        let file = self.files.last().cloned().ok_or(EMPTY)?;
        let data = file.borrow_mut().take(length);
        let name = program::compact_name(&data).ok_or(Halt::Fault("invalidfont"))?;
        let font = Cff::read(data.clone()).ok_or(Halt::Fault("invalidfont"))?;
        let table = self.table();
        set(&table, "FontName", Value::Name(letters(name.as_bytes()), false));
        set(&table, "FontMatrix", Value::numbers(&USUAL.0));
        set(&table, "PaintType", Value::Int(0));
        set(&table, COMPACT, Value::Text(Text::new(data)));
        if font.is_large {
            set(&table, "FontType", Value::Int(9));
            set(&table, "CIDFontType", Value::Int(0));
            self.kept.insert(("CIDFont".into(), Value::name(&name).key()), Value::Table(table.clone()));
        } else {
            let glyphs = self.table();
            for glyph in 0..font.count() {
                let name = font.name(glyph).map_or_else(|| format!("g{glyph}"), str::to_owned);
                set(&glyphs, &name, Value::Int(glyph as i64));
            }
            let coded = |code: u8| font.glyph_of_code(code).and_then(|glyph| font.name(glyph as usize)).unwrap_or(".notdef");
            let encoding = (0..=255).map(|code| Value::name(coded(code))).collect();
            set(&table, "FontType", Value::Int(2));
            set(&table, "CharStrings", Value::Table(glyphs));
            set(&table, "Encoding", Value::List(List::new(encoding, false)));
        }
        self.stack.extend([Value::name(&name), Value::Table(table)]);
        self.define_font()?;
        self.pop().map(|_| ())
    }

    fn compose(&mut self) -> Done {
        let (parts, map, name) = (self.pop()?, self.pop()?, self.pop()?);
        let map = match map {
            Value::Table(_) => map,
            name => self.kept.get(&("CMap".into(), name.key())).cloned().ok_or(Halt::Fault("undefinedresource"))?,
        };
        let mut fonts = Vec::new();
        for part in parts.list().ok_or(TYPE)?.get() {
            fonts.push(match part {
                Value::Table(_) => part,
                name => match self.kept.get(&("CIDFont".into(), name.key())) {
                    Some(font) => font.clone(),
                    None => self.font_of(&name)?,
                },
            });
        }
        let table = self.table();
        set(&table, "FontType", Value::Int(0));
        set(&table, "FMapType", Value::Int(9));
        set(&table, "FontMatrix", Value::numbers(&Matrix::IDENTITY.0));
        set(&table, "FontName", name.clone());
        set(&table, "Encoding", Value::List(List::new((0..fonts.len() as i64).map(Value::Int).collect(), false)));
        set(&table, "FDepVector", Value::List(List::new(fonts, false)));
        set(&table, "CMap", map);
        self.stack.extend([name, Value::Table(table)]);
        self.define_font()
    }

    /// What some programs take from the printer for their fonts.
    pub fn prepare_fonts(&mut self) {
        let mut names: Vec<_> = (0..=255).map(|code| Value::name(standard_name(code).unwrap_or(".notdef"))).collect();
        let system = self.dicts[0].clone();
        set(&system, "StandardEncoding", Value::List(List::new(names.clone(), false)));
        names[45] = Value::name("minus");
        names[127..].fill(Value::name(".notdef"));
        for (code, name) in (144..).zip(LATIN.split(' ')) {
            names[code] = Value::name(name);
        }
        set(&system, "ISOLatin1Encoding", Value::List(List::new(names, false)));
        for (kind, words) in [("FontSetInit", COMPACT_WORDS), ("CIDInit", MAP_WORDS)] {
            let table = self.table();
            for (name, act) in words {
                set(&table, name, Value::Word(self.words.len()));
                self.words.push((name, *act));
            }
            self.kept.insert(("ProcSet".into(), Key::Name(kind.into())), Value::Table(table));
        }
        let every = Map { ranges: vec![(2, 0, 0xFFFF, 0)], spaces: vec![(2, 0, 0xFFFF)] };
        self.faces.maps.push(every);
        for name in ["Identity-H", "Identity-V"] {
            let table = self.table();
            set(&table, "CMapName", Value::name(name));
            set(&table, MAP, Value::Int(0));
            self.kept.insert(("CMap".into(), Key::Name(name.into())), Value::Table(table));
        }
    }

    /// Writes all fonts that were used.
    pub fn finish_fonts(&mut self) -> Done {
        for face in std::mem::take(&mut self.faces.all) {
            let words = self.face_words(&face)?;
            self.sheet.writer.fill(face.id, words).map_err(wrong)?;
        }
        Ok(())
    }

    fn face_words(&mut self, face: &Face) -> Result<String, Halt> {
        let own = look(&face.table, "FontName").and_then(|name| name.as_name()).filter(|name| !name.is_empty());
        let name = name_words(&own.unwrap_or_else(|| format!("Font{}", face.id).into()));
        let (first, last) = (face.codes.keys().next().copied().unwrap_or(0), face.codes.keys().last().copied().unwrap_or(0));
        let widths = || {
            let width = |code| number(face.codes.get(&code).map_or(0.0, |used| rounded(used.width)));
            let widths: Vec<_> = (first..=last).map(width).collect();
            format!("/FirstChar {first}/LastChar {last}/Widths[{}]", widths.join(" "))
        };
        let names = || {
            let names = face.codes.iter().map(|(code, used)| format!("{code}{} ", name_words(&used.name)));
            format!("/Encoding<</Type/Encoding/Differences[{}]>>", names.collect::<String>())
        };
        if face.kind == Kind::Drawn {
            let glyphs = face.codes.values().filter_map(|used| Some(format!("{} {} 0 R", name_words(&used.name), used.drawn?)));
            return Ok(format!(
                "<</Type/Font/Subtype/Type3/Name{name}/FontBBox[0 0 0 0]/FontMatrix[.001 0 0 .001 0 0]/CharProcs<<{}>>{}{}\
                 /Resources {} 0 R>>",
                glyphs.collect::<String>(),
                names(),
                widths(),
                self.sheet.resources
            ));
        }
        let mut program = String::new();
        let mut flags = 4;
        match (face.kind, self.load(&face.table, face.kind).as_deref()) {
            (Kind::First, _) => {
                if let Some((data, lengths)) = program::first(&face.table, face.base) {
                    let [one, two, three] = lengths;
                    let entries = format!("/Length1 {one}/Length2 {two}/Length3 {three}/Filter/FlateDecode");
                    program = format!("/FontFile {} 0 R", self.packed(entries, &data)?);
                }
            }
            (_, Some(Loaded::TrueType(_, data, _))) => {
                program = format!("/FontFile2 {} 0 R", self.packed(format!("/Length1 {}/Filter/FlateDecode", data.len()), data)?);
            }
            (_, Some(Loaded::Compact(font, data))) => {
                let kind = if font.is_large { "CIDFontType0C" } else { "Type1C" };
                program = format!("/FontFile3 {} 0 R", self.packed(format!("/Subtype/{kind}/Filter/FlateDecode"), data)?);
            }
            _ if own_signs(&face.table).is_some() => {}
            _ => flags = 32,
        }
        let area = look(&face.table, "FontBBox").and_then(|area| area.row()).filter(|area| area.len() == 4);
        let area: Vec<f64> = match area {
            Some(area) => area.iter().map(|side| side * face.base.0[0] * 1000.0).collect(),
            None => vec![-200.0, -250.0, 1200.0, 950.0],
        };
        let descriptor = format!(
            "<</Type/FontDescriptor/FontName{name}/Flags {flags}/FontBBox[{}]/ItalicAngle 0/Ascent {}/Descent {}/CapHeight 700\
             /StemV 80{program}>>",
            numbers(&area),
            number(area[3]),
            number(area[1])
        );
        if !face.is_wide {
            // A font that every reader has is told by its name alone.
            let descriptor = self.sheet.writer.object(descriptor).map_err(wrong)?;
            let names = match own_signs(&face.table) {
                Some(signs) => {
                    let letter = |code: &u16| signs.iter().find(|sign| sign.0 == u32::from(*code)).map(|sign| sign.1.to_string());
                    let known: Vec<_> = face.codes.keys().filter_map(|code| Some((*code, letter(code)?))).collect();
                    self.told_letters(&known, 2)?
                }
                None => names(),
            };
            return Ok(format!("<</Type/Font/Subtype/Type1/BaseFont{name}{names}{}/FontDescriptor {descriptor} 0 R>>", widths()));
        }
        let descriptor = self.sheet.writer.object(descriptor).map_err(wrong)?;
        let kind = if face.kind == Kind::TrueType { "CIDFontType2/CIDToGIDMap/Identity" } else { "CIDFontType0" };
        let each: String = face.codes.iter().map(|(code, used)| format!("{code}[{}]", number(rounded(used.width)))).collect();
        let inner = format!(
            "<</Type/Font/Subtype/{kind}/BaseFont{name}/CIDSystemInfo<</Registry(Adobe)/Ordering(Identity)/Supplement 0>>\
             /FontDescriptor {descriptor} 0 R/DW 1000/W[{each}]>>"
        );
        let inner = self.sheet.writer.object(inner).map_err(wrong)?;
        let known: Vec<_> = face.codes.iter().filter_map(|(code, used)| Some((*code, glyph_letters(&used.name)?))).collect();
        let said = self.told_letters(&known, 4)?;
        Ok(format!("<</Type/Font/Subtype/Type0/BaseFont{name}/Encoding/Identity-H/DescendantFonts[{inner} 0 R]{said}>>"))
    }

    /// Tells which letters the codes of a face stand for. `digits`: of a code.
    fn told_letters(&mut self, known: &[(u16, String)], digits: usize) -> Result<String, Halt> {
        if known.is_empty() {
            return Ok(String::new());
        }
        let mut words = format!(
            "/CIDInit/ProcSet findresource begin 12 dict begin begincmap/CMapName/Letters def/CMapType 2 def\n\
             1 begincodespacerange<{0:01$X}><{2:X}>endcodespacerange\n",
            0,
            digits,
            (1_u32 << (4 * digits)) - 1
        );
        for part in known.chunks(100) {
            words += &format!("{} beginbfchar\n", part.len());
            for (code, letters) in part {
                let letters: String = letters.encode_utf16().map(|unit| format!("{unit:04X}")).collect();
                words += &format!("<{code:0digits$X}><{letters}>\n");
            }
            words += "endbfchar\n";
        }
        words += "endcmap CMapName currentdict/CMap defineresource pop end end\n";
        Ok(format!("/ToUnicode {} 0 R", self.packed("/Filter/FlateDecode".to_owned(), words.as_bytes())?))
    }

    fn packed(&mut self, entries: String, data: &[u8]) -> Result<Id, Halt> {
        let packed = self.sheet.writer.pressed(data);
        self.sheet.writer.stream(entries, &packed).map_err(wrong)
    }

    /// The numbers between two words of a map, three or two for each entry.
    fn map_part(&mut self, count: usize) -> Result<Vec<(usize, u32, u32, u32)>, Halt> {
        let items = self.take_to_mark()?;
        let code = |value: &Value| {
            let Value::Text(text) = value else { return Err(TYPE) };
            let bytes = text.get();
            Ok((bytes.len(), bytes.iter().fold(0_u32, |all, byte| all << 8 | u32::from(*byte))))
        };
        let entry = |part: &[Value]| {
            let ((length, first), (_, last)) = (code(&part[0])?, code(&part[usize::from(count == 3 || part.len() == 2)])?);
            Ok((length, first, last, part[count - 1].index().unwrap_or(0) as u32))
        };
        items.chunks_exact(count).map(entry).collect()
    }
}

impl Map {
    /// The first code of some bytes: itself, how many bytes it takes, and the number of its glyph.
    fn next(&self, bytes: &[u8]) -> (u32, usize, u32) {
        let mut code = 0;
        for (at, byte) in bytes.iter().take(4).enumerate() {
            code = code << 8 | u32::from(*byte);
            let length = at + 1;
            if self.spaces.iter().any(|(own, first, last)| *own == length && (*first..=*last).contains(&code)) {
                let range =
                    self.ranges.iter().rev().find(|(own, first, last, _)| *own == length && (*first..=*last).contains(&code));
                return (code, length, range.map_or(0, |(_, first, _, number)| number + code - first));
            }
        }
        (code, self.spaces.iter().map(|(length, ..)| *length).min().unwrap_or(1), 0)
    }
}

fn own_signs(table: &Table) -> Option<&'static [standard::Sign]> {
    let name = look(table, "FontName").and_then(|name| name.as_name()).unwrap_or_default();
    look(table, NAMED)?;
    standard::signs(&name).map(|(signs, _)| signs)
}

/// As a width comes back out of the PDF.
fn rounded(width: f64) -> f64 {
    (width * 1e3).round() / 1e3
}

fn number_of(value: f64) -> String {
    number(rounded(value))
}

/// The upper part of the second encoding that every printer knows, from 144 on.
const LATIN: &str = "dotlessi grave acute circumflex tilde macron breve dotaccent dieresis .notdef ring cedilla .notdef \
hungarumlaut ogonek caron space exclamdown cent sterling currency yen brokenbar section dieresis copyright ordfeminine \
guillemotleft logicalnot hyphen registered macron degree plusminus twosuperior threesuperior acute mu paragraph periodcentered \
cedilla onesuperior ordmasculine guillemotright onequarter onehalf threequarters questiondown Agrave Aacute Acircumflex Atilde \
Adieresis Aring AE Ccedilla Egrave Eacute Ecircumflex Edieresis Igrave Iacute Icircumflex Idieresis Eth Ntilde Ograve Oacute \
Ocircumflex Otilde Odieresis multiply Oslash Ugrave Uacute Ucircumflex Udieresis Yacute Thorn germandbls agrave aacute \
acircumflex atilde adieresis aring ae ccedilla egrave eacute ecircumflex edieresis igrave iacute icircumflex idieresis eth \
ntilde ograve oacute ocircumflex otilde odieresis divide oslash ugrave uacute ucircumflex udieresis yacute thorn ydieresis";

const COMPACT_WORDS: &[(&str, Act)] = &[("StartData", Machine::take_compact)];

fn begin_part(machine: &mut Machine) -> Done {
    machine.pop_index()?;
    machine.push(Value::Mark);
    Ok(())
}

const MAP_WORDS: &[(&str, Act)] = &[
    ("begincmap", |m| {
        m.faces.map = Map::default();
        Ok(())
    }),
    ("endcmap", |m| {
        let map = std::mem::take(&mut m.faces.map);
        m.faces.maps.push(map);
        let table = m.dicts.last().expect("three always stay").clone();
        set(&table, MAP, Value::Int(m.faces.maps.len() as i64 - 1));
        Ok(())
    }),
    ("usecmap", |m| {
        let name = m.pop()?;
        let map = m.kept.get(&("CMap".into(), name.key())).and_then(|map| look(map.table()?, MAP)?.index());
        m.faces.map = map.and_then(|at| m.faces.maps.get(at)).ok_or(Halt::Fault("undefinedresource"))?.clone();
        Ok(())
    }),
    ("usefont", |m| m.pop().map(|_| ())),
    ("begincodespacerange", begin_part),
    ("endcodespacerange", |m| {
        let parts = m.map_part(2)?;
        m.faces.map.spaces.extend(parts.into_iter().map(|(length, first, last, _)| (length, first, last)));
        Ok(())
    }),
    ("begincidrange", begin_part),
    ("endcidrange", |m| {
        let parts = m.map_part(3)?;
        m.faces.map.ranges.extend(parts);
        Ok(())
    }),
    ("begincidchar", begin_part),
    ("endcidchar", |m| {
        let items = m.take_to_mark()?;
        for pair in items.chunks_exact(2) {
            let Value::Text(code) = &pair[0] else { return Err(TYPE) };
            let code = code.get();
            let whole = code.iter().fold(0_u32, |all, byte| all << 8 | u32::from(*byte));
            m.faces.map.ranges.push((code.len(), whole, whole, pair[1].index().ok_or(TYPE)? as u32));
        }
        Ok(())
    }),
    ("beginnotdefrange", begin_part),
    ("endnotdefrange", |m| m.take_to_mark().map(|_| ())),
    ("beginnotdefchar", begin_part),
    ("endnotdefchar", |m| m.take_to_mark().map(|_| ())),
    ("beginbfrange", begin_part),
    ("endbfrange", |m| m.take_to_mark().map(|_| ())),
    ("beginbfchar", begin_part),
    ("endbfchar", |m| m.take_to_mark().map(|_| ())),
];

pub const WORDS: &[(&str, Act)] = &[
    ("findfont", |m| {
        let key = m.pop()?;
        let font = m.font_of(&key)?;
        m.push(font);
        Ok(())
    }),
    ("definefont", Machine::define_font),
    ("undefinefont", |m| {
        let key = m.pop()?.key();
        m.fonts.borrow_mut().remove(&key);
        Ok(())
    }),
    ("composefont", Machine::compose),
    ("scalefont", |m| {
        let (size, font) = (m.pop_number()?, m.pop_table()?);
        let font = m.sized(&font, Matrix([size, 0.0, 0.0, size, 0.0, 0.0]))?;
        m.push(Value::Table(font));
        Ok(())
    }),
    ("makefont", |m| {
        let (matrix, font) = (m.pop_matrix()?, m.pop_table()?);
        let font = m.sized(&font, matrix)?;
        m.push(Value::Table(font));
        Ok(())
    }),
    ("setfont", |m| {
        m.state.font = Some(m.pop_table()?);
        Ok(())
    }),
    ("selectfont", |m| {
        let size = m.pop()?;
        let matrix = match size.number() {
            Some(size) => Matrix([size, 0.0, 0.0, size, 0.0, 0.0]),
            None => super::paint::as_matrix(&size)?,
        };
        let key = m.pop()?;
        let font = m.font_of(&key)?;
        let font = m.sized(font.table().ok_or(TYPE)?, matrix)?;
        m.state.font = Some(font);
        Ok(())
    }),
    ("currentfont", |m| {
        let font = match m.state.font.clone() {
            Some(font) => Value::Table(font),
            None => m.font_of(&Value::name("Courier"))?,
        };
        m.push(font);
        Ok(())
    }),
    ("rootfont", |m| {
        let font = m.state.font.clone().ok_or(Halt::Fault("invalidfont"))?;
        m.push(Value::Table(font));
        Ok(())
    }),
    ("show", |m| {
        let text = m.pop_text()?.get();
        m.show(&text, &Spacing::default(), Way::Show).map(|_| ())
    }),
    ("ashow", |m| {
        let text = m.pop_text()?.get();
        let all = m.pop_numbers()?;
        m.show(&text, &Spacing { all, ..Spacing::default() }, Way::Show).map(|_| ())
    }),
    ("widthshow", |m| {
        let text = m.pop_text()?.get();
        let [x, y, code] = m.pop_numbers()?;
        m.show(&text, &Spacing { of_code: Some((code as u32, [x, y])), ..Spacing::default() }, Way::Show).map(|_| ())
    }),
    ("awidthshow", |m| {
        let text = m.pop_text()?.get();
        let [x, y, code, wide, high] = m.pop_numbers()?;
        let spacing = Spacing { all: [wide, high], of_code: Some((code as u32, [x, y])), own: None };
        m.show(&text, &spacing, Way::Show).map(|_| ())
    }),
    ("xshow", |m| m.show_each(|own, at| [own[at], 0.0], 1)),
    ("yshow", |m| m.show_each(|own, at| [0.0, own[at]], 1)),
    ("xyshow", |m| m.show_each(|own, at| [own[at], own[at + 1]], 2)),
    ("glyphshow", Machine::show_glyph),
    ("kshow", Machine::show_between),
    ("cshow", Machine::tell_each),
    ("stringwidth", |m| {
        let text = m.pop_text()?.get();
        let wide = m.show(&text, &Spacing::default(), Way::Measure)?;
        m.stack.extend(wide.map(Value::Real));
        Ok(())
    }),
    ("charpath", |m| {
        m.pop_flag()?;
        let text = m.pop_text()?.get();
        m.show(&text, &Spacing::default(), Way::Path).map(|_| ())
    }),
    ("setcharwidth", |m| {
        let [x, y] = m.pop_numbers()?;
        let matrix = m.state.matrix;
        m.sheet.tell_glyph(linear(matrix, x, y), None);
        Ok(())
    }),
    ("setcachedevice", |m| {
        let [x, y, left, bottom, right, top] = m.pop_numbers()?;
        m.tell_box([x, y], [left, bottom, right, top]);
        Ok(())
    }),
    ("setcachedevice2", |m| {
        let [x, y, left, bottom, right, top, ..] = m.pop_numbers::<10>()?;
        m.tell_box([x, y], [left, bottom, right, top]);
        Ok(())
    }),
];
