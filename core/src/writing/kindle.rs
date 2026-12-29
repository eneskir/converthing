//! Books for the Kindle: the older kind (MOBI, PRC, AZW), which is one long page, and the newer one (AZW3), which is the parts
//! of an EPUB cut into pieces. A file can hold both, and then the newer one is read. A book is taken apart into pages and
//! pictures, and those are read as the ones of an EPUB are.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::ops::Range;

use super::epub;
use super::picture::Picture;
use super::{Document, txt};
use crate::charset::Charset;
use crate::error::{Error, Result, damaged};

const LOCKED: &str = "books that are locked by their shop";
const NONE: usize = 0xFFFF_FFFF;
/// More text than any book has; a file that claims more was made to fill the memory.
const LONGEST: usize = 1 << 28;

pub fn read(bytes: &[u8]) -> Result<Document> {
    let records = Records::open(bytes)?;
    let old = Head::read(&records, 0)?;
    let new = old.told(121).and_then(|told| u32_at(told, 0)).filter(|&at| at != NONE && at > 0);
    let head = match new.and_then(|at| Head::read(&records, at).ok()).filter(|head| head.version == 8) {
        // The pictures lie with the older book.
        Some(head) => Head { pictures: old.pictures, ..head },
        None => old,
    };
    if head.is_locked {
        return Err(Error::Unsupported(LOCKED.into()));
    }
    let text = head.text(&records)?;
    if text.iter().all(u8::is_ascii_whitespace) {
        return Err(Error::Lacks("text"));
    }
    let mut document = Document::default();
    if head.is_page(&text) {
        let book = if head.version == 8 { newer(&records, &head, text)? } else { older(&text) };
        let find = |name: &str| match name.strip_prefix("embed-") {
            Some(number) => Some(records.get(head.pictures? + number.parse::<usize>().ok()?.checked_sub(1)?)?.to_vec()),
            None => {
                let sheet = book.sheets.get(name)?;
                match only_picture(sheet) {
                    Some(number) => Some(records.get(head.pictures? + number.checked_sub(1)?)?.to_vec()),
                    None => Some(sheet.clone()),
                }
            }
        };
        let cover = head.told(201).and_then(|told| u32_at(told, 0)).filter(|&at| at != NONE);
        // A Kindle shows the cover before the first page, also where no page has it.
        if let Some(name) = cover.map(|at| format!("embed-{}", at + 1))
            && find(&name).is_some_and(|bytes| Picture::of(bytes).is_some())
            && !book.pages.iter().chain(book.sheets.values()).any(|page| shows(page, &name))
        {
            document = epub::chapter(document, &find, "cover", &format!("<p><img src=\"{name}\"/></p>"));
        }
        for (at, page) in book.pages.iter().enumerate() {
            document = epub::chapter(document, &find, &page_name(at), &head.decoded(page));
        }
        document.settle();
        document.cover = cover.and_then(|at| Picture::of(records.get(head.pictures? + at)?.to_vec()));
    } else {
        document.blocks = txt::read(&head.decoded(&text)).blocks;
    }
    let told = |kind: u32| head.told(kind).map(|told| head.decoded(told).trim().to_owned()).filter(|told| !told.is_empty());
    document.title = told(503).or_else(|| head.title.clone()).unwrap_or_default();
    document.author = told(100).unwrap_or_default();
    document.language = told(524).filter(|language| language != "und").unwrap_or_default();
    Ok(document)
}

/// Whether the name of a picture stands there, and not only the beginning of a longer one.
fn shows(page: &[u8], name: &str) -> bool {
    places(page, name.as_bytes()).any(|at| !page.get(at + name.len()).is_some_and(u8::is_ascii_digit))
}

fn page_name(at: usize) -> String {
    format!("page-{}", at + 1)
}

/// The numbers in these books have their highest byte first.
fn number(bytes: &[u8], at: usize, length: usize) -> Option<usize> {
    let bytes = bytes.get(at..at.checked_add(length)?)?;
    Some(bytes.iter().fold(0, |sum, &byte| sum << 8 | usize::from(byte)))
}

fn u16_at(bytes: &[u8], at: usize) -> Option<usize> {
    number(bytes, at, 2)
}

fn u32_at(bytes: &[u8], at: usize) -> Option<usize> {
    number(bytes, at, 4)
}

/// The file is a data base of the Palm, a list of records.
struct Records<'a> {
    bytes: &'a [u8],
    begins: Vec<usize>,
}

