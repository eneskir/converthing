//! JPEG 2000 pictures, by themselves or in a JP2 file (ITU-T T.800).

mod block;
mod tile;

use crate::error::{Error, Result, damaged};
pub(super) use block::{Arithmetic, Context, STATES};
use tile::Tile;

/// Samples of all channels together; each takes several bytes while the picture is read.
const MOST_SAMPLES: usize = 1 << 28;

pub struct Picture {
    pub width: usize,
    pub height: usize,
    /// The colours in their order.
    pub colors: Vec<Channel>,
    pub opacity: Option<Channel>,
    /// Whether the colours were mixed with black where the picture is clear.
    pub is_mixed: bool,
    /// Whether the data ends before the picture does.
    pub is_cut: bool,
}

#[derive(Clone)]
pub struct Channel {
    pub bits: u32,
    pub samples: Vec<u16>,
}

impl Channel {
    pub fn most(&self) -> u16 {
        ((1_u32 << self.bits) - 1) as u16
    }

    /// The samples as numbers up to 255.
    pub fn levels(&self) -> Vec<u8> {
        let most = u32::from(self.most()).max(1);
        self.samples.iter().map(|value| ((u32::from(*value) * 255 + most / 2) / most) as u8).collect()
    }
}

/// How one channel is coded.
#[derive(Clone, Default)]
struct Coding {
    levels: usize,
    /// Powers of two.
    block_size: (u32, u32),
    style: u8,
    is_exact: bool,
    /// Powers of two for each resolution; the largest there are when the file names none.
    precincts: Vec<(u32, u32)>,
}

/// How coarse the numbers of each band are.
#[derive(Clone, Default)]
struct Steps {
    guard: u32,
    /// Only the first is given and the others follow from it.
    are_derived: bool,
    /// Exponent and fraction.
    list: Vec<(u32, u32)>,
}

/// Part of the packets, in an order of their own.
#[derive(Clone)]
struct Progression {
    order: u8,
    layers: usize,
    resolutions: std::ops::Range<usize>,
    components: std::ops::Range<usize>,
}

struct Component {
    bits: u32,
    /// Every how many pixels it has a sample.
    step: (usize, usize),
}

/// What the main header says, or a tile about itself.
#[derive(Clone, Default)]
struct Rules {
    order: u8,
    layers: usize,
    mixes_colors: bool,
    has_starts: bool,
    has_ends: bool,
    coding: Option<Coding>,
    own_coding: Vec<Option<Coding>>,
    steps: Option<Steps>,
    own_steps: Vec<Option<Steps>>,
    /// Bits by which the region of interest was lifted.
    lifts: Vec<u32>,
    progressions: Vec<Progression>,
}

/// Where a rectangle lies: left, top, right, bottom.
type Area = [usize; 4];

/// Numbers with the highest byte first.
struct Bytes<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Bytes<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    fn number(&mut self, length: usize) -> Result<usize> {
        let Some(bytes) = self.data.get(self.at..self.at + length) else { return damaged("a JPEG 2000 header that breaks off") };
        self.at += length;
        Ok(bytes.iter().fold(0, |sum, byte| sum << 8 | usize::from(*byte)))
    }

    fn left(&self) -> usize {
        self.data.len() - self.at
    }
}

/// What the file around the picture says.
#[derive(Default)]
struct Wrapper<'a> {
    codes: Option<&'a [u8]>,
    /// The number of a colour space the standard lists.
    space: Option<usize>,
    /// Colours of a palette by channel.
    palette: Vec<Channel>,
    /// For each channel: where it comes from, and the column of the palette when it goes through one.
    sources: Vec<(usize, Option<usize>)>,
    /// Channel, kind and the colour it belongs to.
    kinds: Vec<(usize, usize, usize)>,
}

impl<'a> Wrapper<'a> {
    fn read(data: &'a [u8]) -> Result<Self> {
        let mut this = Self::default();
        if data.starts_with(&[0xFF, 0x4F]) {
            this.codes = Some(data);
        } else {
            this.boxes(data)?;
        }
        Ok(this)
    }

