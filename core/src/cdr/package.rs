//! The ZIP package around the chunk tree, with the members every file of CorelDRAW 2019 holds.

use std::collections::BTreeSet;
use std::io::Write;

use flate2::write::{DeflateEncoder, ZlibEncoder};
use flate2::{Compression, Crc};

use crate::cdr::objects::Written;
use crate::cdr::record::Record;
use crate::cdr::tree::Content;
use crate::cdr::{VERSION_CODE, style, units};
use crate::error::{Error, Result};
use crate::matrix::Bounds;
use crate::raster::{Canvas, Space, pixels_of};
use crate::vector::{Color, Drawing, Item, Page, Pixels};

const MEDIA_TYPE: &str = "application/x-vnd.corel.zcf.draw.document+zip";
const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" ?>\n";
const PREVIEW_SIZE: f64 = 256.0;

pub fn write(drawing: &Drawing, written: &Written, content: &Content, out: &mut impl Write) -> Result<()> {
    let names: Vec<_> = content.data_files.iter().map(|(name, _)| name.as_str()).collect();
    let mut zip = Zip { out, offset: 0, directory: Vec::new(), entries: 0 };
    // Programs recognise the file by this member, so it comes first and stays readable.
    zip.store("mimetype", MEDIA_TYPE.as_bytes())?;
    for (name, bytes) in &content.data_files {
        zip.deflate(&format!("content/data/{name}"), bytes)?;
    }
    zip.deflate("content/dataFileList.dat", names.join("\n").as_bytes())?;
    zip.deflate("content/root.dat", &content.root)?;
    zip.deflate("previews/thumbnail.png", &preview(&drawing.pages[0])?)?;
    for (index, page) in drawing.pages.iter().enumerate() {
        zip.deflate(&format!("previews/page{}.png", index + 1), &preview(page)?)?;
    }
    zip.deflate("color/color.xml", color_xml(written).as_bytes())?;
    zip.deflate("color/docPalette.xml", PALETTE_XML.as_bytes())?;
    zip.deflate("styles/document.cdss", style::document_sheet().as_bytes())?;
    zip.deflate("META-INF/textinfo.xml", text_xml(drawing).as_bytes())?;
    zip.deflate("META-INF/metadata.xml", metadata_xml(drawing, written).as_bytes())?;
    zip.deflate("META-INF/links.xml", format!("{XML}<linkInfo />\n").as_bytes())?;
    zip.deflate("META-INF/container.xml", container_xml(drawing).as_bytes())?;
    zip.finish()
}

const PALETTE_XML: &str = "<?xml version=\"1.0\"?>\r\n<palette guid=\"b0a4c1de-6f3e-4d0a-8a53-7e1c9d25f6b1\" \
                           name=\"Document Palette\"><colors><page></page></colors></palette>\r\n";

fn color_xml(written: &Written) -> String {
    let mut inks: Vec<_> = written.outlines.iter().flatten().map(|pen| pen.ink).collect();
    for paint in written.fills.iter().flatten() {
        match paint {
            style::Paint::Ink { ink, .. } => inks.push(*ink),
            style::Paint::Fountain(fountain) => inks.extend(fountain.stops.iter().map(|(_, ink)| *ink)),
        }
    }
    let mut in_rgb = inks.iter().map(|ink| matches!(ink, style::Ink::Rgb(_))).collect::<Vec<_>>();
    in_rgb.extend(written.images.iter().map(|image| matches!(image.pixels, Pixels::Rgb(_))));
    let (rgb, cmyk) = (in_rgb.contains(&true), in_rgb.contains(&false));
    format!(
        "<Color><ColorContext><ColorModel>Cmyk</ColorModel><RenderingIntent>RelativeColorimetric</RenderingIntent>\
         </ColorContext><HasRgbObjects>{rgb}</HasRgbObjects><HasCmykObjects>{cmyk}</HasCmykObjects>\
         <HasGrayscaleObjects>false</HasGrayscaleObjects></Color>\r\n"
    )
}

