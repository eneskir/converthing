//! JPG and WebP keep the colours in half the size. Simply halved, a red letter on black gets grey and frayed edges. Here
//! the halves are corrected until they look right once they are large again, and the light makes up for the rest.

use super::dots::{Dots, light_and_colours, red_green_blue};
use crate::hands::beside;

/// The light in full size and the two colours in half of it, all from -128 to 127.
pub struct Halves {
    /// Even, as the height is.
    pub width: usize,
    pub light: Vec<f32>,
    pub colours: [Vec<f32>; 2],
}

/// A few lines of it, as wide as the picture.
struct Strip {
    wide: usize,
    light: Vec<f32>,
    colours: [Vec<f32>; 2],
}

/// How often it is looked at again. After that the picture hardly changes.
const ROUNDS: usize = 4;

pub fn of(dots: Dots) -> Halves {
    /// Lines of colours that one hand takes at once, and those around them that it needs to see.
    const LINES: usize = 64;
    const AROUND: usize = ROUNDS + 1;
    let (width, height) = (dots.width.next_multiple_of(2), dots.height.next_multiple_of(2));
    let lines = height / 2;
    let strips = beside(lines.div_ceil(LINES), |number| {
        let (from, to) = (number * LINES, ((number + 1) * LINES).min(lines));
        let (first, last) = (from.saturating_sub(AROUND), (to + AROUND).min(lines));
        let mut strip = Strip::of(dots, width, first * 2, last * 2);
        let half = width / 2;
        for colour in &mut strip.colours {
            colour.truncate((to - first) * half);
            colour.drain(..(from - first) * half);
        }
        strip.light.truncate((to - first) * 2 * width);
        strip.light.drain(..(from - first) * 2 * width);
        strip
    });
    let mut whole = Halves { width, light: Vec::with_capacity(width * height), colours: [Vec::new(), Vec::new()] };
    for strip in strips {
        whole.light.extend(strip.light);
        for (whole, part) in whole.colours.iter_mut().zip(strip.colours) {
            whole.extend(part);
        }
    }
    whole
}

impl Strip {
    fn of(dots: Dots, wide: usize, from: usize, to: usize) -> Self {
        let first: Vec<[f32; 3]> = (from..to).flat_map(|y| (0..wide).map(move |x| dots.colours(x, y))).collect();
        let split: Vec<[f32; 3]> = first.iter().map(|&dot| light_and_colours(dot)).collect();
        let mut strip = Self {
            wide,
            light: split.iter().map(|dot| dot[0]).collect(),
            colours: [1, 2].map(|colour| halved(&split, colour, wide)),
        };
        let mut faults = split;
        for _ in 0..ROUNDS {
            for (at, fault) in faults.iter_mut().enumerate() {
                let seen = red_green_blue(strip.seen(at));
                *fault = light_and_colours([0, 1, 2].map(|colour| first[at][colour] - seen[colour]));
                // Of a difference, nothing is taken away.
                fault[0] += 128.0;
            }
            for (at, fault) in faults.iter().enumerate() {
                strip.light[at] = (strip.light[at] + fault[0]).clamp(-128.0, 127.0);
            }
            for (number, colour) in strip.colours.iter_mut().enumerate() {
                for (value, fault) in colour.iter_mut().zip(halved(&faults, number + 1, wide)) {
                    *value = (*value + fault).clamp(-128.0, 127.0);
                }
            }
        }
        strip
    }

    /// Light and colours of a dot as whoever opens the file sees them: nine parts of the nearest colour, three of each next
    /// to it and one of that across.
    fn seen(&self, at: usize) -> [f32; 3] {
        let (x, y) = (at % self.wide, at / self.wide);
        let half = self.wide / 2;
        let next = |place: usize, count: usize| {
            let near = place / 2;
            (near, if place.is_multiple_of(2) { near.saturating_sub(1) } else { (near + 1).min(count - 1) })
        };
        let ((x, beside), (y, across)) = (next(x, half), next(y, self.colours[0].len() / half));
        let [blue, red] = [0, 1].map(|colour| {
            let colour = &self.colours[colour];
            let value = |x: usize, y: usize| colour[y * half + x];
            (9.0 * value(x, y) + 3.0 * value(beside, y) + 3.0 * value(x, across) + value(beside, across)) / 16.0
        });
        [self.light[at], blue, red]
    }
}

