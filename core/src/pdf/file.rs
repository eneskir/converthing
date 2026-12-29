//! Finds the objects of a PDF file and unpacks its streams.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use crate::error::{Error, Result, damaged};
use crate::pdf::cipher::Cipher;
use crate::pdf::fax;
use crate::pdf::filter::{Predictor, ascii_85, ascii_hex, inflate, lzw, run_length};
use crate::pdf::jbig2;
use crate::pdf::jpeg;
use crate::pdf::object::{Dict, Object, Parser, Stream};

#[derive(Clone, Copy)]
enum Place {
    Free,
    At(usize),
    /// In an object stream, at this position in its list.
    Packed {
        stream: u32,
        index: usize,
    },
}

/// The objects of one object stream, with their numbers.
type PackedObjects = Vec<(u32, Object)>;

pub struct File {
    data: Vec<u8>,
    places: HashMap<u32, Place>,
    trailer: Dict,
    loaded: RefCell<HashMap<u32, Object>>,
    /// Objects being read right now, so a file that refers to itself does not loop.
    loading: RefCell<HashSet<u32>>,
    packed: RefCell<HashMap<u32, Rc<PackedObjects>>>,
    cipher: Option<Cipher>,
    /// Where the streams of an encrypted file lie, by the place of their object, now that they can be read.
    opened: HashMap<usize, Range<usize>>,
}

/// The most that a PDF may have.
const MOST_OBJECTS: usize = 8_388_607;

impl File {
    pub fn open(mut data: Vec<u8>) -> Result<Self> {
        // Offsets count from the header, which may stand behind other bytes.
        let Some(header) = find(&data[..data.len().min(1024)], b"%PDF-") else {
            return Err(Error::NoDrawing);
        };
        data.drain(..header);
        let mut file = Self {
            data,
            places: HashMap::new(),
            trailer: Dict::default(),
            loaded: RefCell::default(),
            loading: RefCell::default(),
            packed: RefCell::default(),
            cipher: None,
            opened: HashMap::new(),
        };
        let has_index = file.read_index().is_some();
        if has_index && file.trailer.contains_key("Encrypt") {
            file.open_streams()?;
        } else if !has_index || !file.has_pages() {
            file.search_objects();
        }
        if file.trailer.contains_key("Encrypt") && file.cipher.is_none() {
            return Err(Error::Locked);
        }
        if file.has_pages() { Ok(file) } else { damaged("the PDF has no pages") }
    }

    /// The protection of a file that everybody can read, if its owner forbids something.
    pub fn restricted(&self) -> Option<&Cipher> {
        self.cipher.as_ref().filter(|cipher| !cipher.lock.lets_everything())
    }

    /// Whether what the file shows may be taken out of it.
    pub fn check_copying(&self) -> Result<()> {
        if self.cipher.as_ref().is_none_or(|cipher| cipher.lock.lets_copy()) { Ok(()) } else { Err(Error::Restricted) }
    }

    /// Reads every stream of an encrypted file once and puts what it says in its place.
    fn open_streams(&mut self) -> Result<()> {
        let cipher = Cipher::read(self).ok_or(Error::Locked)?;
        let places: Vec<_> =
            self.places.values().filter_map(|place| if let Place::At(at) = place { Some(*at) } else { None }).collect();
        let mut opened = HashMap::new();
        for at in places {
            let Some((number, generation, Object::Stream(stream))) = self.whole_object(at) else { continue };
            let plain = cipher.open_stream(&stream.dict, self.raw(&stream), number, generation);
            opened.insert(at, (stream.data.start, plain));
        }
        for (at, (start, plain)) in opened {
            // Plain bytes are never more than the encrypted ones.
            let place = start..start + plain.len();
            self.data[place.clone()].copy_from_slice(&plain);
            self.opened.insert(at, place);
        }
        self.cipher = Some(cipher);
        self.loaded.borrow_mut().clear();
        self.packed.borrow_mut().clear();
        Ok(())
    }

    fn has_pages(&self) -> bool {
        self.entry(&self.catalog(), "Pages").dict().is_some()
    }

    pub fn into_data(self) -> Vec<u8> {
        self.data
    }

    pub fn trailer(&self) -> &Dict {
        &self.trailer
    }

    pub fn catalog(&self) -> Dict {
        self.dict(self.trailer.get("Root"))
    }

