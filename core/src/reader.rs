//! Reads the text in pictures with the part of Windows that does it for other programs.

use std::cell::Cell;

use serde::{Deserialize, Serialize};
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

use crate::aside::{self, Aside};
use crate::error::{Error, Result};
use crate::layout::Piece;
use crate::matrix::Matrix;

/// A picture in shades of grey, one byte for each dot.
#[derive(Clone)]
pub struct Grey {
    pub width: usize,
    pub height: usize,
    pub dots: Vec<u8>,
}

/// What was read in a picture.
#[derive(Default)]
pub struct Text {
    /// Words with their places in the picture after it was turned.
    pub lines: Vec<Vec<Piece>>,
    /// To the right, in quarters, until the text stands upright.
    pub turns: u8,
    /// To the right, in degrees, by which the lines still lean around the middle of the picture.
    pub lean: f64,
    /// It looks like a language that Windows cannot read here.
    pub is_foreign: bool,
    signs: Signs,
}

impl Text {
    /// Whether it is text of a language that is known here.
    pub fn is_certain(&self) -> bool {
        self.signs.is_certain
    }

    /// Leads from the places of the words to those in the picture as it was given, `width` by `height` dots.
    pub fn to_picture(&self, width: usize, height: usize) -> Matrix {
        turned_back(self.turns, self.lean, (width as f64, height as f64))
    }
}

/// Leads from a picture that stands upright and level to the one it was made from, `width` by `height` dots.
pub fn turned_back(turns: u8, lean: f64, (width, height): (f64, f64)) -> Matrix {
    let (wide, high) = if turns % 2 == 1 { (height, width) } else { (width, height) };
    let (sin, cos) = lean.to_radians().sin_cos();
    let back = match turns % 4 {
        1 => Matrix([0.0, -1.0, 1.0, 0.0, 0.0, height]),
        2 => Matrix([-1.0, 0.0, 0.0, -1.0, width, height]),
        3 => Matrix([0.0, 1.0, -1.0, 0.0, width, 0.0]),
        _ => Matrix::IDENTITY,
    };
    let to_middle = Matrix([1.0, 0.0, 0.0, 1.0, -wide / 2.0, -high / 2.0]);
    let from_middle = Matrix([1.0, 0.0, 0.0, 1.0, wide / 2.0, high / 2.0]);
    to_middle.then(Matrix([cos, sin, -sin, cos, 0.0, 0.0])).then(from_middle).then(back)
}

/// Longer pictures are made smaller. An A3 page has as many dots at 300 dots an inch, and larger ones have larger letters.
pub const LONGEST: usize = 5000;

/// Words that stand in every text of a language. Single letters also come out of pictures without any text.
const COMMON: [(&str, &str); 7] = [
    ("en", "the of and to in is that for it with as was on are be this have not but by from at or an you we they which will"),
    (
        "tr",
        "ve bir bu için ile de da çok daha olarak ne gibi olan kadar var ancak ama en her sonra ya değil mi veya göre ise iki şu ben biz siz hem hiç kez önce içinde üzere tüm bütün yani diğer ilgili olduğu tarafından nasıl neden sayın ederim yok az bile oldu",
    ),
    (
        "de",
        "der die und in den von zu das mit sich des auf für ist im dem nicht ein eine als auch es an werden aus er hat dass sie nach",
    ),
    ("es", "de la que el en los del se las por un para con no una su al lo como más pero sus le ya este sí porque esta"),
    ("fr", "de la le et les des en un du une que est pour qui dans par plus pas au sur ne se ce il sont avec ou son nous"),
    ("pt", "de que do da em um para com não uma os no na por mais as dos como mas foi ao ele das tem seu"),
    ("zh", "的 一 是 不 了 在 有 人 这 中 大 为 上 个 我 以 要 时 来 用 们 到 和 地 出 于 他 会 可 也"),
];

/// What a text says about its language.
#[derive(Clone, Copy, Default)]
struct Signs {
    /// The one it looks most like.
    language: &'static str,
    /// The share of its words that every text of this language has.
    share: f64,
    is_certain: bool,
    /// Letters in what looks like words and numbers.
    sound: usize,
}

