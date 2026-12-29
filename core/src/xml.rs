//! Reads XML held in memory, and writes text into it. Nothing outside of the file is ever fetched.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;

use crate::charset::{self, Charset};
use crate::error::{Result, damaged};

/// Deeper files are made to break programs.
const DEEPEST: usize = 1000;

#[derive(Debug, PartialEq)]
pub enum Event<'a> {
    /// Its end is told even when it is closed at once.
    Begin(Tag<'a>),
    End(&'a str),
    Text(Cow<'a, str>),
    Comment(&'a str),
    /// Its name and what follows it.
    Instruction(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tag<'a> {
    pub name: &'a str,
    rest: &'a str,
}

/// The name without what stands before its colon.
pub fn local(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}

impl<'a> Tag<'a> {
    pub fn local(&self) -> &'a str {
        local(self.name)
    }

    /// The names and values, as they stand there.
    fn raw(&self) -> impl Iterator<Item = (&'a str, &'a str)> + use<'a> {
        let mut rest = self.rest;
        std::iter::from_fn(move || {
            let (name, after) = rest.split_once('=')?;
            let after = after.trim_start();
            let quote = after.chars().next().filter(|sign| ['"', '\''].contains(sign))?;
            let (value, after) = after[1..].split_once(quote)?;
            rest = after;
            Some((name.trim(), value))
        })
    }

    pub fn attributes(&self) -> impl Iterator<Item = (&'a str, Cow<'a, str>)> + use<'a> {
        self.raw().map(|(name, value)| (name, decoded(value, None)))
    }

    /// The attributes with the places they fill in the text that was read, each with the space before it.
    pub fn places(&self, text: &'a str) -> impl Iterator<Item = (Range<usize>, &'a str, Cow<'a, str>)> + use<'a> {
        let place = |part: &str| part.as_ptr().addr() - text.as_ptr().addr();
        self.raw().map(move |(name, value)| {
            let from = text[..place(name)].trim_end().len();
            (from..place(value) + value.len() + 1, name, decoded(value, None))
        })
    }

    /// The value of the attribute that is called so behind its colon.
    pub fn get(&self, wanted: &str) -> Option<Cow<'a, str>> {
        self.raw().find(|(name, _)| local(name) == wanted).map(|(_, value)| decoded(value, None))
    }
}

pub struct Reader<'a> {
    text: &'a str,
    at: usize,
    open: Vec<&'a str>,
    /// The last tag was closed at once.
    is_closed: bool,
    /// Words that the file itself gives a meaning.
    entities: HashMap<&'a str, Cow<'a, str>>,
}

impl<'a> Reader<'a> {
    pub fn new(text: &'a str) -> Self {
        Self { text, at: 0, open: Vec::new(), is_closed: false, entities: HashMap::new() }
    }

    /// How far the text has been read.
    pub fn at(&self) -> usize {
        self.at
    }

    pub fn depth(&self) -> usize {
        self.open.len()
    }

    /// How much of the text has been read, at most 1.
    pub fn done(&self) -> f32 {
        self.at as f32 / self.text.len().max(1) as f32
    }

