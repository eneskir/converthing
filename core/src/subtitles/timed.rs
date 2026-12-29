//! Subtitles as MP4 and QuickTime videos have them, by the standard for timed text of phones.

use std::collections::BTreeSet;

use crate::media::Packet;

use super::time::Time;
use super::{Cue, FONTS, LIGHTS, Look, Lost, PLACES, Place, Span, Subtitles, VOICES, ass};

const ROWS: &str = "text stands at the top or at the bottom, also what stood elsewhere";
const TOGETHER: &str = "texts that were there at the same time stand below each other";

const BOLD: u8 = 1;
const ITALIC: u8 = 2;
const UNDERLINE: u8 = 4;

/// Behind the letters of a sample and behind the description of a track there are boxes: how long, called what, and more.
fn boxes(mut bytes: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut found = Vec::new();
    while let Some((head, rest)) = bytes.split_first_chunk::<8>() {
        let length = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let Some((body, after)) = length.checked_sub(8).and_then(|length| rest.split_at_checked(length)) else { break };
        found.push((&bytes[4..8], body));
        bytes = after;
    }
    found
}

fn number(bytes: &[u8], at: usize) -> Option<usize> {
    bytes.get(at..at + 2).map(|two| usize::from(two[0]) << 8 | usize::from(two[1]))
}

/// What a record of twelve bytes says: from which letter to which, and how these look.
fn record(bytes: &[u8]) -> Option<(usize, usize, Look)> {
    let (begin, end) = (number(bytes, 0)?, number(bytes, 2)?);
    let &[face, _, r, g, b, _] = bytes.get(6..12)? else { return None };
    let look = Look {
        bold: face & BOLD > 0,
        italic: face & ITALIC > 0,
        underline: face & UNDERLINE > 0,
        strike: false,
        colour: ass::unless_white([r, g, b]),
    };
    Some((begin, end, look))
}

/// `head` describes the track, and `height` is how many dots the text has from the top of the video to its bottom.
pub fn read(packets: &[Packet], head: &[u8], height: usize, lost: &mut Lost) -> Subtitles {
    // Two numbers for all, where the text stands, the colour behind it and its box come before the usual look.
    const STANDS: usize = 5;
    const BOX: usize = 10;
    const LOOKS: usize = 18;
    let usual = head.get(LOOKS..).and_then(record).map(|(_, _, look)| look).unwrap_or_default();
    let is_above = head.get(STANDS) == Some(&0);
    let is_high = |bytes: &[u8]| {
        let (top, bottom) = (number(bytes, 0)?, number(bytes, 4)?);
        (bottom > top && height > 0).then(|| (top + bottom) * 3 < 2 * height)
    };
    let track = head.get(BOX..).and_then(is_high).unwrap_or(false);
    let mut cues: Vec<Cue> = Vec::new();
    // Those that the sample before showed.
    let mut open: Vec<usize> = Vec::new();
    let mut is_parted = false;
    for (at, packet) in packets.iter().enumerate() {
        let length = number(&packet.bytes, 0).unwrap_or(0).min(packet.bytes.len().saturating_sub(2));
        let Some((text, rest)) = packet.bytes.get(2..).map(|bytes| bytes.split_at(length)) else { continue };
        let text = letters(text);
        // FFmpeg ends every text with an empty sample, which may last for no time at all.
        if text.is_empty() {
            is_parted = true;
            continue;
        }
        let end = packet.end.or(packets.get(at + 1).map(|next| next.begin)).unwrap_or(super::mend::NO_END);
        let mut cue = Cue { begin: packet.begin, end, ..Cue::default() };
        let mut looks = vec![usual; text.len()];
        let mut is_top = track || is_above;
        for (name, body) in boxes(rest) {
            match name {
                b"styl" => {
                    for (begin, end, look) in body.get(2..).unwrap_or_default().chunks_exact(12).filter_map(record) {
                        let end = end.min(looks.len());
                        looks[begin.min(end)..end].fill(look);
                    }
                }
                b"tbox" => is_top = is_high(body).unwrap_or(is_top),
                b"hlit" | b"krok" => lost.add(LIGHTS),
                b"hclr" | b"dlay" | b"blnk" | b"twrp" => lost.add(FONTS),
                _ => {}
            }
        }
        cue.place = Place { zone: if is_top { 8 } else { 2 }, at: None };
        let mut rows: Vec<_> = text.into_iter().zip(looks).collect();
        // Only one sample is there at a time, so a text that goes on beside another one is written once more.
        let before = open.iter().map(|&at| (at, shown(&cues[at]))).collect::<Vec<_>>();
        open.clear();
        let were_several = before.len() > 1;
        for (at, own) in before {
            let last = &mut cues[at];
            // Texts that share a sample share its place too, whatever each has alone.
            let is_shared = were_several || rows.len() > own.len();
            let is_there = is_shared || last.place == cue.place && !is_parted;
            if last.end == cue.begin && is_there && goes_on(&own, &rows) {
                last.end = cue.end;
                open.push(at);
                rows.drain(..rows.len().min(own.len() + 1));
            }
        }
        is_parted = false;
        for (letter, look) in rows {
            cue.push(letter.encode_utf8(&mut [0; 4]), look, None);
        }
        if !cue.is_empty() {
            open.push(cues.len());
            cues.push(cue);
        }
    }
    Subtitles { cues, rate: None }
}