impl Signs {
    fn of(lines: &[Vec<Piece>]) -> Self {
        const FEWEST: usize = 3;
        const CERTAIN: f64 = 0.12;
        /// Lines upside down hold some short words of one language or another by chance.
        const SOUND: f64 = 0.7;
        let words = lines.iter().flatten().map(|word| {
            // A capital İ leaves its dot behind.
            word.text.to_lowercase().chars().filter(|sign| sign.is_alphanumeric()).collect::<String>()
        });
        let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
        let all = words.iter().filter(|word| word.contains(char::is_alphabetic)).count();
        let known = |common: &str| words.iter().filter(|word| common.split(' ').any(|common| common == word.as_str())).count();
        let counts = COMMON.map(|(language, common)| (language, known(common)));
        let (language, count) = counts.into_iter().max_by_key(|(_, count)| *count).unwrap_or_default();
        let share = count as f64 / all.max(1) as f64;
        let sound = lines.iter().flatten().map(|word| word.text.trim_matches(is_mark)).filter(|word| is_sound(word));
        let sound: usize = sound.map(|word| word.chars().count()).sum();
        let letters: usize = words.iter().map(|word| word.chars().count()).sum();
        let is_certain = count >= FEWEST && share >= CERTAIN && sound as f64 >= SOUND * letters as f64;
        Self { language, share, is_certain, sound }
    }
}

fn is_mark(sign: char) -> bool {
    !sign.is_alphanumeric()
}

/// Whether this can be a word or a number. What is read upside down mixes capitals, small letters, digits and marks.
fn is_sound(word: &str) -> bool {
    let is_number = word.starts_with(|sign: char| sign.is_ascii_digit())
        && word.chars().all(|sign| sign.is_ascii_digit() || ".,:/-".contains(sign));
    let mut inner = word.chars().skip(1);
    let is_word = word.chars().all(|sign| sign.is_alphabetic() || "-'’".contains(sign))
        && (inner.clone().all(|sign| !sign.is_uppercase()) || inner.all(|sign| !sign.is_lowercase()));
    is_number || is_word
}

pub struct Reader {
    /// The languages it reads, the one the user prefers first.
    languages: Vec<String>,
    hand: Hand,
    /// The place of the language that the last page was in.
    last: Cell<usize>,
    /// Whether somebody said that it is in this one.
    is_told: bool,
}

enum Hand {
    Own(Engines),
    Helper(Aside),
}

/// The readers of Windows in this process, by language.
pub struct Engines(Vec<(String, OcrEngine)>);

/// What one of them found, and how the lines lean.
#[derive(Serialize, Deserialize)]
pub struct Found {
    lines: Vec<Vec<Piece>>,
    lean: f64,
}

impl Engines {
    pub fn new() -> windows::core::Result<Self> {
        let mut engines: Vec<(String, OcrEngine)> = Vec::new();
        let preferred = OcrEngine::TryCreateFromUserProfileLanguages().ok();
        let others = OcrEngine::AvailableRecognizerLanguages()?.into_iter();
        let others = others.filter_map(|language: Language| OcrEngine::TryCreateFromLanguage(&language).ok());
        for engine in preferred.into_iter().chain(others) {
            let name = engine.RecognizerLanguage()?.LanguageTag()?.to_string();
            let name = name.split('-').next().unwrap_or_default().to_owned();
            // American and British English read alike.
            if engines.iter().all(|(known, _)| *known != name) {
                engines.push((name, engine));
            }
        }
        Ok(Self(engines))
    }

    pub fn languages(&self) -> Vec<String> {
        self.0.iter().map(|(name, _)| name.clone()).collect()
    }

    pub fn read(&self, place: usize, width: usize, height: usize, dots: &[u8]) -> windows::core::Result<Found> {
        let (_, engine) = self.0.get(place).ok_or_else(aside::broken)?;
        recognize(engine, width, height, dots)
    }
}

impl Reader {
    pub fn new() -> Result<Self> {
        let made = || -> windows::core::Result<_> {
            Ok(if aside::is_wanted() {
                let helper = Aside::new()?;
                (helper.languages()?, Hand::Helper(helper))
            } else {
                let engines = Engines::new()?;
                (engines.languages(), Hand::Own(engines))
            })
        };
        let (languages, hand) = made().map_err(fault)?;
        if languages.is_empty() { Err(Error::NoReader) } else { Ok(Self { languages, hand, last: Cell::new(0), is_told: false }) }
    }

