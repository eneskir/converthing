//! Unpacks Brotli (RFC 7932), in which WOFF2 files are packed.

use std::io::Read;
use std::sync::OnceLock;

use flate2::read::DeflateDecoder;

/// What the standard prints in its appendices: the words that every reader knows, by their length, and how they are changed.
/// `bench/brotli_make.py` makes it.
struct Known {
    words: Vec<u8>,
    /// What stands before, what is done, and what stands behind.
    changes: Vec<(Vec<u8>, u8, Vec<u8>)>,
}

const WORDS: usize = 122_784;
/// How many bits count the words of a length, from four letters on.
const WORD_BITS: [u32; 21] = [10, 10, 11, 11, 10, 10, 10, 10, 10, 9, 9, 8, 7, 7, 8, 7, 7, 6, 6, 5, 5];

fn known() -> &'static Known {
    static KNOWN: OnceLock<Known> = OnceLock::new();
    KNOWN.get_or_init(|| {
        let mut all = Vec::new();
        DeflateDecoder::new(&include_bytes!("brotli.bin")[..]).read_to_end(&mut all).expect("made with the program");
        let mut rest = &all[WORDS..];
        let mut changes = Vec::new();
        while let Some((&length, after)) = rest.split_first() {
            let (before, after) = after.split_at(length.into());
            let (behind, next) = after[2..].split_at(after[1].into());
            changes.push((before.to_vec(), after[0], behind.to_vec()));
            rest = next;
        }
        all.truncate(WORDS);
        Known { words: all, changes }
    })
}

struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
    held: u64,
    count: u32,
}

impl Bits<'_> {
    fn fill(&mut self) {
        while self.count <= 56 {
            let Some(&byte) = self.bytes.get(self.at) else { break };
            self.held |= u64::from(byte) << self.count;
            self.at += 1;
            self.count += 8;
        }
    }

    fn take(&mut self, count: u32) -> Option<usize> {
        if self.count < count {
            self.fill();
        }
        self.count = self.count.checked_sub(count)?;
        let taken = self.held & ((1 << count) - 1);
        self.held >>= count;
        Some(taken as usize)
    }

    fn is_set(&mut self) -> Option<bool> {
        self.take(1).map(|bit| bit == 1)
    }

    /// Goes on with the next whole byte.
    fn align(&mut self) -> Option<()> {
        (self.take(self.count % 8)? == 0).then_some(())
    }

    fn copy(&mut self, length: usize, out: &mut Vec<u8>) -> Option<()> {
        self.align()?;
        self.at -= (self.count / 8) as usize;
        (self.held, self.count) = (0, 0);
        out.extend(self.bytes.get(self.at..self.at.checked_add(length)?)?);
        self.at += length;
        Some(())
    }

    /// A number from 1 to 256.
    fn few(&mut self) -> Option<usize> {
        if !self.is_set()? {
            return Some(1);
        }
        let count = self.take(3)? as u32;
        Some((1 << count) + 1 + self.take(count)?)
    }
}

const LONGEST: usize = 15;

/// Codes of up to fifteen bits for the symbols of an alphabet.
struct Codes {
    /// How many codes there are of each length.
    counts: [u16; LONGEST + 1],
    /// By their codes.
    symbols: Vec<u16>,
    /// What the next eight bits lead to: the symbol and the length of its code, if that is so short.
    quick: Vec<(u16, u8)>,
}

const QUICK: u32 = 8;

impl Codes {
    fn of(lengths: &[u8]) -> Self {
        let mut counts = [0; LONGEST + 1];
        lengths.iter().filter(|&&length| length > 0).for_each(|&length| counts[usize::from(length)] += 1);
        let mut symbols: Vec<u16> = (0..lengths.len() as u16).filter(|&symbol| lengths[usize::from(symbol)] > 0).collect();
        symbols.sort_by_key(|&symbol| lengths[usize::from(symbol)]);
        let mut quick = vec![(0, 0); 1 << QUICK];
        let (mut code, mut before) = (0_u32, 0_u8);
        for &symbol in &symbols {
            let length = lengths[usize::from(symbol)];
            code <<= length - before;
            before = length;
            if u32::from(length) <= QUICK {
                let turned = code.reverse_bits() >> (32 - u32::from(length));
                (turned..1 << QUICK).step_by(1 << length).for_each(|at| quick[at as usize] = (symbol, length));
            }
            code += 1;
        }
        Self { counts, symbols, quick }
    }

    /// One symbol alone takes no bits.
    fn single(symbol: u16) -> Self {
        Self { counts: [0; LONGEST + 1], symbols: vec![symbol], quick: Vec::new() }
    }

