//! Numbers of any length as one or two bytes.

use crate::profile;

use super::Hue;

/// Lines as they were packed, the higher byte of each number first.
pub struct Part {
    pub data: Vec<u8>,
    pub is_cut: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Form {
    Whole,
    /// Whole numbers that can lie below zero.
    Signed,
    Fraction,
}

/// How numbers of any length become one or two bytes.
pub struct Reading {
    pub form: Form,
    pub bits: usize,
    /// The bits of each number of a dot, if they are not all as many.
    pub uneven: Vec<usize>,
    /// So many of a dot are colours; the others tell what of it is there.
    pub colours: usize,
    pub is_table: bool,
    /// Fractions of light, and not of ink.
    pub is_light: bool,
    /// The lowest and the highest, where the numbers were measured and not meant for a screen.
    pub ends: Option<(f64, f64)>,
}

impl Reading {
    pub fn of(parts: &[Part], form: Form, bits: usize, hue: Hue, is_table: bool) -> Self {
        let is_light = form == Form::Fraction && matches!(hue, Hue::Grey | Hue::Lights);
        let mut reading = Self { form, bits, uneven: Vec::new(), colours: hue.numbers(), is_table, is_light, ends: None };
        let can_be_measured = hue == Hue::Grey && !is_table && bits.is_multiple_of(8);
        if !can_be_measured || form == Form::Whole && bits < 32 {
            return reading;
        }
        let numbers = || {
            let lines = parts.iter().flat_map(|part| part.data.chunks_exact(bits / 8));
            lines.map(|bytes| value(form, bytes)).filter(|number| number.is_finite())
        };
        let ends = numbers().fold((f64::MAX, f64::MIN), |(low, high), number| (low.min(number), high.max(number)));
        let is_measured = match form {
            Form::Signed => true,
            // Counts of something: as shares of the highest number there is, all of them would be black.
            Form::Whole => ends.1 < 2_f64.powi(bits as i32 - 8),
            Form::Fraction => {
                let (all, bright) =
                    numbers().fold((0_usize, 0_usize), |(all, bright), n| (all + 1, bright + usize::from(n > 1.0)));
                bright * 2 > all
            }
        };
        if is_measured {
            reading.ends = Some(ends);
            reading.is_light = false;
        }
        reading
    }

    /// Of each number that is made.
    pub fn bytes(&self) -> usize {
        if self.bits <= 8 { 1 } else { 2 }
    }

    /// Whether the numbers are what is wanted already.
    pub fn is_done(&self) -> bool {
        self.form == Form::Whole && matches!(self.bits, 8 | 16) && self.uneven.is_empty()
    }

    /// Reads `count` numbers of a line that begins with this channel of so many; says whether some light was brighter than white.
    pub fn line(&self, line: &[u8], (first, step): (usize, usize), count: usize, to: &mut Vec<u8>) -> bool {
        if self.is_done() {
            to.extend_from_slice(&line[..count * self.bits / 8]);
        } else if self.form == Form::Whole && self.bits <= 32 && self.ends.is_none() {
            self.bits_of(line, count, to);
        } else {
            return self.values(line, (first, step), count, to);
        }
        false
    }

    /// Whole numbers close together.
    fn bits_of(&self, line: &[u8], count: usize, to: &mut Vec<u8>) {
        let (mut held, mut has) = (0_u64, 0);
        let mut bytes = line.iter();
        for at in 0..count {
            let bits = if self.uneven.is_empty() { self.bits } else { self.uneven[at % self.uneven.len()] };
            while has < bits {
                held = held << 8 | u64::from(bytes.next().copied().unwrap_or_default());
                has += 8;
            }
            has -= bits;
            let most = (1_u64 << bits) - 1;
            let number = held >> has & most;
            match (self.is_table, self.bytes()) {
                (true, 1) => to.push(number as u8),
                (true, _) => put(to, number as u32),
                (_, 1) => to.push(((number * 255 + most / 2) / most) as u8),
                _ => put(to, ((number * 65535 + most / 2) / most) as u32),
            }
        }
    }

