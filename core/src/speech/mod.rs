//! Reads documents out with the voices of Windows. The sound has the chapters of the document. The other way round, what is
//! said in a sound is written down.

mod heard;
mod voice;
mod words;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufWriter, Seek, Write};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;

use crate::document::Loss;
use crate::error::{Error, Result};
use crate::kind::{Family, Kind};
use crate::mail;
use crate::media::{self, Progress};
use crate::place::Part;
use crate::subtitles::tongue;
use crate::writing::{self, Document, Picture, Writing};

pub use heard::{Care, can as can_be_written, write_down};
pub use voice::{Reader, Voice, all as voices};
use voice::{Sound, Teller};
use words::Said;

/// Whether what is written in it can be heard.
pub fn can(from: Kind, to: Kind) -> bool {
    let is_text = from == Kind::Txt || from == Kind::Pdf || writing::can(from, Kind::Txt);
    is_text && !mail::can_be_lists(from) && to.family() == Family::Sound && (to == Kind::Wav || media::can(Kind::Wav, to))
}

/// Writes `input` as somebody reads it out. Without a name the voice is one for the language of the text.
pub fn convert(
    input: &Path,
    (from, to): (Kind, Kind),
    voice: Option<&str>,
    output: &Path,
    progress: Progress,
) -> Result<Vec<Loss>> {
    const READ: f32 = 0.05;
    const SAID: f32 = 0.9;
    let document = Writing::open(input, from, Kind::Txt, &|done| progress(done * READ))?.into_document();
    let name = input.file_stem().unwrap_or_default().to_string_lossy();
    let title = if document.title.trim().is_empty() { &name } else { document.title.trim() };
    let (parts, lost) = words::of(&document, title);
    if parts.is_empty() {
        return Err(Error::Lacks("text"));
    }
    let voice = match voice {
        Some(name) => voice::named(name)?,
        None => voice::of_language(language(&document, &parts).as_deref())?,
    };
    let folder = output.parent().ok_or(Error::Broken)?;
    let wave = Part::of(&folder.join("speech.wav"))?;
    let marks = say(&parts, &voice, &wave.0, &|done| progress(READ + done * (SAID - READ)))?;
    let told = Part::of(&folder.join("speech.txt"))?;
    fs::write(&told.0, labels(&document, title, &marks))?;
    let labelled = Part::of(&folder.join("speech.mka"))?;
    let cover = document.cover.as_ref().and_then(|cover| shown(cover, folder));
    media::label(&wave.0, &told.0, cover.as_ref().map(|cover| cover.0.as_path()), &labelled.0)?;
    media::convert(&labelled.0, Kind::Mka, to, media::Bounds::None, output, &|done| progress(SAID + done * (1.0 - SAID)))?;
    // What a sound loses on its way into another kind is no loss of the text.
    Ok(lost.into_iter().map(|what| Loss { layer: String::new(), what: what.to_owned() }).collect())
}

/// The cover of a book as a file that a sound can carry. A book without one can be heard just as well.
fn shown(cover: &Picture, folder: &Path) -> Option<Part> {
    let ending = if cover.kind == Kind::Png { "png" } else { "jpg" };
    let part = Part::of(&folder.join(format!("cover.{ending}"))).ok()?;
    if matches!(cover.kind, Kind::Png | Kind::Jpeg) {
        fs::write(&part.0, &cover.bytes).ok()?;
        return Some(part);
    }
    let own = Part::of(&folder.join(format!("cover.{}", cover.kind.endings()[0]))).ok()?;
    fs::write(&own.0, &cover.bytes).ok()?;
    media::convert(&own.0, cover.kind, Kind::Jpeg, media::Bounds::None, &part.0, &|_| std::ops::ControlFlow::Continue(()))
        .ok()?;
    Some(part)
}

/// Programs often write their own language into a document, so its words are asked first.
fn language(document: &Document, parts: &[Said]) -> Option<String> {
    const ENOUGH: usize = 20_000;
    let mut text = String::new();
    for part in parts {
        if text.len() > ENOUGH {
            break;
        }
        text += &part.text;
        text.push('\n');
    }
    let own = Some(document.language.trim().to_owned()).filter(|own| !own.is_empty());
    let guessed = if own.is_some() { tongue::guessed(&text) } else { tongue::likely(&text) };
    match (guessed.map(str::to_owned), own) {
        // The document knows which English it is.
        (Some(guessed), Some(own)) if own.to_lowercase().starts_with(&guessed) => Some(own),
        (guessed, own) => guessed.or(own),
    }
}

/// A place in the sound where a chapter begins, in thousandths of a second. The last one is its end.
type Mark = (u64, String);

