//! The palettes of Adobe's programs: ASE, which all of them read, and ACO and ACT of Photoshop.

use crate::error::{Error, Result, damaged};

use super::{BOOKS, Colour, FEW, GROUPS, Lost, NAMES, Palette, Sort, Swatch};

/// Reads numbers with the higher byte first.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    fn number(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }

    fn long(&mut self) -> Option<usize> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?) as usize)
    }

    fn part(&mut self) -> Option<f32> {
        Some(f32::from_be_bytes(self.take(4)?.try_into().ok()?)).filter(|part| part.is_finite())
    }

    fn parts<const N: usize>(&mut self) -> Option<[f32; N]> {
        let mut parts = [0.0; N];
        for part in &mut parts {
            *part = self.part()?;
        }
        Some(parts)
    }

    /// A name of so many letters of two bytes, of which the last says that it ends.
    fn name(&mut self, letters: usize) -> Option<String> {
        let pairs = self.take(letters.checked_mul(2)?)?.chunks_exact(2);
        let letters: Vec<u16> = pairs.map(|two| u16::from_be_bytes([two[0], two[1]])).take_while(|&letter| letter != 0).collect();
        Some(String::from_utf16_lossy(&letters))
    }
}

/// The letters of a name and the end behind them.
fn letters(name: &str) -> Vec<u8> {
    name.encode_utf16().filter(|&letter| letter != 0).chain([0]).flat_map(u16::to_be_bytes).collect()
}

const GROUP: u16 = 0xC001;
const GROUP_END: u16 = 0xC002;
const COLOUR: u16 = 1;

pub fn read_ase(data: &[u8]) -> Result<Palette> {
    let mut bytes = Bytes(data);
    let mut palette = Palette::default();
    let mut group = None;
    if bytes.take(12).is_none_or(|head| !head.starts_with(b"ASEF")) {
        return damaged("the palette ends too early");
    }
    // The number of blocks is wrong in some files, so all that is there counts.
    while let (Some(sort), Some(length)) = (bytes.number(), bytes.long()) {
        let Some(body) = bytes.take(length) else { return damaged("the palette ends too early") };
        let mut body = Bytes(body);
        match sort {
            GROUP => {
                let name = body.number().and_then(|count| body.name(count.into())).unwrap_or_default();
                group = Some(palette.groups.len());
                palette.groups.push(name);
            }
            GROUP_END => group = None,
            COLOUR => {
                let swatch = ase_colour(&mut body).ok_or(Error::Damaged("a colour cannot be read".into()))?;
                palette.swatches.push(Swatch { group, ..swatch });
            }
            _ => {}
        }
    }
    Ok(palette)
}

fn ase_colour(body: &mut Bytes) -> Option<Swatch> {
    let count = body.number()?;
    let name = body.name(count.into())?;
    let colour = match body.take(4)? {
        b"RGB " => Colour::Rgb(body.parts()?),
        b"CMYK" => Colour::Cmyk(body.parts()?),
        b"LAB " | b"Lab " => {
            let [light, red, yellow] = body.parts()?;
            Colour::Lab([light * 100.0, red, yellow])
        }
        b"Gray" | b"GRAY" => Colour::Grey(body.part()?),
        _ => return None,
    };
    let sort = match body.number() {
        Some(0) => Sort::Global,
        Some(1) => Sort::Spot,
        _ => Sort::Plain,
    };
    Some(Swatch { name, colour, sort, group: None })
}

pub fn write_ase(palette: &Palette) -> Vec<u8> {
    let mut blocks = 0_u32;
    let mut out = Vec::new();
    let mut block = |sort: u16, body: Vec<u8>| {
        blocks += 1;
        out.extend(sort.to_be_bytes());
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(body);
    };
    let named = |name: &str| {
        let letters = letters(name);
        [&((letters.len() / 2) as u16).to_be_bytes()[..], &letters].concat()
    };
    for (group, run) in palette.runs() {
        if let Some(group) = group {
            block(GROUP, named(group));
        }
        for swatch in run {
            let mut body = named(&swatch.name());
            let (space, parts): (_, Vec<f32>) = match swatch.colour {
                Colour::Rgb(lights) => (b"RGB ", lights.into()),
                Colour::Cmyk(inks) => (b"CMYK", inks.into()),
                Colour::Lab([light, red, yellow]) => (b"LAB ", vec![light / 100.0, red, yellow]),
                Colour::Grey(light) => (b"Gray", vec![light]),
            };
            body.extend(space);
            body.extend(parts.into_iter().flat_map(f32::to_be_bytes));
            let sort: u16 = match swatch.sort {
                Sort::Global => 0,
                Sort::Spot => 1,
                Sort::Plain => 2,
            };
            body.extend(sort.to_be_bytes());
            block(COLOUR, body);
        }
        if group.is_some() {
            block(GROUP_END, Vec::new());
        }
    }
    [&b"ASEF\0\x01\0\0"[..], &blocks.to_be_bytes(), &out].concat()
}

