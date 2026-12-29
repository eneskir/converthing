//! Values as XML: names become elements, those that begin with `@` attributes. What XML has no way to say, such as an empty list,
//! a number or a name with a space in it, stands in attributes of our own and in a line that only the way back looks at.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::json::{self, is_number};
use super::{COMMENTS, Data, Map, Tree};
use crate::error::Result;
use crate::xml::{Element, Event, Node, Reader, escaped, is_allowed, quoted};

/// The prefix of our own attributes, and the name of our own line.
const OWN: &str = "converthing";
const SPACE: &str = "urn:converthing:values";
/// A text beside attributes, and what stands between texts or in an order that names alone do not give.
const TEXT: &str = "#text";
const CONTENT: &str = "#content";

pub fn read(text: &str) -> Result<Tree> {
    let mut losses = Vec::new();
    let mut told = None;
    let mut reader = Reader::new(text);
    while let Some(event) = reader.turn()? {
        match event {
            Event::Comment(_) if losses.is_empty() => losses.push(COMMENTS.to_owned()),
            Event::Instruction(line) if line.starts_with(OWN) => told = Some(line),
            _ => {}
        }
    }
    let root = Element::read(text)?;
    let has = |word: &str| told.is_some_and(|line| line.split(' ').any(|other| other == word));
    let mut several = HashSet::new();
    if told.is_none() {
        find_several(&root, &mut root.name.clone(), &mut several);
    }
    let reading = Reading { is_typed: has("typed"), several, keeps_room: Cell::new(false) };
    let data = reading.value(&root, &mut root.name.clone());
    let data = if has("root") { data } else { Data::Map(vec![(name_of(&root), data)]) };
    Ok(Tree { data, losses })
}

fn own<'a>(element: &'a Element, name: &str) -> Option<&'a str> {
    let is_wanted = |other: &str| other.strip_prefix(OWN).and_then(|rest| rest.strip_prefix(':')) == Some(name);
    element.attributes.iter().find(|(other, _)| is_wanted(other)).map(|(_, value)| value.as_str())
}

fn is_told(element: &Element, word: &str) -> bool {
    own(element, "is").is_some_and(|told| told.split(' ').any(|other| other == word))
}

fn name_of(element: &Element) -> Rc<str> {
    let name = own(element, "name").unwrap_or(&element.name);
    match json::read(name) {
        Ok(Tree { data: Data::Text(told), .. }) if name.starts_with('"') => told,
        _ => name.into(),
    }
}

fn is_blank(text: &str) -> bool {
    text.trim_matches([' ', '\t', '\n', '\r']).is_empty()
}

/// Finds the elements that stand more than once in some other one. They are lists wherever they stand, also when alone.
fn find_several(element: &Element, path: &mut String, several: &mut HashSet<String>) {
    let mut seen = HashSet::new();
    let length = path.len();
    for child in element.children() {
        path.push('/');
        path.push_str(&child.name);
        if !seen.insert(&child.name) {
            several.insert(path.clone());
        }
        find_several(child, path, several);
        path.truncate(length);
    }
}

struct Reading {
    /// Whether words that look like numbers are numbers.
    is_typed: bool,
    several: HashSet<String>,
    /// Whether the file says that the room around the texts belongs to them here.
    keeps_room: Cell<bool>,
}

impl Reading {
    fn meant(&self, text: &str) -> Data {
        match text {
            "true" if self.is_typed => Data::Truth(true),
            "false" if self.is_typed => Data::Truth(false),
            number if self.is_typed && is_number(number) => Data::Number(number.into()),
            _ => Data::text(text),
        }
    }

    fn value(&self, element: &Element, path: &mut String) -> Data {
        let before = self.keeps_room.get();
        if let Some((_, told)) = element.attributes.iter().find(|(name, _)| name == "xml:space") {
            self.keeps_room.set(told == "preserve");
        }
        let value = self.inside(element, path);
        self.keeps_room.set(before);
        value
    }

