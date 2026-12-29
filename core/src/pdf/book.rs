//! Puts pages of PDF files into a new one, object by object, so that nothing in them is drawn anew.

use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Write};
use std::ops::ControlFlow;
use std::rc::Rc;

use crate::error::{Error, Result, damaged};
use crate::pdf::cipher::{Cipher, Guard};
use crate::pdf::file::{File, find};
use crate::pdf::font::text_string;
use crate::pdf::labels::{self, Label, Labels};
use crate::pdf::limits::Limits;
use crate::pdf::object::{Dict, Object};
use crate::pdf::reading::{Kept, Order};
use crate::pdf::thin::Instead;
use crate::pdf::unseen::{self, Unseen};
use crate::pdf::write::{Id, Writer, hash, put_name, put_number, put_reference, put_string};
use crate::pdf::{Choices, LayerStates, Leaf, collect_pages, hidden_layers, only_excuses, paint};

/// Deeper than any table of contents; it stops one that runs in circles.
const MAX_DEPTH: usize = 64;

/// A PDF file whose pages others take.
pub struct Source {
    pub(super) file: File,
    pub(super) pages: Vec<Leaf>,
    /// The first place of each page by its number.
    places: HashMap<u32, usize>,
    /// Everything in the tree of pages, the pages included.
    tree: HashSet<u32>,
    /// Links, notes and boxes to type into that stand on any page.
    standing: HashSet<u32>,
    fields: HashSet<u32>,
    /// Places in the file that links know by a name.
    named: HashMap<Vec<u8>, Object>,
    labels: Labels,
    order: OnceCell<Order>,
    /// Pictures that no page shows, once somebody has looked. A light book leaves them out.
    pub(super) undrawn: OnceCell<HashSet<u32>>,
}

impl Source {
    pub fn open(data: Vec<u8>) -> Result<Self> {
        let file = File::open(data)?;
        let mut tree = HashSet::new();
        let pages = collect_pages(&file, &mut tree);
        if pages.is_empty() {
            return damaged("the PDF has no pages");
        }
        let places = pages.iter().enumerate().rev().filter_map(|(place, page)| Some((page.number?, place))).collect();
        let standing = standing(&file, pages.iter()).into_iter().collect();
        let (fields, named, labels) = (all_fields(&file), named_places(&file), Labels::read(&file));
        Ok(Self { file, pages, places, tree, standing, fields, named, labels, order: OnceCell::new(), undrawn: OnceCell::new() })
    }

    pub fn count(&self) -> usize {
        self.pages.len()
    }

    pub fn is_signed(&self) -> bool {
        self.file.says(b"/ByteRange")
    }

    /// Whether Illustrator kept the drawing for itself and left a page with an excuse.
    pub fn is_excuse(&self) -> bool {
        /// The excuse is short, and it takes long to draw a real page with its pictures.
        const LONGEST: usize = 1 << 16;
        let file = &self.file;
        let page = &self.pages[0].dict;
        let mut parts = match file.entry(page, "Contents") {
            Object::Array(parts) => parts.to_vec(),
            whole => vec![whole],
        };
        parts.extend(file.dict(file.dict(page.get("Resources")).get("XObject")).values().cloned());
        let length = |part: &Object| if let Object::Stream(part) = file.resolve(part) { part.data.len() } else { 0 };
        parts.iter().map(length).sum::<usize>() < LONGEST
            && paint(file, page, &LayerStates::default(), &Limits::new(), Choices::default())
                .is_ok_and(|(painted, _)| only_excuses(&painted))
    }
}

impl Source {
    /// The page that a link or a line of the table of contents leads to, and that target as it is told: the page, how it is
    /// shown, and at most four numbers.
    fn target(&self, place: &Object) -> Option<(usize, Vec<Object>)> {
        let mut place = self.file.resolve(place);
        let name = place.string().or_else(|| place.name().map(str::as_bytes));
        if let Some(found) = name.map(|name| self.named.get(name)) {
            place = self.file.resolve(found?);
        }
        if let Some(dict) = place.dict() {
            place = self.file.entry(dict, "D");
        }
        let place: Vec<_> = place.array()?.iter().take(6).cloned().collect();
        let page = match place.first()? {
            Object::Reference(number) => self.places.get(number).copied(),
            // Some programs count the pages instead.
            Object::Number(page) => Some(*page as usize),
            _ => None,
        }?;
        Some((page, place))
    }

    /// Where its parts begin, after its table of contents: the place of a page, and a name.
    pub fn parts(&self) -> Vec<(usize, String)> {
        let outlines = self.file.dict(self.file.catalog().get("Outlines"));
        let mut parts = Vec::new();
        let mut seen = HashSet::new();
        // Lines below a line come right after it.
        let mut waiting: Vec<_> = outlines.get("First").cloned().into_iter().collect();
        while let Some(line) = waiting.pop() {
            if !matches!(line, Object::Reference(number) if seen.insert(number)) {
                continue;
            }
            let line = self.file.dict(Some(&line));
            waiting.extend([line.get("Next"), line.get("First")].into_iter().flatten().cloned());
            let action = self.file.dict(line.get("A"));
            let page = line.get("Dest").or_else(|| action.get("D")).and_then(|place| self.target(place));
            let name = self.file.entry(&line, "Title").string().map(text_string).unwrap_or_default().trim().to_owned();
            parts.extend(page.filter(|(page, _)| *page < self.pages.len() && !name.is_empty()).map(|(page, _)| (page, name)));
        }
        parts
    }
}

fn named_places(file: &File) -> HashMap<Vec<u8>, Object> {
    let catalog = file.catalog();
    let old = file.dict(catalog.get("Dests"));
    let old = old.iter().map(|(name, place)| (name.clone().into_bytes(), place.clone()));
    let names = file.leaves(file.dict(catalog.get("Names")).get("Dests"), "Names");
    old.chain(names.into_iter().filter_map(|(name, place)| Some((file.resolve(&name).string()?.to_vec(), place)))).collect()
}

/// The numbers of what stands on these pages, in their order.
fn standing<'a>(file: &File, pages: impl Iterator<Item = &'a Leaf>) -> Vec<u32> {
    let (mut found, mut lists, mut seen) = (Vec::new(), HashSet::new(), HashSet::new());
    for page in pages {
        // Many pages can share one list.
        if matches!(page.dict.get("Annots"), Some(Object::Reference(number)) if !lists.insert(*number)) {
            continue;
        }
        found.extend(numbers(&file.entry(&page.dict, "Annots")).filter(|number| seen.insert(*number)));
    }
    found
}

fn all_fields(file: &File) -> HashSet<u32> {
    let form = file.dict(file.catalog().get("AcroForm"));
    let mut found = HashSet::new();
    let mut waiting: Vec<_> = numbers(&file.entry(&form, "Fields")).collect();
    while let Some(number) = waiting.pop() {
        if found.insert(number) {
            waiting.extend(numbers(&file.entry(&file.dict(Some(&Object::Reference(number))), "Kids")));
        }
    }
    found
}

