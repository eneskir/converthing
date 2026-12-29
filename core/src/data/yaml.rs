//! Reads YAML 1.2 with what files still have from 1.1, and writes it so that readers of both take every value for the same.

use std::collections::HashMap;
use std::rc::Rc;

use super::json::{self, is_number};
use super::{BROKEN_LETTERS, COMMENTS, DEEPEST, Data, Map, TWINS, Tree, lose, without_twins};
use crate::error::{Result, damaged};

const TAGS: &str = "the kinds that a program of its own gave to values (tags) are not in it";
/// Values that point to others can grow without end.
const MOST_VALUES: usize = 5_000_000;

struct Reader<'a> {
    text: &'a str,
    at: usize,
    depth: usize,
    anchors: HashMap<&'a str, Data>,
    /// How many values were taken from others.
    repeated: usize,
    losses: Vec<String>,
}

/// What stands before a value.
#[derive(Clone, Copy, Default)]
struct Marks<'a> {
    anchor: Option<&'a str>,
    tag: Option<&'a str>,
}

/// Where a value stands.
#[derive(Clone, Copy)]
struct Place {
    /// How deep what it belongs to is set in; the whole file is at -1.
    parent: isize,
    /// Whether it begins a line, or follows the dash of a list, so that it can be a map itself.
    can_be_map: bool,
    /// Whether the dashes of a list can stand no deeper than the name it belongs to.
    can_stand_beside: bool,
}

pub fn read(text: &str) -> Result<Tree> {
    let text = if text.contains('\r') { text.replace("\r\n", "\n").replace('\r', "\n") } else { text.to_owned() };
    let text = text.trim_start_matches('\u{FEFF}');
    let mut reader = Reader { text, at: 0, depth: 0, anchors: HashMap::new(), repeated: 0, losses: Vec::new() };
    let mut all = Vec::new();
    while reader.begins_document(all.is_empty())? {
        reader.anchors.clear();
        let data = reader.value(Place { parent: -1, can_be_map: true, can_stand_beside: false })?;
        reader.pass()?;
        if !reader.is_over() {
            return reader.wrong("something that belongs to nothing stands");
        }
        all.push(data);
    }
    let data = match all.len() {
        0 => return damaged("there is no value in it"),
        1 => all.remove(0),
        _ => Data::List(all),
    };
    Ok(Tree { data, losses: reader.losses })
}