    fn next(&self, bits: &mut Bits) -> Option<usize> {
        if self.quick.is_empty() {
            return self.symbols.first().map(|&symbol| symbol.into());
        }
        if bits.count < LONGEST as u32 {
            bits.fill();
        }
        let (symbol, length) = self.quick[(bits.held & ((1 << QUICK) - 1)) as usize];
        if length > 0 {
            bits.take(length.into())?;
            return Some(symbol.into());
        }
        let (mut code, mut first, mut place) = (0_usize, 0_usize, 0_usize);
        for &count in &self.counts[1..] {
            code |= bits.take(1)?;
            let count = usize::from(count);
            if code < first + count {
                return self.symbols.get(place + code - first).map(|&symbol| symbol.into());
            }
            place += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }

    fn read(bits: &mut Bits, alphabet: usize) -> Option<Self> {
        match bits.take(2)? {
            1 => Self::listed(bits, alphabet),
            skipped => Self::told(bits, alphabet, skipped),
        }
    }

    /// Up to four symbols, named one after the other.
    fn listed(bits: &mut Bits, alphabet: usize) -> Option<Self> {
        let wide = usize::BITS - (alphabet - 1).leading_zeros();
        let count = bits.take(2)? + 1;
        let symbols = (0..count).map(|_| bits.take(wide).filter(|&symbol| symbol < alphabet)).collect::<Option<Vec<_>>>()?;
        let lengths: &[u8] = match count {
            1 => return Some(Self::single(symbols[0] as u16)),
            2 => &[1, 1],
            3 => &[1, 2, 2],
            _ if bits.is_set()? => &[1, 2, 3, 3],
            _ => &[2, 2, 2, 2],
        };
        let mut all = vec![0; alphabet];
        for (symbol, &length) in symbols.into_iter().zip(lengths) {
            if all[symbol] > 0 {
                return None;
            }
            all[symbol] = length;
        }
        Some(Self::of(&all))
    }

    /// The length of each code, which are packed themselves.
    fn told(bits: &mut Bits, alphabet: usize, skipped: usize) -> Option<Self> {
        const ORDER: [usize; 18] = [1, 2, 3, 4, 0, 5, 17, 6, 16, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        const WHOLE: usize = 1 << LONGEST;
        let mut own = [0; 18];
        let (mut room, mut count) = (32_usize, 0);
        for &place in &ORDER[skipped..] {
            let length = match bits.take(2)? {
                0 => 0,
                1 => 4,
                2 => 3,
                _ if !bits.is_set()? => 2,
                _ if !bits.is_set()? => 1,
                _ => 5,
            };
            own[place] = length;
            if length > 0 {
                count += 1;
                room = room.checked_sub(32 >> length)?;
                if room == 0 {
                    break;
                }
            }
        }
        let codes = match count {
            1 => Self::single(own.iter().position(|&length| length > 0)? as u16),
            _ if room == 0 => Self::of(&own),
            _ => return None,
        };
        let mut lengths = Vec::with_capacity(alphabet);
        let (mut room, mut before, mut again, mut last) = (WHOLE, 8_u8, 0, 0);
        while lengths.len() < alphabet && room > 0 {
            let symbol = codes.next(bits)?;
            if symbol < 16 {
                lengths.push(symbol as u8);
                if symbol > 0 {
                    before = symbol as u8;
                    room = room.checked_sub(WHOLE >> symbol)?;
                }
                last = 0;
                continue;
            }
            // The same once more makes the number before it larger.
            let (extra, length) = if symbol == 16 { (2, before) } else { (3, 0) };
            let so_far = if last == symbol { again } else { 0 };
            again = if so_far > 0 { (so_far - 2) << extra } else { 0 } + 3 + bits.take(extra)?;
            last = symbol;
            let more = again - so_far;
            if lengths.len() + more > alphabet {
                return None;
            }
            lengths.resize(lengths.len() + more, length);
            if length > 0 {
                room = room.checked_sub((WHOLE >> length) * more)?;
            }
        }
        lengths.resize(alphabet, 0);
        (room == 0).then(|| Self::of(&lengths))
    }
}

/// Bytes, commands and distances each come in blocks of some types, and each type has codes of its own.
struct Blocks {
    types: usize,
    codes: Option<(Codes, Codes)>,
    left: usize,
    now: usize,
    before: usize,
}

const COUNTS: [(usize, u32); 26] = [
    (1, 2),
    (5, 2),
    (9, 2),
    (13, 2),
    (17, 3),
    (25, 3),
    (33, 3),
    (41, 3),
    (49, 4),
    (65, 4),
    (81, 4),
    (97, 4),
    (113, 5),
    (145, 5),
    (177, 5),
    (209, 5),
    (241, 6),
    (305, 6),
    (369, 7),
    (497, 8),
    (753, 9),
    (1265, 10),
    (2289, 11),
    (4337, 12),
    (8433, 13),
    (16625, 24),
];

fn ranged(bits: &mut Bits, table: &[(usize, u32)], symbol: usize) -> Option<usize> {
    let &(first, extra) = table.get(symbol)?;
    Some(first + bits.take(extra)?)
}

impl Blocks {
    fn read(bits: &mut Bits) -> Option<Self> {
        let types = bits.few()?;
        let mut blocks = Self { types, codes: None, left: usize::MAX, now: 0, before: 1 };
        if types > 1 {
            let codes = (Codes::read(bits, types + 2)?, Codes::read(bits, COUNTS.len())?);
            let count = codes.1.next(bits)?;
            blocks.left = ranged(bits, &COUNTS, count)?;
            blocks.codes = Some(codes);
        }
        Some(blocks)
    }

    /// The type of what comes next.
    fn next(&mut self, bits: &mut Bits) -> Option<usize> {
        if self.left == 0 {
            let (types, counts) = self.codes.as_ref()?;
            let next = match types.next(bits)? {
                0 => self.before,
                1 => (self.now + 1) % self.types,
                named => named - 2,
            };
            (self.before, self.now) = (self.now, next);
            let count = counts.next(bits)?;
            self.left = ranged(bits, &COUNTS, count)?;
        }
        self.left -= 1;
        Some(self.now)
    }
}

/// Which of the codes stands for each type and what came before, and how many codes there are.
fn map(bits: &mut Bits, size: usize) -> Option<(Vec<u8>, usize)> {
    let count = bits.few()?;
    if count == 1 {
        return Some((vec![0; size], 1));
    }
    let longest = if bits.is_set()? { bits.take(4)? + 1 } else { 0 };
    let codes = Codes::read(bits, count + longest)?;
    let mut map = Vec::with_capacity(size);
    while map.len() < size {
        match codes.next(bits)? {
            0 => map.push(0),
            run if run <= longest => {
                let run = (1 << run) + bits.take(run as u32)?;
                if map.len() + run > size {
                    return None;
                }
                map.resize(map.len() + run, 0);
            }
            other => map.push((other - longest) as u8),
        }
    }
    if bits.is_set()? {
        let mut order: Vec<u8> = (0..=255).collect();
        for place in &mut map {
            let own = order.remove(usize::from(*place));
            order.insert(0, own);
            *place = own;
        }
    }
    map.iter().all(|&place| usize::from(place) < count).then_some((map, count))
}

/// What kind of sign the last byte is, for texts.
const LAST: &[u8; 96] = b"\0\0\0\0\0\0\0\0\0\x04\x04\0\0\x04\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x08\x0c\x10\x0c\x0c\x14\x0c\x10\x18\x1c\x0c\x0c\x20\x0c\x24\x0c\x2c\x2c\x2c\x2c\x2c\x2c\x2c\x2c\x2c\x2c\x20\x20\x18\x28\x1c\x0c\x0c\x30\x34\x34\x34\x30\x34\x34\x34\x30\x34\x34\x34\x34\x34\x30\x34\x34\x34\x34\x34\x30\x34\x34\x34\x34\x34\x18\x0c\x1c\x0c\x0c";

/// One of sixty-four numbers for the two bytes before.
fn context(mode: usize, last: u8, before: u8) -> usize {
    let signed = |byte: u8| match byte {
        0 => 0,
        1..=15 => 1,
        16..=63 => 2,
        64..=127 => 3,
        128..=191 => 4,
        192..=239 => 5,
        240..=254 => 6,
        255 => 7,
    };
    let of_text = || {
        let first = match last {
            0..96 => LAST[usize::from(last)],
            127 => 0,
            // Small letters are like the capitals, in a row of their own.
            96..127 if last.is_ascii_lowercase() => LAST[usize::from(last - 32)] + 8,
            96..127 => LAST[usize::from(last - 32)],
            _ => (last >> 6 & 1) * 2 + (last & 1),
        };
        let second = match before {
            b'a'..=b'z' => 3,
            b'A'..=b'Z' | b'0'..=b'9' | 224.. => 2,
            33..=126 => 1,
            _ => 0,
        };
        first | second
    };
    usize::from(match mode {
        0 => last & 63,
        1 => last >> 2,
        2 => of_text(),
        _ => signed(last) << 3 | signed(before),
    })
}

const INSERTS: [(usize, u32); 24] = [
    (0, 0),
    (1, 0),
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 1),
    (8, 1),
    (10, 2),
    (14, 2),
    (18, 3),
    (26, 3),
    (34, 4),
    (50, 4),
    (66, 5),
    (98, 5),
    (130, 6),
    (194, 7),
    (322, 8),
    (578, 9),
    (1090, 10),
    (2114, 12),
    (6210, 14),
    (22594, 24),
];
const COPIES: [(usize, u32); 24] = [
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 0),
    (7, 0),
    (8, 0),
    (9, 0),
    (10, 1),
    (12, 1),
    (14, 2),
    (18, 2),
    (22, 3),
    (30, 3),
    (38, 4),
    (54, 4),
    (70, 5),
    (102, 5),
    (134, 6),
    (198, 7),
    (326, 8),
    (582, 9),
    (1094, 10),
    (2118, 24),
];
/// In which third of the two tables the parts of a command lie, for each sixty-four of them behind the first two.
const THIRDS: [(usize, usize); 9] = [(0, 0), (0, 1), (1, 0), (1, 1), (0, 2), (2, 0), (1, 2), (2, 1), (2, 2)];

