//! Colour spaces, pictures, patterns, gradients and pages of a PostScript program.

use std::rc::Rc;

use super::machine::{Act, Done, Halt, Machine, RANGE, TYPE, drop_some};
use super::paint::{Ink, as_matrix, wrong};
use super::value::{Key, List, Table, Value, look, set};
use crate::matrix::Matrix;
use crate::pdf::{self, Id, number, numbers, put_name};

/// A colour space in the words of the PDF.
#[derive(Clone)]
pub struct Space {
    pub words: String,
    /// How many numbers make a colour.
    pub count: usize,
    pub kind: Kind,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Device,
    /// Numbers of a list of colours.
    Listed,
    /// Inks with names, where 0 is none of it.
    Inks,
    Pattern,
}

/// Bytes for a picture: plain ones, or packed in a way that a PDF file knows.
enum Data {
    Plain(Vec<u8>),
    Packed(&'static str, String, Vec<u8>),
}

struct Picture {
    wide: usize,
    high: usize,
    bits: usize,
    decode: Vec<f64>,
    matrix: Matrix,
    is_smooth: bool,
}

const FAULT: Halt = Halt::Fault("undefined");

fn name_words(name: &str) -> String {
    let mut out = Vec::new();
    put_name(name, &mut out);
    out.into_iter().map(char::from).collect()
}

fn own(table: &Table, name: &str) -> Result<Value, Halt> {
    look(table, name).ok_or(FAULT)
}

fn row_of(table: &Table, name: &str) -> Vec<f64> {
    look(table, name).and_then(|value| value.row()).unwrap_or_default()
}

fn count_of(table: &Table, name: &str) -> Result<usize, Halt> {
    let value = own(table, name)?.number().ok_or(TYPE)?;
    if (0.0..1e9).contains(&value) { Ok(value as usize) } else { Err(RANGE) }
}

/// Samples of any size out of rows that begin at whole bytes.
struct Samples<'a> {
    data: &'a [u8],
    bits: usize,
}

impl Samples<'_> {
    fn at(&self, row: usize, index: usize) -> u16 {
        let place = index * self.bits;
        let mut value = 0;
        for bit in place..place + self.bits {
            let byte = self.data.get(row + bit / 8).copied().unwrap_or(0);
            value = value << 1 | u16::from(byte >> (7 - bit % 8) & 1);
        }
        value
    }
}

/// Puts samples of any size one after another; a row ends at a whole byte.
#[derive(Default)]
struct Packer {
    out: Vec<u8>,
    held: u32,
    count: usize,
}

impl Packer {
    fn put(&mut self, value: u16, bits: usize) {
        self.held = self.held << bits | u32::from(value);
        self.count += bits;
        while self.count >= 8 {
            self.count -= 8;
            self.out.push((self.held >> self.count) as u8);
        }
        self.held &= (1 << self.count) - 1;
    }

    fn end_row(&mut self) {
        if self.count > 0 {
            let left = 8 - self.count;
            self.put(0, left);
        }
    }
}

impl Picture {
    fn read(table: &Table) -> Result<Self, Halt> {
        Ok(Self {
            wide: count_of(table, "Width")?,
            high: count_of(table, "Height")?,
            bits: look(table, "BitsPerComponent").and_then(|value| value.index()).unwrap_or(1),
            decode: row_of(table, "Decode"),
            matrix: as_matrix(&own(table, "ImageMatrix")?)?,
            is_smooth: matches!(look(table, "Interpolate"), Some(Value::Flag(true))),
        })
    }

    fn row(&self, count: usize) -> Result<usize, Halt> {
        if !matches!(self.bits, 1 | 2 | 4 | 8 | 12 | 16) {
            return Err(RANGE);
        }
        let bits = self.wide.checked_mul(count).and_then(|samples| samples.checked_mul(self.bits)).ok_or(RANGE)?;
        Ok(bits.div_ceil(8))
    }

    fn entries(&self, bits: usize) -> String {
        let mut words = format!("/Type/XObject/Subtype/Image/Width {}/Height {}/BitsPerComponent {bits}", self.wide, self.high);
        if !self.decode.is_empty() {
            words += &format!("/Decode[{}]", numbers(&self.decode));
        }
        if self.is_smooth {
            words += "/Interpolate true";
        }
        words
    }
}

/// Plain numbers, names and lists as a PDF file has them.
fn plain_words(value: &Value) -> Option<String> {
    Some(match value {
        Value::Int(value) => value.to_string(),
        Value::Real(value) => value.to_string(),
        Value::Flag(value) => value.to_string(),
        Value::Name(name, _) => name_words(name),
        Value::List(list) if !list.runs => {
            let items: Vec<_> = list.get().iter().map(plain_words).collect::<Option<_>>()?;
            format!("[{}]", items.join(" "))
        }
        _ => return None,
    })
}

impl Machine {
    pub fn space(&mut self, value: &Value) -> Result<Rc<Space>, Halt> {
        self.space_within(value, 0)
    }

