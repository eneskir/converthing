//! Writes PDF files, one object after another.

use std::io::{self, Write};

use flate2::Compression;
use flate2::write::ZlibEncoder;

use crate::deflate;
use crate::pdf::cipher::Guard;
use crate::pdf::object::Object;

/// The number of an object.
pub type Id = usize;

#[derive(Clone, Copy, Default)]
enum Place {
    /// Has a number and is not written yet.
    #[default]
    Nowhere,
    At(u64),
    /// In a pack of objects.
    Packed {
        pack: Id,
        index: usize,
    },
}

pub struct Writer<W> {
    out: W,
    length: u64,
    places: Vec<Place>,
    /// Small objects that wait to be packed together.
    waiting: Vec<(Id, Vec<u8>)>,
    packed: fn(&[u8]) -> Vec<u8>,
    /// Encrypts what is written from then on.
    pub guard: Option<Guard>,
}

/// The second line tells other programs that the file is not plain text.
const HEAD: &[u8] = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n";

impl<W: Write> Writer<W> {
    pub fn new(out: W) -> io::Result<Self> {
        Self::with(out, deflated)
    }

    /// For a file that is soon read again or only measured: a little larger, and much faster.
    pub fn hasty(out: W) -> io::Result<Self> {
        Self::with(out, hastily)
    }

    fn with(out: W, packed: fn(&[u8]) -> Vec<u8>) -> io::Result<Self> {
        let mut writer = Self { out, length: 0, places: Vec::new(), waiting: Vec::new(), packed, guard: None };
        writer.put(HEAD)?;
        Ok(writer)
    }

    /// Packs in the way that the file was begun with.
    pub fn pressed(&self, bytes: &[u8]) -> Vec<u8> {
        (self.packed)(bytes)
    }

    /// Whether no object has been written yet.
    pub fn is_empty(&self) -> bool {
        self.length == HEAD.len() as u64 && self.waiting.is_empty()
    }

    fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.length += bytes.len() as u64;
        self.out.write_all(bytes)
    }

    /// A number for an object that others name before it is written.
    pub fn reserve(&mut self) -> Id {
        self.places.push(Place::Nowhere);
        self.places.len()
    }

    pub fn fill(&mut self, id: Id, body: impl AsRef<[u8]>) -> io::Result<()> {
        /// More would make readers unpack much for a single object.
        const MOST: usize = 200;
        self.waiting.push((id, body.as_ref().to_vec()));
        if self.waiting.len() < MOST { Ok(()) } else { self.pack() }
    }

    pub fn object(&mut self, body: impl AsRef<[u8]>) -> io::Result<Id> {
        let id = self.reserve();
        self.fill(id, body)?;
        Ok(id)
    }

    /// `entries` stand in front of the data, without its length.
    pub fn stream(&mut self, entries: impl AsRef<[u8]>, data: &[u8]) -> io::Result<Id> {
        let id = self.reserve();
        self.fill_stream(id, entries, data)?;
        Ok(id)
    }

    pub fn packed(&self, data: &[u8]) -> Vec<u8> {
        (self.packed)(data)
    }

    pub fn fill_stream(&mut self, id: Id, entries: impl AsRef<[u8]>, data: &[u8]) -> io::Result<()> {
        match self.guard.as_ref().map(|guard| guard.close(entries.as_ref(), data, id as u32)) {
            Some((entries, data)) => self.put_stream(id, &entries, &data),
            None => self.put_stream(id, entries.as_ref(), data),
        }
    }

    fn put_stream(&mut self, id: Id, entries: &[u8], data: &[u8]) -> io::Result<()> {
        self.places[id - 1] = Place::At(self.length);
        self.put(format!("{id} 0 obj\n<<").as_bytes())?;
        self.put(entries)?;
        self.put(format!("/Length {}>>\nstream\n", data.len()).as_bytes())?;
        self.put(data)?;
        self.put(b"\nendstream\nendobj\n")
    }

    fn pack(&mut self) -> io::Result<()> {
        let objects = std::mem::take(&mut self.waiting);
        if objects.is_empty() {
            return Ok(());
        }
        let pack = self.reserve();
        let (mut head, mut bodies) = (String::new(), Vec::new());
        for (index, (id, body)) in objects.iter().enumerate() {
            self.places[id - 1] = Place::Packed { pack, index };
            head += &format!("{id} {} ", bodies.len());
            bodies.extend(body);
            bodies.push(b'\n');
        }
        let entries = format!("/Type/ObjStm/N {}/First {}/Filter/FlateDecode", objects.len(), head.len());
        self.fill_stream(pack, entries, &(self.packed)(&[head.as_bytes(), &bodies].concat()))
    }

    /// The index at the end, by which readers find everything.
    pub fn finish(self, catalog: Id, info: Option<Id>) -> io::Result<()> {
        self.closed(catalog, info).map(drop)
    }

    /// The same, and gives back what was written to.
    pub fn closed(mut self, catalog: Id, info: Option<Id>) -> io::Result<W> {
        self.pack()?;
        let guard = self.guard.take();
        let mut protection = String::new();
        if let Some(guard) = &guard {
            // Programs read it before they can open anything else.
            let id = self.reserve();
            self.places[id - 1] = Place::At(self.length);
            self.put(&[format!("{id} 0 obj\n").as_bytes(), &guard.told(), b"\nendobj\n"].concat())?;
            protection = format!("/Encrypt {id} 0 R");
        }
        let begin = self.length;
        let index = self.reserve();
        self.places[index - 1] = Place::At(begin);
        // Number 0 is never an object.
        let mut rows = vec![0; 1 + 5 + 2];
        for place in &self.places {
            let (kind, first, second) = match *place {
                Place::Nowhere => (0, 0, 0),
                Place::At(at) => (1, at, 0),
                Place::Packed { pack, index } => (2, pack as u64, index as u16),
            };
            rows.push(kind);
            rows.extend(&first.to_be_bytes()[3..]);
            rows.extend(second.to_be_bytes());
        }
        let rows = (self.packed)(&rows);
        let info = info.map_or(String::new(), |info| format!("/Info {info} 0 R"));
        // Programs tell files apart by it.
        let name = format!("{:016X}{:016X}", hash(&rows), self.length);
        let size = self.places.len() + 1;
        let first = guard.map_or_else(|| name.clone(), |guard| guard.id().iter().map(|byte| format!("{byte:02X}")).collect());
        let ids = format!("{protection}/ID[<{first}><{name}>]");
        let told = format!("/Type/XRef/Size {size}/W[1 5 2]/Root {catalog} 0 R{info}{ids}/Filter/FlateDecode");
        self.put_stream(index, told.as_bytes(), &rows)?;
        self.put(format!("startxref\n{begin}\n%%EOF\n").as_bytes())?;
        self.out.flush()?;
        Ok(self.out)
    }
}

/// Never larger than what `hastily` makes of it.
pub fn deflated(bytes: &[u8]) -> Vec<u8> {
    let (own, other) = (deflate::zlib(bytes), hastily(bytes));
    if own.len() <= other.len() { own } else { other }
}

fn hastily(bytes: &[u8]) -> Vec<u8> {
    let mut packer = ZlibEncoder::new(Vec::new(), Compression::default());
    packer.write_all(bytes).and_then(|()| packer.finish()).expect("memory takes every byte")
}

pub fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01B3))
}

/// Names that are not text keep their bytes; see `object::readable`.
pub fn put_name(name: &str, out: &mut Vec<u8>) {
    out.push(b'/');
    for letter in name.chars() {
        let mut bytes = [0; 4];
        let bytes = match super::object::lone_byte(letter) {
            Some(byte) => {
                bytes[0] = byte;
                &bytes[..1]
            }
            None => letter.encode_utf8(&mut bytes).as_bytes(),
        };
        for &byte in bytes {
            if byte.is_ascii_graphic() && !b"()<>[]{}/%#".contains(&byte) {
                out.push(byte);
            } else {
                out.extend(format!("#{byte:02X}").as_bytes());
            }
        }
    }
}

