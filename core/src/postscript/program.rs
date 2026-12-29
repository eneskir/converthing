//! Font files put together again from what a PostScript program holds of them.

use super::value::{List, Table, Value, look};
use crate::font::{Font, Table as Part};
use crate::matrix::Matrix;

/// Closes bytes in the way of the first format, with four of no use in front.
fn lock(data: &[u8], key: u16) -> Vec<u8> {
    let mut key = key;
    let close = |byte: &u8| {
        let locked = byte ^ (key >> 8) as u8;
        key = u16::from(locked).wrapping_add(key).wrapping_mul(52845).wrapping_add(22719);
        locked
    };
    [0; 4].iter().chain(data).map(close).collect()
}

fn bytes_of(name: &str) -> Vec<u8> {
    name.chars().map(|letter| u8::try_from(u32::from(letter)).unwrap_or(b'_')).collect()
}

fn plain(value: &Value) -> Option<String> {
    Some(match value {
        Value::Int(value) => value.to_string(),
        Value::Real(value) => value.to_string(),
        Value::Flag(value) => value.to_string(),
        Value::List(list) => {
            let items: Vec<_> = list.get().iter().map(plain).collect::<Option<_>>()?;
            format!("[{}]", items.join(" "))
        }
        _ => return None,
    })
}

/// A font of the first format as a file of its own, and how long its three parts are.
pub fn first(table: &Table, base: Matrix) -> Option<(Vec<u8>, [usize; 3])> {
    const FONT_KEY: u16 = 55665;
    let private = look(table, "Private")?;
    let private = private.table()?;
    let glyphs = look(table, "CharStrings")?;
    let name = look(table, "FontName").and_then(|name| name.as_name()).unwrap_or_else(|| "Font".into());
    let mut out = b"%!PS-AdobeFont-1.0: ".to_vec();
    out.extend(bytes_of(&name));
    out.extend(b"\n11 dict begin\n/FontName /");
    out.extend(bytes_of(&name));
    out.extend(b" def\n/PaintType 0 def\n/FontType 1 def\n");
    let row = |values: &[f64]| values.iter().map(f64::to_string).collect::<Vec<_>>().join(" ");
    out.extend(format!("/FontMatrix [{}] readonly def\n", row(&base.0)).as_bytes());
    let area = look(table, "FontBBox").and_then(|area| area.row()).filter(|area| area.len() == 4);
    out.extend(format!("/FontBBox {{{}}} readonly def\n", row(&area.unwrap_or(vec![0.0; 4]))).as_bytes());
    out.extend(b"/Encoding 256 array\n0 1 255 {1 index exch /.notdef put} for\n");
    for (code, name) in look(table, "Encoding").and_then(|list| list.list().map(List::get)).unwrap_or_default().iter().enumerate()
    {
        if let Some(name) = name.as_name().filter(|name| &**name != ".notdef" && !name.is_empty()) {
            out.extend(format!("dup {code} /").as_bytes());
            out.extend(bytes_of(&name));
            out.extend(b" put\n");
        }
    }
    out.extend(b"readonly def\ncurrentdict end\ncurrentfile eexec\n");
    let open = out.len();

    let mut inner = b"dup /Private 20 dict dup begin\n/RD {string currentfile exch readstring pop} executeonly def\n\
/ND {noaccess def} executeonly def\n/NP {noaccess put} executeonly def\n/MinFeature {16 16} def\n/password 5839 def\n"
        .to_vec();
    const HINTS: [&str; 13] = [
        "BlueValues",
        "OtherBlues",
        "FamilyBlues",
        "FamilyOtherBlues",
        "BlueScale",
        "BlueShift",
        "BlueFuzz",
        "StdHW",
        "StdVW",
        "StemSnapH",
        "StemSnapV",
        "ForceBold",
        "LanguageGroup",
    ];
    for name in HINTS.into_iter().chain(["lenIV"]) {
        if let Some(said) = look(private, name).as_ref().and_then(plain) {
            inner.extend(format!("/{name} {said} def\n").as_bytes());
        }
    }
    // Readers know the first four of these by their numbers.
    inner.extend(b"/OtherSubrs [{} {} {} {}] ND\n");
    let routines = look(private, "Subrs").and_then(|list| list.list().map(List::get)).unwrap_or_default();
    inner.extend(format!("/Subrs {} array\n", routines.len()).as_bytes());
    for (at, routine) in routines.iter().enumerate() {
        if let Value::Text(code) = routine {
            inner.extend(format!("dup {at} {} RD ", code.length).as_bytes());
            inner.extend(code.get());
            inner.extend(b" NP\n");
        }
    }
    let glyphs = glyphs.table()?.borrow();
    inner.extend(format!("ND\n2 index /CharStrings {} dict dup begin\n", glyphs.len()).as_bytes());
    let mut has_glyphs = false;
    for (name, code) in glyphs.iter() {
        if let (super::value::Key::Name(name), Value::Text(code)) = (name, code) {
            inner.push(b'/');
            inner.extend(bytes_of(name));
            inner.extend(format!(" {} RD ", code.length).as_bytes());
            inner.extend(code.get());
            inner.extend(b" ND\n");
            has_glyphs = true;
        }
    }
    inner.extend(b"end\nend\nreadonly put\nnoaccess put\ndup /FontName get exch definefont pop\nmark currentfile closefile\n");
    out.extend(lock(&inner, FONT_KEY));
    let locked = out.len() - open;
    let end = format!("\n{}cleartomark\n", format!("{}\n", "0".repeat(64)).repeat(8));
    out.extend(end.as_bytes());
    has_glyphs.then_some((out, [open, locked, end.len()]))
}

