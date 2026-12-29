//! The named values in which Photoshop keeps whatever it added after its first versions.

use super::cursor::Cursor;

/// Deeper nesting than Photoshop writes; it keeps a hostile file from using up the stack.
const MAX_DEPTH: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub enum Value<'a> {
    Number(f64),
    /// With its unit: `#Prc` for percent, `#Pxl` for dots, `#Pnt` for points, `#Ang` for degrees.
    Length([u8; 4], f64),
    Is(bool),
    Text(String),
    /// One of several choices.
    Word(String),
    List(Vec<Value<'a>>),
    Object(Object<'a>),
    Bytes(&'a [u8]),
    /// Something that says nothing here: a class, or a way to a part of the document.
    Other,
}

/// Names are without the spaces that fill them up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Object<'a> {
    pub class: String,
    pub values: Vec<(String, Value<'a>)>,
}

impl<'a> Object<'a> {
    pub fn read(from: &mut Cursor<'a>) -> Option<Self> {
        object(from, 0)
    }

    pub fn get(&self, name: &str) -> Option<&Value<'a>> {
        self.values.iter().find(|(other, _)| other == name).map(|(_, value)| value)
    }

    pub fn number(&self, name: &str) -> Option<f64> {
        match self.get(name)? {
            Value::Number(number) | Value::Length(_, number) => Some(*number),
            _ => None,
        }
    }

    /// Of a percentage, from 0 to 1.
    pub fn part(&self, name: &str) -> Option<f64> {
        self.number(name).map(|percent| (percent / 100.0).clamp(0.0, 1.0))
    }

    pub fn is(&self, name: &str) -> Option<bool> {
        if let Value::Is(is) = self.get(name)? { Some(*is) } else { None }
    }

    pub fn word(&self, name: &str) -> Option<&str> {
        if let Value::Word(word) = self.get(name)? { Some(word) } else { None }
    }

    pub fn text(&self, name: &str) -> Option<&str> {
        if let Value::Text(text) = self.get(name)? { Some(text) } else { None }
    }

    pub fn object(&self, name: &str) -> Option<&Self> {
        if let Value::Object(object) = self.get(name)? { Some(object) } else { None }
    }

    pub fn list(&self, name: &str) -> &[Value<'a>] {
        if let Some(Value::List(list)) = self.get(name) { list } else { &[] }
    }

    pub fn objects(&self, name: &str) -> impl Iterator<Item = &Self> {
        self.list(name).iter().filter_map(|value| if let Value::Object(object) = value { Some(object) } else { None })
    }

    pub fn bytes(&self, name: &str) -> Option<&'a [u8]> {
        if let Value::Bytes(bytes) = self.get(name)? { Some(bytes) } else { None }
    }
}

/// A name: four letters, or any number of them with their count in front.
fn name(from: &mut Cursor) -> Option<String> {
    let length = from.count()?;
    let letters = from.take(if length == 0 { 4 } else { length })?;
    Some(letters.iter().map(|&letter| char::from(letter)).collect::<String>().trim_end().to_owned())
}

fn object<'a>(from: &mut Cursor<'a>, depth: usize) -> Option<Object<'a>> {
    from.text()?;
    let class = name(from)?;
    let count = from.count()?;
    let mut values = Vec::new();
    for _ in 0..count {
        values.push((name(from)?, value(from, depth + 1)?));
    }
    Some(Object { class, values })
}

fn value<'a>(from: &mut Cursor<'a>, depth: usize) -> Option<Value<'a>> {
    if depth > MAX_DEPTH {
        return None;
    }
    Some(match &from.array()? {
        b"Objc" | b"GlbO" => Value::Object(object(from, depth)?),
        b"VlLs" => {
            let count = from.count()?;
            let mut list = Vec::new();
            for _ in 0..count {
                list.push(value(from, depth + 1)?);
            }
            Value::List(list)
        }
        // Objects of one class, their numbers sorted by name.
        b"ObAr" => {
            from.count()?;
            Value::Object(object(from, depth)?)
        }
        b"doub" => Value::Number(from.fraction()?),
        b"UntF" => Value::Length(from.array()?, from.fraction()?),
        b"UnFl" => {
            let unit = from.array()?;
            let count = from.count()?;
            let mut list = Vec::new();
            for _ in 0..count {
                list.push(Value::Length(unit, from.fraction()?));
            }
            Value::List(list)
        }
        b"TEXT" => Value::Text(from.text()?),
        b"enum" => {
            name(from)?;
            Value::Word(name(from)?)
        }
        b"long" => Value::Number(from.whole()?.into()),
        b"comp" => Value::Number(i64::from_be_bytes(from.array()?) as f64),
        b"bool" => Value::Is(from.byte()? != 0),
        b"type" | b"GlbC" | b"Clss" => {
            class(from)?;
            Value::Other
        }
        b"alis" | b"tdta" | b"Pth " => {
            let length = from.count()?;
            Value::Bytes(from.take(length)?)
        }
        b"obj " => {
            for _ in 0..from.count()? {
                way(from)?;
            }
            Value::Other
        }
        _ => return None,
    })
}

fn class(from: &mut Cursor) -> Option<()> {
    from.text()?;
    name(from).map(drop)
}

/// A step on the way to a part of the document.
fn way(from: &mut Cursor) -> Option<()> {
    match &from.array()? {
        b"prop" => {
            class(from)?;
            name(from)?;
        }
        b"Clss" => class(from)?,
        b"Enmr" => {
            class(from)?;
            name(from)?;
            name(from)?;
        }
        b"rele" => {
            class(from)?;
            from.count()?;
        }
        b"Idnt" | b"indx" => {
            from.count()?;
        }
        b"name" => {
            class(from)?;
            from.text()?;
        }
        _ => return None,
    }
    Some(())
}
