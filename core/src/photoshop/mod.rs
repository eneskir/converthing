//! Reads the layers of Photoshop files (PSD, and PSB for large ones).

mod bevel;
pub mod blend;
pub mod blur;
mod change;
mod colour;
pub mod compose;
pub mod cursor;
pub mod descriptor;
mod drawing;
mod effects;
mod finish;
pub mod inks;
pub mod lay;
pub mod outline;
pub mod packed;
mod shape;
mod sheet;
mod text;

use crate::document::Blend;
use crate::error::{Error, Result};
use crate::media::raw::Hue;

pub use drawing::{layered, read as drawing};
pub use finish::finish;

use cursor::Cursor;
use descriptor::Object;
use outline::Outline;
use packed::Packed;

/// Above it the computer would run out of memory.
const MOST_DOTS: usize = 1 << 28;
/// Photoshop itself nests ten deep.
const MOST_DEPTH: usize = 100;

pub struct Photo<'a> {
    pub width: usize,
    pub height: usize,
    /// Of a number: 8, 16 or 32.
    pub bits: usize,
    pub hue: Hue,
    /// Bottom first.
    pub layers: Vec<Layer<'a>>,
    /// The angle and the height of the light that the effects of all layers share, in degrees.
    pub light: (f64, f64),
    is_large: bool,
    /// What stands behind the layers, by name.
    pub blocks: Vec<([u8; 4], &'a [u8])>,
}