    fn space_within(&mut self, value: &Value, depth: usize) -> Result<Rc<Space>, Halt> {
        const DEEPEST: usize = 8;
        if depth > DEEPEST {
            return Err(RANGE);
        }
        let device = |words: &str, count| Rc::new(Space { words: words.to_owned(), count, kind: Kind::Device });
        let list = value.list().map(List::get).unwrap_or_default();
        let name = value.list().map_or(Some(value), |_| list.first()).and_then(Value::as_name).ok_or(TYPE)?;
        let item = |at: usize| list.get(at).ok_or(RANGE);
        match &*name {
            "DeviceGray" => return Ok(device("/DeviceGray", 1)),
            "DeviceRGB" => return Ok(device("/DeviceRGB", 3)),
            "DeviceCMYK" => return Ok(device("/DeviceCMYK", 4)),
            "CIEBasedA" | "CIEBasedABC" | "CIEBasedDEF" | "CIEBasedDEFG" => {
                self.sheet.miss("the colour profile of the drawing is left out");
                return Ok(match &*name {
                    "CIEBasedA" => device("/DeviceGray", 1),
                    "CIEBasedDEFG" => device("/DeviceCMYK", 4),
                    _ => device("/DeviceRGB", 3),
                });
            }
            "Pattern" => {
                let base = list.get(1).map(|base| self.space_within(base, depth + 1)).transpose()?;
                let words = base.as_ref().map_or("/Pattern".to_owned(), |base| format!("[/Pattern {}]", base.words));
                return Ok(Rc::new(Space { words, count: base.map_or(0, |base| base.count), kind: Kind::Pattern }));
            }
            _ => {}
        }
        // The same list of colours or the same way to mix an ink is often set again and again.
        let key = item(list.len().saturating_sub(1))?.key();
        let rest: Vec<String> = list.iter().filter_map(plain_words).collect();
        let key = (key, rest.join(" "));
        if let Some((_, space)) = self.spaces.get(&key) {
            return Ok(space.clone());
        }
        let space = match &*name {
            "Indexed" => {
                let base = self.space_within(item(1)?, depth + 1)?;
                let last = item(2)?.index().filter(|last| *last < 4096).ok_or(RANGE)?;
                let colours = match item(3)? {
                    Value::Text(text) => text.get(),
                    what => {
                        let mut colours = Vec::new();
                        for at in 0..=last {
                            self.push(Value::Int(at as i64));
                            self.run(what)?;
                            let from = self.stack.len().checked_sub(base.count).ok_or(super::machine::EMPTY)?;
                            for part in self.stack.split_off(from) {
                                colours.push((part.number().ok_or(TYPE)?.clamp(0.0, 1.0) * 255.0).round() as u8);
                            }
                        }
                        colours
                    }
                };
                let mut words = format!("[/Indexed {} {} <", base.words, last.min(255));
                colours.iter().take((last.min(255) + 1) * base.count).for_each(|byte| words += &format!("{byte:02X}"));
                Space { words: words + ">]", count: 1, kind: Kind::Listed }
            }
            "Separation" | "DeviceN" => {
                let names = match item(1)? {
                    Value::List(names) => names.get().iter().map(Value::as_name).collect::<Option<Vec<_>>>().ok_or(TYPE)?,
                    name => vec![name.as_name().ok_or(TYPE)?],
                };
                let base = self.space_within(item(2)?, depth + 1)?;
                let mix = self.mixed(item(3)?, names.len(), base.count)?;
                let said: String = names.iter().map(|name| name_words(name)).collect();
                let said = if &*name == "DeviceN" { format!("[{said}]") } else { said };
                Space { words: format!("[/{name}{said} {} {mix} 0 R]", base.words), count: names.len(), kind: Kind::Inks }
            }
            _ => return Err(FAULT),
        };
        let space = Rc::new(space);
        // The list stays with it, so that its place in memory is not given to another one.
        self.spaces.insert(key, (value.clone(), space.clone()));
        Ok(space)
    }

    /// What a part of the program makes of its numbers, looked up at places close to each other.
    fn mixed(&mut self, what: &Value, inputs: usize, outputs: usize) -> Result<Id, Halt> {
        let steps: usize = match inputs {
            1 => 256,
            2 => 17,
            3 => 9,
            4 => 5,
            5 => 4,
            6..=8 => 2,
            _ => return Err(RANGE),
        };
        let mut data = Vec::new();
        for place in 0..steps.pow(inputs as u32) {
            let mut left = place;
            for _ in 0..inputs {
                self.push(Value::Real((left % steps) as f64 / (steps - 1) as f64));
                left /= steps;
            }
            self.run(what)?;
            let from = self.stack.len().checked_sub(outputs).ok_or(super::machine::EMPTY)?;
            for part in self.stack.split_off(from) {
                let value = (part.number().ok_or(TYPE)?.clamp(0.0, 1.0) * 65535.0).round() as u16;
                data.extend(value.to_be_bytes());
            }
        }
        let entries = format!(
            "/FunctionType 0/Domain[{}]/Range[{}]/Size[{}]/BitsPerSample 16/Filter/FlateDecode",
            "0 1 ".repeat(inputs),
            "0 1 ".repeat(outputs),
            format!("{steps} ").repeat(inputs)
        );
        let packed = self.sheet.writer.pressed(&data);
        self.sheet.writer.stream(entries, &packed).map_err(wrong)
    }

