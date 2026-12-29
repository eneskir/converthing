//! The files that one archive was cut into, told by their names.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use super::rar;
use super::spanned::count_before;
use crate::kind::{Family, Kind};

/// How the parts are called.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Naming {
    /// `trip.part1.rar`, `trip.part2.rar`, with as many digits as the first of them has.
    Rar { digits: usize },
    /// `trip.rar`, `trip.r00`, `trip.r01`.
    OldRar,
    /// `trip.7z.001`, `trip.7z.002`: cut anywhere.
    Cut { digits: usize, kind: Kind },
    /// `trip.z01`, `trip.z02`, and the last one is `trip.zip`.
    Zip,
}

/// An archive that can have several parts.
#[derive(Clone, Debug, PartialEq)]
pub struct Parts {
    folder: PathBuf,
    /// What all parts are called, up to what tells them apart.
    name: String,
    naming: Naming,
}

impl Parts {
    /// Of any of its parts, with the number of that one: the first is 0. The last one of a ZIP archive has none.
    fn of(path: &Path) -> Option<(Self, Option<usize>)> {
        let (stem, ending) = path.file_name()?.to_str()?.rsplit_once('.')?;
        let ending = ending.to_lowercase();
        let number = |text: &str| text.parse().ok().filter(|_| text.bytes().all(|sign| sign.is_ascii_digit()));
        let parts = |name: &str, naming| Self { folder: path.with_file_name(""), name: name.to_owned(), naming };
        if ending == "rar" {
            let numbered = stem.rsplit_once('.').and_then(|(name, part)| {
                let digits = part.get(..4).filter(|word| word.eq_ignore_ascii_case("part")).and(part.get(4..))?;
                let number: usize = number(digits)?;
                Some((parts(name, Naming::Rar { digits: digits.len() }), Some(number.checked_sub(1)?)))
            });
            return Some(numbered.unwrap_or_else(|| (parts(stem, Naming::OldRar), Some(0))));
        }
        if ending == "zip" {
            return Some((parts(stem, Naming::Zip), None));
        }
        let digits = ending.trim_start_matches(|sign: char| sign.is_ascii_alphabetic());
        let count: usize = number(digits)?;
        match ending.strip_suffix(digits)?.as_bytes() {
            [] if digits.len() >= 3 => {
                let kind = Kind::named(Path::new(stem)).filter(|kind| kind.family() == Family::Archive)?;
                Some((parts(stem, Naming::Cut { digits: digits.len(), kind }), Some(count.checked_sub(1)?)))
            }
            [letter @ b'r'..=b'y'] if digits.len() == 2 => {
                Some((parts(stem, Naming::OldRar), Some(usize::from(letter - b'r') * 100 + count + 1)))
            }
            b"z" if digits.len() >= 2 => Some((parts(stem, Naming::Zip), Some(count.checked_sub(1)?))),
            _ => None,
        }
    }

    /// Where the part of this number should lie.
    pub fn part(&self, index: usize) -> PathBuf {
        let Self { folder, name, naming } = self;
        folder.join(match *naming {
            Naming::Rar { digits } => format!("{name}.part{:0digits$}.rar", index + 1),
            Naming::OldRar if index == 0 => format!("{name}.rar"),
            Naming::OldRar => format!("{name}.{}{:02}", char::from(b'r' + ((index - 1) / 100).min(8) as u8), (index - 1) % 100),
            Naming::Cut { digits, .. } => format!("{name}.{:0digits$}", index + 1),
            Naming::Zip => format!("{name}.z{:02}", index + 1),
        })
    }

    /// The part that stands for all of them.
    fn main(&self) -> PathBuf {
        if self.naming == Naming::Zip { self.last() } else { self.part(0) }
    }

    /// The part of a ZIP archive that has no number.
    pub fn last(&self) -> PathBuf {
        self.folder.join(format!("{}.zip", self.name))
    }

    /// The parts of the file, when it is one of several or can be the first of them.
    pub fn beside(path: &Path) -> Option<Self> {
        let (parts, number) = Self::of(path)?;
        let is_part = match parts.naming {
            Naming::Zip => is_zip(&parts.part(0)) || number.is_none() && count_before(path) > 0,
            // Archives of their own are sometimes called this way as well.
            Naming::Rar { .. } | Naming::OldRar => number == Some(0) || rar::is_later_part(path),
            Naming::Cut { .. } => true,
        };
        is_part.then_some(parts)
    }

    /// Those that are there, up to the first gap; and the first one that is not, when a later one is.
    pub fn there(&self) -> (Vec<PathBuf>, Option<PathBuf>) {
        /// More than any program makes.
        const MOST: usize = 10_000;
        let there: Vec<_> = (0..MOST).map(|index| self.part(index)).take_while(|path| path.is_file()).collect();
        let next = self.part(there.len());
        let has_later = (1..10).any(|more| self.part(there.len() + more).is_file());
        (there, Some(next).filter(|_| has_later))
    }

    pub fn is_cut_anywhere(&self) -> bool {
        matches!(self.naming, Naming::Cut { .. })
    }

