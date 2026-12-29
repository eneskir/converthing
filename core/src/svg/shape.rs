//! Lengths, changes of place and paths as an SVG file writes them.

use crate::matrix::Matrix;
use crate::vector::{Point, Segment};

/// What lengths that are not plain numbers refer to.
#[derive(Clone, Copy, Debug)]
pub struct Room {
    pub width: f64,
    pub height: f64,
    /// The size of the letters here, and of those at the root.
    pub letters: f64,
    pub first_letters: f64,
}

/// Which side a part of a hundred is meant of.
#[derive(Clone, Copy, PartialEq)]
pub enum Side {
    Across,
    Down,
    /// Of neither: the mean of both, as the standard has it.
    Both,
}

impl Room {
    pub fn side(&self, side: Side) -> f64 {
        match side {
            Side::Across => self.width,
            Side::Down => self.height,
            Side::Both => (self.width.hypot(self.height)) / std::f64::consts::SQRT_2,
        }
    }

    /// The length in dots, of which an inch has 96.
    pub fn length(&self, text: &str, side: Side) -> Option<f64> {
        let mut words = Words::new(text);
        let number = words.number()?;
        let whole = match words.rest().trim().to_ascii_lowercase().as_str() {
            "" | "px" => 1.0,
            "%" => self.side(side) / 100.0,
            "pt" => 96.0 / 72.0,
            "pc" => 16.0,
            "mm" => 96.0 / 25.4,
            "cm" => 96.0 / 2.54,
            "q" => 96.0 / 101.6,
            "in" => 96.0,
            "em" => self.letters,
            "ex" | "ch" => self.letters / 2.0,
            "rem" => self.first_letters,
            "vw" => self.width / 100.0,
            "vh" => self.height / 100.0,
            _ => return None,
        };
        Some(number * whole)
    }
}

/// Numbers, letters and the signs between them, one after the other.
pub struct Words<'a> {
    text: &'a str,
}

impl<'a> Words<'a> {
    pub fn new(text: &'a str) -> Self {
        Self { text: text.trim_start() }
    }

    pub fn rest(&self) -> &'a str {
        self.text
    }

    fn skip(&mut self) {
        self.text = self.text.trim_start_matches(|sign: char| sign.is_ascii_whitespace() || sign == ',');
    }

    /// The next number: `1.5.5-2` holds three of them.
    pub fn number(&mut self) -> Option<f64> {
        self.skip();
        let bytes = self.text.as_bytes();
        let digits = |mut at: usize| {
            while bytes.get(at).is_some_and(u8::is_ascii_digit) {
                at += 1;
            }
            at
        };
        let start = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
        let mut end = digits(start);
        let mut count = end - start;
        if bytes.get(end) == Some(&b'.') {
            let after = digits(end + 1);
            count += after - end - 1;
            end = after;
        }
        if count == 0 {
            return None;
        }
        if matches!(bytes.get(end), Some(b'e' | b'E')) {
            let first = end + 1 + usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
            let after = digits(first);
            if after > first {
                end = after;
            }
        }
        let number: f64 = self.text[..end].parse().ok()?;
        self.text = &self.text[end..];
        Some(number).filter(|number| number.is_finite())
    }

    /// A 0 or a 1, which may stand right before the next number.
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let is_set = match self.text.as_bytes().first()? {
            b'0' => false,
            b'1' => true,
            _ => return None,
        };
        self.text = &self.text[1..];
        Some(is_set)
    }

    fn letter(&mut self) -> Option<char> {
        self.skip();
        let letter = self.text.chars().next().filter(char::is_ascii_alphabetic)?;
        self.text = &self.text[1..];
        Some(letter)
    }
}

pub fn numbers(text: &str) -> Vec<f64> {
    let mut words = Words::new(text);
    std::iter::from_fn(|| words.number()).collect()
}

