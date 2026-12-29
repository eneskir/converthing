//! What a camera or a program wrote down in a TIFF structure. Everything is taken away where it stands, so that nothing else
//! moves: cameras keep places in notes that nobody else can read.

use std::ops::Range;

use crate::bytes;
use crate::media::labels::Order;

use super::{Fate, Sweep, Trace, iptc, words, xmp};

const ENTRY: usize = 12;
const DEEPEST: usize = 4;
const MOST_LISTS: usize = 10_000;
const TEXT: usize = 2;

const CAMERA_NOTES: usize = 34665;
const PLACE: usize = 34853;
const LINKS: usize = 40965;
const MAKER: usize = 37500;
const REMARK: usize = 37510;

/// One line of a list.
struct Entry {
    at: usize,
    name: usize,
    kind: usize,
    /// Where its value stands.
    body: Range<usize>,
}

struct List {
    at: usize,
    entries: Vec<Entry>,
    /// Where the place of the next list stands.
    next: usize,
}

fn list(order: &Order, data: &[u8], at: usize) -> Option<List> {
    let count = order.short(data, at).filter(|_| at >= 8)?;
    let next = at + 2 + count * ENTRY;
    data.get(..next)?;
    let entry = |number: usize| {
        let at = at + 2 + number * ENTRY;
        let (name, kind) = (order.short(data, at)?, order.short(data, at + 2)?);
        let size = *[1, 1, 1, 2, 4, 8, 1, 1, 2, 4, 8, 4, 8, 4].get(kind)?;
        let length = order.long(data, at + 4)?.checked_mul(size)?;
        let from = if length <= 4 { at + 8 } else { order.long(data, at + 8)? };
        let body = from..from.checked_add(length).filter(|&end| end <= data.len())?;
        Some(Entry { at, name, kind, body })
    };
    Some(List { at, entries: (0..count).filter_map(entry).collect(), next })
}

/// Goes over the notes of a picture, or over a whole TIFF file, whose further lists are pages and not small previews.
pub(super) fn sweep(data: &mut [u8], is_file: bool, sweep: &mut Sweep) -> Option<()> {
    let order = Order::of(data)?;
    let mut at = order.long(data, 4)?;
    let mut link = 4;
    for number in 0..MOST_LISTS {
        if at == 0 {
            break;
        }
        let list = list(&order, data, at)?;
        if number > 0 && !is_file {
            let place = preview_place(&order, data, &list);
            let size = place.clone().map_or_else(String::new, |place| bytes::told(place.len() as u64));
            sweep.preview = place.clone().map(|place| data[place].to_vec());
            if sweep.meets(Trace::Preview, &size) {
                data[place.unwrap_or_default()].fill(0);
                wipe(&order, data, &list);
                data[link..link + 4].fill(0);
            }
            break;
        }
        link = over(&order, data, &list, 0, sweep);
        at = order.long(data, link).unwrap_or(0);
    }
    Some(())
}

/// Goes over one list and says where the place of the next one stands now.
fn over(order: &Order, data: &mut [u8], list: &List, depth: usize, sweep: &mut Sweep) -> usize {
    let mut gone = Vec::new();
    for (number, entry) in list.entries.iter().enumerate() {
        let goes = if matches!(entry.name, CAMERA_NOTES | PLACE | LINKS) {
            let inner = order.long(data, entry.at + 8).and_then(|at| self::list(order, data, at));
            match inner.filter(|_| depth < DEEPEST) {
                Some(inner) if entry.name == PLACE => place(order, data, &inner, sweep),
                Some(inner) => {
                    over(order, data, &inner, depth + 1, sweep);
                    false
                }
                None => false,
            }
        } else {
            value(order, data, entry, sweep)
        };
        if goes {
            gone.push(number);
        }
    }
    take_out(order, data, list, &gone)
}

