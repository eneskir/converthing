//! What a PostScript program works with, and how its words are read.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::Read;
use std::rc::Rc;

use flate2::read::ZlibDecoder;

use crate::pdf::file::find;
use crate::pdf::filter;
use crate::pdf::jpeg;

pub type Table = Rc<RefCell<BTreeMap<Key, Value>>>;
pub type File = Rc<RefCell<Stream>>;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Key {
    Name(Rc<str>),
    Number(i64),
    Flag(bool),
    /// Whatever else, by its place in memory.
    Place(usize),
}

#[derive(Clone)]
pub struct Text {
    pub bytes: Rc<RefCell<Vec<u8>>>,
    pub from: usize,
    pub length: usize,
    pub runs: bool,
}

#[derive(Clone)]
pub struct List {
    pub items: Rc<RefCell<Vec<Value>>>,
    pub from: usize,
    pub length: usize,
    pub runs: bool,
}

#[derive(Clone)]
pub enum Value {
    Null,
    Mark,
    Flag(bool),
    Int(i64),
    Real(f64),
    /// A name, and whether it is run rather than kept.
    Name(Rc<str>, bool),
    Text(Text),
    List(List),
    Table(Table),
    /// One of the words the language has by itself.
    Word(usize),
    File(File, bool),
    /// How many states lay below when it was made.
    Save(usize),
}

impl Text {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self { from: 0, length: bytes.len(), bytes: Rc::new(RefCell::new(bytes)), runs: false }
    }

    pub fn get(&self) -> Vec<u8> {
        self.bytes.borrow()[self.from..self.from + self.length].to_vec()
    }

    pub fn put(&self, at: usize, bytes: &[u8]) -> Option<()> {
        if at.checked_add(bytes.len())? > self.length {
            return None;
        }
        self.bytes.borrow_mut()[self.from + at..][..bytes.len()].copy_from_slice(bytes);
        Some(())
    }

    pub fn part(&self, at: usize, length: usize) -> Option<Self> {
        (at.checked_add(length)? <= self.length).then(|| Self { from: self.from + at, length, ..self.clone() })
    }
}

impl List {
    pub fn new(items: Vec<Value>, runs: bool) -> Self {
        Self { from: 0, length: items.len(), items: Rc::new(RefCell::new(items)), runs }
    }

    pub fn get(&self) -> Vec<Value> {
        self.items.borrow()[self.from..self.from + self.length].to_vec()
    }

    pub fn at(&self, index: usize) -> Option<Value> {
        (index < self.length).then(|| self.items.borrow()[self.from + index].clone())
    }

    pub fn put(&self, at: usize, items: &[Value]) -> Option<()> {
        if at.checked_add(items.len())? > self.length {
            return None;
        }
        self.items.borrow_mut()[self.from + at..][..items.len()].clone_from_slice(items);
        Some(())
    }

    pub fn part(&self, at: usize, length: usize) -> Option<Self> {
        (at.checked_add(length)? <= self.length).then(|| Self { from: self.from + at, length, ..self.clone() })
    }
}

impl Value {
    pub fn name(name: &str) -> Self {
        Self::Name(name.into(), false)
    }

    pub fn numbers(values: &[f64]) -> Self {
        Self::List(List::new(values.iter().map(|value| Self::Real(*value)).collect(), false))
    }

    pub fn number(&self) -> Option<f64> {
        match self {
            Self::Int(value) => Some(*value as f64),
            Self::Real(value) => Some(*value),
            _ => None,
        }
    }

    pub fn index(&self) -> Option<usize> {
        if let Self::Int(value) = self { usize::try_from(*value).ok() } else { None }
    }

    pub fn list(&self) -> Option<&List> {
        if let Self::List(list) = self { Some(list) } else { None }
    }

    pub fn table(&self) -> Option<&Table> {
        if let Self::Table(table) = self { Some(table) } else { None }
    }

    pub fn as_name(&self) -> Option<Rc<str>> {
        match self {
            Self::Name(name, _) => Some(name.clone()),
            Self::Text(text) => Some(letters(&text.get())),
            _ => None,
        }
    }

    /// All numbers of an array.
    pub fn row(&self) -> Option<Vec<f64>> {
        self.list()?.get().iter().map(Self::number).collect()
    }

    pub fn key(&self) -> Key {
        match self {
            Self::Name(name, _) => Key::Name(name.clone()),
            Self::Text(text) => Key::Name(letters(&text.get())),
            Self::Int(value) => Key::Number(*value),
            Self::Real(value) if value.fract() == 0.0 => Key::Number(*value as i64),
            Self::Real(value) => Key::Place(value.to_bits() as usize),
            Self::Flag(value) => Key::Flag(*value),
            Self::List(list) => Key::Place(Rc::as_ptr(&list.items).addr() + list.from),
            Self::Table(table) => Key::Place(Rc::as_ptr(table).addr()),
            Self::File(file, _) => Key::Place(Rc::as_ptr(file).addr()),
            Self::Word(word) => Key::Place(*word),
            Self::Null | Self::Mark | Self::Save(_) => Key::Place(0),
        }
    }

