//! The document list: page setup, preferences, and the tables of fonts, fills, outlines and text styles.

use crate::cdr::objects::{Written, number_of};
use crate::cdr::record::{Record, utf16, utf16z};
use crate::cdr::style::{BLACK, DECORATION_LINES, Font, Fountain, Ink, Paint, Pen, TextLook};
use crate::cdr::tree::{Node, chunk, list};
use crate::cdr::{VERSION, VERSION_CODE, units};
use crate::vector::Drawing;

/// Marks the records whose layout has stood since version 13.
const LAYOUT_13: u32 = 1300;
/// Marks a gradient's place, which version 17 added.
const LAYOUT_17: u32 = 1700;
const SCREEN_ANGLE: u32 = 45_000_000;
const SCREEN_LINES: u32 = 60;
const NO_CHECK: u32 = 0xff;

/// `clips` are the contents of the clipping frames.
pub fn document(drawing: &Drawing, written: &Written, clips: Vec<Node>) -> [Node; 3] {
    let page = &drawing.pages[0];
    let mut children = vec![
        chunk(b"mcfg", page_setup(units(page.width), units(page.height))),
        chunk(b"pref", preferences()),
        chunk(b"ptrt", written.first_page_box.clone()),
    ];
    if !written.looks.is_empty() {
        children.push(list(
            b"fntt",
            font_slots(&written.looks).into_iter().map(|(id, font)| chunk(b"font", font_record(id, font))).collect(),
        ));
    }
    let fills =
        (1..).zip(&written.fills).map(|(id, paint)| list(b"filc", vec![chunk(b"fild", fill(id, paint.as_ref()))])).collect();
    let outlines = (1..).zip(&written.outlines).map(|(id, pen)| chunk(b"outl", outline(id, pen.as_ref()))).collect();
    children.push(list(b"filt", fills));
    children.push(list(b"otlt", outlines));
    children.push(chunk(b"stlt", text_styles(written)));
    if !clips.is_empty() {
        children.push(list(b"clpt", clips));
    }
    [
        chunk(b"fver", Record::default().u16(VERSION_CODE).u16(1).u16(0).u16(VERSION).0),
        chunk(b"vrsn", VERSION_CODE.to_le_bytes().to_vec()),
        list(b"doc ", children),
    ]
}

/// Every face of the drawing's text, then the fonts of the other slots of its styles. The faces of a family share its
/// number.
fn font_slots(looks: &[TextLook]) -> Vec<(u16, Font<'_>)> {
    let latin = looks.iter().map(|look| look.fonts()[0]);
    let others = looks.iter().flat_map(|look| look.fonts().into_iter().skip(1));
    let mut families = Vec::new();
    let mut slots = Vec::new();
    for font in latin.chain(others) {
        let slot = (number_of(&mut families, (font.name, font.charset)) as u16, font);
        if !slots.contains(&slot) {
            slots.push(slot);
        }
    }
    slots
}

