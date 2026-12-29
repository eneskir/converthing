//! Packs bytes for everything that zlib unpacks, smaller than zlib does: it weighs every way to say them by the bits it takes,
//! as often as the bits themselves change by it, and begins new codes wherever the bytes change.

use std::ops::Range;

use crate::hands::beside;

const SHORTEST: usize = 3;
const LONGEST: usize = 258;
/// So far back a match can lie.
const WINDOW: usize = 32 << 10;
/// From so many bytes on not everything is tried, for the last few in a hundred take most of the time.
pub const LARGE: usize = 12 << 20;
const END: usize = 256;
const LETTERS: usize = 286;
const DISTANCES: usize = 30;
/// The parts of a bit that costs are counted in.
const PARTS: f32 = 32.0;

/// Either a byte, with no length, or so many bytes that also stand so far before.
#[derive(Clone, Copy, Debug)]
struct Token {
    length: u16,
    /// The byte itself where there is no length.
    distance: u16,
}

/// How much time it may take.
#[derive(Clone, Copy)]
struct Care {
    /// So many earlier places are looked at for each byte.
    places: usize,
    /// So often everything is weighed again.
    rounds: usize,
}

impl Care {
    const MOST: Self = Self { places: 100, rounds: 2 };
    /// Three times as fast, and about one in a hundred larger.
    const LESS: Self = Self { places: 10, rounds: 1 };
}

/// With the head and the sum of zlib, as a PNG and a PDF want it.
pub fn zlib(bytes: &[u8]) -> Vec<u8> {
    [&[0x78, 0xDA], &whole(bytes)[..], &sum(bytes).to_be_bytes()].concat()
}

/// In parts beside each other.
fn whole(bytes: &[u8]) -> Vec<u8> {
    const PART: usize = 1 << 20;
    let care = if bytes.len() < LARGE { Care::MOST } else { Care::LESS };
    let count = bytes.len().div_ceil(PART).max(1);
    let parts = beside(count, |number| {
        let (from, to) = (number * PART, ((number + 1) * PART).min(bytes.len()));
        // What stands before a part is known when it is unpacked.
        let before = from.saturating_sub(WINDOW);
        pack(&bytes[before..to], from - before, number + 1 == count, care)
    });
    parts.concat()
}

/// The sum by which zlib checks what it unpacked (Adler-32).
fn sum(bytes: &[u8]) -> u32 {
    const ROUND: u32 = 65_521;
    /// So many can be added before a number is too large.
    const AT_ONCE: usize = 5552;
    let (mut ones, mut all) = (1, 0);
    for bytes in bytes.chunks(AT_ONCE) {
        for &byte in bytes {
            ones += u32::from(byte);
            all += ones;
        }
        ones %= ROUND;
        all %= ROUND;
    }
    all << 16 | ones
}

/// Packs `bytes` from `from` on; what stands before is known to whoever unpacks it. The packed bytes of one part after the
/// other are the whole if only the last one is told to be it.
fn pack(bytes: &[u8], from: usize, is_last: bool, care: Care) -> Vec<u8> {
    let mut out = Bits::default();
    if from < bytes.len() {
        let found = Found::in_bytes(bytes, from, care.places);
        let first = Costs::of(&Counts::of_bytes(&bytes[from..]));
        let mut tokens = found.cheapest(bytes, from..bytes.len(), &first);
        for _ in 0..care.rounds {
            let mut better = Vec::with_capacity(tokens.len());
            let mut at = from;
            for block in blocks(&tokens) {
                let block = &tokens[block];
                let end = at + block.iter().map(|token| usize::from(token.length).max(1)).sum::<usize>();
                better.extend(found.cheapest(bytes, at..end, &Costs::of(&Counts::of(block))));
                at = end;
            }
            tokens = better;
        }
        let blocks = blocks(&tokens);
        for (number, block) in blocks.iter().enumerate() {
            out.block(&tokens[block.clone()], is_last && number + 1 == blocks.len());
        }
    } else if is_last {
        out.block(&[], true);
    }
    if !is_last {
        // An empty block of whole bytes.
        out.put(0, 3);
        out.fill();
        out.bytes.extend([0, 0, 0xFF, 0xFF]);
    }
    out.fill();
    out.bytes
}

