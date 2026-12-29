//! Which moment of a video shows best what is in it: sharp, light enough, with something to see, neither in a fade nor between two
//! scenes, and in the colours that most of the video has.

use crate::hands::beside;

/// What is known of one picture of a video.
pub struct Glimpse {
    /// The colours of large squares.
    squares: Vec<[f32; 3]>,
    /// How much of the video has each of a few colours.
    colours: Vec<f32>,
    /// How much of the change from dot to dot would go if it were blurred, from 0 to 1.
    sharp: f32,
    /// How much of it has something to see.
    detail: f32,
    /// How well it can be seen for its light, from 0 to 1.
    clear: f32,
}

/// Pictures that follow each other.
pub struct Look {
    pub glimpses: Vec<Glimpse>,
    /// So many of them a second.
    pub rate: f64,
    /// What is before the first or after the last is not known.
    pub is_part: bool,
}

const SHADES: usize = 6;

/// Of pictures of three bytes a dot that lie one after the other.
pub fn glimpses(dots: &[u8], (width, height): (usize, usize)) -> Vec<Glimpse> {
    let length = width * height * 3;
    if length == 0 {
        return Vec::new();
    }
    beside(dots.len() / length, |number| Glimpse::of(dots[number * length..][..length].as_chunks().0, width, height))
}

impl Glimpse {
    fn of(dots: &[[u8; 3]], width: usize, height: usize) -> Self {
        let squares = squares(dots, width, height);
        let lights: Vec<f32> = squares.iter().map(|&square| light(square)).collect();
        let mean = lights.iter().sum::<f32>() / lights.len().max(1) as f32;
        let spread = (lights.iter().map(|light| (light - mean).powi(2)).sum::<f32>() / lights.len().max(1) as f32).sqrt();
        let part = |value: f32| (value / 40.0).clamp(0.0, 1.0);
        let mut colours = vec![0.0; SHADES * SHADES * SHADES];
        for square in &squares {
            let place = square.iter().fold(0, |all, part| all * SHADES + (*part as usize * SHADES / 256).min(SHADES - 1));
            colours[place] += 1.0 / squares.len() as f32;
        }
        let greys: Vec<i32> = dots.iter().map(|dot| light(dot.map(f32::from)) as i32).collect();
        let (sharp, detail) = sharpness(&greys, width, height);
        Self { squares, colours, sharp, detail, clear: part(spread) * part(mean - 12.0) * part(250.0 - mean) }
    }

    fn apart(&self, other: &Self) -> f32 {
        let all = self.squares.iter().zip(&other.squares);
        all.map(|(one, other)| one.iter().zip(other).map(|(one, other)| (one - other).abs()).sum::<f32>()).sum::<f32>()
            / self.count()
    }

    fn count(&self) -> f32 {
        self.squares.len().max(1) as f32 * 3.0
    }

    /// How much of what changes from `before` to `after` is half done here.
    fn between(&self, before: &Self, after: &Self) -> f32 {
        let all = self.squares.iter().zip(before.squares.iter().zip(&after.squares));
        let off = |(now, (before, after)): (&[f32; 3], (&[f32; 3], &[f32; 3]))| {
            (0..3).map(|part| (2.0 * now[part] - before[part] - after[part]).abs()).sum::<f32>()
        };
        let off = all.map(off).sum::<f32>() / self.count();
        let apart = before.apart(after);
        if apart > 0.0 { (1.0 - off / apart).max(0.0) * apart } else { 0.0 }
    }

    fn shares(&self, colours: &[f32]) -> f32 {
        self.colours.iter().zip(colours).map(|(one, other)| one.min(*other)).sum()
    }
}

fn light([red, green, blue]: [f32; 3]) -> f32 {
    0.299 * red + 0.587 * green + 0.114 * blue
}

