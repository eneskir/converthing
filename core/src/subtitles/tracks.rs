//! Subtitles out of videos, and into them.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::charset;
use crate::document::Loss;
use crate::error::{Error, Result};
use crate::kind::{Family, Kind};
use crate::media::titles::{self, Film, Shape, Title, Track, can_carry};
use crate::media::{self, Bounds, Packet, Progress};
use crate::place::Part;

use super::tongue::{self, Marks};
use super::{Lost, Subtitles, painted, timed};

const FONTS_STAY: &str = "the fonts that the video carries for them stayed there";
const READ: &str = "read from pictures, so letters may be wrong";
/// So many bytes tell where one of them stands in the file.
const PLACE: usize = 40;
const FOREIGN: &str = "Windows has no reader for their language here, so many letters may be wrong";

/// Whether there can be subtitles in a file of this kind that come out as `to`.
pub fn can(from: Kind, to: Kind) -> bool {
    from.family() == Family::Video && (super::is(to) || to == Kind::Txt)
}

/// How the subtitles of one track are got at.
enum Way {
    File(Shape),
    /// Out of its packets: timed text of MP4 files.
    Timed,
    /// Pictures of a DVD.
    Dvd,
    /// FFmpeg knows of it, but cannot read it.
    None,
}

fn way(codec: &str) -> Way {
    match codec {
        "subrip" | "srt" | "text" => Way::File(Shape::Srt),
        "ass" | "ssa" => Way::File(Shape::Ass),
        "webvtt" => Way::File(Shape::Vtt),
        "mov_text" => Way::Timed,
        "hdmv_pgs_subtitle" => Way::File(Shape::Disc),
        "dvd_subtitle" => Way::Dvd,
        "dvb_subtitle" | "xsub" => Way::File(Shape::Dvd),
        "eia_608" | "jacosub" | "microdvd" | "mpl2" | "pjs" | "realtext" | "sami" | "stl" | "subviewer" | "subviewer1"
        | "vplayer" => Way::File(Shape::Told),
        _ => Way::None,
    }
}

/// The tracks of a video that are wanted.
pub struct Tracks<'a> {
    video: &'a Path,
    film: Film,
    /// Of each: what stands behind the name of the video, such as `.tr.forced`.
    marks: Vec<String>,
}

impl<'a> Tracks<'a> {
    /// With `only_one` it is the one that players show.
    pub fn open(video: &'a Path, only_one: bool) -> Result<Self> {
        let mut film = titles::film(video)?;
        if film.tracks.is_empty() {
            return Err(Error::Lacks("subtitle"));
        }
        if only_one {
            let is_whole = |track: &Track| !marks(track).is_forced;
            let best = film.tracks.iter().position(|track| track.is_usual && is_whole(track));
            let best = best.or_else(|| film.tracks.iter().position(is_whole)).unwrap_or(0);
            film.tracks = vec![film.tracks.swap_remove(best)];
        }
        let mut taken = HashSet::new();
        let name = |track: &Track| {
            let told = marks(track).told();
            let numbered = (2..).map(|number| format!("{told}.{number}"));
            let free = std::iter::once(told.clone()).chain(numbered).find(|name| taken.insert(name.clone()));
            free.unwrap_or(told)
        };
        let marks = film.tracks.iter().map(name).collect();
        Ok(Self { video, film, marks })
    }

    pub fn count(&self) -> usize {
        self.film.tracks.len()
    }

    /// What the file of the first one has behind the name of the video.
    pub fn mark(&self) -> &str {
        &self.marks[0]
    }

