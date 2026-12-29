//! Where the kinds of pictures keep what they tell.

use std::collections::BTreeMap;
use std::io::Read;
use std::ops::Range;

use flate2::read::ZlibDecoder;

use crate::inside::behind_a_jpeg;
use crate::kind::Kind;
use crate::media::labels::{self, EXIF, number};
use crate::pdf::digest::md5;

use super::{Fate, Sweep, Trace, exif, iptc, words, xmp};

const PACKET: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const FURTHER: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";
const PIECES: &[u8] = b"Photoshop 3.0\0";
/// How boxes without a name of their own say that they hold a packet of XML, or content credentials.
pub(super) const XML_BOX: [u8; 16] = *b"\xBE\x7A\xCF\xCB\x97\xA9\x42\xE8\x9C\x71\x99\x94\x91\xE3\xAF\xAC";
pub(super) const CREDENTIALS_BOX: [u8; 16] = *b"\xD8\xFE\xC3\xD6\x1B\x0E\x48\x3C\x92\x97\x58\x28\x87\x7E\xC4\x81";
const LARGEST: u64 = 64 << 20;

pub(super) fn can(kind: Kind) -> bool {
    use Kind::{Avif, Bmp, Gif, Heic, Ico, Jp2, Jpeg, Jxl, Png, Psd, Tiff, WebP};
    matches!(kind, Jpeg | Png | WebP | Tiff | Heic | Avif | Gif | Jxl | Jp2 | Psd | Bmp | Ico)
}

/// The file without what goes, or nothing if it cannot be read.
pub(super) fn swept(kind: Kind, data: &[u8], sweep: &mut Sweep) -> Option<Vec<u8>> {
    match kind {
        Kind::Jpeg => match behind_a_jpeg(data) {
            Some(from) if sweep.meets(Trace::Original, "") => jpeg(&data[..from], false, sweep),
            Some(from) => Some([&jpeg(&data[..from], false, sweep)?, &data[from..]].concat()),
            None => jpeg(data, false, sweep),
        },
        Kind::Png => png(data, sweep),
        Kind::WebP => webp(data, sweep),
        Kind::Tiff | Kind::Raw => {
            let mut out = data.to_vec();
            exif::sweep(&mut out, true, sweep)?;
            Some(out)
        }
        Kind::Heic | Kind::Avif => heif(data, sweep),
        Kind::Jxl | Kind::Jp2 => boxed(data, sweep),
        Kind::Gif => gif(data, sweep),
        Kind::Psd => {
            let notes = labels::photoshop_notes(data)?;
            let Some(new) = iptc::pieces_swept(notes, sweep) else { return Some(data.to_vec()) };
            let from = place_of(data, notes).start;
            Some([&data[..from - 4], &(new.len() as u32).to_be_bytes(), &new, &data[from + notes.len()..]].concat())
        }
        _ => Some(data.to_vec()),
    }
}

/// A signed record of who made a file and how. It cannot be changed in part, or its signature would not hold.
pub(super) fn credentials(body: &[u8], sweep: &mut Sweep) -> bool {
    const BY_AN_AI: &[u8] = b"trainedAlgorithmicMedia";
    let is_by_an_ai = body.windows(BY_AN_AI.len()).any(|part| part.eq_ignore_ascii_case(BY_AN_AI));
    let goes = sweep.meets(if is_by_an_ai { Trace::AiLabel } else { Trace::Credentials }, "C2PA");
    sweep.is_signed |= !goes;
    goes
}

/// Where a part of the data stands in it.
fn place_of(whole: &[u8], part: &[u8]) -> Range<usize> {
    let from = part.as_ptr().addr() - whole.as_ptr().addr();
    from..from + part.len()
}

fn holds(data: &[u8], part: &[u8]) -> bool {
    data.windows(part.len()).any(|window| window == part)
}

/// The marker of a part, what it holds, and what follows it.
type Marked<'a> = (u8, &'a [u8], &'a [u8]);

