//! What a document of Office names on a server. Whoever sent it would learn that it was opened, and Windows would even show a
//! server in the same network who asks. So nothing of it is fetched.

use std::fs;
use std::io::BufWriter;
use std::path::Path;

use crate::error::Result;
use crate::kind::Kind;
use crate::parts::{self, Parts};
use crate::xml::{self, Element};
use crate::zip;

/// Where nothing lies. Word shows the same for a server that does not answer.
const NOWHERE: &str = "file:///C:/not-fetched-by-converthing";
const TIES: &str = ".rels";
const PAGE: &str = "content.xml";
const BACK: char = 92 as char;

/// Writes the document to `output` so that it names no server any more, but in links that somebody has to click. None if it is of
/// a kind that this cannot do or names none, else whether a picture is missing for it.
pub fn without(document: &Path, kind: Kind, output: &Path) -> Result<Option<bool>> {
    if !matches!(kind, Kind::Docx | Kind::Xlsx | Kind::Pptx) {
        return Ok(None);
    }
    // A locked one is no archive, and the program says what is wrong with others.
    let Ok(parts) = parts::whole(document).and_then(Parts::open) else { return Ok(None) };
    let is_far = |tie: &Element| {
        let is_link = tie.get("Type").is_some_and(|kind| kind.ends_with("/hyperlink"));
        !is_link && tie.get("TargetMode") == Some("External") && tie.get("Target").is_some_and(is_on_server)
    };
    let names = |name: &str| Ok::<_, crate::error::Error>(parts.element(name)?.children().any(is_far));
    let mut far = Vec::new();
    for name in parts.names().filter(|name| name.ends_with(TIES)) {
        if names(name)? {
            far.push(name.to_owned());
        }
    }
    if far.is_empty() {
        return Ok(None);
    }
    let mut is_picture = false;
    let mut out = zip::Writer::new(BufWriter::new(fs::File::create(output)?));
    for name in parts.names() {
        if !far.iter().any(|other| other == name) {
            out.pack_all(name, &parts.bytes(name)?)?;
            continue;
        }
        let mut text =
            format!("{}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">", parts::HEAD);
        for tie in parts.element(name)?.children() {
            text += "<Relationship";
            for key in ["Id", "Type", "Target", "TargetMode"] {
                let value = if key == "Target" && is_far(tie) { Some(NOWHERE) } else { tie.get(key) };
                if let Some(value) = value {
                    text += &format!(" {key}=\"{}\"", xml::quoted(value));
                }
            }
            text += "/>";
            is_picture |= is_far(tie) && tie.get("Type").is_some_and(|kind| kind.ends_with("/image"));
        }
        out.pack_all(name, (text + "</Relationships>").as_bytes())?;
    }
    out.finish()?;
    Ok(Some(is_picture && names_pictures(document)))
}

/// Everything but a place on a disk of this computer, or beside the document.
fn is_on_server(address: &str) -> bool {
    let address = address.trim().replace(BACK, "/");
    let is_file = address.get(..5).is_some_and(|start| start.eq_ignore_ascii_case("file:"));
    let path = if is_file { address[5..].strip_prefix("///").unwrap_or(&address[5..]) } else { &address };
    let is_on_disk = matches!(path.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
    !is_on_disk && (is_file || path.starts_with('/') || path.contains(':'))
}

/// Whether a document that `without` cannot change may name a server that its program would ask.
pub fn may_ask(document: &Path, kind: Kind) -> bool {
    match kind {
        Kind::Odt | Kind::Ods | Kind::Odp => names_pictures(document),
        Kind::Doc | Kind::Rtf | Kind::Ppt => parts::whole(document).is_ok_and(|data| has_address(&data)),
        // Excel does not ask for what it is told to leave as it is.
        _ => false,
    }
}

/// An address that is no link to click. One that only names a language of XML asks nobody.
fn has_address(data: &[u8]) -> bool {
    const LANGUAGES: [&str; 5] = ["schemas.", "www.w3.org", "ns.adobe.com", "purl.org", "iptc.org"];
    const LONGEST: usize = 64;
    let twice = [BACK; 2].iter().collect::<String>();
    ["http://", "https://", "ftp://", "HTTP://", "HTTPS://", "file://", &twice].iter().any(|sign| {
        [1, 2].iter().any(|&wide| {
            let sign: Vec<u8> = sign.bytes().flat_map(|letter| [letter, 0].into_iter().take(wide)).collect();
            let words = |part: &[u8]| part.iter().step_by(wide).map(|&letter| char::from(letter)).collect::<String>();
            data.windows(sign.len()).enumerate().filter(|(_, part)| *part == sign).any(|(at, _)| {
                let before = words(&data[at - at.min(LONGEST) / wide * wide..at]);
                let after =
                    words(data.get(at + sign.len()..).map(|rest| &rest[..rest.len().min(LONGEST * wide)]).unwrap_or_default());
                let is_link = before.trim_end_matches(['"', ' ', BACK]).to_uppercase().ends_with("HYPERLINK");
                let is_language = LANGUAGES.iter().any(|name| after.starts_with(name));
                let host = after
                    .trim_start_matches(BACK)
                    .find(|letter: char| !letter.is_ascii_alphanumeric() && !".-_".contains(letter));
                // Two of these signs in a row are nothing by themselves.
                let is_host = sign
                    .starts_with(&[92])
                    .then(|| host.is_some_and(|end| end > 0 && after.trim_start_matches(BACK)[end..].starts_with(BACK)));
                !is_link && !is_language && is_host.unwrap_or(true)
            })
        })
    })
}

/// Whether it only names pictures that do not lie in it.
pub fn names_pictures(document: &Path) -> bool {
    let look = || -> Result<bool> {
        let parts = parts::whole(document).and_then(Parts::open)?;
        if parts.has(PAGE) {
            let page = parts.text(PAGE)?;
            let mut pictures = page.split("<draw:image ").skip(1).filter_map(|rest| rest.split('>').next());
            return Ok(pictures.any(|tag| {
                let address = tag.split("xlink:href=\"").nth(1).and_then(|rest| rest.split('"').next()).unwrap_or_default();
                address.starts_with("../") || address.starts_with('/') || address.contains(':')
            }));
        }
        for name in parts.names().filter(|name| name.ends_with(TIES)) {
            let owner = name.replace("_rels/", "").trim_end_matches(TIES).to_owned();
            let far: Vec<String> =
                parts.ties(&owner)?.into_iter().filter(|tie| tie.is_outside && tie.kind == "image").map(|tie| tie.id).collect();
            if far.is_empty() || !parts.has(&owner) {
                continue;
            }
            let page = parts.text(&owner)?;
            // One that is named can lie in the document as well.
            let is_only_named =
                |id: &String| page.split('<').any(|tag| tag.contains(&format!("r:link=\"{id}\"")) && !tag.contains("r:embed="));
            if far.iter().any(is_only_named) {
                return Ok(true);
            }
        }
        Ok(false)
    };
    look().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(text: &str) -> String {
        text.replace('|', &BACK.to_string())
    }

    #[test]
    fn only_disks_of_this_computer_are_near() {
        for near in ["file:///C:/a b/c.png", "D:|a.png", "media/a.png", "../a.png", "FILE:///c:|a.png"] {
            assert!(!is_on_server(&with(near)), "{near}");
        }
        for far in [
            "http://a.b/c",
            "||server|share|a.png",
            "file://server/a",
            "file:////server/a",
            "file:///%5C%5Cserver",
            "//a/b",
            "ftp:x",
            " https://a",
        ] {
            assert!(is_on_server(&with(far)), "{far}");
        }
    }

    #[test]
    fn a_link_to_click_asks_nobody() {
        let wide = |text: &str| with(text).encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        for near in ["HYPERLINK \"http://a.b\"", "xmlns http://schemas.a/b", "C:|a||b c", "a||", ""] {
            assert!(!has_address(with(near).as_bytes()) && !has_address(&wide(near)), "{near}");
        }
        for far in ["INCLUDEPICTURE \"http://a.b/c.png\"", "x||server|share|a.dot", "https://a.b/t.dotm"] {
            assert!(has_address(with(far).as_bytes()) && has_address(&wide(far)), "{far}");
        }
        assert!(has_address(with(r"{|*|template ||||server||t.dot}").as_bytes()));
    }
}
