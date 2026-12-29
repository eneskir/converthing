//! Carries a whole file inside another one, so that what was turned into a picture or a sound comes back as it was.

mod carriers;

pub use carriers::{behind_a_jpeg, ogg_sum};

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, copy};
use std::path::Path;

use flate2::{Crc, CrcReader};

use crate::error::Result;
use crate::kind::{Family, Kind};
use crate::media;

/// Then: the ending of the original, what is seen or heard of the carrier, the sum of the original, its length, and itself.
const MARK: [u8; 12] = *b"converthing1";
const HEAD: u64 = 36;

/// From where to where, in bytes.
type Span = (u64, u64);

/// What of a carrier is seen or heard, and what is carried in it, which can lie in several parts.
#[derive(Default)]
struct Layout {
    shown: Vec<Span>,
    carried: Vec<Span>,
}

/// The original that a file has in it.
pub struct Original {
    pub kind: Kind,
    at: Vec<Span>,
    sum: u32,
}

/// Puts `original` into the finished file at `carrier`. False when it is too large for a file of this kind.
pub fn put(carrier: &Path, kind: Kind, original: &Path, from: Kind) -> Result<bool> {
    let length = original.metadata()?.len();
    let Some(room) = carriers::room(kind, carrier.metadata()?.len()) else { return Ok(false) };
    if length + HEAD > room {
        return Ok(false);
    }
    let mut file = File::open(carrier)?;
    let Some(Layout { shown, .. }) = carriers::layout(&mut file, kind)? else { return Ok(false) };
    let mut head = MARK.to_vec();
    let mut ending = from.endings()[0].as_bytes().to_vec();
    ending.resize(8, b' ');
    head.extend(ending);
    head.extend(sum_of(&mut file, &shown)?.to_le_bytes());
    head.extend(sum_of(&mut File::open(original)?, &[(0, length)])?.to_le_bytes());
    head.extend(length.to_le_bytes());
    drop(file);
    let mut record = head.as_slice().chain(BufReader::new(File::open(original)?).take(length));
    carriers::put(carrier, kind, &mut record, (HEAD + length) as u32)?;
    Ok(true)
}

/// The original in it, if it is whole and nobody has changed what the carrier shows since.
pub fn find(carrier: &Path, kind: Kind) -> Result<Option<Original>> {
    let mut file = File::open(carrier)?;
    let Some(Layout { shown, carried }) = carriers::layout(&mut file, kind)? else { return Ok(None) };
    let whole: u64 = carried.iter().map(|(begin, end)| end - begin).sum();
    if whole < HEAD {
        return Ok(None);
    }
    let mut head = Spans::new(&mut file, &carried);
    if read::<12>(&mut head)? != MARK {
        return Ok(None);
    }
    let ending = read::<8>(&mut head)?;
    let [seen, sum] = [read(&mut head)?, read(&mut head)?].map(u32::from_le_bytes);
    let length = u64::from_le_bytes(read(&mut head)?);
    let kind = std::str::from_utf8(&ending).ok().and_then(|ending| Kind::ending(ending.trim_end()));
    let Some(kind) = kind.filter(|&kind| kind.family() == Family::Sound || media::is_picture(kind)) else { return Ok(None) };
    if length != whole - HEAD || sum_of(&mut file, &shown)? != seen {
        return Ok(None);
    }
    Ok(Some(Original { kind, at: behind(&carried, HEAD), sum }))
}

impl Original {
    /// Writes it to `output`. False when it is damaged, or not what it says it is.
    pub fn take(&self, carrier: &Path, output: &Path) -> Result<bool> {
        let mut file = File::open(carrier)?;
        let mut original = CrcReader::new(Spans::new(&mut file, &self.at));
        let mut written = File::create(output)?;
        copy(&mut original, &mut written)?;
        drop(written);
        Ok(original.crc().sum() == self.sum && Kind::of(output)? == Some(self.kind))
    }
}

/// Reads parts of a file as if they followed each other.
struct Spans<'a> {
    file: &'a mut File,
    spans: std::slice::Iter<'a, Span>,
    left: u64,
}

impl<'a> Spans<'a> {
    fn new(file: &'a mut File, spans: &'a [Span]) -> Self {
        Self { file, spans: spans.iter(), left: 0 }
    }
}

impl Read for Spans<'_> {
    fn read(&mut self, block: &mut [u8]) -> io::Result<usize> {
        while self.left == 0 {
            let Some(&(begin, end)) = self.spans.next() else { return Ok(0) };
            self.file.seek(SeekFrom::Start(begin))?;
            self.left = end - begin;
        }
        let length = block.len().min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let length = self.file.read(&mut block[..length])?;
        self.left -= length as u64;
        Ok(length)
    }
}

