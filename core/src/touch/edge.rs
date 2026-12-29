//! Where what is shown meets its background, a dot holds colours of both. Those of the background are taken out of it, or a
//! light edge would stay around everything that stood before a light wall.
//!
//! The colours of both sides are found by looking around each dot, as in «Approximate Fast Foreground Colour Estimation»
//! (Forte, 2021): first widely, then closely.

const COLOURS: usize = 3;
/// Wide and soft, so a smaller picture is enough to find them.
const LONGEST: usize = 1200;

/// One value between 0 and 1 for each dot.
pub struct Plane {
    pub width: usize,
    pub height: usize,
    pub values: Vec<f32>,
}

impl Plane {
    /// Between its dots, for the dot at this place of a picture that is so many times as large.
    fn at(&self, x: f32, y: f32) -> f32 {
        let place = |at: f32, length: usize| {
            let at = at.clamp(0.0, (length - 1) as f32);
            (at as usize, (at as usize + 1).min(length - 1), at.fract())
        };
        let ((left, right, across), (top, bottom, down)) = (place(x, self.width), place(y, self.height));
        let row = |y: usize| self.values[y * self.width + left] * (1.0 - across) + self.values[y * self.width + right] * across;
        row(top) * (1.0 - down) + row(bottom) * down
    }

    /// For the middle of this dot of a picture of this size, which shows the same.
    fn of(&self, (x, y): (usize, usize), (width, height): (usize, usize)) -> f32 {
        let place = |at: usize, own: usize, other: usize| (at as f32 + 0.5) * own as f32 / other as f32 - 0.5;
        self.at(place(x, self.width, width), place(y, self.height, height))
    }

    /// The mean of what is around each dot.
    fn blurred(&self, radius: usize) -> Self {
        let turned = Self { width: self.height, height: self.width, values: rows(&self.values, self.width, radius) };
        Self { width: self.width, height: self.height, values: rows(&turned.values, turned.width, radius) }
    }
}

/// The means along the rows, with the rows as columns.
fn rows(values: &[f32], width: usize, radius: usize) -> Vec<f32> {
    let height = values.len() / width;
    let mut turned = vec![0.0; values.len()];
    for (y, row) in values.chunks_exact(width).enumerate() {
        let mut sum = row.iter().take(radius).map(|&value| f64::from(value)).sum::<f64>();
        for x in 0..width {
            sum += row.get(x + radius).map_or(0.0, |&value| f64::from(value));
            let count = (x + radius + 1).min(width) - x.saturating_sub(radius);
            turned[x * height + y] = (sum / count as f64) as f32;
            sum -= if x >= radius { f64::from(row[x - radius]) } else { 0.0 };
        }
    }
    turned
}

/// The network is never wholly sure, but nearly is enough.
pub fn sure(share: f32) -> f32 {
    const UNSURE: f32 = 0.02;
    ((share - UNSURE) / (1.0 - 2.0 * UNSURE)).clamp(0.0, 1.0)
}

