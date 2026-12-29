//! The document of the text engine: every text of a drawing with its styles, and where each line of it was set.

use std::ops::Range;

use super::art::Color;
use crate::matrix::Matrix;
use crate::pdf::object::{Dict, Object, Parser};

pub struct Document(Object);

/// Letters on one line in one style.
#[derive(Clone, Debug)]
pub struct Run {
    /// By its PostScript name.
    pub font: String,
    pub size: f64,
    /// How much wider and higher the letters are than the font has them.
    pub stretch: (f64, f64),
    pub rise: f64,
    /// Where it starts, in the units of the text engine, whose y grows downwards.
    pub start: (f64, f64),
    /// Without spaces at the end.
    pub width: f64,
    pub text: String,
    /// The number of each glyph in its font, and what is added to its width. Glyphs are fewer where letters are joined.
    pub glyphs: Vec<(u32, f64)>,
    pub fill: Option<Ink>,
    pub stroke: Option<Ink>,
    pub line: f64,
}

/// A colour, and the style of the drawing that tells it better.
#[derive(Clone, Debug)]
pub struct Ink {
    pub style: Option<Vec<u8>>,
    pub color: Option<Color>,
}

/// More than any real text.
const MOST_RUNS: usize = 200_000;

/// What the entries of a style are called.
const FONT: &str = "0";
const SIZE: &str = "1";
const WIDER: &str = "6";
const HIGHER: &str = "7";
const RISE: &str = "9";
const FILL: &str = "53";
const STROKE: &str = "54";
const IS_FILLED: &str = "56";
const IS_STROKED: &str = "57";
const LINE: &str = "63";

fn get<'a>(object: &'a Object, path: &[&str]) -> Option<&'a Object> {
    path.iter().try_fold(object, |object, step| match object {
        Object::Array(items) => items.get(step.parse::<usize>().ok()?),
        object => object.dict()?.get(*step),
    })
}

fn number(object: &Object, path: &[&str]) -> Option<f64> {
    get(object, path)?.number()
}

fn count(object: &Object, path: &[&str]) -> usize {
    number(object, path).unwrap_or(0.0) as usize
}

fn list<'a>(object: &'a Object, path: &[&str]) -> &'a [Object] {
    get(object, path).and_then(Object::array).unwrap_or_default()
}

/// Where something lies in what is around it.
fn place(object: &Object, around: (f64, f64)) -> (f64, f64) {
    let at = |index: &str| number(object, &["0", "0", index]).unwrap_or(0.0);
    (around.0 + at("0"), around.1 + at("1"))
}

fn units(object: Option<&Object>) -> Vec<u16> {
    match object.and_then(Object::string).unwrap_or_default() {
        [0xFE, 0xFF, wide @ ..] => wide.chunks_exact(2).map(|pair| u16::from_be_bytes([pair[0], pair[1]])).collect(),
        bytes => bytes.iter().map(|byte| u16::from(*byte)).collect(),
    }
}

/// Values that count for several entries in a row, with their counts beside them.
fn spread(object: &Object, most: usize) -> Vec<&Object> {
    let counts = list(object, &["1"]).iter().map(|count| count.number().unwrap_or(0.0) as usize);
    let values = list(object, &["0"]).iter().zip(counts);
    values.flat_map(|(value, count)| std::iter::repeat_n(value, count.min(most))).take(most).collect()
}

/// What is known about the letters of one story.
struct Story<'a> {
    letters: Vec<u16>,
    /// Where each style ends, counted in letters.
    styles: Vec<(usize, &'a Object)>,
    /// What counts where the styles are silent.
    usual: Vec<&'a Object>,
    fonts: &'a [Object],
}

impl Document {
    pub fn read(data: &[u8]) -> Option<Self> {
        let whole = [b"<<", data, b">>"].concat();
        Parser::content(&whole).object().filter(|document| document.dict().is_some()).map(Self)
    }

    fn frame(&self, story: usize, frame: usize) -> usize {
        count(&self.0, &["1", "1", &story.to_string(), "1", "0", &frame.to_string(), "0"])
    }

