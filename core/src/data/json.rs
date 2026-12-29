//! Reads JSON as it is found in files, JSON Lines and comments in it included, and writes it as `JSON.stringify` does.

use std::rc::Rc;

use super::{BROKEN_LETTERS, COMMENTS, DEEPEST, Data, Map, TWINS, Tree, lose, without_twins};
use crate::error::{Result, damaged};

struct Reader<'a> {
    text: &'a str,
    at: usize,
    depth: usize,
    losses: Vec<String>,
}

pub fn read(text: &str) -> Result<Tree> {
    let mut reader = Reader { text, at: 0, depth: 0, losses: Vec::new() };
    let mut all = Vec::new();
    while reader.next()?.is_some() {
        all.push(reader.value()?);
    }
    let data = match all.len() {
        0 => return damaged("there is no value in it"),
        1 => all.remove(0),
        // One value on each line, as programs write their logs.
        _ => Data::List(all),
    };
    Ok(Tree { data, losses: reader.losses })
}

/// Whether JSON takes these signs as a number.
pub fn is_number(text: &str) -> bool {
    let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
    let rest = text.strip_prefix('-').unwrap_or(text);
    let whole = digits(rest);
    if whole == 0 || whole > 1 && rest.starts_with('0') {
        return false;
    }
    let mut rest = &rest[whole..];
    if let Some(part) = rest.strip_prefix('.') {
        let count = digits(part);
        if count == 0 {
            return false;
        }
        rest = &part[count..];
    }
    if let Some(power) = rest.strip_prefix(['e', 'E']) {
        let power = power.strip_prefix(['+', '-']).unwrap_or(power);
        return digits(power) > 0 && digits(power) == power.len();
    }
    rest.is_empty()
}

impl<'a> Reader<'a> {
    fn wrong<T>(&self, what: &str) -> Result<T> {
        let line = self.text[..self.at].matches('\n').count() + 1;
        damaged(format!("{what} in line {line}"))
    }

    /// The next sign that means something, which is not passed.
    fn next(&mut self) -> Result<Option<char>> {
        loop {
            let rest = &self.text[self.at..];
            let rest = rest.trim_start_matches(|sign: char| sign.is_whitespace() || matches!(sign, '\u{FEFF}' | '\u{1E}'));
            self.at = self.text.len() - rest.len();
            let length = if rest.starts_with("//") {
                rest.find('\n').unwrap_or(rest.len())
            } else if rest.starts_with("/*") {
                match rest.find("*/") {
                    Some(end) => end + 2,
                    None => return self.wrong("a comment has no end"),
                }
            } else {
                return Ok(rest.chars().next());
            };
            self.at += length;
            lose(&mut self.losses, COMMENTS);
        }
    }

    /// The next sign inside of a list or a map.
    fn inner(&mut self) -> Result<char> {
        match self.next()? {
            Some(sign) => Ok(sign),
            None => self.wrong("the file ends inside of a value"),
        }
    }

    fn value(&mut self) -> Result<Data> {
        match self.inner()? {
            '{' => self.deeper(Self::map),
            '[' => self.deeper(Self::list),
            '"' => Ok(Data::Text(self.string()?)),
            _ => self.word(),
        }
    }

    fn deeper(&mut self, read: fn(&mut Self) -> Result<Data>) -> Result<Data> {
        if self.depth == DEEPEST {
            return self.wrong("values are nested too deep");
        }
        self.depth += 1;
        self.at += 1;
        let data = read(self);
        self.depth -= 1;
        data
    }

    /// Passes the comma before the next value, or the sign that ends them all. A comma before the end does no harm.
    fn goes_on(&mut self, end: char, is_first: bool) -> Result<bool> {
        let mut sign = self.inner()?;
        if sign == ',' && !is_first {
            self.at += 1;
            sign = self.inner()?;
        } else if sign != end && !is_first {
            return self.wrong("a comma is missing");
        }
        self.at += usize::from(sign == end);
        Ok(sign != end)
    }

