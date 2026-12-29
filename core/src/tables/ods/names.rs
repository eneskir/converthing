//! Gives the sheets of a workbook their names back. Excel writes `_` for every space and dot of them, but not in links, which
//! then lead nowhere.

use std::fs;
use std::io::Cursor;
use std::path::Path;

use crate::error::Result;
use crate::parts::Parts;
use crate::xml::{Event, Reader, local, plain, quoted};
use crate::zip::Writer;

const TYPE: &str = "mimetype";

/// `names` are those of all sheets, in their order.
pub fn restore(path: &Path, names: &[String]) -> Result<()> {
    let parts = Parts::open(fs::read(path)?)?;
    let main = parts.text("content.xml")?;
    let written = sheets(&main)?;
    let changed: Vec<Name> =
        written.iter().zip(names).filter(|(old, new)| old != new).map(|(old, new)| Name { old, new }).collect();
    // With another count nobody knows which is which.
    if changed.is_empty() || written.len() != names.len() {
        return Ok(());
    }
    let mut out = Writer::new(Cursor::new(Vec::new()));
    for name in parts.names() {
        if name == TYPE {
            out.store(name, &parts.bytes(name)?)?;
        } else if name == "content.xml" || name.ends_with("/content.xml") {
            out.pack_all(name, renamed(&parts.text(name)?, &changed, name == "content.xml").as_bytes())?;
        } else {
            out.pack_all(name, &parts.bytes(name)?)?;
        }
    }
    Ok(fs::write(path, out.finish()?.into_inner())?)
}

struct Name<'a> {
    old: &'a str,
    new: &'a str,
}

fn sheets(content: &str) -> Result<Vec<String>> {
    let mut reader = Reader::new(content);
    let mut found = Vec::new();
    while let Some(event) = reader.turn()? {
        if let Event::Begin(tag) = event
            && tag.name == "table:table"
        {
            found.push(tag.get("name").unwrap_or_default().into_owned());
        }
    }
    Ok(found)
}

/// Only attributes change, everything else stays as it is.
fn renamed(content: &str, names: &[Name], has_sheets: bool) -> String {
    let mut out = String::with_capacity(content.len() + 1024);
    let mut rest = content;
    while let Some(begin) = rest.find('<') {
        out += &rest[..begin];
        rest = &rest[begin..];
        let is_sheet = has_sheets && rest.starts_with("<table:table ");
        // Up to the end of the tag, one attribute after the other.
        while let Some(at) = rest.find(['>', '"', '\'']) {
            let mark = char::from(rest.as_bytes()[at]);
            let Some(length) = rest[at + 1..].find(mark).filter(|_| mark != '>') else {
                out += &rest[..=at];
                rest = &rest[at + 1..];
                break;
            };
            let (head, value) = (&rest[..at], &rest[at + 1..at + 1 + length]);
            let name = head.trim_end().trim_end_matches('=').rsplit([' ', '\n', '\t']).next().unwrap_or_default();
            out += head;
            match new_value(name, value, names, is_sheet) {
                Some(value) => out += &format!("\"{}\"", quoted(&value)),
                None => out += &rest[at..at + length + 2],
            }
            rest = &rest[at + length + 2..];
        }
    }
    out + rest
}

fn new_value(attribute: &str, value: &str, names: &[Name], is_sheet: bool) -> Option<String> {
    let name = local(attribute);
    let is_formula = ["formula", "condition", "expression"].contains(&name);
    let is_address = ["address", "addresses", "ranges"].iter().any(|end| name.ends_with(end));
    if !(is_sheet && name == "name" || is_formula || is_address) {
        return None;
    }
    let value = plain(value);
    if name == "name" {
        return names.iter().find(|name| name.old == value).map(|name| name.new.to_owned());
    }
    Some(moved(&value, names, is_formula)).filter(|new| *new != value)
}

