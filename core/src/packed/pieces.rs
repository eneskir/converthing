//! Places in files, put together so that they read as one file.

use std::fs::File;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::os::windows::fs::FileExt;
use std::path::Path;
use std::sync::Arc;

use parcel::{Aes, Secret, Source};

pub fn refused(_: parcel::Refused) -> io::Error {
    io::Error::other("Windows did not open it")
}

/// Files that lie one behind the other.
pub struct Joined {
    /// Each with the place where it begins.
    files: Vec<(u64, File)>,
    length: u64,
}

impl Joined {
    pub fn new() -> Self {
        Self { files: Vec::new(), length: 0 }
    }

    /// Where the file begins now.
    pub fn add(&mut self, path: &Path) -> io::Result<u64> {
        let file = File::open(path)?;
        let start = self.length;
        self.length += file.metadata()?.len();
        self.files.push((start, file));
        Ok(start)
    }

    pub fn length(&self) -> u64 {
        self.length
    }

    /// Where each file begins.
    pub fn starts(&self) -> impl Iterator<Item = u64> {
        self.files.iter().map(|(start, _)| *start)
    }

    pub fn read_at(&self, into: &mut [u8], at: u64) -> io::Result<usize> {
        for (start, file) in self.files.iter().rev().skip_while(|(start, _)| *start > at) {
            // An empty file has the same beginning as the next one.
            let length = file.seek_read(into, at - start)?;
            if length > 0 || at >= self.length {
                return Ok(length);
            }
        }
        Ok(0)
    }

    /// As many bytes as there are, up to `length`.
    pub fn take(&self, at: u64, length: usize) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        Range { joined: self, start: 0, length: self.length, at }.take(length as u64).read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}

fn moved(at: u64, length: u64, to: SeekFrom) -> io::Result<u64> {
    let place = match to {
        SeekFrom::Start(place) => Some(place),
        SeekFrom::Current(by) => at.checked_add_signed(by),
        SeekFrom::End(by) => length.checked_add_signed(by),
    };
    place.ok_or_else(|| ErrorKind::InvalidInput.into())
}

/// A piece of the files.
pub struct Range<J> {
    joined: J,
    start: u64,
    length: u64,
    at: u64,
}

impl Range<Arc<Joined>> {
    pub fn new(joined: &Arc<Joined>, start: u64, length: u64) -> Self {
        Self { joined: joined.clone(), start, length, at: 0 }
    }

    pub fn whole(joined: &Arc<Joined>) -> Self {
        Self::new(joined, 0, joined.length)
    }
}

impl<J: std::ops::Deref<Target = Joined>> Read for Range<J> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let left = self.length.saturating_sub(self.at).min(into.len() as u64) as usize;
        let length = self.joined.read_at(&mut into[..left], self.start.saturating_add(self.at))?;
        self.at += length as u64;
        Ok(length)
    }
}

impl<J> Seek for Range<J> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.at = moved(self.at, self.length, to)?;
        Ok(self.at)
    }
}

/// Sources one behind the other.
#[derive(Default)]
pub struct Chain {
    /// Each with the place where it begins.
    links: Vec<(u64, Box<dyn Source>)>,
    length: u64,
    at: u64,
}

impl Chain {
    pub fn add(&mut self, link: impl Source + 'static, length: u64) {
        self.links.push((self.length, Box::new(link)));
        self.length += length;
    }

    pub fn hold(&mut self, bytes: Vec<u8>) {
        let length = bytes.len() as u64;
        self.add(io::Cursor::new(bytes), length);
    }

    pub fn length(&self) -> u64 {
        self.length
    }
}

impl Read for Chain {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let mut index = self.links.partition_point(|(start, _)| *start <= self.at).saturating_sub(1);
        while let Some((start, link)) = self.links.get_mut(index) {
            link.seek(SeekFrom::Start(self.at - *start))?;
            let end = self.links.get(index + 1).map_or(self.length, |(start, _)| *start);
            let left = end.saturating_sub(self.at).min(into.len() as u64) as usize;
            let length = if left > 0 { self.links[index].1.read(&mut into[..left])? } else { 0 };
            if length > 0 || left > 0 {
                self.at += length as u64;
                return Ok(length);
            }
            index += 1;
        }
        Ok(0)
    }
}