/// Whether the whole list of a place goes.
fn place(order: &Order, data: &mut [u8], list: &List, sweep: &mut Sweep) -> bool {
    const VERSION: usize = 0;
    const HOUR: usize = 7;
    const DAY: usize = 29;
    let entry = |name: usize| list.entries.iter().find(|entry| entry.name == name);
    let degrees = |name: usize| {
        let parts = fractions(order, data, entry(name)?);
        let whole = parts.iter().zip([1.0, 60.0, 3600.0]).map(|(part, share)| part / share).sum::<f64>();
        let side = data.get(entry(name - 1)?.body.start)?;
        (parts.len() == 3).then_some(if b"SWsw".contains(side) { -whole } else { whole })
    };
    let told = degrees(2).zip(degrees(4)).map(|(down, across)| format!("{down:.4}, {across:.4}"));
    let day = entry(DAY).map(|entry| day(&text(&data[entry.body.clone()])));
    let is_place = list.entries.iter().any(|entry| ![VERSION, HOUR, DAY].contains(&entry.name));
    if is_place && sweep.meets(Trace::Place, &told.unwrap_or_default()) {
        wipe(order, data, list);
        return true;
    }
    let clock: Vec<_> = (0..list.entries.len()).filter(|&number| [HOUR, DAY].contains(&list.entries[number].name)).collect();
    if !clock.is_empty() && sweep.meets_within(Trace::Date, &day.unwrap_or_default()) {
        take_out(order, data, list, &clock);
    }
    false
}

/// Notes what a line says, and tells whether it goes.
fn value(order: &Order, data: &mut [u8], entry: &Entry, sweep: &mut Sweep) -> bool {
    let body = &data[entry.body.clone()];
    if body.iter().all(|byte| matches!(byte, 0 | b' ')) {
        return false;
    }
    let trace = match entry.name {
        306 | 36867 | 36868 | 36880..=36882 | 37520..=37522 => {
            // Hours from Greenwich and parts of a second say nothing alone.
            let told = if matches!(entry.name, 306 | 36867 | 36868) { day(&text(body)) } else { String::new() };
            if entry.name == 36867 {
                sweep.taken.get_or_insert_with(|| told.clone());
            }
            return sweep.meets(Trace::Date, &told);
        }
        271 | 272 | 42034..=42036 => Trace::Camera,
        305 | 316 => Trace::Program,
        315 | 42032 => Trace::Author,
        33432 => Trace::Copyright,
        42033 | 42037 | 42016 | 50735 => Trace::Serial,
        18246 | 18249 => return sweep.meets(Trace::Rating, &number(order, data, entry)),
        // Titles, remarks, authors, words and subjects as Windows writes them.
        40091..=40095 => {
            let trace = [Trace::Title, Trace::Caption, Trace::Author, Trace::Keywords, Trace::Caption][entry.name - 40091];
            return sweep.meets(trace, &wide(body, true));
        }
        269 | 285 => Trace::Title,
        270 => return settled(data, entry, 0, sweep),
        REMARK => return settled(data, entry, 8, sweep),
        // Exposure, light and lens.
        33434 | 33437 | 34850 | 34855 | 34864..=34869 | 37377..=37386 | 41486..=41488 | 41495 | 41728..=41730 | 41985..=41996 => {
            return sweep.meets(Trace::Camera, "");
        }
        // Nobody but the maker knows all that is in these; many hold the number of the camera.
        MAKER => return sweep.meets(Trace::Camera, "") | sweep.meets(Trace::Serial, ""),
        700 => {
            let mut packet = body.to_vec();
            xmp::sweep(&mut packet, sweep);
            data[entry.body.clone()].copy_from_slice(&packet);
            return false;
        }
        33723 => {
            let left = iptc::swept(body, sweep);
            return left.is_some_and(|left| replace(order, data, entry, &left));
        }
        34377 => {
            let left = iptc::pieces_swept(body, sweep);
            return left.is_some_and(|left| replace(order, data, entry, &left));
        }
        52545 => return super::picture::credentials(body, sweep),
        _ => return false,
    };
    let told = if entry.kind == TEXT { text(body) } else { String::new() };
    sweep.meets(trace, &told)
}

/// A remark can be what somebody wrote, or what a picture was made from.
fn settled(data: &mut [u8], entry: &Entry, head: usize, sweep: &mut Sweep) -> bool {
    let Some((mark, body)) = data[entry.body.clone()].split_at_checked(head) else { return false };
    let is_wide = mark.starts_with(b"UNICODE");
    // The first letter of most texts is a plain one, and its empty half tells the order.
    let is_little = body.first() != Some(&0);
    let said = if is_wide { wide(body, is_little) } else { text(body) };
    if said.is_empty() {
        return false;
    }
    match words::settle("", &said, sweep) {
        Fate::Stays => false,
        Fate::Goes => true,
        Fate::Becomes(new) => {
            let unit = |unit: u16| if is_little { unit.to_le_bytes() } else { unit.to_be_bytes() };
            let new: Vec<u8> = if is_wide { new.encode_utf16().flat_map(unit).collect() } else { new.into_bytes() };
            let room = &mut data[entry.body.clone()][head..];
            // It is a part of what stood there, so it fits; a text that would not is no part of it.
            if new.len() > room.len() {
                return true;
            }
            room.fill(0);
            room[..new.len()].copy_from_slice(&new);
            false
        }
    }
}

