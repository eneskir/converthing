//! Writes a page as a DXF for machines that cut, and for CAD programs: every shape is the line around it, in millimetres.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;

use super::text::CAPITAL;
use super::tone;
use super::way::{Bent, Edge, cut, ways};
use crate::document::{Loss, times};
use crate::matrix::{Bounds, Matrix};
use crate::raster::one_way_round;
use crate::vector::{Color, FillRule, Item, Layer, Page, Paint, Point, Segment, Shape, Stroke, TextLine, Typeface};

const LAYER_LOCK: &str = "lock of a layer left out";
const LOCK: &str = "lock of an object left out";
const FILLS: &str = "filled areas became the lines around them";
const PICTURES: &str = "pictures left out: a DXF holds only lines";
const COLOURS: &str = "colours became the nearest of the 255 that a DXF numbers";
const OTHER_FONT: &str = "text left as text: the file does not bring its font along";

const MILLIMETRES: f64 = 25.4 / 72.0;

/// The page, and what is missing in it. Losses tell the layer as `named` calls it.
pub fn write(page: &Page, named: impl Fn(&str) -> String) -> (String, Vec<Loss>) {
    let place = Matrix([MILLIMETRES, 0.0, 0.0, MILLIMETRES, 0.0, 0.0]);
    let sheet = Bounds { left: 0.0, bottom: 0.0, right: page.width * MILLIMETRES, top: page.height * MILLIMETRES };
    let mut paper = Paper {
        place,
        sheet,
        out: String::new(),
        layer: String::new(),
        handle: 0x100,
        drawn: HashSet::new(),
        dashes: BTreeMap::new(),
        fonts: BTreeMap::new(),
        inks: HashMap::new(),
        around: None,
        has_fills: false,
        has_other_colours: false,
        pictures: 0,
        loose: 0,
        locks: [0; 2],
    };
    let mut losses = Vec::new();
    let names = names(&page.layers);
    for (layer, name) in page.layers.iter().zip(&names) {
        paper.layer.clone_from(name);
        paper.drawn.clear();
        paper.items(&layer.items, &mut Vec::new());
        let [layers, objects] = &mut paper.locks;
        let told = [(PICTURES, &mut paper.pictures), (OTHER_FONT, &mut paper.loose), (LAYER_LOCK, layers), (LOCK, objects)];
        for (what, count) in told {
            if *count > 0 {
                losses.push(Loss { layer: named(&layer.name), what: times(what, std::mem::take(count)) });
            }
        }
    }
    let whole = [(FILLS, paper.has_fills), (COLOURS, paper.has_other_colours)];
    losses
        .extend(whole.into_iter().filter(|(_, is_so)| *is_so).map(|(what, _)| Loss { layer: String::new(), what: what.into() }));
    (paper.whole(&page.layers, &names), losses)
}

/// Names that no two layers share, without the signs that a name must not have.
fn names(layers: &[Layer]) -> Vec<String> {
    let mut taken = HashSet::new();
    let of_one = |layer: &Layer| {
        let is_wrong = |sign: char| sign.is_control() || r#"<>/\":;?*|=,`"#.contains(sign);
        let name: String = layer.name.trim().chars().map(|sign| if is_wrong(sign) { '_' } else { sign }).take(200).collect();
        let name = if name.is_empty() { "layer".to_owned() } else { name };
        let mut own = name.clone();
        let mut count = 1;
        // Only small and large letters apart are not enough.
        while !taken.insert(own.to_lowercase()) {
            count += 1;
            own = format!("{name} {count}");
        }
        own
    };
    layers.iter().map(of_one).collect()
}

struct Paper {
    place: Matrix,
    sheet: Bounds,
    out: String,
    layer: String,
    handle: u32,
    /// What lies on this layer already: a machine would cut a line twice that is there twice.
    drawn: HashSet<String>,
    /// The names of dashed lines by their lengths in tenths of a micrometre.
    dashes: BTreeMap<Vec<i64>, usize>,
    /// The fonts of its texts by the names of their styles: the family, and whether it is bold and slanted.
    fonts: BTreeMap<String, (String, bool, bool)>,
    inks: HashMap<[u8; 3], i64>,
    around: Option<Bounds>,
    has_fills: bool,
    has_other_colours: bool,
    pictures: usize,
    loose: usize,
    /// Of layers inside others, and of objects.
    locks: [usize; 2],
}

