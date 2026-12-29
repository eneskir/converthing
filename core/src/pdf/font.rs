//! What the codes of a page's text mean: letters, widths, and the font to ask for.

use std::collections::HashMap;
use std::rc::Rc;

use crate::matrix::Matrix;
use crate::pdf::file::File;
use crate::pdf::object::{Dict, Object, Parser, Stream, Token};
use crate::pdf::outline::{Code, Outlines, standard_letter};
use crate::pdf::standard;
use crate::vector::{Segment, Typeface};

pub struct Font {
    pub face: Typeface,
    /// Reach above and below the baseline, in parts of the text size.
    pub ascent: f64,
    pub descent: f64,
    two_bytes: bool,
    letters: HashMap<u32, String>,
    encoding: Encoding,
    outlines: Option<Outlines>,
    /// In parts of the text size.
    widths: HashMap<u32, f64>,
    default_width: f64,
    /// The width of a space, when the file tells it.
    pub space: Option<f64>,
    /// Whether its text runs down the page.
    pub is_vertical: bool,
    falls: HashMap<u32, Fall>,
    /// The step and the height of the place for the other letters.
    usual_fall: (f64, f64),
    /// Whether its codes are letters by themselves.
    has_plain_codes: bool,
    pub drawn: Option<Drawn>,
    /// Whether all its letters are as wide as each other.
    pub is_even: bool,
    pub leans: bool,
}

/// Letters that are pieces of page content.
pub struct Drawn {
    pub letters: HashMap<u32, Rc<Stream>>,
    /// From their units to those of the text.
    pub matrix: Matrix,
    pub resources: Dict,
}

/// What the page says about the codes of a one-byte font, apart from the list of letters for searching.
#[derive(Default)]
struct Encoding {
    letters: HashMap<u32, String>,
    names: HashMap<u32, String>,
    has_base: bool,
}

pub struct Glyph {
    pub code: u32,
    /// Empty when the file does not say which letter it is.
    pub letters: String,
    pub width: f64,
    /// Word spacing applies to the one-byte code 32 only.
    pub is_space: bool,
}

/// How a letter of a line that runs down hangs, in parts of the text size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fall {
    /// To the next letter; below zero is down.
    pub step: f64,
    /// Where the line passes, from the start of the letter's baseline.
    pub x: f64,
    pub y: f64,
}

