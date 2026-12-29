//! How a number is shown: between the codes that Excel has for it and the elements of OpenDocument.

use std::collections::HashMap;
use std::fmt::Write;

use super::super::look::{self, Below, Piece, Section, is_minute, is_time};
use super::super::paint;
use crate::xml::{Element, escaped, quoted};

/// What a number is, by the code that shows it.
#[derive(Clone, Debug, PartialEq)]
pub enum Sort {
    Number,
    Percent,
    /// With the three letters that the world has for the money, if they are known.
    Money(Option<String>),
    Day,
    Time,
    /// Hours that go on after a whole day.
    Elapsed,
    Text,
}

/// The number Windows has for a language, the language and its country.
const LANGUAGES: &str = "\
409 en US, 809 en GB, C09 en AU, 1009 en CA, 1409 en NZ, 1809 en IE, 4009 en IN, 41F tr TR, 407 de DE, 807 de CH, \
C07 de AT, 40C fr FR, 80C fr BE, C0C fr CA, 100C fr CH, C0A es ES, 40A es ES, 80A es MX, 2C0A es AR, 416 pt BR, \
816 pt PT, 410 it IT, 413 nl NL, 813 nl BE, 419 ru RU, 422 uk UA, 43F kk KZ, 42C az AZ, 411 ja JP, 412 ko KR, \
804 zh CN, 404 zh TW, 415 pl PL, 405 cs CZ, 41B sk SK, 40E hu HU, 418 ro RO, 402 bg BG, 408 el GR, 41D sv SE, \
406 da DK, 414 nb NO, 40B fi FI, 425 et EE, 426 lv LV, 427 lt LT, 41A hr HR, 424 sl SI, 401 ar SA, 40D he IL, \
439 hi IN, 421 id ID, 42A vi VN, 41E th TH";

/// Signs of money whose name does not hang on a country.
const MONEY: &str = "₺ TRY, TL TRY, € EUR, £ GBP, ₽ RUB, ₹ INR, ₩ KRW, ₴ UAH, ₸ KZT, ₼ AZN, R$ BRL, zł PLN, Kč CZK, Ft HUF";

fn languages() -> impl Iterator<Item = (u32, &'static str, &'static str)> {
    LANGUAGES.split(", ").filter_map(|told| {
        let mut words = told.split(' ');
        Some((u32::from_str_radix(words.next()?, 16).ok()?, words.next()?, words.next()?))
    })
}

fn money_of(sign: &str, language: Option<u32>) -> Option<String> {
    let name = match (sign, language) {
        ("$", None | Some(0x409)) => "USD",
        ("$", Some(0x1009 | 0xC0C)) => "CAD",
        ("$", Some(0xC09)) => "AUD",
        ("$", Some(0x1409)) => "NZD",
        ("$", Some(0x80A)) => "MXN",
        ("$", Some(0x2C0A)) => "ARS",
        ("¥", Some(0x804)) => "CNY",
        ("¥", Some(0x411)) => "JPY",
        ("kr", Some(0x41D)) => "SEK",
        ("kr", Some(0x406)) => "DKK",
        ("kr", Some(0x414)) => "NOK",
        _ if sign.len() == 3 && sign.bytes().all(|letter| letter.is_ascii_uppercase()) => sign,
        _ => MONEY.split(", ").filter_map(|told| told.split_once(' ')).find(|(known, _)| *known == sign)?.1,
    };
    Some(name.to_owned())
}

fn language_told(language: Option<u32>) -> String {
    let known = language.and_then(|number| languages().find(|(known, ..)| *known == number));
    known
        .map(|(_, language, country)| format!(" number:language=\"{language}\" number:country=\"{country}\""))
        .unwrap_or_default()
}

fn language_of(element: &Element) -> Option<u32> {
    let (language, country) = (element.get("language")?, element.get("country").unwrap_or_default());
    let known = || languages().filter(|(_, known, _)| *known == language);
    known().find(|(.., known)| *known == country).or_else(|| known().next()).map(|(number, ..)| number)
}