fn is_room(sign: Option<char>) -> bool {
    matches!(sign, None | Some(' ' | '\t' | '\n'))
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn wrong<T>(&self, what: &str) -> Result<T> {
        let line = self.text[..self.at].matches('\n').count() + 1;
        damaged(format!("{what} in line {line}"))
    }

    fn column(&self) -> isize {
        let begin = self.text[..self.at].rfind('\n').map_or(0, |at| at + 1);
        self.text[begin..self.at].chars().count() as isize
    }

    fn is_at_line_begin(&self) -> bool {
        self.at == 0 || self.text.as_bytes()[self.at - 1] == b'\n'
    }

    /// Whether the file or one of its documents ends here.
    fn is_over(&self) -> bool {
        self.rest().is_empty() || self.is_at_line_begin() && ["---", "..."].iter().any(|mark| self.has_word(mark))
    }

    fn has_word(&self, word: &str) -> bool {
        self.rest().strip_prefix(word).is_some_and(|rest| is_room(rest.chars().next()))
    }

    /// Passes everything before the next document, and tells whether there is one.
    fn begins_document(&mut self, is_first: bool) -> Result<bool> {
        let mut is_opened = is_first;
        loop {
            self.pass()?;
            if self.has_word("...") {
                self.at += 3;
                is_opened = true;
            } else if self.rest().starts_with('%') && self.is_at_line_begin() {
                self.at += self.rest().find('\n').unwrap_or(self.rest().len());
            } else if self.has_word("---") {
                self.at += 3;
                return Ok(true);
            } else {
                return Ok(is_opened && !self.rest().is_empty());
            }
        }
    }

    /// Passes room, empty lines and comments, and tells whether a line ended.
    fn pass(&mut self) -> Result<bool> {
        let mut is_new_line = false;
        loop {
            let rest = self.rest();
            let trimmed = rest.trim_start_matches([' ', '\t']);
            let room = rest.len() - trimmed.len();
            let is_comment =
                trimmed.starts_with('#') && (room > 0 || self.at == 0 || is_room(self.text[..self.at].chars().next_back()));
            if is_comment {
                lose(&mut self.losses, COMMENTS);
                self.at += room + trimmed.find('\n').unwrap_or(trimmed.len());
            } else if trimmed.starts_with('\n') {
                self.at += room + 1;
                is_new_line = true;
            } else {
                if (is_new_line || self.is_at_line_begin())
                    && rest[..room].contains('\t')
                    && !trimmed.is_empty()
                    && !trimmed.starts_with(['[', '{', ']', '}', '"'])
                {
                    return self.wrong("a line begins with a tab, which YAML does not allow,");
                }
                self.at += room;
                return Ok(is_new_line);
            }
        }
    }

    fn deeper<T>(&mut self, read: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.depth == DEEPEST {
            return self.wrong("values are nested too deep");
        }
        self.depth += 1;
        let value = read(self);
        self.depth -= 1;
        value
    }

    /// Everything that belongs to `place`; nothing there is a value as well.
    fn value(&mut self, mut place: Place) -> Result<Data> {
        let mut marks = Marks::default();
        // Marks before a map stand on a line of their own, others belong to the first name in it.
        let (mut outer, mut before_marks) = (marks, None);
        loop {
            let is_new_line = self.pass()?;
            place.can_be_map |= is_new_line;
            if is_new_line {
                (outer, before_marks) = (marks, None);
            }
            let is_list = self.has_word("-");
            let is_outside = self.column() <= place.parent
                && !(is_list && self.column() == place.parent && place.can_stand_beside && place.can_be_map);
            if self.is_over() || (is_new_line || self.is_at_line_begin()) && is_outside {
                return Ok(self.marked(Data::Null, &marks, Some("")));
            }
            let sign = self.peek().unwrap_or(' ');
            if !['&', '!'].contains(&sign) {
                break;
            }
            before_marks = before_marks.or(Some(self.at));
            let word = &self.rest()[..self.rest().find([' ', '\t', '\n']).unwrap_or(self.rest().len())];
            self.at += word.len();
            if sign == '&' { marks.anchor = Some(&word[1..]) } else { marks.tag = Some(word) }
        }
        let column = self.column();
        if self.has_word("-") {
            if !place.can_be_map {
                return self.wrong("a list begins behind a name");
            }
            let list = self.deeper(|reader| reader.list(column))?;
            return Ok(self.marked(list, &marks, None));
        }
        if self.has_word("?") || self.has_name()? {
            if !place.can_be_map {
                return self.wrong("a second name stands behind a name");
            }
            if let Some(begin) = before_marks {
                self.at = begin;
                marks = outer;
            }
            let column = self.column();
            let map = self.deeper(|reader| reader.map(column))?;
            return Ok(self.marked(map, &marks, None));
        }
        let begin = self.at;
        let (data, is_plain) = self.single(place.parent)?;
        let word = is_plain.then_some(&self.text[begin..self.at]);
        Ok(self.marked(data, &marks, word))
    }

    /// Gives a value what its marks ask for. `word` is what stands there without quotation marks.
    fn marked(&mut self, data: Data, marks: &Marks<'a>, word: Option<&str>) -> Data {
        let data = match (marks.tag, data) {
            (Some("!!str" | "!" | "!<tag:yaml.org,2002:str>"), data @ (Data::Null | Data::Truth(_) | Data::Number(_))) => {
                word.map_or(data, |word| Data::text(word.trim()))
            }
            (Some("!!int" | "!!float" | "!!bool" | "!!null"), Data::Text(text)) => meant(&text),
            (Some(tag), data) if !tag.starts_with("!!") && tag != "!" => {
                lose(&mut self.losses, TAGS);
                data
            }
            (_, data) => data,
        };
        if let Some(anchor) = marks.anchor {
            self.anchors.insert(anchor, data.clone());
        }
        data
    }

    /// Whether a name with a colon behind it begins here, on one line.
    fn has_name(&mut self) -> Result<bool> {
        let line = &self.rest()[..self.rest().find('\n').unwrap_or(self.rest().len())];
        let ends_name = |rest: &str| {
            let rest = rest.trim_start_matches([' ', '\t']);
            rest.strip_prefix(':').is_some_and(|rest| is_room(rest.chars().next()))
        };
        Ok(match self.peek() {
            Some(quote @ ('"' | '\'')) => quoted_end(line, quote).is_some_and(|end| ends_name(&line[end..])),
            Some('[' | '{') => {
                let begin = self.at;
                let losses = self.losses.clone();
                let is_name = line.contains("]:") || line.contains("}:");
                let is_name =
                    is_name && self.flow().is_ok() && !self.text[begin..self.at].contains('\n') && ends_name(self.rest());
                self.at = begin;
                self.losses = losses;
                is_name
            }
            Some('|' | '>' | '#') => false,
            _ => name_end(line).is_some(),
        })
    }

    fn list(&mut self, column: isize) -> Result<Data> {
        let mut list = Vec::new();
        loop {
            self.at += 1;
            list.push(self.value(Place { parent: column, can_be_map: true, can_stand_beside: false })?);
            self.pass()?;
            if self.is_over() || self.column() < column || self.column() == column && !self.has_word("-") {
                return Ok(Data::List(list));
            }
            if self.column() > column {
                return self.wrong("a line is not set in like the others");
            }
        }
    }

    fn map(&mut self, column: isize) -> Result<Data> {
        let (mut map, mut merged) = (Map::new(), Vec::new());
        loop {
            // Behind a name with a question mark another map can begin on the line of the colon.
            let can_be_map = self.has_word("?");
            let name = self.name(column)?;
            let value = self.value(Place { parent: column, can_be_map, can_stand_beside: true })?;
            match name {
                None if is_taken_in(&value) => merged.push(value),
                name => map.push((name.unwrap_or(TAKE_IN.into()), value)),
            }
            self.pass()?;
            if self.is_over() || self.column() < column {
                break;
            }
            if self.column() > column || !(self.has_word("?") || self.has_name()? || self.rest().starts_with(['&', '!'])) {
                return self.wrong("a name with a colon is missing or not set in like the others");
            }
        }
        if without_twins(&mut map) {
            lose(&mut self.losses, TWINS);
        }
        Ok(Data::Map(self.merge(map, merged)))
    }

    /// The name of a value with its colon passed, or nothing for `<<`, which takes in the values of other maps.
    fn name(&mut self, column: isize) -> Result<Option<Rc<str>>> {
        if self.has_word("?") {
            self.at += 1;
            let name = self.value(Place { parent: column, can_be_map: true, can_stand_beside: false })?;
            self.pass()?;
            if self.has_word(":") && self.column() == column {
                self.at += 1;
            } else {
                // A name without a value: the next line is another one, or it all ends.
                self.at = self.text[..self.at].trim_end_matches([' ', '\n']).len();
            }
            return Ok(Some(as_name(&name)));
        }
        let mut marks = Marks::default();
        while let Some(sign @ ('&' | '!')) = self.peek() {
            let word = &self.rest()[..self.rest().find([' ', '\n']).unwrap_or(self.rest().len())];
            if sign == '&' {
                marks.anchor = Some(&word[1..])
            } else {
                marks.tag = Some(word)
            }
            self.at += word.len();
            self.pass()?;
        }
        let rest = self.rest();
        let line = &rest[..rest.find('\n').unwrap_or(rest.len())];
        let name = match self.peek() {
            Some('"' | '\'' | '[' | '{') => as_name(&self.flow()?),
            Some('*') => as_name(&self.alias()?),
            _ => {
                let Some(end) = name_end(line) else { return self.wrong("a name has no colon behind it") };
                self.at += end;
                let name = line[..end].trim_end_matches([' ', '\t']);
                if name == TAKE_IN {
                    self.at += 1;
                    return Ok(None);
                }
                name.into()
            }
        };
        if let Some(anchor) = marks.anchor {
            self.anchors.insert(anchor, Data::Text(name.clone()));
        }
        self.pass()?;
        self.at += 1;
        Ok(Some(name))
    }

    fn merge(&mut self, map: Map, merged: Vec<Data>) -> Map {
        if merged.is_empty() {
            return map;
        }
        let mut all: Map = Vec::new();
        let lists = merged.into_iter().flat_map(|value| if let Data::List(list) = value { list } else { vec![value] });
        for (name, value) in lists.filter_map(|value| if let Data::Map(map) = value { Some(map) } else { None }).flatten() {
            if !all.iter().any(|(other, _)| *other == name) {
                all.push((name, value));
            }
        }
        for (name, value) in map {
            match all.iter_mut().find(|(other, _)| *other == name) {
                Some(place) => place.1 = value,
                None => all.push((name, value)),
            }
        }
        all
    }

    /// A value that is no list of lines, and whether it stands there without quotation marks.
    fn single(&mut self, parent: isize) -> Result<(Data, bool)> {
        Ok(match self.peek() {
            Some('"' | '\'' | '[' | '{') => {
                let data = self.flow()?;
                let rest = self.rest().trim_start_matches([' ', '\t']);
                if !(rest.is_empty() || rest.starts_with(['\n', '#'])) {
                    return self.wrong("something stands behind a value");
                }
                (data, false)
            }
            Some('*') => (self.alias()?, false),
            Some(style @ ('|' | '>')) => (Data::Text(self.block(style == '>', parent)?.into()), false),
            Some('%' | '@' | '`') => return self.wrong("a value begins with a sign that YAML keeps for itself"),
            _ => (meant(&self.plain(parent, false)?), true),
        })
    }

    fn alias(&mut self) -> Result<Data> {
        let word = self.rest().find([' ', '\t', '\n', ',', ']', '}']).map_or(self.rest(), |end| &self.rest()[..end]);
        let Some(data) = self.anchors.get(&word[1..]).cloned() else {
            return self.wrong("a value is taken from one that is not there");
        };
        self.repeated += count(&data);
        if self.repeated > MOST_VALUES {
            return self.wrong("values are repeated too often");
        }
        self.at += word.len();
        Ok(data)
    }

    /// A text without quotation marks. It goes on over all lines that are set in deeper than `parent`.
    fn plain(&mut self, parent: isize, is_flow: bool) -> Result<String> {
        let mut out = String::new();
        loop {
            let rest = self.rest();
            let end = plain_end(rest, is_flow);
            out += rest[..end].trim_end_matches([' ', '\t']);
            self.at += end;
            if end < rest.len() && !rest[end..].starts_with('\n') {
                // Only a comment, or what ends a value between brackets, can stand here.
                let is_named = !is_flow && rest[end..].starts_with(':');
                return if is_named { self.wrong("a second name stands behind a name") } else { Ok(out) };
            }
            let begin = self.at;
            let after = self.rest().trim_start_matches([' ', '\t', '\n']);
            let ends = self.text[begin..self.text.len() - after.len()].matches('\n').count();
            self.at = self.text.len() - after.len();
            let is_more = !after.is_empty() && !after.starts_with('#') && !self.is_over();
            let is_more = is_more && if is_flow { !after.starts_with([',', ']', '}', ':']) } else { self.column() > parent };
            if !is_more {
                self.at = begin;
                return Ok(out);
            }
            out += if ends > 1 { &NEW_LINES[..(ends - 1).min(NEW_LINES.len())] } else { " " };
        }
    }

    fn block(&mut self, is_folded: bool, parent: isize) -> Result<String> {
        let line = &self.rest()[..self.rest().find('\n').unwrap_or(self.rest().len())];
        self.at += line.len();
        let head = line[1..].split('#').next().unwrap_or_default().trim_end();
        let told = head.chars().find_map(|sign| sign.to_digit(10)).map(|width| parent.max(0) as usize + width as usize);
        if head.chars().any(|sign| !sign.is_ascii_digit() && !['+', '-'].contains(&sign)) {
            return self.wrong("something stands behind the sign of a text of several lines");
        }
        self.at += usize::from(!self.rest().is_empty());
        let width_of = |line: &str| line.len() - line.trim_start_matches(' ').len();
        let lines = || self.rest().split_inclusive('\n');
        let first = lines().find(|line| !line.trim_matches([' ', '\n']).is_empty());
        let width = told.unwrap_or_else(|| first.map_or(0, width_of));
        let mut kept: Vec<&str> = Vec::new();
        let mut length = 0;
        if width as isize > parent {
            for line in lines() {
                let inner = line.trim_end_matches('\n');
                let is_empty = inner.trim_matches(' ').is_empty();
                let is_end =
                    width == 0 && ["---", "..."].iter().any(|mark| inner == *mark || inner.starts_with(&format!("{mark} ")));
                if !is_empty && width_of(inner) < width || is_end {
                    break;
                }
                length += line.len();
                kept.push(inner.get(width..).unwrap_or_default());
            }
        }
        let is_ended = self.rest()[..length].ends_with('\n');
        self.at += length;
        let last = kept.iter().rposition(|line| !line.is_empty()).map_or(0, |last| last + 1);
        let mut out = if is_folded { folded(&kept[..last]) } else { kept[..last].join("\n") };
        let empty = kept.len() - last;
        match head.chars().find(|sign| ['+', '-'].contains(sign)) {
            Some('-') => {}
            Some(_) => out.extend(std::iter::repeat_n('\n', empty + usize::from(last > 0 && (is_ended || empty > 0)))),
            None => out += if last > 0 && (is_ended || empty > 0) { "\n" } else { "" },
        }
        Ok(out)
    }

    /// A value as JSON has it: between quotation marks or brackets, or a word inside of these.
    fn flow(&mut self) -> Result<Data> {
        match self.peek() {
            Some(quote @ ('"' | '\'')) => {
                let Some(length) = quoted_end(self.rest(), quote) else { return self.wrong("a text has no end") };
                let inner = &self.rest()[1..length - 1];
                let text = if quote == '"' { self.unescaped(inner)? } else { unfolded(inner).replace("''", "'") };
                self.at += length;
                Ok(Data::Text(text.into()))
            }
            Some('[') => self.deeper(Self::flow_list),
            Some('{') => self.deeper(Self::flow_map),
            Some('*') => self.alias(),
            _ => {
                let text = self.plain(-1, true)?;
                Ok(meant(&text))
            }
        }
    }

    /// The next sign between brackets.
    fn inner(&mut self) -> Result<char> {
        self.pass()?;
        match self.peek() {
            Some(sign) => Ok(sign),
            None => self.wrong("the file ends inside of a value"),
        }
    }

    /// A value between brackets with the marks before it.
    fn flow_value(&mut self) -> Result<Data> {
        let mut marks = Marks::default();
        while let sign @ ('&' | '!') = self.inner()? {
            let word = &self.rest()[..self.rest().find([' ', '\t', '\n', ',', ']', '}']).unwrap_or(self.rest().len())];
            self.at += word.len();
            if sign == '&' { marks.anchor = Some(&word[1..]) } else { marks.tag = Some(word) }
        }
        let is_plain = !matches!(self.peek(), Some('"' | '\'' | '[' | '{' | '*'));
        let begin = self.at;
        let data =
            if matches!(self.peek(), Some(',' | ']' | '}')) || self.has_flow_colon(false) { Data::Null } else { self.flow()? };
        let word = is_plain.then_some(&self.text[begin..self.at]);
        Ok(self.marked(data, &marks, word))
    }

    /// Whether a colon stands here that ends a name. Behind quotation marks it needs no room after it.
    fn has_flow_colon(&self, is_quoted: bool) -> bool {
        let after = self.rest().strip_prefix(':');
        after.is_some_and(|rest| is_quoted || is_room(rest.chars().next()) || rest.starts_with([',', ']', '}', '[', '{']))
    }

    /// A value, or the name and the value of a pair.
    fn flow_entry(&mut self) -> Result<(Data, Option<Data>)> {
        let is_told = self.has_word("?");
        self.at += usize::from(is_told);
        self.pass()?;
        let is_quoted = matches!(self.peek(), Some('"' | '\'' | '[' | '{'));
        let first = self.flow_value()?;
        self.pass()?;
        if !self.has_flow_colon(is_quoted) {
            return Ok((first, is_told.then_some(Data::Null)));
        }
        self.at += 1;
        Ok((first, Some(self.flow_value()?)))
    }

    /// Passes a comma, and tells whether another entry comes.
    fn goes_on(&mut self, end: char, is_first: bool) -> Result<bool> {
        let mut sign = self.inner()?;
        if sign == ',' && !is_first {
            self.at += 1;
            sign = self.inner()?;
        } else if sign != end && !is_first {
            return self.wrong("a comma is missing");
        }
        if sign == ',' {
            return self.wrong("a value is missing before a comma");
        }
        self.at += usize::from(sign == end);
        Ok(sign != end)
    }

    fn flow_list(&mut self) -> Result<Data> {
        self.at += 1;
        let mut list = Vec::new();
        while self.goes_on(']', list.is_empty())? {
            list.push(match self.flow_entry()? {
                (name, Some(value)) => Data::Map(vec![(as_name(&name), value)]),
                (value, None) => value,
            });
        }
        Ok(Data::List(list))
    }

    fn flow_map(&mut self) -> Result<Data> {
        self.at += 1;
        let (mut map, mut merged, mut is_first) = (Map::new(), Vec::new(), true);
        while self.goes_on('}', is_first)? {
            is_first = false;
            let is_bare = self.rest().starts_with(TAKE_IN);
            let (name, value) = self.flow_entry()?;
            let (name, value) = (as_name(&name), value.unwrap_or(Data::Null));
            if is_bare && *name == *TAKE_IN && is_taken_in(&value) { merged.push(value) } else { map.push((name, value)) }
        }
        if without_twins(&mut map) {
            lose(&mut self.losses, TWINS);
        }
        Ok(Data::Map(self.merge(map, merged)))
    }

    fn unescaped(&mut self, inner: &str) -> Result<String> {
        if !inner.contains('\\') {
            return Ok(unfolded(inner));
        }
        let mut out = String::new();
        let mut rest = inner;
        while let Some((before, after)) = rest.split_once('\\') {
            out += &unfolded(before);
            let sign = after.chars().next().unwrap_or(' ');
            rest = &after[sign.len_utf8().min(after.len())..];
            let width = match sign {
                'x' => 2,
                'u' => 4,
                'U' => 8,
                _ => 0,
            };
            if width > 0 {
                let code = rest.get(..width).filter(|code| code.bytes().all(|digit| digit.is_ascii_hexdigit()));
                let Some(mut code) = code.and_then(|code| u32::from_str_radix(code, 16).ok()) else {
                    return self.wrong("a letter has no right number");
                };
                rest = &rest[width..];
                // JSON writes the halves of a letter one after the other.
                let second = rest.strip_prefix("\\u").and_then(|rest| u32::from_str_radix(rest.get(..4)?, 16).ok());
                if let (0xD800..0xDC00, Some(second @ 0xDC00..0xE000)) = (code, second) {
                    code = 0x1_0000 + ((code - 0xD800) << 10) + second - 0xDC00;
                    rest = &rest[6..];
                }
                out.push(char::from_u32(code).unwrap_or_else(|| {
                    lose(&mut self.losses, BROKEN_LETTERS);
                    char::REPLACEMENT_CHARACTER
                }));
                continue;
            }
            out.push(match sign {
                '0' => '\0',
                'a' => '\u{7}',
                'b' => '\u{8}',
                't' | '\t' => '\t',
                'n' => '\n',
                'v' => '\u{B}',
                'f' => '\u{C}',
                'r' => '\r',
                'e' => '\u{1B}',
                'N' => '\u{85}',
                '_' => '\u{A0}',
                'L' => '\u{2028}',
                'P' => '\u{2029}',
                sign @ (' ' | '"' | '/' | '\\') => sign,
                '\n' => {
                    rest = rest.trim_start_matches([' ', '\t']);
                    continue;
                }
                _ => return self.wrong("a sign behind a backslash means nothing"),
            });
        }
        out += &unfolded(rest);
        Ok(out)
    }
}