pub struct Layer<'a> {
    pub name: String,
    pub is_hidden: bool,
    /// Nothing of it can be changed or moved.
    pub is_locked: bool,
    /// 0 is clear and 1 solid, for the layer with its effects and for its own dots.
    pub opacity: f32,
    pub fill: f32,
    pub blend: Blend,
    /// Shows only where the first layer below that is not clipped shows.
    pub is_clipped: bool,
    /// Where its dots lie.
    pub place: Place,
    channels: Vec<(i16, &'a [u8])>,
    pub mask: Option<Mask>,
    pub outline: Option<Outline>,
    /// Which light and dark places of it, and of what lies below, show.
    pub ranges: Option<&'a [u8]>,
    pub what: What<'a>,
    tags: Vec<([u8; 4], &'a [u8])>,
}

pub enum What<'a> {
    Dots,
    Group(Group<'a>),
    /// One colour, a gradient or a pattern, everywhere or inside the outline.
    Fill(Object<'a>),
    Text,
    /// Another file that shows here, a smart object.
    Placed,
    /// Changes the colours of what lies below.
    Change([u8; 4]),
}

pub struct Group<'a> {
    /// Bottom first.
    pub layers: Vec<Layer<'a>>,
    /// Its layers mix with what lies below the group, as if there were no group.
    pub is_through: bool,
    /// The sheet of an artboard.
    pub board: Option<Object<'a>>,
}

/// In dots from the upper left corner; the right and the lower end are the first ones outside.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Place {
    fn read(from: &mut Cursor) -> Option<Self> {
        let [top, left, bottom, right] = [from.whole()?, from.whole()?, from.whole()?, from.whole()?];
        Some(Self { left, top, right, bottom })
    }

    pub fn width(self) -> usize {
        usize::try_from(i64::from(self.right) - i64::from(self.left)).unwrap_or(0)
    }

    pub fn height(self) -> usize {
        usize::try_from(i64::from(self.bottom) - i64::from(self.top)).unwrap_or(0)
    }

    pub fn is_empty(self) -> bool {
        self.width() == 0 || self.height() == 0
    }

    pub fn wider(self, by: i32) -> Self {
        Self {
            left: self.left.saturating_sub(by),
            top: self.top.saturating_sub(by),
            right: self.right.saturating_add(by),
            bottom: self.bottom.saturating_add(by),
        }
    }

    pub fn common(self, other: Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Mask {
    pub place: Place,
    /// What it is around its place; 255 shows the layer.
    pub outside: u8,
    pub is_off: bool,
    pub is_inverted: bool,
    /// Photoshop drew it from the outline of the layer, alone or together with a painted one.
    pub is_from_outline: bool,
    /// The painted one alone, with what it is around its place, if this one holds the outline too.
    painted: Option<(Place, u8)>,
    /// The channel with its dots.
    pub channel: i16,
    /// How much it hides at most, from 0 to 1, and how far its edge is blurred, in dots.
    pub density: f32,
    pub feather: f64,
    pub outline_density: f32,
    pub outline_feather: f64,
}

/// One number for each dot, in bytes with the higher one first.
pub struct Plane {
    pub place: Place,
    pub bytes: usize,
    pub dots: Vec<u8>,
    /// The file ends before it does.
    pub is_cut: bool,
}

impl<'a> Photo<'a> {
    /// Nothing of a file without layers is told apart from one with an empty list of them.
    pub fn read(data: &'a [u8]) -> Result<Self> {
        Self::open(data).unwrap_or_else(|| Err(Error::Damaged("the layers of the Photoshop file cannot be read".into())))
    }

    fn open(data: &'a [u8]) -> Option<Result<Self>> {
        const LAYERS_FURTHER: [[u8; 4]; 3] = [*b"Lr16", *b"Lr32", *b"Layr"];
        let mut from = Cursor::new(data);
        if from.take(4)? != b"8BPS" {
            return None;
        }
        let is_large = from.short()? == 2;
        from.take(6)?;
        from.short()?;
        let (height, width) = (from.count()?, from.count()?);
        let (bits, kind) = (from.short()? as usize, from.short()?);
        if !width.checked_mul(height).is_some_and(|dots| (1..=MOST_DOTS).contains(&dots)) {
            return None;
        }
        let hue = match kind {
            0 | 1 | 2 | 8 => Hue::Grey,
            3 => Hue::Lights,
            // Channels that are inks each never have layers.
            4 | 7 => Hue::Inks,
            9 => Hue::Lab,
            _ => return Some(Err(Error::Unsupported("the colours of this Photoshop file".into()))),
        };
        let table = from.count()?;
        from.take(table)?;
        let resources = from.count()?;
        let resources = from.take(resources)?;
        let mut photo =
            Self { width, height, bits, hue, layers: Vec::new(), light: light(resources), is_large, blocks: Vec::new() };

        let length = from.length(is_large).unwrap_or(0);
        let mut all = Cursor::new(from.take_most(length));
        let length = all.length(is_large).unwrap_or(0);
        let first = all.take_most(length);
        let masks = all.count().unwrap_or(0);
        all.take_most(masks);
        photo.blocks = blocks(&mut all, is_large, 4);
        let further = || photo.blocks.iter().filter(|(name, _)| LAYERS_FURTHER.contains(name)).map(|(_, body)| *body);
        let list = [first].into_iter().chain(further()).find(|list| list.len() > 2);
        if let Some(list) = list
            && matches!(bits, 8 | 16 | 32)
        {
            photo.layers = photo.list(list)?;
        }
        Some(Ok(photo))
    }

    /// The layers in a tree. In the file they stand in one row, the groups between marks.
    fn list(&self, list: &'a [u8]) -> Option<Vec<Layer<'a>>> {
        let mut from = Cursor::new(list);
        let count = from.short()?.unsigned_abs();
        let mut records = Vec::new();
        for _ in 0..count {
            records.push(Record::read(&mut from, self.is_large)?);
        }
        let mut open: Vec<Vec<Layer>> = vec![Vec::new()];
        for record in records {
            let channels = record.channels.iter().map(|&(channel, length)| (channel, from.take_most(length))).collect();
            match record.divider() {
                Some(Divider::Begin) if open.len() <= MOST_DEPTH => open.push(Vec::new()),
                Some(Divider::Begin) => {}
                Some(Divider::End { is_through, blend }) => {
                    let layers = if open.len() > 1 { open.pop()? } else { Vec::new() };
                    let board = [b"artb", b"artd", b"abdd"].into_iter().find_map(|name| record.object(name, 4));
                    let mut group = record.layer(channels, |_| What::Group(Group { layers, is_through, board }));
                    group.blend = blend.unwrap_or(group.blend);
                    open.last_mut()?.push(group);
                }
                None => open.last_mut()?.push(record.layer(channels, What::of)),
            }
        }
        // Groups that nobody closed.
        while open.len() > 1 {
            let layers = open.pop()?;
            open.last_mut()?.extend(layers);
        }
        open.pop()
    }

    /// What of a layer is there in one of its channels: 0 and up for the colours, -1 for how solid the dots are.
    pub fn plane(&self, layer: &Layer, channel: i16) -> Result<Option<Plane>> {
        self.dots(layer, channel, layer.place)
    }

    pub fn mask(&self, layer: &Layer, mask: &Mask) -> Result<Option<Plane>> {
        self.dots(layer, mask.channel, mask.place)
    }

    fn dots(&self, layer: &Layer, channel: i16, place: Place) -> Result<Option<Plane>> {
        let Some((_, data)) = layer.channels.iter().find(|(other, _)| *other == channel) else { return Ok(None) };
        let (width, height) = (place.width(), place.height());
        if width.checked_mul(height).is_none_or(|dots| dots > MOST_DOTS) {
            return Err(Error::Unsupported("a layer of this size".into()));
        }
        let bytes = self.bits / 8;
        let line = width * bytes;
        let packed = Packed { data, line, bits: self.bits, rows: height, listed: height, is_large: self.is_large };
        let (dots, is_cut) = packed.open(0).ok_or_else(|| Error::Unsupported("the way a layer is packed".into()))?;
        Ok(Some(Plane { place, bytes, dots, is_cut }))
    }

    pub fn block(&self, name: &[u8; 4]) -> Option<&'a [u8]> {
        self.blocks.iter().find(|(other, _)| other == name).map(|(_, body)| *body)
    }
}

impl<'a> Layer<'a> {
    /// One of the notes that Photoshop puts beside a layer.
    pub fn tag(&self, name: &[u8; 4]) -> Option<&'a [u8]> {
        find(&self.tags, name)
    }

    pub fn has_channel(&self, channel: i16) -> bool {
        self.channels.iter().any(|(other, _)| *other == channel)
    }

    /// Whether what is clipped to it is mixed with it first, and all of it then with what lies below.
    pub fn takes_clipped_along(&self) -> bool {
        self.tag(b"clbl").and_then(<[u8]>::first) != Some(&0)
    }
}

fn find<'a>(tags: &[([u8; 4], &'a [u8])], name: &[u8; 4]) -> Option<&'a [u8]> {
    tags.iter().find(|(other, _)| other == name).map(|(_, body)| *body)
}