impl Paper {
    fn items(&mut self, items: &[Item], cuts: &mut Vec<Edge>) {
        for item in items {
            match item {
                Item::Group(group) => {
                    // A layer inside another one has a name.
                    self.locks[usize::from(group.name.is_none())] += usize::from(group.locked);
                    self.items(group, cuts);
                }
                Item::Clip(clip) => {
                    let path = super::curve::placed(&clip.path, self.place);
                    let Some(edge) = Edge::of(&path) else { continue };
                    cuts.push(edge);
                    self.items(&clip.items, cuts);
                    cuts.pop();
                }
                Item::Shape(shape) => self.shape(shape, cuts),
                Item::Picture(_) => self.pictures += 1,
                Item::Text(line) => self.text(line, cuts),
            }
        }
    }

    fn shape(&mut self, shape: &Shape, cuts: &[Edge]) {
        let path = super::curve::placed(&shape.path, self.place);
        let Some(bounds) = Bounds::of_path(&path) else { return };
        let is_even = shape.fill.as_ref().is_some_and(|fill| fill.rule == FillRule::EvenOdd);
        let turned = if is_even && !cuts.is_empty() { one_way_round(&path) } else { None };
        let path = turned.unwrap_or(path);
        let color = match (&shape.stroke, &shape.fill) {
            (Some(stroke), _) => stroke.color,
            (None, Some(fill)) => match &fill.paint {
                Paint::Color(color) => *color,
                Paint::Gradient(gradient) => gradient.stops[0].color,
            },
            (None, None) => return,
        };
        // The white ground of a page is no shape.
        let is_white = |[red, green, blue]: [u8; 3]| red.min(green).min(blue) > 250;
        if shape.stroke.is_none() && is_white(color.seen()) && bounds.grown(0.1).contains(self.sheet) {
            return;
        }
        self.has_fills |= shape.fill.is_some();
        self.path(&path, shape.fill.is_some(), color, shape.stroke.as_ref(), cuts);
    }

    fn path(&mut self, path: &[Segment], is_area: bool, color: Color, stroke: Option<&Stroke>, cuts: &[Edge]) {
        let mut all = ways(path, is_area);
        if stroke.is_none() {
            all.retain(|way| !way.is_flat());
        }
        for edge in cuts {
            all = cut(all, path, edge, is_area);
        }
        let color = self.ink(color);
        let line = stroke.map(|stroke| self.line(stroke)).unwrap_or_default();
        for way in all {
            self.way(&way.bent(), color, &line);
        }
    }

    fn way(&mut self, bent: &Bent, color: i64, line: &str) {
        let mut out = String::new();
        let kind = if let Some((center, radius)) = bent.circle {
            _ = write!(out, "100\nAcDbCircle\n10\n{}\n20\n{}\n30\n0\n40\n{}\n", short(center.x), short(center.y), short(radius));
            "CIRCLE"
        } else {
            _ = write!(out, "100\nAcDbPolyline\n90\n{}\n70\n{}\n", bent.points.len(), u8::from(bent.is_closed));
            for (point, bulge) in &bent.points {
                _ = write!(out, "10\n{}\n20\n{}\n", short(point.x), short(point.y));
                if *bulge != 0.0 {
                    _ = write!(out, "42\n{}\n", (bulge * 1e9).round() / 1e9);
                }
            }
            "LWPOLYLINE"
        };
        if !self.drawn.insert(out.clone()) {
            return;
        }
        let own = Bounds::around(bent.points.iter().map(|point| point.0));
        self.around = self.around.into_iter().chain(own).reduce(Bounds::with);
        self.begin(kind, color, line);
        self.out += &out;
    }

    fn begin(&mut self, kind: &str, color: i64, line: &str) {
        let handle = self.handle;
        self.handle += 1;
        _ = write!(self.out, "0\n{kind}\n5\n{handle:X}\n330\n1F\n100\nAcDbEntity\n8\n{}\n{line}62\n{color}\n", told(&self.layer));
    }

