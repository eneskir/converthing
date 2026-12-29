//! What a document needs to know of a page besides its letters: lines, boxes, drawings, pictures, and what the file says of
//! its parts.

use std::collections::HashMap;
use std::rc::Rc;

use super::{Paint, Painter, cutting, text_string};
use crate::matrix::{Bounds, Matrix};
use crate::pdf::object::{Dict, Object};
use crate::vector::{Color, Point, Segment};

/// More lines and drawings than this are a map or a plan.
const MOST: usize = 50_000;

#[derive(Default)]
pub struct Look {
    /// Straight ones that run across or down, as thick as they are.
    pub lines: Vec<Bounds>,
    /// Areas with a colour that is not white.
    pub boxes: Vec<Bounds>,
    /// Everything else that is drawn.
    pub drawn: Vec<Bounds>,
    pub pictures: Vec<Seen>,
    raw: HashMap<usize, Rc<[u8]>>,
    tags: Vec<Tag>,
}

/// What the file says about a part of the content.
#[derive(Default)]
struct Tag {
    number: Option<u32>,
    is_outside: bool,
    /// What its letters say, and how many words there were before it.
    says: Option<(usize, String)>,
}

/// A picture as the page shows it.
pub struct Seen {
    pub dict: Dict,
    pub raw: Rc<[u8]>,
    pub resources: Dict,
    pub matrix: Matrix,
    /// What of it can be seen.
    pub area: Bounds,
    /// Of a picture that only says where its colour is.
    pub color: Option<Color>,
    pub tag: Option<u32>,
    pub is_outside: bool,
}

fn is_white(color: Color) -> bool {
    const NEARLY: f64 = 0.02;
    match color {
        Color::Gray(light) => light > 1.0 - NEARLY,
        Color::Rgb(parts) => parts.iter().all(|part| *part > 1.0 - NEARLY),
        Color::Cmyk(parts) => parts.iter().all(|part| *part < NEARLY),
    }
}

impl Look {
    fn has_room(&self) -> bool {
        self.lines.len() + self.boxes.len() + self.drawn.len() < MOST
    }

    /// The number the file gives the part that is open, and whether that is no part of what the page says.
    pub fn tag(&self) -> (Option<u32>, bool) {
        self.tags.last().map_or((None, false), |tag| (tag.number, tag.is_outside))
    }
}

