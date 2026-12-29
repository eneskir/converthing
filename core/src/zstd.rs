//! Zstandard, written from RFC 8878. Reads what is packed that way; the checksums at the ends of frames are passed over.

use crate::error::{Error, Result, damaged};

const FRAME: u32 = 0xFD2F_B528;
/// The last four bits of a frame that holds no data can be anything.
const NO_DATA: u32 = 0x184D_2A50;
/// More than the standard lets one block unpack to.
const MOST_IN_A_BLOCK: usize = 128 << 10;

/// Unpacks all frames, to no more than `most` bytes. Also says whether the data break off or are damaged from some point on.
pub fn unpack(data: &[u8], most: usize) -> Result<(Vec<u8>, bool)> {
    let (mut out, mut rest) = (Vec::new(), data);
    let mut frames = 0;
    while let Some((mark, after)) = number(rest, 4).map(|mark| (mark as u32, &rest[4..])) {
        if mark & !0xF == NO_DATA {
            let length = number(after, 4).unwrap_or(0) as usize;
            rest = after.get(4 + length..).unwrap_or_default();
            continue;
        }
        if mark != FRAME {
            break;
        }
        frames += 1;
        match frame(after, &mut out, most) {
            Ok(length) => rest = &after[length..],
            Err(Fault::TooLarge) => return Err(Error::Unsupported(format!("data that unpack to more than {} MB", most >> 20))),
            Err(Fault::Damaged) if out.is_empty() => return damaged("packed data cannot be read"),
            Err(Fault::Damaged) => return Ok((out, true)),
        }
    }
    if frames == 0 { damaged("these are no packed data") } else { Ok((out, false)) }
}

enum Fault {
    Damaged,
    TooLarge,
}

type Step<T> = std::result::Result<T, Fault>;

fn sound<T>(found: Option<T>) -> Step<T> {
    found.ok_or(Fault::Damaged)
}

/// The number in the first bytes, the lowest first.
fn number(data: &[u8], bytes: usize) -> Option<u64> {
    Some(data.get(..bytes)?.iter().rev().fold(0, |number, byte| number << 8 | u64::from(*byte)))
}

/// Adds what one frame holds, and says how long the frame is.
fn frame(data: &[u8], out: &mut Vec<u8>, most: usize) -> Step<usize> {
    let told = *sound(data.first())?;
    let is_single = told & 0x20 != 0;
    let has_sum = told & 4 != 0;
    let size_of_size = match told >> 6 {
        0 => usize::from(is_single),
        power => 1 << power,
    };
    let size_of_dictionary = [0, 1, 2, 4][usize::from(told & 3)];
    let mut at = 1 + usize::from(!is_single);
    if sound(data.get(at..).and_then(|rest| number(rest, size_of_dictionary)))? != 0 {
        return Err(Fault::Damaged);
    }
    at += size_of_dictionary + size_of_size;
    let begin = out.len();
    let mut memory = Memory::default();
    loop {
        let head = sound(data.get(at..).and_then(|rest| number(rest, 3)))? as usize;
        at += 3;
        let (is_last, kind, size) = (head & 1 == 1, head >> 1 & 3, head >> 3);
        let length = if kind == 1 { 1 } else { size };
        let block = data.get(at..at + length);
        if out.len() + if kind == 2 { 0 } else { size } > most {
            return Err(Fault::TooLarge);
        }
        match (kind, block) {
            // What is there of a plain piece that breaks off is good.
            (0, None) => {
                out.extend(data.get(at..).unwrap_or_default());
                return Err(Fault::Damaged);
            }
            (0, Some(block)) => out.extend(block),
            (1, Some(block)) => out.resize(out.len() + size, block[0]),
            (2, Some(block)) => memory.unpack(block, begin, out)?,
            _ => return Err(Fault::Damaged),
        }
        if out.len() > most {
            return Err(Fault::TooLarge);
        }
        at += length;
        if is_last {
            break;
        }
    }
    let end = at + if has_sum { 4 } else { 0 };
    Ok(end.min(data.len()))
}

/// What a block may take over from the blocks before it.
struct Memory {
    letters: Option<Letters>,
    lengths: Option<States>,
    distances: Option<States>,
    copies: Option<States>,
    /// The last three distances, the newest first.
    recent: [usize; 3],
}

impl Default for Memory {
    fn default() -> Self {
        Self { letters: None, lengths: None, distances: None, copies: None, recent: [1, 4, 8] }
    }
}

/// How often each code comes when the block does not tell: of literals, distances and copies.
const USUAL_LENGTHS: (u32, [i16; 36]) =
    (6, [4, 3, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 3, 2, 1, 1, 1, 1, 1, -1, -1, -1, -1]);
