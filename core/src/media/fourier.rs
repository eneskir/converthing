//! Takes a moment of a sound apart into its tones, and puts them together again.

use std::f32::consts::TAU;
use std::ops::{Add, Mul, Sub};

/// How many samples a moment has.
pub const SPAN: usize = 2048;
/// The tones of a moment, from none at all to the highest that its samples can hold.
pub const TONES: usize = SPAN / 2 + 1;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tone {
    pub re: f32,
    pub im: f32,
}

impl Tone {
    pub fn strength(self) -> f32 {
        self.re.hypot(self.im)
    }

    pub fn power(self) -> f32 {
        self.re * self.re + self.im * self.im
    }

    /// With the same phase and another strength.
    pub fn at(self, strength: f32) -> Self {
        let own = self.strength();
        if own > f32::MIN_POSITIVE { self * (strength / own) } else { Self { re: strength, im: 0.0 } }
    }

    fn mirrored(self) -> Self {
        Self { im: -self.im, ..self }
    }
}

impl Add for Tone {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self { re: self.re + other.re, im: self.im + other.im }
    }
}

impl Sub for Tone {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        Self { re: self.re - other.re, im: self.im - other.im }
    }
}

impl Mul for Tone {
    type Output = Self;
    fn mul(self, other: Self) -> Self {
        Self { re: self.re * other.re - self.im * other.im, im: self.re * other.im + self.im * other.re }
    }
}

impl Mul<f32> for Tone {
    type Output = Self;
    fn mul(self, by: f32) -> Self {
        Self { re: self.re * by, im: self.im * by }
    }
}

pub struct Fourier {
    turns: Vec<Tone>,
    /// Fades a moment in and out, so that its edges are no sound of their own.
    pub fade: Vec<f32>,
}

impl Fourier {
    pub fn new() -> Self {
        let angle = |step: usize| TAU * step as f32 / SPAN as f32;
        let turns = (0..SPAN / 2).map(|step| Tone { re: angle(step).cos(), im: -angle(step).sin() }).collect();
        Self { turns, fade: (0..SPAN).map(|step| 0.5 - 0.5 * angle(step).cos()).collect() }
    }

    fn run(&self, data: &mut [Tone; SPAN]) {
        for at in 0..SPAN {
            let other = at.reverse_bits() >> (usize::BITS - SPAN.ilog2());
            if at < other {
                data.swap(at, other);
            }
        }
        let mut half = 1;
        while half < SPAN {
            let step = SPAN / 2 / half;
            for part in data.chunks_exact_mut(2 * half) {
                let (low, high) = part.split_at_mut(half);
                for ((low, high), turn) in low.iter_mut().zip(high).zip(self.turns.iter().step_by(step)) {
                    let turned = *high * *turn;
                    (*low, *high) = (*low + turned, *low - turned);
                }
            }
            half *= 2;
        }
    }

    /// The tones of two moments, which cost no more than one.
    pub fn apart(&self, moments: [&[f32]; 2], tones: [&mut [Tone]; 2]) {
        let mut data = [Tone::default(); SPAN];
        for (((tone, first), second), fade) in data.iter_mut().zip(moments[0]).zip(moments[1]).zip(&self.fade) {
            *tone = Tone { re: first * fade, im: second * fade };
        }
        self.run(&mut data);
        let [first, second] = tones;
        for (at, (first, second)) in first.iter_mut().zip(second).enumerate() {
            let (tone, mirror) = (data[at], data[(SPAN - at) % SPAN].mirrored());
            *first = (tone + mirror) * 0.5;
            let other = (tone - mirror) * 0.5;
            *second = Tone { re: other.im, im: -other.re };
        }
    }

    /// Two moments out of their tones, not faded.
    pub fn together(&self, tones: [&[Tone]; 2]) -> [[f32; SPAN]; 2] {
        // Turned around twice, forward is backward.
        let mut data = [Tone::default(); SPAN];
        for (at, (&first, &second)) in tones[0].iter().zip(tones[1]).enumerate() {
            let quarter = |tone: Tone| Tone { re: -tone.im, im: tone.re };
            data[at] = (first + quarter(second)).mirrored();
            if at > 0 && at < SPAN / 2 {
                data[SPAN - at] = (first.mirrored() + quarter(second.mirrored())).mirrored();
            }
        }
        self.run(&mut data);
        let share = 1.0 / SPAN as f32;
        [data.map(|tone| tone.re * share), data.map(|tone| -tone.im * share)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pure_tone_is_found_where_it_is() {
        let fourier = Fourier::new();
        let wave = |tone: usize| (0..SPAN).map(|at| (TAU * (tone * at % SPAN) as f32 / SPAN as f32).sin()).collect::<Vec<_>>();
        let (mut first, mut second) = (vec![Tone::default(); TONES], vec![Tone::default(); TONES]);
        fourier.apart([&wave(100), &wave(700)], [&mut first, &mut second]);
        for (tones, at) in [(first, 100), (second, 700)] {
            let loudest = (0..TONES).max_by(|&a, &b| tones[a].strength().total_cmp(&tones[b].strength()));
            assert_eq!(loudest, Some(at));
            assert!((tones[at].strength() - SPAN as f32 / 4.0).abs() < 0.1, "{}", tones[at].strength());
            assert!(tones[at + 5].strength() < 0.1);
        }
    }

    #[test]
    fn what_was_taken_apart_comes_together_again() {
        let fourier = Fourier::new();
        let noise = |seed: usize| (0..SPAN).map(|at| ((at * seed * 7919) % 1009) as f32 / 504.5 - 1.0).collect::<Vec<_>>();
        let moments = [noise(3), noise(11)];
        let (mut first, mut second) = (vec![Tone::default(); TONES], vec![Tone::default(); TONES]);
        fourier.apart([&moments[0], &moments[1]], [&mut first, &mut second]);
        for (made, moment) in fourier.together([&first, &second]).iter().zip(&moments) {
            for ((made, was), fade) in made.iter().zip(moment).zip(&fourier.fade) {
                assert!((made - was * fade).abs() < 1e-4, "{made} {was}");
            }
        }
    }
}
