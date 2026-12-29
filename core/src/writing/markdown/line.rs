//! What stands in the lines of a Markdown text: emphasis, links, code and pictures. The rules, and the order in which they are
//! tried, are those of CommonMark; crossed out words, bare addresses and notes are GitHub's.

use crate::writing::is_wide;
use std::collections::HashMap;
use std::fmt::Write;

use super::Manner;
use crate::html;
use crate::xml::{escaped, quoted};

/// Where the short names of links lead, by the name without its case.
pub type Links = HashMap<String, (String, String)>;

enum Token {
    /// As it goes into the page.
    Html(String),
    /// Signs that may put what follows or what is before them into another style.
    Run(usize),
    /// The bracket of a link that has begun, or its sign alone.
    Bracket(&'static str),
}

const NONE: usize = usize::MAX;

struct Run {
    sign: u8,
    /// How many are left, and how many there were.
    count: usize,
    first_count: usize,
    can_open: bool,
    can_close: bool,
    /// Elements that end and begin here.
    ends: String,
    begins: String,
    before: usize,
    after: usize,
}

struct Bracket {
    token: usize,
    is_picture: bool,
    /// The last run before it.
    run: usize,
    /// Where its text begins.
    at: usize,
    /// Whether another link is inside of it.
    is_dead: bool,
}

pub struct Line<'a> {
    text: &'a str,
    at: usize,
    links: &'a Links,
    /// The names of notes, in the order of their numbers.
    notes: &'a [String],
    manner: Manner,
    tokens: Vec<Token>,
    runs: Vec<Run>,
    last_run: usize,
    brackets: Vec<Bracket>,
}

/// The lines as HTML.
pub fn read(text: &str, links: &Links, notes: &[String], manner: Manner) -> String {
    let text = text.trim_matches([' ', '\t', '\n']);
    let (tokens, runs, brackets) = (Vec::new(), Vec::new(), Vec::new());
    let mut line = Line { text, at: 0, links, notes, manner, tokens, runs, last_run: NONE, brackets };
    while line.at < text.len() {
        line.turn();
    }
    line.pair(NONE);
    line.shown(0)
}

fn is_punctuation(sign: char) -> bool {
    let is_mark = matches!(sign, '\u{300}'..='\u{36F}' | '\u{200B}'..='\u{200F}' | '\u{20D0}'..='\u{20FF}' | '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}');
    sign.is_ascii_punctuation() || !sign.is_ascii() && !is_mark && !sign.is_alphanumeric() && !sign.is_whitespace()
}

/// Whether signs between these two can begin and end emphasis.
fn sides(before: char, after: char, manner: Manner) -> (bool, bool) {
    let is_lenient = !manner.is_strict;
    let is_sign = |sign: char| is_punctuation(sign) && !(is_lenient && is_wide(sign));
    let is_free = |sign: char| sign.is_whitespace() || is_sign(sign) || is_lenient && is_wide(sign);
    let left = !after.is_whitespace() && (!is_sign(after) || is_free(before));
    let right = !before.is_whitespace() && (!is_sign(before) || is_free(after));
    (left, right)
}

/// A name of a link or a note, by which it is found whatever its case and room.
pub fn folded(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase().to_uppercase().to_lowercase()
}

/// Text with the signs that a backslash or a name stands for.
pub fn unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['\\', '&']) {
        out += &rest[..at];
        let after = &rest[at + 1..];
        let sign = after.chars().next().filter(char::is_ascii_punctuation);
        if rest[at..].starts_with('\\') {
            out.push(sign.unwrap_or('\\'));
            rest = &after[sign.map_or(0, char::len_utf8)..];
        } else if let Some((sign, length)) = html::entity(after, false).filter(|&(_, length)| after[..length].ends_with(';')) {
            out += &sign;
            rest = &after[length..];
        } else {
            out.push('&');
            rest = after;
        }
    }
    out + rest
}

