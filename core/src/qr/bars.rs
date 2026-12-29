//! Bar codes: those of goods, parcels and shelves are read, and a number or a text becomes one.

/// Dark and light in turn, dark first, in modules.
type Runs = Vec<u8>;

/// Digits of goods as light, dark, light, dark. The other two alphabets are the same with dark first, and backwards.
const GOODS: [[u8; 4]; 10] = [
    [3, 2, 1, 1],
    [2, 2, 2, 1],
    [2, 1, 2, 2],
    [1, 4, 1, 1],
    [1, 1, 3, 2],
    [1, 2, 3, 1],
    [1, 1, 1, 4],
    [1, 3, 1, 2],
    [1, 2, 1, 3],
    [3, 1, 1, 2],
];
/// Which of the six digits on the left are backwards, by the digit that stands before them.
const FIRST: [u8; 10] = [0b000000, 0b001011, 0b001101, 0b001110, 0b010011, 0b011001, 0b011100, 0b010101, 0b010110, 0b011010];

/// Code 128, each sign as dark and light in turn, 11 modules wide. The last three begin a code; its end is apart.
const PARCELS: [[u8; 6]; 106] = [
    [2, 1, 2, 2, 2, 2],
    [2, 2, 2, 1, 2, 2],
    [2, 2, 2, 2, 2, 1],
    [1, 2, 1, 2, 2, 3],
    [1, 2, 1, 3, 2, 2],
    [1, 3, 1, 2, 2, 2],
    [1, 2, 2, 2, 1, 3],
    [1, 2, 2, 3, 1, 2],
    [1, 3, 2, 2, 1, 2],
    [2, 2, 1, 2, 1, 3],
    [2, 2, 1, 3, 1, 2],
    [2, 3, 1, 2, 1, 2],
    [1, 1, 2, 2, 3, 2],
    [1, 2, 2, 1, 3, 2],
    [1, 2, 2, 2, 3, 1],
    [1, 1, 3, 2, 2, 2],
    [1, 2, 3, 1, 2, 2],
    [1, 2, 3, 2, 2, 1],
    [2, 2, 3, 2, 1, 1],
    [2, 2, 1, 1, 3, 2],
    [2, 2, 1, 2, 3, 1],
    [2, 1, 3, 2, 1, 2],
    [2, 2, 3, 1, 1, 2],
    [3, 1, 2, 1, 3, 1],
    [3, 1, 1, 2, 2, 2],
    [3, 2, 1, 1, 2, 2],
    [3, 2, 1, 2, 2, 1],
    [3, 1, 2, 2, 1, 2],
    [3, 2, 2, 1, 1, 2],
    [3, 2, 2, 2, 1, 1],
    [2, 1, 2, 1, 2, 3],
    [2, 1, 2, 3, 2, 1],
    [2, 3, 2, 1, 2, 1],
    [1, 1, 1, 3, 2, 3],
    [1, 3, 1, 1, 2, 3],
    [1, 3, 1, 3, 2, 1],
    [1, 1, 2, 3, 1, 3],
    [1, 3, 2, 1, 1, 3],
    [1, 3, 2, 3, 1, 1],
    [2, 1, 1, 3, 1, 3],
    [2, 3, 1, 1, 1, 3],
    [2, 3, 1, 3, 1, 1],
    [1, 1, 2, 1, 3, 3],
    [1, 1, 2, 3, 3, 1],
    [1, 3, 2, 1, 3, 1],
    [1, 1, 3, 1, 2, 3],
    [1, 1, 3, 3, 2, 1],
    [1, 3, 3, 1, 2, 1],
    [3, 1, 3, 1, 2, 1],
    [2, 1, 1, 3, 3, 1],
    [2, 3, 1, 1, 3, 1],
    [2, 1, 3, 1, 1, 3],
    [2, 1, 3, 3, 1, 1],
    [2, 1, 3, 1, 3, 1],
    [3, 1, 1, 1, 2, 3],
    [3, 1, 1, 3, 2, 1],
    [3, 3, 1, 1, 2, 1],
    [3, 1, 2, 1, 1, 3],
    [3, 1, 2, 3, 1, 1],
    [3, 3, 2, 1, 1, 1],
    [3, 1, 4, 1, 1, 1],
    [2, 2, 1, 4, 1, 1],
    [4, 3, 1, 1, 1, 1],
    [1, 1, 1, 2, 2, 4],
    [1, 1, 1, 4, 2, 2],
    [1, 2, 1, 1, 2, 4],
    [1, 2, 1, 4, 2, 1],
    [1, 4, 1, 1, 2, 2],
    [1, 4, 1, 2, 2, 1],
    [1, 1, 2, 2, 1, 4],
    [1, 1, 2, 4, 1, 2],
    [1, 2, 2, 1, 1, 4],
    [1, 2, 2, 4, 1, 1],
    [1, 4, 2, 1, 1, 2],
    [1, 4, 2, 2, 1, 1],
    [2, 4, 1, 2, 1, 1],
    [2, 2, 1, 1, 1, 4],
    [4, 1, 3, 1, 1, 1],
    [2, 4, 1, 1, 1, 2],
    [1, 3, 4, 1, 1, 1],
    [1, 1, 1, 2, 4, 2],
    [1, 2, 1, 1, 4, 2],
    [1, 2, 1, 2, 4, 1],
    [1, 1, 4, 2, 1, 2],
    [1, 2, 4, 1, 1, 2],
    [1, 2, 4, 2, 1, 1],
    [4, 1, 1, 2, 1, 2],
    [4, 2, 1, 1, 1, 2],
    [4, 2, 1, 2, 1, 1],
    [2, 1, 2, 1, 4, 1],
    [2, 1, 4, 1, 2, 1],
    [4, 1, 2, 1, 2, 1],
    [1, 1, 1, 1, 4, 3],
    [1, 1, 1, 3, 4, 1],
    [1, 3, 1, 1, 4, 1],
    [1, 1, 4, 1, 1, 3],
    [1, 1, 4, 3, 1, 1],
    [4, 1, 1, 1, 1, 3],
    [4, 1, 1, 3, 1, 1],
    [1, 1, 3, 1, 4, 1],
    [1, 1, 4, 1, 3, 1],
    [3, 1, 1, 1, 4, 1],
    [4, 1, 1, 1, 3, 1],
    [2, 1, 1, 4, 1, 2],
    [2, 1, 1, 2, 1, 4],
    [2, 1, 1, 2, 3, 2],
];
const PARCELS_END: [u8; 7] = [2, 3, 3, 1, 1, 1, 2];
const TO_C: usize = 99;
const TO_B: usize = 100;
const TO_A: usize = 101;
const GROUPS: usize = 102;
const BEGIN_A: usize = 103;
const BEGIN_B: usize = 104;
const BEGIN_C: usize = 105;

