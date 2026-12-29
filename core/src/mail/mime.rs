//! Letters as they travel (RFC 5322) and what is packed into them (MIME).

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, BufRead};

use super::{Attached, Body, Letter};
use crate::charset::{self, Charset};
use crate::html::text_of as text_of_page;
use crate::writing::base64;

/// The lines above a letter or a part of it. A line that begins with room goes on with the one before.
#[derive(Default)]
pub struct Head(Vec<(String, Vec<u8>)>);

/// Where the first empty line ends, and where the lines before it do.
fn end_of_head(bytes: &[u8]) -> (usize, usize) {
    let mut at = 0;
    while at < bytes.len() {
        let line = line_at(bytes, at);
        if line.is_empty() || line == b"\r" {
            return (at, (at + line.len() + 1).min(bytes.len()));
        }
        at += line.len() + 1;
    }
    (bytes.len(), bytes.len())
}

fn line_at(bytes: &[u8], at: usize) -> &[u8] {
    let rest = &bytes[at..];
    &rest[..rest.iter().position(|&byte| byte == b'\n').unwrap_or(rest.len())]
}

impl Head {
    /// The lines above this letter.
    pub fn of(letter: &[u8]) -> Self {
        Self::read(&letter[..end_of_head(letter).0])
    }

    pub fn read(bytes: &[u8]) -> Self {
        let mut lines: Vec<(String, Vec<u8>)> = Vec::new();
        for line in bytes.split(|&byte| byte == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line.first().is_some_and(|sign| matches!(sign, b' ' | b'\t')) {
                if let Some((_, value)) = lines.last_mut() {
                    value.extend(line);
                }
            } else if let Some(colon) = line.iter().position(|&byte| byte == b':') {
                let name = String::from_utf8_lossy(&line[..colon]).trim().to_ascii_lowercase();
                lines.push((name, line[colon + 1..].to_vec()));
            }
        }
        Self(lines)
    }

    fn bytes(&self, name: &str) -> Option<&[u8]> {
        self.0.iter().find(|(known, _)| known == name).map(|(_, value)| &value[..])
    }

    /// The words of a line, with the letters that were packed into plain ones.
    pub fn get(&self, name: &str) -> String {
        self.bytes(name).map(words).unwrap_or_default()
    }

    /// The value of a line, and what is said of it behind.
    fn told(&self, name: &str) -> (String, Vec<(String, String)>) {
        let text = self.bytes(name).map(|bytes| charset::read(bytes, None).text).unwrap_or_default();
        let mut parts = parted(&text).into_iter();
        let value = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
        (
            value,
            settled(
                parts
                    .filter_map(|part| part.split_once('=').map(|(name, value)| (name.trim().to_ascii_lowercase(), bare(value)))),
            ),
        )
    }
}

/// Parts between semicolons that do not stand in quotation marks.
pub fn parted(text: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let (mut is_quoted, mut is_told) = (false, false);
    for sign in text.chars() {
        match sign {
            _ if is_told => is_told = false,
            '\\' if is_quoted => is_told = true,
            '"' => is_quoted = !is_quoted,
            ';' if !is_quoted => {
                out.push(String::new());
                continue;
            }
            _ => {}
        }
        if let Some(last) = out.last_mut() {
            last.push(sign);
        }
    }
    out
}

/// Without its quotation marks.
fn bare(value: &str) -> String {
    let value = value.trim();
    let Some(inner) = value.strip_prefix('"') else { return value.to_owned() };
    let mut out = String::new();
    let mut signs = inner.strip_suffix('"').unwrap_or(inner).chars();
    while let Some(sign) = signs.next() {
        out.extend(if sign == '\\' { signs.next() } else { Some(sign) });
    }
    out
}

/// Parts of a long value with their numbers.
type Parts = Vec<(usize, Vec<u8>)>;

