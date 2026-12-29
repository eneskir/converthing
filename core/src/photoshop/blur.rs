//! Softens edges and measures how far dots lie from them, for effects and masks. The sheets hold one number for each dot.

use crate::hands::fill;

/// Blurs with boxes of this reach to each side, one after the other: rows first, then columns. Beyond the sheet its last
/// dots go on.
pub fn soften(dots: &mut Vec<f32>, width: usize, reaches: &[f32]) {
    if reaches.iter().all(|reach| *reach <= 0.0) || dots.is_empty() {
        return;
    }
    let height = dots.len() / width.max(1);
    for length in [width, height] {
        fill(dots, length, |_, row| {
            let mut before = vec![0.0; row.len()];
            for &reach in reaches {
                before.copy_from_slice(row);
                average(&before, row, reach);
            }
        });
        *dots = turned(dots, length);
    }
}

/// Like the box a curve of this width at half of a bell: three boxes come near to one.
pub fn bell(sigma: f32) -> [f32; 3] {
    [((4.0 * sigma * sigma + 1.0).sqrt() - 1.0) / 2.0; 3]
}

/// The mean of each number and those around it; the outermost count as far as the reach takes them in.
fn average(from: &[f32], to: &mut [f32], reach: f32) {
    let whole = reach as usize;
    let part = reach - whole as f32;
    let last = from.len() - 1;
    let at = |place: isize| from[place.clamp(0, last as isize) as usize];
    let whole_ = whole as isize;
    let mut sum: f64 = (-whole_..=whole_).map(|place| f64::from(at(place))).sum();
    let all = 1.0 / (2.0 * f64::from(reach) + 1.0);
    for (place, to) in (0..).zip(to) {
        let ends = f64::from(at(place - whole_ - 1)) + f64::from(at(place + whole_ + 1));
        *to = ((sum + ends * f64::from(part)) * all) as f32;
        sum += f64::from(at(place + whole_ + 1)) - f64::from(at(place - whole_));
    }
}

/// Rows become columns.
pub fn turned<T: Copy + Default + Send + Sync>(dots: &[T], width: usize) -> Vec<T> {
    let height = dots.len() / width.max(1);
    let mut turned = vec![T::default(); dots.len()];
    fill(&mut turned, height, |x, column| {
        column.iter_mut().enumerate().for_each(|(y, dot)| *dot = dots[y * width + x]);
    });
    turned
}

/// The shape with this much around it.
pub fn grown(cover: &[f32], width: usize, by: f32) -> Vec<f32> {
    let mut grown = cover.to_vec();
    // The next dot may be hardly covered and hide a better one behind it, so those that are covered more count again.
    for least in [0.01, 0.5, 0.999] {
        let nearest = nearest_to(cover, width, least);
        fill(&mut grown, width, |y, row| {
            for (dot, (far, from)) in row.iter_mut().zip(&nearest[y * width..]) {
                if *far < FAR {
                    *dot = (by + cover[*from as usize] - far.sqrt()).clamp(*dot, 1.0);
                }
            }
        });
    }
    grown
}

/// How deep each dot lies in the shape, in dots; the nearest ones outside have 0, and those further out less than that.
/// `rough` counts whole dots.
pub fn depths(cover: &[f32], width: usize, rough: bool) -> Vec<f32> {
    if rough {
        let whole: Vec<_> = cover.iter().map(|cover| if *cover >= 0.5 { 1.0 } else { 0.0 }).collect();
        return depths(&whole, width, false);
    }
    let clear: Vec<_> = cover.iter().map(|cover| 1.0 - cover).collect();
    let whole = cover.to_vec();
    let mut inside = vec![f32::MAX; cover.len()];
    let mut outside = vec![f32::MAX; cover.len()];
    // As above, a dot that is hardly covered may hide a better one behind it.
    for least in [0.004, 0.25, 0.5, 0.75, 0.998] {
        for (of, best) in [(&clear, &mut inside), (&whole, &mut outside)] {
            let nearest = nearest_to(of, width, least);
            for (best, (far, from)) in best.iter_mut().zip(&nearest) {
                *best = best.min(far.sqrt() - of[*from as usize]);
            }
        }
    }
    let depth = |((cover, inside), outside): ((&f32, f32), f32)| match *cover {
        cover if cover >= 0.998 => inside + 1.0,
        cover if cover <= 0.002 => -outside,
        cover => cover,
    };
    cover.iter().zip(inside).zip(outside).map(depth).collect()
}