    /// Leads from where the text was set to where it is now.
    pub fn change(&self, story: usize, frame: usize) -> Option<Matrix> {
        let frame = self.frame(story, frame).to_string();
        let change = list(&self.0, &["0", "8", "0", &frame, "0", "2", "2"]);
        let change: Vec<_> = change.iter().filter_map(Object::number).collect();
        change.try_into().ok().map(Matrix)
    }

    /// Whether a frame is a point or a box. Text runs along a path or from top to bottom in others.
    pub fn is_usual(&self, story: usize, frame: usize) -> bool {
        let frame = self.frame(story, frame).to_string();
        let Some(about) = get(&self.0, &["0", "8", "0", &frame, "0", "2"]) else { return true };
        let is_known = |about: &Dict| about.keys().all(|key| matches!(key.as_str(), "0" | "2" | "7" | "8"));
        count(about, &["0"]) < 2 && about.dict().is_some_and(is_known)
    }

    /// The lines of a story that stand in one of its frames.
    pub fn runs(&self, story: usize, frame: usize) -> Vec<Run> {
        let mut runs = Vec::new();
        let Some(whole) = get(&self.0, &["1", "1", &story.to_string()]) else { return runs };
        let mut end = 0;
        let styles = list(whole, &["0", "6", "0"]).iter().filter_map(|part| {
            end += count(part, &["1"]);
            Some((end, get(part, &["0", "0", "6"])?))
        });
        let about = Story {
            letters: units(get(whole, &["0", "0"])),
            styles: styles.collect(),
            usual: [&["0", "5", "0", "0", "0", "6"][..], &["1", "2"]].iter().filter_map(|path| get(&self.0, path)).collect(),
            fonts: list(&self.0, &["0", "1", "0"]),
        };
        let frame = self.frame(story, frame);
        for page in list(whole, &["1", "2"]) {
            for found in list(page, &["6"]).iter().filter(|found| count(found, &["10"]) == frame) {
                about.gather(found, (0.0, 0.0), &mut runs);
            }
        }
        runs
    }
}

impl Story<'_> {
    /// Frames hold rows, rows hold lines, and lines hold pieces.
    fn gather(&self, node: &Object, around: (f64, f64), runs: &mut Vec<Run>) {
        let at = place(node, around);
        let inside = list(node, &["6"]);
        if get(node, &["99"]).and_then(Object::name) != Some("S") {
            return inside.iter().for_each(|part| self.gather(part, at, runs));
        }
        let (first, length) = (count(node, &["20"]), count(node, &["15", "0"]));
        let start = |part: &Object| count(part, &["10", "0", "0", "0"]);
        for (index, part) in inside.iter().enumerate() {
            if runs.len() >= MOST_RUNS {
                return;
            }
            let end = inside.get(index + 1).map_or(length, start);
            runs.extend(self.run(part, at, first.saturating_add(start(part))..first.saturating_add(end)));
        }
    }

    fn run(&self, node: &Object, around: (f64, f64), letters: Range<usize>) -> Option<Run> {
        let style = |name: &str| {
            let own = self.styles.iter().find(|(end, _)| letters.start < *end).or(self.styles.last());
            own.map(|(_, style)| style).into_iter().chain(&self.usual).find_map(|style| get(style, &[name]))
        };
        let value = |name: &str, usual: f64| style(name).and_then(Object::number).unwrap_or(usual);
        let is_on = |name: &str, usual: bool| if let Some(Object::Bool(is_on)) = style(name) { *is_on } else { usual };

        let numbers = list(node, &["5"]);
        let kerns = get(node, &["6"]).map(|kerns| spread(kerns, numbers.len())).unwrap_or_default();
        let kern = |index: usize| kerns.get(index).and_then(|kern| number(kern, &["3"])).unwrap_or(0.0);
        let glyph = |(index, glyph): (usize, &Object)| (glyph.number().unwrap_or(0.0) as u32, kern(index));
        let text = String::from_utf16_lossy(self.letters.get(letters.clone()).unwrap_or_default());
        if text.chars().all(char::is_control) {
            return None;
        }
        let font = self.fonts.get(value(FONT, 0.0) as usize).and_then(|font| get(font, &["0", "0", "0"]));
        Some(Run {
            font: String::from_utf16_lossy(&units(font)),
            size: value(SIZE, 12.0),
            stretch: (value(WIDER, 1.0), value(HIGHER, 1.0)),
            rise: value(RISE, 0.0),
            start: place(node, around),
            width: number(node, &["1", "2"]).unwrap_or(0.0),
            text,
            glyphs: numbers.iter().enumerate().map(glyph).collect(),
            fill: is_on(IS_FILLED, true).then(|| ink(style(FILL))),
            stroke: is_on(IS_STROKED, false).then(|| ink(style(STROKE))),
            line: value(LINE, 1.0),
        })
    }
}

