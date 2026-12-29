//! The tags of sound and video: names with what they say, in the three ways that songs, recordings and films keep them.
//! Each piece stays as long as it was.

use crate::media::labels::number;

use super::{Fate, INSIDE, Sweep, Trace, picture, words, xmp};

/// What a tag of this name is about, whoever wrote it.
pub(super) fn trace_of(name: &str, value: &str) -> Option<Trace> {
    let name = name.to_lowercase();
    let last = name.rsplit(['.', ':']).next().unwrap_or(&name);
    if ["prompt", "workflow", "parameters", "aigc"].contains(&last) {
        return Some(Trace::Prompt);
    }
    if name.contains("location") || name.contains("gps") || matches!(last, "xyz" | "loci" | "recording_location") {
        return Some(Trace::Place);
    }
    Some(match last {
        "title" | "subtitle" | "work" | "displayname" | "tit2" | "nam" => Trace::Title,
        "artist" | "performer" | "art" | "perf" => Trace::Artist,
        "album" | "albm" | "alb" => Trace::Album,
        "year" | "date" | "originaldate" | "originalyear" | "day" | "date_released" | "date_release" if is_year(value) => {
            Trace::Music
        }
        "date"
        | "day"
        | "year"
        | "originaldate"
        | "creation_time"
        | "creationdate"
        | "date_recorded"
        | "date_encoded"
        | "date_tagged"
        | "date_digitized"
        | "date_released"
        | "date_release"
        | "purchase_date"
        | "origination_date"
        | "origination_time"
        | "_statistics_writing_date_utc"
        | "modify-date" => Trace::Date,
        "encoder"
        | "encoded_by"
        | "encoded-by"
        | "encoder_settings"
        | "encoding"
        | "software"
        | "swr"
        | "too"
        | "tool"
        | "writer"
        | "handler_name"
        | "_statistics_writing_app"
        | "version"
        | "enc"
        | "coding_history"
        | "itunencodedby" => Trace::Program,
        "make" | "model" | "mak" | "mod" | "manufacturer" | "camera_make" | "camera_model" | "fps" => Trace::Camera,
        "author" | "owner" | "account_id" | "auth" | "director" | "producer" | "contact" | "originator" | "dir" | "prd" => {
            Trace::Author
        }
        "copyright" | "license" | "cprt" | "cpy" | "publisher" | "label" | "organization" => Trace::Copyright,
        "comment" | "description" | "synopsis" | "cmt" | "desc" | "ldes" | "dscp" | "summary" | "information" | "des" | "inf" => {
            Trace::Caption
        }
        "keywords" | "mood" => Trace::Keywords,
        "rating" | "play_counter" | "compilation_rating" => Trace::Rating,
        "lyrics" | "unsyncedlyrics" | "syncedlyrics" | "lyr" | "uslt" => Trace::Lyrics,
        "album_artist" | "albumartist" | "album artist" | "composer" | "conductor" | "lyricist" | "arranger" | "genre"
        | "track" | "tracknumber" | "tracktotal" | "totaltracks" | "disc" | "discnumber" | "disctotal" | "totaldiscs" | "bpm"
        | "tbpm" | "isrc" | "compilation" | "grouping" | "initialkey" | "language" | "barcode" | "catalognumber" | "media"
        | "sort_name" | "part_number" | "sort_artist" | "sort_album" | "artists" | "albumartistsort" | "artistsort"
        | "albumsort" | "titlesort" | "gen" | "wrt" | "trk" | "grp" | "dis" | "com" | "mvn" | "wrk" => Trace::Music,
        _ if last.starts_with("musicbrainz") || last.starts_with("acoustid") => Trace::Music,
        "originator_reference" | "umid" => Trace::Serial,
        _ if last.starts_with("serial") => Trace::Serial,
        // They say how to play the sound, or how much of it there is.
        _ if last.starts_with("replaygain")
            || last.starts_with("r128")
            || last.starts_with("itunsmpb")
            || last.starts_with("itunnorm") =>
        {
            return None;
        }
        "bps"
        | "duration"
        | "time_reference"
        | "number_of_frames"
        | "number_of_bytes"
        | "_statistics_tags"
        | "rotate"
        | "itungapless"
        | "alpha_mode"
        | "stereo_mode"
        | "vendor_id"
        | "major_brand"
        | "compatible_brands"
        | "minor_version"
        | "encoder_delay"
        | "metadata_block_picture" => return None,
        _ => Trace::Other,
    })
}