    fn inside(&self, element: &Element, path: &mut String) -> Data {
        if is_told(element, "items") {
            return Data::List(element.children().map(|child| self.below(child, path)).collect());
        }
        let is_of_own = |name: &str| name.strip_prefix(OWN).is_some_and(|rest| rest.starts_with(':'));
        let is_own = |name: &str| is_of_own(name) || name.strip_prefix("xmlns:") == Some(OWN);
        let attributes = element.attributes.iter().filter(|(name, _)| !is_own(name));
        let mut map: Map = attributes.map(|(name, value)| (format!("@{name}").into(), self.meant(value))).collect();
        let single = if element.children().next().is_none() { Some(self.single(element)) } else { None };
        match single {
            Some(value) if map.is_empty() && !is_told(element, "map") => return value,
            Some(Data::Null) => return Data::Map(map),
            Some(value) => {
                map.push((TEXT.into(), value));
                return Data::Map(map);
            }
            None => {}
        }
        let has_text = element.nodes.iter().any(|node| matches!(node, Node::Text(text) if !is_blank(text)));
        if has_text || is_in_turns(element) {
            map.push((CONTENT.into(), Data::List(self.content(element, has_text, path))));
        } else {
            self.children(element, &mut map, path);
        }
        Data::Map(map)
    }

    /// The value of an element with no other in it.
    fn single(&self, element: &Element) -> Data {
        let text = element.text();
        if is_told(element, "json") {
            return json::read(&text).map_or_else(|_| Data::text(&text), |tree| tree.data);
        }
        if is_told(element, "text") {
            return Data::Text(text.into());
        }
        if self.keeps_room.get() && !text.is_empty() {
            return self.meant(&text);
        }
        // Programs set a longer text on lines of its own.
        let trimmed = text.trim_matches([' ', '\t', '\n', '\r']);
        match () {
            () if text.is_empty() || trimmed.is_empty() && text.contains('\n') => Data::Null,
            () if trimmed.len() < text.len() && text.contains('\n') => self.meant(trimmed),
            () => self.meant(&text),
        }
    }

    fn below(&self, child: &Element, path: &mut String) -> Data {
        let length = path.len();
        path.push('/');
        path.push_str(&child.name);
        let value = self.value(child, path);
        path.truncate(length);
        value
    }

    fn content(&self, element: &Element, has_text: bool, path: &mut String) -> Vec<Data> {
        let item = |node: &Node| match node {
            Node::Text(text) => (has_text && !text.is_empty()).then(|| Data::text(text)),
            Node::Element(child) => Some(Data::Map(vec![(name_of(child), self.below(child, path))])),
        };
        element.nodes.iter().filter_map(item).collect()
    }

    fn children(&self, element: &Element, map: &mut Map, path: &mut String) {
        let mut counts: HashMap<Rc<str>, usize> = HashMap::new();
        element.children().for_each(|child| *counts.entry(name_of(child)).or_insert(0) += 1);
        for child in element.children() {
            let name = name_of(child);
            let value = self.below(child, path);
            let is_several = counts.get(&name).is_some_and(|&count| count > 1);
            // Those of one name stand one after the other here.
            if let Some((_, Data::List(list))) = map.last_mut().filter(|(other, _)| is_several && *other == name) {
                list.push(value);
                continue;
            }
            let is_list = is_several || is_told(child, "list") || self.several.contains(&format!("{path}/{}", child.name));
            let value = match value {
                _ if is_told(child, "none") => Data::List(Vec::new()),
                value if is_list => Data::List(vec![value]),
                value => value,
            };
            map.push((name, value));
        }
    }
}

/// Whether elements of one name stand apart from each other.
fn is_in_turns(element: &Element) -> bool {
    let (mut seen, mut before) = (HashSet::new(), None);
    element.children().any(|child| {
        let name = name_of(child);
        if before.as_ref() == Some(&name) {
            return false;
        }
        before = Some(name.clone());
        !seen.insert(name)
    })
}

pub fn write(data: &Data) -> String {
    let mut plain = Writer { is_own: false, ..Writer::default() };
    plain.file(data);
    // Most files need nothing of our own.
    if read(&plain.out).is_ok_and(|tree| tree.data == *data) {
        return plain.out;
    }
    let mut writer = Writer { is_own: true, is_typed: has_numbers(data), ..Writer::default() };
    writer.file(data);
    if writer.needs_own {
        writer.out.insert_str(writer.root_end, &format!(" xmlns:{OWN}=\"{SPACE}\""));
    }
    writer.out
}

fn has_numbers(data: &Data) -> bool {
    match data {
        Data::Number(_) | Data::Truth(_) => true,
        Data::List(list) => list.iter().any(has_numbers),
        Data::Map(map) => map.iter().any(|(_, value)| has_numbers(value)),
        Data::Null | Data::Text(_) => false,
    }
}