/// The address at the beginning of a text, and how long it is.
pub fn address(text: &str) -> Option<(String, usize)> {
    if let Some(inner) = text.strip_prefix('<') {
        let mut is_escaped = false;
        for (at, sign) in inner.char_indices() {
            match sign {
                _ if is_escaped => is_escaped = false,
                '\\' => is_escaped = true,
                '\n' | '<' => return None,
                '>' => return Some((unescaped(&inner[..at]), at + 2)),
                _ => {}
            }
        }
        return None;
    }
    let (mut depth, mut is_escaped, mut end) = (0_usize, false, text.len());
    for (at, sign) in text.char_indices() {
        match sign {
            _ if is_escaped && sign.is_ascii_punctuation() => is_escaped = false,
            sign if sign.is_ascii_whitespace() || sign.is_ascii_control() => {
                end = at;
                break;
            }
            '\\' => is_escaped = true,
            '(' => depth += 1,
            ')' if depth == 0 => {
                end = at;
                break;
            }
            ')' => depth -= 1,
            _ => is_escaped = false,
        }
        if depth > 32 {
            return None;
        }
    }
    (depth == 0).then(|| (unescaped(&text[..end]), end))
}

/// The title at the beginning of a text, and how long it is.
pub fn title(text: &str) -> Option<(String, usize)> {
    let open = text.chars().next()?;
    let close = match open {
        '"' | '\'' => open,
        '(' => ')',
        _ => return None,
    };
    let mut is_escaped = false;
    for (at, sign) in text.char_indices().skip(1) {
        match sign {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            _ if sign == close => return Some((unescaped(&text[1..at]), at + 1)),
            '(' if open == '(' => return None,
            _ => {}
        }
    }
    None
}

/// How much room there is at the beginning, with at most one end of a line in it.
pub fn room(text: &str) -> usize {
    let rest = text.trim_start_matches([' ', '\t']);
    let rest = rest.strip_prefix('\n').map_or(rest, |rest| rest.trim_start_matches([' ', '\t']));
    text.len() - rest.len()
}

/// A tag, a comment or another part of HTML at the beginning of a text, by how long it is.
pub fn html_length(text: &str) -> Option<usize> {
    let ends = |start: usize, end: &str| text[start..].find(end).map(|at| start + at + end.len());
    if text.starts_with("<!--") {
        return if text.starts_with("<!-->") { Some(5) } else { ends(4, "-->") };
    }
    if text.starts_with("<?") {
        return ends(2, "?>");
    }
    if text.starts_with("<![CDATA[") {
        return ends(9, "]]>");
    }
    if let Some(rest) = text.strip_prefix("<!") {
        return rest.starts_with(|sign: char| sign.is_ascii_alphabetic()).then(|| ends(2, ">"))?;
    }
    let is_end = text.starts_with("</");
    let name = &text[1 + usize::from(is_end)..];
    let length = name.find(|sign: char| !sign.is_ascii_alphanumeric() && sign != '-').unwrap_or(name.len());
    if !name.starts_with(|sign: char| sign.is_ascii_alphabetic()) {
        return None;
    }
    let mut rest = &name[length..];
    loop {
        let trimmed = rest.trim_start_matches([' ', '\t', '\n']);
        let is_apart = trimmed.len() < rest.len();
        if trimmed.starts_with('>') {
            return Some(text.len() - trimmed.len() + 1);
        }
        if is_end {
            return None;
        }
        if trimmed.starts_with("/>") {
            return Some(text.len() - trimmed.len() + 2);
        }
        let is_first = |sign: char| sign.is_ascii_alphabetic() || sign == '_' || sign == ':';
        if !is_apart || !trimmed.starts_with(is_first) {
            return None;
        }
        rest = trimmed.trim_start_matches(|sign: char| is_first(sign) || sign.is_ascii_digit() || sign == '.' || sign == '-');
        let Some(value) = rest.trim_start_matches([' ', '\t', '\n']).strip_prefix('=') else { continue };
        let value = value.trim_start_matches([' ', '\t', '\n']);
        rest = match value.chars().next()? {
            quote @ ('"' | '\'') => value[1..].split_once(quote)?.1,
            sign if " \t\n=<>`".contains(sign) => return None,
            _ => value.trim_start_matches(|sign: char| !sign.is_whitespace() && !"\"'=<>`".contains(sign)),
        };
    }
}

