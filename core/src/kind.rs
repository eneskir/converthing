use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use crate::{body, charset, comic, dwg, dxf, mail, maps, metafile, packed, palette, subtitles};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Picture,
    Sound,
    Video,
    Document,
    Design,
    Archive,
    Program,
}

macro_rules! kinds {
    ($($kind:ident $family:ident $label:literal [$($ending:literal)+])*) => {
        /// What a file is, whatever its name says.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Kind { $($kind),* }

        impl Kind {
            pub const ALL: &[Self] = &[$(Self::$kind),*];

            pub fn family(self) -> Family {
                match self { $(Self::$kind => Family::$family),* }
            }

            /// The endings files of this kind have, the usual one first.
            pub fn endings(self) -> &'static [&'static str] {
                match self { $(Self::$kind => &[$($ending),+]),* }
            }

            fn label(self) -> &'static str {
                match self { $(Self::$kind => $label),* }
            }
        }
    };
}

kinds! {
    Jpeg Picture "JPEG picture" ["jpg" "jpeg" "jfif" "jpe"]
    Png Picture "PNG picture" ["png"]
    WebP Picture "WebP picture" ["webp"]
    Heic Picture "HEIC picture" ["heic" "heif" "hif"]
    Avif Picture "AVIF picture" ["avif"]
    Gif Picture "GIF picture" ["gif"]
    Tiff Picture "TIFF picture" ["tif" "tiff"]
    Bmp Picture "BMP picture" ["bmp" "dib"]
    Ico Picture "icon" ["ico"]
    Jxl Picture "JPEG XL picture" ["jxl"]
    Jp2 Picture "JPEG 2000 picture" ["jp2" "jpx"]
    Raw Picture "camera raw picture" ["dng" "cr2" "cr3" "crw" "nef" "nrw" "arw" "orf" "rw2" "rwl" "raf" "pef" "srw" "3fr" "iiq" "erf" "mef" "mrw" "kdc"]
    Tga Picture "TGA picture" ["tga" "targa"]
    Dds Picture "DDS picture" ["dds"]
    Exr Picture "OpenEXR picture" ["exr"]
    Hdr Picture "HDR picture" ["hdr" "pfm"]
    Qoi Picture "QOI picture" ["qoi"]
    Pcx Picture "PCX picture" ["pcx"]
    Ppm Picture "PPM picture" ["ppm" "pgm" "pbm" "pnm" "pam"]
    Xbm Picture "XBM picture" ["xbm"]
    Svg Picture "SVG drawing" ["svg" "svgz"]
    Dxf Picture "DXF drawing" ["dxf"]
    Dwg Picture "AutoCAD drawing" ["dwg" "dwt"]
    Emf Picture "EMF drawing" ["emf" "emz"]
    Wmf Picture "WMF drawing" ["wmf" "wmz"]
    Stl Picture "STL body" ["stl"]
    Obj Picture "OBJ body" ["obj"]
    Ply Picture "PLY body" ["ply"]
    Glb Picture "GLB scene" ["glb"]
    Gltf Picture "glTF scene" ["gltf"]
    ThreeMf Picture "3MF body" ["3mf"]
    Mp3 Sound "MP3 sound" ["mp3"]
    M4a Sound "M4A sound" ["m4a" "m4b" "m4r"]
    Aac Sound "AAC sound" ["aac"]
    Wav Sound "WAV sound" ["wav"]
    Midi Sound "MIDI music" ["mid" "midi" "kar" "rmi"]
    Flac Sound "FLAC sound" ["flac"]
    Ogg Sound "Ogg sound" ["ogg" "opus" "oga"]
    Wma Sound "Windows Media sound" ["wma"]
    Aiff Sound "AIFF sound" ["aiff" "aif"]
    Amr Sound "AMR voice recording" ["amr"]
    Caf Sound "CAF sound" ["caf"]
    Ape Sound "Monkey's Audio sound" ["ape"]
    Wv Sound "WavPack sound" ["wv"]
    Tta Sound "TTA sound" ["tta"]
    Dsf Sound "DSD sound" ["dsf"]
    Mka Sound "Matroska sound" ["mka"]
    Ac3 Sound "Dolby Digital sound" ["ac3" "eac3"]
    Dts Sound "DTS sound" ["dts"]
    Au Sound "AU sound" ["au" "snd"]
    Mp4 Video "MP4 video" ["mp4" "m4v" "f4v" "3gp" "3g2"]
    Mov Video "QuickTime video" ["mov" "qt"]
    Mkv Video "Matroska video" ["mkv"]
    WebM Video "WebM video" ["webm"]
    Avi Video "AVI video" ["avi"]
    Wmv Video "Windows Media video" ["wmv" "asf"]
    Mpeg Video "MPEG video" ["mpg" "mpeg" "mpe" "m2v" "vob"]
    Ts Video "MPEG transport stream" ["ts" "mts" "m2ts" "m2t"]
    Flv Video "Flash video" ["flv"]
    Ogv Video "Ogg video" ["ogv" "ogm"]
    Mxf Video "MXF video" ["mxf"]
    Dv Video "DV video" ["dv"]
    Rm Video "RealMedia video" ["rm" "rmvb"]
    Pdf Document "PDF document" ["pdf"]
    Docx Document "Word document" ["docx" "docm" "dotx" "dotm"]
    Xlsx Document "Excel workbook" ["xlsx" "xlsm" "xltx" "xltm"]
    Pptx Document "PowerPoint presentation" ["pptx" "pptm" "ppsx" "ppsm" "potx" "potm"]
    Doc Document "old Word document" ["doc" "dot"]
    Xls Document "old Excel workbook" ["xls" "xlt"]
    Ppt Document "old PowerPoint presentation" ["ppt" "pps"]
    Odt Document "OpenDocument text" ["odt"]
    Ods Document "OpenDocument spreadsheet" ["ods"]
    Odp Document "OpenDocument presentation" ["odp"]
    Rtf Document "rich text document" ["rtf"]
    Epub Document "EPUB book" ["epub"]
    Mobi Document "Kindle book" ["mobi" "azw3" "azw" "prc"]
    Html Document "web page" ["html" "htm"]
    Csv Document "table of values" ["csv"]
    Tsv Document "table of values with tabs" ["tsv" "tab"]
    Json Document "JSON file" ["json" "jsonl" "ndjson"]
    Xml Document "XML file" ["xml"]
    Yaml Document "YAML file" ["yaml" "yml"]
    Md Document "Markdown text" ["md" "markdown"]
    Txt Document "plain text" ["txt" "log" "text"]
    Url Document "link" ["url"]
    Eml Document "e-mail" ["eml" "emlx"]
    Msg Document "Outlook e-mail" ["msg"]
    Winmail Document "Outlook winmail.dat" ["tnef"]
    Mbox Document "box of e-mails" ["mbox" "mbx"]
    Ics Document "calendar" ["ics" "ical" "ifb" "vcs"]
    Vcf Document "contact card" ["vcf" "vcard"]
    Gpx Document "GPS track" ["gpx"]
    Kml Document "Google Earth map" ["kml"]
    Kmz Document "packed Google Earth map" ["kmz"]
    GeoJson Document "GeoJSON map" ["geojson"]
    Srt Document "SRT subtitles" ["srt"]
    Vtt Document "VTT subtitles" ["vtt"]
    Ass Document "ASS subtitles" ["ass" "ssa"]
    Sub Document "SUB subtitles" ["sub"]
    Sbv Document "SBV subtitles" ["sbv"]
    Ai Design "Illustrator file" ["ai" "ait"]
    Eps Design "PostScript drawing" ["eps" "ps"]
    Psd Design "Photoshop file" ["psd" "psb"]
    Cdr Design "CorelDRAW drawing" ["cdr" "cdt"]
    Procreate Design "Procreate drawing" ["procreate"]
    Ase Design "ASE palette" ["ase"]
    Aco Design "ACO palette" ["aco"]
    Act Design "ACT palette" ["act"]
    Gpl Design "GPL palette" ["gpl"]
    Css Design "style sheet" ["css" "scss" "less"]
    Ttf Design "TTF font" ["ttf" "ttc"]
    Otf Design "OTF font" ["otf" "otc"]
    Woff Design "WOFF font" ["woff"]
    Woff2 Design "WOFF2 font" ["woff2"]
    Zip Archive "ZIP archive" ["zip"]
    SevenZip Archive "7-Zip archive" ["7z"]
    Rar Archive "RAR archive" ["rar"]
    Cbz Archive "comic" ["cbz"]
    Cbr Archive "RAR comic" ["cbr"]
    Cb7 Archive "7-Zip comic" ["cb7"]
    Cbt Archive "TAR comic" ["cbt"]
    Tar Archive "TAR archive" ["tar"]
    Gzip Archive "GZIP archive" ["gz" "tgz"]
    Bzip2 Archive "BZIP2 archive" ["bz2" "tbz2"]
    Xz Archive "XZ archive" ["xz" "txz"]
    Exe Program "Windows program" ["exe" "dll" "scr" "com"]
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.label())
    }
}

