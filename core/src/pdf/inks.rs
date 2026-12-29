//! Tells in every place of a PDF what its inks look like. Windows, which draws the pages, shows inks that do not tell it
//! paler than other programs do, and it does not look at the profile that a file has for all of them.

use std::collections::{HashMap, HashSet};
use std::io;

use crate::pdf::file::{File, find};
use crate::pdf::object::{Dict, Object, Parser, Token};
use crate::pdf::page;
use crate::pdf::write::{Writer, put_name, put_number, put_reference, put_string};
use crate::profile::{COATED, Profile};

const BARE: &str = "DeviceCMYK";
/// The name of the told inks in the lists of the pages.
const TOLD: &str = "ToldInks";

/// The file with told inks; nothing if it has none or tells them already.
pub fn with_told_inks(file: &File) -> Option<Vec<u8>> {
    let mut places = Places::default();
    let numbers = file.numbers_of_objects();
    for number in &numbers {
        places.look(file, *number);
    }
    let changed = Changed::new(file, &places)?;
    changed.write(file, &places, &numbers).ok().flatten()
}

/// Objects by what they are for.
#[derive(Default)]
struct Places {
    pages: Vec<u32>,
    /// Drawings that pages use.
    drawings: HashSet<u32>,
    /// What pages and drawings have at hand.
    resources: HashSet<u32>,
    /// The colours among that.
    lists: HashSet<u32>,
    has_bare: bool,
    /// A profile for all inks of a page.
    usual: Option<Object>,
}

impl Places {
    fn look(&mut self, file: &File, number: u32) {
        let object = file.resolve(&Object::Reference(number));
        self.has_bare |= object.name() == Some(BARE);
        if let Some(dict) = object.dict() {
            let is = |key: &str, name: &str| file.entry(dict, key).name() == Some(name);
            if is("Type", "Page") {
                self.pages.push(number);
            }
            if matches!(object, Object::Stream(_))
                && (is("Subtype", "Form") || file.entry(dict, "PatternType").number() == Some(1.0))
            {
                self.drawings.insert(number);
            }
        }
        self.look_into(file, &object);
    }

    fn look_into(&mut self, file: &File, object: &Object) {
        if let Object::Array(items) = object {
            let is_space = is_space(items);
            for item in items.iter() {
                self.has_bare |= is_space && item.name() == Some(BARE);
                self.look_into(file, item);
            }
        }
        let Some(dict) = object.dict() else { return };
        for (key, value) in dict.iter() {
            match key.as_str() {
                "ColorSpace" | "CS" => self.has_bare |= value.name() == Some(BARE),
                "Resources" => {
                    self.resources.extend(number(value));
                    let colours = file.dict(Some(value)).get("ColorSpace").cloned();
                    self.lists.extend(colours.as_ref().and_then(number));
                    let list = file.dict(colours.as_ref());
                    self.has_bare |= list.values().any(|space| space.name() == Some(BARE));
                    self.usual = self.usual.take().or_else(|| list.get("DefaultCMYK").cloned());
                }
                // The letters of a font that are drawings.
                "CharProcs" => self.drawings.extend(file.dict(Some(value)).values().filter_map(number)),
                _ => {}
            }
            self.look_into(file, value);
        }
    }
}

fn number(object: &Object) -> Option<u32> {
    if let Object::Reference(number) = object { Some(*number) } else { None }
}

/// Whether an array is a colour space that is made of another.
fn is_space(items: &[Object]) -> bool {
    matches!(items.first().and_then(Object::name), Some("Indexed" | "I" | "Separation" | "DeviceN" | "Pattern"))
}

/// The new contents of pages and drawings, by their numbers.
struct Changed {
    pages: HashMap<u32, Vec<u8>>,
    drawings: HashMap<u32, Vec<u8>>,
}

