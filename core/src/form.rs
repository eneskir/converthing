//! Reads what a form asks of a photo, in the languages of the window: «600x600, at most 240 KB, JPG».

use std::ops::Range;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::kind::Kind;

/// From how much to how much; an open end was not told.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub least: Option<u64>,
    pub most: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rules {
    /// In dots.
    pub width: Span,
    pub height: Span,
    pub bytes: Span,
    /// The kinds the form takes, in its own order.
    pub kinds: Vec<Kind>,
    pub dots_an_inch: Option<u32>,
    /// Pieces of the text with numbers that were not understood, or that say something else than an earlier one.
    pub unread: Vec<String>,
    /// Somebody wants another size and no more: what is noted in the picture stays, unlike in one for a form.
    pub keeps_notes: bool,
}

/// The size a picture is brought to, and how much of that is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cut {
    pub scaled: (u32, u32),
    pub kept: (u32, u32),
}

/// The part of a picture that is kept, in shares of its width and height.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Area {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

impl Area {
    /// The same in dots, `(left, top, width, height)`: at least one, and never past an edge.
    pub fn dots(&self, (width, height): (u32, u32)) -> (u32, u32, u32, u32) {
        let along = |start: f64, share: f64, size: u32| {
            let start = ((start.clamp(0.0, 1.0) * f64::from(size)).round() as u32).min(size - 1);
            (start, ((share.clamp(0.0, 1.0) * f64::from(size)).round() as u32).clamp(1, size - start))
        };
        let ((left, wide), (top, tall)) = (along(self.left, self.width, width), along(self.top, self.height, height));
        (left, top, wide, tall)
    }
}

impl FromStr for Area {
    type Err = &'static str;

