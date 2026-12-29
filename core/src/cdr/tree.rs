//! The chunk tree. Every payload lies in a data file and the tree holds 16-byte references to it.

use std::rc::Rc;

use crate::cdr::bitmap;
use crate::cdr::record::Record;
use crate::error::{Error, Result};
use crate::vector::Image;

/// In place of a data file number: the payload, at most 8 bytes, follows its length.
const INLINE: u32 = u32::MAX;
/// What a version 17 tree calls itself.
const FORM: &[u8] = b"CDRH";

pub enum Node {
    List([u8; 4], Vec<Node>),
    Chunk([u8; 4], Vec<u8>),
    /// With its number. Its record is made only where it is packed, as there may be gigabytes of them.
    Picture(u32, Rc<Image>),
}

pub struct Content {
    pub root: Vec<u8>,
    /// Name and bytes, in the order the references count them.
    pub data_files: Vec<(String, Vec<u8>)>,
}

pub fn list(form: &[u8; 4], children: Vec<Node>) -> Node {
    Node::List(*form, children)
}

pub fn chunk(name: &[u8; 4], payload: Vec<u8>) -> Node {
    Node::Chunk(*name, payload)
}

/// Each data file takes the payloads of the nodes listed with its name.
pub fn pack(names: Vec<String>, nodes: &[(usize, Node)]) -> Result<Content> {
    let mut data_files: Vec<_> = names.into_iter().map(|name| (name, Vec::new())).collect();
    let mut tree = Vec::new();
    for (file, node) in nodes {
        put(node, *file, &mut data_files[*file].1, &mut tree)?;
    }
    let root = Record::default().bytes(b"RIFF").u32(size(tree.len() + 4)?).bytes(FORM).bytes(&tree).0;
    Ok(Content { root, data_files })
}

fn put(node: &Node, file: usize, payloads: &mut Vec<u8>, out: &mut Vec<u8>) -> Result<()> {
    match node {
        Node::List(form, children) => {
            out.extend_from_slice(b"LIST");
            let size_at = out.len();
            out.extend_from_slice(&[0; 4]);
            out.extend_from_slice(form);
            for child in children {
                put(child, file, payloads, out)?;
            }
            let length = size(out.len() - size_at - 4)?;
            out[size_at..size_at + 4].copy_from_slice(&length.to_le_bytes());
        }
        Node::Picture(id, image) => {
            let offset = payloads.len();
            bitmap::record(*id, image, payloads)?;
            let length = size(payloads.len() - offset)?;
            let head = Record::default().bytes(b"bmp ").u32(16).u32(file as u32);
            out.extend_from_slice(&head.u32(length).u32(size(offset)?).u32(0).0);
        }
        Node::Chunk(name, payload) => {
            let head = Record::default().bytes(name).u32(16);
            let reference = if payload.len() <= 8 {
                head.u32(INLINE).u32(payload.len() as u32).bytes(payload).zeros(8 - payload.len())
            } else {
                let offset = size(payloads.len())?;
                payloads.extend_from_slice(payload);
                head.u32(file as u32).u32(size(payload.len())?).u32(offset).u32(0)
            };
            out.extend_from_slice(&reference.0);
        }
    }
    Ok(())
}

fn size(length: usize) -> Result<u32> {
    u32::try_from(length).map_err(|_| Error::Unsupported("drawings over 4 GB".into()))
}
