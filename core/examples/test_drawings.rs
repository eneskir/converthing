//! Writes the drawings that `bench/cdr_check.py` checks and a CorelDRAW owner opens.
//!
//! `cargo run --example test_drawings -- <folder>`

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::rc::Rc;

use converter::cdr;
use converter::vector::{
    Blend, Cap, Clip, Color, Drawing, Fill, FillRule, Gradient, GradientKind, Group, Image, Item, Join, Layer, Mix, Page, Paint,
    Picture, Pixels, Point, Segment, Shape, Spacing, Stop, Stroke, TextLine, Typeface,
};

const A4: (f64, f64) = (595.276, 841.89);
const ORANGE: Color = Color::Cmyk([0.0, 0.6, 1.0, 0.0]);
const TEAL: Color = Color::Cmyk([0.88, 0.22, 0.66, 0.46]);

fn at(x: f64, y: f64) -> Point {
    Point { x, y }
}

fn square(x: f64, y: f64, side: f64) -> Vec<Segment> {
    let corners = [at(x + side, y), at(x + side, y + side), at(x, y + side)];
    let sides = corners.into_iter().map(Segment::Line);
    [Segment::Move(at(x, y))].into_iter().chain(sides).chain([Segment::Close]).collect()
}

fn circle(x: f64, y: f64, radius: f64) -> Vec<Segment> {
    let handle = radius * 0.552_284_749_8;
    vec![
        Segment::Move(at(x + radius, y)),
        Segment::Curve(at(x + radius, y + handle), at(x + handle, y + radius), at(x, y + radius)),
        Segment::Curve(at(x - handle, y + radius), at(x - radius, y + handle), at(x - radius, y)),
        Segment::Curve(at(x - radius, y - handle), at(x - handle, y - radius), at(x, y - radius)),
        Segment::Curve(at(x + handle, y - radius), at(x + radius, y - handle), at(x + radius, y)),
        Segment::Close,
    ]
}

fn filled(path: Vec<Segment>, color: Color, rule: FillRule) -> Item {
    Item::Shape(Shape {
        path,
        fill: Some(Fill { paint: Paint::Color(color), rule, overprint: false }),
        stroke: None,
        mix: Mix::SOLID,
        name: None,
    })
}

fn shaded(path: Vec<Segment>, start: Point, end: Point, stops: &[(f64, Color)]) -> Item {
    with_gradient(path, GradientKind::Linear, [start, end, at(start.y - end.y, end.x - start.x)], stops)
}

fn with_gradient(path: Vec<Segment>, kind: GradientKind, [start, end, across]: [Point; 3], stops: &[(f64, Color)]) -> Item {
    let stops = stops.iter().map(|(at, color)| Stop { at: *at, color: *color }).collect();
    let paint = Paint::Gradient(Gradient { kind, start, end, across, focus: None, stops });
    Item::Shape(Shape {
        path,
        fill: Some(Fill { paint, rule: FillRule::NonZero, overprint: false }),
        stroke: None,
        mix: Mix::SOLID,
        name: None,
    })
}

fn mixed(path: Vec<Segment>, color: Color, opacity: f64, blend: Blend) -> Item {
    let fill = Some(Fill { paint: Paint::Color(color), rule: FillRule::NonZero, overprint: false });
    Item::Shape(Shape { path, fill, stroke: None, mix: Mix { opacity, blend }, name: None })
}

