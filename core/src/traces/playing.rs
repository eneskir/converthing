//! Sound and video. They can be far larger than the memory, so only what stands beside the sound and the pictures is read, and it
//! is changed where it stands.

use std::fs::{File, OpenOptions};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;

use crate::error::{Error, Result};
use crate::inside::ogg_sum;
use crate::kind::Kind;
use crate::media::labels::number;

use super::{Found, INSIDE, Sweep, Trace, boxes, matroska, tags, xmp};

/// How much of what is seen and heard is searched for the note of the program that packed it.
const SEARCHED: u64 = 1 << 20;

trait Source: Read + Seek {}

impl<T: Read + Seek> Source for T {}

/// A file with the changes that are to be written to it.
pub(super) struct Open<'a> {
    file: Box<dyn Source + 'a>,
    pub length: u64,
    changes: Vec<(u64, Vec<u8>)>,
    wiped: Vec<(u64, u64)>,
    end: Option<u64>,
}

impl<'a> Open<'a> {
    fn new(mut file: impl Source + 'a) -> Result<Self> {
        let length = file.seek(SeekFrom::End(0))?;
        Ok(Self { file: Box::new(file), length, changes: Vec::new(), wiped: Vec::new(), end: None })
    }

    pub fn read(&mut self, at: u64, length: u64) -> Result<Vec<u8>> {
        let mut part = vec![0; usize::try_from(length).map_err(|_| Error::Broken)?];
        self.file.seek(SeekFrom::Start(at))?;
        self.file.read_exact(&mut part)?;
        Ok(part)
    }

    pub fn change(&mut self, at: u64, before: &[u8], after: &[u8]) {
        // What is the same on both sides is not written again: it may be wiped for another reason.
        let Some(from) = before.iter().zip(after).position(|(one, other)| one != other) else { return };
        let same = before.iter().rev().zip(after.iter().rev()).take_while(|(one, other)| one == other).count();
        self.changes.push((at + from as u64, after[from..after.len() - same].to_vec()));
    }

    pub fn wipe(&mut self, at: u64, length: u64) {
        let length = length.min(self.length.saturating_sub(at));
        if length > 0 {
            self.wiped.push((at, length));
        }
    }

    /// The file is not read any more, so that it can be written.
    fn changes(self) -> Changes {
        Changes { changes: self.changes, wiped: self.wiped, end: self.end }
    }
}

struct Changes {
    changes: Vec<(u64, Vec<u8>)>,
    wiped: Vec<(u64, u64)>,
    /// Where the file ends now, if it is shorter.
    end: Option<u64>,
}

impl Changes {
    /// Says where the file has to end after that.
    fn write(self, file: &mut (impl Write + Seek)) -> Result<Option<u64>> {
        let empty = vec![0; 1 << 16];
        for (at, new) in self.changes {
            file.seek(SeekFrom::Start(at))?;
            file.write_all(&new)?;
        }
        for (at, mut length) in self.wiped {
            file.seek(SeekFrom::Start(at))?;
            while length > 0 {
                let part = length.min(empty.len() as u64);
                file.write_all(&empty[..part as usize])?;
                length -= part;
            }
        }
        file.flush()?;
        Ok(self.end)
    }
}

pub(super) fn can(kind: Kind) -> bool {
    use Kind::{Aac, Aiff, Avi, Flac, M4a, Mkv, Mov, Mp3, Mp4, Ogg, Wav, WebM};
    matches!(kind, Mp4 | Mov | M4a | Mp3 | Aac | Flac | Ogg | Wav | Aiff | Avi | Mkv | WebM)
}

pub(super) fn read(path: &Path, kind: Kind) -> Result<Vec<Found>> {
    let mut sweep = Sweep::default();
    swept(&mut Open::new(File::open(path)?)?, kind, &mut sweep)?;
    Ok(sweep.told())
}