impl<'a> Records<'a> {
    fn open(bytes: &'a [u8]) -> Result<Self> {
        const LIST: usize = 78;
        let count = u16_at(bytes, 76).unwrap_or_default();
        let mut begins: Vec<_> = (0..count).map_while(|at| u32_at(bytes, LIST + 8 * at)).collect();
        if begins.is_empty() || begins.len() < count {
            return damaged("the list of its records is cut off");
        }
        begins.push(bytes.len());
        Ok(Self { bytes, begins })
    }

    fn get(&self, at: usize) -> Option<&'a [u8]> {
        self.bytes.get(*self.begins.get(at)?..*self.begins.get(at + 1)?)
    }
}

/// What the first record of a book says about the others.
struct Head<'a> {
    /// The record it stands in; those of a newer book behind an older one are counted from there.
    begin: usize,
    bytes: &'a [u8],
    version: usize,
    is_locked: bool,
    charset: Charset,
    title: Option<String>,
    /// The record of the first picture, counted from the beginning of the file.
    pictures: Option<usize>,
    more: Vec<(u32, &'a [u8])>,
}

impl<'a> Head<'a> {
    fn read(records: &Records<'a>, begin: usize) -> Result<Self> {
        let Some(bytes) = records.get(begin).filter(|bytes| bytes.len() >= 16) else {
            return damaged("its first record is missing");
        };
        let is_mobi = bytes.get(16..20) == Some(b"MOBI");
        let field = |at: usize| if is_mobi { u32_at(bytes, at) } else { None };
        let latin = || Charset::named("windows-1252").unwrap_or(Charset::Utf8);
        let charset = if field(28) == Some(65001) { Charset::Utf8 } else { latin() };
        let mut head = Self {
            begin,
            bytes,
            version: field(36).unwrap_or(1),
            is_locked: u16_at(bytes, 12) != Some(0),
            charset,
            title: None,
            pictures: field(108).filter(|&at| at != NONE).map(|at| begin + at),
            more: Vec::new(),
        };
        let title = field(84).zip(field(88)).and_then(|(at, length)| bytes.get(at..at.checked_add(length)?));
        head.title = title.map(|title| head.decoded(title).trim().to_owned()).filter(|title| !title.is_empty());
        if field(128).is_some_and(|flags| flags & 0x40 != 0) {
            head.more = field(20).and_then(|length| told(bytes.get(16 + length..)?)).unwrap_or_default();
        }
        Ok(head)
    }

    fn told(&self, kind: u32) -> Option<&'a [u8]> {
        self.more.iter().find(|(one, _)| *one == kind).map(|(_, told)| *told)
    }

    /// A field of newer books that names a record.
    fn record(&self, at: usize) -> Option<usize> {
        u32_at(self.bytes, at).filter(|&at| at != NONE).map(|at| self.begin + at)
    }

    fn decoded<'t>(&self, bytes: &'t [u8]) -> Cow<'t, str> {
        match self.charset {
            Charset::Utf8 => String::from_utf8_lossy(bytes),
            charset => Cow::Owned(charset.read(bytes).0),
        }
    }

    /// The oldest books can be plain text.
    fn is_page(&self, text: &[u8]) -> bool {
        self.version > 1 || text.windows(3).any(|part| part.eq_ignore_ascii_case(b"<p>") || part.eq_ignore_ascii_case(b"<ht"))
    }

    fn text(&self, records: &Records) -> Result<Vec<u8>> {
        let length = u32_at(self.bytes, 4).unwrap_or_default();
        let count = u16_at(self.bytes, 8).unwrap_or_default();
        let has_flags = u32_at(self.bytes, 20).is_some_and(|length| length >= 228);
        let flags = if has_flags { u16_at(self.bytes, 242).unwrap_or_default() } else { 0 };
        let words = match u16_at(self.bytes, 0) {
            Some(1 | 2) => None,
            Some(0x4448) => Some(Words::open(self, records)?),
            _ => return damaged("nobody knows how its text is packed"),
        };
        let mut text = Vec::with_capacity(length.min(LONGEST));
        for at in 1..=count {
            let Some(record) = records.get(self.begin + at) else { return damaged("a part of its text is missing") };
            let record = without_trail(record, flags);
            match &words {
                Some(words) => words.unpack(record, &mut text)?,
                None if u16_at(self.bytes, 0) == Some(1) => text.extend_from_slice(record),
                None => unpack(record, &mut text),
            }
            if text.len() > LONGEST {
                return damaged("its text is longer than any book");
            }
        }
        Ok(text)
    }
}

/// What a book tells about itself: its author, its title and the like.
fn told(bytes: &[u8]) -> Option<Vec<(u32, &[u8])>> {
    if !bytes.starts_with(b"EXTH") {
        return None;
    }
    let mut at = 12;
    let mut out = Vec::new();
    for _ in 0..u32_at(bytes, 8)? {
        let (Some(kind), Some(length)) = (u32_at(bytes, at), u32_at(bytes, at + 4)) else { break };
        let Some(told) = bytes.get(at + 8..at + length.max(8)) else { break };
        out.push((kind as u32, told));
        at += length.max(8);
    }
    Some(out)
}