/// A page that a book takes from a file.
#[derive(Clone, Copy)]
pub struct Wanted {
    /// Its place in the book.
    pub at: usize,
    /// Its place in the file.
    pub page: usize,
    /// To the right, in quarters.
    pub turns: u8,
    /// A photographed sheet of paper is taken out of its photo. Means nothing for a page of a document.
    pub straighten: bool,
}

/// The new file.
pub struct Book<W> {
    pub writer: Writer<W>,
    pub tree: Id,
    pub pages: Vec<Id>,
    marks: Vec<Mark>,
    layers: Layers,
    form: Form,
    /// More of the catalogue.
    more: Vec<u8>,
    /// Places that links from outside know by a name.
    places: BTreeMap<Vec<u8>, Vec<u8>>,
    /// What else has names.
    named: Vec<u8>,
    labels: Vec<Option<Label>>,
    /// How each file wants its inks understood.
    prints: Vec<Option<Print>>,
    info: Option<Id>,
}

/// What a file says about itself beside its pages.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct About {
    pub title: String,
    pub author: String,
    /// Its pages are turned from right to left.
    pub is_from_right: bool,
    /// Where its parts begin: the place of a page, and a name.
    pub parts: Vec<(usize, String)>,
}

/// The press that a file was made for.
struct Print {
    entries: Vec<u8>,
    profile_entries: Vec<u8>,
    profile: Vec<u8>,
}

impl Print {
    fn mark(&self) -> u64 {
        hash(&self.profile)
    }
}

/// A line of the table of contents.
struct Mark {
    entries: Vec<u8>,
    kids: Vec<Mark>,
    is_open: bool,
}

/// The parts of the list of layers, each the inside of an array.
#[derive(Default)]
struct Layers {
    all: Vec<u8>,
    hidden: Vec<u8>,
    order: Vec<u8>,
    locked: Vec<u8>,
    /// Of these only one is shown at a time.
    either: Vec<u8>,
    /// Layers that show themselves on paper or on the screen only.
    by_use: Vec<u8>,
    /// Other choices of what is shown.
    views: Vec<u8>,
}

#[derive(Default)]
struct Form {
    fields: Vec<u8>,
    order: Vec<u8>,
    /// Fonts and such by their kind and name.
    resources: BTreeMap<String, BTreeMap<String, Vec<u8>>>,
    look: Option<Vec<u8>>,
    needs_drawing: bool,
    /// The same form for Adobe's own program.
    twin: Vec<u8>,
    names: HashSet<Vec<u8>>,
}

impl<W: Write> Book<W> {
    pub fn new(out: W, pages: usize) -> io::Result<Self> {
        Self::with(Writer::new(out)?, pages)
    }

    /// For a look at how large it gets: a little larger than in the end.
    pub fn hasty(out: W, pages: usize) -> io::Result<Self> {
        Self::with(Writer::hasty(out)?, pages)
    }

    fn with(mut writer: Writer<W>, pages: usize) -> io::Result<Self> {
        let tree = writer.reserve();
        Ok(Self {
            tree,
            labels: vec![None; pages],
            pages: (0..pages).map(|_| writer.reserve()).collect(),
            writer,
            marks: Vec::new(),
            layers: Layers::default(),
            form: Form::default(),
            more: Vec::new(),
            places: BTreeMap::new(),
            named: Vec::new(),
            prints: Vec::new(),
            info: None,
        })
    }

    /// Tells what the pages are. For a book that is made of pictures alone, as nothing of a document has a say in it then.
    pub fn tell(&mut self, about: &About) -> io::Result<()> {
        let mut info = Vec::new();
        for (key, text) in [("/Title", &about.title), ("/Author", &about.author)] {
            if !text.is_empty() {
                info.extend(key.as_bytes());
                put_string(&wide(text), &mut info);
            }
        }
        if !info.is_empty() {
            self.info = Some(self.writer.object([b"<<", &info[..], b">>"].concat())?);
        }
        if about.is_from_right {
            self.more.extend(b"/ViewerPreferences<</Direction/R2L>>");
        }
        for (page, name) in &about.parts {
            let Some(page) = self.pages.get(*page) else { continue };
            let mut entries = b"/Title".to_vec();
            put_string(&wide(name), &mut entries);
            entries.extend(b"/Dest[");
            put_reference(*page, &mut entries);
            entries.extend(b"/Fit]");
            self.marks.push(Mark { entries, kids: Vec::new(), is_open: false });
        }
        Ok(())
    }

    /// Makes the file as protected as these files together. Before anything is taken.
    pub fn protect(&mut self, sources: &[Cipher]) {
        self.writer.guard = Guard::of(sources);
    }

    /// A new file never allows what the one forbids that it is made of.
    fn stay_protected(&mut self, source: &Source) -> Result<()> {
        let Some(cipher) = source.file.restricted() else { return Ok(()) };
        if self.writer.guard.is_none() && self.writer.is_empty() {
            self.protect(std::slice::from_ref(cipher));
        }
        let is_kept = self.writer.guard.as_ref().is_some_and(|guard| guard.lock.is_as_strict_as(&cipher.lock));
        if is_kept { Ok(()) } else { Err(Error::Locked) }
    }

    /// Takes the wanted pages and what belongs to them; says what was left behind. When the book is made of this file
    /// alone, it takes what the file says of itself too.
    pub fn take(
        &mut self,
        source: &Source,
        wanted: &[Wanted],
        is_alone: bool,
        progress: &dyn Fn(f32) -> ControlFlow<()>,
    ) -> Result<Vec<String>> {
        self.take_as(source, wanted, is_alone, &Changes::default(), progress)
    }

    /// Takes the wanted pages with other streams for some of them. A light book leaves out what only the program needs
    /// that made the file.
    pub fn take_changed(
        &mut self,
        source: &Source,
        wanted: &[Wanted],
        instead: &HashMap<u32, Rc<Instead>>,
        is_light: bool,
    ) -> Result<Vec<String>> {
        let changes = Changes { instead: Some(instead), is_light, unseen: None };
        self.take_as(source, wanted, true, &changes, &|_| ControlFlow::Continue(()))
    }

    /// Takes all pages, some of them with text that nobody sees, by the places of the pages.
    pub fn take_with_text(
        &mut self,
        source: &Source,
        words: &HashMap<usize, Vec<Unseen>>,
        progress: &dyn Fn(f32) -> ControlFlow<()>,
    ) -> Result<Vec<String>> {
        self.stay_protected(source)?;
        let wanted: Vec<_> = (0..source.count()).map(|page| Wanted { at: page, page, turns: 0, straighten: false }).collect();
        let changes = Changes { unseen: Some((unseen::font(&mut self.writer)?, words)), ..Changes::default() };
        self.take_as(source, &wanted, true, &changes, progress)
    }