    fn boxes(&mut self, data: &'a [u8]) -> Result<()> {
        let mut at = 0;
        while at + 8 <= data.len() && self.codes.is_none() {
            let mut head = Bytes { data, at };
            let length = head.number(4)?;
            let kind = &data[at + 4..at + 8];
            head.number(4)?;
            let length = match length {
                0 => data.len() - at,
                1 => head.number(8)?,
                length => length,
            };
            let start = head.at;
            let end = at.saturating_add(length).min(data.len());
            if end < start {
                return damaged("a JPEG 2000 file with a part of no length");
            }
            let content = &data[start..end];
            match kind {
                b"jp2h" => self.boxes(content)?,
                b"jp2c" => self.codes = Some(content),
                b"colr" if self.space.is_none() && content.first() == Some(&1) => {
                    self.space = Bytes { data: content, at: 3 }.number(4).ok()
                }
                b"pclr" => self.read_palette(content)?,
                b"cmap" => {
                    self.sources = content
                        .chunks_exact(4)
                        .map(|part| (usize::from(part[0]) << 8 | usize::from(part[1]), (part[2] == 1).then_some(part[3].into())))
                        .collect();
                }
                b"cdef" => {
                    let number = |part: &[u8]| usize::from(part[0]) << 8 | usize::from(part[1]);
                    let kinds = content.get(2..).unwrap_or_default().chunks_exact(6);
                    self.kinds = kinds.map(|part| (number(part), number(&part[2..]), number(&part[4..]))).collect();
                }
                _ => {}
            }
            at = end;
        }
        Ok(())
    }

    fn read_palette(&mut self, content: &[u8]) -> Result<()> {
        let mut bytes = Bytes::new(content);
        let (count, columns) = (bytes.number(2)?, bytes.number(1)?);
        for _ in 0..columns {
            let bits = (bytes.number(1)? & 0x7F) as u32 + 1;
            if bits > 16 {
                return Err(Error::Unsupported("a JPEG 2000 palette with more than 16 bits".into()));
            }
            self.palette.push(Channel { bits, samples: Vec::new() });
        }
        for _ in 0..count {
            for channel in &mut self.palette {
                channel.samples.push(bytes.number(channel.bits.div_ceil(8) as usize)? as u16);
            }
        }
        Ok(())
    }
}

/// `wanted` is the number of colours in the space that the PDF gives; without one the picture says it by itself.
pub fn decode(data: &[u8], wanted: Option<usize>) -> Result<Picture> {
    let wrapper = Wrapper::read(data)?;
    let Some(codes) = wrapper.codes else { return damaged("a JPEG 2000 file without a picture") };
    let (width, height, mut channels, is_cut) = decode_codes(codes)?;

    // The PDF may bring a palette of its own.
    if !wrapper.palette.is_empty() && wanted != Some(channels.len()) {
        let through = |(from, column): &(usize, Option<usize>)| {
            let channel = channels.get(*from)?;
            let Some(column) = column else { return Some(channel.clone()) };
            let table = wrapper.palette.get(*column)?;
            let last = table.samples.len().checked_sub(1)?;
            let samples = channel.samples.iter().map(|value| table.samples[usize::from(*value).min(last)]).collect();
            Some(Channel { bits: table.bits, samples })
        };
        let Some(found) = wrapper.sources.iter().map(through).collect() else {
            return damaged("a JPEG 2000 picture whose palette does not fit it");
        };
        channels = found;
    }

    let mut colors: Vec<_> = (0..channels.len()).collect();
    let mut opacity = None;
    let mut is_mixed = false;
    for (channel, kind, _) in wrapper.kinds.iter().filter(|(_, kind, _)| *kind != 0) {
        colors.retain(|color| color != channel);
        if matches!(kind, 1 | 2) && *channel < channels.len() {
            (opacity, is_mixed) = (Some(*channel), *kind == 2);
        }
    }
    let place = |color: &usize| wrapper.kinds.iter().find(|(channel, ..)| channel == color).map_or(*color, |(.., place)| *place);
    colors.sort_by_key(place);
    // Nothing says what further channels hold; the first of them is the usual place for opacity.
    let count = wanted.unwrap_or(match colors.len() {
        2 => 1,
        count => count.min(if wrapper.space == Some(CMYK) { 4 } else { count }),
    });
    if colors.len() < count {
        return damaged("a JPEG 2000 picture with fewer colours than the file says");
    }
    if colors.len() > count {
        opacity = opacity.or(Some(colors[count]));
        colors.truncate(count);
    }
    let opacity = opacity.map(|channel| channels[channel].clone());
    let mut colors: Vec<_> = colors
        .into_iter()
        .map(|color| std::mem::replace(&mut channels[color], Channel { bits: 1, samples: Vec::new() }))
        .collect();
    if let ([light, blue, red], Some(LIGHT_AND_COLOR)) = (&mut colors[..], wrapper.space) {
        to_rgb(light, blue, red);
    }
    Ok(Picture { width, height, colors, opacity, is_mixed, is_cut })
}