/// Code 39: nine bars and gaps, the wide ones marked.
const SHELVES: &[u8; 44] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ-. $/+%*";
const WIDE_OF_SHELVES: [u16; 44] = [
    0x034, 0x121, 0x061, 0x160, 0x031, 0x130, 0x070, 0x025, 0x124, 0x064, 0x109, 0x049, 0x148, 0x019, 0x118, 0x058, 0x00D, 0x10C,
    0x04C, 0x01C, 0x103, 0x043, 0x142, 0x013, 0x112, 0x052, 0x007, 0x106, 0x046, 0x016, 0x181, 0x0C1, 0x1C0, 0x091, 0x190, 0x0D0,
    0x085, 0x184, 0x0C4, 0x0A8, 0x0A2, 0x08A, 0x02A, 0x094,
];
/// Digits on boxes: two of five are wide.
const BOXES: [u8; 10] = [0b00110, 0b10001, 0b01001, 0b11000, 0b00101, 0b10100, 0b01100, 0b00011, 0b10010, 0b01010];

/// The digit that makes a number of goods whole.
fn last_digit(digits: &[u8]) -> u8 {
    let sum: u32 = digits.iter().rev().enumerate().map(|(at, &digit)| u32::from(digit) * if at % 2 == 0 { 3 } else { 1 }).sum();
    ((10 - sum % 10) % 10) as u8
}

