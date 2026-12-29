//! Colours, outlines and the JSON text in which objects and paragraphs repeat their look.

use serde_json::{Map, Value, json};

use crate::block::Side;
use crate::cdr::record::Record;
use crate::cdr::{VERSION_CODE, units};
use crate::pdf::order::{self, Way};
use crate::vector::{Blend, Cap, Color, Fill, FillRule, GradientKind, Join, Mix, Spacing, Stroke, Typeface};

const NO_PALETTE: &str = "00000000-0000-0000-0000-000000000000";
const SCREEN: &str = "0,0,45000000,60,0";
const IDENTITY: &str = "1,0,0,0,1,0";
const NO_ARROW: &str = "|0";
const ARROW_ATTRIBUTES: &str = "0|0|0|0|0|0|0";

/// The code of a font's weight and slant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Face(pub u32);

pub const REGULAR: Face = Face(1 << 6);

/// CorelDRAW fills the Asian and right-to-left slots of every text style; these stand there when the text has no such
/// letters.
const ASIAN_FONT: Font = Font { name: "MS Gothic", charset: 128, face: REGULAR };
const RIGHT_TO_LEFT_FONT: Font = Font { name: "Arial", charset: 178, face: REGULAR };

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Font<'a> {
    pub name: &'a str,
    pub charset: u16,
    pub face: Face,
}

impl From<&Typeface> for Face {
    /// Each weight has two bits: upright, then italic.
    fn from(face: &Typeface) -> Self {
        let step = u32::from(face.weight / 100).clamp(1, 9) - 1;
        Self(1 << (2 * step + u32::from(face.italic)))
    }
}

impl Face {
    fn is_italic(self) -> bool {
        self.0.trailing_zeros() % 2 == 1
    }

    /// The style text names the slant apart from the weight, and CorelDRAW puts the two together itself.
    fn upright(self) -> Self {
        Self(self.0 >> u32::from(self.is_italic()))
    }
}

/// A colour as the file stores it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    /// In percent.
    Cmyk([u8; 4]),
    /// 0 to 255, for colours that are not whole percents.
    FineCmyk([u8; 4]),
    Rgb([u8; 3]),
}

pub const BLACK: Ink = Ink::Cmyk([0, 0, 0, 100]);
pub const WHITE: Ink = Ink::Cmyk([0; 4]);

impl From<Color> for Ink {
    fn from(color: Color) -> Self {
        let level = |part: f64| (part * 255.0).round() as u8;
        match color {
            Color::Cmyk(parts) => {
                let percents = parts.map(|part| part * 100.0);
                if percents.iter().all(|percent| (percent - percent.round()).abs() < 0.05) {
                    Self::Cmyk(percents.map(|percent| percent.round() as u8))
                } else {
                    Self::FineCmyk(parts.map(level))
                }
            }
            Color::Rgb(parts) => Self::Rgb(parts.map(level)),
            // Grey goes to press as black ink alone.
            Color::Gray(light) => Color::Cmyk([0.0, 0.0, 0.0, 1.0 - light]).into(),
        }
    }
}

impl Ink {
    /// The 12-byte colour record.
    pub fn record(self) -> Vec<u8> {
        let (model, values) = match self {
            Self::Cmyk(cmyk) => (2, cmyk),
            Self::FineCmyk(cmyk) => (17, cmyk),
            Self::Rgb([r, g, b]) => (5, [b, g, r, 0]),
        };
        Record::default().u16(model).u16(5).zeros(4).bytes(&values).0
    }

    /// The colour record as property 1 and an empty palette id as property 7.
    pub fn properties(self) -> Vec<u8> {
        Record::default().u8(1).u32(12).bytes(&self.record()).u8(7).u32(16).zeros(16).zeros(5).0
    }

    fn text(self) -> String {
        let (model, values) = match &self {
            Self::Cmyk(cmyk) => ("CMYK", &cmyk[..]),
            Self::FineCmyk(cmyk) => ("CMYK100", &cmyk[..]),
            Self::Rgb(rgb) => ("RGB255", &rgb[..]),
        };
        let values: Vec<_> = values.iter().map(u8::to_string).collect();
        format!("{model},USER,{},100,{NO_PALETTE}", values.join(","))
    }
}