/// Behind the text of a record stand things that are not text, each with its length at its end, and the rest of a letter that
/// went on into the next record.
fn without_trail(mut record: &[u8], flags: usize) -> &[u8] {
    for bit in 1..16 {
        if flags >> bit & 1 == 1 {
            let tail = &record[record.len().saturating_sub(4)..];
            let length = tail
                .iter()
                .fold(0, |sum, &byte| if byte & 0x80 != 0 { usize::from(byte & 0x7F) } else { sum << 7 | usize::from(byte) });
            record = &record[..record.len().saturating_sub(length)];
        }
    }
    if flags & 1 == 1 {
        let length = record.last().map_or(0, |&byte| usize::from(byte & 3) + 1);
        record = &record[..record.len().saturating_sub(length)];
    }
    record
}

/// The packing of the Palm: signs as they are, a sign with a room before it, and what stood there a little earlier.
fn unpack(record: &[u8], out: &mut Vec<u8>) {
    let begin = out.len();
    let mut at = 0;
    while let Some(&sign) = record.get(at) {
        at += 1;
        match sign {
            1..=8 => {
                let end = (at + usize::from(sign)).min(record.len());
                out.extend_from_slice(&record[at..end]);
                at = end;
            }
            0..=0x7F => out.push(sign),
            0xC0.. => out.extend([b' ', sign ^ 0x80]),
            _ => {
                let Some(&next) = record.get(at) else { break };
                at += 1;
                let both = (usize::from(sign) << 8 | usize::from(next)) & 0x3FFF;
                let (back, length) = (both >> 3, (both & 7) + 3);
                if back == 0 || back > out.len() - begin {
                    continue;
                }
                for _ in 0..length {
                    out.push(out[out.len() - back]);
                }
            }
        }
    }
}

/// The other packing: short codes for words, which can be made of codes themselves.
struct Words<'a> {
    /// For the first eight bits of a code: its length, whether that is sure, and the largest code of this length.
    first: Vec<(u32, bool, u64)>,
    /// The smallest and the largest code of each length.
    lengths: Vec<(u64, u64)>,
    /// A word, and whether it is made of codes.
    words: Vec<(&'a [u8], bool)>,
}

impl<'a> Words<'a> {
    fn open(head: &Head, records: &Records<'a>) -> Result<Self> {
        let opened = || {
            let begin = head.record(112)?;
            let count = u32_at(head.bytes, 116)?;
            let codes = records.get(begin).filter(|codes| codes.starts_with(b"HUFF"))?;
            let (first, lengths) = (u32_at(codes, 8)?, u32_at(codes, 12)?);
            let whole = |code: usize, length: u32| ((code as u64 + 1) << (32 - length)) - 1;
            let first = (0..256).map(|at| {
                let told = u32_at(codes, first + 4 * at)?;
                let length = (told & 0x1F) as u32;
                Some((length, told & 0x80 != 0, whole(told >> 8, length)))
            });
            let lengths = (0..32).map(|at| {
                let (least, most) = (u32_at(codes, lengths + 8 * at)?, u32_at(codes, lengths + 8 * at + 4)?);
                let length = at as u32 + 1;
                Some(((least as u64) << (32 - length), whole(most, length)))
            });
            let (first, lengths) = (first.collect::<Option<_>>()?, lengths.collect::<Option<_>>()?);
            let mut words = Vec::new();
            for at in begin + 1..begin + count {
                let list = records.get(at).filter(|list| list.starts_with(b"CDIC"))?;
                let (all, bits) = (u32_at(list, 8)?, u32_at(list, 12)?);
                for place in 0..all.saturating_sub(words.len()).min(1 << bits.min(16)) {
                    let begin = 16 + u16_at(list, 16 + 2 * place)?;
                    let told = u16_at(list, begin)?;
                    words.push((list.get(begin + 2..begin + 2 + (told & 0x7FFF))?, told & 0x8000 == 0));
                }
            }
            Some(Self { first, lengths, words })
        };
        opened().map_or_else(|| damaged("the list of its words is cut off"), Ok)
    }

    fn unpack(&self, record: &[u8], out: &mut Vec<u8>) -> Result<()> {
        /// A record holds 4096 signs, and a letter that goes over its end.
        const RECORD: usize = 1 << 16;
        let most = out.len() + RECORD;
        if self.add(record, out, most, 0).is_none() { damaged("its text cannot be unpacked") } else { Ok(()) }
    }

