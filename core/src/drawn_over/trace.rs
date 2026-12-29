//! Finds the borders of the colours of a picture.

use std::borrow::Cow;

use super::areas::{self, Sort};
use super::border::Field;
use super::path::{self, Trust};
use crate::hands::{beside, fill};
use crate::media::Colour;
use crate::vector::{Point, Segment};

pub struct Traced {
    /// In the order in which they are painted, y growing downwards, a dot being 1 wide.
    pub areas: Vec<(Colour, Vec<Segment>)>,
    /// Whether the picture has more colours than these.
    pub is_joined: bool,
    /// Whether the first one is what all others lie on.
    pub has_ground: bool,
}

/// `bytes` are red, green, blue and how solid each dot is. With `is_exact` no area goes on below another one: each line is where a
/// machine has to cut. `most` is how many colours are wanted at the most.
pub fn trace(width: usize, height: usize, bytes: &[u8], is_exact: bool, most: Option<usize>) -> Traced {
    const LONGEST: usize = 4000;
    /// Of a picture whose colours run into each other: more dots would only make the drawing heavy.
    const LONGEST_RUN: usize = 2000;
    let mut small = Cow::Borrowed(bytes);
    let mut fold = 1;
    let mut halve = |small: &mut Cow<[u8]>, longest: usize| {
        while width.max(height).div_ceil(fold) > longest {
            *small = Cow::Owned(halved(small, width.div_ceil(fold), height.div_ceil(fold)));
            fold *= 2;
        }
        (width.div_ceil(fold), height.div_ceil(fold), fold)
    };
    let (wide, high, before) = halve(&mut small, LONGEST);
    let mut areas = areas::of(wide, high, &small, most);
    let (wide, high, fold) = if areas.is_joined { halve(&mut small, LONGEST_RUN) } else { (wide, high, before) };
    if fold > before {
        areas = areas::of(wide, high, &small, most);
    }
    let trust = |is_soft: bool| match areas.sort {
        Sort::Photo => Trust::RUN,
        Sort::Packed => Trust::PACKED,
        Sort::Clean if is_soft => Trust::SOFT,
        Sort::Clean => Trust::HARD,
    };
    let paths = beside(areas.colours.len() - 1, |at| {
        let borders = Field::of(&areas, at + 1, is_exact).borders();
        let path = borders.iter().flat_map(|border| path::around(&border.points, trust(border.is_soft)));
        let on = |to: Point| Point { x: (to.x * fold as f64).min(width as f64), y: (to.y * fold as f64).min(height as f64) };
        path.map(|segment| segment.map(on)).collect::<Vec<_>>()
    });
    let edge =
        (0..areas.dots.len()).filter(|at| at % wide == 0 || (at + 1) % wide == 0 || *at < wide || at + wide >= areas.dots.len());
    let (all, ground) = edge.fold((0, 0), |(all, ground), at| (all + 1, ground + usize::from(areas.dots[at].main() == 1)));
    Traced {
        is_joined: areas.is_joined,
        has_ground: ground * 10 > all * 9,
        areas: areas.colours[1..].iter().copied().zip(paths).filter(|(_, path)| !path.is_empty()).collect(),
    }
}

/// Half as wide and high, each dot being the mean of four.
fn halved(bytes: &[u8], width: usize, height: usize) -> Vec<u8> {
    let dots = bytes.as_chunks::<4>().0;
    let mut half = vec![0; width.div_ceil(2) * height.div_ceil(2) * 4];
    fill(&mut half, width.div_ceil(2) * 4, |y, row| {
        for (x, half) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (right, below) = ((x * 2 + 1).min(width - 1), (y * 2 + 1).min(height - 1));
            let four =
                [(x * 2, y * 2), (right, y * 2), (x * 2, below), (right, below)].map(|(x, y)| dots[y * width + x].map(u32::from));
            let there: u32 = four.iter().map(|dot| dot[3]).sum();
            for (at, half) in half.iter_mut().enumerate().take(3) {
                let sum: u32 = four.iter().map(|dot| dot[at] * dot[3]).sum();
                *half = (sum + there / 2).checked_div(there).unwrap_or(0) as u8;
            }
            half[3] = ((there + 2) / 4) as u8;
        }
    });
    half
}
