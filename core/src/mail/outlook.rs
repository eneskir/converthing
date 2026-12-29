//! Letters as Outlook saves them (MS-OXMSG): a file of streams, each named after the number of what it holds.

use std::collections::HashMap;

use super::compound::Compound;
use super::moment::Moment;
use super::{Attached, Body, Letter, tnef};
use crate::charset::{self, Charset};
use crate::error::Result;
use crate::html;
use crate::writing;

/// Letters in letters end somewhere, whatever a hostile one says.
const DEEPEST: usize = 20;

pub fn read(bytes: &[u8]) -> Result<Letter> {
    let file = Compound::open(bytes)?;
    Ok(letter(&file, 0, 0))
}

/// Values by their number and kind.
pub type Long = HashMap<(u16, u16), Vec<u8>>;

/// A folder of the file with the values of a letter, a person or an attached file.
pub struct Values<'a> {
    file: Option<&'a Compound<'a>>,
    /// Those that do not stand in streams.
    long: Long,
    /// The streams in it, by their names.
    streams: Vec<(String, usize)>,
    /// Those short enough to stand together: the number and kind of each, and its eight bytes.
    short: Vec<(u32, [u8; 8])>,
    letters: Option<Charset>,
}

impl<'a> Values<'a> {
    /// Values that were read already, and the number of the letters they are in.
    pub fn told(long: Long, short: Vec<(u32, [u8; 8])>, page: Option<u32>) -> Self {
        let mut values = Self { file: None, long, streams: Vec::new(), short, letters: None };
        let own = [0x3FDE, 0x3FFD].into_iter().find_map(|number| values.whole(number));
        values.letters = page.or(own).and_then(charset_of);
        values
    }

    fn of(file: &'a Compound<'a>, folder: usize, head: usize) -> Self {
        let streams: Vec<_> = file.inside(folder).into_iter().map(|at| (file.name(at).to_ascii_uppercase(), at)).collect();
        let list = streams.iter().find(|(name, _)| name == "__PROPERTIES_VERSION1.0").map(|(_, at)| file.bytes(*at));
        let list = list.unwrap_or_default();
        let short = list.get(head..).unwrap_or_default().as_chunks::<16>().0.iter();
        let short =
            short.filter_map(|entry| Some((u32::from_le_bytes(*entry.first_chunk()?), *entry.last_chunk::<8>()?))).collect();
        let mut values = Self { file: Some(file), long: Long::new(), streams, short, letters: None };
        let page = [0x3FDE, 0x3FFD].into_iter().find_map(|number| values.whole(number));
        values.letters = page.and_then(charset_of);
        values
    }

    fn stream(&self, number: u16, kind: u16) -> Option<Vec<u8>> {
        let Some(file) = self.file else { return self.long.get(&(number, kind)).cloned() };
        let name = format!("__SUBSTG1.0_{number:04X}{kind:04X}");
        self.streams.iter().find(|(known, _)| *known == name).map(|(_, at)| file.bytes(*at))
    }

    fn eight(&self, number: u16, kind: u16) -> Option<[u8; 8]> {
        let wanted = u32::from(number) << 16 | u32::from(kind);
        self.short.iter().find(|(tag, _)| *tag == wanted).map(|(_, value)| *value)
    }

    fn whole(&self, number: u16) -> Option<u32> {
        self.eight(number, 0x0003).and_then(|value| value.first_chunk().map(|four| u32::from_le_bytes(*four)))
    }

    fn is_set(&self, number: u16) -> bool {
        self.eight(number, 0x000B).is_some_and(|value| value[0] != 0)
    }

    fn text(&self, number: u16) -> String {
        let text = match self.stream(number, 0x001F) {
            Some(bytes) => Charset::Utf16Le.read(&bytes).0,
            None => self.stream(number, 0x001E).map(|bytes| charset::read(&bytes, self.letters).text).unwrap_or_default(),
        };
        text.trim_end_matches('\0').to_owned()
    }

    /// The first of these that says something.
    fn first(&self, numbers: &[u16]) -> String {
        numbers.iter().map(|&number| self.text(number)).find(|text| !text.trim().is_empty()).unwrap_or_default()
    }
}