fn is_whole(digits: &[u8]) -> bool {
    digits.split_last().is_some_and(|(last, rest)| last_digit(rest) == *last)
}

/// A code ready to be drawn.
pub struct Bars {
    pub runs: Runs,
    /// What people read below it.
    pub text: String,
    pub guards: Guards,
}

/// Which bars go down between the digits below.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Guards {
    None,
    /// Of eight digits.
    Short,
    /// Of thirteen.
    Long,
    /// Of twelve.
    America,
}

/// The bar code that fits a text: that of goods for their numbers, else Code 128. None where neither can hold it.
pub fn of(text: &str) -> Option<Bars> {
    /// Longer ones no scanner takes in at once.
    const LONGEST: usize = 80;
    let text = text.trim();
    let goods = digits(text).filter(|digits| matches!(digits.len(), 8 | 12 | 13) && is_whole(digits));
    if let Some(digits) = goods {
        let (runs, guards) = match digits.len() {
            8 => (short_goods(&digits), Guards::Short),
            12 => (long_goods(&[&[0], &digits[..]].concat()), Guards::America),
            _ => (long_goods(&digits), Guards::Long),
        };
        return Some(Bars { runs, guards, text: digits.iter().map(|digit| char::from(b'0' + digit)).collect() });
    }
    let is_plain = !text.is_empty() && text.len() <= LONGEST && text.bytes().all(|sign| (0x20..0x7F).contains(&sign));
    is_plain.then(|| Bars { runs: parcel(text.as_bytes()), text: text.to_owned(), guards: Guards::None })
}

/// The digits of a number, however they are parted.
fn digits(text: &str) -> Option<Vec<u8>> {
    let signs = text.trim().chars().filter(|sign| !matches!(sign, ' ' | '-'));
    signs.map(|sign| sign.to_digit(10).map(|digit| digit as u8)).collect()
}

/// Whether it is as long as a number of goods, and its last digit says that it is none.
pub fn is_mistyped(text: &str) -> bool {
    digits(text).is_some_and(|digits| matches!(digits.len(), 12 | 13) && !is_whole(&digits))
}

fn long_goods(digits: &[u8]) -> Runs {
    let mut runs = vec![1, 1, 1];
    let first = FIRST[usize::from(digits[0])];
    for (at, &digit) in digits[1..7].iter().enumerate() {
        let mut widths = GOODS[usize::from(digit)];
        if first >> (5 - at) & 1 == 1 {
            widths.reverse();
        }
        runs.extend(widths);
    }
    runs.extend([1; 5]);
    digits[7..].iter().for_each(|&digit| runs.extend(GOODS[usize::from(digit)]));
    runs.extend([1; 3]);
    runs
}

fn short_goods(digits: &[u8]) -> Runs {
    let mut runs = vec![1, 1, 1];
    digits[..4].iter().for_each(|&digit| runs.extend(GOODS[usize::from(digit)]));
    runs.extend([1; 5]);
    digits[4..].iter().for_each(|&digit| runs.extend(GOODS[usize::from(digit)]));
    runs.extend([1; 3]);
    runs
}