/// Red grows to the right and green upwards; the top left quarter is blue, so a picture that lies wrong is seen at once.
fn test_picture(is_cmyk: bool, see_through: bool) -> Rc<Image> {
    const WIDTH: u32 = 90;
    const HEIGHT: u32 = 60;
    let level = |part: u32, of: u32| (part * 255 / (of - 1)) as u8;
    let (mut pixels, mut alpha) = (Vec::new(), Vec::new());
    for (row, column) in (0..HEIGHT).flat_map(|row| (0..WIDTH).map(move |column| (row, column))) {
        let is_corner = row < HEIGHT / 2 && column < WIDTH / 2;
        let [r, g, b] = if is_corner { [20, 60, 220] } else { [level(column, WIDTH), level(HEIGHT - 1 - row, HEIGHT), 40] };
        if is_cmyk {
            pixels.extend([255 - r, 255 - g, 255 - b, 0])
        } else {
            pixels.extend([r, g, b])
        }
        alpha.push(level(column, WIDTH));
    }
    let pixels = if is_cmyk { Pixels::Cmyk(pixels) } else { Pixels::Rgb(pixels) };
    Rc::new(Image { width: WIDTH, height: HEIGHT, pixels, alpha: see_through.then_some(alpha) })
}

fn placed(image: &Rc<Image>, matrix: [f64; 6], crop: Option<Vec<Segment>>) -> Item {
    Item::Picture(Picture { image: image.clone(), matrix, crop, mix: Mix::SOLID, name: None })
}

fn stroked(path: Vec<Segment>, fill: Option<Color>, cap: Cap, join: Join) -> Item {
    let stroke = Stroke {
        color: Color::Rgb([0.8, 0.1, 0.2]),
        width: 6.0,
        cap,
        join,
        miter_limit: 10.0,
        dashes: Vec::new(),
        dash_start: 0.0,
        overprint: false,
    };
    let fill = fill.map(|color| Fill { paint: Paint::Color(color), rule: FillRule::NonZero, overprint: false });
    Item::Shape(Shape { path, fill, stroke: Some(stroke), mix: Mix::SOLID, name: None })
}

/// Lengths are those of Arial.
fn arial(text: &str, size: f64, length: f64, matrix: [f64; 6]) -> Item {
    let line = TextLine {
        text: text.into(),
        face: Typeface { family: "Arial".into(), weight: 400, italic: false },
        size,
        color: Color::Gray(0.0),
        overprint: false,
        mix: Mix::SOLID,
        matrix,
        width: length * size,
        ascent: 0.716 * size,
        descent: 0.21 * size,
        spacing: Spacing::USUAL,
        outline: None,
    };
    Item::Text(line)
}

fn page((width, height): (f64, f64), items: Vec<Item>) -> Page {
    Page { width, height, layers: vec![Layer { name: "Layer 1".into(), visible: true, locked: false, items }] }
}

fn drawings() -> Vec<Drawing> {
    let smallest = page(
        A4,
        vec![
            filled(square(200.0, 450.0, 200.0), ORANGE, FillRule::NonZero),
            arial("Hello CorelDRAW", 36.0, 8.0, [1.0, 0.0, 0.0, 1.0, 160.0, 380.0]),
        ],
    );

    let ring = [circle(120.0, 700.0, 60.0), circle(120.0, 700.0, 30.0)].concat();
    let zigzag = vec![Segment::Move(at(60.0, 420.0)), Segment::Line(at(120.0, 500.0)), Segment::Line(at(180.0, 420.0))];
    let (sine, cosine) = 30.0_f64.to_radians().sin_cos();
    let mut every_kind = page(
        A4,
        vec![
            filled(ring.clone(), TEAL, FillRule::EvenOdd),
            filled(ring.iter().map(|segment| moved(*segment, 160.0)).collect(), TEAL, FillRule::NonZero),
            Item::Group(Group {
                name: Some("Two squares".into()),
                items: vec![
                    filled(square(380.0, 640.0, 120.0), Color::Rgb([0.0, 0.4, 0.9]), FillRule::NonZero),
                    filled(square(420.0, 680.0, 120.0), Color::Cmyk([0.0, 0.333, 0.5, 0.0]), FillRule::NonZero),
                ],
                ..Group::default()
            }),
            stroked(zigzag.clone(), None, Cap::Butt, Join::Miter),
            stroked(zigzag.iter().map(|segment| moved(*segment, 160.0)).collect(), Some(ORANGE), Cap::Round, Join::Round),
            stroked(square(400.0, 420.0, 80.0), Some(ORANGE), Cap::Square, Join::Bevel),
            arial("\u{130}stanbul \u{15f}\u{131}k \u{2013} \u{20ac}5 & <b>", 24.0, 9.0, [1.0, 0.0, 0.0, 1.0, 60.0, 340.0]),
            arial("Turned 30\u{b0}", 24.0, 5.2, [cosine, sine, -sine, cosine, 60.0, 200.0]),
        ],
    );
    every_kind.layers.push(Layer {
        name: "Top".into(),
        visible: true,
        locked: true,
        items: vec![filled(circle(500.0, 200.0, 40.0), ORANGE, FillRule::NonZero)],
    });
    let wide = page((841.89, 595.276), vec![filled(circle(420.0, 300.0, 100.0), TEAL, FillRule::NonZero)]);

    // What a real file of this version does not show stands in a file of its own, so one mistake hides no other.
    let named = [
        ("gradients", gradients()),
        ("rings", rings()),
        ("pictures", pictures()),
        ("clips", clips()),
        ("transparency", transparency()),
        ("spacing", spacing()),
        ("faces", faces()),
        ("empty", Vec::new()),
    ];
    let mut drawings = vec![
        Drawing { title: "smallest".into(), pages: vec![smallest] },
        Drawing { title: "every-kind".into(), pages: vec![every_kind, wide] },
    ];
    drawings.extend(named.map(|(title, items)| Drawing { title: title.into(), pages: vec![page(A4, items)] }));
    drawings
}