    fn values(&self, line: &[u8], (first, step): (usize, usize), count: usize, to: &mut Vec<u8>) -> bool {
        /// Less than this over white is the rounding of a program.
        const BRIGHT: f64 = 1.004;
        let mut is_bright = false;
        let highest = match self.form {
            Form::Fraction => 1.0,
            Form::Signed => 2_f64.powi(self.bits as i32 - 1) - 1.0,
            Form::Whole => 2_f64.powi(self.bits as i32) - 1.0,
        };
        for (at, bytes) in line.chunks_exact(self.bits / 8).take(count).enumerate() {
            let number = value(self.form, bytes);
            let number = if number.is_nan() { 0.0 } else { number };
            let is_colour = first + at % step < self.colours;
            let number = match self.ends {
                Some((low, high)) if is_colour => (number - low) / (high - low).max(f64::MIN_POSITIVE),
                _ => number / highest,
            };
            let is_light = self.is_light && is_colour;
            is_bright |= is_light && number > BRIGHT;
            let number = if is_light { f64::from(profile::on_screen(number as f32)) } else { number };
            match self.bytes() {
                1 => to.push((number.clamp(0.0, 1.0) * 255.0).round() as u8),
                _ => put(to, (number.clamp(0.0, 1.0) * 65535.0).round() as u32),
            }
        }
        is_bright
    }
}

/// The lower two bytes.
fn put(row: &mut Vec<u8>, number: u32) {
    row.extend(&number.to_be_bytes()[2..]);
}

fn value(form: Form, bytes: &[u8]) -> f64 {
    let all = bytes.iter().fold(0_u64, |all, &byte| all << 8 | u64::from(byte));
    match form {
        Form::Whole => all as f64,
        Form::Signed => {
            let spare = 64 - bytes.len() * 8;
            ((all << spare).cast_signed() >> spare) as f64
        }
        Form::Fraction => fraction(bytes),
    }
}

/// A fraction of two, three, four or eight bytes.
fn fraction(bytes: &[u8]) -> f64 {
    let all = bytes.iter().fold(0_u64, |all, &byte| all << 8 | u64::from(byte));
    let (places, shift) = match bytes.len() {
        2 => (10, 15),
        3 => (16, 63),
        4 => return f64::from(f32::from_bits(all as u32)),
        _ => return f64::from_bits(all),
    };
    let sign = if all >> (bytes.len() * 8 - 1) == 1 { -1.0 } else { 1.0 };
    let power = (all >> places & (2 * shift + 1)) as i32;
    let rest = (all & ((1 << places) - 1)) as f64 / f64::from(1_u32 << places);
    let shift = shift as i32;
    sign * match power {
        0 => rest * 2_f64.powi(1 - shift),
        _ if power == 2 * shift + 1 => f64::NAN,
        _ => (1.0 + rest) * 2_f64.powi(power - shift),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractions_of_every_length_are_read() {
        assert_eq!(fraction(&[0x3C, 0x00]), 1.0);
        assert_eq!(fraction(&[0xB8, 0x00]), -0.5);
        assert_eq!(fraction(&[0x3F, 0x80, 0x00]), 1.5);
        assert_eq!(fraction(&0.75_f32.to_be_bytes()), 0.75);
        assert_eq!(fraction(&0.75_f64.to_be_bytes()), 0.75);
        assert!(fraction(&[0x7C, 0x00]).is_nan());
        assert_eq!(value(Form::Signed, &[0xFF, 0xFE]), -2.0);
    }

    #[test]
    fn numbers_of_uneven_length_are_read() {
        let mut reading = Reading::of(&[], Form::Whole, 6, Hue::Lights, false);
        reading.uneven = vec![5, 6, 5];
        let mut to = Vec::new();
        reading.line(&[0b1111_1000, 0b0001_0000], (0, 3), 3, &mut to);
        assert_eq!(to, [255, 0, 132]);
    }
}
