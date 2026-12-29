//! Fills pages with strips, and sets the notes at the foot of the page where their marks stand.

use std::collections::{HashSet, VecDeque};

use super::table::gap;
use super::{Band, Colour, FOOT, Paint, Part, Slab, TEXT, TOP};

#[derive(Default)]
pub struct Page {
    /// With their places from the top of the page.
    pub parts: Vec<Part>,
}

/// Rows higher than this may be cut by the end of a page.
const TALLEST: f64 = (FOOT - TOP) / 3.0;
/// Between the text and the notes: the line there is in the middle of it.
const ABOVE_NOTES: f64 = 16.0;
/// The part of a page that notes from the page before may take.
const MOST_NOTES: f64 = (FOOT - TOP) * 0.6;

struct Filler {
    pages: Vec<Page>,
    page: Page,
    /// Where the next strip begins, without the room above it.
    y: f64,
    last: Option<Slab>,
    /// The stripes of the last strip, by their places in the page.
    bands: Vec<usize>,
    notes: Vec<Vec<Slab>>,
    set: HashSet<usize>,
    foot: Vec<Slab>,
    /// What had no room at the foot.
    late: VecDeque<Slab>,
}

pub fn placed(slabs: Vec<Slab>, notes: Vec<Vec<Slab>>) -> Vec<Page> {
    let mut filler = Filler {
        pages: Vec::new(),
        page: Page::default(),
        y: TOP,
        last: None,
        bands: Vec::new(),
        notes,
        set: HashSet::new(),
        foot: Vec::new(),
        late: VecDeque::new(),
    };
    filler.fill(slabs.into());
    filler.pages
}

/// The numbers of all notes in the strip.
fn notes_in(slab: &Slab, out: &mut Vec<usize>) {
    out.extend(&slab.notes);
    for (slab, _) in slab.rows.iter().flat_map(|rows| rows.cells()).flatten() {
        notes_in(slab, out);
    }
}

fn tall(slabs: &[Slab]) -> f64 {
    slabs.iter().map(|slab| slab.height).sum::<f64>() + slabs.windows(2).map(|pair| gap(&pair[0], &pair[1])).sum::<f64>()
}

impl Filler {
    fn fill(&mut self, mut waiting: VecDeque<Slab>) {
        while !waiting.is_empty() {
            if std::mem::take(&mut waiting[0].begins_page) && self.last.is_some() {
                self.turn();
            }
            let count = waiting.iter().position(|slab| !slab.is_tied).map_or(waiting.len(), |last| last + 1);
            let is_top = self.last.is_none();
            if is_top && let Some(heads) = heads_of(&waiting[0]) {
                heads.into_iter().for_each(|head| self.put(head));
                self.cut_or_put(&mut waiting);
                continue;
            }
            if self.has_room(waiting.iter().take(count)) {
                for slab in waiting.drain(..count).collect::<Vec<_>>() {
                    self.put(slab);
                }
                continue;
            }
            if is_top {
                self.cut_or_put(&mut waiting);
                continue;
            }
            // A table goes on below its head, and rows below others, as far as they fit.
            let is_cut = waiting[count - 1].rows.is_some() && {
                let above = tall(&waiting.make_contiguous()[..count]) - waiting[count - 1].height;
                self.cut(&mut waiting, count - 1, above, false)
            };
            if !is_cut {
                self.turn();
            }
        }
        // Empty lines at the end need no page of their own.
        if !self.page.parts.is_empty() || !self.foot.is_empty() {
            self.turn();
        }
        while !self.late.is_empty() {
            self.start_foot();
            self.turn();
        }
        // Whoever opens a file without words still finds a page.
        if self.pages.is_empty() {
            self.pages.push(Page::default());
        }
    }

    /// At the top of a page something has to be set, whatever its size.
    fn cut_or_put(&mut self, waiting: &mut VecDeque<Slab>) {
        if self.has_room(waiting.iter().take(1)) || waiting[0].rows.is_none() || !self.cut(waiting, 0, 0.0, true) {
            waiting.pop_front().into_iter().for_each(|slab| self.put(slab));
        }
    }

    /// Sets the strips up to this one, and as much of it as there is room for.
    fn cut(&mut self, waiting: &mut VecDeque<Slab>, at: usize, above: f64, is_forced: bool) -> bool {
        let Some(rows) = &waiting[at].rows else { return false };
        let room = self.room() - self.gap_before(&waiting[0]) - above;
        let mut found = rows.cut(room, TALLEST, is_forced);
        // The notes of the part that stays need room too.
        for _ in 0..4 {
            let Some((first, _)) = &found else { return false };
            let first = first.clone().strip(&waiting[at]);
            let height = first.height;
            let needed = self.foot_for(waiting.iter().take(at).chain([&first]));
            if height + needed <= room || is_forced {
                break;
            }
            let less = room - needed;
            found = if less > 0.0 { rows.cut(less, TALLEST, false) } else { None };
        }
        let Some((first, rest)) = found else { return false };
        let last = waiting[at].clone();
        for slab in waiting.drain(..at).collect::<Vec<_>>() {
            self.put(slab);
        }
        self.put(first.strip(&last));
        if rest.is_empty() {
            waiting.pop_front();
        } else {
            waiting[0] = rest.strip(&last);
            self.turn();
        }
        true
    }

    fn room(&self) -> f64 {
        FOOT - self.y - self.foot_height()
    }

    fn foot_height(&self) -> f64 {
        if self.foot.is_empty() { 0.0 } else { tall(&self.foot) + ABOVE_NOTES }
    }

