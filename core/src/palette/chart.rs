//! A chart of a palette: every colour as a field with its name and its numbers.

use crate::error::Result;
use crate::sheet::{Ink, Letters, Mark, Page, Sheet};
use crate::vector::Point;

use super::{Colour, Palette, Sort, Swatch};

/// A sheet of A4, in points.
const WIDTH: f64 = 595.0;
const HEIGHT: f64 = 842.0;
const MARGIN: f64 = 42.0;

/// How the fields stand.
struct Grid {
    columns: usize,
    gap: f64,
    /// Of a field.
    height: f64,
    name: f64,
    numbers: f64,
    name_lines: usize,
    /// Whether all numbers are told, or only those of a screen.
    is_full: bool,
}

const LARGE: Grid = Grid { columns: 4, gap: 15.0, height: 72.0, name: 8.5, numbers: 7.0, name_lines: 2, is_full: true };
const SMALL: Grid = Grid { columns: 8, gap: 9.0, height: 36.0, name: 6.0, numbers: 5.5, name_lines: 1, is_full: false };
/// With more colours the fields are small ones.
pub const MANY: usize = 60;

const FAINT: f32 = 0.42;

/// On one page that is as high as it takes, or on pages of A4.
pub fn of(palette: &Palette, is_one: bool) -> Result<Sheet> {
    let mut chart = Chart { letters: Letters::of_windows()?, pages: Vec::new(), marks: Vec::new(), at: MARGIN, is_one };
    let grid = if palette.swatches.len() > MANY { SMALL } else { LARGE };
    chart.line(MARGIN, 20.0, &palette.name, WIDTH - 2.0 * MARGIN, &Ink::BLACK);
    let count = palette.swatches.len();
    chart.at += 4.0;
    chart.line(MARGIN, 8.0, &format!("{count} {}", if count == 1 { "colour" } else { "colours" }), WIDTH, &Ink::grey(FAINT));
    chart.at += 18.0;
    for (group, run) in palette.runs() {
        let mut heading = group.filter(|name| !name.is_empty());
        for row in run.chunks(grid.columns) {
            chart.row(row, &grid, heading.take());
        }
        chart.at += 8.0;
    }
    chart.end_page();
    Ok(Sheet { letters: chart.letters, pages: chart.pages })
}

struct Chart {
    letters: Letters,
    pages: Vec<Page>,
    marks: Vec<Mark>,
    at: f64,
    is_one: bool,
}

impl Chart {
    fn end_page(&mut self) {
        let height = if self.is_one { (self.at - 8.0 + MARGIN).ceil() } else { HEIGHT };
        self.pages.push(Page { width: WIDTH, height, marks: std::mem::take(&mut self.marks) });
        self.at = MARGIN;
    }

    fn line(&mut self, left: f64, size: f64, text: &str, room: f64, ink: &Ink) {
        for line in self.letters.lines(text, size, room, 1) {
            self.at += size;
            self.marks.push(Mark::Text(Point { x: left, y: self.at }, size, self.letters.set(&line), ink.clone()));
        }
    }

    fn row(&mut self, row: &[Swatch], grid: &Grid, heading: Option<&str>) {
        const LEADING: f64 = 1.3;
        const HEADING: f64 = 11.0;
        let room = WIDTH - 2.0 * MARGIN;
        // Whole thirds of a point are whole dots in a picture.
        let width = ((room - grid.gap * (grid.columns - 1) as f64) / grid.columns as f64 * 3.0).floor() / 3.0;
        let texts: Vec<(Vec<String>, Vec<String>)> = row
            .iter()
            .map(|swatch| (self.letters.lines(&swatch.name, grid.name, width, grid.name_lines), numbers(swatch, grid.is_full)))
            .collect();
        let high = |(name, numbers): &(Vec<String>, Vec<String>)| {
            (name.len() as f64 * grid.name + numbers.len() as f64 * grid.numbers) * LEADING
        };
        let height = grid.height + 4.0 + texts.iter().map(high).fold(0.0, f64::max) + grid.gap;
        let above = if heading.is_some() { HEADING * 2.6 } else { 0.0 };
        if !self.is_one && self.at + above + height - grid.gap > HEIGHT - MARGIN {
            self.end_page();
        }
        if let Some(heading) = heading {
            self.at += HEADING * 0.6;
            self.line(MARGIN, HEADING, heading, room, &Ink::BLACK);
            self.at += HEADING;
        }
        self.at = (self.at * 3.0).ceil() / 3.0;
        let top = self.at;
        for (column, (swatch, (name, numbers))) in row.iter().zip(texts).enumerate() {
            let left = MARGIN + column as f64 * (width + grid.gap);
            self.field([left, top, width, grid.height], swatch);
            self.at = top + grid.height + 4.0;
            for (lines, size, ink) in [(name, grid.name, Ink::BLACK), (numbers, grid.numbers, Ink::grey(FAINT))] {
                for line in lines {
                    self.line(left, size, &line, width, &ink);
                    self.at += size * (LEADING - 1.0);
                }
            }
        }
        self.at = top + height;
    }

    fn field(&mut self, [left, top, width, height]: [f64; 4], swatch: &Swatch) {
        /// Lighter ones would not be seen on paper.
        const LIGHT: f32 = 0.9;
        const EDGE: f64 = 1.0 / 3.0;
        let name = (swatch.sort == Sort::Spot).then(|| swatch.name());
        let ink = Ink(swatch.colour, name);
        if swatch.colour.seen().iter().all(|light| *light > LIGHT) {
            self.marks.push(Mark::Field([left, top, width, height], Ink::grey(0.78)));
            self.marks.push(Mark::Field([left + EDGE, top + EDGE, width - 2.0 * EDGE, height - 2.0 * EDGE], ink));
        } else {
            self.marks.push(Mark::Field([left, top, width, height], ink));
        }
    }
}

fn numbers(swatch: &Swatch, is_full: bool) -> Vec<String> {
    let hex = swatch.colour.hex().to_uppercase();
    if !is_full {
        return vec![hex];
    }
    let mut lines = vec![hex, swatch.colour.told()];
    if !matches!(swatch.colour, Colour::Rgb(_)) {
        lines.swap(0, 1);
    }
    if swatch.sort == Sort::Spot {
        lines.push("Spot colour".into());
    }
    lines
}
