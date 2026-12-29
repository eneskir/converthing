//! What a picture of a page shows beside its words: where their ink ends, how heavy it is, and the lines that are ruled.

use crate::layout::Piece;
use crate::pdf::Area;
use crate::reader::{Grey, Text};

/// How a word looks on its page.
#[derive(Clone, Debug)]
pub struct Look {
    /// To the edge of its ink.
    pub area: Area,
    /// How wide its strokes are, in dots. None where nothing can be told.
    pub stem: Option<f64>,
    /// How many dots its ink has.
    pub ink: usize,
    /// What was read there in a picture of another size, where that is something else.
    pub other: Option<String>,
    /// Marks that are much lower than its letters, from the left.
    marks: Vec<Mark>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mark {
    Point,
    Comma,
    Other,
}

impl Look {
    /// What was read, where points between digits that were taken for something else are points again.
    pub fn with_marks(&self, read: &str) -> String {
        let letters: Vec<char> = read.chars().collect();
        let is_mark = |letter: char| ".,•·-–".contains(letter);
        if letters.iter().filter(|&&letter| is_mark(letter)).count() != self.marks.len() {
            return read.to_owned();
        }
        let is_digit = |at: Option<usize>| at.and_then(|at| letters.get(at)).is_some_and(char::is_ascii_digit);
        let mut marks = self.marks.iter();
        let letter = |(at, &letter): (usize, &char)| {
            let seen = if is_mark(letter) { marks.next() } else { None };
            let is_between = is_digit(at.checked_sub(1)) && is_digit(Some(at + 1));
            match seen {
                Some(Mark::Point) if is_between && !".,".contains(letter) => '.',
                Some(Mark::Comma) if is_between && !".,".contains(letter) => ',',
                _ => letter,
            }
        };
        letters.iter().enumerate().map(letter).collect()
    }
}

/// In the same places and dots as the words that were read.
#[derive(Default)]
pub struct Looks {
    pub words: Vec<Vec<Look>>,
    /// Ruled lines, each as long and thick as it is.
    pub rules: Vec<Area>,
}

impl Looks {
    /// `upright` is the picture in which the words have their places, and `again` what was read in it a second time.
    pub fn of(upright: &Grey, text: &Text, again: &[Vec<Piece>]) -> Self {
        let ink = Ink::of(upright);
        let again: Vec<&Piece> = again.iter().flatten().collect();
        let look = |word: &Piece| Look { other: other(word, &again), ..ink.look(word) };
        let words = text.lines.iter().map(|line| line.iter().map(look).collect()).collect();
        let mut heights: Vec<f64> = text.lines.iter().flatten().map(|word| word.bottom - word.top).collect();
        heights.sort_by(f64::total_cmp);
        let rules = heights.get(heights.len() / 2).map_or_else(Vec::new, |&height| ink.rules(height));
        Self { words, rules }
    }
}

/// What a second reading has in the place of a word, unless it is the same.
fn other(word: &Piece, again: &[&Piece]) -> Option<String> {
    let is_there = |other: &&&Piece| {
        let across = word.right.min(other.right) - word.left.max(other.left);
        let down = word.bottom.min(other.bottom) - word.top.max(other.top);
        across > 0.5 * (word.right - word.left).min(other.right - other.left) && down > 0.4 * (word.bottom - word.top)
    };
    let mut there: Vec<_> = again.iter().filter(is_there).collect();
    there.sort_by(|one, other| one.left.total_cmp(&other.left));
    let text: String = there.iter().map(|word| word.text.trim()).collect();
    // Words that were only parted elsewhere are the same.
    (!text.is_empty() && !text.contains(word.text.trim())).then_some(text)
}

impl Look {
    /// Whether somebody should look at it: another reading has other letters or numbers, not only another mark.
    pub fn is_doubtful(&self, text: &str) -> bool {
        let letters = |text: &str| text.chars().filter(|sign| sign.is_alphanumeric()).collect::<String>();
        let is_number = |text: &str| text.contains(|sign: char| sign.is_ascii_digit());
        self.other.as_deref().is_some_and(|other| {
            let marks = |text: &str| text.trim_matches(|sign: char| !sign.is_alphanumeric()).to_owned();
            if is_number(text) { marks(other) != marks(text) } else { letters(other) != letters(text) }
        })
    }
}

/// The picture as it is once its text stands upright and its lines run level, if they do not already. Windows tells how they
/// lean too roughly for tables. The second is by how much they do.
pub fn level(picture: &Grey, text: &Text) -> Option<(Grey, f64)> {
    /// In degrees, to both sides, in steps so small that the end of a line moves by about a dot.
    const FARTHEST: f64 = 1.5;
    const STEP: f64 = 0.03;
    const LEAST: f64 = 0.05;
    let turned = upright(picture, &lying(text.turns, 0.0));
    let ink = Ink::of(&turned);
    let dots: Vec<(f64, f64)> = (0..ink.height)
        .flat_map(|y| (y % 4..ink.width).step_by(4).map(move |x| (x, y)))
        .filter(|&(x, y)| ink.is_dark(x, y))
        .map(|(x, y)| (x as f64, y as f64))
        .collect();
    // Where lines run level, rows are either full or empty.
    let clear = |lean: f64| {
        let slope = lean.to_radians().tan();
        let shift = ink.width as f64 * slope.abs();
        let mut rows = vec![0u32; ink.height + 2 * shift as usize + 3];
        dots.iter().for_each(|(x, y)| rows[(y - x * slope + shift) as usize] += 1);
        rows.iter().map(|&count| f64::from(count) * f64::from(count)).sum::<f64>()
    };
    let steps = (FARTHEST / STEP) as i32;
    let leans = (-steps..=steps).map(|step| text.lean + f64::from(step) * STEP).chain([0.0]);
    let (lean, _) = leans.map(|lean| (lean, clear(lean))).max_by(|one, other| one.1.total_cmp(&other.1))?;
    (lean.abs() >= LEAST).then(|| (upright(picture, &lying(text.turns, lean)), lean))
}

fn lying(turns: u8, lean: f64) -> Text {
    let mut text = Text::default();
    (text.turns, text.lean) = (turns, lean);
    text
}

/// The picture as it is once its text stands upright and its lines run level.
pub fn upright(picture: &Grey, text: &Text) -> Grey {
    /// In degrees. What leans less moves the end of a line by less than its thickness.
    const LEVEL: f64 = 0.05;
    if text.lean.abs() < LEVEL {
        return if text.turns.is_multiple_of(4) { picture.clone() } else { picture.turned(text.turns) };
    }
    let is_turned = text.turns % 2 == 1;
    let (width, height) = if is_turned { (picture.height, picture.width) } else { (picture.width, picture.height) };
    let back = text.to_picture(picture.width, picture.height);
    let light = |x: usize, y: usize| {
        let at = back.apply(x as f64 + 0.5, y as f64 + 0.5);
        let (left, top) = (at.x - 0.5, at.y - 0.5);
        if left < 0.0 || top < 0.0 || left >= (picture.width - 1) as f64 || top >= (picture.height - 1) as f64 {
            return u8::MAX;
        }
        let (column, row) = (left as usize, top as usize);
        let (across, down) = (left.fract(), top.fract());
        let dot = |x: usize, y: usize| f64::from(picture.dots[(row + y) * picture.width + column + x]);
        let above = dot(0, 0) * (1.0 - across) + dot(1, 0) * across;
        let below = dot(0, 1) * (1.0 - across) + dot(1, 1) * across;
        (above * (1.0 - down) + below * down).round() as u8
    };
    let dots = (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).map(|(x, y)| light(x, y)).collect();
    Grey { width, height, dots }
}

/// Which dots are darker than the paper around them.
struct Ink {
    width: usize,
    height: usize,
    dots: Vec<bool>,
}

/// A piece of a ruled line.
#[derive(Clone, Copy)]
struct Run {
    from: usize,
    to: usize,
    at: usize,
}

impl Ink {
    fn of(picture: &Grey) -> Self {
        /// Smaller than a shadow, larger than a letter.
        const BLOCK: usize = 64;
        /// Of the light of the paper.
        const DARK: f64 = 0.72;
        let Grey { width, height, dots } = picture;
        let (across, down) = (width.div_ceil(BLOCK), height.div_ceil(BLOCK));
        let paper = |block: usize| {
            let (left, top) = (block % across * BLOCK, block / across * BLOCK);
            let mut counts = [0usize; 256];
            for row in top..(top + BLOCK).min(*height) {
                dots[row * width + left..row * width + (left + BLOCK).min(*width)]
                    .iter()
                    .for_each(|dot| counts[*dot as usize] += 1);
            }
            let all: usize = counts.iter().sum();
            let mut left = all / 5;
            let light = counts.iter().enumerate().rev().find(|(_, count)| {
                let is_there = **count > left;
                left = left.saturating_sub(**count);
                is_there
            });
            light.map_or(255.0, |(light, _)| light as f64)
        };
        let papers: Vec<f64> = (0..across * down).map(paper).collect();
        let is_dark = |(at, dot): (usize, &u8)| {
            let block = at / width / BLOCK * across + at % width / BLOCK;
            f64::from(*dot) < DARK * papers[block]
        };
        Self { width: *width, height: *height, dots: dots.iter().enumerate().map(is_dark).collect() }
    }