    /// Writes each track that can be read into a file of its own in `folder`.
    pub fn write_all(&self, to: Kind, rate: Option<f64>, folder: &Path, name: &str, progress: Progress) -> Result<Vec<Loss>> {
        let mut losses = Vec::new();
        let mut made = 0;
        let mut fault = None;
        for (read, mark) in self.read((to, rate), folder, progress)?.into_iter().zip(&self.marks) {
            let file = format!("{name}{mark}.{}", to.endings()[0]);
            let of_it = |what: String| Loss { layer: file.clone(), what };
            match read {
                Ok((text, lost)) => {
                    fs::write(folder.join(&file), text)?;
                    made += 1;
                    losses.extend(lost.0.into_iter().map(of_it));
                }
                Err(Error::Stopped) => return Err(Error::Stopped),
                Err(error) => {
                    losses.push(of_it(format!("it is not there: {error}")));
                    fault = fault.or(Some(error));
                }
            }
        }
        if made == 0 { Err(fault.unwrap_or(Error::Broken)) } else { Ok(losses) }
    }

    /// Writes the first track.
    pub fn write_first(&self, to: Kind, rate: Option<f64>, output: &Path, progress: Progress) -> Result<Vec<Loss>> {
        let (text, lost) = self.read((to, rate), output, progress)?.swap_remove(0)?;
        fs::write(output, text)?;
        Ok(lost.0.into_iter().map(|what| Loss { layer: String::new(), what }).collect())
    }

    /// The text of each file and what it lacks.
    fn read(&self, how: (Kind, Option<f64>), beside: &Path, progress: Progress) -> Result<Vec<Result<(String, Lost)>>> {
        /// Of the work, if there are pictures to read afterwards.
        const TAKING: f32 = 0.3;
        let Film { tracks, seconds, begin, .. } = &self.film;
        let room = Part::folder(&beside.with_added_extension("tracks"))?;
        let file = |track: &Track| room.0.join(track.place.to_string());
        let mut wanted = Vec::new();
        for track in tracks {
            if let Way::File(shape) = way(&track.codec) {
                wanted.push((track.place, shape, file(track)));
            }
        }
        let is_painted = |track: &Track| matches!(way(&track.codec), Way::Dvd | Way::File(Shape::Disc | Shape::Dvd));
        let pictures = tracks.iter().filter(|track| is_painted(track)).count();
        let taking = if pictures > 0 { TAKING } else { 1.0 };
        let damage = if wanted.is_empty() {
            None
        } else {
            titles::take_out(self.video, &wanted, *seconds, &|done| progress(done * taking))?
        };
        let mut done = 0;
        let mut all = Vec::new();
        for track in tracks {
            let share = (1.0 - taking) / pictures.max(1) as f32;
            let before = taking + share * done as f32;
            done += usize::from(is_painted(track));
            let own = |part: f32| progress((before + part * share).min(1.0));
            let read = self.track(track, &file(track), how, *begin, &own);
            if matches!(read, Err(Error::Stopped)) {
                return Err(Error::Stopped);
            }
            all.push(read);
        }
        if let (Some(words), Some((_, lost))) = (damage, all.iter_mut().flatten().next()) {
            lost.add(format!("parts of the file could not be read: {words}"));
        }
        Ok(all)
    }

