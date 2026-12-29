use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::comic;
use crate::document::Loss;
use crate::error::{Error, Result, guarded};
use crate::form::{Area, Rules};
use crate::inside;
use crate::kind::{Family, Kind};
use crate::mail;
use crate::maps;
use crate::media::{self, Bounds, Film, Frames, Look, Pages, Progress, Stretch};
use crate::packed::{self, Packed};
pub use crate::packed::{Password, is_locked, opened_with, weight};
use crate::pdf::Choices;
use crate::place::{self, Part};
use crate::procreate::Procreate;
use crate::qr::{Code, Level};
use crate::recovery;
use crate::scanned;
use crate::speech::Care;
use crate::subtitles::tracks::{self, Tracks};
use crate::tables::{self, Tables};
use crate::touch::Touch;
use crate::traces::{self, Trace};
use crate::writing::{self, Writing};
use crate::{
    body, cdr, drawn_over, dwg, eps, font, illustrator, office, palette, pdf, photoshop, psd, qr, speech, subtitles, svg, text,
    touch, tune,
};

/// What is wanted of a file.
#[derive(Clone, Default)]
pub struct Goal {
    /// Design files have a usual one; everything else has to be told.
    pub kind: Option<Kind>,
    /// The most bytes the result may have.
    pub limit: Option<u64>,
    /// What a form asks of a photo; it stands above the limit.
    pub form: Option<Rules>,
    /// The part of the photo the form gets.
    pub area: Option<Area>,
    pub choices: Choices,
    /// Whether the text in the pictures of the pages can be found and copied in the result, a PDF.
    pub searchable: bool,
    /// A sheet of paper that was photographed becomes a page that lies straight, a PDF unless another kind is named.
    pub straighten: bool,
    /// Of a picture: whether its background goes, and how much larger it becomes.
    pub touch: Touch,
    /// Of a sound that becomes a picture.
    pub look: Look,
    /// Of a video that becomes a picture, or several.
    pub frames: Frames,
    /// The part of a sound or a video that is wanted: the second it begins with, and the one it ends with unless it goes on to the
    /// end.
    pub part: Option<(f64, Option<f64>)>,
    /// The only sound track of a film that is wanted, counted from 0. Without it a sound is made of the first one, and a video
    /// keeps all.
    pub sound: Option<usize>,
    /// How many colours a picture keeps at the most that is drawn over with lines. Without it as many as it has.
    pub colours: Option<usize>,
    /// What is seen while a sound plays that becomes a video. Without it that is its cover.
    pub picture: Option<PathBuf>,
    /// What is in an archive goes into a folder.
    pub unpack: bool,
    /// How many pictures a second the video of these subtitles has, for the files that count in them.
    pub rate: Option<f64>,
    /// Files of subtitles that go into a video, each as a track that can be shown or not.
    pub subtitles: Vec<PathBuf>,
    /// A text becomes a code, and a picture what its codes say.
    pub code: Option<Code>,
    /// Whose voice reads a document out. Without it that is one for its language.
    pub voice: Option<String>,
    /// With how much care what is said in a sound is written down. With it that is done even if a video has subtitles.
    pub care: Option<Care>,
    /// Of a locked archive, as its owner typed it.
    pub password: Option<Password>,
    /// Layers of a design file that the result goes without, named as its losses name them.
    pub without: Vec<String>,
    /// What the result shall not tell about whoever made it, and how.
    pub untold: Vec<Trace>,
    /// Of pages that are read as pictures.
    pub reading: scanned::Wish,
    /// Whether changes that are marked in a document of Word are refused, instead of accepted.
    pub refuses_changes: bool,
    /// A small file goes beside the result that gives the original back together with it, where that can be.
    pub recovery: bool,
    /// The result has to be a single file, so only the first page of several is drawn.
    pub only_first: bool,
    /// Whether `<name>.report.json` goes beside the result of a design file.
    pub written_report: bool,
}

/// What came of a file. Only the losses go into the written report.
#[derive(Debug, Serialize)]
pub struct Report {
    /// A folder when several pages became pictures, or an archive was unpacked.
    #[serde(skip)]
    pub output: PathBuf,
    #[serde(skip)]
    pub bytes_before: u64,
    #[serde(skip)]
    pub bytes_after: u64,
    /// The small file that gives the original back, and its bytes.
    #[serde(skip)]
    pub recovery: Option<(PathBuf, u64)>,
    /// How many names of layers a design file has.
    #[serde(skip)]
    pub layers: usize,
    pub losses: Vec<Loss>,
}

type Make = fn(&Path, (Kind, Kind), &Goal, &Path) -> Result<Vec<Loss>>;

#[derive(Clone, Copy)]
enum Way {
    Drawing,
    Layers,
    /// A surface in three dimensions.
    Body,
    /// Its pages without what only the program needs that made it.
    Plain,
    Pages,
    /// Pictures out of a video.
    Stills,
    Media,
    /// By the program that the document belongs to.
    Office,
    Text,
    Tables,
    Writing,
    /// Set on pages by our own code.
    Print,
    /// By a function that reads one file and writes another at once.
    Made(Make),
    /// Subtitles out of a video.
    Tracks,
    /// The video as it is, and subtitles with it.
    Titled,
    Searchable,
    /// Between pages and an archive of pictures.
    Comic,
    /// Read out by a voice.
    Spoken,
    /// What is said, written down.
    Heard,
    /// From one archive into another.
    Repack,
    Unpack,
    /// The same bytes under a name that tells what they are.
    Copy,
}

const CODE: Way =
    Way::Made(|input, kinds, goal, output| qr::convert(input, kinds, goal.code.unwrap_or(Code::Qr(Level::M)), output));

const LISTED: Way =
    Way::Made(|input, kinds, _, output| Ok(mail::convert(input, kinds, output)?.into_iter().map(of_all).collect()));

const MAPPED: Way =
    Way::Made(|input, kinds, _, output| Ok(maps::convert(input, kinds, output)?.into_iter().map(of_all).collect()));