/// The last distances, the latest first.
type Distances = [usize; 4];

/// Unpacks all, unless that is more than `most` or the bytes are broken.
pub fn unpack(bytes: &[u8], most: usize) -> Option<Vec<u8>> {
    let mut bits = Bits { bytes, at: 0, held: 0, count: 0 };
    let window = if bits.is_set()? {
        match bits.take(3)? {
            0 => match bits.take(3)? {
                0 => 17,
                1 => return None,
                more => 8 + more,
            },
            more => 17 + more,
        }
    } else {
        16
    };
    let window = (1 << window) - 16;
    let mut out = Vec::new();
    let mut distances: Distances = [4, 11, 15, 16];
    loop {
        let is_last = bits.is_set()?;
        if is_last && bits.is_set()? {
            return Some(out);
        }
        let halves = bits.take(2)? as u32;
        if halves == 3 {
            // Bytes that belong to no text.
            if is_last || bits.is_set()? {
                return None;
            }
            let count = bits.take(2)? as u32;
            let length = if count > 0 { bits.take(count * 8)? + 1 } else { 0 };
            bits.copy(length, &mut Vec::new())?;
            continue;
        }
        let length = bits.take((halves + 4) * 4)? + 1;
        let end = out.len().checked_add(length).filter(|&end| end <= most)?;
        if !is_last && bits.is_set()? {
            bits.copy(length, &mut out)?;
        } else {
            part(&mut bits, &mut out, end, window, &mut distances)?;
        }
        if is_last {
            return Some(out);
        }
    }
}

