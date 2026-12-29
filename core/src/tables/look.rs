//! How the number in a cell is shown, by the codes that spreadsheet programs have for it, such as `#,##0.00` or `dd.mm.yyyy`.

use super::paint::{self, Colour};

/// The signs a number is written with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Marks {
    pub decimal: char,
    pub group: char,
}

impl Marks {
    pub const POINT: Self = Self { decimal: '.', group: ',' };
    pub const COMMA: Self = Self { decimal: ',', group: '.' };
}

/// A number with every digit it was written with.
#[derive(Clone, Debug, PartialEq)]
pub struct Decimal {
    is_negative: bool,
    /// Without the zeros before the first other digit.
    digits: Vec<u8>,
    /// How many of the digits stand before the decimal point; can be less than none, and more than there are.
    point: i32,
}

/// No number that a program can count with needs more places.
const FARTHEST: i32 = 400;

impl Decimal {
    /// Reads `-12.50` and `1.5e-7`.
    pub fn read(text: &str) -> Option<Self> {
        let (is_negative, text) = text.strip_prefix('-').map_or((false, text), |rest| (true, rest));
        let (number, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
        let (whole, part) = number.split_once('.').unwrap_or((number, ""));
        let is_right = |digits: &str| digits.bytes().all(|digit| digit.is_ascii_digit());
        if !is_right(whole) || !is_right(part) || whole.len() + part.len() == 0 {
            return None;
        }
        let exponent =
            exponent.strip_prefix('+').unwrap_or(exponent).parse::<i32>().ok().filter(|exponent| exponent.abs() < FARTHEST)?;
        let all: Vec<u8> = whole.bytes().chain(part.bytes()).map(|digit| digit - b'0').collect();
        let empty = all.iter().take_while(|&&digit| digit == 0).count();
        let point = i32::try_from(whole.len()).ok()? - i32::try_from(empty).ok()? + exponent;
        let digits = all[empty..].to_vec();
        Some(if digits.is_empty() { Self { is_negative, digits, point: 0 } } else { Self { is_negative, digits, point } })
    }

    pub fn is_zero(&self) -> bool {
        self.digits.iter().all(|&digit| digit == 0)
    }

    /// How many digits stand behind the point if none is left out that counts.
    pub fn places(&self) -> usize {
        let counting = self.digits.iter().rposition(|&digit| digit != 0).map_or(0, |last| last as i32 + 1);
        (counting - self.point).max(0) as usize
    }

    fn times_ten_to(mut self, power: i32) -> Self {
        if !self.digits.is_empty() {
            self.point += power;
        }
        self
    }

    /// With so many digits behind the point, half of one rounded away from zero.
    fn rounded(mut self, places: usize) -> Self {
        let kept = self.point + places as i32;
        if kept < 0 {
            return Self { is_negative: self.is_negative, digits: Vec::new(), point: 0 };
        }
        let kept = kept as usize;
        if kept < self.digits.len() {
            let is_up = self.digits[kept] >= 5;
            self.digits.truncate(kept);
            if is_up {
                match self.digits.iter().rposition(|&digit| digit < 9) {
                    Some(at) => {
                        self.digits[at] += 1;
                        self.digits[at + 1..].fill(0);
                    }
                    None => {
                        self.digits.fill(0);
                        self.digits.insert(0, 1);
                        self.point += 1;
                    }
                }
            }
        }
        self
    }

    /// The digits before the point, without zeros in front, and exactly so many behind it.
    fn parts(&self, places: usize) -> (String, String) {
        let digit =
            |at: i32| usize::try_from(at).ok().and_then(|at| self.digits.get(at)).map_or('0', |&digit| char::from(b'0' + digit));
        let whole = (0..self.point).map(digit).collect();
        let part = (self.point..self.point + places as i32).map(digit).collect();
        (whole, part)
    }

    /// Without a power of ten, and no digit less than counts.
    pub fn written(&self, decimal: char) -> String {
        self.with_places(self.places(), decimal)
    }

    fn with_places(&self, places: usize, decimal: char) -> String {
        let (whole, part) = self.parts(places);
        let sign = if self.is_negative && !self.is_zero() { "-" } else { "" };
        let whole = if whole.is_empty() { "0" } else { &whole };
        if part.is_empty() { format!("{sign}{whole}") } else { format!("{sign}{whole}{decimal}{part}") }
    }
}

/// What a piece of a code asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    /// `0`, `#` or `?`.
    Digit(char),
    Point,
    Comma,
    Percent,
    /// The letter, and whether a plus is written as well.
    Power(char, bool),
    /// So many letters in a row: `yyyy`, `mm`, `d`, `h`, `s`.
    Time(char, usize),
    /// Hours, minutes or seconds that go on after a whole day, an hour or a minute.
    Elapsed(char, usize),
    HalfDay(bool),
    /// Places above the line, and what is below it.
    Fraction(usize, Below),
    Text,
    Words(String),
    /// A sign of money, and the number Windows has for its language.
    Money(String, Option<u32>),
}