#[derive(Default)]
struct Writer {
    out: String,
    /// Whether attributes of our own may stand in it.
    is_own: bool,
    is_typed: bool,
    /// Whether one of them was needed.
    needs_own: bool,
    /// Where the tag of the outermost element has its attributes.
    root_end: usize,
    /// The prefixes that the elements around have explained, and how often.
    prefixes: HashMap<String, usize>,
}

/// The letters a name can begin with, by the standard.
fn can_begin(letter: char) -> bool {
    matches!(letter, 'A'..='Z' | '_' | 'a'..='z' | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}' | '\u{370}'..='\u{37D}'
        | '\u{37F}'..='\u{1FFF}' | '\u{200C}' | '\u{200D}' | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}'
        | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
}

fn can_stand(letter: char) -> bool {
    can_begin(letter) || matches!(letter, '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}' | '\u{2040}')
}

/// Whether the text is a name for XML, apart from a prefix before a colon.
fn is_name(text: &str) -> bool {
    text.starts_with(can_begin) && text.chars().all(can_stand)
}

impl Writer {
    fn file(&mut self, data: &Data) {
        if let Some((_, value)) = data.only() {
            self.explain(value, 1);
        }
        let single = data.only().filter(|(name, value)| self.is_right(name) && !matches!(value, Data::List(_)));
        self.out += "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";
        if self.is_own {
            let typed = if self.is_typed { " typed" } else { "" };
            let root = if single.is_none() { " root" } else { "" };
            self.out += &format!("<?{OWN}{typed}{root}?>\n");
        }
        let (name, value) = single.map_or(("root", data), |(name, value)| (name, value));
        self.element(name, value, "", Some(0));
        self.out.push('\n');
    }

    /// Keeps the prefixes that the attributes of an element explain, or forgets them behind it.
    fn explain(&mut self, value: &Data, step: isize) {
        let Data::Map(map) = value else { return };
        for prefix in map.iter().filter_map(|(name, _)| name.strip_prefix("@xmlns:")) {
            let count = self.prefixes.entry(prefix.to_owned()).or_insert(0);
            *count = count.saturating_add_signed(step);
        }
    }

    /// Whether the name can stand in XML as it is.
    fn is_right(&self, name: &str) -> bool {
        name.split_once(':').map_or_else(
            || is_name(name),
            |(prefix, rest)| {
                is_name(prefix) && is_name(rest) && (prefix == "xml" || self.prefixes.get(prefix).is_some_and(|&count| count > 0))
            },
        )
    }

