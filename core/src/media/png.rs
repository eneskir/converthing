//! Packs a PNG again as small as it gets, with every dot as it was: grey pictures without colours, pictures of few colours with
//! a table of them, and each part prepared in the way that packs best.

use std::io::Write;

use flate2::write::{ZlibDecoder, ZlibEncoder};
use flate2::{Compression, Crc};

use super::dots::Dots;
use super::few;
use super::labels::png_chunks;
use super::paper::{self, Colours, Packing};
use crate::lines::{BLACK_AND_WHITE, CLEAR_COLOURS, CLEAR_GREY, COLOURS, GREY, InPdf, Lines, TABLE};

/// Of a PNG whose lines were not prepared. With `is_labelled` it carries a profile, which is for colours only. With `most` it
/// gets at most so many colours, those that say it best.
pub fn pack(png: &[u8], is_labelled: bool, most: Option<usize>) -> Option<Vec<u8>> {
    let (width, height, mut lines) = Lines::of(png)?;
    let size = [width, height].map(|side| (side as u32).to_be_bytes()).concat();
    if let Some(most) = most {
        lines = lines.fewer(width, most);
    }
    let lines = lines.simpler(width, is_labelled);
    let table = lines.table.clone();
    let (bits, colours) = (lines.bits as u8, lines.colours);
    let idat = lines.packed();
    let mut packed = png.get(..8)?.to_vec();
    let mut add = |name: &[u8], body: &[u8]| {
        packed.extend((body.len() as u32).to_be_bytes());
        packed.extend_from_slice(name);
        packed.extend_from_slice(body);
        let mut sum = Crc::new();
        sum.update(name);
        sum.update(body);
        packed.extend(sum.sum().to_be_bytes());
    };
    add(b"IHDR", &[&size[..], &[bits, colours, 0, 0, 0]].concat());
    // What it tells about its colours and its density stands before them.
    for (name, body) in png_chunks(png).filter(|(name, _)| !matches!(*name, b"IHDR" | b"PLTE" | b"tRNS" | b"IDAT" | b"IEND")) {
        add(name, body);
    }
    if !table.is_empty() {
        add(b"PLTE", &table.iter().flat_map(|colour| &colour[..3]).copied().collect::<Vec<_>>());
        // The clear ones come first, and those that are not named can be seen.
        let clear: Vec<u8> = table.iter().map(|colour| colour[3]).take_while(|&seen| seen < 255).collect();
        if !clear.is_empty() {
            add(b"tRNS", &clear);
        }
    }
    add(b"IDAT", &idat);
    add(b"IEND", &[]);
    Some(packed)
}

/// A PNG of these dots, with so many bytes for each: one of grey, three of colours, or four that also say how solid it is.
pub fn of_dots(width: usize, step: usize, dots: &[u8], dots_an_inch: f64) -> Option<Vec<u8>> {
    pack(&quick(width, step, dots, dots_an_inch)?, false, None)
}

/// The same, still to be packed well.
pub fn quick(width: usize, step: usize, dots: &[u8], dots_an_inch: f64) -> Option<Vec<u8>> {
    const INCHES_A_METRE: f64 = 39.370_078_74;
    let row = width.checked_mul(step).filter(|&row| row > 0)?;
    let lines: Vec<u8> = dots.chunks_exact(row).flat_map(|line| [&[0][..], line].concat()).collect();
    let mut packer = ZlibEncoder::new(Vec::new(), Compression::fast());
    packer.write_all(&lines).ok()?;
    let packed = packer.finish().ok()?;
    let size = [width, dots.len() / row].map(|side| (side as u32).to_be_bytes()).concat();
    let dense = ((dots_an_inch * INCHES_A_METRE).round() as u32).to_be_bytes();
    let mut png = b"\x89PNG\r\n\x1A\n".to_vec();
    let colours = match step {
        1 => GREY,
        4 => CLEAR_COLOURS,
        _ => COLOURS,
    };
    let head = [&size[..], &[8, colours, 0, 0, 0]].concat();
    let parts = [(b"IHDR", head), (b"pHYs", [&dense[..], &dense, &[1]].concat()), (b"IDAT", packed), (b"IEND", Vec::new())];
    for (name, body) in parts {
        png.extend((body.len() as u32).to_be_bytes());
        png.extend(name);
        png.extend(&body);
        let mut sum = Crc::new();
        sum.update(name);
        sum.update(&body);
        png.extend(sum.sum().to_be_bytes());
    }
    Some(png)
}

