//! Books for reading programs, by the published standard (EPUB 3.3), with the table of contents that older programs ask for.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{Seek, Write};
use std::rc::Rc;

use super::page::{self, Sheet};
use super::picture::{Picture, name_of, without_percent};
use super::web::{self, Names, is_mostly_turned};
use super::{Block, Document, What, plain};
use crate::error::{Error, Result, damaged};
use crate::html;
use crate::kind::Kind;
use crate::parts::{Parts, resolved};
use crate::xml::{Element, escaped, quoted};
use crate::zip::Writer as Zip;

const LOCKED: &str = "books that are locked by their shop";

/// Reading programs have margins and letters of their own.
const LOOKS: &str = "\
h1, h2, h3, h4, h5, h6 { line-height: 1.25; }
img { max-width: 100%; height: auto; }
table { border-collapse: collapse; margin: 1em 0; }
th, td { border: 1px solid #888; padding: .2em .5em; vertical-align: top; }
pre { white-space: pre-wrap; font-size: .85em; }
blockquote { margin: 1em 1.5em; }
";

/// Reads a book chapter by chapter, in the order in which it is read.
pub fn read(bytes: Vec<u8>) -> Result<Document> {
    let parts = Parts::open(bytes)?;
    if is_locked(&parts) {
        return Err(Error::Unsupported(LOCKED.into()));
    }
    let named = parts.element("META-INF/container.xml").ok();
    let named = named.as_ref().and_then(|container| container.find("rootfile")).and_then(|file| file.get("full-path"));
    let book = match named.map(without_percent).filter(|name| parts.has(name)) {
        Some(name) => name,
        None => match parts.names().find(|name| name.ends_with(".opf")) {
            Some(name) => name.to_owned(),
            None => return damaged("the list of its chapters is missing"),
        },
    };
    let package = parts.element(&book)?;
    let folder = book.rsplit_once('/').map_or("", |(folder, _)| folder);
    let mut document = Document::default();
    if let Some(about) = package.child("metadata") {
        let told = |name: &str| about.child(name).map(|child| child.text().trim().to_owned()).unwrap_or_default();
        (document.title, document.author) = (told("title"), told("creator"));
        document.language = Some(told("language")).filter(|language| language != "und").unwrap_or_default();
    }
    let list = package.child("manifest").into_iter().flat_map(Element::children);
    let files: HashMap<&str, (String, &Element)> =
        list.filter_map(|item| Some((item.get("id")?, (resolved(folder, &without_percent(item.get("href")?)), item)))).collect();
    document.cover = cover(&package, &files).and_then(|name| Picture::of(parts.bytes(name).ok()?));
    let order = package.child("spine").into_iter().flat_map(Element::children).filter_map(|item| files.get(item.get("idref")?));
    let mut has_chapters = false;
    for (name, item) in order {
        let is_contents = item.get("properties").is_some_and(|says| says.split(' ').any(|word| word == "nav"));
        // A missing chapter is no reason to lose the others.
        let Ok(bytes) = parts.bytes(name).map(|bytes| html::text_of(&bytes)) else { continue };
        if is_contents {
            continue;
        }
        has_chapters = true;
        document = chapter(document, &|name| parts.bytes(name).ok(), name, &bytes);
    }
    if !has_chapters {
        return Err(Error::Lacks("text"));
    }
    document.settle();
    Ok(document)
}

/// The picture that a book names as its cover, as newer books and as older ones do it.
fn cover<'a>(package: &Element, files: &'a HashMap<&str, (String, &Element)>) -> Option<&'a str> {
    let is_cover = |item: &Element| item.get("properties").is_some_and(|says| says.split(' ').any(|word| word == "cover-image"));
    let newer = || files.values().find(|(_, item)| is_cover(item));
    let older = || {
        let mut told = package.child("metadata")?.children().filter(|told| told.is("meta"));
        files.get(told.find(|told| told.get("name") == Some("cover"))?.get("content")?)
    };
    newer().or_else(older).map(|(name, _)| name.as_str())
}

/// Fonts that are only made unreadable for other programs do not matter here; chapters do.
fn is_locked(parts: &Parts) -> bool {
    let is_font = |data: &Element| {
        data.find("EncryptionMethod")
            .and_then(|method| method.get("Algorithm"))
            .is_some_and(|name| name.contains("idpf.org") || name.contains("ns.adobe.com"))
    };
    let list = parts.element("META-INF/encryption.xml").ok();
    list.is_some_and(|list| list.children().any(|data| data.is("EncryptedData") && !is_font(data)))
}