    fn set_space(&mut self, value: Value) -> Done {
        let space = self.space(&value)?;
        let first = match space.kind {
            Kind::Device if space.count == 4 => vec![0.0, 0.0, 0.0, 1.0],
            Kind::Device | Kind::Listed => vec![0.0; space.count],
            Kind::Inks => vec![1.0; space.count],
            Kind::Pattern => {
                let ink = Ink { space: value, own: Some(space), ..Ink::device(&[0.0]) };
                self.set_ink(ink);
                return Ok(());
            }
        };
        self.set_colour(value, space, first)
    }

    fn set_colour(&mut self, value: Value, space: Rc<Space>, parts: Vec<f64>) -> Done {
        let ink = if space.kind == Kind::Device {
            Ink { space: value, own: Some(space), ..Ink::device(&parts) }
        } else {
            let id = self.space_object(&space)?;
            let name = self.sheet.name("ColorSpace", id);
            let said = numbers(&parts);
            Ink {
                space: value,
                pattern: None,
                fill: format!("{name} cs {said} scn\n").into(),
                line: format!("{name} CS {said} SCN\n").into(),
                own: Some(space),
                parts,
            }
        };
        self.set_ink(ink);
        Ok(())
    }

    fn space_object(&mut self, space: &Space) -> Result<Id, Halt> {
        if let Some(id) = self.space_ids.get(&space.words) {
            return Ok(*id);
        }
        let id = self.sheet.writer.object(&space.words).map_err(wrong)?;
        self.space_ids.insert(space.words.clone(), id);
        Ok(id)
    }

    fn set_parts(&mut self) -> Done {
        let value = self.state.ink.space.clone();
        let space = match &self.state.ink.own {
            Some(space) => space.clone(),
            None => self.space(&value)?,
        };
        if space.kind == Kind::Pattern {
            return self.set_pattern(Some((value, space)));
        }
        let from = self.stack.len().checked_sub(space.count).ok_or(super::machine::EMPTY)?;
        let parts = self.stack.split_off(from).iter().map(Value::number).collect::<Option<_>>().ok_or(TYPE)?;
        self.set_colour(value, space, parts)
    }

    fn set_pattern(&mut self, space: Option<(Value, Rc<Space>)>) -> Done {
        let pattern = self.pop()?;
        if let Value::Null = pattern {
            return Ok(());
        }
        let table = pattern.table().ok_or(TYPE)?.clone();
        let is_plain = look(&table, "PaintType").and_then(|kind| kind.index()) == Some(2);
        let (value, space) = match space {
            Some(space) => space,
            // The colour space that was there gives the colours.
            None => {
                let value = Value::List(List::new(vec![Value::name("Pattern"), self.state.ink.space.clone()], false));
                let is_pattern = self.state.ink.own.as_ref().is_some_and(|space| space.kind == Kind::Pattern);
                let value = if is_pattern { self.state.ink.space.clone() } else { value };
                (value.clone(), self.space(&value)?)
            }
        };
        let mut parts = Vec::new();
        if is_plain {
            let from = self.stack.len().checked_sub(space.count).ok_or(super::machine::EMPTY)?;
            parts = self.stack.split_off(from).iter().map(Value::number).collect::<Option<_>>().ok_or(TYPE)?;
        }
        if self.state.is_masked {
            return Ok(());
        }
        let id = self.pattern(&table)?;
        let name = self.sheet.name("Pattern", id);
        let (own, said) = if is_plain {
            let id = self.space_object(&space)?;
            (self.sheet.name("ColorSpace", id), numbers(&parts))
        } else {
            ("/Pattern".to_owned(), String::new())
        };
        self.set_ink(Ink {
            space: value,
            own: Some(space),
            parts,
            pattern: Some(pattern),
            fill: format!("{own} cs {said} {name} scn\n").into(),
            line: format!("{own} CS {said} {name} SCN\n").into(),
        });
        Ok(())
    }

    /// The pattern as an object of the PDF, made when it is first used.
    fn pattern(&mut self, table: &Table) -> Result<Id, Halt> {
        if let Some(Value::Int(id)) = look(table, OBJECT) {
            return Ok(id as Id);
        }
        let matrix = as_matrix(&own(table, PLACE)?)?;
        let id = if look(table, "PatternType").and_then(|kind| kind.index()) == Some(2) {
            let shading = own(table, "Shading")?;
            let shading = self.shading(shading.table().ok_or(TYPE)?)?;
            let words = format!("<</Type/Pattern/PatternType 2/Shading {shading} 0 R/Matrix[{}]>>", pdf::exact(matrix));
            self.sheet.writer.object(words).map_err(wrong)?
        } else {
            let what = own(table, "PaintProc")?;
            let is_plain = look(table, "PaintType").and_then(|kind| kind.index()) == Some(2);
            let given = Value::Table(table.clone());
            let caught = self.catch(Matrix::IDENTITY, is_plain, |machine| {
                machine.push(given);
                machine.run(&what)
            })?;
            let steps = ["XStep", "YStep"].map(|name| own(table, name).and_then(|step| step.number().ok_or(TYPE)));
            let [across, up] = steps;
            let entries = format!(
                "/Type/Pattern/PatternType 1/PaintType {}/TilingType 1/BBox[{}]/XStep {}/YStep {}/Matrix[{}]/Resources {} 0 R\
                 /Filter/FlateDecode",
                if is_plain { 2 } else { 1 },
                numbers(&row_of(table, "BBox")),
                number(across?),
                number(up?),
                pdf::exact(matrix),
                self.sheet.resources
            );
            let packed = self.sheet.writer.pressed(caught.words.as_bytes());
            self.sheet.writer.stream(entries, &packed).map_err(wrong)?
        };
        set(table, OBJECT, Value::Int(id as i64));
        Ok(id)
    }