    pub fn is_zip(&self) -> bool {
        self.naming == Naming::Zip
    }
}

fn is_zip(path: &Path) -> bool {
    let mut mark = [0; 4];
    // Some begin with a mark of their own that says that there are more.
    File::open(path).and_then(|mut file| file.read_exact(&mut mark)).is_ok()
        && [b"PK\x03\x04", b"PK\x07\x08", b"PK00"].contains(&&mark)
}

/// What the file belongs to, when its bytes alone cannot tell because it is a later part of an archive.
pub fn kind(path: &Path) -> Option<Kind> {
    let (parts, number) = Parts::of(path)?;
    match parts.naming {
        Naming::Cut { kind, .. } if number? > 0 => Kind::of(&parts.part(0)).ok().flatten().or(Some(kind)),
        Naming::Zip => Parts::beside(path).map(|_| Kind::Zip),
        _ => None,
    }
}

/// What the name of a part says. `trip.zip` and `trip.rar` say it with their endings already.
pub fn named(path: &Path) -> Option<Kind> {
    let (parts, number) = Parts::of(path)?;
    match parts.naming {
        Naming::Cut { kind, .. } => Some(kind),
        // Others end their files this way too.
        Naming::Zip => number.filter(|_| is_zip(&parts.part(0))).map(|_| Kind::Zip),
        Naming::OldRar if number? > 0 && !parts.part(0).is_file() => None,
        Naming::Rar { .. } | Naming::OldRar => Some(Kind::Rar),
    }
}

/// What the whole is called, without what tells its parts apart: `trip` of `trip.part2.rar` and of `trip.7z.001`.
pub fn stem(path: &Path) -> Option<PathBuf> {
    let (parts, number) = Parts::of(path)?;
    match parts.naming {
        Naming::Cut { .. } => Some(PathBuf::from(&parts.name)),
        Naming::Zip | Naming::OldRar if number.unwrap_or(0) == 0 => None,
        _ => Some(PathBuf::from(format!("{}.rar", parts.name))),
    }
}

/// Whether another file stands for this one: the archive is opened there, and all of its parts with it.
pub fn is_opened_with_another(path: &Path) -> bool {
    opened_with(path).is_some()
}

/// The file that stands for this part of an archive, when it is another one.
pub fn opened_with(path: &Path) -> Option<PathBuf> {
    let main = Parts::beside(path)?.main();
    (main.file_name() != path.file_name() && main.is_file()).then_some(main)
}

/// How much all parts weigh together.
pub fn weight(path: &Path) -> Option<u64> {
    let parts = Parts::beside(path)?;
    let mut files = parts.there().0;
    if parts.is_zip() {
        files.push(parts.last());
    }
    files.iter().map(|file| Some(file.metadata().ok()?.len())).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_knows_the_others() {
        for (name, number, others) in [
            ("trip.part1.rar", 0, ["trip.part1.rar", "trip.part2.rar", "trip.part100.rar"]),
            ("trip.Part02.RAR", 1, ["trip.part01.rar", "trip.part02.rar", "trip.part100.rar"]),
            ("trip.rar", 0, ["trip.rar", "trip.r00", "trip.r98"]),
            ("trip.r41", 42, ["trip.rar", "trip.r00", "trip.r98"]),
            ("trip.s00", 101, ["trip.rar", "trip.r00", "trip.r98"]),
            ("trip.7z.001", 0, ["trip.7z.001", "trip.7z.002", "trip.7z.100"]),
            ("trip.tar.gz.0007", 6, ["trip.tar.gz.0001", "trip.tar.gz.0002", "trip.tar.gz.0100"]),
            ("trip.z01", 0, ["trip.z01", "trip.z02", "trip.z100"]),
        ] {
            let (parts, found) = Parts::of(&Path::new("a").join(name)).unwrap();
            assert_eq!(found, Some(number), "{name}");
            assert_eq!([0, 1, 99].map(|index| parts.part(index)), others.map(|other| Path::new("a").join(other)), "{name}");
        }
        for name in ["trip", "trip.jpg", "film.mp4.001", "trip.2024", "trip.7z.01", "trip.001", "trip.mp3", "trip.z1", "trip.x1"]
        {
            assert_eq!(Parts::of(Path::new(name)), None, "{name}");
        }
        assert_eq!(Parts::of(Path::new("trip.part0.rar")).unwrap().0.naming, Naming::OldRar);
        assert_eq!(Parts::of(Path::new("trip.party.rar")).unwrap().0.naming, Naming::OldRar);
    }

    #[test]
    fn the_result_is_called_what_the_whole_is() {
        for (name, whole) in [
            ("trip.part2.rar", Some("trip.rar")),
            ("trip.r00", Some("trip.rar")),
            ("trip.7z.003", Some("trip.7z")),
            ("trip.tar.gz.001", Some("trip.tar.gz")),
            ("trip.z02", Some("trip.rar")),
            ("trip.rar", None),
            ("trip.zip", None),
        ] {
            assert_eq!(stem(Path::new(name)), whole.map(PathBuf::from), "{name}");
        }
    }
}