    fn is_dark(&self, x: usize, y: usize) -> bool {
        self.dots[y * self.width + x]
    }

    fn look(&self, word: &Piece) -> Look {
        /// Readers of text cut some letters.
        const AROUND: f64 = 1.0;
        const FEWEST: usize = 6;
        let own = Area { left: word.left, top: word.top, right: word.right, bottom: word.bottom };
        let grown = own.grown(AROUND);
        let within = |place: f64, most: usize| (place.round().max(0.0) as usize).min(most);
        let (left, right) = (within(grown.left, self.width), within(grown.right, self.width));
        let (top, bottom) = (within(grown.top, self.height), within(grown.bottom, self.height));
        let mut area: Option<Area> = None;
        // Strokes that run across are not what tells how heavy a letter is.
        let longest = ((own.bottom - own.top) * 0.45).max(3.0) as usize;
        let farthest = ((own.bottom - own.top) * 1.3) as usize;
        let (mut runs, mut dots, mut ink) = (0, 0, 0);
        for y in top..bottom {
            let mut x = left;
            while x < right {
                let start = x;
                while x < right && self.is_dark(x, y) {
                    x += 1;
                }
                // A line of a table or below a word is not of the word.
                if x > start && x - start <= farthest {
                    ink += x - start;
                    let seen = Area { left: start as f64, top: y as f64, right: x as f64, bottom: (y + 1) as f64 };
                    area = Some(area.map_or(seen, |area| area.with(seen)));
                    if x - start <= longest {
                        runs += 1;
                        dots += x - start;
                    }
                }
                x += 1;
            }
        }
        let area = area.unwrap_or(own);
        Look { marks: self.marks(area), area, stem: (runs >= FEWEST).then(|| dots as f64 / runs as f64), ink, other: None }
    }

