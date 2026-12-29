//! Where in a file of each kind there is room for something that no program shows or plays.

use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write, copy};
use std::path::Path;

use flate2::CrcWriter;

use super::{Layout, MARK, Span, Spans, exactly, read};
use crate::error::{Error, Result};
use crate::kind::Kind;
use crate::media::labels::Labels;

const PNG: [u8; 8] = *b"\x89PNG\r\n\x1a\n";
/// An end without anything in it, and its sum.
const PNG_END: [u8; 12] = *b"\0\0\0\0IEND\xae\x42\x60\x82";
/// Letters that say: not needed to show the picture, not known to others, and to be kept by programs that do not know it.
const PNG_PIECE: [u8; 4] = *b"cnVt";
/// The name of the piece in all other files that are made of pieces.
const PIECE: [u8; 4] = *b"cnvt";
/// How ID3 holds a file: its kind, no name, and a word on what it is.
const ID3_PIECE: &[u8] = b"\0application/octet-stream\0\0converthing\0";
const ID3_HEAD: usize = 10;
/// After the end of a JPEG: the original, how long that is, and the mark.
const TAIL: u64 = 8 + MARK.len() as u64;
const FLAC_HEAD: usize = 4;
/// A piece for programs, as FLAC numbers them.
const FLAC_PROGRAM: u8 = 2;
const FLAC_LAST: u8 = 0x80;
const FLAC_ROOM: usize = (1 << 24) - 1 - PIECE.len();
const OGG_HEAD: usize = 27;
/// Its last byte says that what follows is to be kept.
const OGG_KEPT: u8 = 1;

/// How long an original may be, with what is said of it, to go into a file that is so long.
pub fn room(kind: Kind, carrier: u64) -> Option<u64> {
    Some(match kind {
        Kind::Png => i32::MAX as u64,
        Kind::Wav | Kind::Aiff | Kind::WebP | Kind::M4a => u64::from(u32::MAX).saturating_sub(carrier + 64),
        // The length of the tag is written in 28 bits.
        Kind::Mp3 | Kind::Aac => (1 << 28) - 1 - (1 << 20),
        // These are as large as somebody waits for a page to open, and Opus allows no more than 125 MB.
        Kind::Jpeg | Kind::Flac => i32::MAX as u64,
        Kind::Ogg => 125_000_000,
        _ => return None,
    })
}

/// Puts `record`, which is `size` bytes long, into a finished file.
pub fn put(carrier: &Path, kind: Kind, record: &mut dyn Read, size: u32) -> Result<()> {
    match kind {
        Kind::Png => in_png(carrier, record, size),
        Kind::Wav | Kind::Aiff | Kind::M4a => at_the_end(carrier, kind, record, size),
        Kind::WebP => {
            // Only a WebP that says how large it is at its beginning may have more than its picture.
            let wide = Labels::default().write(Kind::WebP, &std::fs::read(carrier)?).ok_or(Error::Broken)?;
            std::fs::write(carrier, wide)?;
            at_the_end(carrier, kind, record, size)
        }
        Kind::Mp3 | Kind::Aac => in_id3(carrier, record, size),
        Kind::Jpeg => {
            let mut file = BufWriter::new(OpenOptions::new().append(true).open(carrier)?);
            exactly(copy(record, &mut file)?, size)?;
            file.write_all(&u64::from(size).to_le_bytes())?;
            file.write_all(&MARK)?;
            Ok(file.flush()?)
        }
        Kind::Flac => in_flac(carrier, record, size),
        Kind::Ogg => in_ogg(carrier, record, size),
        _ => Err(Error::Broken),
    }
}

fn in_png(carrier: &Path, record: &mut dyn Read, size: u32) -> Result<()> {
    let mut file = OpenOptions::new().read(true).write(true).open(carrier)?;
    let end = file.seek(SeekFrom::End(-(PNG_END.len() as i64)))?;
    if read::<12>(&mut file)? != PNG_END {
        return Err(Error::Broken);
    }
    file.seek(SeekFrom::Start(end))?;
    file.write_all(&size.to_be_bytes())?;
    let mut piece = CrcWriter::new(BufWriter::new(file));
    piece.write_all(&PNG_PIECE)?;
    exactly(copy(record, &mut piece)?, size)?;
    let sum = piece.crc().sum();
    let mut file = piece.into_inner();
    file.write_all(&sum.to_be_bytes())?;
    file.write_all(&PNG_END)?;
    Ok(file.flush()?)
}