/// Numbers of colour spaces in the standard.
const CMYK: usize = 12;
const LIGHT_AND_COLOR: usize = 18;

fn to_rgb(light: &mut Channel, blue: &mut Channel, red: &mut Channel) {
    let most = f32::from(light.most());
    let middle = |channel: &Channel| (1_u32 << (channel.bits - 1)) as f32;
    let middles = (middle(blue), middle(red));
    for ((y, b), r) in light.samples.iter_mut().zip(&mut blue.samples).zip(&mut red.samples) {
        let rgb = from_light_and_color(f32::from(*y), f32::from(*b) - middles.0, f32::from(*r) - middles.1);
        [*y, *b, *r] = rgb.map(|value| value.round().clamp(0.0, most) as u16);
    }
}

fn from_light_and_color(light: f32, blue: f32, red: f32) -> [f32; 3] {
    [light + 1.402 * red, light - 0.344_136 * blue - 0.714_136 * red, light + 1.772 * blue]
}

/// Marks between the parts of the coded picture.
mod mark {
    pub const SIZE: usize = 0xFF51;
    pub const CODING: usize = 0xFF52;
    pub const OWN_CODING: usize = 0xFF53;
    pub const STEPS: usize = 0xFF5C;
    pub const OWN_STEPS: usize = 0xFF5D;
    pub const LIFT: usize = 0xFF5E;
    pub const PROGRESSION: usize = 0xFF5F;
    pub const PACKED_HEADS: usize = 0xFF60;
    pub const PACKED_TILE_HEADS: usize = 0xFF61;
    pub const TILE: usize = 0xFF90;
    pub const DATA: usize = 0xFF93;
    pub const END: usize = 0xFFD9;
}

struct Frame {
    area: Area,
    tile_size: (usize, usize),
    tile_start: (usize, usize),
    components: Vec<Component>,
}

impl Frame {
    fn read(bytes: &mut Bytes) -> Result<Self> {
        bytes.number(2)?;
        let mut next = || bytes.number(4);
        let (right, bottom, left, top) = (next()?, next()?, next()?, next()?);
        let tile_size = (next()?, next()?);
        let tile_start = (next()?, next()?);
        let count = bytes.number(2)?;
        if left >= right || top >= bottom || tile_size.0 == 0 || tile_size.1 == 0 || count == 0 {
            return damaged("a JPEG 2000 picture without a size");
        }
        if tile_start.0 > left || tile_start.1 > top || tile_start.0 + tile_size.0 <= left || tile_start.1 + tile_size.1 <= top {
            return damaged("a JPEG 2000 picture whose first tile lies outside");
        }
        if ((right - left) * (bottom - top)).saturating_mul(count) > MOST_SAMPLES {
            return Err(Error::Unsupported("a JPEG 2000 picture over 268 million samples".into()));
        }
        let mut components = Vec::new();
        for _ in 0..count {
            let depth = bytes.number(1)?;
            let step = (bytes.number(1)?, bytes.number(1)?);
            let bits = (depth & 0x7F) as u32 + 1;
            if step.0 == 0 || step.1 == 0 {
                return damaged("a JPEG 2000 picture with a channel of no size");
            }
            if bits > 16 {
                return Err(Error::Unsupported("a JPEG 2000 picture with more than 16 bits".into()));
            }
            components.push(Component { bits, step });
        }
        Ok(Self { area: [left, top, right, bottom], tile_size, tile_start, components })
    }

