//! MKV and WebM: elements in elements, each with a number for its name. What goes becomes an empty one of the same length.

use std::ops::Range;

use crate::error::Result;

use super::playing::{Open, packer, packer_in};
use super::{Fate, Sweep, Trace, tags};

const LARGEST: u64 = 512 << 20;

const SEGMENT: u32 = 0x1853_8067;
const CLUSTER: u32 = 0x1F43_B675;
const INFO: u32 = 0x1549_A966;
const TRACKS: u32 = 0x1654_AE6B;
const CHAPTERS: u32 = 0x1043_A770;
const TAGS: u32 = 0x1254_C367;
const TAG: u32 = 0x7373;
const SIMPLE_TAG: u32 = 0x67C8;
const TAG_NAME: u32 = 0x45A3;
const TAG_TEXT: u32 = 0x4487;
const ATTACHMENTS: u32 = 0x1941_A469;
const ATTACHED: u32 = 0x61A7;
const FILE_NAME: u32 = 0x466E;
const FILE_KIND: u32 = 0x4660;
const FILE_DATA: u32 = 0x465C;
const TITLE: u32 = 0x7BA9;
const DATE: u32 = 0x4461;
const WRITER: u32 = 0x5741;
const PACKER: u32 = 0x4D80;
const SOURCE_NAME: u32 = 0x7384;
const SUM: u32 = 0xBF;
const EMPTY: u8 = 0xEC;

/// Its number, how long its head is, and how long it is, if it says so.
fn element(data: &[u8]) -> Option<(u32, usize, Option<u64>)> {
    let first = *data.first()?;
    let wide = first.leading_zeros() as usize + 1;
    if wide > 4 {
        return None;
    }
    let name = data.get(..wide)?.iter().fold(0, |all, &byte| all << 8 | u32::from(byte));
    let first = *data.get(wide)?;
    let long = first.leading_zeros() as usize + 1;
    if long > 8 {
        return None;
    }
    let mask = (0xFF_u16 >> long) as u8;
    let rest = data.get(wide + 1..wide + long)?;
    let length = rest.iter().fold(u64::from(first & mask), |all, &byte| all << 8 | u64::from(byte));
    let is_open = first & mask == mask && rest.iter().all(|&byte| byte == 0xFF);
    Some((name, wide + long, (!is_open).then_some(length)))
}

pub(super) fn sweep(file: &mut Open, sweep: &mut Sweep) -> Result<Option<()>> {
    let mut at = 0;
    let mut is_searched = false;
    while at < file.length {
        let head = file.read(at, 12.min(file.length - at))?;
        let Some((name, skip, length)) = element(&head) else { return Ok(None) };
        let body = at + skip as u64;
        if name == CLUSTER && !is_searched {
            is_searched = true;
            packer(file, body, length.unwrap_or(u64::MAX).min(file.length - body), sweep)?;
        }
        // A live recording does not say how long its parts are: they end where the next one begins.
        let Some(length) = length.filter(|_| name != SEGMENT) else {
            at = body;
            continue;
        };
        let end = body.saturating_add(length);
        if end > file.length {
            // The last pictures of a recording that was cut off.
            return Ok((name == CLUSTER).then_some(()));
        }
        if matches!(name, INFO | TRACKS | CHAPTERS | TAGS | ATTACHMENTS) {
            if end - at > LARGEST {
                return Ok(None);
            }
            let before = file.read(at, end - at)?;
            let mut after = before.clone();
            if name == TRACKS {
                packer_in(&mut after, sweep);
            } else if name == CHAPTERS {
                if sweep.meets(Trace::Chapters, "") {
                    empty(&mut after, 0..before.len());
                }
            } else {
                over(&mut after, skip..before.len(), sweep);
            }
            file.change(at, &before, &after);
        }
        at = end;
    }
    Ok(Some(()))
}

/// Where the elements in this part of the data stand, with the lengths of their heads.
fn inside(data: &[u8], within: Range<usize>) -> Vec<(u32, Range<usize>, usize)> {
    let mut found = Vec::new();
    let mut at = within.start;
    while let Some((name, skip, Some(length))) = element(&data[at..within.end]) {
        let end = usize::try_from(length).ok().and_then(|length| (at + skip).checked_add(length));
        let Some(end) = end.filter(|&end| end <= within.end) else { break };
        found.push((name, at..end, skip));
        at = end;
    }
    found
}