/// The number of a length or a distance, and how many bits tell the rest of it.
fn length_code(length: usize) -> (usize, u32) {
    match length - SHORTEST {
        rest @ 0..8 => (257 + rest, 0),
        255 => (285, 0),
        rest => {
            let more = rest.ilog2() - 2;
            (257 + 4 * more as usize + (rest >> more), more)
        }
    }
}

fn distance_code(distance: usize) -> (usize, u32) {
    match distance - 1 {
        rest @ 0..4 => (rest, 0),
        rest => {
            let more = rest.ilog2() - 1;
            (2 * more as usize + (rest >> more), more)
        }
    }
}

/// How often each code is used.
#[derive(Clone)]
struct Counts {
    letters: [u32; LETTERS],
    distances: [u32; DISTANCES],
}

impl Counts {
    const NONE: Self = Self { letters: [0; LETTERS], distances: [0; DISTANCES] };

    fn of(tokens: &[Token]) -> Self {
        let mut counts = Self::NONE;
        for token in tokens {
            if token.length == 0 {
                counts.letters[usize::from(token.distance)] += 1;
            } else {
                counts.letters[length_code(token.length.into()).0] += 1;
                counts.distances[distance_code(token.distance.into()).0] += 1;
            }
        }
        counts.letters[END] = 1;
        counts
    }

    /// A guess before anything is known: some of the bytes, and as many lengths and distances of each kind.
    fn of_bytes(bytes: &[u8]) -> Self {
        let mut counts = Self::NONE;
        for &byte in bytes {
            counts.letters[usize::from(byte)] += 1;
        }
        let each = (bytes.len() / 100) as u32 + 1;
        counts.letters[END..].fill(each);
        counts.distances.fill(each);
        counts
    }

    fn with(&self, other: &Self) -> Self {
        let mut both = self.clone();
        both.letters.iter_mut().zip(other.letters).for_each(|(one, other)| *one += other);
        both.distances.iter_mut().zip(other.distances).for_each(|(one, other)| *one += other);
        both
    }

    /// About how many bits a block with these takes, without those that are the same in every block.
    fn weight(&self) -> f32 {
        /// To tell the length of a code, and to begin a block.
        const OF_CODE: f32 = 3.5;
        const OF_BLOCK: f32 = 60.0;
        let bits = |counts: &[u32]| {
            let all = counts.iter().sum::<u32>() as f32;
            let used = counts.iter().filter(|&&count| count > 0);
            used.map(|&count| count as f32 * (all / count as f32).log2() + OF_CODE).sum::<f32>()
        };
        bits(&self.letters) + bits(&self.distances) + OF_BLOCK
    }
}

/// Where new codes are worth their place.
fn blocks(tokens: &[Token]) -> Vec<Range<usize>> {
    const LEAST: usize = 1024;
    let mut blocks: Vec<(Range<usize>, Counts, f32)> = (0..tokens.len())
        .step_by(LEAST)
        .map(|from| {
            let range = from..(from + LEAST).min(tokens.len());
            let counts = Counts::of(&tokens[range.clone()]);
            let weight = counts.weight();
            (range, counts, weight)
        })
        .collect();
    let together = |blocks: &[(Range<usize>, Counts, f32)], at: usize| {
        let (one, other) = (&blocks[at], &blocks[at + 1]);
        let weight = one.1.with(&other.1).weight();
        (one.2 + other.2 - weight, weight)
    };
    let mut gains: Vec<_> = (1..blocks.len()).map(|at| together(&blocks, at - 1)).collect();
    while let Some((at, (gain, weight))) = gains.iter().copied().enumerate().max_by(|one, other| one.1.0.total_cmp(&other.1.0)) {
        if gain <= 0.0 {
            break;
        }
        let (range, counts, _) = blocks.remove(at + 1);
        gains.remove(at);
        let block = &mut blocks[at];
        *block = (block.0.start..range.end, block.1.with(&counts), weight);
        for near in at.saturating_sub(1)..(at + 1).min(gains.len()) {
            gains[near] = together(&blocks, near);
        }
    }
    blocks.into_iter().map(|block| block.0).collect()
}

/// What each thing that can be said takes.
struct Costs {
    bytes: [u32; 256],
    lengths: [u32; LONGEST + 1],
    distances: [u32; DISTANCES],
}