/// What a number is divided by when it is shown as a fraction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Below {
    /// Whatever fits best and has no more digits than that.
    Places(usize),
    Always(u32),
}

/// One of the up to four parts of a code: for what is above zero, below it, zero, and text.
#[derive(Default)]
pub struct Section {
    pub pieces: Vec<Piece>,
    /// Such as `>=100`.
    pub condition: Option<(String, f64)>,
    /// The number Windows has for the language of the names.
    pub language: Option<u32>,
    pub ink: Option<Colour>,
}

/// None when the code asks for something that is not known here.
pub fn sections(code: &str) -> Option<Vec<Section>> {
    let signs: Vec<char> = code.chars().collect();
    let new = Section::default;
    let (mut all, mut at) = (vec![new()], 0);
    while at < signs.len() {
        let section = all.last_mut()?;
        let sign = signs[at];
        let words = |section: &mut Section, more: &str| match section.pieces.last_mut() {
            Some(Piece::Words(words)) => words.push_str(more),
            _ => section.pieces.push(Piece::Words(more.to_owned())),
        };
        let run = signs[at..].iter().take_while(|other| other.eq_ignore_ascii_case(&sign)).count();
        let mut length = 1;
        match sign {
            ';' => all.push(new()),
            '"' => {
                let inner = signs[at + 1..].iter().take_while(|&&sign| sign != '"');
                words(section, &inner.clone().collect::<String>());
                length = inner.count() + 2;
            }
            '\\' => {
                words(section, &signs.get(at + 1).map(char::to_string).unwrap_or_default());
                length = 2;
            }
            // As wide as the next sign.
            '_' => {
                words(section, " ");
                length = 2;
            }
            // Fills the cell with the next sign.
            '*' => length = 2,
            '[' => {
                let inner: String = signs[at + 1..].iter().take_while(|&&sign| sign != ']').collect();
                length = inner.chars().count() + 2;
                let first = inner.chars().next().unwrap_or(' ').to_ascii_lowercase();
                if let Some(money) = inner.strip_prefix('$') {
                    let (money, language) = money.split_once('-').unwrap_or((money, ""));
                    let language = u32::from_str_radix(language, 16).ok().map(|number| number & 0xFFFF);
                    if money.is_empty() {
                        section.language = language.or(section.language);
                    } else {
                        section.pieces.push(Piece::Money(money.to_owned(), language));
                    }
                } else if let Some(ink) = paint::named(&inner) {
                    section.ink = Some(ink);
                } else if ['<', '>', '='].contains(&first) {
                    let split = inner.find(|sign: char| !['<', '>', '='].contains(&sign))?;
                    section.condition = Some((inner[..split].to_owned(), inner[split..].trim().parse().ok()?));
                } else if inner.chars().all(|sign| sign.eq_ignore_ascii_case(&first)) && ['h', 'm', 's'].contains(&first) {
                    section.pieces.push(Piece::Elapsed(first, inner.len()));
                }
            }
            '0' | '#' | '?' => section.pieces.push(Piece::Digit(sign)),
            '.' => section.pieces.push(Piece::Point),
            ',' => section.pieces.push(Piece::Comma),
            '%' => section.pieces.push(Piece::Percent),
            '@' => section.pieces.push(Piece::Text),
            'E' | 'e' if signs.get(at + 1).is_some_and(|next| ['+', '-'].contains(next)) => {
                section.pieces.push(Piece::Power(sign, signs[at + 1] == '+'));
                length = 2;
            }
            'A' | 'a' if starts(&signs[at..], "am/pm") => {
                section.pieces.push(Piece::HalfDay(true));
                length = 5;
            }
            'A' | 'a' if starts(&signs[at..], "a/p") => {
                section.pieces.push(Piece::HalfDay(false));
                length = 3;
            }
            'G' | 'g' if starts(&signs[at..], "general") => {
                section.pieces.push(Piece::Digit('G'));
                length = 7;
            }
            'y' | 'Y' | 'm' | 'M' | 'd' | 'D' | 'h' | 'H' | 's' | 'S' => {
                section.pieces.push(Piece::Time(sign.to_ascii_lowercase(), run));
                length = run;
            }
            // The year, in the East of Asia.
            'e' => {
                section.pieces.push(Piece::Time('y', 4));
                length = run;
            }
            '/' if matches!(section.pieces.last(), Some(Piece::Digit(_)))
                && signs.get(at + 1).is_some_and(|next| "?#0123456789".contains(*next)) =>
            {
                let above = section.pieces.iter().rev().take_while(|piece| matches!(piece, Piece::Digit(_))).count();
                section.pieces.truncate(section.pieces.len() - above);
                let below: String = signs[at + 1..].iter().take_while(|sign| "?#0123456789".contains(**sign)).collect();
                length = 1 + below.len();
                let below = match below.parse() {
                    Ok(number) if number > 0 => Below::Always(number),
                    _ => Below::Places(below.len()),
                };
                section.pieces.push(Piece::Fraction(above, below));
            }
            _ => words(section, &sign.to_string()),
        }
        at += length;
    }
    Some(all)
}