/// The styles that show a number as the code does, the last of them under the wanted name; nothing for a code that says
/// nothing or is not understood.
pub fn styles(code: &str, name: &str) -> Option<(String, Sort)> {
    let mut sections = look::sections(code).filter(|_| !code.is_empty())?;
    // The last part can be for text, which is shown as it is anyway.
    if sections.last().is_some_and(|section| section.pieces.contains(&Piece::Text)) {
        sections.pop();
    }
    let Some(first) = sections.first() else {
        let style = format!("<number:text-style style:name=\"{name}\"><number:text-content/></number:text-style>");
        return Some((style, Sort::Text));
    };
    let sort = sort_of(first);
    let has_conditions = sections.iter().take(2).any(|section| section.condition.is_some());
    let conditions: Vec<String> = if has_conditions {
        let told = sections.iter().map_while(|section| section.condition.as_ref());
        told.map(|(sign, value)| format!("value(){}{value}", if sign == "<>" { "!=" } else { sign })).collect()
    } else {
        match sections.len() {
            1 => Vec::new(),
            2 => vec!["value()>=0".to_owned()],
            _ => vec!["value()>0".to_owned(), "value()<0".to_owned()],
        }
    };
    let last = conditions.len().min(sections.len() - 1).min(2);
    let (mut out, mut maps) = (String::new(), String::new());
    for (at, condition) in conditions.iter().take(last).enumerate() {
        out += &style(&sections[at], &format!("{name}P{at}"), " style:volatile=\"true\"", "");
        let _ = write!(maps, "<style:map style:condition=\"{}\" style:apply-style-name=\"{name}P{at}\"/>", quoted(condition));
    }
    out += &style(&sections[last], name, "", &maps);
    Some((out, sort))
}

fn sort_of(section: &Section) -> Sort {
    let has = |is_it: fn(&Piece) -> bool| section.pieces.iter().any(is_it);
    let is_day = |(at, piece): (usize, &Piece)| match piece {
        Piece::Time('y' | 'd', _) => true,
        Piece::Time('m', width) => *width > 2 || !is_minute(&section.pieces, at),
        _ => false,
    };
    let money = section
        .pieces
        .iter()
        .find_map(|piece| if let Piece::Money(sign, language) = piece { Some((sign, *language)) } else { None });
    match money {
        _ if section.pieces.iter().enumerate().any(is_day) => Sort::Day,
        _ if has(|piece| matches!(piece, Piece::Elapsed(..))) => Sort::Elapsed,
        _ if is_time(section) => Sort::Time,
        Some((sign, language)) => Sort::Money(money_of(sign, language)),
        None if has(|piece| *piece == Piece::Percent) => Sort::Percent,
        None => Sort::Number,
    }
}

/// `more` stands in the first tag, and `maps` at the end.
fn style(section: &Section, name: &str, more: &str, maps: &str) -> String {
    let sort = sort_of(section);
    let (kind, inner) = match sort {
        Sort::Day => ("date-style", moment(section)),
        Sort::Time | Sort::Elapsed => ("time-style", moment(section)),
        Sort::Money(_) => ("currency-style", number(section, true)),
        Sort::Percent => ("percentage-style", number(section, false)),
        Sort::Number | Sort::Text => ("number-style", number(section, false)),
    };
    let more = if sort == Sort::Elapsed { format!("{more} number:truncate-on-overflow=\"false\"") } else { more.to_owned() };
    let language = language_told(section.language);
    let ink = section.ink.map(|ink| format!("<style:text-properties fo:color=\"{}\"/>", paint::written(ink))).unwrap_or_default();
    format!("<number:{kind} style:name=\"{name}\"{language}{more}>{ink}{inner}{maps}</number:{kind}>")
}

fn text(words: &str) -> String {
    if words.is_empty() { String::new() } else { format!("<number:text>{}</number:text>", escaped(words)) }
}

fn words_of(pieces: &[Piece]) -> String {
    let word = |piece: &Piece| match piece {
        Piece::Words(words) | Piece::Money(words, _) => words.clone(),
        Piece::Percent => "%".to_owned(),
        Piece::Point => ".".to_owned(),
        Piece::Comma => ",".to_owned(),
        _ => String::new(),
    };
    pieces.iter().map(word).collect()
}

/// The text, and the sign of money in it where the style has a place for one.
fn beside(pieces: &[Piece], has_money: &mut bool) -> String {
    let sign = pieces.iter().position(|piece| matches!(piece, Piece::Money(..))).filter(|_| *has_money);
    let Some((at, Piece::Money(sign, language))) = sign.map(|at| (at, &pieces[at])) else { return text(&words_of(pieces)) };
    *has_money = false;
    format!(
        "{}<number:currency-symbol{}>{}</number:currency-symbol>{}",
        text(&words_of(&pieces[..at])),
        language_told(*language),
        escaped(sign),
        text(&words_of(&pieces[at + 1..]))
    )
}

