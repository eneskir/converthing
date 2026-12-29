//! Archives: what is in one goes into a folder, or into an archive that everybody can open.

mod parts;
mod pieces;
mod rar;
mod seven;
mod spanned;
mod sums;

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

pub use parcel::Password;
use parcel::{Entry, Fault, Format, Reader, What, Writer, room};

use crate::error::{Error, Result};
use crate::kind::{Family, Kind};
use crate::media::Progress;
use crate::place;
use parts::Parts;
pub use parts::{is_opened_with_another, kind, named, opened_with, stem, weight};
use pieces::{Joined, Range};
use seven::Unlocked;
use spanned::End;

/// Windows slows down and fails in odd places on a full disk.
const SPARE: u64 = 1 << 30;

pub fn can_unpack(from: Kind) -> bool {
    from.family() == Family::Archive
}

/// What a comic is besides.
fn plain(kind: Kind) -> Kind {
    match kind {
        Kind::Cbz => Kind::Zip,
        Kind::Cbr => Kind::Rar,
        Kind::Cb7 => Kind::SevenZip,
        Kind::Cbt => Kind::Tar,
        _ => kind,
    }
}

fn format(to: Kind) -> Option<Format> {
    match to {
        Kind::Zip | Kind::Cbz => Some(Format::Zip),
        Kind::SevenZip => Some(Format::SevenZip),
        _ => None,
    }
}

pub fn can(from: Kind, to: Kind) -> bool {
    can_unpack(from) && from != to && format(to).is_some()
}

/// Whether the name of the first file in it is such a one.
pub fn begins_with(input: &Path, from: Kind, is_it: impl Fn(&str) -> bool) -> bool {
    /// Folders, and what programs leave behind, can come before it.
    const MOST: usize = 8;
    let look = || -> Result<bool> {
        let mut packed = Packed::open(input, from, None)?;
        if packed.is_one_file() {
            return Ok(false);
        }
        for _ in 0..MOST {
            match packed.entry.take() {
                Some(entry) if entry.what == What::File && is_it(&entry.name) => return Ok(true),
                Some(_) => packed.entry = packed.reader.turn()?,
                None => break,
            }
        }
        Ok(false)
    };
    look().unwrap_or(false)
}

/// Packs files under these names, in this order.
pub fn pack(files: &[(String, PathBuf)], output: &Path, progress: Progress) -> Result<()> {
    let mut writer = Writer::create(output, Format::Zip).map_err(unwritten)?;
    let mut space = Space::beside(output);
    let mut block = vec![0; 1 << 18];
    for (number, (name, path)) in files.iter().enumerate() {
        if progress(number as f32 / files.len() as f32).is_break() {
            return Err(Error::Stopped);
        }
        let mut file = File::open(path)?;
        let size = Some(file.metadata()?.len());
        writer.begin(&Entry { name: name.clone(), what: What::File, size, changed: None }).map_err(unwritten)?;
        loop {
            let length = file.read(&mut block)?;
            if length == 0 {
                break;
            }
            space.take(length as u64)?;
            writer.write(&block[..length]).map_err(unwritten)?;
        }
    }
    writer.finish().map_err(unwritten)
}

/// Whether it opens only with a password, as far as its first file shows.
pub fn is_locked(input: &Path, from: Kind) -> bool {
    let read = || -> Result<()> {
        let mut packed = Packed::open(input, from, None)?;
        while let Some(entry) = packed.entry.take() {
            if entry.what == What::File && packed.reader.read(&mut [0])? > 0 {
                break;
            }
            packed.entry = packed.reader.turn()?;
        }
        Ok(())
    };
    matches!(plain(from), Kind::Zip | Kind::SevenZip | Kind::Rar) && matches!(read(), Err(Error::LockedArchive))
}

impl From<Fault> for Error {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Missing => Self::Unsupported("archives, on a Windows as old as this".into()),
            Fault::Locked => Self::LockedArchive,
            Fault::WrongPassword => Self::WrongPassword,
            Fault::Unread(error) => error.into(),
            Fault::Damaged(why) => Self::Damaged(why),
            Fault::Unsure(why) => Self::UnsureRar(why),
        }
    }
}