const HEAD: u64 = 4096;
const LARGEST_DIRECTORY: u64 = 16 << 20;
const DIRECTORY_END: usize = 22;

impl Kind {
    /// Drawings of measures only: lines, with neither areas nor pictures.
    pub fn is_of_lines(self) -> bool {
        matches!(self, Self::Dxf | Self::Dwg)
    }

    /// What the name says.
    pub fn named(path: &Path) -> Option<Self> {
        packed::named(path).or_else(|| Self::ending(path.extension()?.to_str()?))
    }

    /// The kind whose files end this way, with or without the dot.
    pub fn ending(ending: &str) -> Option<Self> {
        let ending = ending.trim_start_matches('.').to_lowercase();
        Self::ALL.iter().copied().find(|kind| kind.endings().contains(&ending.as_str()))
    }

    /// Whether a file of this kind may have this name. An ending nobody here knows is only wrong when no other program
    /// keeps its files in such bytes: settings are plain text and Android programs are ZIP archives, and neither is
    /// named wrong.
    pub fn suits(self, path: &Path) -> bool {
        let Some(ending) = path.extension() else { return false };
        if packed::named(path) == Some(self) {
            return true;
        }
        match ending.to_str().and_then(Self::ending) {
            // TypeScript shares its ending with videos.
            Some(Self::Ts) if self == Self::Txt => true,
            Some(Self::Json) if self == Self::GeoJson => true,
            Some(Self::Xml) if matches!(self, Self::Gpx | Self::Kml) => true,
            Some(named) => named == self,
            None if self == Self::Winmail => ending.eq_ignore_ascii_case("dat"),
            None => self.holds_others(),
        }
    }