/// Further than any picture is wide, squared.
const FAR: f32 = 1e12;

/// For each dot the nearest one that is covered so much: the square of the way to it, and its number.
fn nearest_to(cover: &[f32], width: usize, least: f32) -> Vec<(f32, u32)> {
    let height = cover.len() / width.max(1);
    let far = |(at, cover): (usize, &f32)| (if *cover >= least { 0.0 } else { FAR }, at as u32);
    let mut dots: Vec<_> = cover.iter().enumerate().map(far).collect();
    for length in [width, height] {
        fill(&mut dots, length, |_, row| nearest(row));
        dots = turned(&dots, length);
    }
    dots
}

/// The least of each number plus the square of the way to it (Felzenszwalb and Huttenlocher).
fn nearest(row: &mut [(f32, u32)]) {
    let from = row.to_vec();
    let height = |at: usize| f64::from(from[at].0) + (at * at) as f64;
    // The bows that lie lowest somewhere, and where each begins to.
    let (mut bows, mut begins): (Vec<usize>, Vec<f64>) = (Vec::new(), Vec::new());
    for at in (0..from.len()).filter(|at| from[*at].0 < FAR) {
        loop {
            let Some(&last) = bows.last() else {
                begins.push(f64::NEG_INFINITY);
                break;
            };
            let cross = (height(at) - height(last)) / (2 * (at - last)) as f64;
            if cross > begins[bows.len() - 1] {
                begins.push(cross);
                break;
            }
            bows.pop();
            begins.pop();
        }
        bows.push(at);
    }
    let mut bow = 0;
    for (at, to) in row.iter_mut().enumerate().filter(|_| !bows.is_empty()) {
        while bow + 1 < bows.len() && begins[bow + 1] < at as f64 {
            bow += 1;
        }
        let (far, number) = from[bows[bow]];
        *to = ((at.abs_diff(bows[bow]) as f64).powi(2) as f32 + far, number);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blur_keeps_the_sum_and_a_distance_is_round() {
        let (width, height) = (41, 31);
        let mut dots = vec![0.0; width * height];
        dots[15 * width + 20] = 1.0;
        let far = nearest_to(&dots, width, 1.0);
        assert!([15 * width + 25, 19 * width + 23].iter().all(|at| far[*at] == (25.0, 15 * width as u32 + 20)));
        let wide = grown(&dots, width, 3.0);
        assert!(wide[15 * width + 23] > 0.99 && wide[15 * width + 24] < 0.01 && wide[17 * width + 21] > 0.99);
        dots[15 * width + 21] = 0.25;
        let wide = grown(&dots, width, 3.0);
        assert!((wide[15 * width + 24] - 0.25).abs() < 1e-3 && wide[15 * width + 23] > 0.99);
        dots[15 * width + 21] = 0.0;
        soften(&mut dots, width, &bell(2.5));
        assert!((dots.iter().sum::<f32>() - 1.0).abs() < 1e-3);
        assert!((dots[15 * width + 17] - dots[12 * width + 20]).abs() < 1e-6);
        let wide: f32 =
            (0..width).map(|x| (0..height).map(|y| dots[y * width + x]).sum::<f32>() * (x as f32 - 20.0).powi(2)).sum();
        assert!((wide.sqrt() - 2.5).abs() < 0.05, "{}", wide.sqrt());
    }
}