/// By the number that Windows gives a set of letters.
fn charset_of(page: u32) -> Option<Charset> {
    match page {
        65001 | 20127 => Some(Charset::Utf8),
        1200 => Some(Charset::Utf16Le),
        28591 => Charset::named("iso-8859-1"),
        28599 => Charset::named("iso-8859-9"),
        51932 => Some(Charset::EucJp),
        20866 => Charset::named("koi8-r"),
        page @ 28592..=28605 => Charset::named(&format!("iso-8859-{}", page - 28590)),
        page => Charset::named(&format!("cp{page}")),
    }
}

fn person(name: &str, address: &str) -> String {
    // Inside a company Outlook names people by a path that means nothing elsewhere.
    let address = Some(address.trim()).filter(|address| address.contains('@')).unwrap_or_default();
    let name = name.trim().trim_matches('\'');
    let marked = name.replace(['"', '\\'], "'");
    let name = if name.contains([',', ';', '<', '>', '@', '(', '"']) { &format!("\"{marked}\"") } else { name };
    match (name.is_empty() || name.trim_matches('"').eq_ignore_ascii_case(address), address.is_empty()) {
        (true, _) => address.to_owned(),
        (false, true) => name.to_owned(),
        (false, false) => format!("{name} <{address}>"),
    }
}

fn letter(file: &Compound, folder: usize, depth: usize) -> Letter {
    /// The bytes before the list of short values: of the file, of a letter in it, and of anything else.
    const HEADS: [usize; 3] = [32, 24, 8];
    let values = Values::of(file, folder, HEADS[depth.min(1)]);
    let mut parts: Vec<(String, usize)> = values.streams.clone();
    parts.sort();
    let below = |mark: &str| -> Vec<_> {
        let parts = parts.iter().filter(|(name, _)| name.starts_with(mark));
        parts.map(|(_, at)| Values { letters: values.letters, ..Values::of(file, *at, HEADS[2]) }).collect()
    };
    told(&values, &below("__RECIP_VERSION1.0_"), &below("__ATTACH_VERSION1.0_"), depth)
}

/// A letter by its values, those of each person and those of each file.
pub fn told(values: &Values, people_told: &[Values], files: &[Values], depth: usize) -> Letter {
    let mut letter = Letter { subject: values.first(&[0x0037, 0x0E1D]), ..Letter::default() };
    letter.from = person(&values.first(&[0x0C1A, 0x0042]), &values.first(&[0x5D01, 0x5D02, 0x0C1F, 0x0065]));
    let mut people: [Vec<String>; 2] = Default::default();
    for own in people_told {
        let one = person(&own.first(&[0x3001, 0x5FF6]), &own.first(&[0x39FE, 0x3003]));
        match own.whole(0x0C15) {
            Some(2) => people[1].push(one),
            Some(3) => {}
            _ => people[0].push(one),
        }
    }
    let [to, copies] = people.map(|people| people.join(", "));
    letter.to = if to.is_empty() { values.text(0x0E04).replace("; ", ", ") } else { to };
    letter.copies = if copies.is_empty() { values.text(0x0E03).replace("; ", ", ") } else { copies };
    let sent = [0x0039, 0x0E06, 0x3007].into_iter().find_map(|number| values.eight(number, 0x0040));
    letter.date = sent.and_then(|sent| Moment::of_windows(u64::from_le_bytes(sent))).map(|sent| sent.shown()).unwrap_or_default();
    letter.body = body(values, &mut letter.losses);
    letter.files.extend(files.iter().filter_map(|file| attached(file, depth)));
    letter
}

