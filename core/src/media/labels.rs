//! What a picture carries beside its pixels: the profile of its colours and what the camera wrote down.
//! Damaged labels count as none; they never stop a conversion.

use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;

use crate::kind::Kind;
use crate::photoshop::inks::Inks;
use crate::profile::{self, ADOBE, ADOBE_POWER, SCREEN};
use crate::traces;

use super::paper::{Colours, Dots, Packing};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Labels {
    /// An ICC profile for RGB colours.
    pub profile: Option<Vec<u8>>,
    /// EXIF without its header: a TIFF structure that begins with its byte order.
    pub camera: Option<Vec<u8>>,
    /// Only written, for JPEG, PNG, TIFF and BMP.
    pub dots_an_inch: Option<u32>,
}

const LARGEST: u64 = 16 << 20;
pub const EXIF: &[u8] = b"Exif\0\0";
const ICC: &[u8] = b"ICC_PROFILE\0";
const TIFF_PROFILE: usize = 34675;
const TIFF_COLOURS: usize = 262;
const TIFF_SMALLER: usize = 254;
const TIFF_TURN: usize = 274;

impl Labels {
    pub fn read(kind: Kind, data: &[u8]) -> Self {
        let (_, camera) = found(kind, data);
        Self { camera: camera.and_then(upright), ..Self::with(own_profile(kind, data)) }
    }

    /// Profiles for other colours than RGB are left out.
    pub fn with(profile: Option<Vec<u8>>) -> Self {
        let profile = profile.filter(|p| at(p, 36, b"acsp") && at(p, 16, b"RGB "));
        Self { profile, ..Self::default() }
    }

    /// Whether the colours look the same without the profile.
    pub fn ordinary_colours(&self) -> bool {
        let name = b"sRGB";
        let wide: Vec<u8> = name.iter().flat_map(|&letter| [0, letter]).collect();
        self.profile.as_ref().is_none_or(|profile| holds(profile, name) || holds(profile, &wide))
    }

    /// Whether a kind can say what its colours look like.
    pub fn have_room_in(kind: Kind) -> bool {
        matches!(kind, Kind::Jpeg | Kind::Png | Kind::WebP | Kind::Tiff | Kind::Pdf)
    }

    /// The same picture with these labels in place of its own, or nothing when its kind has no room for them.
    pub fn write(&self, kind: Kind, data: &[u8]) -> Option<Vec<u8>> {
        match kind {
            Kind::Jpeg => self.in_jpeg(data),
            Kind::Png => self.in_png(data),
            Kind::WebP => self.in_webp(data),
            Kind::Tiff => in_tiff(self.profile.as_deref(), self.dots_an_inch, data),
            Kind::Bmp => {
                let dots = self.dots_an_inch.filter(|_| at(data, 0, b"BM") && data.len() >= 54)?;
                let mut out = data.to_vec();
                out[38..46].copy_from_slice(&[dots_a_metre(dots).to_le_bytes(); 2].concat());
                Some(out)
            }
            _ => None,
        }
    }

    fn in_jpeg(&self, data: &[u8]) -> Option<Vec<u8>> {
        const ROOM: usize = 0xFFFF - 2;
        let (parts, rest) = jpeg_parts(data)?;
        let mut out = vec![0xFF, 0xD8];
        let mut add = |marker: u8, pieces: &[&[u8]]| {
            let length = 2 + pieces.iter().map(|piece| piece.len()).sum::<usize>();
            out.extend([0xFF, marker, (length >> 8) as u8, length as u8]);
            pieces.iter().for_each(|piece| out.extend_from_slice(piece));
        };
        match self.dots_an_inch {
            Some(dots) => {
                let [high, low] = u16::try_from(dots).unwrap_or(u16::MAX).to_be_bytes();
                add(0xE0, &[b"JFIF\0\x01\x01\x01", &[high, low, high, low, 0, 0]]);
            }
            None => parts.iter().filter(|(marker, _)| *marker == 0xE0).for_each(|(_, body)| add(0xE0, &[body])),
        }
        if let Some(camera) = self.camera.as_ref().filter(|camera| camera.len() + EXIF.len() <= ROOM) {
            add(0xE1, &[EXIF, camera]);
        }
        let pieces: Vec<_> = self.profile.iter().flat_map(|profile| profile.chunks(ROOM - ICC.len() - 2)).collect();
        for (place, piece) in pieces.iter().enumerate() {
            add(0xE2, &[ICC, &[place as u8 + 1, pieces.len() as u8], piece]);
        }
        let ours = |marker: u8, body: &[u8]| match marker {
            0xE0 => true,
            0xE1 => body.starts_with(EXIF),
            0xE2 => body.starts_with(ICC),
            _ => false,
        };
        for (marker, body) in parts.iter().filter(|(marker, body)| !ours(*marker, body)) {
            add(*marker, &[body]);
        }
        out.extend_from_slice(rest);
        (pieces.len() < 256).then_some(out)
    }

    fn in_png(&self, data: &[u8]) -> Option<Vec<u8>> {
        let mut out = data.get(..8)?.to_vec();
        let mut add = |name: &[u8], body: &[u8]| add_png_chunk(&mut out, name, body);
        for (name, body) in png_chunks(data) {
            let colours = matches!(name, b"sRGB" | b"gAMA" | b"cHRM" | b"cICP");
            let density = name == b"pHYs" && self.dots_an_inch.is_some();
            if matches!(name, b"eXIf" | b"iCCP") || colours && self.profile.is_some() || density {
                continue;
            }
            add(name, body);
            if name != b"IHDR" {
                continue;
            }
            if let Some(profile) = &self.profile {
                let mut packed = ZlibEncoder::new(b"icc\0\0".to_vec(), Compression::default());
                packed.write_all(profile).ok()?;
                add(b"iCCP", &packed.finish().ok()?);
            }
            if let Some(dots) = self.dots_an_inch {
                let [a, b, c, d] = dots_a_metre(dots).to_be_bytes();
                add(b"pHYs", &[a, b, c, d, a, b, c, d, 1]);
            }
            if let Some(camera) = &self.camera {
                add(b"eXIf", camera);
            }
        }
        Some(out)
    }

    fn in_webp(&self, data: &[u8]) -> Option<Vec<u8>> {
        const HAS_PROFILE: u8 = 0x20;
        const HAS_ALPHA: u8 = 0x10;
        const HAS_CAMERA: u8 = 0x08;
        let chunks: Vec<_> = webp_chunks(data).filter(|(name, _)| !matches!(*name, b"ICCP" | b"EXIF")).collect();
        let mut head = match chunks.first()? {
            (b"VP8X", body) => body.get(..10)?.to_vec(),
            (b"VP8 ", body) => webp_head(le16(body, 6)? & 0x3FFF, le16(body, 8)? & 0x3FFF, 0),
            (b"VP8L", body) => {
                let bits = le32(body, 1)?;
                webp_head((bits & 0x3FFF) + 1, (bits >> 14 & 0x3FFF) + 1, if bits >> 28 & 1 == 1 { HAS_ALPHA } else { 0 })
            }
            _ => return None,
        };
        head[0] &= !(HAS_PROFILE | HAS_CAMERA);
        head[0] |= if self.profile.is_some() { HAS_PROFILE } else { 0 } | if self.camera.is_some() { HAS_CAMERA } else { 0 };
        let mut body = b"WEBP".to_vec();
        let mut add = |name: &[u8], piece: &[u8]| {
            body.extend_from_slice(name);
            body.extend((piece.len() as u32).to_le_bytes());
            body.extend_from_slice(piece);
            body.extend(vec![0; piece.len() % 2]);
        };
        add(b"VP8X", &head);
        self.profile.iter().for_each(|profile| add(b"ICCP", profile));
        chunks.iter().filter(|(name, _)| *name != b"VP8X").for_each(|(name, piece)| add(*name, piece));
        self.camera.iter().for_each(|camera| add(b"EXIF", camera));
        Some([b"RIFF", &(body.len() as u32).to_le_bytes()[..], &body].concat())
    }
}