    /// Ink that has columns of its own and is low.
    fn marks(&self, area: Area) -> Vec<Mark> {
        /// Of the height of the word.
        const LOWEST: f64 = 0.35;
        const LOW: f64 = 0.55;
        let [left, right, top, bottom] = [area.left, area.right, area.top, area.bottom].map(|side| side as usize);
        let reach = |x: usize| {
            let mut dark = (top..bottom).filter(|&y| self.is_dark(x, y));
            let first = dark.next()?;
            Some((first, dark.next_back().unwrap_or(first) + 1))
        };
        let columns: Vec<_> = (left..right).map(reach).collect();
        let mark = |columns: &[Option<(usize, usize)>]| {
            let first = columns.iter().flatten().map(|(first, _)| *first).min()?;
            let last = columns.iter().flatten().map(|(_, last)| *last).max()?;
            let (wide, high) = (columns.len() as f64, (last - first) as f64);
            let middle = ((first + last) as f64 / 2.0 - area.top) / area.height();
            let mark = match high / wide {
                _ if middle < LOW => Mark::Other,
                shape if shape > 1.4 => Mark::Comma,
                shape if shape > 0.65 => Mark::Point,
                _ => Mark::Other,
            };
            (high < LOWEST * area.height()).then_some(mark)
        };
        columns.split(Option::is_none).filter(|columns| !columns.is_empty()).filter_map(mark).collect()
    }

    /// The lines ruled across and down a page whose words are `height` dots high.
    fn rules(&self, height: f64) -> Vec<Area> {
        let mut rules = self.ruled(height, false);
        rules.extend(self.ruled(height, true));
        rules
    }