    fn gap_before(&self, slab: &Slab) -> f64 {
        self.last.as_ref().map_or(0.0, |last| gap(last, slab))
    }

    /// What the first lines of the notes need whose marks are in these strips.
    fn foot_for<'a>(&self, slabs: impl Iterator<Item = &'a Slab>) -> f64 {
        const LINES: usize = 2;
        let mut notes = Vec::new();
        slabs.for_each(|slab| notes_in(slab, &mut notes));
        notes.retain(|note| !self.set.contains(note));
        if notes.is_empty() {
            return 0.0;
        }
        // Notes that wait already leave no room for more.
        let new = if self.late.is_empty() { &notes[..] } else { &[] };
        let lines = new.iter().filter_map(|note| self.notes.get(*note)).map(|note| {
            let first = &note[..note.len().min(LINES)];
            tall(first) + first.first().map_or(0.0, |slab| slab.above)
        });
        lines.sum::<f64>() + if self.foot.is_empty() { ABOVE_NOTES } else { 0.0 }
    }

    fn has_room<'a>(&self, slabs: impl Iterator<Item = &'a Slab> + Clone) -> bool {
        let (mut height, mut last) = (0.0, self.last.as_ref());
        for slab in slabs.clone() {
            height += last.map_or(0.0, |last| gap(last, slab)) + slab.height;
            last = Some(slab);
        }
        height + self.foot_for(slabs) <= self.room() + 0.01
    }

    fn put(&mut self, slab: Slab) {
        self.y += self.gap_before(&slab);
        let mut bands = std::mem::take(&mut self.bands);
        paint(&slab, self.y, self.last.as_ref().map(|last| last.below.max(slab.above)), &mut bands, &mut self.page.parts);
        self.bands = bands;
        self.y += slab.height;
        let mut notes = Vec::new();
        notes_in(&slab, &mut notes);
        self.last = Some(slab);
        for note in notes {
            if self.set.insert(note) {
                let slabs = self.notes.get_mut(note).map(std::mem::take).unwrap_or_default();
                self.late.extend(slabs);
            }
        }
        self.fill_foot(FOOT - self.y);
    }

    /// Takes as many of the waiting notes as fit.
    fn fill_foot(&mut self, room: f64) {
        while let Some(next) = self.late.front() {
            let above = self.foot.last().map_or(ABOVE_NOTES, |last| gap(last, next));
            let height = self.foot_height();
            if height + above + next.height > room + 0.01 {
                break;
            }
            self.foot.extend(self.late.pop_front());
        }
    }

    fn start_foot(&mut self) {
        self.fill_foot(MOST_NOTES);
        // A note that is higher than that has to stand somewhere.
        if self.foot.is_empty() {
            self.foot.extend(self.late.pop_front());
        }
    }

    /// Ends the page.
    fn turn(&mut self) {
        const RULE: (f64, f64) = (56.0, 0.5);
        if self.last.is_none() && self.foot.is_empty() {
            return;
        }
        if !self.foot.is_empty() {
            let mut y = FOOT - tall(&self.foot);
            let rule = Paint::Fill { width: RULE.0, height: RULE.1, colour: Colour::GREY };
            self.page.parts.push(Part::new(TEXT.left, y - ABOVE_NOTES / 2.0, None, rule));
            let foot = std::mem::take(&mut self.foot);
            let mut bands = Vec::new();
            for (at, slab) in foot.iter().enumerate() {
                let above = (at > 0).then(|| gap(&foot[at - 1], slab));
                y += above.unwrap_or(0.0);
                paint(slab, y, above, &mut bands, &mut self.page.parts);
                y += slab.height;
            }
        }
        self.pages.push(std::mem::take(&mut self.page));
        (self.y, self.last) = (TOP, None);
        self.bands.clear();
        if !self.late.is_empty() {
            self.start_foot();
        }
    }
}

/// What stands above the row again on a new page, unless it takes too much of it.
fn heads_of(slab: &Slab) -> Option<Vec<Slab>> {
    let heads = slab.rows.as_ref()?.heads.as_ref()?;
    (tall(heads) < TALLEST).then(|| heads.to_vec())
}

/// Puts the parts of a strip on the page. `bands` has the stripes of the strip above, by their places among the parts.
fn paint(slab: &Slab, y: f64, above: Option<f64>, bands: &mut Vec<usize>, out: &mut Vec<Part>) {
    let last = std::mem::take(bands);
    let mut is_joined = above.is_some();
    for (at, Band { left, width, colour, goes_on }) in slab.bands.iter().copied().enumerate() {
        is_joined &= goes_on;
        // One stripe, so that no hair of light shows between two.
        if let Some(place) = last.get(at).copied().filter(|_| is_joined)
            && let Part { y: top, what: Paint::Fill { height, .. }, .. } = &mut out[place]
        {
            *height = y + slab.height - *top;
            bands.push(place);
            continue;
        }
        bands.push(out.len());
        out.push(Part::new(left, y, None, Paint::Fill { width, height: slab.height, colour }));
    }
    let down = |part: &Part| Part { y: part.y + y, ..part.clone() };
    out.extend(slab.parts.iter().map(down));
    if let Some(rows) = &slab.rows {
        out.extend(rows.lines().iter().map(down));
        for cell in rows.cells() {
            let mut bands = Vec::new();
            for (at, (slab, top)) in cell.iter().enumerate() {
                let above = (at > 0).then(|| gap(cell[at - 1].0, slab));
                paint(slab, y + top, above, &mut bands, out);
            }
        }
    }
}