/// Enough for every empty line that somebody means.
const NEW_LINES: &str = "\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n";

/// Long texts count for more, as each of them is written out again.
fn count(data: &Data) -> usize {
    let of_text = |text: &str| text.len() / 20;
    1 + match data {
        Data::List(list) => list.iter().map(count).sum(),
        Data::Map(map) => map.iter().map(|(name, value)| of_text(name) + count(value)).sum(),
        Data::Text(text) | Data::Number(text) => of_text(text),
        Data::Null | Data::Truth(_) => 0,
    }
}

/// Names can be anything in YAML, and text everywhere else.
fn as_name(data: &Data) -> Rc<str> {
    match data {
        Data::Text(text) | Data::Number(text) => text.clone(),
        data => json::write_short(data).into(),
    }
}

/// Where a text ends that begins with a quotation mark, that mark included.
fn quoted_end(text: &str, quote: char) -> Option<usize> {
    let mut at = 1;
    loop {
        at += text.get(at..)?.find([quote, '\\'])?;
        let rest = &text[at..];
        if quote == '\'' && rest.starts_with("''") || quote == '"' && rest.starts_with('\\') {
            at += 1 + rest[1..].chars().next()?.len_utf8();
        } else if rest.starts_with('\\') {
            at += 1;
        } else {
            return Some(at + 1);
        }
    }
}