/// The dots of such a PNG as a PDF holds them. A cover, which says how much of each dot can be seen, has to stay grey.
pub fn for_a_pdf(png: &[u8], is_labelled: bool, is_cover: bool) -> Option<paper::Dots> {
    let (width, height, lines) = Lines::of(png)?;
    let lines = if is_cover { lines.black_or_white(width) } else { lines.simpler(width, is_labelled) };
    if lines.can_be_clear() {
        return None;
    }
    let is_plain = lines.table.is_empty() || lines.table == BLACK_AND_WHITE;
    let colours = if lines.colours == COLOURS || !is_plain { Colours::Rgb } else { Colours::Grey };
    let shown = lines.table.iter().filter(|_| !is_plain).flat_map(|colour| &colour[..3]);
    let table: Vec<u8> = shown.copied().collect();
    let InPdf { bits, is_jbig2, data } = lines.in_a_pdf(width, height);
    let packing = if is_jbig2 { Packing::Bits { table } } else { Packing::Png { depth: bits, table } };
    Some(paper::Dots { width, height, colours, data, packing })
}

/// Whether a cover hides nothing.
pub fn shows_all(png: &[u8]) -> bool {
    Lines::of(png).is_some_and(|(.., lines)| lines.bytes.iter().all(|&seen| seen == 255))
}

impl Lines {
    /// With the width and the height.
    fn of(png: &[u8]) -> Option<(usize, usize, Self)> {
        let (_, head) = png_chunks(png).next().filter(|(name, _)| *name == b"IHDR")?;
        let &[a, b, c, d, e, f, g, h, bits, colours, 0, 0, 0] = head else { return None };
        let [width, height] = [[a, b, c, d], [e, f, g, h]].map(|side| u32::from_be_bytes(side) as usize);
        Some((width, height, Self::read(png, (width, height), usize::from(bits), colours)?))
    }

    /// Nothing if there is no room for them in memory.
    fn read(png: &[u8], (width, height): (usize, usize), bits: usize, colours: u8) -> Option<Self> {
        let all = |wanted: &[u8]| -> Vec<u8> {
            png_chunks(png).filter(|(name, _)| *name == wanted).flat_map(|(_, body)| body).copied().collect()
        };
        let values = match colours {
            GREY | TABLE => 1,
            COLOURS => 3,
            CLEAR_GREY => 2,
            CLEAR_COLOURS => 4,
            _ => return None,
        };
        let wide = (width * values * bits).div_ceil(8);
        let (table, clear) = (all(b"PLTE"), all(b"tRNS"));
        if wide == 0 || colours == TABLE && bits != 8 || colours != TABLE && !clear.is_empty() {
            return None;
        }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact((wide + 1).checked_mul(height)?).ok()?;
        let mut unpacker = ZlibDecoder::new(bytes);
        for (_, body) in png_chunks(png).filter(|(name, _)| *name == b"IDAT") {
            unpacker.write_all(body).ok()?;
        }
        let mut bytes = unpacker.finish().ok()?;
        if bytes.is_empty() || bytes.len() != (wide + 1) * height || bytes.iter().step_by(wide + 1).any(|&kind| kind != 0) {
            return None;
        }
        // Without the number of its kind before each line.
        for line in 0..height {
            bytes.copy_within(line * (wide + 1) + 1..(line + 1) * (wide + 1), line * wide);
        }
        bytes.truncate(wide * height);
        if colours != TABLE {
            return Some(Self { colours, bits, wide, step: (values * bits).div_ceil(8), bytes, table: Vec::new() });
        }
        let table = table.as_chunks::<3>().0;
        let colour = |place: usize| {
            let [red, green, blue] = table.get(place).copied().unwrap_or_default();
            [red, green, blue, clear.get(place).copied().unwrap_or(255)]
        };
        let bytes = bytes.iter().flat_map(|&place| colour(usize::from(place))).collect();
        Some(Self { colours: CLEAR_COLOURS, bits, wide: width * 4, step: 4, bytes, table: Vec::new() })
    }