    /// The object itself, or the one a reference names. A missing object is null, as the standard says.
    pub fn resolve(&self, object: &Object) -> Object {
        let mut object = object.clone();
        for _ in 0..16 {
            let Object::Reference(number) = object else { return object };
            object = self.load(number);
        }
        Object::Null
    }

    pub fn entry(&self, dict: &Dict, key: &str) -> Object {
        dict.get(key).map_or(Object::Null, |value| self.resolve(value))
    }

    pub fn dict(&self, object: Option<&Object>) -> Dict {
        object.and_then(|object| self.resolve(object).dict().cloned()).unwrap_or_default()
    }

    /// The numbers of an array; anything else in it counts as zero, so places keep their meaning.
    pub fn numbers(&self, object: &Object) -> Vec<f64> {
        let object = self.resolve(object);
        object.array().unwrap_or_default().iter().map(|item| self.resolve(item).number().unwrap_or(0.0)).collect()
    }

    fn load(&self, number: u32) -> Object {
        if let Some(object) = self.loaded.borrow().get(&number) {
            return object.clone();
        }
        if !self.loading.borrow_mut().insert(number) {
            return Object::Null;
        }
        let object = match self.places.get(&number) {
            Some(Place::At(at)) => self.object_at(*at, number),
            Some(Place::Packed { stream, index }) => self.packed_object(*stream, *index, number),
            Some(Place::Free) | None => None,
        }
        .unwrap_or_default();
        self.loading.borrow_mut().remove(&number);
        self.loaded.borrow_mut().insert(number, object.clone());
        object
    }

    fn object_at(&self, at: usize, number: u32) -> Option<Object> {
        let (found, generation, object) = self.whole_object(at)?;
        if found != number {
            return None;
        }
        let Some(cipher) = &self.cipher else { return Some(object) };
        Some(match object {
            Object::Stream(stream) => {
                let Object::Dict(dict) = cipher.open(Object::Dict(stream.dict.clone()), number, generation) else { return None };
                let data = self.opened.get(&at).cloned().unwrap_or(stream.data.clone());
                Object::Stream(Rc::new(Stream { dict, data }))
            }
            object => cipher.open(object, number, generation),
        })
    }

    /// The number, the generation and the object that begin here, as the file has them.
    fn whole_object(&self, at: usize) -> Option<(u32, u32, Object)> {
        let mut parser = Parser::file(&self.data, at);
        let number = parser.object()?.number()? as u32;
        let generation = parser.object()?.number()? as u32;
        if !parser.keyword(b"obj") {
            return None;
        }
        let object = parser.object()?;
        let Object::Dict(dict) = &object else { return Some((number, generation, object)) };
        if !parser.keyword(b"stream") {
            return Some((number, generation, object));
        }
        let mut start = parser.at;
        start += usize::from(self.data.get(start) == Some(&b'\r'));
        start += usize::from(self.data.get(start) == Some(&b'\n'));
        let length = self.entry(dict, "Length").number().unwrap_or(0.0) as usize;
        let ends_here = |end: &usize| *end <= self.data.len() && Parser::file(&self.data, *end).keyword(b"endstream");
        let end = start.checked_add(length).filter(ends_here).or_else(|| {
            let end = start + find(self.data.get(start..)?, b"endstream")?;
            Some(end - usize::from(self.data[..end].ends_with(b"\n")))
        });
        let end = end.unwrap_or(self.data.len()).max(start.min(self.data.len()));
        Some((number, generation, Object::Stream(Rc::new(Stream { dict: dict.clone(), data: start.min(end)..end }))))
    }

    fn packed_object(&self, stream: u32, index: usize, number: u32) -> Option<Object> {
        // An object stream may not lie in another one.
        if !matches!(self.places.get(&stream), Some(Place::At(_))) {
            return None;
        }
        let known = self.packed.borrow().get(&stream).cloned();
        let objects = match known {
            Some(objects) => objects,
            None => {
                let Object::Stream(holder) = self.load(stream) else { return None };
                let objects = Rc::new(self.unpack_objects(&holder).unwrap_or_default());
                self.packed.borrow_mut().insert(stream, objects.clone());
                objects
            }
        };
        let by_place = objects.get(index).filter(|(found, _)| *found == number);
        by_place.or_else(|| objects.iter().find(|(found, _)| *found == number)).map(|(_, object)| object.clone())
    }