impl Seek for Chain {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.at = moved(self.at, self.length, to)?;
        Ok(self.at)
    }
}

/// What lies in a source that is closed with AES.
pub struct Opened<S> {
    closed: S,
    aes: Aes,
    /// What the first block hangs on.
    first: [u8; Aes::BLOCK],
    length: u64,
    at: u64,
    /// Opened bytes, and where they lie.
    block: Vec<u8>,
    block_at: u64,
}

impl<S: Read + Seek> Opened<S> {
    const LARGEST: u64 = 1 << 16;

    /// `length` tells how much of it counts: the last block is filled up.
    pub fn new(closed: S, length: u64, key: &Secret, first: [u8; Aes::BLOCK]) -> io::Result<Self> {
        let aes = Aes::new(&key.0, first).map_err(refused)?;
        Ok(Self { closed, aes, first, length, at: 0, block: Vec::new(), block_at: 0 })
    }

    fn turn(&mut self) -> io::Result<()> {
        const BLOCK: u64 = Aes::BLOCK as u64;
        let start = self.at / BLOCK * BLOCK;
        let goes_on = start == self.block_at + self.block.len() as u64;
        if !goes_on || start == 0 {
            let mut before = self.first;
            if start > 0 {
                self.closed.seek(SeekFrom::Start(start - BLOCK))?;
                self.closed.read_exact(&mut before)?;
            }
            self.aes.go_behind(before);
        }
        self.closed.seek(SeekFrom::Start(start))?;
        self.block.clear();
        self.block_at = start;
        self.closed.by_ref().take(Self::LARGEST).read_to_end(&mut self.block)?;
        self.block.truncate(self.block.len() / Aes::BLOCK * Aes::BLOCK);
        self.aes.open(&mut self.block).map_err(refused)
    }
}

impl<S: Read + Seek> Read for Opened<S> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let left = self.length.saturating_sub(self.at);
        if left == 0 || into.is_empty() {
            return Ok(0);
        }
        if !(self.block_at..self.block_at + self.block.len() as u64).contains(&self.at) {
            self.turn()?;
        }
        let there = self.block.get((self.at - self.block_at) as usize..).unwrap_or_default();
        let length = there.len().min(into.len()).min(usize::try_from(left).unwrap_or(usize::MAX));
        into[..length].copy_from_slice(&there[..length]);
        self.at += length as u64;
        Ok(length)
    }
}

impl<S> Seek for Opened<S> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.at = moved(self.at, self.length, to)?;
        Ok(self.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chain_reads_like_one_file_from_any_place() {
        let mut chain = Chain::default();
        for part in [&b"abc"[..], b"", b"defgh", b"i"] {
            chain.hold(part.to_vec());
        }
        let mut whole = String::new();
        chain.read_to_string(&mut whole).unwrap();
        assert_eq!((whole.as_str(), chain.length()), ("abcdefghi", 9));
        for at in 0..9 {
            chain.seek(SeekFrom::Start(at)).unwrap();
            let mut rest = String::new();
            chain.read_to_string(&mut rest).unwrap();
            assert_eq!(rest, whole[at as usize..]);
        }
        assert_eq!(chain.seek(SeekFrom::End(-2)).unwrap(), 7);
        assert!(chain.seek(SeekFrom::Current(-8)).is_err());
        chain.seek(SeekFrom::Start(50)).unwrap();
        assert_eq!(chain.read(&mut [0; 4]).unwrap(), 0);
    }

    #[test]
    fn closed_bytes_open_from_any_place() {
        // NIST SP 800-38A, F.2.2, with the last bytes left out as if they only filled the block.
        let text = |text: &str| -> Vec<u8> {
            text.as_bytes().chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()).collect()
        };
        let closed = text("7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2");
        let plain = &text("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51")[..29];
        let first = std::array::from_fn(|at| at as u8);
        let mut opened =
            Opened::new(io::Cursor::new(closed), 29, &Secret(text("2b7e151628aed2a6abf7158809cf4f3c")), first).unwrap();
        for at in [20, 3, 0, 16, 28, 29, 40] {
            opened.seek(SeekFrom::Start(at)).unwrap();
            let mut rest = Vec::new();
            opened.read_to_end(&mut rest).unwrap();
            assert_eq!(rest, plain[(at as usize).min(29)..]);
        }
    }
}
