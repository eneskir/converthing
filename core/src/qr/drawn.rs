//! Bar codes on paper: dark fields, with what they say below them.

use super::bars::{Bars, Guards};
use crate::error::Result;
use crate::kind::Kind;
use crate::sheet::{Ink, Letters, Mark, Page, Sheet};
use crate::vector::Point;

/// The narrowest bar, in points: a third of a millimetre, as on goods, which is four dots at 300 dots an inch.
const MODULE: f64 = 0.96;
/// How many dots each point has in a picture. Edges of bars lie between dots with it.
const DOTS: f64 = 600.0 / 72.0;
/// As on goods.
const HEIGHT: f64 = 65.0 * MODULE;
/// So much further the long bars go down.
const LONGER: f64 = 5.0 * MODULE;
/// Light on both sides, without which no scanner finds the code.
const ROOM: usize = 11;
const LETTERS: f64 = 11.5 * MODULE;

pub fn write(bars: &Bars, to: Kind) -> Result<Vec<u8>> {
    let letters = Letters::of_windows()?;
    let sheet = Sheet { pages: vec![page(bars, &letters)], letters };
    match to {
        Kind::Pdf => sheet.pdf(),
        Kind::Svg => Ok(sheet.svg()?.into_bytes()),
        _ => sheet.png(DOTS),
    }
}

fn page(bars: &Bars, letters: &Letters) -> Page {
    let count: usize = bars.runs.iter().map(|&run| usize::from(run)).sum();
    let mut marks = Vec::new();
    let top = 5.0 * MODULE;
    let mut from = 0;
    for (at, &run) in bars.runs.iter().enumerate() {
        if at % 2 == 0 {
            let height = if bars.is_long(from) { HEIGHT + LONGER } else { HEIGHT };
            marks.push(Mark::Field([(ROOM + from) as f64 * MODULE, top, f64::from(run) * MODULE, height], Ink::BLACK));
        }
        from += usize::from(run);
    }
    let base = top + HEIGHT + 10.0 * MODULE;
    let room = (count + 2 * ROOM - 2) as f64 * MODULE;
    for (text, middle) in bars.words(count) {
        let whole = letters.width(&text, 1.0);
        let size = if whole > 0.0 { LETTERS.min(room / whole) } else { LETTERS };
        let x = (ROOM as f64 + middle) * MODULE - whole * size / 2.0;
        marks.push(Mark::Text(Point { x, y: base }, size, letters.set(&text), Ink::BLACK));
    }
    Page { width: (count + 2 * ROOM) as f64 * MODULE, height: base + 5.0 * MODULE, marks }
}

impl Bars {
    /// Whether the bar at this module is one of those that go down between the digits.
    fn is_long(&self, module: usize) -> bool {
        match self.guards {
            Guards::None => false,
            Guards::Short => module < 3 || (31..36).contains(&module) || module >= 64,
            Guards::Long => module < 3 || (45..50).contains(&module) || module >= 92,
            // The first digit and the last one stand beside the code, so their bars are long too.
            Guards::America => module < 10 || (45..50).contains(&module) || module >= 85,
        }
    }

    /// What stands below, in parts, and in which module the middle of each is.
    fn words(&self, count: usize) -> Vec<(String, f64)> {
        let part = |from: usize, to: usize| self.text[from..to].to_owned();
        match self.guards {
            Guards::None => vec![(self.text.clone(), count as f64 / 2.0)],
            Guards::Short => vec![(part(0, 4), 17.0), (part(4, 8), 50.0)],
            Guards::Long => vec![(part(0, 1), -5.0), (part(1, 7), 24.0), (part(7, 13), 71.0)],
            Guards::America => vec![(part(0, 1), -5.0), (part(1, 6), 27.5), (part(6, 11), 67.5), (part(11, 12), 100.0)],
        }
    }
}
