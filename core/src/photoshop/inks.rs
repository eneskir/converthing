//! Inks that a printer mixes: those of a duotone, those of a file whose channels are inks of their own, and those beside the
//! usual four. A PDF knows them by name; a screen shows what they look like on paper.

use crate::media::labels::{self, Order};
use crate::media::raw::Hue;
use crate::pdf::jpeg;
use crate::profile::{self, Profile};

use super::change::{along, smooth};
use super::colour;
use super::cursor::Cursor;

/// A PDF knows no more in one picture.
const MOST: usize = 32;
/// By how much a dot of half of the ink grows when it is printed, if the file does not say.
const GROWTH: f32 = 0.2;
const USUAL: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

#[derive(Clone, Debug, PartialEq)]
enum Look {
    /// It is one of the numbers of these colours, as if there were no other inks.
    Below(Hue, usize),
    /// How much red, green and blue light comes back from it. Nothing if the file only names it.
    Own(Option<[f32; 3]>),
}

#[derive(Clone, Debug)]
pub struct Ink {
    pub name: String,
    look: Look,
    /// The usual four that come closest.
    press: [f32; 4],
    /// 0 lets everything below shine through, 1 nothing.
    solid: f32,
    /// Where it stands in the file.
    pub channel: usize,
    /// How much of it lies where, for a picture of one number that has a few inks.
    curve: Option<Vec<f32>>,
}

#[derive(Clone, Debug)]
pub struct Inks {
    pub list: Vec<Ink>,
    growth: f32,
    /// What some of them look like on top of each other, by the bits of their places.
    together: Vec<(usize, [f32; 3])>,
}

/// How a PDF is told what inks look like that a screen or a printer does not have.
#[derive(Clone, Debug, PartialEq)]
pub struct Mixture {
    pub names: Vec<String>,
    /// A PostScript function of the shares of all inks.
    pub steps: String,
    /// It gives the usual four inks, and not red, green and blue.
    pub is_for_print: bool,
}

impl Ink {
    fn new(name: String, look: Look, channel: usize) -> Self {
        let press = match look {
            Look::Below(Hue::Inks, at) => std::array::from_fn(|other| f32::from(u8::from(other == at))),
            Look::Own(Some(own)) => colour::in_numbers(own.map(profile::on_screen), Hue::Inks).map(|number| 1.0 - number),
            _ => [0.0, 0.0, 0.0, 1.0],
        };
        Self { name, look, press, solid: 0.0, channel, curve: None }
    }

    /// Of a colour as the older notes hold it.
    fn read(name: String, from: &mut Cursor, channel: usize) -> Option<Self> {
        const INKS: i16 = 2;
        let mut colour = from.clone();
        let kind = from.short()?;
        let numbers: [u16; 4] = [from.array()?, from.array()?, from.array()?, from.array()?].map(u16::from_be_bytes);
        let own = colour::of_space(&mut colour).map(|rgb| rgb.map(profile::light));
        if kind != INKS {
            return Some(Self::new(name, Look::Own(own), channel));
        }
        let press = numbers.map(|number| 1.0 - f32::from(number) / 65535.0);
        // One of the usual four and nothing else.
        let alone = press.iter().position(|&share| share > 0.999).filter(|_| press.iter().sum::<f32>() < 1.001);
        let look = alone.map_or(Look::Own(own), |at| Look::Below(Hue::Inks, at));
        Some(Self { press, ..Self::new(name, look, channel) })
    }

    fn is_below(&self) -> bool {
        matches!(self.look, Look::Below(..))
    }
}

impl Inks {
    fn of(list: Vec<Ink>) -> Option<Self> {
        let mut inks = Self { list, growth: GROWTH, together: Vec::new() };
        for at in 0..inks.list.len() {
            let is_double = inks.list[..at].iter().any(|ink| ink.is_below() && ink.look == inks.list[at].look);
            if is_double {
                inks.list[at].stand_alone();
            }
        }
        (1..=MOST).contains(&inks.list.len()).then_some(inks)
    }