/// Takes these out of the file itself.
pub(super) fn clean(path: &Path, kind: Kind, unwanted: &[Trace]) -> Result<()> {
    let mut sweep = Sweep { unwanted, ..Sweep::default() };
    let mut file = Open::new(File::open(path)?)?;
    swept(&mut file, kind, &mut sweep)?.filter(|()| !sweep.is_stuck).ok_or(Error::NotClean)?;
    let changes = file.changes();
    let mut written = OpenOptions::new().write(true).open(path)?;
    if let Some(end) = changes.write(&mut written)? {
        written.set_len(end)?;
    }
    written.sync_all()?;
    let is_clean = read(path, kind)?.iter().all(|found| !unwanted.contains(&found.trace));
    is_clean.then_some(()).ok_or(Error::NotClean)
}

/// The same for one that lies inside another file.
pub(super) fn swept_in_memory(data: &[u8], kind: Kind, sweep: &mut Sweep) -> Option<Vec<u8>> {
    let mut file = Open::new(Cursor::new(data)).ok()?;
    swept(&mut file, kind, sweep).ok()??;
    let changes = file.changes();
    let mut out = Cursor::new(data.to_vec());
    let end = changes.write(&mut out).ok()?;
    let mut out = out.into_inner();
    out.truncate(end.map_or(out.len(), |end| end as usize));
    Some(out)
}

/// Goes over the whole file. Nothing where it does not go on as its kind does.
fn swept(file: &mut Open, kind: Kind, sweep: &mut Sweep) -> Result<Option<()>> {
    match kind {
        Kind::Mp4 | Kind::Mov | Kind::M4a => boxes::sweep(file, sweep),
        Kind::Mkv | Kind::WebM => matroska::sweep(file, sweep),
        Kind::Mp3 | Kind::Aac => tagged(file, sweep),
        Kind::Flac => flac(file, sweep),
        Kind::Ogg => ogg(file, sweep),
        Kind::Wav | Kind::Aiff | Kind::Avi => pieces(file, kind == Kind::Aiff, sweep),
        _ => Ok(None),
    }
}

/// Looks for the note of the program that packed a video at the beginning of its pictures.
pub(super) fn packer(file: &mut Open, at: u64, length: u64, sweep: &mut Sweep) -> Result<()> {
    let before = file.read(at, length.min(SEARCHED))?;
    let mut after = before.clone();
    packer_in(&mut after, sweep);
    file.change(at, &before, &after);
    Ok(())
}

pub(super) fn packer_in(data: &mut [u8], sweep: &mut Sweep) {
    /// x264 and x265 put one of these before what they say.
    const MARKS: [[u8; 16]; 2] = [
        *b"\xDC\x45\xE9\xBD\xE6\xD9\x48\xB7\x96\x2C\xD8\x20\xD9\x23\xEE\xEF",
        *b"\x2C\xA2\xDE\x09\xB5\x17\x47\xDB\xBB\x55\xA4\xFE\x7F\xC2\xFC\x4E",
    ];
    let mut from = 0;
    while let Some(at) = data[from..].windows(16).position(|part| MARKS.iter().any(|mark| part == mark)) {
        let begin = from + at + 16;
        let length = data[begin..].iter().take_while(|byte| (0x20..0x7F).contains(*byte)).count();
        from = begin + length;
        let said = String::from_utf8_lossy(&data[begin..from]).into_owned();
        let name: Vec<_> = said.split(" - ").take(2).collect();
        // Zeros would mean something else to a player.
        if !said.trim().is_empty() && sweep.meets(Trace::Program, &name.join(" ")) {
            data[begin..from].fill(b' ');
        }
    }
}

