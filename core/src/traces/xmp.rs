//! What programs write about a file as XML. A trace leaves its packet as spaces, so that the packet stays as long as it was.

use std::collections::HashMap;
use std::ops::Range;

use crate::xml::{self, Event, Reader};

use super::{Fate, Sweep, Trace, words};

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
/// It says that a part of these words lies elsewhere in the file.
const FURTHER: &str = "http://ns.adobe.com/xmp/note/";

/// What a name stands for.
#[derive(Clone, Copy, PartialEq)]
enum Meaning {
    Trace(Trace),
    /// A text whose words decide.
    Words,
    /// Where the picture comes from: a camera, or an AI.
    Source,
    /// Nothing that anybody could mind, such as the size of the picture.
    Plain,
    Unknown,
}

pub(super) fn sweep(packet: &mut [u8], sweep: &mut Sweep) {
    let Ok(text) = std::str::from_utf8(packet) else {
        blank_if(sweep.meets_unreadable("XMP"), packet);
        return;
    };
    let Some(gone) = gone(text, sweep) else {
        blank_if(sweep.meets_unreadable("XMP"), packet);
        return;
    };
    if gone.is_empty() {
        return;
    }
    let (mut left, mut from) = (String::with_capacity(text.len()), 0);
    for (place, new) in gone {
        left += &text[from..place.start];
        left += &new;
        from = place.end;
    }
    left += &text[from..];
    let end = left.rfind("<?xpacket end").unwrap_or(left.len());
    // A new text is a part of the old one, but may need more signs to be written as XML.
    let Some(room) = packet.len().checked_sub(left.len()) else {
        packet.fill(b' ');
        return;
    };
    left.insert_str(end, &" ".repeat(room));
    packet.copy_from_slice(left.as_bytes());
}

fn blank_if(goes: bool, packet: &mut [u8]) {
    if goes {
        packet.fill(b' ');
    }
}

/// The pieces that go, each with what stands there instead. Nothing if the text is no XML.
fn gone(text: &str, sweep: &mut Sweep) -> Option<Vec<(Range<usize>, String)>> {
    let mut reader = Reader::new(text);
    let mut spaces: HashMap<&str, String> = HashMap::new();
    let mut gone = Vec::new();
    let mut within: Vec<&str> = Vec::new();
    loop {
        let from = reader.at();
        let tag = match reader.turn().ok()? {
            None => return Some(gone),
            Some(Event::Begin(tag)) => tag,
            Some(Event::End(_)) => {
                within.pop();
                continue;
            }
            Some(_) => continue,
        };
        for (name, value) in tag.attributes() {
            if let Some(prefix) = name.strip_prefix("xmlns:") {
                spaces.insert(prefix, value.into_owned());
            }
        }
        let space_of = |name: &str| name.split_once(':').and_then(|(prefix, _)| spaces.get(prefix)).map_or("", String::as_str);
        let is_list = |name: &str| space_of(name) == RDF;
        // Only what stands right inside the description of the file is a name of its own.
        let is_first = within.last().is_some_and(|name| xml::local(name) == "Description") && within.len() <= 3;
        for (place, name, value) in tag.places(text) {
            if name.starts_with("xmlns") || name.starts_with("xml:") || is_list(name) || !name.contains(':') {
                continue;
            }
            let is_first = xml::local(tag.name) == "Description" && within.len() <= 2;
            match met(space_of(name), xml::local(name), &value, is_first, sweep) {
                Fate::Stays => {}
                Fate::Goes => gone.push((place, String::new())),
                Fate::Becomes(new) => gone.push((place, format!(" {name}=\"{}\"", xml::quoted(&new)))),
            }
        }
        if is_list(tag.name) || space_of(tag.name) == "adobe:ns:meta/" {
            within.push(tag.name);
            continue;
        }
        let said = said(text, from, &tag, &spaces);
        match met(space_of(tag.name), tag.local(), &said, is_first, sweep) {
            Fate::Stays => within.push(tag.name),
            fate => {
                reader.skip().ok()?;
                // What was found in the attributes of this tag goes with it.
                gone.retain(|(place, _): &(Range<usize>, String)| place.start < from);
                let new = if let Fate::Becomes(new) = fate {
                    format!("<{0}>{1}</{0}>", tag.name, xml::escaped(&new))
                } else {
                    String::new()
                };
                gone.push((from..reader.at(), new));
            }
        }
    }
}

