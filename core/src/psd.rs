//! Writes layered PSD files of 8 bits, following Adobe's published file format specification.

use std::io::Write;
use std::thread;

use crate::document::{Blend, Document, Group, Layer, Loss, Node, PixelSource, Raster, Rect, path_of};
use crate::error::{Error, Result};

const LONGEST_SIDE: u32 = 30_000;
const LARGEST_FILE: usize = i32::MAX as usize;

const RESOLUTION: u16 = 1005;
const ICC_PROFILE: u16 = 1039;

const ALPHA_LOCKED: u8 = 1;
pub const HIDDEN: u8 = 1 << 1;
const HAS_BIT_4: u8 = 1 << 3;
const NO_PIXELS: u8 = 1 << 4;
const MASK_DISABLED: u8 = 1 << 1;
const MASK_OUTSIDE: u8 = 255;

const GROUP_OPEN: u32 = 1;
const GROUP_CLOSED: u32 = 2;
const GROUP_START: u32 = 3;
const PASS_THROUGH: &[u8; 4] = b"pass";

const NO_PREVIEW: &str = "the file has no flattened picture, so the preview is white; the layers are complete";
const OLD_PREVIEW: &str =
    "the preview is white, because the one of the file still shows what was left out; the layers are complete";

/// Works out every length first, so the pixels go to `out` without another copy in memory.
pub fn write(document: &Document, source: &impl PixelSource, out: &mut impl Write) -> Result<Vec<Loss>> {
    let mut layers = Layers { source, stack: Stack::default(), losses: Vec::new() };
    let merged = layers.merged_picture(document)?;
    layers.background(document)?;
    layers.nodes(&document.nodes, "")?;

    let frame = Frame {
        width: document.width,
        height: document.height,
        is_ink: false,
        dots_an_inch: document.dpi,
        is_clear: merged.len() == 4,
        merged,
    };
    frame.write(&layers.stack, document.icc_profile.as_deref(), out)?;
    Ok(layers.losses)
}

/// Everything of a document but its layers.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// Four inks, or light in three colours.
    pub is_ink: bool,
    pub dots_an_inch: f64,
    /// The channels of the picture of all layers together.
    pub merged: Vec<Packed>,
    /// Whether the last of them tells how solid the picture is.
    pub is_clear: bool,
}

impl Frame {
    pub fn write(&self, stack: &Stack, profile: Option<&[u8]>, out: &mut impl Write) -> Result<()> {
        const RGB: u16 = 3;
        const CMYK: u16 = 4;
        if self.width.max(self.height) > LONGEST_SIDE {
            return Err(Error::Unsupported(format!("a PSD wider or taller than {LONGEST_SIDE} pixels")));
        }
        let count = i16::try_from(stack.count).map_err(|_| Error::Unsupported("more than 32,767 layers".into()))?;
        let unpadded = 2 + stack.records.len() + stack.pixels.iter().map(Vec::len).sum::<usize>();
        let layer_info = unpadded.next_multiple_of(4);

        let mut head = Vec::new();
        head.extend(b"8BPS");
        put_u16(&mut head, 1);
        head.extend([0; 6]);
        put_u16(&mut head, self.merged.len() as u16);
        put_u32(&mut head, self.height);
        put_u32(&mut head, self.width);
        put_u16(&mut head, 8);
        put_u16(&mut head, if self.is_ink { CMYK } else { RGB });
        put_u32(&mut head, 0);
        put_block(&mut head, &resources(self.dots_an_inch, profile))?;

        let merged_size: usize = self.merged.iter().map(|channel| channel.row_lengths.len() + channel.rows.len()).sum();
        if head.len() + layer_info + merged_size + 32 > LARGEST_FILE {
            return Err(Error::Unsupported("a PSD over 2 GB".into()));
        }
        put_u32(&mut head, layer_info as u32 + 8);
        put_u32(&mut head, layer_info as u32);
        head.extend((if self.is_clear { -count } else { count }).to_be_bytes());

        out.write_all(&head)?;
        out.write_all(&stack.records)?;
        for channel in &stack.pixels {
            out.write_all(channel)?;
        }
        out.write_all(&[0; 4][..layer_info - unpadded])?;
        let no_global_mask = [0; 4];
        out.write_all(&no_global_mask)?;

        out.write_all(&1u16.to_be_bytes())?;
        for channel in &self.merged {
            out.write_all(&channel.row_lengths)?;
        }
        for channel in &self.merged {
            out.write_all(&channel.rows)?;
        }
        Ok(())
    }
}