/// As one more piece of a file that is made of pieces, of which all but an MP4 tell how long the whole is.
fn at_the_end(carrier: &Path, kind: Kind, record: &mut dyn Read, size: u32) -> Result<()> {
    let mut file = BufWriter::new(OpenOptions::new().write(true).open(carrier)?);
    let end = file.seek(SeekFrom::End(0))?;
    if kind == Kind::M4a {
        file.write_all(&(size + 8).to_be_bytes())?;
        file.write_all(&PIECE)?;
        exactly(copy(record, &mut file)?, size)?;
        return Ok(file.flush()?);
    }
    let bytes = |number: u32| if kind == Kind::Aiff { number.to_be_bytes() } else { number.to_le_bytes() };
    // Every piece begins at an even place.
    file.write_all(&[0][..end as usize % 2])?;
    file.write_all(&PIECE)?;
    file.write_all(&bytes(size))?;
    exactly(copy(record, &mut file)?, size)?;
    file.write_all(&[0][..size as usize % 2])?;
    let whole = file.stream_position()? - 8;
    file.seek(SeekFrom::Start(4))?;
    file.write_all(&bytes(whole as u32))?;
    Ok(file.flush()?)
}

fn in_id3(carrier: &Path, record: &mut dyn Read, size: u32) -> Result<()> {
    let sound = std::fs::read(carrier)?;
    let tag = tag(&sound);
    let (frames, version) = tag.map_or((&[][..], 3), |tag| (&sound[ID3_HEAD..tag.frames_end], tag.version));
    let sound = &sound[tag.map_or(0, |tag| tag.end)..];
    let inside = ID3_PIECE.len() + size as usize;
    let whole = frames.len() + ID3_HEAD + inside;
    let mut file = BufWriter::new(File::create(carrier)?);
    file.write_all(&[b'I', b'D', b'3', version, 0, 0])?;
    file.write_all(&sevens(whole as u32))?;
    file.write_all(frames)?;
    file.write_all(b"GEOB")?;
    file.write_all(&if version == 4 { sevens(inside as u32) } else { (inside as u32).to_be_bytes() })?;
    file.write_all(&[0, 0])?;
    file.write_all(ID3_PIECE)?;
    exactly(copy(record, &mut file)?, size)?;
    file.write_all(sound)?;
    Ok(file.flush()?)
}

/// Behind the first piece, which says how the sound is built, in as many as it takes.
fn in_flac(carrier: &Path, record: &mut dyn Read, size: u32) -> Result<()> {
    const FIRST: usize = FLAC_HEAD + 4 + 34;
    let mut sound = std::fs::read(carrier)?;
    let is_last = *sound.get(FLAC_HEAD).filter(|_| sound.len() >= FIRST).ok_or(Error::Broken)? & FLAC_LAST;
    sound[FLAC_HEAD] &= !FLAC_LAST;
    let mut file = BufWriter::new(File::create(carrier)?);
    file.write_all(&sound[..FIRST])?;
    let mut left = size as usize;
    while left > 0 {
        let length = left.min(FLAC_ROOM);
        left -= length;
        let [_, a, b, c] = ((PIECE.len() + length) as u32).to_be_bytes();
        file.write_all(&[FLAC_PROGRAM | if left == 0 { is_last } else { 0 }, a, b, c])?;
        file.write_all(&PIECE)?;
        exactly(copy(&mut (&mut *record).take(length as u64), &mut file)?, length as u32)?;
    }
    file.write_all(&sound[FIRST..])?;
    Ok(file.flush()?)
}

