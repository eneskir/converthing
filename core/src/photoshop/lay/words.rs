//! Writes a line of text that Photoshop can edit.

use crate::matrix::Matrix;
use crate::raster::Space;
use crate::vector::TextLine;

use super::values::{Object, Value, parts};

/// A line, and what the font on this computer tells of it.
pub struct Line<'a> {
    pub line: &'a TextLine,
    /// The PostScript name of its font.
    pub font: &'a str,
    /// Room between letters in text sizes.
    pub tracking: f64,
    /// Times as wide as the font is.
    pub stretch: f64,
    /// From the text to the dots of the document.
    pub place: Matrix,
    pub space: Space,
}

const PARAGRAPH: &str = "/Justification 0 /FirstLineIndent 0.0 /StartIndent 0.0 /EndIndent 0.0 /SpaceBefore 0.0 \
    /SpaceAfter 0.0 /AutoHyphenate false /HyphenatedWordSize 6 /PreHyphen 2 /PostHyphen 2 /ConsecutiveHyphens 8 /Zone 36.0 \
    /WordSpacing [ .8 1.0 1.33 ] /LetterSpacing [ 0.0 0.0 0.0 ] /GlyphSpacing [ 1.0 1.0 1.0 ] /AutoLeading 1.2 /LeadingType 0 \
    /Hanging false /Burasagari false /KinsokuOrder 0 /EveryLineComposer false";
const AXES: &str = "/Adjustments << /Axis [ 1.0 0.0 1.0 ] /XY [ 0.0 0.0 ] >>";
const GRID: &str = "/GridInfo << /GridIsOn false /ShowGrid false /GridSize 18.0 /GridLeading 22.0 \
    /GridColor << /Type 1 /Values [ 0.0 0.0 0.0 1.0 ] >> /GridLeadingFillColor << /Type 1 /Values [ 0.0 0.0 0.0 1.0 ] >> \
    /AlignLineHeightToGridFlags false >> /AntiAlias 4 /UseFractionalGlyphWidths true";
/// A line that begins at a point, not a box.
const POINT: &str = "/Rendered << /Version 1 /Shapes << /WritingDirection 0 /Children [ << /ShapeType 0 /Procession 0 \
    /Lines << /WritingDirection 0 /Children [ ] >> /Cookie << /Photoshop << /ShapeType 0 /PointBase [ 0.0 0.0 ] \
    /Base << /ShapeType 0 /TransformPoint0 [ 1.0 0.0 ] /TransformPoint1 [ 0.0 1.0 ] /TransformPoint2 [ 0.0 0.0 ] >> \
    >> >> >> ] >> >>";
const SMALL: &str =
    "/SuperscriptSize .583 /SuperscriptPosition .333 /SubscriptSize .583 /SubscriptPosition .333 /SmallCapSize .7";

/// Numbers keep a point where a fraction may stand.
fn number(value: f64) -> String {
    let text = format!("{value:.5}");
    let text = text.trim_end_matches('0');
    if text.ends_with('.') { format!("{text}0") } else { text.to_owned() }
}

/// Two bytes a letter, with a mark before what would end the string.
fn put_string(text: &str, out: &mut Vec<u8>) {
    const MARK: u8 = b'\\';
    out.extend(b"(\xFE\xFF");
    for byte in text.encode_utf16().flat_map(u16::to_be_bytes) {
        if matches!(byte, b'(' | b')' | MARK) {
            out.push(MARK);
        }
        out.push(byte);
    }
    out.push(b')');
}

/// Text in Photoshop's own language for text.
#[derive(Default)]
struct Script(Vec<u8>);

impl Script {
    fn say(&mut self, text: &str) -> &mut Self {
        self.0.extend(text.as_bytes());
        self
    }

    fn string(&mut self, text: &str) -> &mut Self {
        put_string(text, &mut self.0);
        self
    }

    /// The styles and fonts, which are there twice.
    fn resources(&mut self, name: &str, style: &str, font: &str) {
        const USUAL: &str = "Normal RGB";
        self.say(&format!("/{name} << /KinsokuSet [ ] /MojiKumiSet [ ] /TheNormalStyleSheet 0 /TheNormalParagraphSheet 0\n"));
        self.say("/ParagraphSheetSet [ << /Name ").string(USUAL);
        self.say(&format!(" /DefaultStyleSheet 0 /Properties << {PARAGRAPH} >> >> ]\n/StyleSheetSet [ << /Name ")).string(USUAL);
        self.say(&format!(" /StyleSheetData << {style} >> >> ]\n/FontSet [ << /Name ")).string(font);
        self.say(" /Script 0 /FontType 1 /Synthetic 0 >> << /Name ").string("AdobeInvisFont");
        self.say(&format!(" /Script 0 /FontType 0 /Synthetic 0 >> ]\n{SMALL} >>\n"));
    }
}

