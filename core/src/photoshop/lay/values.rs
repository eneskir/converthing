//! Writes the named values in which Photoshop keeps shapes, colours and text.

use crate::raster::Space;
use crate::vector::Color;

pub enum Value {
    Is(bool),
    Whole(i32),
    Number(f64),
    /// With its unit: `#Prc` for percent, `#Pnt` for points, `#Ang` for degrees.
    Length(&'static [u8; 4], f64),
    Text(String),
    /// One of several choices: of which, and the choice.
    Word(&'static str, &'static str),
    List(Vec<Self>),
    Object(Object),
    Bytes(Vec<u8>),
}

/// Names of four letters are short ones, filled up with spaces.
pub struct Object {
    class: &'static str,
    values: Vec<(&'static str, Value)>,
}

/// The only name of four letters that is not a short one.
const WHOLE: &str = "warp";

fn put_name(name: &str, out: &mut Vec<u8>) {
    let is_short = name.len() == 4 && name != WHOLE;
    out.extend(if is_short { 0 } else { name.len() as u32 }.to_be_bytes());
    out.extend(name.as_bytes());
}

fn put_text(text: &str, out: &mut Vec<u8>) {
    let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
    out.extend((units.len() as u32).to_be_bytes());
    out.extend(units.into_iter().flat_map(u16::to_be_bytes));
}

impl Object {
    pub fn new(class: &'static str, values: Vec<(&'static str, Value)>) -> Self {
        Self { class, values }
    }

    fn put(&self, out: &mut Vec<u8>) {
        put_text("", out);
        put_name(self.class, out);
        out.extend((self.values.len() as u32).to_be_bytes());
        for (name, value) in &self.values {
            put_name(name, out);
            value.put(out);
        }
    }

    /// With the version in front that every tag has.
    pub fn whole(&self) -> Vec<u8> {
        const VERSION: u32 = 16;
        let mut out = VERSION.to_be_bytes().to_vec();
        self.put(&mut out);
        out
    }
}

impl Value {
    fn put(&self, out: &mut Vec<u8>) {
        match self {
            Self::Is(is) => {
                out.extend(b"bool");
                out.push(u8::from(*is));
            }
            Self::Whole(number) => {
                out.extend(b"long");
                out.extend(number.to_be_bytes());
            }
            Self::Number(number) => {
                out.extend(b"doub");
                out.extend(number.to_be_bytes());
            }
            Self::Length(unit, number) => {
                out.extend(b"UntF");
                out.extend(*unit);
                out.extend(number.to_be_bytes());
            }
            Self::Text(text) => {
                out.extend(b"TEXT");
                put_text(text, out);
            }
            Self::Word(kind, word) => {
                out.extend(b"enum");
                put_name(kind, out);
                put_name(word, out);
            }
            Self::List(list) => {
                out.extend(b"VlLs");
                out.extend((list.len() as u32).to_be_bytes());
                list.iter().for_each(|value| value.put(out));
            }
            Self::Object(object) => {
                out.extend(b"Objc");
                object.put(out);
            }
            Self::Bytes(bytes) => {
                out.extend(b"tdta");
                out.extend((bytes.len() as u32).to_be_bytes());
                out.extend(bytes);
            }
        }
    }
}

/// The parts of a colour in the terms of the document, from 0 to 1.
pub fn parts(color: Color, space: Space) -> Vec<f64> {
    let count = if space == Space::Cmyk { 4 } else { 3 };
    space.parts(color)[..count].iter().map(|part| f64::from(*part).clamp(0.0, 1.0)).collect()
}

/// Ink in percent, or light up to 255.
pub fn color(color: Color, space: Space) -> Object {
    let (class, names, all): (_, &[&'static str], _) = match space {
        Space::Cmyk => ("CMYC", &["Cyn ", "Mgnt", "Ylw ", "Blck"], 100.0),
        Space::Rgb => ("RGBC", &["Rd  ", "Grn ", "Bl  "], 255.0),
    };
    let parts = parts(color, space);
    Object::new(class, names.iter().zip(parts).map(|(name, part)| (*name, Value::Number(part * all))).collect())
}

/// What fills a layer with one colour.
pub fn flat(paint: Color, space: Space) -> Object {
    Object::new("null", vec![("Clr ", Value::Object(color(paint, space)))])
}