    fn columns(&self) -> usize {
        (self.area[2] - self.tile_start.0).div_ceil(self.tile_size.0)
    }

    fn tile_count(&self) -> usize {
        self.columns() * (self.area[3] - self.tile_start.1).div_ceil(self.tile_size.1)
    }

    fn tile_area(&self, index: usize) -> Area {
        let (column, row) = (index % self.columns(), index / self.columns());
        let left = self.tile_start.0 + column * self.tile_size.0;
        let top = self.tile_start.1 + row * self.tile_size.1;
        let [x0, y0, x1, y1] = self.area;
        [left.max(x0), top.max(y0), (left + self.tile_size.0).min(x1), (top + self.tile_size.1).min(y1)]
    }
}

/// The part of the samples of a channel that belongs to an area of the picture.
fn part_of(area: Area, step: (usize, usize)) -> Area {
    [area[0].div_ceil(step.0), area[1].div_ceil(step.1), area[2].div_ceil(step.0), area[3].div_ceil(step.1)]
}

impl Rules {
    fn new(count: usize) -> Self {
        Self { own_coding: vec![None; count], own_steps: vec![None; count], lifts: vec![0; count], ..Self::default() }
    }

    /// Reads one part of a header. What stands in the head of a tile counts more than all from the main one.
    fn take(&mut self, kind: usize, bytes: &mut Bytes, is_in_tile: bool) -> Result<()> {
        let count = self.lifts.len();
        let number_length = if count < 257 { 1 } else { 2 };
        let component = |bytes: &mut Bytes| match bytes.number(number_length)? {
            index if index < count => Ok(index),
            _ => damaged("a JPEG 2000 header about a channel that is not there"),
        };
        match kind {
            mark::CODING => {
                let flags = bytes.number(1)?;
                (self.has_starts, self.has_ends) = (flags & 2 != 0, flags & 4 != 0);
                self.order = bytes.number(1)? as u8;
                self.layers = bytes.number(2)?;
                self.mixes_colors = bytes.number(1)? != 0;
                self.coding = Some(Coding::read(bytes, flags & 1 != 0)?);
                if is_in_tile {
                    self.own_coding.fill(None);
                }
            }
            mark::OWN_CODING => {
                let index = component(bytes)?;
                let flags = bytes.number(1)?;
                self.own_coding[index] = Some(Coding::read(bytes, flags & 1 != 0)?);
            }
            mark::STEPS => {
                self.steps = Some(Steps::read(bytes)?);
                if is_in_tile {
                    self.own_steps.fill(None);
                }
            }
            mark::OWN_STEPS => {
                let index = component(bytes)?;
                self.own_steps[index] = Some(Steps::read(bytes)?);
            }
            mark::LIFT => {
                let index = component(bytes)?;
                bytes.number(1)?;
                self.lifts[index] = bytes.number(1)? as u32;
            }
            mark::PROGRESSION => {
                while bytes.left() >= 5 + 2 * number_length {
                    let from = (bytes.number(1)?, bytes.number(number_length)?);
                    let layers = bytes.number(2)?;
                    let resolutions = from.0..bytes.number(1)?;
                    // 0 stands for 256 here.
                    let end = match bytes.number(number_length)? {
                        0 => count,
                        end => end.min(count),
                    };
                    let order = bytes.number(1)? as u8;
                    self.progressions.push(Progression { order, layers, resolutions, components: from.1..end });
                }
            }
            mark::PACKED_HEADS | mark::PACKED_TILE_HEADS => {
                return Err(Error::Unsupported("a JPEG 2000 picture with the heads of its packets apart".into()));
            }
            _ => {}
        }
        Ok(())
    }