    fn holds_others(self) -> bool {
        use Kind::*;
        matches!(self, Txt | Html | Xml | Zip | Tar | Gzip | Bzip2 | Xz | Exe | Tiff | Mkv | Ogg)
    }

    /// The kinds that an ending no kind has was meant for: it is one slip of the hand away from one of theirs.
    pub fn nearly(ending: &str) -> impl Iterator<Item = Self> {
        // A capital İ, as Turkish keyboards write it, leaves its dot behind.
        let written: Vec<char> = ending.to_lowercase().chars().filter(|&sign| sign != '\u{307}').collect();
        // Programs write `tmp` while they save, which is no BMP, `py` is a program, no PLY, and `dat` is anything, not a DWT.
        let is_a_slip = Self::ending(ending).is_none()
            && !["tmp", "py", "dat"].contains(&ending)
            && written.iter().all(|sign| sign.is_alphanumeric());
        let is_near = move |known: &str| known.len() > 2 && is_one_slip(&written, &known.chars().collect::<Vec<_>>());
        Self::ALL.iter().copied().filter(move |kind| is_a_slip && kind.endings().iter().any(|known| is_near(known)))
    }

    /// What the bytes say. The name only decides between kinds that share their bytes.
    pub fn of(path: &Path) -> io::Result<Option<Self>> {
        let mut file = File::open(path)?;
        packed::kind(path).map_or_else(|| Self::inside(&mut file, Self::named(path)), |kind| Ok(Some(kind)))
    }

    fn inside(file: &mut (impl Read + Seek), named: Option<Self>) -> io::Result<Option<Self>> {
        let mut head = Vec::new();
        file.by_ref().take(HEAD).read_to_end(&mut head)?;
        // A table of colours has no mark, only a length.
        if named == Some(Self::Act) && matches!(head.len(), 768 | 772) {
            return Ok(named);
        }
        if named == Some(Self::Tga) && is_tga(&head) {
            return Ok(named);
        }
        // Its first letters are anything; the count of its triangles has to fit its length.
        if body::is_stl(&head, file.seek(SeekFrom::End(0))?) {
            return Ok(Some(Self::Stl));
        }
        if head.starts_with(b"PK\x03\x04") {
            let names = directory(file)?;
            return Ok(Some(match as_comic(package(&head, &names), named) {
                Kind::Zip if named == Some(Kind::Kmz) && holds(&names, b".kml") => Kind::Kmz,
                Kind::Zip if named == Some(Kind::ThreeMf) && holds(&names, b".model") => Kind::ThreeMf,
                kind => kind,
            }));
        }
        if head.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
            return Ok(old_office(&stream_names(file, &head)?));
        }
        if let &[b'I', b'D', b'3', _, _, _, a, b, c, d, ..] = &head[..] {
            // Which sound it is comes behind the tag, which is as long as its cover picture is large.
            let tag = [a, b, c, d].iter().fold(0, |length, &byte| length << 7 | u64::from(byte & 0x7f));
            file.seek(SeekFrom::Start(10 + tag))?;
            let mut sound = Vec::new();
            file.by_ref().take(2).read_to_end(&mut sound)?;
            if let Some(kind @ (Self::Aac | Self::Mp3)) = marked(&sound, None) {
                return Ok(Some(kind));
            }
        }
        Ok(marked(&head, named).or_else(|| text(&head, named)).map(|kind| as_comic(kind, named)))
    }
}

