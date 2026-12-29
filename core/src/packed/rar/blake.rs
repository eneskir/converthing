//! The longer checksum of RAR 5: BLAKE2sp, eight BLAKE2s sums that take turns, and one over them (RFC 7693 and the paper
//! on BLAKE2, chapter 2.10). Windows has none of it.

const LEAVES: usize = 8;
const BLOCK: usize = 64;
const LENGTH: usize = 32;

const FIRST: [u32; 8] = [0x6A09_E667, 0xBB67_AE85, 0x3C6E_F372, 0xA54F_F53A, 0x510E_527F, 0x9B05_688C, 0x1F83_D9AB, 0x5BE0_CD19];
const ORDERS: [[usize; 16]; 10] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
    [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
    [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
    [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
    [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
    [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
    [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
    [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
];

/// One BLAKE2s sum in the tree.
#[derive(Clone)]
struct Node {
    state: [u32; 8],
    count: u64,
    /// The last block has to be known as the last, so it waits here.
    waiting: [u8; BLOCK],
    length: usize,
    is_last: bool,
}

impl Node {
    fn new(number: usize, depth: u32) -> Self {
        let mut state = FIRST;
        state[0] ^= LENGTH as u32 | (LEAVES as u32) << 16 | 2 << 24;
        state[2] ^= number as u32;
        state[3] ^= depth << 16 | (LENGTH as u32) << 24;
        Self { state, count: 0, waiting: [0; BLOCK], length: 0, is_last: depth > 0 || number == LEAVES - 1 }
    }

    /// At most what the waiting block still has room for, or a whole one when it is full.
    fn add(&mut self, bytes: &[u8]) {
        if self.length == BLOCK {
            self.mix(false);
        }
        self.waiting[self.length..self.length + bytes.len()].copy_from_slice(bytes);
        self.length += bytes.len();
    }

    fn mix(&mut self, is_end: bool) {
        self.count += self.length as u64;
        let mut words = [0; 16];
        for (word, bytes) in words.iter_mut().zip(self.waiting.chunks_exact(4)) {
            *word = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
        let flag = |is_set: bool| if is_set { u32::MAX } else { 0 };
        let ends = [self.count as u32, (self.count >> 32) as u32, flag(is_end), flag(is_end && self.is_last)];
        let mut mixed = [0; 16];
        mixed[..8].copy_from_slice(&self.state);
        mixed[8..12].copy_from_slice(&FIRST[..4]);
        (0..4).for_each(|at| mixed[12 + at] = FIRST[4 + at] ^ ends[at]);
        for order in &ORDERS {
            for (at, [a, b, c, d]) in [
                [0, 4, 8, 12],
                [1, 5, 9, 13],
                [2, 6, 10, 14],
                [3, 7, 11, 15],
                [0, 5, 10, 15],
                [1, 6, 11, 12],
                [2, 7, 8, 13],
                [3, 4, 9, 14],
            ]
            .into_iter()
            .enumerate()
            {
                for (word, first, second) in [(order[2 * at], 16, 12), (order[2 * at + 1], 8, 7)] {
                    mixed[a] = mixed[a].wrapping_add(mixed[b]).wrapping_add(words[word]);
                    mixed[d] = (mixed[d] ^ mixed[a]).rotate_right(first);
                    mixed[c] = mixed[c].wrapping_add(mixed[d]);
                    mixed[b] = (mixed[b] ^ mixed[c]).rotate_right(second);
                }
            }
        }
        (0..8).for_each(|at| self.state[at] ^= mixed[at] ^ mixed[at + 8]);
        (self.waiting, self.length) = ([0; BLOCK], 0);
    }

    fn told(mut self) -> [u8; LENGTH] {
        self.mix(true);
        std::array::from_fn(|at| self.state[at / 4].to_le_bytes()[at % 4])
    }
}

pub struct Blake {
    leaves: [Node; LEAVES],
    count: u64,
}

impl Blake {
    pub fn new() -> Self {
        Self { leaves: std::array::from_fn(|number| Node::new(number, 0)), count: 0 }
    }

    pub fn add(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            let at = self.count as usize % (LEAVES * BLOCK);
            let (part, rest) = bytes.split_at(bytes.len().min(BLOCK - at % BLOCK));
            self.leaves[at / BLOCK].add(part);
            self.count += part.len() as u64;
            bytes = rest;
        }
    }

    pub fn told(self) -> [u8; LENGTH] {
        let mut root = Node::new(0, 1);
        for leaf in self.leaves {
            root.add(&leaf.told());
        }
        root.told()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_are_those_of_the_authors() {
        // That of nothing is one of theirs; the others were made with the BLAKE2s of Python and the settings of this tree.
        for (length, wanted) in [
            (0, "dd0e891776933f43c7d032b08a917e25741f8aa9a12c12e1cac8801500f2ca4f"),
            (1, "a6b9eecc25227ad788c99d3f236debc8da408849e9a5178978727a81457f7239"),
            (255, "25059f10605e67adfe681350666e15ae976a5a571c13cf5bc8053f430e120a52"),
            (100_000, "dbda9553f467d831fced558a36d855bd1d4b87c6a2a19d63fbe0088295b364cc"),
        ] {
            let bytes: Vec<_> = (0..length).map(|at| at as u8).collect();
            for step in [1, 63, 64, 65, 4096] {
                let mut blake = Blake::new();
                bytes.chunks(step).for_each(|part| blake.add(part));
                let told: String = blake.told().iter().map(|byte| format!("{byte:02x}")).collect();
                assert_eq!(told, wanted, "{length} in steps of {step}");
            }
        }
    }
}