    fn take_as(
        &mut self,
        source: &Source,
        wanted: &[Wanted],
        is_alone: bool,
        changes: &Changes,
        progress: &dyn Fn(f32) -> ControlFlow<()>,
    ) -> Result<Vec<String>> {
        self.stay_protected(source)?;
        let mut ids = HashMap::new();
        for want in wanted {
            let page = source.pages.get(want.page).ok_or(Error::Lacks("page of that number"))?;
            if let Some(number) = page.number {
                ids.entry(number).or_insert(self.pages[want.at]);
            }
            self.labels[want.at] = source.labels.of(&source.file, want.page);
        }
        let mut copier = Copier::new(source, &mut self.writer, ids, wanted, is_alone, changes);
        let form = source.file.dict(source.file.catalog().get("AcroForm"));
        let roots = if form.is_empty() { Vec::new() } else { copier.fields(&form) };
        self.form.name_apart(&mut copier, &form, &roots);
        for (done, want) in wanted.iter().enumerate() {
            if progress(done as f32 / wanted.len() as f32).is_break() {
                return Err(Error::Stopped);
            }
            let body = copier.page(want, self.tree)?;
            copier.writer.fill(self.pages[want.at], &body)?;
            copier.drain()?;
        }

        self.form.add(&mut copier, &form, &roots);
        self.layers.add(&mut copier);
        let outlines = source.file.dict(source.file.catalog().get("Outlines"));
        let marks = copier.marks(outlines.get("First"), 0, &mut HashSet::new());
        self.marks.extend(marks);
        copier.named_places(&mut self.places);
        if changes.is_light && source.undrawn.get().is_some_and(|undrawn| !undrawn.is_empty()) {
            copier.lose("pictures that no page shows are not there");
        }
        if copier.is_marked() {
            copier.lose("it is no longer marked as PDF/A or PDF/X");
        }
        if is_alone {
            copier.about_itself(&mut self.more, &mut self.named);
            self.info = copier.info()?;
        } else {
            self.prints.push(copier.print());
            copier.miss_what_stays_behind();
        }
        copier.drain()?;
        Ok(copier.losses)
    }

    /// Says what the files could not have in common.
    pub fn finish(mut self) -> io::Result<Vec<String>> {
        let mut losses = Vec::new();
        let mut kids = Vec::new();
        self.pages.iter().for_each(|page| put_reference(*page, &mut kids));
        let tree = [b"<</Type/Pages/Kids[", &kids[..], b"]/Count ", self.pages.len().to_string().as_bytes(), b">>"].concat();
        self.writer.fill(self.tree, &tree)?;

        let mut catalog = b"<</Type/Catalog/Pages".to_vec();
        put_reference(self.tree, &mut catalog);
        catalog.extend(self.more);
        labels::put(&self.labels, &mut catalog);
        if !self.places.is_empty() || !self.named.is_empty() {
            catalog.extend(b"/Names<<");
            catalog.extend(self.named);
            if !self.places.is_empty() {
                catalog.extend(b"/Dests<</Names[");
                for (name, place) in &self.places {
                    put_string(name, &mut catalog);
                    catalog.extend(place);
                }
                catalog.extend(b"]>>");
            }
            catalog.extend(b">>");
        }
        let mark = |print: &Option<Print>| print.as_ref().map(Print::mark);
        if self.prints.windows(2).any(|two| mark(&two[0]) != mark(&two[1])) {
            losses.push("the files have different print profiles, so CMYK colours may look different".into());
        } else if let Some(Some(print)) = self.prints.first() {
            let profile = self.writer.stream(&print.profile_entries, &print.profile)?;
            catalog.extend(b"/OutputIntents[<<");
            catalog.extend(&print.entries);
            catalog.extend(b"/DestOutputProfile");
            put_reference(profile, &mut catalog);
            catalog.extend(b">>]");
        }
        if !self.layers.all.is_empty() {
            self.layers.put(&mut catalog);
        }
        if !self.form.fields.is_empty() {
            self.form.put(&mut catalog);
        }
        if !self.marks.is_empty() {
            let root = self.writer.reserve();
            let (first, last, count) = write_marks(&mut self.writer, root, &self.marks)?;
            self.writer.fill(root, format!("<</Type/Outlines/First {first} 0 R/Last {last} 0 R/Count {count}>>"))?;
            catalog.extend(b"/Outlines");
            put_reference(root, &mut catalog);
        }
        catalog.extend(b">>");
        let catalog = self.writer.object(&catalog)?;
        self.writer.finish(catalog, self.info)?;
        Ok(losses)
    }
}

/// Text as every reader knows it.
fn wide(text: &str) -> Vec<u8> {
    [0xFE, 0xFF].into_iter().chain(text.encode_utf16().flat_map(u16::to_be_bytes)).collect()
}

/// Returns the first and the last one, and how many lines are open to see.
fn write_marks<W: Write>(writer: &mut Writer<W>, parent: Id, marks: &[Mark]) -> io::Result<(Id, Id, usize)> {
    let ids: Vec<_> = marks.iter().map(|_| writer.reserve()).collect();
    let mut seen = marks.len();
    for (place, mark) in marks.iter().enumerate() {
        let mut body = b"<</Parent".to_vec();
        put_reference(parent, &mut body);
        body.extend(&mark.entries);
        for (key, other) in [("/Prev", place.checked_sub(1)), ("/Next", Some(place + 1))] {
            if let Some(id) = other.and_then(|other| ids.get(other)) {
                body.extend(key.as_bytes());
                put_reference(*id, &mut body);
            }
        }
        if !mark.kids.is_empty() {
            let (first, last, count) = write_marks(writer, ids[place], &mark.kids)?;
            let sign = if mark.is_open { "" } else { "-" };
            body.extend(format!("/First {first} 0 R/Last {last} 0 R/Count {sign}{count}").as_bytes());
            seen += if mark.is_open { count } else { 0 };
        }
        body.extend(b">>");
        writer.fill(ids[place], &body)?;
    }
    Ok((ids[0], ids[ids.len() - 1], seen))
}