    /// How thick a line is and what dashes it has.
    fn line(&mut self, stroke: &Stroke) -> String {
        const WEIGHTS: [i64; 24] =
            [0, 5, 9, 13, 15, 18, 20, 25, 30, 35, 40, 50, 53, 60, 70, 80, 90, 100, 106, 120, 140, 158, 200, 211];
        let wide = (stroke.width * MILLIMETRES * 100.0).round() as i64;
        let weight = WEIGHTS.into_iter().min_by_key(|weight| (weight - wide).abs()).unwrap_or(25);
        let mut line = String::new();
        let dashes: Vec<i64> = stroke.dashes.iter().map(|length| (length * MILLIMETRES * 1e4).round() as i64).collect();
        if dashes.iter().any(|length| *length > 0) {
            let dashes = if dashes.len() % 2 == 1 { dashes.repeat(2) } else { dashes };
            let next = self.dashes.len() + 1;
            let number = *self.dashes.entry(dashes).or_insert(next);
            _ = write!(line, "6\nDASHED{number}\n");
        }
        _ = write!(line, "370\n{weight}\n");
        line
    }

    fn ink(&mut self, color: Color) -> i64 {
        let seen = color.seen();
        let bytes = |index: i64| match tone(index) {
            Color::Rgb(parts) => parts.map(|part| (part * 255.0).round() as u8),
            _ => [0; 3],
        };
        let index = *self.inks.entry(seen).or_insert_with(|| {
            let apart = |index: &i64| {
                let other = bytes(*index);
                // The eye sees green best and blue least.
                [3, 6, 1]
                    .iter()
                    .zip(seen)
                    .zip(other)
                    .map(|((weight, one), other)| weight * (i32::from(one) - i32::from(other)).pow(2))
                    .sum::<i32>()
            };
            [7].into_iter().chain(1..=255).min_by_key(apart).unwrap_or(7)
        });
        self.has_other_colours |= bytes(index).iter().zip(seen).any(|(one, other)| one.abs_diff(other) > 4);
        index
    }

    fn text(&mut self, line: &TextLine, cuts: &[Edge]) {
        if let Some(outline) = &line.outline {
            self.has_fills = true;
            self.path(&super::curve::placed(outline, self.place), true, line.color, None, cuts);
            return;
        }
        self.loose += 1;
        let [a, b, c, d, x, y] = Matrix(line.matrix).then(self.place).0;
        let (across, up) = (a.hypot(b), (a * d - b * c) / a.hypot(b).max(1e-12));
        let color = self.ink(line.color);
        self.begin("TEXT", color, "");
        let height = short(line.size * CAPITAL * up.abs());
        let wide = short(across / up.abs().max(1e-12));
        let turn = short(b.atan2(a).to_degrees());
        let style = told(&self.style(&line.face));
        let text = told(&line.text.replace("%%", "%%%%%%"));
        let (x, y) = (short(x), short(y));
        _ = write!(
            self.out,
            "100\nAcDbText\n10\n{x}\n20\n{y}\n30\n0\n40\n{height}\n1\n{text}\n50\n{turn}\n41\n{wide}\n7\n{style}\n100\nAcDbText\n"
        );
        self.around = self.around.into_iter().chain(Bounds::around([Point { x, y }])).reduce(Bounds::with);
    }

    /// The name of the style that has this font.
    fn style(&mut self, face: &Typeface) -> String {
        // The names that every PDF may use without the font; Windows has the same letters under others.
        let family = match face.family.as_str() {
            "Helvetica" => "Arial",
            "Times" => "Times New Roman",
            "Courier" => "Courier New",
            other => other,
        };
        let font = (family.to_owned(), face.weight >= 600, face.italic);
        let family: String = font.0.chars().filter(|sign| sign.is_alphanumeric() || " -_".contains(*sign)).take(200).collect();
        if family.trim().is_empty() {
            return "Standard".to_owned();
        }
        let name = format!("{}{}{}", family.trim(), if font.1 { " Bold" } else { "" }, if font.2 { " Italic" } else { "" });
        self.fonts.insert(name.clone(), font);
        name
    }