/// Fields as CorelDRAW saves them for a page in millimetres in a file for X7; the rest of the record is zero.
fn page_setup(width: i32, height: i32) -> Vec<u8> {
    const LENGTH: usize = 8323;
    const FAR: i32 = 11_811_024;
    const A4: (i32, i32) = (2_100_000, 2_970_000);
    const A4_CODE: i32 = 15;
    /// 0.01 mm.
    const TOLERANCE: i32 = 100;
    let mut setup = Record::default().zeros(LENGTH);
    let mut int = |at: usize, value: i32| setup.put(at, &value.to_le_bytes());
    int(0, LAYOUT_13 as i32);
    int(4, LENGTH as i32 - 8);
    int(12, width);
    int(16, height);
    // The paper, zero for one without a name; in the upper half whether the page lies on its side.
    let is_a4 = (width - A4.0).abs() < TOLERANCE && (height - A4.1).abs() < TOLERANCE;
    int(20, i32::from(is_a4) * A4_CODE + (i32::from(width > height) << 16));
    int(24, 1);
    int(34, 1);
    int(38, 1);
    int(42, 31_750);
    int(670, -width / 2);
    int(674, -height / 2);
    for at in [716, 720, 736, 740] {
        int(at, FAR);
    }
    for at in [724, 728, 732, 744] {
        int(at, 1);
    }
    int(811, 1);
    int(815, 1);
    int(819, 1);
    int(827, 1);
    // Copies go 5 mm aside, the arrow keys move by 0.2 mm.
    int(831, 50_000);
    int(835, 50_000);
    int(839, 2_000);
    int(843, 2);
    int(847, 2);
    int(851, 1);
    int(869, 2_000);
    int(873, 2_000);
    for at in [877, 881, 885, 893, 1196, 1200, 1204, 1212, 1260, 1442] {
        int(at, 1);
    }
    int(1192, 3);
    int(1236, 2);
    int(1244, 4);
    int(1248, 100);
    int(1430, 2);
    // The isometric drawing profile.
    for at in [7747, 7751, 7755] {
        int(at, 1);
    }
    for (at, angle) in [(7783, 330_000_000), (7787, 90_000_000), (7791, 210_000_000)] {
        int(at, angle);
    }
    // A 0.2 mm grid; horizontal and vertical rulers in millimetres (2).
    for at in [694, 704, 706] {
        setup.put(at, &2_u16.to_le_bytes());
    }
    const ISOMETRIC_SCALE: f64 = 0.8165;
    let numbers = [
        (678, 0.2),
        (686, 0.2),
        (696, 1.0),
        (1398, 2.54),
        (1406, 2.54),
        (1414, 2.54),
        (1422, 2.54),
        (1434, 0.51),
        (1446, 0.1),
        (1454, 0.1),
        (7739, 12.0),
        (7759, ISOMETRIC_SCALE),
        (7767, ISOMETRIC_SCALE),
        (7775, ISOMETRIC_SCALE),
    ];
    for (at, value) in numbers {
        setup.put(at, &value.to_le_bytes());
    }
    // A colour without a model, those of three kinds of guides with their names, then the colours of two kinds of guidelines.
    let mut no_color = Ink::Rgb([0; 3]).properties();
    no_color[5] = 0;
    setup.put(760, &no_color);
    setup.put(1264, &Ink::Rgb([0, 0, 255]).properties());
    setup.put(1307, &Ink::Rgb([0, 100, 0]).properties());
    for (index, color) in [[0, 0, 196], [196, 0, 32], [196, 0, 196]].into_iter().enumerate() {
        setup.put(909 + 43 * index, &Ink::Rgb(color).properties());
        setup.put(1038 + 50 * index, &utf16("CorelDefaultID_10900"));
    }
    setup.put(859, &[2, 0, 0x10, 0x27]);
    for at in [1350, 1386, 1471, 1479] {
        setup.put(at, &[1]);
    }
    setup.put(1462, &[4, 1]);
    setup.put(7795, &utf16("Isometric"));
    setup.0
}

fn preferences() -> Vec<u8> {
    ["Options - General/EmbedFontsOnSave", "1", "Options - View/SimulateOverprints", "0", "Options - View/ViewQuality", "4"]
        .into_iter()
        .flat_map(utf16z)
        .collect()
}

fn font_record(id: u16, font: Font) -> Vec<u8> {
    const LENGTH: usize = 296;
    const LONGEST_NAME: usize = 31;
    let mut record = Record::default().u16(id).u16(font.charset).u32(font.face.0).zeros(LENGTH - 8);
    let name: Vec<_> = font.name.encode_utf16().take(LONGEST_NAME).flat_map(u16::to_le_bytes).collect();
    record.put(18, &name);
    record.put(86, &font.charset.to_le_bytes());
    record.put(160, &2_u32.to_le_bytes());
    record.0
}

fn fill(id: u32, paint: Option<&Paint>) -> Vec<u8> {
    let head = Record::default().u32(id).u32(LAYOUT_13);
    let body = match paint {
        None => return head.u32(2).u16(0).zeros(8).0,
        Some(Paint::Ink { ink, overprint }) => {
            let color = Record::default()
                .bytes(&ink.properties())
                .u32(0)
                .u32(u32::from(*overprint))
                .u32(SCREEN_ANGLE)
                .u32(SCREEN_LINES)
                .0;
            Record::default().u16(1).u32(LAYOUT_13).u32(color.len() as u32).bytes(&color)
        }
        Some(Paint::Fountain(fountain)) => {
            let (colors, place) = fountain_parts(fountain);
            let colors = Record::default().u16(2).u32(LAYOUT_13).u32(colors.len() as u32).bytes(&colors);
            colors.u32(LAYOUT_17).u32(place.len() as u32).bytes(&place)
        }
    };
    let body = body.zeros(8).0;
    head.u32(body.len() as u32).bytes(&body).zeros(8).0
}

/// The colours of a gradient, then its place and how solid each colour is.
fn fountain_parts(fountain: &Fountain) -> (Vec<u8>, Vec<u8>) {
    const MODE: u32 = 3;
    const HALF_WAY: u16 = 50;
    const SOLID: u8 = 255;
    let angle = (fountain.angle() * 1e6).round() as i32;
    let head = Record::default().u8(fountain.code()).zeros(1 + 4).u32(fountain.overprint.into());
    let colors = head.u32(SCREEN_ANGLE).u32(SCREEN_LINES).u16(fountain.edge_pad());
    let colors = colors.i32(angle).zeros(4 + 4 + 2).u32(MODE).u16(HALF_WAY).u16(fountain.stops.len() as u16);
    let colors = fountain.stops.iter().fold(colors, |record, (at, ink)| record.bytes(&ink.properties()).u16(*at));
    let ((x, y), (a, b), (c, d)) = (fountain.centre, fountain.run, fountain.across);
    let place = [x, y, a, c, 0.0, b, d, 0.0].into_iter().fold(Record::default(), Record::f64).u32(1).zeros(12);
    let place = fountain.stops.iter().fold(place, |record, _| record.u8(SOLID).zeros(2).u8(HALF_WAY as u8).u8(0));
    (colors.0, place.0)
}