    fn track(
        &self,
        track: &Track,
        file: &Path,
        (to, rate): (Kind, Option<f64>),
        begin: i64,
        progress: Progress,
    ) -> Result<(String, Lost)> {
        let mut lost = Lost::default();
        let rate = rate.or(self.film.rate);
        let earlier = |mut packets: Vec<Packet>, by: i64| {
            for packet in &mut packets {
                (packet.begin, packet.end) = (packet.begin - by, packet.end.map(|end| end - by));
            }
            packets
        };
        let height = self.film.size.1;
        let pictures = match way(&track.codec) {
            Way::File(shape @ (Shape::Srt | Shape::Vtt | Shape::Ass | Shape::Told)) => {
                let kind = match shape {
                    Shape::Srt => Kind::Srt,
                    Shape::Vtt => Kind::Vtt,
                    _ => Kind::Ass,
                };
                let decoded = charset::read(&fs::read(file)?, None);
                let subtitles = super::read(&decoded.text, kind, None, &mut lost)?;
                if kind == Kind::Ass && to == kind {
                    // It holds more than was read of it.
                    lost = Lost::default();
                    lost.add_if(self.film.has_fonts, FONTS_STAY);
                    return Ok((super::only_letters(&decoded, kind), lost));
                }
                return Ok((super::write(&subtitles, to, rate, &mut lost), lost));
            }
            Way::Timed => {
                let (head, packets) = titles::packets(self.video, track.place)?;
                let mut subtitles = timed::read(&earlier(packets, begin), &head, height, &mut lost);
                super::mend::mend(&mut subtitles, &mut lost);
                if subtitles.cues.is_empty() {
                    return Err(Error::Lacks("subtitle"));
                }
                return Ok((super::write(&subtitles, to, rate, &mut lost), lost));
            }
            Way::File(Shape::Disc) => painted::of_disc(&fs::read(file)?),
            Way::File(Shape::Dvd) => {
                let (head, packets) = titles::packets(file, 0)?;
                painted::of_dvd(&packets, &head, height)
            }
            Way::Dvd => {
                let (head, packets) = titles::packets(self.video, track.place)?;
                painted::of_dvd(&earlier(packets, begin), &head, height)
            }
            Way::None => return Err(Error::Unsupported(format!("subtitles of the kind {}", track.codec))),
        };
        if pictures.is_empty() {
            return Err(Error::Lacks("subtitle"));
        }
        let read = painted::read(&pictures, progress)?;
        lost.add(if read.is_foreign { FOREIGN } else { READ });
        match read.empty {
            0 => {}
            1 => lost.add("in 1 picture nothing was found to read"),
            many => lost.add(format!("in {many} pictures nothing was found to read")),
        }
        let mut subtitles = Subtitles { cues: read.cues, rate: None };
        super::mend::mend(&mut subtitles, &mut lost);
        if subtitles.cues.is_empty() {
            return Err(Error::Lacks("text"));
        }
        Ok((super::write(&subtitles, to, rate, &mut lost), lost))
    }
}

/// Half of the makers only write into the title what a track is for.
fn marks(track: &Track) -> Marks {
    let title = track.title.to_lowercase();
    let has = |words: &[&str]| title.split(|sign: char| !sign.is_alphanumeric()).any(|word| words.contains(&word));
    Marks {
        language: tongue::short(&track.language),
        is_forced: track.is_forced || has(&["forced"]),
        is_for_deaf: track.is_for_deaf || has(&["sdh", "cc"]),
        is_comment: track.is_comment || has(&["commentary"]),
    }
}

/// The kind of video that a video becomes when it gets subtitles: itself, or the one that takes over every other.
pub fn carrier(from: Kind) -> Kind {
    if can_carry(from) { from } else { Kind::Mkv }
}