pub fn put_string(bytes: &[u8], out: &mut Vec<u8>) {
    out.push(b'(');
    for &byte in bytes {
        match byte {
            b'(' | b')' | b'\\' => out.extend([b'\\', byte]),
            // As it is, it would be read as the end of a line.
            b'\r' => out.extend(b"\\r"),
            _ => out.push(byte),
        }
    }
    out.push(b')');
}

/// An object as it is. One that has to stand for itself, a stream, becomes none.
pub fn put_object(object: &Object, out: &mut Vec<u8>) {
    match object {
        Object::Null | Object::Stream(_) => out.extend(b" null"),
        Object::Bool(value) => out.extend(if *value { &b" true"[..] } else { b" false" }),
        Object::Number(value) => {
            out.push(b' ');
            put_number(*value, out);
        }
        Object::Name(name) => put_name(name, out),
        Object::String(bytes) => put_string(bytes, out),
        Object::Array(items) => {
            out.push(b'[');
            items.iter().for_each(|item| put_object(item, out));
            out.push(b']');
        }
        Object::Dict(dict) => {
            out.extend(b"<<");
            for (key, value) in dict.iter() {
                put_name(key, out);
                put_object(value, out);
            }
            out.extend(b">>");
        }
        Object::Reference(number) => put_reference(*number as usize, out),
    }
}

pub fn put_reference(id: Id, out: &mut Vec<u8>) {
    out.extend(format!(" {id} 0 R").as_bytes());
}

pub fn put_number(number: f64, out: &mut Vec<u8>) {
    /// Finer than any program reads.
    const FINE: f64 = 1e9;
    let rounded = (number * FINE).round() / FINE;
    let is_exact = number.fract() == 0.0 || number.abs() > 1e6;
    out.extend((if is_exact { number } else { rounded } + 0.0).to_string().as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::file::File;
    use crate::pdf::object::{Object, Parser};

    #[test]
    fn everything_is_found_again() {
        let mut file = Vec::new();
        let mut writer = Writer::new(&mut file).unwrap();
        let pages = writer.reserve();
        let data = writer.stream("/Kind/Test", b"\0\xFFdata").unwrap();
        let many: Vec<_> = (0..500).map(|number| writer.object(format!("({number})")).unwrap()).collect();
        writer.fill(pages, format!("<</Kids[{data} 0 R]>>")).unwrap();
        let info = writer.object("<</Title(a)>>").unwrap();
        let catalog = writer.object(format!("<</Type/Catalog/Pages {pages} 0 R>>")).unwrap();
        writer.finish(catalog, Some(info)).unwrap();

        let file = File::open(file).unwrap();
        let read = |id: Id| file.resolve(&Object::Reference(id as u32));
        for (number, id) in many.iter().enumerate() {
            assert_eq!(read(*id).string(), Some(number.to_string().as_bytes()));
        }
        let Object::Stream(stream) = read(data) else { panic!("no stream") };
        assert_eq!(file.raw(&stream), b"\0\xFFdata");
        assert!(file.dict(file.trailer().get("Info")).contains_key("Title"));
    }

    #[test]
    fn what_is_written_reads_the_same() {
        let read = |bytes: &[u8]| Parser::file(bytes, 0).object().unwrap();
        for bytes in [&b"plain"[..], b"a(b)c\\", b"\r\n\0\xFF", b"\xFE\xFF\0a"] {
            let mut out = Vec::new();
            put_string(bytes, &mut out);
            assert_eq!(read(&out).string(), Some(bytes));
        }
        for written in ["/Plain", "/a#20b#23#2F", "/G#C3#BCm#C3#BC#C5#9F", "/G#FCm#FC#FE"] {
            let mut out = Vec::new();
            put_name(read(written.as_bytes()).name().unwrap(), &mut out);
            assert_eq!(String::from_utf8(out).unwrap(), written);
        }
        for (written, short) in
            [("0.1", "0.1"), ("-.35", "-0.35"), ("12345678.25", "12345678.25"), ("-0", "0"), ("4294967296", "4294967296")]
        {
            let mut out = Vec::new();
            put_number(read(written.as_bytes()).number().unwrap(), &mut out);
            assert_eq!(String::from_utf8(out).unwrap(), short);
        }
    }
}
