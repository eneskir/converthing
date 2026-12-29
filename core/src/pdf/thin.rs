//! Makes a PDF lighter: first its pictures are packed better without a loss, then they get fewer dots and a plainer quality.
//! Everything else stays as it is.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Write};
use std::ops::ControlFlow;
use std::rc::Rc;
use std::thread;

use flate2::read::ZlibDecoder;

use crate::error::{Error, Result};
use crate::hands::beside;
use crate::lines::{InPdf, Lines};
use crate::media::dots::Dots;
use crate::media::jpeg;
use crate::pdf::book::{Book, Source, Wanted};
use crate::pdf::color::Space;
use crate::pdf::file::File;
use crate::pdf::image::{self, Meaning, Plain};
use crate::pdf::object::{Dict, Object, Stream};
use crate::pdf::write::deflated;

/// Pictures below this say little about the size of the file.
const SMALL: u64 = 1 << 12;
/// As many pictures are made at a time, while they have no more dots than this together.
const HANDS: usize = 4;
const MOST_DOTS: u64 = 1 << 26;
/// So many pictures tell how the others will turn out, at so many strengths.
const SAMPLE: usize = 8;
const STEPS: usize = 8;

/// What takes the place of a stream in the new file.
pub struct Instead {
    pub dict: Dict,
    pub data: Vec<u8>,
    /// Says where the picture is clear, if that is new.
    pub mask: Option<Box<Instead>>,
}

/// How far the pictures are taken down: from 0, for a file with much room, to 1, where text can just be read.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Strength {
    quality: f64,
    dots: f64,
}

impl Strength {
    fn both(share: f64) -> Self {
        Self { quality: share, dots: share }
    }

    /// So far up nobody sees anything, not even in print.
    const UNSEEN: f64 = 0.25;

    /// Dots for each inch on the page, at most. `page` says how many times larger than a sheet of paper it is.
    fn dots(self, page: f64) -> f64 {
        let (from, to, part) = Self::between(self.dots, [600.0, 300.0, 60.0 / page]);
        // The quality goes first.
        from * (to / from).powf(part.powf(1.3))
    }

    fn quality(self) -> u8 {
        let (from, to, part) = Self::between(self.quality, [98.0, 80.0, 25.0]);
        (from + (to - from) * part).round() as u8
    }

    fn between(share: f64, [first, unseen, last]: [f64; 3]) -> (f64, f64, f64) {
        if share < Self::UNSEEN {
            (first, unseen, share / Self::UNSEEN)
        } else {
            (unseen, last, (share - Self::UNSEEN) / (1.0 - Self::UNSEEN))
        }
    }
}

struct Found {
    number: u32,
    stream: Rc<Stream>,
    about: About,
}

#[derive(Clone, Copy)]
struct About {
    /// What it takes when nothing is lost.
    bytes: u64,
    /// Whether it can be packed anew as it is. What was packed with a loss would only grow.
    is_exact: bool,
    /// Whether its colours can be told by their numbers in a table.
    takes_table: bool,
    /// Dots for each inch where it is drawn largest.
    dots: f64,
    /// How many times larger than a sheet of paper its page is.
    page: f64,
    /// Dots in all.
    size: u64,
    /// Says how much of another picture shows, and must not get blurred edges.
    is_mask: bool,
    /// Tells by its own dots where it is clear, so that it gets a mask when they change.
    needs_mask: bool,
}