/// Whether the file is an animation.
pub fn moves(kind: Kind, data: &[u8]) -> bool {
    const MOVING: u8 = 0x02;
    match kind {
        Kind::Png => png_chunks(data).take_while(|(name, _)| *name != b"IDAT").any(|(name, _)| name == b"acTL"),
        Kind::WebP => webp_chunks(data)
            .next()
            .is_some_and(|(name, body)| name == b"VP8X" && body.first().is_some_and(|flags| flags & MOVING != 0)),
        Kind::Gif => gif_pictures(data) > 1,
        Kind::Avif => within(data, b"moov").is_some() && data.get(8..64).is_some_and(|brands| holds(brands, b"avis")),
        _ => false,
    }
}

/// Gives the last picture of a moving WebP the time that is left of so many thousandths of a second.
pub fn end_webp_at(data: &mut [u8], all: usize) {
    const TIME: usize = 12;
    let (mut from, mut end, mut last) = (12, 0, None);
    while let Some(length) = le32(data, from + 4) {
        if at(data, from, b"ANMF")
            && let Some(time) = le24(data, from + 8 + TIME)
        {
            last = Some((from + 8 + TIME, end));
            end += time;
        }
        from = from.saturating_add(8).saturating_add(length + length % 2);
    }
    if let Some((place, begin)) = last.filter(|&(_, begin)| all > begin) {
        data[place..place + 3].copy_from_slice(&((all - begin).min(0xFF_FFFF) as u32).to_le_bytes()[..3]);
    }
}

/// How often an animation is played, 0 for forever.
pub fn plays(kind: Kind, data: &[u8]) -> u32 {
    const AGAIN: &[u8] = b"NETSCAPE2.0\x03\x01";
    let number = |bytes: &[u8]| bytes.iter().fold(0, |all, &byte| all << 8 | u32::from(byte));
    let told = || match kind {
        Kind::Png => Some(number(png_chunks(data).find(|(name, _)| *name == b"acTL")?.1.get(4..8)?)),
        Kind::WebP => {
            let body = webp_chunks(data).find(|(name, _)| *name == b"ANIM")?.1;
            Some(u32::from(u16::from_le_bytes([*body.get(4)?, *body.get(5)?])))
        }
        Kind::Gif => {
            // It tells how often it comes again after the first time, and says nothing if it does not.
            let Some(from) = data.windows(AGAIN.len()).position(|bytes| bytes == AGAIN) else { return Some(1) };
            let again = u32::from(u16::from_le_bytes([*data.get(from + AGAIN.len())?, *data.get(from + AGAIN.len() + 1)?]));
            Some(if again == 0 { 0 } else { again + 1 })
        }
        _ => None,
    };
    told().unwrap_or(0)
}

/// Where its pages are noted; small previews of a page are none. Only a TIFF can have more than one.
pub fn pages(kind: Kind, data: &[u8]) -> Vec<usize> {
    const MOST: usize = 10_000;
    let order = if kind == Kind::Tiff { Order::of(data) } else { None };
    let Some(order) = order else { return vec![0] };
    let next = |list: &usize| order.long(data, list + 2 + order.short(data, *list)? * ENTRY).filter(|&next| next != 0);
    let lists = std::iter::successors(order.long(data, 4), next).take(MOST);
    let is_page = |list: &usize| tiff_value(&order, data, *list, TIFF_SMALLER).unwrap_or(0) & 1 == 0;
    let pages: Vec<_> = lists.filter(is_page).collect();
    if pages.is_empty() { vec![0] } else { pages }
}

/// Makes the page that is noted at `list` the first of a TIFF, and so the only one that is looked at.
pub fn begin_with(data: &mut [u8], list: usize) {
    if let (Some(order), Some(first)) = (Order::of(data), data.get_mut(4..8)) {
        first.copy_from_slice(&order.long_bytes(list));
    }
}

/// How a picture has to be turned to stand upright, as cameras number it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Turn(usize);

impl Default for Turn {
    fn default() -> Self {
        Self(1)
    }
}

impl Turn {
    /// Where a dot of the upright picture lies in the one of this size that was stored.
    pub fn source(self, (x, y): (usize, usize), (w, h): (usize, usize)) -> (usize, usize) {
        match self.0 {
            2 => (w - 1 - x, y),
            3 => (w - 1 - x, h - 1 - y),
            4 => (x, h - 1 - y),
            5 => (y, x),
            6 => (y, h - 1 - x),
            7 => (w - 1 - y, h - 1 - x),
            8 => (w - 1 - y, x),
            _ => (x, y),
        }
    }

    /// Whether its lines run up and down.
    pub fn lies(self) -> bool {
        self.0 > 4
    }

    /// Lays a picture of one point by one upright over a whole page of this size.
    pub fn matrix(self, w: f64, h: f64) -> [f64; 6] {
        match self.0 {
            2 => [-w, 0.0, 0.0, h, w, 0.0],
            3 => [-w, 0.0, 0.0, -h, w, h],
            4 => [w, 0.0, 0.0, -h, 0.0, h],
            5 => [0.0, -h, -w, 0.0, w, h],
            6 => [0.0, -h, w, 0.0, 0.0, h],
            7 => [0.0, h, w, 0.0, 0.0, 0.0],
            8 => [0.0, h, -w, 0.0, w, 0.0],
            _ => [w, 0.0, 0.0, h, 0.0, 0.0],
        }
    }
}

/// What the camera wrote down, as it lies in a file. A TIFF holds it in its own list.
fn notes(kind: Kind, data: &[u8]) -> Option<Vec<u8>> {
    match kind {
        Kind::Jpeg => jpeg(data).1,
        Kind::Png => png(data).1,
        Kind::WebP => webp(data).1,
        Kind::Heic | Kind::Avif => heif(data).1,
        Kind::Psd => photoshop(data).1,
        _ => None,
    }
}

pub fn turn(kind: Kind, data: &[u8]) -> Turn {
    let read = |data: &[u8]| {
        let order = Order::of(data)?;
        tiff_value(&order, data, order.long(data, 4)?, TIFF_TURN).filter(|turn| (1..=8).contains(turn)).map(Turn)
    };
    let found = if kind == Kind::Tiff { read(data) } else { notes(kind, data).and_then(|notes| read(&notes)) };
    found.unwrap_or_default()
}

