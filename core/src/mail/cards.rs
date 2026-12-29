//! The lines that calendars (RFC 5545) and cards of people (RFC 6350 and older) are made of.

use super::mime::{from_base64, from_quoted, parted};
use crate::charset::{self, Charset};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    /// What stands before the point: lines of one group belong together.
    pub group: String,
    pub name: String,
    pub told: Vec<(String, String)>,
    /// As it stands in the file, or its bytes read where they were packed.
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub name: String,
    pub lines: Vec<Line>,
    pub inside: Vec<Self>,
}

/// Takes the marks away that keep signs from meaning something.
pub fn plain(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut signs = value.chars();
    while let Some(sign) = signs.next() {
        match sign {
            '\\' => match signs.next() {
                Some('n' | 'N') => out.push('\n'),
                Some(sign) => out.push(sign),
                None => {}
            },
            sign => out.push(sign),
        }
    }
    out
}

pub fn marked(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for sign in value.replace("\r\n", "\n").chars() {
        match sign {
            '\n' => out += "\\n",
            '\\' | ';' | ',' => out.extend(['\\', sign]),
            sign if sign.is_control() => {}
            sign => out.push(sign),
        }
    }
    out
}

/// The parts of a value, where the sign between them is not marked.
pub fn parts(value: &str, between: char) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut signs = value.chars();
    while let Some(sign) = signs.next() {
        if sign == between {
            out.push(String::new());
        } else if let Some(last) = out.last_mut() {
            last.push(sign);
            if sign == '\\' {
                last.extend(signs.next());
            }
        }
    }
    out.iter().map(|part| plain(part)).collect()
}

impl Line {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.told.iter().find(|(known, _)| known == name).map(|(_, value)| value.as_str())
    }

    /// What the line is said to be, such as `home` or `cell`, in small letters.
    pub fn kinds(&self) -> Vec<String> {
        let told = self.told.iter().filter(|(name, _)| name == "TYPE").flat_map(|(_, value)| value.split(','));
        told.map(|kind| kind.trim().to_ascii_lowercase()).filter(|kind| !kind.is_empty()).collect()
    }

    pub fn text(&self) -> String {
        plain(&self.value)
    }

    fn read(line: &str) -> Option<Self> {
        let mut is_quoted = false;
        let colon = line.char_indices().find(|(_, sign)| {
            is_quoted ^= *sign == '"';
            *sign == ':' && !is_quoted
        })?;
        let mut parts = parted(&line[..colon.0]).into_iter();
        let name = parts.next()?.trim().to_ascii_uppercase();
        let (group, name) = name.rsplit_once('.').map_or(("", &name[..]), |(group, name)| (group, name));
        let mut told: Vec<(String, String)> = Vec::new();
        for part in parts {
            // Old cards say only `HOME` where newer ones say `TYPE=home`.
            let (name, value) = part.split_once('=').map_or_else(
                || {
                    let is_packed = matches!(part.to_ascii_uppercase().as_str(), "QUOTED-PRINTABLE" | "BASE64");
                    (if is_packed { "ENCODING" } else { "TYPE" }.to_owned(), part.clone())
                },
                |(name, value)| (name.trim().to_ascii_uppercase(), value.replace('"', "")),
            );
            told.push((name, value));
        }
        let mut line = Self { group: group.to_owned(), name: name.to_owned(), told, value: line[colon.0 + 1..].to_owned() };
        if line.is_quoted_printable() {
            let letters = line.get("CHARSET").and_then(Charset::named);
            line.value =
                charset::read(&from_quoted(line.value.as_bytes()), letters).text.replace("\r\n", "\n").replace('\n', "\\n");
        }
        Some(line)
    }

    fn is_quoted_printable(&self) -> bool {
        self.get("ENCODING").is_some_and(|how| how.eq_ignore_ascii_case("quoted-printable"))
    }

    /// The bytes of a picture that stands in the file itself.
    pub fn packed(&self) -> Option<Vec<u8>> {
        let is_packed = self.get("ENCODING").is_some_and(|how| matches!(how.to_ascii_lowercase().as_str(), "b" | "base64"));
        let data = match self.value.split_once(";base64,") {
            Some((start, data)) if start.starts_with("data:") => data,
            // Commas in an address can be marked.
            _ => self.value.split_once(";base64\\,").map_or(&self.value[..], |(_, data)| data),
        };
        (is_packed || data.len() < self.value.len()).then(|| from_base64(data.as_bytes()))
    }
}