fn xmp(namespaces: &str, body: &str) -> String {
    format!(
        "{XML}<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
         <rdf:Description rdf:about=\"\" {namespaces}>\n{body}</rdf:Description>\n</rdf:RDF>\n</x:xmpmeta>\n"
    )
}

fn text_xml(drawing: &Drawing) -> String {
    fn collect(items: &[Item], out: &mut String) {
        for item in items {
            match item {
                Item::Group(children) => collect(children, out),
                Item::Clip(clip) => collect(&clip.items, out),
                Item::Text(line) => {
                    out.push_str(&format!(
                        "<TextStream><TextRun break=\"para\">{}</TextRun></TextStream>\n",
                        escaped(&line.text)
                    ));
                }
                Item::Shape(_) | Item::Picture(_) => {}
            }
        }
    }
    let mut texts = String::new();
    for layer in drawing.pages.iter().flat_map(|page| &page.layers) {
        collect(&layer.items, &mut texts);
    }
    xmp("xmlns=\"http://namespace.corel.com/Cdr/metadata\"", &texts)
}

fn metadata_xml(drawing: &Drawing, written: &Written) -> String {
    let fonts: BTreeSet<&str> = written.looks.iter().map(|look| look.family.as_str()).collect();
    let fonts: String = fonts.iter().map(|font| format!("<rdf:li>{}</rdf:li>", escaped(font))).collect();
    let page = &drawing.pages[0];
    let body = format!(
        "<dc:format>{MEDIA_TYPE}</dc:format>\n\
         <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:title>\n\
         <cdr:CoreVersion>{VERSION_CODE}</cdr:CoreVersion>\n\
         <cdrinfo:FontsUsed><rdf:Bag>{fonts}</rdf:Bag></cdrinfo:FontsUsed>\n\
         <cdrinfo:NumPages>{}</cdrinfo:NumPages>\n\
         <cdrinfo:PageWidth>{}</cdrinfo:PageWidth>\n\
         <cdrinfo:PageHeight>{}</cdrinfo:PageHeight>\n",
        escaped(&drawing.title),
        drawing.pages.len(),
        units(page.width),
        units(page.height),
    );
    let namespaces = "xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
                      xmlns:cdrinfo=\"http://namespace.corel.com/cdr/metadata/1.0/fileinfo/\" \
                      xmlns:cdr=\"http://namespace.corel.com/cdr/metadata/1.0/\"";
    xmp(namespaces, &body)
}

fn container_xml(drawing: &Drawing) -> String {
    let picture = |kind: &str, more: String, (width, height): (u32, u32), name: &str| {
        format!(
            "<rootfile {more}crl:file-kind=\"{kind}\" crl:image-height=\"{height}\" crl:image-width=\"{width}\" \
             full-path=\"previews/{name}.png\" media-type=\"image/png\" />\n"
        )
    };
    let mut files = "<rootfile crl:file-kind=\"main\" full-path=\"content/root.dat\" \
                     media-type=\"application/x-vnd.corel.cdr.rootdata\" />\n"
        .to_owned();
    files.push_str(&picture("thumbnail", String::new(), preview_size(&drawing.pages[0]), "thumbnail"));
    for (index, page) in (1..).zip(&drawing.pages) {
        let caption = format!("crl:caption=\":[Page {index}];en:[Page {index}];\" crl:index=\"{index}\" ");
        files.push_str(&picture("page", caption, preview_size(page), &format!("page{index}")));
    }
    format!(
        "{XML}<container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\" \
         xmlns:crl=\"urn:corel:namespaces:zcf:xmlns:container\">\n<rootfiles>\n{files}</rootfiles>\n</container>\n"
    )
}

/// XML text without the control characters XML forbids.
fn escaped(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).fold(String::new(), |mut out, c| {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
        out
    })
}

fn preview_size(page: &Page) -> (u32, u32) {
    let scale = PREVIEW_SIZE / page.width.max(page.height).max(1.0);
    let side = |length: f64| (length * scale).round().max(1.0) as u32;
    (side(page.width), side(page.height))
}