/// How close its dots lie, across and down, if it says so.
pub fn dots_an_inch(kind: Kind, data: &[u8]) -> Option<[f64; 2]> {
    const CENTIMETRES: f64 = 2.54;
    const METRES: f64 = 0.0254;
    let pair = |across: Option<usize>, down: Option<usize>, unit: f64| Some([across? as f64 * unit, down? as f64 * unit]);
    let own = match kind {
        Kind::Jpeg => jpeg_parts(data).and_then(|(parts, _)| {
            let (_, body) = parts.iter().find(|(marker, body)| *marker == 0xE0 && body.starts_with(b"JFIF\0"))?;
            let unit = [None, Some(1.0), Some(CENTIMETRES)].get(usize::from(*body.get(7)?)).copied().flatten()?;
            pair(be16(body, 8), be16(body, 10), unit)
        }),
        Kind::Png => {
            let body = png_chunks(data).find(|(name, _)| *name == b"pHYs").map(|(_, body)| body);
            body.filter(|body| body.get(8) == Some(&1)).and_then(|body| pair(be32(body, 0), be32(body, 4), METRES))
        }
        Kind::Tiff => tiff_dots(data),
        Kind::Bmp => pair(le32(data, 38), le32(data, 42), METRES),
        Kind::Psd => photoshop_piece(data, 1005).and_then(|body| pair(be32(body, 0), be32(body, 8), 1.0 / 65536.0)),
        _ => None,
    };
    let is_likely = |dots: &[f64; 2]| dots.iter().all(|dots| (1.0..=100_000.0).contains(dots));
    own.filter(is_likely).or_else(|| notes(kind, data).and_then(|notes| tiff_dots(&notes)).filter(is_likely))
}

/// Whether a camera wrote this only because something has to stand there. A sheet of its photo would be wider than a door.
pub fn is_of_a_camera(kind: Kind, data: &[u8], dots_an_inch: [f64; 2]) -> bool {
    const MAKER: usize = 271;
    let has_maker = |notes: &[u8]| Order::of(notes).is_some_and(|order| tiff_values(&order, notes, MAKER).is_some());
    dots_an_inch == [72.0; 2] && notes(kind, data).is_some_and(|notes| has_maker(&notes))
}

/// The same as one whole number, unless its dots are no squares.
pub fn even_dots_an_inch(kind: Kind, data: &[u8]) -> Option<u32> {
    const ALIKE: f64 = 0.01;
    let [across, down] = dots_an_inch(kind, data).filter(|&own| !is_of_a_camera(kind, data, own))?;
    ((across / down - 1.0).abs() < ALIKE).then(|| across.round() as u32)
}

fn dots_a_metre(dots_an_inch: u32) -> u32 {
    (f64::from(dots_an_inch) / 0.0254).round() as u32
}

const ACROSS: usize = 282;
const DOWN: usize = 283;
const UNIT: usize = 296;

fn tiff_dots(data: &[u8]) -> Option<[f64; 2]> {
    let order = Order::of(data)?;
    let list = order.long(data, 4)?;
    let unit = match tiff_value(&order, data, list, UNIT) {
        Some(1) => return None,
        Some(3) => 2.54,
        _ => 1.0,
    };
    let share = |name| {
        let place = tiff_value(&order, data, list, name)?;
        Some(order.long(data, place)? as f64 / order.long(data, place.checked_add(4)?)? as f64 * unit)
    };
    Some([share(ACROSS)?, share(DOWN)?])
}

/// Whether it is packed as photos are, so that its dots are not exactly those it was made of.
pub fn is_packed_with_loss(kind: Kind, data: &[u8]) -> bool {
    match kind {
        Kind::Jpeg | Kind::Heic | Kind::Avif | Kind::Raw | Kind::Jxl => true,
        Kind::WebP => webp_chunks(data).any(|(name, _)| matches!(name, b"VP8 " | b"ANMF")),
        _ => false,
    }
}

/// What a PDF has to know of a JPEG, without its data; nothing if some readers of PDF files could not show it.
pub fn jpeg_for_a_pdf(data: &[u8]) -> Option<Dots> {
    let (parts, _) = jpeg_parts(data)?;
    let (_, frame) = parts.iter().find(|(marker, _)| matches!(marker, 0xC0..=0xCF if ![0xC4, 0xC8, 0xCC].contains(marker)))?;
    let is_usual = parts.iter().any(|(marker, _)| matches!(marker, 0xC0..=0xC2));
    let told = |name: &[u8]| parts.iter().any(|(marker, body)| matches!(marker, 0xE0 | 0xEE) && body.starts_with(name));
    let colours = match *frame.get(5)? {
        1 => Colours::Grey,
        // Channels that are named R, G and B and explained nowhere are read in two ways.
        3 if told(b"JFIF") || told(b"Adobe") || !(at(frame, 6, b"R") && at(frame, 9, b"G")) => Colours::Rgb,
        4 => Colours::Inks,
        _ => return None,
    };
    let (height, width) = (be16(frame, 1)?, be16(frame, 3)?);
    let packing = Packing::Jpeg { is_inverted: colours == Colours::Inks && told(b"Adobe") };
    let can_be_shown = is_usual && frame.first() == Some(&8) && width > 0 && height > 0;
    can_be_shown.then_some(Dots { width, height, colours, data: Vec::new(), packing })
}

/// The profile of a JPEG, if it is one for these colours.
pub fn jpeg_profile(data: &[u8], colours: Colours) -> Option<Vec<u8>> {
    let name = match colours {
        Colours::Grey => b"GRAY",
        Colours::Rgb => b"RGB ",
        Colours::Inks => b"CMYK",
    };
    own_profile(Kind::Jpeg, data).filter(|profile| at(profile, 16, name))
}

/// The packed lines of a PNG, which a PDF reads just as they are; nothing if it has see-through places.
pub fn png_for_a_pdf(data: &[u8]) -> Option<Dots> {
    let all = |wanted: &[u8; 4]| {
        let bodies: Vec<_> = png_chunks(data).filter(|(name, _)| *name == wanted).map(|(_, body)| body).collect();
        bodies.concat()
    };
    let head = all(b"IHDR");
    let (width, height, depth) = (be32(&head, 0)?, be32(&head, 4)?, usize::from(*head.get(8)?));
    let (colours, table) = match head.get(9)? {
        0 => (Colours::Grey, Vec::new()),
        2 => (Colours::Rgb, Vec::new()),
        3 => (Colours::Rgb, Some(all(b"PLTE")).filter(|table| table.len() >= 3)?),
        _ => return None,
    };
    Some(Dots { width, height, colours, data: all(b"IDAT"), packing: Packing::Png { depth, table } })
}

/// Whether its colours are inks: cyan, magenta, yellow and black.
pub fn is_for_print(kind: Kind, data: &[u8]) -> bool {
    const TIFF_INKS: usize = 5;
    const PHOTOSHOP_INKS: usize = 4;
    match kind {
        Kind::Jpeg => jpeg_parts(data).is_some_and(|(parts, _)| {
            let frame = parts.iter().find(|(marker, _)| matches!(marker, 0xC0..=0xCF if ![0xC4, 0xC8, 0xCC].contains(marker)));
            frame.and_then(|(_, body)| body.get(5)) == Some(&4)
        }),
        Kind::Tiff => {
            Order::of(data).and_then(|order| tiff_value(&order, data, order.long(data, 4)?, TIFF_COLOURS)) == Some(TIFF_INKS)
        }
        Kind::Psd => be16(data, 24) == Some(PHOTOSHOP_INKS),
        _ => false,
    }
}

