//! Sets code: every line as it is, on a ground of its own.

use super::super::{Align, Style};
use super::blocks::band;
use super::line::{Look, Text};
use super::tree::Node;
use super::{Area, Colour, Manner, Setter, Slab};

/// A line of 80 letters has room between the margins.
const SIZE: f64 = 8.8;
const LEADING: f64 = 12.6;
const EDGE: f64 = 10.0;
/// What stands before the rest of a line that was too long.
const GOES_ON: &str = "↳";

impl Setter<'_> {
    pub fn code(&mut self, text: &str, outer: &Manner, area: Area, node: Node) -> Vec<Slab> {
        const TOGETHER: usize = 6;
        const TAB: &str = "    ";
        let share = (outer.size / Manner::TEXT.size).min(1.0);
        let manner = Manner { size: SIZE * share, leading: LEADING * share, gap: 0.0, ..*outer };
        let edge = if area.width() > EDGE * 8.0 { EDGE } else { 0.0 };
        let inner = Area { left: area.left + edge, right: area.right - edge };
        let paragraph = self.tree.node(node, "P");
        let node = self.tree.node(paragraph, "Code");
        let slot = self.tree.slot(node);
        let mut slabs: Vec<Slab> = Vec::new();
        for line in text.trim_end_matches('\n').split('\n') {
            let line = line.trim_end_matches('\r').replace('\t', TAB);
            self.line_of_code(&line, slot, &manner, inner, &mut slabs);
        }
        let count = slabs.len();
        for (at, slab) in slabs.iter_mut().enumerate() {
            slab.is_tied = at + 1 < count && (count <= TOGETHER || at < 1 || at + 2 == count);
        }
        if let Some(first) = slabs.first_mut() {
            first.push_down(edge * 0.8);
            first.above = outer.gap + 2.0;
        }
        if let Some(last) = slabs.last_mut() {
            last.height += edge * 0.8;
            last.below = outer.gap + 2.0;
        }
        band(&mut slabs, area.left, area.width(), Colour::SHADE);
        slabs
    }

    fn line_of_code(&mut self, line: &str, slot: usize, manner: &Manner, area: Area, out: &mut Vec<Slab>) {
        const SET_IN: f64 = 2.0;
        // The size is set already.
        let mut look = manner.look(Style::CODE, Some(slot));
        look.size = manner.size;
        let letter = self.cast.width(self.cast.glyph(look.role, ' ')) * look.size;
        let letters: Vec<char> = line.chars().collect();
        let mut rest = &letters[..];
        let start = rest.iter().take_while(|letter| **letter == ' ').count() as f64 * letter;
        let mut left = area.left;
        loop {
            let place = Area { left, right: area.right };
            let (now, later) = rest.split_at(self.count_that_fits(rest, &look, place.width()));
            let mut text = Text::default();
            text.add(now.iter().copied(), &look);
            rest = later;
            let mut slabs = Vec::new();
            // It has room, so it becomes one line.
            let wide = Area { left, right: f64::MAX };
            self.lines(&text, Align::Left, false, manner, wide, &mut slabs);
            if left > area.left
                && let Some(first) = slabs.first_mut()
            {
                let mut look = look.clone();
                (look.slot, look.colour) = (None, Colour::GREY);
                self.set_beside(
                    GOES_ON,
                    (Align::Right, false),
                    &look,
                    manner,
                    Area { left: area.left, right: left - 2.0 },
                    first,
                );
            }
            out.extend(slabs);
            if rest.is_empty() {
                break;
            }
            left = area.left + (start + SET_IN * letter).min(area.width() / 2.0);
        }
    }

    /// How many of these letters go into a line. It ends behind a sign or a word where there is one near its end.
    fn count_that_fits(&self, letters: &[char], look: &Look, width: f64) -> usize {
        let step = |letter: &char| self.cast.width(self.cast.glyph(look.role, *letter)) * look.size;
        let mut sum = 0.0;
        let fits = letters.iter().take_while(|letter| {
            sum += step(letter);
            sum <= width + 0.01
        });
        let count = fits.count().max(1);
        if count >= letters.len() {
            return letters.len();
        }
        let least = count * 2 / 3;
        let end = (least.max(1)..=count).rev().find(|at| !letters[at - 1].is_alphanumeric() && letters[at - 1] != '_');
        end.unwrap_or(count)
    }
}

impl Slab {
    pub fn push_down(&mut self, by: f64) {
        self.height += by;
        self.base += by;
        self.parts.iter_mut().for_each(|part| part.y += by);
    }
}