impl Costs {
    fn of(counts: &Counts) -> Self {
        /// What was never used would get a code if it were.
        const NEVER: f32 = 0.4;
        let costs = |counts: &[u32]| -> Vec<f32> {
            let all = counts.iter().sum::<u32>().max(1) as f32;
            counts.iter().map(|&count| (all / (count as f32).max(NEVER)).log2().clamp(1.0, 15.0)).collect()
        };
        let (letters, distances) = (costs(&counts.letters), costs(&counts.distances));
        let whole = |bits: f32| (bits * PARTS) as u32;
        let mut made = Self { bytes: [0; 256], lengths: [0; LONGEST + 1], distances: [0; DISTANCES] };
        for (cost, bits) in made.bytes.iter_mut().zip(&letters) {
            *cost = whole(*bits);
        }
        for (length, cost) in made.lengths.iter_mut().enumerate().skip(SHORTEST) {
            let (code, more) = length_code(length);
            *cost = whole(letters[code] + more as f32);
        }
        for (code, cost) in made.distances.iter_mut().enumerate() {
            *cost = whole(distances[code] + (code / 2).saturating_sub(1) as f32);
        }
        made
    }
}

/// How many bytes are the same in both from the beginning on.
fn alike(one: &[u8], other: &[u8]) -> usize {
    /// Far more than one match holds; the rest is looked at when it is reached.
    const MOST: usize = 1 << 16;
    let eights = one.as_chunks::<8>().0.iter().zip(other.as_chunks::<8>().0).take(MOST / 8);
    let mut count = 0;
    for (one, other) in eights {
        let apart = u64::from_le_bytes(*one) ^ u64::from_le_bytes(*other);
        if apart != 0 {
            return count + apart.trailing_zeros() as usize / 8;
        }
        count += 8;
    }
    count + one[count..].iter().zip(&other[count..]).take(8).take_while(|(one, other)| one == other).count()
}

/// For every byte, the lengths that also stand before it, longer and longer, each with the nearest place it stands at.
struct Found {
    from: usize,
    /// Where those of a byte end; they begin where those of the one before end.
    ends: Vec<u32>,
    matches: Vec<Token>,
}

impl Found {
    fn in_bytes(bytes: &[u8], from: usize, places: usize) -> Self {
        const NOWHERE: u32 = u32::MAX;
        /// Where three bytes that begin the same stood last, and where four did. Three are only worth it when they are near.
        const SLOTS: u32 = 16;
        let slot = |at: usize, count: usize| {
            let mut some = [0; 4];
            some[..count].copy_from_slice(&bytes[at..at + count]);
            (u32::from_le_bytes(some).wrapping_mul(0x9E37_79B1) >> (32 - SLOTS)) as usize
        };
        let start = from.saturating_sub(WINDOW);
        let (mut latest_three, mut latest) = (vec![NOWHERE; 1 << SLOTS], vec![NOWHERE; 1 << SLOTS]);
        let mut before = vec![NOWHERE; bytes.len() - start];
        let (mut ends, mut matches): (Vec<u32>, Vec<Token>) = (Vec::with_capacity(bytes.len() - from), Vec::new());
        // So far before stands the same, up to this place.
        let mut known = (0, 0);
        for at in start..bytes.len() {
            let room = (bytes.len() - at).min(LONGEST);
            let mut near = NOWHERE;
            if room >= SHORTEST {
                near = std::mem::replace(&mut latest_three[slot(at, SHORTEST)], at as u32);
            }
            if room > SHORTEST {
                before[at - start] = std::mem::replace(&mut latest[slot(at, SHORTEST + 1)], at as u32);
            }
            if at < from {
                continue;
            }
            let is_near = |place: u32| place != NOWHERE && at - place as usize <= WINDOW;
            let mut longest = SHORTEST - 1;
            let mut look = |place: u32| {
                let there = place as usize;
                if longest < room && bytes[there + longest] == bytes[at + longest] {
                    // Where the same goes on for long, what was found for the byte before still holds.
                    if known.0 != at - there || known.1 < at + room {
                        known = (at - there, at + alike(&bytes[there..], &bytes[at..]));
                    }
                    let same = (known.1 - at).min(room);
                    if same > longest {
                        longest = same;
                        matches.push(Token { length: same as u16, distance: (at - there) as u16 });
                    }
                }
                longest >= room
            };
            if is_near(near) && !look(near) {
                let mut place = before[at - start];
                for _ in 0..places {
                    if !is_near(place) || look(place) {
                        break;
                    }
                    place = before[place as usize - start];
                }
            }
            ends.push(matches.len() as u32);
        }
        Self { from, ends, matches }
    }