/// Whether one letter is wrong, missing or too many, or two of them changed places.
fn is_one_slip(written: &[char], meant: &[char]) -> bool {
    let begin = written.iter().zip(meant).take_while(|(one, other)| one == other).count();
    let (written, meant) = (&written[begin..], &meant[begin..]);
    let end = written.iter().rev().zip(meant.iter().rev()).take_while(|(one, other)| one == other).count();
    match (&written[..written.len() - end], &meant[..meant.len() - end]) {
        ([] | [_], [] | [_]) => true,
        ([first, second], [third, fourth]) => (first, second) == (fourth, third),
        _ => false,
    }
}

/// It has no mark at its beginning, only numbers that fit each other.
fn is_tga(head: &[u8]) -> bool {
    let &[_, table, how, _, _, _, _, colours, _, _, _, _, a, b, c, d, bits, _, ..] = head else { return false };
    let has_size = (a, b) != (0, 0) && (c, d) != (0, 0);
    let is_told = match how {
        1 | 9 => table == 1 && bits == 8 && matches!(colours, 15 | 16 | 24 | 32),
        2 | 10 => table < 2 && matches!(bits, 15 | 16 | 24 | 32),
        3 | 11 => table == 0 && matches!(bits, 8 | 16),
        _ => false,
    };
    has_size && is_told
}

/// The pictures of Netpbm: a letter and a number, and the size in digits. Those with fractions of light have another letter.
fn netpbm(head: &[u8]) -> Option<Kind> {
    let &[b'P', how, room, ..] = head else { return None };
    let lines = head[2..].split(|&sign| sign == b'\n').filter(|line| !line.trim_ascii_start().starts_with(b"#"));
    let mut words = lines.flat_map(|line| line.split(u8::is_ascii_whitespace)).filter(|word| !word.is_empty());
    let mut is_number = || words.next().is_some_and(|word| word.iter().all(u8::is_ascii_digit));
    match how {
        _ if !room.is_ascii_whitespace() => None,
        b'1'..=b'6' if is_number() && is_number() => Some(Kind::Ppm),
        b'7' if holds(head, b"\nDEPTH ") && holds(head, b"\nENDHDR") => Some(Kind::Ppm),
        b'F' | b'f' if is_number() && is_number() => Some(Kind::Hdr),
        _ => None,
    }
}

fn holds(bytes: &[u8], part: &[u8]) -> bool {
    bytes.windows(part.len()).any(|w| w == part)
}

/// A comic is an archive that only its name tells apart. Many have the name of another archive than they are.
fn as_comic(kind: Kind, named: Option<Kind>) -> Kind {
    match kind {
        _ if !named.is_some_and(comic::is) => kind,
        Kind::Zip => Kind::Cbz,
        Kind::Rar => Kind::Cbr,
        Kind::SevenZip => Kind::Cb7,
        Kind::Tar => Kind::Cbt,
        _ => kind,
    }
}

fn or_named(kind: Kind, named: Option<Kind>, others: &[Kind]) -> Kind {
    named.filter(|name| others.contains(name)).unwrap_or(kind)
}