    fn add(&self, packed: &[u8], out: &mut Vec<u8>, most: usize, depth: usize) -> Option<()> {
        const DEEPEST: usize = 32;
        if depth > DEEPEST {
            return None;
        }
        let mut at = 0;
        loop {
            let window = (0..5).fold(0u64, |sum, more| sum << 8 | u64::from(packed.get(at / 8 + more).copied().unwrap_or(0)));
            let code = window >> (8 - at % 8) & 0xFFFF_FFFF;
            let (mut length, is_sure, mut largest) = self.first[(code >> 24) as usize];
            if !is_sure {
                length = length.max(1);
                while code < self.lengths.get(length as usize - 1)?.0 {
                    length += 1;
                }
                largest = self.lengths.get(length as usize - 1)?.1;
            }
            if length == 0 {
                return None;
            }
            at += length as usize;
            if at > packed.len() * 8 {
                return Some(());
            }
            let (word, is_packed) = *self.words.get((largest.checked_sub(code)? >> (32 - length)) as usize)?;
            if is_packed {
                self.add(word, out, most, depth + 1)?;
            } else {
                out.extend_from_slice(word);
            }
            if out.len() > most {
                return None;
            }
        }
    }
}

/// A book as an EPUB has it. Its pictures are called `embed-` and their number.
#[derive(Default)]
struct Book {
    pages: Vec<Vec<u8>>,
    /// What says how the pages look, and drawings, by their name.
    sheets: HashMap<String, Vec<u8>>,
}

/// A place in a text that a link leads to: named by where it is, and put where a name can stand.
fn anchor(at: usize) -> String {
    format!("at-{at}")
}

/// Behind the tag that begins there or goes over this place, so that what follows keeps its shape.
fn place_for(text: &[u8], at: usize) -> usize {
    let at = at.min(text.len());
    let open = text[..at].iter().rposition(|&sign| sign == b'<' || sign == b'>').filter(|&found| text[found] == b'<');
    let begin = open.unwrap_or(at);
    if text.get(begin) != Some(&b'<') || text.get(begin + 1).is_some_and(|sign| matches!(sign, b'/' | b'!' | b'?')) {
        return begin;
    }
    text[begin..].iter().position(|&sign| sign == b'>').map_or(at, |end| begin + end + 1)
}

/// Puts names in the text, at places counted in `text`, which begins at `begin` of the whole.
fn with_anchors(text: &[u8], begin: usize, places: impl Iterator<Item = usize>) -> Vec<u8> {
    let mut names: Vec<(usize, usize)> = places.map(|at| (place_for(text, at - begin), at)).collect();
    names.sort_unstable();
    let mut out = Vec::with_capacity(text.len() + names.len() * 32);
    let mut done = 0;
    for (place, at) in names {
        out.extend_from_slice(&text[done..place]);
        out.extend_from_slice(format!("<a id=\"{}\"></a>", anchor(at)).as_bytes());
        done = place;
    }
    out.extend_from_slice(&text[done..]);
    out
}

/// Every place where `mark` stands.
fn places<'t>(text: &'t [u8], mark: &'t [u8]) -> impl Iterator<Item = usize> + 't {
    let mut at = 0;
    std::iter::from_fn(move || {
        let found = at + text.get(at..)?.windows(mark.len()).position(|part| part.eq_ignore_ascii_case(mark))?;
        at = found + mark.len();
        Some(found)
    })
}

/// The older book: one page with marks where a new sheet of paper begins. Links count bytes from its beginning.
fn older(text: &[u8]) -> Book {
    const BREAK: &[u8] = b"<mbp:pagebreak";
    const LINK: &[u8] = b" filepos=";
    const PICTURE: &[u8] = b" recindex=";
    let mut begins = vec![0];
    begins.extend(places(text, BREAK));
    let digits = |from: usize| {
        let from = from + usize::from(matches!(text.get(from), Some(b'"' | b'\'')));
        let length = text[from..].iter().take_while(|sign| sign.is_ascii_digit()).count();
        let number = std::str::from_utf8(&text[from..from + length]).ok()?.parse::<usize>().ok()?;
        let end = from + length;
        Some((number, end + usize::from(matches!(text.get(end), Some(b'"' | b'\'')))))
    };
    let page_of = |at: usize| begins.partition_point(|&begin| begin <= at).saturating_sub(1);
    let mut targets = BTreeSet::new();
    let mut changes: Vec<(Range<usize>, String)> = Vec::new();
    for at in places(text, LINK) {
        if let Some((target, end)) = digits(at + LINK.len()).filter(|(target, _)| *target <= text.len()) {
            targets.insert(target);
            changes.push((at..end, format!(" href=\"{}#{}\"", page_name(page_of(target)), anchor(target))));
        }
    }
    for at in places(text, PICTURE) {
        if let Some((number, end)) = digits(at + PICTURE.len()) {
            changes.push((at..end, format!(" src=\"embed-{number}\"")));
        }
    }
    changes.sort_unstable_by_key(|(range, _)| range.start);
    let has_headings = has_headings(text);
    let ends = begins.iter().skip(1).copied().chain([text.len()]);
    let pages = begins.iter().copied().zip(ends).map(|(begin, end)| {
        // The names go in last, so the places of the changes are moved by the names before them.
        let named = with_anchors(&text[begin..end], begin, targets.range(begin..end.max(begin + 1)).copied());
        tidied(&changed(&text[begin..end], &named, begin, &changes), has_headings)
    });
    Book { pages: pages.collect(), sheets: HashMap::new() }
}