/// `translate(10 20) rotate(30)`: what stands last is done first. Nothing if a part of it cannot be read.
pub fn change(text: &str, room: &Room) -> Option<Matrix> {
    let mut whole = Matrix::IDENTITY;
    let mut rest = text.trim();
    if rest == "none" {
        return Some(whole);
    }
    while !rest.is_empty() {
        let (name, after) = rest.split_once('(')?;
        let (inside, after) = after.split_once(')')?;
        rest = after.trim_start_matches(|sign: char| sign.is_ascii_whitespace() || sign == ',');
        let name = name.trim().to_ascii_lowercase();
        let parts: Vec<&str> =
            inside.split(|sign: char| sign.is_ascii_whitespace() || sign == ',').filter(|part| !part.is_empty()).collect();
        let is_split = parts.iter().all(|part| {
            let mut words = Words::new(part);
            words.number().is_some() && words.rest().chars().all(|sign| sign.is_ascii_alphabetic() || sign == '%')
        });
        let plain = if is_split { Vec::new() } else { numbers(inside) };
        let count = if is_split { parts.len() } else { plain.len() };
        let number = |at: usize| if is_split { Words::new(parts.get(at)?).number() } else { plain.get(at).copied() };
        let length = |at: usize, side: Side| if is_split { room.length(parts.get(at)?, side) } else { plain.get(at).copied() };
        let angle = |at: usize| {
            let part = if is_split { parts.get(at)?.to_ascii_lowercase() } else { String::new() };
            let unit = part.trim_start_matches(|sign: char| !sign.is_ascii_alphabetic());
            let whole = match unit {
                "rad" => 1.0,
                "grad" => std::f64::consts::PI / 200.0,
                "turn" => std::f64::consts::TAU,
                _ => std::f64::consts::PI / 180.0,
            };
            Some(number(at)? * whole)
        };
        let next = match (name.as_str(), count) {
            ("matrix", 6) => Matrix([number(0)?, number(1)?, number(2)?, number(3)?, number(4)?, number(5)?]),
            ("translate", 1 | 2) => moved(length(0, Side::Across)?, length(1, Side::Down).unwrap_or(0.0)),
            ("translatex", 1) => moved(length(0, Side::Across)?, 0.0),
            ("translatey", 1) => moved(0.0, length(0, Side::Down)?),
            ("scale", 1 | 2) => scaled(number(0)?, number(1).or(number(0))?),
            ("scalex", 1) => scaled(number(0)?, 1.0),
            ("scaley", 1) => scaled(1.0, number(0)?),
            ("rotate", 1) => turned(angle(0)?),
            ("rotate", 3) => {
                let (x, y) = (number(1)?, number(2)?);
                moved(-x, -y).then(turned(angle(0)?)).then(moved(x, y))
            }
            ("skewx", 1) => Matrix([1.0, 0.0, angle(0)?.tan(), 1.0, 0.0, 0.0]),
            ("skewy", 1) => Matrix([1.0, angle(0)?.tan(), 0.0, 1.0, 0.0, 0.0]),
            ("skew", 1 | 2) => Matrix([1.0, angle(1).unwrap_or(0.0).tan(), angle(0)?.tan(), 1.0, 0.0, 0.0]),
            _ => return None,
        };
        whole = next.then(whole);
    }
    whole.0.iter().all(|part| part.is_finite()).then_some(whole)
}

pub fn moved(x: f64, y: f64) -> Matrix {
    Matrix([1.0, 0.0, 0.0, 1.0, x, y])
}

pub fn scaled(x: f64, y: f64) -> Matrix {
    Matrix([x, 0.0, 0.0, y, 0.0, 0.0])
}

pub fn turned(angle: f64) -> Matrix {
    let (sin, cos) = angle.sin_cos();
    Matrix([cos, sin, -sin, cos, 0.0, 0.0])
}

/// From the box of a drawing to the room it is shown in, and whether what reaches over that is hidden.
pub fn fitted(view: [f64; 4], [left, top, width, height]: [f64; 4], how: &str) -> (Matrix, bool) {
    let [x, y, w, h] = view;
    let (across, down) = (width / w, height / h);
    let how = how.trim();
    let how = how.strip_prefix("defer").map_or(how, str::trim_start);
    if how.starts_with("none") {
        return (Matrix([across, 0.0, 0.0, down, left - x * across, top - y * down]), false);
    }
    let covers = how.ends_with("slice");
    let scale = if covers { across.max(down) } else { across.min(down) };
    let share = |least: &str, most: &str| {
        if how.contains(least) {
            0.0
        } else if how.contains(most) {
            1.0
        } else {
            0.5
        }
    };
    let (free_x, free_y) = (width - w * scale, height - h * scale);
    let place = (left + free_x * share("xMin", "xMax"), top + free_y * share("YMin", "YMax"));
    (Matrix([scale, 0.0, 0.0, scale, place.0 - x * scale, place.1 - y * scale]), covers)
}

