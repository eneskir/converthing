//! Pictures.

use std::rc::Rc;

use crate::error::{Error, Result, damaged};
use crate::pdf::color::Space;
use crate::pdf::file::File;
use crate::pdf::jpx;
use crate::pdf::object::{Dict, Object, Stream};
use crate::vector::{Color, Image, Pixels};

/// Pixels of one picture: more than 16,000 by 16,000.
const MOST_PIXELS: u64 = 1 << 28;
const MOST_BITS: u64 = 1 << 34;
/// As many inks as PDF allows.
const MOST_CHANNELS: usize = 32;
/// Bytes above which a picture has to bring some of its data along.
const LARGE: usize = 1 << 24;

/// The samples of a picture as the file stores them.
struct Samples {
    width: usize,
    height: usize,
    channels: usize,
    bits: usize,
    bytes: Vec<u8>,
    is_cut: bool,
}

impl Samples {
    fn new(file: &File, dict: &Dict, raw: &[u8], channels: usize, bits: usize) -> Result<Self> {
        if is_jpx(file, dict) {
            return Ok(Self::of_jpx(&jpx::decode(&file.unpack(dict, raw)?.0, Some(channels))?, false));
        }
        let side = |key: &str| file.entry(dict, key).number().filter(|side| *side >= 1.0).map(|side| side as u64);
        let (Some(width), Some(height)) = (side("Width"), side("Height")) else { return damaged("a picture without a size") };
        if width.saturating_mul(height) > MOST_PIXELS {
            return Err(Error::Unsupported("a picture over 268 million pixels".into()));
        }
        if !matches!(bits, 1 | 2 | 4 | 8 | 16) {
            return damaged("a picture with an odd number of bits");
        }
        if channels > MOST_CHANNELS || width * height * (channels * bits) as u64 > MOST_BITS {
            return Err(Error::Unsupported("a picture over 2 GB".into()));
        }
        let (width, height) = (width as usize, height as usize);
        let (mut bytes, is_cut) = file.unpack(dict, raw)?;
        let pixels = width * height;
        if bits == 8 && (1..=4).any(|count| count != channels && bytes.len() == pixels * count) {
            return damaged("a picture with another number of colours than the file says");
        }
        let row = (width * channels * bits).div_ceil(8);
        let needed = row * height;
        // A few bytes can claim any size.
        if needed > LARGE && bytes.len() < needed / 100 {
            return damaged("a picture of which nearly all is missing");
        }
        // Readers show what there is of a picture that breaks off. Some programs leave out the last bytes.
        let is_cut = is_cut || bytes.len() + row.max(2) <= needed;
        bytes.resize(needed, 0);
        Ok(Self { width, height, channels, bits, bytes, is_cut })
    }

    /// `are_places` keeps the numbers as they are, for places in a table.
    fn of_jpx(picture: &jpx::Picture, are_places: bool) -> Self {
        let bits = if picture.colors.iter().any(|channel| channel.bits > 8) { 16 } else { 8 };
        let channels = picture.colors.len();
        let mut bytes = vec![0; picture.width * picture.height * channels * bits / 8];
        let size = bits / 8;
        for (index, channel) in picture.colors.iter().enumerate() {
            let (from, to) = (u32::from(channel.most()), (1_u32 << bits) - 1);
            for (out, value) in bytes.chunks_exact_mut(channels * size).zip(&channel.samples) {
                let value = if are_places { u32::from(*value) } else { (u32::from(*value) * to + from / 2) / from };
                out[index * size..][..size].copy_from_slice(&(value as u16).to_be_bytes()[2 - size..]);
            }
        }
        Self { width: picture.width, height: picture.height, channels, bits, bytes, is_cut: picture.is_cut }
    }

    fn most(&self) -> f64 {
        ((1_u32 << self.bits) - 1).into()
    }

    /// Calls back with the samples of each pixel, from the top left.
    fn each(&self, mut pixel: impl FnMut(&[u16])) {
        let mut values = vec![0_u16; self.channels];
        for row in self.bytes.chunks_exact((self.width * self.channels * self.bits).div_ceil(8)) {
            for column in 0..self.width {
                for (channel, value) in values.iter_mut().enumerate() {
                    let at = column * self.channels + channel;
                    *value = match self.bits {
                        8 => row[at].into(),
                        16 => u16::from_be_bytes([row[at * 2], row[at * 2 + 1]]),
                        bits => {
                            let shift = 8 - bits - at * bits % 8;
                            (row[at * bits / 8] >> shift & ((1 << bits) - 1)).into()
                        }
                    };
                }
                pixel(&values);
            }
        }
    }
}