fn starts(signs: &[char], word: &str) -> bool {
    signs.len() >= word.len() && signs.iter().zip(word.chars()).all(|(sign, other)| sign.eq_ignore_ascii_case(&other))
}

pub fn is_time(section: &Section) -> bool {
    section.pieces.iter().any(|piece| matches!(piece, Piece::Time(..) | Piece::Elapsed(..)))
}

/// Whether the code shows a day or a time.
pub fn is_moment(code: &str) -> bool {
    sections(code).is_some_and(|sections| sections.first().is_some_and(is_time))
}

/// Whether the code shows text as it is, whatever is in the cell.
pub fn is_text(code: &str) -> bool {
    code.trim() == "@"
}

/// How a program would show the number, with the signs of `marks`.
pub fn number(digits: &str, code: &str, marks: Marks) -> Option<String> {
    let number = Decimal::read(digits)?;
    if code.is_empty() || code.eq_ignore_ascii_case("general") || is_text(code) {
        return Some(if digits.contains(['e', 'E']) {
            digits.replace('.', &marks.decimal.to_string())
        } else {
            general(digits, marks)
        });
    }
    let sections = sections(code)?;
    let value: f64 = digits.parse().ok()?;
    let (section, is_told) = chosen(&sections, value)?;
    if is_time(section) || section.pieces.contains(&Piece::Text) {
        return None;
    }
    let unsigned = Decimal { is_negative: false, ..number.clone() };
    let is_minus = number.is_negative && !is_told;
    if let Some(shown) = divided(&section.pieces, value.abs()) {
        return Some(if is_minus && !number.is_zero() { format!("-{shown}") } else { shown });
    }
    let (shown, is_zero) = filled(&section.pieces, unsigned, marks)?;
    Some(if is_minus && !is_zero { format!("-{shown}") } else { shown })
}

/// The colour that the code itself gives a number.
pub fn ink(value: f64, code: &str) -> Option<Colour> {
    if !code.contains('[') {
        return None;
    }
    let sections = sections(code)?;
    chosen(&sections, value)?.0.ink
}

/// The number as a whole one and a fraction, if the code asks for one.
fn divided(pieces: &[Piece], value: f64) -> Option<String> {
    const FARTHEST: f64 = 1e15;
    let below = pieces.iter().find_map(|piece| if let Piece::Fraction(_, below) = piece { Some(*below) } else { None })?;
    let digits: Vec<char> =
        pieces.iter().filter_map(|piece| if let Piece::Digit(sign) = piece { Some(*sign) } else { None }).collect();
    if value >= FARTHEST {
        return None;
    }
    let mut whole = if digits.is_empty() { 0 } else { value.trunc() as u64 };
    let (mut above, below) = nearest(value - whole as f64, below);
    if above == below && !digits.is_empty() {
        whole += 1;
        above = 0;
    }
    let has_whole = whole > 0 || digits.contains(&'0') || above == 0;
    let mut out = String::new();
    let mut is_whole_told = false;
    for piece in pieces {
        match piece {
            Piece::Digit(_) if is_whole_told || !has_whole => {}
            Piece::Digit(_) => {
                out += &whole.to_string();
                is_whole_told = true;
            }
            Piece::Fraction(..) if above == 0 && !digits.is_empty() => {}
            Piece::Fraction(..) => out += &format!("{above}/{below}"),
            piece => out += &words_of(std::slice::from_ref(piece), Marks::POINT),
        }
    }
    Some(out.trim().to_owned())
}

/// The fraction that comes nearest, by what stands above its line and below it.
fn nearest(value: f64, below: Below) -> (u64, u64) {
    const MOST_PLACES: usize = 3;
    let above = |below: u64| (value * below as f64).round();
    let most = match below {
        Below::Always(below) => return (above(u64::from(below)) as u64, u64::from(below)),
        Below::Places(places) => 10_u64.pow(places.clamp(1, MOST_PLACES) as u32) - 1,
    };
    let miss = |below: u64| (above(below) / below as f64 - value).abs();
    let (mut best, mut least) = (1, miss(1));
    for below in 2..=most {
        // What is left at the end comes from counting with ones and zeros.
        if miss(below) < least - 1e-12 {
            (best, least) = (below, miss(below));
        }
    }
    (above(best) as u64, best)
}

