//! Reads the drawings that Windows programs exchange (EMF and WMF), by way of an SVG.

mod bytes;
mod dib;
mod draw;
mod emf;
mod state;
mod wmf;
mod words;

use crate::error::Result;

const NUMBERED: &str = "text whose font is not on this computer left out";

pub fn is_emf(head: &[u8]) -> bool {
    emf::is_one(head)
}

pub fn is_wmf(head: &[u8]) -> bool {
    wmf::is_one(head)
}

/// The drawing as an SVG, and what is missing in it.
pub fn as_svg(data: &[u8]) -> Result<(String, Vec<String>)> {
    if is_emf(data) { emf::as_svg(data) } else { wmf::as_svg(data) }
}