    /// What stands before the next `end`, which is passed as well.
    fn until(&mut self, end: &str) -> Result<&'a str> {
        let rest = &self.text[self.at..];
        let Some(length) = rest.find(end) else { return damaged(format!("the XML ends before {end}")) };
        self.at += length + end.len();
        Ok(&rest[..length])
    }

    /// The next piece, or nothing at the end.
    pub fn turn(&mut self) -> Result<Option<Event<'a>>> {
        loop {
            if self.is_closed {
                self.is_closed = false;
                return Ok(self.open.pop().map(Event::End));
            }
            let rest = &self.text[self.at..];
            if rest.is_empty() {
                return match self.open.last() {
                    Some(name) => damaged(format!("the XML ends inside {name}")),
                    None => Ok(None),
                };
            }
            if !rest.starts_with('<') {
                let length = rest.find('<').unwrap_or(rest.len());
                self.at += length;
                return Ok(Some(Event::Text(decoded(&rest[..length], Some(&self.entities)))));
            }
            self.at += 1;
            return Ok(Some(match rest.as_bytes().get(1) {
                Some(b'?') => {
                    self.at += 1;
                    Event::Instruction(self.until("?>")?)
                }
                Some(b'!') if rest.starts_with("<!--") => {
                    self.at += 3;
                    Event::Comment(self.until("-->")?)
                }
                Some(b'!') if rest.starts_with("<![CDATA[") => {
                    self.at += 8;
                    Event::Text(Cow::Borrowed(self.until("]]>")?))
                }
                Some(b'!') => {
                    self.skip_types()?;
                    continue;
                }
                Some(b'/') => {
                    self.at += 1;
                    let name = self.until(">")?.trim_end();
                    if self.open.pop() != Some(name) {
                        return damaged(format!("the XML closes {name}, which is not open"));
                    }
                    Event::End(name)
                }
                _ => Event::Begin(self.tag()?),
            }));
        }
    }

    fn tag(&mut self) -> Result<Tag<'a>> {
        let rest = &self.text[self.at..];
        let mut quote = None;
        let end = rest.bytes().position(|sign| match quote {
            Some(open) => {
                quote = quote.filter(|_| sign != open);
                false
            }
            None => {
                quote = Some(sign).filter(|sign| b"\"'".contains(sign));
                sign == b'>'
            }
        });
        let Some(end) = end else { return damaged("the XML ends inside a tag") };
        self.at += end + 1;
        self.is_closed = rest[..end].ends_with('/');
        let inner = &rest[..end - usize::from(self.is_closed)];
        let (name, rest) = inner.split_at(inner.find(|sign: char| sign.is_ascii_whitespace()).unwrap_or(inner.len()));
        if name.is_empty() || name.contains(['<', '=', '"']) {
            return damaged("the XML has a tag without a name");
        }
        if self.open.len() == DEEPEST {
            return damaged("the XML is nested too deep");
        }
        self.open.push(name);
        Ok(Tag { name, rest })
    }

    /// Passes the part that says what may stand in the file, and keeps the words it explains.
    fn skip_types(&mut self) -> Result<()> {
        /// Longer words are there to fill the memory of whoever reads them.
        const LONGEST: usize = 1000;
        let rest = &self.text[self.at..];
        let end = rest.find('>').unwrap_or(rest.len());
        let Some(begin) = rest[..end].find('[') else { return self.until(">").map(drop) };
        self.at += begin + 1;
        let mut inner = self.until("]")?;
        while let Some((_, after)) = inner.split_once("<!ENTITY") {
            let (entity, after) = after.split_once('>').unwrap_or((after, ""));
            inner = after;
            let mut words = entity.trim().splitn(2, |sign: char| sign.is_ascii_whitespace());
            if let (Some(name), Some(value)) = (words.next(), words.next().map(str::trim))
                && let Some(value) = value.strip_prefix(['"', '\'']).and_then(|value| value.strip_suffix(['"', '\'']))
                && value.len() <= LONGEST
            {
                self.entities.insert(name, decoded(value, None));
            }
        }
        self.until(">").map(drop)
    }

    /// The text of the element that has just begun, with all that is in it.
    pub fn text(&mut self) -> Result<String> {
        let (depth, mut text) = (self.depth(), String::new());
        while let Some(event) = self.turn()? {
            match event {
                Event::Text(part) => text += &part,
                Event::End(_) if self.depth() < depth => break,
                _ => {}
            }
        }
        Ok(text)
    }

    /// Passes the element that has just begun.
    pub fn skip(&mut self) -> Result<()> {
        let depth = self.depth();
        while let Some(event) = self.turn()? {
            if matches!(event, Event::End(_)) && self.depth() < depth {
                break;
            }
        }
        Ok(())
    }
}