/// What fills an object.
#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Ink { ink: Ink, overprint: bool },
    Fountain(Fountain),
}

/// A gradient in the units of its object's box: from the middle of the box, 1 being the box's width or height.
#[derive(Clone, Debug, PartialEq)]
pub struct Fountain {
    pub kind: GradientKind,
    pub centre: (f64, f64),
    /// Linear: from the first colour to the last. Round: all through the outer ring, whose colour is the first.
    pub run: (f64, f64),
    /// Linear: the direction of equal colour, as long as the run. Round: through the outer ring at a right angle to the run.
    pub across: (f64, f64),
    /// Percent of the run, rising, with the colour there; at least two.
    pub stops: Vec<(u16, Ink)>,
    pub overprint: bool,
}

impl Fountain {
    /// CorelDRAW's number for the kind.
    pub fn code(&self) -> u8 {
        match self.kind {
            GradientKind::Linear => 1,
            GradientKind::Round => 2,
        }
    }

    /// The run's direction in degrees.
    pub fn angle(&self) -> f64 {
        self.run.1.atan2(self.run.0).to_degrees()
    }

    pub fn length(&self) -> f64 {
        self.run.0.hypot(self.run.1)
    }

    /// The older field for the same run: how much of the box, in percent, lies before the first colour.
    pub fn edge_pad(&self) -> u16 {
        const MOST: f64 = 49.0;
        let (sin, cos) = self.run.1.atan2(self.run.0).sin_cos();
        let filled = match self.kind {
            GradientKind::Linear => self.length() / (sin.abs() + cos.abs()),
            GradientKind::Round => self.run.0.abs().min(self.across.1.abs()),
        };
        (50.0 * (1.0 - filled)).round().clamp(0.0, MOST) as u16
    }

    fn style(&self) -> Value {
        let across = self.across.1.atan2(self.across.0).to_degrees();
        // The skew says how far the bands are from a right angle to the run.
        let skew = (self.angle() + 90.0 - across + 180.0).rem_euclid(360.0) - 180.0;
        let last = self.stops.len() - 1;
        let between = self.stops[1..last].iter().map(|(at, ink)| format!("{at}:{}:255:0:50", ink.text()));
        let mut style = json!({
            "type": "2", "overprint": "0", "mode": "0", "rateValue": "50", "screenSpec": SCREEN,
            "angle": self.angle().to_string(), "skew": skew.to_string(),
            "xScale": self.length().to_string(),
            "yScale": (self.across.0.hypot(self.across.1) * skew.to_radians().cos()).to_string(),
            "xCenterOffset": (self.centre.0 * 100.0).to_string(), "yCenterOffset": (self.centre.1 * 100.0).to_string(),
            "primaryColor": self.stops[0].1.text(), "secondaryColor": self.stops[last].1.text(),
            "intermediateColors": between.collect::<Vec<_>>(),
        });
        // CorelDRAW leaves the kind out when it is linear.
        if self.kind == GradientKind::Round {
            style["fountainType"] = self.code().to_string().into();
        }
        style
    }
}

/// CorelDRAW's number for the way an object mixes with what lies under it.
pub fn merge_mode(blend: Blend) -> u32 {
    match blend {
        Blend::Normal => 0,
        Blend::Multiply => 9,
        Blend::Lighten => 11,
        Blend::Darken => 12,
        Blend::Color => 14,
        Blend::Hue => 15,
        Blend::Saturation => 16,
        Blend::Luminosity => 17,
        Blend::Difference => 24,
        Blend::Screen => 28,
        Blend::Overlay => 29,
        Blend::SoftLight => 30,
        Blend::HardLight => 31,
        Blend::ColorDodge => 33,
        Blend::ColorBurn => 34,
        Blend::Exclusion => 36,
    }
}

fn transparency(mix: Mix) -> Value {
    if mix == Mix::SOLID {
        return json!({});
    }
    json!({
        "mode": merge_mode(mix.blend).to_string(), "fill": { "type": "1" },
        "uniformTransparency": (((1.0 - mix.opacity) * 1000.0).round() / 1000.0).to_string(),
    })
}