impl Layers {
    fn add<W: Write>(&mut self, copier: &mut Copier<W>) {
        let file = &copier.source.file;
        let catalog = file.catalog();
        let list = file.dict(catalog.get("OCProperties"));
        let settings = file.dict(list.get("D"));
        // Only layers that something on the pages names.
        let known: HashSet<_> = numbers(&file.entry(&list, "OCGs")).filter(|number| copier.ids.contains_key(number)).collect();
        if known.is_empty() {
            return;
        }
        let hidden = hidden_layers(file, &catalog);
        for number in numbers(&file.entry(&list, "OCGs")).filter(|number| known.contains(number)) {
            copier.put(&Object::Reference(number), &mut self.all);
            if hidden.contains(&number) {
                copier.put(&Object::Reference(number), &mut self.hidden);
            }
        }
        for (key, part) in [("Order", &mut self.order), ("Locked", &mut self.locked), ("RBGroups", &mut self.either)] {
            if let Some(Object::Array(items)) =
                settings.get(key).and_then(|list| only(file, list, &known, 0, &mut HashSet::new()))
            {
                items.iter().for_each(|item| copier.put(item, part));
            }
        }
        for rule in file.entry(&settings, "AS").array().unwrap_or_default() {
            let mut rule = (*file.dict(Some(rule))).clone();
            if let Some(layers) = rule.get("OCGs").and_then(|list| only(file, list, &known, 0, &mut HashSet::new())) {
                rule.insert("OCGs".into(), layers);
                copier.put(&Object::Dict(rule.into()), &mut self.by_use);
            }
        }
        let views = file.entry(&list, "Configs");
        if copier.is_alone && known.len() == numbers(&file.entry(&list, "OCGs")).count() {
            views.array().unwrap_or_default().iter().for_each(|view| copier.put(view, &mut self.views));
        } else if views.array().is_some_and(|views| !views.is_empty()) {
            copier.lose("other saved views of its layers are not there");
        }
    }

    fn put(&self, out: &mut Vec<u8>) {
        out.extend(b"/OCProperties<</OCGs[");
        out.extend(&self.all);
        out.push(b']');
        if !self.views.is_empty() {
            out.extend([b"/Configs[", &self.views[..], b"]"].concat());
        }
        out.extend(b"/D<<");
        let parts = [
            ("OFF", &self.hidden),
            ("Order", &self.order),
            ("Locked", &self.locked),
            ("RBGroups", &self.either),
            ("AS", &self.by_use),
        ];
        for (key, part) in parts.into_iter().filter(|(_, part)| !part.is_empty()) {
            put_name(key, out);
            out.push(b'[');
            out.extend(part);
            out.push(b']');
        }
        out.extend(b">>>>");
    }
}

fn numbers(list: &Object) -> impl Iterator<Item = u32> {
    list.array()
        .unwrap_or_default()
        .iter()
        .filter_map(|item| if let Object::Reference(number) = item { Some(*number) } else { None })
}

/// A list of layers, and of such lists with their headings, without the layers that are not `known`.
fn only(file: &File, list: &Object, known: &HashSet<u32>, depth: usize, seen: &mut HashSet<u32>) -> Option<Object> {
    if let Object::Reference(number) = list {
        if known.contains(number) {
            return Some(list.clone());
        }
        // A list that holds itself twice would never end.
        if !seen.insert(*number) {
            return None;
        }
    }
    let list = file.resolve(list);
    let items = list.array().filter(|_| depth < MAX_DEPTH)?;
    let kept: Vec<_> = items
        .iter()
        .filter_map(|item| if item.string().is_some() { Some(item.clone()) } else { only(file, item, known, depth + 1, seen) })
        .collect();
    kept.iter().any(|item| item.string().is_none()).then(|| Object::Array(kept.into()))
}

impl Form {
    /// Fields of one name share what is typed into them, and those of two files should not.
    fn name_apart<W: Write>(&mut self, copier: &mut Copier<W>, form: &Dict, roots: &[u32]) {
        let file = &copier.source.file;
        let field = |root: u32| file.dict(Some(&Object::Reference(root)));
        let name = |root: u32| if let Object::String(name) = file.entry(&field(root), "T") { Some(name) } else { None };
        let mut taken = self.names.clone();
        taken.extend(roots.iter().filter_map(|root| Some(name(*root)?.to_vec())));
        let mut new_names: HashMap<Rc<[u8]>, Vec<u8>> = HashMap::new();
        for &root in roots {
            let Some(old) = name(root).filter(|name| self.names.contains(&name[..])) else { continue };
            let new = new_names.entry(old.clone()).or_insert_with(|| free_name(&old, &taken)).clone();
            taken.insert(new.clone());
            let mut field = (*field(root)).clone();
            field.insert("T".into(), Object::String(new.into()));
            copier.changed.insert(root, Object::Dict(field.into()));
        }
        self.names = taken;
        if !new_names.is_empty() && form.contains_key("CO") {
            copier.lose("the form's own calculations may not work, since its fields have new names");
        }
    }

    fn add<W: Write>(&mut self, copier: &mut Copier<W>, form: &Dict, roots: &[u32]) {
        if roots.is_empty() {
            return;
        }
        let file = &copier.source.file;
        roots.iter().for_each(|root| copier.put(&Object::Reference(*root), &mut self.fields));
        for number in numbers(&file.entry(form, "CO")).filter(|number| copier.ids.contains_key(number)).collect::<Vec<_>>() {
            copier.put(&Object::Reference(number), &mut self.order);
        }
        for (kind, named) in file.dict(form.get("DR")).iter() {
            let known = self.resources.entry(kind.clone()).or_default();
            for (name, resource) in file.dict(Some(named)).iter() {
                known.entry(name.clone()).or_insert_with(|| copier.told(resource));
            }
        }
        if let (None, Some(look)) = (&self.look, form.get("DA")) {
            self.look = Some(copier.told(look));
        }
        if let Some(twin) = form.get("XFA") {
            if copier.is_alone && copier.is_whole {
                copier.put(twin, &mut self.twin);
            } else {
                copier.lose("the form works only in part: what Adobe's form program put into it is not there");
            }
        }
        self.needs_drawing |= file.entry(form, "NeedAppearances") == Object::Bool(true);
    }

    fn put(&self, out: &mut Vec<u8>) {
        out.extend(b"/AcroForm<</Fields[");
        out.extend(&self.fields);
        out.push(b']');
        if !self.order.is_empty() {
            out.extend([b"/CO[", &self.order[..], b"]"].concat());
        }
        if let Some(look) = &self.look {
            out.extend(b"/DA");
            out.extend(look);
        }
        if self.needs_drawing {
            out.extend(b"/NeedAppearances true");
        }
        if !self.twin.is_empty() {
            out.extend(b"/XFA");
            out.extend(&self.twin);
        }
        out.extend(b"/DR<<");
        for (kind, named) in self.resources.iter().filter(|(_, named)| !named.is_empty()) {
            put_name(kind, out);
            out.extend(b"<<");
            for (name, resource) in named {
                put_name(name, out);
                out.extend(resource);
            }
            out.extend(b">>");
        }
        out.extend(b">>>>");
    }
}

fn free_name(name: &[u8], taken: &HashSet<Vec<u8>>) -> Vec<u8> {
    let is_wide = name.starts_with(b"\xFE\xFF");
    let numbered = (2..).map(|number| {
        let end = format!(" {number}").into_bytes();
        let end = if is_wide { end.into_iter().flat_map(|byte| [0, byte]).collect() } else { end };
        [name, &end].concat()
    });
    std::iter::once(name.to_vec()).chain(numbered).find(|name| !taken.contains(name)).unwrap_or_default()
}

