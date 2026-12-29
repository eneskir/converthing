//! What Illustrator keeps for itself in a PDF file, beside the pages that other programs see.

use std::collections::HashSet;

use crate::error::Result;
use crate::pdf::file::File;
use crate::pdf::limits::Limits;
use crate::pdf::object::{Dict, Object};
use crate::pdf::{Choices, LayerStates, Leaf, collect_pages, only_excuses, paint};
use crate::vector::{Item, Page};

/// The dictionary with the parts of Illustrator's own data, of the first page that has one.
fn private(file: &File, pages: &[Leaf]) -> Option<Dict> {
    let of_page = |page: &Leaf| {
        let programs = file.dict(page.dict.get("PieceInfo"));
        let own = file.dict(file.dict(programs.get("Illustrator")).get("Private"));
        own.contains_key("AIPrivateData1").then_some(own)
    };
    pages.iter().find_map(of_page)
}

/// Whether the pages show nothing, or only that Illustrator kept the drawing for itself.
fn show_nothing(file: &File, pages: &[Leaf]) -> bool {
    let limits = Limits::new();
    pages.iter().all(|page| {
        is_short(file, &page.dict)
            && paint(file, &page.dict, &LayerStates::default(), &limits, Choices::default())
                .is_ok_and(|(painted, _)| is_blank(&painted) || only_excuses(&painted))
    })
}

/// An excuse is short, and it takes long to paint a real page with its pictures.
fn is_short(file: &File, page: &Dict) -> bool {
    const LONGEST: usize = 1 << 16;
    let mut parts = match file.entry(page, "Contents") {
        Object::Array(parts) => parts.to_vec(),
        whole => vec![whole],
    };
    parts.extend(file.dict(file.dict(page.get("Resources")).get("XObject")).values().cloned());
    let length = |part: &Object| if let Object::Stream(part) = file.resolve(part) { part.data.len() } else { 0 };
    parts.iter().map(length).sum::<usize>() < LONGEST
}

fn is_blank(page: &Page) -> bool {
    fn is_empty(items: &[Item]) -> bool {
        items.iter().all(|item| match item {
            Item::Group(items) => is_empty(items),
            Item::Clip(clip) => is_empty(&clip.items),
            Item::Shape(_) | Item::Picture(_) | Item::Text(_) => false,
        })
    }
    page.layers.iter().all(|layer| is_empty(&layer.items))
}

/// Whether the drawing is in the file for Illustrator alone.
pub fn is_kept_back(data: Vec<u8>) -> Result<bool> {
    let file = File::open(data)?;
    let pages = collect_pages(&file, &mut HashSet::new());
    Ok(private(&file, &pages).is_some() && show_nothing(&file, &pages))
}

/// Illustrator's own data of the drawing, all parts joined.
pub fn data(file: Vec<u8>) -> Result<Option<Vec<u8>>> {
    let file = File::open(file)?;
    let pages = collect_pages(&file, &mut HashSet::new());
    let Some(own) = private(&file, &pages) else { return Ok(None) };
    file.check_copying()?;
    let mut all = Vec::new();
    for number in 1.. {
        let Object::Stream(part) = file.entry(&own, &format!("AIPrivateData{number}")) else { break };
        all.extend(file.unpack_stream(&part)?);
    }
    Ok(Some(all))
}