/// The profile for whatever colours the picture has, also where a file tells only what one would say.
pub fn own_profile(kind: Kind, data: &[u8]) -> Option<Vec<u8>> {
    let (profile, camera) = found(kind, data);
    let told = || match kind {
        Kind::Png => png_lights(data),
        _ => camera.is_some_and(|camera| is_adobe(&camera) == Some(true)).then(|| profile::written(ADOBE_POWER, Some(ADOBE)))?,
    };
    profile.filter(|profile| at(profile, 36, b"acsp")).or_else(told)
}

fn found(kind: Kind, data: &[u8]) -> Found {
    match kind {
        Kind::Jpeg => jpeg(data),
        Kind::Png => png(data),
        Kind::WebP => webp(data),
        Kind::Heic | Kind::Avif => heif(data),
        Kind::Tiff => (tiff_profile(data), None),
        Kind::Psd => photoshop(data),
        _ => (None, None),
    }
}

/// Whether a camera notes that its colours are those of Adobe RGB.
fn is_adobe(camera: &[u8]) -> Option<bool> {
    const NOTES: usize = 34665;
    const COLOURS: usize = 40961;
    const RULES: usize = 40965;
    const ADOBE_COLOURS: usize = 2;
    let order = Order::of(camera)?;
    let notes = tiff_value(&order, camera, order.long(camera, 4)?, NOTES)?;
    if tiff_value(&order, camera, notes, COLOURS) == Some(ADOBE_COLOURS) {
        return Some(true);
    }
    let rules = tiff_value(&order, camera, notes, RULES)?;
    Some(order.long_bytes(tiff_value(&order, camera, rules, 1)?) == *b"R03\0")
}

/// What a PNG says of its lights without a profile, if they are not those of every screen.
fn png_lights(data: &[u8]) -> Option<Vec<u8>> {
    let find = |wanted: &[u8; 4]| png_chunks(data).find(|(name, _)| *name == wanted).map(|(_, body)| body);
    if [b"sRGB", b"iCCP", b"cICP"].into_iter().any(|name| find(name).is_some()) {
        return None;
    }
    let number = |body: &[u8], at: usize| Some(be32(body, at * 4)? as f64 / 100_000.0);
    let power = 1.0 / number(find(b"gAMA")?, 0).filter(|power| (0.1..=10.0).contains(power))?;
    let corners = find(b"cHRM").and_then(|body| {
        let corner = |at: usize| Some([number(body, at)?, number(body, at + 1)?]);
        Some([corner(0)?, corner(2)?, corner(4)?, corner(6)?])
    });
    let has_colours = find(b"IHDR")?.get(9)? & 2 != 0;
    let corners = corners.unwrap_or(SCREEN);
    let is_near = |one: &[f64; 2], other: &[f64; 2]| one.iter().zip(other).all(|(one, other)| (one - other).abs() < 0.004);
    if (power - 2.2).abs() < 0.06 && corners.iter().zip(&SCREEN).all(|(one, other)| is_near(one, other)) {
        return None;
    }
    profile::written(power, has_colours.then_some(corners))
}

/// Which lights the numbers of a picture stand for and how they go, where the file tells it by the numbers of H.273.
pub fn told_lights(kind: Kind, data: &[u8]) -> Option<[u8; 2]> {
    match kind {
        Kind::Png => {
            let (_, told) = png_chunks(data).find(|(name, _)| *name == b"cICP")?;
            Some([*told.first()?, *told.get(1)?])
        }
        Kind::Heic | Kind::Avif => {
            let properties = within(within(within(data, b"meta")?.get(4..)?, b"iprp")?, b"ipco")?;
            let told = boxes(properties).filter(|(name, _)| *name == b"colr").find_map(|(_, body)| body.strip_prefix(b"nclx"))?;
            Some([be16(told, 0)? as u8, be16(told, 2)? as u8])
        }
        _ => None,
    }
}

/// The profile for the inks of a picture.
pub fn print_profile(kind: Kind, data: &[u8]) -> Option<Vec<u8>> {
    own_profile(kind, data).filter(|profile| at(profile, 16, b"CMYK"))
}

/// Whether a TIFF is cut into tiles.
pub fn has_tiles(kind: Kind, data: &[u8]) -> bool {
    const TILE: usize = 322;
    kind == Kind::Tiff && Order::of(data).is_some_and(|order| tiff_values(&order, data, TILE).is_some())
}

/// Whether Photoshop was told not to put the finished picture beside the layers.
pub fn lacks_its_picture(kind: Kind, data: &[u8]) -> bool {
    const VERSION: usize = 1057;
    kind == Kind::Psd && photoshop_piece(data, VERSION).and_then(|body| body.get(4)) == Some(&0)
}

/// The inks that were mixed for it, if there are others than the usual four.
pub fn own_inks(kind: Kind, data: &[u8]) -> Option<Inks> {
    const TIFF_INKS: usize = 5;
    const TIFF_SET: usize = 332;
    const TIFF_CHANNELS: usize = 277;
    const TIFF_BEYOND: usize = 338;
    const OTHERS: usize = 2;
    match kind {
        Kind::Psd => Inks::of_photoshop(data),
        Kind::Tiff => {
            let order = Order::of(data)?;
            let one = |name| tiff_values(&order, data, name).and_then(|values| values.first().copied());
            if one(TIFF_COLOURS) != Some(TIFF_INKS) || one(TIFF_SET) != Some(OTHERS) {
                return None;
            }
            let beyond = tiff_values(&order, data, TIFF_BEYOND).map_or(0, |beyond| beyond.len());
            Inks::of_tiff(&order, data, one(TIFF_CHANNELS)?.checked_sub(beyond)?)
        }
        _ => None,
    }
}

/// Whether a PDF gets them just as they are.
pub fn has_inks_for_a_pdf(kind: Kind, data: &[u8]) -> bool {
    own_inks(kind, data).map_or_else(|| is_for_print(kind, data), |inks| inks.are_all_inks())
}

/// What a kind without these inks shows of them, and what the file does not say of them.
pub fn lost_of_inks(kind: Kind, data: &[u8], to: Kind) -> Vec<String> {
    const DUOTONE: usize = 8;
    let Some(inks) = own_inks(kind, data) else {
        let is_duotone = kind == Kind::Psd && be16(data, 24) == Some(DUOTONE);
        return if is_duotone { vec!["its coloured inks (duotone) became grey".to_owned()] } else { Vec::new() };
    };
    let is_mixed = inks.has_own() && !(to == Kind::Pdf && inks.are_all_inks());
    let mixed = is_mixed.then(|| "its own inks became screen colours".to_owned());
    let unknown =
        inks.unknown().map(|name| format!("the file does not tell the colour of its ink {name}, so it can look different"));
    mixed.into_iter().chain(unknown).collect()
}