fn way(from: Kind, to: Kind) -> Option<Way> {
    match (from, to) {
        (Kind::Eps, Kind::Eps) | (Kind::Ai, Kind::Ai) => None,
        (Kind::Emf | Kind::Wmf, Kind::Svg) => Some(Way::Made(|input, _, _, output| svg::as_svg(input, output))),
        (Kind::Emf | Kind::Wmf, to) => way(Kind::Svg, to),
        (Kind::Ai | Kind::Eps | Kind::Pdf | Kind::Cdr | Kind::Svg | Kind::Dxf | Kind::Dwg, Kind::Psd | Kind::Eps | Kind::Ai)
        | (Kind::Psd, Kind::Eps | Kind::Ai | Kind::Pdf) => Some(Way::Drawing),
        (Kind::Eps, to) => way(Kind::Ai, to),
        (Kind::Dwg, Kind::Dxf) => Some(Way::Made(|input, _, _, output| dwg::to_dxf(input, output))),
        (Kind::Dxf, Kind::Dwg) => Some(Way::Made(|input, _, _, output| dwg::from_dxf(input, output))),
        (Kind::Dwg, Kind::Dwg) => None,
        (Kind::Svg | Kind::Dxf | Kind::Dwg, Kind::Pdf) => Some(Way::Made(|input, _, _, output| svg::as_pdf(input, output))),
        (Kind::Svg | Kind::Dxf | Kind::Dwg, to) if to == Kind::Png || media::can(Kind::Png, to) => Some(Way::Media),
        (Kind::Dxf | Kind::Dwg, Kind::Svg) => Some(Way::Made(|input, _, _, output| svg::as_svg(input, output))),
        (Kind::Svg, Kind::Svg) | (Kind::Dxf, Kind::Dxf) => None,
        (Kind::Svg | Kind::Dxf | Kind::Dwg, to) => {
            way(Kind::Ai, to).filter(|way| matches!(way, Way::Drawing | Way::Text | Way::Writing))
        }
        (Kind::Cdr, Kind::Cdr) => None,
        (Kind::Cdr, Kind::Pdf) => Some(Way::Made(|input, _, _, output| cdr::read::as_pdf(input, output))),
        (Kind::Cdr, to) if !svg::is(to) => way(Kind::Ai, to),
        (Kind::Cdr, Kind::Svg | Kind::Dxf | Kind::Dwg)
        | (Kind::Ai | Kind::Pdf | Kind::Psd, Kind::Cdr | Kind::Svg | Kind::Dxf | Kind::Dwg) => Some(Way::Drawing),
        _ if body::can(from, to) => Some(Way::Body),
        (from, to) if body::is(from) && to.family() == Family::Video => media::can(Kind::Mkv, to).then_some(Way::Media),
        (from, to) if body::is(from) => (to == Kind::Png || media::can(Kind::Png, to)).then_some(Way::Media),
        (Kind::Procreate, Kind::Psd) => Some(Way::Layers),
        (Kind::Ai, Kind::Pdf) => Some(Way::Plain),
        _ if text::can(from, to) => Some(Way::Text),
        _ if subtitles::can(from, to) => {
            Some(Way::Made(|input, kinds, goal, output| subtitles::convert(input, kinds, goal.rate, output)))
        }
        _ if font::can(from, to) => Some(Way::Made(|input, kinds, _, output| font::convert(input, kinds, output))),
        _ if palette::can(from, to) => Some(Way::Made(|input, kinds, _, output| palette::convert(input, kinds, output))),
        _ if from == Kind::Url && qr::can(from, to) => Some(CODE),
        _ if tracks::can(from, to) => Some(Way::Tracks),
        _ if media::can_be_drawn(from, to) => Some(Way::Pages),
        _ if media::can(from, to) => Some(Way::Media),
        _ if drawn_over::can(from, to) => Some(Way::Drawing),
        _ if media::can_be_still(from, to) => Some(Way::Stills),
        _ if office::can(from, to) => Some(Way::Office),
        _ if has_paper(from) && media::can_be_drawn(Kind::Pdf, to) => Some(Way::Pages),
        _ if mail::can(from, to) => Some(LISTED),
        _ if maps::can(from, to) => Some(MAPPED),
        _ if tables::can(from, to) => Some(Way::Tables),
        _ if writing::can(from, to) => Some(Way::Writing),
        _ if writing::can_print(from, to) => Some(Way::Print),
        _ if comic::can(from, to) => Some(Way::Comic),
        _ if speech::can(from, to) => Some(Way::Spoken),
        _ if speech::can_be_written(from, to) => Some(Way::Heard),
        _ if packed::can(from, to) => Some(Way::Repack),
        _ => None,
    }
}

fn usual(from: Kind) -> Option<Kind> {
    match from {
        Kind::Ai | Kind::Eps | Kind::Pdf => Some(Kind::Cdr),
        Kind::Procreate => Some(Kind::Psd),
        _ => None,
    }
}

fn same_folder(file: &Path, folder: &Path) -> bool {
    let of_file = file.canonicalize().ok().and_then(|path| path.parent().map(Path::to_owned));
    of_file.is_some() && of_file == folder.canonicalize().ok()
}

/// Whoever opens the PDF can switch them on.
const HIDDEN_TOO: &str = "its hidden layers are in it too, switched off";

/// What Illustrator itself would write beside the PDF is known to nobody else.
const AS_PDF: &str = "opens in Illustrator as a PDF does: layers and text stay, live effects do not";

/// All kinds, those first that people make of such a file most.
fn by_use(from: Kind) -> impl Iterator<Item = Kind> {
    let first: &[Kind] = match from.family() {
        // Few videos have subtitles, so these come last.
        Family::Video => &[
            Kind::Mp4,
            Kind::Mp3,
            Kind::Gif,
            Kind::Jpeg,
            Kind::Mov,
            Kind::Mkv,
            Kind::WebM,
            Kind::Avi,
            Kind::M4a,
            Kind::Aac,
            Kind::Wav,
            Kind::Flac,
            Kind::Ogg,
            Kind::Aiff,
            Kind::Png,
            Kind::WebP,
            Kind::Avif,
            Kind::Srt,
            Kind::Vtt,
            Kind::Txt,
        ],
        _ if from == Kind::Psd => {
            &[Kind::Cdr, Kind::Jpeg, Kind::Png, Kind::Pdf, Kind::Ai, Kind::Svg, Kind::Eps, Kind::Dxf, Kind::Dwg]
        }
        _ if from == Kind::Svg => {
            &[Kind::Png, Kind::Pdf, Kind::Cdr, Kind::Jpeg, Kind::Ai, Kind::Psd, Kind::Eps, Kind::Dxf, Kind::Dwg]
        }
        _ if matches!(from, Kind::Emf | Kind::Wmf) => {
            &[Kind::Svg, Kind::Png, Kind::Pdf, Kind::Cdr, Kind::Ai, Kind::Jpeg, Kind::Psd, Kind::Eps, Kind::Dxf, Kind::Dwg]
        }
        _ if from == Kind::Cdr => {
            &[Kind::Pdf, Kind::Ai, Kind::Psd, Kind::Jpeg, Kind::Png, Kind::Svg, Kind::Eps, Kind::Dxf, Kind::Dwg]
        }
        _ if from == Kind::Dxf => {
            &[Kind::Pdf, Kind::Dwg, Kind::Svg, Kind::Cdr, Kind::Ai, Kind::Png, Kind::Jpeg, Kind::Psd, Kind::Eps]
        }
        _ if from == Kind::Dwg => {
            &[Kind::Pdf, Kind::Dxf, Kind::Svg, Kind::Cdr, Kind::Ai, Kind::Png, Kind::Jpeg, Kind::Psd, Kind::Eps]
        }
        _ if from == Kind::Stl => &[Kind::ThreeMf, Kind::Obj, Kind::Glb, Kind::Png, Kind::Mp4, Kind::Ply],
        _ if from == Kind::ThreeMf => &[Kind::Stl, Kind::Obj, Kind::Glb, Kind::Png, Kind::Mp4, Kind::Ply],
        _ if matches!(from, Kind::Glb | Kind::Gltf) => {
            &[Kind::Glb, Kind::Stl, Kind::Obj, Kind::ThreeMf, Kind::Png, Kind::Mp4, Kind::Ply]
        }
        _ if body::is(from) => &[Kind::Stl, Kind::Glb, Kind::ThreeMf, Kind::Obj, Kind::Png, Kind::Mp4, Kind::Ply],
        Family::Picture => &[Kind::Jpeg, Kind::Png, Kind::Pdf, Kind::WebP, Kind::Avif, Kind::Svg, Kind::Cdr, Kind::Dxf],
        Family::Sound => &[
            Kind::Mp3,
            Kind::Wav,
            Kind::M4a,
            Kind::Txt,
            Kind::Srt,
            Kind::Png,
            Kind::Mp4,
            Kind::Flac,
            Kind::Ogg,
            Kind::Aac,
            Kind::Aiff,
            Kind::Vtt,
        ],
        _ if from == Kind::Pdf => &[
            Kind::Jpeg,
            Kind::Png,
            Kind::Cdr,
            Kind::Docx,
            Kind::Txt,
            Kind::Md,
            Kind::Xlsx,
            Kind::Html,
            Kind::Ai,
            Kind::Psd,
            Kind::Svg,
            Kind::Eps,
            Kind::Dxf,
            Kind::Dwg,
            Kind::Epub,
            Kind::Cbz,
        ],
        _ if comic::is(from) => &[Kind::Pdf, Kind::Cbz, Kind::Zip, Kind::SevenZip],
        Family::Archive => &[Kind::Zip, Kind::SevenZip, Kind::Pdf, Kind::Cbz],
        _ if matches!(from, Kind::Ai | Kind::Eps) => {
            &[Kind::Cdr, Kind::Pdf, Kind::Psd, Kind::Svg, Kind::Jpeg, Kind::Png, Kind::Ai, Kind::Eps, Kind::Dxf, Kind::Dwg]
        }
        _ if matches!(from, Kind::Pptx | Kind::Odp) => &[Kind::Pdf, Kind::Pptx, Kind::Jpeg, Kind::Png, Kind::Md, Kind::Txt],
        _ if mail::is_one(from) => &[Kind::Pdf, Kind::Eml, Kind::Docx, Kind::Html, Kind::Txt, Kind::Md, Kind::Jpeg, Kind::Png],
        _ if mail::can_be_lists(from) => &[Kind::Xlsx, Kind::Csv, Kind::Pdf, Kind::Docx, Kind::Html, Kind::Txt, Kind::Md],
        _ if from == Kind::Mobi => &[Kind::Epub, Kind::Pdf, Kind::Docx, Kind::Txt, Kind::Html, Kind::Md],
        _ if writing::can(from, Kind::Md) || from == Kind::Md => {
            &[Kind::Pdf, Kind::Docx, Kind::Html, Kind::Md, Kind::Txt, Kind::Xlsx, Kind::Csv]
        }
        _ if office::is_document(from) => &[Kind::Pdf, Kind::Docx, Kind::Xlsx, Kind::Pptx],
        _ if maps::is(from) => &[Kind::Gpx, Kind::Kml, Kind::GeoJson, Kind::Xlsx, Kind::Csv],
        _ if tables::can(from, Kind::Csv) || from == Kind::Csv => &[Kind::Xlsx, Kind::Csv, Kind::Json],
        _ if font::is(from) => &[Kind::Woff, Kind::Ttf, Kind::Otf, Kind::Pdf],
        _ if palette::is(from) => &[Kind::Ase, Kind::Css, Kind::Aco, Kind::Pdf, Kind::Png],
        _ if from == Kind::Url => &[Kind::Svg, Kind::Png],
        _ if subtitles::is(from) => &[Kind::Srt, Kind::Vtt, Kind::Txt, Kind::Ass, Kind::Sub, Kind::Sbv],
        _ => &[],
    };
    first.iter().chain(Kind::ALL.iter().filter(|kind| !first.contains(kind))).copied()
}