impl Font {
    pub fn read(file: &File, dict: &Dict) -> Self {
        let inner = file.entry(dict, "DescendantFonts");
        let composite = inner.array().and_then(|fonts| fonts.first()).map(|font| file.dict(Some(font)));
        let two_bytes = composite.is_some();
        let source = composite.as_ref().unwrap_or(dict);
        let descriptor = file.dict(source.get("FontDescriptor"));
        let number = |dict: &Dict, key: &str| file.entry(dict, key).number();

        let encoding = if two_bytes { Encoding::default() } else { simple_letters(file, dict, &descriptor) };
        let mut letters = encoding.letters.clone();
        if let Object::Stream(stream) = file.entry(dict, "ToUnicode")
            && let Ok(map) = file.unpack_stream(&stream)
        {
            letters.extend(unicode_map(&map));
        }
        let (mut widths, default_width): (HashMap<u32, f64>, f64) = if two_bytes {
            (composite_widths(file, source), number(source, "DW").unwrap_or(1000.0) / 1000.0)
        } else {
            let first = number(dict, "FirstChar").unwrap_or(0.0) as u32;
            let widths = dict.get("Widths").map(|widths| file.numbers(widths)).unwrap_or_default();
            // Glyph units are thousandths, except in fonts drawn by page content, which bring their own scale.
            let scale = dict.get("FontMatrix").and_then(|matrix| file.numbers(matrix).first().copied()).unwrap_or(0.001);
            let widths = (first..).zip(widths).map(|(code, width)| (code, width * scale)).collect();
            // About the average of Helvetica.
            const GUESS: f64 = 0.55;
            (widths, number(&descriptor, "MissingWidth").map_or(GUESS, |width| width / 1000.0))
        };
        let mut face = typeface(file, source, &descriptor);
        if !two_bytes && dict.get("Widths").is_none() {
            if let Some((signs, family)) = standard::signs(&face.family) {
                widths = signs.iter().map(|&(code, _, width)| (code, f64::from(width) / 1000.0)).collect();
                letters.extend(signs.iter().map(|&(code, letter, _)| (code, letter.to_string())));
                family.clone_into(&mut face.family);
            } else {
                let width =
                    |letter: &String| standard::width(&face.family, face.weight > 500, face.italic, letter.chars().next()?);
                widths = encoding.letters.iter().filter_map(|(code, letter)| Some((*code, width(letter)?))).collect();
            }
        }
        let drawn = (file.entry(dict, "Subtype").name() == Some("Type3")).then(|| {
            let all = file.dict(dict.get("CharProcs"));
            let letter = |(code, name): (&u32, &String)| match file.entry(&all, name) {
                Object::Stream(letter) => Some((*code, letter)),
                _ => None,
            };
            let matrix = dict.get("FontMatrix").and_then(|matrix| file.numbers(matrix).try_into().ok());
            Drawn {
                letters: encoding.names.iter().filter_map(letter).collect(),
                matrix: Matrix(matrix.unwrap_or([0.001, 0.0, 0.0, 0.001, 0.0, 0.0])),
                resources: file.dict(dict.get("Resources")),
            }
        });
        let map = file.entry(dict, "Encoding");
        let runs_down = |map: &Dict| file.entry(map, "WMode").number() == Some(1.0);
        let is_vertical = two_bytes && (map.name().is_some_and(|name| name.ends_with("-V")) || map.dict().is_some_and(runs_down));
        // Adobe's lists of codes named after Unicode; the others need tables that are not here.
        let has_plain_codes = map.name().is_some_and(|name| {
            name.starts_with("Uni") && (name.contains("UCS2") || name.contains("UTF16")) && !name.contains("HW")
        });
        let usual_fall = match file.numbers(&file.entry(source, "DW2"))[..] {
            [height, step] => (height / 1000.0, step / 1000.0),
            _ => (0.88, -1.0),
        };
        let reach = |key: &str, usual: f64| match number(&descriptor, key) {
            Some(value) if value != 0.0 && value.abs() < 3000.0 => value.abs() / 1000.0,
            _ => usual,
        };
        let spaces = letters.iter().filter(|(_, letter)| *letter == " ").filter_map(|(code, _)| widths.get(code));
        let space = spaces.copied().filter(|width| *width > 0.0).reduce(f64::max);
        Self {
            face,
            ascent: reach("Ascent", 0.75),
            descent: reach("Descent", 0.25),
            two_bytes,
            letters,
            encoding,
            outlines: Outlines::read(file, &descriptor, composite.as_ref().map(|inner| (dict, inner))),
            widths,
            default_width,
            space,
            is_vertical,
            falls: if is_vertical { falls(file, source) } else { HashMap::new() },
            usual_fall,
            has_plain_codes,
            drawn,
            is_even: number(&descriptor, "Flags").unwrap_or(0.0) as u32 & 1 != 0,
            leans: number(&descriptor, "ItalicAngle").is_some_and(|angle| angle != 0.0),
        }
    }

    pub fn glyphs(&self, text: &[u8]) -> Vec<Glyph> {
        let codes = text.chunks(if self.two_bytes { 2 } else { 1 });
        let glyph = |code: &[u8]| {
            let number = code.iter().fold(0, |value, byte| value << 8 | u32::from(*byte));
            Glyph {
                code: number,
                letters: self.letters.get(&number).cloned().or_else(|| self.plain_letter(number)).unwrap_or_default(),
                width: self.widths.get(&self.glyph_number(number)).copied().unwrap_or(self.default_width),
                is_space: code == [32],
            }
        };
        codes.map(glyph).collect()
    }

    fn plain_letter(&self, code: u32) -> Option<String> {
        char::from_u32(code).filter(|letter| self.has_plain_codes && !letter.is_control()).map(String::from)
    }