fn shown(cue: &Cue) -> Vec<(char, Look)> {
    cue.spans.iter().flat_map(|span| span.text.chars().map(|letter| (letter, span.look))).collect()
}

/// Whether the text begins with these rows.
fn goes_on(own: &[(char, Look)], text: &[(char, Look)]) -> bool {
    text.starts_with(own) && text.get(own.len()).is_none_or(|(letter, _)| *letter == '\n')
}

fn letters(bytes: &[u8]) -> Vec<char> {
    let text = match bytes {
        [0xFE, 0xFF, rest @ ..] => {
            let units = rest.chunks_exact(2).map(|unit| u16::from_be_bytes([unit[0], unit[1]]));
            char::decode_utf16(units).map(|letter| letter.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
        }
        _ => String::from_utf8_lossy(bytes),
    };
    let is_line = |sign| matches!(sign, '\r' | '\u{2028}' | '\u{2029}');
    text.replace("\r\n", "\n").chars().map(|sign| if is_line(sign) { '\n' } else { sign }).collect()
}

fn atom(name: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let body = parts.concat();
    [&(body.len() as u32 + 8).to_be_bytes()[..], name, &body].concat()
}

fn words(numbers: &[u32]) -> Vec<u8> {
    numbers.iter().flat_map(|number| number.to_be_bytes()).collect()
}

fn halves(numbers: &[u16]) -> Vec<u8> {
    numbers.iter().flat_map(|number| number.to_be_bytes()).collect()
}

const FONT: &[u8] = b"Arial";

/// How the track says that its text looks: in the middle of the bottom, white on nothing.
fn head((width, height): (u16, u16), is_forced: bool) -> Vec<u8> {
    const ALL_FORCED: u32 = 0xC000_0000;
    let flags = words(&[if is_forced { ALL_FORCED } else { 0 }]);
    let fonts = [&[0, 1, 0, 1, FONT.len() as u8][..], FONT].concat();
    let usual = style(0, 0, Look::default(), size(height));
    let place = halves(&[0, 0, height, width]);
    [&flags[..], &[1, 0xFF], &[0; 4], &place, &usual, &atom(b"ftab", &[&fonts])].concat()
}

fn size(height: u16) -> u8 {
    (height / 18).clamp(10, 255) as u8
}

fn style(begin: usize, end: usize, look: Look, size: u8) -> Vec<u8> {
    let face = [(look.bold, BOLD), (look.italic, ITALIC), (look.underline, UNDERLINE)];
    let face: u8 = face.into_iter().filter(|(is_so, _)| *is_so).map(|(_, bit)| bit).sum();
    let [r, g, b] = look.colour.unwrap_or([255; 3]);
    [&halves(&[begin as u16, end as u16, 1])[..], &[face, size, r, g, b, 255]].concat()
}

/// One text at a time: the letters, how they look and where they stand.
fn sample(cues: &[&Cue], (width, height): (u16, u16), lost: &mut Lost) -> Vec<u8> {
    const MOST: usize = 0xFFFF;
    let mut spans: Vec<Span> = Vec::new();
    for (at, cue) in cues.iter().enumerate() {
        if at > 0 {
            spans.push(Span { text: "\n".into(), ..Span::default() });
        }
        spans.extend(cue.spans.iter().cloned());
    }
    let (mut text, mut styles, mut count, mut place) = (String::new(), Vec::new(), 0_u16, 0);
    for span in spans {
        if text.len() + span.text.len() > MOST {
            break;
        }
        let end = place + span.text.chars().count();
        if span.look != Look::default() {
            styles.extend(style(place, end, span.look, size(height)));
            count += 1;
        }
        text += &span.text;
        place = end;
    }
    let mut out = [&(text.len() as u16).to_be_bytes()[..], text.as_bytes()].concat();
    if count > 0 {
        out.extend(atom(b"styl", &[&count.to_be_bytes(), &styles]));
    }
    let is_high = |cue: &&Cue| cue.place.nearest() > 6;
    if cues.iter().all(is_high) && !cues.is_empty() {
        let lines = cues.iter().map(|cue| cue.text().lines().count()).sum::<usize>();
        let bottom = (usize::from(size(height)) * (lines + 1) * 5 / 4).min(usize::from(height) / 3) as u16;
        out.extend(atom(b"tbox", &[&halves(&[0, 0, bottom, width])]));
    } else {
        lost.add_if(cues.iter().any(is_high), PLACES);
    }
    out
}

/// An MP4 file with nothing but these subtitles, for a video of that size, from which they are taken over into the video.
pub fn write(subtitles: &Subtitles, size: (usize, usize), is_forced: bool, lost: &mut Lost) -> Vec<u8> {
    let cues = &subtitles.cues;
    let size = (size.0.clamp(1, 0xFFFF) as u16, size.1.clamp(1, 0xFFFF) as u16);
    let spans = || cues.iter().flat_map(|cue| &cue.spans);
    lost.add_if(spans().any(|span| span.look.strike), super::STRUCK);
    lost.add_if(spans().any(|span| span.lights.is_some()), LIGHTS);
    lost.add_if(cues.iter().any(|cue| !cue.voice.is_empty()), VOICES);
    lost.add_if(cues.iter().any(|cue| cue.place.at.is_some() || !matches!(cue.place.zone, 2 | 8)), ROWS);

    // Only one sample is there at a time, so where two texts meet each part of the time gets its own.
    let times: BTreeSet<Time> = cues.iter().flat_map(|cue| [cue.begin, cue.end]).chain([0]).collect();
    let times: Vec<_> = times.into_iter().collect();
    let mut samples = Vec::new();
    let mut first = 0;
    for pair in times.windows(2) {
        while cues.get(first).is_some_and(|cue| cue.end <= pair[0]) {
            first += 1;
        }
        let now = cues[first..].iter().take_while(|cue| cue.begin <= pair[0]).filter(|cue| cue.end > pair[0]);
        let now: Vec<_> = now.collect();
        lost.add_if(now.len() > 1, TOGETHER);
        samples.push(((pair[1] - pair[0]) as u32, sample(&now, size, lost)));
    }
    file(&samples, size, is_forced)
}

fn file(samples: &[(u32, Vec<u8>)], size: (u16, u16), is_forced: bool) -> Vec<u8> {
    const EVEN: [u32; 9] = [0x1_0000, 0, 0, 0, 0x1_0000, 0, 0, 0, 0x4000_0000];
    const SECOND: u32 = 1000;
    let all: u32 = samples.iter().map(|(length, _)| length).sum();
    let count = samples.len() as u32;
    let kind = atom(b"ftyp", &[b"isom", &[0, 0, 2, 0], b"isom", b"mp42"]);
    let bodies: Vec<_> = samples.iter().map(|(_, body)| body.as_slice()).collect();
    let data = atom(b"mdat", &bodies);
    let entry = atom(b"tx3g", &[&[0, 0, 0, 0, 0, 0, 0, 1], &head(size, is_forced)]);
    let lengths: Vec<_> = samples.iter().flat_map(|(length, _)| [1, *length]).collect();
    let sizes: Vec<_> = samples.iter().map(|(_, body)| body.len() as u32).collect();
    let table = atom(
        b"stbl",
        &[
            &atom(b"stsd", &[&words(&[0, 1]), &entry]),
            &atom(b"stts", &[&words(&[0, count]), &words(&lengths)]),
            &atom(b"stsc", &[&words(&[0, 1, 1, count, 1])]),
            &atom(b"stsz", &[&words(&[0, 0, count]), &words(&sizes)]),
            &atom(b"stco", &[&words(&[0, 1, kind.len() as u32 + 8])]),
        ],
    );
    let here = atom(b"dinf", &[&atom(b"dref", &[&words(&[0, 1]), &atom(b"url ", &[&words(&[1])])])]);
    let media = atom(
        b"mdia",
        &[
            &atom(b"mdhd", &[&words(&[0, 0, 0, SECOND, all]), &halves(&[0x55C4, 0])]),
            &atom(b"hdlr", &[&words(&[0, 0]), b"sbtl", &[0; 13]]),
            &atom(b"minf", &[&atom(b"nmhd", &[&words(&[0])]), &here, &table]),
        ],
    );
    let sides = words(&[u32::from(size.0) << 16, u32::from(size.1) << 16]);
    let track = atom(b"tkhd", &[&words(&[7, 0, 0, 1, 0, all, 0, 0, 0, 0]), &words(&EVEN), &sides]);
    let whole = words(&[0, 0, 0, SECOND, all, 0x1_0000, 0x100_0000, 0, 0]);
    let movie = atom(b"mvhd", &[&whole, &words(&EVEN), &[0; 24], &words(&[2])]);
    [kind, data, atom(b"moov", &[&movie, &atom(b"trak", &[&track, &media])])].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(begin: Time, end: Time, text: &str, look: Look, zone: u8) -> Cue {
        let spans = vec![Span { text: text.into(), look, lights: None }];
        Cue { begin, end, spans, place: Place { zone, at: None }, voice: String::new() }
    }

    /// What `write` made, as a reader of videos hands it out.
    fn packets(cues: Vec<Cue>) -> (Vec<Packet>, Vec<u8>, Lost) {
        let mut lost = Lost::default();
        let file = write(&Subtitles { cues, rate: None }, (640, 360), false, &mut lost);
        let inside = |bytes: &[u8], name: &[u8]| boxes(bytes).into_iter().find(|(own, _)| *own == name).unwrap().1.to_vec();
        let mut table = inside(&file, b"moov");
        for name in [b"trak", b"mdia", b"minf", b"stbl"] {
            table = inside(&table, name);
        }
        let word = |bytes: &[u8], at: usize| u32::from_be_bytes(bytes[at * 4..at * 4 + 4].try_into().unwrap());
        let (times, sizes) = (inside(&table, b"stts"), inside(&table, b"stsz"));
        let mut place = word(&inside(&table, b"stco"), 2) as usize;
        let mut begin = 0;
        let mut packets = Vec::new();
        for at in 0..word(&sizes, 2) as usize {
            let (end, size) = (begin + Time::from(word(&times, 3 + at * 2)), word(&sizes, 3 + at) as usize);
            packets.push(Packet { begin, end: Some(end), bytes: file[place..place + size].to_vec() });
            (begin, place) = (end, place + size);
        }
        (packets, inside(&inside(&table, b"stsd")[8..], b"tx3g")[8..].to_vec(), lost)
    }

    #[test]
    fn what_is_written_is_read_as_the_same() {
        let red = Look { colour: Some([255, 0, 0]), italic: true, ..Look::default() };
        let cues = vec![
            cue(1000, 2000, "Işık 你好", Look::default(), 2),
            cue(2000, 3500, "above", red, 8),
            cue(5000, 6000, "a\nb", Look { bold: true, ..Look::default() }, 2),
        ];
        let (packets, head, lost) = packets(cues.clone());
        assert!(lost.0.is_empty(), "{lost:?}");
        assert_eq!(read(&packets, &head, 360, &mut Lost::default()).cues, cues);
    }

    #[test]
    fn texts_at_the_same_time_share_it() {
        let plain = |begin, end, text| cue(begin, end, text, Look::default(), 2);
        let (packets, head, lost) = packets(vec![plain(0, 3000, "a"), plain(1000, 4000, "b")]);
        let told: Vec<_> =
            read(&packets, &head, 360, &mut Lost::default()).cues.iter().map(|cue| (cue.begin, cue.end, cue.text())).collect();
        assert_eq!(told, [(0, 3000, "a".into()), (1000, 4000, "b".into())]);
        let above = cue(0, 3000, "a", Look::default(), 8);
        let (packets, head, _) = self::packets(vec![above.clone(), plain(1000, 4000, "b")]);
        assert_eq!(read(&packets, &head, 360, &mut Lost::default()).cues, [above.clone(), plain(1000, 4000, "b")]);
        let empty = |begin| Packet { begin, end: None, bytes: vec![0, 0] };
        let parted: Vec<_> = packets.into_iter().flat_map(|packet| [empty(packet.begin), packet]).collect();
        assert_eq!(read(&parted, &head, 360, &mut Lost::default()).cues, [above, plain(1000, 4000, "b")]);
        assert_eq!(lost.0, [TOGETHER]);
    }

    #[test]
    fn damaged_samples_do_no_harm() {
        let whole = [&[0, 3][..], b"abc", &atom(b"styl", &[&[0, 1], &style(0, 9, Look::default(), 9)])].concat();
        for length in 0..whole.len() {
            let packet = Packet { begin: 0, end: None, bytes: whole[..length].to_vec() };
            read(&[packet], &whole, 0, &mut Lost::default());
        }
    }
}