/// The digits as they are, with another point.
fn general(digits: &str, marks: Marks) -> String {
    if marks.decimal == '.' { digits.to_owned() } else { digits.replace('.', &marks.decimal.to_string()) }
}

/// The part of the code for a number, and whether that part itself tells that the number is below zero.
fn chosen(sections: &[Section], value: f64) -> Option<(&Section, bool)> {
    let is_met = |section: &Section| {
        section.condition.as_ref().is_none_or(|(sign, other)| match sign.as_str() {
            "<" => value < *other,
            "<=" => value <= *other,
            ">" => value > *other,
            ">=" => value >= *other,
            "=" => value == *other,
            _ => value != *other,
        })
    };
    if sections.iter().take(2).any(|section| section.condition.is_some()) {
        let at = sections.iter().take(3).position(is_met)?;
        return Some((&sections[at], false));
    }
    match sections {
        [_, below, ..] if value < 0.0 => Some((below, true)),
        [_, _, zero, ..] if value == 0.0 => Some((zero, false)),
        [first, ..] => Some((first, false)),
        [] => None,
    }
}

/// The number in the places that the code has for digits, and whether nothing but zeros is seen of it.
fn filled(pieces: &[Piece], mut number: Decimal, marks: Marks) -> Option<(String, bool)> {
    let is_digit = |piece: &Piece| matches!(piece, Piece::Digit(_));
    let point = pieces.iter().position(|piece| *piece == Piece::Point).unwrap_or(pieces.len());
    let power = pieces.iter().position(|piece| matches!(piece, Piece::Power(..)));
    let last = pieces.iter().rposition(is_digit);
    let Some(last) = last else {
        return Some((words_of(pieces, marks), false));
    };
    if pieces.contains(&Piece::Digit('G')) {
        let shown = number.written(marks.decimal);
        let word = |piece: &Piece| {
            if *piece == Piece::Digit('G') { shown.clone() } else { words_of(std::slice::from_ref(piece), marks) }
        };
        return Some((pieces.iter().map(word).collect(), number.is_zero()));
    }
    number = number.times_ten_to(2 * pieces.iter().filter(|piece| **piece == Piece::Percent).count() as i32);
    let end = power.unwrap_or(pieces.len());
    let whole_end = point.min(end);
    let whole: Vec<char> =
        pieces[..whole_end].iter().filter_map(|piece| if let Piece::Digit(sign) = piece { Some(*sign) } else { None }).collect();
    let places = pieces.get(whole_end..end).unwrap_or_default().iter().filter(|piece| is_digit(piece)).count();
    // A comma behind the last digit divides by a thousand, one between digits groups them.
    let last_whole = pieces[..whole_end].iter().rposition(is_digit);
    let first_whole = pieces[..whole_end].iter().position(is_digit);
    let between = first_whole.zip(last_whole).map_or(&[][..], |(first, last)| &pieces[first..last]);
    let is_grouped = between.contains(&Piece::Comma);
    let commas = |from: usize| pieces[from..end].iter().take_while(|piece| **piece == Piece::Comma).count();
    let last_part = pieces[..end].iter().rposition(is_digit).filter(|&last| last > whole_end);
    let behind_part = last_part.map_or(end, |last| last + 1);
    let thousands_behind = commas(behind_part);
    let thousands = last_whole.map_or(0, |last| commas(last + 1)) + thousands_behind;
    number = number.times_ten_to(-3 * thousands as i32);
    let mut exponent = 0;
    if power.is_some() && !number.is_zero() {
        let before = whole.len().max(1) as i32;
        exponent = number.point - before;
        number = number.times_ten_to(-exponent);
        let rounded = number.clone().rounded(places);
        // Rounding can bring one digit more: 9.99 is then 1.00 and a power more.
        if rounded.point > before {
            exponent += 1;
            number = number.times_ten_to(-1);
        }
    }
    let number = number.rounded(places);
    let (digits, part) = number.parts(places);
    let least = whole.iter().position(|&sign| sign == '0').map_or(0, |first| whole.len() - first);
    let digits = format!("{}{digits}", "0".repeat(least.saturating_sub(digits.len())));
    let mut out = String::new();
    let mut left = whole.len();
    let mut behind = part.chars().peekable();
    let grouped = |digits: &str, rest: usize| -> String {
        let count = digits.len();
        digits.chars().enumerate().fold(String::new(), |mut out, (at, digit)| {
            out.push(digit);
            let after = count - at - 1 + rest;
            if is_grouped && after > 0 && after.is_multiple_of(3) {
                out.push(marks.group);
            }
            out
        })
    };
    let mut is_power = false;
    for (at, piece) in pieces.iter().enumerate() {
        match piece {
            Piece::Digit(_) if is_power => {
                if pieces[..at].iter().rposition(|piece| matches!(piece, Piece::Power(..))) == Some(at - 1) {
                    let width = pieces[at..=last].iter().filter(|piece| is_digit(piece)).count();
                    out += &format!("{:0width$}", exponent.abs());
                }
            }
            Piece::Digit(sign) if at < whole_end => {
                // The first place takes all digits that have no place of their own.
                let begin = if left == whole.len() { 0 } else { digits.len().saturating_sub(left) };
                let until = digits.len().saturating_sub(left - 1);
                if begin < until {
                    out += &grouped(&digits[begin..until], digits.len() - until);
                } else if *sign == '?' {
                    out.push(' ');
                }
                left -= 1;
            }
            Piece::Digit(sign) => {
                let digit = behind.next().unwrap_or('0');
                let is_needed = digit != '0' || behind.clone().any(|digit| digit != '0');
                match sign {
                    '#' if !is_needed && pieces[at..end].iter().all(|piece| *piece != Piece::Digit('0')) => {}
                    '?' if !is_needed => out.push(' '),
                    _ => out.push(digit),
                }
            }
            Piece::Point if at == point => out.push(marks.decimal),
            Piece::Point => out.push('.'),
            Piece::Comma if at < whole_end || (behind_part..behind_part + thousands_behind).contains(&at) => {}
            Piece::Comma => out.push(','),
            Piece::Percent => out.push('%'),
            Piece::Power(letter, has_plus) => {
                is_power = true;
                out.push(*letter);
                out += if exponent < 0 {
                    "-"
                } else if *has_plus {
                    "+"
                } else {
                    ""
                };
            }
            Piece::Words(words) | Piece::Money(words, _) => out += words,
            Piece::Time(..) | Piece::Elapsed(..) | Piece::HalfDay(_) | Piece::Text | Piece::Fraction(..) => return None,
        }
    }
    Some((out, number.is_zero()))
}

