//! Takes elements and attributes out of a text of XML; everything else stays letter for letter.

use std::borrow::Cow;
use std::ops::Range;

use crate::error::Result;
use crate::xml::{self, Event, Reader, Tag};

/// What becomes of an element.
pub(super) enum Act {
    Stay,
    Drop,
    /// Only what is in it stays.
    Unwrap,
    /// It is called so, and has nothing but what is in it.
    Rename(String),
    /// This stands there instead, as it is.
    Becomes(String),
    /// It says this and nothing else.
    Says(String),
    /// Attributes by the places they fill, with what stands there instead.
    Changes(Vec<(Range<usize>, String)>),
}

/// An element that has just begun.
pub(super) struct Seen<'a, 'b> {
    pub tag: &'b Tag<'a>,
    /// The names of those around it.
    pub within: &'b [&'a str],
    text: &'a str,
    from: usize,
}

impl<'a> Seen<'a, '_> {
    /// Where it begins in the text.
    pub fn from(&self) -> usize {
        self.from
    }

    /// The name, if it belongs to the main language of the file.
    pub fn own(&self) -> &'a str {
        let first = self.within.first().map_or(self.tag.name, |name| *name);
        if prefix(first) == prefix(self.tag.name) { self.tag.local() } else { "" }
    }

    /// The name of the one so many steps around it.
    pub fn around(&self, steps: usize) -> &'a str {
        self.within.iter().rev().nth(steps).map_or("", |name| xml::local(name))
    }

    /// The words in it.
    pub fn said(&self) -> String {
        let mut reader = Reader::new(&self.text[self.from..]);
        reader.turn().and_then(|_| reader.text()).unwrap_or_default()
    }

    /// The words in each element right inside of it.
    pub fn parts(&self) -> Vec<String> {
        let mut reader = Reader::new(&self.text[self.from..]);
        let mut parts = Vec::new();
        while let Ok(Some(event)) = reader.turn() {
            match event {
                Event::Begin(_) if reader.depth() == 2 => parts.push(reader.text().unwrap_or_default()),
                Event::End(_) if reader.depth() == 0 => break,
                _ => {}
            }
        }
        parts
    }

    /// Whether elements stand in each other in it as told, the first right inside of this one. Tells the attributes of the last.
    pub fn holds(&self, path: &[&str]) -> Option<Tag<'a>> {
        find(&self.text[self.from..], path).map(|(tag, _)| tag)
    }

    /// Takes attributes out, or gives them another value.
    pub fn change(&self, mut new: impl FnMut(&str, &str) -> Option<Option<String>>) -> Act {
        let mut changes = Vec::new();
        for (place, name, value) in self.tag.places(self.text) {
            if let Some(new) = new(name, &value) {
                changes.push((place, new.map_or_else(String::new, |new| format!(" {name}=\"{}\"", xml::quoted(&new)))));
            }
        }
        if changes.is_empty() { Act::Stay } else { Act::Changes(changes) }
    }
}

fn prefix(name: &str) -> &str {
    name.split_once(':').map_or("", |(prefix, _)| prefix)
}

/// The first element on this path below the one that `text` begins with, and where it stands.
pub(super) fn find<'a>(text: &'a str, path: &[&str]) -> Option<(Tag<'a>, Range<usize>)> {
    let mut reader = Reader::new(text);
    let mut met = 0;
    loop {
        let from = reader.at();
        match reader.turn().ok()?? {
            Event::Begin(tag) if reader.depth() == met + 2 => {
                if tag.local() == path[met] {
                    met += 1;
                    if met == path.len() {
                        reader.skip().ok()?;
                        return Some((tag, from..reader.at()));
                    }
                } else {
                    reader.skip().ok()?;
                }
            }
            Event::End(_) if reader.depth() == 0 => return None,
            Event::End(_) => met = met.min(reader.depth().saturating_sub(1)),
            _ => {}
        }
    }
}