/// The result is at fault here, and not the archive that is read.
fn unwritten(fault: Fault) -> Error {
    match fault {
        Fault::Damaged(why) => io::Error::other(why).into(),
        other => other.into(),
    }
}

fn missing(part: &Path) -> Error {
    Error::MissingArchivePart(part.file_name().unwrap_or_default().to_string_lossy().into_owned())
}

/// A RAR archive. Its parts say themselves which of them comes next.
fn rar(input: &Path, password: Option<&Password>) -> Result<rar::Reader> {
    let parts = Parts::beside(input);
    let mut joined = Joined::new();
    match &parts {
        Some(parts) if parts.is_cut_anywhere() => {
            let (joined, _) = gathered(input, Kind::Rar)?;
            return rar::Reader::open(joined, None, password);
        }
        Some(parts) if parts.part(0).is_file() => joined.add(&parts.part(0))?,
        _ => joined.add(input)?,
    };
    rar::Reader::open(joined, parts, password)
}

/// The archive with all parts it was cut into, and the end of a ZIP archive whose list has to be written anew for that.
fn gathered(input: &Path, from: Kind) -> Result<(Joined, Option<End>)> {
    let mut joined = Joined::new();
    let Some(parts) = Parts::beside(input) else {
        joined.add(input)?;
        return Ok((joined, None));
    };
    let add = |joined: &mut Joined, part: &Path| if part.is_file() { Ok(joined.add(part)?) } else { Err(missing(part)) };
    if parts.is_zip() {
        let last = parts.last();
        let mut alone = Joined::new();
        add(&mut alone, &last)?;
        let end = End::of(&alone)?;
        let before = end.as_ref().map_or(0, End::parts_before);
        for index in 0..before {
            add(&mut joined, &parts.part(index))?;
        }
        add(&mut joined, &last)?;
        return Ok((joined, end.filter(|_| before > 0)));
    }
    let (there, lacks) = parts.there();
    if let Some(part) = lacks {
        return Err(missing(&part));
    }
    for part in &there {
        joined.add(part)?;
    }
    let is_whole = match from {
        Kind::SevenZip => seven::length(&joined).is_none_or(|length| length <= joined.length()),
        Kind::Zip => End::of(&joined)?.is_some(),
        _ => !there.is_empty(),
    };
    if is_whole { Ok((joined, None)) } else { Err(missing(&parts.part(there.len()))) }
}

/// Reads the entries one after the other.
enum Entries {
    /// With the library of Windows.
    Windows(Reader),
    Rar(Box<rar::Reader>),
}

impl Entries {
    fn turn(&mut self) -> Result<Option<Entry>> {
        match self {
            Self::Windows(reader) => Ok(reader.turn()?),
            Self::Rar(reader) => reader.turn(),
        }
    }

    fn read(&mut self, into: &mut [u8]) -> Result<usize> {
        match self {
            Self::Windows(reader) => Ok(reader.read(into)?),
            Self::Rar(reader) => reader.read(into),
        }
    }

    /// How many bytes of the archive were read.
    fn done(&self) -> u64 {
        match self {
            Self::Windows(reader) => reader.done(),
            Self::Rar(reader) => reader.done(),
        }
    }

    /// Whether nothing but the bytes of this file can show that the password is right.
    fn is_doubtful(&self) -> bool {
        match self {
            Self::Windows(reader) => reader.is_locked(),
            Self::Rar(reader) => reader.is_doubtful(),
        }
    }

    fn is_one_file(&self) -> bool {
        matches!(self, Self::Windows(reader) if reader.is_one_file())
    }
}

