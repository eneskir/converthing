//! Reed-Solomon codes over bytes, as QR codes and Data Matrix codes use them.

/// The numbers that a kind of code counts with.
pub struct Field {
    powers: [u8; 512],
    places: [u8; 256],
    /// The power of two that is the first root of the bytes that mend.
    first: usize,
}

pub static QR: Field = Field::new(0x11D, 0);
pub static MATRIX: Field = Field::new(0x12D, 1);

impl Field {
    const fn new(prime: u32, first: usize) -> Self {
        let (mut powers, mut places) = ([0; 512], [0; 256]);
        let (mut at, mut value) = (0, 1_u32);
        while at < 512 {
            powers[at] = value as u8;
            if at < 255 {
                places[value as usize] = at as u8;
            }
            value <<= 1;
            if value > 255 {
                value ^= prime;
            }
            at += 1;
        }
        Self { powers, places, first }
    }

    fn place(&self, value: u8) -> usize {
        self.places[usize::from(value)].into()
    }

    fn times(&self, one: u8, other: u8) -> u8 {
        if one == 0 || other == 0 { 0 } else { self.powers[self.place(one) + self.place(other)] }
    }

    /// Two to this power.
    fn power(&self, at: usize) -> u8 {
        self.powers[at % 255]
    }

    fn over(&self, one: u8, other: u8) -> u8 {
        if one == 0 { 0 } else { self.powers[self.place(one) + 255 - self.place(other)] }
    }

    /// The value at `x` of a sum of powers, the lowest first.
    fn value(&self, sum: &[u8], x: u8) -> u8 {
        sum.iter().rev().fold(0, |value, &part| self.times(value, x) ^ part)
    }

    /// So many bytes that mend these.
    pub fn of(&self, data: &[u8], count: usize) -> Vec<u8> {
        // The highest power, which is one, is left out.
        let mut divisor = vec![0; count];
        divisor[count - 1] = 1;
        for root in 0..count {
            for at in 0..count {
                divisor[at] = self.times(divisor[at], self.power(root + self.first)) ^ divisor.get(at + 1).copied().unwrap_or(0);
            }
        }
        let mut rest = vec![0; count];
        for byte in data {
            let first = byte ^ rest.remove(0);
            rest.push(0);
            for (part, factor) in rest.iter_mut().zip(&divisor) {
                *part ^= self.times(*factor, first);
            }
        }
        rest
    }

    /// Sets right what is wrong in a block, of which the last `count` bytes mend the others; `lost` are places that nobody could
    /// read. Says how many bytes were wrong, or that it is too much.
    pub fn mend(&self, block: &mut [u8], count: usize, lost: &[usize]) -> Option<usize> {
        let checks = |block: &[u8]| -> Vec<u8> {
            (0..count)
                .map(|root| block.iter().fold(0, |value, &byte| self.times(value, self.power(root + self.first)) ^ byte))
                .collect()
        };
        let found = checks(block);
        if found.iter().all(|&check| check == 0) {
            return Some(0);
        }
        if lost.len() > count {
            return None;
        }
        let last = block.len() - 1;
        let place = |at: usize| self.power(last - at);
        // The locator, first of the places known to be lost, then grown by Berlekamp's and Massey's way.
        let mut locator = vec![1_u8];
        for &at in lost {
            let factor = place(at);
            locator.push(0);
            for part in (1..locator.len()).rev() {
                locator[part] ^= self.times(locator[part - 1], factor);
            }
        }
        let mut before = locator.clone();
        let mut length = lost.len();
        for step in lost.len()..count {
            before.insert(0, 0);
            let miss =
                locator.iter().zip(found[..=step].iter().rev()).fold(0, |sum, (&part, &check)| sum ^ self.times(part, check));
            if miss == 0 {
                continue;
            }
            let mut next = locator.clone();
            next.resize(next.len().max(before.len()), 0);
            for (part, &other) in next.iter_mut().zip(&before) {
                *part ^= self.times(other, miss);
            }
            if 2 * length <= step + lost.len() {
                length = step + 1 + lost.len() - length;
                before = locator.iter().map(|&part| self.over(part, miss)).collect();
            }
            locator = next;
        }
        while locator.last() == Some(&0) {
            locator.pop();
        }
        let wrong = locator.len() - 1;
        if 2 * wrong.saturating_sub(lost.len()) + lost.len() > count {
            return None;
        }
        let mut worth = vec![0_u8; count];
        for (at, &part) in locator.iter().enumerate() {
            for (check, &value) in found.iter().enumerate().take(count - at.min(count)) {
                worth[at + check] ^= self.times(part, value);
            }
        }
        let slope: Vec<u8> = locator.iter().enumerate().skip(1).map(|(at, &part)| if at % 2 == 1 { part } else { 0 }).collect();
        let mut mended = 0;
        for (at, byte) in block.iter_mut().enumerate() {
            let back = self.over(1, place(at));
            if self.value(&locator, back) == 0 {
                let steep = self.value(&slope, back);
                if steep == 0 {
                    return None;
                }
                let wrong = self.over(self.value(&worth, back), steep);
                *byte ^= if self.first == 0 { self.times(place(at), wrong) } else { wrong };
                mended += 1;
            }
        }
        (mended == wrong && checks(block).iter().all(|&check| check == 0)).then_some(wrong)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_of_the_standard() {
        let data = [0x10, 0x20, 0x0C, 0x56, 0x61, 0x80, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11];
        assert_eq!(QR.of(&data, 10), [0xA5, 0x24, 0xD4, 0xC1, 0xED, 0x36, 0xC7, 0x87, 0x2C, 0x55]);
    }

    #[test]
    fn as_much_is_mended_as_can_be() {
        let data: Vec<u8> = (0..60).map(|at: u8| at.wrapping_mul(37) ^ 0x5A).collect();
        let all = [&QR, &MATRIX].into_iter().flat_map(|field| [5, 7, 10, 22, 30].map(|count| (field, count)));
        for (field, count) in all {
            let whole = [data.clone(), field.of(&data, count)].concat();
            for lost in 0..=count {
                let wrong = (count - lost) / 2;
                let places: Vec<usize> = (0..lost + wrong).map(|at| at * 13 % whole.len()).collect();
                let mut block = whole.clone();
                for (turn, &at) in places.iter().enumerate() {
                    block[at] ^= turn as u8 * 7 + 1;
                }
                let told = &places[..lost];
                assert!(field.mend(&mut block, count, told).is_some(), "{count} {lost}");
                assert_eq!(block, whole);
            }
            let mut block = whole.clone();
            for at in 0..count {
                block[at * 2] ^= 0x33;
            }
            assert!(field.mend(&mut block, count, &[]).is_none() || block != whole);
        }
    }
}