const USUAL_DISTANCES: (u32, [i16; 29]) =
    (5, [1, 1, 1, 1, 1, 1, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1]);
const USUAL_COPIES: (u32, [i16; 53]) = (
    6,
    [
        1, 4, 3, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
        1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1, -1, -1,
    ],
);
/// What codes for lengths stand for, each with how many bits are to be added to it: the first are the length alone, and each
/// of the others begins where the one before it ends.
const fn lengths<const COUNT: usize, const MORE: usize>(bits: [u32; MORE]) -> [(usize, u32); COUNT] {
    let mut all = [(0, 0); COUNT];
    let mut code = 1;
    while code < COUNT {
        let (before, own) = all[code - 1];
        let more = COUNT - MORE;
        all[code] = (before + (1 << own), if code < more { 0 } else { bits[code - more] });
        code += 1;
    }
    all
}

const LENGTHS: [(usize, u32); 36] = lengths([1, 1, 1, 1, 2, 2, 3, 3, 4, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]);
const COPIES: [(usize, u32); 53] = lengths([1, 1, 1, 1, 2, 2, 3, 3, 4, 4, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]);

impl Memory {
    fn unpack(&mut self, block: &[u8], begin: usize, out: &mut Vec<u8>) -> Step<()> {
        let (literals, rest) = sound(self.literals(block))?;
        let mut literals = &literals[..];
        let start = out.len();
        let (count, size) = match (rest.first(), rest.get(1), rest.get(2)) {
            (Some(&few @ 0..128), ..) => (usize::from(few), 1),
            (Some(&many @ 128..255), Some(&low), _) => (((usize::from(many) - 128) << 8) + usize::from(low), 2),
            (Some(255), Some(&low), Some(&high)) => (usize::from(low) + (usize::from(high) << 8) + 0x7F00, 3),
            _ => return Err(Fault::Damaged),
        };
        if count == 0 {
            out.extend(literals);
            return Ok(());
        }
        let modes = *sound(rest.get(size))?;
        let mut rest = &rest[size + 1..];
        let usual = |(accuracy, shares): (u32, &[i16])| States::of(accuracy, shares);
        renew(&mut self.lengths, modes >> 6, &mut rest, 9, 35, || usual((USUAL_LENGTHS.0, &USUAL_LENGTHS.1)))?;
        renew(&mut self.distances, modes >> 4 & 3, &mut rest, 8, 31, || usual((USUAL_DISTANCES.0, &USUAL_DISTANCES.1)))?;
        renew(&mut self.copies, modes >> 2 & 3, &mut rest, 9, 52, || usual((USUAL_COPIES.0, &USUAL_COPIES.1)))?;
        let (Some(lengths), Some(distances), Some(copies)) = (&self.lengths, &self.distances, &self.copies) else {
            return Err(Fault::Damaged);
        };
        let mut bits = sound(Backward::new(rest))?;
        let mut length = bits.read(lengths.accuracy) as usize;
        let mut distance = bits.read(distances.accuracy) as usize;
        let mut copy = bits.read(copies.accuracy) as usize;
        for left in (0..count).rev() {
            let (of_length, of_distance, of_copy) = (lengths.rows[length], distances.rows[distance], copies.rows[copy]);
            let far = (1 << of_distance.code) + bits.read(u32::from(of_distance.code)) as usize;
            let (base, more) = COPIES[usize::from(of_copy.code)];
            let copied = 3 + base + bits.read(more) as usize;
            let (base, more) = LENGTHS[usize::from(of_length.code)];
            let plain = base + bits.read(more) as usize;
            if left > 0 {
                length = usize::from(of_length.next) + bits.read(u32::from(of_length.bits)) as usize;
                copy = usize::from(of_copy.next) + bits.read(u32::from(of_copy.bits)) as usize;
                distance = usize::from(of_distance.next) + bits.read(u32::from(of_distance.bits)) as usize;
            }
            let back = sound(distance_of(&mut self.recent, far, plain == 0))?;
            let (now, later) = sound(literals.split_at_checked(plain))?;
            literals = later;
            out.extend(now);
            let from = sound(out.len().checked_sub(back).filter(|from| *from >= begin && back > 0))?;
            if bits.left < 0 || out.len() - start + copied > MOST_IN_A_BLOCK {
                return Err(Fault::Damaged);
            }
            if back >= copied {
                out.extend_from_within(from..from + copied);
            } else {
                (from..from + copied).for_each(|at| out.push(out[at]));
            }
        }
        if bits.left != 0 || out.len() - start + literals.len() > MOST_IN_A_BLOCK {
            return Err(Fault::Damaged);
        }
        out.extend(literals);
        Ok(())
    }