/// What does not stay as it is.
#[derive(Default)]
struct Changes<'a> {
    instead: Option<&'a HashMap<u32, Rc<Instead>>>,
    is_light: bool,
    /// Its font and the words by the place of the page.
    unseen: Option<(Id, &'a HashMap<usize, Vec<Unseen>>)>,
}

/// Carries objects of one file over, each once, with new numbers.
struct Copier<'a, W> {
    source: &'a Source,
    writer: &'a mut Writer<W>,
    /// New numbers by old ones.
    ids: HashMap<u32, Id>,
    /// The wanted pages by their numbers.
    pages: HashSet<u32>,
    /// What stands on them, in their order.
    standing: Vec<u32>,
    /// The same, and the fields it belongs to.
    own: HashSet<u32>,
    /// Whether every page is wanted.
    is_whole: bool,
    is_alone: bool,
    /// What is left of the order for screen readers, when it is not all of it.
    order: Option<Kept>,
    /// Links on the web go on from here.
    base: Option<Rc<[u8]>>,
    /// Objects that have a number and are not written yet.
    waiting: Vec<(u32, Id)>,
    /// Objects that are not as they were.
    changed: HashMap<u32, Object>,
    /// What many pages have in common without a number of its own, by where it lies.
    shared: HashMap<*const HashMap<String, Object>, Id>,
    changes: &'a Changes<'a>,
    losses: Vec<String>,
}

impl<'a, W: Write> Copier<'a, W> {
    fn new(
        source: &'a Source,
        writer: &'a mut Writer<W>,
        ids: HashMap<u32, Id>,
        wanted: &[Wanted],
        is_alone: bool,
        changes: &'a Changes<'a>,
    ) -> Self {
        let file = &source.file;
        let pages: HashSet<_> = ids.keys().copied().collect();
        let is_whole = wanted.iter().map(|want| want.page).collect::<HashSet<_>>().len() == source.count();
        let standing = standing(file, wanted.iter().map(|want| &source.pages[want.page]));
        let mut own: HashSet<_> = standing.iter().copied().collect();
        for &number in &standing {
            let mut above = number;
            for _ in 0..MAX_DEPTH {
                let field = file.dict(Some(&Object::Reference(above)));
                let Some(Object::Reference(next)) = field.get("Parent") else { break };
                above = *next;
                own.insert(above);
            }
        }
        let order = if is_alone && !is_whole { source.order.get_or_init(|| Order::read(file)).on(file, &pages) } else { None };
        let changed = order.as_ref().map(|order| order.changed.clone()).unwrap_or_default();
        let base = file.entry(&file.dict(file.catalog().get("URI")), "Base");
        let base = if let (Object::String(base), false) = (base, is_alone) { Some(base) } else { None };
        let (waiting, shared, losses) = (Vec::new(), HashMap::new(), Vec::new());
        Self {
            source,
            writer,
            ids,
            pages,
            standing,
            own,
            is_whole,
            is_alone,
            order,
            base,
            waiting,
            changed,
            shared,
            changes,
            losses,
        }
    }

    fn lose(&mut self, what: &str) {
        if !self.losses.iter().any(|known| known == what) {
            self.losses.push(what.to_owned());
        }
    }

    /// Whether the object belongs to pages that nobody wants. It would bring all of them along.
    fn is_gone(&self, number: u32) -> bool {
        let source = self.source;
        let is_page_gone = source.tree.contains(&number) && !self.pages.contains(&number);
        let is_field = source.standing.contains(&number) || (!self.is_whole && source.fields.contains(&number));
        let is_unread = || self.order.as_ref().is_some_and(|order| !order.parts.contains(&number) && self.is_read(number));
        let is_undrawn = self.changes.is_light && source.undrawn.get().is_some_and(|undrawn| undrawn.contains(&number));
        is_page_gone || is_undrawn || (is_field && !self.own.contains(&number)) || is_unread()
    }

    /// Whether it is a part of the order for screen readers.
    fn is_read(&self, number: u32) -> bool {
        self.source.order.get().is_some_and(|order| order.has(number))
    }

    fn page(&mut self, want: &Wanted, tree: Id) -> io::Result<Vec<u8>> {
        let mut page = (*self.source.pages[want.page].dict).clone();
        // The tree is a new one, and the threads of articles run through pages that may not be there.
        page.remove("Parent");
        page.remove("B");
        let turned = self.source.file.entry(&page.clone().into(), "Rotate").number().unwrap_or(0.0) as i64;
        match (turned / 90 * 90 + i64::from(want.turns) * 90).rem_euclid(360) {
            0 => page.remove("Rotate"),
            angle => page.insert("Rotate".into(), Object::Number(angle as f64)),
        };
        page.insert("Type".into(), Object::Name("Page".into()));
        let mut body = b"<</Parent".to_vec();
        put_reference(tree, &mut body);
        if let Some((font, words)) = self.changes.unseen
            && let Some(words) = words.get(&want.page)
        {
            self.put_text(&mut page, font, words, &mut body)?;
        }
        if let Some(Object::Dict(resources)) = page.get("Resources").cloned() {
            page.remove("Resources");
            let known = self.shared.get(&Rc::as_ptr(&resources)).copied();
            let id = known.unwrap_or_else(|| self.writer.reserve());
            if known.is_none() {
                self.shared.insert(Rc::as_ptr(&resources), id);
                let told = self.told(&Object::Dict(resources));
                self.writer.fill(id, told)?;
            }
            body.extend(b"/Resources");
            put_reference(id, &mut body);
        }
        self.put_entries(&page.into(), &mut body);
        body.extend(b">>");
        Ok(body)
    }

    /// The text comes first: nothing on the page has changed the way things are written yet.
    fn put_text(&mut self, page: &mut HashMap<String, Object>, font: Id, words: &[Unseen], body: &mut Vec<u8>) -> io::Result<()> {
        let file = &self.source.file;
        let mut resources = (*file.dict(page.remove("Resources").as_ref())).clone();
        let fonts = (*file.dict(resources.remove("Font").as_ref())).clone();
        let mut name = "Unseen".to_owned();
        while fonts.contains_key(&name) {
            name.push('+');
        }
        body.extend(b"/Resources<<");
        self.put_entries(&resources.into(), body);
        body.extend(b"/Font<<");
        self.put_entries(&fonts.into(), body);
        put_name(&name, body);
        put_reference(font, body);
        body.extend(b">>>>");

        let content = self.writer.packed(&unseen::content(words, &name.replace('+', "#2B")));
        let content = self.writer.stream("/Filter/FlateDecode", &content)?;
        body.extend(b"/Contents[");
        put_reference(content, body);
        if let Some(whole) = page.remove("Contents") {
            match file.resolve(&whole) {
                Object::Array(parts) => parts.iter().for_each(|part| self.put(part, body)),
                _ => self.put(&whole, body),
            }
        }
        body.push(b']');
        Ok(())
    }