    fn make_pattern(&mut self) -> Done {
        let (matrix, table) = (self.pop_matrix()?, self.pop_table()?);
        let made = self.table();
        made.borrow_mut().extend(table.borrow().clone());
        made.borrow_mut().remove(&Key::Name(OBJECT.into()));
        set(&made, PLACE, Value::numbers(&matrix.then(self.state.matrix).0));
        self.push(Value::Table(made));
        Ok(())
    }

    /// The words for a function, or for several side by side.
    fn function(&mut self, value: &Value, depth: usize) -> Result<String, Halt> {
        const DEEPEST: usize = 8;
        if depth > DEEPEST {
            return Err(RANGE);
        }
        let table = match value {
            Value::Table(table) => table.clone(),
            Value::List(list) if !list.runs => {
                let parts: Vec<_> = list.get().iter().map(|part| self.function(part, depth + 1)).collect::<Result<_, _>>()?;
                return Ok(format!("[{}]", parts.join(" ")));
            }
            _ => return Err(TYPE),
        };
        let mut words = String::new();
        for name in
            ["FunctionType", "Domain", "Range", "C0", "C1", "N", "Bounds", "Encode", "Decode", "Size", "BitsPerSample", "Order"]
        {
            if let Some(said) = look(&table, name).as_ref().and_then(plain_words) {
                words += &format!("/{name} {said}");
            }
        }
        if let Some(Value::List(parts)) = look(&table, "Functions") {
            let parts: Vec<_> = parts.get().iter().map(|part| self.function(part, depth + 1)).collect::<Result<_, _>>()?;
            words += &format!("/Functions[{}]", parts.join(" "));
        }
        let id = match look(&table, "DataSource") {
            Some(source) => {
                let data = self.all(&source)?;
                let packed = self.sheet.writer.pressed(&data);
                self.sheet.writer.stream(words + "/Filter/FlateDecode", &packed)
            }
            None => self.sheet.writer.object(format!("<<{words}>>")),
        };
        Ok(format!("{} 0 R", id.map_err(wrong)?))
    }

    fn all(&mut self, source: &Value) -> Result<Vec<u8>, Halt> {
        Ok(match source {
            Value::Text(text) => text.get(),
            _ => {
                self.push(source.clone());
                let file = self.source()?;
                file.borrow_mut().take(usize::MAX)
            }
        })
    }

    fn shading(&mut self, table: &Table) -> Result<Id, Halt> {
        if let Some(Value::Int(id)) = look(table, OBJECT) {
            return Ok(id as Id);
        }
        let kind = count_of(table, "ShadingType")?;
        let space = self.space(&own(table, "ColorSpace")?)?;
        let mut words = format!("/ColorSpace {}", space.words);
        for name in ["ShadingType", "Background", "BBox", "AntiAlias", "Domain", "Coords", "Extend", "Matrix", "VerticesPerRow"] {
            if let Some(said) = look(table, name).as_ref().and_then(plain_words) {
                words += &format!("/{name} {said}");
            }
        }
        let function = look(table, "Function");
        if let Some(function) = &function {
            words += &format!("/Function {}", self.function(function, 0)?);
        }
        let id = match look(table, "DataSource") {
            Some(Value::List(list)) if !list.runs => {
                let values: Vec<f64> = list.get().iter().map(Value::number).collect::<Option<_>>().ok_or(TYPE)?;
                let (more, data) = meshed(kind, &values, if function.is_some() { 1 } else { space.count }).ok_or(RANGE)?;
                let packed = self.sheet.writer.pressed(&data);
                self.sheet.writer.stream(words + &more + "/Filter/FlateDecode", &packed)
            }
            Some(source) => {
                for name in ["BitsPerCoordinate", "BitsPerComponent", "BitsPerFlag", "Decode"] {
                    if let Some(said) = look(table, name).as_ref().and_then(plain_words) {
                        words += &format!("/{name} {said}");
                    }
                }
                let data = self.all(&source)?;
                let packed = self.sheet.writer.pressed(&data);
                self.sheet.writer.stream(words + "/Filter/FlateDecode", &packed)
            }
            None => self.sheet.writer.object(format!("<<{words}>>")),
        };
        let id = id.map_err(wrong)?;
        set(table, OBJECT, Value::Int(id as i64));
        Ok(id)
    }