/// Whether it has pages once a PDF was made of it.
fn has_paper(from: Kind) -> bool {
    office::is_document(from) || writing::can_print(from, Kind::Pdf)
}

/// The program of Office without which this cannot be made here, where this computer does not have it.
pub fn lacking(from: Kind, to: Kind) -> Option<&'static str> {
    let is_by_us = |to| writing::can_print(from, to) || writing::can(from, to) || tables::can(from, to);
    match way(from, to)? {
        Way::Office if !is_by_us(to) => office::lacking(from),
        Way::Pages if has_paper(from) && !writing::can_print(from, Kind::Pdf) => office::lacking(from),
        _ => None,
    }
}

/// What a file of this kind can become.
pub fn offers(from: Kind) -> impl Iterator<Item = Kind> {
    by_use(from).filter(move |&to| to != from && way(from, to).is_some())
}

/// What this very file can become: a page or a text without a table is not offered as one.
pub fn offers_of(from: Kind, path: &Path) -> Vec<Kind> {
    let is_table = |to| matches!(way(from, to), Some(Way::Tables));
    let has_table = offers(from).any(is_table) && tables::may_have_table(path, from);
    offers(from).filter(|&to| (has_table || !is_table(to)) && has_parts_for(from, to, path)).collect()
}

/// What every file of this kind can become, whatever is in it: all that can be told by a name alone.
pub fn sure_offers(from: Kind) -> impl Iterator<Item = Kind> {
    let depends = move |to| match to {
        Kind::Ics | Kind::Vcf => true,
        Kind::Pdf | Kind::Cbz => from.family() == Family::Archive && !comic::is(from),
        _ => maps::is(to) && !maps::is(from),
    };
    offers(from).filter(move |&to| !depends(to))
}

/// Whether a table that becomes a calendar has days, one that becomes cards of people has names, one that becomes a map
/// has places, and an archive that becomes a book has pictures.
fn has_parts_for(from: Kind, to: Kind, path: &Path) -> bool {
    match to {
        Kind::Ics | Kind::Vcf => mail::suits(path, from, to),
        _ if maps::is(to) => maps::suits(path, from),
        Kind::Pdf | Kind::Cbz if from.family() == Family::Archive => comic::suits(path, from),
        _ => true,
    }
}

/// Whether a file is named for something it is not, and a copy with the right ending helps. A program that is named like
/// a document stays as it is: with its own ending it would start.
pub fn is_misnamed(from: Kind, path: &Path) -> bool {
    !from.suits(path) && from.family() != Family::Program
}

/// What somebody meant who gave a file of this kind an ending that is none: what it can become, or what it is.
pub fn meant(from: Kind, ending: &str) -> impl Iterator<Item = Kind> {
    // Plain text goes by any ending: `notes.tex` is no slip.
    let is_text = matches!(from, Kind::Txt | Kind::Csv | Kind::Tsv | Kind::Html | Kind::Json | Kind::Xml | Kind::Yaml | Kind::Md);
    Kind::nearly(ending).filter(move |&to| !is_text && (to == from || way(from, to).is_some()))
}

/// Whether a picture of this kind becomes that by being drawn over with lines, each colour an area.
pub fn is_drawn_over(from: Kind, to: Kind) -> bool {
    matches!(way(from, to), Some(Way::Drawing)) && drawn_over::can(from, to)
}

/// Whether a file becomes a better one of its own kind: its letters in UTF-8, and what is damaged set right.
pub fn can_be_mended(from: Kind) -> bool {
    subtitles::is(from)
}

/// Whether what is in it can go into a folder.
pub fn can_unpack(from: Kind) -> bool {
    packed::can_unpack(from) || mail::can_unpack(from)
}

/// Whether this very file has something in it that can go into a folder.
pub fn has_files(from: Kind, path: &Path) -> bool {
    packed::can_unpack(from) || mail::has_files(path, from)
}

/// Whether the result can be a folder: of one picture for each page, or one file for each track of subtitles.
pub fn can_be_a_folder(from: Kind, to: Kind) -> bool {
    match way(from, to) {
        Some(Way::Pages | Way::Tracks) => true,
        Some(Way::Tables) => tables::can_be_several(from, to),
        Some(Way::Writing) => writing::can_be_several(from, to),
        _ => false,
    }
}

/// A drawing becomes a picture by way of one that loses nothing.
fn in_dots(from: Kind) -> Kind {
    if svg::is(from) { Kind::Png } else { from }
}

/// What a file of this kind can be when it must not weigh more than was asked; its own kind is often one of them.
pub fn fits(from: Kind) -> impl Iterator<Item = Kind> {
    by_use(from).filter(move |&to| media::can_fit(in_dots(from), to))
}

