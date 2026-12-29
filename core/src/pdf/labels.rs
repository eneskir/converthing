//! What readers call the pages: `i`, `ii`, `1`, `A-1`.

use std::rc::Rc;

use crate::pdf::file::File;
use crate::pdf::object::{Dict, Object};
use crate::pdf::write::{put_name, put_number, put_string};

#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    style: Option<Rc<str>>,
    before: Option<Rc<[u8]>>,
    number: f64,
}

/// Each with the place of the page from which on it counts.
pub struct Labels(Vec<(usize, Dict)>);

impl Labels {
    pub fn read(file: &File) -> Self {
        let leaves = file.leaves(file.catalog().get("PageLabels"), "Nums");
        let mut from: Vec<_> = leaves
            .iter()
            .filter_map(|(page, label)| Some((file.resolve(page).number()? as usize, file.dict(Some(label)))))
            .collect();
        from.sort_by_key(|(page, _)| *page);
        Self(from)
    }

    pub fn of(&self, file: &File, page: usize) -> Option<Label> {
        let (first, dict) = &self.0[..self.0.partition_point(|(first, _)| *first <= page)].last()?;
        let style = if let Object::Name(style) = file.entry(dict, "S") { Some(style) } else { None };
        let before = if let Object::String(before) = file.entry(dict, "P") { Some(before) } else { None };
        Some(Label { style, before, number: file.entry(dict, "St").number().unwrap_or(1.0) + (page - first) as f64 })
    }
}

/// The entry of the catalogue, if any page has a name of its own. The others are counted.
pub fn put(labels: &[Option<Label>], out: &mut Vec<u8>) {
    if labels.iter().all(Option::is_none) {
        return;
    }
    out.extend(b"/PageLabels<</Nums[");
    let mut next: Option<Label> = None;
    for (page, label) in labels.iter().enumerate() {
        let counted = || Label { style: Some("D".into()), before: None, number: page as f64 + 1.0 };
        let mut label = label.clone().unwrap_or_else(counted);
        if next.as_ref() != Some(&label) {
            put_number(page as f64, out);
            out.extend(b"<<");
            if let Some(style) = &label.style {
                put_name("S", out);
                put_name(style, out);
            }
            if let Some(before) = &label.before {
                put_name("P", out);
                put_string(before, out);
            }
            put_name("St", out);
            out.push(b' ');
            put_number(label.number, out);
            out.extend(b">>");
        }
        label.number += 1.0;
        next = Some(label);
    }
    out.extend(b"]>>");
}