impl Changed {
    /// Nothing if no ink is bare.
    fn new(file: &File, places: &Places) -> Option<Self> {
        let of_page = |number: &u32| {
            let page = file.dict(Some(&Object::Reference(*number)));
            Some((*number, told(&page::content(file, &page).ok()?)?))
        };
        let of_drawing = |number: &u32| {
            let Object::Stream(stream) = file.resolve(&Object::Reference(*number)) else { return None };
            Some((*number, told(&file.unpack_stream(&stream).ok()?)?))
        };
        let pages: HashMap<_, _> = places.pages.iter().filter_map(of_page).collect();
        let drawings: HashMap<_, _> = places.drawings.iter().filter_map(of_drawing).collect();
        (places.has_bare || !pages.is_empty() || !drawings.is_empty()).then_some(Self { pages, drawings })
    }

    fn write(self, file: &File, places: &Places, numbers: &[u32]) -> io::Result<Option<Vec<u8>>> {
        /// No file has so many objects, but a broken one can say so.
        const MOST: u32 = 8_000_000;
        let last = numbers.last().copied().unwrap_or_default();
        let (Some(root), true) = (file.trailer().get("Root").and_then(number), last < MOST) else { return Ok(None) };
        let mut out = Vec::new();
        let mut writer = Writer::new(&mut out)?;
        // So every object keeps its number.
        (0..last).for_each(|_| _ = writer.reserve());
        let inks = match &places.usual {
            Some(space) if space.name() != Some(BARE) => {
                let mut out = Vec::new();
                Teller { inks: 0 }.put(space, false, &mut out);
                writer.object(out)?
            }
            _ => {
                let profile = writer.stream("/N 4", &meant(file).unwrap_or_else(|| COATED.to_vec()))?;
                writer.object(format!("[/ICCBased {profile} 0 R]"))?
            }
        };
        let teller = Teller { inks };
        let mut contents = HashMap::new();
        for (number, content) in &self.pages {
            contents.insert(*number, writer.stream("", content)?);
        }
        for &number in numbers.iter().filter(|number| **number > 0) {
            let id = number as usize;
            let mut body = Vec::new();
            match file.resolve(&Object::Reference(number)) {
                Object::Null => continue,
                Object::Stream(stream) => {
                    // The lists of the objects are written anew.
                    if matches!(file.entry(&stream.dict, "Type").name(), Some("XRef" | "ObjStm")) {
                        continue;
                    }
                    let mut dict = (*stream.dict).clone();
                    dict.remove("Length");
                    let content = self.drawings.get(&number);
                    if let Some(content) = content {
                        dict.remove("Filter");
                        dict.remove("DecodeParms");
                        if !dict.contains_key("Resources") && !has_names(content) {
                            dict.insert("Resources".into(), Object::Dict(Dict::default()));
                        }
                    }
                    teller.put_entries(&dict, &mut body);
                    writer.fill_stream(id, &body, content.map_or(file.raw(&stream), Vec::as_slice))?;
                    continue;
                }
                Object::Dict(dict) if contents.contains_key(&number) => {
                    let mut dict = (*dict).clone();
                    dict.remove("Contents");
                    if !has_resources(file, &dict) {
                        dict.insert("Resources".into(), Object::Dict(Dict::default()));
                    }
                    body.extend(b"<</Contents");
                    put_reference(contents[&number], &mut body);
                    teller.put_entries(&dict, &mut body);
                    body.extend(b">>");
                }
                Object::Dict(dict) if places.resources.contains(&number) => teller.put_resources(&dict, &mut body),
                Object::Dict(dict) if places.lists.contains(&number) => teller.put_list(&dict, &mut body),
                object => teller.put(&object, object.name().is_some(), &mut body),
            }
            writer.fill(id, &body)?;
        }
        writer.finish(root as usize, None)?;
        Ok(Some(out))
    }
}