    /// Nothing if the usual colours are all there is.
    pub fn of_photoshop(data: &[u8]) -> Option<Self> {
        const INKS_ALONE: usize = 7;
        const DUOTONE: usize = 8;
        let number = |from: usize, length: usize| labels::number(data, from, length);
        let (channels, kind) = (number(12, 2)?, number(24, 2)?);
        let hue = match kind {
            DUOTONE => return Self::of_duotone(data.get(30..30_usize.checked_add(number(26, 4)?)?)?),
            INKS_ALONE => None,
            1 => Some(Hue::Grey),
            3 => Some(Hue::Lights),
            4 => Some(Hue::Inks),
            9 => Some(Hue::Lab),
            _ => return None,
        };
        Self::of_channels(labels::photoshop_notes(data)?, hue, channels)
    }

    /// Those of a TIFF that says that its inks are not the usual ones.
    pub fn of_tiff(order: &Order, data: &[u8], count: usize) -> Option<Self> {
        const NAMES: usize = 333;
        /// The same as in a file of Photoshop, which writes them here too.
        const NOTES: usize = 34377;
        let bytes = |name| labels::tiff_values(order, data, name).unwrap_or_default().into_iter().map(|byte| byte as u8);
        let notes: Vec<u8> = bytes(NOTES).collect();
        let told = Self::of_channels(&notes, None, count).filter(Self::has_own);
        told.or_else(|| {
            let names: Vec<u8> = bytes(NAMES).collect();
            let mut names = names.split(|&letter| letter == 0).map(readable);
            Self::of((0..count).map(|at| by_name(names.next().unwrap_or_default(), at)).collect())
        })
    }

    /// The colours come first, and what the notes tell of the channels holds for the last ones.
    fn of_channels(notes: &[u8], hue: Option<Hue>, channels: usize) -> Option<Self> {
        const SPOT: u8 = 2;
        let first = hue.map_or(0, Hue::numbers);
        let told = told_channels(notes);
        let start = channels.checked_sub(told.len())?.max(first);
        let is_ink = |told: &Told| told.kind == SPOT;
        if told.is_empty() || !told.iter().any(is_ink) {
            return match hue {
                Some(_) => None,
                // Lightness and two more, of which only the first shows a picture.
                None if !told.is_empty() => Self::of(vec![Ink::new("Black".into(), Look::Below(Hue::Grey, 0), 0)]),
                None => Self::of((0..channels).map(|at| by_name(String::new(), at)).collect()),
            };
        }
        let below = hue.into_iter().flat_map(|hue| {
            (0..hue.numbers()).map(move |at| {
                let name = if hue == Hue::Inks { USUAL[at] } else { "Black" };
                Ink::new(name.into(), Look::Below(hue, at), at)
            })
        });
        let spots = told.iter().enumerate().filter(|(_, told)| is_ink(told)).filter_map(|(at, told)| {
            let mut ink = Ink::read(told.name.clone(), &mut Cursor::new(told.colour), start + at)?;
            ink.solid = told.solid;
            // Beside the usual four another black is one of its own.
            if hue.is_some() {
                ink.stand_alone();
            }
            Some(ink)
        });
        Self::of(below.chain(spots).filter(|ink| ink.channel < channels).collect())
    }

