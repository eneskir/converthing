//! Excel workbooks, as the published standard (ISO/IEC 29500) has them.

mod read;
mod write;

pub use read::read;
pub use write::write;