    /// The bytes that are no copies of others, and what follows them in the block.
    fn literals<'a>(&mut self, block: &'a [u8]) -> Option<(Vec<u8>, &'a [u8])> {
        let head = *block.first()?;
        let (kind, form) = (head & 3, head >> 2 & 3);
        if kind < 2 {
            let (bytes, shift) = [(1, 3), (2, 4), (1, 3), (3, 4)][usize::from(form)];
            let size = (number(block, bytes)? >> shift) as usize;
            let rest = &block[bytes..];
            return Some(match kind {
                0 => (rest.get(..size)?.to_vec(), &rest[size..]),
                _ if size <= MOST_IN_A_BLOCK => (vec![*rest.first()?; size], &rest[1..]),
                _ => return None,
            });
        }
        let (bytes, width) = [(3, 10), (3, 10), (4, 14), (5, 18)][usize::from(form)];
        let told = number(block, bytes)? >> 4;
        let size = (told & ((1 << width) - 1)) as usize;
        let packed = (told >> width) as usize;
        let mut inside = block.get(bytes..bytes.checked_add(packed)?)?;
        let rest = &block[bytes + packed..];
        if size > MOST_IN_A_BLOCK {
            return None;
        }
        if kind == 2 {
            let (letters, length) = Letters::read(inside)?;
            self.letters = Some(letters);
            inside = &inside[length..];
        }
        let letters = self.letters.as_ref()?;
        let mut out = Vec::with_capacity(size);
        if form == 0 {
            letters.unpack(inside, size, &mut out)?;
        } else {
            let mut streams = inside.get(6..)?;
            let part = size.div_ceil(4);
            for place in 0..4 {
                let length = if place < 3 { number(&inside[place * 2..], 2)? as usize } else { streams.len() };
                letters.unpack(streams.get(..length)?, if place < 3 { part } else { size.checked_sub(3 * part)? }, &mut out)?;
                streams = &streams[length..];
            }
        }
        Some((out, rest))
    }
}

/// The first three values are distances that came before.
fn distance_of(recent: &mut [usize; 3], value: usize, is_beside: bool) -> Option<usize> {
    let [first, second, third] = *recent;
    let place = if value > 3 { 4 } else { value - 1 + usize::from(is_beside) };
    let distance = match place {
        0 => return Some(first),
        1 => second,
        2 => third,
        3 => first.checked_sub(1)?,
        _ => value - 3,
    };
    *recent = [distance, first, if place == 1 { third } else { second }];
    Some(distance)
}

/// Takes the table that a block brings along, or leaves the one of the block before.
fn renew(
    table: &mut Option<States>,
    mode: u8,
    rest: &mut &[u8],
    most: u32,
    last: u8,
    usual: impl Fn() -> Option<States>,
) -> Step<()> {
    let new = match mode & 3 {
        0 => usual(),
        1 => {
            let code = *sound(rest.first().filter(|code| **code <= last))?;
            *rest = &rest[1..];
            Some(States { accuracy: 0, rows: vec![State { code, bits: 0, next: 0 }] })
        }
        2 => {
            let (states, length) = sound(States::read(rest, most, last))?;
            *rest = &rest[length..];
            Some(states)
        }
        _ => return if table.is_some() { Ok(()) } else { Err(Fault::Damaged) },
    };
    *table = Some(sound(new)?);
    Ok(())
}

/// Bits from the end of some bytes to their beginning.
struct Backward<'a> {
    bytes: &'a [u8],
    /// Below zero when more was asked for than there is.
    left: isize,
}

impl<'a> Backward<'a> {
    /// The highest bit set in the last byte only marks the end.
    fn new(bytes: &'a [u8]) -> Option<Self> {
        let last = *bytes.last().filter(|last| **last != 0)?;
        Some(Self { bytes, left: bytes.len() as isize * 8 - 1 - last.leading_zeros() as isize })
    }

    fn read(&mut self, count: u32) -> u64 {
        self.left -= count as isize;
        self.bits(count)
    }

    /// The bits right above those that are left. Before the first byte all are zero.
    fn bits(&self, count: u32) -> u64 {
        if self.left < 0 {
            let missing = self.left.unsigned_abs() as u32;
            return if missing < count { Self { bytes: self.bytes, left: 0 }.bits(count - missing) << missing } else { 0 };
        }
        let at = self.left as usize / 8;
        let near = &self.bytes[at.min(self.bytes.len())..];
        let word = near.first_chunk().map_or_else(|| number(near, near.len()).unwrap_or(0), |word| u64::from_le_bytes(*word));
        word >> (self.left % 8) & ((1 << count) - 1)
    }
}