/// A TrueType font whose glyphs came one by one, with the two tables that hold them.
pub fn with_glyphs(data: &[u8], directory: &Value, measures: usize) -> Option<Vec<u8>> {
    let mut font = Font::read(data).ok()?.0;
    let count = usize::from(u16::from_be_bytes(font.table(b"maxp")?.get(4..6)?.try_into().ok()?));
    // In front of each glyph its own widths may stand.
    let skip = match measures {
        2 => 4,
        4 => 8,
        _ => 0,
    };
    let (mut outlines, mut places) = (Vec::new(), Vec::new());
    for glyph in 0..count {
        places.extend((outlines.len() as u32).to_be_bytes());
        let own = match directory {
            Value::Table(all) => all.borrow().get(&super::value::Key::Number(glyph as i64)).cloned(),
            Value::List(all) => all.at(glyph),
            _ => None,
        };
        if let Some(Value::Text(own)) = own {
            outlines.extend(own.get().get(skip..).unwrap_or_default());
            outlines.resize(outlines.len().next_multiple_of(4), 0);
        }
    }
    places.extend((outlines.len() as u32).to_be_bytes());
    font.tables.retain(|table| !matches!(&table.name, b"glyf" | b"loca" | b"gdir"));
    let head = font.tables.iter_mut().find(|table| table.name == *b"head")?;
    // The places are written in four bytes each.
    head.data.get_mut(50..52)?.copy_from_slice(&[0, 1]);
    font.tables.push(Part { name: *b"loca", data: places });
    font.tables.push(Part { name: *b"glyf", data: outlines });
    font.balance();
    Some(font.written())
}

/// The glyph for a number of a large TrueType font.
pub fn glyph_of(table: &Table, number: u32) -> u32 {
    let at = number as usize * 2;
    let pair = |bytes: &[u8], at: usize| Some(u32::from(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?)));
    match look(table, "CIDMap") {
        Some(Value::Text(map)) => pair(&map.get(), at).unwrap_or(0),
        Some(Value::List(maps)) => {
            let mut at = at;
            for map in maps.get() {
                let Value::Text(map) = map else { return 0 };
                if at < map.length {
                    return pair(&map.get(), at).unwrap_or(0);
                }
                at -= map.length;
            }
            0
        }
        Some(Value::Int(more)) => number.saturating_add_signed(more as i32),
        _ => number,
    }
}

/// The name in front of a font in the compact format.
pub fn compact_name(data: &[u8]) -> Option<String> {
    let at = usize::from(*data.get(2)?);
    let size = usize::from(*data.get(at + 2)?);
    let place = |index: usize| {
        let from = at + 3 + index * size;
        Some(data.get(from..from + size)?.iter().fold(0, |all, byte| all << 8 | usize::from(*byte)))
    };
    let count = usize::from(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?));
    let start = at + 2 + (count + 1) * size;
    let name = data.get(start + place(0)?..start + place(1)?)?;
    Some(name.iter().map(|byte| char::from(*byte)).collect())
}