/// Long values stand in several numbered parts, and those with other letters say how they are written (RFC 2231).
fn settled(told: impl Iterator<Item = (String, String)>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    // By name: how its letters are written, and its parts with their numbers.
    let mut long: Vec<(String, Option<Charset>, Parts)> = Vec::new();
    for (name, value) in told {
        let Some((name, number)) = name.split_once('*') else {
            out.push((name, words(value.as_bytes())));
            continue;
        };
        let is_packed = number.is_empty() || number.ends_with('*');
        let number = number.trim_end_matches('*').parse().unwrap_or(0);
        let at = long.iter().position(|(known, ..)| known == name).unwrap_or_else(|| {
            long.push((name.to_owned(), None, Vec::new()));
            long.len() - 1
        });
        let mut value = &value[..];
        if is_packed && number == 0 {
            let mut parts = value.splitn(3, '\'');
            if let (Some(named), Some(_), Some(rest)) = (parts.next(), parts.next(), parts.next()) {
                long[at].1 = Charset::named(named);
                value = rest;
            }
        }
        let bytes = if is_packed { without_marks(value.as_bytes(), b'%') } else { value.as_bytes().to_vec() };
        long[at].2.push((number, bytes));
    }
    for (name, letters, mut parts) in long {
        parts.sort_by_key(|(number, _)| *number);
        let bytes = parts.into_iter().flat_map(|(_, bytes)| bytes).collect::<Vec<_>>();
        out.retain(|(known, _)| *known != name);
        out.push((name, charset::read(&bytes, letters).text));
    }
    out
}

fn digit(byte: u8) -> Option<u8> {
    char::from(byte).to_digit(16).map(|digit| digit as u8)
}

/// Bytes that stand as a mark and two digits.
fn without_marks(text: &[u8], mark: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let code = (text[at] == mark).then(|| Some(digit(*text.get(at + 1)?)? << 4 | digit(*text.get(at + 2)?)?)).flatten();
        out.push(code.unwrap_or(text[at]));
        at += if code.is_some() { 3 } else { 1 };
    }
    out
}

