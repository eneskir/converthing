//! MP4, M4A and MOV: boxes in boxes. What goes becomes an empty box, so that every part of the film stays where the others look
//! for it.

use std::ops::Range;

use crate::error::Result;
use crate::media::labels::{boxes, number};

use super::playing::{Open, packer, packer_in};
use super::{Fate, Sweep, Trace, exif, picture, tags, xmp};

/// Boxes that hold others, and how many bytes stand before those.
const FOLDERS: [(&[u8; 4], usize); 7] =
    [(b"moov", 0), (b"trak", 0), (b"mdia", 0), (b"minf", 0), (b"stbl", 0), (b"udta", 0), (b"edts", 0)];
const LARGEST: u64 = 512 << 20;
/// Seconds from 1904, when these clocks begin, to 1970.
const FIRST_DAY: u64 = 2_082_844_800;

pub(super) fn sweep(file: &mut Open, sweep: &mut Sweep) -> Result<Option<()>> {
    let mut at = 0;
    let mut is_searched = false;
    while at + 8 <= file.length {
        let head = file.read(at, 16.min(file.length - at))?;
        let (length, skip) = match number(&head, 0, 4) {
            Some(0) => (file.length - at, 8),
            Some(1) => (number(&head, 8, 8).unwrap_or(0) as u64, 16),
            length => (length.unwrap_or(0) as u64, 8),
        };
        if length < skip || at + length > file.length {
            // A film that was cut off can still tell something in front of that.
            return Ok(None);
        }
        let name = &head[4..8];
        let is_told = matches!(name, b"moov" | b"udta" | b"meta" | b"uuid" | b"xml " | b"XMP_");
        if name == b"mdat" && !is_searched {
            is_searched = true;
            packer(file, at + skip, length - skip, sweep)?;
        } else if name == b"cnvt" {
            if sweep.meets(Trace::Original, "") {
                file.change(at + 4, name, b"free");
                file.wipe(at + skip, length - skip);
            }
        } else if is_told && length <= LARGEST {
            let before = file.read(at, length)?;
            let mut whole = before.clone();
            let mut tracks = Vec::new();
            one(&mut whole, 0..length as usize, skip as usize, b"", &mut tracks, sweep);
            if sweep.unwanted.contains(&Trace::Chapters) {
                unhook(&mut whole);
            }
            packer_in(&mut whole, sweep);
            for track in tracks {
                samples(file, &before[track])?;
            }
            file.change(at, &before, &whole);
        } else if is_told {
            return Ok(None);
        }
        at += length;
    }
    Ok(Some(()))
}

/// Where the boxes inside of `within` stand: each from its beginning to its end, with the length of its head.
fn inside(data: &[u8], within: Range<usize>) -> Vec<(Range<usize>, usize)> {
    let part = &data[within.clone()];
    let place = |(name, body): (&[u8], &[u8])| {
        let name = name.as_ptr().addr() - part.as_ptr().addr();
        let body = body.as_ptr().addr() - part.as_ptr().addr()..body.as_ptr().addr() - part.as_ptr().addr() + body.len();
        (within.start + name - 4..within.start + body.end, body.start + 4 - name)
    };
    boxes(part).map(place).collect()
}

fn empty(data: &mut [u8], place: &Range<usize>, skip: usize) {
    data[place.start + 4..place.start + 8].copy_from_slice(b"free");
    data[place.start + skip..place.end].fill(0);
}

