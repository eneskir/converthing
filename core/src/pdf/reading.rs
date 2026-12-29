//! The order for screen readers of a file, and what is left of it on some of its pages.

use std::collections::{HashMap, HashSet};

use crate::pdf::file::File;
use crate::pdf::object::{Dict, Object};

/// A heading, a paragraph or such.
struct Part {
    number: u32,
    dict: Dict,
    /// The place of the part it lies in. That one always comes first.
    above: Option<usize>,
    items: Vec<Item>,
}

enum Item {
    /// Something drawn on the page of this number.
    Mark {
        page: Option<u32>,
        told: Object,
    },
    Part(u32),
}

#[derive(Default)]
pub struct Order {
    parts: Vec<Part>,
    numbers: HashSet<u32>,
    /// Leads from what is drawn to the parts it belongs to, with their numbers.
    ways: Vec<(Object, Object, Vec<u32>)>,
}

/// What some pages keep of it.
pub struct Kept {
    pub parts: HashSet<u32>,
    /// Parts of which only some lies on these pages, as they are now.
    pub changed: HashMap<u32, Object>,
    pub root: Dict,
}

impl Order {
    pub fn read(file: &File) -> Self {
        let root = file.dict(file.catalog().get("StructTreeRoot"));
        let mut order = Self::default();
        let mut waiting: Vec<_> = kids(file, &root).into_iter().map(|kid| (kid, None)).collect();
        while let Some((kid, above)) = waiting.pop() {
            let Object::Reference(number) = kid else { continue };
            if !order.numbers.insert(number) {
                continue;
            }
            let dict = file.dict(Some(&kid));
            let own_page = page(&dict);
            let mut items = Vec::new();
            for item in kids(file, &dict) {
                let inside = file.dict(Some(&item));
                let is_mark = matches!(file.entry(&inside, "Type").name(), Some("MCR" | "OBJR"));
                match item {
                    Object::Reference(number) if !is_mark => {
                        items.push(Item::Part(number));
                        waiting.push((item, Some(order.parts.len())));
                    }
                    told => items.push(Item::Mark { page: page(&inside).or(own_page), told }),
                }
            }
            order.parts.push(Part { number, dict, above, items });
        }
        for (key, value) in file.leaves(root.get("ParentTree"), "Nums") {
            let to = match file.resolve(&value) {
                Object::Array(parts) => numbers(&parts).collect(),
                _ => numbers(std::slice::from_ref(&value)).collect(),
            };
            order.ways.push((key, value, to));
        }
        order
    }

    pub fn has(&self, number: u32) -> bool {
        self.numbers.contains(&number)
    }

    /// `None` when nothing in the order lies on these pages.
    pub fn on(&self, file: &File, pages: &HashSet<u32>) -> Option<Kept> {
        let is_here = |item: &Item| matches!(item, Item::Mark { page, .. } if page.is_none_or(|page| pages.contains(&page)));
        let mut is_kept: Vec<_> = self.parts.iter().map(|part| part.items.iter().any(is_here)).collect();
        for (place, part) in self.parts.iter().enumerate().rev() {
            if let (true, Some(above)) = (is_kept[place], part.above) {
                is_kept[above] = true;
            }
        }
        let kept = || self.parts.iter().zip(&is_kept).filter(|(_, is_kept)| **is_kept).map(|(part, _)| part);
        let parts: HashSet<_> = kept().map(|part| part.number).collect();
        if parts.is_empty() {
            return None;
        }
        let mut changed = HashMap::new();
        for part in kept() {
            let left: Vec<_> = part
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::Mark { told, .. } => is_here(item).then(|| told.clone()),
                    Item::Part(number) => parts.contains(number).then_some(Object::Reference(*number)),
                })
                .collect();
            if left.len() < part.items.len() {
                let mut dict = (*part.dict).clone();
                dict.insert("K".into(), Object::Array(left.into()));
                changed.insert(part.number, Object::Dict(dict.into()));
            }
        }
        let mut root = (*file.dict(file.catalog().get("StructTreeRoot"))).clone();
        root.remove("IDTree");
        let ways = self.ways.iter().filter(|(.., to)| to.iter().any(|number| parts.contains(number)));
        let ways: Vec<_> = ways.flat_map(|(key, value, _)| [key.clone(), value.clone()]).collect();
        root.insert(
            "ParentTree".into(),
            Object::Dict([("Nums".to_owned(), Object::Array(ways.into()))].into_iter().collect::<HashMap<_, _>>().into()),
        );
        Some(Kept { parts, changed, root: root.into() })
    }
}

fn kids(file: &File, dict: &Dict) -> Vec<Object> {
    let Some(kids) = dict.get("K") else { return Vec::new() };
    match file.resolve(kids) {
        Object::Array(kids) => kids.to_vec(),
        Object::Null => Vec::new(),
        _ => vec![kids.clone()],
    }
}

fn page(dict: &Dict) -> Option<u32> {
    if let Some(Object::Reference(number)) = dict.get("Pg") { Some(*number) } else { None }
}

fn numbers(items: &[Object]) -> impl Iterator<Item = u32> {
    items.iter().filter_map(|item| if let Object::Reference(number) = item { Some(*number) } else { None })
}