/// The parts of a JPEG from its first to its last, each with its marker, and what follows it up to the next: the dots of a scan.
fn all_parts(data: &[u8]) -> Option<Vec<Marked<'_>>> {
    // Two of them stand for a dot, and those with a number are places to begin again.
    let is_a_part = |place: &usize| matches!(data.get(*place..place + 2), Some([0xFF, 0x02..=0xCF | 0xD8..=0xFE]));
    let next = |from: usize| (from..data.len()).find(is_a_part);
    let mut parts = Vec::new();
    let mut from = next(2)?;
    while from < data.len() {
        let marker = data[from + 1];
        let body = data.get(from + 4..from + 2 + number(data, from + 2, 2)?)?;
        let end = from + 4 + body.len();
        // The end has no length, and neither has a second beginning.
        let has_length = |place: &usize| !matches!(data[place + 1], 0xD8 | 0xD9);
        from = next(end).filter(has_length).unwrap_or(data.len());
        parts.push((marker, body, &data[end..from]));
    }
    Some(parts)
}

/// The PNG with the dots of another one, and all else that it says.
pub(super) fn with_dots_of(png: &[u8], other: &[u8]) -> Vec<u8> {
    let is_of_the_dots = |name: &[u8; 4]| matches!(name, b"IHDR" | b"PLTE" | b"tRNS" | b"IDAT" | b"IEND");
    let mut out = other[..8].to_vec();
    let mut add = |(name, body): (&[u8; 4], &[u8])| labels::add_png_chunk(&mut out, name, body);
    labels::png_chunks(other).filter(|(name, _)| *name == b"IHDR").for_each(&mut add);
    labels::png_chunks(png).filter(|(name, _)| !is_of_the_dots(name)).for_each(&mut add);
    labels::png_chunks(other).filter(|(name, _)| is_of_the_dots(name) && *name != b"IHDR").for_each(&mut add);
    out
}

/// `keeps_length` where something else in the file says how far away a part of it is.
pub(super) fn jpeg(data: &[u8], keeps_length: bool, sweep: &mut Sweep) -> Option<Vec<u8>> {
    const COMMENT: u8 = 0xFE;
    let head = data.len() - labels::jpeg_parts(data)?.1.len();
    let end = jpeg_end(data, head).unwrap_or(data.len());
    let keeps_length = keeps_length || data[end..].iter().any(|&byte| byte != 0);
    let (dots, parts): (Vec<_>, Vec<_>) =
        all_parts(&data[..end])?.into_iter().map(|(own, body, dots)| (dots, (own, body))).unzip();
    let mut bodies: Vec<Option<Vec<u8>>> = parts.iter().map(|(_, body)| Some(body.to_vec())).collect();
    further(&mut bodies, sweep);

    let of = |marker: u8, mark: &[u8]| {
        let is = |(_, (own, body)): &(usize, &(u8, &[u8]))| *own == marker && body.starts_with(mark);
        parts.iter().enumerate().filter(is).map(|(place, _)| place).collect::<Vec<_>>()
    };
    for place in of(0xE1, EXIF) {
        exif::sweep(&mut bodies[place].as_mut()?[EXIF.len()..], false, sweep);
    }
    for place in of(0xE1, PACKET) {
        xmp::sweep(&mut bodies[place].as_mut()?[PACKET.len()..], sweep);
    }
    // Long pieces go on in the next part.
    let pieces = of(0xED, PIECES);
    let whole: Vec<u8> = pieces.iter().flat_map(|&place| &parts[place].1[PIECES.len()..]).copied().collect();
    if let Some(left) = iptc::pieces_swept(&whole, sweep) {
        let mut left = &left[..];
        for &place in &pieces {
            let (piece, after) = left.split_at(left.len().min(parts[place].1.len() - PIECES.len()));
            left = after;
            bodies[place] = (!piece.is_empty()).then(|| [PIECES, piece].concat());
        }
    }
    // Boxes of one number belong together.
    let mut boxes: BTreeMap<&[u8], Vec<usize>> = BTreeMap::new();
    for place in of(0xEB, b"JP") {
        boxes.entry(parts[place].1.get(2..4)?).or_default().push(place);
    }
    for places in boxes.into_values() {
        let whole: Vec<u8> = places.iter().flat_map(|&place| parts[place].1).copied().collect();
        if holds(&whole, b"c2pa") && credentials(&whole, sweep) {
            places.into_iter().for_each(|place| bodies[place] = None);
        }
    }
    for place in of(COMMENT, b"") {
        let said = said(parts[place].1);
        if said.trim_matches(['\0', ' ']).is_empty() {
            continue;
        }
        match words::settle("comment", &said, sweep) {
            Fate::Stays => {}
            Fate::Goes => bodies[place] = None,
            Fate::Becomes(new) => bodies[place] = Some(new.into_bytes()),
        }
    }

    let mut out = vec![0xFF, 0xD8];
    for (((marker, old), dots), body) in parts.iter().zip(dots).zip(bodies) {
        let mut body = match body {
            Some(body) => body,
            None if keeps_length => Vec::new(),
            None => {
                out.extend_from_slice(dots);
                continue;
            }
        };
        if keeps_length {
            body.resize(old.len(), 0);
        }
        out.extend([0xFF, *marker]);
        out.extend(u16::try_from(body.len() + 2).ok()?.to_be_bytes());
        out.extend_from_slice(&body);
        out.extend_from_slice(dots);
    }
    out.extend_from_slice(&tail(&data[end..], sweep));
    Some(out)
}