/// The shortest code: digits go in pairs where enough of them follow each other.
fn parcel(text: &[u8]) -> Runs {
    let digits = |at: usize| text[at..].iter().take_while(|sign| sign.is_ascii_digit()).count();
    let mut signs = Vec::new();
    let mut in_pairs = false;
    let mut at = 0;
    while at < text.len() {
        let count = digits(at);
        let is_end = at + count == text.len();
        // Changing over takes a sign itself, twice when letters follow.
        let is_worth = count >= 6 || count >= 4 && (at == 0 || is_end) || count == 2 && text.len() == 2;
        if in_pairs && count < 2 || !in_pairs && is_worth && count % 2 == 0 {
            in_pairs = !in_pairs;
            signs.push(match (signs.is_empty(), in_pairs) {
                (true, true) => BEGIN_C,
                (false, true) => TO_C,
                (_, false) => TO_B,
            });
        } else if signs.is_empty() {
            signs.push(BEGIN_B);
        }
        if in_pairs {
            signs.push(usize::from(text[at] - b'0') * 10 + usize::from(text[at + 1] - b'0'));
            at += 2;
        } else {
            signs.push(usize::from(text[at] - 0x20));
            at += 1;
        }
    }
    let sum: usize = signs[0] + signs.iter().enumerate().map(|(at, sign)| at * sign).sum::<usize>();
    signs.push(sum % 103);
    let mut runs: Runs = signs.into_iter().flat_map(|sign| PARCELS[sign]).collect();
    runs.extend(PARCELS_END);
    runs
}

/// What a line across a code says, from the widths of its dark and light runs, dark first. The line can begin and end anywhere.
/// Reads one way only; the caller turns the line around.
pub fn read(runs: &[f64]) -> Vec<String> {
    let mut found = Vec::new();
    let mut at = 0;
    while at + 7 < runs.len() {
        let line = &runs[at..];
        // Light before the code, or the edge of the picture.
        let before = if at == 0 { f64::MAX } else { runs[at - 1] };
        let read = [goods, parcels, shelves, boxes].into_iter().find_map(|read| read(line, before));
        match read {
            Some((text, taken)) => {
                found.push(text);
                at += taken + taken % 2;
            }
            None => at += 2,
        }
    }
    found
}

type Read = Option<(String, usize)>;

/// How much wider the dark runs are than they should be, in modules: ink spreads, and light does so in a photo.
fn spread(dark: &[f64], light: &[f64]) -> f64 {
    let mean = |runs: &[f64]| runs.iter().sum::<f64>() / runs.len() as f64;
    (mean(dark) - mean(light)) / 2.0
}

/// The digit whose widths are nearest, and how far they are off. `is_dark` tells what the first run is.
fn digit(runs: &[f64], module: f64, spread: f64, is_dark: bool) -> Option<(u8, bool)> {
    const MOST: f64 = 0.45;
    let widths: [f64; 4] = std::array::from_fn(|at| runs[at] / module + if (at % 2 == 0) == is_dark { -spread } else { spread });
    let off = |wanted: [u8; 4]| widths.iter().zip(wanted).map(|(width, wanted)| (width - f64::from(wanted)).powi(2)).sum::<f64>();
    let all = GOODS.iter().enumerate().flat_map(|(digit, widths)| {
        let mut back = *widths;
        back.reverse();
        [(digit as u8, false, off(*widths)), (digit as u8, true, off(back))]
    });
    let mut all: Vec<_> = all.collect();
    all.sort_by(|one, other| one.2.total_cmp(&other.2));
    let is_clear = all[0].2 < MOST && all[0].2 * 1.8 < all[1].2;
    is_clear.then_some((all[0].0, all[0].1))
}

/// EAN-13, EAN-8, UPC-A and UPC-E.
fn goods(runs: &[f64], before: f64) -> Read {
    long(runs, before).or_else(|| short(runs, before)).or_else(|| shortest(runs, before))
}

/// Whether what should be one module wide each is about that, and light enough stands around the code.
fn has_edges(runs: &[f64], guards: &[usize], module: f64, before: f64, length: usize) -> bool {
    const ROOM: f64 = 4.0;
    let after = runs.get(length).copied().unwrap_or(f64::MAX);
    guards.iter().all(|&at| (0.35..1.9).contains(&(runs[at] / module))) && before > ROOM * module && after > ROOM * module
}