fn chosen(from: Kind, is_misnamed: bool, goal: &Goal) -> Result<(Kind, Way)> {
    let wanted = goal.kind;
    if goal.unpack {
        return if can_unpack(from) { Ok((from, Way::Unpack)) } else { Err(Error::Lacks("packed file")) };
    }
    if !goal.subtitles.is_empty() {
        let to = wanted.unwrap_or(tracks::carrier(from));
        let fits = goal.limit.is_none() || media::can_fit(from, to);
        let is_able = from.family() == Family::Video && tracks::carrier(to) == to && fits;
        return if is_able { Ok((to, Way::Titled)) } else { Err(Error::CannotBecome { from, to }) };
    }
    if goal.code.is_some() {
        let to = wanted.unwrap_or(if media::is_picture(from) { Kind::Txt } else { Kind::Svg });
        return if qr::can(from, to) { Ok((to, CODE)) } else { Err(Error::CannotBecome { from, to }) };
    }
    if goal.searchable {
        let is_able =
            (from == Kind::Pdf && !goal.straighten) || from == Kind::Psd || matches!(way(from, Kind::Pdf), Some(Way::Media));
        let to = Some(Kind::Pdf).filter(|&to| is_able && wanted.is_none_or(|wanted| wanted == to));
        return to.map(|to| (to, Way::Searchable)).ok_or(Error::CannotBecome { from, to: wanted.unwrap_or(Kind::Pdf) });
    }
    if goal.straighten {
        let to = wanted.unwrap_or(Kind::Pdf);
        return if media::can_straighten(from, to) { Ok((to, Way::Media)) } else { Err(Error::CannotBecome { from, to }) };
    }
    let of_a_film = |to: Kind| {
        let is_moving = goal.frames == Frames::Moving;
        match (goal.frames.suit(from, to), is_moving) {
            (true, _) if is_moving && media::can(from, to) => Ok((to, Way::Media)),
            (true, _) => Ok((to, Way::Stills)),
            (_, true) => Err(Error::StandsStill(to)),
            _ => Err(Error::NoStill(to)),
        }
    };
    let usual_of_a_film = if goal.frames == Frames::Moving { Kind::Gif } else { Kind::Jpeg };
    if let Some(to) = wanted.filter(|&to| speech::can_be_written(from, to))
        && (goal.care.is_some() || from.family() == Family::Sound)
    {
        return Ok((to, Way::Heard));
    }
    if goal.part.is_some() {
        let is_film = goal.frames != Frames::Best;
        let to = wanted.unwrap_or(if is_film { usual_of_a_film } else { media::cut_as(from) });
        if goal.form.is_some() || matches!(goal.frames, Frames::At(_)) || is_film && from.family() != Family::Video {
            return Err(Error::NoPart(to));
        }
        // A GIF of a video always moves.
        let is_picture = to.family() == Family::Picture && to != Kind::Gif && from.family() == Family::Video;
        return match media::can_cut(from, to, goal.limit.is_some()) {
            _ if is_film => of_a_film(to),
            true => Ok((to, Way::Media)),
            false if is_picture && (goal.limit.is_none() || media::can_fit(from, to)) => {
                of_a_film(to).map_err(|_| Error::NoPart(to))
            }
            false => Err(Error::NoPart(to)),
        };
    }
    if let Some(rules) = &goal.form {
        return media::for_a_form(in_dots(from), wanted, rules).map(|to| (to, Way::Media)).ok_or(Error::NotForAForm(from));
    }
    // The film as it is, with one of its sounds.
    if goal.sound.is_some() && goal.limit.is_none() && from.family() == Family::Video && wanted == Some(from) {
        return Ok((from, Way::Media));
    }
    if goal.frames != Frames::Best && from.family() == Family::Video {
        return of_a_film(wanted.unwrap_or(usual_of_a_film));
    }
    if goal.limit.is_some() {
        let from = in_dots(from);
        let to = wanted.or(media::usual_when_small(from));
        let way = |to| if media::can(from, to) || from == to { Way::Media } else { Way::Stills };
        return to.filter(|&to| media::can_fit(from, to)).map(|to| (to, way(to))).ok_or(Error::CannotFit { from, to });
    }
    let is_cleaned = !goal.untold.is_empty() && traces::can(from);
    match wanted.or(if is_cleaned { Some(from) } else { usual(from) }) {
        Some(to) if to == from && (is_misnamed || is_cleaned) => Ok((to, Way::Copy)),
        Some(to) => way(from, to).map(|way| (to, way)).ok_or(Error::CannotBecome { from, to }),
        None if offers(from).next().is_some() => Err(Error::Undecided(from)),
        None => Err(Error::NoOffer(from)),
    }
}

pub struct Job {
    pub input: PathBuf,
    /// Of the result, without its ending.
    pub name: String,
}

/// The files to convert: `input` itself, or every file directly inside it that can reach the goal.
/// A damaged file is still one of them when its name says that it can.
pub fn jobs(input: &Path, goal: &Goal) -> Result<Vec<Job>> {
    if !input.is_dir() {
        return Ok(named(vec![input.to_owned()]));
    }
    let is_touched = !goal.touch.is_none();
    let able = |path: &Path, kind: Option<Kind>| {
        if is_touched {
            return kind.is_some_and(touch::can);
        }
        let way = |from| chosen(from, is_misnamed(from, path), goal).ok();
        kind.is_some_and(|from| {
            way(from).is_some_and(|(to, way)| {
                (!matches!(way, Way::Tables) || tables::may_have_table(path, from))
                    && (to == from || has_parts_for(from, to, path))
            })
        })
    };
    let mut files = Vec::new();
    for entry in fs::read_dir(input)? {
        let entry = entry?;
        let path = entry.path();
        // Office puts such a file beside a document that is open, and it has the same ending.
        let is_mark = entry.file_name().to_string_lossy().starts_with("~$");
        if !is_mark && path.is_file() && (able(&path, Kind::named(&path)) || able(&path, Kind::of(&path).unwrap_or(None))) {
            files.push(path);
        }
    }
    // Whoever wants a folder of songs as MP3 does not mean the picture of the cover, whoever wants one of photos as JPG no
    // still of a video, and whoever wants one of videos as MP4 no song.
    let crosses = |path: &PathBuf| {
        let from = Kind::of(path).unwrap_or(None).or(Kind::named(path));
        let is_still = |from, to| goal.frames == Frames::Best && matches!(way(from, to), Some(Way::Stills));
        from.zip(goal.kind).is_some_and(|(from, to)| {
            media::crosses(from, to) || is_still(from, to) || media::can_stand(from, to) && goal.picture.is_none()
        })
    };
    if files.iter().any(|path| !crosses(path)) {
        files.retain(|path| !crosses(path));
    }
    // Whoever wants the subtitles or texts of a folder means the files of them, if there are any beside sounds and videos.
    let is_film = |path: &PathBuf| {
        Kind::of(path).unwrap_or(None).is_some_and(|from| goal.kind.is_some_and(|to| speech::can_be_written(from, to)))
    };
    if files.iter().any(|path| !is_film(path)) {
        files.retain(|path| !is_film(path));
    }
    files.retain(|path| !packed::is_opened_with_another(path));
    files.sort();
    Ok(named(files))
}

/// What a result is called that has the file's name: `trip.jpg` and `trip.tar.gz` are both called trip.
pub fn stem(file: &Path) -> String {
    let whole = packed::stem(file);
    let file = whole.as_deref().unwrap_or(file);
    let stem = file.file_stem().unwrap_or_default();
    let ending = file.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    let is_tar = Path::new(stem).extension().is_some_and(|inner| inner.eq_ignore_ascii_case("tar"));
    let whole = Path::new(stem).file_stem().filter(|_| is_tar && ["gz", "bz2", "xz"].contains(&ending.as_str()));
    whole.unwrap_or(stem).to_string_lossy().into_owned()
}

/// Results are named after their files. Two files that differ in their endings alone keep these: `logo.ai.cdr`, `logo.pdf.cdr`.
fn named(files: Vec<PathBuf>) -> Vec<Job> {
    let mut counts = HashMap::new();
    for file in &files {
        *counts.entry(stem(file).to_lowercase()).or_insert(0) += 1;
    }
    let name = |file: &Path| {
        let stem = stem(file);
        if counts[&stem.to_lowercase()] == 1 { stem } else { file.file_name().unwrap_or_default().to_string_lossy().into_owned() }
    };
    files.iter().map(|file| Job { input: file.clone(), name: name(file) }).collect()
}

/// Writes the result into `folder`. The input is only read.
pub fn convert(job: &Job, folder: &Path, overwrite: bool, goal: &Goal, progress: Progress) -> Result<Report> {
    with_notice(job, folder, overwrite, goal, progress, |_| Ok(()))
}

/// A folder rule must remember the actual name before another pass can see the result.
pub(crate) fn with_notice(
    job: &Job,
    folder: &Path,
    overwrite: bool,
    goal: &Goal,
    progress: Progress,
    notice: impl FnOnce(&Path) -> Result<()> + Send,
) -> Result<Report> {
    media::put_away();
    guarded(|| {
        if goal.touch.is_none() {
            convert_here(job, folder, overwrite, goal, progress, notice)
        } else {
            convert_touched(job, folder, overwrite, goal, progress, notice)
        }
    })
}