/// A layer as it stands in the file.
struct Record<'a> {
    place: Place,
    /// Each with the length of its dots.
    channels: Vec<(i16, usize)>,
    blend: [u8; 4],
    opacity: u8,
    is_clipped: bool,
    flags: u8,
    mask: Option<Mask>,
    ranges: &'a [u8],
    short_name: &'a [u8],
    tags: Vec<([u8; 4], &'a [u8])>,
}

/// Marks a group; the lower one stands first.
enum Divider {
    Begin,
    End { is_through: bool, blend: Option<Blend> },
}

impl<'a> Record<'a> {
    fn read(from: &mut Cursor<'a>, is_large: bool) -> Option<Self> {
        let place = Place::read(from)?;
        let count = from.short()?;
        let mut channels = Vec::new();
        for _ in 0..count {
            channels.push((from.short()?, from.length(is_large)?));
        }
        from.take(4)?;
        let blend = from.array()?;
        let [opacity, clipping, flags, _] = from.array()?;
        let length = from.count()?;
        let mut more = Cursor::new(from.take(length)?);
        let length = more.count()?;
        let mask = Mask::read(&mut Cursor::new(more.take(length)?), &channels);
        let length = more.count()?;
        let ranges = more.take(length)?;
        let short_name = more.short_name(4)?;
        let tags = blocks(&mut more, is_large, 2);
        Some(Self { place, channels, blend, opacity, is_clipped: clipping != 0, flags, mask, ranges, short_name, tags })
    }

    fn divider(&self) -> Option<Divider> {
        let mut body = Cursor::new(find(&self.tags, b"lsct").or_else(|| find(&self.tags, b"lsdk"))?);
        match body.count()? {
            3 => Some(Divider::Begin),
            1 | 2 => {
                let blend = if body.take(4).is_some() { body.array() } else { None };
                let blend = blend.unwrap_or(self.blend);
                Some(Divider::End { is_through: blend == *b"pass", blend: Blend::named(blend) })
            }
            _ => None,
        }
    }