    fn unpack_objects(&self, holder: &Stream) -> Option<PackedObjects> {
        let bytes = self.unpack_stream(holder).ok()?;
        let first = self.entry(&holder.dict, "First").number()? as usize;
        let count = self.entry(&holder.dict, "N").number()? as usize;
        let mut head = Parser::file(&bytes, 0);
        let mut objects = Vec::new();
        for _ in 0..count.min(bytes.len()) {
            let Some(number) = head.object().and_then(|object| object.number()) else { break };
            let Some(offset) = head.object().and_then(|object| object.number()) else { break };
            let object = Parser::file(&bytes, first.checked_add(offset as usize)?).object().unwrap_or_default();
            objects.push((number as u32, object));
        }
        Some(objects)
    }

    /// Follows the index from the end of the file through all earlier ones.
    fn read_index(&mut self) -> Option<()> {
        const TAIL: usize = 2048;
        let tail = self.data.len().saturating_sub(TAIL);
        let word = tail + find_last(&self.data[tail..], b"startxref")?;
        let mut parser = Parser::file(&self.data, word);
        parser.keyword(b"startxref").then_some(())?;
        let mut waiting = vec![parser.object()?.number()? as usize];
        let mut read = HashSet::new();
        let mut count = 0;
        while let Some(at) = waiting.pop() {
            if !read.insert(at) {
                continue;
            }
            let (places, trailer) =
                if Parser::file(&self.data, at).keyword(b"xref") { self.index_table(at)? } else { self.index_stream(at)? };
            count += places.len();
            if count > MOST_OBJECTS {
                return None;
            }
            // The newest index comes first and wins.
            for (number, place) in places {
                self.places.entry(number).or_insert(place);
            }
            // A table may point to a stream with the objects older programs cannot read; that one counts before older tables.
            let next = |key: &str| trailer.get(key).and_then(Object::number).map(|at| at as usize);
            waiting.extend(next("Prev"));
            waiting.extend(next("XRefStm"));
            if self.trailer.is_empty() {
                self.trailer = trailer;
            }
        }
        Some(())
    }

    fn index_table(&self, at: usize) -> Option<(Vec<(u32, Place)>, Dict)> {
        let mut parser = Parser::file(&self.data, at);
        parser.keyword(b"xref").then_some(())?;
        let mut places = Vec::new();
        while !parser.keyword(b"trailer") {
            let first = parser.object()?.number()? as u32;
            let count = parser.object()?.number()? as u32;
            for number in first..first.checked_add(count)? {
                let offset = parser.object()?.number()? as usize;
                parser.object()?;
                let place = if parser.keyword(b"n") { Place::At(offset) } else { parser.keyword(b"f").then_some(Place::Free)? };
                places.push((number, place));
            }
        }
        Some((places, parser.object()?.dict()?.clone()))
    }

    fn index_stream(&self, at: usize) -> Option<(Vec<(u32, Place)>, Dict)> {
        let number = Parser::file(&self.data, at).object()?.number()? as u32;
        let Object::Stream(stream) = self.object_at(at, number)? else { return None };
        let dict = stream.dict.clone();
        let bytes = self.unpack_stream(&stream).ok()?;
        let widths: Vec<_> = self.numbers(dict.get("W")?).into_iter().map(|width| width as usize).collect();
        let &[kind, second, third] = &widths[..] else { return None };
        if widths.iter().any(|width| *width > 8) || kind + second + third == 0 {
            return None;
        }
        let sections = match dict.get("Index") {
            Some(index) => self.numbers(index),
            None => vec![0.0, dict.get("Size")?.number()?],
        };
        let numbers = sections.chunks_exact(2).flat_map(|section| section[0] as u32..(section[0] + section[1]) as u32);
        let field = |bytes: &[u8]| bytes.iter().fold(0_usize, |value, byte| value << 8 | usize::from(*byte));
        let rows = bytes.chunks_exact(kind + second + third);
        if rows.len() > MOST_OBJECTS {
            return None;
        }
        let places = numbers.zip(rows).filter_map(|(number, row)| {
            let (a, rest) = row.split_at(kind);
            let (b, c) = rest.split_at(second);
            let place = match if kind == 0 { 1 } else { field(a) } {
                0 => Place::Free,
                1 => Place::At(field(b)),
                2 => Place::Packed { stream: field(b) as u32, index: field(c) },
                _ => return None,
            };
            Some((number, place))
        });
        Some((places.collect(), dict))
    }