fn empty(data: &mut [u8], place: Range<usize>) {
    let part = &mut data[place];
    let length = part.len();
    part.fill(0);
    part[0] = EMPTY;
    if length - 2 < 0x7F {
        part[1] = 0x80 | (length - 2) as u8;
    } else {
        part[1..9].copy_from_slice(&(1 << 56 | (length - 9) as u64).to_be_bytes());
    }
}

/// Goes over what stands in one element, and says whether anything of it was changed.
fn over(data: &mut [u8], within: Range<usize>, sweep: &mut Sweep) -> bool {
    let parts = inside(data, within);
    let mut is_changed = false;
    for (name, place, skip) in &parts {
        let body = place.start + skip..place.end;
        let said = |data: &[u8]| String::from_utf8_lossy(&data[body.clone()]).trim_matches('\0').to_owned();
        let goes = match *name {
            TAG => {
                is_changed |= over(data, body.clone(), sweep);
                false
            }
            SIMPLE_TAG => {
                let (goes, is_other) = simple_tag(data, body.clone(), sweep);
                is_changed |= is_other;
                goes
            }
            ATTACHED => {
                let before = data[body.clone()].to_vec();
                let goes = attached(data, body.clone(), sweep);
                is_changed |= before != data[body.clone()];
                goes
            }
            TITLE => sweep.meets(Trace::Title, &said(data)),
            SOURCE_NAME => sweep.meets(Trace::Other, &said(data)),
            DATE => {
                let time = data[body.clone()].iter().fold(0_u64, |all, &byte| all << 8 | u64::from(byte)) as i64;
                // It counts from the first day of 2001.
                let seconds = time / 1_000_000_000 + 978_307_200;
                sweep.meets(Trace::Date, &u64::try_from(seconds).map(super::boxes::day).unwrap_or_default())
            }
            // No file may be without these two, so they stay and say nothing.
            WRITER | PACKER => {
                let said = said(data);
                if !said.is_empty() && sweep.meets(Trace::Program, &said) {
                    data[body.clone()].fill(0);
                    is_changed = true;
                }
                false
            }
            _ => false,
        };
        if goes {
            empty(data, place.clone());
            is_changed = true;
        }
    }
    // A sum over what is not there any more would be wrong.
    for (_, place, _) in parts.iter().filter(|(name, ..)| *name == SUM && is_changed) {
        empty(data, place.clone());
    }
    is_changed
}

/// Whether the tag goes, and whether something in it was changed.
fn simple_tag(data: &mut [u8], within: Range<usize>, sweep: &mut Sweep) -> (bool, bool) {
    let parts = inside(data, within.clone());
    let part = |name: u32| parts.iter().find(|(known, ..)| *known == name).map(|(_, place, skip)| place.start + skip..place.end);
    let text = |data: &[u8], place: Option<Range<usize>>| {
        place.map_or_else(String::new, |place| String::from_utf8_lossy(&data[place]).into_owned())
    };
    let (name, value) = (text(data, part(TAG_NAME)), text(data, part(TAG_TEXT)));
    let fate = tags::met(&name, &value, sweep);
    let is_changed = matches!(fate, Fate::Becomes(_));
    let goes = match part(TAG_TEXT) {
        Some(place) => tags::settle(&mut data[place], &value, fate, sweep),
        None => fate == Fate::Goes,
    };
    if goes {
        return (true, true);
    }
    // One tag can stand in another.
    let has_changed = over(data, within, sweep);
    (false, is_changed || has_changed)
}

/// Fonts belong to the subtitles; other files are somebody's.
fn attached(data: &mut [u8], within: Range<usize>, sweep: &mut Sweep) -> bool {
    let parts = inside(data, within);
    let part = |name: u32| parts.iter().find(|(known, ..)| *known == name).map(|(_, place, skip)| place.start + skip..place.end);
    let text = |place: Option<Range<usize>>| {
        place.map_or_else(String::new, |place| String::from_utf8_lossy(&data[place]).to_lowercase())
    };
    let (name, kind) = (text(part(FILE_NAME)), text(part(FILE_KIND)));
    let is_font = kind.contains("font") || [".ttf", ".otf", ".ttc", ".woff"].iter().any(|ending| name.ends_with(ending));
    if is_font {
        return false;
    }
    let is_cover = kind.starts_with("image/") && ["cover", "small_cover", "folder"].iter().any(|known| name.starts_with(known));
    let goes = if is_cover { sweep.meets(Trace::Cover, "") } else { sweep.meets(Trace::Attachments, &name) };
    if !goes && let Some(place) = part(FILE_DATA) {
        tags::cover(&mut data[place], sweep);
    }
    goes
}
