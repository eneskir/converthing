//! A DXF file is a long list of numbered values, as lines of text or packed as bytes.

use std::borrow::Cow;

use crate::charset::Charset;
use crate::error::{Error, Result};
use crate::vector::Point;

pub struct Tag<'a> {
    pub code: i32,
    pub value: Cow<'a, str>,
}

impl Tag<'_> {
    pub fn number(&self) -> Option<f64> {
        self.value.trim().parse().ok().filter(|number: &f64| number.is_finite())
    }
}

pub const PACKED: &[u8] = b"AutoCAD Binary DXF\r\n\x1A\0";

/// The whole file as text, by what it says of its letters.
pub fn text(data: &[u8]) -> String {
    let head = String::from_utf8_lossy(&data[..data.len().min(20_000)]);
    let told = |name: &str| {
        let mut lines = head[head.find(name)?..].lines();
        lines.nth(2).map(|value| value.trim().to_owned())
    };
    // From this one on it is UTF-8 whatever else it says.
    const NEW: &str = "AC1021";
    let is_new = told("$ACADVER").is_some_and(|version| version.as_str() >= NEW);
    let page = told("$DWGCODEPAGE").map(|page| page.to_ascii_lowercase());
    let charset = page.filter(|_| !is_new).and_then(|page| {
        let number = page.trim_start_matches(|letter: char| !letter.is_ascii_digit());
        Charset::named(&match number {
            "932" => "shift_jis".to_owned(),
            "936" => "gbk".to_owned(),
            "949" => "euc-kr".to_owned(),
            "950" => "big5".to_owned(),
            number if page.starts_with("dos") => format!("cp{number}"),
            number => format!("windows-{number}"),
        })
    });
    match (std::str::from_utf8(data), charset) {
        (Ok(text), _) if is_new || text.is_ascii() => text.to_owned(),
        (_, Some(charset)) => charset.read(data).0,
        _ => crate::charset::read(data, None).text,
    }
}

pub fn of_text(text: &str) -> Result<Vec<Tag<'_>>> {
    let mut tags = Vec::new();
    let mut lines = text.trim_start_matches('\u{FEFF}').lines();
    while let (Some(code), Some(value)) = (lines.next(), lines.next()) {
        // A file that ends too early is read as far as it goes.
        let Ok(code) = code.trim().parse() else {
            return if tags.len() > 20 { Ok(tags) } else { Err(Error::Broken) };
        };
        if code != 999 {
            tags.push(Tag { code, value: Cow::Borrowed(value) });
        }
    }
    Ok(tags)
}

pub fn of_bytes(data: &[u8], charset: Option<Charset>) -> Vec<Tag<'static>> {
    let mut rest = data.get(PACKED.len()..).unwrap_or_default();
    // Old files give each code one byte.
    let is_old = rest.get(1).is_some_and(|second| *second != 0);
    let mut tags = Vec::new();
    while let Some(tag) = packed(&mut rest, is_old, charset) {
        tags.push(tag);
    }
    tags
}

fn packed(rest: &mut &[u8], is_old: bool, charset: Option<Charset>) -> Option<Tag<'static>> {
    let mut take = |count: usize| {
        let (part, after) = rest.split_at_checked(count)?;
        *rest = after;
        Some(part)
    };
    let code = if is_old {
        match take(1)?[0] {
            255 => i32::from(i16::from_le_bytes(take(2)?.try_into().ok()?)),
            code => i32::from(code),
        }
    } else {
        i32::from(i16::from_le_bytes(take(2)?.try_into().ok()?))
    };
    let value = match code {
        10..=59 | 110..=149 | 210..=239 | 460..=469 | 1010..=1059 => f64::from_le_bytes(take(8)?.try_into().ok()?).to_string(),
        60..=79 | 170..=179 | 270..=289 | 370..=389 | 400..=409 | 1060..=1070 => {
            i16::from_le_bytes(take(2)?.try_into().ok()?).to_string()
        }
        90..=99 | 420..=429 | 440..=459 | 1071 => i32::from_le_bytes(take(4)?.try_into().ok()?).to_string(),
        160..=169 => i64::from_le_bytes(take(8)?.try_into().ok()?).to_string(),
        290..=299 => take(1)?[0].to_string(),
        310..=319 | 1004 => {
            let length = usize::from(take(1)?[0]);
            take(length)?;
            String::new()
        }
        _ => {
            let length = rest.iter().position(|byte| *byte == 0)?;
            let text = charset.unwrap_or(Charset::Utf8).read(&rest[..length]).0;
            *rest = &rest[length + 1..];
            text
        }
    };
    Some(Tag { code, value: value.into() })
}