/// Writes the PDF again so that it has at most `limit` bytes; says what that took.
pub fn thin(source: &Source, limit: u64, out: &mut dyn Write, progress: &dyn Fn(f32) -> ControlFlow<()>) -> Result<Vec<String>> {
    const TRIES: usize = 8;
    const FILLS: usize = 5;
    const CLOSE: f64 = 0.94;
    /// Between shares nearer to each other than this there is nothing to find.
    const NEAR: f64 = 0.01;
    if source.is_signed() {
        return Err(Error::Signed);
    }
    let go_on = |part: f32| if progress(part).is_break() { Err(Error::Stopped) } else { Ok(()) };
    go_on(0.0)?;
    let nothing = HashMap::new();
    if weigh(source, &nothing, false, &|| go_on(0.0))? <= limit {
        return write(source, &nothing, false, out);
    }
    let (uses, is_all) = uses(source, &|part| go_on(part * 0.05))?;
    source.undrawn.get_or_init(|| if is_all { undrawn(source, &uses) } else { HashSet::new() });
    let mut lightest = weigh(source, &nothing, true, &|| go_on(0.05))?;
    if lightest <= limit {
        return write(source, &nothing, true, out);
    }

    let mut pictures = pictures(source, uses, limit);
    let kept = Kept::default();
    let mut exact = exactly(source, &pictures, &kept, &|part| go_on(0.05 + part * 0.05))?;
    let others = tighter(&source.file, &pictures);
    exact.extend(others);
    for found in &mut pictures {
        if let Some(packed) = exact.get(&found.number) {
            found.about.bytes = packed.data.len() as u64;
        }
    }
    if !exact.is_empty() {
        lightest = weigh(source, &exact, true, &|| go_on(0.1))?;
        if lightest <= limit {
            return write(source, &exact, true, out);
        }
    }
    let of_all: u64 = pictures.iter().map(|found| found.about.bytes).sum();
    let rest = lightest.saturating_sub(of_all);
    go_on(0.1)?;
    let mut sample: Vec<&Found> = pictures.iter().collect();
    sample.sort_by_key(|found| found.about.bytes);
    // The largest of each of as many equal parts.
    let part = sample.len().div_ceil(SAMPLE).max(1);
    let sample: Vec<&Found> = sample.rchunks(part).filter_map(|part| part.last().copied()).collect();
    let of_sample = sample.iter().map(|found| found.about.bytes).sum::<u64>().max(1);
    let mut curve = [0.0; STEPS + 1];
    let sizes = |found: &About, picture: &Packing| {
        let at = |step: usize| picture.lighter(found, Strength::both(step as f64 / STEPS as f64));
        std::array::from_fn(|step| at(step).map_or(found.bytes, |packed| packed.bytes()))
    };
    for (_, of_one) in each(source, &sample, &kept, &sizes, &|part| go_on(0.1 + part * 0.2))? {
        let of_one: [u64; STEPS + 1] = of_one;
        curve.iter_mut().zip(of_one).for_each(|(sum, bytes)| *sum += bytes as f64);
    }
    let curve = curve.map(|bytes| rest as f64 + bytes * of_all as f64 / of_sample as f64);

    let all: Vec<_> = pictures.iter().collect();
    let mut best: Option<(u64, HashMap<u32, Rc<Instead>>, f64)> = None;
    let goal = limit as f64 * (1.0 + CLOSE) / 2.0;
    // What came out at some shares, against what the curve says there.
    let mut told: Vec<(f64, f64)> = Vec::new();
    let mut least = u64::MAX;
    let (mut low, mut high) = (0.0, 1.0);
    for round in 0..TRIES {
        let begun = 0.3 + 0.6 * round as f32 / TRIES as f32;
        go_on(begun)?;
        let guess = mildest(&|share| on(&curve, share) * between(&told, share), goal, (low, high));
        // Sizes jump where a picture begins to have fewer dots, and no guess knows that. So each round has to come further.
        let share = match (&best, round) {
            (_, 0) => guess,
            (None, _) => guess.max(low + NEAR * f64::from(1 << round)).min(1.0),
            (Some(_), _) => guess.clamp(low + (high - low) / 5.0, high - (high - low) / 5.0),
        };
        let made = made(source, &all, (&exact, &kept), Strength::both(share), &|part| go_on(begun + part * 0.6 / TRIES as f32))?;
        let bytes = weigh(source, &made, true, &|| go_on(begun + 0.6 / TRIES as f32))?;
        least = least.min(bytes);
        let is_better = bytes <= limit && best.as_ref().is_none_or(|(most, ..)| bytes > *most);
        if is_better {
            best = Some((bytes, made, share));
        }
        let is_close = bytes <= limit && bytes as f64 >= limit as f64 * CLOSE;
        if is_close || (bytes <= limit && share <= 0.0) || (bytes > limit && share >= 1.0) {
            break;
        }
        // The sample said something else than the whole.
        if bytes > limit {
            low = share
        } else {
            high = share
        }
        if best.is_some() && high - low < NEAR {
            break;
        }
        told.push((share, bytes as f64 / on(&curve, share)));
        told.sort_by(|(one, _), (other, _)| one.total_cmp(other));
    }
    let (mut most, mut made, share) = best.ok_or(Error::TooSmall(least))?;
    // Where the pictures begin to have fewer dots there is a gap that no share fills, but a finer quality does.
    let (mut fine, mut coarse) = (0.0, share);
    for round in 0..FILLS {
        if most as f64 >= limit as f64 * CLOSE || coarse - fine < NEAR {
            break;
        }
        let begun = 0.9 + 0.1 * round as f32 / FILLS as f32;
        // Not far at first, as the finest qualities take the most bytes.
        let quality = if fine == 0.0 { coarse * 0.7 } else { (fine + coarse) / 2.0 };
        let finer = self::made(source, &all, (&exact, &kept), Strength { quality, dots: share }, &|part| {
            go_on(begun + part * 0.1 / FILLS as f32)
        })?;
        let bytes = weigh(source, &finer, true, &|| go_on(begun + 0.1 / FILLS as f32))?;
        if bytes > limit {
            fine = quality;
            continue;
        }
        coarse = quality;
        if bytes > most {
            (most, made) = (bytes, finer);
        }
    }
    let mut losses = write(source, &made, true, out)?;
    let coarser = pictures.iter().filter_map(|found| {
        let width = |dict: &Dict| source.file.entry(dict, "Width").number();
        let share = width(&made.get(&found.number)?.dict)? / width(&found.stream.dict)?;
        (share < 1.0).then_some(found.about.dots * share)
    });
    if let Some(finest) = coarser.max_by(f64::total_cmp) {
        losses.push(format!("its pictures have at most {finest:.0} dots an inch now"));
    }
    if made.iter().any(|(number, packed)| !exact.get(number).is_some_and(|exact| Rc::ptr_eq(exact, packed))) {
        losses.push("its pictures are packed tighter and lose fine detail".into());
    }
    Ok(losses)
}