fn spread_of(runs: &[f64], guards: &[usize], module: f64) -> f64 {
    let of = |rest: usize| guards.iter().filter(|&&at| at % 2 == rest).map(|&at| runs[at] / module).collect::<Vec<_>>();
    spread(&of(0), &of(1))
}

fn long(runs: &[f64], before: f64) -> Read {
    const LENGTH: usize = 59;
    const GUARDS: [usize; 11] = [0, 1, 2, 27, 28, 29, 30, 31, 56, 57, 58];
    let code = runs.get(..LENGTH)?;
    let module = code.iter().sum::<f64>() / 95.0;
    if !has_edges(runs, &GUARDS, module, before, LENGTH) {
        return None;
    }
    let spread = spread_of(code, &GUARDS, module);
    let mut digits = vec![0];
    let mut first = 0;
    for at in 0..6 {
        let (one, is_back) = digit(&code[3 + at * 4..], module, spread, false)?;
        digits.push(one);
        first = first << 1 | u8::from(is_back);
    }
    digits[0] = FIRST.iter().position(|&known| known == first)? as u8;
    for at in 0..6 {
        let (one, is_back) = digit(&code[32 + at * 4..], module, spread, true)?;
        if is_back {
            return None;
        }
        digits.push(one);
    }
    // The twelve digits that America prints begin with a zero here.
    let from = usize::from(digits[0] == 0);
    is_whole(&digits).then(|| (told(&digits[from..]), LENGTH))
}

fn short(runs: &[f64], before: f64) -> Read {
    const LENGTH: usize = 43;
    const GUARDS: [usize; 11] = [0, 1, 2, 19, 20, 21, 22, 23, 40, 41, 42];
    let code = runs.get(..LENGTH)?;
    let module = code.iter().sum::<f64>() / 67.0;
    if !has_edges(runs, &GUARDS, module, before, LENGTH) {
        return None;
    }
    let spread = spread_of(code, &GUARDS, module);
    let mut digits = Vec::new();
    for at in 0..8 {
        let (from, is_dark) = if at < 4 { (3 + at * 4, false) } else { (24 + (at - 4) * 4, true) };
        let (one, is_back) = digit(&code[from..], module, spread, is_dark)?;
        if is_back {
            return None;
        }
        digits.push(one);
    }
    is_whole(&digits).then(|| (told(&digits), LENGTH))
}

/// UPC-E: which digits are backwards tells the last digit. It is told as the long number that it stands for.
fn shortest(runs: &[f64], before: f64) -> Read {
    const LENGTH: usize = 33;
    const GUARDS: [usize; 9] = [0, 1, 2, 27, 28, 29, 30, 31, 32];
    /// Of a number that begins with 0. With 1 it is the other way around.
    const LAST: [u8; 10] = [0b111000, 0b110100, 0b110010, 0b110001, 0b101100, 0b100110, 0b100011, 0b101010, 0b101001, 0b100101];
    let code = runs.get(..LENGTH)?;
    let module = code.iter().sum::<f64>() / 51.0;
    if !has_edges(runs, &GUARDS, module, before, LENGTH) {
        return None;
    }
    let spread = spread_of(code, &GUARDS, module);
    let (mut six, mut ways) = (Vec::new(), 0);
    for at in 0..6 {
        let (one, is_back) = digit(&code[3 + at * 4..], module, spread, false)?;
        six.push(one);
        ways = ways << 1 | u8::from(is_back);
    }
    let find = |ways: u8| LAST.iter().position(|&known| known == ways);
    let (begin, last) = find(ways).map(|last| (0, last)).or_else(|| find(ways ^ 0b111111).map(|last| (1, last)))?;
    let [a, b, c, d, e, f] = six[..] else { return None };
    let mut digits = match f {
        0..=2 => vec![begin, a, b, f, 0, 0, 0, 0, c, d, e],
        3 => vec![begin, a, b, c, 0, 0, 0, 0, 0, d, e],
        4 => vec![begin, a, b, c, d, 0, 0, 0, 0, 0, e],
        _ => vec![begin, a, b, c, d, e, 0, 0, 0, 0, f],
    };
    digits.push(last as u8);
    is_whole(&digits).then(|| (told(&digits), LENGTH))
}

