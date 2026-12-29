//! PDF objects and the parser for them, used for files and for page content alike.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

/// Deeper nesting than any program writes; it keeps a hostile file from using up the stack.
const MAX_DEPTH: usize = 64;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Object {
    #[default]
    Null,
    Bool(bool),
    Number(f64),
    Name(Rc<str>),
    String(Rc<[u8]>),
    Array(Rc<[Object]>),
    Dict(Dict),
    Stream(Rc<Stream>),
    Reference(u32),
}

pub type Dict = Rc<HashMap<String, Object>>;

#[derive(Debug, PartialEq)]
pub struct Stream {
    pub dict: Dict,
    /// Where the bytes lie in the file, still encoded.
    pub data: Range<usize>,
}

impl Object {
    pub fn number(&self) -> Option<f64> {
        if let Self::Number(value) = self { Some(*value) } else { None }
    }

    pub fn name(&self) -> Option<&str> {
        if let Self::Name(name) = self { Some(name) } else { None }
    }

    pub fn string(&self) -> Option<&[u8]> {
        if let Self::String(bytes) = self { Some(bytes) } else { None }
    }

    pub fn array(&self) -> Option<&[Self]> {
        if let Self::Array(items) = self { Some(items) } else { None }
    }

    /// The dictionary itself or the one in front of a stream.
    pub fn dict(&self) -> Option<&Dict> {
        match self {
            Self::Dict(dict) => Some(dict),
            Self::Stream(stream) => Some(&stream.dict),
            _ => None,
        }
    }
}

/// Letters without a meaning stand for the bytes of a name that is not UTF-8, so that it can be written as it was.
const LONE: u32 = 0xF700;

fn lone_letter(byte: u8) -> char {
    if byte.is_ascii() { char::from(byte) } else { char::from_u32(LONE + u32::from(byte)).unwrap_or_default() }
}

pub fn lone_byte(letter: char) -> Option<u8> {
    u8::try_from(u32::from(letter).checked_sub(LONE)?).ok().filter(|byte| !byte.is_ascii())
}

/// A name as people read it.
pub fn readable(name: &str) -> String {
    name.chars().map(|letter| lone_byte(letter).map_or(letter, char::from)).collect()
}

#[derive(Debug, PartialEq)]
pub enum Token {
    Object(Object),
    /// An operator of page content, or a word like `obj` in a file.
    Keyword(Vec<u8>),
}

pub struct Parser<'a> {
    pub data: &'a [u8],
    pub at: usize,
    /// Whether `12 0 R` is a reference. Page content has none.
    references: bool,
}

fn is_space(byte: u8) -> bool {
    matches!(byte, 0 | 9 | 10 | 12 | 13 | 32)
}