fn is_jpx(file: &File, dict: &Dict) -> bool {
    let filter = match file.entry(dict, "Filter") {
        Object::Array(filters) => filters.last().map(|filter| file.resolve(filter)).unwrap_or_default(),
        filter => filter,
    };
    filter.name() == Some("JPXDecode")
}

/// A picture of one colour or nothing for each pixel. `None` when it holds no colour at all.
pub fn from_colors(width: u32, height: u32, seen: &[Option<Color>]) -> Option<Image> {
    let first = seen.iter().flatten().next()?;
    let mut pixels = empty(*first);
    let mut alpha = Vec::with_capacity(seen.len());
    for color in seen {
        push(&mut pixels, color.unwrap_or(*first));
        alpha.push(if color.is_some() { 255 } else { 0 });
    }
    let alpha = alpha.contains(&0).then_some(alpha);
    Some(Image { width, height, pixels, alpha })
}

fn empty(like: Color) -> Pixels {
    match like {
        Color::Rgb(_) => Pixels::Rgb(Vec::new()),
        // Grey goes to press as black ink alone.
        Color::Cmyk(_) | Color::Gray(_) => Pixels::Cmyk(Vec::new()),
    }
}

fn push(pixels: &mut Pixels, color: Color) {
    let level = |part: f64| (part * 255.0).round() as u8;
    match (pixels, color) {
        (Pixels::Rgb(out), Color::Rgb(parts)) => out.extend(parts.map(level)),
        (Pixels::Cmyk(out), Color::Cmyk(parts)) => out.extend(parts.map(level)),
        (Pixels::Cmyk(out), Color::Gray(light)) => out.extend([0, 0, 0, level(1.0 - light)]),
        (Pixels::Rgb(out), Color::Gray(light)) => out.extend([level(light); 3]),
        // One space gives colours of one kind only.
        (Pixels::Rgb(out), Color::Cmyk(_)) => out.extend([0; 3]),
        (Pixels::Cmyk(out), Color::Rgb(_)) => out.extend([0; 4]),
    }
}

/// A picture that lets the current colour through where its samples say so.
pub fn read_stencil(file: &File, dict: &Dict, raw: &[u8], color: Color, opacity: f64) -> Result<Found> {
    let samples = Samples::new(file, dict, raw, 1, 1)?;
    let alpha = stencil_alpha(file, dict, &samples, (opacity * 255.0).round() as u8);
    let mut pixels = empty(color);
    (0..alpha.len()).for_each(|_| push(&mut pixels, color));
    let image = Image { width: samples.width as u32, height: samples.height as u32, pixels, alpha: Some(alpha) };
    Ok(Found { image, space: Rc::new(Space::Gray), is_cut: samples.is_cut })
}

/// 0 paints and 1 leaves out, unless `Decode` turns them round.
fn stencil_alpha(file: &File, dict: &Dict, samples: &Samples, painted: u8) -> Vec<u8> {
    let is_turned = dict.get("Decode").map(|decode| file.numbers(decode)).is_some_and(|decode| decode.first() == Some(&1.0));
    let mut alpha = Vec::with_capacity(samples.width * samples.height);
    samples.each(|value| alpha.push(if (value[0] == 0) == is_turned { 0 } else { painted }));
    alpha
}

/// A picture as numbers of 8 bits that its colour space understands.
pub struct Plain {
    pub width: usize,
    pub height: usize,
    pub channels: usize,
    pub bytes: Vec<u8>,
    pub space: Rc<Space>,
    pub meaning: Meaning,
    /// How solid each dot is when that lies in the picture itself, or is so mixed into it that a new mask has to be made.
    pub levels: Option<Vec<u8>>,
}

/// How a file has to describe the numbers.
#[derive(Clone)]
pub struct Meaning {
    /// The entry for the colour space.
    pub space: Object,
    /// Whether an entry `Decode` has done its work or never had any.
    pub is_decoded: bool,
}

/// How a picture says by itself where it is clear.
enum Clear {
    /// As a part of its data.
    Inside,
    /// Colours that do not show.
    Keyed(Vec<f64>),
    /// By a mask whose clear dots were mixed with a colour beforehand.
    Mixed(Rc<Stream>, Vec<f64>),
}

