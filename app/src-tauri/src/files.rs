//! What the window is told of the files that were given to it.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use converter::bind;
use converter::convert::{
    can_be_mended, carried_in, fits, has_files, is_drawn_over, is_locked, is_misnamed, lacking, meant, offers, offers_of,
    opened_with, sure_offers, weight,
};
use converter::error::{Error, Result};
use converter::form::{Area, Rules, Span};
use converter::kind::{Family, Kind};
use converter::media;
use converter::qr;
use converter::recovery;
use converter::scanned;
use converter::speech;
use converter::touch;
use converter::traces;
use serde::Serialize;
use shell::places::is_away;

use crate::stills;
use crate::titles::Sort;

/// Stands among the endings for an archive whose files go into a folder.
pub const FOLDER: &str = "folder";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct File {
    path: PathBuf,
    /// The name without its ending.
    name: String,
    ending: String,
    bytes: u64,
    what: Option<What>,
    /// It lies in the cloud, and reading it would fetch it.
    is_away: bool,
}

/// What the bytes of a file say, whatever its name says.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct What {
    ending: &'static str,
    family: &'static str,
    is_named_right: bool,
    /// Its own ending is one of them when the file has another one and a copy with the right one can be made.
    offers: Vec<&'static str>,
    /// The endings it can have when its size is told, and the one it gets when none is.
    fits: Vec<&'static str>,
    usual_when_small: Option<&'static str>,
    /// What people who have such a file mostly need.
    suggested: Option<&'static str>,
    /// The endings in which it can be cut and have another size.
    sizes: Vec<&'static str>,
    /// The endings of pictures in which a video stands still.
    stills: Vec<&'static str>,
    /// Those of them that can go on moving, the most fitting first.
    moves: Vec<&'static str>,
    /// The endings that a part of it can have; it is a sound or a video then.
    parts: Vec<&'static str>,
    /// The endings beside which a small file may give the original back.
    recovers: Vec<&'static str>,
    /// The endings, its own too, out of which can be taken what it tells beside what it shows.
    cleans: Vec<&'static str>,
    /// Whether a better one of its own kind can be made: letters and times that are wrong are set right.
    mends: bool,
    /// The codes that a short text fits into.
    codes: Vec<Sort>,
    /// The endings for which a picture is drawn over with lines.
    draws: Vec<&'static str>,
    /// The endings it can have when its background goes or it is enlarged; none without the part that does that.
    touches: Vec<&'static str>,
    /// The endings that what is said in it can have.
    hears: Vec<&'static str>,
    /// The program of Office that some of its endings need, where this computer does not have it, and those.
    lacking: Option<(&'static str, Vec<&'static str>)>,
    has_pages: bool,
    can_be_straightened: bool,
    is_locked: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Measures {
    size: Option<(u32, u32)>,
    seconds: Option<f64>,
    sounds: Vec<Heard>,
    has_subtitles: bool,
    /// Whether it is a PDF whose first page is a picture of one.
    is_scanned: bool,
}

/// A sound track of a film.
#[derive(Serialize)]
struct Heard {
    language: String,
    title: String,
    channels: u32,
}

impl From<media::Measures> for Measures {
    fn from(media::Measures { size, seconds, sounds, has_subtitles }: media::Measures) -> Self {
        let one = |media::Heard { language, title, channels }| Heard { language, title, channels };
        Self { size, seconds, sounds: sounds.into_iter().map(one).collect(), has_subtitles, is_scanned: false }
    }
}

#[derive(Serialize)]
pub struct Sight {
    measures: Measures,
    /// As WebP.
    pub picture: Option<Vec<u8>>,
}

/// Of a folder the files directly inside it. An archive in parts is one file.
pub fn of(paths: Vec<PathBuf>) -> Vec<File> {
    let all: Vec<_> = paths.into_iter().flat_map(|path| if path.is_dir() { inside(&path) } else { vec![path] }).collect();
    let given: HashSet<_> = all.iter().cloned().collect();
    all.into_iter().filter(|path| opened_with(path).is_none_or(|main| !given.contains(&main))).filter_map(file).collect()
}

fn inside(folder: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut files: Vec<_> = entries.map(|entry| entry.path()).filter(|path| path.is_file()).collect();
    files.sort_by_cached_key(|path| (parts(path), path.clone()));
    files
}

/// A name as Explorer orders it: picture 2 before picture 10.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    /// How many digits it has without leading zeros, and those.
    Number(usize, String),
    Text(String),
}

