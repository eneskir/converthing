//! JPEG pictures: 8 bits a channel, sequential and progressive, Huffman coded, as in the standard ITU-T T.81.

use std::f32::consts::PI;

use crate::error::{Error, Result, damaged};

/// Pixels in rows from the top, channels of a pixel together.
#[derive(Debug)]
pub struct Jpeg {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
    /// Whether the data ends before the picture does.
    pub is_cut: bool,
}

/// Coefficients take several bytes a pixel.
const MOST_PIXELS: usize = 1 << 27;

/// Where the coefficients of a block stand, in the order they are stored.
pub const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42,
    49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

struct Component {
    id: u8,
    /// Samples in one unit of the picture, across and down.
    sampling: (usize, usize),
    quantization: usize,
    /// Samples that belong to the picture.
    size: (usize, usize),
    /// Blocks across, those that fill the last unit included.
    stride: usize,
    blocks: Vec<[i16; 64]>,
    last_dc: i32,
}

struct Frame {
    size: (usize, usize),
    /// The largest sampling of any component.
    sampling: (usize, usize),
    units: (usize, usize),
    is_progressive: bool,
    components: Vec<Component>,
}

/// For every 16 bits ahead: how long the code at their start is, and its symbol. Length 0 is no code.
type Codes = Vec<(u8, u8)>;

/// `transform` is what the PDF says about colours; a mark by Adobe in the picture itself counts more.
pub fn decode(data: &[u8], transform: Option<bool>) -> Result<Jpeg> {
    let mut quantization = [[1_u16; 64]; 4];
    let mut codes: [[Option<Codes>; 4]; 2] = Default::default();
    let mut frame: Option<Frame> = None;
    let mut restart = 0;
    let mut adobe = None;
    let mut is_cut = false;

    let mut at = 0;
    while let Some(marker) = next_marker(data, &mut at) {
        match marker {
            // Without a length: start, restarts and filling.
            0x01 | 0xd0..=0xd8 => continue,
            0xd9 => break,
            _ => {}
        }
        let Some(length) = data.get(at..at + 2).map(|size| usize::from(u16::from_be_bytes([size[0], size[1]]))) else { break };
        let segment = data.get(at + 2..at + length).unwrap_or_default();
        at += length.max(2);
        match marker {
            0xdb => read_quantization(segment, &mut quantization),
            0xc4 => read_codes(segment, &mut codes)?,
            0xc0..=0xc2 if frame.is_none() => frame = Some(Frame::read(segment, marker == 0xc2, data.len())?),
            0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                return Err(Error::Unsupported("a JPEG picture of a rare kind (lossless or arithmetic)".into()));
            }
            0xdd => restart = segment.first_chunk().map_or(0, |count| usize::from(u16::from_be_bytes(*count))),
            0xee if segment.starts_with(b"Adobe") => adobe = segment.get(11).copied(),
            0xda => {
                let Some(frame) = &mut frame else { return damaged("a JPEG picture without a size") };
                let mut bits = Bits::new(data, at);
                // A scan that breaks off leaves the picture as far as it came, as in other readers.
                is_cut |= scan(frame, segment, &codes, restart, &mut bits).is_none();
                at = bits.at;
            }
            _ => {}
        }
    }
    let Some(frame) = frame else { return damaged("a JPEG picture without a size") };
    let channels = frame.components.len();
    let is_named_rgb = frame.components.iter().map(|component| component.id).eq(*b"RGB");
    let is_transformed = match adobe {
        Some(kind) => kind != 0,
        None => transform.unwrap_or(channels == 3 && !is_named_rgb),
    };
    let (width, height) = frame.size;
    let mut pixels = frame.pixels(&quantization);
    if is_transformed && channels >= 3 {
        to_rgb(&mut pixels, channels);
    }
    Ok(Jpeg { width, height, pixels, is_cut })
}

/// Moves behind the next marker.
fn next_marker(data: &[u8], at: &mut usize) -> Option<u8> {
    loop {
        *at += data.get(*at..)?.iter().position(|byte| *byte == 0xff)? + 1;
        match data.get(*at)? {
            0 | 0xff => {}
            marker => {
                *at += 1;
                return Some(*marker);
            }
        }
    }
}