/// The picture without its background, or larger, takes the place of the file, and becomes what was asked for.
fn convert_touched(
    Job { input, name }: &Job,
    folder: &Path,
    overwrite: bool,
    goal: &Goal,
    progress: Progress,
    notice: impl FnOnce(&Path) -> Result<()>,
) -> Result<Report> {
    const TOUCHED: f32 = 0.9;
    let from = Kind::of(input)?.ok_or(Error::Unknown)?;
    let as_png = |to: Option<Kind>| Error::CannotBecome { from, to: to.unwrap_or(Kind::Png) };
    if !touch::can(from) || goal.straighten || goal.searchable || goal.code.is_some() || goal.recovery {
        return Err(as_png(goal.kind));
    }
    // What was seen through before stays so without another word.
    let usual = if goal.form.is_some() || goal.touch.no_ground || !media::can(Kind::Png, from) { Kind::Png } else { from };
    let kind = if goal.form.is_some() { goal.kind } else { Some(goal.kind.unwrap_or(usual)) };
    let is_last = kind == Some(Kind::Png) && goal.limit.is_none() && goal.form.is_none();
    let rest = Goal { touch: Touch::default(), kind, ..goal.clone() };
    if !is_last {
        chosen(Kind::Png, false, &rest)?;
    }
    fs::create_dir_all(folder)?;
    let part = Part::folder(&folder.join(format!("{name}.touched")))?;
    // Without an ending it is taken for a PNG that needs only its right name.
    let touched = Job { input: part.0.join("picture"), name: name.clone() };
    let share = if is_last { 1.0 } else { TOUCHED };
    let losses = media::touch(input, from, goal.touch, &touched.input, is_last, &|done| progress(done * share))?;
    if let Some(note) = place::origin_of(input) {
        place::write_origin(&touched.input, &note);
    }
    let may_replace = overwrite && !same_folder(input, folder);
    let after = |done: f32| progress(share + done * (1.0 - share));
    let mut report = convert_here(&touched, folder, may_replace, &rest, &after, notice)?;
    report.bytes_before = fs::metadata(input)?.len();
    report.losses.retain(|loss| losses.iter().all(|before| before.what != loss.what));
    report.losses.splice(0..0, losses);
    Ok(report)
}