/// A stroke in file units.
#[derive(Clone, PartialEq)]
pub struct Pen {
    pub ink: Ink,
    pub width: i32,
    pub cap: u16,
    pub join: u16,
    /// Corners sharper than this are cut off, in degrees.
    miter_angle: f64,
    /// Lengths of dash and gap in turn, in widths of the line; empty for a solid line.
    pub dashes: Vec<u16>,
    pub overprint: bool,
}

/// The longest pattern the outline record holds.
const MAX_DASHES: usize = 10;

/// Dashes and gaps in whole widths of their line, and whether that is about what the source has.
pub fn whole_dashes(stroke: &Stroke) -> (Vec<u16>, bool) {
    const VISIBLE: f64 = 0.1;
    if stroke.dashes.is_empty() || stroke.width <= 0.0 {
        return (Vec::new(), stroke.dashes.is_empty());
    }
    // An odd pattern swaps dashes and gaps every time round, so it is whole after two rounds.
    let count = stroke.dashes.len() * (1 + stroke.dashes.len() % 2);
    let lengths = stroke.dashes.iter().cycle().take(count.min(MAX_DASHES)).map(|length| length / stroke.width);
    let whole = |length: f64| length.round().clamp(1.0, f64::from(u16::MAX));
    let is_near = lengths.clone().all(|length| (length - whole(length)).abs() <= VISIBLE * length);
    (lengths.map(|length| whole(length) as u16).collect(), is_near && count <= MAX_DASHES)
}

impl From<&Stroke> for Pen {
    fn from(stroke: &Stroke) -> Self {
        Self {
            ink: stroke.color.into(),
            width: units(stroke.width),
            cap: match stroke.cap {
                Cap::Butt => 0,
                Cap::Round => 1,
                Cap::Square => 2,
            },
            join: match stroke.join {
                Join::Miter => 0,
                Join::Round => 1,
                Join::Bevel => 2,
            },
            miter_angle: 2.0 * (1.0 / stroke.miter_limit.max(1.0)).asin().to_degrees(),
            dashes: whole_dashes(stroke).0,
            overprint: stroke.overprint,
        }
    }
}

fn flag(is_on: bool) -> &'static str {
    if is_on { "1" } else { "0" }
}

fn outline(pen: Option<&Pen>) -> Value {
    let mut outline = json!({
        "overprint": "0", "angle": "0", "screenSpec": SCREEN, "scaleWithObject": "0", "overlapArrow": "0", "matrix": IDENTITY,
        "dashDotSpec": "0", "leftArrow": NO_ARROW, "rightArrow": NO_ARROW, "shareArrow": "0", "behindFill": "0",
        "leftArrowAttributes": ARROW_ATTRIBUTES, "rightArrowAttributes": ARROW_ATTRIBUTES, "dotLength": "0", "endCaps": "0",
        "justification": "0", "joinType": "0", "dashAdjust": "0", "miterLimit": "5", "width": "0", "aspect": "100",
        "color": BLACK.text(), "projectMatrix": IDENTITY,
    });
    if let Some(pen) = pen {
        // A drawn outline has a type; CorelDRAW leaves it out where there is none.
        outline["type"] = "0".into();
        outline["overprint"] = flag(pen.overprint).into();
        outline["endCaps"] = pen.cap.to_string().into();
        outline["joinType"] = pen.join.to_string().into();
        outline["miterLimit"] = pen.miter_angle.to_string().into();
        if !pen.dashes.is_empty() {
            let numbers: Vec<_> = [pen.dashes.len()].into_iter().chain(pen.dashes.iter().map(|n| usize::from(*n))).collect();
            outline["dashDotSpec"] = numbers.iter().map(usize::to_string).collect::<Vec<_>>().join(",").into();
        }
        outline["width"] = pen.width.to_string().into();
        outline["color"] = pen.ink.text().into();
    }
    outline
}