    /// Widths go by the numbers of Adobe's collections, all of which begin with the letters of ASCII.
    fn glyph_number(&self, code: u32) -> u32 {
        if self.has_plain_codes && (0x20..0x7f).contains(&code) { code - 0x1f } else { code }
    }

    pub fn fall(&self, glyph: &Glyph) -> Fall {
        let (y, step) = self.usual_fall;
        self.falls.get(&self.glyph_number(glyph.code)).copied().unwrap_or(Fall { step, x: glyph.width / 2.0, y })
    }

    /// In parts of the text size. `None` when the file does not bring the glyph along.
    pub fn outline(&self, code: u32) -> Option<Vec<Segment>> {
        let Encoding { letters, names, has_base } = &self.encoding;
        let name = names.get(&code).map(String::as_str);
        let letters = letters.get(&code).map(String::as_str);
        self.outlines.as_ref()?.path(&Code { number: code, name, letters, is_encoded: *has_base || name.is_some() })
    }
}

/// Family, weight and slant: from the font's description, else from its PostScript name.
fn typeface(file: &File, font: &Dict, descriptor: &Dict) -> Typeface {
    let name = [file.entry(descriptor, "FontName"), file.entry(font, "BaseFont")];
    let name = name.iter().find_map(Object::name).unwrap_or("Arial");
    // Six capitals and a plus mark a font of which only the used letters are in the file.
    let name = match name.split_once('+') {
        Some((mark, name)) if mark.len() == 6 => name,
        _ => name,
    };
    let (family, style) = name.split_once(['-', ',']).unwrap_or_else(|| style_words(name));
    let mut face = named_style(style);
    face.family = match file.entry(descriptor, "FontFamily").string() {
        Some(family) if !family.is_empty() => text_string(family),
        _ => spaced(family.strip_suffix("PSMT").or(family.strip_suffix("MT")).unwrap_or(family)),
    };
    if let Some(weight) = file.entry(descriptor, "FontWeight").number().filter(|_| style.is_empty()) {
        face.weight = ((weight / 100.0).round() * 100.0).clamp(100.0, 900.0) as u16;
    }
    const ITALIC: u32 = 1 << 6;
    let flags = file.entry(descriptor, "Flags").number().unwrap_or(0.0) as u32;
    face.italic |= flags & ITALIC != 0;
    face
}

/// Splits a full name such as `Arial Bold Italic`. Words such as `Black` stay, as `Arial Black` is a family of its own.
fn style_words(name: &str) -> (&str, &str) {
    let mut family = name;
    while let Some((before, last)) = family.rsplit_once(' ')
        && ["regular", "bold", "italic", "oblique"].contains(&last.to_lowercase().as_str())
    {
        family = before;
    }
    (family, name[family.len()..].trim_start())
}

/// The weight and slant in the style part of a PostScript name such as `SemiBoldItalic`.
fn named_style(style: &str) -> Typeface {
    const WEIGHTS: [(&str, u16); 16] = [
        ("thin", 100),
        ("hairline", 100),
        ("extralight", 200),
        ("ultralight", 200),
        ("light", 300),
        ("medium", 500),
        ("semibold", 600),
        ("demibold", 600),
        ("demi", 600),
        ("extrabold", 800),
        ("ultrabold", 800),
        ("extrablack", 900),
        ("black", 900),
        ("heavy", 900),
        ("bold", 700),
        ("bd", 700),
    ];
    let style = style.to_lowercase();
    let weight = WEIGHTS.iter().find(|(name, _)| style.contains(name)).map_or(400, |(_, weight)| *weight);
    let italic = ["italic", "oblique"].iter().any(|word| style.contains(word)) || style.ends_with("it");
    Typeface { family: String::new(), weight, italic }
}

/// `TimesNewRoman` as `Times New Roman`, the way font menus list it.
fn spaced(name: &str) -> String {
    let letters: Vec<_> = name.chars().collect();
    let mut out = String::new();
    for (at, letter) in letters.iter().enumerate() {
        let starts_word = at > 0 && letter.is_uppercase() && letters[at - 1].is_lowercase();
        if starts_word {
            out.push(' ');
        }
        out.push(*letter);
    }
    out
}