    fn at(&self, at: usize) -> &[Token] {
        let number = at - self.from;
        let from = if number == 0 { 0 } else { self.ends[number - 1] as usize };
        &self.matches[from..self.ends[number] as usize]
    }

    /// The way to say these bytes that takes the fewest bits. Of the lengths with the same number, only the last is tried.
    fn cheapest(&self, bytes: &[u8], range: Range<usize>, costs: &Costs) -> Vec<Token> {
        const LASTS: [u16; 28] =
            [3, 4, 5, 6, 7, 8, 9, 10, 12, 14, 16, 18, 22, 26, 30, 34, 42, 50, 58, 66, 82, 98, 114, 130, 162, 194, 226, 257];
        let count = range.len();
        let mut least = vec![(u32::MAX, Token { length: 0, distance: 0 }); count + 1];
        least[0].0 = 0;
        // How far before the same stands for the byte before this one, where that goes on as long as can be told.
        let mut runs = None;
        for number in 0..count {
            let at = range.start + number;
            let now = least[number].0;
            let byte = bytes[at];
            let cost = now + costs.bytes[usize::from(byte)];
            if cost < least[number + 1].0 {
                least[number + 1] = (cost, Token { length: 0, distance: byte.into() });
            }
            let mut shortest = SHORTEST;
            let last = self.at(at).last().filter(|token| usize::from(token.length) == LONGEST && count - number > LONGEST);
            let was = std::mem::replace(&mut runs, last.map(|token| token.distance));
            if let Some(token) = last.filter(|token| was == Some(token.distance)) {
                // Every shorter length was weighed where this began, and each place farther on is reached from such a one.
                let cost = now + costs.distances[distance_code(token.distance.into()).0] + costs.lengths[LONGEST];
                if cost < least[number + LONGEST].0 {
                    least[number + LONGEST] = (cost, *token);
                }
                continue;
            }
            for token in self.at(at) {
                let longest = usize::from(token.length).min(count - number);
                if longest < shortest {
                    break;
                }
                let cost = now + costs.distances[distance_code(token.distance.into()).0];
                let lasts = LASTS.iter().map(|&last| usize::from(last)).skip_while(|&last| last < shortest);
                for length in lasts.take_while(|&last| last < longest).chain([longest]) {
                    let cost = cost + costs.lengths[length];
                    let place = &mut least[number + length];
                    if cost < place.0 {
                        *place = (cost, Token { length: length as u16, distance: token.distance });
                    }
                }
                shortest = longest + 1;
            }
        }
        let mut tokens = Vec::new();
        let mut at = count;
        while at > 0 {
            let token = least[at].1;
            tokens.push(token);
            at -= usize::from(token.length).max(1);
        }
        tokens.reverse();
        tokens
    }
}

/// How many bits the code of each has, none more than `most`, so that all together take the fewest.
fn lengths(counts: &[u32], most: u8) -> Vec<u8> {
    let mut counts = counts.to_vec();
    // Some unpack nothing with a single code.
    while counts.iter().filter(|&&count| count > 0).count() < 2 {
        let unused = counts.iter().position(|&count| count == 0).unwrap_or(0);
        counts[unused] = 1;
    }
    loop {
        let mut leaves: Vec<usize> = (0..counts.len()).filter(|&code| counts[code] > 0).collect();
        leaves.sort_by_key(|&code| counts[code]);
        // The two lightest are put together again and again. What comes out is never lighter than what came before.
        let mut weights: Vec<u64> = leaves.iter().map(|&code| counts[code].into()).collect();
        let mut above = vec![0; 2 * leaves.len() - 1];
        let (mut leaf, mut knot) = (0, leaves.len());
        while weights.len() < above.len() {
            let mut lightest = || {
                let takes_leaf = leaf < leaves.len() && (knot >= weights.len() || weights[leaf] <= weights[knot]);
                let next = if takes_leaf { &mut leaf } else { &mut knot };
                *next += 1;
                *next - 1
            };
            let pair = [lightest(), lightest()];
            for one in pair {
                above[one] = weights.len();
            }
            weights.push(weights[pair[0]] + weights[pair[1]]);
        }
        let mut depths = vec![0_u8; above.len()];
        for knot in (0..above.len() - 1).rev() {
            depths[knot] = depths[above[knot]] + 1;
        }
        if depths[..leaves.len()].iter().all(|&depth| depth <= most) {
            let mut lengths = vec![0; counts.len()];
            for (code, depth) in leaves.into_iter().zip(depths) {
                lengths[code] = depth;
            }
            return lengths;
        }
        // Flatter counts give shorter codes.
        for count in counts.iter_mut().filter(|count| **count > 0) {
            *count = count.div_ceil(2);
        }
    }
}