    /// Up to four inks with a curve each, how much the dots grow, and what the inks look like together where someone said so.
    fn of_duotone(data: &[u8]) -> Option<Self> {
        const POINTS: [f32; 13] = [0.0, 0.05, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 0.95, 1.0];
        // Where the colours, the names, the curves and the rest begin.
        let (colours, names, curves, others) = (4, 44, 300, 412);
        const TOGETHER: [usize; 11] = [0b11, 0b101, 0b1001, 0b110, 0b1010, 0b1100, 0b111, 0b1011, 0b1101, 0b1110, 0b1111];
        let from = |at: usize| data.get(at..).map(Cursor::new);
        let mut head = from(0)?;
        let (version, count) = (head.short()?, usize::try_from(head.short()?).ok()?);
        if version != 1 || !(1..=4).contains(&count) {
            return None;
        }
        let mut list = Vec::new();
        for at in 0..count {
            let name = readable(from(names + at * 64)?.short_name(1)?);
            let name = if name.is_empty() { format!("Ink {}", at + 1) } else { name };
            let mut points = Vec::new();
            let mut curve = from(curves + at * 28)?;
            for place in POINTS {
                match curve.short()? {
                    -1 => (),
                    share @ 0..=1000 => points.push((place, f32::from(share) / 1000.0)),
                    _ => return None,
                }
            }
            let curve = Some(smooth(&points)?);
            list.push(Ink { curve, ..Ink::read(name, &mut from(colours + at * 10)?, 0)? });
        }
        let mut inks = Self::of(list)?;
        let mut rest = from(others)?;
        inks.growth = f32::from(rest.short()?.clamp(0, 40)) / 100.0;
        for places in TOGETHER {
            let colour = colour::of_space(&mut rest.clone());
            rest.take(10)?;
            if let Some(colour) = colour.filter(|_| places < 1 << count) {
                inks.together.push((places, colour.map(profile::light)));
            }
        }
        if !inks.together.is_empty() {
            inks.list.iter_mut().for_each(Ink::stand_alone);
        }
        Some(inks)
    }

    /// Whether each ink follows the one number of the picture.
    pub fn is_duotone(&self) -> bool {
        self.list.iter().all(|ink| ink.curve.is_some())
    }

    /// The shares of all inks of a duotone for every grey, from black to white.
    pub fn shares_of_greys(&self) -> Vec<f32> {
        let share = |ink: &Ink, grey: u8| ink.curve.as_ref().map_or(0.0, |curve| along(curve, 1.0 - f32::from(grey) / 255.0));
        (0..=u8::MAX).flat_map(|grey| self.list.iter().map(move |ink| share(ink, grey))).collect()
    }

    /// The colours that lie below the inks of its own, and which of all inks gives each of their numbers.
    pub fn below(&self) -> Option<(Hue, Vec<Option<usize>>)> {
        let hue = self.list.iter().find_map(|ink| if let Look::Below(hue, _) = ink.look { Some(hue) } else { None })?;
        let place = |number| self.list.iter().position(|ink| ink.look == Look::Below(hue, number));
        Some((hue, (0..hue.numbers()).map(place).collect()))
    }

    pub fn count_below(&self) -> usize {
        self.list.iter().filter(|ink| ink.is_below()).count()
    }

    pub fn own_names(&self) -> impl Iterator<Item = &str> {
        self.list.iter().filter(|ink| !ink.is_below()).map(|ink| ink.name.as_str())
    }

    pub fn has_own(&self) -> bool {
        self.list.iter().any(|ink| !ink.is_below())
    }

    /// Whether a PDF can hold them as they are: beside red, green and blue there is no place for an ink.
    pub fn are_all_inks(&self) -> bool {
        self.below().is_none_or(|(hue, _)| matches!(hue, Hue::Inks | Hue::Grey))
    }

    /// The light that comes back from below through all inks of its own.
    pub fn over(&self, below: [f32; 3], shares: &[f32]) -> [f32; 3] {
        if !self.together.is_empty() {
            return self.beside_each_other(shares);
        }
        let mut light = below;
        for (ink, share) in self.list.iter().zip(shares) {
            let Look::Own(own) = ink.look else { continue };
            let share = self.grown(*share);
            for (light, own) in light.iter_mut().zip(own.unwrap_or_default()) {
                *light = *light * (1.0 - share) + share * own * (ink.solid + (1.0 - ink.solid) * *light);
            }
        }
        light
    }

    /// The part of the paper that the dots of an ink cover.
    fn grown(&self, share: f32) -> f32 {
        (share + 4.0 * self.growth * share * (1.0 - share)).clamp(0.0, 1.0)
    }