fn is_year(value: &str) -> bool {
    value.trim().len() == 4 && value.trim().bytes().all(|byte| byte.is_ascii_digit())
}

/// Notes one tag, and says what becomes of it.
pub(super) fn met(name: &str, value: &str, sweep: &mut Sweep) -> Fate {
    // What every program writes there says nothing.
    const EMPTY: [&str; 5] = ["VideoHandler", "SoundHandler", "SubtitleHandler", "DataHandler", ""];
    if EMPTY.contains(&value.trim_matches(['\0', ' '])) {
        return Fate::Stays;
    }
    let goes = match trace_of(name, value) {
        None => false,
        Some(Trace::Other) => sweep.meets(Trace::Other, name),
        Some(Trace::Place) => sweep.meets(Trace::Place, &place(value)),
        Some(Trace::Date) => sweep.meets(Trace::Date, &value.replacen('T', " ", 1)),
        // An AI writes what it was asked for where others write a remark.
        Some(Trace::Caption) => return words::settle("comment", value, sweep),
        Some(Trace::Prompt) => return words::settle(name.rsplit(['.', ':']).next().unwrap_or(name), value, sweep),
        Some(trace) => sweep.meets(trace, value),
    };
    if goes { Fate::Goes } else { Fate::Stays }
}

/// Does to a text what was said of it, where it stands, and tells whether it goes altogether.
pub(super) fn settle(body: &mut [u8], value: &str, fate: Fate, sweep: &mut Sweep) -> bool {
    if let Fate::Becomes(new) = &fate {
        let at = body.windows(value.len()).position(|part| part == value.as_bytes());
        match at.filter(|_| new.len() <= value.len()) {
            Some(at) => {
                body[at..at + value.len()].fill(b' ');
                body[at..at + new.len()].copy_from_slice(new.as_bytes());
            }
            None => sweep.is_stuck = true,
        }
    }
    fate == Fate::Goes
}

/// `+46.2022+006.1457+375/` as two numbers.
pub(super) fn place(told: &str) -> String {
    let told = told.trim();
    if !told.starts_with(['+', '-']) {
        return told.to_owned();
    }
    let cuts: Vec<_> = told.char_indices().filter(|(_, sign)| ['+', '-', '/'].contains(sign)).map(|(at, _)| at).collect();
    let numbers: Vec<f64> = cuts
        .iter()
        .zip(cuts.iter().skip(1).copied().chain([told.len()]))
        .filter_map(|(&from, to)| told[from..to].parse().ok())
        .collect();
    match numbers[..] {
        [down, across, ..] => format!("{down:.4}, {across:.4}"),
        _ => told.to_owned(),
    }
}

/// A picture inside of another file has notes of its own. It stays as long as it was.
pub(super) fn cover(body: &mut [u8], sweep: &mut Sweep) {
    let new = if body.starts_with(&[0xFF, 0xD8]) {
        picture::jpeg(body, true, sweep)
    } else if body.starts_with(b"\x89PNG") {
        picture::png(body, sweep).and_then(|new| picture::png_as_long(new, body.len()))
    } else {
        return;
    };
    match new {
        Some(new) if new.len() == body.len() => body.copy_from_slice(&new),
        _ => sweep.is_stuck |= !sweep.unwanted.is_empty(),
    }
}

/// The same for one that stands behind a few words on what it is. Nothing if it stays as it is.
pub(super) fn covered(body: &[u8], sweep: &mut Sweep) -> Option<Vec<u8>> {
    let from =
        [&b"\xFF\xD8\xFF"[..], b"\x89PNG"].iter().find_map(|mark| body.windows(mark.len()).position(|part| part == *mark))?;
    let mut new = body.to_vec();
    cover(&mut new[from..], sweep);
    (new != body).then_some(new)
}