    pub fn is_same(&self, other: &Self) -> bool {
        if let (Some(one), Some(other)) = (self.number(), other.number()) {
            return one == other;
        }
        match (self, other) {
            (Self::Name(..) | Self::Text(_), Self::Name(..) | Self::Text(_)) => self.as_name() == other.as_name(),
            (Self::Null, Self::Null) | (Self::Mark, Self::Mark) => true,
            (Self::Flag(one), Self::Flag(other)) => one == other,
            (Self::Word(one), Self::Word(other)) => one == other,
            (Self::List(one), Self::List(other)) => {
                Rc::ptr_eq(&one.items, &other.items) && one.from == other.from && one.length == other.length
            }
            (Self::Table(one), Self::Table(other)) => Rc::ptr_eq(one, other),
            (Self::File(one, _), Self::File(other, _)) => Rc::ptr_eq(one, other),
            _ => false,
        }
    }
}

/// Each byte as a letter of its own, so that nothing is lost.
pub fn letters(bytes: &[u8]) -> Rc<str> {
    match std::str::from_utf8(bytes) {
        Ok(text) if text.is_ascii() => text.into(),
        _ => bytes.iter().map(|byte| char::from(*byte)).collect::<String>().into(),
    }
}

pub fn look(table: &Table, name: &str) -> Option<Value> {
    table.borrow().get(&Key::Name(name.into())).cloned()
}

pub fn set(table: &Table, name: &str, value: Value) {
    table.borrow_mut().insert(Key::Name(name.into()), value);
}

/// Bytes that are read one after another. A filter only unpacks them when the first one is wanted, as its data stands behind
/// the word that uses it.
pub struct Stream {
    data: Rc<[u8]>,
    pub at: usize,
    source: Option<Packed>,
    pub is_closed: bool,
}

struct Packed {
    from: File,
    way: Way,
}

pub enum Way {
    Hex,
    Letters85,
    Flate(filter::Predictor),
    Lzw(bool, filter::Predictor),
    Run,
    /// Pictures that a PDF file can hold as they are, with what it has to know of them.
    Kept(&'static str, String),
    /// Up to a word, which is found so many times before the end.
    Until(Vec<u8>, usize),
    /// So many bytes.
    Length(usize),
}

impl Stream {
    pub fn new(data: Vec<u8>) -> File {
        Rc::new(RefCell::new(Self { data: data.into(), at: 0, source: None, is_closed: false }))
    }

    pub fn unpacking(from: File, way: Way) -> File {
        Rc::new(RefCell::new(Self { data: Rc::new([]), at: 0, source: Some(Packed { from, way }), is_closed: false }))
    }

    fn open(&mut self) {
        let Some(way) = self.source.as_ref().map(|packed| &packed.way) else { return };
        // A program that looks at the bytes of a photo itself wants its colours.
        let is_photo = matches!(way, Way::Kept("DCTDecode", _));
        self.unpack();
        if is_photo && let Ok(photo) = jpeg::decode(&self.data, None) {
            self.data = photo.pixels.into();
        }
    }

    fn unpack(&mut self) {
        let Some(Packed { from, way }) = self.source.take() else { return };
        let (data, start) = from.borrow_mut().rest();
        let (out, used) = way.unpacked(&data[start..]);
        from.borrow_mut().at = (start + used).min(data.len());
        self.data = out.into();
    }

    /// A picture packed in a way that a PDF file has, too: the name of the way, what belongs to it, and the bytes.
    pub fn kept(&mut self) -> Option<(&'static str, String, Vec<u8>)> {
        let Some(Packed { way: Way::Kept(name, more), .. }) = &self.source else { return None };
        let (name, more) = (*name, more.clone());
        self.unpack();
        self.at = self.data.len();
        Some((name, more, self.data.to_vec()))
    }

    /// All of it, and where it is read next.
    pub fn rest(&mut self) -> (Rc<[u8]>, usize) {
        self.open();
        (self.data.clone(), self.at)
    }

    pub fn take(&mut self, most: usize) -> Vec<u8> {
        self.open();
        let part = &self.data[self.at..][..most.min(self.data.len() - self.at)];
        self.at += part.len();
        part.to_vec()
    }