impl<'a> Line<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn put(&mut self, html: &str) {
        if let Some(Token::Html(before)) = self.tokens.last_mut() {
            *before += html;
        } else {
            self.tokens.push(Token::Html(html.to_owned()));
        }
    }

    fn text(&mut self, text: &str) {
        self.put(&escaped(text));
    }

    fn turn(&mut self) {
        let rest = self.rest();
        let sign = rest.as_bytes()[0];
        match sign {
            b'\n' => self.line_end(),
            b'\\' => self.backslash(),
            b'`' => self.code(),
            b'*' | b'_' | b'~' => self.run(sign),
            b'[' => self.open("["),
            b'!' if rest.starts_with("![") => self.open("!["),
            b']' => self.close(),
            b'<' => self.tag(),
            b'&' => match html::entity(&rest[1..], false).filter(|&(_, length)| rest[1..=length].ends_with(';')) {
                Some((sign, length)) => {
                    if sign == "\t" && !self.manner.is_strict {
                        // Somebody meant it.
                        self.put("<span style=\"white-space: pre\">\t</span>");
                    } else {
                        self.text(&sign);
                    }
                    self.at += length + 1;
                }
                None => self.pass(1),
            },
            b'h' | b'H' | b'w' | b'W' if self.bare_address() => {}
            b'@' if self.mail() => {}
            _ => {
                let is_special = |sign: char| "\n\\`*_~[!]<&hHwW@".contains(sign);
                let first = rest.chars().next().map_or(1, char::len_utf8);
                self.pass(rest[first..].find(is_special).map_or(rest.len(), |end| end + first));
            }
        }
    }

    /// Takes the next bytes as they are.
    fn pass(&mut self, count: usize) {
        self.text(&self.rest()[..count]);
        self.at += count;
    }

    fn line_end(&mut self) {
        let before = &self.text[..self.at];
        let is_break = before.ends_with("  ");
        if let Some(Token::Html(html)) = self.tokens.last_mut() {
            html.truncate(html.trim_end_matches(' ').len());
        }
        self.at += 1;
        self.at += self.rest().len() - self.rest().trim_start_matches([' ', '\t']).len();
        let is_inside = |sign: Option<char>| sign.is_some_and(is_wide);
        let is_joined = is_inside(before.trim_end().chars().next_back()) && is_inside(self.rest().chars().next());
        self.put(if is_break {
            "<br>\n"
        } else if is_joined {
            ""
        } else {
            "\n"
        });
    }

    fn backslash(&mut self) {
        self.at += 1;
        match self.rest().chars().next() {
            Some('\n') => {
                self.put("<br>\n");
                self.at += 1;
                self.at += self.rest().len() - self.rest().trim_start_matches([' ', '\t']).len();
            }
            Some(sign) if sign.is_ascii_punctuation() => self.pass(1),
            _ => self.text("\\"),
        }
    }

    fn code(&mut self) {
        let rest = self.rest();
        let count = rest.len() - rest.trim_start_matches('`').len();
        let mut at = count;
        while let Some(begin) = rest[at..].find('`').map(|step| at + step) {
            let end = begin + rest[begin..].len() - rest[begin..].trim_start_matches('`').len();
            if end - begin == count {
                let inner = rest[count..begin].replace('\n', " ");
                let is_padded = inner.starts_with(' ') && inner.ends_with(' ') && !inner.trim_matches(' ').is_empty();
                let inner = if is_padded { &inner[1..inner.len() - 1] } else { &inner };
                self.put(&format!("<code style=\"white-space: pre\">{}</code>", escaped(inner)));
                self.at += end;
                return;
            }
            at = end;
        }
        self.pass(count);
    }

    fn run(&mut self, sign: u8) {
        let rest = self.rest();
        let count = rest.bytes().take_while(|&other| other == sign).count();
        let before = self.text[..self.at].chars().next_back().unwrap_or('\n');
        let after = rest[count..].chars().next().unwrap_or('\n');
        let (left, right) = sides(before, after, self.manner);
        let (can_open, can_close) = match sign {
            b'_' => (left && (!right || is_punctuation(before)), right && (!left || is_punctuation(after))),
            b'~' if count > 2 => (false, false),
            _ => (left, right),
        };
        self.at += count;
        let number = self.runs.len();
        self.tokens.push(Token::Run(number));
        let (ends, begins) = (String::new(), String::new());
        self.runs.push(Run {
            sign,
            count,
            first_count: count,
            can_open,
            can_close,
            ends,
            begins,
            before: self.last_run,
            after: NONE,
        });
        if self.last_run != NONE {
            self.runs[self.last_run].after = number;
        }
        self.last_run = number;
    }

    fn take_out(&mut self, run: usize) {
        let (before, after) = (self.runs[run].before, self.runs[run].after);
        if before != NONE {
            self.runs[before].after = after;
        }
        if after == NONE {
            self.last_run = before;
        } else {
            self.runs[after].before = before;
        }
    }

    /// Finds which signs behind the run `bottom` belong together.
    fn pair(&mut self, bottom: usize) {
        let mut closer = self.last_run;
        while closer != NONE && closer != bottom && self.runs[closer].before != bottom {
            closer = self.runs[closer].before;
        }
        if closer == bottom {
            closer = NONE;
        }
        // Below these there is nothing for a closer of the same kind.
        let mut bottoms: HashMap<(u8, bool, usize), usize> = HashMap::new();
        while closer != NONE {
            let Run { sign, count, first_count, can_open, can_close, .. } = self.runs[closer];
            let next = self.runs[closer].after;
            if !can_close {
                closer = next;
                continue;
            }
            let key = (sign, can_open, if sign == b'~' { count } else { first_count % 3 });
            let floor = bottoms.get(&key).copied().unwrap_or(bottom);
            let mut opener = self.runs[closer].before;
            while opener != NONE && opener != bottom && opener != floor {
                let other = &self.runs[opener];
                let is_odd = (can_open || other.can_close)
                    && !first_count.is_multiple_of(3)
                    && (other.first_count + first_count).is_multiple_of(3);
                let fits = if sign == b'~' { other.count == count } else { !is_odd };
                if other.sign == sign && other.can_open && fits {
                    break;
                }
                opener = other.before;
            }
            if opener == NONE || opener == bottom || opener == floor {
                bottoms.insert(key, self.runs[closer].before);
                if !can_open {
                    self.take_out(closer);
                }
                closer = next;
                continue;
            }
            let used = if sign == b'~' { count } else { count.min(self.runs[opener].count).min(2) };
            let name = match (sign, used) {
                (b'~', _) => "del",
                (_, 2) => "strong",
                _ => "em",
            };
            // The signs nearest to the words are the inner ones.
            self.runs[opener].begins.insert_str(0, &format!("<{name}>"));
            let _ = write!(self.runs[closer].ends, "</{name}>");
            self.runs[opener].count -= used;
            self.runs[closer].count -= used;
            while self.runs[closer].before != opener {
                self.take_out(self.runs[closer].before);
            }
            if self.runs[opener].count == 0 {
                self.take_out(opener);
            }
            if self.runs[closer].count == 0 {
                self.take_out(closer);
                closer = next;
            }
        }
        while self.last_run != NONE && self.last_run != bottom {
            self.take_out(self.last_run);
        }
    }

    fn open(&mut self, sign: &'static str) {
        self.at += sign.len();
        self.tokens.push(Token::Bracket(sign));
        let (token, run) = (self.tokens.len() - 1, self.last_run);
        self.brackets.push(Bracket { token, is_picture: sign == "![", run, at: self.at, is_dead: false });
    }

    /// What stands behind a bracket that closes: an address in its place, or by its name.
    fn target(&mut self, inner: &str) -> Option<(String, String)> {
        let rest = self.rest();
        if let Some(target) = rest.strip_prefix('(').and_then(|inside| {
            let mut at = room(inside);
            let (address, length) = address(&inside[at..])?;
            at += length;
            let gap = room(&inside[at..]);
            let mut name = String::new();
            if gap > 0
                && let Some((told, length)) = title(&inside[at + gap..])
            {
                name = told;
                at += gap + length;
            }
            at += room(&inside[at..]);
            inside[at..].starts_with(')').then_some(((address, name), at + 2))
        }) {
            self.at += target.1;
            return Some(target.0);
        }
        let named = rest.strip_prefix('[').and_then(|inside| {
            let end = label_end(inside)?;
            Some((&inside[..end], end + 2))
        });
        let (name, length) = match named {
            Some((name, length)) if !name.trim().is_empty() => (name, length),
            Some((_, length)) => (inner, length),
            None => (inner, 0),
        };
        let target = (label_end(&format!("{name}]")) == Some(name.len())).then(|| self.links.get(&folded(name)))??.clone();
        self.at += length;
        Some(target)
    }

    fn close(&mut self) {
        self.at += 1;
        let Some(bracket) = self.brackets.pop() else { return self.text("]") };
        let inner = &self.text[bracket.at..self.at - 1];
        if let Some(name) = inner.strip_prefix('^').filter(|_| !bracket.is_picture)
            && let Some(note) = self.notes.iter().position(|known| *known == folded(name))
        {
            self.pair(bracket.run);
            self.tokens.truncate(bracket.token);
            let number = note + 1;
            self.put(&format!("<a href=\"#note-{number}\" role=\"doc-noteref\">{number}</a>"));
            return;
        }
        if bracket.is_dead {
            return self.text("]");
        }
        let Some((address, title)) = self.target(inner) else { return self.text("]") };
        self.pair(bracket.run);
        if bracket.is_picture {
            let html = self.shown(bracket.token + 1);
            self.tokens.truncate(bracket.token);
            let words = html::read(&html, false);
            fn alt(element: &crate::xml::Element, out: &mut String) {
                for node in &element.nodes {
                    match node {
                        crate::xml::Node::Text(text) => *out += text,
                        crate::xml::Node::Element(child) if child.name == "img" => *out += child.get("alt").unwrap_or_default(),
                        crate::xml::Node::Element(child) => alt(child, out),
                    }
                }
            }
            let mut told = String::new();
            alt(&words, &mut told);
            self.put(&format!("<img src=\"{}\" alt=\"{}\">", quoted(&address), quoted(&told)));
            return;
        }
        let title = if title.is_empty() { String::new() } else { format!(" title=\"{}\"", quoted(&title)) };
        self.tokens[bracket.token] = Token::Html(format!("<a href=\"{}\"{title}>", quoted(&address)));
        self.tokens.push(Token::Html("</a>".to_owned()));
        // Links have no links inside.
        self.brackets.iter_mut().filter(|bracket| !bracket.is_picture).for_each(|bracket| bracket.is_dead = true);
    }

    fn tag(&mut self) {
        let rest = self.rest();
        if let Some(end) = rest.find('>') {
            let inner = &rest[1..end];
            let is_clean = !inner.contains(|sign: char| sign.is_ascii_control() || sign == ' ' || sign == '<');
            let scheme = inner.split_once(':').map_or("", |(scheme, _)| scheme);
            let is_scheme = (2..=32).contains(&scheme.len())
                && scheme.starts_with(|sign: char| sign.is_ascii_alphabetic())
                && scheme.chars().all(|sign| sign.is_ascii_alphanumeric() || "+.-".contains(sign));
            if is_clean && (is_scheme || is_mail(inner)) {
                let begin = if is_scheme { "" } else { "mailto:" };
                self.put(&format!("<a href=\"{begin}{}\">{}</a>", quoted(inner), escaped(inner)));
                self.at += end + 1;
                return;
            }
        }
        match html_length(rest) {
            Some(length) => {
                self.put(&rest[..length]);
                self.at += length;
            }
            None => self.pass(1),
        }
    }

    /// Whether an address that stands there bare was taken.
    fn bare_address(&mut self) -> bool {
        let rest = self.rest();
        let has = |start: &str| rest.get(..start.len()).is_some_and(|found| found.eq_ignore_ascii_case(start));
        let is_apart = self.text[..self.at].chars().next_back().is_none_or(|sign| sign.is_whitespace() || "*_~(".contains(sign));
        let scheme = ["https://", "http://", "www."].into_iter().find(|start| has(start));
        let is_inside = self.brackets.iter().any(|bracket| !bracket.is_picture);
        let Some(scheme) = scheme.filter(|_| is_apart && self.manner.has_bare_links && !is_inside) else {
            let word = rest.find(|sign: char| !sign.is_ascii_alphanumeric()).unwrap_or(rest.len());
            self.pass(word.max(1));
            return true;
        };
        let end = rest.find(|sign: char| sign.is_whitespace() || sign == '<').unwrap_or(rest.len());
        let address = without_tail(&rest[..end]);
        let host = address[scheme.len()..].split(['/', '?', '#', ':']).next().unwrap_or_default();
        let is_host = !host.is_empty()
            && (host.contains('.') || scheme == "www.")
            && host.chars().all(|sign| sign.is_alphanumeric() || "-_.".contains(sign));
        if !is_host {
            self.pass(scheme.len());
            return true;
        }
        let begin = if scheme == "www." { "http://" } else { "" };
        self.put(&format!("<a href=\"{begin}{}\">{}</a>", quoted(address), escaped(address)));
        self.at += address.len();
        true
    }

    /// Whether the words around this sign were taken for an address of a letter box.
    fn mail(&mut self) -> bool {
        let is_part = |sign: char| sign.is_ascii_alphanumeric() || ".-_+".contains(sign);
        let after = &self.rest()[1..];
        let end = after.find(|sign: char| !sign.is_ascii_alphanumeric() && !"-_.".contains(sign)).unwrap_or(after.len());
        let host = after[..end].trim_end_matches(['.', '-', '_']);
        let before = &self.text[..self.at];
        let name = &before[before
            .rfind(|sign: char| !is_part(sign))
            .map_or(0, |at| at + before[at..].chars().next().map_or(1, char::len_utf8))..];
        let shown = escaped(name).into_owned();
        let is_inside = self.brackets.iter().any(|bracket| !bracket.is_picture);
        let is_mail = self.manner.has_bare_links && !is_inside && !name.is_empty() && host.contains('.') && !host.contains("..");
        // The name went into the page already, unless signs in it were taken for emphasis.
        let Some(Token::Html(last)) = self.tokens.last_mut().filter(|_| is_mail) else { return false };
        if !last.ends_with(&shown) {
            return false;
        }
        last.truncate(last.len() - shown.len());
        let address = format!("{name}@{host}");
        self.put(&format!("<a href=\"mailto:{}\">{}</a>", quoted(&address), escaped(&address)));
        self.at += 1 + host.len();
        true
    }

    /// What was read from a token on.
    fn shown(&self, from: usize) -> String {
        let mut out = String::new();
        for token in &self.tokens[from..] {
            match token {
                Token::Html(html) => out += html,
                Token::Bracket(sign) => out += sign,
                Token::Run(run) => {
                    let run = &self.runs[*run];
                    out += &run.ends;
                    out.extend(std::iter::repeat_n(char::from(run.sign), run.count));
                    out += &run.begins;
                }
            }
        }
        out
    }
}