    /// The whole file. Every table is there, as some programs refuse a file that lacks one.
    fn whole(self, layers: &[Layer], names: &[String]) -> String {
        let Bounds { left, bottom, right, top } = self.around.unwrap_or(self.sheet);
        let [left, bottom, right, top] = [left, bottom, right, top].map(short);
        let (wide, high) = (short(self.sheet.right), short(self.sheet.top));
        let mut out = format!(
            "0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1015\n9\n$DWGCODEPAGE\n3\nANSI_1252\n9\n$INSBASE\n10\n0\n20\n0\n30\n0\n\
             9\n$EXTMIN\n10\n{left}\n20\n{bottom}\n30\n0\n9\n$EXTMAX\n10\n{right}\n20\n{top}\n30\n0\n9\n$LIMMIN\n10\n0\n20\n0\n\
             9\n$LIMMAX\n10\n{wide}\n20\n{high}\n9\n$LTSCALE\n40\n1\n9\n$HANDSEED\n5\n{:X}\n9\n$INSUNITS\n70\n4\n9\n$MEASUREMENT\n70\n1\n\
             0\nENDSEC\n0\nSECTION\n2\nCLASSES\n0\nENDSEC\n0\nSECTION\n2\nTABLES\n",
            self.handle + 1
        );
        let mut next = 0x20;
        let mut handle = || {
            next += 1;
            format!("{next:X}")
        };
        let mut table = |name: &str, own: &str, rows: Vec<String>, more: &str| {
            _ = write!(
                out,
                "0\nTABLE\n2\n{name}\n5\n{own}\n330\n0\n100\nAcDbSymbolTable\n70\n{}\n{more}{}0\nENDTAB\n",
                rows.len(),
                rows.concat()
            );
        };
        let begun = |kind: &str, handle: &str, own: &str, class: &str, name: &str| {
            format!("0\n{kind}\n5\n{handle}\n330\n{own}\n100\nAcDbSymbolTableRecord\n100\n{class}\n2\n{name}\n70\n0\n")
        };
        let (middle, center) = (short((left + right) / 2.0), short((bottom + top) / 2.0));
        let tall = short((top - bottom).max(1.0));
        let view = begun("VPORT", &handle(), "8", "AcDbViewportTableRecord", "*ACTIVE")
            + &format!(
                "10\n0\n20\n0\n11\n1\n21\n1\n12\n{middle}\n22\n{center}\n13\n0\n23\n0\n14\n10\n24\n10\n15\n10\n25\n10\n16\n0\n26\n0\n36\n1\n\
                 17\n0\n27\n0\n37\n0\n40\n{tall}\n41\n1.5\n42\n50\n43\n0\n44\n0\n50\n0\n51\n0\n71\n0\n72\n100\n73\n1\n74\n3\n75\n0\n76\n0\n77\n0\n78\n0\n"
            );
        table("VPORT", "8", vec![view], "");
        let mut lines: Vec<String> = ["ByBlock", "ByLayer", "Continuous"]
            .into_iter()
            .map(|name| begun("LTYPE", &handle(), "5", "AcDbLinetypeTableRecord", name) + "3\n\n72\n65\n73\n0\n40\n0\n")
            .collect();
        let mut dashes: Vec<_> = self.dashes.iter().collect();
        dashes.sort_by_key(|(_, number)| **number);
        for (lengths, number) in dashes {
            let of = |length: i64| length as f64 / 1e4;
            let mut row = begun("LTYPE", &handle(), "5", "AcDbLinetypeTableRecord", &format!("DASHED{number}"));
            _ = write!(row, "3\n\n72\n65\n73\n{}\n40\n{}\n", lengths.len(), of(lengths.iter().sum()));
            for (at, length) in lengths.iter().enumerate() {
                _ = write!(row, "49\n{}\n74\n0\n", if at % 2 == 1 { -of(*length) } else { of(*length) });
            }
            lines.push(row);
        }
        table("LTYPE", "5", lines, "");
        let mut rows = Vec::new();
        let zero = "0".to_owned();
        let has_zero = names.contains(&zero);
        // The layer of that name has to be there.
        let all = names.iter().zip(layers).map(|(name, layer)| (name, layer.visible, layer.locked));
        for (name, is_visible, is_locked) in (!has_zero).then_some((&zero, true, false)).into_iter().chain(all) {
            let row = begun("LAYER", &handle(), "2", "AcDbLayerTableRecord", &told(name));
            let row = if is_locked { row.trim_end_matches("70\n0\n").to_owned() + "70\n4\n" } else { row };
            rows.push(row + &format!("62\n{}\n6\nContinuous\n370\n-3\n", if is_visible { 7 } else { -7 }));
        }
        table("LAYER", "2", rows, "");
        let usual = ("Standard".to_owned(), ("Arial".to_owned(), false, false));
        let mut styles = Vec::new();
        for (name, (family, is_bold, is_slanted)) in [(&usual.0, &usual.1)].into_iter().chain(&self.fonts) {
            // With the mark that Windows has for letters of any width.
            let marks = 0x22 | u32::from(*is_bold) << 25 | u32::from(*is_slanted) << 24;
            let (file, family) = (told(&super::file_of(family, *is_bold, *is_slanted)), told(family));
            styles.push(
                begun("STYLE", &handle(), "3", "AcDbTextStyleTableRecord", &told(name))
                    + &format!(
                        "40\n0\n41\n1\n50\n0\n71\n0\n42\n2.5\n3\n{file}\n4\n\n1001\nACAD\n1000\n{family}\n1071\n{marks}\n"
                    ),
            );
        }
        table("STYLE", "3", styles, "");
        table("VIEW", "6", Vec::new(), "");
        table("UCS", "7", Vec::new(), "");
        table("APPID", "9", vec![begun("APPID", &handle(), "9", "AcDbRegAppTableRecord", "ACAD")], "");
        let measures = format!(
            "0\nDIMSTYLE\n105\n{}\n330\nA\n100\nAcDbSymbolTableRecord\n100\nAcDbDimStyleTableRecord\n2\nStandard\n70\n0\n",
            handle()
        );
        table("DIMSTYLE", "A", vec![measures], "100\nAcDbDimStyleTable\n");
        let blocks = [("*Model_Space", "1F", "1C"), ("*Paper_Space", "1B", "1A")];
        let record = |(name, own, _): &(&str, &str, &str)| {
            format!("0\nBLOCK_RECORD\n5\n{own}\n330\n1\n100\nAcDbSymbolTableRecord\n100\nAcDbBlockTableRecord\n2\n{name}\n")
        };
        table("BLOCK_RECORD", "1", blocks.iter().map(record).collect(), "");
        out += "0\nENDSEC\n0\nSECTION\n2\nBLOCKS\n";
        for (name, own, begin) in blocks {
            let paper = if own == "1B" { "67\n1\n" } else { "" };
            _ = write!(
                out,
                "0\nBLOCK\n5\n{begin}\n330\n{own}\n100\nAcDbEntity\n{paper}8\n0\n100\nAcDbBlockBegin\n2\n{name}\n70\n0\n10\n0\n20\n0\n30\n0\n3\n{name}\n1\n\n\
                 0\nENDBLK\n5\n{}\n330\n{own}\n100\nAcDbEntity\n{paper}8\n0\n100\nAcDbBlockEnd\n",
                handle()
            );
        }
        _ = write!(
            out,
            "0\nENDSEC\n0\nSECTION\n2\nENTITIES\n{}0\nENDSEC\n0\nSECTION\n2\nOBJECTS\n0\nDICTIONARY\n5\nC\n330\n0\n100\nAcDbDictionary\n281\n1\n\
             3\nACAD_GROUP\n350\nD\n0\nDICTIONARY\n5\nD\n330\nC\n100\nAcDbDictionary\n281\n1\n0\nENDSEC\n0\nEOF\n",
            self.out
        );
        out.replace('\n', "\r\n")
    }
}