/// The words of a line. Those with other letters are packed as `=?utf-8?B?…?=` (RFC 2047); a letter can be parted between two.
fn words(bytes: &[u8]) -> String {
    let text = charset::read(bytes, None).text;
    let mut out = String::new();
    let mut waiting: Option<(Option<Charset>, Vec<u8>)> = None;
    let mut rest = text.trim();
    while let Some(begin) = rest.find("=?") {
        let Some((letters, bytes, length)) = packed_word(&rest[begin..]) else {
            out += &told(waiting.take());
            out += &rest[..begin + 2];
            rest = &rest[begin + 2..];
            continue;
        };
        let between = &rest[..begin];
        match &mut waiting {
            // The room between two of them only parts long lines.
            Some((known, before)) if between.trim().is_empty() && *known == letters => before.extend(bytes),
            _ => {
                let is_joined = waiting.is_some() && between.trim().is_empty();
                out += &told(waiting.take());
                if !is_joined {
                    out += between;
                }
                waiting = Some((letters, bytes));
            }
        }
        rest = &rest[begin + length..];
    }
    out += &told(waiting);
    out += rest;
    // Lines that go on leave their room behind.
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn told(waiting: Option<(Option<Charset>, Vec<u8>)>) -> String {
    waiting.map(|(letters, bytes)| charset::read(&bytes, letters).text).unwrap_or_default()
}

/// How its letters are written, its bytes, and how long it is.
fn packed_word(text: &str) -> Option<(Option<Charset>, Vec<u8>, usize)> {
    let mut parts = text[2..].splitn(3, '?');
    let (named, how, rest) = (parts.next()?, parts.next()?, parts.next()?);
    let data = &rest[..rest.find("?=")?];
    let bytes = match how {
        "B" | "b" => from_base64(data.as_bytes()),
        "Q" | "q" => without_marks(data.replace('_', " ").as_bytes(), b'='),
        _ => return None,
    };
    let named_only = named.split('*').next().unwrap_or(named);
    Some((Charset::named(named_only), bytes, 2 + named.len() + 1 + how.len() + 1 + data.len() + 2))
}

/// What is no sign of it is passed over, as every mail program does.
pub fn from_base64(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut count) = (0u32, 0);
    for &sign in text {
        let value = match sign {
            b'A'..=b'Z' => sign - b'A',
            b'a'..=b'z' => sign - b'a' + 26,
            b'0'..=b'9' => sign - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            // Some programs join packed parts, each with an end of its own.
            b'=' => {
                (bits, count) = (0, 0);
                continue;
            }
            _ => continue,
        };
        bits = bits << 6 | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    out
}

/// Text in which `=` begins the number of a byte, or stands where a line only seems to end.
pub fn from_quoted(text: &[u8]) -> Vec<u8> {
    let mut whole = Vec::with_capacity(text.len());
    let mut lines = text.split(|&byte| byte == b'\n').peekable();
    while let Some(line) = lines.next() {
        // Room at the end was added on the way.
        let line = line.trim_ascii_end();
        match line.strip_suffix(b"=") {
            Some(line) => whole.extend(line),
            None => {
                whole.extend(line);
                if lines.peek().is_some() {
                    whole.push(b'\n');
                }
            }
        }
    }
    without_marks(&whole, b'=')
}

/// Letters in letters end somewhere, whatever a hostile one says.
const DEEPEST: usize = 20;

/// A letter in a file.
pub fn read(bytes: &[u8]) -> Letter {
    letter(counted(bytes), 0)
}

/// Mail of Apple writes the length of a letter into a line before it, and settings of its own behind.
fn counted(bytes: &[u8]) -> &[u8] {
    let line = line_at(bytes, 0);
    let count = std::str::from_utf8(line).ok().and_then(|line| line.trim().parse::<usize>().ok());
    let rest = bytes.get(line.len() + 1..).unwrap_or_default();
    count.map_or(bytes, |count| &rest[..count.min(rest.len())])
}

/// The first lines of a letter without such a count.
pub fn without_count(start: &str) -> &str {
    let (line, rest) = start.split_once('\n').unwrap_or((start, ""));
    if !line.trim().is_empty() && line.trim().bytes().all(|sign| sign.is_ascii_digit()) { rest } else { start }
}

fn letter(bytes: &[u8], depth: usize) -> Letter {
    let (end, begin) = end_of_head(bytes);
    let head = Head::read(&bytes[..end]);
    let mut letter = Letter {
        subject: head.get("subject"),
        from: head.get("from"),
        to: head.get("to"),
        copies: head.get("cc"),
        date: head.get("date"),
        ..Letter::default()
    };
    part(&head, &bytes[begin..], depth, &mut letter);
    letter
}

/// Takes what a part says into the letter: its text, or a file that goes with it.
fn part(head: &Head, bytes: &[u8], depth: usize, letter: &mut Letter) {
    let (kind, about) = head.told("content-type");
    let (place, more) = head.told("content-disposition");
    let of = |told: &[(String, String)], name: &str| told.iter().find(|(known, _)| known == name).map(|(_, value)| value.clone());
    let name = of(&more, "filename").or_else(|| of(&about, "name")).unwrap_or_default();
    if let Some(edge) = kind.strip_prefix("multipart/").and_then(|_| of(&about, "boundary")).filter(|_| depth < DEEPEST) {
        let mut parts = parts(bytes, edge.as_bytes()).into_iter().map(|bytes| {
            let (end, begin) = end_of_head(bytes);
            (Head::read(&bytes[..end]), &bytes[begin..])
        });
        if kind == "multipart/alternative" {
            // The same text several times, the best last.
            let mut ways = parts.map(|(head, bytes)| {
                let mut way = Letter::default();
                part(&head, bytes, depth + 1, &mut way);
                way
            });
            let Some(mut best) = ways.next() else { return };
            for way in ways {
                let files = std::mem::take(&mut best.files);
                if way.body.weight() >= best.body.weight() {
                    best = way;
                } else {
                    best.files = way.files;
                }
                best.files.splice(0..0, files);
            }
            letter.body.join(best.body);
            letter.files.extend(best.files);
            letter.losses.extend(best.losses);
        } else {
            parts.by_ref().for_each(|(head, bytes)| part(&head, bytes, depth + 1, letter));
        }
        return;
    }
    let data = match head.get("content-transfer-encoding").to_ascii_lowercase().as_str() {
        "base64" => from_base64(bytes),
        "quoted-printable" => from_quoted(bytes),
        _ => bytes.to_vec(),
    };
    let is_text = matches!(kind.as_str(), "" | "text/plain" | "text/html") && place != "attachment" && name.is_empty();
    if is_text {
        let letters = of(&about, "charset").and_then(|name| Charset::named(&name));
        if kind == "text/html" {
            let text = match letters {
                Some(letters) => charset::read(&data, Some(letters)).text,
                None => text_of_page(&data),
            };
            letter.body.join(Body::Page(text));
        } else {
            let read = charset::read(&data, letters);
            letter.losses.extend(read.losses().map(str::to_owned));
            let is_flowing = of(&about, "format").is_some_and(|format| format.eq_ignore_ascii_case("flowed"));
            let is_closed = of(&about, "delsp").is_some_and(|told| told.eq_ignore_ascii_case("yes"));
            let text = read.text.replace("\r\n", "\n");
            letter.body.join(Body::Plain(if is_flowing { flowing(&text, is_closed) } else { text }));
        }
        return;
    }
    let name = match (kind.as_str(), name.is_empty()) {
        ("message/rfc822", true) => format!("{}.eml", Head::read(&data[..end_of_head(&data).0]).get("subject")),
        (_, true) => super::usual_name(&kind),
        _ => name,
    };
    let id = head.get("content-id").trim_matches(['<', '>']).to_owned();
    let address = head.get("content-location");
    let is_shown = place != "attachment" && kind.starts_with("image/") && !(id.is_empty() && address.is_empty());
    letter.files.push(Attached { name, id, address, is_shown, bytes: data });
}

/// What stands between the lines of the edge.
fn parts<'a>(bytes: &'a [u8], edge: &[u8]) -> Vec<&'a [u8]> {
    let mut out = Vec::new();
    let (mut at, mut begin) = (0, None);
    while at < bytes.len() {
        let line = line_at(bytes, at);
        let next = (at + line.len() + 1).min(bytes.len());
        if let Some(rest) = line.strip_prefix(b"--").and_then(|line| line.strip_prefix(edge)) {
            let rest = rest.trim_ascii_end();
            if rest.is_empty() || rest == b"--" {
                if let Some(begin) = begin {
                    // The end of the line before belongs to the edge.
                    let part: &[u8] = &bytes[begin..at.max(begin)];
                    let part = part.strip_suffix(b"\n").unwrap_or(part);
                    out.push(part.strip_suffix(b"\r").unwrap_or(part));
                }
                begin = Some(next);
                if rest == b"--" {
                    return out;
                }
            }
        }
        at = next;
    }
    // The end is missing where a letter was cut.
    out.extend(begin.filter(|&begin| begin < bytes.len()).map(|begin| &bytes[begin..]));
    out
}

