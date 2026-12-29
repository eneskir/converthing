//! Lays lines across a picture, and reads the bar codes they cross.

use std::collections::VecDeque;

use super::bars;
use crate::reader::Grey;

/// What the bar codes in a picture say, from the top.
pub fn bars_in(picture: &Grey) -> Vec<String> {
    /// In degrees. Most codes stand straight, and the others are looked for only when none does.
    const STRAIGHT: [f64; 2] = [0.0, 90.0];
    const LEANING: [f64; 10] = [15.0, 30.0, 45.0, 60.0, 75.0, 105.0, 120.0, 135.0, 150.0, 165.0];
    if picture.width.max(picture.height) < 40 {
        return Vec::new();
    }
    let found = along(picture, &STRAIGHT);
    let found = if found.is_empty() { along(picture, &LEANING) } else { found };
    found.into_iter().map(|found| found.text).collect()
}

struct Found {
    text: String,
    lines: usize,
    down: f64,
}

fn along(picture: &Grey, angles: &[f64]) -> Vec<Found> {
    /// Lines beside each other, over the whole picture.
    const LINES: usize = 90;
    /// One line can see a code in anything, but not twice the same.
    const LEAST: usize = 2;
    let (width, height) = (picture.width as f64, picture.height as f64);
    let half = width.hypot(height) / 2.0;
    let mut found: Vec<Found> = Vec::new();
    for angle in angles {
        let (down, right) = angle.to_radians().sin_cos();
        for line in 0..LINES {
            let aside = ((line as f64 + 0.5) / LINES as f64 * 2.0 - 1.0) * half;
            let middle = (width / 2.0 - down * aside, height / 2.0 + right * aside);
            let values = values(picture, middle, (right, down), half);
            if values.len() < 40 {
                continue;
            }
            let mut told: Vec<String> = Vec::new();
            for window in [8, 24, 80] {
                let mut runs = runs(&values, window);
                for _ in 0..2 {
                    for text in bars::read(&runs) {
                        if !told.contains(&text) {
                            told.push(text);
                        }
                    }
                    runs.reverse();
                }
            }
            for text in told {
                match found.iter_mut().find(|found| found.text == text) {
                    Some(found) => found.lines += 1,
                    None => found.push(Found { text, lines: 1, down: middle.1 }),
                }
            }
        }
    }
    found.retain(|found| found.lines >= LEAST);
    found.sort_by(|one, other| one.down.total_cmp(&other.down));
    found
}

/// The greys along a line, each the mean of a few beside each other, which takes out grain.
fn values(picture: &Grey, middle: (f64, f64), (right, down): (f64, f64), half: f64) -> Vec<f64> {
    let dot = |x: f64, y: f64| -> Option<f64> {
        let (x, y) = (x - 0.5, y - 0.5);
        if x < 0.0 || y < 0.0 {
            return None;
        }
        let (left, top) = (x as usize, y as usize);
        if left + 1 >= picture.width || top + 1 >= picture.height {
            return None;
        }
        let at = |x: usize, y: usize| f64::from(picture.dots[y * picture.width + x]);
        let (across, below) = (x.fract(), y.fract());
        let upper = at(left, top) * (1.0 - across) + at(left + 1, top) * across;
        let lower = at(left, top + 1) * (1.0 - across) + at(left + 1, top + 1) * across;
        Some(upper * (1.0 - below) + lower * below)
    };
    let steps = half as isize;
    let of = |step: isize| {
        let (x, y) = (middle.0 + right * step as f64, middle.1 + down * step as f64);
        let beside: [Option<f64>; 3] = [-1.5, 0.0, 1.5].map(|aside| dot(x - down * aside, y + right * aside));
        beside.into_iter().sum::<Option<f64>>().map(|sum| sum / 3.0)
    };
    (-steps..=steps).filter_map(of).collect()
}