    /// Paper with dots of each ink, and dots where several of them meet.
    fn beside_each_other(&self, shares: &[f32]) -> [f32; 3] {
        let own = |ink: &Ink| if let Look::Own(Some(own)) = ink.look { own } else { [0.0; 3] };
        let mut light = [0.0; 3];
        for places in 0..1_usize << self.list.len() {
            let is_there = |at: usize| places >> at & 1 == 1;
            let shares = shares.iter().map(|share| self.grown(*share)).enumerate();
            let part: f32 = shares.map(|(at, share)| if is_there(at) { share } else { 1.0 - share }).product();
            let told = self.together.iter().find(|(other, _)| *other == places).map(|(_, colour)| *colour);
            let colour = told.unwrap_or_else(|| {
                let met = self.list.iter().enumerate().filter(|(at, _)| is_there(*at));
                met.fold([1.0; 3], |light, (_, ink)| std::array::from_fn(|i| light[i] * own(ink)[i]))
            });
            light.iter_mut().zip(colour).for_each(|(light, colour)| *light += part * colour);
        }
        light
    }

    /// Those that the file names without their colour.
    pub fn unknown(&self) -> impl Iterator<Item = &str> {
        self.list.iter().filter(|ink| ink.look == Look::Own(None)).map(|ink| ink.name.as_str())
    }

    /// Finds the colours that the file does not tell in the small picture that Photoshop keeps for lists of files.
    /// `shares` tells how much of each ink lies at a place of it, from 0 to 1.
    pub fn learn(&mut self, data: &[u8], shares: impl Fn(f32, f32) -> Vec<f32>) {
        const ROUNDS: usize = 30;
        const SMALL: usize = 1036;
        const HEAD: usize = 28;
        if self.unknown().next().is_none() {
            return;
        }
        let small = labels::photoshop_piece(data, SMALL).and_then(|piece| jpeg::decode(piece.get(HEAD..)?, None).ok());
        let Some(small) = small.filter(|small| small.pixels.len() == small.width * small.height * 3) else { return };
        let places = (0..small.width * small.height).map(|at| {
            let place = |at: usize, all: usize| (at as f32 + 0.5) / all as f32;
            shares(place(at % small.width, small.width), place(at / small.width, small.height))
        });
        let seen = small.pixels.as_chunks::<3>().0.iter().map(|dot| dot.map(|byte| profile::light(f32::from(byte) / 255.0)));
        let places: Vec<(Vec<f32>, [f32; 3])> = places.zip(seen).collect();
        let below: Vec<_> = places.iter().map(|(shares, _)| self.about_below(shares)).collect();
        let unknown: Vec<usize> = (0..self.list.len()).filter(|&at| self.list[at].look == Look::Own(None)).collect();
        unknown.iter().for_each(|&at| self.list[at].look = Look::Own(Some([0.5; 3])));
        for _ in 0..ROUNDS {
            for &at in &unknown {
                let (mut sums, mut weights) = ([0.0_f32; 3], [0.0_f32; 3]);
                for ((shares, seen), below) in places.iter().zip(&below) {
                    let share = self.grown(shares[at]);
                    let mut others = shares.clone();
                    others[at] = 0.0;
                    let others = self.over(*below, &others);
                    for i in 0..3 {
                        let weight = others[i] * share;
                        sums[i] += weight * (seen[i] - others[i] * (1.0 - share));
                        weights[i] += weight * weight;
                    }
                }
                let own = std::array::from_fn(|i| if weights[i] > 0.0 { (sums[i] / weights[i]).clamp(0.0, 1.0) } else { 0.0 });
                self.list[at].look = Look::Own(Some(own));
                self.list[at].press = Ink::new(String::new(), Look::Own(Some(own)), 0).press;
            }
        }
    }

    /// What lies below on coated paper, near enough to tell the other inks from it.
    fn about_below(&self, shares: &[f32]) -> [f32; 3] {
        let Some((hue, places)) = self.below() else { return [1.0; 3] };
        let numbers: Vec<f32> = places.iter().map(|place| place.map_or(0.0, |at| shares[at])).collect();
        let shown = match (hue, &numbers[..]) {
            (Hue::Inks, inks) => Profile::coated().seen(inks),
            (Hue::Grey, [dark, ..]) => [1.0 - dark; 3],
            (_, [r, g, b, ..]) => [r, g, b].map(|dark| 1.0 - dark),
            _ => [1.0; 3],
        };
        shown.map(profile::light)
    }