/// An object of the file: what it is, and its values.
#[derive(Clone, Copy)]
pub struct Entity<'a> {
    pub kind: &'a str,
    pub tags: &'a [Tag<'a>],
}

impl<'a> Entity<'a> {
    /// All between two places in the list, each beginning with its kind.
    pub fn all(tags: &'a [Tag<'a>]) -> Vec<Self> {
        let starts: Vec<usize> = (0..tags.len()).filter(|&at| tags[at].code == 0).collect();
        let ends = starts.iter().skip(1).copied().chain([tags.len()]);
        starts.iter().zip(ends).map(|(&from, to)| Self { kind: tags[from].value.trim(), tags: &tags[from + 1..to] }).collect()
    }

    pub fn text(&self, code: i32) -> Option<&'a str> {
        self.tags.iter().find(|tag| tag.code == code).map(|tag| &*tag.value)
    }

    pub fn number(&self, code: i32) -> Option<f64> {
        self.tags.iter().find(|tag| tag.code == code)?.number()
    }

    pub fn or(&self, code: i32, other: f64) -> f64 {
        self.number(code).unwrap_or(other)
    }

    pub fn whole(&self, code: i32) -> i64 {
        self.or(code, 0.0) as i64
    }

    pub fn point(&self, code: i32) -> Option<Point> {
        Some(Point { x: self.number(code)?, y: self.or(code + 10, 0.0) })
    }

    pub fn numbers(&self, code: i32) -> Vec<f64> {
        self.tags.iter().filter(|tag| tag.code == code).filter_map(Tag::number).collect()
    }

    /// Each point whose first number has this code.
    pub fn points(&self, code: i32) -> Vec<Point> {
        points(self.tags, code)
    }
}

pub fn points(tags: &[Tag], code: i32) -> Vec<Point> {
    let mut all: Vec<Point> = Vec::new();
    for tag in tags {
        let Some(number) = tag.number() else { continue };
        if tag.code == code {
            all.push(Point { x: number, y: 0.0 });
        } else if tag.code == code + 10
            && let Some(last) = all.last_mut()
        {
            last.y = number;
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_forms_say_the_same() {
        let text = "  0\nSECTION\r\n  2\nENTITIES\n999\na word aside\n  0\nLINE\n 10\n1.5\n 20\n-2\n 62\n     5\n";
        let mut data = PACKED.to_vec();
        for (code, value) in [(0_i16, "SECTION"), (2, "ENTITIES"), (0, "LINE")] {
            data.extend(code.to_le_bytes());
            data.extend(value.bytes().chain([0]));
        }
        for (code, value) in [(10_i16, 1.5_f64), (20, -2.0)] {
            data.extend(code.to_le_bytes());
            data.extend(value.to_le_bytes());
        }
        data.extend([62, 0, 5, 0]);
        let seen = |tags: Vec<Tag>| tags.iter().map(|tag| (tag.code, tag.value.trim().to_owned())).collect::<Vec<_>>();
        let of_text = of_text(text).unwrap();
        let line = Entity::all(&of_text)[1];
        assert_eq!((line.kind, line.point(10), line.whole(62)), ("LINE", Some(Point { x: 1.5, y: -2.0 }), 5));
        assert_eq!(seen(of_text), seen(of_bytes(&data, None)));
    }

    #[test]
    fn letters_are_read_as_the_file_says() {
        let old = "  9\n$ACADVER\n  1\nAC1015\n  9\n$DWGCODEPAGE\n  3\nANSI_1254\n  1\n";
        let data = [old.as_bytes(), b"\xD0\xFE\xFD\n"].concat();
        assert!(text(&data).ends_with("Ğşı\n"));
        let new = "  9\n$ACADVER\n  1\nAC1032\n  9\n$DWGCODEPAGE\n  3\nANSI_1252\n  1\nĞşı\n";
        assert_eq!(text(new.as_bytes()), new);
    }
}