/// Several voices read at once, each a part, and the parts are put together in their order.
fn say(parts: &[Said], voice: &str, output: &Path, progress: Progress) -> Result<Vec<Mark>> {
    const MOST: usize = 4;
    let hands = thread::available_parallelism().map_or(1, |all| all.get() / 2).clamp(1, MOST).min(parts.len());
    let next = AtomicUsize::new(0);
    let work = |tell: mpsc::Sender<Result<(usize, Sound)>>| {
        let mut teller = Teller::new(voice);
        while let Some((at, part)) = Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|at| Some((at, parts.get(at)?))) {
            let made = teller.say(&part.text).map(|sound| (at, sound));
            let is_over = made.is_err();
            if tell.send(made).is_err() || is_over {
                break;
            }
        }
    };
    let mut wave = Wave::new(output)?;
    let mut marks = Vec::new();
    thread::scope(|scope| {
        let (tell, told) = mpsc::channel();
        for tell in std::iter::repeat_n(tell, hands) {
            scope.spawn(|| work(tell));
        }
        let mut waiting = BTreeMap::new();
        for (at, part) in parts.iter().enumerate() {
            // Leaving drops `told`, and that ends the work.
            if progress(at as f32 / parts.len() as f32).is_break() {
                return Err(Error::Stopped);
            }
            let sound = loop {
                if let Some(sound) = waiting.remove(&at) {
                    break sound;
                }
                let (number, sound) = told.recv().map_err(|_| Error::Broken)??;
                waiting.insert(number, sound);
            };
            if let Some(chapter) = &part.chapter {
                marks.push((wave.length(), chapter.clone()));
            }
            wave.add(&sound, part.rest)?;
        }
        Ok(())
    })?;
    marks.push((wave.length(), String::new()));
    wave.finish()?;
    Ok(marks)
}

/// A sound that grows on the disk.
struct Wave {
    file: BufWriter<File>,
    rate: u32,
    count: u64,
}

impl Wave {
    fn new(output: &Path) -> Result<Self> {
        let mut file = BufWriter::with_capacity(1 << 20, File::create(output)?);
        file.write_all(&[0; 44])?;
        Ok(Self { file, rate: 0, count: 0 })
    }

    fn length(&self) -> u64 {
        self.count * 1000 / u64::from(self.rate.max(1))
    }

    /// The sound without the quiet at its ends, and then so long nothing.
    fn add(&mut self, sound: &Sound, rest: u32) -> Result<()> {
        /// Of all that a number can be, a thousandth.
        const QUIET: u16 = 33;
        if self.rate == 0 {
            self.rate = sound.rate;
        }
        if self.rate != sound.rate {
            return Err(Error::Broken);
        }
        // A little of it stays, as the first and the last letters begin and end quietly.
        let edge = sound.rate as usize / 25;
        let is_loud = |sample: &i16| sample.unsigned_abs() > QUIET;
        let from = sound.samples.iter().position(is_loud).unwrap_or(0).saturating_sub(edge);
        let to = sound.samples.iter().rposition(is_loud).map_or(0, |at| (at + 1 + edge).min(sound.samples.len()));
        let quiet = u64::from(rest) * u64::from(self.rate) / 1000;
        for sample in sound.samples.get(from..to).unwrap_or_default().iter().copied().chain((0..quiet).map(|_| 0)) {
            self.file.write_all(&sample.to_le_bytes())?;
            self.count += 1;
        }
        Ok(())
    }

    /// Writes what stands before the numbers. FFmpeg reads one of more than four gigabytes to its end.
    fn finish(mut self) -> Result<()> {
        let size = |more: u64| u32::try_from(self.count * 2 + more).unwrap_or(u32::MAX).to_le_bytes();
        let form = [&[1, 0, 1, 0][..], &self.rate.to_le_bytes(), &(self.rate * 2).to_le_bytes(), &[2, 0, 16, 0]].concat();
        let head = [&b"RIFF"[..], &size(36), b"WAVEfmt ", &16u32.to_le_bytes(), &form, b"data", &size(0)].concat();
        self.file.rewind()?;
        self.file.write_all(&head)?;
        Ok(self.file.flush()?)
    }
}

/// Title, author and chapters as FFmpeg reads them.
fn labels(document: &Document, title: &str, marks: &[Mark]) -> String {
    let plain = |text: &str| {
        let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        text.chars()
            .flat_map(|sign| matches!(sign, '=' | ';' | '#' | '\u{5C}').then_some('\u{5C}').into_iter().chain([sign]))
            .collect::<String>()
    };
    let mut out = format!(";FFMETADATA1\ntitle={}\n", plain(title));
    if !document.author.trim().is_empty() {
        out += &format!("artist={}\n", plain(&document.author));
    }
    if marks.len() > 2 {
        for pair in marks.windows(2) {
            out += &format!("[CHAPTER]\nTIMEBASE=1/1000\nSTART={}\nEND={}\ntitle={}\n", pair[0].0, pair[1].0, plain(&pair[0].1));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_hold_any_sign() {
        let document = Document { author: "A; B".into(), ..Document::default() };
        let marks = [(0, "a=b".to_owned()), (1500, "Two\nlines".to_owned()), (2000, String::new())];
        let told = labels(&document, "1 # 2", &marks);
        assert!(told.starts_with(
            ";FFMETADATA1\ntitle=1 \u{5C}# 2\nartist=A\u{5C}; B\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1500\ntitle=a\u{5C}=b\n"
        ));
        assert!(told.ends_with("START=1500\nEND=2000\ntitle=Two lines\n"));
        assert!(!labels(&document, "a", &marks[1..]).contains("CHAPTER"));
    }
}
