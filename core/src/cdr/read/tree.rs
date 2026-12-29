//! The tree of chunks in a CorelDRAW file, whichever way its version packs it.

use std::io::Read;

use flate2::read::ZlibDecoder;

use crate::error::{Error, Result, damaged};
use crate::zip::Archive;

const LARGEST: u64 = 1 << 31;
const DEEPEST: usize = 200;
const INLINE: u32 = u32::MAX;

/// A part of one of the blocks.
#[derive(Clone, Copy, Debug)]
pub struct Span {
    block: usize,
    start: usize,
    end: usize,
}

#[derive(Debug)]
pub enum Node {
    List([u8; 4], Vec<Self>),
    Leaf([u8; 4], Span),
}

pub struct Tree {
    blocks: Vec<Vec<u8>>,
    /// The files that the leaves name, as blocks; none in versions that keep all in one place.
    files: Vec<usize>,
    pub nodes: Vec<Node>,
    /// Times 100.
    pub version: u32,
}

pub fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    bytes.get(at..at.checked_add(4)?).map(|part| u32::from_le_bytes([part[0], part[1], part[2], part[3]]))
}

pub fn i32_at(bytes: &[u8], at: usize) -> Option<i32> {
    u32_at(bytes, at).map(u32::cast_signed)
}

pub fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    bytes.get(at..at.checked_add(2)?).map(|part| u16::from_le_bytes([part[0], part[1]]))
}

pub fn f64_at(bytes: &[u8], at: usize) -> Option<f64> {
    let part = bytes.get(at..at.checked_add(8)?)?;
    Some(f64::from_le_bytes(part.try_into().ok()?)).filter(|number| number.is_finite())
}

impl Tree {
    pub fn open(bytes: Vec<u8>) -> Result<Self> {
        let mut tree = Self { blocks: Vec::new(), files: Vec::new(), nodes: Vec::new(), version: 0 };
        let root = if bytes.starts_with(b"PK") { tree.unpack(bytes)? } else { bytes };
        let form = root.get(8..12).filter(|_| root.starts_with(b"RIFF"));
        let Some([b'C' | b'c', b'D' | b'd', b'R' | b'r', mark]) = form else {
            return damaged("it is no CorelDRAW drawing");
        };
        tree.version = match mark {
            b'1'..=b'9' => u32::from(mark - b'0') * 100,
            b'A'..=b'Z' => u32::from(mark - b'A' + 10) * 100,
            _ => 300,
        };
        if tree.version < 700 {
            return Err(Error::Unsupported("CorelDRAW files of before version 7".into()));
        }
        let end = root.len();
        tree.blocks.insert(0, root);
        tree.files.iter_mut().for_each(|file| *file += 1);
        tree.nodes = tree.list(0, 12, end, None, 0)?;
        Ok(tree)
    }

    /// The tree itself, with the files it names put into blocks.
    fn unpack(&mut self, bytes: Vec<u8>) -> Result<Vec<u8>> {
        let archive = Archive::open(bytes)?;
        if archive.unpacked() > LARGEST {
            return damaged("the drawing is larger than it can be");
        }
        let root = ["content/root.dat", "content/riffData.cdr"].into_iter().find(|name| archive.has(name));
        let Some(root) = root else { return damaged("the drawing is not in the file") };
        if archive.has("content/dataFileList.dat") {
            let list = archive.read("content/dataFileList.dat", LARGEST)?;
            for name in String::from_utf8_lossy(&list).lines().map(str::trim).filter(|name| !name.is_empty()) {
                self.files.push(self.blocks.len());
                self.blocks.push(archive.read(&format!("content/data/{name}"), LARGEST)?);
            }
        }
        archive.read(root, LARGEST)
    }