struct Layers<'a, S> {
    source: &'a S,
    stack: Stack,
    losses: Vec<Loss>,
}

/// Layers from the bottom up.
#[derive(Default)]
pub struct Stack {
    records: Vec<u8>,
    pixels: Vec<Vec<u8>>,
    count: usize,
}

pub struct Record<'a> {
    pub name: &'a str,
    /// Top, left, bottom and right.
    pub sides: [i32; 4],
    pub blend: &'static [u8; 4],
    pub opacity: u8,
    pub clipped: bool,
    pub flags: u8,
    /// Which side of a group it is.
    divider: Option<u32>,
    /// Channel number and its bytes, the packing number included.
    pub channels: Vec<(i16, Vec<u8>)>,
    /// What newer versions of Photoshop know of it.
    pub more: Vec<([u8; 4], Vec<u8>)>,
}

/// Where a mask lies, and what it is.
pub struct Mask {
    /// Top, left, bottom and right.
    pub sides: [i32; 4],
    pub outside: u8,
    pub flags: u8,
}

impl<'a> Record<'a> {
    pub fn layer(
        name: &'a str,
        sides: [i32; 4],
        (blend, opacity): (&'static [u8; 4], u8),
        channels: Vec<(i16, Vec<u8>)>,
    ) -> Self {
        Self { name, sides, blend, opacity, clipped: false, flags: HAS_BIT_4, divider: None, channels, more: Vec::new() }
    }

    fn mark(name: &'a str, divider: u32, look: (&'static [u8; 4], u8), flags: u8, channels: Vec<(i16, Vec<u8>)>) -> Self {
        let layer = Self::layer(name, [0; 4], look, channels);
        Self { flags: HAS_BIT_4 | NO_PIXELS | flags, divider: Some(divider), ..layer }
    }

    pub fn with(self, more: Vec<([u8; 4], Vec<u8>)>) -> Self {
        Self { more, ..self }
    }

    /// Goes before the layers of a group. The channels of both of its marks are empty.
    pub fn start_of_group(channels: Vec<(i16, Vec<u8>)>) -> Self {
        Self::mark("</Layer group>", GROUP_START, (b"norm", 255), 0, channels)
    }

    /// Goes after the layers of a group. A group without a look of its own lets each layer mix with what lies below it.
    pub fn group(name: &'a str, look: Option<(&'static [u8; 4], u8)>, flags: u8, channels: Vec<(i16, Vec<u8>)>) -> Self {
        Self::mark(name, GROUP_CLOSED, look.unwrap_or((PASS_THROUGH, 255)), flags, channels)
    }
}