    fn fewer(self, width: usize, most: usize) -> Self {
        if self.bits < 8 {
            return self;
        }
        let size = self.bits / 8;
        // Of two bytes the first says nearly all.
        let bytes = if size == 1 { self.bytes } else { self.bytes.into_iter().step_by(size).collect() };
        let lines = Self { bits: 8, wide: self.wide / size, step: self.step / size, bytes, ..self };
        let table = lines.table_of(matches!(lines.colours, COLOURS | CLEAR_COLOURS), lines.can_be_clear());
        if table.is_some_and(|table| table.len() <= most) {
            return lines;
        }
        let dots = Dots { width, height: lines.bytes.len() / lines.wide, depth: lines.step, bytes: &lines.bytes };
        let (colours, places) = few::of(dots, most);
        let bytes = places.iter().flat_map(|&place| colours[usize::from(place)]).collect();
        Self { colours: CLEAR_COLOURS, bits: 8, wide: width * 4, step: 4, bytes, table: Vec::new() }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use flate2::write::ZlibEncoder;
    use flate2::{Compression, read};

    use super::*;
    use crate::lines::{full, likeliest};

    fn png(width: usize, bits: u8, colours: u8, values: &[u8], more: &[(&[u8], &[u8])]) -> Vec<u8> {
        let steps = [1, 0, 3, 1, 2, 0, 4][usize::from(colours)] * usize::from(bits);
        let wide = (width * steps).div_ceil(8);
        let mut lines = ZlibEncoder::new(Vec::new(), Compression::fast());
        for line in values.chunks(wide) {
            lines.write_all(&[&[0], line].concat()).unwrap();
        }
        let height = (values.len() / wide) as u32;
        let head = [&(width as u32).to_be_bytes()[..], &height.to_be_bytes(), &[bits, colours, 0, 0, 0]].concat();
        let mut png = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10];
        let lines = lines.finish().unwrap();
        for (name, body) in [(&b"IHDR"[..], &head[..])].iter().chain(more).chain(&[(&b"IDAT"[..], &lines[..]), (b"IEND", &[])]) {
            png.extend((body.len() as u32).to_be_bytes());
            png.extend_from_slice(name);
            png.extend_from_slice(body);
            png.extend([0; 4]);
        }
        png
    }

    /// Its kind, the bits of a value, and its dots as red, green, blue and how much can be seen.
    fn unpacked(png: &[u8]) -> (u8, u8, Vec<[u8; 4]>) {
        let part = |wanted: &[u8]| png_chunks(png).find(|(name, _)| *name == wanted).map(|(_, body)| body).unwrap_or_default();
        let head = part(b"IHDR");
        let (bits, colours) = (head[8], head[9]);
        let width = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let values = [1, 0, 3, 1, 2, 0, 4][usize::from(colours)];
        let (wide, step) = ((width * values * usize::from(bits)).div_ceil(8), (values * usize::from(bits)).div_ceil(8));
        let mut bytes = Vec::new();
        read::ZlibDecoder::new(part(b"IDAT")).read_to_end(&mut bytes).unwrap();
        let mut above = vec![0; wide];
        let mut dots = Vec::new();
        for line in bytes.chunks(wide + 1) {
            let mut now = line[1..].to_vec();
            for at in 0..wide {
                let (left, across) = if at < step { (0, 0) } else { (now[at - step], above[at - step]) };
                let guess = [0, left, above[at], u8::midpoint(left, above[at]), likeliest(left, above[at], across)];
                now[at] = now[at].wrapping_add(guess[usize::from(line[0])]);
            }
            for x in 0..width {
                dots.push(match colours {
                    TABLE => {
                        let shift = 8 - usize::from(bits) - x * usize::from(bits) % 8;
                        let place = usize::from(now[x * usize::from(bits) / 8] >> shift) & ((1 << bits) - 1);
                        let colour = &part(b"PLTE")[place * 3..][..3];
                        [colour[0], colour[1], colour[2], part(b"tRNS").get(place).copied().unwrap_or(255)]
                    }
                    _ => full(&now[x * step..][..step], values > 2, values % 2 == 0),
                });
            }
            above = now;
        }
        (colours, bits, dots)
    }

