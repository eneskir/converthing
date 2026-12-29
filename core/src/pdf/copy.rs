//! Takes a page of one PDF into another as a single object.

use std::collections::{HashMap, HashSet};
use std::io::{self, Write};

use crate::matrix::Bounds;
use crate::pdf::file::File;
use crate::pdf::object::{Dict, Object};
use crate::pdf::write::{Id, Writer, deflated, put_name, put_number, put_reference, put_string};
use crate::pdf::{collect_pages, page};

/// Deeper than any real file.
const DEEPEST: usize = 64;

struct Copier<'a, W> {
    file: &'a File,
    writer: &'a mut Writer<W>,
    ids: HashMap<u32, Id>,
    /// Named already, and still to be written.
    waiting: Vec<u32>,
}

/// The first page of the file as an object that can be painted, and the area that it covers.
pub fn form_of_page<W: Write>(writer: &mut Writer<W>, file: Vec<u8>) -> io::Result<Option<(Id, Bounds)>> {
    let Ok(file) = File::open(file) else { return Ok(None) };
    let pages = collect_pages(&file, &mut HashSet::new());
    let Some(first) = pages.first() else { return Ok(None) };
    let Ok(content) = page::content(&file, &first.dict) else { return Ok(None) };
    let sides = first.dict.get("MediaBox").map(|sides| file.numbers(sides)).unwrap_or_default();
    let [x0, y0, x1, y1] = sides[..] else { return Ok(None) };
    let area = Bounds { left: x0.min(x1), bottom: y0.min(y1), right: x0.max(x1), top: y0.max(y1) };
    if area.right <= area.left || area.top <= area.bottom {
        return Ok(None);
    }
    let mut copier = Copier { file: &file, writer, ids: HashMap::new(), waiting: Vec::new() };
    let mut entries = b"/Type/XObject/Subtype/Form/BBox[".to_vec();
    for side in [area.left, area.bottom, area.right, area.top] {
        put_number(side, &mut entries);
        entries.push(b' ');
    }
    entries.extend(b"]/Filter/FlateDecode");
    for key in ["Resources", "Group"] {
        if let Some(value) = first.dict.get(key) {
            entries.extend(format!("/{key} ").as_bytes());
            copier.put(value, &mut entries, 0);
        }
    }
    let id = copier.writer.stream(entries, &deflated(&content))?;
    copier.drain()?;
    Ok(Some((id, area)))
}

impl<W: Write> Copier<'_, W> {
    fn drain(&mut self) -> io::Result<()> {
        while let Some(number) = self.waiting.pop() {
            let id = self.ids[&number];
            let object = self.file.resolve(&Object::Reference(number));
            let mut body = Vec::new();
            if let Object::Stream(stream) = &object {
                self.put_entries(&stream.dict, &mut body, 0);
                self.writer.fill_stream(id, body, self.file.raw(stream))?;
            } else {
                self.put(&object, &mut body, 0);
                self.writer.fill(id, body)?;
            }
        }
        Ok(())
    }

    fn put(&mut self, object: &Object, out: &mut Vec<u8>, depth: usize) {
        match object {
            _ if depth > DEEPEST => out.extend(b" null"),
            Object::Null | Object::Stream(_) => out.extend(b" null"),
            Object::Bool(value) => out.extend(format!(" {value}").as_bytes()),
            Object::Number(value) => {
                out.push(b' ');
                put_number(*value, out);
            }
            Object::Name(name) => put_name(name, out),
            Object::String(bytes) => put_string(bytes, out),
            Object::Array(items) => {
                out.push(b'[');
                items.iter().for_each(|item| self.put(item, out, depth + 1));
                out.push(b']');
            }
            Object::Dict(dict) => {
                out.extend(b"<<");
                self.put_entries(dict, out, depth);
                out.extend(b">>");
            }
            Object::Reference(number) => {
                let id = *self.ids.entry(*number).or_insert_with(|| {
                    self.waiting.push(*number);
                    self.writer.reserve()
                });
                put_reference(id, out);
            }
        }
    }

    /// Without the length, which the writer tells, and the way back to the page.
    fn put_entries(&mut self, dict: &Dict, out: &mut Vec<u8>, depth: usize) {
        for (key, value) in dict.iter().filter(|(key, _)| !matches!(key.as_str(), "Length" | "Parent" | "PieceInfo")) {
            put_name(key, out);
            self.put(value, out, depth + 1);
        }
    }
}