/// Unpacks a locked file, or as much of it as shows whether the password is right, before anything is written. Whether that
/// is certain.
fn try_out(mut reader: Entries, are_all_locked: bool) -> Result<bool> {
    const ENOUGH: u64 = 1 << 26;
    let wrong = |error| if matches!(error, Error::Damaged(_)) { Error::WrongPassword } else { error };
    let mut block = vec![0; 1 << 18];
    while let Some(entry) = reader.turn().map_err(wrong)? {
        let mut length = 0;
        while entry.what == What::File && (are_all_locked || reader.is_doubtful()) {
            match reader.read(&mut block).map_err(wrong)? {
                0 if length == 0 => break,
                0 => return Ok(true),
                more => length += more as u64,
            }
            if length > ENOUGH {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// An archive, open at its first entry.
pub struct Packed {
    reader: Entries,
    entry: Option<Entry>,
    length: u64,
    names: Names,
    /// Of a gzip file: its bytes once more, for their checksum.
    unchecked: Option<Range<Arc<Joined>>>,
    /// Whether a fault can come from a wrong password.
    may_be_wrong: bool,
}

impl Packed {
    pub fn open(input: &Path, from: Kind, password: Option<&Password>) -> Result<Self> {
        let from = plain(from);
        let password = password.filter(|password| !password.words().is_empty());
        if from == Kind::Rar {
            let mut reader = rar(input, password)?;
            let mut may_be_wrong = false;
            if reader.needs_trial() {
                may_be_wrong = !try_out(Entries::Rar(Box::new(reader)), false)?;
                reader = rar(input, password)?;
            }
            let length = reader.length();
            return Self::of(input, Entries::Rar(Box::new(reader)), length, None, may_be_wrong);
        }
        let (joined, end) = gathered(input, from)?;
        if from == Kind::Zip && end.is_none() {
            spanned::check_list(&joined)?;
        }
        let joined = Arc::new(joined);
        let may_be_one_file = matches!(from, Kind::Gzip | Kind::Bzip2 | Kind::Xz);
        let open = || match &end {
            Some(end) => Ok::<_, Error>(Reader::open(spanned::whole(&joined, end)?, false, password)?),
            None => Ok(Reader::open(Range::whole(&joined), may_be_one_file, password)?),
        };
        let mut may_be_wrong = false;
        let reader = match (from, password) {
            (Kind::SevenZip, Some(password)) => match seven::unlocked(&joined, password)? {
                Some(Unlocked { whole, trial }) => {
                    if let Some(trial) = trial {
                        may_be_wrong = !try_out(Entries::Windows(Reader::open(trial, false, None)?), true)?;
                    }
                    Reader::open(whole, false, None)?
                }
                None => open()?,
            },
            (Kind::Zip, Some(_)) => {
                may_be_wrong = !try_out(Entries::Windows(open()?), false)?;
                open()?
            }
            _ => open()?,
        };
        let unchecked = (from == Kind::Gzip).then(|| Range::whole(&joined));
        Self::of(input, Entries::Windows(reader), joined.length(), unchecked, may_be_wrong)
    }

    fn of(
        input: &Path,
        mut reader: Entries,
        length: u64,
        unchecked: Option<Range<Arc<Joined>>>,
        may_be_wrong: bool,
    ) -> Result<Self> {
        let mut entry = reader.turn()?;
        if reader.is_one_file() {
            // It is called `notes.txt.gz`, and nothing in it has a name.
            let name = stem(input).unwrap_or_else(|| input.to_owned());
            entry.iter_mut().for_each(|entry| entry.name = name.file_stem().unwrap_or_default().to_string_lossy().into_owned());
        }
        if entry.is_none() {
            return Err(Error::Lacks("file"));
        }
        Ok(Self { reader, entry, length, names: Names::default(), unchecked, may_be_wrong })
    }

    /// Whether it is a single file that was made smaller, and no archive.
    pub fn is_one_file(&self) -> bool {
        self.reader.is_one_file()
    }

    /// Gives every entry a name that Windows can have; `put` writes it, with the bytes that it asks for.
    fn each(self, progress: Progress, put: impl FnMut(Entry, &mut Bytes) -> Result<()>) -> Result<Vec<String>> {
        let may_be_wrong = self.may_be_wrong;
        self.each_here(progress, put)
            .map_err(|error| if may_be_wrong && matches!(error, Error::Damaged(_)) { Error::WrongPassword } else { error })
    }

    fn each_here(mut self, progress: Progress, mut put: impl FnMut(Entry, &mut Bytes) -> Result<()>) -> Result<Vec<String>> {
        while let Some(entry) = self.entry.take() {
            if let Some(name) = self.names.of(&entry) {
                let mut bytes = Bytes { reader: &mut self.reader, length: self.length, progress };
                put(Entry { name, ..entry }, &mut bytes)?;
            }
            self.entry = self.reader.turn()?;
        }
        if let Some(file) = self.unchecked {
            check(file, progress)?;
        }
        Ok(self.names.told())
    }

    pub fn write(self, to: Kind, output: &Path, progress: Progress) -> Result<Vec<String>> {
        let mut writer = Writer::create(output, format(to).ok_or(Error::Broken)?).map_err(unwritten)?;
        let mut space = Space::beside(output);
        let losses = self.each(progress, |entry, bytes| {
            writer.begin(&entry).map_err(unwritten)?;
            if entry.what != What::File {
                return Ok(());
            }
            bytes.pour(|part| {
                space.take(part.len() as u64)?;
                writer.write(part).map_err(unwritten)
            })
        })?;
        writer.finish().map_err(unwritten)?;
        Ok(losses)
    }

    /// The single file goes to `output`.
    pub fn unpack_one(self, output: &Path, note: Option<&[u8]>, progress: Progress) -> Result<Vec<String>> {
        self.each(progress, |entry, bytes| write_file(output, &entry, bytes, note))
    }

    /// `name` is that of the folder: one of the same name in it, and nothing else, would only be in the way.
    pub fn unpack(self, folder: &Path, name: &str, note: Option<&[u8]>, progress: Progress) -> Result<Vec<String>> {
        let losses = self.each(progress, |entry, bytes| {
            let path = folder.join(&entry.name);
            if entry.what == What::Folder {
                return Ok(fs::create_dir_all(path)?);
            }
            fs::create_dir_all(path.parent().unwrap_or(folder))?;
            write_file(&path, &entry, bytes, note)
        })?;
        lift(folder, name)?;
        Ok(losses)
    }
}

fn check(file: impl io::Read, progress: Progress) -> Result<()> {
    let mut is_stopped = false;
    let checked = sums::check_gzip(BufReader::with_capacity(1 << 18, file), || {
        is_stopped = progress(1.0).is_break();
        !is_stopped
    });
    let is_wrong = |kind| matches!(kind, ErrorKind::InvalidInput | ErrorKind::InvalidData | ErrorKind::UnexpectedEof);
    match checked {
        _ if is_stopped => Err(Error::Stopped),
        Err(error) if is_wrong(error.kind()) => Err(Error::Damaged(error.to_string())),
        other => Ok(other?),
    }
}

/// Of one entry.
struct Bytes<'a> {
    reader: &'a mut Entries,
    length: u64,
    progress: Progress<'a>,
}

impl Bytes<'_> {
    fn pour(&mut self, mut into: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        let mut block = vec![0; 1 << 18];
        loop {
            let length = self.reader.read(&mut block)?;
            if (self.progress)((self.reader.done() as f32 / self.length.max(1) as f32).min(1.0)).is_break() {
                return Err(Error::Stopped);
            }
            if length == 0 {
                return Ok(());
            }
            into(&block[..length])?;
        }
    }
}

/// Watches that the disk does not get full.
struct Space<'a> {
    folder: &'a Path,
    since: u64,
}

impl<'a> Space<'a> {
    /// So much is written before the disk is asked again.
    const STRIDE: u64 = 1 << 26;

    fn beside(path: &'a Path) -> Self {
        Self { folder: path.parent().unwrap_or(path), since: Self::STRIDE }
    }

    fn has(&self, more: u64) -> Result<()> {
        if room(self.folder)? < SPARE.saturating_add(more) { Err(io::Error::from(ErrorKind::StorageFull).into()) } else { Ok(()) }
    }

    fn take(&mut self, more: u64) -> Result<()> {
        self.since += more;
        if self.since > Self::STRIDE {
            self.has(0)?;
            self.since = 0;
        }
        Ok(())
    }
}

fn write_file(path: &Path, entry: &Entry, bytes: &mut Bytes, note: Option<&[u8]>) -> Result<()> {
    let mut file = File::create(path)?;
    let mut space = Space::beside(path);
    space.has(entry.size.unwrap_or(0))?;
    bytes.pour(|part| {
        space.take(part.len() as u64)?;
        Ok(file.write_all(part)?)
    })?;
    if let Some(note) = note {
        place::write_origin(path, note);
    }
    if let Some(changed) = entry.changed.and_then(|seconds| u64::try_from(seconds).ok()) {
        // A disk that keeps no such day still has the file.
        let _ = file.set_modified(UNIX_EPOCH + Duration::from_secs(changed));
    }
    Ok(())
}

fn lift(folder: &Path, name: &str) -> Result<()> {
    let inner = fs::read_dir(folder)?.collect::<io::Result<Vec<_>>>()?;
    let [only] = &inner[..] else { return Ok(()) };
    if !only.file_type()?.is_dir() || only.file_name().to_string_lossy().to_lowercase() != name.to_lowercase() {
        return Ok(());
    }
    // One in it can have that name once more.
    let aside = folder.join(format!("{name}.converthing.part"));
    place::patiently(|| fs::rename(only.path(), &aside))?;
    for entry in fs::read_dir(&aside)? {
        let entry = entry?;
        place::patiently(|| fs::rename(entry.path(), folder.join(entry.file_name())))?;
    }
    Ok(fs::remove_dir(aside)?)
}

/// The names of the entries as Windows can have them, and what became of the others.
#[derive(Default)]
struct Names {
    /// What each name was in the archive. Windows takes small and capital letters for the same.
    taken: HashMap<String, String>,
    changed: usize,
    links: usize,
}

impl Names {
    /// None for what does not become a file or a folder. No name leads out of the folder it is put in.
    fn of(&mut self, entry: &Entry) -> Option<String> {
        if entry.what == What::Link {
            self.links += 1;
            return None;
        }
        let parts: Vec<_> = entry.name.split(['/', '\\']).filter(|part| !matches!(*part, "" | ".")).collect();
        let allowed: Vec<_> = parts.iter().filter(|part| **part != "..").map(|part| allowed(part)).collect();
        let mut name = allowed.join("/");
        let mut is_changed = allowed.len() < parts.len() || allowed.iter().zip(&parts).any(|(one, other)| one != other);
        if entry.name.is_empty() && entry.what == What::File {
            // Its name was lost, but not what is in it.
            (name, is_changed) = ("_".to_owned(), true);
        }
        if name.is_empty() {
            self.changed += usize::from(is_changed);
            return None;
        }
        if entry.what == What::File {
            // The same name once more is a newer state of the file, which takes its place.
            let (stem, ending) = match name.rsplit_once('.') {
                Some((stem, ending)) if !ending.contains('/') && !stem.is_empty() => (stem.to_owned(), format!(".{ending}")),
                _ => (name.clone(), String::new()),
            };
            let mut number = 2;
            while self.taken.get(&name.to_lowercase()).is_some_and(|other| *other != entry.name) {
                name = format!("{stem} ({number}){ending}");
                is_changed = true;
                number += 1;
            }
            self.taken.insert(name.to_lowercase(), entry.name.clone());
        }
        self.changed += usize::from(is_changed);
        Some(name)
    }

    fn told(&self) -> Vec<String> {
        let links = match self.links {
            0 => None,
            1 => Some("1 link in it is not there".to_owned()),
            links => Some(format!("{links} links in it are not there")),
        };
        let changed = match self.changed {
            0 => None,
            1 => Some("1 name was changed, because Windows does not allow it".to_owned()),
            changed => Some(format!("{changed} names were changed, because Windows does not allow them")),
        };
        links.into_iter().chain(changed).collect()
    }
}

/// A name for one file or folder that Windows can have.
fn allowed(part: &str) -> String {
    let is_forbidden = |sign: char| sign.is_control() || r#"<>:"|?*"#.contains(sign);
    let name: String = part.chars().map(|sign| if is_forbidden(sign) { '_' } else { sign }).collect();
    let name = name.trim_end_matches(['.', ' ']);
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_uppercase();
    let is_device = match stem.strip_prefix("COM").or(stem.strip_prefix("LPT")) {
        Some(number) => number.chars().count() == 1 && "0123456789¹²³".contains(number),
        None => ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()),
    };
    if is_device || name.is_empty() { format!("_{name}") } else { name.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(entries: &[(&str, What)]) -> (Vec<Option<String>>, Vec<String>) {
        let mut names = Names::default();
        let entry = |&(name, what): &(&str, What)| Entry { name: name.into(), what, size: None, changed: None };
        (entries.iter().map(|one| names.of(&entry(one))).collect(), names.told())
    }

    #[test]
    fn a_result_that_cannot_be_written_does_not_make_the_archive_damaged() {
        let folder = std::env::temp_dir().join(format!("converthing-packed-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let archive = folder.join("a.zip");
        let mut writer = Writer::create(&archive, Format::Zip).unwrap();
        writer.begin(&Entry { name: "a.txt".into(), what: What::File, size: Some(1), changed: None }).unwrap();
        writer.write(b"a").unwrap();
        writer.finish().unwrap();
        let packed = Packed::open(&archive, Kind::Zip, None).unwrap();
        let answer = packed.write(Kind::SevenZip, &folder.join("missing/a.7z"), &|_| std::ops::ControlFlow::Continue(()));
        fs::remove_dir_all(folder).unwrap();
        assert!(matches!(answer, Err(Error::Io(_))), "{answer:?}");
    }

    #[test]
    fn no_name_leads_out_of_the_folder() {
        for (name, wanted) in [
            ("../../a.txt", "a.txt"),
            ("/etc/a.txt", "etc/a.txt"),
            (r"..\..\Windows\a.txt", "Windows/a.txt"),
            ("C:/Windows/a.txt", "C_/Windows/a.txt"),
            (r"\\server\share\a.txt", "server/share/a.txt"),
            ("a/./b/../c.txt", "a/b/c.txt"),
            ("a.txt:hidden", "a.txt_hidden"),
            (".. /a.txt", "_/a.txt"),
        ] {
            assert_eq!(names(&[(name, What::File)]).0, [Some(wanted.to_owned())], "{name}");
        }
        assert_eq!(names(&[("..", What::Folder), ("./", What::Folder)]).0, [None, None]);
    }

    #[test]
    fn names_become_what_windows_can_have() {
        for (name, wanted) in [
            ("nul", "_nul"),
            ("Com1.txt", "_Com1.txt"),
            ("com10.txt", "com10.txt"),
            ("console.txt", "console.txt"),
            ("why?.txt", "why_.txt"),
            ("end. ", "end"),
            ("...", "_"),
            ("ışık 资料.txt", "ışık 资料.txt"),
        ] {
            assert_eq!(allowed(name), wanted);
        }
    }

    #[test]
    fn names_that_differ_in_capitals_alone_do_not_take_each_others_place() {
        let (found, told) = names(&[
            ("a/Read.me", What::File),
            ("a/read.me", What::File),
            ("a/Read.me", What::File),
            ("b", What::Link),
            ("A", What::Folder),
        ]);
        let found: Vec<_> = found.iter().map(|name| name.as_deref()).collect();
        assert_eq!(found, [Some("a/Read.me"), Some("a/read (2).me"), Some("a/Read.me"), None, Some("A")]);
        assert_eq!(told, ["1 link in it is not there", "1 name was changed, because Windows does not allow it"]);
    }
}