    /// Writes everything that has been named so far, and what that names in turn.
    fn drain(&mut self) -> io::Result<()> {
        while let Some((number, id)) = self.waiting.pop() {
            let changed = self.changed.remove(&number);
            let object = changed.unwrap_or_else(|| self.source.file.resolve(&Object::Reference(number)));
            let mut body = Vec::new();
            if let Some(new) = self.changes.instead.and_then(|instead| instead.get(&number)) {
                self.put_entries(&new.dict, &mut body);
                if let Some(mask) = &new.mask {
                    let mut entries = Vec::new();
                    self.put_entries(&mask.dict, &mut entries);
                    let mask = self.writer.stream(entries, &mask.data)?;
                    body.extend(b"/SMask");
                    put_reference(mask, &mut body);
                }
                self.writer.fill_stream(id, &body, &new.data)?;
            } else if let Object::Stream(stream) = &object {
                // The writer counts it.
                let mut dict = (*stream.dict).clone();
                dict.remove("Length");
                let raw = self.source.file.raw(stream);
                let is_loose = self.changes.is_light && !dict.contains_key("Filter") && what_it_is(&stream.dict) != "Metadata";
                let packed = is_loose.then(|| self.writer.packed(raw));
                if packed.is_some() {
                    dict.insert("Filter".into(), Object::Name("FlateDecode".into()));
                    dict.remove("DecodeParms");
                }
                self.put_entries(&dict.into(), &mut body);
                self.writer.fill_stream(id, &body, packed.as_deref().unwrap_or(raw))?;
            } else {
                self.put(&object, &mut body);
                self.writer.fill(id, &body)?;
            }
        }
        Ok(())
    }

    fn told(&mut self, object: &Object) -> Vec<u8> {
        let mut out = Vec::new();
        self.put(object, &mut out);
        out
    }

