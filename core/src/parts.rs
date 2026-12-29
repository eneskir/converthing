//! The parts of a document of Word or Excel, and how they are tied to each other.

use std::path::Path;
use std::{fs, io};

use crate::error::{Error, Result, damaged};
use crate::xml::{self, Element};
use crate::zip::Archive;

/// Large books of Excel have parts of some hundred megabytes.
const LARGEST: u64 = 2 << 30;
/// Of all parts together. A small file can be made to unpack to far more than any computer holds.
const LARGEST_OF_ALL: u64 = 4 << 30;

/// A file that is held in memory as a whole, as documents and tables are.
pub fn whole(path: &Path) -> Result<Vec<u8>> {
    if fs::metadata(path)?.len() > LARGEST {
        return Err(Error::Unsupported("documents of more than 2 GB".into()));
    }
    fs::read(path).map_err(|error| if error.kind() == io::ErrorKind::OutOfMemory { Error::NoMemory } else { error.into() })
}

/// Where a part points to.
pub struct Tie {
    pub id: String,
    /// The last word of its type, such as `worksheet`.
    pub kind: String,
    /// The name of another part, or an address outside of the document.
    pub target: String,
    pub is_outside: bool,
}

pub struct Parts {
    archive: Archive,
}

impl Parts {
    pub fn open(bytes: Vec<u8>) -> Result<Self> {
        Self::held(Archive::open(bytes)?, LARGEST_OF_ALL)
    }

    fn held(archive: Archive, most: u64) -> Result<Self> {
        if archive.unpacked() > most {
            return Err(Error::Unsupported("documents that unpack to more than 4 GB".into()));
        }
        Ok(Self { archive })
    }

    pub fn has(&self, name: &str) -> bool {
        self.archive.has(name)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.archive.names()
    }

    pub fn bytes(&self, name: &str) -> Result<Vec<u8>> {
        self.archive.read(name, LARGEST)
    }

    pub fn text(&self, name: &str) -> Result<String> {
        Ok(xml::text_of(&self.bytes(name)?))
    }

    pub fn element(&self, name: &str) -> Result<Element> {
        Element::read(&self.text(name)?)
    }

    /// The part that everything else hangs on.
    pub fn main(&self, usual: &str) -> Result<String> {
        let found = self.ties("")?.into_iter().find(|tie| tie.kind == "officeDocument").map(|tie| tie.target);
        match found.filter(|name| self.has(name)).or_else(|| Some(usual.to_owned()).filter(|name| self.has(name))) {
            Some(name) => Ok(name),
            None => damaged(format!("{usual} is missing")),
        }
    }

    /// What a part is tied to; the whole document has no name.
    pub fn ties(&self, part: &str) -> Result<Vec<Tie>> {
        let (folder, file) = part.rsplit_once('/').unwrap_or(("", part));
        let name = format!("{folder}/_rels/{file}.rels");
        if !self.has(&name) {
            return Ok(Vec::new());
        }
        let tie = |element: &Element| {
            let is_outside = element.get("TargetMode") == Some("External");
            let target = element.get("Target")?;
            Some(Tie {
                id: element.get("Id")?.to_owned(),
                kind: element.get("Type")?.rsplit('/').next()?.to_owned(),
                target: if is_outside { target.to_owned() } else { resolved(folder, target) },
                is_outside,
            })
        };
        Ok(self.element(&name)?.children().filter_map(tie).collect())
    }
}

/// The name of a part as seen from a folder.
pub fn resolved(folder: &str, target: &str) -> String {
    let from = if target.starts_with('/') { "" } else { folder };
    let mut names: Vec<&str> = Vec::new();
    for name in from.split('/').chain(target.split('/')) {
        match name {
            "" | "." => {}
            ".." => drop(names.pop()),
            name => names.push(name),
        }
    }
    names.join("/")
}

pub const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
pub const TIES: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// What is in the list of ties beside a part: each with its number, the last word of its type and its target.
pub fn ties_of<'a>(ties: impl IntoIterator<Item = (usize, &'a str, &'a str)>) -> String {
    const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    let mut out = format!("{HEAD}<Relationships xmlns=\"{PACKAGE}\">");
    for (number, kind, target) in ties {
        let kind =
            if kind == "core-properties" { format!("{PACKAGE}/metadata/core-properties") } else { format!("{TIES}/{kind}") };
        let is_outside = kind.ends_with("/hyperlink");
        let mode = if is_outside { " TargetMode=\"External\"" } else { "" };
        out += &format!("<Relationship Id=\"rId{number}\" Type=\"{kind}\" Target=\"{}\"{mode}/>", xml::quoted(target));
    }
    out + "</Relationships>"
}

/// What the document says of itself.
pub fn core_properties(title: &str, author: &str, language: &str) -> String {
    let told = |name: &str, what: &str| {
        if what.is_empty() { String::new() } else { format!("<dc:{name}>{}</dc:{name}>", xml::escaped(what)) }
    };
    format!(
        "{HEAD}<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>{}</dc:title>{}{}</cp:coreProperties>",
        xml::escaped(title),
        told("creator", author),
        told("language", language)
    )
}

pub const APP: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
<Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/extended-properties\"><Application>Converthing</Application></Properties>";

const NOTE: &str = "Converthing";

/// A property that programs keep, by which the document remembers what it was made of.
pub fn note_properties(note: &str) -> String {
    format!(
        "{HEAD}<Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/custom-properties\" \
         xmlns:vt=\"http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes\">\
         <property fmtid=\"{{D5CDD505-2E9C-101B-9397-08002B2CF9AE}}\" pid=\"2\" name=\"{NOTE}\"><vt:lpwstr>{}</vt:lpwstr></property>\
         </Properties>",
        xml::escaped(note)
    )
}

impl Parts {
    /// Its title, its author and its language, as far as it tells them.
    pub fn about(&self) -> [String; 3] {
        let ties = self.ties("").unwrap_or_default();
        let core = ties.iter().find(|tie| tie.kind == "core-properties").and_then(|tie| self.element(&tie.target).ok());
        let told = |name: &str| core.as_ref().and_then(|core| core.child(name)).map(|child| child.text().trim().to_owned());
        ["title", "creator", "language"].map(|name| told(name).unwrap_or_default())
    }

    pub fn note(&self) -> Option<String> {
        let tie = self.ties("").ok()?.into_iter().find(|tie| tie.kind == "custom-properties")?;
        let properties = self.element(&tie.target).ok()?;
        properties.children().find(|property| property.get("name") == Some(NOTE)).map(Element::text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_unpacks_to_too_much_is_not_opened() {
        let mut zip = crate::zip::Writer::new(io::Cursor::new(Vec::new()));
        zip.store("a", &[0; 1000]).unwrap();
        zip.store("b", &[0; 1000]).unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        let open = |most| Parts::held(Archive::open(bytes.clone()).unwrap(), most);
        assert!(open(2000).is_ok());
        assert!(matches!(open(1999), Err(Error::Unsupported(_))));
    }

    #[test]
    fn targets_are_found_from_where_they_are_named() {
        for (folder, target, name) in [
            ("xl", "worksheets/sheet1.xml", "xl/worksheets/sheet1.xml"),
            ("xl/worksheets", "../media/a.png", "xl/media/a.png"),
            ("xl", "/xl/styles.xml", "xl/styles.xml"),
            ("", "./word/document.xml", "word/document.xml"),
            ("a", "../../../b", "b"),
        ] {
            assert_eq!(resolved(folder, target), name);
        }
    }
}