fn marked(head: &[u8], named: Option<Kind>) -> Option<Kind> {
    let at = |from: usize, mark: &[u8]| head.get(from..).is_some_and(|rest| rest.starts_with(mark));
    let second = head.get(1).copied().unwrap_or(0);
    // The name of its first table, in plain letters.
    let has_a_table = head.get(12..16).is_some_and(|name| name.iter().all(|sign| (0x20..0x7F).contains(sign)));
    Some(match () {
        () if at(0, &[0xFF, 0xD8, 0xFF]) => Kind::Jpeg,
        () if at(0, b"\x89PNG\r\n\x1A\n") => Kind::Png,
        () if at(0, &mail::WINMAIL) => Kind::Winmail,
        () if at(0, b"GIF87a") || at(0, b"GIF89a") => Kind::Gif,
        () if at(0, b"BM") && at(6, &[0; 4]) => Kind::Bmp,
        () if at(0, &[0, 0, 1, 0]) && !at(4, &[0, 0]) && head.len() > 22 => Kind::Ico,
        () if at(0, &[0xFF, 0x0A]) || at(4, b"JXL ") => Kind::Jxl,
        () if at(4, b"jP  ") => Kind::Jp2,
        () if at(0, b"\0MRM") || at(6, b"HEAPCCDR") => Kind::Raw,
        () if at(0, b"FUJIFILMCCD-RAW") || at(0, b"IIRO") || at(0, b"IIU\0") || at(8, b"CR\x02") => Kind::Raw,
        () if at(0, b"II*\0") || at(0, b"MM\0*") => or_named(Kind::Tiff, named, &[Kind::Raw]),
        () if at(0, b"II+\0") || at(0, b"MM\0+") => Kind::Tiff,
        () if at(0, b"RIFF") => match head.get(8..12)? {
            b"WEBP" => Kind::WebP,
            b"WAVE" => Kind::Wav,
            b"AVI " => Kind::Avi,
            b"RMID" => Kind::Midi,
            form if form.starts_with(b"CDR") => Kind::Cdr,
            _ => return None,
        },
        () if at(4, b"ftyp") => brand(head)?,
        () if at(0, b"MThd") => Kind::Midi,
        () if at(4, b"moov") || at(4, b"mdat") || at(4, b"wide") => Kind::Mov,
        () if at(0, &[0x1A, 0x45, 0xDF, 0xA3]) => {
            if holds(head, b"webm") {
                Kind::WebM
            } else {
                or_named(Kind::Mkv, named, &[Kind::Mka])
            }
        }
        () if at(0, &[0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11]) => or_named(Kind::Wmv, named, &[Kind::Wma]),
        () if at(0, &[0, 0, 1, 0xBA]) || at(0, &[0, 0, 1, 0xB3]) => Kind::Mpeg,
        () if [0, 4].iter().any(|from| (0..3).all(|packet| at(from + packet * (188 + from), b"G"))) => Kind::Ts,
        () if at(0, b"FLV\x01") => Kind::Flv,
        () if at(0, b"fLaC") => Kind::Flac,
        () if at(0, b"OggS") && (holds(head, b"\x80theora") || holds(head, b"\x01video\0")) => Kind::Ogv,
        () if at(0, b"OggS") => Kind::Ogg,
        () if at(0, b"caff\0\x01") => Kind::Caf,
        () if at(0, b"MAC ") || at(0, b"MACF") => Kind::Ape,
        () if at(0, b"wvpk") => Kind::Wv,
        () if at(0, b"TTA1") || at(0, b"TTA2") => Kind::Tta,
        () if at(0, b"DSD \x1C\0\0\0") => Kind::Dsf,
        () if at(0, b".snd\0") => Kind::Au,
        () if DTS.iter().any(|mark| at(0, mark)) => Kind::Dts,
        () if at(0, &[0x0B, 0x77]) && head.get(5).is_some_and(|told| told >> 3 <= 16) => Kind::Ac3,
        () if at(0, &[0x06, 0x0E, 0x2B, 0x34, 0x02, 0x05, 0x01, 0x01, 0x0D, 0x01, 0x02]) => Kind::Mxf,
        () if at(0, &[0x1F, 0x07, 0x00]) && at(80, &[0x3F, 0x07, 0x00]) => Kind::Dv,
        () if at(0, b".RMF\0") => Kind::Rm,
        () if at(0, b"DDS |\0\0\0") => Kind::Dds,
        () if at(0, &[0x76, 0x2F, 0x31, 0x01]) => Kind::Exr,
        () if at(0, b"#?RADIANCE") || at(0, b"#?RGBE") => Kind::Hdr,
        () if at(0, b"qoif") => Kind::Qoi,
        () if at(0, &[0x0A]) && matches!(second, 0 | 2..=5) && at(2, &[1]) && matches!(head.get(3), Some(1 | 2 | 4 | 8)) => {
            Kind::Pcx
        }
        () if let Some(kind) = netpbm(head) => kind,
        () if at(0, b"FORM") && at(8, b"AIF") => Kind::Aiff,
        () if at(0, b"#!AMR") => Kind::Amr,
        () if at(0, b"ID3") => or_named(Kind::Mp3, named, &[Kind::Aac]),
        () if at(0, &[0xFF]) && second & 0xF6 == 0xF0 => Kind::Aac,
        () if at(0, &[0xFF]) && second & 0xE6 == 0xE2 => Kind::Mp3,
        () if at(0, b"%!PS") || at(0, &[0xC5, 0xD0, 0xD3, 0xC6]) => or_named(Kind::Eps, named, &[Kind::Ai]),
        () if holds(&head[..head.len().min(1024)], b"%PDF-") => or_named(Kind::Pdf, named, &[Kind::Ai]),
        () if at(0, b"8BPS") => Kind::Psd,
        () if at(60, b"BOOKMOBI") || at(60, b"TEXtREAd") => Kind::Mobi,
        () if at(0, b"ASEF") => Kind::Ase,
        () if palette::is_aco(head, (head.len() as u64) < HEAD) => Kind::Aco,
        () if dxf::is_one(head) => Kind::Dxf,
        () if dwg::is_one(head) => Kind::Dwg,
        () if metafile::is_emf(head) => Kind::Emf,
        () if metafile::is_wmf(head) => Kind::Wmf,
        () if at(0, b"glTF") => Kind::Glb,
        () if at(0, b"ply\n") || at(0, b"ply\r") => Kind::Ply,
        () if at(0, b"wOFF") => Kind::Woff,
        () if at(0, b"wOF2") => Kind::Woff2,
        () if at(0, b"OTTO") => Kind::Otf,
        () if at(0, b"ttcf\0") => or_named(Kind::Ttf, named, &[Kind::Otf]),
        () if (at(0, &[0, 1, 0, 0]) || at(0, b"true")) && at(4, &[0]) && has_a_table => Kind::Ttf,
        () if at(0, &[b'7', b'z', 0xBC, 0xAF, 0x27, 0x1C]) => Kind::SevenZip,
        () if at(0, b"Rar!\x1A\x07") => Kind::Rar,
        () if at(257, b"ustar") => Kind::Tar,
        () if at(0, &[0x1F, 0x8B, 8]) => or_named(Kind::Gzip, named, &[Kind::Svg, Kind::Emf, Kind::Wmf]),
        () if at(0, b"BZh") && at(4, b"1AY&") => Kind::Bzip2,
        () if at(0, b"\xFD7zXZ\0") => Kind::Xz,
        () if at(0, b"PK\x05\x06") => Kind::Zip,
        () if at(0, b"MZ") && head.len() > 64 => Kind::Exe,
        () => return None,
    })
}