    /// Reads in this language only. One that Windows cannot read here changes nothing.
    pub fn told(mut self, language: Option<&str>) -> Self {
        let place = language.and_then(|language| self.languages.iter().position(|known| known == language));
        self.is_told = place.is_some();
        self.last = Cell::new(place.unwrap_or(0));
        self
    }

    pub fn languages(&self) -> &[String] {
        &self.languages
    }

    /// The one that was read last.
    pub fn language(&self) -> &str {
        &self.languages[self.last.get()]
    }

    fn find(&self, place: usize, Grey { width, height, dots }: &Grey) -> Result<Found> {
        let found = match &self.hand {
            Hand::Own(engines) => engines.read(place, *width, *height, dots),
            Hand::Helper(helper) => helper.read(place, *width, *height, dots),
        };
        found.map_err(fault)
    }

    /// Reads a picture whichever way it lies, in the language it is most likely in.
    pub fn read(&self, picture: &Grey) -> Result<Text> {
        let mut best = self.read_as_it_is(picture)?;
        let mut upright = None;
        for turns in [1, 3, 2] {
            if best.signs.is_certain {
                break;
            }
            let turned = picture.turned(turns);
            let text = self.read_as_it_is(&turned)?;
            if text.signs.is_certain || text.signs.sound * 3 > best.signs.sound * 4 {
                best = Text { turns, ..text };
                upright = Some(turned);
            }
        }
        self.read_enlarged(upright.as_ref().unwrap_or(picture), best)
    }

    /// Reads the picture of this text once its lines run level. None where that tells less.
    pub fn read_level(&self, level: &Grey, text: &Text) -> Result<Option<Text>> {
        let new = self.read_enlarged(level, self.read_as_it_is(level)?)?;
        let is_as_good = new.signs.sound * 10 >= text.signs.sound * 9;
        Ok(is_as_good.then_some(Text { turns: text.turns, lean: 0.0, ..new }))
    }

    /// Reads the same picture once more in another size, in the language of the last one. Letters that are seen well are read
    /// alike, others often are not.
    pub fn again(&self, upright: &Grey) -> Result<Vec<Vec<Piece>>> {
        const LARGE: usize = 2200;
        let longest = upright.width.max(upright.height);
        let scale = if longest > LARGE { 0.72 } else { 1.4 };
        let mut lines = self.find(self.last.get(), &upright.enlarged(scale))?.lines;
        for word in lines.iter_mut().flatten() {
            for side in [&mut word.left, &mut word.top, &mut word.right, &mut word.bottom] {
                *side /= scale;
            }
        }
        Ok(lines)
    }

    /// Letters that are low are read better when they are enlarged.
    fn read_enlarged(&self, picture: &Grey, text: Text) -> Result<Text> {
        const LOW: f64 = 20.0;
        const GOOD: f64 = 36.0;
        const MOST: f64 = 3.0;
        /// In a larger picture letters would have been found.
        const SMALL: usize = 1500;
        let longest = picture.width.max(picture.height);
        let mut heights: Vec<_> = text.lines.iter().flatten().map(|word| word.bottom - word.top).collect();
        heights.sort_by(f64::total_cmp);
        let unseen = if longest < SMALL { GOOD / MOST } else { GOOD };
        let height = heights.get(heights.len() / 2).copied().unwrap_or(unseen);
        let scale = (GOOD / height).min(MOST).min(LONGEST as f64 / longest as f64);
        if height >= LOW || scale < 1.2 {
            return Ok(text);
        }
        let mut larger = self.read_as_it_is(&picture.enlarged(scale))?;
        // The share of common words says nothing here: where only short words were read, it is high.
        if larger.signs.sound < text.signs.sound {
            return Ok(text);
        }
        for word in larger.lines.iter_mut().flatten() {
            for side in [&mut word.left, &mut word.top, &mut word.right, &mut word.bottom] {
                *side /= scale;
            }
        }
        Ok(Text { turns: text.turns, ..larger })
    }