/// Whether a page or what it belongs to has anything at hand.
fn has_resources(file: &File, page: &HashMap<String, Object>) -> bool {
    /// Deeper than any tree of pages.
    const DEEPEST: usize = 64;
    let mut dict = page.clone();
    for _ in 0..DEEPEST {
        if dict.contains_key("Resources") {
            return true;
        }
        dict = (*file.dict(dict.get("Parent"))).clone();
    }
    false
}

/// The profile that the file has for its inks.
fn meant(file: &File) -> Option<Vec<u8>> {
    let intents = file.entry(&file.catalog(), "OutputIntents");
    intents.array()?.iter().find_map(|intent| {
        let Object::Stream(profile) = file.entry(&file.dict(Some(intent)), "DestOutputProfile") else { return None };
        let profile = file.unpack_stream(&profile).ok()?;
        (Profile::read(&profile)?.numbers() == 4).then_some(profile)
    })
}

/// Writes objects with told inks.
struct Teller {
    /// The number of the told colour space.
    inks: usize,
}

impl Teller {
    /// `is_a_space`: it stands where a colour space belongs.
    fn put(&self, object: &Object, is_a_space: bool, out: &mut Vec<u8>) {
        match object {
            Object::Null | Object::Stream(_) => out.extend(b" null"),
            Object::Bool(value) => out.extend(if *value { &b" true"[..] } else { b" false" }),
            Object::Number(value) => {
                out.push(b' ');
                put_number(*value, out);
            }
            Object::Name(name) if is_a_space && &**name == BARE && self.inks > 0 => put_reference(self.inks, out),
            Object::Name(name) => put_name(name, out),
            Object::String(bytes) => put_string(bytes, out),
            Object::Array(items) => {
                out.push(b'[');
                let is_space = is_space(items);
                items.iter().for_each(|item| self.put(item, is_space, out));
                out.push(b']');
            }
            Object::Dict(dict) => {
                out.extend(b"<<");
                self.put_entries(dict, out);
                out.extend(b">>");
            }
            Object::Reference(number) => put_reference(*number as usize, out),
        }
    }

    fn put_entries(&self, dict: &HashMap<String, Object>, out: &mut Vec<u8>) {
        for (key, value) in dict {
            put_name(key, out);
            match value {
                Object::Dict(value) if key == "Resources" => self.put_resources(value, out),
                value => self.put(value, matches!(key.as_str(), "ColorSpace" | "CS"), out),
            }
        }
    }

    fn put_resources(&self, dict: &Dict, out: &mut Vec<u8>) {
        out.extend(b"<<");
        for (key, value) in dict.iter() {
            put_name(key, out);
            match value {
                Object::Dict(list) if key == "ColorSpace" => self.put_list(list, out),
                value => self.put(value, false, out),
            }
        }
        if !matches!(dict.get("ColorSpace"), Some(Object::Dict(_) | Object::Reference(_))) {
            out.extend(b"/ColorSpace");
            self.put_list(&Dict::default(), out);
        }
        out.extend(b">>");
    }

    fn put_list(&self, dict: &Dict, out: &mut Vec<u8>) {
        out.extend(b"<<");
        for (key, value) in dict.iter() {
            put_name(key, out);
            self.put(value, true, out);
        }
        put_name(TOLD, out);
        put_reference(self.inks, out);
        out.extend(b">>");
    }
}