fn number(section: &Section, mut has_money: bool) -> String {
    let pieces = &section.pieces;
    let is_place = |piece: &Piece| matches!(piece, Piece::Digit(_) | Piece::Fraction(..));
    let Some(first) = pieces.iter().position(|piece| is_place(piece) || *piece == Piece::Point) else {
        let words = beside(pieces, &mut has_money);
        // A style has to say something, if it is that there is nothing.
        return if words.is_empty() { "<number:text/>".to_owned() } else { words };
    };
    let last = pieces.iter().rposition(is_place).unwrap_or(first).max(first);
    let thousands = pieces[last + 1..].iter().take_while(|piece| **piece == Piece::Comma).count();
    let before = beside(&pieces[..first], &mut has_money);
    let body = digits(&pieces[first..=last], thousands);
    format!("{before}{body}{}", beside(&pieces[last + 1 + thousands..], &mut has_money))
}

/// The places of a number, from the first of them to the last.
fn digits(pieces: &[Piece], thousands: usize) -> String {
    let is_digit = |piece: &Piece| matches!(piece, Piece::Digit(_));
    let zeros = |pieces: &[Piece]| {
        let places: Vec<bool> = pieces.iter().filter(|piece| is_digit(piece)).map(|piece| *piece == Piece::Digit('0')).collect();
        (places.len(), places)
    };
    if pieces.contains(&Piece::Digit('G')) {
        return "<number:number number:min-integer-digits=\"1\"/>".to_owned();
    }
    if let Some(Piece::Fraction(above, below)) = pieces.iter().find(|piece| matches!(piece, Piece::Fraction(..))) {
        let (places, whole) = zeros(pieces);
        let whole = if places > 0 {
            format!(" number:min-integer-digits=\"{}\"", usize::from(whole.contains(&true)))
        } else {
            String::new()
        };
        let below = match below {
            Below::Places(places) => format!("number:min-denominator-digits=\"{places}\""),
            Below::Always(number) => format!("number:min-denominator-digits=\"1\" number:denominator-value=\"{number}\""),
        };
        return format!("<number:fraction{whole} number:min-numerator-digits=\"{above}\" {below}/>");
    }
    let power = pieces.iter().position(|piece| matches!(piece, Piece::Power(..)));
    let end = power.unwrap_or(pieces.len());
    let point = pieces[..end].iter().position(|piece| *piece == Piece::Point).unwrap_or(end);
    let whole = &pieces[..point];
    let (places, whole_zeros) = zeros(whole);
    let least = whole_zeros.iter().position(|&is_zero| is_zero).map_or(0, |first| places - first);
    let (decimals, decimal_zeros) = zeros(&pieces[point..end]);
    let least_decimals = decimal_zeros.iter().rposition(|&is_zero| is_zero).map_or(0, |last| last + 1);
    let last_place = whole.iter().rposition(is_digit).unwrap_or(0);
    let commas = whole[last_place..].iter().filter(|piece| **piece == Piece::Comma).count();
    let is_grouped = whole[..last_place].contains(&Piece::Comma);
    let mut out = format!(
        " number:decimal-places=\"{decimals}\" number:min-decimal-places=\"{least_decimals}\" number:min-integer-digits=\"{least}\""
    );
    out += if is_grouped { " number:grouping=\"true\"" } else { "" };
    if let Some(Piece::Power(_, has_plus)) = power.map(|at| &pieces[at]) {
        let (width, _) = zeros(&pieces[end..]);
        let step = if places > least { format!(" number:exponent-interval=\"{places}\"") } else { String::new() };
        return format!(
            "<number:scientific-number{out} number:min-exponent-digits=\"{width}\"{step} number:forced-exponent-sign=\"{has_plus}\"/>"
        );
    }
    if thousands + commas > 0 {
        let _ = write!(out, " number:display-factor=\"1{}\"", "000".repeat(thousands + commas));
    }
    // Words between the digits, by how many of these stand after them.
    let inner: String = whole
        .iter()
        .enumerate()
        .filter_map(|(at, piece)| if let Piece::Words(words) = piece { Some((at, words)) } else { None })
        .map(|(at, words)| {
            let after = whole[at..].iter().filter(|piece| is_digit(piece)).count();
            format!("<number:embedded-text number:position=\"{after}\">{}</number:embedded-text>", escaped(words))
        })
        .collect();
    if inner.is_empty() { format!("<number:number{out}/>") } else { format!("<number:number{out}>{inner}</number:number>") }
}