/// Where a word without quotation marks ends on its line.
fn plain_end(text: &str, is_flow: bool) -> usize {
    let mut before = ' ';
    for (at, sign) in text.char_indices() {
        let next = text[at + sign.len_utf8()..].chars().next();
        let is_end = match sign {
            '\n' => true,
            ':' => is_room(next) || is_flow && matches!(next, Some(',' | '[' | ']' | '{' | '}')),
            '#' => at > 0 && is_room(Some(before)),
            ',' | '[' | ']' | '{' | '}' => is_flow,
            _ => false,
        };
        if is_end {
            return at;
        }
        before = sign;
    }
    text.len()
}

/// Where the colon behind a name without quotation marks stands.
fn name_end(line: &str) -> Option<usize> {
    let end = plain_end(line, false);
    line[end..].starts_with(':').then_some(end)
}

/// The lines of a text between quotation marks as one; an empty line is where a new one begins.
fn unfolded(text: &str) -> String {
    if !text.contains('\n') {
        return text.to_owned();
    }
    let room = [' ', '\t'];
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = String::new();
    let mut empty = 0;
    for (number, line) in lines.iter().enumerate() {
        let (is_first, is_last) = (number == 0, number + 1 == lines.len());
        let line = if is_first { line } else { line.trim_start_matches(room) };
        let line = if is_last { line } else { line.trim_end_matches(room) };
        if is_first {
            out += line;
            continue;
        }
        if line.is_empty() && !is_last {
            empty += 1;
            continue;
        }
        if empty > 0 {
            out.extend(std::iter::repeat_n('\n', empty))
        } else {
            out.push(' ')
        }
        empty = 0;
        out += line;
    }
    out
}