    /// Something without an order, the same each time.
    fn noise(count: usize) -> Vec<u8> {
        let mut state = 1_u32;
        let mut next = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        };
        (0..count).map(|_| next()).collect()
    }

    #[test]
    fn every_dot_stays_and_what_is_not_needed_goes() {
        let many = noise(40 * 30 * 4);
        let opaque: Vec<u8> = many.as_chunks::<4>().0.iter().flat_map(|&[a, b, c, _]| [a, b, c, 255]).collect();
        let grey: Vec<u8> = many.as_chunks::<4>().0.iter().flat_map(|&[a, ..]| [a, a, a, 255]).collect();
        let clear_grey: Vec<u8> = many.as_chunks::<4>().0.iter().flat_map(|&[a, b, ..]| [a, a, a, b]).collect();
        let of = |count: u8| -> Vec<u8> {
            many.as_chunks::<4>().0.iter().flat_map(|&[a, ..]| [a % count, 9, 7, if a % count == 1 { 0 } else { 255 }]).collect()
        };
        let cases = [
            (many.clone(), CLEAR_COLOURS, 8),
            (opaque, COLOURS, 8),
            (grey, GREY, 8),
            (clear_grey, CLEAR_GREY, 8),
            (of(2), TABLE, 1),
            (of(4), TABLE, 2),
            (of(9), TABLE, 4),
            (of(200), TABLE, 8),
        ];
        for (values, colours, bits) in cases {
            let packed = pack(&png(40, 8, CLEAR_COLOURS, &values, &[]), false, None).unwrap();
            let (now, now_bits, dots) = unpacked(&packed);
            assert_eq!((now, now_bits), (colours, bits));
            assert_eq!(dots.as_flattened(), values);
        }
    }

    #[test]
    fn a_large_picture_in_many_parts_stays_whole() {
        let (width, height) = (1500, 800);
        let values: Vec<u8> =
            (0..width * height).flat_map(|at| [(at / 7) as u8, (at % width / 9) as u8, (at >> 13) as u8]).collect();
        let (colours, _, dots) = unpacked(&pack(&png(width, 8, COLOURS, &values, &[]), false, None).unwrap());
        assert_eq!(colours, COLOURS);
        assert!(dots.iter().zip(values.as_chunks::<3>().0).all(|(now, before)| now[..3] == before[..]));
    }

    #[test]
    fn a_grey_picture_with_a_profile_for_colours_keeps_them() {
        let values: Vec<u8> = noise(900).iter().flat_map(|&grey| [grey; 3]).collect();
        let (colours, ..) = unpacked(&pack(&png(30, 8, COLOURS, &values, &[]), true, None).unwrap());
        assert_eq!(colours, COLOURS);
    }

    #[test]
    fn deep_colours_and_labels_stay() {
        let label: (&[u8], &[u8]) = (b"gAMA", &[0, 0, 177, 143]);
        let packed = pack(&png(10, 16, COLOURS, &noise(10 * 10 * 6), &[label]), false, None).unwrap();
        let head = png_chunks(&packed).next().unwrap().1;
        assert_eq!(head[8..10], [16, COLOURS]);
        assert!(png_chunks(&packed).any(|(name, body)| name == b"gAMA" && body == label.1));
        // Two bits a dot apart from each other would be read as something else.
        assert!(pack(b"no picture", false, None).is_none());
    }

    #[test]
    fn with_few_colours_it_is_a_table_and_much_smaller() {
        let shades: Vec<u8> = (0..200 * 100).flat_map(|at| [(at % 200) as u8, (at / 100) as u8, 90]).collect();
        let whole = png(200, 8, COLOURS, &shades, &[]);
        let few = pack(&whole, false, Some(256)).unwrap();
        let (colours, bits, dots) = unpacked(&few);
        assert_eq!((colours, bits, dots.len()), (TABLE, 8, 200 * 100));
        assert!(few.len() * 2 < shades.len());
        let deep: Vec<u8> = shades.iter().flat_map(|&shade| [shade, 7]).collect();
        assert_eq!(unpacked(&pack(&png(200, 16, COLOURS, &deep, &[]), false, Some(256)).unwrap()).2, dots);
        let two: Vec<u8> = (0..64).flat_map(|at| [at % 2 * 9, 5, 200]).collect();
        let packed = |most| pack(&png(8, 8, COLOURS, &two, &[]), false, most).unwrap();
        assert_eq!(packed(Some(256)), packed(None));
    }
}