/// Text outside page content is UTF-16 with a mark in front, or close to Latin-1.
pub fn text_string(bytes: &[u8]) -> String {
    match bytes {
        [0xfe, 0xff, wide @ ..] => utf16(wide),
        [0xef, 0xbb, 0xbf, text @ ..] => String::from_utf8_lossy(text).into_owned(),
        _ => bytes.iter().map(|byte| char::from(*byte)).collect(),
    }
}

fn utf16(bytes: &[u8]) -> String {
    let units = bytes.chunks_exact(2).map(|pair| u16::from_be_bytes([pair[0], pair[1]]));
    char::decode_utf16(units).filter_map(|letter| letter.ok()).collect()
}

fn simple_letters(file: &File, font: &Dict, descriptor: &Dict) -> Encoding {
    const SYMBOLIC: u32 = 1 << 2;
    let encoding = file.entry(font, "Encoding");
    let base = encoding.name().map(str::to_owned).or_else(|| {
        let dict = encoding.dict()?;
        file.entry(dict, "BaseEncoding").name().map(str::to_owned)
    });
    let symbolic = file.entry(descriptor, "Flags").number().unwrap_or(0.0) as u32 & SYMBOLIC != 0;
    // Without a named encoding the font's own counts. The letters of ASCII are nearly always the same there; the rest
    // would be a guess, and a symbol font has none of them.
    let codes = match base.as_deref() {
        Some(_) => 32..256,
        None if symbolic && encoding == Object::Null => 0..0,
        None => 32..127,
    };
    let is_mac = base.as_deref() == Some("MacRomanEncoding");
    let is_standard = base.as_deref() == Some("StandardEncoding");
    let letter = |code: u8| if is_mac { MAC_ROMAN.chars().nth(usize::from(code).wrapping_sub(128)) } else { windows_1252(code) };
    let mut letters: HashMap<u32, String> = codes
        .filter_map(|code: u32| {
            if is_standard {
                return Some((code, standard_letter(code as u8)?));
            }
            let letter = if code < 128 { char::from(code as u8) } else { letter(code as u8)? };
            Some((code, letter.to_string()))
        })
        .collect();

    let mut names = HashMap::new();
    let mut code = 0;
    let differences = encoding.dict().map(|dict| file.entry(dict, "Differences")).unwrap_or_default();
    for item in differences.array().unwrap_or_default() {
        match file.resolve(item) {
            Object::Number(first) => code = first as u32,
            Object::Name(name) => {
                match glyph_letters(&name) {
                    Some(text) => letters.insert(code, text),
                    None => letters.remove(&code),
                };
                names.insert(code, name.to_string());
                code += 1;
            }
            _ => {}
        }
    }
    Encoding { letters, names, has_base: base.is_some() }
}

pub fn windows_1252(code: u8) -> Option<char> {
    const HIGH: &str = "€\u{0}‚ƒ„…†‡ˆ‰Š‹Œ\u{0}Ž\u{0}\u{0}‘’“”•–—˜™š›œ\u{0}žŸ";
    match code {
        0x80..=0x9f => HIGH.chars().nth(usize::from(code) - 0x80).filter(|letter| *letter != '\0'),
        _ => Some(char::from(code)),
    }
}

const MAC_ROMAN: &str = "ÄÅÇÉÑÖÜáàâäãåçéèêëíìîïñóòôöõúùûü†°¢£§•¶ß®©™´¨≠ÆØ∞±≤≥¥µ∂∑∏π∫ªºΩæø¿¡¬√ƒ≈∆«»…\u{a0}ÀÃÕŒœ–—“”‘’÷◊ÿŸ⁄€‹›ﬁﬂ‡·‚„‰ÂÊÁËÈÍÎÏÌÓÔ\u{f8ff}ÒÚÛÙıˆ˜¯˘˙˚¸˝˛ˇ";

/// The letters behind a glyph name: from Adobe's list for Latin text, or spelled as `uni0130`. `f_i` is two letters.
pub fn glyph_letters(name: &str) -> Option<String> {
    let name = name.split('.').next().filter(|name| !name.is_empty())?;
    name.split('_').map(one_glyph).collect()
}