fn halved(dots: &[[f32; 3]], colour: usize, wide: usize) -> Vec<f32> {
    let pairs = dots.chunks_exact(wide * 2).map(|two| two.split_at(wide));
    let four =
        |(one, other): (&[[f32; 3]], &[[f32; 3]])| (one[0][colour] + one[1][colour] + other[0][colour] + other[1][colour]) / 4.0;
    pairs.flat_map(|(upper, lower)| upper.chunks_exact(2).zip(lower.chunks_exact(2)).map(four)).collect()
}

impl Halves {
    /// As a WebP takes them: the light from 16 to 235, the colours from 16 to 240, and how much of each dot can be seen.
    pub fn for_a_webp(&self, dots: Dots) -> Vec<u8> {
        // It is as large as the picture was, and only the colours count a half dot as a whole one.
        let light = self.light.chunks_exact(self.width).take(dots.height).flat_map(|line| &line[..dots.width]);
        let mut bytes: Vec<u8> = light.map(|light| (16.0 + (light + 128.0) * 219.0 / 255.0).round() as u8).collect();
        for colour in &self.colours {
            bytes.extend(colour.iter().map(|colour| (128.0 + colour * 224.0 / 255.0).round() as u8));
        }
        if dots.depth == 4 {
            bytes.extend(dots.bytes.iter().skip(3).step_by(4));
        }
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How far the picture is from what it was, when it is only halved and when it is corrected.
    fn faults(width: usize, height: usize, bytes: &[u8]) -> [f32; 2] {
        let dots = Dots { width, height, depth: 3, bytes };
        let made = of(dots);
        let first: Vec<_> =
            (0..made.light.len() / made.width).flat_map(|y| (0..made.width).map(move |x| dots.colours(x, y))).collect();
        let split: Vec<_> = first.iter().map(|&dot| light_and_colours(dot)).collect();
        let plain = Strip {
            wide: made.width,
            light: split.iter().map(|dot| dot[0]).collect(),
            colours: [1, 2].map(|colour| halved(&split, colour, made.width)),
        };
        let made = Strip { wide: made.width, light: made.light, colours: made.colours };
        [plain, made].map(|strip| {
            let far = |(at, dot): (usize, &[f32; 3])| {
                let seen = red_green_blue(strip.seen(at));
                dot.iter().zip(seen).map(|(one, other)| (one - other).powi(2)).sum::<f32>()
            };
            first.iter().enumerate().map(far).sum::<f32>() / first.len() as f32
        })
    }

    #[test]
    fn thin_red_lines_on_black_stay_red() {
        // Higher than what one hand takes at once, and with odd sides.
        let (width, height) = (41, 203);
        let dot = |at: usize| if (at % width + at / width) % 7 < 2 { [230, 20, 30] } else { [0, 0, 0] };
        let bytes: Vec<u8> = (0..width * height).flat_map(dot).collect();
        let [plain, made] = faults(width, height, &bytes);
        assert!(made < plain * 0.7, "{made} {plain}");
    }

    #[test]
    fn grey_stays_as_it_is() {
        let bytes: Vec<u8> = (0..30 * 20).flat_map(|at| [(at * 7 % 256) as u8; 3]).collect();
        assert!(faults(30, 20, &bytes)[1] < 0.01);
    }

    #[test]
    fn a_webp_gets_as_many_values_as_it_counts() {
        let bytes = vec![255; 5 * 3 * 4];
        let dots = Dots { width: 5, height: 3, depth: 4, bytes: &bytes };
        let made = of(dots).for_a_webp(dots);
        assert_eq!(made.len(), 5 * 3 + 2 * 3 * 2 + 5 * 3);
        assert_eq!((made[0], made[15], made[27]), (235, 128, 255));
    }
}