/// The lines of a text behind `>`: one line goes on in the next, unless these are set in deeper or have none between.
fn folded(lines: &[&str]) -> String {
    let is_deep = |line: &str| line.starts_with([' ', '\t']);
    let mut out = String::new();
    let mut at = 0;
    // Empty lines before the first one stay.
    while at < lines.len() && lines[at].is_empty() {
        out.push('\n');
        at += 1;
    }
    while at < lines.len() {
        let line = lines[at];
        out += line;
        let next = lines[at + 1..].iter().position(|line| !line.is_empty()).map(|step| at + 1 + step);
        let Some(next) = next else { break };
        let empty = next - at - 1;
        let is_kept = is_deep(line) || is_deep(lines[next]);
        if empty == 0 && !is_kept {
            out.push(' ');
        }
        out.extend(std::iter::repeat_n('\n', empty + usize::from(is_kept)));
        at = next;
    }
    out
}

/// The value that a word without quotation marks means. What is rather a name made of digits stays text.
fn meant(text: &str) -> Data {
    let whole =
        |digits: &str, base: u32| u128::from_str_radix(digits, base).map(|number| Data::Number(number.to_string().into()));
    match text {
        "" | "~" | "null" | "Null" | "NULL" => Data::Null,
        "true" | "True" | "TRUE" => Data::Truth(true),
        "false" | "False" | "FALSE" => Data::Truth(false),
        number if is_number(number) => Data::Number(number.into()),
        _ => {
            let other = match text.get(..2) {
                Some("0x") => whole(&text[2..], 16).ok(),
                Some("0o") => whole(&text[2..], 8).ok(),
                _ => {
                    let (sign, digits) = text.strip_prefix('-').map_or(("", text), |digits| ("-", digits));
                    let fuller = if digits.starts_with('.') { format!("{sign}0{digits}") } else { format!("{text}0") };
                    let is_short = digits.starts_with('.') || digits.ends_with('.');
                    (is_short && is_number(&fuller)).then(|| Data::Number(fuller.into()))
                }
            };
            other.unwrap_or_else(|| Data::text(text))
        }
    }
}