    fn ruled(&self, height: f64, is_down: bool) -> Vec<Area> {
        const GAP: usize = 3;
        /// Of the height of words: letters have no longer strokes, and a dash is shorter than a line.
        const SHORTEST_RUN: f64 = 1.6;
        const SHORTEST: f64 = 2.5;
        const THICKEST: f64 = 0.4;
        /// More than a page of squared paper has.
        const MOST: usize = 20_000;
        let (along, across) = if is_down { (self.height, self.width) } else { (self.width, self.height) };
        let is_dark = |at: usize, row: usize| if is_down { self.is_dark(row, at) } else { self.is_dark(at, row) };
        let shortest = (height * SHORTEST_RUN).max(12.0) as usize;
        let mut runs = Vec::new();
        for row in 0..across {
            let mut open: Option<(usize, usize)> = None;
            for at in 0..=along {
                match &mut open {
                    _ if at < along && is_dark(at, row) => {
                        let (_, to) = open.get_or_insert((at, at + 1));
                        *to = at + 1;
                    }
                    Some((from, to)) if at == along || at - *to >= GAP => {
                        if *to - *from >= shortest {
                            runs.push(Run { from: *from, to: *to, at: row });
                        }
                        open = None;
                    }
                    _ => {}
                }
            }
        }
        if runs.len() > MOST {
            return Vec::new();
        }
        // Pieces in rows beside each other are one line, which may run down by a dot here and there.
        let mut lines: Vec<(Vec<Run>, usize)> = Vec::new();
        let mut open: Vec<usize> = Vec::new();
        for run in runs {
            open.retain(|&line| lines[line].1 + 1 >= run.at);
            let is_beside = |other: &Run| other.at + 1 >= run.at && other.from <= run.to + GAP && run.from <= other.to + GAP;
            let mut near = open.iter().copied().filter(|&line| lines[line].0.iter().rev().any(is_beside)).collect::<Vec<_>>();
            match near.pop() {
                Some(line) => {
                    for other in near {
                        let (runs, last) = std::mem::take(&mut lines[other]);
                        lines[line].0.extend(runs);
                        lines[line].0.sort_by_key(|run| run.at);
                        lines[line].1 = lines[line].1.max(last);
                        open.retain(|&line| line != other);
                    }
                    lines[line].0.push(run);
                    lines[line].1 = run.at;
                }
                None => {
                    open.push(lines.len());
                    lines.push((vec![run], run.at));
                }
            }
        }
        let thickest = (height * THICKEST).max(3.0);
        let line = |(runs, last): (Vec<Run>, usize)| {
            let from = runs.iter().map(|run| run.from).min()?;
            let to = runs.iter().map(|run| run.to).max()?;
            let first = runs.first()?.at;
            let length = to - from;
            let dots: usize = runs.iter().map(|run| run.to - run.from).sum();
            // A line that leans a little is as thick as its ink, not as its box.
            let is_thin = dots as f64 / length as f64 <= thickest && (last + 1 - first) as f64 <= thickest * 2.0;
            let is_free = |row: Option<usize>| {
                let dark = |row: usize| (from..to).filter(|&at| is_dark(at, row)).count();
                row.filter(|&row| row < across).is_none_or(|row| dark(row) * 3 < length)
            };
            let is_line =
                length as f64 >= SHORTEST * height && is_thin && is_free(first.checked_sub(3)) && is_free(Some(last + 3));
            let (from, to, first, last) = (from as f64, to as f64, first as f64, (last + 1) as f64);
            is_line.then_some(if is_down {
                Area { left: first, right: last, top: from, bottom: to }
            } else {
                Area { left: from, right: to, top: first, bottom: last }
            })
        };
        lines.into_iter().filter_map(line).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(width: usize, height: usize, dark: &[(usize, usize, usize, usize)]) -> Grey {
        let mut dots = vec![230; width * height];
        for &(left, top, right, bottom) in dark {
            (top..bottom).for_each(|y| dots[y * width + left..y * width + right].fill(40));
        }
        Grey { width, height, dots }
    }

    #[test]
    fn ruled_lines_are_found_and_letters_and_bars_are_none() {
        let dark = [(20, 50, 280, 52), (100, 52, 102, 180), (20, 190, 60, 192), (20, 100, 80, 160), (150, 100, 154, 120)];
        let rules = Ink::of(&page(300, 200, &dark)).rules(20.0);
        let wanted = [
            Area { left: 20.0, top: 50.0, right: 280.0, bottom: 52.0 },
            Area { left: 100.0, top: 50.0, right: 102.0, bottom: 180.0 },
        ];
        assert_eq!(rules, wanted);
    }

    #[test]
    fn a_second_reading_tells_only_what_is_different() {
        let word =
            |text: &str, left: f64, right: f64| Piece { text: text.into(), left, top: 10.0, right, bottom: 30.0, of: Vec::new() };
        let again = [word("285.60 ", 11.0, 60.0), word("time", 100.0, 140.0), word("table ", 141.0, 190.0)];
        let again: Vec<_> = again.iter().collect();
        assert_eq!(other(&word("285.50 ", 10.0, 60.0), &again).as_deref(), Some("285.60"));
        assert_eq!(other(&word("timetable ", 100.0, 190.0), &again), None);
        assert_eq!(other(&word("alone", 300.0, 350.0), &again), None);
    }

    #[test]
    fn marks_between_digits_are_what_they_look_like() {
        let look = |mark: (usize, usize, usize, usize)| {
            let dark = [(20, 20, 32, 50), mark, (48, 20, 60, 50)];
            let word = Piece { text: "5-5".into(), left: 18.0, top: 18.0, right: 62.0, bottom: 52.0, of: Vec::new() };
            Ink::of(&page(100, 80, &dark)).look(&word)
        };
        let read = |mark| look(mark).with_marks("5-5");
        assert_eq!([(38, 46, 42, 50), (38, 41, 42, 50), (36, 34, 44, 37)].map(read), ["5.5", "5,5", "5-5"]);
        assert_eq!(look((38, 46, 42, 50)).with_marks("a-b"), "a-b");
    }

    #[test]
    fn a_page_that_leans_is_set_level() {
        let lines: Vec<_> = (1..9).map(|line| (30, line * 40, 570, line * 40 + 10)).collect();
        let straight = page(600, 400, &lines);
        assert!(level(&straight, &Text::default()).is_none());
        let leaning = upright(&straight, &lying(0, -0.9));
        let (set, _) = level(&leaning, &lying(0, 0.4)).unwrap();
        let far = set.dots.iter().zip(&straight.dots).filter(|(one, other)| one.abs_diff(**other) > 90).count();
        assert!(far < 1200, "{far}");
    }

    #[test]
    fn a_line_that_steps_down_is_one() {
        let dark = [(20, 50, 120, 52), (118, 51, 220, 53), (219, 52, 290, 54)];
        let rules = Ink::of(&page(300, 100, &dark)).rules(20.0);
        assert_eq!(rules, [Area { left: 20.0, top: 50.0, right: 290.0, bottom: 54.0 }]);
    }

    #[test]
    fn a_line_below_a_word_is_not_its_ink() {
        let letters: Vec<_> = (0..8).map(|at| (12 + at * 12, 20, 16 + at * 12, 50)).collect();
        let word = Piece { text: "illi".into(), left: 9.0, top: 18.0, right: 110.0, bottom: 53.0, of: Vec::new() };
        let look = |dark: &[_]| Ink::of(&page(200, 80, dark)).look(&word);
        let (own, lined) = (look(&letters), look(&[letters.as_slice(), &[(5, 51, 150, 53)]].concat()));
        assert_eq!((own.ink, own.area), (lined.ink, lined.area));
    }

    #[test]
    fn heavy_strokes_are_told_from_light_ones() {
        let strokes = |wide: usize| (0..8).map(|at| (12 + at * 12, 20, 12 + at * 12 + wide, 50)).collect::<Vec<_>>();
        let stem = |wide: usize| {
            let word = Piece { text: "illi".into(), left: 9.0, top: 18.0, right: 110.0, bottom: 53.0, of: Vec::new() };
            let look = Ink::of(&page(200, 80, &strokes(wide))).look(&word);
            assert_eq!((look.area.left, look.area.top, look.area.bottom), (12.0, 20.0, 50.0));
            look.stem
        };
        assert_eq!((stem(3), stem(6)), (Some(3.0), Some(6.0)));
    }
}