    /// The descriptor in a note, behind its version of so many bytes.
    fn object(&self, name: &[u8; 4], version: usize) -> Option<Object<'a>> {
        let mut body = Cursor::new(find(&self.tags, name)?);
        body.take(version)?;
        Object::read(&mut body)
    }

    fn layer(self, channels: Vec<(i16, &'a [u8])>, what: impl FnOnce(&Self) -> What<'a>) -> Layer<'a> {
        const HIDDEN: u8 = 1 << 1;
        const PIXELS: u32 = 1 << 1;
        const POSITION: u32 = 1 << 2;
        const ALL: u32 = 1 << 31;
        let what = what(&self);
        let long_name = find(&self.tags, b"luni").and_then(|body| Cursor::new(body).text());
        let name = long_name.unwrap_or_else(|| self.short_name.iter().map(|&letter| char::from(letter)).collect());
        let locks = find(&self.tags, b"lspf").and_then(|body| Cursor::new(body).array()).map_or(0, u32::from_be_bytes);
        let outline = [b"vmsk", b"vsms"].into_iter().find_map(|name| Outline::read(find(&self.tags, name)?));
        let everything = |range: &[u8]| range == [0, 0, 255, 255];
        Layer {
            name,
            is_hidden: self.flags & HIDDEN != 0,
            is_locked: locks & ALL != 0 || locks & PIXELS != 0 && locks & POSITION != 0,
            opacity: f32::from(self.opacity) / 255.0,
            fill: find(&self.tags, b"iOpa").and_then(<[u8]>::first).map_or(1.0, |&fill| f32::from(fill) / 255.0),
            blend: Blend::named(self.blend).unwrap_or(Blend::Normal),
            is_clipped: self.is_clipped,
            place: self.place,
            channels,
            mask: self.mask,
            outline,
            ranges: Some(self.ranges).filter(|ranges| !ranges.chunks_exact(4).all(everything)),
            what,
            tags: self.tags,
        }
    }
}

impl<'a> What<'a> {
    fn of(record: &Record<'a>) -> Self {
        const CHANGES: [&[u8; 4]; 16] = [
            b"brit", b"levl", b"curv", b"expA", b"vibA", b"hue2", b"hue ", b"blnc", b"blwh", b"phfl", b"mixr", b"clrL", b"nvrt",
            b"post", b"thrs", b"grdm",
        ];
        if let Some(change) = CHANGES.into_iter().chain([b"selc"]).find(|name| find(&record.tags, name).is_some()) {
            return Self::Change(*change);
        }
        if find(&record.tags, b"TySh").is_some() {
            return Self::Text;
        }
        if [b"SoLd", b"SoLE", b"PlLd"].into_iter().any(|name| find(&record.tags, name).is_some()) {
            return Self::Placed;
        }
        // A shape of newer versions keeps what fills it apart from its outline.
        let fills = [b"SoCo", b"GdFl", b"PtFl"].into_iter().find_map(|name| record.object(name, 4));
        fills.or_else(|| record.object(b"vscg", 8)).map_or(Self::Dots, Self::Fill)
    }
}

impl Mask {
    fn read(from: &mut Cursor, channels: &[(i16, usize)]) -> Option<Self> {
        const OFF: u8 = 1 << 1;
        const INVERTED: u8 = 1 << 2;
        const FROM_OUTLINE: u8 = 1 << 3;
        const HAS_MORE: u8 = 1 << 4;
        const SHOWN: i16 = -2;
        const PAINTED: i16 = -3;
        const LONG: usize = 36;
        let is_long = from.left() >= LONG;
        let place = Place::read(from)?;
        let (outside, flags) = (from.byte()?, from.byte()?);
        let mut mask = Self {
            place,
            outside,
            is_off: flags & OFF != 0,
            is_inverted: flags & INVERTED != 0,
            is_from_outline: flags & FROM_OUTLINE != 0,
            painted: None,
            channel: SHOWN,
            density: 1.0,
            feather: 0.0,
            outline_density: 1.0,
            outline_feather: 0.0,
        };
        if is_long {
            from.byte()?;
            let outside = from.byte()?;
            let place = Place::read(from)?;
            let is_there = channels.iter().any(|(channel, _)| *channel == PAINTED);
            mask.painted = (is_there && mask.is_from_outline).then_some((place, outside));
        }
        if flags & HAS_MORE != 0 {
            let has = from.byte()?;
            let part = |from: &mut Cursor| from.byte().map(|part| f32::from(part) / 255.0);
            if has & 1 != 0 {
                mask.density = part(from)?;
            }
            if has & 2 != 0 {
                mask.feather = from.fraction()?;
            }
            if has & 4 != 0 {
                mask.outline_density = part(from)?;
            }
            if has & 8 != 0 {
                mask.outline_feather = from.fraction()?;
            }
        }
        channels.iter().any(|(channel, _)| *channel == SHOWN).then_some(mask)
    }
}

