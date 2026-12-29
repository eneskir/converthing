//! Nested values as JSON, XML and YAML have them, and the ways from one of these into the others.

mod json;
mod xml;
mod yaml;

use std::rc::Rc;

use crate::charset::{self, BROKEN_LETTERS};
use crate::error::Result;
use crate::kind::Kind;

pub use json::{is_number, read as read_json, write_short as write_json_short};

/// Deeper files are made to break programs.
const DEEPEST: usize = 500;

const COMMENTS: &str = "the comments are not in it";
const TWINS: &str = "of names that stand twice in one place only the last one is in it";

#[derive(Clone, Debug, PartialEq)]
pub enum Data {
    Null,
    Truth(bool),
    /// As JSON writes it, with every digit of the file.
    Number(Rc<str>),
    Text(Rc<str>),
    List(Vec<Self>),
    Map(Map),
}

/// In the order of the file.
pub type Map = Vec<(Rc<str>, Data)>;

impl Data {
    pub fn text(text: &str) -> Self {
        Self::Text(text.into())
    }

    /// The name in it, if it is a map with only this one.
    fn only(&self) -> Option<(&Rc<str>, &Self)> {
        if let Self::Map(map) = self
            && let [(name, value)] = &map[..]
        {
            Some((name, value))
        } else {
            None
        }
    }
}

/// A file with values, read.
#[derive(Debug)]
pub struct Tree {
    pub data: Data,
    pub losses: Vec<String>,
}

fn lose(losses: &mut Vec<String>, what: &str) {
    if !losses.iter().any(|loss| loss == what) {
        losses.push(what.to_owned());
    }
}

/// Leaves of every name only the last value, as most programs do. Tells whether there was another.
fn without_twins(map: &mut Map) -> bool {
    let mut order: Vec<usize> = (0..map.len()).collect();
    order.sort_by(|&one, &other| map[one].0.cmp(&map[other].0));
    let is_twin = |pair: &[usize]| map[pair[0]].0 == map[pair[1]].0;
    let mut earlier: Vec<usize> = order.windows(2).filter(|pair| is_twin(pair)).map(|pair| pair[0]).collect();
    earlier.sort_unstable();
    let mut at = 0;
    map.retain(|_| {
        at += 1;
        earlier.binary_search(&(at - 1)).is_err()
    });
    !earlier.is_empty()
}

pub fn is_data(kind: Kind) -> bool {
    matches!(kind, Kind::Json | Kind::Xml | Kind::Yaml)
}

pub fn read(bytes: &[u8], kind: Kind) -> Result<Tree> {
    let (text, is_broken) = if kind == Kind::Xml {
        let text = crate::xml::text_of(bytes);
        let is_broken = text.contains(char::REPLACEMENT_CHARACTER);
        (text, is_broken)
    } else {
        let letters = charset::read(bytes, None);
        (letters.text, letters.broken > 0)
    };
    let mut tree = match kind {
        Kind::Json => json::read(&text)?,
        Kind::Yaml => yaml::read(&text)?,
        _ => xml::read(&text)?,
    };
    if is_broken {
        lose(&mut tree.losses, BROKEN_LETTERS);
    }
    Ok(tree)
}

pub fn write(data: &Data, kind: Kind) -> String {
    match kind {
        Kind::Json => json::write(data) + "\n",
        Kind::Yaml => yaml::write(data),
        _ => xml::write(data),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_of_twins_stays() {
        let map = |names: &str| -> Map {
            names.char_indices().map(|(at, name)| (name.to_string().into(), Data::Number(at.to_string().into()))).collect()
        };
        let mut twins = map("abcab");
        assert!(without_twins(&mut twins));
        assert_eq!(twins, map("abcab")[2..]);
        assert!(!without_twins(&mut map("abc")));
    }

    #[test]
    fn values_come_back_through_every_kind() {
        let text = r##"{"ad":"Işık \"A\"","İl":{"no":34,"posta":"00420","tel":"5321234567"},"liste":[1,-2.50,1e5,true,false,null,"","null","yes","2024-03-05"],"tek":["bir"],"boş":[],"hiç":{},"a.b":" x ","iç":[[1,[2]],[],{"a":[{"b":1},{"b":2}]}],"1 x":"ağaç\nçiçek\n","@id":"7","#text":"söz","":"","名前":"東京","satır":"a\r\n\tb\u0001"}"##;
        let first = json::read(text).unwrap().data;
        for kind in [Kind::Json, Kind::Yaml, Kind::Xml] {
            let written = write(&first, kind);
            let again = read(written.as_bytes(), kind).unwrap();
            assert_eq!(json::write(&again.data), json::write(&first), "{written}");
            assert!(again.losses.is_empty(), "{:?}", again.losses);
        }
        for text in [
            "[]",
            "{}",
            "null",
            "5",
            "\"5\"",
            "\"\"",
            "[[]]",
            "[{}]",
            "{\"a\":{}}",
            "{\"a\":[null]}",
            "[1,[2,3]]",
            "{\"a\":{\"b\":1}}",
            "[\"\"]",
        ] {
            let first = json::read(text).unwrap().data;
            for kind in [Kind::Json, Kind::Yaml, Kind::Xml] {
                let written = write(&first, kind);
                assert_eq!(read(written.as_bytes(), kind).unwrap().data, first, "{text} as {written}");
            }
        }
    }
}