/// How long a tag in front of a sound is, with its head.
pub(super) fn id3_length(head: &[u8]) -> Option<usize> {
    let sevens =
        |at: usize| head.get(at..at + 4)?.iter().try_fold(0, |all, &byte| (byte < 0x80).then_some(all << 7 | usize::from(byte)));
    if !head.starts_with(b"ID3") {
        return None;
    }
    Some(10 + sevens(6)? + if head.get(5)? & 0x10 != 0 { 10 } else { 0 })
}

/// The tag in front of a sound.
pub(super) fn id3(tag: &[u8], sweep: &mut Sweep) -> Option<Vec<u8>> {
    const HEAD: usize = 10;
    const FOOTER: u8 = 0x10;
    const FURTHER: u8 = 0x40;
    const BROKEN_UP: u8 = 0x80;
    let (version, flags) = (*tag.get(3)?, *tag.get(5)?);
    if !(2..=4).contains(&version) {
        return None;
    }
    let mut body = tag.get(HEAD..id3_length(tag)? - if flags & FOOTER != 0 { HEAD } else { 0 })?.to_vec();
    if flags & BROKEN_UP != 0 && version < 4 {
        body = mended(&body);
    }
    let (name_length, head) = if version == 2 { (3, 6) } else { (4, 10) };
    let mut from = match (flags & FURTHER != 0, version) {
        (true, 3) => number(&body, 0, 4)? + 4,
        (true, 4) => sevens(&body, 0)?,
        _ => 0,
    };
    let mut left = Vec::with_capacity(tag.len());
    let mut goes_any = false;
    while let Some(name) = body.get(from..from + name_length).filter(|name| name[0] != 0) {
        let length = match version {
            2 => number(&body, from + 3, 3)?,
            3 => number(&body, from + 4, 4)?,
            _ => sevens(&body, from + 4)?,
        };
        let whole = body.get(from..(from + head).checked_add(length)?)?;
        // Whether it is packed or locked, and whether its length stands before it once more.
        let (is_hidden, skip) = match version {
            2 => (false, 0),
            3 => (whole[9] & 0xC0 != 0, 0),
            _ => (whole[9] & 0x0C != 0, if whole[9] & 1 != 0 { 4 } else { 0 }),
        };
        let name = String::from_utf8_lossy(name).into_owned();
        let head = (head + skip).min(whole.len());
        let (goes, new) = if is_hidden { (sweep.meets_unreadable(&name), None) } else { frame(&name, &whole[head..], sweep) };
        goes_any |= goes || new.is_some();
        if !goes {
            left.extend_from_slice(&whole[..head]);
            left.extend_from_slice(new.as_deref().unwrap_or(&whole[head..]));
        }
        from += whole.len();
    }
    if !goes_any {
        return Some(tag.to_vec());
    }
    let mut out = tag[..HEAD].to_vec();
    // The frames of the newest version say for themselves whether they are broken up.
    out[5] &= if version == 4 { !(FURTHER | FOOTER) } else { !(FURTHER | BROKEN_UP) };
    out.extend(left);
    if flags & FOOTER != 0 {
        // The room of the footer belongs to the tag now.
        let length = tag.len() - HEAD;
        out[6..HEAD].copy_from_slice(&[21, 14, 7, 0].map(|shift| (length >> shift) as u8 & 0x7F));
    }
    (out.len() <= tag.len()).then(|| {
        out.resize(tag.len(), 0);
        out
    })
}

fn sevens(data: &[u8], from: usize) -> Option<usize> {
    Some(data.get(from..from + 4)?.iter().fold(0, |all, &byte| all << 7 | usize::from(byte & 0x7F)))
}

/// Without the zeros that keep old players from taking a tag for sound.
fn mended(data: &[u8]) -> Vec<u8> {
    let mut last = 0;
    let mut keeps = |byte: u8| {
        let is_extra = last == 0xFF && byte == 0;
        last = byte;
        !is_extra
    };
    data.iter().copied().filter(|&byte| keeps(byte)).collect()
}