pub fn shape(fill: Option<(&Paint, &Fill)>, pen: Option<&Pen>, mix: Mix) -> String {
    let mut style = match fill {
        Some((Paint::Ink { ink, .. }, _)) => json!({
            "type": "1", "overprint": "0", "winding": "0", "primaryColor": ink.text(), "screenSpec": SCREEN,
        }),
        // CorelDRAW leaves the winding out here unless it is 1.
        Some((Paint::Fountain(fountain), _)) => fountain.style(),
        None => json!({ "type": "0", "overprint": "0", "winding": "0" }),
    };
    if let Some((_, fill)) = fill {
        style["overprint"] = flag(fill.overprint).into();
        if fill.rule == FillRule::NonZero {
            style["winding"] = "1".into();
        }
    }
    json!({ "fill": style, "outline": outline(pen), "transparency": transparency(mix) }).to_string()
}

/// The look of a block of text; `size` in file units.
#[derive(Clone, PartialEq, Eq)]
pub struct TextLook {
    pub family: String,
    pub face: Face,
    pub size: i32,
    pub ink: Ink,
    pub overprint: bool,
    pub spacing: LetterSpacing,
    pub charsets: Charsets,
    pub side: Side,
    /// From line to line in millionths of the size, where there are several.
    pub pitch: Option<i32>,
}

/// The Windows character sets of the letters that CorelDRAW does not take from the Latin font.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Charsets {
    asian: Option<u16>,
    right_to_left: Option<u16>,
}

impl Charsets {
    pub fn of(text: &str) -> Self {
        const ANY: u16 = 1;
        const JAPANESE: u16 = 128;
        const KOREAN: u16 = 129;
        const HEBREW: u16 = 177;
        const ARABIC: u16 = 178;
        let mut found = Self::default();
        for letter in text.chars() {
            match letter {
                '\u{590}'..='\u{5ff}' | '\u{fb1d}'..='\u{fb4f}' => found.right_to_left = Some(HEBREW),
                _ if order::way_of(letter) == Some(Way::ToLeft) => found.right_to_left = Some(ARABIC),
                '\u{3040}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}' | '\u{ff66}'..='\u{ff9f}' => found.asian = Some(JAPANESE),
                '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{ac00}'..='\u{d7ff}' => found.asian = Some(KOREAN),
                // Chinese and Japanese share these.
                '\u{2e80}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}' | '\u{20000}'..='\u{3ffff}' => {
                    found.asian = found.asian.or(Some(ANY));
                }
                _ => {}
            }
        }
        found
    }
}

impl TextLook {
    /// The fonts of its Latin, Asian and right-to-left letters.
    pub fn fonts(&self) -> [Font<'_>; 3] {
        let own = |charset| Font { name: &self.family, charset, face: self.face };
        let Charsets { asian, right_to_left } = self.charsets;
        [own(0), asian.map_or(ASIAN_FONT, own), right_to_left.map_or(RIGHT_TO_LEFT_FONT, own)]
    }
}

/// In millionths of the width of a space.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct LetterSpacing {
    pub letters: i32,
    pub words: i32,
}

impl LetterSpacing {
    const USUAL: Self = Self { letters: 0, words: 1_000_000 };
}

impl From<Spacing> for LetterSpacing {
    fn from(spacing: Spacing) -> Self {
        let millionths = |part: f64| (part * 1e6).round() as i32;
        Self { letters: millionths(spacing.letters), words: millionths(spacing.words) }
    }
}

fn font(font: Font, size: i32) -> Value {
    json!({
        "charset": font.charset.to_string(), "font": font.name, "italic": if font.face.is_italic() { "1" } else { "0" },
        "weight": font.face.upright().0.to_string(),
        "technology": "4", "underline": "0", "script": "0", "size": size.to_string(), "effect": "0", "version": "",
        "strikeout": "0", "overline": "0",
    })
}

fn character(fill: Value, outline: Value, [latin, asian, right_to_left]: [Font; 3], size: i32) -> Value {
    json!({
        "fill": fill, "angle": "0", "outline": outline, "v_shift": "0", "h_shift": "0", "latin": font(latin, size),
        "farEast": font(asian, size), "RTL": font(right_to_left, size),
    })
}