    /// Whether a value of a map can stand as an attribute.
    fn as_attribute<'a>(&self, name: &'a str, value: &Data) -> Option<(&'a str, String)> {
        let name = name.strip_prefix('@')?;
        let is_right = name == "xmlns" || name.strip_prefix("xmlns:").is_some_and(is_name) || self.is_right(name);
        let text = match value {
            Data::Text(text) if !self.is_mistaken(text) && text.chars().all(is_allowed) => text.to_string(),
            Data::Number(number) if self.is_typed => number.to_string(),
            Data::Truth(is) if self.is_typed => is.to_string(),
            _ => return None,
        };
        (is_right && !name.contains(OWN)).then_some((name, text))
    }

    /// Whether the text would come back as a value of another kind.
    fn is_mistaken(&self, text: &str) -> bool {
        self.is_typed && (is_number(text) || text == "true" || text == "false")
    }

    fn line(&mut self, depth: Option<usize>) {
        if let Some(depth) = depth {
            self.out.push('\n');
            self.out.extend(std::iter::repeat_n("  ", depth));
        }
    }

    /// Writes an element. `hint` is what our own attribute has to say of it; without a depth no room may stand around it.
    fn element(&mut self, name: &str, value: &Data, hint: &str, depth: Option<usize>) {
        let mut hints = hint.to_owned();
        let mut hint = |word: &str| hints = format!("{hints} {word}").trim_start().to_owned();
        let mut attributes: Vec<(&str, String)> = Vec::new();
        let mut rest: Vec<(&Rc<str>, &Data)> = Vec::new();
        let mut text = None;
        match value {
            Data::Null => {}
            Data::Truth(is) => text = Some(is.to_string()),
            Data::Number(number) => text = Some(number.to_string()),
            Data::Text(value) if !value.chars().all(is_allowed) => {
                hint("json");
                text = Some(json::write_short(&Data::Text(value.clone())));
            }
            Data::Text(value) => {
                let is_edged = value.trim_matches([' ', '\t', '\n', '\r']).len() < value.len() && value.contains(['\n', '\r']);
                if value.is_empty() || is_edged || self.is_mistaken(value) {
                    hint("text");
                }
                text = Some(value.to_string());
            }
            Data::List(_) => hint("items"),
            Data::Map(map) => {
                self.explain(value, 1);
                for (name, value) in map {
                    match self.as_attribute(name, value) {
                        Some(attribute) => attributes.push(attribute),
                        None => rest.push((name, value)),
                    }
                }
                if let [(name, value)] = rest[..]
                    && **name == *TEXT
                    && !attributes.is_empty()
                    && matches!(value, Data::Text(_) | Data::Number(_) | Data::Truth(_))
                    && !matches!(value, Data::Text(text) if !text.chars().all(is_allowed) || text.is_empty())
                {
                    rest.clear();
                    let shown = match value {
                        Data::Text(text) | Data::Number(text) => text.to_string(),
                        other => json::write_short(other),
                    };
                    let is_edged = shown.trim_matches([' ', '\t', '\n', '\r']).len() < shown.len();
                    if matches!(value, Data::Text(_)) && (is_edged || self.is_mistaken(&shown)) {
                        hint("text");
                    }
                    text = Some(shown);
                } else if attributes.is_empty() && rest.is_empty() {
                    hint("map");
                }
            }
        }
        let tag = self.tag(name);
        self.out.push('<');
        self.out += &tag;
        if self.root_end == 0 {
            self.root_end = self.out.len();
        }
        for (name, value) in &attributes {
            self.out += &format!(" {name}=\"{}\"", quoted(value));
        }
        if tag != name {
            // Letters that XML has no room for are told as JSON does.
            let is_right = name.chars().all(is_allowed) && !name.starts_with('"');
            let told = if is_right { Cow::Borrowed(name) } else { json::write_short(&Data::text(name)).into() };
            self.own_attribute("name", &told);
        }
        if !hints.is_empty() {
            self.own_attribute("is", &hints);
        }
        let begin = self.out.len();
        self.out.push('>');
        let content = match &rest[..] {
            [(name, Data::List(list))] if ***name == *CONTENT && is_content(list) => Some(list),
            _ => None,
        };
        let inner = depth.map(|depth| depth + 1);
        match (value, text, content) {
            (_, Some(text), _) => self.out += &escaped(&text),
            (Data::List(list), ..) => {
                list.iter().for_each(|value| self.child("item", value, "", inner));
                self.end(!list.is_empty(), depth);
            }
            (_, _, Some(list)) => {
                let has_text = list.iter().any(|item| matches!(item, Data::Text(_)));
                let inner = inner.filter(|_| !has_text);
                for item in list {
                    match item {
                        Data::Text(text) => self.out += &escaped(text),
                        item => item.only().into_iter().for_each(|(name, value)| self.child(name, value, "", inner)),
                    }
                }
                self.end(!has_text, depth);
            }
            _ => {
                for (name, value) in &rest {
                    match value {
                        Data::List(list) if list.is_empty() => self.child(name, &Data::Null, "none", inner),
                        Data::List(list) => {
                            let hint = if list.len() == 1 { "list" } else { "" };
                            list.iter().for_each(|value| self.child(name, value, hint, inner));
                        }
                        value => self.child(name, value, "", inner),
                    }
                }
                self.end(!rest.is_empty(), depth);
            }
        }
        if self.out.len() == begin + 1 {
            self.out.truncate(begin);
            self.out += "/>";
        } else {
            self.out += &format!("</{tag}>");
        }
        self.explain(value, -1);
    }

    fn child(&mut self, name: &str, value: &Data, hint: &str, depth: Option<usize>) {
        self.line(depth);
        self.element(name, value, hint, depth);
    }

    fn end(&mut self, has_lines: bool, depth: Option<usize>) {
        if has_lines {
            self.line(depth);
        }
    }

    /// The name, or one as near to it as XML allows.
    fn tag(&self, name: &str) -> String {
        if self.is_right(name) {
            return name.to_owned();
        }
        let kept = name.trim_start_matches(['@', '#', '$']).chars();
        let kept: String = kept.map(|letter| if can_stand(letter) { letter } else { '_' }).collect();
        match () {
            () if kept.chars().all(|letter| letter == '_') => "value".to_owned(),
            () if is_name(&kept) => kept,
            () => format!("_{kept}"),
        }
    }

    fn own_attribute(&mut self, name: &str, value: &str) {
        if !self.is_own {
            return;
        }
        self.needs_own = true;
        self.out += &format!(" {OWN}:{name}=\"{}\"", quoted(value));
    }
}