fn moment(section: &Section) -> String {
    let (pieces, mut out, mut words, mut at) = (&section.pieces, String::new(), String::new(), 0);
    let long = |is_long: bool| if is_long { " number:style=\"long\"" } else { "" };
    while at < pieces.len() {
        let mut element = String::new();
        match &pieces[at] {
            Piece::Time('y', width) => element = format!("<number:year{}/>", long(*width > 2)),
            Piece::Time('d', width) if *width < 3 => element = format!("<number:day{}/>", long(*width > 1)),
            Piece::Time('d', width) => element = format!("<number:day-of-week{}/>", long(*width > 3)),
            Piece::Time('m', width) if *width < 3 && is_minute(pieces, at) => {
                element = format!("<number:minutes{}/>", long(*width > 1))
            }
            Piece::Time('m', width) => {
                let is_name = if *width > 2 { " number:textual=\"true\"" } else { "" };
                element = format!("<number:month{is_name}{}/>", long(*width == 2 || *width == 4));
            }
            Piece::Time('s', width) | Piece::Elapsed('s', width) => {
                let places = match pieces.get(at + 1) {
                    Some(Piece::Point) => pieces[at + 2..].iter().take_while(|piece| **piece == Piece::Digit('0')).count(),
                    _ => 0,
                };
                let more = if places > 0 { format!(" number:decimal-places=\"{places}\"") } else { String::new() };
                element = format!("<number:seconds{}{more}/>", long(*width > 1));
                at += if places > 0 { places + 1 } else { 0 };
            }
            Piece::Time('h', width) | Piece::Elapsed('h', width) => element = format!("<number:hours{}/>", long(*width > 1)),
            Piece::Elapsed(_, width) => element = format!("<number:minutes{}/>", long(*width > 1)),
            Piece::HalfDay(_) => element = "<number:am-pm/>".to_owned(),
            piece => words += &words_of(std::slice::from_ref(piece)),
        }
        if !element.is_empty() {
            out += &text(&std::mem::take(&mut words));
            out += &element;
        }
        at += 1;
    }
    out + &text(&words)
}

/// The code that shows a number as the style does.
pub fn code_of(style: &Element, all: &HashMap<String, Element>) -> Option<String> {
    let own = section(style)?;
    let mut maps = Vec::new();
    for map in style.children().filter(|child| child.is("map")) {
        let (Some(condition), Some(other)) = (map.get("condition"), map.get("apply-style-name").and_then(|name| all.get(name)))
        else {
            continue;
        };
        let Some(condition) = condition.trim().strip_prefix("value()") else { continue };
        let split = condition.find(|sign: char| !['<', '>', '=', '!'].contains(&sign)).unwrap_or(condition.len());
        let (sign, value) = condition.split_at(split);
        let Ok(value) = value.trim().parse::<f64>() else { continue };
        let sign = if sign == "!=" { "<>" } else { sign };
        maps.push((sign, value, section(other)?));
    }
    let shapes: Vec<_> = maps.iter().map(|(sign, value, _)| (*sign, *value)).collect();
    let part = |at: usize| maps[at].2.as_str();
    let is_text = style.is("text-style");
    let code = match shapes[..] {
        [] if own.is_empty() => ";".to_owned(),
        [] => own,
        [(">=", 0.0)] => format!("{};{own}", part(0)),
        [(">", 0.0), ("<", 0.0)] if is_text => format!("{};{};;{own}", part(0), part(1)),
        [(">", 0.0), ("<", 0.0)] => format!("{};{};{own}", part(0), part(1)),
        [("<", 0.0), (">", 0.0)] => format!("{};{};{own}", part(1), part(0)),
        [(">", 0.0), ("<", 0.0), ("=", 0.0)] => format!("{};{};{};{own}", part(0), part(1), part(2)),
        _ => {
            let told = maps.iter().take(2).map(|(sign, value, code)| format!("[{sign}{value}]{code};")).collect::<String>();
            told + &own
        }
    };
    Some(code).filter(|code| !code.is_empty() && code != "General")
}