fn text_character(look: &TextLook) -> Value {
    let fill = json!({
        "type": "1", "overprint": flag(look.overprint), "secondaryColor": WHITE.text(), "primaryColor": look.ink.text(), "screenSpec": SCREEN,
    });
    character(fill, outline(None), look.fonts(), look.size)
}

/// Distance from the baseline and thickness of a decoration line, in millionths of the text size.
pub const DECORATION_LINES: [(&str, i32, i32); 12] = [
    ("thin", -90_909, 45_455),
    ("thick", -90_909, 90_909),
    ("dblUnderline1", -90_909, 45_455),
    ("dblUnderline2", -181_819, 45_455),
    ("thinOverline", 845_455, 45_455),
    ("thickOverline", 868_182, 90_909),
    ("dblOverline1", 800_000, 45_455),
    ("dblOverline2", 890_910, 45_455),
    ("thinStrikeout", 333_333, 45_455),
    ("thickStrikeout", 356_060, 90_909),
    ("dblStrikeout1", 378_788, 45_455),
    ("dblStrikeout2", 287_878, 45_455),
];

fn paragraph(spacing: LetterSpacing, side: Side, pitch: Option<i32>) -> Map<String, Value> {
    /// What the distance counts from: the height of the letters in the font, or the size, which every font has alike.
    const OF_HEIGHT: &str = "0";
    const OF_SIZE: &str = "2";
    let (pitch, method) = pitch.map_or((1_000_000, OF_HEIGHT), |pitch| (pitch, OF_SIZE));
    let pitch = pitch.to_string();
    let (letters, words) = (spacing.letters.to_string(), spacing.words.to_string());
    let spacings = [
        ("maxInterCharSpacing", "2000000"),
        ("interCharSpacing", &letters),
        ("interLangSpacing", "0"),
        ("minInterWordSpacing", "600000"),
        ("interWordSpacing", &words),
        ("maxInterWordSpacing", "3000000"),
        ("beforeParaSpacing", &pitch),
        ("interLineSpacing", &pitch),
        ("afterParaSpacing", "0"),
        ("spacingMethod", method),
    ];
    let mut members: Map<_, _> = spacings.into_iter().map(|(name, value)| (name.to_owned(), value.into())).collect();
    // CorelDRAW does not name the left.
    let justify = match side {
        Side::Left => None,
        Side::Middle => Some("2"),
        Side::Right => Some("3"),
    };
    members.extend(justify.map(|side| ("justify".to_owned(), side.into())));
    for (line, distance, thickness) in DECORATION_LINES {
        members.insert(format!("{line}Distance"), distance.to_string().into());
        members.insert(format!("{line}Thickness"), thickness.to_string().into());
        members.insert(format!("{line}Absolute"), "0".into());
    }
    members
}

/// The look of a text object; `width` in file units.
pub fn text_object(look: &TextLook, width: i32, mix: Mix) -> String {
    json!({
        "fill": { "type": "1", "overprint": flag(look.overprint), "winding": "0", "primaryColor": look.ink.text(), "screenSpec": SCREEN },
        "character": text_character(look),
        "outline": outline(None),
        "frame": { "equalWidthColumns": "1", "rtlColumns": "0", "columns": format!("{width},0") },
        "paragraph": paragraph(look.spacing, look.side, look.pitch),
        "transparency": transparency(mix),
    })
    .to_string()
}

pub fn text_paragraph(look: &TextLook) -> String {
    json!({ "character": text_character(look), "frame": {}, "paragraph": paragraph(look.spacing, look.side, look.pitch) })
        .to_string()
}

