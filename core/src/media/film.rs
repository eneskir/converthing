//! Single pictures out of a video: at a moment, at the best one, one every few seconds, or many small ones on a sheet.

use std::mem;
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::Mutex;

use crate::document::Loss;
use crate::error::{Error, Result};
use crate::hands::beside;
use crate::kind::{Family, Kind};

use super::Made;
use super::ffmpeg::{self, Input, Progress, Source, Stretch};
use super::fit::{self, Folder};
use super::moment::{self, Look};
use super::picture::{self, Picture};
use super::playing::NOT_BRIGHT;
use super::reel;
use super::screen::Screen;
use super::sheet::{self, Grid};

/// Which pictures of a video become still ones.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Frames {
    /// The one that shows best what is in the video.
    #[default]
    Best,
    /// The one that is shown at this second.
    At(f64),
    /// One every so many seconds from the first on, or all.
    Every(f64),
    /// Many small ones beside each other, with their times: so many, or as many as suit the video.
    Sheet(Option<usize>),
    /// All of them, and they go on moving.
    Moving,
}

impl Frames {
    /// Whether a video can become this kind that way.
    pub fn suit(self, from: Kind, to: Kind) -> bool {
        can(from, to) && (self != Self::Moving || picture::moves_in(to))
    }
}

pub fn can(from: Kind, to: Kind) -> bool {
    from.family() == Family::Video && to.family() == Family::Picture && picture::can_write(to)
}

/// Less than between two pictures of any video, more than what times are rounded by.
const ROUND: f64 = 0.0005;
/// So many videos are open at the same time.
const HANDS: usize = 4;

/// Parts of a video that are read in one go: where it is entered, and each part with its number.
type Reading = (f64, Vec<(usize, (f64, f64))>);

pub struct Film<'a> {
    path: &'a Path,
    source: Source,
    screen: Screen,
    /// The same where the video is not read from its beginning.
    midway: Screen,
    /// Whether FFmpeg has to guess when its pictures are shown.
    is_late: bool,
    stream: usize,
    /// The part of the video that is wanted: the second it begins with, and how many follow.
    span: Option<(f64, f64)>,
    /// Of the wanted part, and of all.
    seconds: f64,
    whole: f64,
    /// Of one picture.
    shown: f64,
}

/// A picture of a video as a PAM, and the second it is from.
struct Still {
    pam: Vec<u8>,
    second: f64,
    complaint: Option<String>,
}

impl<'a> Film<'a> {
    pub fn open(stretch: impl Into<Stretch<'a>>) -> Result<Self> {
        const USUAL: f64 = 0.04;
        let Stretch { path, span, .. } = stretch.into();
        let source = ffmpeg::probe(&Input::whole(path))?;
        let stream = source.video().ok_or(Error::Lacks("video"))?;
        let whole = stream.seconds().or(source.seconds()).unwrap_or(0.0);
        let seconds = span.map_or(whole, |(begin, length)| length.min(whole - begin).max(0.0));
        let shown = stream.rate().map_or(USUAL, |rate| 1.0 / rate);
        let (is_late, screen, stream) = (source.is_late(stream), Screen::of(stream), stream.index);
        let late = if is_late { delay(path, stream, shown)? } else { 0.0 };
        let (screen, midway) = if late > 0.0 {
            // The first picture is less late than all others.
            let first = format!("setpts='if(eq(N,0),0,PTS-{late:.6}/TB)'");
            (screen.after(&first), screen.after(&format!("setpts=PTS-{late:.6}/TB,select='gte(t,0)'")))
        } else {
            (screen.clone(), screen)
        };
        Ok(Self { path, source, screen, midway, is_late, stream, span, seconds, whole, shown })
    }