    /// The chunks from `at` to `end`. In a packed part the lengths stand in a table of their own.
    fn list(&mut self, block: usize, mut at: usize, end: usize, lengths: Option<&[u32]>, depth: usize) -> Result<Vec<Node>> {
        if depth > DEEPEST {
            return damaged("its parts lie too deep in each other");
        }
        let mut nodes = Vec::new();
        while at + 8 <= end {
            let bytes = &self.blocks[block];
            let (Some(name), Some(length)) = (bytes.get(at..at + 4), u32_at(bytes, at + 4)) else { break };
            let name = [name[0], name[1], name[2], name[3]];
            let length = match lengths {
                Some(lengths) => lengths.get(length as usize).copied().unwrap_or(0),
                None => length,
            } as usize;
            let (start, stop) = (at + 8, (at + 8).saturating_add(length).min(end));
            at = stop + (length & 1);
            if name != *b"LIST" && name != *b"RIFF" {
                nodes.push(Node::Leaf(name, self.span(block, start, stop)));
                continue;
            }
            let Some(form) = bytes.get(start..start + 4) else { break };
            let form = [form[0], form[1], form[2], form[3]];
            if form == *b"cmpr" {
                nodes.extend(self.packed(block, start + 4, stop, depth)?);
            } else if form == *b"stlt" {
                // It calls itself a list and holds numbers.
                nodes.push(Node::Leaf(form, Span { block, start: start + 4, end: stop }));
            } else {
                nodes.push(Node::List(form, self.list(block, start + 4, stop, lengths, depth + 1)?));
            }
        }
        Ok(nodes)
    }

    /// The chunks of a packed part: 16 bytes, a mark of 8, the chunks, a mark again, and the lengths of all chunks.
    fn packed(&mut self, block: usize, start: usize, end: usize, depth: usize) -> Result<Vec<Node>> {
        const HEAD: usize = 16;
        const MARK: &[u8] = b"CPng\x01\0\x04\0";
        let bytes = self.blocks[block].get(start..end).unwrap_or_default();
        let unpacked = |at: usize| -> Option<(Vec<u8>, usize)> {
            let rest = bytes.get(at..)?.strip_prefix(MARK)?;
            let (mut out, mut decoder) = (Vec::new(), ZlibDecoder::new(rest));
            decoder.by_ref().take(LARGEST).read_to_end(&mut out).ok()?;
            Some((out, at + MARK.len() + usize::try_from(decoder.total_in()).ok()?))
        };
        let Some((chunks, after)) = unpacked(HEAD) else { return damaged("a packed part cannot be opened") };
        let Some((table, _)) = unpacked(after) else { return damaged("the lengths of a packed part are missing") };
        let lengths: Vec<u32> = table.chunks_exact(4).filter_map(|part| u32_at(part, 0)).collect();
        let (block, end) = (self.blocks.len(), chunks.len());
        self.blocks.push(chunks);
        self.list(block, 0, end, Some(&lengths), depth + 1)
    }

    /// Where the bytes of a leaf lie. Newer versions keep them in files of their own.
    fn span(&self, block: usize, start: usize, end: usize) -> Span {
        let own = Span { block, start, end };
        if self.files.is_empty() || block != 0 {
            return own;
        }
        let bytes = &self.blocks[block];
        let (Some(file), Some(length)) = (u32_at(bytes, start), u32_at(bytes, start + 4)) else { return own };
        let length = length as usize;
        if file == INLINE {
            return Span { block, start: start + 8, end: (start + 8 + length).min(end) };
        }
        match (self.files.get(file as usize), u32_at(bytes, start + 8)) {
            (Some(&block), Some(offset)) if end - start == 16 => {
                let start = offset as usize;
                Span { block, start, end: start.saturating_add(length) }
            }
            _ => own,
        }
    }

    pub fn bytes(&self, span: Span) -> &[u8] {
        self.blocks[span.block].get(span.start..span.end).unwrap_or_default()
    }
}

/// The first list of this name.
pub fn list<'a>(nodes: &'a [Node], name: &[u8; 4]) -> &'a [Node] {
    lists(nodes, name).next().unwrap_or_default()
}

pub fn lists<'a>(nodes: &'a [Node], name: &[u8; 4]) -> impl Iterator<Item = &'a [Node]> {
    nodes.iter().filter_map(move |node| match node {
        Node::List(form, children) if form == name => Some(&children[..]),
        _ => None,
    })
}

pub fn leaves(nodes: &[Node], name: &[u8; 4]) -> impl Iterator<Item = Span> {
    nodes.iter().filter_map(move |node| match node {
        Node::Leaf(form, span) if form == name => Some(*span),
        _ => None,
    })
}