/// The words of an element that begins here: those of its lists and of the names in it.
fn said(text: &str, from: usize, tag: &xml::Tag, spaces: &HashMap<&str, String>) -> String {
    const MOST: usize = 24;
    let mut reader = Reader::new(&text[from..]);
    let mut words: Vec<String> = Vec::new();
    let add = |word: &str, words: &mut Vec<String>| {
        let word = word.trim();
        if !word.is_empty() && words.len() < MOST {
            words.push(word.to_owned());
        }
    };
    let is_regions = tag.local().starts_with("Region");
    while let Ok(Some(event)) = reader.turn() {
        match event {
            Event::Text(word) if !is_regions => add(&word, &mut words),
            Event::Begin(inner) => {
                for (name, value) in inner.attributes() {
                    let space = name.split_once(':').and_then(|(prefix, _)| spaces.get(prefix));
                    let is_told = !name.starts_with("xml") && space.is_none_or(|space| space != RDF);
                    // Of the faces in a picture the names are told, not where they are.
                    if is_told && (!is_regions || matches!(xml::local(name), "Name" | "PersonDisplayName")) {
                        add(&value, &mut words);
                    }
                }
                if is_regions && matches!(inner.local(), "Name" | "PersonDisplayName") {
                    let word = reader.text().unwrap_or_default();
                    add(&word, &mut words);
                }
            }
            _ => {}
        }
        if reader.depth() == 0 {
            break;
        }
    }
    words.join(", ")
}

fn met(space: &str, name: &str, value: &str, is_first: bool, sweep: &mut Sweep) -> Fate {
    let goes = match meaning(space, name) {
        Meaning::Plain => false,
        Meaning::Unknown => is_first && sweep.meets(Trace::Other, name),
        Meaning::Words => return words::settle(if name == "description" { name } else { "" }, value, sweep),
        Meaning::Source if value.to_lowercase().contains("algorithmic") => sweep.meets(Trace::AiLabel, &ending(value)),
        Meaning::Source => sweep.meets(Trace::Camera, &ending(value)),
        Meaning::Trace(Trace::Copyright) if name == "Credit" && value.contains(" AI") => sweep.meets(Trace::AiLabel, value),
        Meaning::Trace(Trace::Place) => match degrees(name, value) {
            // One half of a place is worth nothing alone.
            Some(half) => {
                sweep.halves.push(half);
                sweep.meets(Trace::Place, "")
            }
            None if name.starts_with("GPS") => sweep.meets(Trace::Place, ""),
            None => sweep.meets(Trace::Place, value),
        },
        Meaning::Trace(Trace::Date) => {
            if name == "DateTimeOriginal" {
                sweep.taken.get_or_insert_with(|| value.to_owned());
            }
            sweep.meets_within(Trace::Date, &value.replacen('T', " ", 1))
        }
        Meaning::Trace(Trace::History) => sweep.meets_within(Trace::History, ""),
        Meaning::Trace(trace @ (Trace::Preview | Trace::Depth)) => sweep.meets(trace, ""),
        Meaning::Trace(trace) if is_first => sweep.meets(trace, value),
        Meaning::Trace(trace) => sweep.meets_within(trace, value),
    };
    if goes { Fate::Goes } else { Fate::Stays }
}

fn ending(address: &str) -> String {
    address.rsplit('/').next().unwrap_or(address).to_owned()
}