    fn stretch(&self) -> Stretch<'a> {
        Stretch { path: self.path, span: self.span, sound: None }
    }

    /// The second of the video that the wanted part begins with.
    pub fn begin(&self) -> f64 {
        self.span.map_or(0.0, |(begin, _)| begin)
    }

    /// How many files come of it.
    pub fn count(&self, frames: Frames) -> usize {
        match frames {
            Frames::Every(seconds) => ((self.seconds - ROUND).max(0.0) / seconds.max(self.shown)) as usize + 1,
            _ => 1,
        }
    }

    /// Writes one picture, which has at most `limit` bytes.
    pub fn write_one(
        &self,
        frames: Frames,
        to: Kind,
        limit: Option<u64>,
        output: &Path,
        progress: Progress,
    ) -> Result<Vec<Loss>> {
        const LOOKING: f32 = 0.6;
        if frames == Frames::Moving {
            return self.moving(to, limit, output, progress).map(told);
        }
        let mut losses = Vec::new();
        let looking = |done: f32| progress(done * LOOKING);
        let writing = |done: f32| progress(LOOKING + done * (1.0 - LOOKING));
        let second = match frames {
            Frames::Sheet(count) => return self.write_sheet(count, (to, limit), output, progress).map(|(losses, _)| losses),
            Frames::At(second) => second,
            Frames::Best => self.best(&looking)?,
            _ => self.begin(),
        };
        if second > self.seconds {
            losses.push("the video ends before that moment, so its last picture is there".to_owned());
        }
        let still = self.still(second, None, "")?;
        losses.insert(0, format!("one picture of the video is there, the one at {}", clock(still.second, true)));
        self.finish(still, losses, (to, limit), output, &writing)
    }

    /// Writes many small pictures on one, and says how many: `count` if somebody wants a number.
    pub fn write_sheet(
        &self,
        count: Option<usize>,
        goal: (Kind, Option<u64>),
        output: &Path,
        progress: Progress,
    ) -> Result<(Vec<Loss>, usize)> {
        const DRAWING: f32 = 0.9;
        let (still, count) = self.sheet(count, &|done| progress(done * DRAWING))?;
        let writing = |done: f32| progress(DRAWING + done * (1.0 - DRAWING));
        Ok((self.finish(still, Vec::new(), goal, output, &writing)?, count))
    }

    fn finish(
        &self,
        still: Still,
        losses: Vec<String>,
        (to, limit): (Kind, Option<u64>),
        output: &Path,
        progress: Progress,
    ) -> Result<Vec<Loss>> {
        let mut made = self.put(still.pam, to, limit, output, progress)?;
        made.losses.splice(0..0, losses);
        made.losses.extend(self.screen.is_bright().then(|| NOT_BRIGHT.to_owned()));
        made.complaint = made.complaint.or(still.complaint);
        Ok(told(made))
    }

    /// Writes all of it as a moving picture. Without a loss it is large, so that it gets no larger than a GIF.
    fn moving(&self, to: Kind, limit: Option<u64>, output: &Path, progress: Progress) -> Result<Made> {
        const WIDEST: (u32, f64) = (1280, 30.0);
        const EXACT: (u32, f64) = (640, 15.0);
        let stream = self.source.video().ok_or(Error::Lacks("video"))?;
        let (longest, most) = if to == Kind::Png { EXACT } else { WIDEST };
        let rate = (most * self.shown < 0.99).then_some(most);
        let slower = rate.map_or(String::new(), |rate| format!(",fps={rate}:start_time=0"));
        let size = format!("scale='min({longest},iw)':'min({longest},ih)':force_original_aspect_ratio=decrease");
        let inlet = format!("{},format=rgb24", self.entered(self.span).inlet(&format!("{slower},{size}")));
        let cube = self.screen.cube_of_all(self.stretch(), &self.source)?;
        let (width, height) = stream.upright();
        let whole = width.max(height);
        let picture = Picture::of_a_video(self.stretch(), (self.stream, inlet, cube), (rate, whole.min(longest)), to);
        let mut made = match limit {
            Some(limit) => fit::in_steps(&picture, to, limit, output, progress)?,
            None => picture::convert_whole(&picture, to, output, progress)?,
        };
        let mut losses = Vec::new();
        if self.source.sounds().next().is_some() {
            losses.push("a moving picture has no sound".to_owned());
        }
        if let Some(rate) = rate {
            losses.push(format!("it shows {rate:.0} pictures a second, it had {:.0}", 1.0 / self.shown));
        }
        if whole > longest && made.losses.iter().all(|loss| !loss.contains("smaller now")) {
            let (width, height) = fit::size(output)?;
            losses.push(format!("the picture is smaller now: {width} x {height} dots"));
        }
        losses.extend(self.screen.is_bright().then(|| NOT_BRIGHT.to_owned()));
        made.losses.splice(0..0, losses);
        Ok(made)
    }

    /// Writes one picture every so many seconds into `folder`, each named after its number.
    /// All of them together have at most `limit` bytes.
    pub fn write_all(
        &self,
        seconds: f64,
        (to, limit): (Kind, Option<u64>),
        folder: &Path,
        name: &str,
        progress: Progress,
    ) -> Result<Vec<Loss>> {
        /// Beyond this it is quicker to look for each of them than to go through all that is between.
        const FAR: f64 = 4.0;
        let cube = self.screen.cube_of_all(self.stretch(), &self.source)?;
        let count = self.count(Frames::Every(seconds));
        let all = Mutex::new(Made::default());
        let put = |number: usize, pam: Vec<u8>| {
            let output = folder.join(format!("{name}-{}.{}", number + 1, to.endings()[0]));
            let made = self.put(pam, to, limit.map(|limit| limit / count as u64), &output, &|_| ControlFlow::Continue(()))?;
            all.lock().map_err(|_| Error::Broken)?.add(made);
            Ok(())
        };
        if seconds > FAR {
            for begin in (0..count).step_by(HANDS) {
                if progress(begin as f32 / count as f32).is_break() {
                    return Err(Error::Stopped);
                }
                let of_one = |number: usize| {
                    let still = self.still(self.begin() + (begin + number) as f64 * seconds, cube.as_deref(), "")?;
                    put(begin + number, still.pam)
                };
                beside(HANDS.min(count - begin), of_one).into_iter().collect::<Result<()>>()?;
            }
        } else {
            let steps = if seconds > self.shown { format!(",fps=1/{seconds}:round=up:start_time=0") } else { String::new() };
            let done = |number: usize| progress((number as f32 / count as f32).min(1.0));
            self.each(&steps, cube.as_deref(), &put, &done)?;
        }
        let mut made = all.into_inner().map_err(|_| Error::Broken)?;
        made.losses.extend(self.screen.is_bright().then(|| NOT_BRIGHT.to_owned()));
        Ok(told(made))
    }

    /// Goes through the video and hands over each picture that these steps leave, several at a time.
    fn each(
        &self,
        steps: &str,
        cube: Option<&[u8]>,
        put: &(dyn Fn(usize, Vec<u8>) -> Result<()> + Sync),
        go_on: &dyn Fn(usize) -> ControlFlow<()>,
    ) -> Result<()> {
        let filter = format!("{},format=rgb24[o]", self.entered(self.span).inlet(steps));
        let filters = ["-filter_complex", &filter, "-map", "[o]"].map(str::to_owned);
        let (mut held, mut done) = (Vec::new(), 0);
        let write = |begin: usize, held: Vec<Vec<u8>>| -> Result<()> {
            let held: Vec<_> = held.into_iter().map(|pam| Mutex::new(Some(pam))).collect();
            let of_one = |at: usize| {
                let pam = held[at].lock().ok().and_then(|mut pam| pam.take()).ok_or(Error::Broken)?;
                put(begin + at, pam)
            };
            beside(held.len(), of_one).into_iter().collect()
        };
        reel::each(&Input { cube, ..Input::of(self.stretch()) }, &filters, &mut |_, pam| {
            held.push(pam.to_vec());
            if held.len() < HANDS {
                return Ok(());
            }
            write(done, mem::take(&mut held))?;
            done += HANDS;
            if go_on(done).is_break() { Err(Error::Stopped) } else { Ok(()) }
        })?;
        write(done, held)
    }

    fn put(&self, pam: Vec<u8>, to: Kind, limit: Option<u64>, output: &Path, progress: Progress) -> Result<Made> {
        let Some(limit) = limit else { return picture::convert_whole(&Picture::of_dots(pam, to), to, output, progress) };
        let folder = Folder::beside(output)?;
        let whole = folder.0.join("whole");
        let picture = Picture::of_dots(pam, Kind::Bmp);
        picture::convert_whole(&picture, Kind::Bmp, &whole, progress)?;
        fit::convert(&whole, Kind::Bmp, to, limit, output, progress)
    }

    /// When the picture begins that is shown at this second, and one a little before it, both as seconds since the video begins.
    fn moment(&self, second: f64) -> Result<Option<(f64, f64)>> {
        /// So many pictures before it help to tell what belongs together.
        const BEFORE: usize = 3;
        let begins = self.source.begins();
        let wanted = second.clamp(0.0, self.whole.max(0.0)) + begins + ROUND;
        // Most pictures are shown for a moment, some for minutes.
        for back in [1.0, 20.0, f64::INFINITY] {
            let from = (wanted - back).max(begins.min(0.0));
            let moments = ffmpeg::moments(self.path, self.stream, (from, wanted + 1.0), self.is_late)?;
            if let Some(at) = moments.iter().rposition(|&moment| moment <= wanted) {
                return Ok(Some((moments[at.saturating_sub(BEFORE)] - begins, moments[at] - begins)));
            }
        }
        Ok(None)
    }

    /// The picture that is shown at this second, as a PAM.
    pub fn dots_at(&self, second: f64) -> Result<Vec<u8>> {
        self.still(second, None, "").map(|still| still.pam)
    }

    /// The picture that is shown at this second, after `more` steps. Its own light tells how it becomes that of a screen where
    /// there is no `cube` for it.
    fn still(&self, second: f64, cube: Option<&[u8]>, more: &str) -> Result<Still> {
        /// How far before it the video is entered. Some land behind the place they are told, or among pictures that need earlier ones.
        const STEPS: [f64; 3] = [0.0, 10.0, 60.0];
        const LONGEST: f64 = 60.0;
        const AFTER: f64 = 0.1;
        let known = self.moment(second)?;
        let (before, begin) = known.unwrap_or((second, second));
        let own = if cube.is_none() { self.screen.cube(self.path.into(), &[(begin - ROUND).max(0.0)])? } else { None };
        let cube = cube.or(own.as_deref());
        let take = |span: Option<(f64, f64)>, is_exact: bool| {
            let from = begin - span.map_or(0.0, |(from, _)| from) - ROUND;
            // The picture itself and no later one, where it is known when it begins.
            let until = from + 4.0 * ROUND;
            let choose = if is_exact {
                format!(",trim=end={:.6},select='between(t,{from:.6},{until:.6})'{more}", until + AFTER)
            } else {
                format!(",select='gte(t,{from:.6})'{more}")
            };
            let filter = format!("{},format=rgb24[o]", self.entered(span).inlet(&choose));
            let words =
                ["-filter_complex", &filter, "-map", "[o]", "-frames:v", "1", "-c:v", "pam", "-f", "image2pipe", "pipe:1"];
            ffmpeg::take(&Input { span, cube, ..Input::whole(self.path) }, &words)
        };
        let mut best: Option<(Vec<u8>, String)> = None;
        for step in STEPS {
            let from = (before - ROUND - step).max(0.0);
            let made = take(Some((from, LONGEST + step)), known.is_some()).ok().filter(|(pam, _)| !pam.is_empty());
            let is_whole = made.as_ref().is_some_and(|(_, told)| ffmpeg::reason(told).is_none());
            best = if is_whole { made } else { best.or(made) };
            if is_whole || from == 0.0 {
                break;
            }
        }
        let (pam, told) = match best {
            Some(best) => best,
            None => take(None, false)?,
        };
        if pam.is_empty() {
            return Err(Error::Lacks("picture"));
        }
        Ok(Still { pam, second: begin.max(0.0), complaint: ffmpeg::reason(&told) })
    }

    fn entered(&self, span: Option<(f64, f64)>) -> &Screen {
        if span.is_some_and(|(begin, _)| begin > 0.0) { &self.midway } else { &self.screen }
    }

    /// The second of the picture that shows best what is in the video.
    pub fn best(&self, progress: Progress) -> Result<f64> {
        /// Up to so many seconds all of it is looked at, else only these places of it.
        const SHORT: f64 = 24.0;
        const PLACES: usize = 48;
        const SMALL: usize = 480;
        const LARGE: usize = 960;
        const AROUND: f64 = 0.4;
        let is_short = self.seconds <= SHORT;
        let first = self.begin();
        // A video may go on after the length that it tells.
        let (length, end) = self.span.map_or((self.seconds.max(1.0), f64::INFINITY), |_| (self.seconds, first + self.seconds));
        let readings = if is_short {
            vec![(first, vec![(0, (first, length))])]
        } else {
            self.readings(self.spans(PLACES, RATE_LENGTH), f64::INFINITY)
        };
        let looks = self.looks(&readings, Some(RATE), SMALL, !is_short, progress)?;
        let all: Vec<_> = looks.iter().map(|(_, _, look)| look).collect();
        let usual = moment::usual(&all);
        let Some((at, number)) = moment::best(&all, &usual) else { return Ok(first) };
        let chosen = looks[at].1[number];
        // From near, and every one: the next picture may be sharper.
        let begin = (chosen - AROUND).max(first);
        let near = [(begin, vec![(0, (begin, (2.0 * AROUND).min(end - begin)))])];
        let near = self.looks(&near, None, LARGE, chosen > AROUND, &|_| ControlFlow::Continue(())).unwrap_or_default();
        let all: Vec<_> = near.iter().map(|(_, _, look)| look).collect();
        Ok(moment::best(&all, &usual).map_or(chosen, |(at, number)| near[at].1[number]))
    }

    /// Parts of what is wanted of the video, of at most this length, spread evenly.
    fn spans(&self, count: usize, length: f64) -> Vec<(f64, f64)> {
        let share = self.seconds / count as f64;
        let length = length.min(share);
        (0..count).map(|place| (self.begin() + (place as f64 + 0.5) * share - length / 2.0, length)).collect()
    }

    /// How these parts are read with the least work. A video can only be entered at some of its pictures, and all from there on
    /// has to be read. So a part moves back to such a picture, by no more than `leeway`, and parts that share one are read together.
    fn readings(&self, spans: Vec<(f64, f64)>, leeway: f64) -> Vec<Reading> {
        let begins: Vec<_> = spans.iter().map(|(begin, _)| begin + self.source.begins()).collect();
        let entries = ffmpeg::entries(self.path, self.stream, &begins).unwrap_or_default();
        let entries: Vec<_> = entries.iter().map(|entry| entry - self.source.begins()).collect();
        gathered(spans, &entries, leeway)
    }

    /// The pictures of these parts, small, with the number of the part and their seconds. What cannot be read is left out.
    fn looks(
        &self,
        readings: &[Reading],
        rate: Option<f64>,
        longest: usize,
        is_part: bool,
        progress: Progress,
    ) -> Result<Vec<(usize, Vec<f64>, Look)>> {
        let mut looks = Vec::new();
        let mut fault = None;
        for (done, some) in readings.chunks(HANDS).enumerate() {
            if progress((done * HANDS) as f32 / readings.len() as f32).is_break() {
                return Err(Error::Stopped);
            }
            for found in beside(some.len(), |number| self.look(&some[number], rate, longest, is_part)) {
                match found {
                    Ok(found) => looks.extend(found),
                    Err(error) => fault = Some(error),
                }
            }
        }
        match fault {
            Some(fault) if looks.is_empty() => Err(fault),
            _ => Ok(looks),
        }
    }

    fn look(
        &self,
        (from, parts): &Reading,
        rate: Option<f64>,
        longest: usize,
        is_part: bool,
    ) -> Result<Vec<(usize, Vec<f64>, Look)>> {
        let end = parts.iter().map(|(_, (begin, length))| begin + length).fold(*from, f64::max);
        let span = (*from, end - from);
        let is_all = matches!(parts[..], [(_, (begin, _))] if begin <= *from);
        let few = rate
            .filter(|&rate| rate * self.shown < 1.0)
            .map_or(String::new(), |rate| format!("fps={rate}:round=up:start_time=0,"));
        let size = format!("scale='min({longest},iw)':'min({longest},ih)':force_original_aspect_ratio=decrease");
        let wanted: Vec<_> = parts
            .iter()
            .map(|(_, (begin, length))| format!("between(t,{:.6},{:.6})", begin - from - ROUND, begin + length - from - ROUND))
            .collect();
        let wanted = if is_all { String::new() } else { format!("select='{}',", wanted.join("+")) };
        let steps = self.entered(Some(span)).some(&(few + &wanted), rate.is_some());
        let filter = format!("{steps},{size},format=rgb24,split[o][t]");
        let words = ["-filter_complex", &filter, "-map", "[o]", "-fps_mode", "passthrough", "-f", "rawvideo", "pipe:1"];
        // What the second writer tells of each picture: its time.
        let times = ["-map", "[t]", "-fps_mode", "passthrough", "-enc_time_base", "filter", "-f", "framecrc", "pipe:2"];
        let input = Input { span: Some(span), ..Input::whole(self.path) };
        let (dots, told) = ffmpeg::take(&input, &[&words[..], &times[..]].concat())?;
        let (width, height) = picture::dimensions(&told)?;
        let seconds = times_told(&told).into_iter().map(|second| second + span.0);
        let glimpses = moment::glimpses(&dots, (width as usize, height as usize));
        let rate = rate.unwrap_or(f64::INFINITY).min(1.0 / self.shown);
        let mut all = seconds.zip(glimpses).peekable();
        let mut looks = Vec::new();
        for (at, (number, _)) in parts.iter().enumerate() {
            let next = parts.get(at + 1).map_or(f64::INFINITY, |(_, (begin, _))| begin - ROUND);
            let mut own = (Vec::new(), Vec::new());
            while let Some((second, glimpse)) = all.next_if(|(second, _)| *second < next) {
                own.0.push(second);
                own.1.push(glimpse);
            }
            if !own.0.is_empty() {
                looks.push((*number, own.0, Look { glimpses: own.1, rate, is_part }));
            }
        }
        Ok(looks)
    }

    /// Small pictures from all over the video in rows, each with its time, and how many there are.
    fn sheet(&self, wanted: Option<usize>, progress: Progress) -> Result<(Still, usize)> {
        const SMALL: usize = 320;
        const LOOKING: f32 = 0.5;
        /// Of what belongs to each picture this much may be looked at, in parts of it and in seconds.
        const SHARE: f64 = 0.5;
        /// So much of what belongs to it a picture may come earlier, to be found sooner.
        const EARLIER: f64 = 0.25;
        let first = self.still(self.begin(), None, "")?;
        let (width, height) = super::dots::Dots::read(&first.pam).map(|dots| (dots.width, dots.height)).ok_or(Error::Broken)?;
        let most = (self.seconds / self.shown).ceil() as usize;
        let grid = Grid::of((width, height), self.seconds, most, wanted);
        let count = grid.count();
        let share = self.seconds / count as f64;
        let spans = self.spans(count, (share * SHARE).min(RATE_LENGTH));
        let mut seconds: Vec<f64> = (0..count).map(|place| self.begin() + (place as f64 + 0.5) * share).collect();
        // The few of a short video follow each other closely, and there is nothing to choose.
        if share * SHARE > 4.0 / RATE {
            let readings = self.readings(spans, share * EARLIER);
            let looks = self.looks(&readings, Some(RATE), SMALL, false, &|done| progress(done * LOOKING))?;
            let usual = moment::usual(&looks.iter().map(|(_, _, look)| look).collect::<Vec<_>>());
            for (place, times, look) in &looks {
                if let Some((_, number)) = moment::best(&[look], &usual) {
                    seconds[*place] = times[number];
                }
            }
        }
        let cube = self.screen.cube_of_all(self.stretch(), &self.source)?;
        let (wide, high) = grid.cell;
        let size = format!(",scale={wide}:{high}");
        let mut cells = Vec::new();
        for begin in (0..count).step_by(HANDS) {
            if progress(LOOKING + (1.0 - LOOKING) * begin as f32 / count as f32).is_break() {
                return Err(Error::Stopped);
            }
            let of_one = |number: usize| self.still(seconds[begin + number], cube.as_deref(), &size);
            cells.extend(beside(HANDS.min(count - begin), of_one));
        }
        let cells = cells.into_iter().collect::<Result<Vec<_>>>()?;
        let drawn: Vec<_> = cells.iter().map(|still| (&still.pam[..], clock(still.second, self.seconds < 60.0))).collect();
        Ok((Still { pam: sheet::draw(&grid, &drawn)?, second: 0.0, complaint: first.complaint }, count))
    }
}