/// What the curve, which holds the bytes at equal steps, says of a share.
fn on(curve: &[f64], share: f64) -> f64 {
    let at = share * (curve.len() - 1) as f64;
    let before = (at as usize).min(curve.len() - 2);
    curve[before] + (curve[before + 1] - curve[before]) * (at - before as f64)
}

/// The value for a share by those of its neighbours; one if there is none.
fn between(told: &[(f64, f64)], share: f64) -> f64 {
    let after = told.partition_point(|(other, _)| *other < share);
    match (after.checked_sub(1).map(|before| told[before]), told.get(after)) {
        (Some((low, one)), Some((high, other))) => one + (other - one) * (share - low) / (high - low),
        (Some((_, only)), None) | (None, Some(&(_, only))) => only,
        (None, None) => 1.0,
    }
}

/// The mildest share between the two that reaches the goal by the guess, or the strongest.
fn mildest(guess: &dyn Fn(f64) -> f64, goal: f64, (mut low, mut high): (f64, f64)) -> f64 {
    const HALVINGS: usize = 12;
    if guess(low) <= goal {
        return low;
    }
    if guess(high) > goal {
        return high;
    }
    for _ in 0..HALVINGS {
        let middle = (low + high) / 2.0;
        if guess(middle) <= goal { high = middle } else { low = middle }
    }
    high
}

fn write(source: &Source, instead: &HashMap<u32, Rc<Instead>>, is_light: bool, out: impl Write) -> Result<Vec<String>> {
    fill(Book::new(out, source.count())?, source, instead, is_light)
}

fn fill<W: Write>(
    mut book: Book<W>,
    source: &Source,
    instead: &HashMap<u32, Rc<Instead>>,
    is_light: bool,
) -> Result<Vec<String>> {
    let wanted: Vec<_> = (0..source.count()).map(|page| Wanted { at: page, page, turns: 0, straighten: false }).collect();
    let losses = book.take_changed(source, &wanted, instead, is_light)?;
    book.finish()?;
    Ok(losses)
}

fn weigh(source: &Source, instead: &HashMap<u32, Rc<Instead>>, is_light: bool, go_on: &dyn Fn() -> Result<()>) -> Result<u64> {
    /// Bytes between two looks at whether to go on.
    const STEP: u64 = 1 << 20;
    struct Scale<'a>(u64, &'a dyn Fn() -> Result<()>);
    impl Write for &mut Scale<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let before = self.0;
            self.0 += bytes.len() as u64;
            if before / STEP != self.0 / STEP {
                (self.1)().map_err(io::Error::other)?;
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut scale = Scale(0, go_on);
    let written =
        Book::hasty(&mut scale, source.count()).map_err(Error::from).and_then(|book| fill(book, source, instead, is_light));
    go_on()?;
    written?;
    /// The index at the end tells other places then, and may take a few bytes more.
    const INDEX: u64 = 64;
    Ok(scale.0 + INDEX)
}

/// Where a picture is drawn finest.
#[derive(Clone, Copy)]
struct Use {
    dots: f64,
    page: f64,
}