fn squares(dots: &[[u8; 3]], width: usize, height: usize) -> Vec<[f32; 3]> {
    const ACROSS: usize = 40;
    let side = (width / ACROSS).clamp(1, height.max(1));
    let (across, down) = (width / side, height / side);
    let mut squares = vec![[0.0; 3]; across * down];
    for (y, row) in dots.chunks_exact(width).take(down * side).enumerate() {
        for (x, dot) in row[..across * side].iter().enumerate() {
            let square = &mut squares[y / side * across + x / side];
            square.iter_mut().zip(dot).for_each(|(sum, part)| *sum += f32::from(*part));
        }
    }
    squares.iter().map(|square| square.map(|sum| sum / (side * side) as f32)).collect()
}

/// How much of the change from dot to dot would go if it were blurred, in the quarter of the picture that has most of it, and how
/// much of the picture has any.
fn sharpness(greys: &[i32], width: usize, height: usize) -> (f32, f32) {
    const SIDE: usize = 16;
    /// So far a blur reaches: over nine dots.
    const REACH: usize = 4;
    const DETAIL: f32 = 3.0;
    let (across, down) = (width / SIDE, height / SIDE);
    if across * down == 0 {
        return (0.0, 0.0);
    }
    // Of each block what goes and all there is.
    let mut blocks = vec![[0.0_f32; 2]; across * down];
    let at = |x: usize, y: usize| greys[y.min(height - 1) * width + x.min(width - 1)];
    for y in 0..down * SIDE {
        for x in 0..across * SIDE {
            let own = at(x, y);
            let beside = [at(x + 1, y), at(x, y + 1)].map(|next| (next - own).abs() as f32);
            let blurred =
                [at(x + REACH + 1, y) - at(x.saturating_sub(REACH), y), at(x, y + REACH + 1) - at(x, y.saturating_sub(REACH))]
                    .map(|change| change.abs() as f32 / (2 * REACH + 1) as f32);
            let block = &mut blocks[y / SIDE * across + x / SIDE];
            for (one, blurred) in beside.into_iter().zip(blurred) {
                block[0] += (one - blurred).max(0.0);
                block[1] += one;
            }
        }
    }
    let dots = (SIDE * SIDE) as f32;
    let detail = blocks.iter().filter(|block| block[1] / dots > DETAIL).count() as f32 / blocks.len() as f32;
    blocks.sort_by(|one, other| other[1].total_cmp(&one[1]));
    let best = &blocks[..blocks.len().div_ceil(4)];
    let [goes, all] = [0, 1].map(|part| best.iter().map(|block| block[part]).sum::<f32>());
    // A little change in every dot is noise.
    (goes / (all + dots * best.len() as f32), detail)
}

/// The colours that most of the pictures have in which there is something to see.
pub fn usual(looks: &[&Look]) -> Vec<f32> {
    const CLEAR: f32 = 0.2;
    let all = || looks.iter().flat_map(|look| &look.glimpses);
    let is_any = all().any(|glimpse| glimpse.clear > CLEAR);
    let mut usual = vec![0.0; SHADES * SHADES * SHADES];
    let mut count = 0.0_f32;
    for glimpse in all().filter(|glimpse| !is_any || glimpse.clear > CLEAR) {
        usual.iter_mut().zip(&glimpse.colours).for_each(|(sum, share)| *sum += share);
        count += 1.0;
    }
    usual.iter().map(|sum| sum / count.max(1.0)).collect()
}

/// Which look has the best picture, and which of its pictures it is.
pub fn best(looks: &[&Look], usual: &[f32]) -> Option<(usize, usize)> {
    let mut best = None;
    for (at, look) in looks.iter().enumerate() {
        for (number, worth) in look.worths(usual) {
            if best.is_none_or(|(_, most)| worth > most) {
                best = Some(((at, number), worth));
            }
        }
    }
    best.map(|(place, _)| place)
}

