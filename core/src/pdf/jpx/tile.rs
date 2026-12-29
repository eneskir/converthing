//! One tile of a JPEG 2000 picture: its packets, bands and wavelets (ITU-T T.800, annexes B, E and F).

use super::block::{BYPASS, Block, Detail, END_EACH_PASS, Segment};
use super::{Area, Frame, Progression, Rules, from_light_and_color, part_of};
use crate::error::{Error, Result, damaged};

/// Blocks of one tile; each takes about 200 bytes besides its data.
const MOST_BLOCKS: usize = 1 << 21;
/// Bit planes that fit the numbers used here.
const MOST_PLANES: u32 = 30;

pub struct Tile {
    channels: Vec<Channel>,
    progressions: Vec<Progression>,
    mixes_colors: bool,
    has_starts: bool,
    has_ends: bool,
}

struct Channel {
    area: Area,
    is_exact: bool,
    style: u8,
    step: (usize, usize),
    lift: u32,
    resolutions: Vec<Resolution>,
}

struct Resolution {
    area: Area,
    bands: Vec<Band>,
    /// Powers of two.
    precinct_size: (u32, u32),
    /// Precincts across and down.
    count: (usize, usize),
    precincts: Vec<Precinct>,
}

struct Band {
    area: Area,
    detail: Detail,
    /// Where it starts among the coefficients of the channel.
    place: (usize, usize),
    planes: u32,
    step: f32,
}

#[derive(Default)]
struct Precinct {
    layers_done: usize,
    /// One for each band, made when the first packet comes.
    parts: Vec<Part>,
}

/// The blocks of a precinct in one band.
struct Part {
    columns: usize,
    included: Tree,
    empty_planes: Tree,
    blocks: Vec<CodedBlock>,
}

struct CodedBlock {
    area: Area,
    is_included: bool,
    empty_planes: u32,
    length_bits: u32,
    passes: usize,
    segments: Vec<Segment>,
}

/// Bits of a packet head. A byte after 0xFF starts with an empty bit.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    left: u32,
}

impl Bits<'_> {
    fn bit(&mut self) -> Option<bool> {
        if self.left == 0 {
            let is_after_full = self.at > 0 && self.data.get(self.at - 1) == Some(&0xFF);
            self.data.get(self.at)?;
            self.left = if is_after_full { 7 } else { 8 };
            self.at += 1;
        }
        self.left -= 1;
        Some(self.data[self.at - 1] >> self.left & 1 == 1)
    }

    fn number(&mut self, length: u32) -> Option<usize> {
        (0..length).try_fold(0, |sum, _| Some(sum << 1 | usize::from(self.bit()?)))
    }

    /// Where the next whole byte starts.
    fn end(&self) -> usize {
        // A last byte of ones is followed by an empty one.
        if self.at > 0 && self.data[self.at - 1] == 0xFF { self.at + 1 } else { self.at }
    }
}

/// Numbers for a field of blocks, told from coarse to fine.
struct Tree {
    /// Width and start of each level, the finest first.
    levels: Vec<(usize, usize)>,
    /// How far the number is known to reach, and whether it is that.
    nodes: Vec<(u32, bool)>,
}

impl Tree {
    fn new(columns: usize, rows: usize) -> Self {
        let (mut width, mut height) = (columns, rows);
        let mut levels = Vec::new();
        let mut count = 0;
        loop {
            levels.push((width, count));
            count += width * height;
            if width * height <= 1 {
                break;
            }
            (width, height) = (width.div_ceil(2), height.div_ceil(2));
        }
        Self { levels, nodes: vec![(0, false); count] }
    }

    /// Whether the number of a block is below the limit.
    fn is_below(&mut self, bits: &mut Bits, column: usize, row: usize, limit: u32) -> Option<bool> {
        let mut low = 0;
        let mut is_known = false;
        for (level, (width, start)) in self.levels.iter().enumerate().rev() {
            let node = &mut self.nodes[start + (row >> level) * width + (column >> level)];
            node.0 = node.0.max(low);
            while !node.1 && node.0 < limit {
                if bits.bit()? {
                    node.1 = true;
                } else {
                    node.0 += 1;
                }
            }
            (low, is_known) = *node;
        }
        Some(is_known && low < limit)
    }
}