/// How many pictures a second are looked at, and for how long at one place.
const RATE: f64 = 12.5;
const RATE_LENGTH: f64 = 0.88;

/// `entries`: where a reader begins that is sent to each part, if that is known.
fn gathered(spans: Vec<(f64, f64)>, entries: &[f64], leeway: f64) -> Vec<Reading> {
    let mut readings: Vec<Reading> = Vec::new();
    for (number, (begin, length)) in spans.into_iter().enumerate() {
        let entry = entries.get(number).copied().filter(|&entry| entry <= begin + ROUND).map(|entry| entry.max(0.0));
        let from = entry.unwrap_or(begin);
        match readings.last_mut().filter(|(last, _)| entry.is_some() && *last == from) {
            Some((_, parts)) => parts.push((number, (begin, length))),
            None => readings.push((from, vec![(number, (begin, length))])),
        }
    }
    for (from, parts) in &mut readings {
        if let [(_, (begin, _))] = &mut parts[..] {
            // Alone it either begins there, or the reader finds its own way.
            if *begin - *from <= leeway { *begin = *from } else { *from = *begin }
        }
    }
    readings
}

fn told(made: Made) -> Vec<Loss> {
    made.told()
}

/// How many seconds late FFmpeg shows the pictures of an AVI, which follow each other evenly.
fn delay(path: &Path, stream: usize, shown: f64) -> Result<f64> {
    const LONGEST: f64 = 1.0;
    let stream = format!("0:{stream}");
    let words =
        ["-map", &stream, "-frames:v", "50", "-fps_mode", "passthrough", "-enc_time_base", "demux", "-f", "framecrc", "pipe:1"];
    let (told, _) = ffmpeg::take(&Input::whole(path), &words)?;
    let times = times_told(&String::from_utf8_lossy(&told));
    let last = times.last().map_or(0.0, |last| last - (times.len() - 1) as f64 * shown);
    Ok(if last < LONGEST { last.max(0.0) } else { 0.0 })
}