fn read_quantization(mut segment: &[u8], tables: &mut [[u16; 64]; 4]) {
    while let Some((head, rest)) = segment.split_first() {
        let bytes = if head >> 4 == 0 { 1 } else { 2 };
        let Some(values) = rest.get(..64 * bytes) else { return };
        for (place, value) in ZIGZAG.iter().zip(values.chunks_exact(bytes)) {
            tables[usize::from(head & 3)][*place] = value.iter().fold(0, |sum, byte| sum << 8 | u16::from(*byte));
        }
        segment = &rest[64 * bytes..];
    }
}

fn read_codes(mut segment: &[u8], tables: &mut [[Option<Codes>; 4]; 2]) -> Result<()> {
    while let Some((head, rest)) = segment.split_first() {
        let Some(counts) = rest.first_chunk::<16>() else { return damaged("a JPEG picture with a broken code table") };
        let total: usize = counts.iter().map(|count| usize::from(*count)).sum();
        let Some(symbols) = rest.get(16..16 + total) else { return damaged("a JPEG picture with a broken code table") };
        let mut codes: Codes = Vec::with_capacity(1 << 16);
        let mut symbols = symbols.iter();
        for (length, count) in (1_u8..).zip(counts) {
            for symbol in symbols.by_ref().take(usize::from(*count)) {
                let filled = codes.len() + (1 << (16 - length));
                if filled > 1 << 16 {
                    return damaged("a JPEG picture with a broken code table");
                }
                codes.resize(filled, (length, *symbol));
            }
        }
        codes.resize(1 << 16, (0, 0));
        tables[usize::from(head >> 4 & 1)][usize::from(head & 3)] = Some(codes);
        segment = &rest[16 + total..];
    }
    Ok(())
}

impl Frame {
    fn read(segment: &[u8], is_progressive: bool, length: usize) -> Result<Self> {
        let Some([bits, h0, h1, w0, w1, count]) = segment.first_chunk().copied() else {
            return damaged("a JPEG picture without a size");
        };
        let size = (usize::from(u16::from_be_bytes([w0, w1])), usize::from(u16::from_be_bytes([h0, h1])));
        if bits != 8 {
            return Err(Error::Unsupported(format!("a JPEG picture of {bits} bits a channel")));
        }
        let parts = &segment[6..];
        if size.0 == 0 || size.1 == 0 || !matches!(count, 1 | 3 | 4) || parts.len() < usize::from(count) * 3 {
            return damaged("a JPEG picture without a size");
        }
        if size.0 * size.1 > MOST_PIXELS {
            return Err(Error::Unsupported("a JPEG picture over 134 million pixels".into()));
        }
        // Even one colour all over takes more; a few bytes can claim any size.
        const LARGE: usize = 1 << 24;
        if size.0 * size.1 > LARGE && length < size.0 * size.1 / 1000 {
            return damaged("a JPEG picture of which nearly all is missing");
        }
        let parts: Vec<_> = parts.chunks_exact(3).take(usize::from(count)).collect();
        let samplings: Vec<_> = parts.iter().map(|part| (usize::from(part[1] >> 4), usize::from(part[1] & 15))).collect();
        if samplings.iter().any(|(across, down)| !(1..=4).contains(across) || !(1..=4).contains(down)) {
            return damaged("a JPEG picture with an odd sampling");
        }
        let most = (samplings.iter().map(|s| s.0).max().unwrap_or(1), samplings.iter().map(|s| s.1).max().unwrap_or(1));
        let units = (size.0.div_ceil(8 * most.0), size.1.div_ceil(8 * most.1));
        let components = parts.iter().zip(samplings).map(|(part, sampling)| Component {
            id: part[0],
            sampling,
            quantization: usize::from(part[2] & 3),
            size: ((size.0 * sampling.0).div_ceil(most.0), (size.1 * sampling.1).div_ceil(most.1)),
            stride: units.0 * sampling.0,
            blocks: vec![[0; 64]; units.0 * sampling.0 * units.1 * sampling.1],
            last_dc: 0,
        });
        Ok(Self { size, sampling: most, units, is_progressive, components: components.collect() })
    }