/// Words as they stand in a code.
fn literal(words: &str, bare: &str) -> String {
    if words.chars().all(|sign| bare.contains(sign)) {
        return words.to_owned();
    }
    if words.contains('"') { words.chars().flat_map(|sign| ['\\', sign]).collect() } else { format!("\"{words}\"") }
}

/// The part of a code for one kind of numbers.
fn section(style: &Element) -> Option<String> {
    let ink = style.child("text-properties").and_then(|about| paint::read(about.get("color")?)).and_then(paint::name_of);
    let ink = ink.map(|name| format!("[{}{}]", name[..1].to_uppercase(), &name[1..])).unwrap_or_default();
    let body = match style.local() {
        "date-style" | "time-style" => moment_code(style),
        "number-style" | "percentage-style" | "currency-style" => {
            let bare = if style.is("percentage-style") { " -()%" } else { " -()" };
            style.children().map(|part| number_code(part, bare)).collect()
        }
        "text-style" => style
            .children()
            .map(|part| if part.is("text-content") { "@".to_owned() } else { literal(&told(part), " ") })
            .collect(),
        _ => return None,
    };
    Some(ink + &body)
}

fn told(part: &Element) -> String {
    if part.is("text") { part.text() } else { String::new() }
}

fn count(part: &Element, name: &str) -> Option<usize> {
    /// Excel takes no more digits.
    const MOST: usize = 30;
    part.get(name).and_then(|count| count.parse::<usize>().ok()).map(|count| count.min(MOST))
}

fn number_code(part: &Element, bare: &str) -> String {
    match part.local() {
        "number" => {
            let is_bare = count(part, "decimal-places").is_none() && part.get("grouping") != Some("true");
            // Without a word on its places a number is shown as it is.
            if is_bare && count(part, "min-integer-digits").unwrap_or(0) < 2 && part.child("embedded-text").is_none() {
                return "General".to_owned();
            }
            whole_code(part) + &decimals_code(part) + &factor_code(part)
        }
        "scientific-number" => {
            let sign = if part.get("forced-exponent-sign") == Some("false") { "E-" } else { "E+" };
            let power = "0".repeat(count(part, "min-exponent-digits").unwrap_or(2).max(1));
            let least = count(part, "min-integer-digits").unwrap_or(1);
            let more = count(part, "exponent-interval").unwrap_or(0).saturating_sub(least);
            let whole = if more > 0 { "#".repeat(more) + &"0".repeat(least) } else { whole_code(part) };
            whole + &decimals_code(part) + sign + &power
        }
        "fraction" => {
            let whole = count(part, "min-integer-digits").map(|least| if least > 0 { "0".repeat(least) } else { "#".to_owned() });
            let above = "?".repeat(count(part, "min-numerator-digits").unwrap_or(1).max(1));
            let below = part.get("denominator-value").filter(|value| value.parse::<u32>().is_ok_and(|value| value > 0));
            let places = || "?".repeat(count(part, "min-denominator-digits").unwrap_or(1).max(1));
            let below = below.map_or_else(places, str::to_owned);
            whole.map(|whole| whole + " ").unwrap_or_default() + &above + "/" + &below
        }
        "currency-symbol" => {
            let sign = part.text();
            if sign.is_empty() || sign.contains([']', '-']) {
                return literal(&sign, " ");
            }
            language_of(part).map_or_else(|| format!("[${sign}]"), |language| format!("[${sign}-{language:X}]"))
        }
        "text" => literal(&part.text(), bare),
        _ => String::new(),
    }
}

fn whole_code(part: &Element) -> String {
    let least = count(part, "min-integer-digits").unwrap_or(0);
    let words: Vec<(usize, String)> = part
        .children()
        .filter(|child| child.is("embedded-text"))
        .filter_map(|child| Some((count(child, "position")?, literal(&child.text(), " -()"))))
        .collect();
    let is_grouped = part.get("grouping") == Some("true");
    let reach = words.iter().map(|(at, _)| at + 1).max().unwrap_or(0);
    let places = least.max(reach).max(if is_grouped { 4 } else { 1 });
    let mut out = String::new();
    // How many places come after this one.
    for after in (0..places).rev() {
        out += words.iter().filter(|(at, _)| *at == after + 1).map(|(_, words)| words.as_str()).collect::<String>().as_str();
        out.push(if after < least { '0' } else { '#' });
        if is_grouped && after > 0 && after.is_multiple_of(3) {
            out.push(',');
        }
    }
    out + &words.iter().filter(|(at, _)| *at == 0).map(|(_, words)| words.as_str()).collect::<String>()
}