/// Behind the title and the artist, where Opus leaves room for it. All later pages get other numbers.
fn in_ogg(carrier: &Path, record: &mut dyn Read, size: u32) -> Result<()> {
    const LARGEST: usize = 255 * 255;
    let sound = std::fs::read(carrier)?;
    let mut file = File::open(carrier)?;
    let pages = ogg_pages(&mut file, sound.len() as u64)?.ok_or(Error::Broken)?;
    let (first, tags, rest) = opus(&pages).ok_or(Error::Broken)?;
    let mut inside: Vec<u8> = Vec::new();
    for page in tags {
        inside.extend(&sound[page.body.0 as usize..page.body.1 as usize]);
    }
    inside.push(OGG_KEPT);
    exactly(record.read_to_end(&mut inside)? as u64, size)?;
    let mut file = BufWriter::new(File::create(carrier)?);
    file.write_all(&sound[..first.body.1 as usize])?;
    let head = &sound[tags[0].at as usize..][..OGG_HEAD];
    let mut number = 1_u32;
    let mut write = |head: &[u8], flags: u8, moment: &[u8], parts: &[u8], body: &[u8]| {
        let mut page =
            [&head[..5], &[flags], moment, &head[14..18], &number.to_le_bytes(), &[0; 4], &[parts.len() as u8], parts, body]
                .concat();
        let sum = ogg_sum(&page);
        page[22..26].copy_from_slice(&sum.to_le_bytes());
        number += 1;
        file.write_all(&page)
    };
    for (at, body) in inside.chunks(LARGEST).enumerate() {
        let is_full = body.len() == LARGEST;
        let mut parts = vec![255; body.len() / 255];
        if !is_full {
            parts.push((body.len() % 255) as u8);
        }
        // Only on the page where it ends does it have a moment.
        write(head, u8::from(at > 0), &[if is_full { 0xff } else { 0 }; 8], &parts, body)?;
    }
    if inside.len().is_multiple_of(LARGEST) {
        write(head, 1, &[0; 8], &[0], &[])?;
    }
    for page in rest {
        let whole = &sound[page.at as usize..page.body.1 as usize];
        let parts = &whole[OGG_HEAD..(page.body.0 - page.at) as usize];
        write(whole, whole[5], &whole[6..14], parts, &whole[OGG_HEAD + parts.len()..])?;
    }
    Ok(file.flush()?)
}

/// None when the file is not built as its kind is.
pub fn layout(file: &mut File, kind: Kind) -> io::Result<Option<Layout>> {
    let length = file.metadata()?.len();
    file.seek(SeekFrom::Start(0))?;
    match kind {
        Kind::Png => pieces(file, length, PNG.len() as u64, |head| {
            let [a, b, c, d, name @ ..] = head;
            let shown = [b"IHDR", b"PLTE", b"tRNS", b"IDAT"].contains(&&name);
            (u32::from_be_bytes([a, b, c, d]), 4, shown, name == PNG_PIECE)
        }),
        Kind::Wav | Kind::WebP | Kind::Aiff => pieces(file, length, 12, |[name @ .., a, b, c, d]: [u8; 8]| {
            let size = [a, b, c, d];
            let size = if kind == Kind::Aiff { u32::from_be_bytes(size) } else { u32::from_le_bytes(size) };
            let shown = [b"fmt ", b"data", b"COMM", b"SSND", b"VP8 ", b"VP8L", b"ALPH", b"ANMF"].contains(&&name);
            (size, size % 2, shown, name == PIECE)
        }),
        // A box counts its own head. One that says no length, or a longer one than fits, is no part of what is written here.
        Kind::M4a => pieces(file, length, 0, |head| {
            let [a, b, c, d, name @ ..] = head;
            (u32::from_be_bytes([a, b, c, d]).wrapping_sub(8), 0, name == *b"mdat", name == PIECE)
        }),
        Kind::Mp3 | Kind::Aac => tagged(file, length).map(Some),
        Kind::Jpeg => with_tail(file, length).map(Some),
        Kind::Flac => flac(file, length),
        Kind::Ogg => {
            let Some(pages) = ogg_pages(file, length)? else { return Ok(None) };
            let Some((_, tags, rest)) = opus(&pages) else { return Ok(Some(Layout::default())) };
            let tags: Vec<Span> = tags.iter().map(|page| page.body).collect();
            let carried = behind_tags(file, &tags)?;
            Ok(Some(Layout { shown: rest.iter().map(|page| page.body).collect(), carried }))
        }
        _ => Ok(None),
    }
}

/// Walks through a file of pieces. `tell` says of the head of one how long it is, how much follows it, whether it is seen or
/// heard, and whether it carries the original.
fn pieces(
    file: &mut File,
    length: u64,
    first: u64,
    tell: impl Fn([u8; 8]) -> (u32, u32, bool, bool),
) -> io::Result<Option<Layout>> {
    let mut layout = Layout::default();
    let mut at = first;
    while at + 8 <= length {
        file.seek(SeekFrom::Start(at))?;
        let (size, after, is_shown, is_carrier) = tell(read(file)?);
        let span = (at + 8, at + 8 + u64::from(size));
        if span.1 > length {
            return Ok(None);
        }
        if is_shown {
            layout.shown.push(span);
        }
        if is_carrier {
            layout.carried = vec![span];
        }
        at = span.1 + u64::from(after);
    }
    Ok(Some(layout))
}