/// Lines that end with room go on in the next one (RFC 3676).
fn flowing(text: &str, is_closed: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut before = None;
    for line in text.split('\n') {
        let marks = line.len() - line.trim_start_matches('>').len();
        let words = &line[marks..];
        let words = words.strip_prefix(' ').unwrap_or(words);
        let is_sign = words == "-- ";
        if before == Some(marks) && !is_sign {
            if is_closed && out.ends_with(' ') {
                out.pop();
            }
        } else {
            if !out.is_empty() || before.is_some() {
                out.push('\n');
            }
            out.extend(std::iter::repeat_n('>', marks));
            if marks > 0 {
                out.push(' ');
            }
        }
        out += words;
        before = (words.ends_with(' ') && !is_sign).then_some(marks);
        if before.is_none() && out.is_empty() {
            out.push('\n');
        }
    }
    out
}

/// The letters of a box: each begins behind a line `From `, and a line of a letter that begins so has a `>` before it.
pub struct Letters<R> {
    from: R,
    /// A line that was read to see what follows.
    held: Option<Vec<u8>>,
    is_inside: bool,
    /// Whether the line before was empty.
    is_free: bool,
}

impl<R: BufRead> Letters<R> {
    pub fn of(from: R) -> Self {
        Self { from, held: None, is_inside: false, is_free: true }
    }