fn convert_here(
    Job { input, name }: &Job,
    folder: &Path,
    overwrite: bool,
    goal: &Goal,
    progress: Progress,
    notice: impl FnOnce(&Path) -> Result<()>,
) -> Result<Report> {
    let from = Kind::of(input)?.ok_or(Error::Unknown)?;
    let (kind, way) = chosen(from, is_misnamed(from, input), goal)?;
    let original = input;
    let stand_in = if goal.refuses_changes && from == Kind::Docx {
        Some((traces::before_changes(original, &folder.join(format!("{name}.docx")))?, Vec::new()))
    } else if matches!(from, Kind::Ai | Kind::Eps | Kind::Pdf) && !matches!(way, Way::Copy) {
        illustrator::stand_in(original, &folder.join(format!("{name}.pdf")))?
    } else if from == Kind::Cdr && !matches!(way, Way::Copy | Way::Made(_) | Way::Drawing) {
        Some(cdr::read::stand_in(original, &folder.join(format!("{name}.pdf")))?)
    } else if svg::is(from) && !matches!(way, Way::Copy | Way::Made(_)) {
        Some(svg::stand_in(original, &folder.join(format!("{name}.pdf")))?)
    } else {
        None
    };
    let input = stand_in.as_ref().map_or(original.as_path(), |(part, _)| &part.0);
    // One picture is written smaller by those who know pictures, and they need no layers to show the file.
    let (way, layered) = if (from, kind) == (Kind::Psd, Kind::Pdf) && matches!(way, Way::Drawing) {
        let layered = photoshop::layered(&fs::read(input)?, name).ok().flatten();
        (if layered.is_some() { way } else { Way::Media }, layered)
    } else {
        (way, None)
    };
    let is_book = from == Kind::Svg && stand_in.is_some() && Pages::open(input, Kind::Pdf)?.count() > 1;
    // Each page of a drawing becomes a picture of its own, as those of a PDF do.
    let way = match way {
        Way::Media if is_book && kind.family() == Family::Picture => self::way(Kind::Ai, kind).unwrap_or(way),
        way => way,
    };
    let mut of_body = Vec::new();
    const TURNING: f32 = 0.7;
    let is_turning = body::is(from) && kind.family() == Family::Video && matches!(way, Way::Media);
    let turned = if is_turning {
        fs::create_dir_all(folder)?;
        let part = Part::of(&folder.join(format!("{name}.turning.mkv")))?;
        of_body = body::turn(original, from, &part.0, &|done| progress(done * TURNING))?;
        Some(part)
    } else {
        None
    };
    // An AIFF for a WAV, as nothing becomes what it is.
    let is_played = from == Kind::Midi && !matches!(way, Way::Copy);
    let (form, played_as) = if kind == Kind::Wav { (tune::Form::Aiff, Kind::Aiff) } else { (tune::Form::Wav, Kind::Wav) };
    let played = if is_played {
        fs::create_dir_all(folder)?;
        Some(tune::play(original, &folder.join(name), form, &|done| progress(done * TURNING))?)
    } else {
        None
    };
    let after = |done: f32| progress(TURNING + done * (1.0 - TURNING));
    let progress: Progress = if is_turning || is_played { &after } else { progress };
    let in_dots = if is_turning {
        turned
    } else if (svg::is(from) || body::is(from)) && matches!(way, Way::Media) {
        fs::create_dir_all(folder)?;
        let part = Part::of(&folder.join(format!("{name}.dots.png")))?;
        if body::is(from) {
            const LONGEST: usize = 2000;
            let (dots, losses) = body::draw(original, from, LONGEST)?;
            fs::write(&part.0, dots)?;
            of_body = losses;
        } else {
            of_body = svg::draw(original, input, &part.0)?;
        }
        Some(part)
    } else {
        None
    };
    let input = in_dots.as_ref().or(played.as_ref()).map_or(input, |part| &part.0);
    let from = match from {
        _ if is_turning => Kind::Mkv,
        _ if is_played => played_as,
        _ if in_dots.is_some() => Kind::Png,
        Kind::Eps => Kind::Ai,
        _ if svg::is(from) => Kind::Ai,
        Kind::Cdr if stand_in.is_some() => Kind::Ai,
        from => from,
    };
    let bounds = match (&goal.form, goal.limit) {
        _ if goal.straighten => Bounds::Straight,
        (Some(rules), _) => Bounds::Form(rules, goal.area),
        (None, limit) if let Some(picture) = goal.picture.as_ref().filter(|_| media::can_stand(from, kind)) => {
            Bounds::Under(picture, limit)
        }
        (None, Some(limit)) => Bounds::Bytes(limit),
        (None, None) => Bounds::Drawn(goal.look),
    };
    // The pages of a document are those of the PDF that is made of it.
    let paper = if matches!(way, Way::Pages) && has_paper(from) {
        fs::create_dir_all(folder)?;
        let part = Part::of(&folder.join(format!("{name}.pdf")))?;
        let by_us = || writing::print(input, from, &part.0, name, progress);
        let losses = if office::is_document(from) {
            match office::write(input, from, Kind::Pdf, &part.0, progress) {
                Err(Error::NoOffice(_)) if writing::can_print(from, Kind::Pdf) => by_us()?,
                losses => losses?,
            }
        } else {
            by_us()?
        };
        Some((part, losses))
    } else {
        None
    };
    let pages = match &paper {
        Some((part, _)) => Some(Pages::open(&part.0, Kind::Pdf)?),
        None if matches!(way, Way::Pages) => Some(Pages::open(input, from)?),
        None => None,
    };
    let opened = if matches!(way, Way::Body) { Some(body::Opened::open(input, from, kind)?) } else { None };
    let film = if matches!(way, Way::Stills) {
        let span = goal.part.map(|wanted| media::span(input, wanted)).transpose()?;
        Some(Film::open(Stretch { path: input, span, sound: None })?)
    } else {
        None
    };
    let (way, tracks) = match way {
        Way::Tracks => match Tracks::open(input, goal.only_first) {
            // Few videos have subtitles, but most have somebody who speaks.
            Err(Error::Lacks(_)) if speech::Care::default().is_here() => (Way::Heard, None),
            tracks => (way, Some(tracks?)),
        },
        way => (way, None),
    };
    let tables = if matches!(way, Way::Tables) { Some(Tables::open(input, from, kind, progress)?) } else { None };
    let writing =
        if matches!(way, Way::Writing) { Some(Writing::open_as(input, from, kind, &goal.reading, progress)?) } else { None };
    let is_packed = matches!(way, Way::Repack | Way::Unpack) && !mail::can_unpack(from);
    let packed = if is_packed { Some(Packed::open(input, from, goal.password.as_ref())?) } else { None };
    if matches!(
        way,
        Way::Media
            | Way::Office
            | Way::Body
            | Way::Pages
            | Way::Stills
            | Way::Plain
            | Way::Text
            | Way::Tables
            | Way::Writing
            | Way::Print
            | Way::Made(_)
            | Way::Tracks
            | Way::Titled
            | Way::Searchable
            | Way::Comic
            | Way::Spoken
            | Way::Heard
            | Way::Repack
            | Way::Unpack
    ) && let Some(name) = goal.without.first()
    {
        return Err(Error::NoLayer(name.clone()));
    }
    let parts = pages.as_ref().map(|pages| pages.count() as usize);
    let parts = parts.or(tables.as_ref().map(Tables::count)).or(writing.as_ref().map(Writing::count));
    let drawing = if matches!(way, Way::Drawing) {
        let (mut drawing, mut losses) = if let Some(layered) = layered {
            layered
        } else if drawn_over::can(from, kind) {
            drawn_over::read(input, (from, kind), name, goal.colours)?
        } else if from == Kind::Psd {
            photoshop::drawing(&fs::read(input)?, name)?
        } else if from == Kind::Cdr {
            cdr::read::read(fs::read(input)?, name)?
        } else {
            let choices = Choices { is_free: kind != Kind::Cdr, ..goal.choices };
            let (mut drawing, losses) = illustrator::read(fs::read(input)?, name, choices)?;
            if is_book {
                drawing.share_out();
            }
            (drawing, losses)
        };
        let layers = drawing.count_names();
        drawing.leave_out(&goal.without, &mut losses)?;
        if kind.is_of_lines() && goal.without.is_empty() {
            drawn_over::over_pictures(input, from, &mut drawing, &mut losses)?;
        }
        Some((drawing, layers, losses))
    } else {
        None
    };
    let parts = parts.or(drawing
        .as_ref()
        .filter(|_| svg::is(kind) || matches!(kind, Kind::Psd | Kind::Eps))
        .map(|(drawing, ..)| drawing.pages.len()));
    let parts = parts.or(film.as_ref().map(|film| film.count(goal.frames)));
    let is_folder = opened.as_ref().is_some_and(body::Opened::is_folder)
        || !goal.only_first && parts.is_some_and(|parts| parts > 1)
        || tracks.as_ref().is_some_and(|tracks| tracks.count() > 1);
    let mark = tracks.as_ref().map_or("", |tracks| tracks.mark());
    let result_path = folder.join(if is_folder || matches!(way, Way::Unpack) {
        name.clone()
    } else {
        format!("{name}{mark}.{}", kind.endings()[0])
    });
    let report_path = (goal.written_report && matches!(kind, Kind::Cdr | Kind::Psd) && matches!(way, Way::Drawing | Way::Layers))
        .then(|| folder.join(format!("{name}.report.json")));
    if !goal.untold.is_empty() && !traces::can(kind) {
        return Err(Error::CannotClean(kind));
    }
    // A result beside the originals could take the place of one of them.
    let beside = same_folder(original, folder);
    let may_replace = overwrite && !beside;
    let recovery_path = goal.recovery.then(|| result_path.with_added_extension(recovery::ENDING));
    let names = [Some(&result_path), report_path.as_ref(), recovery_path.as_ref()];
    if !may_replace && let Some(taken) = names.into_iter().flatten().find(|path| path.exists()) {
        return Err(Error::OutputExists(taken.display().to_string()));
    }

    let bytes_before = packed::weight(original).unwrap_or(fs::metadata(original)?.len());
    let (layers, mut losses, result_part) = match way {
        Way::Drawing => {
            let (drawing, layers, mut losses) = drawing.ok_or(Error::Broken)?;
            fs::create_dir_all(folder)?;
            let part = if kind == Kind::Cdr {
                write_part(&result_path, |file| cdr::write(&drawing, file))?
            } else if matches!(kind, Kind::Ai | Kind::Pdf) {
                let (file, laid) = pdf::lay(&drawing)?;
                losses.extend(laid);
                if kind == Kind::Ai {
                    losses.push(of_all(AS_PDF.to_owned()));
                } else if drawing.pages.iter().flat_map(|page| &page.layers).any(|layer| !layer.visible) {
                    losses.push(of_all(HIDDEN_TOO.to_owned()));
                }
                write_part(&result_path, |out| Ok(out.write_all(&file)?))?
            } else if matches!(kind, Kind::Psd | Kind::Eps) {
                let part = if is_folder { Part::folder(&result_path)? } else { Part::of(&result_path)? };
                let mut drawing = drawing;
                let write_all = if kind == Kind::Psd { photoshop::lay::write_all } else { eps::write_all };
                losses.extend(write_all(&mut drawing, name, &part.0, is_folder)?);
                part
            } else {
                let part = if is_folder { Part::folder(&result_path)? } else { Part::of(&result_path)? };
                losses.extend(svg::write_all(&drawing, kind, name, &part.0, is_folder)?);
                part
            };
            (layers, losses, part)
        }
        Way::Layers => {
            let (mut document, source) = Procreate::open(fs::read(input)?)?;
            let layers = document.count_names();
            document.leave_out(&goal.without)?;
            fs::create_dir_all(folder)?;
            let mut written = Vec::new();
            let part = write_part(&result_path, |file| {
                written = psd::write(&document, &source, file)?;
                Ok(())
            })?;
            (layers, [document.losses, written].concat(), part)
        }
        Way::Plain => {
            fs::create_dir_all(folder)?;
            let mut losses = Vec::new();
            let part = write_part(&result_path, |file| {
                losses = pdf::plain(fs::read(input)?, file)?;
                Ok(())
            })?;
            (0, losses.into_iter().map(of_all).collect(), part)
        }
        Way::Copy => {
            fs::create_dir_all(folder)?;
            let part = Part::of(&result_path)?;
            copy(input, &part.0, progress)?;
            (0, Vec::new(), part)
        }
        Way::Pages => {
            let pages = pages.ok_or(Error::Broken)?;
            fs::create_dir_all(folder)?;
            if is_folder {
                let part = Part::folder(&result_path)?;
                (0, pages.write_all(kind, &part.0, name, progress)?, part)
            } else {
                let part = Part::of(&result_path)?;
                (0, pages.write_first(kind, &part.0, progress)?, part)
            }
        }
        Way::Stills => {
            let film = film.ok_or(Error::Broken)?;
            fs::create_dir_all(folder)?;
            if let (true, Frames::Every(seconds)) = (is_folder, goal.frames) {
                let part = Part::folder(&result_path)?;
                (0, film.write_all(seconds, (kind, goal.limit), &part.0, name, progress)?, part)
            } else {
                let part = Part::of(&result_path)?;
                (0, film.write_one(goal.frames, kind, goal.limit, &part.0, progress)?, part)
            }
        }
        Way::Comic => {
            fs::create_dir_all(folder)?;
            let part = Part::of(&result_path)?;
            (0, comic::convert(input, from, goal.password.as_ref(), &part.0, progress)?, part)
        }
        Way::Spoken => {
            fs::create_dir_all(folder)?;
            let part = Part::of(&result_path)?;
            (0, speech::convert(input, (from, kind), goal.voice.as_deref(), &part.0, progress)?, part)
        }
        Way::Heard => {
            fs::create_dir_all(folder)?;
            let part = Part::of(&result_path)?;
            let span = goal.part.map(|wanted| media::span(input, wanted)).transpose()?;
            let sound = Stretch { path: input, span, sound: goal.sound };
            (0, speech::write_down(sound, kind, goal.care.unwrap_or_default(), goal.rate, &part.0, progress)?, part)
        }
        Way::Repack => {
            fs::create_dir_all(folder)?;
            let part = Part::of(&result_path)?;
            let losses = packed.ok_or(Error::Broken)?.write(kind, &part.0, progress)?;
            if let Some(note) = place::origin_of(input) {
                place::write_origin(&part.0, &note);
            }
            (0, losses.into_iter().map(of_all).collect(), part)
        }
        Way::Unpack if mail::can_unpack(from) => {
            fs::create_dir_all(folder)?;
            let part = Part::folder(&result_path)?;
            (0, mail::unpack(input, from, &part.0, progress)?.into_iter().map(of_all).collect(), part)
        }
        Way::Unpack => {
            fs::create_dir_all(folder)?;
            let packed = packed.ok_or(Error::Broken)?;
            let note = place::origin_of(input);
            let (losses, part) = if packed.is_one_file() {
                let part = Part::of(&result_path)?;
                (packed.unpack_one(&part.0, note.as_deref(), progress)?, part)
            } else {
                let part = Part::folder(&result_path)?;
                (packed.unpack(&part.0, name, note.as_deref(), progress)?, part)
            };
            (0, losses.into_iter().map(of_all).collect(), part)
        }
        Way::Office => {
            fs::create_dir_all(folder)?;
            let part = Part::of(&result_path)?;
            let losses = match office::write(input, from, kind, &part.0, progress) {
                // Without a program of Office our own code does what it can.
                Err(Error::NoOffice(_)) if writing::can_print(from, kind) => {
                    writing::print(input, from, &part.0, name, progress)?
                }
                Err(Error::NoOffice(_)) if writing::can(from, kind) => {
                    Writing::open(input, from, kind, progress)?.write_first(&part.0, name)?
                }
                Err(Error::NoOffice(_)) if tables::can(from, kind) => {
                    Tables::open(input, from, kind, progress)?.write_first(&part.0, name)?
                }
                losses => losses?,
            };
            (0, losses.into_iter().map(of_all).collect(), part)
        }
        Way::Text => {
            fs::create_dir_all(folder)?;
            let part = Part::of(&result_path)?;
            (0, text::write(input, from, &part.0, goal.reading.language.as_deref(), progress)?, part)
        }
        Way::Made(make) => {
            fs::create_dir_all(folder)?;
            let part = Part::of(&result_path)?;
            (0, make(input, (from, kind), goal, &part.0)?, part)
        }
        Way::Tracks => {
            let tracks = tracks.ok_or(Error::Broken)?;
            fs::create_dir_all(folder)?;
            if is_folder {
                let part = Part::folder(&result_path)?;
                (0, tracks.write_all(kind, goal.rate, &part.0, name, progress)?, part)
            } else {
                let part = Part::of(&result_path)?;
                (0, tracks.write_first(kind, goal.rate, &part.0, progress)?, part)
            }
        }
        Way::Titled => {
            fs::create_dir_all(folder)?;
            let part = Part::of(&result_path)?;
            (0, tracks::add(input, (from, kind), &goal.subtitles, goal.rate, goal.limit, &part.0, progress)?, part)
        }
        Way::Tables => {
            let tables = tables.ok_or(Error::Broken)?;
            fs::create_dir_all(folder)?;
            let part = if is_folder { Part::folder(&result_path)? } else { Part::of(&result_path)? };
            let losses = if is_folder { tables.write_all(&part.0)? } else { tables.write_first(&part.0, name)? };
            (0, losses.into_iter().map(of_all).collect(), part)
        }
        Way::Writing => {
            let writing = writing.ok_or(Error::Broken)?;
            fs::create_dir_all(folder)?;
            let part = if is_folder { Part::folder(&result_path)? } else { Part::of(&result_path)? };
            let losses = if is_folder { writing.write_all(&part.0, name)? } else { writing.write_first(&part.0, name)? };
            (0, losses.into_iter().map(of_all).collect(), part)
        }
        Way::Print => {
            fs::create_dir_all(folder)?;
            let part = Part::of(&result_path)?;
            (0, writing::print(input, from, &part.0, name, progress)?.into_iter().map(of_all).collect(), part)
        }
        Way::Body => {
            fs::create_dir_all(folder)?;
            let opened = opened.ok_or(Error::Broken)?;
            let part = if is_folder { Part::folder(&result_path)? } else { Part::of(&result_path)? };
            (0, opened.write(name, &part.0)?, part)
        }
        Way::Searchable => {
            fs::create_dir_all(folder)?;
            let part = Part::of(&result_path)?;
            let losses = if from == Kind::Pdf {
                text::make_searchable(input, &part.0, goal.reading.language.as_deref(), progress)?
            } else {
                const DRAWING: f32 = 0.2;
                let pages = Part::of(&result_path)?;
                let drawn = |done: f32| progress(done * DRAWING);
                let mut losses = media::convert(input, from, kind, bounds, &pages.0, &drawn)?;
                let reading = |done: f32| progress(DRAWING + done * (1.0 - DRAWING));
                losses.extend(text::make_searchable(&pages.0, &part.0, goal.reading.language.as_deref(), &reading)?);
                losses
            };
            (0, losses, part)
        }
        Way::Media => {
            fs::create_dir_all(folder)?;
            let part = Part::of(&result_path)?;
            let losses = match (goal.part, goal.sound) {
                (Some(_), _) | (_, Some(_)) => {
                    let span = goal.part.map(|wanted| media::span(input, wanted)).transpose()?;
                    let stretch = Stretch { path: input, span, sound: goal.sound };
                    media::convert(stretch, from, kind, bounds, &part.0, progress)?
                }
                (None, None) => over_media(input, (from, kind), bounds, goal.untold.is_empty(), &part.0, progress)?,
            };
            (0, losses, part)
        }
    };
    losses.extend(paper.into_iter().flat_map(|(_, losses)| losses).map(of_all));
    losses.extend(stand_in.into_iter().flat_map(|(_, losses)| losses).chain(of_body));
    if !goal.untold.is_empty() {
        for file in result_part.files()? {
            losses.extend(traces::clean(&file, kind, &goal.untold)?.into_iter().map(of_all));
        }
    }
    // An archive can lie in the folder where it is unpacked, and hold a file with its own name.
    if result_path.is_dir() {
        let is_original = |path: &Path| path.exists() && path.canonicalize().ok() == original.canonicalize().ok();
        for file in result_part.files()? {
            let target = result_path.join(file.strip_prefix(&result_part.0).unwrap_or(&file));
            if is_original(&target) {
                return Err(Error::OutputExists(target.display().to_string()));
            }
        }
    }
    let bytes_after = result_part.length()?;
    let recovery = if goal.recovery { recovery_of((original, from), &result_part, kind, &result_path, goal)? } else { None };
    if goal.recovery && recovery.is_none() {
        losses.push(of_all(NO_RECOVERY.to_owned()));
    }
    let named = recovery.as_ref().map(|(part, path)| Ok::<_, Error>((path.clone(), part.length()?))).transpose()?;
    let report = Report { output: result_path, bytes_before, bytes_after, recovery: named, layers, losses };
    // The report goes first, so a stop in between never leaves a result without its losses.
    if let Some(path) = report_path {
        let json = serde_json::to_vec_pretty(&report).expect("a report is plain text");
        write_part(&path, |file| Ok(file.write_all(&json)?))?.finish(&path, may_replace)?;
    }
    notice(&report.output)?;
    result_part.finish(&report.output, may_replace)?;
    if let Some((part, path)) = recovery {
        part.finish(&path, may_replace)?;
    }
    Ok(report)
}