/// Puts a shorter value where the longer one stood, and says whether its line is of no use any more.
fn replace(order: &Order, data: &mut [u8], entry: &Entry, new: &[u8]) -> bool {
    /// Shorter values would have to stand in the line itself.
    const LEAST: usize = 8;
    const LONG: usize = 4;
    let room = &mut data[entry.body.clone()];
    if new.is_empty() || new.len() > room.len() || room.len() < LEAST {
        return true;
    }
    room.fill(0);
    room[..new.len()].copy_from_slice(new);
    let size = if entry.kind == LONG { 4 } else { 1 };
    let count = order.long_bytes(new.len().max(LEAST).div_ceil(size));
    data[entry.at + 4..entry.at + 8].copy_from_slice(&count);
    false
}

/// Takes lines out of a list and their values out of the file. What follows closes the gap, and nothing else moves.
fn take_out(order: &Order, data: &mut [u8], list: &List, gone: &[usize]) -> usize {
    let mut end = (list.next + 4).min(data.len());
    let count = (list.next - list.at - 2) / ENTRY;
    for entry in gone.iter().rev().map(|&number| &list.entries[number]) {
        data[entry.body.clone()].fill(0);
        data.copy_within(entry.at + ENTRY..end, entry.at);
        data[end - ENTRY..end].fill(0);
        end -= ENTRY;
    }
    data[list.at..list.at + 2].copy_from_slice(&order.short_bytes((count - gone.len()) as u16));
    list.next - gone.len() * ENTRY
}

/// Nothing is left of a list and of what it points to.
fn wipe(order: &Order, data: &mut [u8], list: &List) {
    let all: Vec<_> = (0..list.entries.len()).collect();
    take_out(order, data, list, &all);
}

fn preview_place(order: &Order, data: &[u8], list: &List) -> Option<Range<usize>> {
    const FROM: [usize; 2] = [513, 273];
    const LENGTH: [usize; 2] = [514, 279];
    let number = |names: [usize; 2]| {
        let entry = names.iter().find_map(|name| list.entries.iter().find(|entry| entry.name == *name))?;
        if entry.kind == 3 { order.short(data, entry.at + 8) } else { order.long(data, entry.at + 8) }
    };
    let from = number(FROM)?;
    Some(from..from.checked_add(number(LENGTH)?).filter(|&end| end <= data.len())?)
}

/// The notes of a camera without the small picture in them, which would show how the photo looked before.
pub fn without_preview(camera: &mut [u8]) {
    sweep(camera, false, &mut Sweep { unwanted: &[Trace::Preview], ..Sweep::default() });
}

fn number(order: &Order, data: &[u8], entry: &Entry) -> String {
    order.short(data, entry.body.start).map_or_else(String::new, |number| number.to_string())
}

fn fractions(order: &Order, data: &[u8], entry: &Entry) -> Vec<f64> {
    let share = |at: usize| Some(order.long(data, at)? as f64 / order.long(data, at + 4)?.max(1) as f64);
    entry.body.clone().step_by(8).filter_map(share).collect()
}

fn text(body: &[u8]) -> String {
    let end = body.iter().position(|&byte| byte == 0).unwrap_or(body.len());
    String::from_utf8_lossy(&body[..end]).trim().to_owned()
}

fn wide(body: &[u8], is_little: bool) -> String {
    let unit = |pair: &[u8]| {
        let pair = [pair[0], pair[1]];
        if is_little { u16::from_le_bytes(pair) } else { u16::from_be_bytes(pair) }
    };
    let units: Vec<_> = body.chunks_exact(2).map(unit).take_while(|&unit| unit != 0).collect();
    String::from_utf16_lossy(&units).trim().to_owned()
}

/// `2026:08:12 14:31:05` as everybody else writes it.
pub(super) fn day(told: &str) -> String {
    let is_day = told.as_bytes().get(4) == Some(&b':') && told.as_bytes().get(7) == Some(&b':');
    if is_day { told.replacen(':', "-", 2) } else { told.to_owned() }
}