    fn line(&mut self) -> io::Result<Vec<u8>> {
        if let Some(held) = self.held.take() {
            return Ok(held);
        }
        let mut line = Vec::new();
        self.from.read_until(b'\n', &mut line)?;
        Ok(line)
    }

    fn letter(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut letter = Vec::new();
        loop {
            let line = self.line()?;
            if line.is_empty() {
                return Ok(std::mem::take(&mut self.is_inside).then(|| alone(letter)));
            }
            if std::mem::take(&mut self.is_free) && line.starts_with(b"From ") {
                let next = self.line()?;
                let is_new = is_begin(&next);
                self.held = Some(next).filter(|next| !next.is_empty());
                if is_new {
                    if std::mem::replace(&mut self.is_inside, true) {
                        return Ok(Some(alone(letter)));
                    }
                    continue;
                }
            }
            if self.is_inside {
                let marks = line.iter().take_while(|&&sign| sign == b'>').count();
                let is_masked = marks > 0 && line[marks..].starts_with(b"From ");
                letter.extend(&line[usize::from(is_masked)..]);
            }
            self.is_free = line.trim_ascii().is_empty();
        }
    }
}

/// The letter without the empty line that parts it from the next one.
fn alone(mut letter: Vec<u8>) -> Vec<u8> {
    let ending = [&b"\r\n"[..], b"\n"].into_iter().find(|ending| letter.ends_with(&[ending, *ending].concat()));
    letter.truncate(letter.len() - ending.map_or(0, <[u8]>::len));
    letter
}

impl<R: BufRead> Iterator for Letters<R> {
    type Item = io::Result<Vec<u8>>;

    fn next(&mut self) -> Option<Self::Item> {
        self.letter().transpose()
    }
}

/// Words for a line above a letter, which can only have plain letters.
pub fn packed(text: &str) -> String {
    const LONGEST: usize = 45;
    let text: String = text.chars().map(|sign| if sign.is_control() { ' ' } else { sign }).collect();
    if text.is_ascii() && !text.contains("=?") && text.len() < 900 {
        return text;
    }
    let mut parts = vec![String::new()];
    for sign in text.chars() {
        if parts.last().is_some_and(|part| part.len() + sign.len_utf8() > LONGEST) {
            parts.push(String::new());
        }
        if let Some(part) = parts.last_mut() {
            part.push(sign);
        }
    }
    parts.iter().map(|part| format!("=?utf-8?B?{}?=", base64(part.as_bytes()))).collect::<Vec<_>>().join("\r\n ")
}

/// People for such a line: a name can have other letters, an address cannot.
pub fn people(value: &str) -> String {
    let mut all = vec![String::new()];
    let mut is_quoted = false;
    for sign in value.chars() {
        is_quoted ^= sign == '"';
        match all.last_mut() {
            Some(last) if sign != ',' || is_quoted => last.push(sign),
            _ => all.push(String::new()),
        }
    }
    let one = |person: &String| {
        let person = person.trim();
        let Some((name, address)) = person.rsplit_once('<') else { return packed(person) };
        let (name, address) = (name.trim(), packed(address));
        match () {
            () if name.is_empty() => format!("<{address}"),
            () if name.is_ascii() => format!("{} <{address}", packed(name)),
            () => format!("{} <{address}", packed(&bare(name))),
        }
    };
    all.iter().filter(|person| !person.trim().is_empty()).map(one).collect::<Vec<_>>().join(",\r\n ")
}