    /// Reads «10,0,50,100»: the left edge, the top edge, the width and the height in percent.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let shares: Vec<f64> =
            text.split(',').filter_map(|part| part.trim().parse().ok()).map(|percent: f64| percent / 100.0).collect();
        match shares[..] {
            [left, top, width, height] if text.split(',').count() == 4 && width > 0.0 && height > 0.0 => {
                Ok(Self { left, top, width, height })
            }
            _ => Err("four numbers are needed: left, top, width and height in percent"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Unit {
    Dots,
    Bytes,
    Millimetres,
    DotsAnInch,
}

#[derive(Clone, Debug, PartialEq)]
enum What {
    Number(f64),
    Word(String),
    Dash,
    End,
}

#[derive(Debug)]
struct Token {
    what: What,
    place: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Bound {
    Least,
    Most,
}

/// One number or two, and the other end when they are a range.
#[derive(Debug)]
struct Measure {
    first: [Option<f64>; 2],
    second: Option<[Option<f64>; 2]>,
    unit: Option<Unit>,
    tokens: Range<usize>,
}

const DEFAULT_DOTS_AN_INCH: u32 = 300;
const MILLIMETRES_AN_INCH: f64 = 25.4;

impl Rules {
    pub fn read(text: &str) -> Self {
        let tokens = tokens(text);
        let mut rules = Self::default();
        let mut paper = None;
        let mut from = 0;
        let mut before_from = 0;
        while from < tokens.len() {
            match &tokens[from].what {
                What::Number(_) => {
                    let measure = measure(&tokens, from);
                    let next = measure.tokens.end;
                    if !rules.take(&tokens, &measure, before_from, &mut paper) {
                        rules.leave(text, &tokens, &measure.tokens);
                    }
                    (from, before_from) = (next, next);
                    continue;
                }
                What::Word(word) => {
                    let kind = Kind::ending(word).filter(|_| PICTURES.contains(&word.as_str()));
                    rules.kinds.extend(kind.filter(|kind| !rules.kinds.contains(kind)));
                }
                What::End => before_from = from + 1,
                What::Dash => {}
            }
            from += 1;
        }
        if let Some([width, height]) = paper
            && rules.width == Span::default()
            && rules.height == Span::default()
        {
            let dots = rules.dots_an_inch.unwrap_or(DEFAULT_DOTS_AN_INCH);
            let exact = |length: f64| Some((length / MILLIMETRES_AN_INCH * f64::from(dots)).round() as u64);
            rules.width = Span { least: exact(width), most: exact(width) };
            rules.height = Span { least: exact(height), most: exact(height) };
            rules.dots_an_inch = Some(dots);
        }
        rules
    }

    /// One size and one kind, within what a form asks for besides.
    pub fn exactly(form: Option<&str>, (width, height): (u32, u32), most: Option<u64>, kind: Option<Kind>) -> Self {
        let rules = form.map_or_else(|| Self { keeps_notes: true, ..Self::default() }, Self::read);
        let only = |side: u32| Span { least: Some(side.into()), most: Some(side.into()) };
        let least = rules.bytes.least.filter(|&least| most.is_none_or(|most| least <= most));
        let bytes = Span { least, most };
        Self { width: only(width), height: only(height), bytes, kinds: kind.into_iter().collect(), ..rules }
    }

    /// How a picture of this size gets the size the form asks for. It stays whole where the form lets it, and is `smaller`
    /// than it could be only down to what the form takes.
    pub fn cut(&self, (width, height): (u32, u32), smaller: f64) -> Cut {
        let ends = |span: Span, size: u32| {
            let times = |end: Option<u64>, open: f64| end.map_or(open, |end| end as f64 / f64::from(size));
            (times(span.least, 0.0), times(span.most, f64::INFINITY))
        };
        let (across, down) = (ends(self.width, width), ends(self.height, height));
        let (least, most) = (across.0.max(down.0), across.1.min(down.1));
        let scale = smaller.min(most).max(least);
        let side = |size: u32, span: Span| {
            let scaled = ((f64::from(size) * scale).round() as u64).max(1);
            (
                scaled.max(span.least.unwrap_or(0)) as u32,
                scaled.max(span.least.unwrap_or(0)).min(span.most.unwrap_or(u64::MAX)) as u32,
            )
        };
        let ((wide, kept_wide), (tall, kept_tall)) = (side(width, self.width), side(height, self.height));
        Cut { scaled: (wide, tall), kept: (kept_wide, kept_tall) }
    }

    /// What of a picture is kept when nobody says otherwise. Of one that is too tall more goes away below: heads are above.
    pub fn area(&self, size: (u32, u32)) -> Area {
        let Cut { scaled, kept } = self.cut(size, 1.0);
        let (width, height) = (f64::from(kept.0) / f64::from(scaled.0), f64::from(kept.1) / f64::from(scaled.1));
        Area { left: (1.0 - width) / 2.0, top: (1.0 - height) / 3.0, width, height }
    }

    /// Every rule a finished file can be measured by, in words, and whether it is kept.
    pub fn answers(&self, (width, height): (u32, u32), bytes: u64, kind: Option<Kind>) -> Vec<(String, bool)> {
        let dots = |number: u64| number.to_string();
        let spans = [
            ("width", self.width, u64::from(width), &dots as &dyn Fn(u64) -> String),
            ("height", self.height, u64::from(height), &dots),
            ("size", self.bytes, bytes, &crate::bytes::told),
        ];
        let asked = spans.into_iter().filter(|(_, span, ..)| *span != Span::default());
        let mut answers: Vec<_> =
            asked.map(|(name, span, is, told)| (format!("{name} {}: {}", span.told(told), told(is)), span.holds(is))).collect();
        if !self.kinds.is_empty() {
            let kinds: Vec<_> = self.kinds.iter().map(Kind::to_string).collect();
            let is = kind.map_or("unknown".into(), |kind| kind.to_string());
            answers.push((format!("{}: {is}", kinds.join(" or ")), kind.is_some_and(|kind| self.kinds.contains(&kind))));
        }
        answers
    }

    /// Whether the text says anything a file can be measured by.
    pub fn is_empty(&self) -> bool {
        let spans = [self.width, self.height, self.bytes];
        spans.iter().all(|span| *span == Span::default()) && self.kinds.is_empty()
    }

    /// Puts a measure where it belongs. Says no when it fits nowhere.
    fn take(&mut self, tokens: &[Token], measure: &Measure, before_from: usize, paper: &mut Option<[f64; 2]>) -> bool {
        let before = words(&tokens[before_from..measure.tokens.start]);
        let rest = &tokens[measure.tokens.end..];
        let stop = rest.iter().position(|token| !matches!(token.what, What::Word(_))).unwrap_or(rest.len());
        let after = words(&rest[..stop]);
        let bound = bound_before(&before).or_else(|| bound_after(&after));
        let whole = |number: Option<f64>| number.map(|number| number.round() as u64);
        let span = |axis: usize, usual: Option<Bound>| {
            let first = whole(measure.first[axis]);
            match (measure.second, bound.or(usual)) {
                (Some(second), _) => Span { least: first, most: whole(second[axis]) },
                (None, Some(Bound::Least)) => Span { least: first, most: None },
                (None, Some(Bound::Most)) => Span { least: None, most: first },
                (None, None) => Span { least: first, most: first },
            }
        };
        let is_pair = measure.first[1].is_some();
        let large = measure.first.iter().flatten().all(|&number| number >= 100.0);
        match measure.unit {
            Some(Unit::Bytes) if !is_pair => self.bytes.join(span(0, Some(Bound::Most))),
            Some(Unit::Dots) if is_pair => self.width.join(span(0, None)) & self.height.join(span(1, None)),
            None if is_pair && large => self.width.join(span(0, None)) & self.height.join(span(1, None)),
            Some(Unit::Dots) => match side(&before, &after) {
                Some(Side::Width) => self.width.join(span(0, None)),
                Some(Side::Height) => self.height.join(span(0, None)),
                None => self.width.join(span(0, None)) & self.height.join(span(0, None)),
            },
            Some(Unit::Millimetres) => match (measure.first, measure.second, &paper) {
                ([Some(width), Some(height)], None, None) => {
                    *paper = Some([width, height]);
                    true
                }
                // The same size told again in another unit.
                ([Some(width), Some(height)], None, Some(paper)) => {
                    (width - paper[0]).abs() < 1.0 && (height - paper[1]).abs() < 1.0
                }
                _ => false,
            },
            Some(Unit::DotsAnInch) => {
                let told = whole(measure.first[0]).and_then(|dots| u32::try_from(dots).ok()).filter(|&dots| dots > 0);
                let known = *self.dots_an_inch.get_or_insert(told.unwrap_or(DEFAULT_DOTS_AN_INCH));
                Some(known) == told
            }
            _ => false,
        }
    }

    fn leave(&mut self, text: &str, tokens: &[Token], numbers: &Range<usize>) {
        let is_end = |token: &Token| token.what == What::End;
        let start = tokens[..numbers.start].iter().rposition(is_end).map_or(0, |place| tokens[place].place.end);
        let end = tokens[numbers.end..].iter().find(|token| is_end(token)).map_or(text.len(), |token| token.place.start);
        let piece = text[start..end].trim().to_owned();
        if !self.unread.contains(&piece) {
            self.unread.push(piece);
        }
    }
}

impl Span {
    /// Takes in another end. Says no when it speaks against what is known.
    fn join(&mut self, other: Self) -> bool {
        let least = self.least.max(other.least);
        let most = [self.most, other.most].into_iter().flatten().min();
        if least.is_some_and(|least| most.is_some_and(|most| least > most)) {
            return false;
        }
        *self = Self { least, most };
        true
    }

    fn told(&self, told: &dyn Fn(u64) -> String) -> String {
        match (self.least, self.most) {
            (Some(least), Some(most)) if least == most => told(least),
            (Some(least), Some(most)) => format!("{} to {}", told(least), told(most)),
            (Some(least), None) => format!("at least {}", told(least)),
            (None, Some(most)) => format!("at most {}", told(most)),
            (None, None) => "any".into(),
        }
    }

    pub fn holds(&self, number: u64) -> bool {
        self.least.is_none_or(|least| number >= least) && self.most.is_none_or(|most| number <= most)
    }
}

const PICTURES: [&str; 9] = ["jpg", "jpeg", "png", "webp", "avif", "gif", "tif", "tiff", "bmp"];

/// Letters without their marks, so that every word is written in one way.
fn plain(letter: char) -> char {
    match letter {
        'I' | 'İ' | 'ı' => return 'i',
        '×' | '*' | '✕' => return 'x',
        _ => {}
    }
    match letter.to_lowercase().next().unwrap_or(letter) {
        'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
        'ç' => 'c',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'ğ' => 'g',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ñ' => 'n',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
        'ş' | 'ß' => 's',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        other => other,
    }
}

/// Chinese puts no space between words, so the ones that matter are looked for, the longer ones first.
const CHINESE: [(&str, &[&str]); 11] = [
    (
        "max",
        &["不得超过", "不能超过", "不超过", "不大于", "不高于", "小于", "低于", "最大", "最多", "最高", "以内", "之内", "以下"],
    ),
    ("min", &["不得小于", "不得低于", "不小于", "不低于", "不少于", "大于", "高于", "至少", "最小", "最少", "最低", "以上"]),
    ("px", &["像素"]),
    ("mm", &["毫米"]),
    ("cm", &["厘米"]),
    ("inch", &["英寸"]),
    ("width", &["宽度", "宽"]),
    ("height", &["高度", "高"]),
    ("x", &["乘"]),
    ("to", &["到", "至"]),
    ("and", &["和"]),
];

fn is_chinese(letter: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&letter)
}

/// The word that begins here and how many signs it has.
fn chinese(letters: &[(usize, char)]) -> Option<(&'static str, usize)> {
    let begins =
        |sign: &&&str| sign.chars().count() <= letters.len() && sign.chars().zip(letters).all(|(one, other)| one == other.1);
    CHINESE.iter().find_map(|(word, signs)| signs.iter().find(begins).map(|sign| (*word, sign.chars().count())))
}

fn tokens(text: &str) -> Vec<Token> {
    let letters: Vec<(usize, char)> = text.char_indices().map(|(place, letter)| (place, plain(letter))).collect();
    let place = |at: usize| letters.get(at).map_or(text.len(), |(place, _)| *place);
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(&(_, letter)) = letters.get(at) {
        let start = at;
        at += 1;
        let run = |at: usize, is: fn(char) -> bool| at + letters[at..].iter().take_while(|(_, letter)| is(*letter)).count();
        let what = if letter.is_ascii_digit() {
            loop {
                at = run(at, |letter| letter.is_ascii_digit());
                let goes_on = matches!(letters.get(at), Some((_, '.' | ',')))
                    && letters.get(at + 1).is_some_and(|(_, next)| next.is_ascii_digit());
                if !goes_on {
                    break;
                }
                at += 1;
            }
            What::Number(number(&letters[start..at].iter().map(|(_, letter)| letter).collect::<String>()))
        } else if letter == 'x' && letters.get(at).is_none_or(|(_, next)| !next.is_alphabetic()) {
            What::Word("x".into())
        } else if is_chinese(letter) {
            let Some((word, signs)) = chinese(&letters[start..]) else { continue };
            at = start + signs;
            What::Word(word.into())
        } else if letter.is_alphabetic() {
            at = run(at, |letter| letter.is_alphabetic() && !is_chinese(letter));
            What::Word(letters[start..at].iter().map(|(_, letter)| letter).collect())
        } else {
            match letter {
                '≤' | '<' => What::Word("max".into()),
                '≥' | '>' => What::Word("min".into()),
                '"' | '″' | '”' => What::Word("inch".into()),
                '-' | '–' | '—' | '~' | '～' => What::Dash,
                ',' | ';' | '\n' | ')' | '•' | '|' | '，' | '；' | '）' | '。' | '、' => What::End,
                // The Turkish ending of a number says nothing here, and «600'a» is no range.
                '\'' | '’' if matches!(tokens.last(), Some(Token { what: What::Number(_), .. })) => {
                    let end = run(at, char::is_alphabetic);
                    at = if letters.get(at).is_some_and(|(_, next)| *next == 'x') { at } else { end };
                    continue;
                }
                '.' if shortened(tokens.last()) => continue,
                '.' if letters.get(at).is_none_or(|(_, next)| next.is_whitespace()) => What::End,
                _ => continue,
            }
        };
        tokens.push(Token { what, place: place(start)..place(at) });
    }
    tokens
}

/// «Max.» and «min.» end no sentence.
fn shortened(last: Option<&Token>) -> bool {
    matches!(last.map(|token| &token.what), Some(What::Word(word)) if word == "max" || word == "min")
}

/// «1,800» and «2.000» are thousands, «1.5» and «2,5» are not.
fn number(text: &str) -> f64 {
    let pieces: Vec<_> = text.split(['.', ',']).collect();
    let thousands = pieces[0] != "0" && pieces[1..].iter().all(|piece| piece.len() == 3);
    let text = if thousands { pieces.concat() } else { format!("{}.{}", pieces[0], pieces[1..].concat()) };
    text.parse().unwrap_or(f64::INFINITY)
}

fn words(tokens: &[Token]) -> String {
    let words = tokens.iter().filter_map(|token| if let What::Word(word) = &token.what { Some(word.as_str()) } else { None });
    words.fold(" ".into(), |text, word| text + word + " ")
}

fn unit(word: &str) -> Option<(Unit, f64)> {
    Some(match word {
        "px" | "pixel" | "pixels" | "pixeln" | "pixeles" => (Unit::Dots, 1.0),
        "kb" | "kbyte" | "kbytes" | "kilobyte" | "kilobytes" | "kilobayt" | "kib" | "ko" | "kilooctets" => (Unit::Bytes, 1e3),
        "mb" | "mbyte" | "mbytes" | "megabyte" | "megabytes" | "megabayt" | "mib" | "mo" | "megaoctets" => (Unit::Bytes, 1e6),
        "mm" | "milimetre" | "millimetres" | "millimeters" | "millimeter" | "milimetros" => (Unit::Millimetres, 1.0),
        "cm" | "santimetre" | "centimetres" | "centimeters" | "zentimeter" | "centimetros" => (Unit::Millimetres, 10.0),
        "inch" | "inches" | "inc" | "zoll" | "pouces" | "pulgadas" | "polegadas" => (Unit::Millimetres, MILLIMETRES_AN_INCH),
        "dpi" | "ppi" | "ppp" => (Unit::DotsAnInch, 1.0),
        word if word.starts_with("piksel") => (Unit::Dots, 1.0),
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Width,
    Height,
}

fn side_of(word: &str) -> Option<Side> {
    match word {
        "wide" | "width" | "genislik" | "genisligi" | "genisliginde" | "eni" | "breite" | "breit" | "ancho" | "anchura"
        | "largeur" | "largura" => Some(Side::Width),
        "tall" | "high" | "height" | "yukseklik" | "yuksekligi" | "yuksekliginde" | "boyu" | "boy" | "hohe" | "hoch" | "alto"
        | "altura" | "hauteur" => Some(Side::Height),
        _ => None,
    }
}

/// The side named right behind a number, and how many words that takes: «wide», «de ancho», «de large».
fn side_behind<'a>(mut words: impl Iterator<Item = &'a str>) -> Option<(Side, usize)> {
    match words.next()? {
        "de" => match words.next()? {
            "large" => Some((Side::Width, 2)),
            "haut" => Some((Side::Height, 2)),
            word => side_of(word).map(|side| (side, 2)),
        },
        word => side_of(word).map(|side| (side, 1)),
    }
}

/// Which side a single number of dots speaks of: the word right after it, or the last one before it.
fn side(before: &str, after: &str) -> Option<Side> {
    let behind = side_behind(after.split_whitespace()).map(|(side, _)| side);
    behind.or_else(|| before.split_whitespace().rev().find_map(side_of))
}

fn is_and(word: &str) -> bool {
    matches!(word, "and" | "ve" | "und" | "y" | "et" | "e")
}

/// The numbers that begin at `from` and belong together.
fn measure(tokens: &[Token], from: usize) -> Measure {
    let word = |at: usize| match tokens.get(at).map(|token| &token.what) {
        Some(What::Word(word)) => Some(word.as_str()),
        _ => None,
    };
    let mut at = from;
    let value = |at: &mut usize| -> Option<([Option<f64>; 2], Option<Unit>)> {
        let mut numbers = [None, None];
        let mut found = None;
        let mut lies = false;
        for place in 0..2 {
            let What::Number(number) = tokens.get(*at)?.what else { return None };
            *at += 1;
            let mut scale = 1.0;
            if let Some((unit, times)) = word(*at).and_then(unit) {
                (found, scale) = (Some(unit), times);
                *at += 1;
            }
            numbers[place] = Some(number * scale);
            let (named, taken) = side_behind((*at..).map_while(word)).unzip();
            let next = *at + taken.unwrap_or(0);
            let joined = matches!(word(next), Some("x" | "by" | "por" | "par" | "sur" | "mal"))
                || named.is_some() && word(next).is_some_and(is_and);
            if place == 1 {
                // «50 x 60 mm»: the unit stands once, behind both.
                if scale != 1.0
                    && found.is_some()
                    && !matches!(tokens[*at - 3].what, What::Word(ref word) if unit(word).is_some())
                {
                    numbers[0] = numbers[0].map(|first| first * scale);
                }
                *at = next;
            } else if joined && matches!(tokens.get(next + 1).map(|token| &token.what), Some(What::Number(_))) {
                lies = named == Some(Side::Height);
                *at = next + 1;
            } else {
                break;
            }
        }
        if lies {
            numbers.swap(0, 1);
        }
        Some((numbers, found))
    };
    let (mut first, first_unit) = value(&mut at).unwrap_or(([None, None], None));
    let mut end = at.max(from + 1);
    let begins = words(&tokens[..from]);
    let between = [" between ", " from ", " zwischen ", " entre "].iter().any(|word| begins.ends_with(word));
    let joins = match tokens.get(end).map(|token| &token.what) {
        Some(What::Dash) => true,
        Some(What::Word(word)) => {
            matches!(word.as_str(), "to" | "ile" | "bis" | "a" | "hasta" | "ate")
                || between && is_and(word)
                || word == "ve" && ends_between(&tokens[end..])
        }
        _ => false,
    };
    let mut result_unit = first_unit;
    let mut second = None;
    if joins {
        let mut at = end + 1;
        if let Some((other, other_unit)) = value(&mut at)
            && other[1].is_some() == first[1].is_some()
            && (first_unit.is_none() || other_unit.is_none() || first_unit == other_unit)
        {
            // «50 to 200 KB»: the unit stands once, behind both.
            if first_unit.is_none()
                && let Some((_, times)) = tokens[end..at].iter().rev().find_map(|token| match &token.what {
                    What::Word(word) => unit(word),
                    _ => None,
                })
            {
                first = first.map(|number| number.map(|number| number * times));
            }
            result_unit = first_unit.or(other_unit);
            second = Some(other);
            end = at;
        }
    }
    Measure { first, second, unit: result_unit, tokens: from..end }
}

/// «50 ve 200 KB arasında»: the word that makes it a range stands behind.
fn ends_between(tokens: &[Token]) -> bool {
    tokens
        .iter()
        .take_while(|token| token.what != What::End)
        .any(|token| matches!(&token.what, What::Word(word) if word.starts_with("aras")))
}

fn bound_before(words: &str) -> Option<Bound> {
    const LEAST_FIRST: [&str; 13] = [
        "no less than",
        "not less than",
        "no smaller than",
        "not be smaller than",
        "nicht weniger als",
        "nicht kleiner als",
        "no menos de",
        "no inferior a",
        "nao menos de",
        "nao inferior a",
        "pas moins de",
        "pas inferieur a",
        "pas inferieure a",
    ];
    #[rustfmt::skip]
    const MOST: [&str; 58] = [
        "no more than", "not more than", "no larger than", "not larger than", "not be larger than", "not be more than",
        "not exceed", "at most", "up to", "less than", "smaller than", "under", "below", "maximum", "max",
        // Turkish
        "maksimum", "azami", "en fazla", "en cok", "en buyuk", "ust sinir",
        // German
        "maximal", "maximale", "hochstens", "bis zu", "bis", "unter", "weniger als", "kleiner als", "nicht mehr als",
        "nicht groser als",
        // Spanish and Portuguese
        "maximo", "maxima", "hasta", "ate", "menos de", "menos que", "menor que", "inferior a", "no mas de", "no mayor que",
        "no superior a", "nao mais de", "nao mais que", "nao superior a", "superar", "supere", "exceder", "exceda",
        "ultrapassar",
        // French
        "au plus", "jusqu a", "moins de", "inferieur a", "inferieure a", "pas plus de", "depasser", "depasse",
    ];
    #[rustfmt::skip]
    const LEAST: [&str; 28] = [
        "at least", "minimum", "min", "more than", "larger than",
        "asgari", "en az", "en kucuk", "alt sinir",
        "minimal", "minimale", "mindestens", "wenigstens", "mehr als", "groser als",
        "minimo", "minima", "al menos", "por lo menos", "pelo menos", "mas de", "mais de", "mayor que", "superior a",
        "au moins", "plus de", "superieur a", "superieure a",
    ];
    // The nearest word counts: «minimum 50 KB maximum 200 KB».
    let last = |phrases: &[&str]| phrases.iter().filter_map(|phrase| words.rfind(&format!(" {phrase} "))).max();
    let (least_first, most, least) = (last(&LEAST_FIRST), last(&MOST), last(&LEAST));
    match (least_first, most, least) {
        (Some(_), ..) => Some(Bound::Least),
        (None, None, None) => None,
        // «no more than» holds «more than» a few letters later.
        (None, Some(most), Some(least)) if least > most + "not be more than".len() => Some(Bound::Least),
        (None, Some(_), _) => Some(Bound::Most),
        (None, None, Some(_)) => Some(Bound::Least),
    }
}

fn bound_after(words: &str) -> Option<Bound> {
    #[rustfmt::skip]
    const MOST: [&str; 21] = [
        " or less", " or smaller", " max", " maksimum", " altinda", " gecme", " kucuk", " asma", " ve alti", " kadar",
        " oder weniger", " oder kleiner", " hochstens", " nicht uberschreiten", " o menos", " como max", " ou menos",
        " ou moins", " au plus", " ou inferieur", " no max",
    ];
    #[rustfmt::skip]
    const LEAST: [&str; 13] = [
        " or more", " or larger", " min", " ustunde", " buyuk", " ve uzeri", " ve ustu",
        " oder mehr", " mindestens", " o mas", " ou mais", " ou plus", " au moins",
    ];
    let first = |phrases: &[&str]| phrases.iter().filter_map(|phrase| words.find(phrase)).min();
    match (first(&MOST), first(&LEAST)) {
        (Some(most), Some(least)) if least < most => Some(Bound::Least),
        (Some(_), _) => Some(Bound::Most),
        (None, Some(_)) => Some(Bound::Least),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPEN: Span = Span { least: None, most: None };

    fn exact(number: u64) -> Span {
        Span { least: Some(number), most: Some(number) }
    }

    fn least(number: u64) -> Span {
        Span { least: Some(number), most: None }
    }

    fn most(number: u64) -> Span {
        Span { least: None, most: Some(number) }
    }

    fn from_to(least: u64, most: u64) -> Span {
        Span { least: Some(least), most: Some(most) }
    }

    /// Each language is told the same rules in several ways; the first of each is the example that the window shows.
    #[test]
    fn the_other_languages_are_read_too() {
        let example = (exact(600), exact(600), most(240_000));
        let both = (least(600), least(750), from_to(50_000, 10_000_000));
        let sides = (exact(600), exact(800), most(1_500_000));
        let range = (OPEN, OPEN, from_to(50_000, 200_000));
        let cases = [
            ("600 x 600 Pixel, JPG, höchstens 240 KB", example),
            ("600 mal 600 Pixel, die Datei darf 240 KB nicht überschreiten", example),
            ("mindestens 600 Pixel breit und 750 Pixel hoch, mindestens 50 KB und nicht größer als 10 MB", both),
            ("Breite: 600 Pixel, Höhe: 800 Pixel, maximale Dateigröße: 1,5 MB", sides),
            ("zwischen 50 und 200 KB", range),
            ("50 KB bis 200 KB", range),
            ("600 x 600 píxeles, JPG, máximo 240 KB", example),
            ("600 por 600 píxeles, el archivo no debe superar los 240 KB", example),
            ("al menos 600 píxeles de ancho y 750 píxeles de alto, más de 50 KB y no más de 10 MB", both),
            ("Ancho 600 píxeles, alto 800 píxeles, hasta 1,5 MB", sides),
            ("entre 50 y 200 KB", range),
            ("de 50 a 200 KB", range),
            ("600 x 600 pixels, JPG, maximum 240 Ko", example),
            ("600 sur 600 pixels, le fichier ne doit pas dépasser 240 Ko", example),
            ("au moins 600 pixels de large et 750 pixels de haut, au moins 50 Ko et pas plus de 10 Mo", both),
            ("Largeur : 600 pixels, hauteur : 800 pixels, 1,5 Mo ou moins", sides),
            ("entre 50 et 200 Ko", range),
            ("de 50 Ko à 200 Ko", range),
            ("600 x 600 pixels, JPG, no máximo 240 KB", example),
            ("600 por 600 pixels, o arquivo não deve ultrapassar 240 KB", example),
            ("pelo menos 600 pixels de largura e 750 pixels de altura, mais de 50 KB e não mais de 10 MB", both),
            ("Largura 600 pixels, altura 800 pixels, até 1,5 MB", sides),
            ("entre 50 e 200 KB", range),
            ("50 até 200 KB", range),
            ("600 x 600 像素，JPG，不超过 240 KB", example),
            ("照片尺寸600×600像素，文件大小240KB以内", example),
            ("宽度至少600像素，高度至少750像素，大小不低于50KB，不得超过10MB", both),
            ("宽600像素，高800像素，最大1.5MB", sides),
            ("文件大小在50KB到200KB之间", range),
            ("50至200KB", range),
        ];
        for (text, (width, height, bytes)) in cases {
            let rules = Rules::read(text);
            assert_eq!((rules.width, rules.height, rules.bytes), (width, height, bytes), "{text}");
            assert_eq!(rules.unread, [""; 0], "{text}");
        }
        assert_eq!(Rules::read("JPG格式或PNG格式").kinds, [Kind::Jpeg, Kind::Png]);
        assert_eq!(Rules::read("600'a 800 piksel").bytes, OPEN);
        assert_ne!(Rules::read("600'a 800 piksel").width, from_to(600, 800));
    }

    /// The limits are those of real forms, read on 23 December 2026, in the manner each page words them.
    #[test]
    fn the_rules_of_real_forms_are_read() {
        let cases = [
            // United States, visa
            ("Square, 600x600 pixels, JPEG, less than or equal to 240 kB (kilobytes)", exact(600), exact(600), most(240_000)),
            // United Kingdom, passport and visa
            (
                "at least 600 pixels wide and 750 pixels tall, at least 50KB and no more than 10MB",
                least(600),
                least(750),
                from_to(50_000, 10_000_000),
            ),
            ("a jpg or jpeg file, at least 50KB and no more than 6MB", OPEN, OPEN, from_to(50_000, 6_000_000)),
            // Canada: permanent residence, citizenship, passport
            (
                "Photo dimensions: between 715 x 1000 and 2000 x 2800 pixels. File size: 4 MB or less",
                from_to(715, 2000),
                from_to(1000, 2800),
                most(4_000_000),
            ),
            ("at least 420 by 540 pixels, no more than 4 MB", least(420), least(540), most(4_000_000)),
            ("at least 1800 pixels high by 1200 pixels wide", least(1200), least(1800), OPEN),
            ("1,800 × 1,200 to 4,500 × 3,000 pixels", from_to(1800, 4500), from_to(1200, 3000), OPEN),
            // India, exams: photo and signature
            (
                "Dimensions 200 x 230 pixels (preferred)\nSize of file should be between 20kb–50 kb",
                exact(200),
                exact(230),
                from_to(20_000, 50_000),
            ),
            ("140 x 60 pixels, 10 KB to 20 KB, not more than 20 KB", exact(140), exact(60), from_to(10_000, 20_000)),
            // Turkey: universities, school register, exams
            ("JPG, PNG veya GIF formatında; maksimum 3 MB", OPEN, OPEN, most(3_000_000)),
            ("750x960 piksel, maksimum 500 KB", exact(750), exact(960), most(500_000)),
            ("133x171 piksel, 20-150 KB", exact(133), exact(171), from_to(20_000, 150_000)),
            ("JPEG formatı, 50–200 KB boyut", OPEN, OPEN, from_to(50_000, 200_000)),
            ("JPG veya JPEG formatında, 240 KB'den küçük ve en az 400x500 piksel", least(400), least(500), most(240_000)),
            ("600x800 piksel, maksimum 50KB, JPEG formatı", exact(600), exact(800), most(50_000)),
        ];
        for (text, width, height, bytes) in cases {
            let rules = Rules::read(text);
            assert_eq!((rules.width, rules.height, rules.bytes), (width, height, bytes), "{text}");
            assert_eq!(rules.unread, [""; 0], "{text}");
        }
    }

    #[test]
    fn other_ways_to_say_it_are_read() {
        let cases = [
            ("600x600, en çok 240 KB, JPG", exact(600), exact(600), most(240_000)),
            ("Genişlik 600 piksel, yükseklik 800 piksel, dosya 1,5 MB'ı geçmemeli", exact(600), exact(800), most(1_500_000)),
            ("50 KB ile 200 KB arasında", OPEN, OPEN, from_to(50_000, 200_000)),
            ("50 ve 200 KB arasında", OPEN, OPEN, from_to(50_000, 200_000)),
            ("EN FAZLA 2 MB, EN AZ 300 PİKSEL GENİŞLİK", least(300), OPEN, most(2_000_000)),
            ("Max. 2.000 px width; min. 100 px height", most(2000), least(100), OPEN),
            ("minimum 50 KB maximum 200 KB", OPEN, OPEN, from_to(50_000, 200_000)),
            ("<= 100KB", OPEN, OPEN, most(100_000)),
        ];
        for (text, width, height, bytes) in cases {
            let rules = Rules::read(text);
            assert_eq!((rules.width, rules.height, rules.bytes), (width, height, bytes), "{text}");
            assert_eq!(rules.unread, [""; 0], "{text}");
        }
    }

    #[test]
    fn paper_sizes_become_dots() {
        let rules = Rules::read("50 mm x 60 mm");
        assert_eq!((rules.width, rules.height, rules.dots_an_inch), (exact(591), exact(709), Some(300)));
        let rules = Rules::read("3,5 x 4,5 cm, 600 dpi");
        assert_eq!((rules.width, rules.height, rules.dots_an_inch), (exact(827), exact(1063), Some(600)));
        let rules = Rules::read("2 x 2 inches (51 x 51 mm), 600 x 600 pixels");
        assert_eq!((rules.width, rules.height, rules.unread), (exact(600), exact(600), vec![]));
    }

    #[test]
    fn what_is_not_understood_is_told() {
        let rules = Rules::read("600x600 px, 24 bits per pixel, taken in the last 6 months");
        assert_eq!(rules.unread, ["24 bits per pixel", "taken in the last 6 months"]);
        let rules = Rules::read("Photo 200 x 230 pixels, signature 140 x 60 pixels");
        assert_eq!((rules.width, rules.unread), (exact(200), vec!["signature 140 x 60 pixels".to_owned()]));
        assert!(Rules::read("a nice picture of you").is_empty());
    }

    #[test]
    fn the_kinds_are_read_in_order() {
        assert_eq!(Rules::read("JPG, PNG veya GIF").kinds, [Kind::Jpeg, Kind::Png, Kind::Gif]);
        assert_eq!(Rules::read("a jpg or jpeg file").kinds, [Kind::Jpeg]);
    }

    #[test]
    fn a_size_that_was_chosen_stands_above_that_of_the_form() {
        let plain = Rules::exactly(None, (200, 100), Some(9_000), Some(Kind::WebP));
        assert_eq!((plain.width, plain.height, plain.bytes, plain.keeps_notes), (exact(200), exact(100), most(9_000), true));
        assert_eq!(plain.kinds, [Kind::WebP]);
        let form = |most| Rules::exactly(Some("600x600 px, 300 dpi, JPG, 20 KB to 50 KB"), (300, 300), most, Some(Kind::Jpeg));
        assert_eq!((form(Some(50_000)).bytes, form(Some(50_000)).dots_an_inch), (from_to(20_000, 50_000), Some(300)));
        assert_eq!((form(Some(9_000)).bytes, form(None).width, form(None).keeps_notes), (most(9_000), exact(300), false));
    }

    #[test]
    fn an_area_is_told_in_shares() {
        let area = |text: &str, size| Rules::read(text).area(size).dots(size);
        assert_eq!(area("600x600 px", (4000, 3000)), (500, 0, 3000, 3000));
        assert_eq!(area("600x600 px", (3000, 4000)), (0, 333, 3000, 3000));
        assert_eq!(area("at most 240 KB", (4000, 3000)), (0, 0, 4000, 3000));
        let area: Area = "50, 25, 60, 0.001".parse().unwrap();
        assert_eq!(area.dots((400, 200)), (200, 50, 200, 1));
        assert!(["1,2,3", "1,2,3,x", "0,0,0,50", "1,2,3,4,5", ""].iter().all(|text| text.parse::<Area>().is_err()));
    }

    #[test]
    fn a_picture_is_cut_only_where_the_form_needs_it() {
        let cut = |text: &str, size, smaller| {
            let Cut { scaled, kept } = Rules::read(text).cut(size, smaller);
            (scaled, kept)
        };
        assert_eq!(cut("600x600 px", (4000, 3000), 1.0), ((800, 600), (600, 600)));
        assert_eq!(cut("600x600 px", (3000, 4000), 1.0), ((600, 800), (600, 600)));
        assert_eq!(cut("600x600 px", (300, 300), 1.0), ((600, 600), (600, 600)));
        assert_eq!(cut("at least 600 px wide and 750 px tall", (3000, 4000), 1.0), ((3000, 4000), (3000, 4000)));
        assert_eq!(cut("at least 600 px wide and 750 px tall", (3000, 4000), 0.1), ((600, 800), (600, 800)));
        assert_eq!(cut("between 715 x 1000 and 2000 x 2800 pixels", (3000, 4000), 1.0), ((2000, 2667), (2000, 2667)));
        assert_eq!(cut("at most 240 KB", (3000, 4000), 1.0), ((3000, 4000), (3000, 4000)));
    }

    #[test]
    fn every_cut_keeps_the_rules_it_was_made_for() {
        let forms = [
            "133x171 px",
            "715 x 1000 to 2000 x 2800 px",
            "at most 500 px wide",
            "at least 600 px high",
            "35x45 mm",
            "600x600 px",
        ];
        for form in forms {
            let rules = Rules::read(form);
            for size in [(1, 1), (17, 4000), (4000, 17), (3024, 4032), (4032, 3024), (599, 601), (1333, 1711)] {
                for smaller in [1.0, 0.61, 0.07] {
                    let Cut { scaled, kept } = rules.cut(size, smaller);
                    let answers = rules.answers(kept, 1, None);
                    assert!(answers.iter().all(|(_, kept)| *kept), "{form} {size:?} {kept:?}");
                    assert!(kept.0 <= scaled.0 && kept.1 <= scaled.1, "{form} {size:?} {scaled:?} {kept:?}");
                }
            }
        }
    }

    #[test]
    fn the_answers_name_what_was_asked_and_what_is() {
        let answers = Rules::read("600x600 px, 50 to 240 KB, JPG or PNG").answers((600, 601), 250_000, Some(Kind::Jpeg));
        let told: Vec<_> = answers.iter().map(|(text, kept)| (text.as_str(), *kept)).collect();
        let kinds = format!("{} or {}: {}", Kind::Jpeg, Kind::Png, Kind::Jpeg);
        assert_eq!(
            told,
            [("width 600: 600", true), ("height 600: 601", false), ("size 50 KB to 240 KB: 250 KB", false), (&kinds, true)]
        );
    }

    #[test]
    fn no_text_breaks_it() {
        let pieces = [
            "600",
            "x",
            " ",
            "-",
            "KB",
            "px",
            "between",
            "and",
            "ve",
            "'",
            ".",
            ",",
            "ı",
            "wide",
            "1,2,3",
            "by",
            "mm",
            "99999999999999999999999",
            "to",
            "\"",
            "high",
            "de",
            "a",
            "y",
            "entre",
            "不",
            "超过",
            "宽",
            "，",
        ];
        let mut state = 1u64;
        for _ in 0..20_000 {
            let text: String = (0..9)
                .map(|_| {
                    state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    pieces[(state >> 40) as usize % pieces.len()]
                })
                .collect();
            Rules::read(&text);
        }
    }
}