    fn pixels(&self, quantization: &[[u16; 64]; 4]) -> Vec<u8> {
        let ((width, height), channels) = (self.size, self.components.len());
        let mut pixels = vec![0; width * height * channels];
        for (channel, component) in self.components.iter().enumerate() {
            let samples = component.samples(&quantization[component.quantization]);
            let row = component.stride * 8;
            let columns = places(width, component.sampling.0, self.sampling.0, component.size.0);
            let rows = places(height, component.sampling.1, self.sampling.1, component.size.1);
            for (out, (up, down, part)) in pixels.chunks_exact_mut(width * channels).zip(rows) {
                let (up, down) = (&samples[up * row..][..row], &samples[down * row..][..row]);
                for (pixel, (left, right, across)) in out.chunks_exact_mut(channels).zip(&columns) {
                    let left_side = up[*left] + (down[*left] - up[*left]) * part;
                    let right_side = up[*right] + (down[*right] - up[*right]) * part;
                    pixel[channel] = (left_side + (right_side - left_side) * across + 0.5) as u8;
                }
            }
        }
        pixels
    }
}

/// For each pixel along one side: the two samples around its middle, and how far it lies towards the second.
fn places(length: usize, sampling: usize, most: usize, samples: usize) -> Vec<(usize, usize, f32)> {
    let last = samples - 1;
    let place = |pixel: usize| {
        let middle = ((pixel as f32 + 0.5) * sampling as f32 / most as f32 - 0.5).clamp(0.0, last as f32);
        let first = middle as usize;
        (first, (first + 1).min(last), middle - first as f32)
    };
    (0..length).map(place).collect()
}

impl Component {
    /// The samples of all blocks, each block's in its place.
    fn samples(&self, quantization: &[u16; 64]) -> Vec<f32> {
        let mut waves = [[0.0_f32; 8]; 8];
        for (frequency, wave) in waves.iter_mut().enumerate() {
            let scale = if frequency == 0 { 0.125_f32.sqrt() } else { 0.5 };
            for (place, value) in wave.iter_mut().enumerate() {
                *value = scale * ((2 * place + 1) as f32 * frequency as f32 * PI / 16.0).cos();
            }
        }
        let row = self.stride * 8;
        let mut samples = vec![0.0; self.blocks.len() * 64];
        for (index, block) in self.blocks.iter().enumerate() {
            let start = index / self.stride * 8 * row + index % self.stride * 8;
            let flat = f32::from(block[0]) * f32::from(quantization[0]) / 8.0;
            let mut across = [[0.0_f32; 8]; 8];
            let is_flat = block[1..].iter().all(|value| *value == 0);
            if !is_flat {
                for (line, values) in across.iter_mut().zip(block.chunks_exact(8).zip(quantization.chunks_exact(8))) {
                    for ((value, step), wave) in values.0.iter().zip(values.1).zip(&waves).filter(|((value, _), _)| **value != 0)
                    {
                        let value = f32::from(*value) * f32::from(*step);
                        line.iter_mut().zip(wave).for_each(|(sum, height)| *sum += value * height);
                    }
                }
            }
            for y in 0..8 {
                let mut line = [flat; 8];
                if !is_flat {
                    line = [0.0; 8];
                    for (values, wave) in across.iter().zip(&waves) {
                        line.iter_mut().zip(values).for_each(|(sum, value)| *sum += value * wave[y]);
                    }
                }
                for (out, value) in samples[start + y * row..][..8].iter_mut().zip(line) {
                    *out = (value + 128.0).clamp(0.0, 255.0).round();
                }
            }
        }
        samples
    }
}

/// From brightness and two colour differences. The fourth channel, black, stays; the others then are ink, not light.
fn to_rgb(pixels: &mut [u8], channels: usize) {
    for pixel in pixels.chunks_exact_mut(channels) {
        let (y, blue, red) = (f32::from(pixel[0]), f32::from(pixel[1]) - 128.0, f32::from(pixel[2]) - 128.0);
        let light = [y + 1.402 * red, y - 0.344_136 * blue - 0.714_136 * red, y + 1.772 * blue];
        for (out, light) in pixel.iter_mut().zip(light) {
            let level = light.round().clamp(0.0, 255.0) as u8;
            *out = if channels == 4 { 255 - level } else { level };
        }
    }
}