/// Adds a chapter to a book; `part` gives what lies beside it, by its name.
pub fn chapter(mut document: Document, part: &dyn Fn(&str) -> Option<Vec<u8>>, name: &str, text: &str) -> Document {
    let folder = name.rsplit_once('/').map_or("", |(folder, _)| folder);
    let page = html::read(text, true);
    let mut sheet = Sheet::default();
    let inside = |address: &str| resolved(folder, &without_percent(address.split(['#', '?']).next().unwrap_or_default()));
    let mut heads = Vec::new();
    collect(&page, &["link", "style"], &mut heads);
    for element in heads {
        if element.is("style") {
            sheet.add(&element.text());
        } else if element.get("rel").is_some_and(|kind| kind.eq_ignore_ascii_case("stylesheet"))
            && let Some(bytes) = part(&inside(element.get("href").unwrap_or_default()))
        {
            sheet.add(&String::from_utf8_lossy(&bytes));
        }
    }
    let find = |address: &str| {
        if address.contains("://") {
            return None;
        }
        Picture::of_address(address).or_else(|| Picture::of(part(&inside(address))?))
    };
    // Names of places are only one in their own chapter.
    let place = |name: &str, id: &str| -> Rc<str> { format!("#{name}|{id}").into() };
    let named = |address: &str| -> Rc<str> {
        if address.contains(':') {
            return address.into();
        }
        match address.split_once('#') {
            Some(("", id)) => place(name, id),
            Some((file, id)) => place(&inside(file), id),
            None if address.is_empty() => address.into(),
            None => place(&inside(address), ""),
        }
    };
    let before = document.blocks.len();
    document = page::add(document, &page, sheet, &find, &named);
    if before > 0 && document.blocks.len() > before {
        document.chapters.push(before);
    }
    // Links to a whole chapter lead to its first words.
    let first = document.blocks[before..].iter_mut().find_map(Block::words_mut);
    if let Some(words) = first {
        words.insert(0, super::Piece { what: What::Name(format!("{name}|").into()), style: Default::default(), link: None });
    }
    document
}

fn collect<'e>(element: &'e Element, names: &[&str], out: &mut Vec<&'e Element>) {
    for child in element.children() {
        if names.contains(&child.local()) {
            out.push(child);
        }
        collect(child, names, out);
    }
}

/// A chapter on its way into a book.
pub struct Chapter<'a> {
    pub title: String,
    pub blocks: &'a [Block],
}

/// A book begins a new page with each of its largest headings, unless there is only one.
pub fn chapters<'a>(document: &'a Document, title: &str) -> Vec<Chapter<'a>> {
    let levels = |level: u8| {
        document.blocks.iter().filter(|block| matches!(block, Block::Heading { level: one, .. } if *one == level)).count()
    };
    let level = (1..=6).find(|&level| levels(level) > 1).or((1..=6).find(|&level| levels(level) > 0)).unwrap_or(1);
    let is_begin = |block: &Block| matches!(block, Block::Heading { level: one, .. } if *one <= level);
    let mut out = Vec::new();
    let mut begin = 0;
    for at in 1..=document.blocks.len() {
        // A title and the first heading below it stay together.
        let is_end =
            at == document.blocks.len() || is_begin(&document.blocks[at]) && !document.blocks[begin..at].iter().all(is_begin);
        if !is_end {
            continue;
        }
        let blocks = &document.blocks[begin..at];
        let heading =
            blocks.iter().take_while(|block| is_begin(block)).last().map(|block| plain(block.words()).replace('\n', " "));
        out.push(Chapter { title: heading.filter(|title| !title.trim().is_empty()).unwrap_or_else(|| title.to_owned()), blocks });
        begin = at;
    }
    out
}

/// A name for the book that is always the same for the same words.
fn name_of_book(document: &Document) -> String {
    let mut sums = [0xCBF2_9CE4_8422_2325_u64, 0x8422_2325_CBF2_9CE4];
    super::each(&document.blocks, &mut |block| {
        for byte in plain(block.words()).bytes() {
            for sum in &mut sums {
                *sum = (*sum ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3).rotate_left(1);
            }
        }
    });
    let [one, other] = sums;
    format!(
        "urn:uuid:{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        one >> 32,
        one >> 16 & 0xFFFF,
        one & 0xFFF,
        other >> 48 & 0x3FFF | 0x8000,
        other & 0xFFFF_FFFF_FFFF
    )
}