fn parts(path: &Path) -> Vec<Part> {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let pieces = name.as_bytes().chunk_by(|one, next| one.is_ascii_digit() == next.is_ascii_digit());
    pieces
        .map(|piece| {
            let piece = String::from_utf8_lossy(piece);
            if piece.starts_with(|first: char| first.is_ascii_digit()) {
                let digits = piece.trim_start_matches('0');
                Part::Number(digits.len(), digits.to_owned())
            } else {
                Part::Text(piece.into_owned())
            }
        })
        .collect()
}

fn file(path: PathBuf) -> Option<File> {
    let text = |part: Option<&std::ffi::OsStr>| part.unwrap_or_default().to_string_lossy().into_owned();
    let bytes = weight(&path).or_else(|| Some(fs::metadata(&path).ok()?.len()))?;
    let ending = text(path.extension());
    let is_away = is_away(&path);
    let what = if is_away {
        // Only its name tells what it is. Nothing can lie below a file, so nothing is opened here.
        let nowhere = path.join(path.file_name()?);
        Kind::named(&path).map(|kind| what(kind, &nowhere))
    } else {
        Kind::of(&path).ok().flatten().map(|kind| what(kind, &path)).or_else(|| way_back(&path))
    };
    Some(File { name: text(path.file_stem()), ending, bytes, what, is_away, path })
}

fn what(kind: Kind, path: &Path) -> What {
    let ending = &path.extension().unwrap_or_default().to_string_lossy();
    let itself = Some(kind).filter(|_| is_misnamed(kind, path));
    let meant = Some(meant(kind, ending).collect::<Vec<_>>()).filter(|all| all.len() == 1 && all[0] != kind);
    let first = |kind: Kind| kind.endings()[0];
    let folder = has_files(kind, path).then_some(FOLDER);
    // Whoever has an archive wants what is in it, and whoever has a letter mostly the letter.
    let is_box = kind.family() == Family::Archive || kind == Kind::Winmail;
    let (first_folder, last_folder) = if is_box { (folder, None) } else { (None, folder) };
    What {
        ending: first(kind),
        family: family(kind),
        is_named_right: kind.suits(path),
        offers: itself
            .map(first)
            .into_iter()
            .chain(first_folder)
            .chain(offers_of(kind, path).into_iter().map(first))
            .chain(last_folder)
            .collect(),
        fits: fits(kind).map(first).collect(),
        usual_when_small: media::usual_when_small(kind).map(first),
        suggested: meant
            .map(|only| only[0])
            .or_else(|| carried(kind, path))
            .or_else(|| suggested(kind))
            .or(itself)
            .map(first)
            .or(folder),
        sizes: std::iter::once(kind).chain(offers(kind)).filter(|&to| can_resize(kind, to)).map(first).collect(),
        stills: offers(kind).filter(|&to| stills::can(kind, to)).map(first).collect(),
        moves: stills::moving(kind).map(first).collect(),
        parts: std::iter::once(kind)
            .chain(offers(kind))
            .filter(|&to| media::can_cut(kind, to, false) || stills::can(kind, to))
            .map(first)
            .collect(),
        recovers: offers(kind).filter(|&to| recovery::suits(kind, to)).map(first).collect(),
        cleans: std::iter::once(kind).chain(offers(kind)).filter(|&to| traces::can(to)).map(first).collect(),
        mends: can_be_mended(kind),
        codes: [Sort::Qr, Sort::Bars, Sort::Matrix].into_iter().filter(|&sort| qr::fits(path, kind, sort.into())).collect(),
        draws: offers(kind).filter(|&to| is_drawn_over(kind, to)).map(first).collect(),
        touches: std::iter::once(kind).chain(offers(kind)).filter(|&to| touch::reaches(kind, to)).map(first).collect(),
        hears: offers(kind).filter(|&to| speech::can_be_written(kind, to)).map(first).collect(),
        lacking: lacking_for(kind),
        has_pages: bind::has_pages(kind),
        can_be_straightened: bind::can_straighten(kind),
        is_locked: is_locked(path, kind),
    }
}

fn family(kind: Kind) -> &'static str {
    match kind.family() {
        Family::Picture => "picture",
        Family::Sound => "sound",
        Family::Video => "video",
        Family::Document => "document",
        Family::Design => "design",
        Family::Archive => "archive",
        Family::Program => "program",
    }
}