/// The content with told inks; nothing if it uses none.
fn told(content: &[u8]) -> Option<Vec<u8>> {
    let is_word = |at: usize| content.get(at + 1).is_none_or(|byte| byte.is_ascii_whitespace() || b"/[(<%".contains(byte));
    let uses_inks = content.iter().enumerate().any(|(at, byte)| matches!(byte, b'k' | b'K') && is_word(at));
    if !uses_inks && find(content, b"CMYK").is_none() {
        return None;
    }
    let mut out = Vec::with_capacity(content.len() * 5 / 4);
    let mut parser = Parser::content(content);
    // How much of the content is in `out`, and where the operands since the last operator begin.
    let (mut done, mut operands, mut last) = (0, Vec::new(), None);
    loop {
        parser.skip_space();
        let begin = parser.at;
        let word = match parser.next_token() {
            None => break,
            Some(Token::Object(object)) => {
                operands.push(begin);
                last = Some(object);
                continue;
            }
            Some(Token::Keyword(word)) => word,
        };
        let is_bare = last.as_ref().and_then(Object::name) == Some(BARE);
        match word.as_slice() {
            b"k" | b"K" if operands.len() >= 4 => {
                let first = operands[operands.len() - 4];
                let (space, colour) = if word == b"k" { ("cs", "scn") } else { ("CS", "SCN") };
                out.extend(&content[done..first]);
                out.extend(format!("/{TOLD} {space} ").as_bytes());
                out.extend(&content[first..begin]);
                out.extend(colour.as_bytes());
                done = parser.at;
            }
            b"cs" | b"CS" if is_bare => {
                let (space, colour) = if word == b"cs" { ("cs", "scn") } else { ("CS", "SCN") };
                out.extend(&content[done..operands[operands.len() - 1]]);
                // Told inks begin with white paper, bare ones with black.
                out.extend(format!("/{TOLD} {space} 0 0 0 1 {colour}").as_bytes());
                done = parser.at;
            }
            b"BI" => {
                let picture = &content[parser.at..parser.at + page::inline_picture_length(&content[parser.at..])];
                let head = find(picture, b"ID").unwrap_or(0);
                out.extend(&content[done..parser.at]);
                out.extend(with_other_names(&picture[..head]));
                out.extend(&picture[head..]);
                parser.at += picture.len();
                done = parser.at;
            }
            _ => {}
        }
        operands.clear();
        last = None;
    }
    out.extend(&content[done..]);
    (out != content).then_some(out)
}

/// The words in front of a picture that lies among the content.
fn with_other_names(head: &[u8]) -> Vec<u8> {
    let mut out = head.to_vec();
    for name in ["/DeviceCMYK", "/CMYK"] {
        while let Some(at) = find(&out, name.as_bytes()) {
            out.splice(at..at + name.len(), format!("/{TOLD}").bytes());
        }
    }
    out
}

/// Whether the content uses anything by name but told inks.
fn has_names(content: &[u8]) -> bool {
    let mut parser = Parser::content(content);
    std::iter::from_fn(|| parser.next_token()).any(|token| matches!(token, Token::Object(Object::Name(name)) if &*name != TOLD))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(content: &str) -> Option<String> {
        told(content.as_bytes()).map(|told| String::from_utf8(told).unwrap())
    }

    #[test]
    fn inks_are_told_and_the_rest_stays() {
        assert_eq!(text("q 1 0 0 rg 0 0 5 5 re f Q"), None);
        assert_eq!(text("(1 0 0 0 k) Tj /k gs"), None);
        assert_eq!(text("0 g 1 0 .5 0 k f"), Some("0 g /ToldInks cs 1 0 .5 0 scn f".into()));
        assert_eq!(text("9 w 0 0 0 1 K\n0 0 m"), Some("9 w /ToldInks CS 0 0 0 1 SCN\n0 0 m".into()));
        assert_eq!(text("/DeviceCMYK cs f"), Some("/ToldInks cs 0 0 0 1 scn f".into()));
        assert_eq!(text("1 0 0 k f"), None);
    }

    #[test]
    fn pictures_among_the_content_are_told_too() {
        let told = text("0 0 0 1 k BI /W 1 /H 1 /BPC 8 /CS /CMYK ID \0k k\0 EI Q 1 1 1 1 k");
        let wanted = "/ToldInks cs 0 0 0 1 scn BI /W 1 /H 1 /BPC 8 /CS /ToldInks ID \0k k\0 EI Q /ToldInks cs 1 1 1 1 scn";
        assert_eq!(told, Some(wanted.into()));
    }
}