fn gradients() -> Vec<Item> {
    let blue = Color::Cmyk([1.0, 0.6, 0.0, 0.1]);
    let yellow = Color::Cmyk([0.0, 0.1, 0.9, 0.0]);
    let (red, green) = (Color::Rgb([0.9, 0.1, 0.1]), Color::Rgb([0.1, 0.7, 0.3]));
    vec![
        shaded(square(60.0, 600.0, 180.0), at(60.0, 700.0), at(240.0, 700.0), &[(0.0, ORANGE), (1.0, blue)]),
        // Starts and ends inside the circle, at a slant, with a third colour.
        shaded(circle(420.0, 690.0, 90.0), at(380.0, 640.0), at(450.0, 730.0), &[(0.0, blue), (0.3, yellow), (1.0, ORANGE)]),
        // A hard edge in the middle.
        shaded(
            square(60.0, 360.0, 180.0),
            at(60.0, 540.0),
            at(60.0, 360.0),
            &[(0.0, red), (0.5, red), (0.5, green), (1.0, green)],
        ),
        arial("Gradients", 24.0, 4.3, [1.0, 0.0, 0.0, 1.0, 60.0, 300.0]),
    ]
}

fn rings() -> Vec<Item> {
    let blue = Color::Cmyk([1.0, 0.6, 0.0, 0.1]);
    let yellow = Color::Cmyk([0.0, 0.1, 0.9, 0.0]);
    let (red, green) = (Color::Rgb([0.9, 0.1, 0.1]), Color::Rgb([0.1, 0.7, 0.3]));
    let round = |path, places, stops: &[(f64, Color)]| with_gradient(path, GradientKind::Round, places, stops);
    let wide = |x: f64, y: f64, width: f64, height: f64| {
        square(0.0, 0.0, 1.0).into_iter().map(move |segment| match segment {
            Segment::Move(corner) => Segment::Move(at(x + width * corner.x, y + height * corner.y)),
            Segment::Line(corner) => Segment::Line(at(x + width * corner.x, y + height * corner.y)),
            other => other,
        })
    };
    let (sine, cosine) = 30.0_f64.to_radians().sin_cos();
    vec![
        round(square(60.0, 640.0, 140.0), [at(130.0, 710.0), at(200.0, 710.0), at(0.0, 70.0)], &[(0.0, yellow), (1.0, blue)]),
        // True circles in a wide box, off its middle, with a colour between.
        round(
            wide(240.0, 640.0, 280.0, 140.0).collect(),
            [at(330.0, 690.0), at(430.0, 690.0), at(0.0, 100.0)],
            &[(0.0, Color::Cmyk([0.0; 4])), (0.3, ORANGE), (1.0, blue)],
        ),
        // A long ellipse, turned.
        round(
            wide(60.0, 450.0, 220.0, 150.0).collect(),
            [at(170.0, 525.0), at(170.0 + 100.0 * cosine, 525.0 + 100.0 * sine), at(-40.0 * sine, 40.0 * cosine)],
            &[(0.0, yellow), (1.0, TEAL)],
        ),
        // The middle lies outside the shape, and the last ring far outside.
        round(circle(420.0, 525.0, 75.0), [at(330.0, 440.0), at(630.0, 440.0), at(0.0, 300.0)], &[(0.0, red), (1.0, green)]),
        // One colour in the middle, and a hard edge.
        round(
            square(60.0, 270.0, 140.0),
            [at(130.0, 340.0), at(190.0, 340.0), at(0.0, 60.0)],
            &[(0.0, ORANGE), (0.4, ORANGE), (0.7, TEAL), (0.7, yellow), (1.0, blue)],
        ),
        arial("Rings", 24.0, 2.4, [1.0, 0.0, 0.0, 1.0, 240.0, 330.0]),
    ]
}