impl Clear {
    fn of(file: &File, dict: &Dict) -> Option<Self> {
        if is_jpx(file, dict) && file.entry(dict, "SMaskInData").number().is_some_and(|kind| kind > 0.0) {
            return Some(Self::Inside);
        }
        match (file.entry(dict, "SMask"), file.entry(dict, "Mask")) {
            (Object::Stream(mask), _) => {
                let matte = file.numbers(mask.dict.get("Matte")?);
                Some(Self::Mixed(mask, matte))
            }
            (_, Object::Array(range)) => Some(Self::Keyed(range.iter().filter_map(|part| file.resolve(part).number()).collect())),
            _ => None,
        }
    }
}

/// Whether a picture needs a new mask when its dots change.
pub fn is_clear_by_itself(file: &File, dict: &Dict) -> bool {
    Clear::of(file, dict).is_some()
}

/// `None` for pictures that are better left as they are: stencils, broken off, or with colours that mean something.
pub fn plain(file: &File, stream: &Stream) -> Result<Option<Plain>> {
    let dict = &stream.dict;
    let bits = file.entry(dict, "BitsPerComponent").number().unwrap_or(8.0) as usize;
    if file.entry(dict, "ImageMask") == Object::Bool(true) {
        return Ok(None);
    }
    let clear = Clear::of(file, dict);
    let mut levels = None;
    let mut matte = None;
    let is_jpx = is_jpx(file, dict);
    let read = |told: &Object| Space::read(file, told, &Dict::default()).map(|space| (space, told.clone()));
    let known = dict.get("ColorSpace").map(read).transpose()?;
    let (mut space, told, samples) = if is_jpx {
        let count = known.as_ref().map(|(space, _)| space.components().max(1));
        let picture = jpx::decode(&file.unpack(dict, file.raw(stream))?.0, count)?;
        let (space, told) = match known {
            Some(known) => known,
            None => {
                let (space, name) = space_of_jpx(&picture)?;
                (space, Object::Name(name.into()))
            }
        };
        let samples = Samples::of_jpx(&picture, matches!(*space, Space::Indexed { .. }));
        if let (Some(Clear::Inside), Some(opacity)) = (&clear, &picture.opacity) {
            levels = Some(opacity.levels());
            matte = picture.is_mixed.then(|| vec![0; space.components()]);
        }
        (space, told, samples)
    } else {
        let Some((space, told)) = known else { return Ok(None) };
        let samples = Samples::new(file, dict, file.raw(stream), space.components().max(1), bits)?;
        (space, told, samples)
    };
    let mut meaning = Meaning { space: told.clone(), is_decoded: is_jpx };
    let Samples { width, height, mut channels, .. } = samples;
    if samples.is_cut {
        return Ok(None);
    }
    let is_indexed = matches!(*space, Space::Indexed { .. });
    match clear {
        Some(Clear::Keyed(range)) => levels = Some(keyed_levels(&samples, &range)),
        Some(Clear::Mixed(mask, colour)) => {
            let (found, size) = soft_levels(file, &mask)?;
            // Only then the colours can be told from what was mixed into them.
            let is_told = size == (width, height) && colour.len() == channels && !dict.contains_key("Decode");
            if !is_told || is_indexed || matches!(*space, Space::Lab { .. }) {
                return Ok(None);
            }
            levels = Some(found);
            matte = Some(colour.iter().map(|part| (part * 255.0).round() as u8).collect());
        }
        _ => {}
    }
    let mut bytes = Vec::with_capacity(width * height * channels);
    if let Space::Indexed { base, table } = &*space.clone() {
        let parts = file.resolve(&told);
        let Some(base_as_told) = parts.array().and_then(|parts| parts.get(1)) else { return Ok(None) };
        channels = base.components();
        let last = (table.len() / channels.max(1)).saturating_sub(1);
        let most = samples.most();
        let decode = dict.get("Decode").filter(|_| !is_jpx).map(|decode| file.numbers(decode)).unwrap_or_default();
        let (low, high) = if let [low, high, ..] = decode[..] { (low, high) } else { (0.0, most) };
        samples.each(|value| {
            let place = low + f64::from(value[0]) / most * (high - low);
            let at = (place.round().max(0.0) as usize).min(last) * channels;
            bytes.extend_from_slice(table.get(at..at + channels).unwrap_or_default());
        });
        space = base.clone();
        meaning = Meaning { space: base_as_told.clone(), is_decoded: true };
    } else if samples.bits == 8 {
        bytes = samples.bytes;
    } else {
        let most = samples.most();
        samples.each(|values| bytes.extend(values.iter().map(|value| (f64::from(*value) / most * 255.0).round() as u8)));
    }
    if channels == 0 || bytes.len() != width * height * channels {
        return Ok(None);
    }
    if let (Some(levels), Some(matte)) = (&levels, matte.filter(|matte| matte.len() == channels)) {
        unmix(&mut bytes, levels, &matte);
    }
    Ok(Some(Plain { width, height, channels, bytes, space, meaning, levels }))
}