/// `styles/document.cdss`: what CorelDRAW gives new objects in this drawing. The values are its own defaults.
pub fn document_sheet() -> String {
    const LINE: i32 = 762;
    const HEAD: &str = "M-1333253,-357244 L0,0 L-1333253,357244 L-1333253,-357244 Z|666626";
    let fill = |ink: Ink| json!({ "type": "1", "secondaryColor": WHITE.text(), "primaryColor": ink.text() });
    let nonzero = |ink: Ink| json!({ "type": "1", "winding": "1", "secondaryColor": WHITE.text(), "primaryColor": ink.text() });
    let no_type = json!({ "secondaryColor": WHITE.text(), "primaryColor": BLACK.text() });
    let line = |ink: Ink, width: i32| json!({ "width": width.to_string(), "color": ink.text() });
    let fonts = [Font { name: "Arial", charset: 0, face: REGULAR }, ASIAN_FONT, RIGHT_TO_LEFT_FONT];
    let letters = |ink, points| character(fill(ink), line(ink, 0), fonts, units(points));
    let label = Ink::Cmyk([80, 40, 0, 20]);
    let mut callout_line = line(label, LINE);
    callout_line["leftArrow"] = HEAD.into();
    let mut dimension_line = callout_line.clone();
    dimension_line["rightArrow"] = HEAD.into();

    let mut bullet_font = font(Font { name: "Wingdings", charset: 2, face: REGULAR }, 35_983);
    if let Some(members) = bullet_font.as_object_mut() {
        members.remove("italic");
    }
    let tab_stops: Vec<_> = (1..=12).map(|stop| format!("0,0,{}", stop * 127_000)).collect();
    let mut frame_text = json!({
        "bulletOutline": { "width": "0" }, "bulletHShift": "0", "bulletVShift": "0", "bulletOn": "0", "bulletAngle": "0",
        "bulletFont": bullet_font, "bulletFill": { "type": "0" },
        "bulletChar": "9f000000", "bulletHanging": "1", "bulletFirstCharIndent": "35263", "leftMargin": "0",
        "restOfLinesIndent": "0", "firstLineIndent": "0", "hangingIndent": "0", "breakCapitalizedWords": "0",
        "breakAllCapWords": "0", "autoHyphenate": "0", "hyphenateMinCharsBefore": "3", "hyphenateMinCharsAfter": "2",
        "hyphenateMinWordLength": "6", "hyphenateHotZone": "127000", "tabs": tab_stops.join("|"), "tabLeaderSpacing": "1",
        "tabLeaderChar": "2e000000", "dropCapOn": "0", "linesToDrop": "3", "spacingFromText": "0",
    });
    for (name, value) in paragraph(LetterSpacing::USUAL, Side::Left, None) {
        frame_text[name] = value;
    }

    json!({
        "version": VERSION_CODE,
        "style": {
            "~graphic~": { "fill": no_type, "outline": line(BLACK, 2000), "transparency": {} },
            "~artistic~": { "character": letters(BLACK, 24.0), "paragraph": paragraph(LetterSpacing::USUAL, Side::Left, None), "transparency": {} },
            "~paragraph~": { "character": letters(BLACK, 12.0), "frame": {}, "paragraph": frame_text },
            "~artisticmedia~": { "fill": fill(BLACK), "outline": line(BLACK, 0) },
            "~callout~": {
                "fill": fill(WHITE), "character": letters(label, 12.0), "outline": callout_line, "callout": {},
            },
            "~dimension~": {
                "fill": no_type, "character": letters(label, 12.0), "outline": dimension_line, "dimension": {},
            },
            "~barcode~": {
                "transparency": {},
                "barcode": { "outline": line(BLACK, 0), "backgroundFill": fill(WHITE), "pixelFill": nonzero(BLACK) },
            },
            "~qrcode~": {
                "transparency": {},
                "qrcode": {
                    "outline": line(BLACK, 0), "backgroundFill": fill(WHITE), "outerMarkerFill": nonzero(BLACK),
                    "pixelFill": nonzero(BLACK), "InnerMarkerFill": nonzero(BLACK),
                },
            },
        },
        "symmetry": {
            "~symmetry~": {
                "type": "0", "outline": line(Ink::Rgb([0, 160, 255]), LINE), "originX": "0", "originY": "0",
                "joinThreshold": "20000", "rotation": "90000000", "numLines": "1",
            },
        },
        "color styles": {
            "palette_xml": {
                "tag": "palette",
                "attributes": { "guid": "5d1f7c52-0c0e-4b57-9f0b-3c1e2a6b7d10", "name": "Color Styles Palette" },
            },
            "ruled-harmonies": [],
        },
        "fom data": {},
    })
    .to_string()
}