impl<S: PixelSource> Layers<'_, S> {
    fn lost(&mut self, layer: &str, what: &str) {
        self.losses.push(Loss { layer: layer.to_owned(), what: what.to_owned() });
    }

    /// The flattened picture for viewers that do not draw layers; four channels if any of it is transparent.
    fn merged_picture(&mut self, document: &Document) -> Result<Vec<Packed>> {
        let canvas = Rect { left: 0, top: 0, width: document.width, height: document.height };
        let composite = if document.is_whole { self.source.composite()? } else { None };
        let merged = match composite {
            Some(composite) => composite.spread(document.width, document.height),
            None => {
                self.lost("", if document.is_whole { NO_PREVIEW } else { OLD_PREVIEW });
                vec![[255; 4]; canvas.area()]
            }
        };
        let transparent = merged.iter().any(|p| p[3] < 255);
        Ok(pack_channels(&merged, document.width, if transparent { &[0, 1, 2, 3] } else { &[0, 1, 2] }))
    }

    fn background(&mut self, document: &Document) -> Result<()> {
        let rect = Rect { left: 0, top: 0, width: document.width, height: document.height };
        let [r, g, b] = document.background.rgb;
        let pixels = vec![[r, g, b, 255]; rect.area()];
        self.stack.add(
            Record {
                name: "Background",
                sides: sides(rect),
                blend: b"norm",
                opacity: 255,
                clipped: false,
                flags: HAS_BIT_4 | if document.background.visible { 0 } else { HIDDEN },
                divider: None,
                channels: colour_channels(&Raster { rect, pixels }),
                more: Vec::new(),
            },
            None,
        )
    }

    /// PSD lists layers from the bottom up; a group is a start mark, its layers, then the group itself.
    fn nodes(&mut self, nodes: &[Node], path: &str) -> Result<()> {
        for node in nodes.iter().rev() {
            let path = path_of(path, node);
            match node {
                Node::Group(group) => self.group(group, &path)?,
                Node::Layer(layer) => self.layer(layer, &path)?,
            }
        }
        Ok(())
    }

    fn group(&mut self, group: &Group, path: &str) -> Result<()> {
        if group.clipped {
            self.lost(path, "the group is a clipping mask; Photoshop may show it without the clipping");
        }
        let channels = || colour_channels(&Raster::empty());
        self.stack.add(Record::start_of_group(channels()), None)?;
        self.nodes(&group.children, path)?;
        let divider = if group.collapsed { GROUP_CLOSED } else { GROUP_OPEN };
        let flags = if group.visible { 0 } else { HIDDEN };
        let mark = Record::mark(&group.name, divider, (PASS_THROUGH, group.opacity), flags, channels());
        self.stack.add(Record { clipped: group.clipped, ..mark }, None)
    }

    fn layer(&mut self, layer: &Layer, path: &str) -> Result<()> {
        if let Some(difference) = drawn_differently(layer.blend) {
            self.lost(path, difference);
        }
        let raster = self.source.layer(&layer.pixels)?;
        let channels = colour_channels(&raster);
        let mut mask = None;
        if let Some(source) = &layer.mask {
            let raster = self.source.mask(&source.pixels)?.trimmed(|p| p[0] == MASK_OUTSIDE);
            let packed = pack_channels(&raster.pixels, raster.rect.width, &[0]).remove(0).with_header();
            let flags = if source.visible { 0 } else { MASK_DISABLED };
            mask = Some((Mask { sides: sides(raster.rect), outside: MASK_OUTSIDE, flags }, packed));
        }
        let mut flags = HAS_BIT_4;
        if layer.alpha_locked {
            flags |= ALPHA_LOCKED;
        }
        if !layer.visible {
            flags |= HIDDEN;
        }
        let record = Record::layer(&layer.name, sides(raster.rect), (layer.blend.key(), layer.opacity), channels);
        self.stack.add(Record { clipped: layer.clipped, flags, ..record }, mask)
    }
}