/// `46,12.132N` as a number.
fn degrees(name: &str, value: &str) -> Option<String> {
    if !matches!(name, "GPSLatitude" | "GPSLongitude") {
        return None;
    }
    let side = value.chars().last().filter(char::is_ascii_alphabetic)?;
    let parts: Option<Vec<f64>> = value.trim_end_matches(side).split(',').map(|part| part.trim().parse().ok()).collect();
    let whole = parts?.iter().zip([1.0, 60.0, 3600.0]).map(|(part, share)| part / share).sum::<f64>();
    Some(format!("{:.4}", if "SWsw".contains(side) { -whole } else { whole }))
}

fn meaning(space: &str, name: &str) -> Meaning {
    use Meaning::{Plain, Source, Unknown, Words};
    let is = |trace| Meaning::Trace(trace);
    match space.trim_end_matches(['/', '#']) {
        _ if name.starts_with("GPS") => is(Trace::Place),
        "http://ns.adobe.com/exif/1.0" | "http://cipa.jp/exif/1.0" | "http://cipa.jp/exif/2.32" => match name {
            "DateTimeOriginal" | "DateTimeDigitized" => is(Trace::Date),
            "UserComment" => Words,
            "CameraOwnerName" => is(Trace::Author),
            "BodySerialNumber" | "LensSerialNumber" | "ImageUniqueID" => is(Trace::Serial),
            "ColorSpace"
            | "PixelXDimension"
            | "PixelYDimension"
            | "ExifVersion"
            | "FlashpixVersion"
            | "ComponentsConfiguration"
            | "CompressedBitsPerPixel"
            | "NativeDigest"
            | "InteroperabilityIndex" => Plain,
            _ => is(Trace::Camera),
        },
        "http://ns.adobe.com/exif/1.0/aux" => match name {
            "SerialNumber" | "LensSerialNumber" => is(Trace::Serial),
            "OwnerName" => is(Trace::Author),
            _ => is(Trace::Camera),
        },
        "http://ns.adobe.com/tiff/1.0" => match name {
            "Make" | "Model" => is(Trace::Camera),
            "Software" => is(Trace::Program),
            "Artist" => is(Trace::Author),
            "Copyright" => is(Trace::Copyright),
            "ImageDescription" => Words,
            "DateTime" => is(Trace::Date),
            _ => Plain,
        },
        "http://ns.adobe.com/xap/1.0" => match name {
            "CreateDate" | "ModifyDate" | "MetadataDate" => is(Trace::Date),
            "CreatorTool" => is(Trace::Program),
            "Rating" | "Label" => is(Trace::Rating),
            "Thumbnails" => is(Trace::Preview),
            "Identifier" => is(Trace::History),
            "Nickname" => is(Trace::Title),
            _ => Unknown,
        },
        "http://ns.adobe.com/xap/1.0/mm" | "http://ns.adobe.com/xap/1.0/sType/ResourceRef" => is(Trace::History),
        "http://ns.adobe.com/xap/1.0/sType/ResourceEvent" => match name {
            "when" => is(Trace::Date),
            "softwareAgent" => is(Trace::Program),
            _ => is(Trace::History),
        },
        "http://ns.adobe.com/photoshop/1.0" => match name {
            "DateCreated" => is(Trace::Date),
            "City" | "State" | "Country" => is(Trace::Place),
            "Headline" => is(Trace::Title),
            "CaptionWriter" | "AuthorsPosition" => is(Trace::Author),
            "Credit" | "Source" => is(Trace::Copyright),
            "History" | "DocumentAncestors" | "TextLayers" | "SidecarForExtension" | "EmbeddedXMPDigest" => is(Trace::History),
            "Category" | "SupplementalCategories" => is(Trace::Keywords),
            "Instructions" | "TransmissionReference" => is(Trace::Caption),
            _ => Plain,
        },
        "http://purl.org/dc/elements/1.1" => match name {
            "creator" | "contributor" => is(Trace::Author),
            "date" => is(Trace::Date),
            "title" => is(Trace::Title),
            "description" => Words,
            "subject" => is(Trace::Keywords),
            "rights" | "publisher" => is(Trace::Copyright),
            "identifier" => is(Trace::History),
            "format" | "language" | "type" => Plain,
            _ => Unknown,
        },
        "http://ns.adobe.com/xap/1.0/rights" | "http://creativecommons.org/ns" | "http://ns.useplus.org/ldf/xmp/1.0" => {
            is(Trace::Copyright)
        }
        "http://iptc.org/std/Iptc4xmpCore/1.0/xmlns" => match name {
            "Location" | "CountryCode" => is(Trace::Place),
            "CreatorContactInfo" => is(Trace::Author),
            _ => is(Trace::Caption),
        },
        "http://iptc.org/std/Iptc4xmpExt/2008-02-29" => match name {
            "LocationShown" | "LocationCreated" | "City" | "CountryName" | "CountryCode" | "ProvinceState" | "Sublocation"
            | "WorldRegion" | "LocationName" | "LocationId" => is(Trace::Place),
            "PersonInImage" | "PersonInImageWDetails" => is(Trace::Faces),
            "DigitalSourceType" | "DigitalSourcefileType" => Source,
            "AISystemUsed" | "AISystemVersionUsed" => is(Trace::AiLabel),
            "AIPromptInformation" => is(Trace::Prompt),
            "AIPromptWriterName" => is(Trace::Author),
            "DigImageGUID" => is(Trace::History),
            _ => is(Trace::Caption),
        },
        "http://www.metadataworkinggroup.com/schemas/regions"
        | "http://ns.microsoft.com/photo/1.2"
        | "http://ns.microsoft.com/photo/1.2/t/RegionInfo"
        | "http://ns.microsoft.com/photo/1.2/t/Region" => is(Trace::Faces),
        "http://www.metadataworkinggroup.com/schemas/keywords"
        | "http://ns.adobe.com/lightroom/1.0"
        | "http://www.digikam.org/ns/1.0" => is(Trace::Keywords),
        "http://ns.microsoft.com/photo/1.0" => match name {
            "Rating" => is(Trace::Rating),
            "DateAcquired" => is(Trace::Date),
            "CameraSerialNumber" => is(Trace::Serial),
            "LastKeywordXMP" | "LastKeywordIPTC" => is(Trace::Keywords),
            _ => is(Trace::Camera),
        },
        "http://ns.adobe.com/camera-raw-settings/1.0" => is(Trace::History),
        "http://ns.google.com/photos/1.0/depthmap" => is(Trace::Depth),
        "http://ns.google.com/photos/1.0/image" => is(Trace::Preview),
        // Without these the bright parts of a photo, and the way it is shown around, would be lost.
        "http://ns.adobe.com/hdr-gain-map/1.0"
        | "http://ns.google.com/photos/1.0/container"
        | "http://ns.google.com/photos/1.0/container/item"
        | "http://ns.google.com/photos/1.0/panorama" => Plain,
        "http://ns.google.com/photos/1.0/camera" => match name {
            "MotionPhoto"
            | "MotionPhotoVersion"
            | "MotionPhotoPresentationTimestampUs"
            | "MicroVideo"
            | "MicroVideoVersion"
            | "MicroVideoOffset"
            | "MicroVideoPresentationTimestampUs" => Plain,
            _ => is(Trace::Camera),
        },
        "http://www.tc260.org.cn/ns/AIGC/1.0" => is(Trace::AiLabel),
        "http://ns.adobe.com/pdf/1.3" => match name {
            "Producer" | "Creator" => is(Trace::Program),
            "Keywords" => is(Trace::Keywords),
            _ => Plain,
        },
        "http://www.aiim.org/pdfa/ns/id" | "http://www.npes.org/pdfx/ns/id" => Plain,
        further if further == FURTHER.trim_end_matches('/') => Plain,
        _ => Unknown,
    }
}