impl Use {
    fn with(self, other: Self) -> Self {
        Self { dots: self.dots.min(other.dots), page: self.page.min(other.page) }
    }
}

fn add(uses: &mut HashMap<usize, Use>, place: usize, own: Use) {
    uses.entry(place).and_modify(|known| *known = known.with(own)).or_insert(own);
}

/// The pictures that the pages draw, by their places in the file, and whether all pages could be read.
fn uses(source: &Source, go_on: &dyn Fn(f32) -> Result<()>) -> Result<(HashMap<usize, Use>, bool)> {
    /// The longer side of A4 and of A3. Phones make pages of a point for each dot, which nobody prints at that size.
    const PAPER: (f64, f64) = (842.0, 1191.0);
    let (mut uses, mut is_all) = (HashMap::new(), true);
    for (index, page) in source.pages.iter().enumerate() {
        go_on(index as f32 / source.pages.len() as f32)?;
        let Ok((dots, longest)) = crate::pdf::dots_of_pictures(&source.file, &page.dict) else {
            is_all = false;
            continue;
        };
        let page = if longest > PAPER.1 + 1.0 { longest / PAPER.0 } else { 1.0 };
        dots.into_iter().for_each(|(place, dots)| add(&mut uses, place, Use { dots, page }));
    }
    Ok((uses, is_all))
}

/// Pictures that pages list and none of them draws, as in files that were cut out of larger ones.
fn undrawn(source: &Source, uses: &HashMap<usize, Use>) -> HashSet<u32> {
    let file = &source.file;
    let is = |dict: &Dict, key: &str, names: &[&str]| file.entry(dict, key).name().is_some_and(|name| names.contains(&name));
    let list_of = |holder: &Dict| file.dict(file.dict(holder.get("Resources")).get("XObject"));
    let (mut lists, mut found) = (HashMap::new(), HashSet::new());
    for page in &source.pages {
        let list = list_of(&page.dict);
        for value in list.values() {
            if let (Object::Reference(number), Object::Stream(stream)) = (value, file.resolve(value))
                && is(&stream.dict, "Subtype", &["Image"])
                && !uses.contains_key(&stream.data.start)
            {
                found.insert(*number);
            }
        }
        lists.insert(Rc::as_ptr(&list), list);
    }
    // What anything else names may show in ways that nobody can follow here, such as a button that is pressed.
    for number in file.numbers_of_objects() {
        if found.is_empty() {
            break;
        }
        let mut waiting = vec![file.resolve(&Object::Reference(number))];
        while let Some(object) = waiting.pop() {
            if let Object::Reference(number) = object {
                found.remove(&number);
            } else if let Object::Array(items) = &object {
                waiting.extend(items.iter().cloned());
            }
            let Some(dict) = object.dict().filter(|dict| !lists.contains_key(&Rc::as_ptr(dict))) else { continue };
            waiting.extend(dict.values().cloned());
            let has_content = is(dict, "Subtype", &["Form", "Type3"]) || dict.contains_key("PatternType");
            if has_content && !dict.contains_key("Resources") {
                // It may draw what the page lists.
                return HashSet::new();
            }
            if !is(dict, "Type", &["Page", "Pages"]) {
                waiting.extend(list_of(dict).values().cloned());
            }
        }
    }
    found
}

/// The pictures on the pages that weigh something, each once, and their masks.
fn pictures(source: &Source, mut uses: HashMap<usize, Use>, limit: u64) -> Vec<Found> {
    let file = &source.file;
    let side = |dict: &Dict, key: &str| file.entry(dict, key).number().unwrap_or(1.0).max(1.0);
    let mut streams = Vec::new();
    // One mask can serve many pictures. Colours that were mixed with a mask dot by dot get one of their own.
    let mut masks = HashSet::new();
    for number in file.numbers_of_objects() {
        let Object::Stream(stream) = file.resolve(&Object::Reference(number)) else { continue };
        if let Some(&own) = uses.get(&stream.data.start)
            && let Object::Stream(mask) = file.entry(&stream.dict, "SMask")
            && !mask.dict.contains_key("Matte")
        {
            masks.insert(mask.data.start);
            let finer = ["Width", "Height"].map(|key| side(&mask.dict, key) / side(&stream.dict, key));
            add(&mut uses, mask.data.start, Use { dots: own.dots * finer[0].min(finer[1]), ..own });
        }
        streams.push((number, stream));
    }

    let bytes = |stream: &Stream| match stream.dict.get("Filter") {
        Some(_) => stream.data.len() as u64,
        None => deflated(file.raw(stream)).len() as u64,
    };
    let mut found = Vec::new();
    for (number, stream) in streams {
        let place = stream.data.start;
        let Some(&Use { dots, page }) = uses.get(&place) else { continue };
        let size = (side(&stream.dict, "Width") * side(&stream.dict, "Height")) as u64;
        let is_mask = masks.contains(&place);
        let is_deep = file.entry(&stream.dict, "BitsPerComponent").number().is_some_and(|bits| bits > 8.0);
        let needs_mask = !is_mask && image::is_clear_by_itself(file, &stream.dict);
        let is_exact = !is_deep && !needs_mask && !has_loss(file, &stream.dict);
        let takes_table = !is_mask && !stream.dict.contains_key("Decode");
        let about = About { bytes: bytes(&stream), is_exact, takes_table, dots, page, size, is_mask, needs_mask };
        found.push(Found { number, about, stream });
    }
    // Some programs cut a picture into very many pieces.
    let of_small: u64 = found.iter().map(|found| found.about.bytes).filter(|bytes| *bytes <= SMALL).sum();
    if of_small < limit / 20 {
        found.retain(|found| found.about.bytes > SMALL);
    }
    found
}