/// What can be told of every file of one kind, whatever is in it.
#[derive(Serialize)]
pub struct Format {
    ending: &'static str,
    family: &'static str,
    offers: Vec<&'static str>,
    fits: Vec<&'static str>,
    suggested: Option<&'static str>,
    cleans: bool,
}

/// All kinds of files that can become another one here.
pub fn formats() -> Vec<Format> {
    let first = |kind: Kind| kind.endings()[0];
    let all = Kind::ALL.iter().copied().map(|kind| Format {
        ending: first(kind),
        family: family(kind),
        offers: sure_offers(kind).filter(|&to| lacking(kind, to).is_none()).map(first).collect(),
        fits: fits(kind).map(first).collect(),
        suggested: suggested(kind).map(first),
        cleans: traces::can(kind),
    });
    all.filter(|format| !format.offers.is_empty() && format.family != "program").collect()
}

fn lacking_for(kind: Kind) -> Option<(&'static str, Vec<&'static str>)> {
    let found: Vec<_> = offers(kind).filter_map(|to| Some((lacking(kind, to)?, to.endings()[0]))).collect();
    Some((found.first()?.0, found.into_iter().map(|(_, ending)| ending).collect()))
}

/// A small file that gives an original back can become only that.
fn way_back(path: &Path) -> Option<What> {
    let (original, result) = recovery::names(path).ok()?;
    let kind = |name: &str| Kind::ending(Path::new(name).extension()?.to_str()?);
    let to = kind(&original).filter(|&from| kind(&result).is_some_and(|to| recovery::suits(from, to)))?.endings()[0];
    Some(What {
        ending: recovery::ENDING,
        family: "archive",
        is_named_right: true,
        offers: vec![to],
        fits: Vec::new(),
        usual_when_small: None,
        suggested: Some(to),
        sizes: Vec::new(),
        stills: Vec::new(),
        moves: Vec::new(),
        parts: Vec::new(),
        recovers: Vec::new(),
        cleans: Vec::new(),
        mends: false,
        codes: Vec::new(),
        draws: Vec::new(),
        touches: Vec::new(),
        hears: Vec::new(),
        lacking: None,
        has_pages: false,
        can_be_straightened: false,
        is_locked: false,
    })
}

fn can_resize(from: Kind, to: Kind) -> bool {
    media::can_resize(from, to) || stills::can(from, to) && to != Kind::Ico
}

/// What a form asks of one photo.
#[derive(Serialize)]
pub struct Form {
    size: (u32, u32),
    /// The part of the photo that is kept when nobody chooses another.
    area: Area,
    under: Option<u64>,
    /// The ending the photo gets, if the form says one that it can become.
    ending: Option<&'static str>,
}

/// Nothing when the text does not say how large the photo has to be.
pub fn form(path: &Path, text: &str, size: (u32, u32)) -> Result<Option<Form>> {
    let rules = Rules::read(text);
    if rules.width == Span::default() && rules.height == Span::default() {
        return Ok(None);
    }
    let from = kind(path)?;
    let ending = Some(&rules).filter(|rules| !rules.kinds.is_empty()).and_then(|rules| media::for_a_form(from, None, rules));
    let ending = ending.map(|kind| kind.endings()[0]);
    Ok(Some(Form { size: rules.cut(size, 1.0).kept, area: rules.area(size), under: rules.bytes.most, ending }))
}

/// A picture that was a sound mostly becomes that sound again, and the other way round.
fn carried(kind: Kind, path: &Path) -> Option<Kind> {
    let first = carried_in(path, kind)?;
    offers(kind).any(|to| to == first).then_some(first)
}