fn is_empty(area: Area) -> bool {
    area[0] >= area[2] || area[1] >= area[3]
}

fn size(area: Area) -> (usize, usize) {
    (area[2] - area[0], area[3] - area[1])
}

impl Tile {
    pub fn new(frame: &Frame, rules: &Rules, area: Area, data_length: usize) -> Result<Self> {
        let mut channels = Vec::new();
        let mut precincts = 0;
        for (index, component) in frame.components.iter().enumerate() {
            let (Some(coding), Some(steps)) = (rules.coding(index), rules.steps(index)) else {
                return damaged("a JPEG 2000 picture that does not say how it is coded");
            };
            let area = part_of(area, component.step);
            let mut resolutions: Vec<Resolution> = Vec::new();
            for resolution in 0..=coding.levels {
                let halvings = (coding.levels - resolution) as u32;
                let part = area.map(|side| (side as u64).div_ceil(1 << halvings) as usize);
                let precinct_size = coding.precincts[resolution];
                let across =
                    |from: usize, to: usize, size: u32| if from < to { to.div_ceil(1 << size) - (from >> size) } else { 0 };
                let count = (across(part[0], part[2], precinct_size.0), across(part[1], part[3], precinct_size.1));
                let count = if is_empty(part) { (0, 0) } else { count };
                precincts += count.0 * count.1;
                // Every precinct takes at least a byte.
                if precincts > data_length.max(1 << 12) {
                    return damaged("a JPEG 2000 picture with more parts than data");
                }
                let mut bands = Vec::new();
                let below = resolutions.last().map_or((0, 0), |below| size(below.area));
                let details: &[_] = if resolution == 0 {
                    &[(Detail::Low, 0, 0)]
                } else {
                    &[(Detail::Across, 1, 0), (Detail::Low, 0, 1), (Detail::Both, 1, 1)]
                };
                for (order, (detail, right, down)) in details.iter().enumerate() {
                    let halvings = if resolution == 0 { halvings } else { halvings + 1 };
                    let half = |is_fine: usize| if is_fine == 1 { 1_u64 << (halvings - 1) } else { 0 };
                    let side = |side: usize, is_fine: usize| {
                        (side as u64).saturating_sub(half(is_fine)).div_ceil(1 << halvings) as usize
                    };
                    let band_area = [side(area[0], *right), side(area[1], *down), side(area[2], *right), side(area[3], *down)];
                    let number = if resolution == 0 { 0 } else { 3 * (resolution - 1) + 1 + order };
                    let Some((exponent, fraction)) = steps.of(resolution, number) else {
                        return damaged("a JPEG 2000 picture with too few steps");
                    };
                    let planes = (steps.guard + exponent).saturating_sub(1);
                    let step = if coding.is_exact {
                        1.0
                    } else {
                        let range = component.bits as i32 + (right + down) as i32;
                        2_f32.powi(range - exponent as i32) * (1.0 + fraction as f32 / 2048.0)
                    };
                    bands.push(Band { area: band_area, detail: *detail, place: (right * below.0, down * below.1), planes, step });
                }
                let list = (0..count.0 * count.1).map(|_| Precinct::default()).collect();
                resolutions.push(Resolution { area: part, bands, precinct_size, count, precincts: list });
            }
            let lift = rules.lifts[index];
            channels.push(Channel {
                area,
                is_exact: coding.is_exact,
                style: coding.style,
                step: component.step,
                lift,
                resolutions,
            });
        }
        let all = Progression { order: rules.order, layers: rules.layers, resolutions: 0..33, components: 0..channels.len() };
        let mut progressions = rules.progressions.clone();
        if progressions.is_empty() {
            progressions.push(all);
        }
        progressions.iter_mut().for_each(|progression| progression.layers = progression.layers.min(rules.layers));
        let block_sizes: Vec<_> =
            (0..channels.len()).filter_map(|index| rules.coding(index)).map(|coding| coding.block_size).collect();
        let mut this = Self {
            channels,
            progressions,
            mixes_colors: rules.mixes_colors,
            has_starts: rules.has_starts,
            has_ends: rules.has_ends,
        };
        this.make_blocks(&block_sizes)?;
        Ok(this)
    }