/// Makes the changes, which are counted in the text before it got its names. Names are only put between tags, and the
/// changes are inside of them, so every change stays in one piece.
fn changed(plain: &[u8], named: &[u8], begin: usize, changes: &[(Range<usize>, String)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(named.len());
    let (mut from, mut read) = (0, 0);
    let first = changes.partition_point(|(range, _)| range.start < begin);
    for (range, new) in &changes[first..] {
        if range.end > begin + plain.len() {
            break;
        }
        // Both texts are the same but for the names, so what is before the change is walked through once.
        while from < range.start - begin {
            if named[read] == plain[from] && !is_name(&named[read..], &plain[from..]) {
                out.push(named[read]);
                (from, read) = (from + 1, read + 1);
            } else {
                let end = named[read..].iter().position(|&sign| sign == b'/').map_or(named.len(), |at| read + at + 3);
                out.extend_from_slice(&named[read..end]);
                read = end;
            }
        }
        out.extend_from_slice(new.as_bytes());
        read += range.len();
        from += range.len();
    }
    out.extend_from_slice(&named[read..]);
    out
}

/// Older books often have no headings, only large letters. A book that is large all over has none.
fn has_headings(text: &[u8]) -> bool {
    if (1..=3).any(|level| places(text, format!("<h{level}").as_bytes()).next().is_some()) {
        return false;
    }
    let (mut large, mut all) = (0, 0);
    each_paragraph(text, |_, words, level| {
        all += words;
        large += if level.is_some() { words } else { 0 };
    });
    large > 0 && large * 4 < all
}

/// Tells of every paragraph where it stands, how many letters it has, and which heading it looks like.
fn each_paragraph(text: &[u8], mut tell: impl FnMut(Range<usize>, usize, Option<u8>)) {
    /// Longer than this, large letters are a page for children.
    const LONGEST_HEADING: usize = 200;
    /// How large the letters are where nothing is said.
    const USUAL: u8 = 3;
    let mut done = 0;
    for begin in places(text, b"<p") {
        if begin < done || !matches!(text.get(begin + 2), Some(b' ' | b'>')) {
            continue;
        }
        let Some(end) = places(&text[begin..], b"</p>").next().map(|length| begin + length) else { return };
        let (mut size, mut least, mut words) = (USUAL, u8::MAX, 0);
        let mut rest = &text[begin..end];
        while let Some(&sign) = rest.first() {
            let mut length = 1;
            if sign == b'<' {
                length = rest.iter().position(|&sign| sign == b'>').map_or(rest.len(), |at| at + 1);
                let tag = &rest[..length];
                if let Some([digit, ..]) = tag.strip_prefix(b"<font size=\"") {
                    size = digit.saturating_sub(b'0');
                } else if tag == b"</font>" {
                    size = USUAL;
                }
            } else if !sign.is_ascii_whitespace() {
                words += 1;
                least = least.min(size);
            }
            rest = &rest[length..];
        }
        let is_heading = words > 0 && words <= LONGEST_HEADING && (5..=7).contains(&least);
        tell(begin..end, words, is_heading.then(|| 8 - least));
        done = end;
    }
}

/// The marks for a new page have done their work, a `</br>` would be a second end of the line, and headings get their name.
fn tidied(page: &[u8], has_headings: bool) -> Vec<u8> {
    let mut changes: Vec<(Range<usize>, String)> = Vec::new();
    for mark in [&b"<mbp:pagebreak"[..], b"</mbp:pagebreak", b"</br", b"</hr"] {
        changes.extend(places(page, mark).filter_map(|at| {
            let length = page[at..].iter().position(|&sign| sign == b'>')? + 1;
            Some((at..at + length, String::new()))
        }));
    }
    if has_headings {
        each_paragraph(page, |range, _, level| {
            if let Some(level) = level {
                changes.push((range.start..range.start + 2, format!("<h{level}")));
                changes.push((range.end..range.end + 4, format!("</h{level}>")));
            }
        });
    }
    changes.sort_unstable_by_key(|(range, _)| range.start);
    let mut out = Vec::with_capacity(page.len());
    let mut done = 0;
    for (range, new) in changes {
        out.extend_from_slice(&page[done..range.start]);
        out.extend_from_slice(new.as_bytes());
        done = range.end;
    }
    out.extend_from_slice(&page[done..]);
    out
}

/// The number of the picture that a drawing is only the frame of, as covers are.
fn only_picture(drawing: &[u8]) -> Option<usize> {
    let count = |mark: &[u8]| places(drawing, mark).count();
    let has_more = [&b"<path"[..], b"<text", b"<rect", b"<use"].iter().any(|mark| count(mark) > 0);
    if count(b"<svg") != 1 || count(b"<image") != 1 || has_more {
        return None;
    }
    let begin = places(drawing, b"embed-").next()? + b"embed-".len();
    let length = drawing[begin..].iter().take_while(|sign| sign.is_ascii_digit()).count();
    std::str::from_utf8(&drawing[begin..begin + length]).ok()?.parse().ok()
}

/// Whether one of our names stands here and not in the text before.
fn is_name(named: &[u8], plain: &[u8]) -> bool {
    const MARK: &[u8] = b"<a id=\"at-";
    named.starts_with(MARK) && !plain.starts_with(MARK)
}

/// The newer book: frames of pages one after the other, behind each the pieces that go into it, and lists of both.
fn newer(records: &Records, head: &Head, text: Vec<u8>) -> Result<Book> {
    let whole = 0..text.len();
    let flows = head.record(192).and_then(|at| flows(records.get(at)?, text.len())).unwrap_or_else(|| vec![whole]);
    let frames = head.record(252).map(|at| list(records, at)).transpose()?.unwrap_or_default();
    let pieces = head.record(248).map(|at| list(records, at)).transpose()?.unwrap_or_default();
    let mut book = Book::default();
    let main = &text[flows[0].clone()];
    let mut begins = Vec::new();
    let mut piece = pieces.iter();
    for frame in &frames {
        let (Some(count), Some((begin, length))) = (frame.first(1), frame.pair(6)) else { continue };
        let Some(own) = main.get(begin..begin.saturating_add(length)) else { return damaged("a page of the book is missing") };
        let mut page = own.to_vec();
        let mut at = begin + length;
        for piece in piece.by_ref().take(count) {
            let (Ok(place), Some((_, length))) = (piece.name.parse::<usize>(), piece.pair(6)) else { continue };
            let Some(words) = main.get(at..at.saturating_add(length)) else { return damaged("a piece of a page is missing") };
            let place = place.saturating_sub(begin).min(page.len());
            page.splice(place..place, words.iter().copied());
            at += length;
        }
        begins.push(begin);
        book.pages.push(page);
    }
    if book.pages.is_empty() {
        begins.push(0);
        book.pages.push(main.to_vec());
    }
    let page_of = |at: usize| begins.partition_point(|&begin| begin <= at).saturating_sub(1);
    // A link names a piece and how far behind its beginning.
    let target = |address: &str| {
        let (piece, far) = address.strip_prefix("pos:fid:")?.split_once(":off:")?;
        pieces.get(of_32(piece)?)?.name.parse::<usize>().ok()?.checked_add(of_32(far)?)
    };
    let targets: BTreeSet<usize> =
        book.pages.iter().flat_map(|page| addresses(page)).filter_map(|(_, address)| target(address)).collect();
    let named = |address: &str| {
        if let Some(at) = target(address) {
            return Some(format!("{}#{}", page_name(page_of(at)), anchor(at)));
        }
        let number = |rest: &str| of_32(rest.split('?').next().unwrap_or_default());
        match address.strip_prefix("embed:") {
            Some(rest) => Some(format!("embed-{}", number(rest)?)),
            None => Some(format!("flow-{}", number(address.strip_prefix("flow:")?)?)),
        }
    };
    for (at, page) in book.pages.iter_mut().enumerate() {
        let begin = begins[at];
        let end = begins.get(at + 1).copied().unwrap_or(usize::MAX);
        let whole = with_anchors(page, begin, targets.range(begin..end).copied());
        *page = with_addresses(&whole, &named);
    }
    for (at, flow) in flows.iter().enumerate().skip(1) {
        book.sheets.insert(format!("flow-{at}"), with_addresses(&text[flow.clone()], &named));
    }
    Ok(book)
}

/// The addresses that only a Kindle knows, without their first word, and where they stand.
fn addresses(text: &[u8]) -> impl Iterator<Item = (Range<usize>, &str)> {
    const MARK: &[u8] = b"kindle:";
    places(text, MARK).filter_map(|at| {
        let begin = at + MARK.len();
        let is_end = |sign: &u8| matches!(sign, b'"' | b'\'' | b')' | b'<' | b'>' | b' ');
        let length = text[begin..].iter().position(is_end).unwrap_or(text.len() - begin);
        Some((at..begin + length, std::str::from_utf8(&text[begin..begin + length]).ok()?))
    })
}

fn with_addresses(text: &[u8], named: &dyn Fn(&str) -> Option<String>) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut done = 0;
    for (range, address) in addresses(text) {
        if let Some(name) = named(address) {
            out.extend_from_slice(&text[done..range.start]);
            out.extend_from_slice(name.as_bytes());
            done = range.end;
        }
    }
    out.extend_from_slice(&text[done..]);
    out
}

