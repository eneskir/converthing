//! Documents of LibreOffice and its relatives (OpenDocument 1.3), without a program of Office.

mod read;
mod write;

pub use read::{read, read_slides};
pub use write::{spaced, write};