    /// Lays out the blocks of every precinct.
    fn make_blocks(&mut self, block_sizes: &[(u32, u32)]) -> Result<()> {
        let mut count = 0;
        for (channel, block_size) in self.channels.iter_mut().zip(block_sizes) {
            for (index, resolution) in channel.resolutions.iter_mut().enumerate() {
                // In the bands of all but the first resolution a precinct is half as wide.
                let half = u32::from(index > 0);
                let precinct = (resolution.precinct_size.0 - half, resolution.precinct_size.1 - half);
                let block = (block_size.0.min(precinct.0), block_size.1.min(precinct.1));
                let first = (resolution.area[0] >> resolution.precinct_size.0, resolution.area[1] >> resolution.precinct_size.1);
                for (order, target) in resolution.precincts.iter_mut().enumerate() {
                    let place = (first.0 + order % resolution.count.0, first.1 + order / resolution.count.0);
                    for band in &resolution.bands {
                        let area = [
                            band.area[0].max(place.0 << precinct.0),
                            band.area[1].max(place.1 << precinct.1),
                            band.area[2].min((place.0 + 1) << precinct.0),
                            band.area[3].min((place.1 + 1) << precinct.1),
                        ];
                        let (mut columns, mut rows) = (0..0, 0..0);
                        if !is_empty(area) {
                            columns = area[0] >> block.0..area[2].div_ceil(1 << block.0);
                            rows = area[1] >> block.1..area[3].div_ceil(1 << block.1);
                        }
                        count += columns.len() * rows.len();
                        if count > MOST_BLOCKS {
                            return Err(Error::Unsupported("a JPEG 2000 picture of more than two million blocks".into()));
                        }
                        let mut blocks = Vec::with_capacity(columns.len() * rows.len());
                        for row in rows.clone() {
                            for column in columns.clone() {
                                let area = [
                                    area[0].max(column << block.0),
                                    area[1].max(row << block.1),
                                    area[2].min((column + 1) << block.0),
                                    area[3].min((row + 1) << block.1),
                                ];
                                let segments = Vec::new();
                                blocks.push(CodedBlock {
                                    area,
                                    is_included: false,
                                    empty_planes: 0,
                                    length_bits: 3,
                                    passes: 0,
                                    segments,
                                });
                            }
                        }
                        let tree = || Tree::new(columns.len(), rows.len());
                        target.parts.push(Part { columns: columns.len(), included: tree(), empty_planes: tree(), blocks });
                    }
                }
            }
        }
        Ok(())
    }

    /// The samples of each channel, and whether no data is missing.
    pub fn decode(mut self, data: &[u8]) -> Result<(Vec<Vec<f32>>, bool)> {
        let is_whole = self.read_packets(data);
        let mut planes: Vec<_> = self.channels.iter_mut().map(Channel::samples).collect();
        let are_alike = |channels: &[Channel]| {
            channels.windows(2).all(|pair| pair[0].area == pair[1].area && pair[0].is_exact == pair[1].is_exact)
        };
        if let ([first, second, third, ..], Some(mixed)) = (&mut planes[..], self.channels.get(..3))
            && self.mixes_colors
            && are_alike(mixed)
        {
            let is_exact = mixed[0].is_exact;
            for ((a, b), c) in first.iter_mut().zip(second).zip(third) {
                [*a, *b, *c] = if is_exact {
                    let green = *a - ((*b + *c) / 4.0).floor();
                    [*c + green, green, *b + green]
                } else {
                    from_light_and_color(*a, *b, *c)
                };
            }
        }
        Ok((planes, is_whole))
    }

