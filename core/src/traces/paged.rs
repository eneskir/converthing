//! PDF files. Every object that the file still uses is written anew as it was, without what goes; so nothing of an older version
//! stays behind the new one.

use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::rc::Rc;

use crate::error::Result;
use crate::pdf::cipher::Guard;
use crate::pdf::file::{File, find};
use crate::pdf::font::text_string;
use crate::pdf::object::{Dict, Object, Stream};
use crate::pdf::write::{Id, Writer, put_name, put_number, put_reference, put_string};

use super::{Sweep, Trace, picture, xmp};

const DEEPEST: usize = 64;
const NOT_SIGNED: &str = "It is not signed any more: a signature holds only for the file as it was";
const NO_OLDER: &str = "Older versions of it that were still inside are gone";

struct Copier<'a, 'b, W> {
    file: &'a File,
    writer: Writer<W>,
    ids: HashMap<u32, Id>,
    waiting: Vec<u32>,
    sweep: &'a mut Sweep<'b>,
    is_signed: bool,
}

/// Notes what the file tells and writes it without what goes. Says what else is lost by it.
pub(super) fn swept<W: Write>(data: &[u8], mut writer: Writer<W>, sweep: &mut Sweep) -> Result<Vec<String>> {
    let has_older = has_older(data);
    let file = File::open(data.to_vec())?;
    writer.guard = file.restricted().and_then(|cipher| Guard::of(std::slice::from_ref(cipher)));
    if has_older {
        sweep.meets(Trace::Versions, "");
    }
    let mut copier = Copier { file: &file, writer, ids: HashMap::new(), waiting: Vec::new(), sweep, is_signed: false };
    let root = file.trailer().get("Root").cloned().unwrap_or_default();
    let mut told = Vec::new();
    copier.put(&root, &mut told, 0);
    let catalog = match root {
        Object::Reference(number) => copier.ids[&number],
        _ => copier.writer.object(&told)?,
    };
    let info = copier.info(&file.dict(file.trailer().get("Info")));
    copier.drain()?;
    let info = info.map(|info| copier.writer.object(&info)).transpose()?;
    let is_signed = copier.is_signed;
    copier.writer.finish(catalog, info)?;
    let losses = [is_signed.then_some(NOT_SIGNED), has_older.then_some(NO_OLDER)];
    Ok(losses.into_iter().flatten().map(str::to_owned).collect())
}

/// Whether somebody saved the file again behind its first end. One that opens page by page has two ends from the start.
fn has_older(data: &[u8]) -> bool {
    const END: &[u8] = b"%%EOF";
    let ends = data.windows(END.len()).filter(|part| *part == END).count();
    let is_page_by_page = find(&data[..data.len().min(1024)], b"/Linearized").is_some();
    ends > if is_page_by_page { 2 } else { 1 }
}

/// What kind of note somebody put on a page, if it is one.
fn is_note(kind: &str) -> bool {
    const NOTES: [&str; 15] = [
        "Text",
        "FreeText",
        "Line",
        "Square",
        "Circle",
        "Polygon",
        "PolyLine",
        "Highlight",
        "Underline",
        "Squiggly",
        "StrikeOut",
        "Stamp",
        "Caret",
        "Ink",
        "Sound",
    ];
    NOTES.contains(&kind)
}

impl<W: Write> Copier<'_, '_, W> {
    fn text(&self, value: &Object) -> String {
        self.file.resolve(value).string().map(text_string).unwrap_or_default()
    }