const NO_RECOVERY: &str = "there is no recovery file, for it would be about as large as the original";

/// The file that gives the original back, and where it goes: beside the result, with its name.
fn recovery_of(
    (original, from): (&Path, Kind),
    result: &Part,
    to: Kind,
    result_path: &Path,
    goal: &Goal,
) -> Result<Option<(Part, PathBuf)>> {
    // What should not be told would be told by it.
    if !goal.untold.is_empty() || result.0.is_dir() || original.is_dir() {
        return Ok(None);
    }
    let path = result_path.with_added_extension(recovery::ENDING);
    let part = Part::of(&path)?;
    let name = result_path.file_name().unwrap_or_default().to_string_lossy();
    Ok(recovery::write((original, from), (&result.0, to, &name), &part.0)?.then_some((part, path)))
}

/// What was a sound before it became a picture is that sound again, and the other way round. The first file goes along, as it
/// was, unless somebody `keeps` nothing of it on purpose.
fn over_media(
    input: &Path,
    (from, to): (Kind, Kind),
    bounds: Bounds,
    keeps: bool,
    output: &Path,
    progress: Progress,
) -> Result<Vec<Loss>> {
    let not_inside =
        || of_all(if to.family() == Family::Sound { media::NOT_INSIDE_SOUND } else { media::NOT_INSIDE_PICTURE }.to_owned());
    if !media::crosses(from, to) {
        let is_all = matches!(bounds, Bounds::None | Bounds::Drawn(_));
        let mut losses = media::convert(input, from, to, bounds, output, progress)?;
        // The sound that a picture is made of goes on to the next picture, unless only a piece of it is wanted.
        if keeps && let Some(original) = inside::find(input, from)? {
            let first = Part::of(output)?;
            let is_there = is_all && original.take(input, &first.0)? && inside::put(output, to, &first.0, original.kind)?;
            losses.extend((!is_there).then(not_inside));
        }
        return Ok(losses);
    }
    let becomes = |kind| kind == to || media::can(kind, to) && !media::crosses(kind, to);
    let first = Part::of(output)?;
    let whole = match inside::find(input, from)?.filter(|original| becomes(original.kind)) {
        Some(original) if original.take(input, &first.0)? => Some((original.kind, false)),
        _ => None,
    };
    let found = whole.map_or_else(|| media::kept(input, from, &first.0), |found| Ok(Some(found)))?;
    let mut losses = if let Some((kind, is_copy)) = found.filter(|&(kind, _)| becomes(kind)) {
        if let Some(note) = place::origin_of(input) {
            place::write_origin(&first.0, &note);
        }
        let mut losses = if kind == to {
            copy(&first.0, output, progress).map(|()| Vec::new())?
        } else {
            media::convert(&first.0, kind, to, Bounds::None, output, progress)?
        };
        if !is_copy {
            return Ok(losses);
        }
        losses.push(of_all(if to.family() == Family::Sound { media::SMALL_SOUND } else { media::SMALL_PICTURE }.to_owned()));
        losses
    } else {
        media::convert(input, from, to, bounds, output, progress)?
    };
    if keeps && !inside::put(output, to, input, from)? {
        losses.push(not_inside());
    }
    Ok(losses)
}

