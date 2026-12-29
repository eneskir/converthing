//! A small file that gives an original back, byte by byte, together with what was made of it.
//!
//! It says which parts of the original are in the result, as they lie there or once it is unpacked, and holds all others.

mod parts;

use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::kind::Kind;
use crate::media::{self, Raw};
use crate::pdf::digest::Sha256;
use crate::place::Part;

use parts::Base;

pub const ENDING: &str = "recovery";
const MARK: [u8; 16] = *b"converthing-back";
/// What is said before the parts is never longer.
const LONGEST: u32 = 1 << 20;

/// What there is to know before the parts.
#[derive(Debug, Deserialize, Serialize)]
struct Head {
    original: Named,
    result: Named,
    /// How the result is unpacked, if parts of the original are only in it then.
    raw: Option<Raw>,
}

#[derive(Debug, Deserialize, Serialize)]
struct Named {
    name: String,
    bytes: u64,
    sha_256: String,
}

impl Named {
    fn of(path: &Path, name: &str) -> Result<Self> {
        Ok(Self { name: name.to_owned(), bytes: fs::metadata(path)?.len(), sha_256: sum_of(path)? })
    }

    fn is(&self, path: &Path) -> bool {
        fs::metadata(path).is_ok_and(|data| data.is_file() && data.len() == self.bytes)
            && sum_of(path).is_ok_and(|sum| sum == self.sha_256)
    }

    /// The name alone, whatever a file from elsewhere says.
    fn name(&self) -> Result<&str> {
        let is_plain =
            Path::new(&self.name).file_name().is_some_and(|name| name == self.name.as_str()) && !self.name.contains(':');
        if is_plain { Ok(&self.name) } else { Err(Error::Damaged("it names no file".into())) }
    }
}

/// Whether a small file has a chance to give the original back, since the result holds the same values.
pub fn suits(from: Kind, to: Kind) -> bool {
    const SOUNDS: [Kind; 3] = [Kind::Wav, Kind::Aiff, Kind::Flac];
    const DOTS: [Kind; 3] = [Kind::Bmp, Kind::Tiff, Kind::Png];
    const FILMS: [Kind; 3] = [Kind::Mp4, Kind::Mov, Kind::Mkv];
    from != to
        && (matches!(from, Kind::Wav | Kind::Aiff) && SOUNDS.contains(&to)
            || matches!(from, Kind::Bmp | Kind::Tiff) && DOTS.contains(&to)
            || FILMS.contains(&from) && FILMS.contains(&to))
}

/// How large a file may be that gives this many bytes back. A larger one is no better than the original.
fn most(original: u64) -> u64 {
    (original / 10).max(64 * 1024).min(original / 2)
}

/// Writes the file for the original at `original` and the finished result at `result`, which will be called `named`. False when
/// it would be too large to be worth it, and nothing is written then.
pub fn write((original, from): (&Path, Kind), (result, to, named): (&Path, Kind, &str), output: &Path) -> Result<bool> {
    let name = original.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let raw = media::raw_of(original, from, to)?;
    let unpacked = raw.as_ref().map(|raw| unpacked(result, raw, output)).transpose()?;
    let mut base = Base::of(result, unpacked.as_ref().map(|part| part.0.as_path()))?;
    let most = most(fs::metadata(original)?.len());
    let mut whole = BufWriter::new(File::create(output)?);
    whole.write_all(&MARK)?;
    let head = Head { original: Named::of(original, &name)?, result: Named::of(result, named)?, raw };
    let head = serde_json::to_vec(&head).map_err(|_| Error::Broken)?;
    whole.write_all(&(head.len() as u32).to_le_bytes())?;
    whole.write_all(&head)?;
    let mut packer = DeflateEncoder::new(whole, Compression::best());
    let is_written = parts::write(&mut base, original, &mut packer, most.saturating_mul(4))?;
    packer.finish()?.flush()?;
    if !is_written || fs::metadata(output)?.len() > most {
        return Ok(false);
    }
    // Only what was tried is promised.
    let (head, mut parts) = open(output)?;
    let mut sum = Sha256::default();
    parts::join(&mut base, &mut parts, head.original.bytes, &mut |piece| {
        sum.add(piece);
        Ok(())
    })?;
    Ok(sum.finished() == head.original.sha_256)
}