/// The text without its entities. One that nobody knows stays as it is.
fn decoded<'a>(text: &'a str, known: Option<&HashMap<&str, Cow<str>>>) -> Cow<'a, str> {
    if !text.contains(['&', '\r']) {
        return Cow::Borrowed(text);
    }
    let text = if text.contains('\r') { Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n")) } else { Cow::Borrowed(text) };
    let mut out = String::with_capacity(text.len());
    let mut rest = &*text;
    while let Some((before, after)) = rest.split_once('&') {
        out += before;
        let name = after.split_once(';').map(|(name, _)| name).filter(|name| name.len() < 32);
        let letter = name.and_then(|name| match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => numbered(name),
        });
        let word = name.and_then(|name| known.and_then(|known| known.get(name)));
        match (name, letter, word) {
            (Some(name), Some(letter), _) => {
                out.push(letter);
                rest = &after[name.len() + 1..];
            }
            (Some(name), _, Some(word)) => {
                out += word;
                rest = &after[name.len() + 1..];
            }
            _ => {
                out.push('&');
                rest = after;
            }
        }
    }
    out += rest;
    Cow::Owned(out)
}

/// What the text of an attribute means.
pub fn plain(value: &str) -> Cow<'_, str> {
    decoded(value, None)
}

/// The letter that `#65` or `#x41` means.
pub fn numbered(name: &str) -> Option<char> {
    let number = name.strip_prefix('#')?;
    let number = match number.strip_prefix(['x', 'X']) {
        Some(number) => u32::from_str_radix(number, 16),
        None => number.parse(),
    };
    char::from_u32(number.ok()?)
}

/// Whether XML may have the letter at all.
pub fn is_allowed(letter: char) -> bool {
    !matches!(letter, '\0'..='\x08' | '\x0B' | '\x0C' | '\x0E'..='\x1F' | '\u{FFFE}' | '\u{FFFF}')
}

/// The text as it stands between tags or in an attribute, without the letters that XML forbids.
pub fn escaped(text: &str) -> Cow<'_, str> {
    let is_plain = |letter: char| is_allowed(letter) && !matches!(letter, '&' | '<' | '>' | '"' | '\r');
    if text.chars().all(is_plain) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 16);
    for letter in text.chars().filter(|&letter| is_allowed(letter)) {
        match letter {
            '&' => out += "&amp;",
            '<' => out += "&lt;",
            '>' => out += "&gt;",
            '"' => out += "&quot;",
            '\r' => out += "&#13;",
            _ => out.push(letter),
        }
    }
    Cow::Owned(out)
}

/// The same for an attribute, where readers take a new line for a space.
pub fn quoted(text: &str) -> Cow<'_, str> {
    let text = escaped(text);
    if text.contains(['\n', '\t']) { Cow::Owned(text.replace('\n', "&#10;").replace('\t', "&#9;")) } else { text }
}

/// The text of an XML file, by what its first line says of its letters.
pub fn text_of(bytes: &[u8]) -> String {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(200)]).into_owned();
    let told = head.split_once("?>").and_then(|(head, _)| head.split_once("encoding"));
    let told = told.and_then(|(_, rest)| rest.trim_start_matches([' ', '=']).get(1..)?.split(['"', '\'']).next());
    // A file whose first line can be read byte by byte is not in pairs of them.
    let told = told.and_then(Charset::named).filter(|charset| !matches!(charset, Charset::Utf16Le | Charset::Utf16Be));
    charset::read(bytes, told).text
}

/// An element with everything in it, for the smaller files.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Element {
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub nodes: Vec<Node>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Element(Element),
    Text(String),
}

impl Element {
    /// The outermost element.
    pub fn read(text: &str) -> Result<Self> {
        let mut reader = Reader::new(text);
        let mut open: Vec<Self> = Vec::new();
        while let Some(event) = reader.turn()? {
            match event {
                Event::Begin(tag) => open.push(Self::of(tag)),
                Event::Text(text) => {
                    if let Some(parent) = open.last_mut() {
                        match parent.nodes.last_mut() {
                            Some(Node::Text(before)) => *before += &text,
                            _ => parent.nodes.push(Node::Text(text.into_owned())),
                        }
                    }
                }
                Event::End(_) => {
                    let Some(done) = open.pop() else { break };
                    match open.last_mut() {
                        Some(parent) => parent.nodes.push(Node::Element(done)),
                        None => return Ok(done),
                    }
                }
                Event::Comment(_) | Event::Instruction(_) => {}
            }
        }
        damaged("the XML has nothing in it")
    }