/// A number written with ten digits and 22 letters.
fn of_32(text: &str) -> Option<usize> {
    (!text.is_empty() && text.len() <= 10).then(|| usize::from_str_radix(text, 32).ok()).flatten()
}

/// Where the text of the pages ends and the sheets begin that say how they look.
fn flows(record: &[u8], length: usize) -> Option<Vec<Range<usize>>> {
    if !record.starts_with(b"FDST") {
        return None;
    }
    let flows = (0..u32_at(record, 8)?).map(|at| {
        let (begin, end) = (u32_at(record, 12 + 8 * at)?, u32_at(record, 16 + 8 * at)?);
        (begin <= end && end <= length).then_some(begin..end)
    });
    flows.collect::<Option<Vec<_>>>().filter(|flows| !flows.is_empty())
}

/// An entry of a list: its name, and numbers under tags.
struct Entry {
    name: String,
    tags: Vec<(u8, Vec<usize>)>,
}

impl Entry {
    fn values(&self, tag: u8) -> &[usize] {
        self.tags.iter().find(|(one, _)| *one == tag).map_or(&[], |(_, values)| values)
    }

    fn first(&self, tag: u8) -> Option<usize> {
        self.values(tag).first().copied()
    }

    fn pair(&self, tag: u8) -> Option<(usize, usize)> {
        self.values(tag).first_chunk().map(|&[one, other]| (one, other))
    }
}