fn decimals_code(part: &Element) -> String {
    let places = count(part, "decimal-places").unwrap_or(0);
    if places == 0 {
        return String::new();
    }
    // Older files say in another way that zeros at the end are left out.
    let usual = if part.get("decimal-replacement") == Some("") { 0 } else { places };
    let least = count(part, "min-decimal-places").unwrap_or(usual).min(places);
    format!(".{}{}", "0".repeat(least), "#".repeat(places - least))
}

fn factor_code(part: &Element) -> String {
    let factor = part.get("display-factor").and_then(|factor| factor.parse::<f64>().ok()).filter(|factor| *factor >= 1000.0);
    factor.map(|factor| ",".repeat(((factor.log10() / 3.0).round() as usize).min(5))).unwrap_or_default()
}

fn moment_code(style: &Element) -> String {
    let mut out = String::new();
    let mut is_elapsed = style.get("truncate-on-overflow") == Some("false");
    let mut has_names = false;
    for part in style.children() {
        let is_long = part.get("style") == Some("long");
        let mut clock = |letter: &str| {
            let letters = if is_long { letter.repeat(2) } else { letter.to_owned() };
            if std::mem::take(&mut is_elapsed) { format!("[{letters}]") } else { letters }
        };
        out += &match part.local() {
            "year" => if is_long { "yyyy" } else { "yy" }.to_owned(),
            "month" => {
                let is_name = part.get("textual") == Some("true");
                has_names |= is_name;
                match (is_name, is_long) {
                    (true, true) => "mmmm",
                    (true, false) => "mmm",
                    (false, true) => "mm",
                    (false, false) => "m",
                }
                .to_owned()
            }
            "day" => if is_long { "dd" } else { "d" }.to_owned(),
            "day-of-week" => {
                has_names = true;
                if is_long { "dddd" } else { "ddd" }.to_owned()
            }
            "hours" => clock("h"),
            "minutes" => clock("m"),
            "seconds" => {
                let places = count(part, "decimal-places").unwrap_or(0).min(9);
                let whole = clock("s");
                if places > 0 { format!("{whole}.{}", "0".repeat(places)) } else { whole }
            }
            "am-pm" => "AM/PM".to_owned(),
            "text" => literal(&part.text(), " .,-/:()"),
            _ => String::new(),
        };
    }
    let language = language_of(style).filter(|_| has_names).map(|language| format!("[$-{language:X}]")).unwrap_or_default();
    language + &out
}

#[cfg(test)]
mod tests {
    use super::super::super::look::{Marks, moment as shown_moment, number as shown_number};
    use super::*;

    fn there_and_back(code: &str) -> String {
        let (xml, _) = styles(code, "N1").unwrap();
        let all = Element::read(&format!("<a>{xml}</a>")).unwrap();
        let all: HashMap<String, Element> =
            all.children().map(|style| (style.get("name").unwrap().to_owned(), style.clone())).collect();
        code_of(&all["N1"], &all).unwrap_or_default()
    }

    #[test]
    fn numbers_look_the_same_after_going_through_a_style() {
        for code in [
            "0",
            "0.00",
            "#,##0",
            "#,##0.00",
            "0.0#",
            "0.##",
            "#",
            "#,###",
            "00000",
            "0%",
            "0.00%",
            "0.0 %",
            "0.00E+00",
            "##0.0E+0",
            "# ?/?",
            "# ??/??",
            "# ?/8",
            "?/?",
            "0.0,",
            "#,##0,",
            "#,##0.0,,\"M\"",
            "(000) 000-0000",
            "\"TR\"0000",
            "0;(0)",
            "0;-0;\"none\"",
            "0.00;[Red]-0.00",
            "[Red]0;[Blue]-0;[Color10]\"zero\"",
            "[>100]\"many\";0",
            "[<10]\"few\";[<100]\"some\";\"many\"",
            "[$₺-41F]#,##0.00",
            "#,##0.00\\ [$€-407]",
            "[$$-409]#,##0.00;[Red]-[$$-409]#,##0.00",
            "_-* #,##0.00\\ \"₺\"_-;-* #,##0.00\\ \"₺\"_-;_-* \"-\"??\\ \"₺\"_-;_-@_-",
            "0.00\" kg\"",
            "0\" \"\"x\"",
            "General",
            "0;-0;;@",
            "General\" kg\"",
            "\"a.b,c%\"0",
        ] {
            let back = there_and_back(code);
            for digits in
                ["0", "1", "-1", "0.5", "-0.125", "7.25", "12", "99.5", "150", "1234.567", "-98765.4", "5321234567", "0.00015"]
            {
                let [one, other] = [code, &back].map(|code| {
                    shown_number(digits, code, Marks::POINT).map(|shown| shown.split_whitespace().collect::<Vec<_>>().join(" "))
                });
                assert_eq!(one, other, "{digits} as {code}, which became {back}");
            }
        }
    }