/// Where the picture that begins with these scans ends.
fn jpeg_end(data: &[u8], mut from: usize) -> Option<usize> {
    loop {
        match (data.get(from)?, data.get(from + 1)?) {
            (0xFF, 0xFF) => from += 1,
            (0xFF, 0xD9) => return Some(from + 2),
            (0xFF, 0x00 | 0x01 | 0xD0..=0xD8) => from += 2,
            (0xFF, _) => from += 2 + number(data, from + 2, 2)?,
            // The dots of a scan.
            _ => from += data[from..].iter().position(|&byte| byte == 0xFF)?,
        }
    }
}

/// Phones put more pictures behind the first one, and each has notes of its own.
fn tail(data: &[u8], sweep: &mut Sweep) -> Vec<u8> {
    let mut out = data.to_vec();
    let mut from = 0;
    while let Some(at) = data[from..].windows(4).position(|part| matches!(part, [0xFF, 0xD8, 0xFF, 0xE0..=0xE2 | 0xDB])) {
        let begin = from + at;
        let head = labels::jpeg_parts(&data[begin..]).map(|(_, rest)| data.len() - begin - rest.len());
        let end = head.and_then(|head| jpeg_end(&data[begin..], head)).map(|length| begin + length);
        let Some(end) = end else {
            from = begin + 2;
            continue;
        };
        if let Some(new) = jpeg(&data[begin..end], true, sweep).filter(|new| new.len() == end - begin) {
            out[begin..end].copy_from_slice(&new);
        }
        from = end;
    }
    out
}

/// A packet that is too long for one part goes on in others, which the first names by their digest.
fn further(bodies: &mut [Option<Vec<u8>>], sweep: &mut Sweep) {
    const NAME: usize = 32;
    const HEAD: usize = FURTHER.len() + NAME + 8;
    let is_further = |body: &Option<Vec<u8>>| body.as_ref().is_some_and(|body| body.starts_with(FURTHER) && body.len() >= HEAD);
    let mut places: Vec<_> = (0..bodies.len()).filter(|&place| is_further(&bodies[place])).collect();
    let part = |place: usize| bodies[place].as_deref().unwrap_or_default();
    places.sort_by_key(|&place| number(part(place), HEAD - 4, 4));
    let Some(name) = places.first().map(|&place| part(place)[FURTHER.len()..][..NAME].to_vec()) else { return };
    let mut whole: Vec<u8> = places.iter().flat_map(|&place| &part(place)[HEAD..]).copied().collect();
    let before = whole.clone();
    xmp::sweep(&mut whole, sweep);
    if whole == before {
        return;
    }
    let new: String = md5(&whole).iter().map(|byte| format!("{byte:02X}")).collect();
    let mut left = &whole[..];
    for place in places {
        let Some(body) = &mut bodies[place] else { continue };
        let (piece, after) = left.split_at(body.len() - HEAD);
        body[HEAD..].copy_from_slice(piece);
        body[FURTHER.len()..][..NAME].copy_from_slice(new.as_bytes());
        left = after;
    }
    for body in bodies.iter_mut().flatten().filter(|body| body.starts_with(PACKET)) {
        if let Some(at) = body.windows(NAME).position(|part| part == name) {
            body[at..at + NAME].copy_from_slice(new.as_bytes());
        }
    }
}