/// Whether a second picture in the file tells how much of the first can be seen through.
pub fn has_alpha_beside(kind: Kind, data: &[u8]) -> bool {
    let names: [&[u8]; 2] = [b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha", b"urn:mpeg:hevc:2015:auxid:1"];
    matches!(kind, Kind::Heic | Kind::Avif)
        && within(data, b"meta").is_some_and(|meta| names.iter().any(|name| holds(meta, name)))
}

/// The profile and the camera's notes, as they lie in a file.
type Found = (Option<Vec<u8>>, Option<Vec<u8>>);

fn holds(bytes: &[u8], part: &[u8]) -> bool {
    bytes.windows(part.len()).any(|w| w == part)
}

fn at(data: &[u8], from: usize, mark: &[u8]) -> bool {
    data.get(from..).is_some_and(|rest| rest.starts_with(mark))
}

pub fn number(data: &[u8], from: usize, length: usize) -> Option<usize> {
    let bytes = data.get(from..from.checked_add(length)?)?;
    Some(bytes.iter().fold(0, |value, &byte| value << 8 | usize::from(byte)))
}

fn be16(data: &[u8], from: usize) -> Option<usize> {
    number(data, from, 2)
}

fn be32(data: &[u8], from: usize) -> Option<usize> {
    number(data, from, 4)
}

fn le16(data: &[u8], from: usize) -> Option<usize> {
    Some(be16(data, from)?.swap_bytes() >> (usize::BITS - 16))
}

fn le32(data: &[u8], from: usize) -> Option<usize> {
    Some(be32(data, from)?.swap_bytes() >> (usize::BITS - 32))
}

fn le24(data: &[u8], from: usize) -> Option<usize> {
    Some(le16(data, from)? | usize::from(*data.get(from + 2)?) << 16)
}

fn part(data: &[u8], from: usize, length: usize) -> Option<&[u8]> {
    data.get(from..from.checked_add(length)?)
}

pub type Parts<'a> = Vec<(u8, &'a [u8])>;

/// The same picture with a comment of spaces that brings it to `least` bytes, for forms that refuse light files.
pub fn filled(kind: Kind, data: &[u8], least: u64) -> Option<Vec<u8>> {
    const HEAD: usize = 4;
    const ROOM: usize = 0xFFFF - 2;
    let missing = usize::try_from(least).ok()?.checked_sub(data.len()).filter(|&missing| missing > 0)?;
    if kind != Kind::Jpeg {
        return None;
    }
    let first = data.get(..2)?;
    let (parts, _) = jpeg_parts(data)?;
    // A reader may look for the first part right at the beginning.
    let from = 2 + parts.first().map_or(0, |(_, body)| HEAD + body.len());
    let mut out = [first, data.get(2..from)?].concat();
    let mut left = missing;
    while left > 0 {
        let body = left.saturating_sub(HEAD).min(ROOM);
        out.extend([0xFF, 0xFE, ((body + 2) >> 8) as u8, (body + 2) as u8]);
        out.resize(out.len() + body, b' ');
        left = left.saturating_sub(HEAD + body);
    }
    out.extend_from_slice(data.get(from..)?);
    Some(out)
}

/// The parts before the picture itself, each with its marker, and everything from there on.
pub fn jpeg_parts(data: &[u8]) -> Option<(Parts<'_>, &[u8])> {
    let mut parts = Vec::new();
    let mut from = 2;
    while at(data, from, &[0xFF]) {
        let marker = *data.get(from + 1)?;
        match marker {
            0xFF => from += 1,
            0xD8..=0xDA => break,
            _ => {
                let length = be16(data, from + 2)?;
                parts.push((marker, part(data, from + 4, length.checked_sub(2)?)?));
                from += 2 + length;
            }
        }
    }
    Some((parts, data.get(from..)?))
}

fn jpeg(data: &[u8]) -> Found {
    let (parts, _) = jpeg_parts(data).unwrap_or_default();
    let mut pieces: Vec<_> =
        parts.iter().filter(|(marker, _)| *marker == 0xE2).filter_map(|(_, body)| body.strip_prefix(ICC)).collect();
    pieces.sort_by_key(|piece| piece.first().copied());
    let profile: Vec<u8> = pieces.iter().filter_map(|piece| piece.get(2..)).flatten().copied().collect();
    let camera = parts.iter().filter(|(marker, _)| *marker == 0xE1).find_map(|(_, body)| body.strip_prefix(EXIF));
    (Some(profile), camera.map(<[u8]>::to_vec))
}

pub fn add_png_chunk(out: &mut Vec<u8>, name: &[u8], body: &[u8]) {
    out.extend((body.len() as u32).to_be_bytes());
    out.extend_from_slice(name);
    out.extend_from_slice(body);
    let mut sum = flate2::Crc::new();
    sum.update(name);
    sum.update(body);
    out.extend(sum.sum().to_be_bytes());
}

/// The parts of a PNG, each with its name.
pub fn png_chunks(data: &[u8]) -> impl Iterator<Item = (&[u8; 4], &[u8])> {
    let mut from = 8;
    std::iter::from_fn(move || {
        let length = be32(data, from)?;
        let name = part(data, from + 4, 4)?.try_into().ok()?;
        let body = part(data, from + 8, length)?;
        from += 12 + length;
        Some((name, body))
    })
}

fn png(data: &[u8]) -> Found {
    let find = |wanted: &[u8; 4]| png_chunks(data).find(|(name, _)| *name == wanted).map(|(_, body)| body);
    let profile = find(b"iCCP").and_then(|body| {
        let packed = body.get(body.iter().position(|&byte| byte == 0)? + 2..)?;
        let mut profile = Vec::new();
        ZlibDecoder::new(packed).take(LARGEST).read_to_end(&mut profile).ok()?;
        Some(profile)
    });
    (profile, find(b"eXIf").map(<[u8]>::to_vec))
}

pub fn webp_chunks(data: &[u8]) -> impl Iterator<Item = (&[u8; 4], &[u8])> {
    let mut from = 12;
    std::iter::from_fn(move || {
        let name = part(data, from, 4)?.try_into().ok()?;
        let length = le32(data, from + 4)?;
        let body = part(data, from + 8, length)?;
        from += 8 + length + length % 2;
        Some((name, body))
    })
}

fn webp_head(width: usize, height: usize, flags: u8) -> Vec<u8> {
    let side = |length: usize| (length.saturating_sub(1) as u32).to_le_bytes();
    [&[flags, 0, 0, 0][..], &side(width)[..3], &side(height)[..3]].concat()
}

fn webp(data: &[u8]) -> Found {
    let find = |wanted: &[u8; 4]| webp_chunks(data).find(|(name, _)| *name == wanted).map(|(_, body)| body);
    let camera = find(b"EXIF").map(|body| body.strip_prefix(EXIF).unwrap_or(body).to_vec());
    (find(b"ICCP").map(<[u8]>::to_vec), camera)
}

pub fn boxes(data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut from = 0;
    std::iter::from_fn(move || {
        let (length, head) = match be32(data, from)? {
            0 => (data.len() - from, 8),
            1 => (number(data, from + 8, 8)?, 16),
            length => (length, 8),
        };
        let name = part(data, from + 4, 4)?;
        let body = part(data, from + head, length.checked_sub(head)?)?;
        from += length;
        Some((name, body))
    })
}

pub fn within<'a>(data: &'a [u8], wanted: &[u8]) -> Option<&'a [u8]> {
    boxes(data).find(|(name, _)| *name == wanted).map(|(_, body)| body)
}