    pub fn mixture(&self) -> Mixture {
        let is_for_print = self.below().is_some();
        let count = self.list.len();
        let number = |number: f32| ((f64::from(number) * 1e4).round() / 1e4 + 0.0).to_string();
        let mut steps = String::from("{");
        for part in 0..if is_for_print { 4 } else { 3 } {
            // What is left of the paper, or of the light.
            steps += "1 ";
            for (at, ink) in self.list.iter().enumerate() {
                let own = if let Look::Own(Some(own)) = ink.look { own } else { [0.0; 3] };
                let own = if is_for_print { 1.0 - ink.press[part] } else { own[part] };
                if own >= 1.0 && ink.solid == 0.0 {
                    continue;
                }
                steps += &format!("{} index ", part + count - at);
                if !is_for_print && self.growth > 0.0 {
                    let growth = 4.0 * self.growth;
                    steps += &format!("dup {} mul {} exch sub mul ", number(growth), number(1.0 + growth));
                }
                if ink.solid > 0.0 {
                    steps += &format!("dup {} mul 3 1 roll ", number(own * ink.solid));
                }
                steps += &format!("{} mul 1 exch sub mul ", number(1.0 - own * (1.0 - ink.solid)));
                steps += if ink.solid > 0.0 { "add " } else { "" };
            }
            steps += if is_for_print { "1 exch sub " } else { "0.4545 exp " };
        }
        let made = if is_for_print { 4 } else { 3 };
        steps += &format!("{} {made} roll{}}}", count + made, " pop".repeat(count));
        Mixture { names: self.list.iter().map(|ink| ink.name.clone()).collect(), steps, is_for_print }
    }
}

impl Ink {
    /// Mixed with the others as an ink of its own, whatever it is.
    fn stand_alone(&mut self) {
        if let Look::Below(Hue::Inks, _) = self.look {
            self.look = Look::Own(Some(Profile::coated().seen(&self.press).map(profile::light)));
        }
    }
}

/// What Photoshop notes of a channel beside the colours.
struct Told<'a> {
    name: String,
    colour: &'a [u8],
    solid: f32,
    kind: u8,
}

fn told_channels(notes: &[u8]) -> Vec<Told<'_>> {
    const OLD: usize = 1007;
    const NEW: usize = 1077;
    const NAMES: usize = 1006;
    const WIDE_NAMES: usize = 1045;
    let piece = |name| labels::piece_of(notes, name);
    let entries: Vec<&[u8]> = match (piece(NEW).and_then(|body| body.get(4..)), piece(OLD)) {
        (Some(new), _) => new.chunks_exact(13).collect(),
        (None, Some(old)) => old.chunks_exact(14).collect(),
        _ => Vec::new(),
    };
    let mut wide = piece(WIDE_NAMES).map(Cursor::new);
    let mut short = piece(NAMES).map(Cursor::new);
    let told = entries.into_iter().enumerate().map(|(at, entry)| {
        let short = short.as_mut().and_then(|names| names.short_name(1)).map(readable);
        let wide = wide.as_mut().and_then(Cursor::text);
        let name = wide.or(short).filter(|name| !name.is_empty()).unwrap_or_else(|| format!("Ink {}", at + 1));
        let solid = f32::from(u16::from_be_bytes([entry[10], entry[11]]).min(100)) / 100.0;
        Told { name, colour: &entry[..10], solid, kind: entry[12] }
    });
    told.collect()
}