/// The bits of a scan, up to the next marker.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    held: u64,
    count: u32,
    /// Zeros given after the end of the data.
    made_up: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8], at: usize) -> Self {
        Self { data, at, held: 0, count: 0, made_up: 0 }
    }

    fn ahead(&mut self) -> usize {
        while self.count < 16 {
            let byte = match (self.data.get(self.at), self.data.get(self.at + 1)) {
                (Some(0xff), Some(0)) => {
                    self.at += 2;
                    0xff
                }
                (Some(0xff) | None, _) => {
                    self.made_up += 8;
                    0
                }
                (Some(byte), _) => {
                    self.at += 1;
                    *byte
                }
            };
            self.held = self.held << 8 | u64::from(byte);
            self.count += 8;
        }
        (self.held >> (self.count - 16)) as usize & 0xffff
    }

    /// `None` past the end of the data.
    fn skip(&mut self, count: u32) -> Option<()> {
        self.count -= count;
        (self.count >= self.made_up).then_some(())
    }

    fn take(&mut self, count: u32) -> Option<i32> {
        if count == 0 {
            return Some(0);
        }
        let value = self.ahead() >> (16 - count);
        self.skip(count)?;
        Some(value as i32)
    }

    fn symbol(&mut self, codes: &Codes) -> Option<u8> {
        let (length, symbol) = codes[self.ahead()];
        if length == 0 {
            return None;
        }
        self.skip(length.into())?;
        Some(symbol)
    }

    /// A number of so many bits; the lower half of them stands for the negative ones.
    fn number(&mut self, bits: u32) -> Option<i32> {
        let value = self.take(bits)?;
        Some(if bits > 0 && value < 1 << (bits - 1) { value - (1 << bits) + 1 } else { value })
    }

    /// Goes to just behind the next restart marker; `None` when another marker comes first.
    fn restart(&mut self) -> Option<()> {
        (self.held, self.count, self.made_up) = (0, 0, 0);
        let mut at = self.at;
        let marker = next_marker(self.data, &mut at)?;
        self.at = if (0xd0..=0xd7).contains(&marker) { at } else { return None };
        Some(())
    }
}

/// What one scan brings: which coefficients, and which of their bits.
struct Part {
    first: usize,
    last: usize,
    is_refining: bool,
    shift: u32,
}

/// `None` when the data end early or make no sense.
fn scan(frame: &mut Frame, segment: &[u8], codes: &[[Option<Codes>; 4]; 2], restart: usize, bits: &mut Bits) -> Option<()> {
    let (count, rest) = segment.split_first()?;
    let mut chosen = Vec::new();
    for pair in rest.get(..usize::from(*count) * 2)?.chunks_exact(2) {
        let index = frame.components.iter().position(|component| component.id == pair[0])?;
        chosen.push((index, codes[0][usize::from(pair[1] >> 4 & 3)].as_ref(), codes[1][usize::from(pair[1] & 3)].as_ref()));
    }
    let [first, last, position] = *rest.get(usize::from(*count) * 2..)?.first_chunk()?;
    let part = if frame.is_progressive {
        let part =
            Part { first: first.into(), last: last.into(), is_refining: position >> 4 != 0, shift: (position & 15).into() };
        // Only brightness steps, or details of one component.
        let is_sound = part.first <= part.last && part.last < 64 && part.shift < 14;
        (is_sound && (part.last == 0 || (part.first > 0 && chosen.len() == 1))).then_some(part)?
    } else {
        Part { first: 0, last: 63, is_refining: false, shift: 0 }
    };

    let units = match chosen[..] {
        [] => return None,
        // A single component has no units: its blocks follow each other as far as the picture goes.
        [(index, ..)] => {
            let size = frame.components[index].size;
            (size.0.div_ceil(8), size.1.div_ceil(8))
        }
        _ => frame.units,
    };
    let is_single = chosen.len() == 1;
    let mut empty_blocks = 0;
    frame.components.iter_mut().for_each(|component| component.last_dc = 0);
    for unit in 0..units.0 * units.1 {
        if restart > 0 && unit > 0 && unit % restart == 0 {
            bits.restart()?;
            empty_blocks = 0;
            frame.components.iter_mut().for_each(|component| component.last_dc = 0);
        }
        let (column, row) = (unit % units.0, unit / units.0);
        for (index, dc_codes, ac_codes) in &chosen {
            let component = &mut frame.components[*index];
            let (across, down) = if is_single { (1, 1) } else { component.sampling };
            for place in 0..across * down {
                let x = column * across + place % across;
                let y = row * down + place / across;
                let block = &mut component.blocks[y * component.stride + x];
                if part.first == 0 {
                    if part.is_refining {
                        block[0] |= (bits.take(1)? << part.shift) as i16;
                    } else {
                        let size = bits.symbol((*dc_codes)?)?.min(15);
                        component.last_dc = component.last_dc.wrapping_add(bits.number(size.into())?);
                        block[0] = (component.last_dc << part.shift) as i16;
                    }
                }
                if part.last > 0 {
                    let from = part.first.max(1);
                    if part.is_refining {
                        refine(block, from, &part, (*ac_codes)?, &mut empty_blocks, bits)?;
                    } else {
                        details(block, from, &part, (*ac_codes)?, &mut empty_blocks, bits)?;
                    }
                }
            }
        }
    }
    Some(())
}