/// The data of a path. What stands before a mistake is drawn, as browsers do it.
pub fn path(text: &str) -> Vec<Segment> {
    let mut words = Words::new(text);
    let mut path: Vec<Segment> = Vec::new();
    let mut command = match words.letter() {
        Some(letter @ ('m' | 'M')) => letter,
        _ => return path,
    };
    let (mut here, mut start) = (Point { x: 0.0, y: 0.0 }, Point { x: 0.0, y: 0.0 });
    // Where the last curve came from, of the sort whose next one may go on smoothly.
    let mut last: Option<(char, Point)> = None;
    let mut is_closed = false;
    loop {
        let is_near = command.is_ascii_lowercase();
        let kind = command.to_ascii_uppercase();
        if kind == 'Z' {
            path.push(Segment::Close);
            (here, last, is_closed) = (start, None, true);
        } else {
            let base = if is_near { here } else { Point { x: 0.0, y: 0.0 } };
            let point = |words: &mut Words| Some(Point { x: words.number()? + base.x, y: words.number()? + base.y });
            let from = here;
            let mirrored = |of: char| match last {
                Some((kind, point)) if kind == of => Point { x: 2.0 * from.x - point.x, y: 2.0 * from.y - point.y },
                _ => from,
            };
            // After a closed part the next one starts where that did.
            if is_closed && kind != 'M' {
                path.push(Segment::Move(here));
            }
            is_closed = false;
            let mut turn = || {
                let mut before = None;
                match kind {
                    'M' => {
                        here = point(&mut words)?;
                        start = here;
                        path.push(Segment::Move(here));
                    }
                    'L' => {
                        here = point(&mut words)?;
                        path.push(Segment::Line(here));
                    }
                    'H' => {
                        here.x = words.number()? + base.x;
                        path.push(Segment::Line(here));
                    }
                    'V' => {
                        here.y = words.number()? + base.y;
                        path.push(Segment::Line(here));
                    }
                    'C' | 'S' => {
                        let one = if kind == 'C' { point(&mut words)? } else { mirrored('C') };
                        let other = point(&mut words)?;
                        here = point(&mut words)?;
                        path.push(Segment::Curve(one, other, here));
                        before = Some(('C', other));
                    }
                    'Q' | 'T' => {
                        let middle = if kind == 'Q' { point(&mut words)? } else { mirrored('Q') };
                        let end = point(&mut words)?;
                        path.push(quadratic(here, middle, end));
                        here = end;
                        before = Some(('Q', middle));
                    }
                    'A' => {
                        let (rx, ry, lean) = (words.number()?, words.number()?, words.number()?);
                        let (is_large, is_onward) = (words.flag()?, words.flag()?);
                        let end = point(&mut words)?;
                        arc(here, end, (rx, ry), lean.to_radians(), (is_large, is_onward), &mut path);
                        here = end;
                    }
                    _ => return None,
                }
                Some(before)
            };
            match turn() {
                Some(before) => last = before,
                None => break,
            }
        }
        if let Some(letter) = words.letter() {
            command = letter;
        } else if command == 'M' {
            command = 'L';
        } else if command == 'm' {
            command = 'l';
        } else if kind == 'Z' || words.rest().is_empty() {
            break;
        }
    }
    path
}

fn quadratic(from: Point, middle: Point, to: Point) -> Segment {
    let toward = |end: Point| Point { x: end.x + (middle.x - end.x) * 2.0 / 3.0, y: end.y + (middle.y - end.y) * 2.0 / 3.0 };
    Segment::Curve(toward(from), toward(to), to)
}

/// A part of an ellipse as curves of an eighth of a turn or less, by the way the standard gives.
fn arc(from: Point, to: Point, (rx, ry): (f64, f64), lean: f64, (is_large, is_onward): (bool, bool), path: &mut Vec<Segment>) {
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if from == to {
        return;
    }
    if rx == 0.0 || ry == 0.0 {
        path.push(Segment::Line(to));
        return;
    }
    let (sin, cos) = lean.sin_cos();
    let half = ((from.x - to.x) / 2.0, (from.y - to.y) / 2.0);
    let (x, y) = (cos * half.0 + sin * half.1, -sin * half.0 + cos * half.1);
    let over = (x / rx).powi(2) + (y / ry).powi(2);
    if over > 1.0 {
        rx *= over.sqrt();
        ry *= over.sqrt();
    }
    let below = (rx * y).powi(2) + (ry * x).powi(2);
    let far = (((rx * ry).powi(2) - below).max(0.0) / below).sqrt() * if is_large == is_onward { -1.0 } else { 1.0 };
    let (cx, cy) = (far * rx * y / ry, -far * ry * x / rx);
    let begin = ((y - cy) / ry).atan2((x - cx) / rx);
    let end = ((-y - cy) / ry).atan2((-x - cx) / rx);
    let mut sweep = end - begin;
    if is_onward && sweep < 0.0 {
        sweep += std::f64::consts::TAU;
    } else if !is_onward && sweep > 0.0 {
        sweep -= std::f64::consts::TAU;
    }
    let middle = (cos * cx - sin * cy + f64::midpoint(from.x, to.x), sin * cx + cos * cy + f64::midpoint(from.y, to.y));
    let place = Matrix([cos * rx, sin * rx, -sin * ry, cos * ry, middle.0, middle.1]);
    round(place, begin, sweep, path);
    // Rounding must not leave a gap.
    if let Some(Segment::Curve(.., last)) = path.last_mut() {
        *last = to;
    }
}