    fn list(&mut self) -> Result<Data> {
        let mut list = Vec::new();
        while self.goes_on(']', list.is_empty())? {
            list.push(self.value()?);
        }
        Ok(Data::List(list))
    }

    fn map(&mut self) -> Result<Data> {
        let mut map = Map::new();
        while self.goes_on('}', map.is_empty())? {
            if self.inner()? != '"' {
                return self.wrong("a name without quotation marks stands");
            }
            let name = self.string()?;
            if self.inner()? != ':' {
                return self.wrong("a colon is missing");
            }
            self.at += 1;
            map.push((name, self.value()?));
        }
        if without_twins(&mut map) {
            lose(&mut self.losses, TWINS);
        }
        Ok(Data::Map(map))
    }

    fn word(&mut self) -> Result<Data> {
        let rest = &self.text[self.at..];
        let is_part = |sign: char| sign.is_alphanumeric() || ['+', '-', '.', '_'].contains(&sign);
        let word = &rest[..rest.find(|sign| !is_part(sign)).unwrap_or(rest.len())];
        let data = match word {
            "null" => Data::Null,
            "true" => Data::Truth(true),
            "false" => Data::Truth(false),
            // Python writes them, though the standard has no such numbers.
            "NaN" | "Infinity" | "-Infinity" => Data::text(word),
            number if is_number(number) => Data::Number(number.into()),
            _ => return self.wrong("something that is no value stands"),
        };
        self.at += word.len();
        Ok(data)
    }

    fn string(&mut self) -> Result<Rc<str>> {
        self.at += 1;
        let rest = &self.text[self.at..];
        let Some(end) = rest.find(['"', '\\']) else { return self.wrong("a text has no end") };
        if rest[end..].starts_with('"') {
            self.at += end + 1;
            return Ok(rest[..end].into());
        }
        let mut out = String::new();
        loop {
            let rest = &self.text[self.at..];
            let Some(end) = rest.find(['"', '\\']) else { return self.wrong("a text has no end") };
            out += &rest[..end];
            self.at += end + 1;
            if rest[end..].starts_with('"') {
                return Ok(out.into());
            }
            let sign = rest[end + 1..].chars().next().unwrap_or(' ');
            self.at += sign.len_utf8().min(rest.len() - end - 1);
            match sign {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'b' => out.push('\u{8}'),
                'f' => out.push('\u{C}'),
                'u' => out.push(self.numbered()?),
                sign @ ('"' | '\\' | '/') => out.push(sign),
                _ => return self.wrong("a sign behind a backslash means nothing"),
            }
        }
    }

    fn code(&self, at: usize) -> Option<u32> {
        let code = self.text.get(at..at + 4)?;
        code.bytes().all(|digit| digit.is_ascii_hexdigit()).then(|| u32::from_str_radix(code, 16).ok())?
    }

    /// The letter of `00e7`, or of two halves of a letter one after the other.
    fn numbered(&mut self) -> Result<char> {
        let Some(code) = self.code(self.at) else { return self.wrong("a letter has no right number") };
        self.at += 4;
        let second = self.text[self.at..].starts_with("\\u").then(|| self.code(self.at + 2)).flatten();
        if let (0xD800..0xDC00, Some(second @ 0xDC00..0xE000)) = (code, second) {
            self.at += 6;
            return Ok(char::from_u32(0x1_0000 + ((code - 0xD800) << 10) + second - 0xDC00).unwrap_or_default());
        }
        Ok(char::from_u32(code).unwrap_or_else(|| {
            lose(&mut self.losses, BROKEN_LETTERS);
            char::REPLACEMENT_CHARACTER
        }))
    }
}

/// With each value on a line of its own, two spaces deeper than what it is in.
pub fn write(data: &Data) -> String {
    let mut out = String::new();
    put(data, Some(0), &mut out);
    out
}

/// On one line.
pub fn write_short(data: &Data) -> String {
    let mut out = String::new();
    put(data, None, &mut out);
    out
}