/// The kind of the file that went into this one when it was made of it.
pub fn carried_in(path: &Path, kind: Kind) -> Option<Kind> {
    Some(inside::find(path, kind).ok()??.kind)
}

/// A loss that no layer has to itself.
fn of_all(what: String) -> Loss {
    Loss { layer: String::new(), what }
}

fn copy(from: &Path, to: &Path, progress: Progress) -> Result<()> {
    let (mut source, mut target) = (File::open(from)?, File::create(to)?);
    let whole = source.metadata()?.len();
    let (mut done, mut block) = (0, vec![0; 1 << 20]);
    loop {
        let length = source.read(&mut block)?;
        if length == 0 {
            break;
        }
        target.write_all(&block[..length])?;
        done += length as u64;
        if progress(done as f32 / whole.max(done) as f32).is_break() {
            return Err(Error::Stopped);
        }
    }
    if let Some(note) = place::origin_of(from) {
        place::write_origin(to, &note);
    }
    Ok(())
}

/// Results get their real name only when they are complete.
fn write_part(path: &Path, write: impl FnOnce(&mut BufWriter<File>) -> Result<()>) -> Result<Part> {
    let part = Part::of(path)?;
    let mut file = BufWriter::new(File::create(&part.0)?);
    write(&mut file)?;
    file.flush()?;
    Ok(part)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packed_tar_is_called_what_the_tar_is() {
        for (file, name) in [
            ("trip.jpg", "trip"),
            ("trip.tar.gz", "trip"),
            ("trip.TAR.XZ", "trip"),
            ("trip.tar.zip", "trip.tar"),
            ("notes.txt.gz", "notes.txt"),
            ("trip.part2.rar", "trip"),
            ("trip.tar.gz.001", "trip"),
        ] {
            assert_eq!(super::stem(Path::new(file)), name);
        }
    }

    #[test]
    fn files_that_differ_in_their_endings_get_results_of_their_own() {
        let files = ["a/Logo.ai", "a/logo.pdf", "a/other.pdf"].map(PathBuf::from).to_vec();
        let names: Vec<_> = named(files).into_iter().map(|job| job.name).collect();
        assert_eq!(names, ["Logo.ai", "logo.pdf", "other"]);
    }

    #[test]
    fn a_form_gets_a_kind_it_takes() {
        let form = |text: &str, kind| Goal { kind, form: Some(Rules::read(text)), ..Goal::default() };
        assert!(matches!(chosen(Kind::Png, false, &form("600x600", None)), Ok((Kind::Jpeg, _))));
        assert!(matches!(chosen(Kind::Jpeg, false, &form("600x600, PNG", None)), Ok((Kind::Png, _))));
        assert!(matches!(chosen(Kind::Heic, false, &form("600x600, JPG or PNG", Some(Kind::Png))), Ok((Kind::Png, _))));
        assert!(matches!(chosen(Kind::Jpeg, false, &form("600x600, JPG", Some(Kind::Png))), Err(Error::NotForAForm(_))));
        assert!(matches!(chosen(Kind::Mp4, false, &form("600x600", None)), Err(Error::NotForAForm(Kind::Mp4))));
        for kind in [Kind::WebP, Kind::Avif, Kind::Gif, Kind::Tiff, Kind::Bmp] {
            assert!(matches!(chosen(Kind::Heic, false, &form("600x600", Some(kind))), Ok((to, Way::Media)) if to == kind));
        }
        assert!(chosen(Kind::Png, false, &form("600x600", Some(Kind::Ico))).is_err());
    }

    #[test]
    fn every_offer_is_kept_and_nothing_else_is_promised() {
        let chosen = |from, kind, limit| super::chosen(from, false, &Goal { kind, limit, ..Goal::default() });
        for &from in Kind::ALL {
            for &to in Kind::ALL {
                let is_offered = offers(from).any(|offer| offer == to) || to == from && can_be_mended(from);
                assert_eq!(is_offered, chosen(from, Some(to), None).is_ok(), "{from} to {to}");
            }
        }
        assert_eq!(offers(Kind::Ai).take(3).collect::<Vec<_>>(), [Kind::Cdr, Kind::Pdf, Kind::Psd]);
        assert_eq!(offers(Kind::Pdf).take(3).collect::<Vec<_>>(), [Kind::Jpeg, Kind::Png, Kind::Cdr]);
        assert!(matches!(chosen(Kind::Ai, None, None), Ok((Kind::Cdr, _))));
        assert!(matches!(chosen(Kind::Ai, Some(Kind::Mp3), None), Err(Error::CannotBecome { .. })));
        assert!(matches!(chosen(Kind::Mov, None, None), Err(Error::Undecided(Kind::Mov))));
        assert!(matches!(chosen(Kind::Exe, None, None), Err(Error::NoOffer(Kind::Exe))));
    }
}