/// A part of the circle of radius 1, put in its place.
fn round(place: Matrix, begin: f64, sweep: f64, path: &mut Vec<Segment>) {
    let count = (sweep.abs() / std::f64::consts::FRAC_PI_4 - 1e-9).ceil().max(1.0);
    let step = sweep / count;
    let reach = 4.0 / 3.0 * (step / 4.0).tan();
    for at in 0..count as usize {
        let (one, other) = (begin + step * at as f64, begin + step * (at + 1) as f64);
        let ((s0, c0), (s1, c1)) = (one.sin_cos(), other.sin_cos());
        path.push(Segment::Curve(
            place.apply(c0 - reach * s0, s0 + reach * c0),
            place.apply(c1 + reach * s1, s1 - reach * c1),
            place.apply(c1, s1),
        ));
    }
}

pub fn ellipse(x: f64, y: f64, rx: f64, ry: f64) -> Vec<Segment> {
    let mut path = vec![Segment::Move(Point { x: x + rx, y })];
    round(Matrix([rx, 0.0, 0.0, ry, x, y]), 0.0, std::f64::consts::TAU, &mut path);
    path.push(Segment::Close);
    path
}

pub fn rectangle([x, y, width, height]: [f64; 4], (rx, ry): (f64, f64)) -> Vec<Segment> {
    let at = |x: f64, y: f64| Point { x, y };
    let (rx, ry) = (rx.min(width / 2.0), ry.min(height / 2.0));
    let (right, bottom) = (x + width, y + height);
    if rx <= 0.0 || ry <= 0.0 {
        return vec![
            Segment::Move(at(x, y)),
            Segment::Line(at(right, y)),
            Segment::Line(at(right, bottom)),
            Segment::Line(at(x, bottom)),
            Segment::Close,
        ];
    }
    let quarter = std::f64::consts::FRAC_PI_2;
    let mut path = vec![Segment::Move(at(x + rx, y)), Segment::Line(at(right - rx, y))];
    let corner =
        |x: f64, y: f64, begin: f64, path: &mut Vec<Segment>| round(Matrix([rx, 0.0, 0.0, ry, x, y]), begin, quarter, path);
    corner(right - rx, y + ry, -quarter, &mut path);
    path.push(Segment::Line(at(right, bottom - ry)));
    corner(right - rx, bottom - ry, 0.0, &mut path);
    path.push(Segment::Line(at(x + rx, bottom)));
    corner(x + rx, bottom - ry, quarter, &mut path);
    path.push(Segment::Line(at(x, y + ry)));
    corner(x + rx, y + ry, 2.0 * quarter, &mut path);
    path.push(Segment::Close);
    path
}