/// A dot is clear when all its samples lie in the range of their channel.
fn keyed_levels(samples: &Samples, range: &[f64]) -> Vec<u8> {
    let mut levels = Vec::with_capacity(samples.width * samples.height);
    samples.each(|values| {
        let is_key = values.iter().zip(range.chunks_exact(2)).all(|(v, r)| (r[0]..=r[1]).contains(&f64::from(*v)));
        levels.push(if is_key && !range.is_empty() { 0 } else { 255 });
    });
    levels
}

/// Gives the dots that a mask hides the colour of a neighbour. Else what lies there, black for the most part, gets mixed
/// into the edge of what shows once the picture has fewer dots.
pub fn fill_clear(file: &File, dict: &Dict, plain: &mut Plain) {
    let levels = match (&plain.levels, file.entry(dict, "SMask"), file.entry(dict, "Mask")) {
        (Some(levels), ..) => Ok((levels.clone(), (plain.width, plain.height))),
        (_, Object::Stream(mask), _) => soft_levels(file, &mask),
        (_, _, Object::Stream(mask)) => stencil_levels(file, &mask),
        _ => return,
    };
    let Ok((levels, (across, down))) = levels else { return };
    if !levels.contains(&0) {
        return;
    }
    let Plain { width, height, channels, ref mut bytes, .. } = *plain;
    // The mask can have more dots than the picture, or fewer.
    let (columns, rows) = (width.max(across), height.max(down));
    let mut shows = vec![false; width * height];
    for row in 0..rows {
        let (own, of_mask) = (row * height / rows * width, row * down / rows * across);
        for column in 0..columns {
            shows[own + column * width / columns] |= levels[of_mask + column * across / columns] > 0;
        }
    }
    let line = width * channels;
    let mut known = None;
    for row in 0..height {
        let shows = &shows[row * width..][..width];
        let Some(first) = shows.iter().position(|shows| *shows) else { continue };
        let dots = &mut bytes[row * line..][..line];
        let mut near = first;
        for (column, shows) in shows.iter().enumerate() {
            if *shows {
                near = column;
            } else {
                dots.copy_within(near * channels..(near + 1) * channels, column * channels);
            }
        }
        // Lines in which nothing shows take the one above, or below at the top.
        for empty in known.map_or(0, |known: usize| known + 1)..row {
            bytes.copy_within(known.unwrap_or(row) * line..(known.unwrap_or(row) + 1) * line, empty * line);
        }
        known = Some(row);
    }
    if let Some(known) = known {
        (known + 1..height).for_each(|empty| bytes.copy_within(known * line..(known + 1) * line, empty * line));
    }
}

type Levels = (Vec<u8>, (usize, usize));

/// How solid each dot is that a soft mask covers.
fn soft_levels(file: &File, mask: &Stream) -> Result<Levels> {
    let bits = file.entry(&mask.dict, "BitsPerComponent").number().unwrap_or(8.0) as usize;
    let samples = Samples::new(file, &mask.dict, file.raw(mask), 1, bits)?;
    // The PDF has no say in the range of JPEG 2000.
    let decode = mask.dict.get("Decode").filter(|_| !is_jpx(file, &mask.dict));
    let decode = decode.map(|decode| file.numbers(decode)).unwrap_or_default();
    let (low, high) = if let [low, high] = decode[..] { (low, high) } else { (0.0, 1.0) };
    let most = samples.most();
    let level = |value: u16| ((low + f64::from(value) / most * (high - low)) * 255.0).round() as u8;
    let mut levels = Vec::with_capacity(samples.width * samples.height);
    samples.each(|value| levels.push(level(value[0])));
    Ok((levels, (samples.width, samples.height)))
}