    fn coding(&self, component: usize) -> Option<&Coding> {
        self.own_coding[component].as_ref().or(self.coding.as_ref())
    }

    fn steps(&self, component: usize) -> Option<&Steps> {
        self.own_steps[component].as_ref().or(self.steps.as_ref())
    }
}

impl Coding {
    fn read(bytes: &mut Bytes, has_precincts: bool) -> Result<Self> {
        let levels = bytes.number(1)?;
        let block_size = (bytes.number(1)? as u32 + 2, bytes.number(1)? as u32 + 2);
        let style = bytes.number(1)? as u8;
        let is_exact = bytes.number(1)? == 1;
        if levels > 32 || block_size.0 > 10 || block_size.1 > 10 || block_size.0 + block_size.1 > 12 {
            return damaged("a JPEG 2000 picture with blocks of an impossible size");
        }
        let mut precincts = vec![(15, 15); levels + 1];
        if has_precincts {
            for (index, precinct) in precincts.iter_mut().enumerate() {
                let sizes = bytes.number(1)? as u32;
                *precinct = (sizes & 15, sizes >> 4);
                // Halves of a precinct belong to the bands of all but the first resolution.
                if index > 0 && (precinct.0 == 0 || precinct.1 == 0) {
                    return damaged("a JPEG 2000 picture with precincts of no size");
                }
            }
        }
        Ok(Self { levels, block_size, style, is_exact, precincts })
    }
}

impl Steps {
    fn read(bytes: &mut Bytes) -> Result<Self> {
        let style = bytes.number(1)?;
        let mut list = Vec::new();
        while bytes.left() > 0 {
            if style & 31 == 0 {
                list.push((bytes.number(1)? as u32 >> 3, 0));
            } else if bytes.left() == 1 {
                break;
            } else {
                let step = bytes.number(2)? as u32;
                list.push((step >> 11, step & 0x7FF));
            }
        }
        if list.is_empty() {
            return damaged("a JPEG 2000 picture without steps");
        }
        Ok(Self { guard: style as u32 >> 5, are_derived: style & 31 == 1, list })
    }

    /// Exponent and fraction for a band, counted from the coarsest, of a resolution.
    fn of(&self, resolution: usize, band: usize) -> Option<(u32, u32)> {
        if self.are_derived {
            let (exponent, fraction) = self.list[0];
            return Some((exponent.checked_sub(resolution.saturating_sub(1) as u32)?, fraction));
        }
        self.list.get(band).copied()
    }
}

/// A tile while its parts are gathered.
struct Gathered {
    rules: Rules,
    data: Vec<u8>,
    has_progressions: bool,
}