    pub fn of(tag: Tag) -> Self {
        let attributes = tag.attributes().map(|(name, value)| (name.to_owned(), value.into_owned())).collect();
        Self { name: tag.name.to_owned(), attributes, nodes: Vec::new() }
    }

    pub fn local(&self) -> &str {
        local(&self.name)
    }

    pub fn is(&self, name: &str) -> bool {
        self.local() == name
    }

    /// The value of the attribute that is called so behind its colon.
    pub fn get(&self, wanted: &str) -> Option<&str> {
        self.attributes.iter().find(|(name, _)| local(name) == wanted).map(|(_, value)| value.as_str())
    }

    pub fn children(&self) -> impl Iterator<Item = &Self> {
        self.nodes.iter().filter_map(|node| if let Node::Element(element) = node { Some(element) } else { None })
    }

    pub fn child(&self, name: &str) -> Option<&Self> {
        self.children().find(|child| child.is(name))
    }

    /// The value of a child that has nothing else to say.
    pub fn value(&self, child: &str) -> Option<&str> {
        self.child(child)?.get("val")
    }

    /// The first element of this name, however deep.
    pub fn find(&self, name: &str) -> Option<&Self> {
        self.children().find_map(|child| if child.is(name) { Some(child) } else { child.find(name) })
    }

    pub fn text(&self) -> String {
        fn collect(element: &Element, out: &mut String) {
            for node in &element.nodes {
                match node {
                    Node::Text(text) => *out += text,
                    Node::Element(child) => collect(child, out),
                }
            }
        }
        let mut out = String::new();
        collect(self, &mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(text: &str) -> Result<Vec<String>> {
        let mut reader = Reader::new(text);
        let mut told = Vec::new();
        while let Some(event) = reader.turn()? {
            told.push(match event {
                Event::Begin(tag) => {
                    format!(
                        "+{}{}",
                        tag.name,
                        tag.attributes().map(|(name, value)| format!(" {name}={value}")).collect::<String>()
                    )
                }
                Event::End(name) => format!("-{name}"),
                Event::Text(text) => text.into_owned(),
                Event::Comment(text) => format!("!{text}"),
                Event::Instruction(text) => format!("?{text}"),
            });
        }
        Ok(told)
    }

    #[test]
    fn every_piece_is_told_in_its_order() {
        let text = "<?xml version='1.0'?><!DOCTYPE a [<!ENTITY firm \"A &amp; B\">]><a x=\"1 > 0\" y = 'ş&#x130;'>1 &lt; 2<b/><!-- no --><![CDATA[<&>]]>&firm;&other;</a>";
        let told = ["?xml version='1.0'", "+a x=1 > 0 y=şİ", "1 < 2", "+b", "-b", "! no ", "<&>", "A & B&other;", "-a"]
            .map(str::to_owned);
        assert_eq!(events(text).unwrap(), told);
    }

    #[test]
    fn broken_files_are_refused() {
        for text in ["<a>", "<a></b>", "<a", "<a><!-- ", "</a>", "<a x='1>", "< a>", "<![CDATA["] {
            assert!(events(text).is_err(), "{text}");
        }
        assert!(events(&"<a>".repeat(2000)).is_err());
        assert!(Element::read("").is_err());
    }

    #[test]
    fn what_is_written_reads_back() {
        let text = "a & b < c > d \"e\"\r\n\tf\u{1}";
        let element = Element::read(&format!("<a b=\"{}\">{}</a>", quoted(text), escaped(text))).unwrap();
        assert_eq!(element.text(), "a & b < c > d \"e\"\r\n\tf");
        assert_eq!(element.get("b"), Some("a & b < c > d \"e\"\r\n\tf"));
    }

    #[test]
    fn the_first_line_says_how_the_letters_are_written() {
        let bytes =
            Charset::named("windows-1254").unwrap().write("<?xml version=\"1.0\" encoding=\"iso-8859-9\"?><a>ığş</a>").unwrap();
        assert!(text_of(&bytes).ends_with("<a>ığş</a>"));
        assert_eq!(text_of("<a>ığş</a>".as_bytes()), "<a>ığş</a>");
    }
}