pub fn write(data: &Data) -> String {
    let mut out = String::new();
    match data {
        Data::List(list) if !list.is_empty() => put_list(list, 0, &mut out),
        Data::Map(map) if !map.is_empty() => put_map(map, 0, &mut out),
        single => put_single(single, 0, &mut out),
    }
    out
}

fn room(depth: usize, out: &mut String) {
    out.extend(std::iter::repeat_n("  ", depth));
}

fn put_list(list: &[Data], depth: usize, out: &mut String) {
    for (at, value) in list.iter().enumerate() {
        if at > 0 {
            room(depth, out);
        }
        *out += "- ";
        match value {
            Data::List(list) if !list.is_empty() => put_list(list, depth + 1, out),
            Data::Map(map) if !map.is_empty() => put_map(map, depth + 1, out),
            single => put_single(single, depth + 1, out),
        }
    }
}

fn put_map(map: &Map, depth: usize, out: &mut String) {
    /// Readers look no farther for the colon.
    const LONGEST_NAME: usize = 1000;
    for (at, (name, value)) in map.iter().enumerate() {
        if at > 0 {
            room(depth, out);
        }
        let name = if is_bare(name) { name.to_string() } else { quoted(name) };
        if name.len() > LONGEST_NAME {
            *out += &format!("? {name}\n");
            room(depth, out);
        } else {
            *out += &name;
        }
        out.push(':');
        match value {
            Data::List(list) if !list.is_empty() => {
                out.push('\n');
                room(depth + 1, out);
                put_list(list, depth + 1, out);
            }
            Data::Map(map) if !map.is_empty() => {
                out.push('\n');
                room(depth + 1, out);
                put_map(map, depth + 1, out);
            }
            single => {
                out.push(' ');
                put_single(single, depth + 1, out);
            }
        }
    }
}