fn in_lines(bytes: &[u8]) -> String {
    const WIDTH: usize = 76;
    let packed = base64(bytes);
    let mut out = String::with_capacity(packed.len() + packed.len() / 38 + 2);
    let mut rest = &packed[..];
    while !rest.is_empty() {
        let (line, more) = rest.split_at(rest.len().min(WIDTH));
        out += line;
        out += "\r\n";
        rest = more;
    }
    out
}

/// A part with its lines above it: a text, as one of its ways.
pub fn text_part(way: &str, text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let packed = in_lines(text.as_bytes());
    format!("Content-Type: text/{way}; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{packed}")
}

/// A part with a file.
pub fn file_part(file: &Attached) -> String {
    const KINDS: [(&str, &str); 10] = [
        ("png", "image/png"),
        ("jpg", "image/jpeg"),
        ("jpeg", "image/jpeg"),
        ("gif", "image/gif"),
        ("bmp", "image/bmp"),
        ("svg", "image/svg+xml"),
        ("webp", "image/webp"),
        ("pdf", "application/pdf"),
        ("ics", "text/calendar"),
        ("vcf", "text/vcard"),
    ];
    let ending = file.name.rsplit_once('.').map(|(_, ending)| ending.to_ascii_lowercase()).unwrap_or_default();
    // A letter in a letter stands in it as it is.
    let is_letter = ending == "eml" && file.bytes.is_ascii();
    let known = KINDS.iter().find(|(known, _)| *known == ending).map_or("application/octet-stream", |(_, kind)| kind);
    let kind = if is_letter { "message/rfc822" } else { known };
    let place = if file.is_shown { "inline" } else { "attachment" };
    let mut out = format!("Content-Type: {kind}\r\nContent-Disposition: {place}{}\r\n", told_name(&file.name));
    if !file.id.is_empty() {
        out += &format!("Content-ID: <{}>\r\n", packed(&file.id));
    }
    if !file.address.is_empty() {
        out += &format!("Content-Location: {}\r\n", packed(&file.address));
    }
    if is_letter {
        return out + "\r\n" + &String::from_utf8_lossy(&file.bytes);
    }
    out + "Content-Transfer-Encoding: base64\r\n\r\n" + &in_lines(&file.bytes)
}

/// The name of a file, in numbered parts where it is long or has other letters.
fn told_name(name: &str) -> String {
    const LONGEST: usize = 20;
    if name.len() < 60 && name.bytes().all(|sign| (0x20..0x7F).contains(&sign) && !matches!(sign, b'"' | b'\\')) {
        return format!(";\r\n filename=\"{name}\"");
    }
    let mut out = String::new();
    for (number, part) in name.as_bytes().chunks(LONGEST).enumerate() {
        let marked: String = part
            .iter()
            .map(|&byte| {
                if byte.is_ascii_alphanumeric() || b"-._".contains(&byte) {
                    char::from(byte).to_string()
                } else {
                    format!("%{byte:02X}")
                }
            })
            .collect();
        let letters = if number == 0 { "utf-8''" } else { "" };
        out += &format!(";\r\n filename*{number}*={letters}{marked}");
    }
    out
}

/// Several parts as one, with an edge between them that none of them has.
pub fn joined(way: &str, parts: impl Iterator<Item = String>) -> String {
    let parts: Vec<String> = parts.collect();
    let mut sum = DefaultHasher::new();
    (way, &parts).hash(&mut sum);
    let edge = format!("=_{way}_{:016x}", sum.finish());
    let mut out = format!("Content-Type: multipart/{way};\r\n boundary=\"{edge}\"\r\n\r\n");
    for part in &parts {
        out += &format!("--{edge}\r\n{part}\r\n");
    }
    out + &format!("--{edge}--\r\n")
}

/// Whether the next line is one of a head.
fn is_begin(rest: &[u8]) -> bool {
    let line = line_at(rest, 0);
    let name = line.split(|&byte| byte == b':').next().unwrap_or_default();
    name.len() < line.len() && !name.is_empty() && name.iter().all(|&sign| sign.is_ascii_graphic()) || line.starts_with(b">From ")
}