/// Whether what unpacks it gives something else than what was packed.
fn has_loss(file: &File, dict: &Dict) -> bool {
    let is_lossy = |name: &Object| matches!(file.resolve(name).name(), Some("DCTDecode" | "DCT" | "JPXDecode"));
    match file.entry(dict, "Filter") {
        Object::Array(names) => names.iter().any(is_lossy),
        name => is_lossy(&name),
    }
}

/// The pictures that get lighter without a loss.
fn exactly(
    source: &Source,
    pictures: &[Found],
    kept: &Kept,
    go_on: &dyn Fn(f32) -> Result<()>,
) -> Result<HashMap<u32, Rc<Instead>>> {
    let pictures: Vec<_> = pictures.iter().filter(|found| found.about.is_exact).collect();
    let pack = |found: &About, picture: &Packing| {
        let packed = exact(picture.bytes.to_vec(), picture.channels, (picture.width, picture.height), found.takes_table);
        Some(packed).filter(|packed| (packed.data.len() as u64) < found.bytes)
    };
    let mut made = HashMap::new();
    for ((found, meaning), packed) in each(source, &pictures, kept, &pack, go_on)? {
        if let Some(packed) = packed {
            made.insert(found.number, instead(found, meaning, packed).into());
        }
    }
    Ok(made)
}

/// Letters, drawn lines and whatever else is packed as a ZIP is, packed tighter.
fn tighter(file: &File, pictures: &[Found]) -> HashMap<u32, Rc<Instead>> {
    /// So many bytes are tried in all, as they lie in the file.
    const MOST: usize = 24 << 20;
    /// One that holds more than this is left as it is.
    const LARGEST: usize = 32 << 20;
    let pictures: HashSet<u32> = pictures.iter().filter(|found| found.about.is_exact).map(|found| found.number).collect();
    let mut streams = Vec::new();
    let mut bytes = 0;
    for number in file.numbers_of_objects().into_iter().filter(|number| !pictures.contains(number)) {
        let Object::Stream(stream) = file.resolve(&Object::Reference(number)) else { continue };
        let is_plain = match file.entry(&stream.dict, "Filter") {
            Object::Array(names) => names.len() == 1 && file.resolve(&names[0]).name() == Some("FlateDecode"),
            name => name.name() == Some("FlateDecode"),
        };
        if is_plain && bytes + stream.data.len() <= MOST {
            bytes += stream.data.len();
            streams.push((number, stream));
        }
    }
    let raw: Vec<&[u8]> = streams.iter().map(|(_, stream)| file.raw(stream)).collect();
    let packed = beside(raw.len(), |at| {
        let mut plain = Vec::new();
        ZlibDecoder::new(raw[at]).take(LARGEST as u64 + 1).read_to_end(&mut plain).ok()?;
        if plain.len() > LARGEST {
            return None;
        }
        Some(deflated(&plain)).filter(|packed| packed.len() < raw[at].len())
    });
    let instead = |((number, stream), data): ((u32, Rc<Stream>), Option<Vec<u8>>)| {
        let mut dict = (*stream.dict).clone();
        dict.remove("Length");
        Some((number, Rc::new(Instead { dict: dict.into(), data: data?, mask: None })))
    };
    streams.into_iter().zip(packed).filter_map(instead).collect()
}