/// Writes the video with the subtitles of these files as tracks that players can show or not. With a limit all of it together
/// has at most so many bytes.
pub fn add(
    video: &Path,
    (from, to): (Kind, Kind),
    files: &[PathBuf],
    rate: Option<f64>,
    limit: Option<u64>,
    output: &Path,
    progress: Progress,
) -> Result<Vec<Loss>> {
    let film = titles::film(video)?;
    let room = Part::folder(&output.with_added_extension("tracks"))?;
    let mut losses = Vec::new();
    let mut tracks = Vec::new();
    let mut weight = 0;
    for (at, file) in files.iter().enumerate() {
        let kind = Kind::of(file)?.filter(|&kind| super::is(kind)).ok_or(Error::Lacks("subtitle"))?;
        let mut lost = Lost::default();
        let decoded = charset::read(&fs::read(file)?, None);
        let subtitles = super::read(&decoded.text, kind, rate.or(film.rate), &mut lost)?;
        decoded.losses().for_each(|what| lost.add(what));
        let marks = Marks::of(file, video);
        let (ending, bytes) = match to {
            Kind::Mkv if kind == Kind::Ass => {
                // Matroska keeps such files whole.
                lost.0.retain(|what| decoded.losses().any(|own| own == what));
                ("ass", super::only_letters(&decoded, kind).into_bytes())
            }
            Kind::Mkv => ("srt", super::write(&subtitles, Kind::Srt, None, &mut lost).into_bytes()),
            Kind::WebM => ("vtt", web(&subtitles, &mut lost).into_bytes()),
            _ => ("mp4", timed::write(&subtitles, film.size, marks.is_forced, &mut lost)),
        };
        let own = room.0.join(format!("{at}.{ending}"));
        weight += (bytes.len() + subtitles.cues.len() * PLACE) as u64;
        fs::write(&own, bytes)?;
        let words: String = subtitles.cues.iter().take(400).map(|cue| cue.text() + "\n").collect();
        let language = marks.language.clone().or_else(|| tongue::guessed(&words).map(str::to_owned));
        tracks.push(Title {
            file: own,
            language: language.as_deref().map(tongue::long).unwrap_or_default(),
            title: title(language.as_deref(), &marks),
            is_forced: marks.is_forced,
            is_for_deaf: marks.is_for_deaf,
        });
        let layer =
            if files.len() > 1 { file.file_name().unwrap_or_default().to_string_lossy().into_owned() } else { String::new() };
        losses.extend(lost.0.into_iter().map(|what| Loss { layer: layer.clone(), what }));
    }
    let of_video = match limit {
        None => {
            let told = titles::put_in(video, (from, to), &tracks, output, progress)?;
            told.into_iter().map(|what| Loss { layer: String::new(), what }).collect()
        }
        Some(limit) => {
            let small = room.0.join("small");
            under(limit, weight, |left, (start, end)| {
                let on = |done: f32| progress(start + (end - start) * done);
                let losses = media::convert(video, from, to, Bounds::Bytes(left), &small, &on)?;
                titles::put_in(&small, (to, to), &tracks, output, &|_| on(1.0))?;
                Ok((fs::metadata(output)?.len(), losses))
            })?
        }
    };
    losses.extend(of_video);
    Ok(losses)
}

/// Makes a video that leaves room for so many bytes of text. What that is in the file shows only when it is there.
fn under(limit: u64, mut weight: u64, make: impl Fn(u64, (f32, f32)) -> Result<(u64, Vec<Loss>)>) -> Result<Vec<Loss>> {
    const TRIES: [(f32, f32); 2] = [(0.0, 0.9), (0.9, 1.0)];
    let mut least = 0;
    for part in TRIES {
        let left = limit.checked_sub(weight).filter(|&left| left > 0).ok_or(Error::TooSmall(weight * 2))?;
        let (bytes, losses) = make(left, part).map_err(|error| match error {
            Error::TooSmall(least) => Error::TooSmall(least + weight),
            other => other,
        })?;
        if bytes <= limit {
            return Ok(losses);
        }
        weight += bytes - limit;
        least = bytes;
    }
    Err(Error::TooSmall(least))
}

/// What players list, where the language alone does not tell it.
fn title(language: Option<&str>, marks: &Marks) -> String {
    let known = language.map(tongue::word).unwrap_or_default();
    let more = [(marks.is_forced, "forced"), (marks.is_for_deaf, "SDH"), (marks.is_comment, "commentary")];
    let more: Vec<_> = more.into_iter().filter(|(is_so, _)| *is_so).map(|(_, mark)| mark).collect();
    if more.is_empty() { String::new() } else { format!("{known} ({})", more.join(", ")).trim_start().to_owned() }
}

/// A WebM video has no place for the colours that a VTT file describes at its beginning.
fn web(subtitles: &Subtitles, lost: &mut Lost) -> String {
    let mut plain = subtitles.clone();
    for look in plain.cues.iter_mut().flat_map(|cue| &mut cue.spans).map(|span| &mut span.look) {
        lost.add_if(look.strike, super::STRUCK);
        look.strike = false;
        if look.colour.is_some_and(|colour| !super::vtt::is_common(colour)) {
            lost.add(super::COLOURS);
            look.colour = None;
        }
    }
    super::write(&plain, Kind::Vtt, None, lost)
}