/// How the sounds of a disc begin, in whole numbers and in those of 14 bits, the higher byte first or last.
const DTS: [&[u8]; 5] =
    [&[0x7F, 0xFE, 0x80, 0x01], &[0xFE, 0x7F, 0x01, 0x80], &[0x1F, 0xFF, 0xE8, 0x00], &[0xFF, 0x1F, 0x00, 0xE8], b"DTSHDHDR"];

/// The first brand of an ISO file can be a general one; the ones after it tell more.
fn brand(head: &[u8]) -> Option<Kind> {
    let length = u32::from_be_bytes(head.get(..4)?.try_into().ok()?) as usize;
    let brands = head.get(8..length.min(head.len()))?;
    let any = |mark: &[u8]| brands.chunks(4).any(|brand| brand == mark);
    Some(match brands.get(..4)? {
        b"avif" | b"avis" => Kind::Avif,
        b"mif1" | b"msf1" if any(b"avif") || any(b"avis") => Kind::Avif,
        b"heic" | b"heix" | b"heim" | b"heis" | b"hevc" | b"hevx" | b"mif1" | b"msf1" => Kind::Heic,
        b"crx " => Kind::Raw,
        b"qt  " => Kind::Mov,
        b"M4A " | b"M4B " => Kind::M4a,
        _ => Kind::Mp4,
    })
}