/// What is left of the parts without the first bytes of them.
fn behind(spans: &[Span], mut skipped: u64) -> Vec<Span> {
    let mut rest = Vec::new();
    for &(begin, end) in spans {
        let here = skipped.min(end - begin);
        skipped -= here;
        if begin + here < end {
            rest.push((begin + here, end));
        }
    }
    rest
}

fn read<const N: usize>(file: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// The original must not have grown or shrunk in the meantime.
fn exactly(written: u64, size: u32) -> io::Result<()> {
    if written == u64::from(size) { Ok(()) } else { Err(io::ErrorKind::UnexpectedEof.into()) }
}

fn sum_of(file: &mut File, spans: &[Span]) -> io::Result<u32> {
    let mut sum = Crc::new();
    let mut parts = Spans::new(file, spans);
    let mut block = vec![0; 1 << 16];
    loop {
        let length = parts.read(&mut block)?;
        if length == 0 {
            return Ok(sum.sum());
        }
        sum.update(&block[..length]);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::carriers::samples::{all, mp3, png, wav};
    use super::*;

    struct Place(PathBuf);

    impl Place {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("converthing-inside-{name}-{}", std::process::id()));
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, bytes).unwrap();
            path
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn what_goes_in_comes_out_the_same() {
        let place = Place::new("same");
        for (from, original) in [(Kind::Wav, wav(b"a sound")), (Kind::Png, png(b"odd")), (Kind::Mp3, mp3(b"x"))] {
            let first = place.file("first", &original);
            for (kind, bytes) in all() {
                let carrier = place.file("carrier", &bytes);
                assert!(find(&carrier, kind).unwrap().is_none());
                assert!(put(&carrier, kind, &first, from).unwrap());
                assert_eq!(Kind::of(&carrier).unwrap(), Some(kind));
                let found = find(&carrier, kind).unwrap().unwrap();
                let out = place.0.join("out");
                assert!(found.kind == from && found.take(&carrier, &out).unwrap());
                assert_eq!(fs::read(&out).unwrap(), original, "{from:?} in {kind:?}");
            }
        }
    }

    #[test]
    fn a_changed_carrier_or_original_gives_nothing() {
        let place = Place::new("changed");
        let first = place.file("first", &wav(b"a sound"));
        for (kind, bytes) in all() {
            let carrier = place.file("carrier", &bytes);
            put(&carrier, kind, &first, Kind::Wav).unwrap();
            let whole = fs::read(&carrier).unwrap();
            let sound = whole.windows(4).position(|part| [b"dots", b"soun"].contains(&part.try_into().unwrap())).unwrap();
            let is_behind = matches!(kind, Kind::Mp3 | Kind::Aac | Kind::Flac | Kind::Ogg);
            let shown = if is_behind { whole.len() - 2 } else { sound };
            let mut other = whole.clone();
            other[shown] ^= 1;
            assert!(find(&place.file("other", &other), kind).unwrap().is_none(), "{kind:?}");
            let inside = whole.windows(7).position(|part| part == b"a sound").unwrap();
            let mut other = whole.clone();
            other[inside] ^= 1;
            let path = place.file("other", &other);
            let found = find(&path, kind).unwrap().unwrap();
            assert!(!found.take(&path, &place.0.join("out")).unwrap(), "{kind:?}");
        }
    }

    #[test]
    fn neither_a_program_nor_a_cut_or_made_up_piece_comes_out() {
        let place = Place::new("made-up");
        let program = place.file("program", b"MZ and more");
        let first = place.file("first", &wav(b"a sound"));
        for (kind, bytes) in all() {
            let carrier = place.file("carrier", &bytes);
            // It says that it is a sound.
            put(&carrier, kind, &program, Kind::Wav).unwrap();
            let found = find(&carrier, kind).unwrap().unwrap();
            assert!(!found.take(&carrier, &place.0.join("out")).unwrap());
            // It says what it is.
            let carrier = place.file("carrier", &bytes);
            put(&carrier, kind, &program, Kind::Exe).unwrap();
            assert!(find(&carrier, kind).unwrap().is_none());
            let carrier = place.file("carrier", &bytes);
            put(&carrier, kind, &first, Kind::Wav).unwrap();
            let whole = fs::read(&carrier).unwrap();
            for length in 0..whole.len() {
                if let Ok(Some(found)) = find(&place.file("cut", &whole[..length]), kind) {
                    assert!(found.take(&place.0.join("cut"), &place.0.join("out")).unwrap(), "{kind:?} cut at {length}");
                    assert_eq!(fs::read(place.0.join("out")).unwrap(), wav(b"a sound"));
                }
            }
            for at in 0..whole.len() {
                let mut other = whole.clone();
                other[at] = 0xff;
                if let Ok(Some(found)) = find(&place.file("other", &other), kind)
                    && found.take(&place.0.join("other"), &place.0.join("out")).unwrap_or(false)
                {
                    assert_eq!(fs::read(place.0.join("out")).unwrap(), wav(b"a sound"), "{kind:?} at {at}");
                }
            }
        }
    }
}