fn put(data: &Data, depth: Option<usize>, out: &mut String) {
    let inner = depth.map(|depth| depth + 1);
    let line = |depth: Option<usize>, out: &mut String| {
        if let Some(depth) = depth {
            out.push('\n');
            out.extend(std::iter::repeat_n("  ", depth));
        }
    };
    match data {
        Data::Null => *out += "null",
        Data::Truth(is) => *out += if *is { "true" } else { "false" },
        Data::Number(number) => *out += number,
        Data::Text(text) => put_text(text, out),
        Data::List(list) if list.is_empty() => *out += "[]",
        Data::Map(map) if map.is_empty() => *out += "{}",
        Data::List(list) => {
            for (at, value) in list.iter().enumerate() {
                out.push(if at == 0 { '[' } else { ',' });
                line(inner, out);
                put(value, inner, out);
            }
            line(depth, out);
            out.push(']');
        }
        Data::Map(map) => {
            for (at, (name, value)) in map.iter().enumerate() {
                out.push(if at == 0 { '{' } else { ',' });
                line(inner, out);
                put_text(name, out);
                *out += if depth.is_some() { ": " } else { ":" };
                put(value, inner, out);
            }
            line(depth, out);
            out.push('}');
        }
    }
}

pub fn put_text(text: &str, out: &mut String) {
    out.push('"');
    for letter in text.chars() {
        match letter {
            '"' => *out += "\\\"",
            '\\' => *out += "\\\\",
            '\n' => *out += "\\n",
            '\r' => *out += "\\r",
            '\t' => *out += "\\t",
            '\u{8}' => *out += "\\b",
            '\u{C}' => *out += "\\f",
            '\0'..='\u{1F}' => *out += &format!("\\u{:04x}", u32::from(letter)),
            _ => out.push(letter),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_known_by_the_standard() {
        for number in ["0", "-0", "12", "1.50", "1e5", "-1.5E-07", "12345678901234567890"] {
            assert!(is_number(number), "{number}");
        }
        for other in ["", "-", "00420", "1.", ".5", "+1", "1e", "1e+", "0x1", "1 ", "NaN", "1.2.3", "٤"] {
            assert!(!is_number(other), "{other}");
        }
    }

    #[test]
    fn it_is_written_as_programs_write_it() {
        let text = "{\n  \"a\": [\n    1.50,\n    {\n      \"b\": \"ş\\n\\u0001\\\"\"\n    }\n  ],\n  \"c\": [],\n  \"d\": {}\n}";
        let data = read(text).unwrap().data;
        assert_eq!(write(&data), text);
        assert_eq!(write_short(&data), "{\"a\":[1.50,{\"b\":\"ş\\n\\u0001\\\"\"}],\"c\":[],\"d\":{}}");
    }

    #[test]
    fn what_files_have_beside_the_standard_is_read() {
        let tree = read("// a\n{\"a\": 1, /* b */ \"a\": \"\\ud83d\\ude00\\u00e7\\/\", \"b\": [NaN, 2,],}\n").unwrap();
        assert_eq!(write_short(&tree.data), "{\"a\":\"😀ç/\",\"b\":[\"NaN\",2]}");
        assert_eq!(tree.losses, [COMMENTS, TWINS]);
        assert_eq!(write_short(&read("{\"a\":1}\n{\"a\":2}\r\n\n").unwrap().data), "[{\"a\":1},{\"a\":2}]");
        assert_eq!(read("\"\\ud83d\"").unwrap().losses, [BROKEN_LETTERS]);
    }

    #[test]
    fn broken_files_are_refused_with_the_line() {
        for text in [
            "",
            "{",
            "[1",
            "[1 2]",
            "{\"a\" 1}",
            "{a:1}",
            "\"a",
            "\"\\",
            "\"\\u12",
            "tru",
            "{\"a\":}",
            "[,]",
            "/* a",
            "{\"a\":1]",
            "\"\\ç\"",
            "\"\\u00é",
        ] {
            assert!(read(text).is_err(), "{text}");
        }
        assert!(read(&"[".repeat(100_000)).is_err());
        assert!(read("[1,\n2,\nx]").unwrap_err().to_string().contains("line 3"));
    }
}