/// The seconds that the writer `framecrc` tells of each picture.
fn times_told(told: &str) -> Vec<f64> {
    let unit = told.lines().find_map(|line| {
        let (one, all) = line.strip_prefix("#tb 0: ")?.trim().split_once('/')?;
        Some(one.parse::<f64>().ok()? / all.parse::<f64>().ok()?)
    });
    let time = |line: &str| line.split(',').nth(2)?.trim().parse::<f64>().ok();
    told.lines().filter(|line| line.starts_with("0,")).filter_map(time).map(|time| time * unit.unwrap_or(0.0)).collect()
}

/// As a player shows it: `1:02:03`, `0:12`, or with tenths `0:12.4`.
pub fn clock(second: f64, with_tenths: bool) -> String {
    let tenths = (second.max(0.0) * 10.0 + 1e-6) as u64;
    let (all, tenth) = (tenths / 10, tenths % 10);
    let (hours, minutes, seconds) = (all / 3600, all / 60 % 60, all % 60);
    let whole = if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") };
    if with_tenths { format!("{whole}.{tenth}") } else { whole }
}

/// `12.5`, `12.5s`, `1:23` or `1:02:03.5`, as seconds.
pub fn read_time(text: &str) -> Option<f64> {
    let text = text.trim();
    let text = text.strip_suffix('s').unwrap_or(text).trim_end();
    let parts: Vec<_> = text.split(':').collect();
    let is_plain = |part: &&str| !part.is_empty() && part.bytes().all(|letter| letter.is_ascii_digit() || letter == b'.');
    if parts.len() > 3 || !parts.iter().all(is_plain) {
        return None;
    }
    parts.iter().try_fold(0.0, |all, part| Some(all * 60.0 + part.parse::<f64>().ok()?))
}