    pub fn next(&mut self) -> Option<u8> {
        self.open();
        let byte = self.data.get(self.at).copied();
        self.at += usize::from(byte.is_some());
        byte
    }
}

impl Way {
    /// What comes out, and how many bytes went in.
    fn unpacked(&self, data: &[u8]) -> (Vec<u8>, usize) {
        /// More than any page needs; a small file may ask for much.
        const MOST: u64 = 1 << 29;
        match self {
            Self::Hex => {
                let end = find(data, b">").unwrap_or(data.len());
                (filter::ascii_hex(&data[..end]), end + 1)
            }
            Self::Letters85 => {
                // Some programs mark the beginning, too.
                let skip = data.iter().take_while(|byte| byte.is_ascii_whitespace()).count();
                let skip = if data[skip..].starts_with(b"<~") { skip + 2 } else { 0 };
                let end = find(&data[skip..], b"~").map_or(data.len(), |end| skip + end);
                (filter::ascii_85(&data[skip..end]), end + 2)
            }
            Self::Flate(predictor) => {
                let (mut out, mut reader) = (Vec::new(), ZlibDecoder::new(data));
                let _ = reader.by_ref().take(MOST).read_to_end(&mut out);
                let used = reader.total_in() as usize;
                (predictor.undo(out).unwrap_or_default(), used)
            }
            Self::Lzw(is_early, predictor) => {
                (predictor.undo(filter::lzw(data, *is_early)).unwrap_or_default(), end_of_data(data))
            }
            Self::Run => {
                let mut at = 0;
                while let Some(&length) = data.get(at) {
                    at += match length {
                        128 => {
                            at += 1;
                            break;
                        }
                        0..128 => usize::from(length) + 2,
                        _ => 2,
                    };
                }
                let used = at.min(data.len());
                (filter::run_length(&data[..used]), used)
            }
            Self::Kept(name, _) => {
                let used = if *name == "DCTDecode" { end_of_photo(data) } else { end_of_data(data) };
                (data[..used].to_vec(), used)
            }
            Self::Until(word, count) => {
                let mut at = 0;
                for turn in 0.. {
                    let Some(found) = find(&data[at..], word).filter(|_| !word.is_empty()) else {
                        return (data.to_vec(), data.len());
                    };
                    if turn == *count {
                        return (data[..at + found].to_vec(), at + found + word.len());
                    }
                    at += found + word.len();
                }
                unreachable!("the loop only ends by returning")
            }
            Self::Length(length) => {
                let used = (*length).min(data.len());
                (data[..used].to_vec(), used)
            }
        }
    }
}

/// Where data without a mark of its own ends: at the next remark for other programs.
fn end_of_data(data: &[u8]) -> usize {
    find(data, b"%%End").unwrap_or(data.len())
}

fn end_of_photo(data: &[u8]) -> usize {
    let mut at = 2;
    while let Some(&[0xFF, mark]) = data.get(at..at + 2) {
        match mark {
            0xD9 => return at + 2,
            0xFF => at += 1,
            0x01 | 0xD0..=0xD8 => at += 2,
            _ => {
                let Some(&[high, low]) = data.get(at + 2..at + 4) else { return data.len() };
                at += 2 + usize::from(u16::from_be_bytes([high, low]));
                if mark == 0xDA {
                    let is_mark = |pair: &[u8]| pair[0] == 0xFF && !matches!(pair[1], 0 | 0xD0..=0xD7);
                    let Some(found) = data.get(at..).and_then(|rest| rest.windows(2).position(is_mark)) else {
                        return data.len();
                    };
                    at += found;
                }
            }
        }
    }
    end_of_data(data)
}

/// A word as it stands in the file.
pub enum Token {
    Value(Value),
    /// Its value is looked up at once.
    Now(Rc<str>),
    Open,
    Close,
}

fn is_space(byte: u8) -> bool {
    matches!(byte, 0 | b'\t' | b'\n' | 12 | b'\r' | b' ')
}

fn is_sign(byte: u8) -> bool {
    matches!(byte, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

/// The next word and where it ends; none at the end, an error for what is no word.
pub fn token(data: &[u8], mut at: usize) -> Result<Option<(Token, usize)>, usize> {
    let byte = loop {
        match data.get(at) {
            None => return Ok(None),
            Some(b'%') => at += data[at..].iter().position(|byte| matches!(byte, b'\n' | b'\r')).unwrap_or(data.len() - at),
            Some(byte) if is_space(*byte) => at += 1,
            Some(byte) => break *byte,
        }
    };
    let word = |at: usize| -> usize { at + data[at..].iter().take_while(|byte| !is_space(**byte) && !is_sign(**byte)).count() };
    let name = |text: &str| Token::Value(Value::Name(text.into(), true));
    let found = match byte {
        b'{' => (Token::Open, at + 1),
        b'}' => (Token::Close, at + 1),
        b'[' => (name("["), at + 1),
        b']' => (name("]"), at + 1),
        b'(' => {
            let (text, end) = in_brackets(data, at + 1).ok_or(data.len())?;
            (Token::Value(Value::Text(Text::new(text))), end)
        }
        b'<' if data.get(at + 1) == Some(&b'<') => (name("<<"), at + 2),
        b'>' if data.get(at + 1) == Some(&b'>') => (name(">>"), at + 2),
        b'<' => {
            let is_85 = data.get(at + 1) == Some(&b'~');
            let end = at + find(&data[at..], if is_85 { b"~>" } else { b">" }).ok_or(data.len())?;
            let text =
                if is_85 { filter::ascii_85(&data[at + 2..end.max(at + 2)]) } else { filter::ascii_hex(&data[at + 1..end]) };
            (Token::Value(Value::Text(Text::new(text))), end + if is_85 { 2 } else { 1 })
        }
        b'/' if data.get(at + 1) == Some(&b'/') => {
            let end = word(at + 2);
            (Token::Now(letters(&data[at + 2..end])), end)
        }
        b'/' => {
            let end = word(at + 1);
            (Token::Value(Value::Name(letters(&data[at + 1..end]), false)), end)
        }
        b')' | b'>' => return Err(at + 1),
        _ => {
            let end = word(at);
            let text = &data[at..end];
            (Token::Value(number(text).unwrap_or_else(|| Value::Name(letters(text), true))), end)
        }
    };
    Ok(Some(found))
}

fn in_brackets(data: &[u8], mut at: usize) -> Option<(Vec<u8>, usize)> {
    let (mut out, mut depth) = (Vec::new(), 1);
    loop {
        let byte = *data.get(at)?;
        at += 1;
        match byte {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((out, at));
                }
            }
            b'\\' => {
                let next = *data.get(at)?;
                at += 1;
                match next {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'b' => out.push(8),
                    b'f' => out.push(12),
                    b'0'..=b'7' => {
                        let mut value = u32::from(next - b'0');
                        for _ in 0..2 {
                            let Some(digit @ b'0'..=b'7') = data.get(at) else { break };
                            value = value * 8 + u32::from(digit - b'0');
                            at += 1;
                        }
                        out.push(value as u8);
                    }
                    b'\r' => at += usize::from(data.get(at) == Some(&b'\n')),
                    b'\n' => {}
                    other => out.push(other),
                }
                continue;
            }
            b'\r' => {
                at += usize::from(data.get(at) == Some(&b'\n'));
                out.push(b'\n');
                continue;
            }
            _ => {}
        }
        out.push(byte);
    }
}

pub fn number(text: &[u8]) -> Option<Value> {
    if !matches!(text.first()?, b'0'..=b'9' | b'+' | b'-' | b'.') {
        return None;
    }
    let text = std::str::from_utf8(text).ok()?;
    if let Ok(value) = text.parse::<i64>() {
        return Some(if i32::try_from(value).is_ok() { Value::Int(value) } else { Value::Real(value as f64) });
    }
    if let Some((base, digits)) = text.split_once('#') {
        let base = base.parse().ok().filter(|base| (2..=36).contains(base))?;
        return i64::from_str_radix(digits, base).ok().map(|value| Value::Int(i64::from(value as i32)));
    }
    let is_plain = text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E'));
    text.parse::<f64>().ok().filter(|value| is_plain && value.is_finite()).map(Value::Real)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_read_as_the_language_says() {
        let mut at = 0;
        let data = b"% remark\n12 -.5 16#ff /a//b (x\\(\\101\\\ny) <4142> {r} 1e3 -x";
        let mut said = Vec::new();
        while let Ok(Some((token, end))) = token(data, at) {
            said.push(match token {
                Token::Value(Value::Int(value)) => format!("i{value}"),
                Token::Value(Value::Real(value)) => format!("r{value}"),
                Token::Value(Value::Name(name, runs)) => format!("{}{name}", if runs { "!" } else { "/" }),
                Token::Value(Value::Text(text)) => format!("({})", letters(&text.get())),
                Token::Now(name) => format!("//{name}"),
                Token::Open => "{".to_owned(),
                Token::Close => "}".to_owned(),
                Token::Value(_) => unreachable!("no word is anything else"),
            });
            at = end;
        }
        assert_eq!(said.join(" "), "i12 r-0.5 i255 /a //b (x(Ay) (AB) { !r } r1000 !-x");
    }

    #[test]
    fn a_filter_reads_behind_the_word_that_uses_it_and_stops_at_its_end() {
        let file = Stream::new(b"414243> rest".to_vec());
        let hex = Stream::unpacking(file.clone(), Way::Hex);
        file.borrow_mut().at = 2;
        assert_eq!(hex.borrow_mut().take(9), b"BC");
        assert_eq!(file.borrow_mut().take(9), b" rest");
    }
}