/// Goes over one box and what is in it. `tracks` gets those whose samples go as well.
fn one(data: &mut [u8], place: Range<usize>, skip: usize, parent: &[u8], tracks: &mut Vec<Range<usize>>, sweep: &mut Sweep) {
    let name: [u8; 4] = data[place.start + 4..place.start + 8].try_into().unwrap_or_default();
    let body = place.start + skip..place.end;
    if let Some((_, before)) = FOLDERS.iter().find(|(folder, _)| **folder == name) {
        if name == *b"trak"
            && let Some(trace) = track(&data[body.clone()], &chapters(data))
            && sweep.meets(trace, "")
        {
            tracks.push(place.clone());
            empty(data, &place, skip);
            return;
        }
        for (place, skip) in inside(data, body.start + before..body.end) {
            one(data, place, skip, &name, tracks, sweep);
        }
        return;
    }
    let goes = match &name {
        b"mvhd" | b"tkhd" | b"mdhd" => {
            clock(&mut data[body.clone()], sweep);
            false
        }
        b"uuid" if data[body.clone()].starts_with(&picture::XML_BOX) => {
            xmp::sweep(&mut data[body.start + 16..body.end], sweep);
            false
        }
        b"uuid" if data[body.clone()].starts_with(&picture::CREDENTIALS_BOX) => picture::credentials(&data[body.clone()], sweep),
        b"XMP_" => {
            xmp::sweep(&mut data[body.clone()], sweep);
            false
        }
        b"meta" => {
            meta(data, &body, parent, sweep);
            false
        }
        // The camera of a professional keeps its own number and the day in a text of its own.
        b"xml " => sweep.meets(Trace::Camera, "") | sweep.meets(Trace::Serial, "") | sweep.meets_within(Trace::Date, ""),
        b"chpl" => sweep.meets(Trace::Chapters, ""),
        b"thmb" | b"PICT" if parent == b"udta" => sweep.meets(Trace::Preview, ""),
        b"loci" => sweep.meets(Trace::Place, &loci(&data[body.clone()])),
        b"CAME" | b"MUID" | b"HMMT" | b"cami" | b"slno" => sweep.meets(Trace::Serial, ""),
        b"FIRM" => sweep.meets(Trace::Program, &plain(&data[body.clone()])),
        b"LENS" | b"SETT" | b"GPMF" | b"GUMI" | b"smta" | b"smrd" | b"manu" | b"modl" => {
            sweep.meets(Trace::Camera, &plain(&data[body.clone()]))
        }
        b"Exif" | b"CNTH" => {
            let mut camera = data[body.clone()].to_vec();
            if exif::sweep(&mut camera, false, sweep).is_none() {
                sweep.meets(Trace::Camera, "")
            } else {
                data[body.clone()].copy_from_slice(&camera);
                false
            }
        }
        // The names of the tracks and how they are played.
        b"name" | b"tagc" | b"hinf" | b"hnti" | b"WLOC" | b"LOOP" | b"SelO" | b"AllF" | b"free" | b"skip" => false,
        [0xA9, ..] => {
            let text = data[body.clone()].get(4..).unwrap_or_default();
            // Before the words stand their length and their language.
            let length = number(data, body.start, 2).unwrap_or(0).min(text.len());
            let value = String::from_utf8_lossy(&text[..length]).into_owned();
            let fate = tags::met(&String::from_utf8_lossy(&name[1..]), &value, sweep);
            tags::settle(&mut data[body.clone()], &value, fate, sweep)
        }
        b"auth" | b"titl" | b"dscp" | b"cprt" | b"perf" | b"albm" | b"gnre" | b"kywd" | b"yrrc" | b"clsf" => {
            let known = match &name {
                b"kywd" => "keywords",
                b"titl" => "title",
                b"gnre" | b"clsf" => "genre",
                b"yrrc" => "date",
                _ => std::str::from_utf8(&name).unwrap_or_default(),
            };
            let words = data[body.clone()].get(if name == *b"yrrc" { 4 } else { 6 }..).unwrap_or_default();
            let words = if name == *b"yrrc" { number(words, 0, 2).unwrap_or(0).to_string() } else { plain(words) };
            let fate = tags::met(known, &words, sweep);
            tags::settle(&mut data[body.clone()], &words, fate, sweep)
        }
        _ if parent == b"udta" => {
            let label: String = name.iter().copied().map(char::from).collect();
            sweep.meets(Trace::Other, &label)
        }
        _ => false,
    };
    if goes {
        empty(data, &place, skip);
    }
}

/// When it was made and changed, as numbers.
fn clock(body: &mut [u8], sweep: &mut Sweep) {
    let wide = if body.first() == Some(&1) { 8 } else { 4 };
    let Some(made) = number(body, 4, wide).filter(|&made| made > 0) else { return };
    let told = (made as u64).checked_sub(FIRST_DAY).map(day).unwrap_or_default();
    if sweep.meets_within(Trace::Date, &told)
        && let Some(both) = body.get_mut(4..4 + 2 * wide)
    {
        both.fill(0);
    }
}

/// A count of seconds since 1970 as a day and an hour.
pub(super) fn day(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Years that begin in March have their odd day at the end.
    let days = days + 719_468;
    let (era, of_era) = (days / 146_097, days % 146_097);
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * month + 2) / 5 + 1;
    let (month, year) = if month < 10 { (month + 3, year) } else { (month - 9, year + 1) };
    format!("{}-{month:02}-{day:02} {:02}:{:02}:{:02}", year + era * 400, rest / 3600, rest / 60 % 60, rest % 60)
}