fn decode_codes(data: &[u8]) -> Result<(usize, usize, Vec<Channel>, bool)> {
    let mut frame: Option<Frame> = None;
    let mut rules = Rules::default();
    let mut tiles: Vec<Option<Gathered>> = Vec::new();
    // The tile whose head is read, where its part ends, and whether it is the last.
    let mut open: Option<(usize, usize)> = None;
    let mut is_cut = true;
    let mut at = 2;
    while let Some(found) = data.get(at..at + 2) {
        let kind = usize::from(found[0]) << 8 | usize::from(found[1]);
        if kind == mark::END {
            is_cut = false;
            break;
        }
        if kind == mark::DATA {
            let Some((index, end)) = open.take() else { return damaged("JPEG 2000 data outside a tile") };
            let end = if end == 0 { data.len() } else { end };
            let start = (at + 2).min(data.len());
            let reaches = end.clamp(start, data.len());
            if let Some(tile) = &mut tiles[index] {
                tile.data.extend_from_slice(&data[start..reaches]);
            }
            if end >= data.len() {
                // Some programs leave out the mark at the end.
                is_cut = end > data.len();
                break;
            }
            at = reaches;
            continue;
        }
        if kind < 0xFF00 {
            break;
        }
        let Some(length) = data.get(at + 2..at + 4).map(|length| usize::from(length[0]) << 8 | usize::from(length[1])) else {
            break;
        };
        let Some(content) = data.get(at + 4..(at + 2 + length).max(at + 4)) else { break };
        let mut bytes = Bytes::new(content);
        match (kind, &frame) {
            (mark::SIZE, None) => {
                let read = Frame::read(&mut bytes)?;
                rules = Rules::new(read.components.len());
                tiles.resize_with(read.tile_count().min(1 << 16), || None);
                frame = Some(read);
            }
            (_, None) => return damaged("a JPEG 2000 picture that does not start with its size"),
            (mark::TILE, _) => {
                let (index, length) = (bytes.number(2)?, bytes.number(4)?);
                let Some(tile) = tiles.get_mut(index) else { return damaged("a JPEG 2000 tile outside the picture") };
                tile.get_or_insert_with(|| Gathered { rules: rules.clone(), data: Vec::new(), has_progressions: false });
                open = Some((index, if length == 0 { 0 } else { at + length }));
            }
            _ => match open {
                Some((index, _)) => {
                    if let Some(tile) = &mut tiles[index] {
                        if kind == mark::PROGRESSION && !tile.has_progressions {
                            tile.rules.progressions.clear();
                            tile.has_progressions = true;
                        }
                        tile.rules.take(kind, &mut bytes, true)?;
                    }
                }
                None => rules.take(kind, &mut bytes, false)?,
            },
        }
        at += 2 + length.max(2);
    }

    let Some(frame) = frame else { return damaged("a JPEG 2000 picture without a size") };
    if tiles.iter().all(Option::is_none) {
        return damaged("a JPEG 2000 picture without data");
    }
    let parts: Vec<_> = frame.components.iter().map(|component| part_of(frame.area, component.step)).collect();
    let mut planes: Vec<Vec<u16>> = parts.iter().map(|[x0, y0, x1, y1]| vec![0; (x1 - x0) * (y1 - y0)]).collect();
    for (index, gathered) in tiles.into_iter().enumerate() {
        let Some(gathered) = gathered else {
            is_cut = true;
            continue;
        };
        let area = frame.tile_area(index);
        let tile = Tile::new(&frame, &gathered.rules, area, gathered.data.len())?;
        let (channels, is_whole) = tile.decode(&gathered.data)?;
        is_cut |= !is_whole;
        for (component, values) in channels.into_iter().enumerate() {
            let Component { bits, step } = frame.components[component];
            let [x0, y0, x1, _] = part_of(area, step);
            let [left, top, right, _] = parts[component];
            if x1 == x0 {
                continue;
            }
            // Numbers with a sign are stored as they are and those without around 0, so both move by half.
            let middle = (1_u32 << (bits - 1)) as f32;
            let most = ((1_u32 << bits) - 1) as f32;
            for (row, values) in values.chunks_exact(x1 - x0).enumerate() {
                let start = (y0 - top + row) * (right - left) + x0 - left;
                let out = &mut planes[component][start..start + values.len()];
                for (out, value) in out.iter_mut().zip(values) {
                    *out = (value + middle).round().clamp(0.0, most) as u16;
                }
            }
        }
    }

    let [left, top, right, bottom] = frame.area;
    let (width, height) = (right - left, bottom - top);
    let full = |(index, plane): (usize, Vec<u16>)| {
        let Component { bits, step, .. } = frame.components[index];
        if step == (1, 1) {
            return Some(Channel { bits, samples: plane });
        }
        let [x0, y0, x1, y1] = parts[index];
        if x1 == x0 || y1 == y0 {
            return None;
        }
        let mut samples = Vec::with_capacity(width * height);
        for y in top..bottom {
            let row = (y / step.1).clamp(y0, y1 - 1) - y0;
            let row = &plane[row * (x1 - x0)..][..x1 - x0];
            samples.extend((left..right).map(|x| row[(x / step.0).clamp(x0, x1 - 1) - x0]));
        }
        Some(Channel { bits, samples })
    };
    let Some(channels) = planes.into_iter().enumerate().map(full).collect() else {
        return damaged("a JPEG 2000 picture with a channel of no size");
    };
    Ok((width, height, channels, is_cut))
}