/// The same picture with an empty piece before its end, so that it is so many bytes long.
pub(super) fn png_as_long(mut data: Vec<u8>, length: usize) -> Option<Vec<u8>> {
    const EMPTY: usize = 12;
    let missing = length.checked_sub(data.len())?;
    if missing == 0 {
        return Some(data);
    }
    let end = data.windows(4).rposition(|part| part == b"IEND")?.checked_sub(4)?;
    let mut piece = Vec::new();
    // Its letters say: not needed, not known to others, and fine to keep.
    labels::add_png_chunk(&mut piece, b"juNk", &vec![0; missing.checked_sub(EMPTY)?]);
    data.splice(end..end, piece);
    Some(data)
}

pub(super) fn png(data: &[u8], sweep: &mut Sweep) -> Option<Vec<u8>> {
    let mut out = data.get(..8)?.to_vec();
    let mut end = out.len();
    for (name, body) in labels::png_chunks(data) {
        end = place_of(data, body).end + 4;
        let new = match name {
            b"eXIf" => {
                let mut camera = body.to_vec();
                exif::sweep(&mut camera, false, sweep);
                Some(camera)
            }
            b"tIME" if body.len() == 7 => {
                let year = u16::from_be_bytes([body[0], body[1]]);
                let told = format!("{year}-{:02}-{:02} {:02}:{:02}:{:02}", body[2], body[3], body[4], body[5], body[6]);
                (!sweep.meets_within(Trace::Date, &told)).then(|| body.to_vec())
            }
            b"cnVt" => (!sweep.meets(Trace::Original, "")).then(|| body.to_vec()),
            b"caBX" => (!credentials(body, sweep)).then(|| body.to_vec()),
            b"tEXt" | b"zTXt" | b"iTXt" => match png_text(name, body) {
                Some((label, said)) => match worded(&label, &said, sweep) {
                    Fate::Stays => Some(body.to_vec()),
                    Fate::Goes => None,
                    Fate::Becomes(new) => {
                        labels::add_png_chunk(&mut out, b"iTXt", &[label.as_bytes(), b"\0\0\0\0\0", new.as_bytes()].concat());
                        None
                    }
                },
                None => (!sweep.meets_unreadable("PNG")).then(|| body.to_vec()),
            },
            _ => Some(body.to_vec()),
        };
        if let Some(new) = new {
            labels::add_png_chunk(&mut out, name, &new);
        }
    }
    out.extend_from_slice(data.get(end..).unwrap_or_default());
    Some(out)
}

/// The name of a text in a PNG, and what it says.
fn png_text(kind: &[u8; 4], body: &[u8]) -> Option<(String, String)> {
    let split = |body: &[u8]| {
        let end = body.iter().position(|&byte| byte == 0)?;
        Some((body[..end].to_vec(), body[end + 1..].to_vec()))
    };
    let unpacked = |body: &[u8]| {
        let mut out = Vec::new();
        ZlibDecoder::new(body).take(LARGEST).read_to_end(&mut out).ok()?;
        Some(out)
    };
    let (label, rest) = split(body)?;
    let text = match kind {
        b"tEXt" => rest,
        b"zTXt" => unpacked(rest.get(1..)?)?,
        _ => {
            let is_packed = *rest.first()? == 1;
            let (_, rest) = split(rest.get(2..)?)?;
            let (_, rest) = split(&rest)?;
            if is_packed { unpacked(&rest)? } else { rest }
        }
    };
    Some((said(&label), said(&text)))
}