fn stencil_levels(file: &File, mask: &Stream) -> Result<Levels> {
    let samples = Samples::new(file, &mask.dict, file.raw(mask), 1, 1)?;
    Ok((stencil_alpha(file, &mask.dict, &samples, 255), (samples.width, samples.height)))
}

/// What the number of its channels says, for a file that does not say it.
fn space_of_jpx(picture: &jpx::Picture) -> Result<(Rc<Space>, &'static str)> {
    match picture.colors.len() {
        1 => Ok((Rc::new(Space::Gray), "DeviceGray")),
        3 => Ok((Rc::new(Space::Rgb), "DeviceRGB")),
        4 => Ok((Rc::new(Space::Cmyk), "DeviceCMYK")),
        _ => Err(Error::Unsupported("a JPEG 2000 picture with colours of an unknown kind".into())),
    }
}

pub struct Found {
    pub image: Image,
    /// The colours in the file.
    pub space: Rc<Space>,
    /// Whether the data ends before the picture does.
    pub is_cut: bool,
}

/// `opacity` thins the whole picture.
pub fn read(file: &File, dict: &Dict, raw: &[u8], resources: &Dict, opacity: f64) -> Result<Found> {
    let mut own_alpha = None;
    let (space, samples, decode) = if is_jpx(file, dict) {
        let told = dict.get("ColorSpace").map(|space| Space::read(file, space, resources)).transpose()?;
        let picture = jpx::decode(&file.unpack(dict, raw)?.0, told.as_ref().map(|space| space.components().max(1)))?;
        let space = told.map_or_else(|| Ok(space_of_jpx(&picture)?.0), Ok::<_, Error>)?;
        if let Some(opacity) =
            picture.opacity.as_ref().filter(|_| file.entry(dict, "SMaskInData").number().is_some_and(|kind| kind > 0.0))
        {
            own_alpha = Some((opacity.levels(), picture.is_mixed));
        }
        let samples = Samples::of_jpx(&picture, matches!(*space, Space::Indexed { .. }));
        // The PDF has no say in the range of these.
        (space, samples, None)
    } else {
        let space = Space::read(file, dict.get("ColorSpace").unwrap_or(&Object::Null), resources)?;
        let bits = file.entry(dict, "BitsPerComponent").number().unwrap_or(8.0) as usize;
        let samples = Samples::new(file, dict, raw, space.components().max(1), bits)?;
        (space, samples, dict.get("Decode").map(|decode| file.numbers(decode)))
    };
    let mut pixels = colors(decode, &samples, &space);
    let mut size = (samples.width, samples.height);

    let mut alpha = None;
    let mut matte = None;
    if let Some((levels, is_mixed)) = own_alpha {
        alpha = Some((levels, size));
        matte = is_mixed.then(|| vec![0.0; space.components()]);
    } else if let Object::Stream(mask) = file.entry(dict, "SMask") {
        matte = mask.dict.get("Matte").map(|matte| file.numbers(matte)).filter(|matte| matte.len() == space.components());
        alpha = Some(soft_levels(file, &mask)?);
    } else {
        match file.entry(dict, "Mask") {
            Object::Stream(mask) => alpha = Some(stencil_levels(file, &mask)?),
            Object::Array(range) => {
                let range: Vec<_> = range.iter().filter_map(|part| file.resolve(part).number()).collect();
                alpha = Some((keyed_levels(&samples, &range), size));
            }
            _ => {}
        }
    }

    // The finer of picture and mask sets the size.
    if let Some((levels, mask_size)) = &mut alpha
        && *mask_size != size
    {
        let common = (size.0.max(mask_size.0), size.1.max(mask_size.1));
        // A wide picture and a tall mask would make a huge one.
        let common = if (common.0 * common.1) as u64 > MOST_PIXELS / 4 { size } else { common };
        *levels = resized(levels, 1, *mask_size, common);
        pixels = match pixels {
            Pixels::Rgb(bytes) => Pixels::Rgb(resized(&bytes, 3, size, common)),
            Pixels::Cmyk(bytes) => Pixels::Cmyk(resized(&bytes, 4, size, common)),
        };
        size = common;
    }
    let mut alpha = alpha.map(|(levels, _)| levels).filter(|levels| levels.iter().any(|level| *level < 255));
    if let (Some(alpha), Some(matte)) = (&alpha, matte) {
        undo_matte(&mut pixels, alpha, space.color(&matte));
    }
    if opacity < 1.0 {
        let solid = || vec![255; size.0 * size.1];
        let thinned = |level: u8| (f64::from(level) * opacity.max(0.0)).round() as u8;
        alpha = Some(alpha.unwrap_or_else(solid).into_iter().map(thinned).collect());
    }
    let image = Image { width: size.0 as u32, height: size.1 as u32, pixels, alpha };
    Ok(Found { image, space, is_cut: samples.is_cut })
}