/// The pictures that get lighter at this strength, and `exact` for the others.
fn made(
    source: &Source,
    pictures: &[&Found],
    (exact, kept): (&HashMap<u32, Rc<Instead>>, &Kept),
    strength: Strength,
    go_on: &dyn Fn(f32) -> Result<()>,
) -> Result<HashMap<u32, Rc<Instead>>> {
    let pack = |found: &About, picture: &Packing| picture.lighter(found, strength);
    let mut made = exact.clone();
    for ((found, meaning), packed) in each(source, pictures, kept, &pack, go_on)? {
        if let Some(packed) = packed {
            made.insert(found.number, instead(found, meaning, packed).into());
        }
    }
    Ok(made)
}

/// Pictures that were unpacked already, as each try needs them again.
#[derive(Default)]
struct Kept {
    pictures: RefCell<HashMap<u32, Rc<Plain>>>,
    bytes: Cell<usize>,
}

impl Kept {
    /// The first ones stay: every try takes them in the same order.
    const MOST: usize = 256 << 20;

    fn plain(&self, file: &File, found: &Found) -> Option<Rc<Plain>> {
        if let Some(known) = self.pictures.borrow().get(&found.number) {
            return Some(known.clone());
        }
        let mut plain = image::plain(file, &found.stream).ok()??;
        if !found.about.is_mask {
            image::fill_clear(file, &found.stream.dict, &mut plain);
        }
        let plain = Rc::new(plain);
        let bytes = self.bytes.get() + plain.bytes.len() + plain.levels.as_ref().map_or(0, Vec::len);
        if bytes <= Self::MOST {
            self.bytes.set(bytes);
            self.pictures.borrow_mut().insert(found.number, plain.clone());
        }
        Some(plain)
    }
}