pub fn write(document: &Document, name: &str, pictures: &[Option<Picture>], out: impl Write + Seek) -> Result<()> {
    let title = document.name().filter(|title| !title.trim().is_empty()).unwrap_or_else(|| name.to_owned());
    let chapters = chapters(document, &title);
    let is_turned = is_mostly_turned(&document.blocks);
    let file = |at: usize| format!("chapter-{}.xhtml", at + 1);
    let mut places: HashMap<Rc<str>, usize> = HashMap::new();
    for (at, chapter) in chapters.iter().enumerate() {
        super::each(chapter.blocks, &mut |block| {
            for piece in block.words() {
                if let What::Name(name) = &piece.what {
                    places.insert(name.clone(), at);
                }
            }
        });
    }
    let language = if document.language.is_empty() { "und" } else { &document.language };
    let media =
        |at: usize| pictures.get(at).and_then(Option::as_ref).map(|picture| format!("images/{}.{}", at + 1, picture.ending()));

    let mut zip = Zip::new(out);
    // Programs look for this at the very beginning, unpacked.
    zip.store("mimetype", b"application/epub+zip")?;
    zip.pack_all("META-INF/container.xml", CONTAINER.as_bytes())?;
    let turned = if is_turned { " dir=\"rtl\"" } else { "" };
    let head = |title: &str| {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" \
             xmlns:epub=\"http://www.idpf.org/2007/ops\" xml:lang=\"{language}\" lang=\"{language}\"{turned}>\n<head>\n<title>{}</title>\n\
             <link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/>\n</head>\n<body>\n",
            escaped(title)
        )
    };
    for (at, chapter) in chapters.iter().enumerate() {
        let picture = |at: usize| media(at).unwrap_or_default();
        let place = |name: &str| {
            let own = places.get(name).copied().unwrap_or(at);
            if own == at { format!("#{}", id_of(name)) } else { format!("{}#{}", file(own), id_of(name)) }
        };
        let names = Names { picture: &picture, place: &place, is_strict: true };
        let body = web::body(document, chapter.blocks, is_turned, &names);
        zip.pack_all(&format!("EPUB/{}", file(at)), format!("{}{body}</body>\n</html>\n", head(&chapter.title)).as_bytes())?;
    }
    zip.pack_all("EPUB/style.css", LOOKS.as_bytes())?;
    let mut items = String::new();
    for (at, picture) in pictures.iter().enumerate() {
        let (Some(picture), Some(name)) = (picture, media(at)) else { continue };
        zip.store(&format!("EPUB/{name}"), &picture.bytes)?;
        let _ = writeln!(items, "<item id=\"image-{}\" href=\"{name}\" media-type=\"{}\"/>", at + 1, name_of(picture.kind));
    }
    let (mut links, mut points, mut spine) = (String::new(), String::new(), String::new());
    for (at, chapter) in chapters.iter().enumerate() {
        let (file, title, number) = (file(at), escaped(&chapter.title), at + 1);
        let _ = writeln!(links, "<li><a href=\"{file}\">{title}</a></li>");
        let _ = writeln!(
            points,
            "<navPoint id=\"point-{number}\" playOrder=\"{number}\"><navLabel><text>{title}</text></navLabel><content src=\"{file}\"/></navPoint>"
        );
        let _ = writeln!(items, "<item id=\"chapter-{number}\" href=\"{file}\" media-type=\"application/xhtml+xml\"/>");
        let _ = writeln!(spine, "<itemref idref=\"chapter-{number}\"/>");
    }
    let nav = format!(
        "{}<nav epub:type=\"toc\">\n<h1>{}</h1>\n<ol>\n{links}</ol>\n</nav>\n</body>\n</html>\n",
        head(&title),
        escaped(&title)
    );
    zip.pack_all("EPUB/nav.xhtml", nav.as_bytes())?;
    let (id, title) = (name_of_book(document), escaped(&title).into_owned());
    let ncx = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\" version=\"2005-1\">\n\
         <head><meta name=\"dtb:uid\" content=\"{id}\"/><meta name=\"dtb:depth\" content=\"1\"/><meta name=\"dtb:totalPageCount\" content=\"0\"/>\
         <meta name=\"dtb:maxPageNumber\" content=\"0\"/></head>\n<docTitle><text>{title}</text></docTitle>\n<navMap>\n{points}</navMap>\n</ncx>\n"
    );
    zip.pack_all("EPUB/toc.ncx", ncx.as_bytes())?;
    let author = if document.author.is_empty() {
        String::new()
    } else {
        format!("<dc:creator>{}</dc:creator>\n", escaped(&document.author))
    };
    let direction = if is_turned { " page-progression-direction=\"rtl\"" } else { "" };
    let package = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"id\" xml:lang=\"{language}\">\n\
         <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n<dc:identifier id=\"id\">{id}</dc:identifier>\n<dc:title>{title}</dc:title>\n\
         <dc:language>{}</dc:language>\n{author}<meta property=\"dcterms:modified\">2000-01-01T00:00:00Z</meta>\n</metadata>\n<manifest>\n\
         <item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\n\
         <item id=\"ncx\" href=\"toc.ncx\" media-type=\"application/x-dtbncx+xml\"/>\n<item id=\"style\" href=\"style.css\" media-type=\"text/css\"/>\n\
         {items}</manifest>\n<spine toc=\"ncx\"{direction}>\n{spine}</spine>\n</package>\n",
        quoted(language)
    );
    zip.pack_all("EPUB/package.opf", package.as_bytes())?;
    zip.finish()?;
    Ok(())
}

const CONTAINER: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\">\n\
<rootfiles><rootfile full-path=\"EPUB/package.opf\" media-type=\"application/oebps-package+xml\"/></rootfiles>\n</container>\n";

/// A name for a place that XML takes: no room in it, and no digit at its beginning.
pub fn id_of(name: &str) -> String {
    let is_right = |sign: char| sign.is_alphanumeric() || "-_.".contains(sign);
    let kept: String = name.chars().map(|sign| if is_right(sign) { sign } else { '_' }).collect();
    if kept.starts_with(char::is_alphabetic) { kept } else { format!("p{kept}") }
}

/// The kinds of pictures that every reading program shows.
pub const SHOWN: [Kind; 4] = [Kind::Png, Kind::Jpeg, Kind::Gif, Kind::Svg];