/// Notes with a name and a length, up to the end or to what is none.
fn blocks<'a>(from: &mut Cursor<'a>, is_large: bool, step: usize) -> Vec<([u8; 4], &'a [u8])> {
    /// In large files the length of these has eight bytes.
    const LONG: [&[u8; 4]; 13] =
        [b"LMsk", b"Lr16", b"Lr32", b"Layr", b"Mt16", b"Mt32", b"Mtrn", b"Alph", b"FMsk", b"lnk2", b"FEid", b"FXid", b"PxSD"];
    let mut blocks = Vec::new();
    let mut next = || {
        let mark = from.take(4)?;
        if mark != b"8BIM" && mark != b"8B64" {
            return None;
        }
        let name: [u8; 4] = from.array()?;
        let length = from.length(is_large && LONG.contains(&&name))?;
        let body = from.take(length)?;
        from.take_most(length.next_multiple_of(step) - length);
        Some((name, body))
    };
    while let Some(block) = next() {
        blocks.push(block);
    }
    blocks
}

/// The light that all layers share.
fn light(resources: &[u8]) -> (f64, f64) {
    const ANGLE: i16 = 1037;
    const HEIGHT: i16 = 1049;
    let mut from = Cursor::new(resources);
    let mut light = (120.0, 30.0);
    let mut next = || {
        from.take(4)?;
        let name = from.short()?;
        from.short_name(2)?;
        let length = from.count()?;
        let body = from.take(length)?;
        from.take_most(length % 2);
        Some((name, body))
    };
    while let Some((name, body)) = next() {
        let number = Cursor::new(body).whole().map(f64::from);
        match (name, number) {
            (ANGLE, Some(number)) => light.0 = number,
            (HEIGHT, Some(number)) => light.1 = number,
            _ => {}
        }
    }
    light
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::vector::{Point, Segment};

    /// A layer to be put into a file.
    pub struct Made {
        pub name: &'static str,
        pub place: [i32; 4],
        pub blend: &'static [u8; 4],
        pub opacity: u8,
        pub is_clipped: bool,
        pub flags: u8,
        pub mask: Vec<u8>,
        /// Dots as they are, not packed.
        pub channels: Vec<(i16, Vec<u8>)>,
        pub tags: Vec<(&'static [u8; 4], Vec<u8>)>,
    }

    impl Made {
        /// One colour all over a place, which is left, top, right and bottom.
        pub fn flat(name: &'static str, place: [i32; 4], color: &[u8], cover: u8) -> Self {
            let count = ((place[2] - place[0]) * (place[3] - place[1])) as usize;
            let colors = (0..).zip(color).map(|(channel, &number)| (channel, vec![number; count]));
            let channels = std::iter::once((-1, vec![cover; count])).chain(colors).collect();
            let (mask, tags) = (Vec::new(), Vec::new());
            Self { name, place, blend: b"norm", opacity: 255, is_clipped: false, flags: 0, mask, channels, tags }
        }

        pub fn mark(name: &'static str, kind: u32, blend: &'static [u8; 4]) -> Self {
            let body = [&kind.to_be_bytes()[..], b"8BIM", blend].concat();
            Self { tags: vec![(b"lsct", body)], ..Self::flat(name, [0; 4], &[0; 3], 0) }
        }
    }

    /// A file of these colours (3 for red, green and blue, 4 for inks) and layers, without the finished picture.
    pub fn file(is_large: bool, (width, height): (u32, u32), kind: u16, layers: &[Made]) -> Vec<u8> {
        let length = |length: usize| {
            if is_large { (length as u64).to_be_bytes().to_vec() } else { (length as u32).to_be_bytes().to_vec() }
        };
        let long = |value: usize| (value as u32).to_be_bytes();
        let mut list = (layers.len() as i16).to_be_bytes().to_vec();
        for layer in layers {
            let [left, top, right, bottom] = layer.place;
            list.extend([top, left, bottom, right].iter().flat_map(|side| side.to_be_bytes()));
            list.extend((layer.channels.len() as u16).to_be_bytes());
            for (channel, dots) in &layer.channels {
                list.extend(channel.to_be_bytes());
                list.extend(length(dots.len() + 2));
            }
            list.extend([&b"8BIM"[..], layer.blend].concat());
            list.extend([layer.opacity, layer.is_clipped.into(), layer.flags, 0]);
            let mut more = [&long(layer.mask.len())[..], &layer.mask, &long(0), &[0, 0, 0, 0]].concat();
            let letters: Vec<u8> = layer.name.encode_utf16().flat_map(u16::to_be_bytes).collect();
            let name = [&long(letters.len() / 2)[..], &letters].concat();
            for (key, body) in std::iter::once((b"luni", name)).chain(layer.tags.iter().map(|(key, body)| (*key, body.clone()))) {
                let filled = body.len().next_multiple_of(2);
                more.extend([&b"8BIM"[..], key, &long(filled), &body, &vec![0; filled - body.len()]].concat());
            }
            list.extend(long(more.len()));
            list.extend(more);
        }
        for (_, dots) in layers.iter().flat_map(|layer| &layer.channels) {
            list.extend([0, 0]);
            list.extend(dots);
        }
        let numbers = if kind == 1 { 1 } else { kind };
        let mut file = b"8BPS".to_vec();
        file.extend([0, if is_large { 2 } else { 1 }, 0, 0, 0, 0, 0, 0]);
        file.extend(numbers.to_be_bytes());
        file.extend([height.to_be_bytes(), width.to_be_bytes()].concat());
        file.extend([0, 8]);
        file.extend(kind.to_be_bytes());
        file.extend(long(0));
        // Photoshop notes here that it did not put the finished picture into the file.
        let told = [&b"8BIM\x04\x21\0\0"[..], &long(6), &[0, 0, 0, 1, 0, 0]].concat();
        file.extend(long(told.len()));
        file.extend(told);
        file.extend(length(list.len() + 4 + if is_large { 8 } else { 4 }));
        file.extend(length(list.len()));
        file.extend(list);
        file.extend(long(0));
        file.extend([0, 0]);
        file.extend(vec![255; (width * height) as usize * usize::from(numbers)]);
        file
    }

    fn names(layers: &[Layer]) -> String {
        let name = |layer: &Layer| match &layer.what {
            What::Group(group) => format!("{}({})", layer.name, names(&group.layers)),
            _ => layer.name.clone(),
        };
        layers.iter().map(name).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn layers_come_back_in_their_tree() {
        let layers = [
            Made::flat("Paper", [0, 0, 2, 1], &[1, 2, 3], 255),
            Made::mark("</Layer group>", 3, b"norm"),
            Made { is_clipped: true, opacity: 51, blend: b"mul ", ..Made::flat("Ağaç", [-1, 0, 1, 1], &[9, 8, 7], 128) },
            Made { flags: 2, ..Made::mark("Wood", 1, b"pass") },
            Made::mark("Empty", 2, b"scrn"),
        ];
        for is_large in [false, true] {
            let data = file(is_large, (2, 1), 3, &layers);
            let photo = Photo::read(&data).unwrap();
            assert_eq!(names(&photo.layers), "Paper Wood(Ağaç) Empty()");
            let What::Group(wood) = &photo.layers[1].what else { panic!("a group") };
            assert!(photo.layers[1].is_hidden && wood.is_through && photo.layers[2].blend == Blend::Screen);
            let tree = &wood.layers[0];
            assert!(tree.is_clipped && tree.blend == Blend::Multiply && (tree.opacity - 0.2).abs() < 1e-6);
            assert_eq!(tree.place, Place { left: -1, top: 0, right: 1, bottom: 1 });
            assert_eq!(photo.plane(tree, 1).unwrap().unwrap().dots, [8, 8]);
            assert_eq!(photo.plane(tree, -1).unwrap().unwrap().dots, [128, 128]);
            assert!(photo.plane(tree, 5).unwrap().is_none());
        }
    }

    #[test]
    fn locks_masks_and_fill_are_read() {
        let mask = [&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1][..], &[255, 0b1_0010, 1, 51]].concat();
        let mut layer = Made { mask, ..Made::flat("Art", [0, 0, 1, 1], &[0; 3], 255) };
        layer.channels.push((-2, vec![40]));
        layer.tags = vec![(b"lspf", vec![0x80, 0, 0, 0]), (b"iOpa", vec![102, 0, 0, 0])];
        let data = file(false, (1, 1), 3, &[layer]);
        let photo = Photo::read(&data).unwrap();
        let art = &photo.layers[0];
        assert!(art.is_locked && (art.fill - 0.4).abs() < 1e-6);
        let mask = art.mask.as_ref().unwrap();
        assert!(mask.is_off && !mask.is_inverted && mask.outside == 255 && (mask.density - 0.2).abs() < 1e-6);
        assert_eq!(photo.mask(art, mask).unwrap().unwrap().dots, [40]);
    }

    /// A line of an outline: how many knots, or a knot as `[y, x]` three times in parts of the picture.
    fn record(kind: i16, numbers: &[f64]) -> Vec<u8> {
        let mut record = kind.to_be_bytes().to_vec();
        if numbers.len() == 6 {
            record.extend(numbers.iter().flat_map(|number| ((number * 16_777_216.0) as i32).to_be_bytes()));
        } else {
            record.extend(numbers.iter().flat_map(|&number| (number as i16).to_be_bytes()));
        }
        record.resize(26, 0);
        record
    }

    #[test]
    fn a_shape_brings_its_outline_and_its_colour() {
        let knot = |x: f64, y: f64| record(2, &[y, x, y, x, y, x]);
        let outline = [
            vec![0, 0, 0, 3, 0, 0, 0, 0],
            record(6, &[]),
            record(8, &[0.0]),
            record(0, &[3.0, 2.0]),
            knot(0.0, 0.0),
            record(1, &[0.0, 0.5, 0.0, 0.5, 0.5, 1.0]),
            knot(0.0, 0.5),
        ]
        .concat();
        let text = |text: &str| [&(text.len() as u32).to_be_bytes()[..], text.as_bytes()].concat();
        let object = |class: &str, count: u32| [&[0; 4][..], &text(class), &count.to_be_bytes()].concat();
        let number = |name: &str, number: f64| [&text(name)[..], b"doub", &number.to_be_bytes()].concat();
        let color = [object("RGBC", 3), number("Rd  ", 255.0), number("Grn ", 128.0), number("Bl  ", 0.0)].concat();
        let fill = [&16_u32.to_be_bytes()[..], &object("null", 1), &text("Clr "), b"Objc", &color].concat();
        let layer = Made { tags: vec![(b"vmsk", outline), (b"SoCo", fill)], ..Made::flat("Mark", [0; 4], &[0; 3], 0) };
        let data = file(false, (4, 4), 3, &[layer]);
        let photo = Photo::read(&data).unwrap();
        let mark = &photo.layers[0];
        let part = &mark.outline.as_ref().unwrap().parts[0];
        let at = |x: f64, y: f64| Point { x, y };
        let wanted = [
            Segment::Move(at(0.0, 0.0)),
            Segment::Line(at(0.5, 0.0)),
            Segment::Curve(at(1.0, 0.5), at(0.0, 0.5), at(0.0, 0.5)),
            Segment::Line(at(0.0, 0.0)),
            Segment::Close,
        ];
        assert_eq!((&part.path[..], part.way), (&wanted[..], outline::Way::Subtract));
        let What::Fill(fill) = &mark.what else { panic!("a fill") };
        assert_eq!(fill.object("Clr").and_then(|color| color.number("Grn")), Some(128.0));
    }

    #[test]
    fn broken_files_break_nothing() {
        let mask = vec![0; 20];
        let whole = file(false, (2, 1), 3, &[Made { mask, ..Made::flat("Paper", [0, 0, 2, 1], &[1, 2, 3], 255) }]);
        for length in 0..whole.len() {
            if let Ok(photo) = Photo::read(&whole[..length]) {
                photo.layers.iter().for_each(|layer| assert!(photo.plane(layer, 0).is_ok()));
            }
        }
        for at in 0..whole.len() {
            let mut odd = whole.clone();
            odd[at] ^= 0xFF;
            if let Ok(photo) = Photo::read(&odd) {
                photo.layers.iter().for_each(|layer| drop(photo.plane(layer, 0)));
            }
        }
    }
}