/// Takes a colour out that programs mixed into the clear pixels beforehand.
fn undo_matte(pixels: &mut Pixels, alpha: &[u8], matte: Color) {
    let mut one = empty(matte);
    push(&mut one, matte);
    match (pixels, one) {
        (Pixels::Rgb(bytes), Pixels::Rgb(matte)) => unmix(bytes, alpha, &matte),
        (Pixels::Cmyk(bytes), Pixels::Cmyk(matte)) => unmix(bytes, alpha, &matte),
        _ => {}
    }
}

fn unmix(bytes: &mut [u8], alpha: &[u8], matte: &[u8]) {
    for (pixel, solid) in bytes.chunks_exact_mut(matte.len()).zip(alpha) {
        for (part, matte) in pixel.iter_mut().zip(matte).filter(|_| (1..255).contains(solid)) {
            let matte = f32::from(*matte);
            *part = (matte + (f32::from(*part) - matte) * 255.0 / f32::from(*solid)).round() as u8;
        }
    }
}

/// `decode` is the range of each channel when the file gives one.
fn colors(decode: Option<Vec<f64>>, samples: &Samples, space: &Space) -> Pixels {
    let most = samples.most();
    let decode = decode.filter(|decode| decode.len() >= samples.channels * 2);
    let is_indexed = matches!(space, Space::Indexed { .. });
    let color = |values: &[u16]| {
        let share = |value: &u16| f64::from(*value) / most;
        match &decode {
            Some(decode) => {
                let parts = values.iter().zip(decode.chunks_exact(2)).map(|(value, d)| d[0] + share(value) * (d[1] - d[0]));
                space.color(&parts.collect::<Vec<_>>())
            }
            None if is_indexed => space.color(&values.iter().map(|value| f64::from(*value)).collect::<Vec<_>>()),
            None => space.color(&space.in_range(&values.iter().map(share).collect::<Vec<_>>())),
        }
    };
    let mut pixels = empty(color(&vec![0; samples.channels]));
    let size = samples.width * samples.height;
    match (&mut pixels, space, &decode, samples.bits) {
        (Pixels::Rgb(out), Space::Rgb, None, 8) | (Pixels::Cmyk(out), Space::Cmyk, None, 8) => out.clone_from(&samples.bytes),
        // Most pictures repeat few colours, one after another or, with one channel, all over.
        _ if samples.channels == 1 && samples.bits <= 8 => {
            let known: Vec<_> = (0..=most as u16).map(|value| color(&[value])).collect();
            samples.each(|value| push(&mut pixels, known[usize::from(value[0])]));
        }
        _ => {
            let mut last = (vec![0; samples.channels], color(&vec![0; samples.channels]));
            samples.each(|values| {
                if values != &last.0[..] {
                    last = (values.to_vec(), color(values));
                }
                push(&mut pixels, last.1);
            });
        }
    }
    debug_assert!(
        matches!(&pixels, Pixels::Rgb(out) if out.len() == size * 3)
            || matches!(&pixels, Pixels::Cmyk(out) if out.len() == size * 4)
    );
    pixels
}

/// The nearest pixel for each new one.
fn resized(bytes: &[u8], channels: usize, from: (usize, usize), to: (usize, usize)) -> Vec<u8> {
    let mut out = Vec::with_capacity(to.0 * to.1 * channels);
    for row in 0..to.1 {
        let row = row * from.1 / to.1 * from.0;
        for column in 0..to.0 {
            let at = (row + column * from.0 / to.0) * channels;
            out.extend_from_slice(&bytes[at..at + channels]);
        }
    }
    out
}

/// The full names of what a picture inside the content abbreviates.
pub fn full_name(key: &str) -> &str {
    match key {
        "BPC" => "BitsPerComponent",
        "CS" => "ColorSpace",
        "D" => "Decode",
        "DP" => "DecodeParms",
        "F" => "Filter",
        "H" => "Height",
        "IM" => "ImageMask",
        "I" => "Interpolate",
        "W" => "Width",
        other => other,
    }
}