fn is_delimiter(byte: u8) -> bool {
    matches!(byte, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

fn hex(byte: u8) -> Option<u8> {
    char::from(byte).to_digit(16).map(|digit| digit as u8)
}

impl<'a> Parser<'a> {
    pub fn file(data: &'a [u8], at: usize) -> Self {
        Self { data, at, references: true }
    }

    pub fn content(data: &'a [u8]) -> Self {
        Self { data, at: 0, references: false }
    }

    fn peek(&self) -> Option<u8> {
        self.data.get(self.at).copied()
    }

    pub fn skip_space(&mut self) {
        while let Some(byte) = self.peek() {
            if byte == b'%' {
                while self.peek().is_some_and(|byte| byte != b'\n' && byte != b'\r') {
                    self.at += 1;
                }
            } else if is_space(byte) {
                self.at += 1;
            } else {
                break;
            }
        }
    }

    /// The next object or word, `None` at the end. Stray closing brackets are skipped, as other readers do.
    pub fn next_token(&mut self) -> Option<Token> {
        self.token(0)
    }

    pub fn object(&mut self) -> Option<Object> {
        if let Token::Object(object) = self.next_token()? { Some(object) } else { None }
    }

    pub fn keyword(&mut self, word: &[u8]) -> bool {
        let start = self.at;
        let found = matches!(self.next_token(), Some(Token::Keyword(found)) if found == word);
        if !found {
            self.at = start;
        }
        found
    }

    fn token(&mut self, depth: usize) -> Option<Token> {
        loop {
            self.skip_space();
            let object = match self.peek()? {
                b'/' => self.name(),
                b'(' => self.literal_string(),
                b'<' if self.data.get(self.at + 1) == Some(&b'<') => {
                    self.at += 2;
                    self.dict(depth + 1)?
                }
                b'<' => self.hex_string(),
                b'[' => {
                    self.at += 1;
                    self.array(depth + 1)?
                }
                b')' | b'>' | b']' | b'{' | b'}' => {
                    self.at += 1;
                    continue;
                }
                b'+' | b'-' | b'.' | b'0'..=b'9' => self.number(),
                _ => return Some(self.word()),
            };
            return Some(Token::Object(object));
        }
    }

    fn word(&mut self) -> Token {
        let start = self.at;
        while self.peek().is_some_and(|byte| !is_space(byte) && !is_delimiter(byte)) {
            self.at += 1;
        }
        match &self.data[start..self.at] {
            b"true" => Token::Object(Object::Bool(true)),
            b"false" => Token::Object(Object::Bool(false)),
            b"null" => Token::Object(Object::Null),
            word => Token::Keyword(word.to_vec()),
        }
    }

    fn number(&mut self) -> Object {
        let value = self.plain_number();
        if self.references && value.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(&value) {
            let after = self.at;
            if self.generation_and_r() {
                return Object::Reference(value as u32);
            }
            self.at = after;
        }
        Object::Number(value)
    }

    /// Reads what programs really write: `--5` and `1.2.3` occur, and other readers take them as far as they make sense.
    fn plain_number(&mut self) -> f64 {
        let (mut value, mut scale, mut negative, mut fraction) = (0.0, 1.0, false, false);
        while let Some(byte) = self.peek() {
            match byte {
                b'0'..=b'9' if fraction => {
                    scale /= 10.0;
                    value += f64::from(byte - b'0') * scale;
                }
                b'0'..=b'9' => value = value * 10.0 + f64::from(byte - b'0'),
                b'.' => {
                    if fraction {
                        scale = 0.0;
                    }
                    fraction = true;
                }
                b'-' => negative = true,
                b'+' => {}
                _ => break,
            }
            self.at += 1;
        }
        let value = if value.is_finite() { value } else { 0.0 };
        if negative { -value } else { value }
    }

    fn generation_and_r(&mut self) -> bool {
        let digits_from = |parser: &mut Self| {
            let start = parser.at;
            while parser.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                parser.at += 1;
            }
            parser.at > start
        };
        self.skip_space();
        if !digits_from(self) {
            return false;
        }
        self.skip_space();
        let ends = self.data.get(self.at + 1).is_none_or(|byte| is_space(*byte) || is_delimiter(*byte));
        let found = self.peek() == Some(b'R') && ends;
        self.at += usize::from(found);
        found
    }

    fn name(&mut self) -> Object {
        self.at += 1;
        let mut bytes = Vec::new();
        while let Some(byte) = self.peek().filter(|byte| !is_space(*byte) && !is_delimiter(*byte)) {
            self.at += 1;
            let escaped =
                (byte == b'#').then(|| Some(hex(*self.data.get(self.at)?)? << 4 | hex(*self.data.get(self.at + 1)?)?)).flatten();
            if escaped.is_some() {
                self.at += 2;
            }
            bytes.push(escaped.unwrap_or(byte));
        }
        // Names are UTF-8 by agreement; older programs wrote single bytes.
        let text =
            String::from_utf8(bytes).unwrap_or_else(|error| error.as_bytes().iter().map(|byte| lone_letter(*byte)).collect());
        Object::Name(text.into())
    }

    fn literal_string(&mut self) -> Object {
        self.at += 1;
        let mut bytes = Vec::new();
        let mut open = 1;
        while let Some(byte) = self.peek() {
            self.at += 1;
            match byte {
                b'(' => open += 1,
                b')' => {
                    open -= 1;
                    if open == 0 {
                        break;
                    }
                }
                b'\\' => {
                    bytes.extend(self.escape());
                    continue;
                }
                b'\r' => {
                    self.at += usize::from(self.peek() == Some(b'\n'));
                    bytes.push(b'\n');
                    continue;
                }
                _ => {}
            }
            bytes.push(byte);
        }
        Object::String(bytes.into())
    }

    fn escape(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.at += 1;
        Some(match byte {
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'b' => 8,
            b'f' => 12,
            b'\n' => return None,
            b'\r' => {
                self.at += usize::from(self.peek() == Some(b'\n'));
                return None;
            }
            b'0'..=b'7' => {
                let mut value = u32::from(byte - b'0');
                for _ in 0..2 {
                    let Some(digit) = self.peek().filter(|byte| matches!(byte, b'0'..=b'7')) else { break };
                    value = value * 8 + u32::from(digit - b'0');
                    self.at += 1;
                }
                value as u8
            }
            other => other,
        })
    }

    fn hex_string(&mut self) -> Object {
        self.at += 1;
        let mut digits = Vec::new();
        while let Some(byte) = self.peek() {
            self.at += 1;
            if byte == b'>' {
                break;
            }
            digits.extend(hex(byte));
        }
        Object::String(digits.chunks(2).map(|pair| pair[0] << 4 | pair.get(1).unwrap_or(&0)).collect())
    }

    fn array(&mut self, depth: usize) -> Option<Object> {
        if depth > MAX_DEPTH {
            return None;
        }
        let mut items = Vec::new();
        loop {
            self.skip_space();
            if self.peek()? == b']' {
                self.at += 1;
                return Some(Object::Array(items.into()));
            }
            // A word in an array means the bracket was never closed.
            let Token::Object(item) = self.token(depth)? else { return Some(Object::Array(items.into())) };
            items.push(item);
        }
    }

    fn dict(&mut self, depth: usize) -> Option<Object> {
        if depth > MAX_DEPTH {
            return None;
        }
        let mut entries = HashMap::new();
        loop {
            self.skip_space();
            if self.peek()? == b'>' {
                self.at += if self.data.get(self.at + 1) == Some(&b'>') { 2 } else { 1 };
                return Some(Object::Dict(Rc::new(entries)));
            }
            let Token::Object(key) = self.token(depth)? else { return Some(Object::Dict(Rc::new(entries))) };
            let Object::Name(key) = key else { continue };
            self.skip_space();
            if self.peek()? == b'>' {
                continue;
            }
            let Token::Object(value) = self.token(depth)? else { return Some(Object::Dict(Rc::new(entries))) };
            entries.insert(key.to_string(), value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &[u8]) -> Object {
        Parser::file(text, 0).object().expect("an object")
    }

    #[test]
    fn numbers_as_programs_write_them() {
        for (text, value) in [("12", 12.0), ("-.5", -0.5), ("+3.25", 3.25), ("--7", -7.0), ("4.", 4.0), ("1.2.3", 1.2)] {
            assert!((read(text.as_bytes()).number().unwrap() - value).abs() < 1e-9, "{text}");
        }
    }

    #[test]
    fn strings_with_escapes_and_brackets() {
        assert_eq!(
            read(
                br"(a\(b\051 (c) \101\n\
d)"
            )
            .string(),
            Some(&b"a(b) (c) A\nd"[..])
        );
        assert_eq!(read(b"<48 65 6c6C 7>").string(), Some(&b"Hellp"[..]));
    }

    #[test]
    fn a_dictionary_with_references_and_names() {
        let object = read(b"<< /A 12 0 R /B [1 2 0 R 3] /C#20D /E % note\n /F << >> >>");
        let dict = object.dict().unwrap();
        assert_eq!(dict["A"], Object::Reference(12));
        assert_eq!(dict["B"].array().unwrap(), [Object::Number(1.0), Object::Reference(2), Object::Number(3.0)]);
        assert_eq!(dict["C D"].name(), Some("E"));
    }

    #[test]
    fn content_has_no_references_and_unclosed_input_ends() {
        let mut parser = Parser::content(b"1 0 R [ 1 2");
        assert_eq!(parser.next_token(), Some(Token::Object(Object::Number(1.0))));
        assert_eq!(parser.next_token(), Some(Token::Object(Object::Number(0.0))));
        assert_eq!(parser.next_token(), Some(Token::Keyword(b"R".to_vec())));
        assert_eq!(parser.next_token(), None);
        assert!(Parser::content(&b"[".repeat(100_000)).next_token().is_none());
    }
}