/// The widths of dark and light in turn, dark first. What is dark is told by the darkest and the lightest around it.
fn runs(values: &[f64], window: usize) -> Vec<f64> {
    /// Less than this apart is one colour.
    const APART: f64 = 28.0;
    let least = extremes(values, window, |one, other| one <= other);
    let most = extremes(values, window, |one, other| one >= other);
    // Above zero is dark.
    let depth = |at: usize| {
        let (least, most) = (least[at], most[at]);
        if most - least < APART { -APART } else { (most + least) / 2.0 - values[at] }
    };
    // The first one is light. An empty dark one before it keeps the turns, from the other side as well.
    let mut runs = vec![0.0];
    let (mut is_dark, mut from) = (false, 0.0);
    let mut before = depth(0);
    for at in 1..values.len() {
        let here = depth(at);
        if (here > 0.0) != is_dark {
            // Where between the two dots it changes.
            let part = if here == before { 0.5 } else { (before / (before - here)).clamp(0.0, 1.0) };
            let edge = at as f64 - 1.0 + part;
            runs.push(edge - from);
            (is_dark, from) = (here > 0.0, edge);
        }
        before = here;
    }
    if is_dark {
        runs.push(values.len() as f64 - from);
    }
    runs
}

/// The first by `is_before` among the values around each place.
fn extremes(values: &[f64], window: usize, is_before: impl Fn(f64, f64) -> bool) -> Vec<f64> {
    let mut waiting: VecDeque<usize> = VecDeque::new();
    let mut out = Vec::with_capacity(values.len());
    let mut next = 0;
    for at in 0..values.len() {
        while next < values.len() && next <= at + window {
            while waiting.back().is_some_and(|&last| is_before(values[next], values[last])) {
                waiting.pop_back();
            }
            waiting.push_back(next);
            next += 1;
        }
        while waiting.front().is_some_and(|&first| first + window < at) {
            waiting.pop_front();
        }
        out.push(waiting.front().map_or(values[at], |&first| values[first]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A code in the middle of a grey sheet, turned, with soft edges.
    fn sheet(text: &str, dot: f64, degrees: f64) -> Grey {
        const SIDE: usize = 900;
        let bars = bars::of(text).unwrap();
        let length: f64 = bars.runs.iter().map(|&run| f64::from(run)).sum::<f64>() * dot;
        let mut edges = vec![0.0];
        bars.runs.iter().for_each(|&run| edges.push(edges[edges.len() - 1] + f64::from(run) * dot));
        let (sin, cos) = degrees.to_radians().sin_cos();
        let mut dots = Vec::with_capacity(SIDE * SIDE);
        for y in 0..SIDE {
            for x in 0..SIDE {
                let (mut sum, half) = (0.0, SIDE as f64 / 2.0);
                for part in 0..4 {
                    let (x, y) =
                        (x as f64 + 0.25 + f64::from(part % 2) * 0.5 - half, y as f64 + 0.25 + f64::from(part / 2) * 0.5 - half);
                    let (along, aside) = (x * cos + y * sin + length / 2.0, y * cos - x * sin);
                    let is_dark = aside.abs() < 70.0 && edges.partition_point(|&edge| edge <= along) % 2 == 1 && along < length;
                    sum += if is_dark { 60.0 } else { 190.0 };
                }
                dots.push((sum / 4.0) as u8);
            }
        }
        Grey { width: SIDE, height: SIDE, dots }
    }

    #[test]
    fn codes_are_found_whichever_way_they_lie() {
        for degrees in [0.0, 4.0, 33.0, 90.0, 180.0, 245.0] {
            assert_eq!(bars_in(&sheet("4006381333931", 3.0, degrees)), ["4006381333931"], "{degrees}");
        }
        assert_eq!(bars_in(&sheet("Shelf 12, left", 2.2, 0.0)), ["Shelf 12, left"]);
    }

    #[test]
    fn an_empty_sheet_says_nothing() {
        assert!(bars_in(&Grey { width: 300, height: 200, dots: vec![200; 60_000] }).is_empty());
    }
}
