//! Drawings made of lines and areas, which become pictures.

use std::collections::HashMap;
use std::path::Path;

use super::page::lines;
use super::row::Row;
use crate::media::png;
use crate::page::{Paper, Seen, Size};
use crate::pdf::{Area, Sheet, Word};

/// As fine as a page is printed at home, and small enough for a text.
const DOTS_AN_INCH: u32 = 200;
/// Shapes this close belong to one drawing.
const NEAR: f64 = 8.0;

/// The areas of a page that are drawings. `taken` are those of tables, whose lines are none.
pub fn areas(sheet: &Sheet, words: &[Word], taken: &[Area]) -> Vec<Area> {
    /// More shapes than this are a map, which is one drawing.
    const MOST: usize = 3000;
    const SMALLEST: f64 = 24.0;
    const FEWEST: usize = 3;
    let is_free = |area: &Area| !taken.iter().any(|table| table.grown(2.0).holds(*area));
    let is_ground = |area: &Area| area.width() > 0.9 * sheet.width && area.height() > 0.5 * sheet.height;
    let mut open: Vec<Area> = sheet.drawn.iter().filter(|area| is_free(area) && !is_ground(area)).copied().collect();
    if open.is_empty() {
        return Vec::new();
    }
    // Straight lines and areas alone are a frame; beside curves they are a part of the drawing.
    let straight = sheet.lines.iter().chain(&sheet.boxes).filter(|area| is_free(area) && !is_ground(area));
    open.extend(straight);
    if open.len() > MOST {
        let all = open.iter().copied().reduce(Area::with);
        return all.into_iter().filter(|area| is_picture(*area, words, sheet)).collect();
    }
    let curved = sheet.drawn.len();
    let mut groups: Vec<(Area, usize, usize)> =
        open.iter().map(|area| (*area, 1, usize::from(sheet.drawn.contains(area)))).collect();
    let mut is_done = curved == 0;
    while !is_done {
        is_done = true;
        let mut at = 0;
        while at < groups.len() {
            let mut other = at + 1;
            while other < groups.len() {
                if groups[at].0.grown(NEAR).touches(groups[other].0) {
                    let (area, count, drawn) = groups.swap_remove(other);
                    let one = &mut groups[at];
                    *one = (one.0.with(area), one.1 + count, one.2 + drawn);
                    is_done = false;
                } else {
                    other += 1;
                }
            }
            at += 1;
        }
    }
    let is_drawing = |&(area, count, drawn): &(Area, usize, usize)| {
        drawn > 0 && count >= FEWEST && area.width() > SMALLEST && area.height() > SMALLEST && is_picture(area, words, sheet)
    };
    groups.into_iter().filter(is_drawing).map(|(area, ..)| labelled(area, words)).collect()
}

/// Whether an area holds a drawing with its names, and not a text on a coloured ground.
fn is_picture(area: Area, words: &[Word], sheet: &Sheet) -> bool {
    /// A square centimetre and a half for each letter: a text has more of them.
    const ROOM: f64 = 220.0;
    let letters: usize = words.iter().filter(|word| area.holds(word.area)).map(|word| word.text.chars().count()).sum();
    let size = area.width() * area.height();
    size < 0.9 * sheet.width * sheet.height && letters as f64 * ROOM < size
}

/// With the names that stand at its edge.
fn labelled(area: Area, words: &[Word]) -> Area {
    let reach = area.grown(2.0);
    let is_name = |row: &Row| {
        let is_within = row.area.left > area.left - row.size && row.area.right < area.right + row.size;
        is_within && row.area.width() < 0.6 * area.width() && area.grown(0.7 * row.size).touches(row.area)
    };
    let area = lines(words).iter().filter(|row| is_name(row)).map(|row| row.area).fold(area, Area::with);
    words
        .iter()
        .filter(|word| reach.touches(word.area) && word.area.width() < 0.5 * area.width())
        .map(|word| word.area)
        .fold(area, Area::with)
}

/// Pages as Windows paints them.
#[derive(Default)]
pub struct Painted {
    paper: Option<Option<Paper>>,
    pages: HashMap<usize, Option<Seen>>,
}

impl Painted {
    /// A part of a page as PNG.
    pub fn cut(&mut self, input: &Path, page: usize, sheet: &Sheet, area: Area) -> Option<Vec<u8>> {
        let paper = self.paper.get_or_insert_with(|| Paper::open(input).ok()).as_ref()?;
        // One page after the other is wanted, and each needs much room.
        if !self.pages.contains_key(&page) {
            self.pages.clear();
        }
        let seen =
            self.pages.entry(page).or_insert_with(|| paper.seen(page as u32, Size::DotsAnInch(DOTS_AN_INCH)).ok()).as_ref()?;
        let step = [seen.width as f64 / sheet.width, seen.height as f64 / sheet.height];
        let at = |place: f64, step: f64, most: usize| ((place * step).round().max(0.0) as usize).min(most);
        let (left, right) = (at(area.left - 1.0, step[0], seen.width), at(area.right + 1.0, step[0], seen.width));
        let (top, bottom) = (at(area.top - 1.0, step[1], seen.height), at(area.bottom + 1.0, step[1], seen.height));
        if left >= right || top >= bottom {
            return None;
        }
        let rows = seen.dots.chunks_exact(seen.width).take(bottom).skip(top);
        let dots: Vec<u8> = rows.flat_map(|row| row[left..right].iter().flatten().copied()).collect();
        // An empty part shows nothing.
        let is_empty = dots.chunks_exact(3).all(|dot| *dot == dots[..3]);
        if is_empty { None } else { png::quick(right - left, 3, &dots, f64::from(DOTS_AN_INCH)) }
    }
}