/// `0:12.4-0:38.1`, or `1:05-` for all from there on.
pub fn read_part(text: &str) -> Option<(f64, Option<f64>)> {
    let (begin, end) = text.split_once('-')?;
    let begin = read_time(begin)?;
    let end = if end.trim().is_empty() { None } else { Some(read_time(end)?) };
    end.is_none_or(|end| begin < end).then_some((begin, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_has_a_beginning_and_an_end_after_it() {
        assert_eq!(read_part("0:12.4-0:38.1"), Some((12.4, Some(38.1))));
        assert_eq!(read_part("1:05 -"), Some((65.0, None)));
        assert!(["", "5", "-5", "5-5", "0:38-0:12", "1-2-3", "a-b"].iter().all(|text| read_part(text).is_none()));
    }

    #[test]
    fn parts_of_a_video_are_read_with_the_least_work() {
        let spans = || vec![(1.0, 0.5), (3.0, 0.5), (5.0, 0.5), (7.0, 0.5)];
        let alone = |number: usize, begin: f64| (begin, vec![(number, (begin, 0.5))]);
        let shared = (2.0, vec![(1, (3.0, 0.5)), (2, (5.0, 0.5))]);
        assert_eq!(gathered(spans(), &[0.0, 2.0, 2.0, 6.5], 9.0), [alone(0, 0.0), shared.clone(), alone(3, 6.5)]);
        assert_eq!(gathered(spans(), &[0.0, 2.0, 2.0, 6.5], 0.6), [alone(0, 1.0), shared, alone(3, 6.5)]);
        let as_they_are: Vec<_> = spans().iter().enumerate().map(|(number, span)| alone(number, span.0)).collect();
        assert_eq!(gathered(spans(), &[], 9.0), as_they_are);
        assert_eq!(gathered(spans(), &[2.0, 4.0, 6.0, 8.0], 9.0), as_they_are);
    }

    #[test]
    fn times_are_read_as_players_show_them() {
        let read = ["12.5", "12.5s", "1:23", "1:02:03.5", " 7 s", "0"].map(|text| read_time(text).unwrap());
        assert_eq!(read, [12.5, 12.5, 83.0, 3723.5, 7.0, 0.0]);
        assert!(["", "s", "-3", "1:", "1:2:3:4", "1e5", "nan", "inf", "1.2.3"].iter().all(|text| read_time(text).is_none()));
    }

    #[test]
    fn times_are_told_as_players_show_them() {
        assert_eq!([0.0, 12.44, 83.0, 3723.5].map(|second| clock(second, true)), ["0:00.0", "0:12.4", "1:23.0", "1:02:03.5"]);
        assert_eq!(clock(59.99, false), "0:59");
    }

    #[test]
    fn the_times_of_pictures_are_found() {
        let told = "#software: x\n#tb 0: 1/12800\n#dimensions 0: 480x270\n0,        262,        262,      512,   388800, 0xc9\n0, 6400, 6400, 512, 388800, 0xd6\n";
        assert_eq!(times_told(told), [262.0 / 12800.0, 0.5]);
        assert!(times_told("nothing").is_empty());
    }
}