/// A text of a PNG, which may be the notes of a camera or a packet of XML in letters.
fn worded(label: &str, text: &str, sweep: &mut Sweep) -> Fate {
    if label == "XML:com.adobe.xmp" {
        let mut packet = text.as_bytes().to_vec();
        xmp::sweep(&mut packet, sweep);
        return changed(text, String::from_utf8(packet).unwrap_or_default());
    }
    let Some(kind) = label.strip_prefix("Raw profile type ") else { return words::settle(label, text, sweep) };
    let digits = |text: &str| {
        let digits: Vec<_> = text.chars().filter_map(|letter| letter.to_digit(16)).map(|digit| digit as u8).collect();
        digits.chunks_exact(2).map(|pair| pair[0] << 4 | pair[1]).collect::<Vec<u8>>()
    };
    // A line with the name, a line with the length, and then the bytes.
    let mut lines = text.trim_start().splitn(3, '\n');
    let (Some(name), Some(_), Some(bytes)) = (lines.next(), lines.next(), lines.next()) else { return Fate::Stays };
    let before = digits(bytes);
    let mut after = before.clone();
    if let Some(camera) = before.starts_with(EXIF).then(|| &mut after[EXIF.len()..]) {
        exif::sweep(camera, false, sweep);
    } else if kind == "exif" {
        exif::sweep(&mut after, false, sweep);
    } else if before.starts_with(PACKET) || kind == "xmp" {
        let from = if before.starts_with(PACKET) { PACKET.len() } else { 0 };
        xmp::sweep(&mut after[from..], sweep);
    } else if matches!(kind, "iptc" | "8bim") {
        after = iptc::pieces_swept(&before, sweep).unwrap_or(after);
    } else {
        // Colours stay.
        let stays = matches!(kind, "icc" | "icm") || !sweep.meets(Trace::Other, kind);
        return if stays { Fate::Stays } else { Fate::Goes };
    }
    if after == before {
        return Fate::Stays;
    }
    let lines: Vec<String> = after.chunks(36).map(|line| line.iter().map(|byte| format!("{byte:02x}")).collect()).collect();
    Fate::Becomes(format!("\n{name}\n{:8}\n{}\n", after.len(), lines.join("\n")))
}

fn changed(before: &str, after: String) -> Fate {
    if before == after { Fate::Stays } else { Fate::Becomes(after) }
}

fn webp(data: &[u8], sweep: &mut Sweep) -> Option<Vec<u8>> {
    let mut out = data.to_vec();
    let mut gone = Vec::new();
    for (name, body) in labels::webp_chunks(data) {
        let place = place_of(data, body);
        match name {
            b"EXIF" => {
                let head = if body.starts_with(EXIF) { EXIF.len() } else { 0 };
                exif::sweep(&mut out[place][head..], false, sweep);
            }
            b"XMP " => xmp::sweep(&mut out[place], sweep),
            b"C2PA" if credentials(body, sweep) => gone.push(place),
            b"cnvt" if sweep.meets(Trace::Original, "") => gone.push(place),
            _ => {}
        }
    }
    for place in gone.into_iter().rev() {
        let end = (place.end + place.len() % 2).min(out.len());
        out.drain(place.start - 8..end);
    }
    let length = u32::try_from(out.len().checked_sub(8)?).ok()?;
    out.get_mut(4..8)?.copy_from_slice(&length.to_le_bytes());
    Some(out)
}

fn heif(data: &[u8], sweep: &mut Sweep) -> Option<Vec<u8>> {
    let mut out = boxed(data, sweep)?;
    let meta = labels::within(data, b"meta")?.get(4..)?;
    let Some(places) = labels::within(meta, b"iloc") else { return Some(out) };
    for (item, kind) in labels::heif_items(meta).unwrap_or_default() {
        if !matches!(kind, labels::Item::Camera | labels::Item::Packet) {
            continue;
        }
        let place = labels::heif_place(places, item).map(|(from, length)| from..from.saturating_add(length));
        let Some(body) = place.and_then(|place| out.get_mut(place)) else {
            sweep.meets_unreadable("HEIF");
            sweep.is_stuck = true;
            continue;
        };
        if kind == labels::Item::Packet {
            xmp::sweep(body, sweep);
        } else if let Some(camera) = number(body, 0, 4).and_then(|skip| body.get_mut(skip.checked_add(4)?..)) {
            exif::sweep(camera, false, sweep);
        }
    }
    Some(out)
}

