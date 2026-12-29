//! What lies in a raw file of a camera beside what the sensor saw, for files that LibRaw does not know: most are TIFFs inside.

use crate::kind::Kind;

use super::labels::{Labels, Order, upright};

const ENTRY: usize = 12;
const MAKER: usize = 271;
const TURN: usize = 274;
const OF_THE_SHOT: usize = 34665;
const OF_THE_PLACE: usize = 34853;

/// A line in a list of a TIFF.
struct Entry {
    name: usize,
    kind: usize,
    count: usize,
    value: Vec<u8>,
}

/// The largest finished picture in it as a JPEG, with what the camera wrote down.
pub fn ready(data: &[u8]) -> Option<Vec<u8>> {
    const WIDTH: usize = 256;
    const PACKING: usize = 259;
    const COLOURS: usize = 262;
    const PLACE: usize = 273;
    const LENGTH: usize = 279;
    const JPEG: [usize; 2] = [6, 7];
    const SHOWN: usize = 6;
    let order = Order::of(data)?;
    let picture = |list: &usize| {
        let entries = entries(&order, data, *list);
        let number = |name| entries.iter().find(|entry| entry.name == name && entry.count == 1)?.number(&order);
        let is_one = number(COLOURS) == Some(SHOWN) && number(PACKING).is_some_and(|packing| JPEG.contains(&packing));
        let place = number(PLACE).filter(|_| is_one)?;
        let picture = data.get(place..place.checked_add(number(LENGTH)?)?)?;
        picture.starts_with(&[0xFF, 0xD8]).then_some((number(WIDTH)?, picture))
    };
    let (_, picture) = lists(&order, data).iter().filter_map(picture).max_by_key(|(width, _)| *width)?;
    let labels = Labels { camera: notes(&order, data), ..Labels::default() };
    Some(labels.write(Kind::Jpeg, picture).unwrap_or_else(|| picture.to_vec()))
}

/// What the camera wrote down, for a picture that stands upright.
pub fn written(data: &[u8]) -> Option<Vec<u8>> {
    let order = Order::of(data)?;
    // Without its name it is not the list of a camera.
    entries(&order, data, order.long(data, 4)?).iter().find(|entry| entry.name == MAKER)?;
    notes(&order, data).and_then(upright)
}

impl Entry {
    fn number(&self, order: &Order) -> Option<usize> {
        if self.kind == 3 { order.short(&self.value, 0) } else { order.long(&self.value, 0) }
    }
}

/// Where the lists are: those that follow each other, and those below them.
fn lists(order: &Order, data: &[u8]) -> Vec<usize> {
    const BELOW: usize = 330;
    const MOST: usize = 64;
    let mut found = Vec::new();
    let mut waiting: Vec<usize> = order.long(data, 4).into_iter().collect();
    while let Some(list) = waiting.pop() {
        if list == 0 || found.contains(&list) || found.len() >= MOST {
            continue;
        }
        let Some(count) = order.short(data, list) else { continue };
        found.push(list);
        waiting.extend(order.long(data, list + 2 + count * ENTRY));
        for below in entries(order, data, list).iter().filter(|entry| entry.name == BELOW) {
            waiting.extend((0..below.count.min(MOST)).filter_map(|at| order.long(&below.value, at * 4)));
        }
    }
    found
}

/// Those of a list; long ones are left out, as they are no notes.
fn entries(order: &Order, data: &[u8], list: usize) -> Vec<Entry> {
    const SIZES: [usize; 14] = [0, 1, 1, 2, 4, 8, 1, 1, 2, 4, 8, 4, 8, 4];
    const LONGEST: usize = 4096;
    let entry = |at: usize| {
        let (name, kind, count) = (order.short(data, at)?, order.short(data, at + 2)?, order.long(data, at + 4)?);
        let length = SIZES.get(kind)?.checked_mul(count).filter(|length| (1..=LONGEST).contains(length))?;
        let place = if length <= 4 { at + 8 } else { order.long(data, at + 8)? };
        Some(Entry { name, kind, count, value: data.get(place..place.checked_add(length)?)?.to_vec() })
    };
    (0..order.short(data, list).unwrap_or(0)).filter_map(|n| entry(list + 2 + n * ENTRY)).collect()
}