/// Whether a frame goes, or what it says instead, which is as long.
fn frame(name: &str, body: &[u8], sweep: &mut Sweep) -> (bool, Option<Vec<u8>>) {
    let settled = |value: &str, fate: Fate, sweep: &mut Sweep| {
        let mut new = body.to_vec();
        let goes = settle(&mut new, value, fate, sweep);
        (goes, (new != body).then_some(new))
    };
    let text = |body: &[u8]| texts(body).join(" ").trim().to_owned();
    let trace = match name {
        "TXXX" | "TXX" | "WXXX" | "WXX" => {
            let parts = texts(body);
            let (label, value) = (parts.first().cloned().unwrap_or_default(), parts.get(1).cloned().unwrap_or_default());
            let fate = met(&label, &value, sweep);
            return settled(&value, fate, sweep);
        }
        "COMM" | "COM" | "USLT" | "ULT" => {
            // The language stands between the kind of the letters and the words.
            let plain: Vec<u8> = body.first().copied().into_iter().chain(body.iter().skip(4).copied()).collect();
            let parts = texts(&plain);
            let label = parts.first().map_or("", String::as_str).to_lowercase();
            let value = parts.get(1).cloned().unwrap_or_default();
            if matches!(name, "USLT" | "ULT") {
                return (sweep.meets(Trace::Lyrics, &value), None);
            }
            let is_for_players = label.starts_with("itun");
            let fate = if is_for_players { Fate::Stays } else { met("comment", &value, sweep) };
            return settled(&value, fate, sweep);
        }
        "APIC" | "PIC" => {
            let new = covered(body, sweep);
            return (sweep.meets(Trace::Cover, ""), new);
        }
        "GEOB" | "GEO" if body.windows(4).any(|part| part == b"c2pa") => return (picture::credentials(body, sweep), None),
        "GEOB" | "GEO" if body.windows(INSIDE.len()).any(|part| part == INSIDE.as_bytes()) => {
            return (sweep.meets(Trace::Original, ""), None);
        }
        "GEOB" | "GEO" => Trace::Attachments,
        "PRIV" if body.starts_with(b"XMP\0") => {
            let mut new = body.to_vec();
            xmp::sweep(&mut new[4..], sweep);
            return (false, (new != body).then_some(new));
        }
        "PRIV" | "UFID" | "MCDI" | "UFI" => return (sweep.meets(Trace::Other, name), None),
        "SYLT" | "SLT" => Trace::Lyrics,
        "CHAP" | "CTOC" => return (sweep.meets(Trace::Chapters, ""), None),
        "POPM" | "PCNT" | "POP" | "CNT" => return (sweep.meets(Trace::Rating, ""), None),
        "TIT1" | "TIT2" | "TIT3" | "TT1" | "TT2" | "TT3" => Trace::Title,
        "TPE1" | "TP1" => Trace::Artist,
        "TALB" | "TAL" => Trace::Album,
        "TYER" | "TDRC" | "TDAT" | "TIME" | "TDOR" | "TORY" | "TDRL" | "TRDA" | "TYE" | "TDA" | "TIM" => {
            let value = text(body);
            return (met("date", &value, sweep) == Fate::Goes, None);
        }
        "TDTG" | "TDEN" => Trace::Date,
        "TENC" | "TSSE" | "TEN" | "TSS" => Trace::Program,
        "TOWN" | "OWNE" => Trace::Author,
        "TCOP" | "TPRO" | "TCR" | "WCOP" | "TPUB" | "TPB" => Trace::Copyright,
        // How long the sound is, and how much silence lies in it.
        "TLEN" | "TDLY" | "TLE" | "RVA2" | "RVAD" | "MLLT" | "ETCO" | "SEEK" | "ASPI" | "TFLT" => return (false, None),
        _ if name.starts_with('T') => Trace::Music,
        _ => return (sweep.meets(Trace::Other, name), None),
    };
    let value = if name.starts_with('T') { text(body) } else { String::new() };
    (sweep.meets(trace, &value), None)
}