fn attached(values: &Values, depth: usize) -> Option<Attached> {
    const LETTER: &str = "__SUBSTG1.0_3701000D";
    let name = values.first(&[0x3707, 0x3704, 0x3001]);
    let folder = values.streams.iter().find(|(name, _)| name == LETTER).filter(|_| depth < DEEPEST);
    let inner = folder.and_then(|(_, folder)| Some(letter(values.file?, *folder, depth + 1)));
    // A letter in a `winmail.dat` stands behind sixteen bytes that say what it is.
    let packed = || values.long.get(&(0x3701, 0x000D))?.get(16..);
    if let Some(inner) = inner.or_else(|| tnef::letter(packed()?, depth + 1)) {
        let name = if inner.subject.is_empty() { name } else { inner.subject.clone() };
        return Some(Attached { name: format!("{name}.eml"), bytes: super::write(&inner), ..Attached::default() });
    }
    let bytes = values.stream(0x3701, 0x0102)?;
    let id = values.text(0x3712).trim_matches(['<', '>']).to_owned();
    let address = values.text(0x3713);
    let kind = values.text(0x370E).to_ascii_lowercase();
    let name = if name.is_empty() { super::usual_name(&kind) } else { name };
    // Outlook hides from the list what the text shows.
    let is_shown = !(id.is_empty() && address.is_empty()) && (values.is_set(0x7FFE) || kind.starts_with("image/"));
    Some(Attached { name, id, address, is_shown, bytes })
}

/// The best of the ways in which Outlook keeps the text: a page, rich text that can hold one, or the plain words.
fn body(values: &Values, losses: &mut Vec<String>) -> Body {
    if let Some(page) = values.stream(0x1013, 0x0102).filter(|page| !page.is_empty()) {
        let told = html::text_of(&page);
        return Body::Page(
            values
                .letters
                .filter(|_| std::str::from_utf8(&page).is_err())
                .map_or(told, |letters| charset::read(&page, Some(letters)).text),
        );
    }
    let page = values.text(0x1013);
    if !page.is_empty() {
        return Body::Page(page);
    }
    let plain = values.text(0x1000).replace("\r\n", "\n");
    let Some(rich) = values.stream(0x1009, 0x0102).and_then(|packed| unpacked(&packed)) else { return Body::Plain(plain) };
    if let Some(page) = page_in(&rich) {
        return Body::Page(page);
    }
    // Rich text around plain words says nothing more than they do.
    if contains(&rich[..rich.len().min(1000)], br"\fromtext") && !plain.is_empty() {
        return Body::Plain(plain);
    }
    match writing::read_rich(&rich) {
        Ok(document) if !document.blocks.is_empty() => {
            losses.extend(document.losses.iter().cloned());
            Body::Rich(Box::new(document))
        }
        _ => Body::Plain(plain),
    }
}

fn contains(bytes: &[u8], part: &[u8]) -> bool {
    bytes.windows(part.len()).any(|here| here == part)
}