/// The camera, the day, how it was taken and where, as a file of their own.
fn notes(order: &Order, data: &[u8]) -> Option<Vec<u8>> {
    /// The words on the picture, the camera and its maker, the day, who took it and who owns it.
    const FIRST: [usize; 9] = [270, 271, 272, TURN, 306, 315, 33432, OF_THE_SHOT, OF_THE_PLACE];
    /// Only its maker can read the one, and the other leads elsewhere.
    const CLOSED: [usize; 2] = [37500, 40965];
    const BEGIN: usize = 8;
    let mut first = entries(order, data, order.long(data, 4)?);
    first.retain(|entry| FIRST.contains(&entry.name));
    let mut at = BEGIN + laid(order, &first, BEGIN).len();
    let mut rest = Vec::new();
    for entry in first.iter_mut().filter(|entry| [OF_THE_SHOT, OF_THE_PLACE].contains(&entry.name)) {
        let mut below = entries(order, data, entry.number(order)?);
        below.retain(|entry| !CLOSED.contains(&entry.name));
        let list = laid(order, &below, at);
        (entry.kind, entry.count, entry.value) = (4, 1, order.long_bytes(at).to_vec());
        at += list.len();
        rest.extend(list);
    }
    let mut out = if order.is_little() { b"II*\0".to_vec() } else { b"MM\0*".to_vec() };
    out.extend(order.long_bytes(BEGIN));
    out.extend(laid(order, &first, BEGIN));
    out.extend(rest);
    Some(out)
}

/// A list as it lies at `begin`, its long values behind it.
fn laid(order: &Order, entries: &[Entry], begin: usize) -> Vec<u8> {
    let mut out = order.short_bytes(entries.len() as u16).to_vec();
    let mut behind = Vec::new();
    let end = begin + 2 + entries.len() * ENTRY + 4;
    for Entry { name, kind, count, value } in entries {
        out.extend(order.short_bytes(*name as u16));
        out.extend(order.short_bytes(*kind as u16));
        out.extend(order.long_bytes(*count));
        if value.len() <= 4 {
            out.extend(value);
            out.resize(out.len() + 4 - value.len(), 0);
        } else {
            out.extend(order.long_bytes(end + behind.len()));
            behind.extend(value);
            behind.resize(behind.len().next_multiple_of(2), 0);
        }
    }
    out.extend([0; 4]);
    out.extend(behind);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_that_lead_in_circles_end() {
        let circle = b"II*\0\x08\0\0\0\x01\0\x4A\x01\x04\0\x01\0\0\0\x08\0\0\0\x08\0\0\0";
        let order = Order::of(circle).unwrap();
        assert_eq!(lists(&order, circle), [8]);
        assert!(ready(circle).is_none());
        assert!(ready(b"II*\0\xFF\xFF\xFF\xFF").is_none());
    }

    #[test]
    fn notes_are_written_as_they_were() {
        for mark in [b"II*\0", b"MM\0*"] {
            let order = Order::of(mark).unwrap();
            let maker = || Entry { name: 271, kind: 2, count: 6, value: b"Bench\0".to_vec() };
            let turn = Entry { name: TURN, kind: 3, count: 1, value: order.short_bytes(6).to_vec() };
            let shot = |at: usize| Entry { name: OF_THE_SHOT, kind: 4, count: 1, value: order.long_bytes(at).to_vec() };
            let end = 8 + laid(&order, &[maker(), shot(0)], 8).len();
            let mut file = [&mark[..], &order.long_bytes(8)].concat();
            file.extend(laid(&order, &[maker(), shot(end)], 8));
            file.extend(laid(&order, &[turn], end));
            let again = notes(&order, &file).unwrap();
            let found = entries(&order, &again, 8);
            assert_eq!(found[0].value, b"Bench\0");
            let below = entries(&order, &again, found[1].number(&order).unwrap());
            assert_eq!((below[0].name, below[0].number(&order)), (TURN, Some(6)));
        }
    }
}