/// The page as a small PNG. Text is missing when the source did not bring its outlines along.
fn preview(page: &Page) -> Result<Vec<u8>> {
    const RGB_8_BIT: [u8; 5] = [8, 2, 0, 0, 0];
    let (width, height) = preview_size(page);
    let area = Bounds { left: 0.0, bottom: 0.0, right: page.width.max(1.0), top: page.height.max(1.0) };
    let mut canvas = Canvas::new(pixels_of(area, (width, height)), (width, height), Space::Rgb);
    if let Some(canvas) = &mut canvas {
        canvas.fill(Color::Rgb([1.0; 3]));
        page.layers.iter().filter(|layer| layer.visible).for_each(|layer| canvas.draw(&layer.items));
    }
    let row = width as usize * 3;
    let colors = match canvas.map(|canvas| canvas.whole().pixels) {
        Some(Pixels::Rgb(colors)) => colors,
        _ => vec![255; row * height as usize],
    };
    let mut pixels = ZlibEncoder::new(Vec::new(), Compression::best());
    for row in colors.chunks(row) {
        pixels.write_all(&[0])?;
        pixels.write_all(row)?;
    }
    let size = [width.to_be_bytes(), height.to_be_bytes()].concat();
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    for (name, body) in [(b"IHDR", [&size[..], &RGB_8_BIT].concat()), (b"IDAT", pixels.finish()?), (b"IEND", Vec::new())] {
        let mut sum = Crc::new();
        sum.update(name);
        sum.update(&body);
        png.extend((body.len() as u32).to_be_bytes());
        png.extend(name);
        png.extend(body);
        png.extend(sum.sum().to_be_bytes());
    }
    Ok(png)
}

struct Zip<'a, W: Write> {
    out: &'a mut W,
    offset: u32,
    directory: Vec<u8>,
    entries: u16,
}

const STORED: u16 = 0;
const DEFLATED: u16 = 8;
const VERSION_NEEDED: u16 = 20;
/// Names are UTF-8.
const FLAGS: u16 = 1 << 11;
/// 1 January 1980, so equal input gives equal files.
const DATE: u16 = 1 << 5 | 1;

impl<W: Write> Zip<'_, W> {
    fn store(&mut self, name: &str, bytes: &[u8]) -> Result<()> {
        self.add(name, STORED, bytes, bytes)
    }

    fn deflate(&mut self, name: &str, bytes: &[u8]) -> Result<()> {
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes)?;
        self.add(name, DEFLATED, bytes, &encoder.finish()?)
    }

    fn add(&mut self, name: &str, method: u16, bytes: &[u8], packed: &[u8]) -> Result<()> {
        let mut sum = Crc::new();
        sum.update(bytes);
        let entry = Record::default().u16(VERSION_NEEDED).u16(FLAGS).u16(method).u16(0).u16(DATE).u32(sum.sum());
        let entry = entry.u32(size(packed.len())?).u32(size(bytes.len())?).u16(name.len() as u16).u16(0).0;
        let local = Record::default().bytes(b"PK\x03\x04").bytes(&entry).bytes(name.as_bytes()).0;
        self.out.write_all(&local)?;
        self.out.write_all(packed)?;
        let listed = Record::default().bytes(b"PK\x01\x02").u16(VERSION_NEEDED).bytes(&entry).zeros(10).u32(self.offset);
        self.directory.extend(listed.bytes(name.as_bytes()).0);
        self.entries += 1;
        self.offset = size(self.offset as usize + local.len() + packed.len())?;
        Ok(())
    }

    fn finish(self) -> Result<()> {
        let end = Record::default().bytes(b"PK\x05\x06").zeros(4).u16(self.entries).u16(self.entries);
        let end = end.u32(size(self.directory.len())?).u32(self.offset).u16(0).0;
        self.out.write_all(&self.directory)?;
        Ok(self.out.write_all(&end)?)
    }
}

fn size(length: usize) -> Result<u32> {
    u32::try_from(length).map_err(|_| Error::Unsupported("drawings over 4 GB".into()))
}
