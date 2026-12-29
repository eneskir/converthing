//! Many small pictures in rows on white, each with a line of words below it.

use std::env;
use std::path::Path;

use crate::error::{Error, Result};

use super::dots::Dots;
use super::ffmpeg::{self, Input};

/// How the pictures lie, all lengths in dots.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    /// Width and height of a picture.
    pub cell: (usize, usize),
    columns: usize,
    rows: usize,
    count: usize,
    gap: usize,
    /// How high the words are.
    words: usize,
}

impl Grid {
    /// For pictures of this shape out of a video that is so long and has so many. A long one gets more of them, unless somebody
    /// has `asked` for a number, which may leave the last row unfilled.
    pub fn of((width, height): (usize, usize), seconds: f64, most: usize, asked: Option<usize>) -> Self {
        /// Up to so many seconds, so many pictures.
        const COUNTS: [(f64, usize); 6] = [(4.0, 6), (20.0, 9), (60.0, 12), (300.0, 16), (1200.0, 20), (3600.0, 30)];
        const LONG: usize = 40;
        const MOST: usize = 400;
        /// How much wider than high the whole should be, to be seen well on a screen.
        const SHAPE: f64 = 1.5;
        const ACROSS: usize = 2400;
        const LONGEST: usize = 640;
        let (width, height) = (width.max(1), height.max(1));
        let usual = COUNTS.iter().find(|(most, _)| seconds <= *most).map_or(LONG, |(_, count)| *count);
        let wanted = asked.map_or(usual, |asked| asked.clamp(1, MOST)).min(most.max(1));
        let cost = |columns: usize, rows: usize| {
            let shape = (columns * width) as f64 / (rows * height) as f64;
            (shape / SHAPE).ln().abs() + 2.0 * (columns * rows).abs_diff(wanted) as f64 / wanted as f64
        };
        let ways = (1..=wanted).flat_map(|columns| [wanted / columns, wanted.div_ceil(columns)].map(|rows| (columns, rows)));
        let ways =
            ways.filter(|(columns, rows)| if asked.is_some() { columns * rows >= wanted } else { columns * rows <= most.max(1) });
        let (columns, rows) = ways.min_by(|one, other| cost(one.0, one.1).total_cmp(&cost(other.0, other.1))).unwrap_or((1, 1));
        let scale = [ACROSS as f64 / (columns * width) as f64, LONGEST as f64 / width.max(height) as f64, 1.0];
        let scale = scale.into_iter().fold(1.0, f64::min);
        let cell = [width, height].map(|side| ((side as f64 * scale).round() as usize).max(1));
        let long = cell[0].max(cell[1]);
        let count = if asked.is_some() { wanted } else { columns * rows };
        Self { cell: (cell[0], cell[1]), columns, rows, count, gap: (long / 32).max(4), words: (long / 24).clamp(12, 26) }
    }

    pub fn count(&self) -> usize {
        self.count
    }

    /// Room for the words below a picture.
    fn line(&self) -> usize {
        self.words * 7 / 4
    }

    fn size(&self) -> (usize, usize) {
        let width = self.columns * (self.cell.0 + self.gap) + 3 * self.gap;
        let height = self.rows * (self.cell.1 + self.gap + self.line()) + 3 * self.gap;
        (width, height)
    }

    /// The upper left corner of a picture.
    fn place(&self, number: usize) -> (usize, usize) {
        let (column, row) = (number % self.columns, number / self.columns);
        let left = 2 * self.gap + column * (self.cell.0 + self.gap);
        (left, 2 * self.gap + row * (self.cell.1 + self.gap + self.line()))
    }
}

