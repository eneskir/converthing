//! Rich text, as WordPad and many old programs write it.

mod read;
mod write;

pub use read::{of_font as letters_of_font, read};
pub use write::write;