fn suggested(kind: Kind) -> Option<Kind> {
    let wanted = match kind {
        Kind::Heic | Kind::Jp2 | Kind::Exr | Kind::Hdr => Kind::Jpeg,
        Kind::Tga | Kind::Dds | Kind::Qoi | Kind::Pcx | Kind::Ppm | Kind::Xbm => Kind::Png,
        Kind::Mov | Kind::Mkv | Kind::Avi | Kind::Wmv | Kind::Mpeg | Kind::Ts | Kind::Flv => Kind::Mp4,
        Kind::Ogv | Kind::Mxf | Kind::Dv | Kind::Rm => Kind::Mp4,
        Kind::Wma | Kind::Amr | Kind::Caf | Kind::Mka | Kind::Ac3 | Kind::Dts | Kind::Au => Kind::Mp3,
        Kind::Ape | Kind::Wv | Kind::Tta | Kind::Dsf => Kind::Flac,
        Kind::Ai => Kind::Cdr,
        Kind::Url => Kind::Svg,
        Kind::Eml | Kind::Msg | Kind::Cbz | Kind::Cbr | Kind::Cb7 | Kind::Cbt => Kind::Pdf,
        Kind::Mbox | Kind::Ics | Kind::Vcf => Kind::Xlsx,
        Kind::Procreate => Kind::Psd,
        Kind::Docx | Kind::Doc | Kind::Odt | Kind::Rtf => Kind::Pdf,
        Kind::Xlsx | Kind::Xls | Kind::Ods => Kind::Pdf,
        Kind::Pptx | Kind::Ppt | Kind::Odp => Kind::Pdf,
        _ => return None,
    };
    offers(kind).find(|&offer| offer == wanted)
}

fn kind(path: &Path) -> Result<Kind> {
    Kind::of(path)?.ok_or(Error::Unknown)
}

pub fn measures(path: &Path) -> Result<Measures> {
    Ok(media::measure(path, kind(path)?)?.into())
}

pub fn look(path: &Path, longest: u32) -> Result<Sight> {
    let kind = kind(path)?;
    let media::Sight { measures, picture } = media::look(path, kind, longest)?;
    let is_scanned = kind == Kind::Pdf && scanned::is_scan(path).unwrap_or(false);
    Ok(Sight { measures: Measures { is_scanned, ..measures.into() }, picture })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ending_with_a_slip_proposes_what_was_meant() {
        let told = |ending: &str| {
            let what = what(Kind::Png, Path::new(&format!("a{ending}")));
            (what.is_named_right, what.suggested, what.offers.contains(&"png"))
        };
        assert_eq!(told(".kpg"), (false, Some("jpg"), true));
        assert_eq!(told(".pgn"), (false, Some("png"), true));
        assert_eq!(told(".dat"), (false, Some("png"), true));
        assert_eq!(told(""), (false, Some("png"), true));
        assert_eq!(told(".png"), (true, None, false));
        assert_eq!(what(Kind::Heic, Path::new("a.hiec")).suggested, Some("jpg"));
        let program = what(Kind::Exe, Path::new("invoice.pdf"));
        assert_eq!((program.is_named_right, program.suggested, program.offers), (false, None, Vec::new()));
    }

    #[test]
    fn every_kind_that_a_folder_can_be_told_of_leads_somewhere() {
        let all = formats();
        let of = |ending: &str| all.iter().find(|format| format.ending == ending).unwrap();
        assert!(of("png").offers.contains(&"jpg") && of("png").fits.contains(&"jpg") && of("png").cleans);
        assert_eq!((of("heic").suggested, of("docx").suggested), (Some("jpg"), Some("pdf")));
        assert!(all.iter().all(|format| format.suggested.is_none_or(|to| format.offers.contains(&to) || to == "cdr")));
        let mut endings: Vec<_> = all.iter().map(|format| format.ending).collect();
        endings.sort_unstable();
        endings.dedup();
        assert_eq!(endings.len(), all.len());
    }

    #[test]
    fn an_archive_in_parts_is_one_file() {
        let folder = std::env::temp_dir().join(format!("converthing-parts-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        for name in ["trip.7z.001", "trip.7z.002", "trip.7z.003", "notes.txt"] {
            fs::write(folder.join(name), "abcd").unwrap();
        }
        let told = |paths| of(paths).into_iter().map(|file| (file.name, file.bytes)).collect::<Vec<_>>();
        let (all, second) = (told(vec![folder.clone()]), told(vec![folder.join("trip.7z.002")]));
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(all, [("notes".to_owned(), 4), ("trip.7z".to_owned(), 12)]);
        assert_eq!(second, [("trip.7z".to_owned(), 12)]);
    }

    #[test]
    fn a_folder_is_listed_as_explorer_shows_it() {
        let folder = std::env::temp_dir().join(format!("converthing-order-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        for name in ["picture 10.png", "Picture 2.png", "picture 1.png", "picture 010.png", "kış 3.png", "7.png"] {
            fs::write(folder.join(name), "").unwrap();
        }
        let names: Vec<_> = of(vec![folder.clone()]).into_iter().map(|file| file.name).collect();
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(names, ["7", "kış 3", "picture 1", "Picture 2", "picture 010", "picture 10"]);
    }
}
