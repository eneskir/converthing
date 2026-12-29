//! Lines of text that stand as one block, as somebody once typed them. Formats that keep lines apart lose that.

use std::ops::RangeInclusive;

use crate::matrix::Matrix;
use crate::pdf::order;
use crate::vector::{Item, TextLine};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Middle,
    Right,
}

impl Side {
    const ALL: [Self; 3] = [Self::Left, Self::Middle, Self::Right];

    /// How much of the length of a line lies before the place that all lines share.
    pub fn part(self) -> f64 {
        match self {
            Self::Left => 0.0,
            Self::Middle => 0.5,
            Self::Right => 1.0,
        }
    }
}

pub struct Block<'a> {
    pub lines: Vec<&'a TextLine>,
    pub side: Side,
    /// From baseline to baseline in sizes of the text. One line has none.
    pub pitch: Option<f64>,
}

impl<'a> Block<'a> {
    /// The lines that the first of the items stands in one block with, or nothing if it is no text.
    pub fn first_of(items: &'a [Item]) -> Option<Self> {
        /// In sizes of the text. Whoever sees both cannot tell this from nothing.
        const OFF: f64 = 0.01;
        const PITCHES: RangeInclusive<f64> = 0.7..=2.5;
        const MOST_LETTERS: usize = 10_000;
        let mut all = items.iter().map_while(|item| if let Item::Text(line) = item { Some(line) } else { None });
        let first = all.next()?;
        let mut block = Self { lines: vec![first], side: Side::Left, pitch: None };
        let Some(back) = Matrix(first.matrix).inverse().filter(|_| first.size > 0.0 && can_join(first)) else {
            return Some(block);
        };
        let mut sides = Side::ALL.to_vec();
        let mut letters = first.text.len();
        sides.retain(|side| can_stand(first, *side));
        for line in all {
            let [.., x, y] = line.matrix;
            let place = back.apply(x, y);
            let down = -place.y / first.size;
            let count = block.lines.len() as f64;
            let pitch = block.pitch.unwrap_or(down);
            let shared = |side: &Side| (place.x + side.part() * (line.width - first.width)).abs() <= OFF * first.size;
            let left: Vec<_> = sides.iter().copied().filter(|side| shared(side) && can_stand(line, *side)).collect();
            letters += line.text.len();
            if left.is_empty() || letters > MOST_LETTERS || !can_join(line) || !is_alike(first, line) {
                break;
            }
            if !PITCHES.contains(&pitch.abs()) || (down - pitch * count).abs() > OFF {
                // The second line stands closer to the third than to the first, which is a title then.
                let next = (down - pitch) / pitch;
                if block.lines.len() == 2 && (0.0..1.0).contains(&next) && PITCHES.contains(&(next * pitch).abs()) {
                    block.lines.truncate(1);
                }
                break;
            }
            block.pitch = Some(pitch);
            sides = left;
            block.lines.push(line);
        }
        // Letters below each other are a word that runs down the page.
        if block.lines.iter().all(|line| line.text.chars().count() < 2) {
            block.lines.truncate(1);
        }
        if block.lines.len() > 1 {
            block.side = sides[0];
        } else {
            block.pitch = None;
        }
        // Some programs write what was typed last first.
        if block.pitch.is_some_and(|pitch| pitch < 0.0) {
            block.lines.reverse();
            block.pitch = block.pitch.map(f64::abs);
        }
        Some(block)
    }
}

/// Programs differ in lines that run to the left.
fn can_join(line: &TextLine) -> bool {
    !line.text.trim().is_empty() && !order::runs_left(&line.text)
}

/// Spaces at the ends move a line that does not begin at the left.
fn can_stand(line: &TextLine, side: Side) -> bool {
    side == Side::Left || line.text.trim() == line.text
}

/// The room between letters may differ: each line keeps its own.
fn is_alike(one: &TextLine, other: &TextLine) -> bool {
    let near = |a: f64, b: f64, most: f64| (a - b).abs() <= most;
    let largest = one.matrix[..4].iter().fold(0.0, |most: f64, part| most.max(part.abs()));
    one.face == other.face
        && one.color == other.color
        && one.overprint == other.overprint
        && one.mix == other.mix
        && near(one.size, other.size, 1e-3 * one.size)
        && one.matrix[..4].iter().zip(&other.matrix[..4]).all(|(one, other)| near(*one, *other, 1e-4 * largest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::{Color, Mix, Spacing, Typeface};

    fn line(text: &str, x: f64, y: f64, width: f64) -> Item {
        Item::Text(TextLine {
            text: text.into(),
            face: Typeface { family: "Inter".into(), weight: 400, italic: false },
            size: 10.0,
            color: Color::Gray(0.0),
            overprint: false,
            mix: Mix::SOLID,
            matrix: [1.0, 0.0, 0.0, 1.0, x, y],
            width,
            ascent: 9.0,
            descent: 2.0,
            spacing: Spacing::USUAL,
            outline: None,
        })
    }

    fn found(items: &[Item]) -> (usize, Side, i64) {
        let block = Block::first_of(items).unwrap();
        (block.lines.len(), block.side, (block.pitch.unwrap_or(0.0) * 1000.0).round() as i64)
    }

    #[test]
    fn lines_on_one_side_with_one_distance_are_a_block() {
        let left = [line("one", 5.0, 90.0, 30.0), line("three", 5.0, 78.0, 44.0), line("two", 5.0, 66.0, 20.0)];
        assert_eq!(found(&left), (3, Side::Left, 1200));
        let middle = [line("one", 5.0, 90.0, 30.0), line("three", 0.0, 78.0, 40.0)];
        assert_eq!(found(&middle), (2, Side::Middle, 1200));
        let right = [line("one", 5.0, 90.0, 30.0), line("three", -5.0, 78.0, 40.0), line("two", 15.0, 66.0, 20.0)];
        assert_eq!(found(&right), (3, Side::Right, 1200));
        let upwards = [line("two", 5.0, 66.0, 20.0), line("three ", 5.0, 78.0, 44.0), line("one", 5.0, 90.0, 30.0)];
        assert_eq!(found(&upwards), (3, Side::Left, 1200));
        assert_eq!(Block::first_of(&upwards).unwrap().lines[0].text, "one");
    }

    #[test]
    fn what_only_lies_near_stays_apart() {
        let alone = (1, Side::Left, 0);
        let one = || line("one", 5.0, 90.0, 30.0);
        let others = [("two", 6.0, 78.0), ("two", 5.0, 40.0), ("two", 5.0, 90.0), ("two ", 0.0, 78.0)];
        for (text, x, y) in others {
            assert_eq!(found(&[one(), line(text, x, y, if x > 0.0 { 30.0 } else { 40.0 })]), alone, "{text} {x} {y}");
        }
        let uneven = [one(), line("two", 5.0, 78.0, 30.0), line("three", 5.0, 60.0, 30.0)];
        assert_eq!(found(&uneven), (2, Side::Left, 1200));
        let title = [line("one", 5.0, 98.0, 30.0), line("two", 5.0, 78.0, 30.0), line("three", 5.0, 66.0, 30.0)];
        assert_eq!(found(&title), alone);
        assert_eq!(found(&title[1..]), (2, Side::Left, 1200));
        assert_eq!(found(&[line("a", 5.0, 90.0, 6.0), line("b", 5.0, 80.0, 6.0)]), alone);
        assert_eq!(found(&[line("שלום", 5.0, 90.0, 30.0), line("עולם", 5.0, 78.0, 30.0)]), alone);
    }
}