    fn shade(&mut self) -> Done {
        let table = self.pop_table()?;
        let id = self.shading(&table)?;
        let name = self.sheet.name("Shading", id);
        self.sheet.settle(&self.state);
        self.sheet.put(&format!("q\n{} cm\n{name} sh\nQ\n", pdf::exact(self.state.matrix)));
        Ok(())
    }

    /// So many bytes for a picture, and no more, as the program goes on behind them.
    fn data(&mut self, source: &Value, need: usize) -> Result<Data, Halt> {
        match source {
            Value::File(file, _) => {
                if let Some((name, more, bytes)) = file.borrow_mut().kept() {
                    return Ok(Data::Packed(name, more, bytes));
                }
                Ok(Data::Plain(file.borrow_mut().take(need)))
            }
            Value::Text(text) => {
                let bytes = text.get();
                if bytes.is_empty() {
                    return Err(RANGE);
                }
                self.need(need)?;
                Ok(Data::Plain(bytes.into_iter().cycle().take(need).collect()))
            }
            _ => {
                let mut data = Vec::new();
                while data.len() < need {
                    self.run(source)?;
                    let piece = self.pop_text()?.get();
                    if piece.is_empty() {
                        break;
                    }
                    data.extend(piece);
                }
                data.truncate(need);
                Ok(Data::Plain(data))
            }
        }
    }

    fn put_picture(&mut self, picture: &Picture, data: Data, count: usize, more: &str) -> Result<Id, Halt> {
        let (mut bits, mut entries) = (picture.bits, String::new());
        let bytes = match data {
            Data::Packed(name, settings, bytes) => {
                entries += &format!("/Filter/{name}/DecodeParms<<{settings}>>");
                bytes
            }
            Data::Plain(mut bytes) => {
                let row = picture.row(count)?;
                // What is missing stays white in most programs; here the picture just ends.
                bytes.resize(row * picture.high, 0);
                if bits == 12 {
                    let samples = Samples { data: &bytes, bits };
                    let mut out = Vec::new();
                    for line in 0..picture.high {
                        for index in 0..picture.wide * count {
                            let value = samples.at(line * row, index);
                            out.extend((value << 4 | value >> 8).to_be_bytes());
                        }
                    }
                    (bytes, bits) = (out, 16);
                }
                entries += "/Filter/FlateDecode";
                self.sheet.writer.pressed(&bytes)
            }
        };
        self.sheet.writer.stream(picture.entries(bits) + more + &entries, &bytes).map_err(wrong)
    }

    fn place(&mut self, picture: &Picture, id: Id) -> Done {
        let inverse = picture.matrix.inverse().ok_or(Halt::Fault("undefinedresult"))?;
        let (wide, high) = (picture.wide as f64, picture.high as f64);
        let place = Matrix([wide, 0.0, 0.0, -high, 0.0, high]).then(inverse).then(self.state.matrix);
        let name = self.sheet.name("XObject", id);
        self.sheet.put(&format!("q\n{} cm\n{name} Do\nQ\n", pdf::exact(place)));
        Ok(())
    }

    fn stencil(&mut self, picture: &Picture, source: &Value) -> Done {
        let need = picture.row(1)?.checked_mul(picture.high).ok_or(RANGE)?;
        self.need(need / 8)?;
        let data = self.data(source, need)?;
        if need == 0 {
            return Ok(());
        }
        let id = self.put_picture(picture, data, 1, "/ImageMask true")?;
        self.sheet.settle(&self.state);
        self.sheet.use_fill(&self.state);
        self.place(picture, id)
    }

    /// A picture whose colours come from one source, or from one for each part of the colour.
    fn picture(&mut self, picture: &Picture, sources: &[Value], space: &Space, more: &str) -> Done {
        let need = picture.row(space.count)?.checked_mul(picture.high).ok_or(RANGE)?;
        self.need(need / 8)?;
        let data = if let [source] = sources {
            self.data(source, need)?
        } else {
            let row = picture.row(1)?;
            let mut planes = Vec::new();
            for source in sources {
                let Data::Plain(plane) = self.data(source, row * picture.high)? else { return Err(TYPE) };
                planes.push(plane);
            }
            let planes: Vec<_> = planes.iter().map(|data| Samples { data, bits: picture.bits }).collect();
            let mut packer = Packer::default();
            for line in 0..picture.high {
                for index in 0..picture.wide {
                    planes.iter().for_each(|plane| packer.put(plane.at(line * row, index), picture.bits));
                }
                packer.end_row();
            }
            Data::Plain(packer.out)
        };
        if need == 0 || self.state.is_masked {
            return Ok(());
        }
        let more = format!("/ColorSpace {}{more}", space.words);
        let id = self.put_picture(picture, data, space.count, &more)?;
        self.sheet.settle(&self.state);
        self.place(picture, id)
    }

    fn sources(table: &Table) -> Result<Vec<Value>, Halt> {
        let source = own(table, "DataSource")?;
        let is_many = matches!(look(table, "MultipleDataSources"), Some(Value::Flag(true)));
        Ok(if is_many { source.list().ok_or(TYPE)?.get() } else { vec![source] })
    }