/// The lines, each whole again: one that begins with room goes on with the one before.
fn whole_lines(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    // Old cards end a line that goes on with `=`, and in others that sign can end a picture.
    let mut goes_on = false;
    for line in text.lines() {
        match out.last_mut() {
            Some(before) if goes_on => {
                before.push('\n');
                *before += line;
            }
            Some(before) if line.starts_with([' ', '\t']) => *before += &line[1..],
            _ => out.push(line.to_owned()),
        }
        let head = out.last().and_then(|line| line.split_once(':')).map(|(head, _)| head.to_ascii_uppercase());
        goes_on = line.ends_with('=') && head.is_some_and(|head| head.contains("QUOTED-PRINTABLE"));
    }
    out
}

/// The outermost cards of a file.
pub fn read(text: &str) -> Vec<Card> {
    const DEEPEST: usize = 20;
    let mut open = vec![Card::default()];
    for line in whole_lines(text).iter().filter_map(|line| Line::read(line)) {
        match line.name.as_str() {
            "BEGIN" if open.len() < DEEPEST => {
                open.push(Card { name: line.value.trim().to_ascii_uppercase(), ..Card::default() });
            }
            "END" => {
                // One that a file forgot to end ends with the one around it.
                let name = line.value.trim().to_ascii_uppercase();
                let Some(at) = open.iter().rposition(|card| card.name == name).filter(|&at| at > 0) else { continue };
                while open.len() > at {
                    close(&mut open);
                }
            }
            _ => {
                if let Some(card) = open.last_mut() {
                    card.lines.push(line);
                }
            }
        }
    }
    while open.len() > 1 {
        close(&mut open);
    }
    open.pop().map(|card| card.inside).unwrap_or_default()
}

fn close(open: &mut Vec<Card>) {
    if let Some(done) = open.pop()
        && let Some(outer) = open.last_mut()
    {
        outer.inside.push(done);
    }
}

impl Card {
    pub fn line(&self, name: &str) -> Option<&Line> {
        self.lines.iter().find(|line| line.name == name)
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Line> {
        self.lines.iter().filter(move |line| line.name == name)
    }

    pub fn text(&self, name: &str) -> String {
        self.line(name).map(|line| line.text().trim().to_owned()).unwrap_or_default()
    }
}

/// A line for a file, parted so that none is longer than programs take.
pub fn folded(line: &str) -> String {
    const LONGEST: usize = 74;
    let mut out = String::with_capacity(line.len() + 8);
    let mut length = 0;
    for sign in line.chars() {
        if length + sign.len_utf8() > LONGEST {
            out += "\r\n ";
            length = 1;
        }
        out.push(sign);
        length += sign.len_utf8();
    }
    out + "\r\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_joined_and_read() {
        let text =
            "BEGIN:VCARD\r\nitem1.TEL;TYPE=\"cell,pref\":+90 5\r\n 55\r\nNOTE:a\\, b\\nc\r\nBEGIN:X\r\nA:1\r\nEND:VCARD\r\n";
        let cards = read(text);
        assert_eq!(cards.len(), 1);
        let line = cards[0].line("TEL").unwrap();
        assert_eq!(
            (line.group.as_str(), line.value.as_str(), line.kinds()),
            ("ITEM1", "+90 555", vec!["cell".into(), "pref".into()])
        );
        assert_eq!(cards[0].text("NOTE"), "a, b\nc");
        assert_eq!(cards[0].inside[0].text("A"), "1");
    }

    #[test]
    fn old_cards_are_read() {
        let text = "BEGIN:VCARD\nVERSION:2.1\nN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:=C5=9Een;=C4=B0=\nrem;;;\nTEL;HOME;VOICE:1\nEND:VCARD\n";
        let cards = read(text);
        assert_eq!(parts(&cards[0].line("N").unwrap().value, ';')[..2], ["Şen", "İrem"]);
        assert_eq!(cards[0].line("TEL").unwrap().kinds(), ["home", "voice"]);
    }

    #[test]
    fn long_lines_are_parted_between_letters() {
        let line = format!("NOTE:{}", "ş".repeat(60));
        let parted = folded(&line);
        assert!(parted.lines().all(|line| line.len() <= 75));
        assert_eq!(whole_lines(&parted), [line]);
    }
}