impl Stack {
    /// The dots of the mask are packed, the packing number included.
    pub fn add(&mut self, mut record: Record, mask: Option<(Mask, Vec<u8>)>) -> Result<()> {
        const MASK: i16 = -2;
        self.count += 1;
        let mask = mask.map(|(mask, dots)| {
            record.channels.push((MASK, dots));
            mask
        });
        let out = &mut self.records;
        put_sides(out, record.sides);
        put_u16(out, record.channels.len() as u16);
        for (channel, bytes) in record.channels {
            out.extend(channel.to_be_bytes());
            put_u32(out, length(&bytes)?);
            self.pixels.push(bytes);
        }
        out.extend(b"8BIM");
        out.extend(record.blend);
        out.extend([record.opacity, record.clipped as u8, record.flags, 0]);

        let mut extra = Vec::new();
        match mask {
            Some(Mask { sides, outside, flags }) => {
                put_u32(&mut extra, 20);
                put_sides(&mut extra, sides);
                extra.extend([outside, flags, 0, 0]);
            }
            None => put_u32(&mut extra, 0),
        }
        put_u32(&mut extra, 0);
        put_short_name(&mut extra, record.name);
        put_tag(&mut extra, b"luni", &unicode_name(record.name))?;
        put_tag(&mut extra, b"lyid", &(self.count as u32).to_be_bytes())?;
        if let Some(divider) = record.divider {
            let mut body = divider.to_be_bytes().to_vec();
            if divider != GROUP_START {
                body.extend(b"8BIM");
                body.extend(record.blend);
            }
            put_tag(&mut extra, b"lsct", &body)?;
        }
        for (name, body) in &record.more {
            put_tag(&mut extra, name, body)?;
        }
        put_block(out, &extra)
    }
}

/// Measured by drawing sample files with Adobe's formulas and comparing with Procreate's own picture.
fn drawn_differently(blend: Blend) -> Option<&'static str> {
    match blend {
        Blend::Hue | Blend::Saturation => {
            Some("the blend mode is kept, but Photoshop draws it with stronger colours than Procreate in some places")
        }
        Blend::Darken => Some("the blend mode is kept, but Photoshop draws it differently where nothing lies underneath"),
        _ => None,
    }
}

fn resources(dots_an_inch: f64, profile: Option<&[u8]>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut resolution = Vec::new();
    for unit_of_length in [1, 1] {
        put_u32(&mut resolution, (dots_an_inch * 65536.0).round() as u32);
        put_u16(&mut resolution, 1);
        put_u16(&mut resolution, unit_of_length);
    }
    let mut put = |id: u16, body: &[u8]| {
        out.extend(b"8BIM");
        put_u16(&mut out, id);
        put_u16(&mut out, 0);
        put_u32(&mut out, body.len() as u32);
        out.extend(body);
        out.resize(out.len().next_multiple_of(2), 0);
    };
    put(RESOLUTION, &resolution);
    if let Some(profile) = profile {
        put(ICC_PROFILE, profile);
    }
    out
}

/// Rows of one channel.
#[derive(Default)]
pub struct Packed {
    row_lengths: Vec<u8>,
    rows: Vec<u8>,
}

impl Packed {
    fn put_row(&mut self, row: &[u8]) {
        let start = self.rows.len();
        pack_bits(row, &mut self.rows);
        put_u16(&mut self.row_lengths, (self.rows.len() - start) as u16);
    }

    /// Rows of `width` dots out of dots of `step` bytes each, of which it takes the byte `at`.
    pub fn put(&mut self, width: usize, dots: &[u8], at: usize, step: usize, change: impl Fn(u8) -> u8) {
        let mut row = Vec::with_capacity(width);
        for dots in dots.chunks_exact(width.max(1) * step) {
            row.clear();
            row.extend(dots.iter().skip(at).step_by(step).map(|byte| change(*byte)));
            self.put_row(&row);
        }
    }

    /// As a layer holds it, the packing number included.
    pub fn with_header(self) -> Vec<u8> {
        if self.rows.is_empty() {
            return vec![0, 0];
        }
        [&[0, 1], &self.row_lengths[..], &self.rows].concat()
    }
}

fn colour_channels(raster: &Raster<4>) -> Vec<(i16, Vec<u8>)> {
    let packed = pack_channels(&raster.pixels, raster.rect.width, &[3, 0, 1, 2]);
    [-1, 0, 1, 2].into_iter().zip(packed.into_iter().map(Packed::with_header)).collect()
}