fn one_glyph(name: &str) -> Option<String> {
    let code = |digits: &str| u32::from_str_radix(digits, 16).ok().and_then(char::from_u32);
    if let Some(digits) = name.strip_prefix("uni").filter(|digits| digits.len() >= 4 && digits.is_ascii()) {
        return digits.as_bytes().chunks(4).map(|part| code(std::str::from_utf8(part).ok()?)).collect();
    }
    if let Some(letter) = name.strip_prefix('u').filter(|digits| digits.len() >= 4).and_then(code) {
        return Some(letter.to_string());
    }
    if name.len() == 1 {
        return Some(name.to_owned());
    }
    if name == "space" {
        return Some(" ".to_owned());
    }
    // An accented letter is its base letter and the name of the accent.
    let composed = || {
        let mut letters = name.chars();
        let base = letters.next()?;
        let accent = ACCENTS.iter().find(|(accent, _)| *accent == letters.as_str())?.1;
        let (_, row) = COMPOSED.iter().find(|(mark, _)| *mark == accent)?;
        let mut pairs = row.split(' ').map(str::chars);
        pairs.find_map(|mut pair| (pair.next() == Some(base)).then(|| pair.next()).flatten()).map(String::from)
    };
    let mut names = GLYPHS.split(' ');
    let listed = std::iter::from_fn(|| Some((names.next()?, names.next()?))).find(|(known, _)| *known == name);
    listed.map(|(_, letter)| letter.to_owned()).or_else(composed)
}

const ACCENTS: [(&str, char); 13] = [
    ("acute", '´'),
    ("grave", '`'),
    ("circumflex", '^'),
    ("dieresis", '¨'),
    ("tilde", '~'),
    ("ring", '°'),
    ("caron", 'ˇ'),
    ("breve", '˘'),
    ("macron", '¯'),
    ("ogonek", '˛'),
    ("cedilla", '¸'),
    ("commaaccent", '¸'),
    ("dotaccent", '˙'),
];

/// For each accent: base letter and accented letter.
const COMPOSED: [(char, &str); 12] = [
    ('´', "AÁ EÉ IÍ OÓ UÚ YÝ CĆ LĹ NŃ RŔ SŚ ZŹ aá eé ií oó uú yý cć lĺ nń rŕ sś zź"),
    ('`', "AÀ EÈ IÌ OÒ UÙ aà eè iì oò uù"),
    ('^', "AÂ EÊ IÎ OÔ UÛ CĈ GĜ HĤ JĴ SŜ WŴ YŶ aâ eê iî oô uû cĉ gĝ hĥ jĵ sŝ wŵ yŷ"),
    ('¨', "AÄ EË IÏ OÖ UÜ YŸ aä eë iï oö uü yÿ"),
    ('~', "AÃ NÑ OÕ IĨ UŨ aã nñ oõ iĩ uũ"),
    ('°', "AÅ UŮ aå uů"),
    ('ˇ', "CČ DĎ EĚ LĽ NŇ RŘ SŠ TŤ ZŽ cč dď eě lľ nň rř sš tť zž"),
    ('˘', "AĂ EĔ GĞ IĬ OŎ UŬ aă eĕ gğ iĭ oŏ uŭ"),
    ('¯', "AĀ EĒ IĪ OŌ UŪ aā eē iī oō uū"),
    ('˛', "AĄ EĘ IĮ UŲ aą eę iį uų"),
    ('¸', "CÇ GĢ KĶ LĻ NŅ RŖ SŞ TŢ cç gģ kķ lļ nņ rŗ sş tţ"),
    ('˙', "CĊ EĖ GĠ Iİ ZŻ cċ eė gġ zż"),
];