/// The text after `act` has said of every element what becomes of it.
pub(super) fn cut<'a>(text: &'a str, mut act: impl FnMut(&Seen<'a, '_>) -> Act) -> Result<Cow<'a, str>> {
    let mut reader = Reader::new(text);
    let mut changes: Vec<(Range<usize>, String)> = Vec::new();
    let mut within: Vec<&str> = Vec::new();
    // What stands instead of the end of each open element.
    let mut ends: Vec<Option<String>> = Vec::new();
    loop {
        let from = reader.at();
        let tag = match reader.turn()? {
            None => break,
            Some(Event::Begin(tag)) => tag,
            Some(Event::End(_)) => {
                within.pop();
                if let Some(end) = ends.pop().flatten() {
                    changes.push((from..reader.at(), end));
                }
                continue;
            }
            Some(_) => continue,
        };
        let act = act(&Seen { tag: &tag, within: &within, text, from });
        let end = match act {
            Act::Unwrap => Some(String::new()),
            Act::Rename(ref name) => Some(format!("</{name}>")),
            _ => None,
        };
        match act {
            Act::Stay => {}
            Act::Unwrap => changes.push((from..reader.at(), String::new())),
            Act::Rename(name) => changes.push((from..reader.at(), format!("<{name}>"))),
            Act::Becomes(new) => {
                reader.skip()?;
                changes.push((from..reader.at(), new));
                continue;
            }
            Act::Changes(new) => changes.extend(new),
            Act::Drop => {
                reader.skip()?;
                changes.push((from..reader.at(), String::new()));
                continue;
            }
            Act::Says(words) => {
                let begin = reader.at();
                let is_closed = text[from..begin].ends_with("/>");
                reader.skip()?;
                let end = if is_closed { begin } else { begin + text[begin..reader.at()].rfind("</").unwrap_or(0) };
                if !is_closed {
                    changes.push((begin..end, xml::escaped(&words).into_owned()));
                }
                continue;
            }
        }
        within.push(tag.name);
        ends.push(end);
    }
    Ok(applied(text, changes))
}

/// The text with these parts of it replaced, which do not lie in each other.
pub(super) fn applied(text: &str, mut changes: Vec<(Range<usize>, String)>) -> Cow<'_, str> {
    if changes.is_empty() {
        return Cow::Borrowed(text);
    }
    changes.sort_by_key(|(place, _)| (place.start, place.end));
    let (mut out, mut from) = (String::with_capacity(text.len()), 0);
    for (place, new) in changes {
        out += text.get(from..place.start).unwrap_or_default();
        out += &new;
        from = from.max(place.end);
    }
    out += &text[from..];
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_named_changes() {
        let text = r#"<?xml version="1.0"?><w:a x='1'> <w:gone y="2"><w:b/></w:gone><w:in><w:b>one</w:b></w:in><w:says>old</w:says><w:in/>&amp;<w:old z="1">1</w:old><w:raw>2</w:raw></w:a>"#;
        let new = cut(text, |seen| match seen.own() {
            "gone" => Act::Drop,
            "in" => Act::Unwrap,
            "says" => Act::Says("a<b".into()),
            "old" => Act::Rename("w:new".into()),
            "raw" => Act::Becomes("<w:c/>".into()),
            "a" => seen.change(|name, _| (name == "x").then_some(None)),
            _ => Act::Stay,
        });
        assert_eq!(
            new.unwrap(),
            r#"<?xml version="1.0"?><w:a> <w:b>one</w:b><w:says>a&lt;b</w:says>&amp;<w:new>1</w:new><w:c/></w:a>"#
        );
        assert_eq!(cut(text, |_| Act::Stay).unwrap(), text);
    }

    #[test]
    fn a_path_is_followed_from_its_beginning() {
        let text = "<a><x><c/></x><b><d/></b><b><c n='1'/></b></a>";
        let (tag, place) = find(text, &["b", "c"]).unwrap();
        assert_eq!((tag.get("n").as_deref(), &text[place]), (Some("1"), "<c n='1'/>"));
        assert!(find(text, &["c"]).is_none());
    }
}
