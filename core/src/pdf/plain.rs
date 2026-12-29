//! Makes a plain PDF of an Illustrator file: its pages as they are, without what only Illustrator reads.

use std::collections::HashMap;
use std::io::Write;

use crate::error::{Error, Result};
use crate::pdf::{Book, Source, Wanted};

/// Layers, inks and overprint stay, because nothing on the pages is drawn anew. Says what was left behind.
pub fn plain(data: Vec<u8>, out: impl Write) -> Result<Vec<String>> {
    let source = Source::open(data)?;
    if source.is_excuse() {
        return Err(Error::NoDrawing);
    }
    let wanted: Vec<_> = (0..source.count()).map(|page| Wanted { at: page, page, turns: 0, straighten: false }).collect();
    let mut book = Book::new(out, source.count())?;
    let mut losses = book.take_changed(&source, &wanted, &HashMap::new(), true)?;
    losses.extend(book.finish()?);
    Ok(losses)
}