/// One part of the text, with codes of its own.
fn part(bits: &mut Bits, out: &mut Vec<u8>, end: usize, window: usize, distances: &mut Distances) -> Option<()> {
    let (mut literals, mut commands, mut jumps) = (Blocks::read(bits)?, Blocks::read(bits)?, Blocks::read(bits)?);
    let postfix = bits.take(2)? as u32;
    let direct = bits.take(4)? << postfix;
    let modes = (0..literals.types).map(|_| bits.take(2)).collect::<Option<Vec<_>>>()?;
    let (literal_map, literal_count) = map(bits, 64 * literals.types)?;
    let (jump_map, jump_count) = map(bits, 4 * jumps.types)?;
    let mut codes = |count: usize, alphabet: usize| (0..count).map(|_| Codes::read(bits, alphabet)).collect::<Option<Vec<_>>>();
    let literal_codes = codes(literal_count, 256)?;
    let command_codes = codes(commands.types, 704)?;
    let jump_codes = codes(jump_count, 16 + direct + (48 << postfix))?;
    while out.len() < end {
        let own = commands.next(bits)?;
        let command = command_codes[own].next(bits)?;
        let (insert, copy) = THIRDS[(command >> 6).saturating_sub(2)];
        let copy = if command >> 6 == 1 { 1 } else { copy };
        let insert = ranged(bits, &INSERTS, insert * 8 + (command >> 3 & 7))?;
        let copy = ranged(bits, &COPIES, copy * 8 + (command & 7))?;
        if insert > end - out.len() {
            return None;
        }
        for _ in 0..insert {
            let own = literals.next(bits)?;
            let last = |back: usize| out.len().checked_sub(back).map_or(0, |at| out[at]);
            let context = context(modes[own], last(1), last(2));
            let codes = &literal_codes[usize::from(literal_map[own * 64 + context])];
            out.push(codes.next(bits)? as u8);
        }
        if out.len() == end {
            break;
        }
        let code = if command < 128 {
            0
        } else {
            let own = jumps.next(bits)?;
            jump_codes[usize::from(jump_map[own * 4 + copy.min(5) - 2])].next(bits)?
        };
        let distance = distance(bits, code, (postfix, direct), distances)?;
        let reach = window.min(out.len());
        if distance > reach {
            word(distance - reach - 1, copy, out)?;
            if out.len() > end {
                return None;
            }
            continue;
        }
        if code > 0 {
            distances.rotate_right(1);
            distances[0] = distance;
        }
        if copy > end - out.len() {
            return None;
        }
        let from = out.len() - distance;
        for at in from..from + copy {
            out.push(out[at]);
        }
    }
    Some(())
}