fn told(digits: &[u8]) -> String {
    digits.iter().map(|digit| char::from(b'0' + digit)).collect()
}

/// The sign of Code 128 whose widths are nearest, whatever the ink did.
fn sign(runs: &[f64]) -> Option<usize> {
    const MOST: f64 = 0.55;
    let module = runs.get(..6)?.iter().sum::<f64>() / 11.0;
    let widths: [f64; 6] = std::array::from_fn(|at| runs[at] / module);
    let off = |wanted: &[u8; 6]| {
        let left: [f64; 6] = std::array::from_fn(|at| widths[at] - f64::from(wanted[at]));
        let spread = left.iter().enumerate().map(|(at, left)| if at % 2 == 0 { *left } else { -left }).sum::<f64>() / 6.0;
        let spread = spread.clamp(-0.6, 0.6);
        left.iter().enumerate().map(|(at, left)| (if at % 2 == 0 { left - spread } else { left + spread }).powi(2)).sum::<f64>()
            + spread * spread * 0.2
    };
    let (mut best, mut next) = ((f64::MAX, 0), f64::MAX);
    for (at, wanted) in PARCELS.iter().enumerate() {
        let off = off(wanted);
        if off < best.0 {
            (next, best) = (best.0, (off, at));
        } else {
            next = next.min(off);
        }
    }
    (best.0 < MOST && best.0 * 1.3 < next).then_some(best.1)
}

fn parcels(runs: &[f64], before: f64) -> Read {
    const ROOM: f64 = 4.0;
    let begin = sign(runs).filter(|&sign| sign >= BEGIN_A)?;
    let module = runs[..6].iter().sum::<f64>() / 11.0;
    if before < ROOM * module {
        return None;
    }
    let mut signs = vec![begin];
    let mut at = 6;
    loop {
        let rest = runs.get(at..).filter(|rest| rest.len() >= 7)?;
        let width = rest[..7].iter().sum::<f64>();
        let is_end = (width / module - 13.0).abs() < 1.5
            && rest[..7].iter().zip(PARCELS_END).all(|(run, wanted)| (run * 13.0 / width - f64::from(wanted)).abs() < 0.8);
        if is_end && rest.get(7).is_none_or(|&after| after > ROOM * module) {
            break;
        }
        // Each sign is as wide as the others.
        if (rest[..6].iter().sum::<f64>() / module - 11.0).abs() > 2.2 {
            return None;
        }
        signs.push(sign(rest).filter(|&sign| sign < BEGIN_A)?);
        at += 6;
    }
    let sum = signs.pop().filter(|_| !signs.is_empty())?;
    let own: usize = begin + signs.iter().enumerate().map(|(at, sign)| at * sign).sum::<usize>();
    if own % 103 != sum || signs.len() < 2 {
        return None;
    }
    Some((spelled(&signs)?, at + 7))
}