    /// For a file with a broken index: looks through all of it for objects. The last one of a number wins.
    fn search_objects(&mut self) {
        self.places.clear();
        self.loaded.borrow_mut().clear();
        self.packed.borrow_mut().clear();
        let mut trailers = Vec::new();
        let mut at = 0;
        while let Some(found) = find(&self.data[at..], b"obj") {
            let word = at + found;
            at = word + 3;
            if let Some((start, number)) = object_head(&self.data[..word]) {
                self.places.insert(number, Place::At(start));
            }
        }
        at = 0;
        while let Some(found) = find(&self.data[at..], b"trailer") {
            at += found + 7;
            trailers.extend(Parser::file(&self.data, at).object().and_then(|object| object.dict().cloned()));
        }
        let mut numbers: Vec<_> = self.places.keys().copied().collect();
        numbers.sort_unstable();
        let mut catalog = None;
        for number in numbers {
            let object = self.load(number);
            let Some(dict) = object.dict() else { continue };
            match (dict.get("Type").and_then(Object::name), &object) {
                (Some("XRef"), _) => trailers.push(dict.clone()),
                (Some("Catalog"), _) => catalog = Some(number),
                (Some("ObjStm"), Object::Stream(holder)) => {
                    let objects = self.unpack_objects(holder).unwrap_or_default();
                    for (index, (inner, object)) in objects.iter().enumerate() {
                        self.places.entry(*inner).or_insert(Place::Packed { stream: number, index });
                        if object.dict().and_then(|dict| dict.get("Type")).and_then(Object::name) == Some("Catalog") {
                            catalog = Some(*inner);
                        }
                    }
                }
                _ => {}
            }
        }
        // Loading asked for objects before all places were known.
        self.loaded.borrow_mut().clear();
        self.trailer = trailers.into_iter().rfind(|trailer| trailer.contains_key("Root")).unwrap_or_else(|| {
            Rc::new(catalog.map(|number| ("Root".to_owned(), Object::Reference(number))).into_iter().collect())
        });
    }

    pub fn unpack_stream(&self, stream: &Stream) -> Result<Vec<u8>> {
        self.unpack(&stream.dict, self.raw(stream)).map(|(bytes, _)| bytes)
    }

    /// The pairs at the ends of a tree of names or numbers.
    pub fn leaves(&self, root: Option<&Object>, key: &str) -> Vec<(Object, Object)> {
        let (mut pairs, mut seen) = (Vec::new(), HashSet::new());
        let mut waiting: Vec<_> = root.cloned().into_iter().collect();
        while let Some(node) = waiting.pop() {
            if matches!(node, Object::Reference(number) if !seen.insert(number)) {
                continue;
            }
            let node = self.dict(Some(&node));
            let own = self.entry(&node, key);
            pairs.extend(own.array().unwrap_or_default().chunks_exact(2).map(|pair| (pair[0].clone(), pair[1].clone())));
            // Only references, so that nothing runs in circles unseen.
            let kids = self.entry(&node, "Kids");
            waiting
                .extend(kids.array().unwrap_or_default().iter().rev().filter(|kid| matches!(kid, Object::Reference(_))).cloned());
        }
        pairs
    }

    pub fn numbers_of_objects(&self) -> Vec<u32> {
        let mut numbers: Vec<_> = self.places.keys().copied().collect();
        numbers.sort_unstable();
        numbers
    }

    /// Whether the word stands anywhere outside of packed objects.
    pub fn says(&self, word: &[u8]) -> bool {
        find(&self.data, word).is_some()
    }

    /// The bytes of a stream as they lie in the file.
    pub fn raw(&self, stream: &Stream) -> &[u8] {
        &self.data[stream.data.clone()]
    }