impl Painter<'_> {
    fn is_out(&self) -> bool {
        self.layer.as_ref().is_some_and(|(number, _)| self.hidden.contains(number))
            || self.reading.as_ref().is_some_and(|reading| reading.hidden > 0)
    }

    pub(super) fn begin_tag(&mut self, operands: &[Object], resources: &Dict) {
        let Some(reading) = self.reading.as_mut() else { return };
        let Some(look) = reading.look.as_mut() else { return };
        let says = match operands.get(1) {
            Some(Object::Name(name)) => self.file.dict(self.file.dict(resources.get("Properties")).get(&**name)),
            Some(says) => self.file.dict(Some(says)),
            None => Dict::default(),
        };
        let (number, is_outside) = look.tag();
        // The numbers in an object that is drawn on the page are its own.
        let own = self.file.entry(&says, "MCID").number().filter(|_| self.forms == 0).map(|number| number as u32);
        look.tags.push(Tag {
            number: own.or(number),
            is_outside: is_outside || operands.first().and_then(Object::name) == Some("Artifact"),
            says: self.file.entry(&says, "ActualText").string().map(|says| (reading.words.len(), text_string(says))),
        });
    }

    pub(super) fn end_tag(&mut self) {
        let Some(reading) = self.reading.as_mut() else { return };
        let Some((start, says)) = reading.look.as_mut().and_then(|look| look.tags.pop()).and_then(|tag| tag.says) else { return };
        let Some([first, rest @ ..]) = reading.words.get_mut(start..) else { return };
        let Some(back) = first.matrix.inverse() else { return };
        let ends: Vec<_> = rest
            .iter()
            .map(|word| {
                let end = word.matrix.apply(word.width, 0.0);
                back.apply(end.x, end.y)
            })
            .collect();
        // What is said about several lines at once does not tell where they end.
        if ends.iter().any(|end| end.y.abs() > first.size.abs()) {
            return;
        }
        first.width = ends.iter().map(|end| end.x).fold(first.width, f64::max);
        first.text = says;
        first.ends = Vec::new();
        first.unknown = 0;
        reading.words.truncate(start + 1);
    }

    /// Keeps lines and areas instead of painting them.
    pub(super) fn see_path(&mut self, path: &[Segment], is_filled: bool, is_stroked: bool) {
        /// Thicker lines are areas.
        const THICK: f64 = 3.0;
        const SHORTEST: f64 = 3.0;
        const LEAN: f64 = 0.3;
        let is_out = self.is_out();
        let shown = self.state.clip.as_ref().map_or(self.page, |clip| clip.bounds.common(self.page));
        let can_be_seen = |paint: &Paint| match paint {
            Paint::Color(color) => !is_white(*color),
            Paint::Nothing => false,
            _ => true,
        };
        let is_filled = is_filled && can_be_seen(&self.state.fill.paint);
        let is_stroked = is_stroked && can_be_seen(&self.state.stroke.paint);
        let half = self.state.width * self.state.matrix.scale() / 2.0;
        let Some(look) = self.reading.as_mut().and_then(|reading| reading.look.as_mut()) else { return };
        if is_out || !is_filled && !is_stroked {
            return;
        }
        let visible = |area: Bounds| Some(area.common(shown)).filter(|area| area.left <= area.right && area.bottom <= area.top);
        let is_level = |one: Point, other: Point| (one.x - other.x).abs() < LEAN || (one.y - other.y).abs() < LEAN;
        for part in path.chunk_by(|_, next| !matches!(next, Segment::Move(_))) {
            if !look.has_room() {
                return;
            }
            let Some(area) = Bounds::of_path(part) else { continue };
            let mut points: Vec<_> = part
                .iter()
                .filter_map(|step| if let Segment::Move(to) | Segment::Line(to) = step { Some(*to) } else { None })
                .collect();
            let is_straight = !part.iter().any(|step| matches!(step, Segment::Curve(..)));
            if let (Some(first), true) = (points.first().copied(), is_filled || matches!(part.last(), Some(Segment::Close))) {
                points.push(first);
            }
            if !is_straight || !points.windows(2).all(|pair| is_level(pair[0], pair[1])) {
                look.drawn.extend(visible(area));
                continue;
            }
            let (wide, high) = (area.right - area.left, area.top - area.bottom);
            if is_filled && wide.min(high) <= THICK {
                look.lines.extend(visible(area).filter(|_| wide.max(high) > SHORTEST));
            } else if is_filled {
                look.boxes.extend(visible(area));
            }
            if is_stroked {
                for pair in points.windows(2) {
                    let side = Bounds::around([pair[0], pair[1]]);
                    let is_long = |side: &Bounds| (side.right - side.left).max(side.top - side.bottom) > SHORTEST;
                    look.lines.extend(side.filter(is_long).and_then(|side| visible(side.grown(half.min(THICK)))));
                }
            }
        }
    }

    pub(super) fn see_picture(&mut self, dict: &Dict, raw: &[u8], place: Option<usize>, resources: &Dict) {
        let is_stencil = self.file.entry(dict, "ImageMask") == Object::Bool(true);
        let color = if is_stencil { self.color(false) } else { None };
        let is_out = self.is_out() || is_stencil && color.is_none();
        let matrix = self.state.matrix;
        let whole = Bounds::of_square(matrix).map(|area| area.common(self.page));
        let clip = self.state.clip.clone();
        let Some(look) = self.reading.as_mut().and_then(|reading| reading.look.as_mut()) else { return };
        let area = whole.and_then(|whole| {
            let clips = cutting(clip, whole)?;
            Some(clips.iter().fold(whole, |area, clip| area.common(clip.bounds)))
        });
        let Some(area) = area.filter(|area| !is_out && area.left < area.right && area.bottom < area.top) else { return };
        let raw = match place {
            Some(place) => look.raw.entry(place).or_insert_with(|| raw.into()).clone(),
            None => raw.into(),
        };
        let (tag, is_outside) = look.tag();
        let (dict, resources) = (dict.clone(), resources.clone());
        look.pictures.push(Seen { dict, raw, resources, matrix, area, color, tag, is_outside });
    }
}