/// Coefficients after the first, each behind the zeros before it.
fn details(
    block: &mut [i16; 64],
    from: usize,
    part: &Part,
    codes: &Codes,
    empty_blocks: &mut i32,
    bits: &mut Bits,
) -> Option<()> {
    if *empty_blocks > 0 {
        *empty_blocks -= 1;
        return Some(());
    }
    let mut at = from;
    while at <= part.last {
        let symbol = bits.symbol(codes)?;
        let (zeros, size) = (symbol >> 4, u32::from(symbol & 15));
        if size == 0 && zeros < 15 {
            // The rest of this block and of so many more is empty.
            *empty_blocks = (1 << zeros) + bits.take(zeros.into())? - 1;
            break;
        }
        at += usize::from(zeros);
        if size > 0 {
            let value = bits.number(size)?;
            *block.get_mut(*ZIGZAG.get(at)?)? = (value << part.shift) as i16;
        }
        at += 1;
    }
    Some(())
}

/// One more bit for coefficients that are there, and new ones between them.
fn refine(block: &mut [i16; 64], from: usize, part: &Part, codes: &Codes, empty_blocks: &mut i32, bits: &mut Bits) -> Option<()> {
    let step = 1_i16 << part.shift;
    let correct = |value: &mut i16, bits: &mut Bits| {
        if bits.take(1)? == 1 && *value & step == 0 {
            *value = value.wrapping_add(if *value > 0 { step } else { -step });
        }
        Some(())
    };
    let mut at = from;
    if *empty_blocks == 0 {
        while at <= part.last {
            let symbol = bits.symbol(codes)?;
            let mut zeros = symbol >> 4;
            let mut new = 0;
            if symbol & 15 != 0 {
                new = if bits.take(1)? == 1 { step } else { -step };
            } else if zeros < 15 {
                *empty_blocks = (1 << zeros) + bits.take(zeros.into())?;
                break;
            }
            while at <= part.last {
                let value = &mut block[ZIGZAG[at]];
                if *value != 0 {
                    correct(value, bits)?;
                } else if zeros == 0 {
                    *value = new;
                    break;
                } else {
                    zeros -= 1;
                }
                at += 1;
            }
            at += 1;
        }
    }
    if *empty_blocks > 0 {
        for place in ZIGZAG.iter().take(part.last + 1).skip(at) {
            if block[*place] != 0 {
                correct(&mut block[*place], bits)?;
            }
        }
        *empty_blocks -= 1;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 18 by 11 pixels, colour at half size, a restart after every second unit. Red grows to the right, green downwards.
    const SEQUENTIAL: &str = "ffd8ffe000104a46494600010100000100010000ffdb0043000d090a0b0a080d0b0a0b0e0e0d0f13201513121213271c1e17202e2931\
        302e292d2c333a4a3e333646372c2d405741464c4e525352323e5a615a50604a51524fffdb0043010e0e0e131113261515264f352d35\
        4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4fffc00011\
        08000b001203012200021101031101ffc400160001010100000000000000000000000000050600ffc400231000000503030500000000\
        00000000000000010203110405122231511321234192ffc4001501010100000000000000000000000000000406ffc4001d1100010402\
        030000000000000000000000010002030511a1152151ffdd00040002ffda000c03010002110311003f009ba2b1e51a02f4d6447686f2\
        e4f620fd1b2df40f417a0bd332d1ad09c0a22601c4d863703b206ca2575a4995325636e0bc69fa1858925389694edc0c0e2ce2f34d54\
        bc94abffd9";
    /// The same picture in several passes.
    const PROGRESSIVE: &str = "ffd8ffe000104a46494600010100000100010000ffdb0043000d090a0b0a080d0b0a0b0e0e0d0f13201513121213271c1e17202e2931\
        302e292d2c333a4a3e333646372c2d405741464c4e525352323e5a615a50604a51524fffdb0043010e0e0e131113261515264f352d35\
        4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4f4fffc20011\
        08000b001203012200021101031101ffc400160001010100000000000000000000000000050004ffc400150101010000000000000000\
        0000000000000305ffdd00040002ffda000c03010002100310000001375a1acc4c998e9fffc4001a1000020203000000000000000000\
        00000001020003101113ffda00080101000105024a22d33fffd0e02201afffd15031ffc4001711000301000000000000000000000000\
        0000020414ffda0008010301013f019ea634b1ffc4001b110001040300000000000000000000000000010211121421f0ffda00080102\
        01013f01be90c96f41ffc400161000030000000000000000000000000000001031ffda0008010100063f0221ffd08bffd15fffc4001a\
        100003000301000000000000000000000000011131416191ffda0008010100013f21a684f47fffd0e0f4d29fffd1a92845308fffda00\
        0c03010002000300000010570fffc4001511010100000000000000000000000000001011ffda0008010301013f10b07fffc400191101\
        000301010000000000000000000000010011a12151ffda0008010201013f102951d435879e47ffc4001b100003000203000000000000\
        00000000000001112151314161ffda0008010100013f10c438f3d1f08fffd05040a38f47ffd1766c960a0d1a3fffd9";

    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap()).collect()
    }

    #[test]
    fn both_kinds_give_the_same_picture() {
        let [first, second] = [SEQUENTIAL, PROGRESSIVE].map(|hex| decode(&bytes(hex), None).unwrap());
        assert_eq!((first.width, first.height, first.pixels.len()), (18, 11, 18 * 11 * 3));
        assert_eq!(first.pixels, second.pixels);
        let at = |x: usize, y: usize| &first.pixels[(y * 18 + x) * 3..][..3];
        assert!(at(0, 0)[0] < 50 && at(17, 0)[0] > 200, "{:?} {:?}", at(0, 0), at(17, 0));
        assert!(at(0, 0)[1] < 50 && at(0, 10)[1] > 200, "{:?} {:?}", at(0, 0), at(0, 10));
    }

    #[test]
    fn damaged_pictures_never_crash() {
        let mut random = 7_u32;
        let mut next = |below: usize| {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (random >> 8) as usize % below
        };
        for hex in [SEQUENTIAL, PROGRESSIVE] {
            let whole = bytes(hex);
            for _ in 0..400 {
                let mut data = whole.clone();
                for _ in 0..=next(3) {
                    let at = next(data.len());
                    data[at] = next(256) as u8;
                }
                data.truncate(next(data.len()) + data.len() / 2);
                // Large sizes are sound and slow.
                if let Some(at) = data.windows(2).position(|pair| matches!(pair, [0xff, 0xc0..=0xc2]))
                    && data.len() > at + 9
                {
                    (data[at + 5], data[at + 7]) = (0, 0);
                }
                let _ = decode(&data, None);
            }
        }
    }
}