/// Writes the original to `output`, made of this file and the result that it belongs to: the one beside it, whatever that is
/// called now, unless `result` names another.
pub fn restore(file: &Path, result: Option<&Path>, output: &Path) -> Result<()> {
    let (head, mut parts) = open(file)?;
    let beside = file.parent().unwrap_or(Path::new("."));
    let result = match result {
        Some(result) => Some(result.to_owned()).filter(|result| head.result.is(result)),
        None => find(beside, &head.result)?,
    };
    let result = result.ok_or_else(|| Error::NoPartner(head.result.name.clone()))?;
    if output.exists() {
        return Err(Error::OutputExists(output.display().to_string()));
    }
    if let Some(folder) = output.parent() {
        fs::create_dir_all(folder)?;
    }
    let part = Part::of(output)?;
    let unpacked = head.raw.as_ref().map(|raw| unpacked(&result, raw, output)).transpose()?;
    let mut base = Base::of(&result, unpacked.as_ref().map(|part| part.0.as_path()))?;
    let mut written = BufWriter::new(File::create(&part.0)?);
    let mut sum = Sha256::default();
    parts::join(&mut base, &mut parts, head.original.bytes, &mut |piece| {
        sum.add(piece);
        written.write_all(piece)
    })?;
    written.flush()?;
    drop(written);
    if sum.finished() != head.original.sha_256 {
        return Err(Error::Damaged("what came of it is not the original".into()));
    }
    part.finish(output, false)?;
    Ok(())
}

/// The names of the original and the result that such a file tells.
pub fn names(file: &Path) -> Result<(String, String)> {
    let (head, _) = open(file)?;
    Ok((head.original.name()?.to_owned(), head.result.name()?.to_owned()))
}

fn open(file: &Path) -> Result<(Head, DeflateDecoder<BufReader<File>>)> {
    let damaged = || Error::Damaged("it is no recovery file".into());
    let mut whole = BufReader::new(File::open(file)?);
    let (mut mark, mut length) = ([0; 16], [0; 4]);
    whole.read_exact(&mut mark).map_err(|_| damaged())?;
    whole.read_exact(&mut length).map_err(|_| damaged())?;
    let length = u32::from_le_bytes(length);
    if mark != MARK || length > LONGEST {
        return Err(damaged());
    }
    let mut head = vec![0; length as usize];
    whole.read_exact(&mut head).map_err(|_| damaged())?;
    Ok((serde_json::from_slice(&head).map_err(|_| damaged())?, DeflateDecoder::new(whole)))
}

fn find(folder: &Path, wanted: &Named) -> Result<Option<PathBuf>> {
    let named = folder.join(wanted.name()?);
    if wanted.is(&named) {
        return Ok(Some(named));
    }
    let files = fs::read_dir(folder)?.filter_map(|entry| entry.ok().map(|entry| entry.path()));
    Ok(files.into_iter().find(|path| wanted.is(path)))
}

fn unpacked(result: &Path, raw: &Raw, beside: &Path) -> Result<Part> {
    let part = Part::of(&beside.with_added_extension("raw"))?;
    media::write_raw(result, raw, &part.0)?;
    Ok(part)
}

fn sum_of(path: &Path) -> Result<String> {
    let mut sum = Sha256::default();
    let mut file = File::open(path)?;
    let mut block = vec![0; 1 << 20];
    loop {
        match file.read(&mut block)? {
            0 => return Ok(sum.finished()),
            length => sum.add(&block[..length]),
        }
    }
}

/// How something is handed on piece by piece.
type Sink<'a> = &'a mut dyn FnMut(&[u8]) -> io::Result<()>;