    fn put(&mut self, object: &Object, out: &mut Vec<u8>) {
        match object {
            // A stream always has a number of its own.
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
                for item in items.iter() {
                    if !matches!(item, Object::Reference(number) if self.is_gone(*number)) {
                        self.put(item, out);
                    }
                }
                out.push(b']');
            }
            Object::Dict(dict) => {
                out.extend(b"<<");
                self.put_entries(dict, out);
                out.extend(b">>");
            }
            Object::Reference(number) if self.is_gone(*number) => out.extend(b" null"),
            Object::Reference(number) => {
                let id = *self.ids.entry(*number).or_insert_with(|| {
                    let id = self.writer.reserve();
                    self.waiting.push((*number, id));
                    id
                });
                put_reference(id, out);
            }
        }
    }

    fn put_entries(&mut self, dict: &Dict, out: &mut Vec<u8>) {
        let mut entries: Vec<_> = dict.iter().collect();
        entries.sort_unstable_by_key(|(key, _)| *key);
        for (key, value) in entries {
            if let Some(value) = self.entry(dict, key, value) {
                put_name(key, out);
                self.put(&value, out);
            }
        }
    }

    /// What becomes of an entry in the new file; most stay as they are.
    fn entry(&mut self, dict: &Dict, key: &str, value: &Object) -> Option<Object> {
        let file = &self.source.file;
        let goes_to = |dict: &Dict| file.entry(dict, "S").name() == Some("GoTo");
        // Fonts and pictures may have any name, also one of these.
        let is_of = |whats: &[&str]| whats.contains(&what_it_is(dict));
        match key {
            "PieceInfo" if self.changes.is_light && is_of(&["Page", "Catalog", "XObject", "Form", "Image"]) => {
                self.lose("what its program kept in it for editing is not there");
                None
            }
            "Thumb" if self.changes.is_light && is_of(&["Page"]) => None,
            "StructParents" | "StructParent" if !self.is_alone => None,
            "Dest" if is_of(&["Link"]) => self.target(value),
            "OpenAction" if file.resolve(value).dict().is_none() => self.target(value),
            "URI" if self.base.is_some() && file.entry(dict, "S").name() == Some("URI") => {
                let link = file.resolve(value);
                let whole = self.base.iter().zip(link.string()).find(|(_, link)| !link.contains(&b':'));
                Some(whole.map_or(link.clone(), |(base, link)| Object::String([base, link].concat().into())))
            }
            "D" if goes_to(dict) => self.target(value),
            // Names a place in the order for screen readers.
            "SD" if goes_to(dict) && !self.is_alone => None,
            "A" | "OpenAction" => {
                let action = file.dict(Some(value));
                let is_lost = goes_to(&action) && self.target(action.get("D")?).is_none();
                (!is_lost).then(|| value.clone())
            }
            "V" if file.dict(Some(value)).contains_key("ByteRange") => {
                self.lose("the signature does not count any more, so it is not there");
                None
            }
            _ if matches!(value, Object::Reference(number) if self.is_gone(*number)) => None,
            _ => Some(value.clone()),
        }
    }

    /// The place a link leads to, without the name it may have; none when its page is not there.
    fn target(&mut self, place: &Object) -> Option<Object> {
        let (page, mut place) = self.source.target(place)?;
        let number = self.source.pages.get(page)?.number?;
        if !self.pages.contains(&number) {
            self.lose("links to pages that are not there were left out");
            return None;
        }
        place[0] = Object::Reference(number);
        Some(Object::Array(place.into()))
    }

    /// The topmost fields: all of them, or those whose boxes stand on the wanted pages.
    fn fields(&self, form: &Dict) -> Vec<u32> {
        let file = &self.source.file;
        let mut roots = Vec::new();
        if self.is_whole {
            roots.extend(numbers(&file.entry(form, "Fields")));
        }
        for &number in &self.standing {
            let mut field = file.dict(Some(&Object::Reference(number)));
            if file.entry(&field, "Subtype").name() != Some("Widget") {
                continue;
            }
            let mut root = number;
            for _ in 0..MAX_DEPTH {
                let Some(Object::Reference(above)) = field.get("Parent") else { break };
                (root, field) = (*above, file.dict(field.get("Parent")));
            }
            roots.push(root);
        }
        let mut seen = HashSet::new();
        roots.retain(|root| seen.insert(*root));
        roots
    }

    /// Where links from outside lead to. Links in the file do without the names.
    fn named_places(&mut self, places: &mut BTreeMap<Vec<u8>, Vec<u8>>) {
        let losses = self.losses.len();
        let source = self.source;
        for (name, place) in &source.named {
            if let (false, Some(place)) = (places.contains_key(name), self.target(place)) {
                let told = self.told(&place);
                places.insert(name.clone(), told);
            }
        }
        // A name for a page that nobody wants is no loss.
        self.losses.truncate(losses);
    }

    /// The lines of the table of contents from `first` on, without those that lead nowhere.
    fn marks(&mut self, first: Option<&Object>, depth: usize, seen: &mut HashSet<u32>) -> Vec<Mark> {
        let (mut marks, mut next) = (Vec::new(), first.cloned());
        while let Some(Object::Reference(number)) = next {
            if depth > MAX_DEPTH || !seen.insert(number) {
                break;
            }
            let line = self.source.file.dict(next.as_ref());
            let losses = self.losses.len();
            let targets: Vec<_> = [
                ("A", self.entry(&line, "A", line.get("A").unwrap_or(&Object::Null))),
                ("Dest", line.get("Dest").and_then(|place| self.target(place))),
            ]
            .into_iter()
            .filter_map(|(key, target)| Some((key, target.filter(|target| *target != Object::Null)?)))
            .collect();
            // A line of a page that nobody wants is no loss.
            self.losses.truncate(losses);
            let kids = self.marks(line.get("First"), depth + 1, seen);
            let is_heading = self.is_whole && ["A", "Dest"].iter().all(|key| !line.contains_key(*key));
            if !targets.is_empty() || !kids.is_empty() || is_heading {
                let mut entries = Vec::new();
                let looks = ["Title", "C", "F"].into_iter().filter_map(|key| Some((key, line.get(key)?.clone())));
                for (key, value) in looks.chain(targets) {
                    put_name(key, &mut entries);
                    self.put(&value, &mut entries);
                }
                let is_open = self.source.file.entry(&line, "Count").number().is_some_and(|count| count > 0.0);
                marks.push(Mark { entries, kids, is_open });
            }
            next = line.get("Next").cloned();
        }
        marks
    }

    /// What the file says of itself as a whole.
    fn about_itself(&mut self, out: &mut Vec<u8>, named: &mut Vec<u8>) {
        const CARRIED: [&str; 9] = [
            "Lang",
            "ViewerPreferences",
            "PageLayout",
            "PageMode",
            "OutputIntents",
            "URI",
            "OpenAction",
            "Metadata",
            "Extensions",
        ];
        const OF_THE_WHOLE: [&str; 7] = ["MarkInfo", "StructTreeRoot", "AF", "NeedsRendering", "AA", "Collection", "Legal"];
        let file = &self.source.file;
        let catalog = file.catalog();
        let is_marked = self.is_marked();
        let whole = OF_THE_WHOLE.into_iter().filter(|_| self.is_whole);
        for key in CARRIED.into_iter().filter(|key| !is_marked || *key != "Metadata").chain(whole).collect::<Vec<_>>() {
            if let Some(value) = catalog.get(key).and_then(|value| self.entry(&catalog, key, value)) {
                put_name(key, out);
                self.put(&value, out);
            }
        }
        if let Some(root) = self.order.as_ref().map(|order| Object::Dict(order.root.clone())) {
            out.extend(b"/MarkInfo<</Marked true>>/StructTreeRoot");
            self.put_order(&root, out);
        }
        let names = file.dict(catalog.get("Names"));
        if let Some(scripts) = names.get("JavaScript") {
            named.extend(b"/JavaScript");
            self.put(scripts, named);
        }
        if catalog.contains_key("AA") && !self.is_whole {
            self.lose("scripts in it are not there");
        }
        if let Some(attached) = names.get("EmbeddedFiles") {
            if self.is_whole {
                named.extend(b"/EmbeddedFiles");
                self.put(attached, named);
            } else {
                self.lose("files attached to it are not there");
            }
        }
    }

    /// The parts name their root, so it keeps its number.
    fn put_order(&mut self, root: &Object, out: &mut Vec<u8>) {
        match self.source.file.catalog().get("StructTreeRoot") {
            Some(reference @ Object::Reference(number)) => {
                self.changed.insert(*number, root.clone());
                self.put(reference, out);
            }
            _ => self.put(root, out),
        }
    }

    /// How the file wants its inks understood.
    fn print(&mut self) -> Option<Print> {
        let file = &self.source.file;
        let all = file.entry(&file.catalog(), "OutputIntents");
        let intents = all.array()?.iter().map(|intent| file.dict(Some(intent)));
        let (intent, profile) = intents
            .filter_map(|intent| {
                if let Object::Stream(profile) = file.entry(&intent, "DestOutputProfile") {
                    Some((intent, profile))
                } else {
                    None
                }
            })
            .next()?;
        let mut told = |dict: &Dict, without: &str| {
            let mut dict = (**dict).clone();
            dict.remove(without);
            let mut out = Vec::new();
            self.put_entries(&dict.into(), &mut out);
            out
        };
        let (entries, profile_entries) = (told(&intent, "DestOutputProfile"), told(&profile.dict, "Length"));
        Some(Print { entries, profile_entries, profile: file.raw(&profile).to_vec() })
    }

    /// Whether it says to keep to the rules of an archive or a print shop. This writer does not follow all of them.
    fn is_marked(&self) -> bool {
        let file = &self.source.file;
        let about = match file.entry(&file.catalog(), "Metadata") {
            Object::Stream(about) => file.unpack_stream(&about).unwrap_or_default(),
            _ => Vec::new(),
        };
        let words: [&[u8]; 2] = [b"pdfaid:part", b"GTS_PDFX"];
        words.iter().any(|word| find(&about, word).is_some())
            || file.dict(file.trailer().get("Info")).contains_key("GTS_PDFXVersion")
    }

    fn info(&mut self) -> io::Result<Option<Id>> {
        let file = &self.source.file;
        let mut info = (*file.dict(file.trailer().get("Info"))).clone();
        info.retain(|key, _| !key.starts_with("GTS_"));
        if info.is_empty() {
            return Ok(None);
        }
        let body = self.told(&Object::Dict(info.into()));
        self.writer.object(&body).map(Some)
    }

    fn miss_what_stays_behind(&mut self) {
        let file = &self.source.file;
        let catalog = file.catalog();
        if file.entry(&file.dict(catalog.get("MarkInfo")), "Marked") == Object::Bool(true) {
            self.lose("the reading order for screen readers is not there");
        }
        if file.dict(catalog.get("Names")).contains_key("EmbeddedFiles") {
            self.lose("files attached to it are not there");
        }
        if file.dict(catalog.get("Names")).contains_key("JavaScript") || catalog.contains_key("AA") {
            self.lose("scripts in it are not there");
        }
    }
}

