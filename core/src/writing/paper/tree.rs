//! What the parts of a page mean: programs that read aloud, search or copy go by it.

use std::io::{self, Write};

use crate::pdf::{Id, Writer, put_string};

/// The number of an element.
pub type Node = usize;

/// A place in an element that words and pictures on pages belong to.
pub type Slot = usize;

enum Kid {
    Node(Node),
    Slot(Slot),
}

struct Element {
    kind: &'static str,
    parent: Node,
    kids: Vec<Kid>,
    /// More of its entries.
    more: Vec<u8>,
    /// Whether it says something even when nothing is in it, as the cells of a table do.
    is_kept: bool,
}

struct Held {
    owner: Node,
    /// Pages and the numbers that marks have there.
    marks: Vec<(usize, usize)>,
    /// Links on the pages.
    links: Vec<Id>,
}

pub struct Tree {
    elements: Vec<Element>,
    slots: Vec<Held>,
}

/// A text as PDF wants it outside of pages.
pub fn put_text(text: &str, out: &mut Vec<u8>) {
    if text.is_ascii() {
        return put_string(text.as_bytes(), out);
    }
    let units = std::iter::once(0xFEFF).chain(text.encode_utf16());
    put_string(&units.flat_map(u16::to_be_bytes).collect::<Vec<_>>(), out);
}

impl Tree {
    pub const ROOT: Node = 0;

    pub fn new() -> Self {
        let root = Element { kind: "Document", parent: 0, kids: Vec::new(), more: Vec::new(), is_kept: true };
        Self { elements: vec![root], slots: Vec::new() }
    }

    pub fn node(&mut self, parent: Node, kind: &'static str) -> Node {
        let node = self.elements.len();
        self.elements.push(Element { kind, parent, kids: Vec::new(), more: Vec::new(), is_kept: false });
        self.elements[parent].kids.push(Kid::Node(node));
        node
    }

    pub fn slot(&mut self, owner: Node) -> Slot {
        let slot = self.slots.len();
        self.slots.push(Held { owner, marks: Vec::new(), links: Vec::new() });
        self.elements[owner].kids.push(Kid::Slot(slot));
        slot
    }

    pub fn keep(&mut self, node: Node) {
        self.elements[node].is_kept = true;
    }

    pub fn say(&mut self, node: Node, entries: &str) {
        self.elements[node].more.extend(entries.as_bytes());
    }

    /// What is said in place of a picture.
    pub fn describe(&mut self, node: Node, words: &str) {
        self.elements[node].more.extend(b"/Alt");
        put_text(words, &mut self.elements[node].more);
    }

    /// Notes where the slot is marked, and tells what kind its element is of.
    pub fn mark(&mut self, slot: Slot, page: usize, number: usize) -> &'static str {
        self.slots[slot].marks.push((page, number));
        self.elements[self.slots[slot].owner].kind
    }

    pub fn link(&mut self, slot: Slot, link: Id) {
        self.slots[slot].links.push(link);
    }

    /// Writes the elements. `marks` has the slot of every mark of each page, and `links` the slot of every link, both by
    /// their numbers.
    pub fn write<W: Write>(
        &self,
        writer: &mut Writer<W>,
        root: Id,
        pages: &[Id],
        marks: &[Vec<Slot>],
        links: &[Slot],
    ) -> io::Result<()> {
        let mut is_said: Vec<bool> = self.elements.iter().map(|element| element.is_kept).collect();
        for slot in self.slots.iter().filter(|slot| !slot.marks.is_empty() || !slot.links.is_empty()) {
            is_said[slot.owner] = true;
        }
        for (at, element) in self.elements.iter().enumerate().skip(1).rev() {
            is_said[element.parent] |= is_said[at];
        }
        let ids: Vec<Option<Id>> = is_said.iter().map(|said| said.then(|| writer.reserve())).collect();
        for (element, id) in self.elements.iter().zip(&ids) {
            if let Some(id) = *id {
                writer.fill(id, self.entry(element, root, &ids, pages))?;
            }
        }
        let id_of = |slot: &Slot| ids[self.slots[*slot].owner].unwrap_or(root);
        let mut numbers = String::new();
        for (page, slots) in marks.iter().enumerate() {
            let list: Vec<String> = slots.iter().map(|slot| format!("{} 0 R", id_of(slot))).collect();
            let list = writer.object(format!("[{}]", list.join(" ")))?;
            numbers += &format!("{page} {list} 0 R ");
        }
        for (number, slot) in links.iter().enumerate() {
            numbers += &format!("{} {} 0 R ", pages.len() + number, id_of(slot));
        }
        let top = ids[Self::ROOT].unwrap_or(root);
        let next = pages.len() + links.len();
        writer.fill(root, format!("<</Type/StructTreeRoot/K {top} 0 R/ParentTree<</Nums[{numbers}]>>/ParentTreeNextKey {next}>>"))
    }

    fn entry(&self, element: &Element, root: Id, ids: &[Option<Id>], pages: &[Id]) -> Vec<u8> {
        let parent = if element.kind == "Document" { root } else { ids[element.parent].unwrap_or(root) };
        // Most have marks on one page only, which then need no page of their own.
        let page = element.kids.iter().find_map(|kid| match kid {
            Kid::Slot(slot) => self.slots[*slot].marks.first().map(|(page, _)| *page),
            Kid::Node(_) => None,
        });
        let mut kids = String::new();
        for kid in &element.kids {
            match kid {
                Kid::Node(node) => kids += &ids[*node].map_or(String::new(), |id| format!("{id} 0 R ")),
                Kid::Slot(slot) => {
                    for (at, number) in &self.slots[*slot].marks {
                        kids += &if Some(*at) == page {
                            format!("{number} ")
                        } else {
                            format!("<</Type/MCR/Pg {} 0 R/MCID {number}>>", pages[*at])
                        };
                    }
                    for link in &self.slots[*slot].links {
                        kids += &format!("<</Type/OBJR/Obj {link} 0 R>>");
                    }
                }
            }
        }
        let mut out = format!("<</Type/StructElem/S/{}/P {parent} 0 R", element.kind).into_bytes();
        out.extend(&element.more);
        if let Some(page) = page {
            out.extend(format!("/Pg {} 0 R", pages[page]).as_bytes());
        }
        if !kids.is_empty() {
            out.extend(format!("/K[{}]", kids.trim_end()).as_bytes());
        }
        out.extend(b">>");
        out
    }
}