/// What `work` says of each picture that can be read, and what its numbers mean.
fn each<'a, T: Send>(
    source: &Source,
    pictures: &[&'a Found],
    kept: &Kept,
    work: &(impl Fn(&About, &Packing) -> T + Sync),
    go_on: &dyn Fn(f32) -> Result<()>,
) -> Result<Vec<((&'a Found, Meaning), T)>> {
    let mut all = Vec::new();
    let mut later = pictures;
    while !later.is_empty() {
        go_on(1.0 - later.len() as f32 / pictures.len() as f32)?;
        let mut dots = 0;
        let fitting = later.iter().take(HANDS).take_while(|found| {
            dots += found.about.size;
            dots <= MOST_DOTS
        });
        let some;
        (some, later) = later.split_at(fitting.count().max(1));
        // The file stays with this thread; what takes long is scaling and packing.
        let read: Vec<_> = some.iter().filter_map(|&found| Some((found, kept.plain(&source.file, found)?))).collect();
        let told: Vec<_> = thread::scope(|scope| {
            let hands: Vec<_> = read
                .iter()
                .map(|(found, plain)| {
                    let (about, picture) = (found.about, Packing::of(plain));
                    scope.spawn(move || work(&about, &picture))
                })
                .collect();
            hands.into_iter().map(|hand| hand.join().map_err(|_| Error::Broken)).collect::<Result<_>>()
        })?;
        all.extend(read.into_iter().map(|(found, plain)| (found, plain.meaning.clone())).zip(told));
    }
    Ok(all)
}

fn instead(found: &Found, meaning: Meaning, mut packed: Packed) -> Instead {
    let mut dict = (*found.stream.dict).clone();
    let mask = packed.mask.take().map(|mask| {
        dict.remove("SMask");
        let is_picture = ["Type", "Subtype"].into_iter().zip(["XObject", "Image"]);
        let entries = is_picture.map(|(key, name)| (key.to_owned(), Object::Name(name.into()))).collect();
        let grey = Meaning { space: Object::Name("DeviceGray".into()), is_decoded: true };
        Box::new(told(entries, grey, *mask))
    });
    if found.about.needs_mask {
        dict.remove("SMaskInData");
        dict.remove("Mask");
    }
    Instead { mask, ..told(dict, meaning, packed) }
}

/// The picture with what a file says of it, beside the other entries that it has.
fn told(mut dict: HashMap<String, Object>, meaning: Meaning, Packed { width, height, way, data, .. }: Packed) -> Instead {
    for key in ["DecodeParms", "Length", "Alternates", "DL"] {
        dict.remove(key);
    }
    if meaning.is_decoded {
        dict.remove("Decode");
    }
    let number = |number: usize| Object::Number(number as f64);
    let name = |name: &str| Object::Name(name.into());
    let mut space = meaning.space;
    let (filter, bits) = match way {
        Way::Jpeg => ("DCTDecode", 8),
        Way::Exact { channels, bits, is_jbig2, table } => {
            if !table.is_empty() {
                let last = number(table.len() / channels - 1);
                space = Object::Array([name("Indexed"), space, last, Object::String(table.as_slice().into())].into());
            }
            let values = if table.is_empty() { channels } else { 1 };
            if !is_jbig2 {
                let told = [("Predictor", 15), ("Colors", values), ("BitsPerComponent", bits), ("Columns", width)];
                let told: HashMap<_, _> = told.into_iter().map(|(name, value)| (name.to_owned(), number(value))).collect();
                dict.insert("DecodeParms".into(), Object::Dict(told.into()));
            }
            (if is_jbig2 { "JBIG2Decode" } else { "FlateDecode" }, bits)
        }
    };
    dict.extend([
        ("Width".into(), number(width)),
        ("Height".into(), number(height)),
        ("BitsPerComponent".into(), number(bits)),
        ("Filter".into(), name(filter)),
        ("ColorSpace".into(), space),
    ]);
    Instead { dict: dict.into(), data, mask: None }
}

struct Packed {
    width: usize,
    height: usize,
    way: Way,
    data: Vec<u8>,
    mask: Option<Box<Packed>>,
}

impl Packed {
    fn bytes(&self) -> u64 {
        self.data.len() as u64 + self.mask.as_ref().map_or(0, |mask| mask.bytes())
    }
}

enum Way {
    Jpeg,
    /// Without a loss; `table` holds the colours if they are told by their numbers.
    Exact {
        channels: usize,
        bits: usize,
        is_jbig2: bool,
        table: Vec<u8>,
    },
}

fn exact(bytes: Vec<u8>, channels: usize, (width, height): (usize, usize), takes_table: bool) -> Packed {
    /// So many shades are smaller as numbers.
    const FEW: usize = 16;
    let mut lines = Lines::of_values(width, channels, bytes);
    let mut told = Vec::new();
    let has_colours = channels == 3;
    if channels == 1 {
        lines = lines.black_or_white(width);
    }
    if takes_table && lines.bits > 1 && matches!(channels, 1 | 3) {
        let table = lines.table_of(has_colours, false).filter(|table| has_colours || table.len() <= FEW);
        if let Some(table) = table {
            told = table.iter().flat_map(|colour| &colour[..channels]).copied().collect();
            lines = lines.with_table(width, table, has_colours, false);
        }
    }
    let InPdf { bits, is_jbig2, data } = lines.in_a_pdf(width, height);
    Packed { width, height, way: Way::Exact { channels, bits, is_jbig2, table: told }, data, mask: None }
}

/// What a thread needs of a picture.
struct Packing<'a> {
    width: usize,
    height: usize,
    channels: usize,
    bytes: &'a [u8],
    is_rgb: bool,
    levels: Option<&'a [u8]>,
}

impl<'a> Packing<'a> {
    fn of(plain: &'a Plain) -> Self {
        let Plain { width, height, channels, ref bytes, ref space, ref levels, .. } = *plain;
        Self { width, height, channels, bytes, is_rgb: matches!(**space, Space::Rgb), levels: levels.as_deref() }
    }

    /// Nothing if it would hardly get lighter: each time a picture is packed anew it loses a little. One without a loss so far
    /// has more to lose.
    fn lighter(&self, found: &About, strength: Strength) -> Option<Packed> {
        let worth = if found.is_exact { 0.25 - 0.2 * strength.dots } else { 0.05 };
        self.pack(found, strength).filter(|packed| (packed.bytes() as f64) < found.bytes as f64 * (1.0 - worth))
    }

    fn pack(&self, found: &About, strength: Strength) -> Option<Packed> {
        /// A picture a little finer than asked for only gets blurred by drawing it anew; a plainer quality looks better.
        const NEAR: f64 = 0.75;
        let scale = strength.dots(found.page) / found.dots;
        let smaller = |side: usize| if scale < NEAR { ((side as f64 * scale).round() as usize).max(1) } else { side };
        let (width, height) = (smaller(self.width), smaller(self.height));
        let is_whole = (width, height) == (self.width, self.height);
        let scaled = |bytes: &'a [u8], channels: usize| match is_whole {
            true => Cow::Borrowed(bytes),
            false => shrunk(bytes, channels, (self.width, self.height), (width, height)).into(),
        };
        let mask = self.levels.map(|levels| exact(scaled(levels, 1).into_owned(), 1, (width, height), false).into());
        let bytes = scaled(self.bytes, self.channels);
        // A JPEG holds no other numbers of colours.
        if found.is_mask || !matches!(self.channels, 1 | 3 | 4) {
            return Some(Packed { mask, ..exact(bytes.into_owned(), self.channels, (width, height), false) });
        }
        let bytes = &bytes;
        let dots = Dots { width, height, depth: self.channels, bytes };
        let write = if self.is_rgb || self.channels == 1 { jpeg::write } else { jpeg::write_each };
        Some(Packed { width, height, way: Way::Jpeg, data: write(dots, strength.quality().into())?, mask })
    }
}