/// A sound with a tag before it, and older ones behind it.
fn tagged(file: &mut Open, sweep: &mut Sweep) -> Result<Option<()>> {
    const OLD: u64 = 128;
    const FOOTER: u64 = 32;
    let head = file.read(0, file.length.min(10))?;
    let mut begin = 0;
    if let Some(length) = tags::id3_length(&head) {
        begin = length as u64;
        if begin > file.length {
            return Ok(None);
        }
        let before = file.read(0, begin)?;
        match tags::id3(&before, sweep) {
            Some(after) => file.change(0, &before, &after),
            None => {
                sweep.meets_unreadable("ID3");
                sweep.is_stuck = true;
            }
        }
    }
    let mut end = file.length;
    let mut oldest = Vec::new();
    if end >= begin + OLD {
        let before = file.read(end - OLD, OLD)?;
        if before.starts_with(b"TAG") {
            end -= OLD;
            let mut after = before.clone();
            tags::id3_old(&mut after, sweep);
            file.change(end, &before, &after);
            oldest = after;
        }
    }
    if end < begin + FOOTER {
        return Ok(Some(()));
    }
    let footer = file.read(end - FOOTER, FOOTER)?;
    if footer.ends_with(b"LYRICS200") {
        sweep.meets(Trace::Lyrics, "");
        sweep.is_stuck |= !sweep.unwanted.is_empty();
    }
    if footer.starts_with(b"APETAGEX") {
        let long = |at: usize| u64::from(u32::from_le_bytes([footer[at], footer[at + 1], footer[at + 2], footer[at + 3]]));
        let has_head = footer[23] & 0x80 != 0;
        let length = long(12) + if has_head { FOOTER } else { 0 };
        let Some(from) = end.checked_sub(length).filter(|&from| from >= begin && long(12) >= FOOTER) else { return Ok(None) };
        let before = file.read(from, length)?;
        let Some(after) = tags::ape(&before, has_head, sweep) else { return Ok(None) };
        if before != after {
            // Players take zeros between the sound and its tag for damage, so what is behind moves up.
            let after = [after, oldest].concat();
            file.end = Some(from + after.len() as u64);
            file.changes.push((from, after));
        }
    }
    Ok(Some(()))
}

fn flac(file: &mut Open, sweep: &mut Sweep) -> Result<Option<()>> {
    const LAST: u8 = 0x80;
    const EMPTY: u8 = 1;
    let mut at = 4;
    loop {
        if at + 4 > file.length {
            return Ok(None);
        }
        let head = file.read(at, 4)?;
        let length = number(&head, 1, 3).unwrap_or(0) as u64;
        if at + 4 + length > file.length {
            return Ok(None);
        }
        let before = file.read(at + 4, length)?;
        let mut after = before.clone();
        let goes = match head[0] & !LAST {
            2 if before.starts_with(b"cnvt") => sweep.meets(Trace::Original, ""),
            2 => sweep.meets(Trace::Other, &String::from_utf8_lossy(&before[..before.len().min(4)])),
            4 => {
                let Some(new) = tags::lines(&before, sweep) else { return Ok(None) };
                after = new;
                false
            }
            5 => sweep.meets(Trace::Chapters, ""),
            6 => {
                if let Some(new) = tags::covered(&before, sweep) {
                    after = new;
                }
                sweep.meets(Trace::Cover, "")
            }
            _ => false,
        };
        if goes {
            file.change(at, &head[..1], &[head[0] & LAST | EMPTY]);
            after.fill(0);
        }
        file.change(at + 4, &before, &after);
        at += 4 + length;
        if head[0] & LAST != 0 {
            return Ok(Some(()));
        }
    }
}