fn put_single(data: &Data, depth: usize, out: &mut String) {
    match data {
        Data::Text(text) if is_bare(text) => *out += text,
        Data::Text(text) if depth > 0 && is_page(text) => {
            let ending = text.len() - text.trim_end_matches('\n').len();
            *out += ["|-", "|", "|+"][ending.min(2)];
            for line in text[..text.len() - ending.min(1)].split('\n') {
                out.push('\n');
                if !line.is_empty() {
                    room(depth, out);
                    *out += line;
                }
            }
        }
        Data::Text(text) => *out += &quoted(text),
        other => *out += &json::write_short(other),
    }
    out.push('\n');
}

/// Whether every reader takes these signs for a text without quotation marks.
fn is_bare(text: &str) -> bool {
    const WORDS: [&str; 10] = ["null", "true", "false", "yes", "no", "on", "off", "y", "n", "~"];
    let Some(first) = text.chars().next() else { return false };
    let is_sign = first.is_whitespace() || "-?:,[]{}#&*!|>'\"%@`=<".contains(first);
    let is_like_number = (first.is_ascii_digit() || "+-.".contains(first))
        && text.chars().all(|sign| sign.is_ascii_hexdigit() || "xX+-.:_oOTtZz infINFanN".contains(sign));
    !is_sign
        && !is_like_number
        && !WORDS.iter().any(|word| text.eq_ignore_ascii_case(word))
        && !text.ends_with([' ', ':'])
        && !text.contains(": ")
        && !text.contains(" #")
        && text.chars().all(is_seen)
}

/// Letters that readers take as they are.
fn is_seen(letter: char) -> bool {
    !letter.is_control() && !matches!(letter, '\u{2028}' | '\u{2029}' | '\u{FEFF}' | '\u{FFFE}' | '\u{FFFF}')
}

/// Whether the text can stand there line by line.
fn is_page(text: &str) -> bool {
    let is_right = |line: &str| line.chars().all(is_seen) && !line.ends_with(' ') && (line.is_empty() || !line.trim().is_empty());
    text.trim_end_matches('\n').contains('\n') && !text.starts_with([' ', '\n']) && text.split('\n').all(is_right)
}

fn quoted(text: &str) -> String {
    let mut out = String::new();
    json::put_text(text, &mut out);
    let is_odd = |letter: &char| !is_seen(*letter);
    if !out.contains(|letter| is_odd(&letter)) {
        return out;
    }
    out.chars().map(|letter| if is_odd(&letter) { format!("\\u{:04x}", u32::from(letter)) } else { letter.to_string() }).collect()
}

/// The name whose value is a map, or several, that the map around it takes in.
const TAKE_IN: &str = "<<";

