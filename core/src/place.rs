//! Gives finished files their names.

use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use std::{io, thread};

use crate::error::{Error, Result};

/// Gives the file at `part` its name, but never that of a file that is there.
pub fn put(part: &Path, path: &Path) -> io::Result<()> {
    // A rename replaces what it finds, so the name is taken first.
    drop(File::create_new(path)?);
    let put = put_over(part, path);
    if put.is_err() {
        let _ = fs::remove_file(path);
    }
    put
}

/// Gives the file at `part` its name, in the place of any file that has it.
pub fn put_over(part: &Path, path: &Path) -> io::Result<()> {
    patiently(|| fs::rename(part, path))
}

const TRIES: usize = 20;
const PAUSE: Duration = Duration::from_millis(100);

/// The file explorer and virus scanners hold a new file for a moment.
pub fn patiently(act: impl Fn() -> io::Result<()>) -> io::Result<()> {
    const HELD: [i32; 2] = [5, 32];
    for _ in 1..TRIES {
        match act() {
            Err(error) if error.raw_os_error().is_some_and(|code| HELD.contains(&code)) => thread::sleep(PAUSE),
            done => return done,
        }
    }
    act()
}

fn origin(path: &Path) -> PathBuf {
    let mut path = path.as_os_str().to_owned();
    path.push(":Zone.Identifier");
    path.into()
}

/// What Windows noted beside a file that came from the internet, to warn of it later.
pub fn origin_of(path: &Path) -> Option<Vec<u8>> {
    fs::read(origin(path)).ok()
}

/// Disks that cannot keep such a note have no warnings either.
pub fn write_origin(path: &Path, note: &[u8]) {
    let _ = fs::write(origin(path), note);
}

/// A file, or a folder of files, that goes away again unless it gets its real name. The open file keeps other programs from
/// taking it for one that was left behind.
pub struct Part(pub PathBuf, Option<File>);

impl Part {
    pub fn of(path: &Path) -> Result<Self> {
        Self::made(path, |part| OpenOptions::new().write(true).create_new(true).open(part))
    }

    pub fn folder(path: &Path) -> Result<Self> {
        Self::made(path, |part| {
            fs::create_dir(part)?;
            OpenOptions::new().read(true).custom_flags(EVEN_A_FOLDER).open(part)
        })
    }

    /// The name says whose it is. What has it already comes from a program that was ended in the middle and goes away, but
    /// not while one still works on it.
    fn made(path: &Path, make: impl Fn(&Path) -> io::Result<File>) -> Result<Self> {
        let mut part = path.with_added_extension("converthing.part");
        for number in 2.. {
            if is_free(&part) {
                remove(&part);
            }
            match make(&part) {
                // Windows says «access denied» for a file with the name of a folder.
                Err(_) if part.exists() => {
                    part = path.with_added_extension(format!("converthing.{number}.part"));
                }
                made => return Ok(Self(part, Some(made?))),
            }
        }
        Err(Error::OutputExists(part.display().to_string()))
    }

    /// It alone, or all files in it, also those deeper inside.
    pub fn files(&self) -> io::Result<Vec<PathBuf>> {
        if !self.0.is_dir() {
            return Ok(vec![self.0.clone()]);
        }
        let (mut files, mut folders) = (Vec::new(), vec![self.0.clone()]);
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder)? {
                let entry = entry?;
                if entry.file_type()?.is_dir() { folders.push(entry.path()) } else { files.push(entry.path()) }
            }
        }
        Ok(files)
    }

    pub fn length(&self) -> Result<u64> {
        self.files()?.iter().map(|file| Ok(fs::metadata(file)?.len())).sum()
    }

    /// Puts its files into a folder that is there. What else lies there stays, and if one of them cannot get its place, all
    /// that was there before is there again.
    fn join(&self, folder: &Path) -> Result<()> {
        let before = Self::folder(&folder.with_added_extension("before"))?;
        let mut done: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
        for (number, file) in self.files()?.into_iter().enumerate() {
            let target = folder.join(file.strip_prefix(&self.0).unwrap_or(&file));
            let old = target.exists().then(|| before.0.join(number.to_string()));
            let put = (|| {
                fs::create_dir_all(target.parent().unwrap_or(folder))?;
                if target.is_dir() {
                    return Err(Error::OutputExists(target.display().to_string()));
                }
                old.iter().try_for_each(|old| put_over(&target, old))?;
                done.push((target.clone(), old));
                Ok(put_over(&file, &target)?)
            })();
            if put.is_err() {
                for (target, old) in done.into_iter().rev() {
                    let _ = old.map_or_else(|| fs::remove_file(&target), |old| put_over(&old, &target));
                }
                return put;
            }
        }
        Ok(())
    }

    pub fn finish(mut self, path: &Path, may_replace: bool) -> Result<()> {
        self.1 = None;
        if self.0.is_dir() {
            if !path.exists() {
                return Ok(patiently(|| fs::rename(&self.0, path))?);
            }
            if !may_replace || !path.is_dir() {
                return Err(Error::OutputExists(path.display().to_string()));
            }
            return self.join(path);
        }
        let put = if may_replace { put_over } else { put };
        put(&self.0, path).map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => Error::OutputExists(path.display().to_string()),
            _ => error.into(),
        })
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        self.1 = None;
        remove(&self.0);
    }
}

/// Windows opens a folder only when asked for with this.
const EVEN_A_FOLDER: u32 = 0x200_0000;