impl Look {
    fn worths(&self, usual: &[f32]) -> Vec<(usize, f32)> {
        /// In seconds: a dissolve takes longer, and a scene mostly too.
        const NEAR: f64 = 0.24;
        const SCENE: f64 = 2.0;
        /// So much of the colours the pictures of one scene have in common.
        const SAME: f32 = 0.6;
        let count = self.glimpses.len();
        let near = ((self.rate * NEAR).round() as usize).max(1);
        let scene = (self.rate * SCENE).round() as usize;
        // Of a part only those in the middle can be judged.
        let judged = if self.is_part && count > 2 * near { near..count - near } else { 0..count };
        let worth = |at: usize| {
            let own = &self.glimpses[at];
            let blend = if count > 2 * near {
                let middle = at.clamp(near, count - 1 - near);
                self.glimpses[middle].between(&self.glimpses[middle - near], &self.glimpses[middle + near])
            } else {
                0.0
            };
            let around = &self.glimpses[at.saturating_sub(scene)..(at + scene + 1).min(count)];
            let same = around.iter().filter(|other| own.shares(&other.colours) > SAME);
            let sharpest = same.map(|other| other.sharp).fold(own.sharp, f32::max).max(f32::EPSILON);
            let beside = [at.checked_sub(1), Some(at + 1)].into_iter().flatten().filter_map(|other| self.glimpses.get(other));
            let moves = beside.map(|other| own.apart(other)).fold(f32::MAX, f32::min) * (self.rate / 25.0) as f32;
            let moves = if count > 1 { moves } else { 0.0 };
            own.sharp.powi(2) * (own.sharp / sharpest).powi(OWN) / (1.0 + moves / STILL) / (1.0 + (blend / 3.0).powi(2))
                * own.clear.sqrt()
                * (own.detail / 0.5).clamp(0.02, 1.0).sqrt()
                * (0.5 + own.shares(usual))
        };
        judged.map(|at| (at, worth(at))).collect()
    }
}

/// How much it counts that another picture of the same scene is sharper, and the change from picture to picture that halves the
/// worth of one.
const OWN: i32 = 8;
const STILL: f32 = 3.0;

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: usize = 160;
    const HIGH: usize = 96;

    /// Boards of light and dark, blurred over so many dots and moved by so many.
    fn picture(blur: usize, moved: usize, light: f32) -> Vec<u8> {
        let board = |x: usize, y: usize| if (x / 12 + y / 12).is_multiple_of(2) { 220.0 } else { 60.0 + (x % 50) as f32 };
        let mut dots = Vec::new();
        for y in 0..HIGH {
            for x in 0..WIDE {
                let sum: f32 = (0..=blur).map(|step| board(x + moved + step, y)).sum();
                dots.extend([(sum / (blur + 1) as f32 * light) as u8; 3]);
            }
        }
        dots
    }

    fn chosen(pictures: &[Vec<u8>]) -> usize {
        let look = Look { glimpses: glimpses(&pictures.concat(), (WIDE, HIGH)), rate: 12.5, is_part: false };
        best(&[&look], &usual(&[&look])).unwrap().1
    }

    #[test]
    fn the_sharp_one_is_chosen() {
        let blurs = [9, 7, 5, 3, 0, 4, 6, 8, 9, 9];
        assert_eq!(chosen(&blurs.map(|blur| picture(blur, 0, 1.0))), 4);
    }

    #[test]
    fn black_and_fades_are_passed_over() {
        let mut pictures = vec![vec![0; WIDE * HIGH * 3]; 12];
        pictures.extend((1..12).map(|step| picture(0, 0, step as f32 / 12.0)));
        pictures.extend((0..12).map(|_| picture(0, 0, 1.0)));
        assert!(chosen(&pictures) >= 22, "{}", chosen(&pictures));
    }

    #[test]
    fn nothing_is_chosen_out_of_nothing() {
        assert_eq!(best(&[], &usual(&[])), None);
        assert_eq!(glimpses(&[], (0, 0)).len(), 0);
        assert_eq!(chosen(&[vec![0; WIDE * HIGH * 3]]), 0);
        assert_eq!(glimpses(&[9; 27], (3, 3)).len(), 1);
    }
}