fn heif(data: &[u8]) -> Found {
    let Some(meta) = within(data, b"meta").and_then(|body| body.get(4..)) else { return (None, None) };
    let properties = within(meta, b"iprp").and_then(|body| within(body, b"ipco"));
    let mut profiles = properties.into_iter().flat_map(boxes).filter(|(name, _)| *name == b"colr").map(|(_, body)| body);
    let profile = profiles.find_map(|body| body.strip_prefix(b"prof").filter(|profile| at(profile, 16, b"RGB ")));
    (profile.map(<[u8]>::to_vec), heif_camera(data, meta))
}

fn heif_camera(data: &[u8], meta: &[u8]) -> Option<Vec<u8>> {
    let (item, _) = heif_items(meta)?.into_iter().find(|(_, kind)| *kind == Item::Camera)?;
    let (from, length) = heif_place(within(meta, b"iloc")?, item)?;
    let body = part(data, from, length)?;
    let begin = be32(body, 0)?.checked_add(4)?;
    body.get(begin..).map(<[u8]>::to_vec)
}

/// What an item of a HEIF holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Camera,
    /// What programs write about the picture as XML.
    Packet,
    Else,
}

/// The items of a HEIF by their numbers.
pub fn heif_items(meta: &[u8]) -> Option<Vec<(usize, Item)>> {
    let list = within(meta, b"iinf")?;
    let entries = boxes(list.get(if list.first()? == &0 { 6 } else { 8 }..)?);
    let item = |entry: &[u8]| {
        let wide = if entry.first()? == &2 { 2 } else { 4 };
        let item = match part(entry, 4 + wide + 2, 4)? {
            b"Exif" => Item::Camera,
            b"mime" if holds(entry, b"application/rdf+xml") => Item::Packet,
            _ => Item::Else,
        };
        Some((number(entry, 4, wide)?, item))
    };
    Some(entries.filter(|(name, _)| *name == b"infe").filter_map(|(_, entry)| item(entry)).collect())
}

/// Where an item lies in the file.
pub fn heif_place(places: &[u8], wanted: usize) -> Option<(usize, usize)> {
    let version = *places.first()?;
    let sizes = be16(places, 4)?;
    let [offset, length, base, index] = [12, 8, 4, 0].map(|shift| sizes >> shift & 15);
    let index = if version == 0 { 0 } else { index };
    let wide = if version < 2 { 2 } else { 4 };
    let count = number(places, 6, wide)?;
    let mut from = 6 + wide;
    for _ in 0..count {
        let item = number(places, from, wide)?;
        from += wide;
        let inside_file = version == 0 || be16(places, from)? & 15 == 0;
        from += if version == 0 { 2 } else { 4 };
        let start = number(places, from, base)?;
        let pieces = be16(places, from + base)?;
        from += base + 2;
        if item == wanted {
            let place = start.checked_add(number(places, from + index, offset)?)?;
            return (inside_file && pieces == 1).then_some((place, number(places, from + index + offset, length)?));
        }
        from += pieces * (index + offset + length);
    }
    None
}

fn photoshop(data: &[u8]) -> Found {
    let piece = |name| photoshop_piece(data, name).map(<[u8]>::to_vec);
    (piece(1039), piece(1058))
}

/// The notes that Photoshop puts before the layers.
pub fn photoshop_notes(data: &[u8]) -> Option<&[u8]> {
    let start = 30_usize.checked_add(be32(data, 26)?)?;
    part(data, start + 4, be32(data, start)?)
}

/// One of them.
pub fn photoshop_piece(data: &[u8], wanted: usize) -> Option<&[u8]> {
    piece_of(photoshop_notes(data)?, wanted)
}

/// One of these notes by its number.
pub fn piece_of(notes: &[u8], wanted: usize) -> Option<&[u8]> {
    let mut from = 0;
    while at(notes, from, b"8BIM") {
        let name = notes.get(from + 6).map_or(0, |&length| usize::from(length) + 1);
        let body = from + 6 + name + name % 2;
        let piece = be32(notes, body).and_then(|length| part(notes, body + 4, length))?;
        if be16(notes, from + 4) == Some(wanted) {
            return Some(piece);
        }
        from = body + 4 + piece.len() + piece.len() % 2;
    }
    None
}

/// Numbers of a TIFF structure, in the order it names at its beginning.
pub struct Order {
    little: bool,
}

impl Order {
    pub fn of(data: &[u8]) -> Option<Self> {
        match data.get(..4)? {
            b"II*\0" => Some(Self { little: true }),
            b"MM\0*" => Some(Self { little: false }),
            _ => None,
        }
    }

    pub fn is_little(&self) -> bool {
        self.little
    }

    pub fn short(&self, data: &[u8], from: usize) -> Option<usize> {
        if self.little { le16(data, from) } else { be16(data, from) }
    }

    pub fn long(&self, data: &[u8], from: usize) -> Option<usize> {
        if self.little { le32(data, from) } else { be32(data, from) }
    }

    pub fn short_bytes(&self, value: u16) -> [u8; 2] {
        if self.little { value.to_le_bytes() } else { value.to_be_bytes() }
    }

    pub fn long_bytes(&self, value: usize) -> [u8; 4] {
        if self.little { (value as u32).to_le_bytes() } else { (value as u32).to_be_bytes() }
    }
}

const ENTRY: usize = 12;

/// The pixels already stand upright, and the small preview inside does not: the first is noted, the second let go.
pub(super) fn upright(mut camera: Vec<u8>) -> Option<Vec<u8>> {
    let order = Order::of(&camera)?;
    let list = order.long(&camera, 4)?;
    let count = order.short(&camera, list)?;
    camera.get(list..list + 2 + count * ENTRY + 4)?;
    for entry in (0..count).map(|n| list + 2 + n * ENTRY) {
        if order.short(&camera, entry)? == TIFF_TURN {
            camera[entry + 8..entry + 10].copy_from_slice(&order.short_bytes(1));
        }
    }
    traces::without_preview(&mut camera);
    Some(camera)
}

/// A single whole number a list of a TIFF names.
fn tiff_value(order: &Order, data: &[u8], list: usize, name: usize) -> Option<usize> {
    const SHORT: usize = 3;
    let mut entries = (0..order.short(data, list)?).map(|n| list + 2 + n * ENTRY);
    let entry = entries.find(|&entry| order.short(data, entry) == Some(name))?;
    if order.short(data, entry + 2)? == SHORT { order.short(data, entry + 8) } else { order.long(data, entry + 8) }
}

/// The whole numbers, or the bytes, that the first list of a TIFF names.
pub fn tiff_values(order: &Order, data: &[u8], name: usize) -> Option<Vec<usize>> {
    let list = order.long(data, 4)?;
    let mut entries = (0..order.short(data, list)?).map(|n| list + 2 + n * ENTRY);
    let entry = entries.find(|&entry| order.short(data, entry) == Some(name))?;
    let count = order.long(data, entry + 4).filter(|&count| (1..=data.len()).contains(&count))?;
    let size = match order.short(data, entry + 2)? {
        1 | 2 | 7 => 1,
        3 => 2,
        4 => 4,
        _ => return None,
    };
    let from = if count * size <= 4 { entry + 8 } else { order.long(data, entry + 8)? };
    let value = |at: usize| match size {
        1 => data.get(at).copied().map(usize::from),
        2 => order.short(data, at),
        _ => order.long(data, at),
    };
    (0..count).map(|n| value(from + n * size)).collect()
}