fn remove(path: &Path) {
    let _ = if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
}

/// Takes away what a program that was ended in the middle left among the temporary files. Their names hold the number of that
/// program, so none is met again by itself. What is young or still held stays.
pub fn sweep(folder: &Path) {
    const OLD: Duration = Duration::from_secs(60 * 60);
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let is_ours = name
            .to_str()
            .is_some_and(|name| name.starts_with("converthing-") && name.contains(".converthing.") && name.ends_with(".part"));
        let is_old = || {
            let changed = entry.metadata().and_then(|told| told.modified()).ok();
            changed.and_then(|time| SystemTime::now().duration_since(time).ok()).is_some_and(|age| age > OLD)
        };
        if is_ours && is_old() && is_free(&entry.path()) {
            remove(&entry.path());
        }
    }
}

/// Only what nobody holds opens for one alone.
fn is_free(path: &Path) -> bool {
    OpenOptions::new().read(true).share_mode(0).custom_flags(EVEN_A_FOLDER).open(path).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_came_meanwhile_stays() {
        let folder = std::env::temp_dir().join(format!("converter-place-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let [part, path] = ["film.mp4.part", "film.mp4"].map(|name| folder.join(name));
        fs::write(&part, "result").unwrap();
        fs::write(&path, "of somebody").unwrap();
        assert_eq!(put(&part, &path).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&path).unwrap(), "of somebody");
        fs::remove_file(&path).unwrap();
        put(&part, &path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "result");
        fs::remove_file(&path).unwrap();
        assert!(put(&part, &path).is_err());
        assert!(!path.exists(), "a name without a file stays free");

        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_folder_gets_all_results_or_none() {
        let folder = std::env::temp_dir().join(format!("converter-join-{}", std::process::id()));
        fs::create_dir_all(folder.join("pages")).unwrap();
        let of = |name: &str| folder.join("pages").join(name);
        ["1.png", "2.png", "notes.txt"].iter().for_each(|name| fs::write(of(name), "old").unwrap());
        let made = || {
            let part = Part::folder(&folder.join("pages")).unwrap();
            ["1.png", "2.png", "3.png"].iter().for_each(|name| fs::write(part.0.join(name), "new").unwrap());
            part
        };
        let now = || ["1.png", "2.png", "3.png", "notes.txt"].map(|name| fs::read_to_string(of(name)).ok());
        let [old, new] = ["old", "new"].map(|text| Some(text.to_owned()));

        let held = OpenOptions::new().read(true).share_mode(1).open(of("2.png")).unwrap();
        assert!(made().finish(&folder.join("pages"), true).is_err());
        drop(held);
        assert_eq!(now(), [old.clone(), old.clone(), None, old.clone()]);
        made().finish(&folder.join("pages"), true).unwrap();
        assert_eq!(now(), [new.clone(), new.clone(), new, old]);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1, "nothing else is left");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn what_ended_programs_left_is_swept_away() {
        let folder = std::env::temp_dir().join(format!("converter-sweep-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let old = |name: &str| {
            let file = File::create(folder.join(name)).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(2 * 60 * 60)).unwrap();
        };
        old("converthing-1-2.bmp.converthing.part");
        old("film.mp4.converthing.part");
        old("converthing-notes.txt");
        fs::write(folder.join("converthing-1-3.bmp.converthing.part"), "young").unwrap();
        let held = Part::of(&folder.join("converthing-1-4.bmp")).unwrap();
        held.1.as_ref().unwrap().set_modified(SystemTime::now() - Duration::from_secs(2 * 60 * 60)).unwrap();

        sweep(&folder);
        let mut left: Vec<_> = fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        left.sort();
        let stay = ["converthing-1-3.bmp.converthing.part", "converthing-1-4.bmp.converthing.part", "converthing-notes.txt"];
        assert_eq!(left, [&stay[..], &["film.mp4.converthing.part"]].concat());
        drop(held);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn only_what_nobody_works_on_goes_away() {
        let folder = std::env::temp_dir().join(format!("converter-part-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let named = |name: &str| folder.join(name);
        let path = named("film.mp4");
        fs::write(named("film.mp4.part"), "of a browser").unwrap();
        fs::write(named("film.mp4.converthing.part"), "left behind").unwrap();
        fs::create_dir(named("film.mp4.converthing.2.part")).unwrap();
        fs::write(named("film.mp4.converthing.2.part/page.jpg"), "left behind").unwrap();

        let (one, two) = (Part::of(&path).unwrap(), Part::folder(&path).unwrap());
        assert_eq!([&one.0, &two.0], [&named("film.mp4.converthing.part"), &named("film.mp4.converthing.2.part")]);
        fs::write(&one.0, "one").unwrap();
        fs::write(two.0.join("page.jpg"), "two").unwrap();
        let third = Part::of(&path).unwrap();
        assert_eq!(third.0, named("film.mp4.converthing.3.part"));
        assert_eq!([one.length().unwrap(), two.length().unwrap()], [3, 3], "both are still there");
        fs::write(named("better"), "best").unwrap();
        fs::rename(named("better"), &one.0).unwrap();

        drop(third);
        one.finish(&path, false).unwrap();
        two.finish(&named("pages"), false).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "best");
        let mut left: Vec<_> = fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        left.sort();
        assert_eq!(left, ["film.mp4", "film.mp4.part", "pages"]);
        fs::remove_dir_all(folder).unwrap();
    }
}