/// The codes to these lengths, turned round as they are written.
fn codes(lengths: &[u8]) -> Vec<(u32, u32)> {
    let mut next = 0_u32;
    let mut codes = vec![(0, 0); lengths.len()];
    for length in 1..=15 {
        next <<= 1;
        for (code, _) in codes.iter_mut().zip(lengths).filter(|(_, own)| **own == length) {
            *code = (next.reverse_bits() >> (32 - u32::from(length)), length.into());
            next += 1;
        }
    }
    codes
}

/// The lengths of the codes as a block tells them: each a length or how often one comes again, with the bits for that.
fn told(lengths: &[u8]) -> Vec<(u8, u32, u32)> {
    let mut told = Vec::new();
    for run in lengths.chunk_by(|one, other| one == other) {
        let mut left = run.len();
        if run[0] == 0 {
            while left >= 3 {
                let some = left.min(138);
                told.push(if some > 10 { (18, some as u32 - 11, 7) } else { (17, some as u32 - 3, 3) });
                left -= some;
            }
        } else {
            told.push((run[0], 0, 0));
            left -= 1;
            while left >= 3 {
                let some = left.min(6);
                told.push((16, some as u32 - 3, 2));
                left -= some;
            }
        }
        told.extend((0..left).map(|_| (run[0], 0, 0)));
    }
    told
}

