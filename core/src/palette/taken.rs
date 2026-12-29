//! The colours of a picture, as a designer would pick them: those that fill it, and the small ones that catch the eye.

use std::collections::HashMap;
use std::path::Path;

use crate::error::{Error, Result};
use crate::kind::Kind;
use crate::media;

use super::sheets::{of_ok, to_ok};
use super::{Colour, Palette, Swatch, names};
use crate::profile;

/// So many colours a palette has at most, and dots are looked at along each side.
const MOST: usize = 8;
const LONGEST: usize = 400;
/// Colours so near to each other are shades of one; the numbers are those of Oklab.
const REACH: f32 = 0.045;
/// Around a colour that was picked so many others go with it.
const ROOM: f32 = 0.083;

/// Dots of nearly the same colour, together: which it is, and how much of the picture they fill.
struct Cell {
    colour: [f32; 3],
    share: f32,
}

pub fn of(input: &Path, from: Kind) -> Result<Palette> {
    let (width, dots) = media::sample(input, from, LONGEST)?;
    let found = picked(&cells(&dots, width));
    if found.is_empty() {
        return Err(Error::Lacks("colour"));
    }
    let plain = |colour: [f32; 3]| Colour::Rgb(of_ok(colour).map(|light| (profile::on_screen(light) * 255.0).round() / 255.0));
    let mut swatches: Vec<_> = found.into_iter().map(|colour| Swatch::plain("", plain(colour))).collect();
    names::give(&mut swatches);
    Ok(Palette { swatches, ..Palette::default() })
}

fn off(one: &[f32; 3], other: &[f32; 3]) -> f32 {
    one.iter().zip(other).map(|(one, other)| (one - other) * (one - other)).sum()
}

/// Dots on an edge are a mixture of what lies beside them, and count for little.
fn cells(dots: &[[u8; 4]], width: usize) -> Vec<Cell> {
    const STEP: usize = 2;
    const EDGE: f32 = 0.09;
    const LEAST: f32 = 1e-3;
    const SIDE: f32 = 0.02;
    /// Whoever sees through more than half of a dot sees another colour.
    const SEEN: u8 = 128;
    let height = dots.len() / width.max(1);
    let seen: Vec<_> = dots.iter().map(|dot| to_ok([dot[0], dot[1], dot[2]].map(|part| f32::from(part) / 255.0))).collect();
    let mut cells: HashMap<[i32; 3], ([f32; 3], f32)> = HashMap::new();
    let mut whole = 0.0;
    for (at, colour) in seen.iter().enumerate().filter(|(at, _)| dots[*at][3] >= SEEN) {
        let (x, y) = (at % width, at / width);
        let near = [
            (x >= STEP).then(|| at - STEP),
            (x + STEP < width).then_some(at + STEP),
            (y >= STEP).then(|| at - STEP * width),
            (y + STEP < height).then_some(at + STEP * width),
        ];
        let change = near.into_iter().flatten().map(|other| off(colour, &seen[other])).fold(0.0, f32::max);
        let weight = (-change / (EDGE * EDGE)).exp() + LEAST;
        let cell = cells.entry(colour.map(|part| (part / SIDE).round() as i32)).or_default();
        cell.0.iter_mut().zip(colour).for_each(|(sum, part)| *sum += part * weight);
        cell.1 += weight;
        whole += weight;
    }
    let mut cells: Vec<_> = cells.into_iter().collect();
    // The same picture always gives the same palette.
    cells.sort_unstable_by_key(|(place, _)| *place);
    cells.into_iter().map(|(_, (sum, weight))| Cell { colour: sum.map(|part| part / weight), share: weight / whole }).collect()
}

/// One colour after the other, each that says most of what is not said yet; the one that fills most comes first.
fn picked(cells: &[Cell]) -> Vec<[f32; 3]> {
    const FEWEST: f32 = 0.0015;
    /// Another shade of a colour that is there already has to fill more than something new.
    const NEW: f32 = 0.15;
    const FAR: f32 = 0.3;
    const TRIES: usize = 12;
    let near = |square: f32| (-square / (2.0 * (REACH / 2.0) * (REACH / 2.0))).exp();
    let mut left: Vec<f32> = cells.iter().map(|cell| cell.share).collect();
    let mut found: Vec<([f32; 3], f32)> = Vec::new();
    while found.len() < MOST {
        let worth = |cell: &Cell| {
            let around = |(other, left): (&Cell, &f32)| left * near(off(&cell.colour, &other.colour));
            let filled: f32 = cells.iter().zip(&left).map(around).sum();
            let away = found.iter().map(|(colour, _)| off(colour, &cell.colour)).fold(FAR * FAR, f32::min).sqrt();
            let least = FEWEST * (NEW / away.max(1e-6)).powi(2).max(1.0);
            let strong = cell.colour[1].hypot(cell.colour[2]).min(0.2);
            if filled < least { 0.0 } else { filled.powf(0.4) * (0.35 + strong * 3.0) * away }
        };
        let best = cells.iter().map(|cell| (worth(cell), cell)).max_by(|one, other| one.0.total_cmp(&other.0));
        let Some((_, best)) = best.filter(|(worth, _)| *worth > 0.0) else { break };
        // To the middle of what lies close together there.
        let mut colour = best.colour;
        for _ in 0..TRIES {
            let (mut sum, mut all) = ([0.0; 3], 0.0);
            for (cell, left) in cells.iter().zip(&left) {
                let pull = left * near(off(&colour, &cell.colour));
                sum.iter_mut().zip(cell.colour).for_each(|(sum, part)| *sum += part * pull);
                all += pull;
            }
            if all > 0.0 {
                colour = sum.map(|part| part / all);
            }
        }
        let mut filled = 0.0;
        for (cell, left) in cells.iter().zip(&mut left) {
            let told = *left * (-off(&colour, &cell.colour) / (2.0 * ROOM * ROOM)).exp();
            filled += told;
            *left -= told;
        }
        found.push((colour, filled));
    }
    found.sort_by(|one, other| other.1.total_cmp(&one.1));
    found.into_iter().map(|(colour, _)| colour).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_strong_colour_is_not_lost() {
        let (paper, ink, dot) = ([245, 240, 230, 255], [30, 30, 36, 255], [230, 60, 40, 255]);
        let clear = [0, 200, 0, 0];
        let mut dots = vec![paper; 200 * 200];
        dots[..200 * 50].fill(ink);
        dots[200 * 190..].fill(clear);
        for row in 100..110 {
            dots[row * 200 + 90..row * 200 + 105].fill(dot);
        }
        let found = picked(&cells(&dots, 200));
        let bytes: Vec<_> = found.iter().map(|&colour| Colour::Rgb(of_ok(colour).map(profile::on_screen)).bytes()).collect();
        assert_eq!(bytes, [paper, ink, dot].map(|dot| [dot[0], dot[1], dot[2]]));
        assert!(picked(&cells(&[clear; 9], 3)).is_empty());
    }
}