/// A sound with a tag before it.
fn tagged(file: &mut File, length: u64) -> io::Result<Layout> {
    let head = read::<ID3_HEAD>(file).unwrap_or_default();
    let tagged = tag_length(&head).filter(|&end| end as u64 <= length).unwrap_or(0);
    file.seek(SeekFrom::Start(0))?;
    let mut front = vec![0; tagged];
    file.read_exact(&mut front)?;
    // An older kind of tag has the last 128 bytes, and players change it.
    let is_marked = length >= tagged as u64 + 128 && {
        file.seek(SeekFrom::End(-128))?;
        read::<3>(file)? == *b"TAG"
    };
    let end = if is_marked { length - 128 } else { length };
    let carried = tag(&front).and_then(|tag| tag.carried).map(|(begin, end)| (begin as u64, end as u64));
    Ok(Layout { shown: vec![(tagged as u64, end)], carried: carried.into_iter().collect() })
}

/// Where the original begins that follows a JPEG.
pub fn behind_a_jpeg(data: &[u8]) -> Option<usize> {
    let end = data.len().checked_sub(TAIL as usize)?;
    let (size, mark) = data[end..].split_at(8);
    let size = usize::try_from(u64::from_le_bytes(size.try_into().ok()?)).ok()?;
    end.checked_sub(size).filter(|_| mark == MARK)
}

fn with_tail(file: &mut File, length: u64) -> io::Result<Layout> {
    let alone = Layout { shown: vec![(0, length)], carried: Vec::new() };
    let Some(end) = length.checked_sub(TAIL) else { return Ok(alone) };
    file.seek(SeekFrom::Start(end))?;
    let size = u64::from_le_bytes(read(file)?);
    let is_ours = read::<12>(file)? == MARK;
    let Some(begin) = end.checked_sub(size).filter(|_| is_ours) else { return Ok(alone) };
    Ok(Layout { shown: vec![(0, begin)], carried: vec![(begin, end)] })
}

fn flac(file: &mut File, length: u64) -> io::Result<Option<Layout>> {
    let mut layout = Layout::default();
    let mut at = FLAC_HEAD as u64;
    loop {
        if at + 4 > length {
            return Ok(None);
        }
        file.seek(SeekFrom::Start(at))?;
        let [kind, a, b, c] = read(file)?;
        let span = (at + 4, at + 4 + u64::from(u32::from_be_bytes([0, a, b, c])));
        if span.1 > length {
            return Ok(None);
        }
        let begin = span.0 + PIECE.len() as u64;
        if kind & !FLAC_LAST == FLAC_PROGRAM && begin <= span.1 && read::<4>(file)? == PIECE {
            layout.carried.push((begin, span.1));
        }
        at = span.1;
        if kind & FLAC_LAST != 0 {
            layout.shown = vec![(at, length)];
            return Ok(Some(layout));
        }
    }
}

struct Page {
    at: u64,
    body: Span,
    /// Whether something ends with it.
    ends: bool,
}

/// None when it is not all pages.
fn ogg_pages(file: &mut File, length: u64) -> io::Result<Option<Vec<Page>>> {
    let mut pages = Vec::new();
    let mut at = 0;
    while at < length {
        if at + OGG_HEAD as u64 > length {
            return Ok(None);
        }
        file.seek(SeekFrom::Start(at))?;
        let head = read::<OGG_HEAD>(file)?;
        let mut parts = vec![0; usize::from(head[OGG_HEAD - 1])];
        let begin = at + (OGG_HEAD + parts.len()) as u64;
        if !head.starts_with(b"OggS") || begin > length {
            return Ok(None);
        }
        file.read_exact(&mut parts)?;
        let end = begin + parts.iter().map(|&part| u64::from(part)).sum::<u64>();
        if end > length {
            return Ok(None);
        }
        pages.push(Page { at, body: (begin, end), ends: parts.last().is_some_and(|&part| part < 255) });
        at = end;
    }
    Ok(Some(pages))
}

/// The page that says how the sound is built, those with the title and the artist, and the sound.
fn opus(pages: &[Page]) -> Option<(&Page, &[Page], &[Page])> {
    let (first, others) = pages.split_first()?;
    let tags = 1 + others.iter().position(|page| page.ends)?;
    Some((first, &others[..tags], &others[tags..]))
}