    /// Says whether all packets were there.
    fn read_packets(&mut self, data: &[u8]) -> bool {
        let mut at = 0;
        for progression in std::mem::take(&mut self.progressions) {
            // Channel, resolution, precinct and the place in the picture where it comes up.
            let mut order: Vec<(usize, usize, usize, usize, usize)> = Vec::new();
            for component in progression.components.clone() {
                let Some(channel) = self.channels.get(component) else { continue };
                let last = progression.resolutions.end.min(channel.resolutions.len());
                for index in progression.resolutions.start..last {
                    let resolution = &channel.resolutions[index];
                    let halvings = channel.resolutions.len() - 1 - index;
                    let place = |first: usize, count: usize, size: u32, step: usize| {
                        // One that began before the tile comes up at its start.
                        let begins_before = count == 0 && first & ((1 << size) - 1) != 0;
                        if begins_before { 0 } else { (((first >> size) + count) << size << halvings).saturating_mul(step) }
                    };
                    for precinct in 0..resolution.precincts.len() {
                        let (column, row) = (precinct % resolution.count.0, precinct / resolution.count.0);
                        let x = place(resolution.area[0], column, resolution.precinct_size.0, channel.step.0);
                        let y = place(resolution.area[1], row, resolution.precinct_size.1, channel.step.1);
                        order.push((component, index, precinct, x, y));
                    }
                }
            }
            match progression.order {
                0 | 1 => order.sort_by_key(|(component, resolution, precinct, ..)| (*resolution, *component, *precinct)),
                2 => order.sort_by_key(|(component, resolution, precinct, x, y)| (*resolution, *y, *x, *component, *precinct)),
                3 => order.sort_by_key(|(component, resolution, precinct, x, y)| (*y, *x, *component, *resolution, *precinct)),
                _ => order.sort_by_key(|(component, resolution, precinct, x, y)| (*component, *y, *x, *resolution, *precinct)),
            }
            let mut read =
                |this: &mut Self, (component, resolution, precinct, ..): &(usize, usize, usize, usize, usize), layer| {
                    let style = this.channels[*component].style;
                    let precinct = &mut this.channels[*component].resolutions[*resolution].precincts[*precinct];
                    // Another progression brought it already.
                    if layer < precinct.layers_done {
                        return true;
                    }
                    precinct.layers_done = layer + 1;
                    let next = precinct.packet(data, at, layer, style, (this.has_starts, this.has_ends));
                    at = next.unwrap_or(at);
                    next.is_some()
                };
            let layers = 0..progression.layers;
            let is_whole = match progression.order {
                0 => layers.into_iter().all(|layer| order.iter().all(|place| read(self, place, layer))),
                1 => order
                    .chunk_by(|first, second| first.1 == second.1)
                    .all(|part| layers.clone().all(|layer| part.iter().all(|place| read(self, place, layer)))),
                _ => order.iter().all(|place| layers.clone().all(|layer| read(self, place, layer))),
            };
            if !is_whole {
                return false;
            }
        }
        true
    }
}