const GLYPHS: &str = "exclam ! quotedbl \" numbersign # dollar $ percent % ampersand & quotesingle ' parenleft ( parenright ) \
asterisk * plus + comma , hyphen - minus − period . slash / zero 0 one 1 two 2 three 3 four 4 five 5 six 6 seven 7 eight 8 \
nine 9 colon : semicolon ; less < equal = greater > question ? at @ bracketleft [ backslash \\ bracketright ] \
asciicircum ^ underscore _ grave ` braceleft { bar | braceright } asciitilde ~ exclamdown ¡ cent ¢ sterling £ currency ¤ \
yen ¥ brokenbar ¦ section § dieresis ¨ copyright © ordfeminine ª guillemotleft « logicalnot ¬ registered ® macron ¯ \
degree ° plusminus ± twosuperior ² threesuperior ³ acute ´ mu µ paragraph ¶ periodcentered · cedilla ¸ onesuperior ¹ \
ordmasculine º guillemotright » onequarter ¼ onehalf ½ threequarters ¾ questiondown ¿ AE Æ Eth Ð multiply × Oslash Ø \
Thorn Þ germandbls ß ae æ eth ð divide ÷ oslash ø thorn þ dotlessi ı OE Œ oe œ Lslash Ł lslash ł Dcroat Đ dcroat đ \
Hbar Ħ hbar ħ Tbar Ŧ tbar ŧ Eng Ŋ eng ŋ florin ƒ circumflex ˆ caron ˇ breve ˘ dotaccent ˙ ring ˚ ogonek ˛ tilde ˜ \
hungarumlaut ˝ Ohungarumlaut Ő ohungarumlaut ő Uhungarumlaut Ű uhungarumlaut ű Idotaccent İ Idot İ endash – emdash — \
quoteleft ‘ quoteright ’ quotesinglbase ‚ quotedblleft “ quotedblright ” quotedblbase „ dagger † daggerdbl ‡ bullet • \
ellipsis … perthousand ‰ guilsinglleft ‹ guilsinglright › fraction ⁄ Euro € euro € trademark ™ fi fi fl fl ff ff ffi ffi \
ffl ffl Delta ∆ Omega Ω pi π partialdiff ∂ summation ∑ product ∏ radical √ infinity ∞ integral ∫ approxequal ≈ \
notequal ≠ lessequal ≤ greaterequal ≥ lozenge ◊ nbspace \u{a0} sfthyphen -";

/// `W` of a composite font: `first [w w w]` and `first last w`.
fn composite_widths(file: &File, font: &Dict) -> HashMap<u32, f64> {
    let mut widths = HashMap::new();
    let list = file.entry(font, "W");
    let mut items = list.array().unwrap_or_default().iter().map(|item| file.resolve(item));
    while let (Some(first), Some(second)) = (items.next().and_then(|item| item.number()), items.next()) {
        let first = first as u32;
        if let Some(run) = second.array() {
            for (code, width) in (first..).zip(run) {
                widths.insert(code, file.resolve(width).number().unwrap_or(0.0) / 1000.0);
            }
        } else {
            let last = second.number().unwrap_or(0.0).min(f64::from(u16::MAX)) as u32;
            let width = items.next().and_then(|item| item.number()).unwrap_or(0.0) / 1000.0;
            widths.extend((first..=last).map(|code| (code, width)));
        }
    }
    widths
}

/// `W2` of a composite font: `first [step x y step x y]` and `first last step x y`.
fn falls(file: &File, font: &Dict) -> HashMap<u32, Fall> {
    let mut falls = HashMap::new();
    let list = file.entry(font, "W2");
    let mut items = list.array().unwrap_or_default().iter().map(|item| file.resolve(item));
    let fall = |numbers: [f64; 3]| {
        let [step, x, y] = numbers.map(|number| number / 1000.0);
        Fall { step, x, y }
    };
    while let (Some(first), Some(second)) = (items.next().and_then(|item| item.number()), items.next()) {
        let first = first as u32;
        if second.array().is_some() {
            let numbers = file.numbers(&second);
            falls.extend((first..).zip(numbers.chunks_exact(3).map(|three| fall([three[0], three[1], three[2]]))));
        } else {
            let last = second.number().unwrap_or(0.0).min(f64::from(u16::MAX)) as u32;
            let mut number = || items.next().and_then(|item| item.number()).unwrap_or(0.0);
            let same = fall([number(), number(), number()]);
            falls.extend((first..=last).map(|code| (code, same)));
        }
    }
    falls
}