/// Which bits of an entry say that numbers under a tag follow, and how many belong together.
struct Tag {
    tag: u8,
    values: u8,
    mask: u8,
    is_end: bool,
}

/// A list lies over several records; the first says how the others are to be read.
fn list(records: &Records, at: usize) -> Result<Vec<Entry>> {
    let read = || {
        let first = records.get(at).filter(|record| record.starts_with(b"INDX"))?;
        let table = first.get(u32_at(first, 4)?..).filter(|table| table.starts_with(b"TAGX"))?;
        let (end, bytes) = (u32_at(table, 4)?, u32_at(table, 8)?);
        let tag = |four: &[u8; 4]| Tag { tag: four[0], values: four[1], mask: four[2], is_end: four[3] == 1 };
        let tags: Vec<_> = table.get(12..end)?.as_chunks::<4>().0.iter().map(tag).collect();
        let mut out = Vec::new();
        for more in 1..=u32_at(first, 24)? {
            let record = records.get(at + more).filter(|record| record.starts_with(b"INDX"))?;
            let (begins, count) = (u32_at(record, 20)?, u32_at(record, 24)?);
            for place in 0..count {
                let begin = u16_at(record, begins + 4 + 2 * place)?;
                let end = if place + 1 < count { u16_at(record, begins + 6 + 2 * place)? } else { begins };
                out.push(entry(record.get(begin..end)?, &tags, bytes)?);
            }
        }
        Some(out)
    };
    read().map_or_else(|| damaged("the list of its pages is cut off"), Ok)
}