/// The list of names at the end of a ZIP file, or nothing when the file is cut off.
fn directory(file: &mut (impl Read + Seek)) -> io::Result<Vec<u8>> {
    let length = file.seek(SeekFrom::End(0))?;
    file.seek(SeekFrom::Start(length.saturating_sub((u16::MAX as usize + DIRECTORY_END) as u64)))?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail)?;
    let end = tail.windows(4).rposition(|w| w == b"PK\x05\x06");
    let Some(place) = end.and_then(|at| tail.get(at + 12..at + 20)) else { return Ok(Vec::new()) };
    section(file, u32_at(place, 4), u64::from(u32_at(place, 0)).min(LARGEST_DIRECTORY))
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn section(file: &mut (impl Read + Seek), start: impl Into<u64>, length: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.seek(SeekFrom::Start(start.into()))?;
    file.take(length).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn package(head: &[u8], names: &[u8]) -> Kind {
    let types: [(&[u8], Kind); 5] = [
        (b"application/x-vnd.corel", Kind::Cdr),
        (b"application/epub+zip", Kind::Epub),
        (b"application/vnd.oasis.opendocument.text", Kind::Odt),
        (b"application/vnd.oasis.opendocument.spreadsheet", Kind::Ods),
        (b"application/vnd.oasis.opendocument.presentation", Kind::Odp),
    ];
    let parts: [(&[u8], Kind); 7] = [
        (b"word/document", Kind::Docx),
        (b"xl/workbook", Kind::Xlsx),
        (b"ppt/presentation", Kind::Pptx),
        (b"Document.archive", Kind::Procreate),
        (b"3D/3dmodel.model", Kind::ThreeMf),
        (b"content/riffData.cdr", Kind::Cdr),
        (b"doc.kml", Kind::Kmz),
    ];
    let told = types.into_iter().find(|(mark, _)| holds(head, mark));
    told.or_else(|| parts.into_iter().find(|(name, _)| holds(names, name))).map_or(Kind::Zip, |(_, kind)| kind)
}

/// The part of an old Office file that lists its streams.
fn stream_names(file: &mut (impl Read + Seek), head: &[u8]) -> io::Result<Vec<u8>> {
    if head.len() < 512 {
        return Ok(Vec::new());
    }
    let sector = 1u64 << head[30].min(12);
    section(file, (u64::from(u32_at(head, 48)) + 1) * sector, 8192)
}

fn old_office(names: &[u8]) -> Option<Kind> {
    [
        ("WordDocument", Kind::Doc),
        ("Workbook", Kind::Xls),
        ("Book", Kind::Xls),
        ("PowerPoint Document", Kind::Ppt),
        ("__substg1.0_", Kind::Msg),
    ]
    .into_iter()
    .find(|(stream, _)| holds(names, &stream.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>()))
    .map(|(_, kind)| kind)
}

fn text(head: &[u8], named: Option<Kind>) -> Option<Kind> {
    use Kind::{Ass, Css, Csv, Eml, Html, Ics, Json, Mbox, Md, Sbv, Srt, Sub, Tsv, Txt, Url, Vcf, Vtt, Xml, Yaml};
    if let Some(kind) = subtitles::kind_of(head, named.is_some_and(subtitles::is)) {
        return Some(kind);
    }
    let plain = or_named(
        Txt,
        named,
        &[
            Csv,
            Tsv,
            Html,
            Json,
            Xml,
            Yaml,
            Md,
            Url,
            Css,
            Srt,
            Vtt,
            Ass,
            Sub,
            Sbv,
            Eml,
            Mbox,
            Kind::GeoJson,
            Kind::Obj,
            Kind::Gltf,
        ],
    );
    if head.starts_with(&[0xFF, 0xFE]) || head.starts_with(&[0xFE, 0xFF]) || charset::is_in_pairs(head) {
        return Some(plain);
    }
    let printable = |b: &u8| *b >= 0x20 || matches!(b, b'\t' | b'\n' | b'\r' | 0x0C);
    if head.is_empty() || !head.iter().all(printable) {
        return None;
    }
    let start = String::from_utf8_lossy(head);
    if let Some(kind) = mail::kind_of(&start).filter(|_| matches!(plain, Txt | Eml | Mbox | Ics | Vcf)) {
        return Some(kind);
    }
    let start = start.trim_start_matches('\u{FEFF}').trim_start().to_lowercase();
    if let Some(kind) = maps::kind_of(&start).filter(|_| matches!(plain, Txt | Json | Xml | Kind::GeoJson)) {
        return Some(kind);
    }
    Some(if start.starts_with(r"{\rtf") {
        Kind::Rtf
    } else if matches!(plain, Txt | Json) && body::is_scene(&start) {
        Kind::Gltf
    } else if plain == Txt && body::is_obj(&start) {
        Kind::Obj
    } else if start.starts_with("[internetshortcut]") {
        Kind::Url
    } else if start.starts_with("gimp palette") {
        Kind::Gpl
    } else if start.starts_with("#define ") && start.contains("_width ") && start.contains("_bits[") {
        Kind::Xbm
    } else if start.starts_with("<!doctype html") || start.starts_with('<') && start.contains("<html") {
        Kind::Html
    } else if start.starts_with('<') && start.contains("<svg") {
        Kind::Svg
    } else if start.starts_with("<?xml") && plain == Txt && named != Some(Txt) {
        Xml
    } else {
        plain
    })
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn inside(bytes: &[u8], name: &str) -> Option<Kind> {
        Kind::inside(&mut Cursor::new(bytes), Kind::named(Path::new(name))).unwrap()
    }

    #[test]
    fn no_two_kinds_share_an_ending() {
        let mut endings: Vec<_> = Kind::ALL.iter().flat_map(|kind| kind.endings()).collect();
        let count = endings.len();
        endings.sort();
        endings.dedup();
        assert_eq!(endings.len(), count);
    }

    #[test]
    fn pictures_and_sounds_without_a_plain_mark_are_known_by_their_numbers() {
        let tga = [0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 0, 48, 0, 24, 0, 1, 2, 3];
        assert_eq!(inside(&tga, "a.tga"), Some(Kind::Tga));
        assert_eq!(inside(&tga, "a.dat"), None);
        assert_eq!(inside(b"P6\n# made by hand\n64 48\n255\n\x01\x02", "a.dat"), Some(Kind::Ppm));
        assert_eq!(inside(b"PF\n64 48\n-1.0\n\x01\x02", "a.dat"), Some(Kind::Hdr));
        assert_eq!(inside(b"P1 is the first of them", "a.txt"), Some(Kind::Txt));
        assert_eq!(inside(b"#define a_width 8\n#define a_height 1\nstatic char a_bits[] = { 0x01 };", "a.h"), Some(Kind::Xbm));
        assert_eq!(inside(b"OggS\0\x02\0\0\0\0\0\0\0\0\x80theora", "a.ogg"), Some(Kind::Ogv));
        assert_eq!(inside(b"\x1A\x45\xDF\xA3\x42\x82matroska", "a.mka"), Some(Kind::Mka));
        assert_eq!(inside(b"\x1A\x45\xDF\xA3\x42\x82matroska", "a.mkv"), Some(Kind::Mkv));
    }

    #[test]
    fn a_wrong_name_does_not_hide_what_a_file_is() {
        assert_eq!(inside(b"\0\0\0\x18ftypmif1\0\0\0\0mif1heic", "photo.jpg"), Some(Kind::Heic));
        assert_eq!(inside(b"\0\0\0\x18ftypmif1\0\0\0\0mif1avif", "photo.heic"), Some(Kind::Avif));
        assert_eq!(inside(b"%PDF-1.7\n", "attachment.dat"), Some(Kind::Pdf));
    }

    #[test]
    fn the_name_decides_only_between_kinds_that_share_their_bytes() {
        assert_eq!(inside(b"%PDF-1.7\n", "logo.ai"), Some(Kind::Ai));
        assert_eq!(inside(b"%PDF-1.7\n", "logo.psd"), Some(Kind::Pdf));
        assert_eq!(inside(b"II*\0\x08\0\0\0", "shot.dng"), Some(Kind::Raw));
        assert_eq!(inside(b"a;b\n1;2\n", "table.csv"), Some(Kind::Csv));
        assert_eq!(inside(b"a;b\n1;2\n", "table.png"), Some(Kind::Txt));
        assert_eq!(inside(b"{\"a\": 1}", "a.json"), Some(Kind::Json));
        assert_eq!(inside(b"<?xml version='1.0'?><a/>", "a.gpx"), Some(Kind::Xml));
        assert_eq!(inside(b"<?xml version='1.0'?><a/>", "a.txt"), Some(Kind::Txt));
        assert_eq!(
            inside("a;b".encode_utf16().chain([10; 8]).flat_map(u16::to_le_bytes).collect::<Vec<_>>().as_slice(), "a.csv"),
            Some(Kind::Csv)
        );
    }

    #[test]
    fn an_ending_with_one_slip_is_known_for_what_was_meant() {
        let nearly = |ending: &str| Kind::nearly(ending).collect::<Vec<_>>();
        for (written, meant) in [
            ("kpg", Kind::Jpeg),
            ("JPGG", Kind::Jpeg),
            ("jg", Kind::Jpeg),
            ("pgn", Kind::Png),
            ("pds", Kind::Psd),
            ("G\u{130}F", Kind::Gif),
        ] {
            assert!(nearly(written).contains(&meant), "{written}: {:?}", nearly(written));
        }
        for other in ["jpg", "JPG", "jpg~", "bak", "tmp", "crdownload", "js", "py", "", "kpgg"] {
            assert_eq!(nearly(other), [], "{other}");
        }
    }

    #[test]
    fn a_name_is_wrong_only_when_it_is_known_to_be() {
        let suits = |kind: Kind, name: &str| kind.suits(Path::new(name));
        for (kind, name) in [
            (Kind::Txt, "settings.ini"),
            (Kind::Xml, "route.tcx"),
            (Kind::Txt, "page.ts"),
            (Kind::Zip, "game.apk"),
            (Kind::Exe, "driver.sys"),
            (Kind::Jpeg, "a.JPEG"),
            (Kind::Tiff, "shot.mos"),
        ] {
            assert!(suits(kind, name), "{name}");
        }
        for (kind, name) in [
            (Kind::Pdf, "attachment.dat"),
            (Kind::Pdf, "attachment"),
            (Kind::Txt, "note"),
            (Kind::Jpeg, "a.png"),
            (Kind::Txt, "a.docx"),
            (Kind::Exe, "invoice.pdf"),
            (Kind::Mp4, "film.ts"),
        ] {
            assert!(!suits(kind, name), "{name}");
        }
    }

    #[test]
    fn what_is_empty_or_unknown_has_no_kind() {
        assert_eq!(inside(b"", "a.jpg"), None);
        assert_eq!(inside(&[7, 1, 0, 200, 3, 9], "a.jpg"), None);
        assert_eq!(inside(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1], "a.doc"), None);
    }

    #[test]
    fn text_in_an_older_encoding_is_still_text() {
        assert_eq!(inside(b"\xDE\xFDk ve d\xFCzg\xFCn", "not.txt"), Some(Kind::Txt));
    }
}