/// Boxes that stand right in the file. One that goes stays as an empty box, as others are found by how far away they are.
fn boxed(data: &[u8], sweep: &mut Sweep) -> Option<Vec<u8>> {
    let mut out = data.to_vec();
    for (name, body) in labels::boxes(data) {
        let place = place_of(data, body);
        let is_credentials = name == b"jumb" && holds(body, b"c2pa") || name == b"uuid" && body.starts_with(&CREDENTIALS_BOX);
        if is_credentials {
            if credentials(body, sweep) {
                let from = place_of(data, name).start;
                out[from..from + 4].copy_from_slice(b"free");
                out[place].fill(0);
            }
        } else if name == b"uuid" && body.starts_with(&XML_BOX) {
            xmp::sweep(&mut out[place][XML_BOX.len()..], sweep);
        } else if name == b"xml " {
            xmp::sweep(&mut out[place], sweep);
        } else if name == b"Exif" {
            exif::sweep(out[place].get_mut(4..)?, false, sweep);
        } else if name == b"brob" && [&b"Exif"[..], b"xml ", b"jumb"].iter().any(|kind| body.starts_with(kind)) {
            sweep.meets_unreadable("Brotli");
            sweep.is_stuck = true;
        }
    }
    Some(out)
}

fn gif(data: &[u8], sweep: &mut Sweep) -> Option<Vec<u8>> {
    const PACKET: &[u8] = b"\x0BXMP DataXMP";
    let table = |flags: u8| if flags & 0x80 == 0 { 0 } else { 3 << ((flags & 7) + 1) };
    let blocks_end = |mut from: usize| {
        while *data.get(from)? > 0 {
            from += 1 + usize::from(data[from]);
        }
        Some(from + 1)
    };
    let mut from = 13 + table(*data.get(10)?);
    let mut out = data.get(..from)?.to_vec();
    loop {
        let end = match *data.get(from)? {
            0x21 => blocks_end(from + 2)?,
            0x2C => blocks_end(from + 11 + table(*data.get(from + 9)?))?,
            _ => break,
        };
        let block = data.get(from..end)?;
        from = end;
        if block.starts_with(&[0x21, 0xFE]) {
            let mut letters = Vec::new();
            let mut at = 2;
            while let Some(&length) = block.get(at).filter(|&&length| length > 0) {
                letters.extend_from_slice(block.get(at + 1..at + 1 + usize::from(length))?);
                at += 1 + usize::from(length);
            }
            match words::settle("comment", &said(&letters), sweep) {
                Fate::Stays => {}
                Fate::Goes => continue,
                Fate::Becomes(new) => {
                    out.extend([0x21, 0xFE]);
                    for piece in new.as_bytes().chunks(255) {
                        out.push(piece.len() as u8);
                        out.extend_from_slice(piece);
                    }
                    out.push(0);
                    continue;
                }
            }
        }
        let start = out.len();
        out.extend_from_slice(block);
        if block.get(2..).is_some_and(|block| block.starts_with(PACKET)) {
            // Behind the packet stand 258 bytes that lead every reader to its end.
            let (head, tail) = (start + 2 + PACKET.len(), out.len().checked_sub(258)?);
            xmp::sweep(out.get_mut(head..tail)?, sweep);
        }
    }
    out.extend_from_slice(&data[from..]);
    Some(out)
}

/// Bytes as text, whichever of the two usual ways they were written in.
fn said(bytes: &[u8]) -> String {
    std::str::from_utf8(bytes).map_or_else(|_| bytes.iter().copied().map(char::from).collect(), str::to_owned)
}