/// A place as phones of the older kind write it: a name, a role, and three numbers.
fn loci(body: &[u8]) -> String {
    let name = body.get(6..).unwrap_or_default();
    let end = name.iter().position(|&byte| byte == 0).unwrap_or(name.len());
    let part = |at: usize| {
        let whole = number(name, end + 2 + at * 4, 4)?;
        Some(f64::from(whole as u32 as i32) / 65_536.0)
    };
    part(1).zip(part(0)).map_or_else(String::new, |(down, across)| format!("{down:.4}, {across:.4}"))
}

fn plain(body: &[u8]) -> String {
    let is_wide = body.starts_with(&[0xFE, 0xFF]);
    let text = if is_wide {
        let units: Vec<_> = body[2..].chunks_exact(2).map(|pair| u16::from_be_bytes([pair[0], pair[1]])).collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(body).into_owned()
    };
    text.split('\0')
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|sign| !sign.is_control() && *sign != char::REPLACEMENT_CHARACTER)
        .collect()
}

/// The tags of iTunes, or those of QuickTime, whose names stand in a list beside them.
fn meta(data: &mut [u8], body: &Range<usize>, parent: &[u8], sweep: &mut Sweep) {
    // QuickTime begins with the first box, everybody else with four bytes before it.
    let before = if data[body.clone()].get(4..8) == Some(b"hdlr") { 0 } else { 4 };
    let parts = inside(data, (body.start + before).min(body.end)..body.end);
    let part = |name: &[u8]| parts.iter().find(|(place, _)| &data[place.start + 4..place.start + 8] == name).cloned();
    let keys: Vec<String> = part(b"keys").map_or_else(Vec::new, |(place, skip)| {
        inside(data, (place.start + skip + 8).min(place.end)..place.end)
            .into_iter()
            .map(|(key, skip)| String::from_utf8_lossy(&data[key.start + skip..key.end]).into_owned())
            .collect()
    });
    let list = part(b"ilst");
    let is_packet = |place: &Range<usize>| matches!(&data[place.start + 4..place.start + 8], b"xml " | b"uuid" | b"XMP_");
    let packets: Vec<_> = parts.iter().filter(|(place, _)| is_packet(place)).cloned().collect();
    for (place, skip) in packets {
        one(data, place, skip, parent, &mut Vec::new(), sweep);
    }
    let Some((list, skip)) = list else { return };
    let mut left = Vec::new();
    for (item, skip) in inside(data, list.start + skip..list.end) {
        let name: [u8; 4] = data[item.start + 4..item.start + 8].try_into().unwrap_or_default();
        let key = u32::from_be_bytes(name).checked_sub(1).and_then(|at| keys.get(at as usize));
        if !tag(data, &item, skip, name, key, sweep) {
            left.extend_from_slice(&data[item]);
        }
    }
    let gone = list.len() - skip - left.len();
    if gone == 0 {
        return;
    }
    // What is left moves together, and an empty box takes the rest of the room.
    let end = list.start + skip + left.len();
    data[list.start + skip..end].copy_from_slice(&left);
    data[end..list.end].fill(0);
    data[end..end + 4].copy_from_slice(&(gone as u32).to_be_bytes());
    data[end + 4..end + 8].copy_from_slice(b"free");
    data[list.start..list.start + 4].copy_from_slice(&((skip + left.len()) as u32).to_be_bytes());
}