/// Whether these are the first bytes of a Photoshop palette, which has no mark: a version, a number of colours, and behind
/// so many the second version or the end.
pub fn is_aco(head: &[u8], is_whole: bool) -> bool {
    let mut bytes = Bytes(head);
    let (Some(version), Some(count)) = (bytes.number(), bytes.number()) else { return false };
    if version != 1 || count == 0 {
        return false;
    }
    let spaces = head[4..].chunks_exact(10).take(count.into());
    let is_known = spaces.into_iter().all(|colour| colour[0] == 0 && colour[1] < 15);
    match bytes.take(usize::from(count) * 10) {
        Some(_) => is_known && (bytes.0.is_empty() && is_whole || bytes.number() == Some(2) && bytes.number() == Some(count)),
        None => is_known && !is_whole && count > 100,
    }
}

const WHOLE: f32 = 65535.0;

/// The second list says the same colours with their names; older files have only the first.
pub fn read_aco(data: &[u8], lost: &mut Lost) -> Result<Palette> {
    let mut bytes = Bytes(data);
    let mut palette = Palette::default();
    while let Some(version @ (1 | 2)) = bytes.number() {
        let Some(count) = bytes.number() else { break };
        let mut swatches = Vec::new();
        for _ in 0..count {
            let mut colour = || {
                let space = bytes.number()?;
                let numbers = [bytes.number()?, bytes.number()?, bytes.number()?, bytes.number()?];
                let name = if version == 2 {
                    let letters = bytes.long()?;
                    bytes.name(letters)?
                } else {
                    String::new()
                };
                Some((aco_colour(space, numbers), name))
            };
            let Some((colour, name)) = colour() else {
                // The first list stands on its own.
                return if palette.swatches.is_empty() { damaged("the palette ends too early") } else { Ok(palette) };
            };
            lost.add_if(colour.is_none(), BOOKS);
            swatches.extend(colour.map(|colour| Swatch::plain(name, colour)));
        }
        palette.swatches = swatches;
        if version == 2 {
            break;
        }
    }
    Ok(palette)
}

fn aco_colour(space: u16, numbers: [u16; 4]) -> Option<Colour> {
    let parts = numbers.map(|number| f32::from(number) / WHOLE);
    let signed = |number: u16| f32::from(number as i16) / 100.0;
    let tenths = |number: u16| (f32::from(number) / 10_000.0).min(1.0);
    Some(match space {
        0 => Colour::Rgb([parts[0], parts[1], parts[2]]),
        1 => Colour::Rgb(of_hue(parts[0] * 360.0, parts[1], parts[2])),
        2 => Colour::Cmyk(parts.map(|part| 1.0 - part)),
        7 => Colour::Lab([f32::from(numbers[0]) / 100.0, signed(numbers[1]), signed(numbers[2])]),
        8 => Colour::Grey(1.0 - tenths(numbers[0])),
        9 => Colour::Cmyk(numbers.map(tenths)),
        _ => return None,
    })
}

/// Hue in degrees, how strong and how bright it is.
pub fn of_hue(hue: f32, strong: f32, bright: f32) -> [f32; 3] {
    [5.0, 3.0, 1.0].map(|shift| {
        let place = (shift + hue / 60.0).rem_euclid(6.0);
        bright - bright * strong * place.min(4.0 - place).clamp(0.0, 1.0)
    })
}

pub fn write_aco(palette: &Palette, lost: &mut Lost) -> Vec<u8> {
    lost.add_if(palette.swatches.iter().any(|swatch| swatch.group.is_some()), GROUPS);
    lost.no_spot(palette);
    let whole = |part: f32| (part.clamp(0.0, 1.0) * WHOLE).round() as u16;
    let hundredths = |part: f32| ((part * 100.0).round() as i16) as u16;
    let colour = |swatch: &Swatch| {
        let (space, numbers) = match swatch.colour {
            Colour::Rgb([red, green, blue]) => (0, [whole(red), whole(green), whole(blue), 0]),
            Colour::Cmyk(inks) => (2, inks.map(|ink| whole(1.0 - ink))),
            Colour::Lab(lab) => {
                let [light, red, yellow] = lab.map(hundredths);
                (7, [light, red, yellow, 0])
            }
            Colour::Grey(light) => (8, [((1.0 - light.clamp(0.0, 1.0)) * 10_000.0).round() as u16, 0, 0, 0]),
        };
        [&[space][..], &numbers].concat().into_iter().flat_map(u16::to_be_bytes).collect::<Vec<_>>()
    };
    let swatches = &palette.swatches[..palette.swatches.len().min(u16::MAX.into())];
    let mut out = Vec::new();
    for version in [1_u16, 2] {
        out.extend(version.to_be_bytes());
        out.extend((swatches.len() as u16).to_be_bytes());
        for swatch in swatches {
            out.extend(colour(swatch));
            if version == 2 {
                let name = letters(&swatch.name());
                out.extend(((name.len() / 2) as u32).to_be_bytes());
                out.extend(name);
            }
        }
    }
    out
}