/// The sheet as a PAM. Each picture is one too, and has the size that the grid asks for.
pub fn draw(grid: &Grid, cells: &[(&[u8], String)]) -> Result<Vec<u8>> {
    let (width, height) = grid.size();
    let mut sheet = vec![255; width * height * 3];
    for (number, (pam, _)) in cells.iter().enumerate().take(grid.count()) {
        let dots =
            Dots::read(pam).filter(|dots| dots.depth == 3 && (dots.width, dots.height) == grid.cell).ok_or(Error::Broken)?;
        let (left, top) = grid.place(number);
        for (y, line) in dots.bytes.chunks_exact(dots.width * 3).enumerate() {
            let at = ((top + y) * width + left) * 3;
            sheet[at..at + line.len()].copy_from_slice(line);
        }
    }
    let write = |steps: &str| {
        let filter = format!("[0:0]{steps},format=rgb24[o]");
        let words = ["-filter_complex", &filter, "-map", "[o]", "-frames:v", "1", "-c:v", "pam", "-f", "image2pipe", "pipe:1"];
        let raw = Some(("rgb24", width, height));
        ffmpeg::take(&Input { bytes: Some(&sheet), raw, ..Input::whole(Path::new("")) }, &words).map(|(pam, _)| pam)
    };
    let labels: Vec<_> = cells.iter().enumerate().map(|(number, (_, words))| label(grid, number, words)).collect();
    // Without the font, or without the part of FFmpeg that draws words, the pictures alone are worth having.
    write(&labels.join(",")).or_else(|_| write("null"))
}

fn label(grid: &Grid, number: usize, words: &str) -> String {
    let windows = env::var("SystemRoot").unwrap_or_else(|_| "C:/Windows".into()).replace(char::from(92), "/");
    let font = format!("{windows}/Fonts/segoeui.ttf").replace(':', "\\\\:");
    let words = words.replace(':', "\\\\:");
    let (left, top) = grid.place(number);
    let (top, size) = (top + grid.cell.1 + grid.words / 2, grid.words);
    // Every line begins at the same height, whatever letters are in it.
    format!("drawtext=fontfile={font}:text={words}:x={left}:y={top}:fontsize={size}:fontcolor=0x555555:y_align=font")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sheet_suits_the_shape_and_the_length() {
        let sheet = |size, seconds, most| {
            let grid = Grid::of(size, seconds, most, None);
            (grid.columns, grid.rows, grid.cell)
        };
        assert_eq!(sheet((1920, 1080), 45.0, 1000), (3, 4, (640, 360)));
        assert_eq!(sheet((1080, 1920), 45.0, 1000), (6, 2, (360, 640)));
        assert_eq!(sheet((1920, 1080), 7200.0, 100_000), (6, 7, (400, 225)));
        assert_eq!(sheet((320, 180), 0.1, 2), (1, 2, (320, 180)));
        assert_eq!(sheet((320, 180), 0.0, 0), (1, 1, (320, 180)));
        for (size, seconds) in [((7680, 100), 30.0), ((90, 4000), 30.0), ((1, 1), 9e9)] {
            let (width, height) = Grid::of(size, seconds, 5000, None).size();
            assert!(width * height < 20_000_000, "{size:?} {width} {height}");
        }
    }

    #[test]
    fn a_sheet_has_as_many_as_somebody_wants() {
        let sheet = |asked, most| {
            let grid = Grid::of((1920, 1080), 45.0, most, Some(asked));
            (grid.columns, grid.rows, grid.count())
        };
        assert_eq!(sheet(1, 1000), (1, 1, 1));
        assert_eq!(sheet(7, 1000), (3, 3, 7));
        assert_eq!(sheet(12, 1000), (3, 4, 12));
        assert_eq!(sheet(100, 1000).2, 100);
        assert_eq!(sheet(100, 5).2, 5);
        assert_eq!(sheet(0, 1000).2, 1);
        for asked in 1..=100 {
            let (columns, rows, count) = sheet(asked, 1000);
            assert!(count == asked && columns * rows >= asked && columns * (rows - 1) < asked, "{asked}: {columns} x {rows}");
        }
    }

    #[test]
    fn pictures_do_not_touch() {
        let grid = Grid::of((1920, 1080), 45.0, 1000, None);
        let (width, height) = grid.size();
        let (left, top) = grid.place(grid.count() - 1);
        assert_eq!((left + grid.cell.0 + 2 * grid.gap, top + grid.cell.1 + grid.line() + 2 * grid.gap), (width, height));
        assert_eq!(grid.place(1).0 - grid.place(0).0, grid.cell.0 + grid.gap);
    }
}