/// The `bfchar` and `bfrange` lists of a ToUnicode map.
fn unicode_map(map: &[u8]) -> HashMap<u32, String> {
    const LONGEST_RANGE: u32 = 0xffff;
    let number = |bytes: &[u8]| bytes.iter().fold(0_u32, |value, byte| value << 8 | u32::from(*byte));
    let mut letters = HashMap::new();
    let mut parser = Parser::content(map);
    let mut held: Vec<Object> = Vec::new();
    while let Some(token) = parser.next_token() {
        let word = match token {
            Token::Object(object) => {
                held.push(object);
                continue;
            }
            Token::Keyword(word) => word,
        };
        match &word[..] {
            b"endbfchar" => {
                for pair in held.chunks_exact(2) {
                    if let (Some(code), Some(text)) = (pair[0].string(), pair[1].string()) {
                        letters.insert(number(code), utf16(text));
                    }
                }
            }
            b"endbfrange" => {
                for range in held.chunks_exact(3) {
                    let (Some(first), Some(last)) = (range[0].string().map(number), range[1].string().map(number)) else {
                        continue;
                    };
                    let codes = first..=last.min(first.saturating_add(LONGEST_RANGE));
                    match &range[2] {
                        Object::Array(texts) => {
                            letters
                                .extend(codes.zip(texts.iter()).filter_map(|(code, text)| Some((code, utf16(text.string()?)))));
                        }
                        Object::String(start) => {
                            // Only the last unit counts up.
                            let (Some(fixed), Some(unit)) =
                                (start.len().checked_sub(2).map(|at| &start[..at]), start.last_chunk::<2>())
                            else {
                                continue;
                            };
                            let unit = u16::from_be_bytes(*unit);
                            letters.extend(codes.map(|code| {
                                let counted = unit.wrapping_add((code - first) as u16);
                                (code, utf16(&[fixed, &counted.to_be_bytes()].concat()))
                            }));
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        held.clear();
    }
    letters
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_names() {
        for (name, letters) in [
            ("Idotaccent", "İ"),
            ("scedilla", "ş"),
            ("Gbreve", "Ğ"),
            ("dotlessi", "ı"),
            ("Udieresis", "Ü"),
            ("uni011F", "ğ"),
            ("u1F600", "😀"),
            ("f_i", "fi"),
            ("a.alt", "a"),
            ("space", " "),
        ] {
            assert_eq!(glyph_letters(name).as_deref(), Some(letters), "{name}");
        }
        assert_eq!(glyph_letters("g123"), None);
        assert_eq!(glyph_letters(".notdef"), None);
    }

    #[test]
    fn styles_in_font_names() {
        let style = |name| {
            let face = named_style(name);
            (face.weight, face.italic)
        };
        assert_eq!(style("SemiBoldItalic"), (600, true));
        assert_eq!(style("BoldMT"), (700, false));
        assert_eq!(style("LightIt"), (300, true));
        assert_eq!(style(""), (400, false));
        assert_eq!(spaced("TimesNewRoman"), "Times New Roman");
        assert_eq!(style_words("Arial Bold Italic"), ("Arial", "Bold Italic"));
        assert_eq!(style_words("Arial Black"), ("Arial Black", ""));
    }

    #[test]
    fn a_unicode_map() {
        let map = b"2 beginbfchar <0001> <0130> <0002> <00660069> endbfchar 2 beginbfrange <10> <12> <0061> <20> <21> [<0041> <0042>] endbfrange";
        let letters = unicode_map(map);
        assert_eq!(letters[&1], "İ");
        assert_eq!(letters[&2], "fi");
        assert_eq!(letters[&0x12], "c");
        assert_eq!(letters[&0x21], "B");
    }

    #[test]
    fn code_pages() {
        assert_eq!(windows_1252(0x80), Some('€'));
        assert_eq!(windows_1252(0x9f), Some('Ÿ'));
        assert_eq!(windows_1252(0x81), None);
        assert_eq!(MAC_ROMAN.chars().count(), 128);
    }
}