    /// Also says whether a picture in it breaks off.
    pub fn unpack(&self, dict: &Dict, raw: &[u8]) -> Result<(Vec<u8>, bool)> {
        let mut is_cut = false;
        let one_or_many = |key: &str, short: &str| {
            let value = self.entry(dict, if dict.contains_key(key) { key } else { short });
            match value {
                Object::Array(items) => items.iter().map(|item| self.resolve(item)).collect(),
                Object::Null => Vec::new(),
                other => vec![other],
            }
        };
        let filters = one_or_many("Filter", "F");
        let settings = one_or_many("DecodeParms", "DP");
        let mut bytes = raw.to_vec();
        for (index, filter) in filters.iter().enumerate() {
            let settings = settings.get(index).and_then(Object::dict).cloned().unwrap_or_default();
            let number = |key: &str, default: usize| self.entry(&settings, key).number().map_or(default, |value| value as usize);
            bytes = match filter.name().unwrap_or_default() {
                "FlateDecode" | "Fl" => inflate(&bytes)?,
                "LZWDecode" | "LZW" => lzw(&bytes, number("EarlyChange", 1) != 0),
                "ASCII85Decode" | "A85" => ascii_85(&bytes),
                "ASCIIHexDecode" | "AHx" => ascii_hex(&bytes),
                "RunLengthDecode" | "RL" => run_length(&bytes),
                // A JPEG 2000 picture says more than its samples, so `image` reads it.
                "Crypt" | "JPXDecode" => bytes,
                "DCTDecode" | "DCT" => {
                    let transform = self.entry(&settings, "ColorTransform").number().map(|value| value != 0.0);
                    let picture = jpeg::decode(&bytes, transform)?;
                    let told = |key: &str, short: &str| {
                        self.entry(dict, if dict.contains_key(key) { key } else { short }).number().map(|value| value as usize)
                    };
                    let size = (told("Width", "W"), told("Height", "H"));
                    if size != (Some(picture.width), Some(picture.height)) {
                        return damaged("a JPEG picture of another size than the file says");
                    }
                    is_cut = picture.is_cut;
                    picture.pixels
                }
                "CCITTFaxDecode" | "CCF" => {
                    let is_set = |key: &str| self.entry(&settings, key) == Object::Bool(true);
                    let height = self.entry(dict, if dict.contains_key("Height") { "Height" } else { "H" }).number();
                    let settings = fax::Settings {
                        k: self.entry(&settings, "K").number().unwrap_or(0.0) as i32,
                        columns: number("Columns", 1728),
                        rows: height.map_or_else(|| number("Rows", 0), |height| height as usize),
                        starts_at_bytes: is_set("EncodedByteAlign"),
                        black_is_1: is_set("BlackIs1"),
                    };
                    let (picture, breaks_off) = fax::decode(&bytes, &settings)?;
                    is_cut = breaks_off;
                    picture
                }
                "JBIG2Decode" => {
                    let told = |key: &str, short: &str| {
                        self.entry(dict, if dict.contains_key(key) { key } else { short })
                            .number()
                            .map_or(0, |value| value as usize)
                    };
                    let shared = match self.entry(&settings, "JBIG2Globals") {
                        Object::Stream(shared) => self.unpack_stream(&shared)?,
                        _ => Vec::new(),
                    };
                    let (picture, breaks_off) = jbig2::decode(&bytes, &shared, (told("Width", "W"), told("Height", "H")))?;
                    is_cut = breaks_off;
                    picture
                }
                other => return Err(Error::Unsupported(format!("the stream filter {other}"))),
            };
            let predictor = Predictor {
                kind: number("Predictor", 1),
                colors: number("Colors", 1),
                bits: number("BitsPerComponent", 8),
                columns: number("Columns", 1),
            };
            bytes = predictor.undo(bytes)?;
        }
        Ok((bytes, is_cut))
    }
}

/// `12 0 ` right before the word `obj`: where it starts, and the number.
fn object_head(before: &[u8]) -> Option<(usize, u32)> {
    let trimmed = |bytes: &[u8]| bytes.iter().rposition(|byte| !byte.is_ascii_whitespace()).map(|at| at + 1);
    let digits = |bytes: &[u8]| {
        let start = bytes.iter().rposition(|byte| !byte.is_ascii_digit()).map_or(0, |at| at + 1);
        (start < bytes.len()).then_some(start)
    };
    let generation_end = trimmed(before)?;
    let generation = digits(&before[..generation_end])?;
    let number_end = trimmed(&before[..generation])?;
    if number_end == generation {
        return None;
    }
    let start = digits(&before[..number_end])?;
    let number = std::str::from_utf8(&before[start..number_end]).ok()?.parse().ok()?;
    Some((start, number))
}

pub fn find(data: &[u8], word: &[u8]) -> Option<usize> {
    data.windows(word.len()).position(|window| window == word)
}

fn find_last(data: &[u8], word: &[u8]) -> Option<usize> {
    data.windows(word.len()).rposition(|window| window == word)
}