#[derive(Clone, Copy)]
struct State {
    code: u8,
    /// How many bits are added to `next` for the place of the state after it.
    bits: u8,
    next: u16,
}

/// Codes that take parts of bits (finite state entropy).
struct States {
    accuracy: u32,
    rows: Vec<State>,
}

impl States {
    /// `shares` says how many of the states each code has; one of less than a whole state is -1.
    fn of(accuracy: u32, shares: &[i16]) -> Option<Self> {
        let size = 1_usize << accuracy;
        let mut codes = vec![0_u8; size];
        let mut high = size;
        let mut next: Vec<u32> = shares.iter().map(|share| u32::from(share.unsigned_abs())).collect();
        for (code, _) in shares.iter().enumerate().filter(|(_, share)| **share < 0) {
            high = high.checked_sub(1)?;
            codes[high] = code as u8;
        }
        let step = (size >> 1) + (size >> 3) + 3;
        let mut place = 0;
        for (code, share) in shares.iter().enumerate() {
            for _ in 0..(*share).max(0) {
                codes[place] = code as u8;
                loop {
                    place = (place + step) & (size - 1);
                    if place < high || high == 0 {
                        break;
                    }
                }
            }
        }
        if place != 0 {
            return None;
        }
        let rows = codes.into_iter().map(|code| {
            let number = next[usize::from(code)];
            next[usize::from(code)] += 1;
            let bits = accuracy.checked_sub(number.checked_ilog2()?)?;
            Some(State { code, bits: bits as u8, next: ((number << bits) as usize).checked_sub(size)? as u16 })
        });
        Some(Self { accuracy, rows: rows.collect::<Option<_>>()? })
    }

    /// Also says how many bytes the table takes.
    fn read(data: &[u8], most: u32, last: u8) -> Option<(Self, usize)> {
        let mut at = 0;
        let mut peek = |count: u32, taken: u32| {
            let near = data.get(at / 8..).filter(|near| !near.is_empty())?;
            let word = number(near, near.len().min(4))? as u32 >> (at % 8) & ((1 << count) - 1);
            at += taken as usize;
            Some(word)
        };
        let accuracy = peek(4, 4)? + 5;
        if accuracy > most {
            return None;
        }
        let mut left = 1_i32 << accuracy;
        let mut shares = Vec::new();
        while left > 0 {
            let bits = (left + 1).ilog2() + 1;
            let value = peek(bits, 0)? as i32;
            // The values that are not needed make others one bit shorter.
            let (half, spare) = ((1 << (bits - 1)) - 1, (1 << bits) - 2 - left);
            let (value, taken) = match value & half {
                low if low < spare => (low, bits - 1),
                _ if value > half => (value - spare, bits),
                _ => (value, bits),
            };
            peek(0, taken)?;
            let share = value - 1;
            left -= share.abs();
            shares.push(share as i16);
            if share == 0 {
                loop {
                    let more = peek(2, 2)?;
                    shares.extend((0..more).map(|_| 0));
                    if more < 3 {
                        break;
                    }
                }
            }
            if shares.len() > usize::from(last) + 1 {
                return None;
            }
        }
        (left == 0).then_some(())?;
        Some((Self::of(accuracy, &shares)?, at.div_ceil(8)))
    }
}

/// Codes of whole bits (Huffman), for the literals.
struct Letters {
    /// Of the longest code.
    bits: u32,
    /// The letter and the length of its code, for every row of bits that begins with it.
    rows: Vec<(u8, u8)>,
}

impl Letters {
    /// Also says how many bytes the table takes.
    fn read(data: &[u8]) -> Option<(Self, usize)> {
        const LONGEST: u32 = 11;
        let head = usize::from(*data.first()?);
        let (mut weights, length) = if head < 128 {
            (Self::packed_weights(data.get(1..=head)?)?, 1 + head)
        } else {
            let count = head - 127;
            let packed = data.get(1..=count.div_ceil(2))?;
            (packed.iter().flat_map(|pair| [pair >> 4, pair & 15]).take(count).collect(), 1 + count.div_ceil(2))
        };
        let sum: u32 = weights.iter().filter(|weight| **weight > 0).map(|weight| 1 << (weight - 1)).sum();
        let bits = sum.checked_ilog2()? + 1;
        let left = (1 << bits) - sum;
        if bits > LONGEST || !left.is_power_of_two() || weights.len() > 255 {
            return None;
        }
        weights.push(left.ilog2() as u8 + 1);
        let mut rows = Vec::with_capacity(1 << bits);
        for weight in 1..=bits as u8 {
            for (letter, _) in weights.iter().enumerate().filter(|(_, own)| **own == weight) {
                rows.extend(std::iter::repeat_n((letter as u8, bits as u8 + 1 - weight), 1 << (weight - 1)));
            }
        }
        (rows.len() == 1 << bits).then_some((Self { bits, rows }, length))
    }