    fn image(&mut self) -> Done {
        if let Some(Value::Table(_)) = self.stack.last() {
            let table = self.pop_table()?;
            let kind = look(&table, "ImageType").and_then(|kind| kind.index()).unwrap_or(1);
            if kind == 3 {
                return self.masked(&table);
            }
            let picture = Picture::read(&table)?;
            let space = self.current_space()?;
            let mut more = String::new();
            if kind == 4 {
                let given = own(&table, "MaskColor")?;
                let given = given.number().map(|one| vec![one]).or(given.row()).ok_or(TYPE)?;
                let pairs: Vec<f64> =
                    if given.len() == space.count { given.iter().flat_map(|one| [*one, *one]).collect() } else { given };
                more = format!("/Mask[{}]", numbers(&pairs));
            }
            return self.picture(&picture, &Self::sources(&table)?, &space, &more);
        }
        let source = self.pop()?;
        let matrix = self.pop_matrix()?;
        let (bits, high, wide) = (self.pop_index()?, self.pop_index()?, self.pop_index()?);
        let picture = Picture { wide, high, bits, decode: Vec::new(), matrix, is_smooth: false };
        let space = self.space(&Value::name("DeviceGray"))?;
        self.picture(&picture, &[source], &space, "")
    }

    fn current_space(&mut self) -> Result<Rc<Space>, Halt> {
        match &self.state.ink.own {
            Some(space) => Ok(space.clone()),
            None => {
                let value = self.state.ink.space.clone();
                self.space(&value)
            }
        }
    }

    fn image_mask(&mut self) -> Done {
        if let Some(Value::Table(_)) = self.stack.last() {
            let table = self.pop_table()?;
            let picture = Picture { bits: 1, ..Picture::read(&table)? };
            let source = own(&table, "DataSource")?;
            return self.stencil(&picture, &source);
        }
        let source = self.pop()?;
        let matrix = self.pop_matrix()?;
        let (is_turned, high, wide) = (self.pop_flag()?, self.pop_index()?, self.pop_index()?);
        let decode = if is_turned { vec![1.0, 0.0] } else { Vec::new() };
        self.stencil(&Picture { wide, high, bits: 1, decode, matrix, is_smooth: false }, &source)
    }

    fn colour_image(&mut self) -> Done {
        let count = self.pop_index()?;
        let is_many = self.pop_flag()?;
        let space = match count {
            1 => "DeviceGray",
            3 => "DeviceRGB",
            4 => "DeviceCMYK",
            _ => return Err(RANGE),
        };
        let from = self.stack.len().checked_sub(if is_many { count } else { 1 }).ok_or(super::machine::EMPTY)?;
        let sources = self.stack.split_off(from);
        let matrix = self.pop_matrix()?;
        let (bits, high, wide) = (self.pop_index()?, self.pop_index()?, self.pop_index()?);
        let space = self.space(&Value::name(space))?;
        self.picture(&Picture { wide, high, bits, decode: Vec::new(), matrix, is_smooth: false }, &sources, &space, "")
    }

    /// A picture that brings its own mask, in the same data or beside it.
    fn masked(&mut self, table: &Table) -> Done {
        let (inner, mask) = (own(table, "DataDict")?, own(table, "MaskDict")?);
        let (inner, mask) = (inner.table().ok_or(TYPE)?.clone(), mask.table().ok_or(TYPE)?.clone());
        let (picture, mut stencil) = (Picture::read(&inner)?, Picture::read(&mask)?);
        let space = self.current_space()?;
        let row = picture.row(space.count)?;
        let need = row.checked_mul(picture.high).ok_or(RANGE)?;
        self.need(need / 8)?;
        let sources = Self::sources(&inner)?;
        let (data, holes) = match look(table, "InterleaveType").and_then(|kind| kind.index()).unwrap_or(3) {
            1 => {
                let row = picture.row(space.count + 1)?;
                let Data::Plain(all) = self.data(&sources[0], row.checked_mul(picture.high).ok_or(RANGE)?)? else {
                    return Err(TYPE);
                };
                let all = Samples { data: &all, bits: picture.bits };
                let (mut colours, mut holes) = (Packer::default(), Packer::default());
                for line in 0..picture.high {
                    for index in 0..picture.wide * (space.count + 1) {
                        let value = all.at(line * row, index);
                        if index % (space.count + 1) == 0 {
                            holes.put(u16::from(value != 0), 1);
                        } else {
                            colours.put(value, picture.bits);
                        }
                    }
                    colours.end_row();
                    holes.end_row();
                }
                (stencil.wide, stencil.high) = (picture.wide, picture.high);
                (Data::Plain(colours.out), Data::Plain(holes.out))
            }
            2 => {
                // Rows of the mask stand before the rows of the picture that they belong to.
                let thin = Picture { bits: 1, ..Picture::read(&mask)? }.row(1)?;
                let parts = stencil.high.min(picture.high).max(1);
                let (masks, rows) = (stencil.high / parts, picture.high / parts);
                let (mut colours, mut holes) = (Vec::new(), Vec::new());
                let size = (masks * thin + rows * row).checked_mul(parts).ok_or(RANGE)?;
                let Data::Plain(all) = self.data(&sources[0], size)? else { return Err(TYPE) };
                for part in all.chunks((masks * thin + rows * row).max(1)) {
                    let (one, other) = part.split_at((masks * thin).min(part.len()));
                    holes.extend(one);
                    colours.extend(other);
                }
                (Data::Plain(colours), Data::Plain(holes))
            }
            _ => {
                let data = self.data(&sources[0], need)?;
                let source = own(&mask, "DataSource")?;
                let thin = Picture { bits: 1, ..Picture::read(&mask)? }.row(1)?;
                (data, self.data(&source, thin * stencil.high)?)
            }
        };
        stencil.bits = 1;
        if need == 0 || self.state.is_masked {
            return Ok(());
        }
        let holes = self.put_picture(&stencil, holes, 1, "/ImageMask true")?;
        let more = format!("/ColorSpace {}/Mask {holes} 0 R", space.words);
        let id = self.put_picture(&picture, data, space.count, &more)?;
        self.sheet.settle(&self.state);
        self.place(&picture, id)
    }