fn outline(id: u32, pen: Option<&Pen>) -> Vec<u8> {
    const NONE: u16 = 1;
    const SOLID: u16 = 2;
    const DASHED: u16 = 4;
    const LINE_LENGTH: usize = 130;
    let (kind, width, cap, join, ink) = match pen {
        Some(pen) => (if pen.dashes.is_empty() { SOLID } else { DASHED }, pen.width, pen.cap, pen.join, pen.ink),
        None => (NONE, 0, 0, 0, BLACK),
    };
    let color = ink.properties();
    let line = Record::default().u16(kind).u16(cap).u16(join).i32(width).u16(100).i32(0).bytes(&identity());
    let overprint = pen.is_some_and(|pen| pen.overprint);
    let line = line.bytes(&ink.record()).u32(0).u32(u32::from(overprint)).u32(SCREEN_ANGLE).u32(SCREEN_LINES).0;
    let dashes = pen.map(|pen| &pen.dashes[..]).unwrap_or_default();
    let line = dashes.iter().fold(Record(line).u16(dashes.len() as u16), |record, dash| record.u16(*dash)).0;
    let padding = LINE_LENGTH - line.len();
    let record = Record::default().u32(id).u32(3).u32(4).u32(5_000_000).u32(2).u32(color.len() as u32).bytes(&color);
    record.u32(1).u32(LINE_LENGTH as u32).bytes(&line).zeros(padding + 8).0
}

/// A matrix that changes nothing, by rows.
pub fn identity() -> Vec<u8> {
    [1.0, 0.0, 0.0, 0.0, 1.0, 0.0_f64].into_iter().flat_map(f64::to_le_bytes).collect()
}

/// The style of every text look. The entries of all tables share one run of numbers, which the styles refer to.
fn text_styles(written: &Written) -> Vec<u8> {
    let looks = &written.looks;
    let count = looks.len() as u32;
    if count == 0 {
        return Record::default().u32(0).0;
    }
    let first_fill = 1;
    let no_outline = first_fill + count;
    let first_font = no_outline + 1;
    let alignment = first_font + count;
    let spacing = alignment + 1;
    let decoration = spacing + count;
    let extra = decoration + 1;

    let mut table = Record::default().u32(count).u32(count);
    for (id, look) in (first_fill..).zip(looks) {
        table = table
            .u32(id)
            .u32(0)
            .u32(written.fill_id(&Some(Paint::Ink { ink: look.ink, overprint: look.overprint })))
            .bytes(&identity());
    }
    table = table.u32(1).u32(no_outline).u32(0).u32(written.outline_id(&None));
    table = table.u32(count);
    for (id, look) in (first_font..).zip(looks) {
        table = font_entry(table, id, look, &font_slots(looks));
    }
    table = table.u32(1).u32(alignment).u32(0).u32(0);
    table = table.u32(count);
    for (id, look) in (spacing..).zip(looks) {
        table = table.u32(id).u32(0).u32(0x3ff).i32(look.spacing.letters).u32(0).i32(look.spacing.words);
        for value in [1_000_000, 1_000_000, 0, 2_000_000, 600_000, 3_000_000, 0] {
            table = table.u32(value);
        }
    }
    table = table.u32(1).u32(decoration).u32(0);
    for (_, distance, thickness) in DECORATION_LINES {
        table = table.u32(0).i32(distance).i32(thickness);
    }
    // No tab stops, bullets, indents, hyphenation or drop caps.
    table = table.zeros(5 * 4);
    table = table.u32(1).u32(extra).u32(0).u32(0);
    for index in 0..count {
        table = table.u32(2).u32(index + 1).zeros(4 * 4);
        for entry in [first_fill + index, no_outline, first_font + index, alignment, spacing + index, decoration, extra] {
            table = table.u32(entry);
        }
    }
    table.0
}

fn font_entry(table: Record, id: u32, look: &TextLook, slots: &[(u16, Font)]) -> Record {
    let fonts = look.fonts();
    let mut table = table.u32(id).u32(0).u32(NO_CHECK).u32(NO_CHECK).u32(NO_CHECK).u32(u32::MAX);
    for font in fonts {
        let slot = slots.iter().find(|(_, known)| *known == font).map_or(0, |(id, _)| *id);
        table = table.u16(slot).u16(font.charset);
    }
    for _ in 0..3 {
        table = table.i32(look.size);
    }
    fonts.iter().fold(table, |table, font| table.u32(font.face.0))
}
