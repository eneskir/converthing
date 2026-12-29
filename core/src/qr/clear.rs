//! Tells dark dots of a code from light ones where a photo is out of focus and in shadow.

use super::shape::{self, Square};

/// The dots of a code out of focus: each against the darkest and the lightest near it, and by so much without its neighbours.
pub fn clearer(seen: &Square<f32>, part: f32) -> Square<f32> {
    const REACH: usize = 3;
    let side = seen.side;
    let mut clear = Square::new(side, 0.0);
    for y in 0..side {
        for x in 0..side {
            let own = seen.get(x, y);
            let (mut least, mut most) = (own, own);
            for y in y.saturating_sub(REACH)..(y + REACH + 1).min(side) {
                for x in x.saturating_sub(REACH)..(x + REACH + 1).min(side) {
                    (least, most) = (least.min(seen.get(x, y)), most.max(seen.get(x, y)));
                }
            }
            // Around the code there is light paper.
            let beside = [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)];
            let beside: f32 = beside.into_iter().map(|(x, y)| if x < side && y < side { seen.get(x, y) } else { least }).sum();
            clear.set(x, y, own - (least + most) / 2.0 + part * (4.0 * own - beside));
        }
    }
    clear
}

/// How much of a dot's light comes from itself, from each dot beside it and from each one aslant.
type Spread = [f32; 3];

/// How a picture spreads the light of dots when it is out of focus by so many of them.
pub fn spread(blur: f32) -> Spread {
    let own = (0.424 / blur).tanh();
    let beside = (1.0 - own) / 2.0;
    [own * own, own * beside, beside * beside]
}

/// Black ink gives back so much of the light that paper does.
const INK: f32 = 0.16;

/// Finds the dots that would look most like what is seen, `light`, and begins with a first `guess`: dark ones are above zero.
/// It makes up for the light that dots get from those near them, and for shadows.
pub fn likeliest(light: &Square<f32>, guess: &Square<f32>, version: usize, spread: Spread) -> Square<f32> {
    const ROUNDS: usize = 8;
    let side = light.side;
    let fixed = shape::fixed(version);
    let mut dark = Square::new(side, false);
    let is_known = |x: usize, y: usize| if is_told(side, x, y) { None } else { fixed.get(x, y) };
    for y in 0..side {
        for x in 0..side {
            dark.set(x, y, is_known(x, y).unwrap_or(guess.get(x, y) > 0.0));
        }
    }
    let mut sure = Square::new(side, 0.0);
    for _ in 0..ROUNDS {
        let mut wanted = Square::new(side, 0.0);
        for y in 0..side {
            for x in 0..side {
                wanted.set(x, y, shown(&dark, x, y, spread));
            }
        }
        let paper = paper(light, &wanted);
        let mut has_changed = false;
        for y in 0..side {
            for x in 0..side {
                let was = dark.get(x, y);
                let step = if was { 1.0 - INK } else { INK - 1.0 };
                // How much worse or better all near dots fit when this one is turned over.
                let mut change = 0.0;
                for (near_x, near_y, part) in near(side, x, y, spread) {
                    let miss = light.get(near_x, near_y) / paper.get(near_x, near_y) - wanted.get(near_x, near_y);
                    let turned = miss - step * part;
                    change += turned * turned - miss * miss;
                }
                sure.set(x, y, if was { change } else { -change });
                if change < 0.0 && is_known(x, y).is_none() {
                    dark.set(x, y, !was);
                    has_changed = true;
                    for (near_x, near_y, part) in near(side, x, y, spread) {
                        wanted.set(near_x, near_y, wanted.get(near_x, near_y) + step * part);
                    }
                }
            }
        }
        if !has_changed {
            break;
        }
    }
    sure
}

/// Where the level, the mask and the version are told: what stands there differs from code to code.
fn is_told(side: usize, x: usize, y: usize) -> bool {
    let is_format = |one: usize, other: usize| one == 8 && (other < 9 || other + 8 >= side);
    let is_version = |one: usize, other: usize| side > 41 && one < 6 && other + 11 >= side && other + 8 < side;
    is_format(x, y) || is_format(y, x) || is_version(x, y) || is_version(y, x)
}

/// A dot and those around it that lie in the code, each with its part.
fn near(side: usize, x: usize, y: usize, spread: Spread) -> impl Iterator<Item = (usize, usize, f32)> {
    (0..9).filter_map(move |at| {
        let (across, down) = (at % 3, at / 3);
        let (x, y) = ((x + across).checked_sub(1)?, (y + down).checked_sub(1)?);
        (x < side && y < side).then(|| (x, y, spread[across.abs_diff(1) + down.abs_diff(1)]))
    })
}

/// How light a dot looks against paper, which also lies around the code.
fn shown(dark: &Square<bool>, x: usize, y: usize, spread: Spread) -> f32 {
    1.0 - near(dark.side, x, y, spread).map(|(x, y, part)| if dark.get(x, y) { part * (1.0 - INK) } else { 0.0 }).sum::<f32>()
}

/// How light paper is at each dot. In the middle of what the dots around it say, so that the edge of a shadow stays one.
fn paper(light: &Square<f32>, wanted: &Square<f32>) -> Square<f32> {
    const REACH: usize = 2;
    let side = light.side;
    let mut paper = Square::new(side, 1.0);
    let mut said = Vec::new();
    for y in 0..side {
        for x in 0..side {
            said.clear();
            for y in y.saturating_sub(REACH)..(y + REACH + 1).min(side) {
                for x in x.saturating_sub(REACH)..(x + REACH + 1).min(side) {
                    let (seen, wanted) = (light.get(x, y), wanted.get(x, y));
                    // Light dots say it best.
                    let weight = wanted * wanted;
                    said.push((seen / wanted.max(0.05), weight));
                }
            }
            said.sort_by(|one, other| one.0.total_cmp(&other.0));
            let half = said.iter().map(|(_, weight)| weight).sum::<f32>() / 2.0;
            let mut sum = 0.0;
            let middle = said.iter().find(|(_, weight)| {
                sum += weight;
                sum >= half
            });
            paper.set(x, y, middle.map_or(1.0, |(light, _)| light.max(1.0)));
        }
    }
    paper
}

#[cfg(test)]
mod tests {
    use super::super::shape::Level;
    use super::super::{code, told};
    use super::*;

    #[test]
    fn a_code_out_of_focus_and_half_in_shadow_is_read() {
        const TEXT: &str = "https://ornek.com/kampanya/2026?kaynak=afis";
        let code = code::of(TEXT, Level::M).unwrap();
        let version = (code.side - 17) / 4;
        let spread = spread(0.5);
        // The edge of the shadow is as far out of focus as the dots.
        let [own, beside, aslant] = spread;
        let far = (beside + 2.0 * aslant) / (own + 4.0 * beside + 4.0 * aslant);
        let light = |x: usize| {
            1.0 - 0.45
                * if x < 14 {
                    0.0
                } else if x == 14 {
                    far
                } else if x == 15 {
                    1.0 - far
                } else {
                    1.0
                }
        };
        let mut seen = Square::new(code.side, 0.0);
        let mut guess = Square::new(code.side, 0.0);
        for y in 0..code.side {
            for x in 0..code.side {
                let own = 220.0 * shown(&code, x, y, spread) * light(x);
                seen.set(x, y, own);
                guess.set(x, y, 110.0 - own);
            }
        }
        assert!(told::told(&guess).is_none());
        let last = likeliest(&seen, &clearer(&guess, 0.25), version, spread);
        assert_eq!(told::told(&last).map(|told| told.text).as_deref(), Some(TEXT));
    }
}
