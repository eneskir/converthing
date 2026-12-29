//! What a file says about its own parts: which are headings, lists and tables, and in which order they are read.

use std::collections::{HashMap, HashSet};

use super::Source;
use super::file::File;
use super::font::text_string;
use super::object::{Dict, Object};
use super::sheet::places;

/// A heading, a paragraph, a table or such.
#[derive(Debug, Default)]
pub struct Part {
    /// By the names of the standard, such as `H1` and `P`.
    pub role: String,
    /// What a picture shows, in words.
    pub words: String,
    /// Where it stands on its page, as the file measures that.
    pub place: Option<[f64; 4]>,
    /// The page it begins on.
    pub page: Option<usize>,
    pub across: usize,
    pub down: usize,
    pub kids: Vec<Kid>,
}

#[derive(Debug)]
pub enum Kid {
    Part(Part),
    /// What is painted on a page under a number.
    Mark {
        page: usize,
        number: u32,
    },
}

struct Reader<'a> {
    file: &'a File,
    roles: Dict,
    pages: HashMap<u32, usize>,
    seen: HashSet<u32>,
}

/// The parts in their order, or nothing when the file says nothing of them.
pub fn parts(source: &Source) -> Vec<Part> {
    let file = &source.file;
    let root = file.dict(file.catalog().get("StructTreeRoot"));
    let mut reader = Reader { file, roles: file.dict(root.get("RoleMap")), pages: places(source), seen: HashSet::new() };
    let kids = reader.kids(&root, None, 0);
    kids.into_iter().filter_map(|kid| if let Kid::Part(part) = kid { Some(part) } else { None }).collect()
}

impl Reader<'_> {
    fn role(&self, name: &str) -> String {
        const STANDARD: [&str; 9] = ["P", "H", "L", "LI", "Table", "TR", "TD", "TH", "Figure"];
        let mut role = name.to_owned();
        // Word calls what runs over and below its pages a part of the text.
        if matches!(name, "Artifact" | "Header" | "Footer") {
            return "Artifact".to_owned();
        }
        for _ in 0..8 {
            let is_known = STANDARD.contains(&role.as_str())
                || role
                    .strip_prefix('H')
                    .is_some_and(|level| level.len() == 1 && level.chars().all(|sign| sign.is_ascii_digit()));
            match self.file.entry(&self.roles, &role).name() {
                Some(next) if !is_known && next != role => role = next.to_owned(),
                _ => break,
            }
        }
        role
    }

    fn page(&self, dict: &Dict) -> Option<usize> {
        if let Some(Object::Reference(number)) = dict.get("Pg") { self.pages.get(number).copied() } else { None }
    }

    fn kids(&mut self, dict: &Dict, page: Option<usize>, depth: usize) -> Vec<Kid> {
        /// Hostile files go down without an end.
        const DEEPEST: usize = 100;
        if depth > DEEPEST {
            return Vec::new();
        }
        let kids = match dict.get("K").map(|kids| (kids.clone(), self.file.resolve(kids))) {
            None => Vec::new(),
            Some((_, Object::Array(kids))) => kids.to_vec(),
            Some((kid, _)) => vec![kid],
        };
        kids.iter().filter_map(|kid| self.kid(kid, page, depth)).collect()
    }

    fn kid(&mut self, kid: &Object, page: Option<usize>, depth: usize) -> Option<Kid> {
        if matches!(kid, Object::Reference(number) if !self.seen.insert(*number)) {
            return None;
        }
        let told = self.file.resolve(kid);
        if let Some(number) = told.number() {
            return Some(Kid::Mark { page: page?, number: number as u32 });
        }
        let dict = told.dict()?;
        let page = self.page(dict).or(page);
        match self.file.entry(dict, "Type").name() {
            // Numbers of an object that is drawn on the page are its own.
            Some("MCR") if !dict.contains_key("Stm") => {
                let number = self.file.entry(dict, "MCID").number()?;
                return Some(Kid::Mark { page: page?, number: number as u32 });
            }
            Some("MCR" | "OBJR") => return None,
            _ => {}
        }
        let says = |key: &str| self.file.entry(dict, key).string().map(text_string).unwrap_or_default();
        let role = self.role(self.file.entry(dict, "S").name().unwrap_or_default());
        let place = self.attribute(dict, |one| <[f64; 4]>::try_from(self.file.numbers(one.get("BBox")?)).ok());
        let (across, down) = (self.span(dict, "ColSpan"), self.span(dict, "RowSpan"));
        let part = Part { role, words: says("Alt"), place, page, across, down, kids: Vec::new() };
        let kids = self.kids(dict, page, depth + 1);
        Some(Kid::Part(Part { kids, ..part }))
    }

    /// How many columns or rows a cell takes.
    fn span(&self, dict: &Dict, key: &str) -> usize {
        const MOST: f64 = 1000.0;
        self.attribute(dict, |one| self.file.entry(one, key).number()).unwrap_or(1.0).clamp(1.0, MOST) as usize
    }

    /// What the first of the notes about a part says that says it at all.
    fn attribute<T>(&self, dict: &Dict, of: impl Fn(&Dict) -> Option<T>) -> Option<T> {
        let of = |object: &Object| of(&self.file.dict(Some(object)));
        match self.file.entry(dict, "A") {
            Object::Array(all) => all.iter().find_map(of),
            Object::Null => None,
            one => of(&one),
        }
    }
}