pub fn polygon(text: &str, is_closed: bool) -> Vec<Segment> {
    let points = numbers(text);
    let points = points.chunks_exact(2).map(|pair| Point { x: pair[0], y: pair[1] });
    let mut path: Vec<_> =
        points.enumerate().map(|(at, point)| if at == 0 { Segment::Move(point) } else { Segment::Line(point) }).collect();
    if is_closed && !path.is_empty() {
        path.push(Segment::Close);
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: Room = Room { width: 200.0, height: 100.0, letters: 16.0, first_letters: 10.0 };

    fn close(one: Point, other: (f64, f64)) {
        assert!((one.x - other.0).abs() < 1e-6 && (one.y - other.1).abs() < 1e-6, "{one:?} is not {other:?}");
    }

    fn ends(path: &[Segment]) -> Vec<(f64, f64)> {
        let short = |number: f64| (number * 1000.0).round() / 1000.0 + 0.0;
        let end = |segment: &Segment| match segment {
            Segment::Move(point) | Segment::Line(point) | Segment::Curve(.., point) => Some((short(point.x), short(point.y))),
            Segment::Close => None,
        };
        path.iter().filter_map(end).collect()
    }

    #[test]
    fn lengths_in_all_units() {
        for (text, dots) in
            [("12", 12.0), ("1in", 96.0), ("25.4mm", 96.0), ("50%", 100.0), ("2em", 32.0), ("3rem", 30.0), (".5pt", 2.0 / 3.0)]
        {
            assert!((ROOM.length(text, Side::Across).unwrap() - dots).abs() < 1e-9, "{text}");
        }
        assert_eq!(ROOM.length("50%", Side::Down), Some(50.0));
        assert_eq!(ROOM.length("auto", Side::Down), None);
    }

    #[test]
    fn numbers_may_stand_close_together() {
        assert_eq!(numbers("1.5.5-2+3e-1,4"), [1.5, 0.5, -2.0, 0.3, 4.0]);
        assert_eq!(ends(&path("M10-20l.5.5-1-1")), [(10.0, -20.0), (10.5, -19.5), (9.5, -20.5)]);
    }

    #[test]
    fn changes_go_from_the_last_to_the_first() {
        close(change("translate(10,20) scale(2)", &ROOM).unwrap().apply(3.0, 4.0), (16.0, 28.0));
        close(change("rotate(90 10 10)", &ROOM).unwrap().apply(20.0, 10.0), (10.0, 20.0));
        close(change("translate(10px, 50%) rotate(0.25turn)", &ROOM).unwrap().apply(1.0, 0.0), (10.0, 51.0));
        close(change("matrix(1 0 0 1-5-6)", &ROOM).unwrap().apply(0.0, 0.0), (-5.0, -6.0));
        assert!(change("wobble(3)", &ROOM).is_none());
    }

    #[test]
    fn every_word_of_a_path() {
        let path = path("m10 10 h10 v10 H10 z l5 5 C1 2 3 4 5 6 S9 9 10 10 q5 0 5 5 t5 5 M0 0 10 0");
        assert_eq!(
            ends(&path),
            [
                (10.0, 10.0),
                (20.0, 10.0),
                (20.0, 20.0),
                (10.0, 20.0),
                (10.0, 10.0),
                (15.0, 15.0),
                (5.0, 6.0),
                (10.0, 10.0),
                (15.0, 15.0),
                (20.0, 20.0),
                (0.0, 0.0),
                (10.0, 0.0)
            ]
        );
        assert!(matches!(path[8], Segment::Curve(first, ..) if first == Point { x: 7.0, y: 8.0 }));
    }

    #[test]
    fn a_path_with_a_mistake_is_drawn_up_to_it() {
        assert_eq!(ends(&path("M0 0L10 0L20 x")), [(0.0, 0.0), (10.0, 0.0)]);
        assert!(path("L10 10").is_empty());
    }

    #[test]
    fn arcs_run_on_their_circle() {
        // Flags may stand right before the next number.
        let path = path("M10 0A10 10 0 01-10 0a10 10 0 0120 0");
        let ends = ends(&path);
        assert_eq!((ends[4], ends[8]), ((-10.0, 0.0), (10.0, 0.0)));
        assert_eq!(ends[2], (0.0, 10.0));
        assert_eq!(ends[6], (0.0, -10.0));
        for segment in &path[1..] {
            let Segment::Curve(one, other, end) = segment else { panic!() };
            assert!((end.x.hypot(end.y) - 10.0).abs() < 1e-6 && one.x.hypot(one.y) < 10.6 && other.x.hypot(other.y) < 10.6);
        }
    }

    #[test]
    fn a_drawing_fits_its_room() {
        let (place, _) = fitted([0.0, 0.0, 10.0, 10.0], [0.0, 0.0, 200.0, 100.0], "");
        close(place.apply(5.0, 5.0), (100.0, 50.0));
        let (place, is_cut) = fitted([0.0, 0.0, 10.0, 10.0], [0.0, 0.0, 200.0, 100.0], "xMinYMin slice");
        close(place.apply(10.0, 10.0), (200.0, 200.0));
        assert!(is_cut);
        let (place, _) = fitted([0.0, 0.0, 10.0, 10.0], [0.0, 0.0, 200.0, 100.0], "none");
        close(place.apply(10.0, 10.0), (200.0, 100.0));
    }

    #[test]
    fn a_box_with_round_corners() {
        let path = rectangle([0.0, 0.0, 20.0, 10.0], (50.0, 2.0));
        assert_eq!(ends(&path)[..2], [(10.0, 0.0), (10.0, 0.0)]);
        assert_eq!(rectangle([0.0, 0.0, 20.0, 10.0], (0.0, 2.0)).len(), 5);
    }
}