/// Where the name between brackets ends.
pub fn label_end(text: &str) -> Option<usize> {
    const LONGEST: usize = 999;
    let mut is_escaped = false;
    for (at, sign) in text.char_indices().take(LONGEST) {
        match sign {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            '[' => return None,
            ']' => return Some(at),
            _ => {}
        }
    }
    None
}

fn is_mail(text: &str) -> bool {
    let Some((name, host)) = text.split_once('@') else { return false };
    let is_name =
        !name.is_empty() && name.chars().all(|sign| sign.is_ascii_alphanumeric() || ".!#$%&'*+/=?^_`{|}~-".contains(sign));
    let is_part = |part: &str| {
        !part.is_empty()
            && part.len() < 64
            && !part.starts_with('-')
            && !part.ends_with('-')
            && part.chars().all(|sign| sign.is_ascii_alphanumeric() || sign == '-')
    };
    is_name && host.split('.').all(is_part)
}

/// An address without the signs that belong to the sentence around it.
fn without_tail(address: &str) -> &str {
    let mut address = address;
    loop {
        let shorter = address.trim_end_matches(|sign: char| "?!.,:*_~'\"".contains(sign));
        let count = |sign: char| shorter.matches(sign).count();
        let shorter = match shorter.strip_suffix(')') {
            Some(rest) if count(')') > count('(') => rest,
            _ => shorter,
        };
        let shorter = match shorter.strip_suffix(';').and_then(|rest| rest.rsplit_once('&')) {
            Some((rest, name)) if name.chars().all(|sign| sign.is_ascii_alphanumeric()) => rest,
            _ => shorter,
        };
        if shorter.len() == address.len() {
            return address;
        }
        address = shorter;
    }
}