fn words_of(pieces: &[Piece], marks: Marks) -> String {
    pieces.iter().fold(String::new(), |out, piece| match piece {
        Piece::Words(words) | Piece::Money(words, _) => out + words,
        Piece::Percent => out + "%",
        Piece::Point => format!("{out}{}", marks.decimal),
        _ => out,
    })
}

/// The number for programs that count with it: no unit, no groups, no digit less than it has, and the zeros behind the point
/// that the code asks for. Codes that are digits in fixed places, such as `00000`, are kept whole.
pub fn plain(digits: &str, code: &str) -> String {
    let as_it_is = || Decimal::read(digits).map_or_else(|| digits.to_owned(), |number| number.written('.'));
    if code.is_empty() || code.eq_ignore_ascii_case("general") {
        return if digits.contains(['e', 'E']) { as_it_is() } else { digits.to_owned() };
    }
    let (Some(sections), Some(number)) = (sections(code), Decimal::read(digits)) else { return as_it_is() };
    let Some((section, _)) = digits.parse().ok().and_then(|value| chosen(&sections, value)) else { return as_it_is() };
    let point = section.pieces.iter().position(|piece| *piece == Piece::Point).unwrap_or(section.pieces.len());
    let zeros = |pieces: &[Piece]| pieces.iter().filter(|piece| **piece == Piece::Digit('0')).count();
    let is_other = section.pieces.iter().any(|piece| matches!(piece, Piece::Power(..) | Piece::Percent | Piece::Fraction(..)));
    if zeros(&section.pieces[..point]) > 1 && !is_other && number.places() == 0 && point == section.pieces.len() {
        let marks = Marks::POINT;
        return self::number(digits, code, marks).map_or_else(as_it_is, |shown| shown.trim().to_owned());
    }
    if section.pieces.contains(&Piece::Percent) {
        let places = zeros(&section.pieces[point..]).max(number.clone().times_ten_to(2).places());
        return format!("{}%", number.times_ten_to(2).with_places(places, '.'));
    }
    let places = if is_other { 0 } else { zeros(&section.pieces[point..]) };
    number.with_places(number.places().max(places), '.')
}

/// The shortest digits that mean this number.
pub fn digits(value: f64) -> String {
    let size = value.abs();
    if size != 0.0 && !(1e-7..1e21).contains(&size) { format!("{value:e}") } else { value.to_string() }
}