fn short(value: f64) -> f64 {
    (value * 1e5).round() / 1e5 + 0.0
}

/// With every letter that old programs do not know by its number.
fn told(text: &str) -> String {
    let mut out = String::new();
    for letter in text.chars().filter(|letter| !letter.is_control()) {
        if letter.is_ascii() {
            out.push(letter);
        } else {
            // More than four digits cannot be told.
            let number = Some(u32::from(letter)).filter(|number| *number <= 0xFFFF).unwrap_or(0xFFFD);
            _ = write!(out, r"\U+{number:04X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::{Cap, Clip, Fill, Join, Mix};

    fn square(from: f64, to: f64) -> Vec<Segment> {
        let at = |x, y| Point { x, y };
        vec![
            Segment::Move(at(from, from)),
            Segment::Line(at(to, from)),
            Segment::Line(at(to, to)),
            Segment::Line(at(from, to)),
            Segment::Close,
        ]
    }

    fn filled(path: Vec<Segment>, color: Color) -> Item {
        let fill = Fill { paint: Paint::Color(color), rule: FillRule::NonZero, overprint: false };
        Item::Shape(Shape { path, fill: Some(fill), stroke: None, mix: Mix::SOLID, name: None })
    }

    fn page(name: &str, items: Vec<Item>) -> Page {
        Page { width: 720.0, height: 720.0, layers: vec![Layer { name: name.into(), visible: true, locked: false, items }] }
    }

    #[test]
    fn a_square_of_an_inch_is_as_large_in_millimetres_and_there_once() {
        let red = Color::Rgb([1.0, 0.0, 0.0]);
        let mut items = vec![filled(square(0.0, 720.0), Color::Gray(1.0)), filled(square(72.0, 144.0), red)];
        let stroke = Stroke {
            color: red,
            width: 1.0,
            cap: Cap::Butt,
            join: Join::Miter,
            miter_limit: 4.0,
            dashes: Vec::new(),
            dash_start: 0.0,
            overprint: false,
        };
        items.push(Item::Shape(Shape {
            path: square(72.0, 144.0),
            fill: None,
            stroke: Some(stroke),
            mix: Mix::SOLID,
            name: None,
        }));
        let (text, losses) = write(&page("Kesim çizgisi", items), str::to_owned);
        assert_eq!(text.matches("\r\nLWPOLYLINE\r\n").count(), 1);
        assert!(text.contains("10\r\n25.4\r\n20\r\n25.4\r\n10\r\n50.8\r\n20\r\n25.4\r\n"));
        assert!(text.contains(r"Kesim \U+00E7izgisi"));
        assert_eq!(losses.iter().map(|loss| loss.what.as_str()).collect::<Vec<_>>(), [FILLS]);
    }

    #[test]
    fn what_a_cut_hides_is_not_there() {
        let clip = Clip {
            path: square(72.0, 144.0),
            rule: FillRule::EvenOdd,
            items: vec![filled(square(0.0, 500.0), Color::Gray(0.0)), filled(square(300.0, 400.0), Color::Gray(0.0))],
        };
        let (text, _) = write(&page("a", vec![Item::Clip(clip)]), str::to_owned);
        assert_eq!(text.matches("\r\nLWPOLYLINE\r\n").count(), 1);
        assert!(text.contains("\r\n50.8\r\n") && !text.contains("\r\n0\r\n10\r\n0\r\n20\r\n0\r\n10\r\n"));
    }

    #[test]
    fn a_filled_line_shows_nothing() {
        let line = |end: Point| vec![Segment::Move(Point { x: 80.0, y: 90.0 }), Segment::Line(end)];
        let ends = [Point { x: 200.0, y: 90.0 }, Point { x: 200.0, y: 150.0 }, Point { x: 80.0, y: 90.0 }];
        let mut items: Vec<_> = ends.map(|end| filled(line(end), Color::Gray(0.0))).into();
        items.push(filled(square(72.0, 144.0), Color::Gray(0.0)));
        let (text, _) = write(&page("a", items), str::to_owned);
        assert_eq!(text.matches("\r\nLWPOLYLINE\r\n").count(), 1);
    }

    #[test]
    fn it_can_be_read_again() {
        let (text, _) =
            write(&page("Kesim çizgisi", vec![filled(square(72.0, 144.0), Color::Rgb([0.0, 0.0, 1.0]))]), str::to_owned);
        let (drawing, losses) = super::super::as_svg(text.as_bytes()).unwrap();
        assert!(losses.is_empty(), "{losses:?}");
        assert!(drawing.contains("inkscape:label=\"Kesim çizgisi\"") && drawing.contains("#0000ff"), "{drawing}");
        assert!(drawing.contains("width=\"25.65mm\""), "{drawing}");
    }
}