/// Whether the values are what an element with text between others has in it.
fn is_content(list: &[Data]) -> bool {
    let is_item = |item: &Data| match item {
        Data::Text(text) => !text.is_empty() && text.chars().all(is_allowed),
        item => item.only().is_some_and(|(_, value)| !matches!(value, Data::List(_))),
    };
    let texts = || list.iter().map(|item| matches!(item, Data::Text(_)));
    let are_apart = !texts().zip(texts().skip(1)).any(|(one, other)| one && other);
    let has_words = list.iter().any(|item| matches!(item, Data::Text(text) if !is_blank(text)));
    let has_text = texts().any(|is_text| is_text);
    let names: Vec<_> = list.iter().filter_map(|item| item.only().map(|(name, _)| name)).collect();
    let is_in_turns = (1..names.len()).any(|at| names[at] != names[at - 1] && names[..at].contains(&names[at]));
    let is_any = !names.is_empty();
    is_any && list.iter().all(is_item) && are_apart && (has_words || !has_text && is_in_turns)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn short(text: &str) -> String {
        json::write_short(&read(text).unwrap().data)
    }

    #[test]
    fn elements_and_attributes_become_names() {
        for (text, json) in [
            ("<a><b>1</b><b>00420</b><c d='ş'/></a>", r#"{"a":{"b":["1","00420"],"c":{"@d":"ş"}}}"#),
            ("<a x='1'>t<!-- c --></a>", r##"{"a":{"@x":"1","#text":"t"}}"##),
            ("<a>\n  long\n</a>", r#"{"a":"long"}"#),
            ("<a> </a>", r#"{"a":" "}"#),
            (
                "<a xml:space='preserve'>\n one\n<b/></a>",
                r##"{"a":{"@xml:space":"preserve","#content":["\n one\n",{"b":null}]}}"##,
            ),
            (
                "<a xml:space='preserve'><b>\n one\n</b><c xml:space='default'>\n two\n</c></a>",
                r##"{"a":{"@xml:space":"preserve","b":"\n one\n","c":{"@xml:space":"default","#text":"two"}}}"##,
            ),
            (
                "<a converthingStatus='x' converthing='y'>t</a>",
                r##"{"a":{"@converthingStatus":"x","@converthing":"y","#text":"t"}}"##,
            ),
            ("<a>\n</a>", r#"{"a":null}"#),
            ("<p>one <b>two</b> three</p>", r##"{"p":{"#content":["one ",{"b":"two"}," three"]}}"##),
            ("<d>\n<k>1</k><v>2</v>\n<k>3</k><v>4</v></d>", r##"{"d":{"#content":[{"k":"1"},{"v":"2"},{"k":"3"},{"v":"4"}]}}"##),
            // One item alone is a list where others are several.
            ("<o><i><n>1</n></i><i><n>1</n><n>2</n></i></o>", r#"{"o":{"i":[{"n":["1"]},{"n":["1","2"]}]}}"#),
        ] {
            assert_eq!(short(text), json, "{text}");
        }
    }

    #[test]
    fn xml_comes_back_as_it_was() {
        for text in [
            "<a>\n  <b>1</b>\n  <b x=\"2\">00420</b>\n  <c/>\n</a>",
            "<p>one <b>two</b> &amp; three</p>",
            "<x:a xmlns:x=\"urn:x\" x:y=\"1\">\n  <x:b>İ</x:b>\n</x:a>",
            "<d>\n  <k>1</k>\n  <v>2</v>\n  <k>3</k>\n  <v>4</v>\n</d>",
            "<feed xmlns=\"urn:f\">\n  <entry>\n    <n>1</n>\n  </entry>\n  <entry>\n    <n>1</n>\n    <n>2</n>\n  </entry>\n</feed>",
        ] {
            let text = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{text}\n");
            assert_eq!(write(&read(&text).unwrap().data), text);
        }
    }

    #[test]
    fn what_xml_cannot_say_is_told_beside_it() {
        let data = json::read(r#"{"a b":[1],"c":[],"d":"5"}"#).unwrap().data;
        let written = write(&data);
        assert!(written.contains("<?converthing typed root?>"), "{written}");
        assert!(written.contains("<a_b converthing:name=\"a b\""), "{written}");
        assert_eq!(read(&written).unwrap().data, data, "{written}");
        assert!(!write(&json::read(r#"{"a":{"b":"x"}}"#).unwrap().data).contains(OWN));
    }
}