#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    waiting: u64,
    count: u32,
}

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        self.waiting |= u64::from(value) << self.count;
        self.count += count;
        while self.count >= 8 {
            self.bytes.push(self.waiting as u8);
            self.waiting >>= 8;
            self.count -= 8;
        }
    }

    fn fill(&mut self) {
        self.put(0, (8 - self.count) % 8);
    }

    fn block(&mut self, tokens: &[Token], is_last: bool) {
        /// The lengths of these come in this order, and those at the end that are not used are left out.
        const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
        let counts = Counts::of(tokens);
        let fixed: Vec<u8> = (0..288)
            .map(|code| {
                if code < 144 {
                    8
                } else if code < 256 {
                    9
                } else if code < 280 {
                    7
                } else {
                    8
                }
            })
            .collect();
        let (letters, distances) = (lengths(&counts.letters, 15), lengths(&counts.distances, 15));
        let used = |lengths: &[u8], least: usize| {
            lengths.iter().rposition(|&length| length > 0).map_or(least, |last| (last + 1).max(least))
        };
        let (some, some_distances) = (used(&letters, 257), used(&distances, 1));
        let told = told(&[&letters[..some], &distances[..some_distances]].concat());
        let mut again = [0; 19];
        for (what, ..) in &told {
            again[usize::from(*what)] += 1;
        }
        let again = lengths(&again, 7);
        let named = ORDER.iter().rposition(|&what| again[what] > 0).map_or(4, |last| (last + 1).max(4));
        let sum = |counts: &[u32], lengths: &[u8]| {
            counts.iter().zip(lengths).map(|(count, &length)| count * u32::from(length)).sum::<u32>()
        };
        let head =
            14 + 3 * named as u32 + told.iter().map(|&(what, _, more)| u32::from(again[usize::from(what)]) + more).sum::<u32>();
        let own = head + sum(&counts.letters, &letters) + sum(&counts.distances, &distances);
        let is_fixed = sum(&counts.letters, &fixed) + 5 * counts.distances.iter().sum::<u32>() <= own;

        self.put(is_last.into(), 1);
        self.put(if is_fixed { 1 } else { 2 }, 2);
        let (letters, distances) = if is_fixed {
            (codes(&fixed), codes(&[5; 32]))
        } else {
            self.put(some as u32 - 257, 5);
            self.put(some_distances as u32 - 1, 5);
            self.put(named as u32 - 4, 4);
            for &what in &ORDER[..named] {
                self.put(again[what].into(), 3);
            }
            let again = codes(&again);
            for (what, rest, more) in told {
                let (code, count) = again[usize::from(what)];
                self.put(code, count);
                self.put(rest, more);
            }
            (codes(&letters), codes(&distances))
        };
        for token in tokens {
            if token.length == 0 {
                let (code, count) = letters[usize::from(token.distance)];
                self.put(code, count);
                continue;
            }
            let (length, distance) = (usize::from(token.length), usize::from(token.distance));
            for ((number, more), codes, value) in
                [(length_code(length), &letters, length - SHORTEST), (distance_code(distance), &distances, distance - 1)]
            {
                let (code, count) = codes[number];
                self.put(code, count);
                self.put(value as u32 & ((1 << more) - 1), more);
            }
        }
        let (code, count) = letters[END];
        self.put(code, count);
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use flate2::Compression;
    use flate2::read::{DeflateDecoder, ZlibDecoder};
    use flate2::write::DeflateEncoder;

    use super::*;

    fn unpacked(packed: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        DeflateDecoder::new(packed).read_to_end(&mut bytes).unwrap();
        bytes
    }

    /// Something without an order, the same each time.
    fn noise(count: usize) -> Vec<u8> {
        let mut state = 1_u32;
        let mut next = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        };
        (0..count).map(|_| next()).collect()
    }

    fn words() -> Vec<u8> {
        noise(20_000)
            .iter()
            .flat_map(|&byte| [&b"red "[..], b"and ", b"green", b", ", b"a line of it\n"][usize::from(byte % 5)])
            .copied()
            .collect()
    }

    #[test]
    fn everything_comes_back() {
        let far = [noise(WINDOW), noise(WINDOW)].concat();
        let steps: Vec<u8> = (0..70_000_u32).map(|at| (at / 300) as u8).collect();
        for bytes in [vec![], vec![7], vec![7; 3], vec![0; 100_000], noise(70_000), far, steps, words()] {
            assert!(unpacked(&pack(&bytes, 0, true, Care::LESS)) == bytes, "{}", bytes.len());
        }
    }

    #[test]
    fn parts_after_each_other_are_the_whole() {
        let bytes = words();
        let ends = [0, 1, 40_000, 40_000, 40_002, bytes.len()];
        let parts = ends.windows(2).map(|ends| pack(&bytes[..ends[1]], ends[0], ends[1] == bytes.len(), Care::LESS));
        assert!(unpacked(&parts.collect::<Vec<_>>().concat()) == bytes);
    }

    #[test]
    fn zlib_takes_it_for_its_own() {
        for bytes in [vec![], words(), vec![255; 2_500_000]] {
            let mut back = Vec::new();
            // It checks the sum when it comes to the end.
            ZlibDecoder::new(&zlib(&bytes)[..]).read_to_end(&mut back).unwrap();
            assert!(back == bytes, "{}", bytes.len());
        }
    }

    #[test]
    fn it_is_smaller_than_what_others_pack() {
        // What a PNG holds of a soft picture with some grain in it.
        let grain: Vec<u8> = noise(200_000).iter().map(|byte| (byte % 16).abs_diff(byte / 16 % 8)).collect();
        let text = include_bytes!("deflate.rs").to_vec();
        for bytes in [[&grain[..], &text, &[1; 5000]].concat(), grain, text] {
            let mut other = DeflateEncoder::new(Vec::new(), Compression::best());
            other.write_all(&bytes).unwrap();
            let (own, other) = (pack(&bytes, 0, true, Care::MOST).len(), other.finish().unwrap().len());
            assert!(own * 100 < other * 98, "{own} {other}");
        }
    }

    #[test]
    fn no_code_is_too_long() {
        let steep: Vec<u32> = (0..30).map(|power| 1 << power).collect();
        for most in [7, 15] {
            let lengths = lengths(&steep, most);
            assert!(lengths.iter().all(|&length| (1..=most).contains(&length)));
            assert!(lengths.iter().map(|&length| 1_u32 << (most - length)).sum::<u32>() <= 1 << most);
        }
    }

    #[test]
    fn every_length_and_distance_has_its_number() {
        // From the standard: the first of each number.
        assert_eq!(
            [3, 10, 11, 12, 13, 19, 227, 257, 258].map(length_code),
            [(257, 0), (264, 0), (265, 1), (265, 1), (266, 1), (269, 2), (284, 5), (284, 5), (285, 0)]
        );
        assert_eq!(
            [1, 4, 5, 7, 9, 24577, 32768].map(distance_code),
            [(0, 0), (3, 0), (4, 1), (5, 1), (6, 2), (29, 13), (29, 13)]
        );
    }
}