/// A smaller picture, in which each dot is the mean of what lay under it.
fn shrunk(bytes: &[u8], channels: usize, from: (usize, usize), to: (usize, usize)) -> Vec<u8> {
    /// For each new dot the old ones under it, with how much of each.
    fn shares(from: usize, to: usize) -> Vec<(usize, Vec<f32>)> {
        let step = from as f64 / to as f64;
        (0..to)
            .map(|at| {
                let (begin, end) = (at as f64 * step, ((at + 1) as f64 * step).min(from as f64));
                let first = begin as usize;
                let last = (end.ceil() as usize).clamp(first + 1, from);
                let under = |old: usize| (end.min((old + 1) as f64) - begin.max(old as f64)).max(0.0) / (end - begin);
                (first, (first..last).map(|old| under(old) as f32).collect())
            })
            .collect()
    }
    let (across, down) = (shares(from.0, to.0), shares(from.1, to.1));
    let line = from.0 * channels;
    let mut out = Vec::with_capacity(to.0 * to.1 * channels);
    let mut sums = vec![0.0_f32; line];
    for (first, parts) in down {
        sums.fill(0.0);
        for (row, part) in bytes[first * line..].chunks_exact(line).zip(&parts) {
            for (sum, byte) in sums.iter_mut().zip(row) {
                *sum += f32::from(*byte) * part;
            }
        }
        for (first, parts) in &across {
            for channel in 0..channels {
                let under = sums[first * channels + channel..].iter().step_by(channels);
                let mean: f32 = under.zip(parts).map(|(sum, part)| sum * part).sum();
                out.push((mean + 0.5) as u8);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_smaller_picture_has_the_mean_of_the_dots() {
        assert_eq!(shrunk(&[0, 100, 200, 100], 1, (4, 1), (2, 1)), [50, 150]);
        assert_eq!(shrunk(&[0, 90, 180], 1, (3, 1), (2, 1)), [30, 150]);
        assert_eq!(shrunk(&[10, 20, 30, 40, 50, 60, 70, 80], 2, (2, 2), (1, 1)), [40, 50]);
        assert_eq!(shrunk(&[255; 7 * 5 * 3], 3, (7, 5), (3, 2)), [255; 3 * 2 * 3]);
    }

    #[test]
    fn the_mildest_share_that_reaches_the_goal_is_taken() {
        let guess = |share| on(&[100.0, 60.0, 20.0], share);
        assert_eq!(mildest(&guess, 100.0, (0.0, 1.0)), 0.0);
        assert_eq!(mildest(&guess, 10.0, (0.0, 1.0)), 1.0);
        assert!((mildest(&guess, 40.0, (0.0, 1.0)) - 0.75).abs() < 1e-3);
        assert_eq!(mildest(&guess, 90.0, (0.5, 1.0)), 0.5);
    }

    #[test]
    fn what_came_out_puts_the_guess_right() {
        assert_eq!(between(&[], 0.3), 1.0);
        let told = [(0.2, 1.0), (0.6, 2.0)];
        assert_eq!([0.0, 0.2, 0.4, 0.6, 0.9].map(|share| between(&told, share)), [1.0, 1.0, 1.5, 2.0, 2.0]);
    }

    #[test]
    fn the_quality_goes_before_the_dots() {
        let at = |share| (Strength::both(share).dots(1.0).round(), Strength::both(share).quality());
        assert_eq!([at(0.0), at(Strength::UNSEEN), at(1.0)], [(600.0, 98), (300.0, 80), (60.0, 25)]);
        let (dots, quality) = at((1.0 + Strength::UNSEEN) / 2.0);
        assert!(dots > 150.0 && quality < 60, "{dots} {quality}");
        assert_eq!([Strength::UNSEEN, 1.0].map(|share| Strength::both(share).dots(3.0).round()), [300.0, 20.0]);
    }
}