impl Line<'_> {
    /// The letters without what would end the line.
    fn text(&self) -> String {
        self.line.text.chars().map(|letter| if letter.is_control() { ' ' } else { letter }).collect()
    }

    fn style(&self, size: f64, wide: f64) -> String {
        let kind = if self.space == Space::Cmyk { 2 } else { 1 };
        let color: Vec<String> = parts(self.line.color, self.space).into_iter().map(number).collect();
        format!(
            "/Font 0 /FontSize {} /FauxBold false /FauxItalic false /AutoLeading true /Leading 0.0 /HorizontalScale {} \
             /VerticalScale 1.0 /Tracking {} /AutoKerning true /Kerning 0 /BaselineShift 0.0 /FontCaps 0 /FontBaseline 0 \
             /Underline false /Strikethrough false /Ligatures true /DLigatures false /BaselineDirection 1 /Tsume 0.0 \
             /StyleRunAlignment 2 /Language 0 /NoBreak false /FillColor << /Type {kind} /Values [ 1.0 {} ] >> \
             /StrokeColor << /Type 1 /Values [ 1.0 0.0 0.0 0.0 ] >> /FillFlag true /StrokeFlag false /FillFirst true \
             /YUnderline 1 /OutlineWidth 1.0 /CharacterDirection 0 /HindiNumbers false /Kashida 1 /DiacriticPos 2",
            number(size),
            number(wide),
            (self.tracking * 1000.0).round(),
            color.join(" "),
        )
    }

    fn script(&self, text: &str, size: f64, wide: f64) -> Vec<u8> {
        // The end of the line counts too.
        let length = text.encode_utf16().count() + 1;
        let style = self.style(size, wide);
        let mut script = Script::default();
        script.say("\n\n<<\n/EngineDict <<\n/Editor << /Text ").string(&format!("{text}\r")).say(" >>\n");
        script.say(&format!(
            "/ParagraphRun << /DefaultRunData << /ParagraphSheet << /DefaultStyleSheet 0 /Properties << >> >> {AXES} >>\n\
             /RunArray [ << /ParagraphSheet << /DefaultStyleSheet 0 /Properties << {PARAGRAPH} >> >> {AXES} >> ]\n\
             /RunLengthArray [ {length} ] /IsJoinable 1 >>\n\
             /StyleRun << /DefaultRunData << /StyleSheet << /StyleSheetData << >> >> >>\n\
             /RunArray [ << /StyleSheet << /StyleSheetData << {style} >> >> >> ]\n\
             /RunLengthArray [ {length} ] /IsJoinable 2 >>\n{GRID}\n{POINT}\n>>\n"
        ));
        for name in ["ResourceDict", "DocumentResources"] {
            script.resources(name, &style, self.font);
        }
        script.say(">>");
        script.0
    }

    /// The tag `TySh`. `None` for text that is folded flat.
    pub fn tag(&self) -> Option<Vec<u8>> {
        const VERSION: u16 = 1;
        const VERSION_OF_TEXT: u16 = 50;
        let [a, b, c, d, x, y] = self.place.0;
        let (across, up) = (a.hypot(b), c.hypot(d));
        if across < 1e-9 || up < 1e-9 {
            return None;
        }
        let line = self.line;
        // Text runs downwards in Photoshop.
        let matrix = [a / across, b / across, -c / up, -d / up, x, y];
        let text = self.text();
        let sides = |name: &'static str| {
            let sides = [("Left", 0.0), ("Top ", -line.ascent * up), ("Rght", line.width * across), ("Btom", line.descent * up)];
            let sides = sides.into_iter().map(|(side, at)| (side, Value::Length(b"#Pnt", at))).collect();
            (name, Value::Object(Object::new(name, sides)))
        };
        let script = self.script(&text, line.size * up, self.stretch * across / up);
        let described = Object::new(
            "TxLr",
            vec![
                ("Txt ", Value::Text(text)),
                ("textGridding", Value::Word("textGridding", "None")),
                ("Ornt", Value::Word("Ornt", "Hrzn")),
                ("AntA", Value::Word("Annt", "AnSm")),
                sides("bounds"),
                sides("boundingBox"),
                ("TextIndex", Value::Whole(0)),
                ("EngineData", Value::Bytes(script)),
            ],
        );
        let straight = Object::new(
            "warp",
            vec![
                ("warpStyle", Value::Word("warpStyle", "warpNone")),
                ("warpValue", Value::Number(0.0)),
                ("warpPerspective", Value::Number(0.0)),
                ("warpPerspectiveOther", Value::Number(0.0)),
                ("warpRotate", Value::Word("Ornt", "Hrzn")),
            ],
        );
        let mut out = VERSION.to_be_bytes().to_vec();
        out.extend(matrix.into_iter().flat_map(f64::to_be_bytes));
        out.extend(VERSION_OF_TEXT.to_be_bytes());
        out.extend(described.whole());
        out.extend(VERSION.to_be_bytes());
        out.extend(straight.whole());
        // The box of a frame, which a line at a point has not.
        out.extend([0; 16]);
        Some(out)
    }
}