    fn show_page(&mut self) -> Done {
        if self.is_inside() {
            return Ok(());
        }
        self.sheet.end_page()?;
        self.state = self.state.renewed();
        Ok(())
    }

    fn set_size(&mut self, wide: f64, high: f64) {
        const MOST: f64 = 1e6;
        let is_right = [wide, high].iter().all(|side| (1.0..MOST).contains(side));
        if is_right && !self.sheet.is_fixed && !self.sheet.has_drawn() {
            self.sheet.area = [0.0, 0.0, wide, high];
        }
    }

    fn form(&mut self) -> Done {
        let table = self.pop_table()?;
        let what = own(&table, "PaintProc")?;
        let matrix = as_matrix(&own(&table, "Matrix")?)?;
        let area: Option<[f64; 4]> = row_of(&table, "BBox").try_into().ok();
        let depth = self.states.len();
        self.states.push((self.state.clone(), false));
        self.state.matrix = matrix.then(self.state.matrix);
        if let Some(area) = area {
            let matrix = self.state.matrix;
            self.state.clip_to(matrix, area);
        }
        self.push(Value::Table(table));
        let done = self.run(&what);
        self.states.truncate(depth + 1);
        self.restore_state();
        done
    }

    /// Curves for a printer change what one sees only if they are more than a straight line.
    fn tone(&mut self, count: usize) -> Done {
        for _ in 0..count {
            let what = self.pop()?;
            for value in [0.0, 0.5, 1.0] {
                self.push(Value::Real(value));
                self.run(&what)?;
                const SEEN: f64 = 0.05;
                if (self.pop_number()? - value).abs() > SEEN {
                    self.sheet.miss("a tone curve for the printer is left out");
                    break;
                }
            }
        }
        Ok(())
    }
}

/// Where a pattern stands on the page, and the object that was made of it. No program has such names.
const PLACE: &str = "\0place";
const OBJECT: &str = "\0object";

/// The numbers of a net of colours, packed as a PDF file wants them.
fn meshed(kind: usize, values: &[f64], count: usize) -> Option<(String, Vec<u8>)> {
    enum Part {
        Flag(u8),
        At(usize, f64),
    }
    let mut parts = Vec::new();
    let mut values = values.iter().copied().peekable();
    while values.peek().is_some() {
        let flag = if kind == 5 { None } else { Some(values.next()? as u8) };
        let is_first = flag.is_none_or(|flag| flag == 0);
        let (points, colours) = match kind {
            4 | 5 => (1, 1),
            6 => {
                if is_first {
                    (12, 4)
                } else {
                    (8, 2)
                }
            }
            7 => {
                if is_first {
                    (16, 4)
                } else {
                    (12, 2)
                }
            }
            _ => return None,
        };
        parts.extend(flag.map(Part::Flag));
        for at in 0..points * 2 {
            parts.push(Part::At(at % 2, values.next()?));
        }
        for at in 0..colours * count {
            parts.push(Part::At(2 + at % count, values.next()?));
        }
    }
    let mut ranges = vec![(f64::INFINITY, f64::NEG_INFINITY); 2 + count];
    for part in &parts {
        if let Part::At(at, value) = part {
            ranges[*at] = (ranges[*at].0.min(*value), ranges[*at].1.max(*value));
        }
    }
    for (least, most) in &mut ranges {
        if *most <= *least {
            *most = *least + 1.0;
        }
    }
    let mut data = Vec::new();
    for part in parts {
        match part {
            Part::Flag(flag) => data.push(flag),
            Part::At(at, value) => {
                let share = (value - ranges[at].0) / (ranges[at].1 - ranges[at].0);
                if at < 2 {
                    data.extend(((share * f64::from(u32::MAX)).round() as u32).to_be_bytes());
                } else {
                    data.extend(((share * 65535.0).round() as u16).to_be_bytes());
                }
            }
        }
    }
    let ranges: Vec<f64> = ranges.into_iter().flat_map(|(least, most)| [least, most]).collect();
    let flags = if kind == 5 { "" } else { "/BitsPerFlag 8" };
    let words = format!("/BitsPerCoordinate 32/BitsPerComponent 16{flags}/Decode[{}]", numbers(&ranges));
    Some((words, data))
}