/// Songs in pages. More than one can follow each other, and each has tags of its own.
fn ogg(file: &mut Open, sweep: &mut Sweep) -> Result<Option<()>> {
    const HEAD: u64 = 27;
    const BEGINS: u8 = 2;
    const TAGS: [(&[u8], &[u8]); 2] = [(b"OpusHead", b"OpusTags"), (b"\x01vorbis", b"\x03vorbis")];
    let mut at = 0;
    let mut wanted: Option<&[u8]> = None;
    // Where each page of the tags stands, itself, and how long its head is.
    let mut pages: Vec<(u64, Vec<u8>, usize)> = Vec::new();
    while at < file.length {
        if at + HEAD > file.length {
            return Ok(None);
        }
        let head = file.read(at, HEAD)?;
        let count = u64::from(head[26]);
        if !head.starts_with(b"OggS") || at + HEAD + count > file.length {
            return Ok(None);
        }
        let parts = file.read(at + HEAD, count)?;
        let length = HEAD + count + parts.iter().map(|&part| u64::from(part)).sum::<u64>();
        if at + length > file.length {
            return Ok(None);
        }
        let begins = head[5] & BEGINS != 0;
        if begins {
            let page = file.read(at, length)?;
            let body = &page[(HEAD + count) as usize..];
            let known = TAGS.iter().find(|(mark, _)| body.starts_with(mark)).filter(|_| wanted.is_none());
            let Some((_, tags)) = known else {
                // Something else than a song that stands alone.
                sweep.is_stuck = true;
                return Ok(None);
            };
            wanted = Some(tags);
        } else if let Some(mark) = wanted {
            pages.push((at, file.read(at, length)?, (HEAD + count) as usize));
            if parts.iter().any(|&part| part < u8::MAX) {
                wanted = None;
                let whole: Vec<u8> = pages.iter().flat_map(|(_, page, head)| &page[*head..]).copied().collect();
                let Some(new) = whole.strip_prefix(mark).and_then(|body| tags::lines(body, sweep)) else { return Ok(None) };
                let mut new = [mark, &new].concat();
                carried(&whole, &mut new, mark, sweep);
                let mut left = &new[..];
                for (at, page, head) in pages.drain(..) {
                    let (body, after) = left.split_at(page.len() - head);
                    left = after;
                    let mut changed = [&page[..head], body].concat();
                    changed[22..26].fill(0);
                    let sum = ogg_sum(&changed);
                    changed[22..26].copy_from_slice(&sum.to_le_bytes());
                    if body != &page[head..] {
                        file.change(at, &page, &changed);
                    }
                }
            }
        }
        at += length;
    }
    Ok(Some(()))
}

/// What Opus has behind its tags: nothing, or something that is to be kept.
fn carried(before: &[u8], after: &mut [u8], mark: &[u8], sweep: &mut Sweep) {
    let Some(from) = (mark == b"OpusTags").then(|| tags::lines_end(&before[mark.len()..])).flatten() else { return };
    let rest = &before[mark.len() + from..];
    if rest.first() != Some(&1) {
        return;
    }
    let is_ours = rest[1..].starts_with(INSIDE.as_bytes());
    if sweep.meets(if is_ours { Trace::Original } else { Trace::Other }, if is_ours { "" } else { "Opus" }) {
        after[mark.len() + from..].fill(0);
    }
}

/// WAV, AIFF and AVI, which are made of pieces with a name and a length.
fn pieces(file: &mut Open, is_big: bool, sweep: &mut Sweep) -> Result<Option<()>> {
    const LARGEST: u64 = 512 << 20;
    let mut at = 12;
    while at + 8 <= file.length {
        let head = file.read(at, 8)?;
        let size = [head[4], head[5], head[6], head[7]];
        let size = u64::from(if is_big { u32::from_be_bytes(size) } else { u32::from_le_bytes(size) });
        let name = &head[..4];
        if name == b"RIFF" {
            // A long AVI goes on in another one.
            at += 12;
            continue;
        }
        let end = at + 8 + size;
        let is_seen = matches!(name, b"data" | b"SSND");
        if end > file.length {
            // A recording that was cut off, or never knew its length.
            return Ok(is_seen.then_some(()));
        }
        let kind = if name == b"LIST" && size >= 4 { file.read(at + 8, 4)? } else { Vec::new() };
        if kind == b"movi" {
            packer(file, at + 8, size, sweep)?;
        } else if name == b"cnvt" {
            if sweep.meets(Trace::Original, "") {
                file.change(at, name, b"JUNK");
                file.wipe(at + 8, size);
            }
        } else if !is_seen && size <= LARGEST {
            let before = file.read(at, 8 + size)?;
            let mut after = before.clone();
            if piece(&mut after, &kind, sweep).is_none() {
                return Ok(None);
            }
            file.change(at, &before, &after);
        }
        at = end + size % 2;
    }
    Ok(Some(()))
}