fn ink(paint: Option<&Object>) -> Ink {
    let Some(paint) = paint else { return Ink { style: None, color: Some(Color::Gray(0.0)) } };
    let parts: Vec<f64> = list(paint, &["0", "1"]).iter().filter_map(Object::number).map(|part| part.clamp(0.0, 1.0)).collect();
    // How solid it is comes first.
    let color = match parts[..] {
        [_, gray] => Some(Color::Gray(gray)),
        [_, r, g, b] => Some(Color::Rgb([r, g, b])),
        [_, c, m, y, k] => Some(Color::Cmyk([c, m, y, k])),
        _ => None,
    };
    let style = units(get(paint, &["5"]));
    Ink { style: (!style.is_empty()).then(|| String::from_utf16_lossy(&style).into_bytes()), color }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATA: &[u8] = b"/0 <</1 <</0 [<</0 <</0 <</0 (\xFE\xFF\0A\0r\0i\0a\0l)>>>>>>]>>\
        /5 <</0 [<</0 <</6 <</0 0/1 12.0/56 true>>>>>>]>>/8 <</0 [<</0 <</2 <</2 [1 0 0 1 5 6]>>>>>>]>>>>\
        /1 <</1 [<</0 <</0 (\xFE\xFF\0a\0b\0c\0\\r)/6 <</0 [<</0 <</0 <</6 <</1 20.0/53 <</5 (Red)/0 <</0 1/1 [1 1 0 0]>>>>\
        >>>>>>/1 2>> <</0 <</0 <</6 <</8 5>>>>>>/1 2>>]>>>>/1 <</0 [<</0 0>>]/2 [<</99 /PC/6 [<</99 /F/10 0\
        /0 <</0 [10 20]>>/6 [<</99 /L/0 <</0 [0 7]>>/6 [<</99 /S/15 <</0 4>>/20 0/6 [\
        <</99 /G/5 [4 5]/1 [0 -9 30 3]/10 <</0 [<<>>]>>>>\
        <</99 /G/0 <</0 [30 0]>>/5 [6 1]/6 <</0 [<</3 2.5>>]/1 [2]>>/10 <</0 [<</0 2>>]>>>>]>>]>>]>>]>>]>>>>]>>";

    #[test]
    fn lines_and_their_styles() {
        let document = Document::read(DATA).unwrap();
        let runs = document.runs(0, 0);
        assert_eq!(runs.len(), 2);
        assert_eq!((runs[0].text.as_str(), runs[1].text.as_str()), ("ab", "c\r"));
        assert_eq!((runs[0].font.as_str(), runs[0].size, runs[1].size), ("Arial", 20.0, 12.0));
        assert_eq!((runs[0].start, runs[1].start), ((10.0, 27.0), (40.0, 27.0)));
        assert_eq!(runs[1].glyphs, [(6, 2.5), (1, 2.5)]);
        let fill = runs[0].fill.clone().unwrap();
        assert_eq!((fill.style, fill.color), (Some(b"Red".to_vec()), Some(Color::Rgb([1.0, 0.0, 0.0]))));
        assert!(document.is_usual(0, 0));
        assert_eq!(document.change(0, 0), Some(Matrix([1.0, 0.0, 0.0, 1.0, 5.0, 6.0])));
        assert!(document.runs(7, 0).is_empty());
    }

    #[test]
    fn broken_documents_do_no_harm() {
        for end in 0..DATA.len() {
            if let Some(document) = Document::read(&DATA[..end]) {
                document.runs(0, 0);
            }
        }
    }
}