    /// What the file says of itself.
    fn info(&mut self, info: &Dict) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        for (key, value) in sorted(info) {
            let said = self.text(value);
            let goes = !said.trim().is_empty()
                && match key.as_str() {
                    "Title" => self.sweep.meets(Trace::Title, &said),
                    "Author" => self.sweep.meets(Trace::Author, &said),
                    "Subject" => self.sweep.meets(Trace::Caption, &said),
                    "Keywords" => self.sweep.meets(Trace::Keywords, &said),
                    "Creator" | "Producer" | "PTEX.Fullbanner" => self.sweep.meets(Trace::Program, &said),
                    _ if key.contains("Date") || key.ends_with("Modified") => self.sweep.meets(Trace::Date, &day(&said)),
                    "Company" | "Manager" => self.sweep.meets(Trace::Author, &said),
                    _ if key.starts_with("GTS_") || key == "Trapped" => false,
                    _ => self.sweep.meets(Trace::Other, &format!("{key}: {said}")),
                };
            if !goes {
                put_name(key, &mut out);
                self.put(value, &mut out, 0);
            }
        }
        (!out.is_empty()).then(|| [b"<<", &out[..], b">>"].concat())
    }

    fn drain(&mut self) -> Result<()> {
        while let Some(number) = self.waiting.pop() {
            let id = self.ids[&number];
            let object = self.file.resolve(&Object::Reference(number));
            let mut body = Vec::new();
            let Object::Stream(stream) = &object else {
                self.put(&object, &mut body, 0);
                self.writer.fill(id, body)?;
                continue;
            };
            let raw = self.file.raw(stream);
            match self.changed(stream, raw) {
                Some((entries, data)) => {
                    self.put_entries(&without_length(&entries), &mut body, 0);
                    self.writer.fill_stream(id, body, &data)?;
                }
                None => {
                    self.put_entries(&without_length(&stream.dict), &mut body, 0);
                    self.writer.fill_stream(id, body, raw)?;
                }
            }
        }
        Ok(())
    }

    /// A stream that tells something itself, without what goes.
    fn changed(&mut self, stream: &Stream, raw: &[u8]) -> Option<(Dict, Vec<u8>)> {
        let name = |key| self.file.entry(&stream.dict, key).name().map(str::to_owned).unwrap_or_default();
        if name("Type") == "Metadata" || name("Subtype") == "XML" {
            let Ok(before) = self.file.unpack_stream(stream) else {
                self.sweep.meets_unreadable("XMP");
                self.sweep.is_stuck |= !self.sweep.unwanted.is_empty();
                return None;
            };
            let mut after = before.clone();
            xmp::sweep(&mut after, self.sweep);
            if after == before {
                return None;
            }
            let mut dict = (*stream.dict).clone();
            dict.retain(|key, _| !matches!(key.as_str(), "Filter" | "DecodeParms" | "F" | "DP"));
            return Some((dict.into(), after));
        }
        if name("Subtype") == "Image" && raw.starts_with(&[0xFF, 0xD8]) {
            // A photo keeps the notes of its camera when it is put on a page.
            let after = picture::jpeg(raw, false, self.sweep)?;
            return (after != raw).then(|| (stream.dict.clone(), after));
        }
        None
    }

    /// Whether what this names goes altogether.
    fn is_gone(&mut self, object: &Object) -> bool {
        let object = self.file.resolve(object);
        let Some(dict) = object.dict() else { return false };
        let name = |key| self.file.entry(dict, key).name().map(str::to_owned).unwrap_or_default();
        let kind = name("Subtype");
        if !dict.contains_key("Rect") || name("Type") == "XObject" {
            return false;
        }
        if kind == "FileAttachment" {
            return self.sweep.meets(Trace::Attachments, &self.file_name(dict.get("FS")));
        }
        if kind == "Popup" {
            return dict.get("Parent").is_some_and(|parent| self.is_note_gone(parent));
        }
        is_note(&kind) && {
            let said = self.text(dict.get("Contents").unwrap_or(&Object::Null));
            self.sweep.meets(Trace::Comments, &said)
        }
    }

    fn is_note_gone(&self, note: &Object) -> bool {
        let kind = self.file.entry(&self.file.dict(Some(note)), "Subtype");
        kind.name().is_some_and(is_note) && self.sweep.unwanted.contains(&Trace::Comments)
    }

    fn file_name(&self, file: Option<&Object>) -> String {
        let file = self.file.dict(file);
        file.get("UF").or_else(|| file.get("F")).map(|name| self.text(name)).unwrap_or_default()
    }

    fn put(&mut self, object: &Object, out: &mut Vec<u8>, depth: usize) {
        match object {
            _ if depth > DEEPEST => {
                self.sweep.is_stuck = true;
                out.extend(b" null");
            }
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
            // The order of reading names notes too.
            Object::Reference(_) if self.is_gone(object) => out.extend(b" null"),
            Object::Reference(number) => {
                let id = *self.ids.entry(*number).or_insert_with(|| {
                    self.waiting.push(*number);
                    self.writer.reserve()
                });
                put_reference(id, out);
            }
        }
    }

    fn put_entries(&mut self, dict: &Dict, out: &mut Vec<u8>, depth: usize) {
        let kind = self.file.entry(dict, "Subtype").name().map(str::to_owned).unwrap_or_default();
        let is_note = dict.contains_key("Rect") && (is_note(&kind) || kind == "FileAttachment" || kind == "Popup");
        for (key, value) in sorted(dict) {
            let goes = match key.as_str() {
                "Annots" => {
                    let list = self.file.resolve(value);
                    let left: Vec<_> =
                        list.array().unwrap_or_default().iter().filter(|note| !self.is_gone(note)).cloned().collect();
                    if left.len() < list.array().map_or(0, <[_]>::len) {
                        put_name(key, out);
                        self.put(&Object::Array(left.into()), out, depth + 1);
                        continue;
                    }
                    false
                }
                "T" if is_note => {
                    let said = self.text(value);
                    self.sweep.meets_within(Trace::Author, &said)
                }
                "M" | "CreationDate" | "LastModified" | "ModDate" if self.file.resolve(value).string().is_some() => {
                    let said = day(&self.text(value));
                    self.sweep.meets_within(Trace::Date, &said)
                }
                "Thumb" => self.sweep.meets(Trace::Preview, ""),
                "EmbeddedFiles" | "AF" => {
                    let files: Vec<_> = if key == "AF" {
                        self.file.resolve(value).array().unwrap_or_default().to_vec()
                    } else {
                        self.file.leaves(Some(value), "Names").into_iter().map(|(_, file)| file).collect()
                    };
                    let names: Vec<_> = files.iter().map(|file| self.file_name(Some(file))).collect();
                    names.iter().fold(self.sweep.unwanted.contains(&Trace::Attachments), |goes, name| {
                        self.sweep.meets(Trace::Attachments, name) || goes
                    })
                }
                "PieceInfo" => self.kept_back(value),
                // Who signed it, when and where.
                "V" if self.file.dict(Some(value)).contains_key("ByteRange") => {
                    let name = self.file.dict(Some(value)).get("Name").map(|name| self.text(name)).unwrap_or_default();
                    self.sweep.meets(Trace::Signature, &name);
                    self.is_signed = true;
                    !self.sweep.unwanted.is_empty()
                }
                "Perms" | "SigFlags" => !self.sweep.unwanted.is_empty(),
                _ => false,
            };
            if !goes {
                put_name(key, out);
                self.put(value, out, depth + 1);
            }
        }
    }

    /// What a program such as Illustrator keeps to go on editing. Nobody else can look through it.
    fn kept_back(&mut self, value: &Object) -> bool {
        let programs: Vec<_> = self.file.dict(Some(value)).keys().cloned().collect();
        let mut goes = self.sweep.unwanted.contains(&Trace::Editing);
        for program in &programs {
            goes |= self.sweep.meets(Trace::Editing, program);
        }
        self.sweep.is_kept_back |= !goes && !self.sweep.unwanted.is_empty() && self.holds_private(value);
        goes
    }

    /// Whether there is more in it than a date.
    fn holds_private(&self, value: &Object) -> bool {
        let mut seen = HashSet::new();
        let mut waiting: Vec<Object> = self.file.dict(Some(value)).values().cloned().collect();
        while let Some(object) = waiting.pop() {
            if matches!(object, Object::Reference(number) if !seen.insert(number)) {
                continue;
            }
            match self.file.resolve(&object) {
                Object::Stream(_) => return true,
                Object::Dict(dict) => waiting.extend(dict.values().cloned()),
                Object::Array(items) => waiting.extend(items.iter().cloned()),
                _ => {}
            }
        }
        false
    }
}

/// The writer tells it.
fn without_length(dict: &Dict) -> Dict {
    let mut dict = (**dict).clone();
    dict.remove("Length");
    dict.into()
}

fn sorted(dict: &Rc<HashMap<String, Object>>) -> Vec<(&String, &Object)> {
    let mut entries: Vec<_> = dict.iter().collect();
    entries.sort_unstable_by_key(|(key, _)| *key);
    entries
}

/// `D:20190304050607+01'00'` as a day and an hour.
fn day(told: &str) -> String {
    let digits: String = told.trim_start_matches("D:").chars().take_while(char::is_ascii_digit).collect();
    let part = |from: usize, to: usize| digits.get(from..to).unwrap_or("00");
    if digits.len() < 8 {
        return told.to_owned();
    }
    let day = format!("{}-{}-{}", part(0, 4), part(4, 6), part(6, 8));
    if digits.len() < 12 { day } else { format!("{day} {}:{}:{}", part(8, 10), part(10, 12), part(12, 14)) }
}

/// Only looks.
pub(super) fn read(data: &[u8], sweep: &mut Sweep) -> Result<()> {
    swept(data, Writer::hasty(io::sink())?, sweep).map(drop)
}