fn distance(bits: &mut Bits, code: usize, (postfix, direct): (u32, usize), last: &Distances) -> Option<usize> {
    let near = |known: usize, step: usize| {
        let by = (step >> 1) + 1;
        if step & 1 == 0 { last[known].checked_sub(by).filter(|&distance| distance > 0) } else { Some(last[known] + by) }
    };
    match code {
        0..4 => Some(last[code]),
        4..10 => near(0, code - 4),
        10..16 => near(1, code - 10),
        _ if code < 16 + direct => Some(code - 15),
        _ => {
            let code = code - direct - 16;
            let count = 1 + (code >> (postfix + 1)) as u32;
            let first = ((2 + (code >> postfix & 1)) << count) - 4;
            Some(((first + bits.take(count)?) << postfix) + (code & ((1 << postfix) - 1)) + direct + 1)
        }
    }
}

/// Adds a word that every reader knows, with what is done to it.
fn word(number: usize, length: usize, out: &mut Vec<u8>) -> Option<()> {
    let bits = *WORD_BITS.get(length.checked_sub(4)?)?;
    let Known { words, changes } = known();
    let start: usize = (4..length).zip(WORD_BITS).map(|(length, bits)| length << bits).sum();
    let place = start + (number & ((1 << bits) - 1)) * length;
    let (before, kind, behind) = changes.get(number >> bits)?;
    let word = &words[place..place + length];
    out.extend(before);
    let begin = out.len();
    let kind = usize::from(*kind);
    match kind {
        1..=9 => out.extend(&word[..length.saturating_sub(kind)]),
        12.. => out.extend(word.get(kind - 11..).unwrap_or_default()),
        _ => out.extend(word),
    }
    let mut at = begin;
    while (kind == 10 && at == begin || kind == 11) && at < out.len() {
        at += raise(&mut out[at..]);
    }
    out.extend(behind);
    Some(())
}

/// Makes a letter a capital in the simple way of the standard, and tells how many bytes it has.
fn raise(letter: &mut [u8]) -> usize {
    let (length, place, turn) = match letter[0] {
        b'a'..=b'z' => (1, 0, 32),
        ..192 => return 1,
        192..224 => (2, 1, 32),
        _ => (3, 2, 5),
    };
    if let Some(byte) = letter.get_mut(place) {
        *byte ^= turn;
    }
    length
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_texts_are_unpacked() {
        // As the standard's own program packs them.
        for (packed, text) in [(&[0x06][..], &b""[..]), (&[0x0b, 0x02, 0x80, b'h', b'e', b'l', b'l', b'o', 0x03], b"hello")] {
            assert_eq!(unpack(packed, 100).as_deref(), Some(text));
        }
        assert_eq!(unpack(&[0x0b, 0x02, 0x80, b'h', b'e', b'l', b'l', b'o', 0x03], 4), None);
        assert_eq!(unpack(&[], 4), None);
    }

    #[test]
    fn known_words_are_changed_as_the_standard_says() {
        let told = |number: usize, length: usize| {
            let mut out = Vec::new();
            word(number, length, &mut out).map(|()| String::from_utf8(out).unwrap())
        };
        assert_eq!(told(0, 4).as_deref(), Some("time"));
        assert_eq!(told(1 << 10, 4).as_deref(), Some("time "));
        assert_eq!(told(3 << 10, 4).as_deref(), Some("ime"));
        assert_eq!(told(4 << 10, 4).as_deref(), Some("Time "));
        assert_eq!(told(44 << 10, 4).as_deref(), Some("TIME"));
        assert_eq!(told(121 << 10, 4), None);
        assert_eq!(told(0, 25), None);
        assert_eq!(known().changes.len(), 121);
    }
}