/// An ink of which only the name or the place is known.
fn by_name(name: String, at: usize) -> Ink {
    let is_named = !name.is_empty();
    let usual = USUAL.iter().position(|usual| usual.eq_ignore_ascii_case(name.trim())).or_else(|| (!is_named).then_some(at));
    match usual.filter(|&usual| usual < USUAL.len()) {
        Some(usual) => Ink::new(USUAL[usual].into(), Look::Below(Hue::Inks, usual), at),
        None => Ink::new(if is_named { name } else { format!("Ink {}", at + 1) }, Look::Own(None), at),
    }
}

/// Letters of a byte each; whatever is no plain letter depends on the computer that wrote it.
fn readable(bytes: &[u8]) -> String {
    let letters = bytes.iter().take_while(|byte| **byte != 0);
    letters
        .map(|&byte| if byte.is_ascii_graphic() || byte == b' ' { char::from(byte) } else { '_' })
        .collect::<String>()
        .trim()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn short(numbers: &[i16]) -> Vec<u8> {
        numbers.iter().flat_map(|number| number.to_be_bytes()).collect()
    }

    /// Black in a straight line, and an orange that is never more than half.
    fn duotone(names: [&str; 2], orange: &[i16]) -> Vec<u8> {
        let mut data = short(&[1, 2]);
        data.extend(short(&[2, -1, -1, -1, 0]));
        data.extend(short(orange));
        data.resize(44, 0);
        for name in names {
            let from = data.len();
            data.push(name.len() as u8);
            data.extend(name.as_bytes());
            data.resize(from + 64, 0);
        }
        data.resize(300, 0);
        for most in [1000, 500] {
            data.extend(short(&[0, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, most, 0]));
        }
        data.resize(412, 0);
        data.extend(short(&[20]));
        data.extend(short(&[-1, 0, 0, 0, 0]).repeat(11));
        data
    }

    #[test]
    fn a_duotone_is_read() {
        let inks = Inks::of_duotone(&duotone(["Black", "PANTONE 151 C"], &[0, -1, 0x7FFF, 0, 0])).unwrap();
        assert!(inks.is_duotone() && inks.has_own() && inks.unknown().next().is_none());
        let shares = inks.shares_of_greys();
        assert_eq!((shares.len(), shares[0], shares[1], shares[510]), (512, 1.0, 0.5, 0.0));
        assert_eq!(inks.below(), Some((Hue::Inks, vec![None, None, None, Some(0)])));
        let light = inks.over([1.0; 3], &[0.0, 1.0]);
        assert!(light[0] > 0.99 && (0.1..0.3).contains(&light[1]) && light[2] < 0.01, "{light:?}");
        assert_eq!(inks.mixture().names, ["Black", "PANTONE 151 C"]);
        // Orange is a number of a book here, and nothing else.
        let unknown = Inks::of_duotone(&duotone(["Black", "PANTONE 151 C"], &[3, 0, 0, 0, 0])).unwrap();
        assert_eq!(unknown.unknown().collect::<Vec<_>>(), ["PANTONE 151 C"]);
        assert!(Inks::of_duotone(&[0; 552]).is_none());
    }

    #[test]
    fn cut_notes_break_nothing() {
        let whole = duotone(["Black", "Own"], &[0, -1, 0, 0, 0]);
        for length in 0..whole.len() {
            Inks::of_duotone(&whole[..length]);
        }
        let notes = [&b"8BIM\x04\x35\0\0\0\0\0\x11\0\0\0\x01"[..], &[0; 10], &[0, 50, 2]].concat();
        assert!(
            Inks::of_channels(&notes, Some(Hue::Inks), 5).is_some_and(|inks| inks.list.len() == 5 && inks.list[4].solid == 0.5)
        );
        for length in 0..notes.len() {
            Inks::of_channels(&notes[..length], None, 5);
        }
    }

    #[test]
    fn channels_without_notes_are_the_usual_inks() {
        let inks = Inks::of_channels(&[], None, 3).unwrap();
        assert_eq!(inks.below(), Some((Hue::Inks, vec![Some(0), Some(1), Some(2), None])));
        assert!(!inks.has_own() && Inks::of_channels(&[], Some(Hue::Lights), 4).is_none());
    }
}