/// The words of a frame, whose first byte says how they are written.
fn texts(body: &[u8]) -> Vec<String> {
    let Some((&kind, body)) = body.split_first() else { return Vec::new() };
    if !matches!(kind, 1 | 2) {
        let read = |part: &[u8]| {
            if kind == 0 { part.iter().copied().map(char::from).collect() } else { String::from_utf8_lossy(part).into_owned() }
        };
        return body.split(|&byte| byte == 0).map(read).collect();
    }
    let units: Vec<_> = body.chunks_exact(2).map(|pair| [pair[0], pair[1]]).collect();
    units
        .split(|unit| *unit == [0, 0])
        .map(|part| {
            let (is_little, part) = match part {
                [[0xFF, 0xFE], rest @ ..] => (true, rest),
                [[0xFE, 0xFF], rest @ ..] => (false, rest),
                all => (kind == 1, all),
            };
            let unit = |&pair: &[u8; 2]| if is_little { u16::from_le_bytes(pair) } else { u16::from_be_bytes(pair) };
            String::from_utf16_lossy(&part.iter().map(unit).collect::<Vec<_>>())
        })
        .collect()
}

/// The old tag in the last 128 bytes of a sound.
pub(super) fn id3_old(tag: &mut [u8], sweep: &mut Sweep) {
    const PARTS: [(usize, usize, &str); 5] =
        [(3, 33, "title"), (33, 63, "artist"), (63, 93, "album"), (93, 97, "year"), (97, 125, "comment")];
    for (from, to, name) in PARTS {
        let value: String = tag[from..to].iter().copied().take_while(|&byte| byte != 0).map(char::from).collect();
        // What was asked of an AI does not fit in here, so there is nothing to keep a part of.
        if met(name, &value, sweep) != Fate::Stays {
            tag[from..to].fill(0);
        }
    }
}

/// The tag that some programs put behind a sound. What is left is shorter.
pub(super) fn ape(tag: &[u8], has_head: bool, sweep: &mut Sweep) -> Option<Vec<u8>> {
    const HEAD: usize = 32;
    const IS_DATA: u32 = 2;
    let begin = if has_head { HEAD } else { 0 };
    let long = |at: usize| Some(u32::from_le_bytes(tag.get(at..at + 4)?.try_into().ok()?));
    let end = tag.len() - HEAD;
    let mut from = begin;
    let mut left = Vec::new();
    let mut kept = 0_u32;
    while from + 8 < end {
        let length = long(from)? as usize;
        let marks = long(from + 4)?;
        let name = tag[from + 8..end].iter().position(|&byte| byte == 0)?;
        let label = String::from_utf8_lossy(&tag[from + 8..from + 8 + name]).into_owned();
        let body = from + 9 + name;
        let next = body.checked_add(length).filter(|&next| next <= end)?;
        let mut item = tag[from..next].to_vec();
        let part = &mut item[body - from..];
        let goes = if label.to_lowercase().starts_with("cover art") {
            if let Some(new) = covered(part, sweep) {
                part.copy_from_slice(&new);
            }
            sweep.meets(Trace::Cover, "")
        } else if marks & IS_DATA != 0 {
            sweep.meets(Trace::Other, &label)
        } else {
            let value = String::from_utf8_lossy(part).into_owned();
            let fate = met(&label, &value, sweep);
            settle(part, &value, fate, sweep)
        };
        if !goes {
            kept += 1;
            left.append(&mut item);
        }
        from = next;
    }
    let mut out = Vec::new();
    if kept == 0 {
        return Some(out);
    }
    let edge = |edge: &[u8]| {
        let mut edge = edge.to_vec();
        edge[12..16].copy_from_slice(&((left.len() + HEAD) as u32).to_le_bytes());
        edge[16..20].copy_from_slice(&kept.to_le_bytes());
        edge
    };
    if has_head {
        out.extend(edge(&tag[..HEAD]));
    }
    out.extend(&left);
    out.extend(edge(&tag[end..]));
    Some(out)
}