    fn read_as_it_is(&self, picture: &Grey) -> Result<Text> {
        let mut best: Option<Text> = None;
        // The pages of a document are mostly in one language.
        let last = self.last.get();
        let others = (0..self.languages.len()).filter(|&place| place != last && !self.is_told);
        let places = [last].into_iter().chain(others);
        for place in places {
            let name = &self.languages[place];
            let Found { lines, lean } = self.find(place, picture)?;
            let signs = Signs::of(&lines);
            let is_foreign = !self.is_told && signs.is_certain && self.languages.iter().all(|known| known != signs.language);
            // Another language may be read too, but not as well as by its own reader.
            let signs = if signs.language == name || is_foreign || self.is_told {
                signs
            } else {
                Signs { share: 0.0, is_certain: false, ..signs }
            };
            let is_settled = signs.is_certain && !is_foreign;
            if best.as_ref().is_none_or(|best| signs.share > best.signs.share) {
                best = Some(Text { lines, turns: 0, lean, is_foreign, signs });
            }
            if is_settled {
                self.last.set(place);
                break;
            }
        }
        Ok(best.unwrap_or_default())
    }
}

/// Chinese and Japanese signs, which stand without spaces, come after all letters that need them.
const FIRST_WITHOUT_SPACES: char = '\u{2e80}';

fn recognize(engine: &OcrEngine, width: usize, height: usize, dots: &[u8]) -> windows::core::Result<Found> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(dots)?;
    let (width, height) = (width as i32, height as i32);
    let picture = SoftwareBitmap::CreateCopyFromBuffer(&writer.DetachBuffer()?, BitmapPixelFormat::Gray8, width, height)?;
    let found = engine.RecognizeAsync(&picture)?.join()?;
    let mut lines = Vec::new();
    for line in found.Lines()? {
        let mut words = Vec::new();
        for word in line.Words()? {
            let place = word.BoundingRect()?;
            let [left, top, width, height] = [place.X, place.Y, place.Width, place.Height].map(f64::from);
            // Windows parts words better than the room between their boxes: that of an f reaches over the next letter.
            let mut text = word.Text()?.to_string();
            if !text.ends_with(|sign| sign >= FIRST_WITHOUT_SPACES) {
                text.push(' ');
            }
            words.push(Piece { text, left, top, right: left + width, bottom: top + height, of: Vec::new() });
        }
        lines.push(words);
    }
    // There is none when nothing was found.
    let lean = found.TextAngle().and_then(|angle| angle.Value()).unwrap_or(0.0);
    Ok(Found { lines, lean })
}

impl Grey {
    pub fn turned(&self, quarters: u8) -> Self {
        let Self { width, height, dots } = self;
        let (width, height) = (*width, *height);
        let (wide, high) = if quarters % 2 == 1 { (height, width) } else { (width, height) };
        let from = |x: usize, y: usize| match quarters % 4 {
            1 => (height - 1 - x) * width + y,
            2 => (height - 1 - y) * width + width - 1 - x,
            3 => x * width + width - 1 - y,
            _ => y * width + x,
        };
        let dots = (0..high).flat_map(|y| (0..wide).map(move |x| (x, y))).map(|(x, y)| dots[from(x, y)]).collect();
        Self { width: wide, height: high, dots }
    }

    /// With curves between the dots.
    pub fn enlarged(&self, scale: f64) -> Self {
        let across = steps(self.width, scale);
        let down = steps(self.height, scale);
        let mut rows = vec![0.0f32; across.len() * self.height];
        for (row, dots) in rows.chunks_exact_mut(across.len()).zip(self.dots.chunks_exact(self.width)) {
            for (to, (places, weights)) in row.iter_mut().zip(&across) {
                *to = (0..4).map(|part| f32::from(dots[places[part]]) * weights[part]).sum();
            }
        }
        let mut dots = Vec::with_capacity(across.len() * down.len());
        for (places, weights) in &down {
            let row = |part: usize| &rows[places[part] * across.len()..][..across.len()];
            let [a, b, c, d] = [0, 1, 2, 3].map(row);
            for x in 0..across.len() {
                let light = a[x] * weights[0] + b[x] * weights[1] + c[x] * weights[2] + d[x] * weights[3];
                dots.push(light.round().clamp(0.0, 255.0) as u8);
            }
        }
        Self { width: across.len(), height: down.len(), dots }
    }
}