impl Precinct {
    /// Reads what one layer adds. Gives where the next packet starts, or nothing when the data ends before.
    fn packet(
        &mut self,
        data: &[u8],
        mut at: usize,
        layer: usize,
        style: u8,
        (has_starts, has_ends): (bool, bool),
    ) -> Option<usize> {
        if has_starts && data.get(at..at + 2) == Some(&[0xFF, 0x91]) {
            at += 6;
        }
        let mut bits = Bits { data: data.get(at..)?, at: 0, left: 0 };
        // Part, block, segment and length.
        let mut found = Vec::new();
        if bits.bit()? {
            for (index, part) in self.parts.iter_mut().enumerate() {
                for order in 0..part.blocks.len() {
                    let (column, row) = (order % part.columns, order / part.columns);
                    let block = &mut part.blocks[order];
                    let is_here = if block.is_included {
                        bits.bit()?
                    } else {
                        part.included.is_below(&mut bits, column, row, layer as u32 + 1)?
                    };
                    if !is_here {
                        continue;
                    }
                    if !block.is_included {
                        block.is_included = true;
                        while !part.empty_planes.is_below(&mut bits, column, row, block.empty_planes + 1)? {
                            block.empty_planes += 1;
                            if block.empty_planes > 80 {
                                return None;
                            }
                        }
                    }
                    let mut passes = count_of_passes(&mut bits)?;
                    while bits.bit()? {
                        block.length_bits += 1;
                    }
                    while passes > 0 {
                        let is_full = block
                            .segments
                            .last()
                            .is_none_or(|segment| segment.passes >= most_passes(style, block.passes - segment.passes));
                        if is_full {
                            block.segments.push(Segment { passes: 0, data: Vec::new() });
                        }
                        let last = block.segments.len() - 1;
                        let segment = &mut block.segments[last];
                        let taken = passes.min(most_passes(style, block.passes - segment.passes) - segment.passes);
                        let length = block.length_bits + taken.ilog2();
                        if length > 32 {
                            return None;
                        }
                        found.push((index, order, last, bits.number(length)?));
                        segment.passes += taken;
                        block.passes += taken;
                        passes -= taken;
                    }
                }
            }
        }
        at += bits.end();
        if has_ends && data.get(at..at + 2) == Some(&[0xFF, 0x92]) {
            at += 2;
        }
        for (part, block, segment, length) in found {
            let rest = data.get(at..).unwrap_or_default();
            self.parts[part].blocks[block].segments[segment].data.extend_from_slice(&rest[..length.min(rest.len())]);
            if length > rest.len() {
                return None;
            }
            at += length;
        }
        Some(at)
    }
}

/// How many passes share their data, when so many came before.
fn most_passes(style: u8, before: usize) -> usize {
    if style & END_EACH_PASS != 0 {
        return 1;
    }
    match before {
        _ if style & BYPASS == 0 => usize::MAX,
        0 => 10,
        // Two passes as they are, then a clean-up.
        before if before % 3 == 1 => 2,
        _ => 1,
    }
}

fn count_of_passes(bits: &mut Bits) -> Option<usize> {
    if !bits.bit()? {
        return Some(1);
    }
    if !bits.bit()? {
        return Some(2);
    }
    Some(match bits.number(2)? {
        3 => match bits.number(5)? {
            31 => 37 + bits.number(7)?,
            more => 6 + more,
        },
        more => 3 + more,
    })
}

impl Channel {
    /// Undoes the coding of all blocks and puts the bands together.
    fn samples(&mut self) -> Vec<f32> {
        let (width, height) = if is_empty(self.area) { (0, 0) } else { size(self.area) };
        let mut plane = vec![0.0; width * height];
        for resolution in &mut self.resolutions {
            for precinct in std::mem::take(&mut resolution.precincts) {
                for (band, part) in resolution.bands.iter().zip(precinct.parts) {
                    for block in part.blocks.iter().filter(|block| block.passes > 0) {
                        // Lifted numbers take more planes.
                        let planes = (band.planes + self.lift).saturating_sub(block.empty_planes);
                        if planes == 0 || planes > MOST_PLANES {
                            continue;
                        }
                        let block_size = size(block.area);
                        let values = Block::decode(block_size, planes, band.detail, self.style, &block.segments);
                        let left = band.place.0 + block.area[0] - band.area[0];
                        let top = band.place.1 + block.area[1] - band.area[1];
                        for (row, values) in values.chunks_exact(block_size.0).enumerate() {
                            let out = &mut plane[(top + row) * width + left..][..block_size.0];
                            for (out, value) in out.iter_mut().zip(values) {
                                let mut size = value.unsigned_abs();
                                if self.lift > 0 && self.lift < 31 && size >> 1 >= 1 << self.lift {
                                    size >>= self.lift;
                                }
                                // The lowest bit is the middle of what is not known; exact numbers have none.
                                let size = if self.is_exact { (size >> 1) as f32 } else { size as f32 / 2.0 * band.step };
                                *out = if *value < 0 { -size } else { size };
                            }
                        }
                    }
                }
            }
        }
        for resolution in &self.resolutions[1..] {
            if !is_empty(resolution.area) {
                join_bands(&mut plane, width, resolution.area, self.is_exact);
            }
        }
        plane
    }
}

