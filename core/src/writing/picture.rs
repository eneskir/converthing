//! Pictures in documents: what they are, how large, and where they come from.

use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

use super::Document;
use crate::kind::Kind;
use crate::parts::Parts;

#[derive(Clone, Debug)]
pub struct Picture {
    pub kind: Kind,
    pub bytes: Vec<u8>,
    /// In dots.
    pub size: (u32, u32),
}

/// The parts of a file that were looked at for pictures. One that is shown many times is in the document once.
#[derive(Default)]
pub struct Album(HashMap<String, Option<usize>>);

impl Album {
    /// The number in the document of the picture in this part, if it is one.
    pub fn place(&mut self, parts: &Parts, part: &str, document: &mut Document) -> Option<usize> {
        if let Some(&known) = self.0.get(part) {
            return known;
        }
        let place = parts.bytes(part).ok().and_then(Picture::of).map(|picture| {
            document.pictures.push(picture);
            document.pictures.len() - 1
        });
        self.0.insert(part.to_owned(), place);
        place
    }
}

/// The kinds that documents hold, and what the web calls them.
const NAMES: [(Kind, &str); 7] = [
    (Kind::Png, "image/png"),
    (Kind::Jpeg, "image/jpeg"),
    (Kind::Gif, "image/gif"),
    (Kind::WebP, "image/webp"),
    (Kind::Svg, "image/svg+xml"),
    (Kind::Bmp, "image/bmp"),
    (Kind::Tiff, "image/tiff"),
];

pub fn name_of(kind: Kind) -> &'static str {
    NAMES.iter().find(|(known, _)| *known == kind).map_or("application/octet-stream", |(_, name)| name)
}

impl Picture {
    /// The picture in these bytes, if they are one.
    pub fn of(bytes: Vec<u8>) -> Option<Self> {
        let (kind, size) = measured(&bytes)?;
        Some(Self { kind, bytes, size })
    }

    /// A picture that lies beside a document or below it. An address that leads anywhere else could bring files into the
    /// result that nobody meant to give away, and one in a network would tell others of its reader.
    pub fn beside(folder: &Path, address: &str) -> Option<Self> {
        const LARGEST: u64 = 256 << 20;
        Self::of(fs::read(Self::way_beside(folder, address, LARGEST)?).ok()?)
    }

    /// The same for any file of at most so many bytes.
    pub fn way_beside(folder: &Path, address: &str, largest: u64) -> Option<PathBuf> {
        let name = without_percent(address.split(['?', '#']).next()?);
        let name = Path::new(&name);
        if name.as_os_str().is_empty() || !name.components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
        {
            return None;
        }
        let (path, folder) = (folder.join(name).canonicalize().ok()?, folder.canonicalize().ok()?);
        let is_near =
            path.starts_with(folder) && fs::metadata(&path).is_ok_and(|about| about.is_file() && about.len() <= largest);
        is_near.then_some(path)
    }

    /// A picture that is written into its own address.
    pub fn of_address(address: &str) -> Option<Self> {
        Self::of(bytes_of_address(address)?)
    }

    pub fn address(&self) -> String {
        format!("data:{};base64,{}", self.name(), base64(&self.bytes))
    }

    pub fn name(&self) -> &'static str {
        name_of(self.kind)
    }

    pub fn ending(&self) -> &'static str {
        self.kind.endings()[0]
    }
}

/// What an address holds that is no way to somewhere else: `data:font/woff2;base64,...`.
pub fn bytes_of_address(address: &str) -> Option<Vec<u8>> {
    let start = address.get(..5).filter(|start| start.eq_ignore_ascii_case("data:"))?;
    let (head, data) = address[start.len()..].split_once(',')?;
    if head.to_ascii_lowercase().contains(";base64") { from_base64(data) } else { Some(percent_bytes(data)) }
}

fn percent_bytes(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let code =
            (bytes[at] == b'%').then(|| text.get(at + 1..at + 3)).flatten().and_then(|code| u8::from_str_radix(code, 16).ok());
        out.push(code.unwrap_or(bytes[at]));
        at += if code.is_some() { 3 } else { 1 };
    }
    out
}

/// A name in an address, as it is on the disk.
pub fn without_percent(text: &str) -> String {
    String::from_utf8(percent_bytes(text)).unwrap_or_else(|_| text.to_owned())
}

const SIGNS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for three in bytes.chunks(3) {
        let bits = three.iter().fold(0, |bits, &byte| bits << 8 | u32::from(byte)) << (8 * (3 - three.len()));
        for place in 0..4 {
            let sign = SIGNS[(bits >> (18 - 6 * place)) as usize & 63];
            out.push(if place > three.len() { '=' } else { char::from(sign) });
        }
    }
    out
}

pub fn from_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut count) = (0u32, 0);
    for byte in percent_bytes(text).into_iter().filter(|byte| !byte.is_ascii_whitespace()).take_while(|&byte| byte != b'=') {
        let value = match byte {
            b'-' => 62,
            b'_' => 63,
            _ => SIGNS.iter().position(|&sign| sign == byte)?,
        };
        bits = bits << 6 | value as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Some(out)
}