/// Adds the dots to `pam`: these colours, with what could be seen of them before and what belongs to `mask`.
pub fn join(colours: &[u8], size: (usize, usize), own: Option<&Plane>, mask: Option<&Plane>, pam: &mut Vec<u8>) {
    let sides = mask.map(|mask| Sides::of(colours, size, mask));
    for y in 0..size.1 {
        for x in 0..size.0 {
            let at = (y * size.0 + x) * COLOURS;
            let mut dot = [colours[at], colours[at + 1], colours[at + 2]];
            let share = mask.map_or(1.0, |mask| mask.of((x, y), size));
            if let Some(sides) = sides.as_ref().filter(|_| share < 1.0) {
                for (plane, value) in dot.iter_mut().enumerate() {
                    let [fore, back] = sides.0[plane].each_ref().map(|side| side.of((x, y), size));
                    let missing = f32::from(*value) / 255.0 - share * fore - (1.0 - share) * back;
                    *value = ((fore + share * missing).clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
            let seen = share * own.map_or(1.0, |own| own.of((x, y), size));
            let seen = (seen * 255.0).round() as u8;
            // What nobody sees is the same everywhere, which packs well.
            pam.extend_from_slice(&if seen == 0 { [0; 4] } else { [dot[0], dot[1], dot[2], seen] });
        }
    }
}

/// For each colour, that of what is shown and that of the background.
struct Sides([[Plane; 2]; COLOURS]);

impl Sides {
    fn of(colours: &[u8], (wide, high): (usize, usize), mask: &Plane) -> Self {
        const WIDELY: usize = 13;
        const CLOSELY: usize = 200;
        const LITTLE: f32 = 1e-8;
        /// What is nearly sure counts far more than what is half the wall itself: it leaves a quarter of the wall in soft edges.
        const SURE: i32 = 4;
        let step = wide.max(high).div_ceil(LONGEST).max(1);
        let (width, height) = (wide.div_ceil(step), high.div_ceil(step));
        let small = (width, height);
        let plane = |value: &dyn Fn(usize, usize) -> f32| Plane {
            width,
            height,
            values: (0..width * height).map(|at| value(at % width, at / width)).collect(),
        };
        let shares = plane(&|x, y| mask.of((x, y), small));
        let longest = width.max(height);
        Self([0, 1, 2].map(|colour| {
            let seen = plane(&|x, y| f32::from(colours[(y * step * wide + x * step) * COLOURS + colour]) / 255.0);
            let (mut fore, mut back) = (plane(&|x, y| seen.values[y * width + x]), plane(&|x, y| seen.values[y * width + x]));
            for radius in [longest / WIDELY, longest / CLOSELY] {
                let radius = radius.max(1);
                let mean = |side: &Plane, share: &dyn Fn(f32) -> f32| {
                    let shares = Plane { width, height, values: shares.values.iter().map(|&value| share(value)).collect() };
                    let parts = side.values.iter().zip(&shares.values).map(|(value, share)| value * share).collect();
                    let (parts, whole) = (Plane { width, height, values: parts }.blurred(radius), shares.blurred(radius));
                    let far = side.blurred(radius);
                    let values = parts.values.iter().zip(&whole.values).zip(far.values);
                    values.map(|((part, whole), far)| if *whole > LITTLE { part / whole } else { far }).collect::<Vec<_>>()
                };
                let (near, behind) = (mean(&fore, &|share| share.powi(SURE)), mean(&back, &|share| (1.0 - share).powi(SURE)));
                for at in 0..width * height {
                    let share = shares.values[at];
                    let missing = seen.values[at] - share * near[at] - (1.0 - share) * behind[at];
                    fore.values[at] = (near[at] + share * missing).clamp(0.0, 1.0);
                    back.values[at] = behind[at];
                }
            }
            [fore, back]
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mean_counts_only_what_is_there() {
        let plane = Plane { width: 3, height: 1, values: vec![0.0, 3.0, 6.0] };
        assert_eq!(plane.blurred(1).values, [1.5, 3.0, 4.5]);
        assert_eq!(plane.blurred(9).values, [3.0; 3]);
    }

    #[test]
    fn the_wall_behind_leaves_the_edge() {
        // Red before white, with a soft edge between them.
        let (width, height) = (60, 40);
        let share = |x: usize| ((x as f32 - 24.0) / 3.0).clamp(0.0, 1.0);
        let mask = Plane { width, height, values: (0..width * height).map(|at| share(at % width)).collect() };
        let dot = |x: usize| [1.0, 1.0 - share(x), 1.0 - share(x)].map(|value| (value * 255.0).round() as u8);
        let colours: Vec<u8> = (0..width * height).flat_map(|at| dot(at % width)).collect();
        let mut pam = Vec::new();
        join(&colours, (width, height), None, Some(&mask), &mut pam);
        let row = &pam.as_chunks::<4>().0[20 * width..21 * width];
        assert_eq!((row[5], row[50]), ([0; 4], [255, 0, 0, 255]));
        assert!(row.iter().filter(|dot| dot[3] > 60).all(|dot| dot[0] > 250 && dot[1] < 12 && dot[2] < 12), "{row:?}");
    }
}
