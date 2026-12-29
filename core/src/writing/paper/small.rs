//! A font with the glyphs of one document alone, under new numbers that follow each other.

use std::collections::HashMap;

fn short(data: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_be_bytes(*data.get(at..)?.first_chunk()?)))
}

fn long(data: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_be_bytes(*data.get(at..)?.first_chunk()?) as usize)
}

/// Where the numbers of the glyphs stand that this one is put together from.
fn parts(data: &[u8]) -> Vec<usize> {
    const WIDE: usize = 1;
    const SCALED: usize = 8;
    const MORE: usize = 0x20;
    const SCALED_TWICE: usize = 0x40;
    const TURNED: usize = 0x80;
    let mut places = Vec::new();
    if data.first().is_none_or(|byte| byte & 0x80 == 0) {
        return places;
    }
    let mut at = 10;
    while let (Some(marks), Some(_)) = (short(data, at), short(data, at + 2)) {
        places.push(at + 2);
        let has = |mark: usize| marks & mark != 0;
        at += if has(WIDE) { 8 } else { 6 };
        at += [(SCALED, 2), (SCALED_TWICE, 4), (TURNED, 8)].into_iter().find(|(mark, _)| has(*mark)).map_or(0, |(_, size)| size);
        if !has(MORE) {
            break;
        }
    }
    places
}

/// `glyphs` get the numbers from 1 on. The font has the places of its outlines in four bytes each.
pub fn small(font: &[u8], glyphs: &[u32]) -> Option<Vec<u8>> {
    let mut tables: Vec<([u8; 4], Vec<u8>)> = Vec::new();
    for at in (0..short(font, 4)?).map(|index| 12 + index * 16) {
        let (from, length) = (long(font, at + 8)?, long(font, at + 12)?);
        tables.push((*font.get(at..)?.first_chunk()?, font.get(from..from.checked_add(length)?)?.to_vec()));
    }
    let table = |name: &[u8; 4]| tables.iter().find(|(known, _)| known == name).map(|(_, table)| table.as_slice());
    let (outlines, places, widths) = (table(b"glyf")?, table(b"loca")?, table(b"hmtx")?);
    let wide = short(table(b"hhea")?, 34)?.max(1);

    let mut wanted: Vec<usize> = std::iter::once(0).chain(glyphs.iter().map(|glyph| *glyph as usize)).collect();
    let mut numbers: HashMap<usize, usize> = HashMap::new();
    for (number, glyph) in wanted.iter().enumerate() {
        numbers.entry(*glyph).or_insert(number);
    }
    let (mut new_outlines, mut new_places, mut new_widths) = (Vec::new(), Vec::new(), Vec::new());
    let mut at = 0;
    while let Some(&glyph) = wanted.get(at) {
        at += 1;
        new_places.extend((new_outlines.len() as u32).to_be_bytes());
        let mut outline = outlines.get(long(places, glyph * 4)?..long(places, glyph * 4 + 4)?)?.to_vec();
        for place in parts(&outline) {
            let part = short(&outline, place)?;
            let number = *numbers.entry(part).or_insert_with(|| {
                wanted.push(part);
                wanted.len() - 1
            });
            outline[place..place + 2].copy_from_slice(&(number as u16).to_be_bytes());
        }
        new_outlines.extend(outline);
        new_outlines.resize(new_outlines.len().next_multiple_of(4), 0);
        new_widths.extend(widths.get(glyph.min(wide - 1) * 4..)?.first_chunk::<2>()?);
        let side = if glyph < wide { glyph * 4 + 2 } else { wide * 4 + (glyph - wide) * 2 };
        new_widths.extend(widths.get(side..).and_then(|side| side.first_chunk::<2>()).unwrap_or(&[0, 0]));
    }
    new_places.extend((new_outlines.len() as u32).to_be_bytes());
    let count = u16::try_from(wanted.len()).ok()?.to_be_bytes();
    for (name, table) in &mut tables {
        match &*name {
            b"glyf" => *table = std::mem::take(&mut new_outlines),
            b"loca" => *table = std::mem::take(&mut new_places),
            b"hmtx" => *table = std::mem::take(&mut new_widths),
            b"hhea" => table.get_mut(34..36)?.copy_from_slice(&count),
            b"maxp" => table.get_mut(4..6)?.copy_from_slice(&count),
            _ => {}
        }
    }
    Some(written(&tables))
}

fn written(tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let count = tables.len();
    let power = count.max(1).ilog2();
    let range = 16_usize << power;
    let mut file = vec![0, 1, 0, 0];
    for number in [count, range, power as usize, (count * 16).saturating_sub(range)] {
        file.extend((number as u16).to_be_bytes());
    }
    let mut at = 12 + count * 16;
    for (name, table) in tables {
        let word = |word: &[u8]| (0..4).fold(0, |sum, place| sum << 8 | u32::from(word.get(place).copied().unwrap_or(0)));
        file.extend(name);
        for number in [table.chunks(4).map(word).fold(0, u32::wrapping_add), at as u32, table.len() as u32] {
            file.extend(number.to_be_bytes());
        }
        at += table.len().next_multiple_of(4);
    }
    for (_, table) in tables {
        file.extend(table);
        file.resize(file.len().next_multiple_of(4), 0);
    }
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A font with four glyphs, the last of which is put together from the second and the third.
    fn font() -> Vec<u8> {
        let mut joined = vec![0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0];
        joined.extend([0, 0x20, 0, 1, 0, 0, 0, 0, 0, 2, 0, 0]);
        let outlines = [vec![0; 4], vec![0, 1, 1, 1], vec![0, 1, 2, 2], joined];
        let mut places = vec![0; 4];
        let mut length = 0;
        for outline in &outlines {
            length += outline.len() as u32;
            places.extend(length.to_be_bytes());
        }
        let mut hhea = vec![0; 36];
        hhea[35] = 4;
        let widths = [[0, 9, 0, 0], [0, 1, 0, 1], [0, 2, 0, 2], [0, 3, 0, 3]].concat();
        written(&[
            (*b"glyf", outlines.concat()),
            (*b"head", vec![0; 54]),
            (*b"hhea", hhea),
            (*b"hmtx", widths),
            (*b"loca", places),
            (*b"maxp", vec![0, 1, 0, 0, 0, 4]),
        ])
    }

    #[test]
    fn glyphs_keep_their_parts_under_new_numbers() {
        let small = small(&font(), &[3, 2]).unwrap();
        let at = |name: &[u8; 4]| small.windows(4).position(|word| word == name).map(|at| long(&small, at + 8).unwrap()).unwrap();
        assert_eq!(small[at(b"maxp") + 5], 4);
        assert_eq!(small[at(b"hmtx")..][..16], [0, 9, 0, 0, 0, 3, 0, 3, 0, 2, 0, 2, 0, 1, 0, 1]);
        let joined = &small[at(b"glyf") + 4..];
        assert_eq!((joined[13], joined[19]), (3, 2));
    }

    #[test]
    fn broken_fonts_do_no_harm() {
        let font = font();
        // The last two bytes only fill up the last table.
        for end in 0..font.len() - 2 {
            assert!(small(&font[..end], &[3]).is_none(), "{end}");
        }
        assert!(small(&font, &[9]).is_none());
    }
}