    fn packed_weights(data: &[u8]) -> Option<Vec<u8>> {
        const MOST: usize = 255;
        let (states, length) = States::read(data, 6, u8::MAX)?;
        let mut bits = Backward::new(data.get(length..)?)?;
        let mut turns = [0; 2].map(|_| bits.read(states.accuracy) as usize);
        let mut weights = Vec::new();
        for turn in (0..2).cycle() {
            let State { code, bits: more, next } = states.rows[turns[turn]];
            weights.push(code);
            turns[turn] = usize::from(next) + bits.read(u32::from(more)) as usize;
            if bits.left < 0 {
                weights.push(states.rows[turns[1 - turn]].code);
                break;
            }
            if weights.len() > MOST {
                return None;
            }
        }
        weights.iter().all(|weight| *weight <= 12).then_some(weights)
    }

    fn unpack(&self, data: &[u8], count: usize, out: &mut Vec<u8>) -> Option<()> {
        let mut bits = Backward::new(data)?;
        for _ in 0..count {
            let (letter, length) = self.rows[bits.read(self.bits) as usize];
            bits.left += self.bits as isize - isize::from(length);
            out.push(letter);
            if bits.left < 0 {
                return None;
            }
        }
        (bits.left == 0).then_some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOST: usize = 1 << 20;
    /// A TAR archive with one file of numbers, as libzstd packs it.
    const PACKED: &str = "\
        28b52ffd0458f5070066922a179025690e00a0bf0897ef6e2fad2d356a229e5eaf32d906290020002100b8d1b9151fcea9f89ccf2308040c06\
        0866a1aa86661b33cc1024066dc39819e1bb9b196150300008088f73519cce89141f756e579cd079b1e244e7278adbf9a8e2a4ce8f8a539d97\
        06e2fc4a71318a1f51f1723ee74214bf518a97bae245e3bc8a973aafa178d5f960c5778448d0912a1b8414b72a3ed0f9b8e243e7a4b8389f51\
        7c182b2e4af13b372b3e012320e00211a1aa0357b41fa682805c0a4e1061278d85225646b04a334e6196c0d0fe5580e3aa9f461b6d7c021392\
        3b89c1069908e698360077c1868c908291a4c35e0e7e95960cac1934cda0759d9d681123f6b13f";

    fn sample() -> Vec<u8> {
        PACKED.as_bytes().chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()).collect()
    }

    #[test]
    fn a_frame_of_another_packer_opens() {
        let (tar, is_cut) = unpack(&sample(), MOST).unwrap();
        let told: String = (0..40).map(|i| format!("{} m {} l\n", i * i % 97, i * 7 % 31)).collect();
        assert_eq!(&tar[512..512 + told.len()], told.as_bytes());
        assert!(tar[512 + told.len()..].iter().all(|byte| *byte == 0) && !is_cut);
        let twice = [&sample()[..], b"\x50\x2A\x4D\x18\x02\0\0\0no", &sample()].concat();
        assert_eq!(unpack(&twice, MOST).unwrap(), ([&tar[..], &tar].concat(), false));
    }

    #[test]
    fn plain_and_repeated_blocks() {
        let frame = b"\x28\xB5\x2F\xFD\x20\x07\x18\0\0abc\x23\0\0z";
        assert_eq!(unpack(frame, MOST).unwrap(), (b"abczzzz".to_vec(), false));
        assert_eq!(unpack(&frame[..11], MOST).unwrap(), (b"ab".to_vec(), true));
        assert!(matches!(unpack(frame, 6), Err(Error::Unsupported(_))));
        assert!(unpack(b"no frame", MOST).is_err());
    }

    #[test]
    fn damaged_frames_end_and_never_crash() {
        let whole = sample();
        let mut random = 7_u32;
        let mut next = |below: usize| {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (random >> 8) as usize % below
        };
        for _ in 0..20_000 {
            let mut data = whole.clone();
            for _ in 0..=next(3) {
                let at = next(data.len());
                data[at] = next(256) as u8;
            }
            data.truncate(whole.len() - next(4) * next(60));
            let _ = unpack(&data, MOST);
        }
    }
}