fn entry(bytes: &[u8], tags: &[Tag], controls: usize) -> Option<Entry> {
    let (&length, rest) = bytes.split_first()?;
    let (name, rest) = rest.split_at_checked(usize::from(length))?;
    let (controls, mut rest) = rest.split_at_checked(controls)?;
    let mut controls = controls.iter();
    let mut control = controls.next().copied().unwrap_or(0);
    /// How many numbers follow, or how many bytes they take.
    enum Many {
        Values(usize),
        Bytes(usize),
    }
    let mut found = Vec::new();
    for Tag { tag, values, mask, is_end } in tags {
        if *is_end {
            control = controls.next().copied().unwrap_or(0);
            continue;
        }
        let told = control & mask;
        if told == 0 {
            continue;
        }
        let many = if told == *mask && mask.count_ones() > 1 {
            Many::Bytes(forward(&mut rest)?)
        } else {
            Many::Values(usize::from(told >> mask.trailing_zeros()) * usize::from(*values))
        };
        found.push((*tag, many));
    }
    let mut out = Vec::new();
    for (tag, many) in found {
        let mut values = Vec::new();
        match many {
            Many::Values(count) => {
                for _ in 0..count {
                    values.push(forward(&mut rest)?);
                }
            }
            Many::Bytes(length) => {
                let mut part = rest.get(..length)?;
                rest = &rest[length..];
                while !part.is_empty() {
                    values.push(forward(&mut part)?);
                }
            }
        }
        out.push((tag, values));
    }
    Some(Entry { name: String::from_utf8_lossy(name).into_owned(), tags: out })
}

/// A number in pieces of seven bits; the last one has its highest bit set.
fn forward(bytes: &mut &[u8]) -> Option<usize> {
    let mut value = 0;
    for _ in 0..5 {
        let (&byte, rest) = bytes.split_first()?;
        *bytes = rest;
        value = value << 7 | usize::from(byte & 0x7F);
        if byte & 0x80 != 0 {
            return Some(value);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_stood_before_is_taken_again() {
        let mut out = Vec::new();
        // «abc», then five signs from three back, then a room and an x.
        unpack(&[b'a', b'b', b'c', 0x80, 3 << 3 | 2, b'x' | 0x80, 2, 0xC3, 0xA9], &mut out);
        assert_eq!(String::from_utf8_lossy(&out), "abcabcab x\u{e9}");
    }

    #[test]
    fn what_is_no_text_is_cut_off_the_end() {
        assert_eq!(without_trail(b"text\x01\x02\x83", 2), b"text");
        assert_eq!(without_trail(b"te\xC3xy\x02", 1), b"te\xC3");
        assert_eq!(without_trail(b"", 3), b"");
    }

    #[test]
    fn words_are_made_of_words() {
        // Two codes of one bit: 1 is the first word, 0 the second.
        let first = (0..256).map(|at| (1, true, if at >= 128 { 0xFFFF_FFFF } else { 0x7FFF_FFFF })).collect();
        let words = Words { first, lengths: Vec::new(), words: vec![(b"la", false), (b"\xFF", true)] };
        let mut out = Vec::new();
        assert!(words.add(&[0b1011_1111], &mut out, 1000, 0).is_some());
        // Every code counts from the largest one, so each finds the first word here.
        assert_eq!(out, b"lalalalalalalala");
        let endless = Words { first: words.first, lengths: Vec::new(), words: vec![(b"\xFF", true)] };
        assert!(endless.add(&[0xFF], &mut Vec::new(), 1000, 0).is_none());
    }

    #[test]
    fn links_of_an_older_book_lead_to_names() {
        let text = b"<html><body><p><a filepos=0000000085 >Go</a> <img recindex=\"00002\"/></p><mbp:pagebreak/><p>There</p></body></html>";
        let at = places(text, b"<p>There").next().unwrap();
        assert_eq!(at, 88);
        let text = String::from_utf8_lossy(text).replace("0000000085", "0000000088");
        let book = older(text.as_bytes());
        let pages: Vec<_> = book.pages.iter().map(|page| String::from_utf8_lossy(page)).collect();
        assert_eq!(pages[0], "<html><body><p><a href=\"page-2#at-88\" >Go</a> <img src=\"embed-2\"/></p>");
        assert_eq!(pages[1], "<p><a id=\"at-88\"></a>There</p></body></html>");
    }

    #[test]
    fn large_letters_of_an_older_book_are_headings() {
        let words = "word ".repeat(40);
        let title = "<font size=\"7\">One</font><br></br><font size=\"7\">Two</font>";
        let text = format!("<p align=\"center\">{title}</p><p>{words}<font size=\"7\">L</font></p>");
        assert!(has_headings(text.as_bytes()));
        let page = String::from_utf8(tidied(text.as_bytes(), true)).unwrap();
        let heading = "<h1 align=\"center\"><font size=\"7\">One</font><br><font size=\"7\">Two</font></h1><p>word";
        assert!(page.starts_with(heading), "{page}");
        assert!(!has_headings(b"<p><font size=\"7\">All of it is large</font></p>"));
    }

    #[test]
    fn numbers_end_with_their_highest_bit() {
        assert_eq!(forward(&mut &[0x04, 0x22, 0x91][..]), Some(0x11111));
        assert_eq!(of_32("000V"), Some(31));
    }
}