fn measured(bytes: &[u8]) -> Option<(Kind, (u32, u32))> {
    let short = |at: usize| bytes.get(at..at + 2).map(|two| u32::from(u16::from_le_bytes([two[0], two[1]])));
    let long = |at: usize| bytes.get(at..at + 4).map(|four| u32::from_le_bytes([four[0], four[1], four[2], four[3]]));
    if bytes.starts_with(b"\x89PNG\r\n\x1A\n") {
        return Some((Kind::Png, (long(16)?.swap_bytes(), long(20)?.swap_bytes())));
    }
    if bytes.starts_with(b"GIF8") {
        return Some((Kind::Gif, (short(6)?, short(8)?)));
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some((Kind::Jpeg, of_jpeg(bytes)?));
    }
    if bytes.starts_with(b"BM") {
        return Some((Kind::Bmp, (long(18)?, (long(22)? as i32).unsigned_abs())));
    }
    if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        return Some((Kind::Tiff, of_tiff(bytes)?));
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        let size = match bytes.get(12..16)? {
            b"VP8X" => ((long(24)? & 0xFF_FFFF) + 1, (long(26)? >> 8) + 1),
            b"VP8L" => ((long(21)? & 0x3FFF) + 1, (long(21)? >> 14 & 0x3FFF) + 1),
            _ => (short(26)? & 0x3FFF, short(28)? & 0x3FFF),
        };
        return Some((Kind::WebP, size));
    }
    of_svg(bytes).map(|size| (Kind::Svg, size))
}

fn of_jpeg(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2;
    loop {
        let mark = bytes.get(at..at + 9)?;
        if mark[0] != 0xFF {
            return None;
        }
        // The frame has a letter of its own for each way to pack it.
        if matches!(mark[1], 0xC0..=0xCF) && !matches!(mark[1], 0xC4 | 0xC8 | 0xCC) {
            let number = |place: usize| u32::from(u16::from_be_bytes([mark[place], mark[place + 1]]));
            return Some((number(7), number(5)));
        }
        at += if mark[1] == 0xFF { 1 } else { 2 + usize::from(u16::from_be_bytes([mark[2], mark[3]])) };
    }
}

fn of_tiff(bytes: &[u8]) -> Option<(u32, u32)> {
    let is_little = bytes[0] == b'I';
    let number = |at: usize, count: usize| -> Option<u32> {
        let part = bytes.get(at..at.checked_add(count)?)?;
        let add = |sum: u32, byte: &u8| sum << 8 | u32::from(*byte);
        Some(if is_little { part.iter().rev().fold(0, add) } else { part.iter().fold(0, add) })
    };
    let start = number(4, 4)? as usize;
    let tag = |wanted: u32| {
        (0..number(start, 2)? as usize).map(|at| start + 2 + at * 12).find(|&at| number(at, 2) == Some(wanted)).and_then(|at| {
            let count = if number(at + 2, 2)? == 3 { 2 } else { 4 };
            number(at + 8, count)
        })
    };
    Some((tag(256)?, tag(257)?))
}

/// The size a drawing names, or that of its field of view.
fn of_svg(bytes: &[u8]) -> Option<(u32, u32)> {
    const HEAD: usize = 8192;
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(HEAD)]).into_owned();
    if !head.trim_start_matches(['\u{FEFF}', ' ', '\r', '\n', '\t']).starts_with('<') {
        return None;
    }
    let (tag, _) = crate::html::tag(&head[head.find("<svg")? + 1..])?;
    let get = |name: &str| tag.attributes.iter().find(|(known, _)| known == name).map(|(_, value)| value.as_str());
    let field: Vec<f64> = get("viewbox")
        .map(|field| field.split([' ', ',']).filter(|part| !part.is_empty()).filter_map(|part| part.parse().ok()).collect())
        .unwrap_or_default();
    let side = |name: &str, place: usize| get(name).and_then(dots).or_else(|| field.get(place).copied());
    let size = (side("width", 2).unwrap_or(300.0), side("height", 3).unwrap_or(150.0));
    Some((size.0.clamp(1.0, 1e6) as u32, size.1.clamp(1.0, 1e6) as u32))
}

/// A length in dots of a screen, 96 of which are an inch.
pub fn dots(text: &str) -> Option<f64> {
    let text = text.trim();
    let end = text.find(|sign: char| !sign.is_ascii_digit() && sign != '.').unwrap_or(text.len());
    let value: f64 = text[..end].parse().ok()?;
    let unit = match text[end..].trim() {
        "" | "px" => 1.0,
        "pt" => 96.0 / 72.0,
        "pc" => 16.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "em" | "rem" => 16.0,
        _ => return None,
    };
    Some(value * unit).filter(|value| *value > 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_carry_bytes_there_and_back() {
        for text in ["", "a", "ab", "abc", "abcd"] {
            assert_eq!(from_base64(&base64(text.as_bytes())).unwrap(), text.as_bytes());
        }
        assert_eq!(base64(b"abcd"), "YWJjZA==");
        assert_eq!(from_base64("YW\nJj%5A%41").unwrap(), [b'a', b'b', b'c', 0x64]);
        assert!(from_base64("a*b").is_none());
    }

    #[test]
    fn only_pictures_below_the_document_are_taken() {
        let folder = std::env::temp_dir();
        for address in
            ["../a.png", "C:/a.png", "//server/a.png", "/a.png", r"\\server\a.png", "file:///C:/a.png", "", "a/../../b.png"]
        {
            assert!(Picture::beside(&folder, address).is_none(), "{address}");
        }
    }

    #[test]
    fn sizes_are_read_from_the_bytes() {
        let svg = b"<?xml version='1.0'?>\n<svg viewBox='0 0 40 30' xmlns='x' width='2cm'><g/></svg>".to_vec();
        assert_eq!(Picture::of(svg).unwrap().size, (75, 30));
        let address = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";
        let picture = Picture::of_address(address).unwrap();
        assert_eq!((picture.kind, picture.size), (Kind::Gif, (1, 1)));
        assert_eq!(picture.address(), address);
        for bytes in [&b""[..], b"\x89PNG\r\n\x1A\n", b"\xFF\xD8\xFF", b"GIF89a", b"BM", b"II*\0", b"RIFF    WEBPVP8X", b"text"] {
            assert!(Picture::of(bytes.to_vec()).is_none());
        }
    }
}