/// What follows the title and the artist, if it is to be kept. A Vorbis sound has none of this.
fn behind_tags(file: &mut File, tags: &[Span]) -> io::Result<Vec<Span>> {
    let whole: u64 = tags.iter().map(|(begin, end)| end - begin).sum();
    let mut inside = Spans::new(file, tags);
    if whole < 16 || read::<8>(&mut inside)? != *b"OpusTags" {
        return Ok(Vec::new());
    }
    let mut at = 8;
    // The maker of the file, how many notes there are, and each of them.
    let mut left = 1_u64;
    let mut is_maker = true;
    while left > 0 {
        if at + 4 > whole {
            return Ok(Vec::new());
        }
        let size = u64::from(u32::from_le_bytes(read(&mut inside)?));
        at += 4 + size;
        if at > whole {
            return Ok(Vec::new());
        }
        copy(&mut (&mut inside).take(size), &mut io::sink())?;
        left -= 1;
        if is_maker {
            is_maker = false;
            if at + 4 > whole {
                return Ok(Vec::new());
            }
            left = u64::from(u32::from_le_bytes(read(&mut inside)?));
            at += 4;
        }
    }
    if at >= whole || read::<1>(&mut inside)? != [OGG_KEPT] {
        return Ok(Vec::new());
    }
    Ok(super::behind(tags, at + 1))
}

pub fn ogg_sum(page: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut at = 0;
        while at < 256 {
            let mut sum = (at as u32) << 24;
            let mut bit = 0;
            while bit < 8 {
                sum = if sum >> 31 == 1 { sum << 1 ^ 0x04c1_1db7 } else { sum << 1 };
                bit += 1;
            }
            table[at] = sum;
            at += 1;
        }
        table
    };
    page.iter().fold(0, |sum, &byte| sum << 8 ^ TABLE[((sum >> 24) as u8 ^ byte) as usize])
}

/// The ID3 tag before a sound.
#[derive(Clone, Copy)]
struct Tag {
    version: u8,
    /// What follows is empty.
    frames_end: usize,
    end: usize,
    carried: Option<(usize, usize)>,
}

fn tag_length(head: &[u8]) -> Option<usize> {
    let &[b'I', b'D', b'3', _, _, _, a, b, c, d, ..] = head else { return None };
    Some(ID3_HEAD + of_sevens([a, b, c, d]) as usize)
}

/// None for a tag of a kind that FFmpeg does not write.
fn tag(sound: &[u8]) -> Option<Tag> {
    let end = tag_length(sound)?;
    let &[.., version, _, flags] = sound.get(..6)? else { return None };
    if ![3, 4].contains(&version) || flags != 0 || end > sound.len() {
        return None;
    }
    let mut tag = Tag { version, frames_end: ID3_HEAD, end, carried: None };
    while let Some(head) = sound[..end].get(tag.frames_end..tag.frames_end + ID3_HEAD).filter(|head| head[0] != 0) {
        let size = [head[4], head[5], head[6], head[7]];
        let size = if version == 4 { of_sevens(size) } else { u32::from_be_bytes(size) } as usize;
        let begin = tag.frames_end + ID3_HEAD;
        let inside = sound[..end].get(begin..begin.checked_add(size)?)?;
        if head.starts_with(b"GEOB") && inside.starts_with(ID3_PIECE) {
            tag.carried = Some((begin + ID3_PIECE.len(), begin + size));
        }
        tag.frames_end = begin + size;
    }
    Some(tag)
}

/// Seven bits in every byte, so that no player takes it for sound.
fn sevens(number: u32) -> [u8; 4] {
    [21, 14, 7, 0].map(|shift| (number >> shift & 0x7f) as u8)
}

fn of_sevens(bytes: [u8; 4]) -> u32 {
    bytes.iter().fold(0, |number, &byte| number << 7 | u32::from(byte & 0x7f))
}

#[cfg(test)]
pub mod samples {
    use flate2::Crc;

    use super::*;

