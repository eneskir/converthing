//! Procreate files: a ZIP with an NSKeyedArchiver property list and one folder of tiles per layer.

mod keyed;
mod lz4;
mod lzo;
mod read;
mod tiles;
mod zip;

pub use read::Procreate;