fn is_taken_in(value: &Data) -> bool {
    let is_map = |value: &Data| matches!(value, Data::Map(_));
    is_map(value) || matches!(value, Data::List(list) if list.iter().all(is_map))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn short(text: &str) -> String {
        json::write_short(&read(text).unwrap_or_else(|error| panic!("{error}: {text}")).data)
    }

    #[test]
    fn a_long_text_cannot_be_repeated_without_end() {
        let file = |times: usize| format!("a: &a {}\nb: [{}]\n", "x".repeat(1_000_000), vec!["*a"; times].join(", "));
        assert!(read(&file(20)).is_ok());
        assert!(read(&file(20_000)).is_err());
    }

    #[test]
    fn lists_and_maps_are_read_by_how_they_are_set_in() {
        for (text, json) in [
            ("a: 1\nb:\n  c: x y\n  d:\n  - 1\n  - e: 2\n    f: 3\n", r#"{"a":1,"b":{"c":"x y","d":[1,{"e":2,"f":3}]}}"#),
            ("- - 1\n  - 2\n-\n  - 3\n-\n- a:\n", r#"[[1,2],[3],null,{"a":null}]"#),
            ("a:\n- 1\nb: 2", r#"{"a":[1],"b":2}"#),
            ("{a: 1, 'b': [x y, \"z\"], c, \"d\":e, f: }", r#"{"a":1,"b":["x y","z"],"c":null,"d":"e","f":null}"#),
            ("[a: 1, b]", r#"[{"a":1},"b"]"#),
            ("a: [1,\n  2] # c\nb: {\n}\n", r#"{"a":[1,2],"b":{}}"#),
            ("? a\n: 1\n? [b, c]\n: 2\n? d\n", r#"{"a":1,"[\"b\",\"c\"]":2,"d":null}"#),
            (
                "\"a b\": 1\n'c''d': 2\ne f: 3\nhttp://x.y: http://z:80/a#b\n",
                r#"{"a b":1,"c'd":2,"e f":3,"http://x.y":"http://z:80/a#b"}"#,
            ),
            ("ağaç: çınar\n東京: 日本\n", r#"{"ağaç":"çınar","東京":"日本"}"#),
        ] {
            assert_eq!(short(text), json, "{text}");
        }
    }

    #[test]
    fn words_mean_what_they_are_in_the_newer_standard() {
        let text = "[~, null, true, False, yes, no, 12, -1.50, .5, 0x1F, 0o17, 00420, +905321234567, 1_000, 2024-03-05, 12:30, .inf, \"5\", '', !!str 5, 1e5, !!int \"7\"]";
        let json = r#"[null,null,true,false,"yes","no",12,-1.50,0.5,31,15,"00420","+905321234567","1_000","2024-03-05","12:30",".inf","5","",5,1e5,7]"#;
        assert_eq!(short(text), json.replace("\"\",5,1e5", "\"\",\"5\",1e5"));
    }

    #[test]
    fn texts_of_several_lines_are_joined_as_they_say() {
        for (text, wanted) in [
            ("a: |\n  x\n   y\n\n  z\n", "x\n y\n\nz\n"),
            ("a: |-\n  x\n\n\n", "x"),
            ("a: |+\n  x\n\n", "x\n\n"),
            ("a: >\n  x\n  y\n\n  z\n   deep\n  w\n", "x y\nz\n deep\nw\n"),
            ("a: |2\n   x\n  y\n", " x\ny\n"),
            ("a: x\n  y\n\n  z\n", "x y\nz"),
            ("a: \"x\n  y\\\n  z\\n\n\n  w \"\n", "x yz\n\nw "),
            ("a: 'x\n\n  y'\n", "x\ny"),
        ] {
            assert_eq!(read(text).unwrap().data, Data::Map(vec![("a".into(), Data::text(wanted))]), "{text}");
        }
    }

    #[test]
    fn values_can_be_taken_from_others() {
        let text = "base: &b {x: 1, y: 2}\none:\n  <<: *b\n  y: 3\ntwo: *b\nlist: [&n 5, *n]\nkind: !Ref z\n";
        let tree = read(text).unwrap();
        assert_eq!(
            json::write_short(&tree.data),
            r#"{"base":{"x":1,"y":2},"one":{"x":1,"y":3},"two":{"x":1,"y":2},"list":[5,5],"kind":"z"}"#
        );
        assert_eq!(tree.losses, [TAGS]);
        assert_eq!(short("a: {<<4: 1, <<: 2, <<: {b: 3}}\n<<: x\n"), r#"{"a":{"b":3,"<<4":1,"<<":2},"<<":"x"}"#);
        assert_eq!(short("&a b: *a\nc: &m\n  &k d: 1\ne: *m\nf: *k\n"), r#"{"b":"b","c":{"d":1},"e":{"d":1},"f":"d"}"#);
        let bomb = (1..40).fold("a0: &a0 [x, x, x, x, x, x, x, x, x]\n".to_owned(), |text, at| {
            format!("{text}a{at}: &a{at} [{}]\n", vec![format!("*a{}", at - 1); 9].join(", "))
        });
        assert!(read(&bomb).is_err());
    }

    #[test]
    fn several_documents_are_a_list() {
        assert_eq!(short("%YAML 1.2\n---\na: 1\n...\n---\n- 2\n--- 3\n"), r#"[{"a":1},[2],3]"#);
        assert_eq!(short("# only\n---\nx\n"), r#""x""#);
    }

    #[test]
    fn broken_files_are_refused() {
        for text in [
            "",
            "# a",
            "a: b: c",
            "a: 1\n b: 2",
            "- a\nb: 1",
            "[1, 2",
            "{a: 1",
            "\"a",
            "a: *b",
            "a:\n\tb: 1",
            "a: 'x' y",
            "@a",
            "a: \"\\q\"",
        ] {
            assert!(read(text).is_err(), "{text}: {:?}", read(text));
        }
        assert!(read(&"[".repeat(100_000)).is_err() && read(&"- ".repeat(100_000)).is_err());
    }

    #[test]
    fn what_other_readers_would_take_for_something_else_is_quoted() {
        for text in [
            "yes",
            "No",
            "null",
            "",
            "00420",
            "1.5",
            "2024-03-05",
            "12:30:45",
            "0x1F",
            "- a",
            "a: b",
            "a #b",
            "#a",
            "a:",
            " a",
            "a ",
            "*a",
            "=",
            "<<",
            "1e3",
            ".inf",
            "~",
            "a\u{85}b",
            "+1",
        ] {
            assert!(!is_bare(text), "{text}");
        }
        for text in ["Işık", "a b", "a:b", "a#b", "12 Main Street", "nope", "https://a.b/c?d=e", "東京", "a - b", "it's"] {
            assert!(is_bare(text), "{text}");
        }
    }
}