fn pictures() -> Vec<Item> {
    let (rgb, cmyk) = (test_picture(false, false), test_picture(true, false));
    let clear = test_picture(false, true);
    let (sine, cosine) = 20.0_f64.to_radians().sin_cos();
    vec![
        placed(&rgb, [180.0, 0.0, 0.0, 120.0, 60.0, 660.0], None),
        placed(&cmyk, [180.0, 0.0, 0.0, 120.0, 330.0, 660.0], None),
        filled(square(60.0, 480.0, 120.0), TEAL, FillRule::NonZero),
        placed(&clear, [180.0, 0.0, 0.0, 120.0, 60.0, 480.0], None),
        // The same picture again: turned, and cut to a circle.
        placed(&rgb, [180.0 * cosine, 180.0 * sine, -120.0 * sine, 120.0 * cosine, 360.0, 460.0], None),
        placed(&rgb, [180.0, 0.0, 0.0, 120.0, 60.0, 300.0], Some(circle(150.0, 360.0, 55.0))),
        arial("Pictures", 24.0, 3.8, [1.0, 0.0, 0.0, 1.0, 60.0, 240.0]),
    ]
}

fn clips() -> Vec<Item> {
    let striped = |x: f64, y: f64| {
        let stripes = (0..6).map(|index| filled(square(x + 30.0 * f64::from(index), y, 20.0), ORANGE, FillRule::NonZero));
        [filled(square(x, y - 80.0, 180.0), TEAL, FillRule::NonZero)].into_iter().chain(stripes).collect::<Vec<_>>()
    };
    let inner = Item::Clip(Clip { path: circle(420.0, 420.0, 40.0), rule: FillRule::NonZero, items: striped(330.0, 410.0) });
    vec![
        Item::Clip(Clip { path: circle(150.0, 680.0, 70.0), rule: FillRule::NonZero, items: striped(60.0, 670.0) }),
        Item::Clip(Clip {
            path: square(350.0, 610.0, 140.0),
            rule: FillRule::NonZero,
            items: vec![
                placed(&test_picture(false, false), [220.0, 60.0, -60.0, 160.0, 340.0, 590.0], None),
                arial("Inside a frame", 24.0, 6.0, [1.0, 0.0, 0.0, 1.0, 360.0, 670.0]),
            ],
        }),
        Item::Clip(Clip {
            path: square(350.0, 390.0, 70.0),
            rule: FillRule::NonZero,
            items: vec![Item::Group(Group { items: vec![inner], ..Group::default() })],
        }),
        arial("Clips", 24.0, 2.4, [1.0, 0.0, 0.0, 1.0, 60.0, 300.0]),
    ]
}