/// For each new dot the four old ones around it and what each of them counts.
fn steps(length: usize, scale: f64) -> Vec<([usize; 4], [f32; 4])> {
    let place = |new: usize| {
        let at = (new as f64 + 0.5) / scale - 0.5;
        let part = (at - at.floor()) as f32;
        let near = |step: isize| (at.floor() as isize + step).clamp(0, length as isize - 1) as usize;
        let (part2, part3) = (part * part, part * part * part);
        let weights = [
            (-part3 + 2.0 * part2 - part) / 2.0,
            (3.0 * part3 - 5.0 * part2 + 2.0) / 2.0,
            (-3.0 * part3 + 4.0 * part2 + part) / 2.0,
            (part3 - part2) / 2.0,
        ];
        ([near(-1), near(0), near(1), near(2)], weights)
    };
    (0..((length as f64 * scale).round() as usize).max(1)).map(place).collect()
}

fn fault(error: windows::core::Error) -> Error {
    aside::fault(&error).unwrap_or_else(|| Error::Damaged(format!("Windows cannot read the text ({})", error.code())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_turns_to_the_right() {
        let picture = Grey { width: 3, height: 2, dots: vec![1, 2, 3, 4, 5, 6] };
        let turned = |quarters| {
            let Grey { width, height, dots } = picture.turned(quarters);
            (width, height, dots)
        };
        assert_eq!(turned(1), (2, 3, vec![4, 1, 5, 2, 6, 3]));
        assert_eq!(turned(2), (3, 2, vec![6, 5, 4, 3, 2, 1]));
        assert_eq!(turned(3), (2, 3, vec![3, 6, 2, 5, 1, 4]));
        assert_eq!(turned(0), (3, 2, picture.dots.clone()));
    }

    #[test]
    fn places_lead_back_to_the_picture() {
        let picture = Grey { width: 3, height: 2, dots: vec![1, 2, 3, 4, 5, 6] };
        for turns in 0..4 {
            let turned = picture.turned(turns);
            let back = Text { turns, ..Text::default() }.to_picture(3, 2);
            for (place, dot) in turned.dots.iter().enumerate() {
                let at = back.apply((place % turned.width) as f64 + 0.5, (place / turned.width) as f64 + 0.5);
                assert_eq!(picture.dots[at.y as usize * 3 + at.x as usize], *dot, "{turns} {place}");
            }
        }
        let leaning = Text { lean: 90.0, ..Text::default() }.to_picture(100, 100);
        let at = leaning.apply(100.0, 50.0);
        assert!((at.x - 50.0).abs() < 1e-9 && (at.y - 100.0).abs() < 1e-9, "{at:?}");
    }

    #[test]
    fn a_larger_picture_keeps_its_light() {
        let picture = Grey { width: 2, height: 1, dots: vec![0, 200] };
        let larger = picture.enlarged(3.0);
        assert_eq!((larger.width, larger.height), (6, 3));
        assert!(larger.dots.chunks_exact(6).all(|row| row.is_sorted() && row[0] < 10 && row[5] > 190), "{:?}", larger.dots);
        assert_eq!(Grey { width: 1, height: 1, dots: vec![77] }.enlarged(2.0).dots, [77; 4]);
    }

    #[test]
    fn a_language_is_known_by_its_common_words() {
        let told = |text: &str| {
            let word = |word: &str| Piece { text: word.into(), left: 0.0, top: 0.0, right: 1.0, bottom: 1.0, of: Vec::new() };
            let words = text.split(' ').map(word);
            Signs::of(&[words.collect()])
        };
        assert_eq!(told("The total of this bill is due in May.").language, "en");
        assert_eq!(told("Bu fatura için ödeme ve teslim günü ayrı bir belgede.").language, "tr");
        assert_eq!(told("Die Rechnung ist mit dem Zug nach Hause zu bringen.").language, "de");
        assert!(told("Die Rechnung ist mit dem Zug nach Hause zu bringen.").is_certain);
        assert!(!told("Iew ohT nmuloc 12 llib").is_certain);
        assert_eq!(["Kapı", "ÇIKIŞ", "o'clock", "1.240,00", "12/03"].map(is_sound), [true; 5]);
        assert_eq!(["LLtı", "oç'96", "oo'otc•ı", "10a"].map(is_sound), [false; 4]);
    }
}