fn piece(data: &mut [u8], kind: &[u8], sweep: &mut Sweep) -> Option<()> {
    const HEAD: usize = 8;
    let name: [u8; 4] = data[..4].try_into().ok()?;
    let text = |data: &[u8]| {
        let said = String::from_utf8_lossy(&data[HEAD..]).into_owned();
        said.trim_matches(['\0', ' ']).to_owned()
    };
    let named = |name: &str, data: &mut [u8], sweep: &mut Sweep| {
        let said = text(data);
        let fate = tags::met(name, &said, sweep);
        tags::settle(&mut data[HEAD..], &said, fate, sweep)
    };
    let goes = match (&name, kind) {
        (b"LIST", b"INFO") => {
            let from = HEAD + 4;
            let left = tags::info(&data[from..], sweep)?;
            let gone = data.len() - from - left.len();
            if gone >= HEAD {
                let end = from + left.len();
                data[4..HEAD].copy_from_slice(&((left.len() + 4) as u32).to_le_bytes());
                data[from..end].copy_from_slice(&left);
                data[end..].fill(0);
                data[end..end + 4].copy_from_slice(b"JUNK");
                data[end + 4..end + HEAD].copy_from_slice(&((gone - HEAD) as u32).to_le_bytes());
            } else {
                data[from..from + left.len()].copy_from_slice(&left);
            }
            false
        }
        (b"LIST", b"adtl") => sweep.meets(Trace::Chapters, ""),
        (b"LIST", b"hdrl") => {
            let mut from = HEAD + 4;
            while let Some(size) = data.get(from + 4..from + HEAD) {
                let size = u32::from_le_bytes(size.try_into().ok()?) as usize;
                let end = (from + HEAD).checked_add(size)?;
                let part = data.get_mut(from..end)?;
                if part.starts_with(b"IDIT") {
                    piece(part, b"", sweep)?;
                }
                from = end + size % 2;
            }
            false
        }
        (b"id3 " | b"ID3 ", _) => {
            let new = tags::id3_length(&data[HEAD..])
                .and_then(|length| data.get(HEAD..HEAD + length))
                .and_then(|tag| tags::id3(tag, sweep));
            match new {
                Some(new) => {
                    data[HEAD..HEAD + new.len()].copy_from_slice(&new);
                    false
                }
                None => sweep.meets_unreadable("ID3"),
            }
        }
        (b"bext", _) => {
            const PARTS: [(usize, usize, &str); 5] = [
                (0, 256, "comment"),
                (256, 288, "author"),
                (288, 320, "serial"),
                (320, 338, "date"),
                (602, usize::MAX, "encoder"),
            ];
            for (from, to, name) in PARTS {
                let to = to.saturating_add(HEAD).min(data.len());
                let Some(part) = data.get_mut(from + HEAD..to) else { break };
                let said = String::from_utf8_lossy(part).trim_matches(['\0', ' ']).to_owned();
                let fate = tags::met(name, &said, sweep);
                if tags::settle(part, &said, fate, sweep) {
                    part.fill(0);
                }
            }
            false
        }
        (b"_PMX", _) => {
            xmp::sweep(&mut data[HEAD..], sweep);
            false
        }
        (b"IDIT", _) => named("date", data, sweep),
        (b"NAME", _) => named("title", data, sweep),
        (b"AUTH", _) => named("author", data, sweep),
        (b"(c) ", _) => named("copyright", data, sweep),
        (b"ANNO", _) => named("comment", data, sweep),
        (b"iXML" | b"axml" | b"cart" | b"APPL" | b"COMT", _) => sweep.meets(Trace::Other, &String::from_utf8_lossy(&name)),
        _ => false,
    };
    if goes {
        data[..4].copy_from_slice(b"JUNK");
        data[HEAD..].fill(0);
    }
    Some(())
}