/// Whether a text begins as a letter does: with lines that every letter has.
pub fn is_letter(start: &str) -> bool {
    const KNOWN: [&str; 14] = [
        "from",
        "to",
        "date",
        "subject",
        "received",
        "return-path",
        "message-id",
        "mime-version",
        "delivered-to",
        "content-type",
        "x-mozilla-status",
        "reply-to",
        "dkim-signature",
        "cc",
    ];
    let mut count = 0;
    for line in start.lines() {
        if line.starts_with([' ', '\t']) && count > 0 {
            continue;
        }
        let Some((name, _)) = line.split_once(':') else { break };
        if name.is_empty() || !name.bytes().all(|sign| sign.is_ascii_graphic()) {
            break;
        }
        count += usize::from(KNOWN.contains(&name.to_ascii_lowercase().as_str()));
    }
    count > 2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_words_are_read_and_joined() {
        assert_eq!(words(b" =?utf-8?B?w5bEn2xlbg==?= =?utf-8?q?_aras=C4=B1?= today"), "Öğlen arası today");
        assert_eq!(words(b"=?iso-8859-9?Q?G=FCne=FE?=\r\n\t=?iso-8859-9?Q?li?="), "Güneşli");
        // A letter that is parted between two of them.
        assert_eq!(words(b"=?utf-8?B?xA==?= =?utf-8?B?sQ==?="), "ı");
        assert_eq!(words(b"is 1 =? 2"), "is 1 =? 2");
    }

    #[test]
    fn long_names_of_files_are_joined() {
        let head = Head::read(
            b"Content-Disposition: attachment;\r\n filename*0*=utf-8''%C3%96zet%20;\r\n filename*1=\"of; it.pdf\"\r\n",
        );
        assert_eq!(head.told("content-disposition"), ("attachment".into(), vec![("filename".into(), "Özet of; it.pdf".into())]));
    }

    #[test]
    fn a_letter_with_two_ways_and_a_file_is_read() {
        let text = b"From: A <a@example.com>\r\nSubject: Hi\r\nContent-Type: multipart/mixed; boundary=\"x\"\r\n\r\nold programs\r\n\
            --x\r\nContent-Type: multipart/alternative; boundary=y\r\n\r\n--y\r\nContent-Type: text/plain\r\n\r\nplain\r\n\
            --y\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n<p>r=C4=B1c=\r\nh</p>\r\n--y--\r\n\
            --x\r\nContent-Type: text/csv; name=a.csv\r\nContent-Transfer-Encoding: base64\r\n\r\nYTti\r\n--x--\r\n";
        let letter = read(text);
        assert!(matches!(&letter.body, Body::Page(page) if page == "<p>rıch</p>"), "{:?}", letter.body);
        assert_eq!(letter.files.len(), 1);
        assert_eq!((letter.files[0].name.as_str(), &letter.files[0].bytes[..]), ("a.csv", &b"a;b"[..]));
    }

    #[test]
    fn flowing_lines_are_joined() {
        assert_eq!(flowing("one \ntwo\n\n> three \n> four\n-- \nme", false), "one two\n\n> three four\n-- \nme");
    }

    #[test]
    fn a_box_is_parted_into_its_letters() {
        let text = b"From a@b Mon Jan 1\nSubject: 1\n\nHi\n>From here\n\nFrom now on\n\nFrom c@d Tue Jan 2\nSubject: 2\n\nBye\n";
        let found: Vec<Vec<u8>> = Letters::of(&text[..]).map(Result::unwrap).collect();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0], b"Subject: 1\n\nHi\nFrom here\n\nFrom now on\n");
    }

    #[test]
    fn a_letter_is_known_by_its_first_lines() {
        assert!(is_letter("Received: from a\n by b\nDate: x\nSubject: y\n\nHi"));
        assert!(!is_letter("Dear friends:\nhow are you?\nTo: do\n"));
    }
}