/// The number times so many tens.
pub fn shifted(digits: &str, power: i32) -> Option<String> {
    Some(Decimal::read(digits)?.times_ten_to(power).written('.'))
}

pub struct Day {
    pub year: i64,
    pub month: u32,
    pub day: u32,
}

/// The day so many days after 30 December 1899, where spreadsheets begin to count.
pub fn day(number: i64) -> Day {
    // Counted from 1 March of the year 0, so that a leap day ends its year.
    let days = number + 693_899;
    let era = days.div_euclid(146_097);
    let of_era = days.rem_euclid(146_097);
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    Day { year: year + era * 400 + i64::from(month <= 2), month: month as u32, day: day as u32 }
}

/// The number of a day, if there is such a day.
pub fn number_of(year: i64, month: u32, day: u32) -> Option<i64> {
    const LENGTHS: [u32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let is_leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let length = LENGTHS.get(month.checked_sub(1)? as usize)? + u32::from(month == 2 && is_leap);
    if day == 0 || day > length {
        return None;
    }
    let from_march = if month > 2 { year } else { year - 1 };
    let era = from_march.div_euclid(400);
    let of_era = from_march.rem_euclid(400);
    let month = i64::from(if month > 2 { month - 3 } else { month + 9 });
    let of_year = (153 * month + 2) / 5 + i64::from(day) - 1;
    Some(era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 693_899)
}

const DAY: i64 = 86_400_000;

/// A moment as whole days and the thousandths of a second after them.
fn split(moment: f64) -> (i64, i64) {
    let all = (moment * DAY as f64).round();
    let all = if all.is_finite() { all as i64 } else { 0 };
    (all.div_euclid(DAY), all.rem_euclid(DAY))
}

/// The day as programs name it for whom 1900 was a leap year.
fn shown_day(number: i64) -> Day {
    match number {
        60 => Day { year: 1900, month: 2, day: 29 },
        1..60 => day(number + 1),
        _ => day(number),
    }
}

/// `2026-12-25`, `2026-12-25T14:30:00` or `14:30:00`.
pub fn iso(moment: f64) -> String {
    let (days, rest) = split(moment);
    let Day { year, month, day } = shown_day(days);
    let date = format!("{year:04}-{month:02}-{day:02}");
    let thousandths = if rest % 1000 == 0 { String::new() } else { format!(".{:03}", rest % 1000) };
    let time = format!("{:02}:{:02}:{:02}{thousandths}", rest / 3_600_000, rest / 60_000 % 60, rest / 1000 % 60);
    match (days, rest) {
        (_, 0) if days != 0 => date,
        (0, _) => time,
        _ => format!("{date}T{time}"),
    }
}

/// Whether the letters `m` at this place are minutes and not a month.
pub fn is_minute(pieces: &[Piece], at: usize) -> bool {
    let is_clock = |piece: &&Piece| matches!(piece, Piece::Time(..) | Piece::Elapsed(..));
    let before = pieces[..at].iter().rfind(is_clock);
    let after = pieces[at + 1..].iter().find(is_clock);
    matches!(before, Some(Piece::Time('h', _) | Piece::Elapsed('h', _)))
        || matches!(after, Some(Piece::Time('s', _) | Piece::Elapsed('s', _)))
}

/// How a program would show the moment.
pub fn moment(value: f64, code: &str) -> String {
    let Some(sections) = sections(code) else { return iso(value) };
    let Some(section) = sections.first().filter(|section| is_time(section)) else { return iso(value) };
    let (names, pieces) = (Names::of(section.language), &section.pieces);
    let (days, rest) = split(value);
    let date = shown_day(days);
    let is_halved = pieces.iter().any(|piece| matches!(piece, Piece::HalfDay(_)));
    let hour = rest / 3_600_000;
    let wide = |number: i64, width: usize| if width > 1 { format!("{number:0width$}") } else { number.to_string() };
    let mut out = String::new();
    let mut at = 0;
    while at < pieces.len() {
        match &pieces[at] {
            Piece::Time('y', 1 | 2) => out += &format!("{:02}", date.year.rem_euclid(100)),
            Piece::Time('y', _) => out += &format!("{:04}", date.year),
            Piece::Time('m', width) if *width < 3 && is_minute(pieces, at) => out += &wide(rest / 60_000 % 60, *width),
            Piece::Time('m', width @ (1 | 2)) => out += &wide(i64::from(date.month), *width),
            Piece::Time('m', width) => out += &names.month(date.month as usize - 1, *width),
            Piece::Time('d', width @ (1 | 2)) => out += &wide(i64::from(date.day), *width),
            Piece::Time('d', width) => out += &names.weekday((days - 1).rem_euclid(7) as usize, *width),
            Piece::Time('h', width) if is_halved => out += &wide((hour + 11) % 12 + 1, *width),
            Piece::Time('h', width) => out += &wide(hour, *width),
            Piece::Time(_, width) => out += &wide(rest / 1000 % 60, *width),
            Piece::Elapsed(unit, width) => {
                let length = match unit {
                    'h' => 3_600_000,
                    'm' => 60_000,
                    _ => 1000,
                };
                out += &wide((days * DAY + rest) / length, *width);
            }
            Piece::HalfDay(is_long) => out += [["A", "P"], ["AM", "PM"]][usize::from(*is_long)][usize::from(hour >= 12)],
            Piece::Point => {
                let places = pieces[at + 1..].iter().take_while(|piece| **piece == Piece::Digit('0')).count();
                out.push('.');
                out += &format!("{:03}", rest % 1000)[..places.min(3)];
                at += places;
            }
            Piece::Comma => out.push(','),
            Piece::Words(words) | Piece::Money(words, _) => out += words,
            Piece::Digit(_) | Piece::Percent | Piece::Power(..) | Piece::Text | Piece::Fraction(..) => {}
        }
        at += 1;
    }
    out.trim().to_owned()
}

/// What months and days are called.
struct Names {
    months: [&'static str; 12],
    /// From Sunday on.
    days: [&'static str; 7],
    /// The first letters of a name that stand for it.
    short: usize,
}

impl Names {
    fn of(language: Option<u32>) -> Self {
        // The lower part of the number is the language, the upper one the country.
        let (months, days, short) = match language.unwrap_or(9) & 0x3FF {
            0x1F => (
                "Ocak Şubat Mart Nisan Mayıs Haziran Temmuz Ağustos Eylül Ekim Kasım Aralık",
                "Pazar Pazartesi Salı Çarşamba Perşembe Cuma Cumartesi",
                3,
            ),
            0x07 => (
                "Januar Februar März April Mai Juni Juli August September Oktober November Dezember",
                "Sonntag Montag Dienstag Mittwoch Donnerstag Freitag Samstag",
                3,
            ),
            0x0C => (
                "janvier février mars avril mai juin juillet août septembre octobre novembre décembre",
                "dimanche lundi mardi mercredi jeudi vendredi samedi",
                4,
            ),
            0x0A => (
                "enero febrero marzo abril mayo junio julio agosto septiembre octubre noviembre diciembre",
                "domingo lunes martes miércoles jueves viernes sábado",
                3,
            ),
            0x16 => (
                "janeiro fevereiro março abril maio junho julho agosto setembro outubro novembro dezembro",
                "domingo segunda-feira terça-feira quarta-feira quinta-feira sexta-feira sábado",
                3,
            ),
            0x10 => (
                "gennaio febbraio marzo aprile maggio giugno luglio agosto settembre ottobre novembre dicembre",
                "domenica lunedì martedì mercoledì giovedì venerdì sabato",
                3,
            ),
            0x19 => (
                "января февраля марта апреля мая июня июля августа сентября октября ноября декабря",
                "воскресенье понедельник вторник среда четверг пятница суббота",
                3,
            ),
            _ => (
                "January February March April May June July August September October November December",
                "Sunday Monday Tuesday Wednesday Thursday Friday Saturday",
                3,
            ),
        };
        let mut names = Self { months: [""; 12], days: [""; 7], short };
        months.split(' ').zip(&mut names.months).for_each(|(name, place)| *place = name);
        days.split(' ').zip(&mut names.days).for_each(|(name, place)| *place = name);
        names
    }

    fn cut(&self, name: &str, length: usize) -> String {
        name.chars().take(length).collect()
    }

    fn month(&self, number: usize, width: usize) -> String {
        let name = self.months.get(number).copied().unwrap_or_default();
        match width {
            3 => self.cut(name, self.short),
            5 => self.cut(name, 1),
            _ => name.to_owned(),
        }
    }

    fn weekday(&self, number: usize, width: usize) -> String {
        let name = self.days[number % 7];
        if width == 3 { self.cut(name, self.short) } else { name.to_owned() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_shown_as_excel_shows_them() {
        for (digits, code, shown) in [
            ("1234.5", "#,##0.00", "1,234.50"),
            ("-1234.567", "#,##0.00", "-1,234.57"),
            ("0.005", "0.00", "0.01"),
            ("0.125", "0%", "13%"),
            ("0.125", "0.0%", "12.5%"),
            ("420", "00000", "00420"),
            ("5321234567", "(000) 000-0000", "(532) 123-4567"),
            ("1500000", "#,##0,", "1,500"),
            ("12345", "0.00E+00", "1.23E+04"),
            ("0.00015", "0.0E+00", "1.5E-04"),
            ("999.9", "0.0E+00", "1.0E+03"),
            ("0", "0.00E+00", "0.00E+00"),
            ("-5", "0;(0)", "(5)"),
            ("0", "0;-0;\"none\"", "none"),
            ("1234.5", "#,##0.00\\ \"₺\"", "1,234.50 ₺"),
            ("1234.5", "[$€-407] #,##0.00", "€ 1,234.50"),
            ("0.5", "#.##", ".5"),
            ("5", "0.0#", "5.0"),
            ("5", "0.##", "5."),
            ("150", "[>100]\"many\";0", "many"),
            ("0.30000000000000004", "General", "0.30000000000000004"),
            ("-0.001", "0.00", "0.00"),
            ("1234567.891", "#,##0.00", "1,234,567.89"),
            ("9999.995", "#,##0.00", "10,000.00"),
            ("1534", "#,##0.0,\"K\"", "1.5K"),
            ("2500000", "0.0,,\"M\"", "2.5M"),
            ("0.5", "# ?/?", "1/2"),
            ("-2.75", "# ??/??", "-2 3/4"),
            ("3.14159", "?/?", "22/7"),
            ("3.14159", "# ???/???", "3 16/113"),
            ("2", "# ?/?", "2"),
            ("0", "# ?/?", "0"),
            ("0.999", "0 ?/?", "1"),
            ("1.3", "# ?/100", "1 30/100"),
            ("-5", "[Red]-0.0;[Blue]0.0", "5.0"),
        ] {
            assert_eq!(number(digits, code, Marks::POINT).as_deref(), Some(shown), "{digits} as {code}");
        }
        assert_eq!(number("1234.5", "#,##0.00", Marks::COMMA).as_deref(), Some("1.234,50"));
        assert_eq!(ink(-5.0, "0;[Red]-0"), Some([255, 0, 0]));
        assert_eq!((ink(5.0, "0;[Red]-0"), ink(5.0, "[Color10]0")), (None, Some([0, 128, 0])));
    }

    #[test]
    fn a_number_for_programs_keeps_every_digit() {
        for (digits, code, shown) in [
            ("1234.567", "#,##0.00 \"kg\"", "1234.567"),
            ("1234.5", "_-* #,##0.00 ₺_-", "1234.50"),
            ("420", "00000", "00420"),
            ("0.125", "0%", "12.5%"),
            ("0.12", "0%", "12%"),
            ("1.5e-7", "General", "0.00000015"),
            ("12345", "0.00E+00", "12345"),
            ("7", "\"TR\"0000", "TR0007"),
            ("0.5", "# ?/?", "0.5"),
        ] {
            assert_eq!(plain(digits, code), shown, "{digits} as {code}");
        }
    }

    #[test]
    fn days_and_times_are_shown_as_excel_shows_them() {
        for (value, code, shown) in [
            (45356.0, "yyyy-mm-dd", "2024-03-05"),
            (45356.0, "dd.mm.yyyy", "05.03.2024"),
            (45356.0, "d/m/yy", "5/3/24"),
            (45356.0, "[$-41F]d mmmm yyyy, dddd;@", "5 Mart 2024, Salı"),
            (45356.0, "mmm d", "Mar 5"),
            (45356.604166666664, "yyyy-mm-dd hh:mm", "2024-03-05 14:30"),
            (45356.604166666664, "h:mm AM/PM", "2:30 PM"),
            (0.25, "hh:mm:ss", "06:00:00"),
            (1.5, "[h]:mm", "36:00"),
            (0.0000289351851851852, "mm:ss.0", "00:02.5"),
            (60.0, "yyyy-mm-dd", "1900-02-29"),
            (1.0, "yyyy-mm-dd", "1900-01-01"),
        ] {
            assert_eq!(moment(value, code), shown, "{value} as {code}");
        }
        assert_eq!([iso(45356.0), iso(45356.5), iso(0.5)], ["2024-03-05", "2024-03-05T12:00:00", "12:00:00"]);
        assert!(
            is_moment("dd/mm/yy")
                && is_moment("[h]:mm")
                && !is_moment("0.00")
                && !is_moment("\"day\" 0")
                && !is_moment("General")
        );
    }

    #[test]
    fn every_day_has_its_number() {
        assert_eq!(number_of(1899, 12, 30), Some(0));
        assert_eq!(number_of(2024, 3, 5), Some(45356));
        for number in (-700_000..3_000_000).step_by(97) {
            let Day { year, month, day } = day(number);
            assert_eq!(number_of(year, month, day), Some(number));
        }
        assert_eq!((number_of(2023, 2, 29), number_of(2024, 13, 1), number_of(2024, 0, 1)), (None, None, None));
    }
}