fn tag(data: &mut [u8], item: &Range<usize>, skip: usize, name: [u8; 4], key: Option<&String>, sweep: &mut Sweep) -> bool {
    const HEAD: usize = 8;
    let parts = inside(data, item.start + skip..item.end);
    let part = |name: &[u8]| {
        let (place, skip) = parts.iter().find(|(place, _)| &data[place.start + 4..place.start + 8] == name)?;
        Some(place.start + skip..place.end)
    };
    let value = part(b"data").map(|place| (place.start + HEAD).min(place.end)..place.end).unwrap_or_default();
    if name == *b"covr" {
        tags::cover(&mut data[value], sweep);
        return sweep.meets(Trace::Cover, "");
    }
    let said = String::from_utf8_lossy(&data[value.clone()]).into_owned();
    let label = match &name {
        _ if key.is_some() => key.cloned(),
        b"----" => {
            part(b"name").map(|place| String::from_utf8_lossy(&data[(place.start + 4).min(place.end)..place.end]).into_owned())
        }
        [0xA9, rest @ ..] => Some(String::from_utf8_lossy(rest).into_owned()),
        b"desc" | b"ldes" | b"cprt" => Some(String::from_utf8_lossy(&name).into_owned()),
        _ => None,
    };
    if let Some(label) = label {
        let fate: Fate = tags::met(&label, &said, sweep);
        return tags::settle(&mut data[value], &said, fate, sweep);
    }
    match &name {
        // Whose account a song was bought with.
        b"apID" | b"ownr" => sweep.meets(Trace::Author, &said),
        b"purd" => sweep.meets(Trace::Date, &said),
        b"rtng" | b"rate" => sweep.meets(Trace::Rating, ""),
        // How a player goes on from one song to the next.
        b"pgap" => false,
        _ => sweep.meets(Trace::Music, ""),
    }
}

/// The numbers of tracks that hold the names of chapters.
fn chapters(data: &[u8]) -> Vec<usize> {
    data.windows(12).filter(|part| &part[4..8] == b"chap").filter_map(|part| number(part, 8, 4)).collect()
}

/// No track names one with chapters any more.
fn unhook(data: &mut [u8]) {
    const HEAD: usize = 8;
    let hooks: Vec<_> = (0..data.len().saturating_sub(2 * HEAD))
        .filter(|&at| &data[at + 4..at + HEAD] == b"tref" && &data[at + HEAD + 4..at + 2 * HEAD] == b"chap")
        .collect();
    for at in hooks {
        let end = number(data, at + HEAD, 4).and_then(|length| (at + HEAD).checked_add(length));
        if let Some(end) = end.filter(|&end| end >= at + 2 * HEAD && end <= data.len()) {
            empty(data, &(at + HEAD..end), HEAD);
        }
    }
}

/// What a track tells that is neither seen nor heard.
fn track(body: &[u8], chapters: &[usize]) -> Option<Trace> {
    let head = find(body, &[b"tkhd"])?;
    let own = number(head, if head.first() == Some(&1) { 20 } else { 12 }, 4)?;
    if chapters.contains(&own) {
        return Some(Trace::Chapters);
    }
    let kind = find(body, &[b"mdia", b"hdlr"])?.get(8..12)?;
    if !matches!(kind, b"meta" | b"camm" | b"data") {
        return None;
    }
    let entry = find(body, &[b"mdia", b"minf", b"stbl", b"stsd"])?.get(12..16)?;
    // Cameras for sport and drones write where they are many times a second.
    Some(if matches!(entry, b"gpmd" | b"camm" | b"djmd" | b"dbgi" | b"rtmd") { Trace::Place } else { Trace::Camera })
}

fn find<'a>(data: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    path.iter().try_fold(data, |data, wanted| boxes(data).find(|(name, _)| name == wanted).map(|(_, body)| body))
}

/// Writes nothing where the samples of a track lie.
fn samples(file: &mut Open, track: &[u8]) -> Result<()> {
    let body = track.get(8..).unwrap_or_default();
    let table = |name| find(body, &[b"mdia", b"minf", b"stbl", name]);
    let (Some(sizes), Some(runs)) = (table(b"stsz"), table(b"stsc")) else { return Ok(()) };
    let (places, wide) = match (table(b"stco"), table(b"co64")) {
        (Some(places), _) => (places, 4),
        (_, Some(places)) => (places, 8),
        _ => return Ok(()),
    };
    let same = number(sizes, 4, 4).unwrap_or(0);
    let size = |sample: usize| if same > 0 { Some(same) } else { number(sizes, 12 + sample * 4, 4) };
    let run = |at: usize| Some((number(runs, 8 + at * 12, 4)?, number(runs, 12 + at * 12, 4)?));
    let (mut sample, mut at) = (0_usize, 0);
    for chunk in 0..number(places, 4, 4).unwrap_or(0) {
        let Some(place) = number(places, 8 + chunk * wide, wide) else { break };
        while run(at + 1).is_some_and(|(first, _)| first <= chunk + 1) {
            at += 1;
        }
        let count = run(at).map_or(0, |(_, count)| count);
        let length: usize = (sample..sample.saturating_add(count)).map_while(size).sum();
        sample += count;
        file.wipe(place as u64, length as u64);
    }
    Ok(())
}