/// Each line should end at the vertical line beside it. Arial's space is 0.278 of the size.
fn spacing() -> Vec<Item> {
    const SPACE: f64 = 0.278;
    let settings = [(1, 0.0, 1.0), (1, 0.5, 1.0), (1, -0.2, 1.0), (1, 0.0, 3.0), (2, 0.5, 2.0)];
    let lines = settings.into_iter().zip([740.0, 690.0, 640.0, 590.0, 540.0]).flat_map(|((spaces, letters, words), y)| {
        let text = ["Room", "to", "breathe"].join(&" ".repeat(spaces));
        // Without extra room the letters take 7.449 of the size. Ten pairs of letters stand side by side.
        let length = 7.449 + SPACE * (10.0 * letters + 2.0 * (words - 1.0) + 2.0 * (spaces - 1) as f64);
        let Item::Text(line) = arial(&text, 24.0, length, [1.0, 0.0, 0.0, 1.0, 60.0, y]) else { unreachable!() };
        let x = 60.0 + 24.0 * length;
        let end = vec![Segment::Move(at(x, y)), Segment::Line(at(x, y + 18.0))];
        [
            Item::Text(TextLine { spacing: Spacing { letters, words }, outline: None, ..line }),
            stroked(end, None, Cap::Butt, Join::Miter),
        ]
    });
    lines.collect()
}

/// Each line names its own face. CorelDRAW on the web has Roboto and lacks Arial.
fn faces() -> Vec<Item> {
    let kinds = [(400, false), (400, true), (700, false), (700, true)];
    let lines = ["Arial", "Roboto"].into_iter().flat_map(|family| kinds.map(|kind| (family, kind)));
    let place = |(index, (family, (weight, italic))): (usize, (&str, (u16, bool)))| {
        let text = format!("{family} {weight} {}", if italic { "italic" } else { "upright" });
        let y = 740.0 - 50.0 * index as f64;
        let Item::Text(line) = arial(&text, 24.0, 7.2, [1.0, 0.0, 0.0, 1.0, 60.0, y]) else { unreachable!() };
        Item::Text(TextLine { face: Typeface { family: family.into(), weight, italic }, ..line })
    };
    lines.enumerate().map(place).collect()
}

fn transparency() -> Vec<Item> {
    let base = |x: f64, y: f64| filled(square(x, y, 100.0), ORANGE, FillRule::NonZero);
    let over = |x: f64, y: f64| square(x + 50.0, y + 30.0, 100.0);
    vec![
        base(60.0, 660.0),
        mixed(over(60.0, 660.0), TEAL, 0.5, Blend::Normal),
        base(330.0, 660.0),
        mixed(over(330.0, 660.0), TEAL, 1.0, Blend::Multiply),
        base(60.0, 460.0),
        mixed(over(60.0, 460.0), TEAL, 0.25, Blend::Normal),
        arial("Transparency", 24.0, 6.0, [1.0, 0.0, 0.0, 1.0, 60.0, 400.0]),
    ]
}

fn moved(segment: Segment, by: f64) -> Segment {
    let shift = |point: Point| at(point.x + by, point.y);
    match segment {
        Segment::Move(end) => Segment::Move(shift(end)),
        Segment::Line(end) => Segment::Line(shift(end)),
        Segment::Curve(first, second, end) => Segment::Curve(shift(first), shift(second), shift(end)),
        Segment::Close => Segment::Close,
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let folder = PathBuf::from(std::env::args_os().nth(1).ok_or("give the folder to write to")?);
    fs::create_dir_all(&folder)?;
    for drawing in drawings() {
        let mut file = BufWriter::new(File::create(folder.join(format!("{}.cdr", drawing.title)))?);
        cdr::write(&drawing, &mut file)?;
        file.flush()?;
    }
    Ok(())
}