fn pack_channels<const C: usize>(pixels: &[[u8; C]], width: u32, channels: &[usize]) -> Vec<Packed> {
    let pack = |channel: usize| {
        let mut packed = Packed::default();
        let mut row = Vec::with_capacity(width as usize);
        for pixels in pixels.chunks_exact(width.max(1) as usize) {
            row.clear();
            row.extend(pixels.iter().map(|p| p[channel]));
            packed.put_row(&row);
        }
        packed
    };
    thread::scope(|scope| {
        let running: Vec<_> = channels.iter().map(|&channel| scope.spawn(move || pack(channel))).collect();
        running.into_iter().map(|r| r.join().expect("packing does not panic")).collect()
    })
}

/// PackBits: a run of 3 to 128 equal bytes, or 1 to 128 bytes as they are.
fn pack_bits(row: &[u8], out: &mut Vec<u8>) {
    let run_at = |at: usize| row[at..].iter().take(128).take_while(|&&b| b == row[at]).count();
    let mut at = 0;
    while at < row.len() {
        let run = run_at(at);
        if run >= 3 {
            out.extend([(257 - run) as u8, row[at]]);
            at += run;
            continue;
        }
        let start = at;
        while at < row.len() && at - start < 128 && !(at + 2 < row.len() && row[at] == row[at + 1] && row[at] == row[at + 2]) {
            at += 1;
        }
        out.push((at - start - 1) as u8);
        out.extend(&row[start..at]);
    }
}

fn length(bytes: &[u8]) -> Result<u32> {
    u32::try_from(bytes.len()).map_err(|_| Error::Unsupported("a PSD over 2 GB".into()))
}

fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend(value.to_be_bytes());
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend(value.to_be_bytes());
}

fn sides(rect: Rect) -> [i32; 4] {
    [rect.top, rect.left, rect.bottom(), rect.right()].map(|side| side as i32)
}

fn put_sides(out: &mut Vec<u8>, sides: [i32; 4]) {
    sides.into_iter().for_each(|side| out.extend(side.to_be_bytes()));
}

fn put_block(out: &mut Vec<u8>, body: &[u8]) -> Result<()> {
    put_u32(out, length(body)?);
    out.extend(body);
    Ok(())
}

fn put_tag(out: &mut Vec<u8>, key: &[u8; 4], body: &[u8]) -> Result<()> {
    out.extend(b"8BIM");
    out.extend(key);
    put_block(out, body)
}

/// The name old programs read; the full name goes into the `luni` tag.
fn put_short_name(out: &mut Vec<u8>, name: &str) {
    let short: Vec<u8> = name.chars().take(255).map(|c| if c.is_ascii() { c as u8 } else { b'?' }).collect();
    let start = out.len();
    out.push(short.len() as u8);
    out.extend(short);
    out.resize(start + (out.len() - start).next_multiple_of(4), 0);
}

fn unicode_name(name: &str) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let mut out = Vec::new();
    put_u32(&mut out, units.len() as u32);
    units.into_iter().for_each(|unit| put_u16(&mut out, unit));
    out.resize(out.len().next_multiple_of(4), 0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unpack_bits(mut packed: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        while let [head, rest @ ..] = packed {
            if *head < 128 {
                let (bytes, rest) = rest.split_at(*head as usize + 1);
                out.extend(bytes);
                packed = rest;
            } else {
                out.extend(vec![rest[0]; 257 - *head as usize]);
                packed = &rest[1..];
            }
        }
        out
    }

    #[test]
    fn pack_bits_comes_back_whole() {
        let mixed: Vec<u8> = (0..1000u32).map(|i| if i % 300 < 140 { 7 } else { (i * 37 % 251) as u8 }).collect();
        for row in [vec![], vec![1], vec![5, 5], vec![9; 128], vec![9; 129], vec![9; 131], vec![1, 2, 2, 2, 3], mixed] {
            let mut packed = Vec::new();
            pack_bits(&row, &mut packed);
            assert_eq!(unpack_bits(&packed), row);
        }
    }
}