/// Numbers that can have parts, of which some are told as one whole number by another.
pub fn tiff_fractions(order: &Order, data: &[u8], name: usize) -> Option<Vec<f64>> {
    const SHARE: usize = 5;
    let list = order.long(data, 4)?;
    let mut entries = (0..order.short(data, list)?).map(|n| list + 2 + n * ENTRY);
    let entry = entries.find(|&entry| order.short(data, entry) == Some(name))?;
    if order.short(data, entry + 2)? != SHARE {
        return tiff_values(order, data, name).map(|values| values.into_iter().map(|value| value as f64).collect());
    }
    let count = order.long(data, entry + 4).filter(|&count| count <= data.len() / 8)?;
    let from = order.long(data, entry + 8)?;
    let share = |at: usize| Some(order.long(data, at)? as f64 / order.long(data, at + 4)?.max(1) as f64);
    (0..count).map(|n| share(from + n * 8)).collect()
}

/// A TIFF of the kind that is made for files over 4 GB (BigTIFF), as a usual one. Nothing if it is no such file or too large.
pub fn as_usual_tiff(data: &[u8]) -> Option<Vec<u8>> {
    const BIG_ENTRY: usize = 20;
    const MOST: usize = 10_000;
    /// Lists that only the notes of a camera and small copies of a page have.
    const FURTHER: [usize; 4] = [330, 34665, 34853, 40965];
    let is_little = data.starts_with(b"II+\0");
    if !is_little && !data.starts_with(b"MM\0+") {
        return None;
    }
    let order = Order { little: is_little };
    let place = |from: usize| {
        let (one, other) = (order.long(data, from)?, order.long(data, from + 4)?);
        usize::try_from(if is_little { one as u64 | (other as u64) << 32 } else { (one as u64) << 32 | other as u64 }).ok()
    };
    let mut out = data.to_vec();
    let mut link = 4;
    let mut list = place(8)?;
    for _ in 0..MOST {
        if list == 0 {
            break;
        }
        let count = place(list).filter(|&count| count <= usize::from(u16::MAX))?;
        let mut entries = Vec::new();
        for entry in (0..count).map(|number| list + 8 + number * BIG_ENTRY) {
            let (name, kind) = (order.short(data, entry)?, order.short(data, entry + 2)?);
            let size = *[0, 1, 1, 2, 4, 8, 1, 1, 2, 4, 8, 4, 8, 4, 0, 0, 8, 8, 8].get(kind)?;
            if FURTHER.contains(&name) || size == 0 {
                continue;
            }
            let count = place(entry + 4)?;
            let length = count.checked_mul(size)?;
            let from = if length <= 8 { entry + 12 } else { place(entry + 12)? };
            // Places of eight bytes become places of four.
            let (kind, body) = if kind >= 16 {
                let places: Option<Vec<_>> = (0..count).map(|at| u32::try_from(place(from + at * 8)?).ok()).collect();
                (4, places?.into_iter().flat_map(|place| order.long_bytes(place as usize)).collect())
            } else {
                (kind, part(data, from, length)?.to_vec())
            };
            entries.push((name, kind, count, body));
        }
        let mut new = order.short_bytes(entries.len() as u16).to_vec();
        for (name, kind, count, mut body) in entries {
            new.extend(order.short_bytes(name as u16));
            new.extend(order.short_bytes(kind as u16));
            new.extend(order.long_bytes(count));
            if body.len() > 4 {
                out.resize(out.len().next_multiple_of(2), 0);
                new.extend(order.long_bytes(out.len()));
                out.append(&mut body);
            } else {
                body.resize(4, 0);
                new.extend(body);
            }
        }
        out.resize(out.len().next_multiple_of(2), 0);
        let begin = out.len();
        u32::try_from(begin + new.len() + 4).ok()?;
        out[link..link + 4].copy_from_slice(&order.long_bytes(begin));
        link = begin + new.len();
        out.append(&mut new);
        out.extend([0; 4]);
        list = place(list + 8 + count * BIG_ENTRY)?;
    }
    out[..4].copy_from_slice(if is_little { b"II*\0" } else { b"MM\0*" });
    Some(out)
}

/// The pictures of a GIF, counted by walking over its blocks.
fn gif_pictures(data: &[u8]) -> usize {
    let table = |flags: u8| if flags & 0x80 == 0 { 0 } else { 3 << ((flags & 7) + 1) };
    let walk = || {
        let (mut from, mut count) = (13 + table(*data.get(10)?), 0);
        loop {
            match data.get(from) {
                Some(0x21) => from += 2,
                Some(0x2C) => {
                    count += 1;
                    from += 11 + table(*data.get(from + 9)?);
                }
                _ => return Some(count),
            }
            while let Some(&length) = data.get(from).filter(|&&length| length != 0) {
                from += 1 + usize::from(length);
            }
            from += 1;
        }
    };
    walk().unwrap_or(1)
}

fn tiff_profile(data: &[u8]) -> Option<Vec<u8>> {
    let order = Order::of(data)?;
    let list = order.long(data, 4)?;
    let mut entries = (0..order.short(data, list)?).map(|n| list + 2 + n * ENTRY);
    let entry = entries.find(|&entry| order.short(data, entry) == Some(TIFF_PROFILE))?;
    part(data, order.long(data, entry + 8)?, order.long(data, entry + 4)?).map(<[u8]>::to_vec)
}