/// `Page`, `Link`, `Form` and such.
fn what_it_is(dict: &Dict) -> &str {
    let told = |key: &str| if let Some(Object::Name(name)) = dict.get(key) { Some(&**name) } else { None };
    told("Subtype").or(told("Type")).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two pages, with everything that hangs together with others.
    const FILE: &str = "%PDF-1.6
1 0 obj <</Type/Catalog/Pages 2 0 R/Lang(tr)/MarkInfo<</Marked true>>/StructTreeRoot 10 0 R/AcroForm<</Fields[13 0 R]>>
 /Names<</Dests<</Kids[20 0 R]>>/EmbeddedFiles<</Names[(a.txt)21 0 R]>>>>/Outlines 30 0 R>> endobj
2 0 obj <</Type/Pages/Kids[3 0 R 4 0 R]/Count 2/MediaBox[0 0 200 100]/Rotate 90/Resources<</Font<</F#E7 9 0 R>>>>>> endobj
3 0 obj <</Type/Page/Parent 2 0 R/StructParents 0/Contents 8 0 R/Annots[5 0 R 6 0 R 14 0 R]>> endobj
4 0 obj <</Type/Page/Parent 2 0 R/Annots[7 0 R 15 0 R]/Second true>> endobj
5 0 obj <</Subtype/Link/P 3 0 R/Dest(here)>> endobj
6 0 obj <</Subtype/Link/A<</S/GoTo/D[4 0 R/Fit]>>>> endobj
7 0 obj <</Subtype/Link/Dest[0/Fit]>> endobj
8 0 obj <</Length 12>> stream
/F\u{0} 9 Tf () Tj
endstream endobj
9 0 obj <</Type/Font>> endobj
10 0 obj <</Type/StructTreeRoot/K[11 0 R 12 0 R]>> endobj
11 0 obj <</S/P/Pg 3 0 R/K 0>> endobj
12 0 obj <</S/P/Pg 4 0 R/K[0<</Type/OBJR/Obj 7 0 R>>]>> endobj
13 0 obj <</T(sign)/FT/Sig/V<</ByteRange[0 1 2 3]>>/Kids[14 0 R 15 0 R]>> endobj
14 0 obj <</Subtype/Widget/Parent 13 0 R/P 3 0 R>> endobj
15 0 obj <</Subtype/Widget/Parent 13 0 R/P 4 0 R>> endobj
20 0 obj <</Names[(here)<</D[3 0 R/XYZ 0 .1 0]>>]>> endobj
21 0 obj <</F(a.txt)>> endobj
22 0 obj <</Title(A)/GTS_PDFXVersion(X)>> endobj
30 0 obj <</First 31 0 R>> endobj
31 0 obj <</Title(One)/Dest[3 0 R/Fit]/Next 32 0 R/First 33 0 R/Count 1>> endobj
32 0 obj <</Title(Two)/Dest[4 0 R/Fit]/Next 31 0 R>> endobj
33 0 obj <</Title(In one)/A<</S/URI/URI(b)>>/First 31 0 R>> endobj
trailer <</Root 1 0 R/Info 22 0 R>>";

    fn taken(pages: &[usize], is_alone: bool) -> (File, Vec<String>) {
        let mut out = Vec::new();
        let mut book = Book::new(&mut out, pages.len()).unwrap();
        let source = Source::open(FILE.as_bytes().to_vec()).unwrap();
        let wanted: Vec<_> =
            pages.iter().enumerate().map(|(at, &page)| Wanted { at, page, turns: 1, straighten: false }).collect();
        let losses = book.take(&source, &wanted, is_alone, &|_| ControlFlow::Continue(())).unwrap();
        book.finish().unwrap();
        (File::open(out).unwrap(), losses)
    }

    /// What lies at the end of these keys and places, on from the catalogue.
    fn at(file: &File, path: &str) -> Object {
        path.split('/').fold(Object::Dict(file.catalog()), |object, step| match step.parse::<usize>() {
            Ok(place) => object.array().and_then(|items| items.get(place)).map_or(Object::Null, |item| file.resolve(item)),
            Err(_) => object.dict().map_or(Object::Null, |dict| file.entry(dict, step)),
        })
    }

    #[test]
    fn one_page_brings_only_what_is_its_own() {
        let (file, losses) = taken(&[0], true);
        assert_eq!(at(&file, "Pages/Count"), Object::Number(1.0));
        assert_eq!(at(&file, "Pages/Kids/0/Rotate"), Object::Number(180.0));
        assert_eq!(at(&file, "Pages/Kids/0/Annots/0/Dest/3"), Object::Number(0.1));
        assert_eq!(at(&file, "Pages/Kids/0/Annots/0/Dest/0"), at(&file, "Pages/Kids/0"));
        assert_eq!(at(&file, "Pages/Kids/0/Annots/1/A"), Object::Null);
        assert_eq!(at(&file, "AcroForm/Fields/0/Kids").array().unwrap().len(), 1);
        assert_eq!(at(&file, "AcroForm/Fields/0/V"), Object::Null);
        assert_eq!(at(&file, "StructTreeRoot/K").array().unwrap().len(), 1);
        assert_eq!(at(&file, "Names/EmbeddedFiles"), Object::Null);
        assert_eq!(at(&file, "Names/Dests/Names/0").string(), Some(&b"here"[..]));
        assert_eq!(at(&file, "Outlines/First/First/Title").string(), Some(&b"In one"[..]));
        assert_eq!(at(&file, "Outlines/First/Next"), Object::Null);
        assert_eq!(at(&file, "Outlines/Count"), Object::Number(2.0));
        assert_eq!(at(&file, "Pages/Kids/0/Resources/Font/F\u{F7E7}/Type").name(), Some("Font"));
        assert_eq!(file.dict(file.trailer().get("Info")).len(), 1);
        assert_eq!(
            losses,
            [
                "the signature does not count any more, so it is not there",
                "links to pages that are not there were left out",
                "it is no longer marked as PDF/A or PDF/X",
                "files attached to it are not there",
            ]
        );
    }

    #[test]
    fn a_page_among_others_says_what_stayed_behind() {
        let (file, losses) = taken(&[1, 0], false);
        assert_eq!(at(&file, "Pages/Kids/0/Second"), Object::Bool(true));
        assert_eq!(at(&file, "Pages/Kids/0/Annots/0/Dest/0"), at(&file, "Pages/Kids/1"));
        assert_eq!(at(&file, "Pages/Kids/1/Annots/1/A/D/0"), at(&file, "Pages/Kids/0"));
        assert_eq!(at(&file, "Pages/Kids/1/StructParents"), Object::Null);
        for lost in ["signature", "reading order", "attached", "PDF/A"] {
            assert_eq!(losses.iter().filter(|loss| loss.contains(lost)).count(), 1, "{lost}");
        }
        assert_eq!(losses.len(), 4);
    }

    #[test]
    fn fields_of_two_files_keep_apart() {
        let taken = HashSet::from([b"name".to_vec(), b"name 2".to_vec(), b"\xFE\xFF\0a".to_vec()]);
        assert_eq!(free_name(b"other", &taken), b"other");
        assert_eq!(free_name(b"name", &taken), b"name 3");
        assert_eq!(free_name(b"\xFE\xFF\0a", &taken), b"\xFE\xFF\0a\0 \x002");
    }
}
