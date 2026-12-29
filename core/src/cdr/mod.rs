//! Writes CorelDRAW drawings, version 17 (CorelDRAW X7 of 2014), which that release and later ones open.
//!
//! The layout of every record was read from a file CorelDRAW 2019 saved and checked against the public format notes of
//! TraceDraw (github.com/tracedraw/tracedraw, docs/cdr-format.md). `bench/cdr_check.py` repeats that comparison.

mod bitmap;
mod objects;
mod package;
pub mod read;
mod record;
mod style;
mod tables;
mod tree;

use std::io::Write;

use crate::error::{Error, Result};
use crate::vector::Drawing;

const VERSION: u16 = 17;

/// Version times 100, as the records hold it.
const VERSION_CODE: u16 = VERSION * 100;

/// Points to file units of 1/254000 inch.
fn units(points: f64) -> i32 {
    (points * UNITS_PER_POINT).round() as i32
}

pub use style::whole_dashes;

const UNITS_PER_POINT: f64 = 254_000.0 / 72.0;

pub fn write(drawing: &Drawing, out: &mut impl Write) -> Result<()> {
    if drawing.pages.is_empty() {
        return Err(Error::Unsupported("a drawing without pages".into()));
    }
    let (written, content) = objects::write_pages(drawing)?;
    let pages = (1..=content.pages.len()).map(|number| format!("page{number}.dat"));
    let mut names: Vec<_> = ["data1.dat".to_owned(), "masterPage.dat".to_owned()].into_iter().chain(pages).collect();
    let pictures = if written.images.is_empty() { None } else { Some(bitmap::table(&written.images)) };
    let first = usize::from(pictures.is_some());
    let [format, version, document] = tables::document(drawing, &written, content.clips);
    let mut nodes = vec![(first, format), (first, version)];
    // Their file comes first, and yet the table follows the version in the tree.
    if let Some(table) = pictures {
        names.insert(0, "Bitmaps.dat".to_owned());
        nodes.push((0, table));
    }
    nodes.push((first, document));
    nodes.extend((first + 1..).zip([content.master_page].into_iter().chain(content.pages)));
    let content = tree::pack(names, &nodes)?;
    package::write(drawing, &written, &content, out)
}
