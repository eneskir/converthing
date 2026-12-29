//! Joins the tiles of one layer and turns them the way the picture is shown.

use std::thread;

use super::zip::Archive;
use super::{lz4, lzo};
use crate::document::{Raster, Rect};
use crate::error::{Error, Result, damaged};

pub struct Tile {
    pub column: u32,
    pub row: u32,
    pub packing: Packing,
    pub entry: String,
}

#[derive(Clone, Copy)]
pub enum Packing {
    Lzo,
    Lz4,
}

impl Tile {
    /// Splits `<layer id>/<column>~<row>.<chunk or lz4>` into the layer id and the tile.
    pub fn parse(entry: &str) -> Option<(&str, Self)> {
        let (layer, file) = entry.rsplit_once('/')?;
        let (place, extension) = file.rsplit_once('.')?;
        let packing = match extension {
            "chunk" => Packing::Lzo,
            "lz4" => Packing::Lz4,
            _ => return None,
        };
        let (column, row) = place.split_once('~')?;
        let tile = Self { column: column.parse().ok()?, row: row.parse().ok()?, packing, entry: entry.to_owned() };
        Some((layer, tile))
    }
}

/// How a point of the shown picture maps to the stored one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Turn {
    swap_axes: bool,
    flip_x: bool,
    flip_y: bool,
}

impl Turn {
    /// Stored rows run from the bottom of the canvas to its top; `orientation` then turns the canvas.
    pub fn new(orientation: i64, flipped_horizontally: bool, flipped_vertically: bool) -> Result<Self> {
        let (swap_axes, flip_x, flip_y) = match orientation {
            1 => (false, false, true),
            2 => (false, true, false),
            3 => (true, true, true),
            4 => (true, false, false),
            other => return Err(Error::Unsupported(format!("canvas orientation {other}"))),
        };
        Ok(Self { swap_axes, flip_x: flip_x ^ flipped_horizontally, flip_y: flip_y ^ flipped_vertically })
    }
}

#[derive(Clone, Copy)]
pub struct Canvas {
    /// Size as stored, before the turn.
    pub width: u32,
    pub height: u32,
    pub tile_size: u32,
    pub turn: Turn,
}

impl Canvas {
    pub fn shown_size(self) -> (u32, u32) {
        if self.turn.swap_axes { (self.height, self.width) } else { (self.width, self.height) }
    }

    fn tile_rect(self, tile: &Tile) -> Option<Rect> {
        let left = tile.column.checked_mul(self.tile_size)?;
        let top = tile.row.checked_mul(self.tile_size)?;
        Some(Rect {
            left,
            top,
            width: self.width.checked_sub(left)?.min(self.tile_size),
            height: self.height.checked_sub(top)?.min(self.tile_size),
        })
        .filter(|r| r.area() > 0)
    }

    fn shown_rect(self, stored: Rect) -> Rect {
        let left = if self.turn.flip_x { self.width - stored.right() } else { stored.left };
        let top = if self.turn.flip_y { self.height - stored.bottom() } else { stored.top };
        if self.turn.swap_axes {
            Rect { left: top, top: left, width: stored.height, height: stored.width }
        } else {
            Rect { left, top, width: stored.width, height: stored.height }
        }
    }

    /// The smallest raster that holds all the tiles; places without a tile are `blank`.
    pub fn join<const C: usize>(self, archive: &Archive, tiles: &[Tile], blank: [u8; C]) -> Result<Raster<C>> {
        let mut placed = Vec::with_capacity(tiles.len());
        for tile in tiles {
            let Some(rect) = self.tile_rect(tile) else {
                return damaged(format!("tile {} lies outside the canvas", tile.entry));
            };
            placed.push((tile, rect));
        }
        let Some(stored) = placed.iter().map(|(_, rect)| *rect).reduce(around) else {
            return Ok(Raster::empty());
        };
        let shown = self.shown_rect(stored);
        let mut pixels = vec![blank; shown.area()];

        let threads = thread::available_parallelism().map_or(1, usize::from);
        for batch in placed.chunks(threads) {
            let unpacked: Vec<Result<Vec<u8>>> = thread::scope(|scope| {
                let running: Vec<_> =
                    batch.iter().map(|&(tile, rect)| scope.spawn(move || unpack(archive, tile, rect.area() * C))).collect();
                running.into_iter().map(|r| r.join().unwrap_or_else(|_| damaged("a tile could not be read"))).collect()
            });
            for (bytes, &(_, rect)) in unpacked.into_iter().zip(batch) {
                self.place(&bytes?, rect, shown, &mut pixels);
            }
        }
        Ok(Raster { rect: shown, pixels })
    }

    fn place<const C: usize>(self, bytes: &[u8], stored: Rect, shown: Rect, pixels: &mut [[u8; C]]) {
        let (tile, _) = bytes.as_chunks::<C>();
        let target = self.shown_rect(stored);
        for y in 0..target.height {
            let start = (target.top - shown.top + y) as usize * shown.width as usize + (target.left - shown.left) as usize;
            for (x, out) in (0..target.width).zip(&mut pixels[start..]) {
                let (u, v) = if self.turn.swap_axes { (y, x) } else { (x, y) };
                let u = if self.turn.flip_x { stored.width - 1 - u } else { u };
                let v = if self.turn.flip_y { stored.height - 1 - v } else { v };
                *out = tile[v as usize * stored.width as usize + u as usize];
            }
        }
    }
}

fn around(a: Rect, b: Rect) -> Rect {
    let (left, top) = (a.left.min(b.left), a.top.min(b.top));
    Rect { left, top, width: a.right().max(b.right()) - left, height: a.bottom().max(b.bottom()) - top }
}

fn unpack(archive: &Archive, tile: &Tile, length: usize) -> Result<Vec<u8>> {
    let packed = archive.read(&tile.entry, length * 2 + 65536)?;
    match tile.packing {
        Packing::Lzo => lzo::unpack(&packed, length),
        Packing::Lz4 => lz4::unpack(&packed, length),
    }
}