/// Rich text, packed as Outlook does it (MS-OXRTFCP): a part that was there before is told by its place and length.
fn unpacked(packed: &[u8]) -> Option<Vec<u8>> {
    const ROOM: usize = 4096;
    const KNOWN: &[u8] = b"{\\rtf1\\ansi\\mac\\deff0\\deftab720{\\fonttbl;}{\\f0\\fnil \\froman \\fswiss \\fmodern \\fscript \\fdecor \
MS Sans SerifSymbolArialTimes New RomanCourier{\\colortbl\\red0\\green0\\blue0\r\n\\par \\pard\\plain\\f0\\fs20\\b\\i\\u\\tab\\tx";
    let raw = u32::from_le_bytes(packed.get(4..8)?.try_into().ok()?) as usize;
    let data = packed.get(16..)?;
    match packed.get(8..12)? {
        b"MELA" => return Some(data[..raw.min(data.len())].to_vec()),
        b"LZFu" => {}
        _ => return None,
    }
    let mut room = [b' '; ROOM];
    room[..KNOWN.len()].copy_from_slice(KNOWN);
    let mut end = KNOWN.len();
    // A control byte for eight parts, of two bytes at most for up to 17 others.
    let mut out = Vec::with_capacity(raw.min(data.len().saturating_mul(18)));
    let mut bytes = data.iter().copied();
    'all: while let Some(control) = bytes.next() {
        for bit in 0..8 {
            if control >> bit & 1 == 0 {
                let Some(byte) = bytes.next() else { break 'all };
                out.push(byte);
                room[end] = byte;
                end = (end + 1) % ROOM;
                continue;
            }
            let (Some(high), Some(low)) = (bytes.next(), bytes.next()) else { break 'all };
            let place = usize::from(high) << 4 | usize::from(low >> 4);
            if place == end {
                break 'all;
            }
            for step in 0..usize::from(low & 15) + 2 {
                let byte = room[(place + step) % ROOM];
                out.push(byte);
                room[end] = byte;
                end = (end + 1) % ROOM;
            }
        }
    }
    out.truncate(raw);
    Some(out)
}

/// The page that was made into rich text and is still in it (MS-OXRTFEX).
fn page_in(rich: &[u8]) -> Option<String> {
    /// Groups whose words are no part of the page.
    const ASIDE: [&[u8]; 7] = [b"fonttbl", b"colortbl", b"stylesheet", b"info", b"pntext", b"generator", b"listtable"];
    #[derive(Clone, Copy)]
    struct State {
        is_page: bool,
        is_aside: bool,
        font: i32,
        /// How many plain letters stand for a sign that is told by number.
        skipped: usize,
    }
    if !contains(&rich[..rich.len().min(1000)], br"\fromhtml1") {
        return None;
    }
    let mut fonts: Vec<(i32, Option<Charset>)> = Vec::new();
    let mut usual = Charset::named("windows-1252");
    let mut state = State { is_page: true, is_aside: false, font: -1, skipped: 1 };
    let (mut outer, mut out, mut waiting) = (Vec::new(), String::new(), Vec::new());
    let mut pairs: Vec<u16> = Vec::new();
    let (mut at, mut skip, mut is_in_fonts, mut is_marked) = (0, 0, false, false);
    let mut letters_of = usual;
    macro_rules! settle {
        () => {
            if !waiting.is_empty() {
                out += &charset::read(&waiting, letters_of).text;
                waiting.clear();
            }
            if !pairs.is_empty() {
                out += &String::from_utf16_lossy(&pairs);
                pairs.clear();
            }
        };
    }
    while at < rich.len() {
        let sign = rich[at];
        at += 1;
        let is_said = state.is_page && !state.is_aside;
        match sign {
            b'{' => outer.push(state),
            b'}' => {
                state = outer.pop().unwrap_or(state);
                is_in_fonts &= state.is_aside;
            }
            b'\r' | b'\n' => {}
            b'\\' => match rich.get(at).copied() {
                Some(own @ (b'\\' | b'{' | b'}')) => {
                    at += 1;
                    if is_said {
                        settle!();
                        out.push(char::from(own));
                    }
                }
                Some(b'\'') => {
                    let byte =
                        rich.get(at + 1..at + 3).and_then(|two| u8::from_str_radix(std::str::from_utf8(two).ok()?, 16).ok());
                    at += 3;
                    if skip > 0 {
                        skip -= 1;
                    } else if let Some(byte) = byte.filter(|_| is_said) {
                        if !pairs.is_empty() {
                            settle!();
                        }
                        waiting.push(byte);
                    }
                }
                Some(b'~') => {
                    at += 1;
                    if is_said {
                        settle!();
                        out.push('\u{A0}');
                    }
                }
                Some(b'*') => {
                    at += 1;
                    is_marked = true;
                    continue;
                }
                Some(first) if first.is_ascii_alphabetic() => {
                    let end = at + rich[at..].iter().take_while(|sign| sign.is_ascii_alphabetic()).count();
                    let name = &rich[at..end];
                    let digits = rich[end..]
                        .iter()
                        .enumerate()
                        .take_while(|(at, sign)| sign.is_ascii_digit() || *at == 0 && **sign == b'-');
                    let stop = end + digits.count();
                    let value = std::str::from_utf8(&rich[end..stop]).ok().and_then(|digits| digits.parse::<i32>().ok());
                    at = stop + usize::from(rich.get(stop) == Some(&b' '));
                    match name {
                        b"htmltag" => (state.is_aside, state.is_page) = (false, true),
                        b"htmlrtf" => state.is_page = value == Some(0),
                        b"fonttbl" => (state.is_aside, is_in_fonts) = (true, true),
                        _ if is_marked || ASIDE.contains(&name) => state.is_aside = true,
                        b"par" | b"line" if is_said => {
                            settle!();
                            out.push('\n');
                        }
                        b"tab" if is_said => {
                            settle!();
                            out.push('\t');
                        }
                        b"ansicpg" => usual = value.and_then(|page| charset_of(page as u32)).or(usual),
                        b"uc" => state.skipped = value.unwrap_or(1).clamp(0, 10) as usize,
                        b"u" => {
                            if is_said {
                                if !waiting.is_empty() {
                                    settle!();
                                }
                                pairs.push(value.unwrap_or(0) as u16);
                            }
                            skip = state.skipped;
                            is_marked = false;
                            continue;
                        }
                        b"f" if is_in_fonts => fonts.push((value.unwrap_or(0), None)),
                        b"f" => state.font = value.unwrap_or(0),
                        b"fcharset" if is_in_fonts => {
                            if let Some((_, letters)) = fonts.last_mut() {
                                *letters = writing::letters_of_font(value.unwrap_or(0));
                            }
                        }
                        b"lquote" | b"rquote" | b"ldblquote" | b"rdblquote" | b"endash" | b"emdash" | b"bullet" if is_said => {
                            settle!();
                            out.push(match name {
                                b"lquote" => '‘',
                                b"rquote" => '’',
                                b"ldblquote" => '“',
                                b"rdblquote" => '”',
                                b"endash" => '–',
                                b"emdash" => '—',
                                _ => '•',
                            });
                        }
                        _ => {}
                    }
                }
                _ => at += 1,
            },
            _ if skip > 0 => {
                skip -= 1;
                continue;
            }
            _ => {
                if is_said {
                    if !pairs.is_empty() {
                        settle!();
                    }
                    waiting.push(sign);
                }
            }
        }
        is_marked = false;
        if !matches!(sign, b'\\') || rich.get(at.saturating_sub(4)).is_none_or(|&sign| sign != b'\\') {
            // Whatever is no letter told by a number ends the letters that stand for it.
            if matches!(sign, b'{' | b'}') {
                skip = 0;
            }
        }
        let own = fonts.iter().find(|(font, _)| *font == state.font).and_then(|(_, letters)| *letters).or(usual);
        if own != letters_of {
            settle!();
            letters_of = own;
        }
    }
    settle!();
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_rich_text_is_unpacked() {
        // The example of the published description.
        let packed = [
            0x2D, 0, 0, 0, 0x2B, 0, 0, 0, 0x4C, 0x5A, 0x46, 0x75, 0xF1, 0xC5, 0xC7, 0xA7, 0x03, 0x00, 0x0A, 0x00, 0x72, 0x63,
            0x70, 0x67, 0x31, 0x32, 0x35, 0x42, 0x32, 0x0A, 0xF3, 0x20, 0x68, 0x65, 0x6C, 0x09, 0x00, 0x20, 0x62, 0x77, 0x05,
            0xB0, 0x6C, 0x64, 0x7D, 0x0A, 0x80, 0x0F, 0xA0,
        ];
        assert_eq!(unpacked(&packed).unwrap(), b"{\\rtf1\\ansi\\ansicpg1252\\pard hello world}\r\n");
    }

    #[test]
    fn the_page_in_rich_text_comes_out_again() {
        let rich = br"{\rtf1\ansi\ansicpg1254\fromhtml1 \deff0{\fonttbl{\f0\fswiss\fcharset162 Arial;}{\f1\fcharset204 Arial;}}{\colortbl;}
{\*\htmltag64 <p>}\htmlrtf \par\htmlrtf0 \f0 G\'fcne\'fe \f1\'cf\f0  &amp; \u8364?1{\*\htmltag84 <b>}\htmlrtf {\b\htmlrtf0 x\htmlrtf }\htmlrtf0 {\*\htmltag92 </b>}\{\par
{\*\htmltag72 </p>}}";
        assert_eq!(page_in(rich).unwrap(), "<p>Güneş П &amp; €1<b>x</b>{\n</p>");
    }
}