fn nothing(machine: &mut Machine, count: usize) -> Done {
    for _ in 0..count {
        machine.push(Value::List(List::new(Vec::new(), true)));
    }
    Ok(())
}

pub const WORDS: &[(&str, Act)] = &[
    ("setcolorspace", |m| {
        let value = m.pop()?;
        m.set_space(value)
    }),
    ("currentcolorspace", |m| {
        let value = m.state.ink.space.clone();
        let value = if value.list().is_some() { value } else { Value::List(List::new(vec![value], false)) };
        m.push(value);
        Ok(())
    }),
    ("setcolor", Machine::set_parts),
    ("currentcolor", |m| {
        let (parts, pattern) = (m.state.ink.parts.clone(), m.state.ink.pattern.clone());
        m.stack.extend(parts.into_iter().map(Value::Real));
        m.stack.extend(pattern);
        Ok(())
    }),
    ("setpattern", |m| m.set_pattern(None)),
    ("makepattern", Machine::make_pattern),
    ("shfill", Machine::shade),
    ("image", Machine::image),
    ("imagemask", Machine::image_mask),
    ("colorimage", Machine::colour_image),
    ("execform", Machine::form),
    ("showpage", Machine::show_page),
    ("copypage", |_| Ok(())),
    ("erasepage", |_| Ok(())),
    ("nulldevice", |_| Ok(())),
    ("setpagedevice", |m| {
        let table = m.pop_table()?;
        if let [wide, high] = row_of(&table, "PageSize")[..] {
            m.set_size(wide, high);
        }
        Ok(())
    }),
    ("currentpagedevice", |m| {
        let table = m.table();
        let [left, bottom, right, top] = m.sheet.area;
        set(&table, "PageSize", Value::numbers(&[right - left, top - bottom]));
        set(&table, "HWResolution", Value::numbers(&[600.0, 600.0]));
        m.push(Value::Table(table));
        Ok(())
    }),
    ("letter", |m| {
        m.set_size(612.0, 792.0);
        Ok(())
    }),
    ("legal", |m| {
        m.set_size(612.0, 1008.0);
        Ok(())
    }),
    ("a3", |m| {
        m.set_size(842.0, 1191.0);
        Ok(())
    }),
    ("a4", |m| {
        m.set_size(595.0, 842.0);
        Ok(())
    }),
    ("a5", |m| {
        m.set_size(420.0, 595.0);
        Ok(())
    }),
    ("pdfmark", |m| m.take_to_mark().map(|_| ())),
    ("setflat", |m| drop_some(m, 1)),
    ("setsmoothness", |m| drop_some(m, 1)),
    ("setstrokeadjust", |m| drop_some(m, 1)),
    ("setscreen", |m| drop_some(m, 3)),
    ("setcolorscreen", |m| drop_some(m, 12)),
    ("sethalftone", |m| drop_some(m, 1)),
    ("settransfer", |m| m.tone(1)),
    ("setcolortransfer", |m| m.tone(4)),
    ("setblackgeneration", |m| drop_some(m, 1)),
    ("setundercolorremoval", |m| drop_some(m, 1)),
    ("setcolorrendering", |m| drop_some(m, 1)),
    ("setcachelimit", |m| drop_some(m, 1)),
    ("setcacheparams", |m| m.take_to_mark().map(|_| ())),
    ("currentcacheparams", |m| {
        m.stack.extend([Value::Mark, Value::Int(1000), Value::Int(1000)]);
        Ok(())
    }),
    ("currentflat", |m| {
        m.push(Value::Int(1));
        Ok(())
    }),
    ("currentsmoothness", |m| {
        m.push(Value::Real(0.02));
        Ok(())
    }),
    ("currentstrokeadjust", |m| {
        m.push(Value::Flag(true));
        Ok(())
    }),
    ("currentscreen", |m| {
        m.stack.extend([Value::Int(60), Value::Int(45)]);
        nothing(m, 1)
    }),
    ("currentcolorscreen", |m| {
        for _ in 0..4 {
            m.stack.extend([Value::Int(60), Value::Int(45)]);
            nothing(m, 1)?;
        }
        Ok(())
    }),
    ("currenthalftone", |m| {
        let table = m.table();
        set(&table, "HalftoneType", Value::Int(1));
        set(&table, "Frequency", Value::Int(60));
        set(&table, "Angle", Value::Int(45));
        set(&table, "SpotFunction", Value::List(List::new(Vec::new(), true)));
        m.push(Value::Table(table));
        Ok(())
    }),
    ("currenttransfer", |m| nothing(m, 1)),
    ("currentcolortransfer", |m| nothing(m, 4)),
    ("currentblackgeneration", |m| nothing(m, 1)),
    ("currentundercolorremoval", |m| nothing(m, 1)),
    ("currentcolorrendering", |m| {
        let table = m.table();
        set(&table, "ColorRenderingType", Value::Int(1));
        m.push(Value::Table(table));
        Ok(())
    }),
];