const ROOM: usize = 256;

/// Red, green and blue of 256 colours, and in newer files how many of them count.
pub fn read_act(data: &[u8]) -> Result<Palette> {
    let Some(table) = data.get(..ROOM * 3) else { return damaged("the palette ends too early") };
    let mut colours: Vec<[u8; 3]> = table.as_chunks::<3>().0.to_vec();
    match Bytes(&data[ROOM * 3..]).number() {
        Some(count @ 1..=256) => colours.truncate(count.into()),
        // Without a number the room behind the last colour is black.
        _ => {
            let used = colours.iter().rposition(|&colour| colour != [0; 3]).map_or(0, |last| last + 1);
            let has_black = colours[..used].contains(&[0; 3]);
            colours.truncate(if has_black { used } else { used + 1 });
        }
    }
    let swatches = colours.into_iter().map(|colour| Swatch::plain("", Colour::of_bytes(colour))).collect();
    Ok(Palette { swatches, ..Palette::default() })
}

pub fn write_act(palette: &Palette, lost: &mut Lost) -> Vec<u8> {
    lost.only_rgb(palette);
    lost.add_if(palette.swatches.iter().any(|swatch| !swatch.name.is_empty()), NAMES);
    lost.add_if(palette.swatches.iter().any(|swatch| swatch.group.is_some()), GROUPS);
    lost.add_if(palette.swatches.len() > ROOM, FEW);
    let mut out: Vec<u8> = palette.swatches.iter().take(ROOM).flat_map(|swatch| swatch.colour.bytes()).collect();
    let count = (out.len() / 3) as u16;
    out.resize(ROOM * 3, 0);
    out.extend(count.to_be_bytes());
    // No colour stands for what is clear.
    out.extend([0xFF, 0xFF]);
    out
}

#[cfg(test)]
mod tests {
    use super::super::tests::sample;
    use super::*;

    #[test]
    fn ase_files_keep_everything() {
        let palette = sample();
        let file = write_ase(&palette);
        let back = read_ase(&file).unwrap();
        assert_eq!(back.groups, palette.groups);
        for (one, other) in back.swatches.iter().zip(&palette.swatches) {
            assert_eq!((&one.name, one.sort, one.group), (&other.name, other.sort, other.group));
        }
        assert_eq!(write_ase(&back), file);
        // Two groups with a beginning and an end, and five colours.
        assert_eq!(file[8..12], [0, 0, 0, 9]);
        assert!((0..file.len()).all(|length| read_ase(&file[..length]).is_err() || length >= 12));
    }

    #[test]
    fn photoshop_files_keep_colours_and_names() {
        let mut lost = Lost::default();
        let file = write_aco(&sample(), &mut lost);
        assert_eq!(lost.0, [GROUPS, super::super::SPOT]);
        assert!(is_aco(&file, true) && is_aco(&file[..80], false));
        let back = read_aco(&file, &mut lost).unwrap();
        assert_eq!(back.swatches[1].name, "Kırmızı çok");
        assert_eq!(back.swatches[4].colour, Colour::Grey(0.5));
        assert_eq!(write_aco(&back, &mut lost), file);
        // A first list alone, with a colour out of a book.
        let old = [0, 1, 0, 2, 0, 1, 0x55, 0x55, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 3, 0, 1, 0, 0, 0, 0, 0, 0];
        let mut lost = Lost::default();
        let back = read_aco(&old, &mut lost).unwrap();
        assert_eq!(back.swatches.iter().map(|swatch| swatch.colour.bytes()).collect::<Vec<_>>(), [[0, 255, 0]]);
        assert_eq!(lost.0, [BOOKS]);
    }

    #[test]
    fn colour_tables_end_where_their_colours_end() {
        let mut lost = Lost::default();
        let file = write_act(&sample(), &mut lost);
        assert_eq!((file.len(), &file[768..]), (772, &[0, 5, 0xFF, 0xFF][..]));
        assert_eq!(read_act(&file).unwrap().swatches.len(), 5);
        let mut old = vec![0; 768];
        old[..6].copy_from_slice(&[255, 0, 0, 0, 0, 9]);
        assert_eq!(read_act(&old).unwrap().swatches.len(), 3);
        assert!(read_act(&old[1..]).is_err());
    }
}