/// Lines that are worked on together.
const TOGETHER: usize = 8;
type Lines = [f32; TOGETHER];

/// Turns the four bands at the top left into one picture of twice the size.
fn join_bands(plane: &mut [f32], stride: usize, area: Area, is_exact: bool) {
    let (width, height) = size(area);
    let mut line: Vec<Lines> = vec![[0.0; TOGETHER]; width.max(height)];
    // Where a sample of a joined line lies while the bands are apart.
    let apart = |index: usize, start: usize, length: usize| {
        let coarse = (start + length).div_ceil(2) - start.div_ceil(2);
        index / 2 + if (start + index) % 2 == 1 { coarse } else { 0 }
    };
    for top in (0..height).step_by(TOGETHER) {
        let rows = TOGETHER.min(height - top);
        for (index, values) in line[..width].iter_mut().enumerate() {
            let from = apart(index, area[0], width);
            (0..rows).for_each(|row| values[row] = plane[(top + row) * stride + from]);
        }
        join_line(&mut line[..width], area[0] % 2, is_exact);
        for (index, values) in line[..width].iter().enumerate() {
            (0..rows).for_each(|row| plane[(top + row) * stride + index] = values[row]);
        }
    }
    for left in (0..width).step_by(TOGETHER) {
        let columns = TOGETHER.min(width - left);
        for (index, values) in line[..height].iter_mut().enumerate() {
            let from = apart(index, area[1], height) * stride + left;
            values[..columns].copy_from_slice(&plane[from..from + columns]);
        }
        join_line(&mut line[..height], area[1] % 2, is_exact);
        for (index, values) in line[..height].iter().enumerate() {
            let to = index * stride + left;
            plane[to..to + columns].copy_from_slice(&values[..columns]);
        }
    }
}

/// Undoes one wavelet step. `first_coarse` is where the first coarse sample stands.
fn join_line(line: &mut [Lines], first_coarse: usize, is_exact: bool) {
    let first_fine = 1 - first_coarse;
    if line.len() == 1 {
        if first_coarse == 1 {
            line[0].iter_mut().for_each(|value| *value /= 2.0);
        }
        return;
    }
    if is_exact {
        lift(line, first_coarse, |value, sides| value - ((sides + 2.0) / 4.0).floor());
        lift(line, first_fine, |value, sides| value + (sides / 2.0).floor());
        return;
    }
    const SCALE: f32 = 1.230_174_1;
    line.iter_mut().skip(first_coarse).step_by(2).flatten().for_each(|value| *value *= SCALE);
    line.iter_mut().skip(first_fine).step_by(2).flatten().for_each(|value| *value /= SCALE);
    lift(line, first_coarse, |value, sides| value - 0.443_506_85 * sides);
    lift(line, first_fine, |value, sides| value - 0.882_911_1 * sides);
    lift(line, first_coarse, |value, sides| value + 0.052_980_12 * sides);
    lift(line, first_fine, |value, sides| value + 1.586_134_3 * sides);
}

/// Changes every second sample by the sum of its two neighbours. At the ends the line goes on as in a mirror.
fn lift(line: &mut [Lines], first: usize, change: impl Fn(f32, f32) -> f32) {
    for index in (first..line.len()).step_by(2) {
        let before = line[if index == 0 { 1 } else { index - 1 }];
        let after = line[if index + 1 == line.len() { index - 1 } else { index + 1 }];
        for (value, (before, after)) in line[index].iter_mut().zip(before.iter().zip(after)) {
            *value = change(*value, before + after);
        }
    }
}