/// What is new and a new list of entries go to the end, where nothing has to move for them.
fn in_tiff(profile: Option<&[u8]>, dots_an_inch: Option<u32>, data: &[u8]) -> Option<Vec<u8>> {
    const RAW_BYTES: u16 = 7;
    const SHORT: u16 = 3;
    const SHARE: u16 = 5;
    const INCH: usize = 2;
    if profile.is_none() && dots_an_inch.is_none() {
        return None;
    }
    let order = Order::of(data)?;
    let list = order.long(data, 4)?;
    let count = order.short(data, list)?;
    let entries = part(data, list + 2, count * ENTRY)?;
    let next = part(data, list + 2 + count * ENTRY, 4)?;
    let mut out = data.to_vec();
    out.resize(out.len().next_multiple_of(2), 0);
    let mut new = Vec::new();
    let mut add = |name: usize, form: u16, count: usize, value: [u8; 4]| {
        new.push([&order.short_bytes(name as u16)[..], &order.short_bytes(form), &order.long_bytes(count), &value].concat());
    };
    if let Some(profile) = profile {
        add(TIFF_PROFILE, RAW_BYTES, profile.len(), order.long_bytes(out.len()));
        out.extend_from_slice(profile);
        out.resize(out.len().next_multiple_of(2), 0);
    }
    if let Some(dots) = dots_an_inch {
        [ACROSS, DOWN].into_iter().for_each(|name| add(name, SHARE, 1, order.long_bytes(out.len())));
        out.extend([order.long_bytes(dots as usize), order.long_bytes(1)].concat());
        let [a, b] = order.short_bytes(INCH as u16);
        add(UNIT, SHORT, 1, [a, b, 0, 0]);
    }
    let new_list = out.len();
    let is_new = |old: &[u8]| new.iter().any(|new| new[..2] == old[..2]);
    let mut all: Vec<_> = entries.chunks(ENTRY).filter(|old| !is_new(old)).chain(new.iter().map(Vec::as_slice)).collect();
    all.sort_by_key(|entry| order.short(entry, 0));
    out.extend(order.short_bytes(all.len() as u16));
    all.iter().for_each(|entry| out.extend_from_slice(entry));
    out.extend_from_slice(next);
    out[4..8].copy_from_slice(&order.long_bytes(new_list));
    u32::try_from(out.len()).ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> Vec<u8> {
        let mut profile = vec![7; 70_000];
        profile[16..20].copy_from_slice(b"RGB ");
        profile[36..40].copy_from_slice(b"acsp");
        profile
    }

    /// One entry that says the picture lies on its side, and a second list for a preview.
    fn camera(turn: u8) -> Vec<u8> {
        let mut camera = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\x1A\0\0\0\0\0\0\0\0\0".to_vec();
        camera[18] = turn;
        camera
    }

    fn straight() -> Vec<u8> {
        let mut camera = camera(1);
        camera[22..26].fill(0);
        camera
    }

    fn chunk(name: &[u8], body: &[u8]) -> Vec<u8> {
        [name, &(body.len() as u32).to_le_bytes(), body, &vec![0; body.len() % 2]].concat()
    }

    #[test]
    fn the_last_picture_of_a_webp_takes_the_time_that_is_left() {
        let shown = |time: u8| chunk(b"ANMF", &[&[0; 12][..], &[time, 0, 0, 0, 9]].concat());
        let whole =
            |last| [&chunk(b"RIFF", b"")[..], b"WEBP", &chunk(b"ANIM", &[0, 0, 0, 0, 3, 0]), &shown(120), &shown(last)].concat();
        let mut data = whole(90);
        assert_eq!(plays(Kind::WebP, &data), 3);
        end_webp_at(&mut data, 160);
        assert!(data == whole(40));
        // No time is left for it, so it keeps its own.
        end_webp_at(&mut data, 100);
        assert!(data == whole(40));
        for length in 0..data.len() {
            end_webp_at(&mut data[..length].to_vec(), 500);
            plays(Kind::WebP, &data[..length]);
        }
    }

    #[test]
    fn a_gif_tells_how_often_it_comes_again() {
        assert_eq!(plays(Kind::Gif, b"GIF89a"), 1);
        assert_eq!(plays(Kind::Gif, b"GIF89a NETSCAPE2.0\x03\x01\0\0\0"), 0);
        assert_eq!(plays(Kind::Gif, b"GIF89a NETSCAPE2.0\x03\x01\x02\0\0"), 3);
    }

    fn empty(kind: Kind) -> Vec<u8> {
        match kind {
            Kind::Jpeg => b"\xFF\xD8\xFF\xE0\0\x04ab\xFF\xDB\0\x03c\xFF\xDA\0\x02rest\xFF\xD9".to_vec(),
            Kind::Png => {
                let end = b"\0\0\0\0IEND\xAE\x42\x60\x82";
                [b"\x89PNG\r\n\x1A\n\0\0\0\x0DIHDR\0\0\0\x01\0\0\0\x01\x08\x02\0\0\0\x90\x77\x53\xDE", &end[..]].concat()
            }
            Kind::WebP => {
                let picture = chunk(b"VP8 ", &[0, 0, 0, 0x9D, 1, 0x2A, 40, 0, 30, 0, 9]);
                [b"RIFF", &(picture.len() as u32 + 4).to_le_bytes()[..], b"WEBP", &picture].concat()
            }
            _ => b"II*\0\x08\0\0\0\x01\0\0\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec(),
        }
    }

    #[test]
    fn labels_come_back_as_they_went_in() {
        for kind in [Kind::Jpeg, Kind::Png, Kind::WebP, Kind::Tiff] {
            let labels = Labels { profile: Some(profile()), camera: (kind != Kind::Tiff).then(straight), dots_an_inch: None };
            let once = labels.write(kind, &empty(kind)).unwrap();
            assert_eq!(Labels::read(kind, &once), labels, "{kind}");
            let twice = labels.write(kind, &once).unwrap();
            assert_eq!(Labels::read(kind, &twice), labels, "{kind}");
            assert!(twice.len() < once.len() + profile().len() || kind == Kind::Tiff, "{kind} holds its labels twice");
        }
    }

    #[test]
    fn the_dots_an_inch_come_back() {
        let bmp = [b"BM", &[0; 52][..]].concat();
        for (kind, data) in
            [(Kind::Jpeg, empty(Kind::Jpeg)), (Kind::Png, empty(Kind::Png)), (Kind::Tiff, empty(Kind::Tiff)), (Kind::Bmp, bmp)]
        {
            let write = |dots, data: &[u8]| Labels { dots_an_inch: Some(dots), ..Labels::default() }.write(kind, data).unwrap();
            let once = write(300, &data);
            assert_eq!(even_dots_an_inch(kind, &once), Some(300), "{kind}");
            assert_eq!(even_dots_an_inch(kind, &write(72, &once)), Some(72), "{kind}");
        }
        assert_eq!(Labels::default().write(Kind::Tiff, &empty(Kind::Tiff)), None);
    }

    #[test]
    fn a_picture_that_was_turned_does_not_ask_to_be_turned_again() {
        let labels = Labels { profile: None, camera: Some(camera(6)), dots_an_inch: None };
        let lying = labels.write(Kind::Jpeg, &empty(Kind::Jpeg)).unwrap();
        assert_eq!(Labels::read(Kind::Jpeg, &lying).camera, Some(straight()));
    }

    #[test]
    fn a_profile_for_other_than_rgb_is_not_taken() {
        let mut print = profile();
        print[16..20].copy_from_slice(b"CMYK");
        let labels = Labels { profile: Some(print), camera: None, dots_an_inch: None };
        assert_eq!(Labels::read(Kind::Jpeg, &labels.write(Kind::Jpeg, &empty(Kind::Jpeg)).unwrap()), Labels::default());
    }

    #[test]
    fn the_pictures_of_a_gif_are_counted_and_not_its_other_blocks() {
        let picture = b"\x2C\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0";
        let head = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xFF\xFF\xFF\x21\xF9\x04\0\0\0\0\0";
        let one = [&head[..], picture, b";"].concat();
        let two = [&head[..], picture, picture, b";"].concat();
        assert!(!moves(Kind::Gif, &one));
        assert!(moves(Kind::Gif, &two));
    }

    #[test]
    fn cut_files_have_no_labels_and_break_nothing() {
        for kind in [Kind::Jpeg, Kind::Png, Kind::WebP, Kind::Tiff, Kind::Heic, Kind::Psd] {
            let labels = Labels { profile: Some(profile()), camera: Some(straight()), dots_an_inch: None };
            let whole = labels.write(kind, &empty(kind)).unwrap_or_else(|| empty(Kind::Tiff));
            for length in (0..200).chain(whole.len().saturating_sub(100)..whole.len()) {
                let cut = &whole[..length.min(whole.len())];
                Labels::read(kind, cut);
                assert!(!moves(kind, cut) && pages(kind, cut).len() == 1);
                turn(kind, cut);
                dots_an_inch(kind, cut);
                jpeg_for_a_pdf(cut);
                png_for_a_pdf(cut);
                assert!(!is_for_print(kind, cut) && !has_alpha_beside(kind, cut));
                labels.write(kind, cut);
            }
        }
    }
}