    #[test]
    fn days_look_the_same_after_going_through_a_style() {
        for code in [
            "yyyy-mm-dd",
            "dd.mm.yyyy",
            "d/m/yy",
            "[$-41F]d mmmm yyyy, dddd;@",
            "mmm d",
            "yyyy-mm-dd\\Thh:mm:ss",
            "h:mm AM/PM",
            "[h]:mm",
            "[mm]:ss",
            "mm:ss.0",
            "hh:mm:ss.000",
            "yyyy\"年\"m\"月\"d\"日\"",
            "ddd dd mmm",
            "hh:mm",
            "[$-407]dd. mmm yy hh:mm",
        ] {
            let back = there_and_back(code);
            for value in [45356.0, 45356.604166666664, 0.25, 1.5, 0.0000289351851851852, 40000.123456] {
                assert_eq!(shown_moment(value, code), shown_moment(value, &back), "{value} as {code}, which became {back}");
            }
        }
    }

    #[test]
    fn a_number_is_told_by_what_it_is() {
        for (code, sort) in [
            ("0.00", Sort::Number),
            ("0%", Sort::Percent),
            ("[$₺-41F]#,##0.00", Sort::Money(Some("TRY".into()))),
            ("#,##0.00\\ [$X]", Sort::Money(None)),
            ("dd.mm.yyyy", Sort::Day),
            ("mmm", Sort::Day),
            ("hh:mm", Sort::Time),
            ("[h]:mm", Sort::Elapsed),
            ("@", Sort::Text),
        ] {
            assert_eq!(styles(code, "N").unwrap().1, sort, "{code}");
        }
        assert_eq!(styles("", "N"), None);
    }

    #[test]
    fn styles_of_other_programs_are_understood() {
        // As LibreOffice writes its own format for money below zero, and for places that need not be filled.
        let styles = "<a><number:currency-style style:name='N1P0' style:volatile='true'><number:currency-symbol number:language='tr' number:country='TR'>₺</number:currency-symbol>\
             <number:number number:decimal-places='2' loext:min-decimal-places='2' number:min-integer-digits='1' number:grouping='true'/></number:currency-style>\
             <number:currency-style style:name='N1'><style:text-properties fo:color='#ff0000'/><number:text>-</number:text>\
             <number:currency-symbol number:language='tr' number:country='TR'>₺</number:currency-symbol>\
             <number:number number:decimal-places='2' loext:min-decimal-places='2' number:min-integer-digits='1' number:grouping='true'/>\
             <style:map style:condition='value()&gt;=0' style:apply-style-name='N1P0'/></number:currency-style>\
             <number:number-style style:name='N2'><number:number number:decimal-places='2' number:decimal-replacement='' number:min-integer-digits='1'/></number:number-style>\
             <number:number-style style:name='N3'><number:number number:min-integer-digits='1'/></number:number-style></a>";
        let all: HashMap<String, Element> = Element::read(styles)
            .unwrap()
            .children()
            .map(|style| (style.get("name").unwrap().to_owned(), style.clone()))
            .collect();
        assert_eq!(code_of(&all["N1"], &all).as_deref(), Some("[$₺-41F]#,##0.00;[Red]-[$₺-41F]#,##0.00"));
        assert_eq!(code_of(&all["N2"], &all).as_deref(), Some("0.##"));
        assert_eq!(code_of(&all["N3"], &all), None);
    }
}