/// What the signs of Code 128 say.
fn spelled(signs: &[usize]) -> Option<String> {
    const SHIFT: usize = 98;
    let mut out = String::new();
    let mut set = signs[0];
    let mut once = None;
    for (at, &sign) in signs.iter().enumerate().skip(1) {
        let here = once.take().unwrap_or(set);
        match (here, sign) {
            // The first one says that groups of a parcel service follow; between them it parts the ones without a length.
            (_, GROUPS) if at > 1 => out.push('\u{1D}'),
            (_, GROUPS) => {}
            (BEGIN_C, 0..=99) => out += &format!("{sign:02}"),
            (BEGIN_C, TO_B) => set = BEGIN_B,
            (BEGIN_C, TO_A) => set = BEGIN_A,
            (_, TO_C) => set = BEGIN_C,
            (BEGIN_A, TO_B) => set = BEGIN_B,
            (BEGIN_B, TO_A) => set = BEGIN_A,
            (_, SHIFT) => once = Some(if here == BEGIN_A { BEGIN_B } else { BEGIN_A }),
            (BEGIN_A, 64..=95) => out.push(char::from(sign as u8 - 64)),
            (_, 0..=95) => out.push(char::from(sign as u8 + 0x20)),
            // Signs for the reader itself.
            _ => {}
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Which of the runs are wide, the first one in the highest place. None when they cannot be told apart.
fn wide(runs: impl Iterator<Item = f64>, count: usize) -> Option<u16> {
    let runs: Vec<f64> = runs.collect();
    let mut sorted = runs.clone();
    sorted.sort_by(f64::total_cmp);
    let narrow = sorted.len() - count;
    let (narrowest, widest) = (sorted[0], sorted[sorted.len() - 1]);
    let is_clear =
        sorted[narrow] > sorted[narrow - 1] * 1.35 && sorted[narrow - 1] < narrowest * 2.2 && widest < sorted[narrow] * 1.8;
    let least = (sorted[narrow] + sorted[narrow - 1]) / 2.0;
    is_clear.then(|| runs.iter().fold(0, |all, &run| all << 1 | u16::from(run > least)))
}

fn shelves(runs: &[f64], before: f64) -> Read {
    let sign = |runs: &[f64]| {
        let wide = wide(runs.get(..9)?.iter().copied(), 3)?;
        WIDE_OF_SHELVES.iter().position(|&known| known == wide).map(|at| SHELVES[at])
    };
    let width = |runs: &[f64]| runs[..9].iter().sum::<f64>();
    let first = sign(runs).filter(|&sign| sign == b'*')?;
    debug_assert_eq!(first, b'*');
    let whole = width(runs);
    if before < whole / 4.0 {
        return None;
    }
    let mut out = String::new();
    let mut at = 10;
    loop {
        let rest = runs.get(at..).filter(|rest| rest.len() >= 9)?;
        // Each is as wide as the others, and little light parts them.
        if (width(rest) / whole - 1.0).abs() > 0.25 || runs[at - 1] > whole / 3.0 {
            return None;
        }
        match sign(rest)? {
            b'*' => break,
            sign => out.push(char::from(sign)),
        }
        at += 10;
    }
    let is_alone = runs.get(at + 9).is_none_or(|&after| after > whole / 4.0);
    // It has no sum that proves it, so a short one can be anything.
    (is_alone && out.len() >= 3).then_some((out, at + 9))
}

fn boxes(runs: &[f64], before: f64) -> Read {
    const LEAST: usize = 6;
    let begin = runs.get(..4)?;
    let narrow = begin.iter().sum::<f64>() / 4.0;
    if begin.iter().any(|run| !(0.5..1.6).contains(&(run / narrow))) || before < narrow * 6.0 {
        return None;
    }
    let mut digits = Vec::new();
    let mut at = 4;
    while let Some(pair) = runs.get(at..at + 10) {
        // Only this many narrow and wide ones are in two digits.
        if !(10.0..26.0).contains(&(pair.iter().sum::<f64>() / narrow)) {
            break;
        }
        let of = |rest: usize| {
            let wide = wide(pair.iter().skip(rest).step_by(2).copied(), 2)?;
            BOXES.iter().position(|&known| u16::from(known) == wide)
        };
        let (Some(one), Some(other)) = (of(0), of(1)) else { break };
        digits.extend([one as u8, other as u8]);
        at += 10;
    }
    let end = runs.get(at..at + 3)?;
    let is_end = end[0] > narrow * 1.5 && end[1] < narrow * 1.6 && end[2] < narrow * 1.6;
    let is_alone = runs.get(at + 3).is_none_or(|&after| after > narrow * 6.0);
    // Boxes of goods have fourteen digits and a sum. Others have to be long enough to be no chance.
    let is_right = digits.len() >= LEAST && (digits.len() != 14 || is_whole(&digits));
    (is_end && is_alone && is_right).then(|| (told(&digits), at + 3))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_back(runs: &[u8], spread: f64) -> Vec<String> {
        let wide = |(at, run): (usize, &u8)| f64::from(*run) * 3.0 + if at % 2 == 0 { spread } else { -spread };
        read(&runs.iter().enumerate().map(wide).collect::<Vec<_>>())
    }

    #[test]
    fn what_is_drawn_is_read_even_with_thick_ink() {
        for text in
            ["4006381333931", "96385074", "036000291452", "Converthing 1234567 abc", "12345678901", "AB-12", "00", "a1", "{|}~ !"]
        {
            let bars = of(text).unwrap();
            for spread in [-0.8, 0.0, 0.9] {
                assert_eq!(read_back(&bars.runs, spread), [text], "{spread}");
            }
        }
        assert_eq!(of("4006381333932").unwrap().runs.len() % 6, 1, "a wrong last digit is no number of goods");
        assert_eq!(["4006381333932", "4006381333931", "400638133393", "parcel 12"].map(is_mistyped), [true, false, true, false]);
        assert!(of("ğ").is_none() && of("").is_none() && of(&"a".repeat(81)).is_none());
    }

    #[test]
    fn pairs_of_digits_make_a_code_short() {
        // A begin, seven pairs, a sum and an end.
        assert_eq!(parcel(b"12345678901234").len(), 9 * 6 + 7);
        assert_eq!(parcel(b"AB12345678").len(), (1 + 2 + 1 + 4 + 1) * 6 + 7);
        assert_eq!(parcel(b"A1B2").len(), (1 + 4 + 1) * 6 + 7);
    }

    #[test]
    fn other_codes_are_read() {
        let shelf: Vec<u8> = b"*PART-42*"
            .iter()
            .flat_map(|sign| {
                let wide = WIDE_OF_SHELVES[SHELVES.iter().position(|known| known == sign).unwrap()];
                (0..9).map(move |at| if wide >> (8 - at) & 1 == 1 { 3 } else { 1 }).chain([1])
            })
            .collect();
        assert_eq!(read_back(&shelf[..shelf.len() - 1], 0.4), ["PART-42"]);
        let digits = [1, 5, 4, 0, 0, 1, 4, 1, 2, 8, 8, 7, 6, 3];
        let mut runs = vec![1, 1, 1, 1];
        for pair in digits.chunks(2) {
            let bits = |digit: usize, at: usize| if BOXES[digit] >> (4 - at) & 1 == 1 { 3 } else { 1 };
            (0..5).for_each(|at| runs.extend([bits(pair[0], at), bits(pair[1], at)]));
        }
        runs.extend([3, 1, 1]);
        assert_eq!(read_back(&runs, 0.3), ["15400141288763"]);
        // 0 123456 5, which stands for 012345000065.
        let mut runs = vec![1, 1, 1];
        for (digit, is_back) in [(1, true), (2, false), (3, false), (4, true), (5, true), (6, false)] {
            let mut widths = GOODS[digit];
            if is_back {
                widths.reverse();
            }
            runs.extend(widths);
        }
        runs.extend([1; 6]);
        assert_eq!(read_back(&runs, 0.0), ["012345000065"]);
    }

    #[test]
    fn stripes_say_nothing() {
        assert!(read(&[3.0; 200]).is_empty());
        let runs: Vec<f64> = (0..4000_u32).map(|at| f64::from(at.wrapping_mul(2_654_435_761) >> 29) + 1.0).collect();
        assert!(read(&runs).is_empty(), "{:?}", read(&runs));
    }
}