/// Where lines of a name and a value end.
pub(super) fn lines_end(body: &[u8]) -> Option<usize> {
    let long = |at: usize| Some(u32::from_le_bytes(body.get(at..at + 4)?.try_into().ok()?) as usize);
    let mut from = 4_usize.checked_add(long(0)?)?;
    let count = long(from)?;
    from += 4;
    for _ in 0..count {
        from = from.checked_add(4)?.checked_add(long(from)?)?;
    }
    (from <= body.len()).then_some(from)
}

/// Lines of a name and a value, as FLAC and Ogg have them. The name of the program that packed the sound stands before them, and
/// takes the room of what goes.
pub(super) fn lines(body: &[u8], sweep: &mut Sweep) -> Option<Vec<u8>> {
    let long = |at: usize| Some(u32::from_le_bytes(body.get(at..at + 4)?.try_into().ok()?) as usize);
    let length = long(0)?;
    let maker = body.get(4..4_usize.checked_add(length)?)?;
    let count = long(4 + length)?;
    let mut from = 8 + length;
    let mut left = Vec::new();
    let mut kept = 0_u32;
    for _ in 0..count {
        let length = long(from)?;
        let line = body.get(from + 4..(from + 4).checked_add(length)?)?;
        from += 4 + length;
        let said = String::from_utf8_lossy(line);
        let (name, value) = said.split_once('=').unwrap_or((&said, ""));
        let value = value.to_owned();
        let name = name.to_owned();
        let mut line = line.to_vec();
        let goes = if name.eq_ignore_ascii_case("metadata_block_picture") {
            sweep.meets(Trace::Cover, "")
        } else if name.to_lowercase().starts_with("chapter") {
            sweep.meets(Trace::Chapters, "")
        } else {
            let fate = met(&name, &value, sweep);
            settle(&mut line, &value, fate, sweep)
        };
        if !goes {
            kept += 1;
            left.extend((line.len() as u32).to_le_bytes());
            left.append(&mut line);
        }
    }
    let rest = &body[from..];
    let is_named = !maker.iter().all(|byte| matches!(byte, 0 | b' '));
    let maker_goes = is_named && sweep.meets_within(Trace::Program, &String::from_utf8_lossy(maker));
    let mut maker = if maker_goes { Vec::new() } else { maker.to_vec() };
    maker.resize(body.len() - 8 - left.len() - rest.len(), b' ');
    Some([&(maker.len() as u32).to_le_bytes()[..], &maker, &kept.to_le_bytes(), &left, rest].concat())
}

/// The lines of a WAV or an AVI, each a small piece. What is left is shorter.
pub(super) fn info(body: &[u8], sweep: &mut Sweep) -> Option<Vec<u8>> {
    let mut left = Vec::new();
    let mut from = 0;
    while from + 8 <= body.len() {
        let length = u32::from_le_bytes(body[from + 4..from + 8].try_into().ok()?) as usize;
        let end = (from + 8).checked_add(length)?;
        let said = body.get(from + 8..end)?;
        let value = std::str::from_utf8(said).map_or_else(|_| said.iter().copied().map(char::from).collect(), str::to_owned);
        let name = match &body[from..from + 4] {
            b"INAM" => "title",
            b"IART" => "artist",
            b"IPRD" => "album",
            b"ICMT" | b"ISBJ" => "comment",
            b"ICRD" | b"IDIT" => "date",
            b"ISFT" | b"ITCH" => "encoder",
            b"ICOP" => "copyright",
            b"IGNR" | b"ITRK" | b"IPRT" | b"ILNG" | b"IFRM" => "genre",
            b"IKEY" => "keywords",
            b"IENG" | b"ICMS" => "author",
            b"IRTD" => "rating",
            _ => "RIFF",
        };
        let end = (end + length % 2).min(body.len());
        let value = value.trim_matches('\0');
        let fate = met(name, value, sweep);
        let mut line = body[from..end].to_vec();
        if !settle(&mut line, value, fate, sweep) {
            left.append(&mut line);
        }
        from = end;
    }
    Some(left)
}