/// Places such as `[Two_words.A1]` in a formula, or `Two_words.A1:Two_words.B2` where nothing else can stand.
fn moved(text: &str, names: &[Name], is_formula: bool) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let (mut is_place, mut is_text) = (!is_formula, false);
    let mut can_begin = is_place;
    let mut rest = text;
    while let Some(sign) = rest.chars().next() {
        if is_place && can_begin {
            let found = names.iter().find_map(|name| {
                let marked = format!("'{}'.", name.old.replace('\'', "''"));
                let after = rest.strip_prefix(&marked).or_else(|| rest.strip_prefix(name.old)?.strip_prefix('.'))?;
                Some((name.new, after))
            });
            if let Some((new, after)) = found {
                out += &format!("'{}'.", new.replace('\'', "''"));
                (rest, can_begin) = (after, false);
                continue;
            }
            // Another name, which may hold any of the signs below.
            if let Some(length) = rest.strip_prefix('\'').and_then(end_of_name) {
                out += &rest[..length + 1];
                (rest, can_begin) = (&rest[length + 1..], false);
                continue;
            }
        }
        match sign {
            '"' if is_formula && !is_place => is_text = !is_text,
            '[' if is_formula && !is_text => is_place = true,
            ']' if is_formula => is_place = false,
            _ => {}
        }
        can_begin = matches!(sign, '[' | ':' | '$' | ' ');
        out.push(sign);
        rest = &rest[sign.len_utf8()..];
    }
    out
}

/// How long it is with the mark at its end. Two marks stand for one in it.
fn end_of_name(text: &str) -> Option<usize> {
    let mut signs = text.char_indices().peekable();
    while let Some((at, sign)) = signs.next() {
        if sign == '\'' && signs.next_if(|(_, next)| *next == '\'').is_none() {
            return Some(at + 1);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: [Name; 3] = [
        Name { old: "Two_words", new: "Two words" },
        Name { old: "A_&_B", new: "A & B" },
        Name { old: "It's_(x)", new: "It's (x)" },
    ];

    #[test]
    fn places_of_formulas_move_and_their_texts_do_not() {
        let new = |text: &str| moved(text, &NAMES, true);
        assert_eq!(new("of:=['A_&_B'.A1]+SUM([Two_words.B1:.B4])"), "of:=['A & B'.A1]+SUM(['Two words'.B1:.B4])");
        assert_eq!(new("of:=\"[Two_words.A1]\"&['It''s_(x)'.$A$1]"), "of:=\"[Two_words.A1]\"&['It''s (x)'.$A$1]");
        assert_eq!(new("of:=[$Two_words.A1:$Two_words.B2]"), "of:=[$'Two words'.A1:$'Two words'.B2]");
        for same in ["of:=[Two_words2.A1]", "of:=[Not_Two_words.A1]", "of:=['a [Two_words.b'.A1]", "of:=Two_words.A1"] {
            assert_eq!(new(same), same);
        }
    }

    #[test]
    fn addresses_move_without_marks_around_them() {
        let new = |text: &str| moved(text, &NAMES, false);
        assert_eq!(new("A_&_B.$A$1:.$A$3"), "'A & B'.$A$1:.$A$3");
        assert_eq!(new("Two_words.A1:Two_words.B2 $It's_(x).C1"), "'Two words'.A1:'Two words'.B2 $'It''s (x)'.C1");
        assert_eq!(new("Other.A1:Other.B2"), "Other.A1:Other.B2");
    }

    #[test]
    fn only_sheets_and_what_leads_to_them_change() {
        let content = "<a><table:table table:name=\"A_&amp;_B\" x='\"'><c table:formula=\"of:=[Two_words.A1]&amp;1\" \
             office:string-value=\"Two_words.A1\">Two_words.A1 \"A_&amp;_B\"</c></table:table>\
             <table:named-range table:name=\"Two_words\" table:cell-range-address=\"$Two_words.$A$1\"/></a>";
        let wanted = content
            .replacen("\"A_&amp;_B\" x", "\"A &amp; B\" x", 1)
            .replace("[Two_words.A1]", "['Two words'.A1]")
            .replace("$Two_words.$A$1", "$'Two words'.$A$1");
        assert_eq!(renamed(content, &NAMES, true), wanted);
        assert_eq!(sheets(content).unwrap(), ["A_&_B"]);
    }
}
