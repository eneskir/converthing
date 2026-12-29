//! Documents of Word, without Word.

mod read;
mod write;

pub use read::{formula, read};
pub use write::{Ready, WIDE_TABLES, size_of, widths, write};

/// The number of the first tie of a part that is not one of its styles and lists.
const OWN_TIES: usize = 10;