    pub fn png(dots: &[u8]) -> Vec<u8> {
        let piece = |name: &[u8], inside: &[u8]| {
            let mut sum = Crc::new();
            sum.update(name);
            sum.update(inside);
            [&(inside.len() as u32).to_be_bytes(), name, inside, &sum.sum().to_be_bytes()].concat()
        };
        [&PNG[..], &piece(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0]), &piece(b"IDAT", dots), &PNG_END].concat()
    }

    pub fn wav(sound: &[u8]) -> Vec<u8> {
        let form = [1, 0, 1, 0, 0x44, 0xac, 0, 0, 0x88, 0x58, 1, 0, 2, 0, 16, 0];
        let size = |of: usize| (of as u32).to_le_bytes();
        [b"RIFF", &size(36 + sound.len())[..], b"WAVEfmt ", &size(16), &form, b"data", &size(sound.len()), sound].concat()
    }

    pub fn mp3(sound: &[u8]) -> Vec<u8> {
        let frame = [&b"TIT2"[..], &[0, 0, 0, 3, 0, 0, 0], b"ab"].concat();
        // With ten empty bytes, as FFmpeg writes it.
        [b"ID3\x03\0\0", &sevens(frame.len() as u32 + 10)[..], &frame, &[0; 10], &[0xff, 0xfb, 0x90, 0], sound].concat()
    }

    fn page(flags: u8, number: u8, body: &[u8]) -> Vec<u8> {
        let mut page =
            [&b"OggS\0"[..], &[flags], &[0; 8], &[7, 0, 0, 0, number, 0, 0, 0], &[0; 4], &[1, body.len() as u8], body].concat();
        let sum = ogg_sum(&page);
        page[22..26].copy_from_slice(&sum.to_le_bytes());
        page
    }

    pub fn all() -> [(Kind, Vec<u8>); 10] {
        let webp = [&b"RIFF\x1c\0\0\0WEBPVP8 \x10\0\0\0"[..], &[0, 0, 0, 0x9d, 1, 0x2a, 9, 0, 9, 0], b"dots\0\0"].concat();
        let aiff = b"FORM\0\0\0\x12AIFFSSND\0\0\0\x06sounds".to_vec();
        let m4a = b"\0\0\0\x10ftypM4A \0\0\0\0\0\0\0\x0emdatsounds".to_vec();
        let flac = [&b"fLaC\0\0\0\x22"[..], &[1; 34], b"\x84\0\0\x04\0\0\0\0", &[0xff, 0xf8], b"sounds"].concat();
        let tags = b"OpusTags\x02\0\0\0me\x01\0\0\0\x03\0\0\0a=b";
        let ogg = [page(2, 0, b"OpusHead\x01"), page(0, 1, tags), page(4, 2, b"sounds")].concat();
        [
            (Kind::Png, png(b"dots")),
            (Kind::Wav, wav(b"sounds")),
            (Kind::Mp3, mp3(b"sound")),
            (Kind::Jpeg, b"\xff\xd8\xff\xe0\0\x04abdots\xff\xd9".to_vec()),
            (Kind::WebP, webp),
            (Kind::Aiff, aiff),
            (Kind::M4a, m4a),
            (Kind::Flac, flac),
            (Kind::Ogg, ogg),
            (Kind::Aac, b"\xff\xf1\x50\x80sounds".to_vec()),
        ]
    }

    #[test]
    fn every_page_keeps_a_right_sum_however_long_it_becomes() {
        let path = std::env::temp_dir().join(format!("converthing-pages-{}", std::process::id()));
        // The last fills its pages to the end.
        let tags = 8 + 4 + 2 + 4 + 4 + 3 + 1;
        for size in [40, 700, 65_025, 200_000, 2 * 65_025 - tags] {
            std::fs::write(&path, &all()[8].1).unwrap();
            let record = vec![5; size];
            put(&path, Kind::Ogg, &mut &record[..], size as u32).unwrap();
            let whole = std::fs::read(&path).unwrap();
            let mut file = File::open(&path).unwrap();
            let pages = ogg_pages(&mut file, whole.len() as u64).unwrap().unwrap();
            for (number, page) in pages.iter().enumerate() {
                let mut bytes = whole[page.at as usize..page.body.1 as usize].to_vec();
                let sum = bytes.splice(22..26, [0; 4]).collect::<Vec<_>>();
                assert_eq!((sum, bytes[18] as usize), (ogg_sum(&bytes).to_le_bytes().to_vec(), number));
            }
            let carried = layout(&mut file, Kind::Ogg).unwrap().unwrap().carried;
            assert_eq!(carried.iter().map(|(begin, end)| end - begin).sum::<u64>(), size as u64);
        }
        std::fs::remove_file(&path).unwrap();
    }
}
